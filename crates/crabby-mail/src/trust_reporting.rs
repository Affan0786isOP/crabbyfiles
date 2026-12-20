//! Mail trust & reporting records: BIMI, MTA-STS, TLS-RPT.
//!
//! The authentication module already evaluates SPF/DKIM/DMARC
//! results on received mail. This module covers the three
//! adjacent domain-published mechanisms a mail client (or a
//! domain owner checking their own setup) needs to *read*:
//!
//! - **BIMI** (`default._bimi.<domain>` TXT, draft-ietf-bimi):
//!   `v=BIMI1; l=<https logo URL>; a=<https VMC URL>` — brand
//!   indicator shown beside authenticated mail. Parsing and
//!   readiness planning only: no logo/VMC is fetched, no
//!   trademark is verified, and display still requires the
//!   message to pass DMARC with an enforcing policy, which
//!   the planner checks from caller-supplied facts.
//! - **MTA-STS** (RFC 8461): the `_mta-sts.<domain>` TXT
//!   record (`v=STSv1; id=...`) plus the policy file served
//!   from `https://mta-sts.<domain>/.well-known/mta-sts.txt`
//!   (`version`/`mode`/`mx`/`max_age`). Parsing, MX-pattern
//!   matching and a send-side decision planner. The policy
//!   is never fetched here and no connection is upgraded or
//!   refused by this module — it returns the decision a
//!   transport layer would apply.
//! - **TLS-RPT** (RFC 8460): the `_smtp._tls.<domain>` TXT
//!   record (`v=TLSRPTv1; rua=mailto:...,https://...`) and a
//!   bounded summary parser for the JSON aggregate reports
//!   other MTAs send back. Reports are summarized, never
//!   uploaded; `rua` endpoints are validated, never contacted.
//!
//! Everything is pure, bounded and offline: callers supply
//! record/policy/report text they obtained elsewhere (DNS,
//! HTTPS, mailbox), so there is no network, no telemetry and
//! no auto-send anywhere in this module.

/// Largest record/policy/report text accepted (bytes).
pub const MAX_TRUST_RECORD_BYTES: usize = 64 * 1024;
/// Most `mx:` patterns accepted in one MTA-STS policy.
pub const MAX_MTA_STS_MX_PATTERNS: usize = 64;
/// Most `rua` endpoints accepted in one TLS-RPT record.
pub const MAX_TLS_RPT_ENDPOINTS: usize = 8;
/// RFC 8461 caps `max_age` at 31557600 (one year); larger
/// values are clamped in planning and flagged.
pub const MAX_MTA_STS_MAX_AGE: u64 = 31_557_600;

fn check_size(text: &str) -> Result<(), String> {
    if text.len() > MAX_TRUST_RECORD_BYTES {
        Err(format!(
            "record exceeds {MAX_TRUST_RECORD_BYTES} bytes; refusing to parse"
        ))
    } else {
        Ok(())
    }
}

/// Split a `tag=value; tag=value` record (BIMI / MTA-STS TXT
/// / TLS-RPT share the shape). Tag names are lower-cased;
/// duplicate tags are an error, as all three specs require.
fn parse_tag_list(text: &str) -> Result<Vec<(String, String)>, String> {
    check_size(text)?;
    let mut tags: Vec<(String, String)> = Vec::new();
    for part in text.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (name, value) = part
            .split_once('=')
            .ok_or_else(|| format!("malformed tag {part:?} (expected name=value)"))?;
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim().to_string();
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(format!("invalid tag name {name:?}"));
        }
        if tags.iter().any(|(n, _)| *n == name) {
            return Err(format!("duplicate tag {name:?}"));
        }
        tags.push((name, value));
    }
    Ok(tags)
}

fn tag<'a>(tags: &'a [(String, String)], name: &str) -> Option<&'a str> {
    tags.iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
}

fn is_https_url(value: &str) -> bool {
    // Deliberately strict shape check, not a URL parser: an
    // https scheme, a host with a dot, no whitespace, no
    // userinfo (credentials in a published record are a
    // red flag), bounded length.
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };
    if value.len() > 2048 || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty()
        && !host.contains('@')
        && host.contains('.')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b':'))
}

fn is_domain_name(value: &str) -> bool {
    let value = value.trim_end_matches('.');
    !value.is_empty()
        && value.len() <= 253
        && value.contains('.')
        && value.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

// ------------------------------------------------------------------ BIMI

/// A parsed BIMI TXT record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BimiRecord {
    /// `l=` logo location (https SVG), when present. An
    /// empty `l=` is the explicit "no logo" assertion.
    pub logo_url: Option<String>,
    /// `a=` Verified Mark Certificate location, when present.
    pub authority_url: Option<String>,
    /// True when the record explicitly asserts no logo
    /// (`l=` empty), which is different from no record.
    pub asserts_no_logo: bool,
    pub warnings: Vec<String>,
}

pub fn parse_bimi_record(text: &str) -> Result<BimiRecord, String> {
    let tags = parse_tag_list(text)?;
    match tag(&tags, "v") {
        Some(v) if v.eq_ignore_ascii_case("BIMI1") => {}
        Some(v) => return Err(format!("unsupported BIMI version {v:?}")),
        None => return Err("BIMI record without v=BIMI1".into()),
    }
    let mut warnings = Vec::new();
    let raw_logo = tags.iter().find(|(n, _)| n == "l").map(|(_, v)| v.clone());
    let asserts_no_logo = raw_logo.as_deref() == Some("");
    let logo_url = match raw_logo.as_deref() {
        None | Some("") => None,
        Some(url) if is_https_url(url) => {
            if !url
                .split(['?', '#'])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
                .ends_with(".svg")
            {
                warnings.push(format!(
                    "logo URL {url:?} does not end in .svg; BIMI logos must be SVG (Tiny PS)"
                ));
            }
            Some(url.to_string())
        }
        Some(url) => {
            warnings.push(format!(
                "logo URL {url:?} is not a valid https URL; ignored"
            ));
            None
        }
    };
    let authority_url = match tag(&tags, "a") {
        None => None,
        Some(url) if is_https_url(url) => Some(url.to_string()),
        Some(url) => {
            warnings.push(format!(
                "authority (VMC) URL {url:?} is not a valid https URL; ignored"
            ));
            None
        }
    };
    if logo_url.is_none() && authority_url.is_some() {
        warnings.push("VMC (a=) present without a usable logo (l=)".into());
    }
    for (name, _) in &tags {
        if !matches!(name.as_str(), "v" | "l" | "a") {
            warnings.push(format!("unknown BIMI tag {name:?} ignored"));
        }
    }
    Ok(BimiRecord {
        logo_url,
        authority_url,
        asserts_no_logo,
        warnings,
    })
}

/// Whether a brand indicator may be shown for a message,
/// from caller-supplied facts. This module fetches nothing:
/// `dmarc_policy` is the sender domain's DMARC `p=` value
/// and `dmarc_pass_aligned` the message's aligned DMARC
/// result (see `authentication::evaluate_sender_authentication`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BimiDisplayPlan {
    /// Show the logo (fetching/caching it is the caller's
    /// job, over https, with SVG sanitization).
    Show { logo_url: String, has_vmc: bool },
    /// Do not show; the reason is user-/log-facing.
    Hide { reason: String },
}

pub fn plan_bimi_display(
    record: Option<&BimiRecord>,
    dmarc_policy: Option<&str>,
    dmarc_pass_aligned: bool,
) -> BimiDisplayPlan {
    let hide = |reason: &str| BimiDisplayPlan::Hide {
        reason: reason.to_string(),
    };
    let Some(record) = record else {
        return hide("no BIMI record published for the sender domain");
    };
    if record.asserts_no_logo {
        return hide("sender domain explicitly asserts no BIMI logo (l= empty)");
    }
    let Some(logo_url) = &record.logo_url else {
        return hide("BIMI record carries no usable https logo URL");
    };
    if !dmarc_pass_aligned {
        return hide("message did not pass aligned DMARC; brand indicator withheld");
    }
    match dmarc_policy
        .map(|p| p.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("quarantine") | Some("reject") => BimiDisplayPlan::Show {
            logo_url: logo_url.clone(),
            has_vmc: record.authority_url.is_some(),
        },
        Some(other) => hide(&format!(
            "DMARC policy p={other} is not enforcing (quarantine/reject); BIMI requires enforcement"
        )),
        None => hide("no DMARC policy known for the sender domain; BIMI requires enforcement"),
    }
}

// --------------------------------------------------------------- MTA-STS

/// The `_mta-sts` TXT record: just a version and a policy id
/// whose change signals senders to refetch the policy file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MtaStsTxtRecord {
    pub id: String,
}

pub fn parse_mta_sts_txt(text: &str) -> Result<MtaStsTxtRecord, String> {
    let tags = parse_tag_list(text)?;
    match tag(&tags, "v") {
        Some(v) if v.eq_ignore_ascii_case("STSv1") => {}
        Some(v) => return Err(format!("unsupported MTA-STS version {v:?}")),
        None => return Err("MTA-STS TXT record without v=STSv1".into()),
    }
    let id = tag(&tags, "id").ok_or("MTA-STS TXT record without id=")?;
    if id.len() > 32 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(format!(
            "MTA-STS id {id:?} must be 1-32 alphanumeric characters (RFC 8461)"
        ));
    }
    Ok(MtaStsTxtRecord { id: id.to_string() })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MtaStsMode {
    /// No policy applied (also the explicit opt-out).
    None,
    /// Report failures (TLS-RPT) but still deliver.
    Testing,
    /// Refuse delivery when TLS/authentication fails.
    Enforce,
}

impl MtaStsMode {
    pub fn as_str(self) -> &'static str {
        match self {
            MtaStsMode::None => "none",
            MtaStsMode::Testing => "testing",
            MtaStsMode::Enforce => "enforce",
        }
    }
}

/// A parsed MTA-STS policy file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MtaStsPolicy {
    pub mode: MtaStsMode,
    /// `mx:` host patterns; `*.example.com` matches exactly
    /// one label (`mail.example.com`, not `a.b.example.com`).
    pub mx_patterns: Vec<String>,
    /// Seconds a sender may cache the policy (clamped to
    /// the RFC 8461 maximum, with a warning when clamped).
    pub max_age_secs: u64,
    pub warnings: Vec<String>,
}

pub fn parse_mta_sts_policy(text: &str) -> Result<MtaStsPolicy, String> {
    check_size(text)?;
    let mut version_ok = false;
    let mut mode: Option<MtaStsMode> = None;
    let mut mx_patterns: Vec<String> = Vec::new();
    let mut max_age: Option<u64> = None;
    let mut warnings = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(format!("malformed MTA-STS policy line {line:?}"));
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        match name.as_str() {
            "version" => {
                if !value.eq_ignore_ascii_case("STSv1") {
                    return Err(format!("unsupported MTA-STS policy version {value:?}"));
                }
                version_ok = true;
            }
            "mode" => {
                if mode.is_some() {
                    return Err("duplicate mode: in MTA-STS policy".into());
                }
                mode = Some(match value.to_ascii_lowercase().as_str() {
                    "none" => MtaStsMode::None,
                    "testing" => MtaStsMode::Testing,
                    "enforce" => MtaStsMode::Enforce,
                    other => return Err(format!("unknown MTA-STS mode {other:?}")),
                });
            }
            "mx" => {
                if mx_patterns.len() >= MAX_MTA_STS_MX_PATTERNS {
                    return Err(format!(
                        "more than {MAX_MTA_STS_MX_PATTERNS} mx: patterns; refusing policy"
                    ));
                }
                let pattern = value.to_ascii_lowercase();
                let host = pattern.strip_prefix("*.").unwrap_or(&pattern);
                if pattern.contains('*') && !pattern.starts_with("*.") {
                    return Err(format!(
                        "mx pattern {value:?}: wildcard is only allowed as a leading *."
                    ));
                }
                if !is_domain_name(host) {
                    return Err(format!("mx pattern {value:?} is not a valid host name"));
                }
                if !mx_patterns.contains(&pattern) {
                    mx_patterns.push(pattern);
                }
            }
            "max_age" => {
                if max_age.is_some() {
                    return Err("duplicate max_age: in MTA-STS policy".into());
                }
                max_age = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| format!("max_age {value:?} is not a non-negative integer"))?,
                );
            }
            other => warnings.push(format!("unknown MTA-STS policy field {other:?} ignored")),
        }
    }
    if !version_ok {
        return Err("MTA-STS policy without version: STSv1".into());
    }
    let mode = mode.ok_or("MTA-STS policy without mode:")?;
    let mut max_age_secs = max_age.ok_or("MTA-STS policy without max_age:")?;
    if max_age_secs > MAX_MTA_STS_MAX_AGE {
        warnings.push(format!(
            "max_age {max_age_secs} exceeds the RFC 8461 maximum; clamped to {MAX_MTA_STS_MAX_AGE}"
        ));
        max_age_secs = MAX_MTA_STS_MAX_AGE;
    }
    if mode != MtaStsMode::None && mx_patterns.is_empty() {
        warnings.push(
            "policy mode is not none but lists no mx: hosts; every MX would fail validation".into(),
        );
    }
    Ok(MtaStsPolicy {
        mode,
        mx_patterns,
        max_age_secs,
        warnings,
    })
}

/// Does `mx_host` match any pattern in the policy?
/// `*.example.com` matches exactly one left-most label.
pub fn mta_sts_mx_matches(policy: &MtaStsPolicy, mx_host: &str) -> bool {
    let host = mx_host.trim().trim_end_matches('.').to_ascii_lowercase();
    policy.mx_patterns.iter().any(|pattern| {
        if let Some(suffix) = pattern.strip_prefix("*.") {
            match host.strip_suffix(suffix) {
                Some(prefix) => {
                    let label = prefix.strip_suffix('.').unwrap_or(prefix);
                    !label.is_empty() && !label.contains('.')
                }
                None => false,
            }
        } else {
            host == *pattern
        }
    })
}

/// Send-side decision for one MX under a (caller-fetched,
/// caller-cached) policy. Planning only: applying it —
/// STARTTLS, certificate validation, refusing delivery —
/// is the transport layer's job, and `tls_ok` must come
/// from a real validated TLS session, never assumed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MtaStsDecision {
    /// No applicable policy; opportunistic TLS as usual.
    NoPolicy { reason: String },
    /// MX matches and TLS validated: deliver over TLS.
    DeliverTls,
    /// Validation failed under testing mode: deliver, but
    /// the failure belongs in a TLS-RPT report.
    DeliverAndReport { reason: String },
    /// Validation failed under enforce mode: do not deliver
    /// to this MX (try the next MX / defer).
    Refuse { reason: String },
}

pub fn plan_mta_sts_delivery(
    policy: Option<&MtaStsPolicy>,
    mx_host: &str,
    tls_validated: bool,
) -> MtaStsDecision {
    let Some(policy) = policy else {
        return MtaStsDecision::NoPolicy {
            reason: "no MTA-STS policy known for the recipient domain".into(),
        };
    };
    if policy.mode == MtaStsMode::None {
        return MtaStsDecision::NoPolicy {
            reason: "recipient domain publishes MTA-STS mode: none".into(),
        };
    }
    let failure = if !mta_sts_mx_matches(policy, mx_host) {
        Some(format!(
            "MX host {mx_host} does not match the MTA-STS policy mx: patterns"
        ))
    } else if !tls_validated {
        Some(format!(
            "TLS to {mx_host} was not validated (STARTTLS/certificate) under MTA-STS"
        ))
    } else {
        None
    };
    match (failure, policy.mode) {
        (None, _) => MtaStsDecision::DeliverTls,
        (Some(reason), MtaStsMode::Testing) => MtaStsDecision::DeliverAndReport { reason },
        (Some(reason), _) => MtaStsDecision::Refuse { reason },
    }
}

/// The well-known policy URL for a domain (for display /
/// caller fetch; this module never fetches it).
pub fn mta_sts_policy_url(domain: &str) -> Option<String> {
    let domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    is_domain_name(&domain).then(|| format!("https://mta-sts.{domain}/.well-known/mta-sts.txt"))
}

// --------------------------------------------------------------- TLS-RPT

/// A parsed TLS-RPT TXT record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TlsRptRecord {
    /// Validated `rua` endpoints (`mailto:` or `https:`),
    /// in published order, de-duplicated.
    pub endpoints: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn parse_tls_rpt_record(text: &str) -> Result<TlsRptRecord, String> {
    let tags = parse_tag_list(text)?;
    match tag(&tags, "v") {
        Some(v) if v.eq_ignore_ascii_case("TLSRPTv1") => {}
        Some(v) => return Err(format!("unsupported TLS-RPT version {v:?}")),
        None => return Err("TLS-RPT record without v=TLSRPTv1".into()),
    }
    let rua = tag(&tags, "rua").ok_or("TLS-RPT record without rua=")?;
    let mut endpoints: Vec<String> = Vec::new();
    let mut warnings = Vec::new();
    for raw in rua.split(',') {
        let endpoint = raw.trim();
        if endpoint.is_empty() {
            continue;
        }
        if endpoints.len() >= MAX_TLS_RPT_ENDPOINTS {
            return Err(format!(
                "more than {MAX_TLS_RPT_ENDPOINTS} rua endpoints; refusing record"
            ));
        }
        let valid = if let Some(addr) = endpoint.strip_prefix("mailto:") {
            // One plain address, no query tricks beyond a
            // subject we simply ignore for validity.
            let addr = addr.split('?').next().unwrap_or("");
            match addr.rsplit_once('@') {
                Some((local, domain)) => {
                    !local.is_empty()
                        && !local.contains(char::is_whitespace)
                        && is_domain_name(domain)
                }
                None => false,
            }
        } else {
            is_https_url(endpoint)
        };
        if !valid {
            warnings.push(format!(
                "rua endpoint {endpoint:?} is not a valid mailto:/https: URI; ignored"
            ));
            continue;
        }
        if !endpoints.iter().any(|e| e == endpoint) {
            endpoints.push(endpoint.to_string());
        }
    }
    if endpoints.is_empty() {
        return Err("TLS-RPT record has no usable rua endpoint".into());
    }
    for (name, _) in &tags {
        if !matches!(name.as_str(), "v" | "rua") {
            warnings.push(format!("unknown TLS-RPT tag {name:?} ignored"));
        }
    }
    Ok(TlsRptRecord {
        endpoints,
        warnings,
    })
}

/// Bounded summary of one inbound TLS-RPT JSON report
/// (RFC 8460 §4.4). Counts only: per-session failure detail
/// stays in the original report, which the caller keeps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TlsRptSummary {
    pub organization_name: Option<String>,
    pub report_id: Option<String>,
    /// Policy domains covered by the report's policies.
    pub policy_domains: Vec<String>,
    pub successful_sessions: u64,
    pub failed_sessions: u64,
    /// Failure `result-type` values seen (de-duplicated,
    /// capped), e.g. `certificate-expired`, `starttls-not-supported`.
    pub failure_types: Vec<String>,
}

/// Extract `"key": "value"` string fields (first occurrence
/// per call site is handled by scanning). Intentionally a
/// small bounded extractor, not a general JSON parser:
/// reports are machine-generated with a fixed schema, and
/// anything it cannot read is simply absent from the summary
/// rather than guessed.
fn json_string_fields(text: &str, key: &str, cap: usize) -> Vec<String> {
    let needle = format!("\"{key}\"");
    let mut out = Vec::new();
    let mut rest = text;
    while out.len() < cap {
        let Some(pos) = rest.find(&needle) else { break };
        rest = &rest[pos + needle.len()..];
        let Some(colon) = rest.find(':') else { break };
        // Only accept a colon before the next key/comma run
        // gets long: schema fields are `"key": "value"`.
        if colon > 8 {
            continue;
        }
        rest = rest[colon + 1..].trim_start();
        let Some(stripped) = rest.strip_prefix('"') else {
            continue;
        };
        let mut value = String::new();
        let mut closed = false;
        let mut consumed = stripped.len();
        let mut iter = stripped.char_indices().peekable();
        while let Some((idx, c)) = iter.next() {
            match c {
                '"' => {
                    closed = true;
                    consumed = idx + 1;
                    break;
                }
                '\\' => match iter.next() {
                    Some((_, 'n')) => value.push('\n'),
                    Some((_, 't')) => value.push('\t'),
                    Some((_, other)) => value.push(other),
                    None => break,
                },
                c if (c as u32) < 0x20 => break,
                c => value.push(c),
            }
            if value.len() > 512 {
                break;
            }
        }
        if closed && !value.is_empty() {
            out.push(value);
        }
        rest = &stripped[consumed.min(stripped.len())..];
    }
    out
}

fn json_u64_fields(text: &str, key: &str, cap: usize) -> Vec<u64> {
    let needle = format!("\"{key}\"");
    let mut out = Vec::new();
    let mut rest = text;
    while out.len() < cap {
        let Some(pos) = rest.find(&needle) else { break };
        rest = &rest[pos + needle.len()..];
        let Some(colon) = rest.find(':') else { break };
        if colon > 8 {
            continue;
        }
        let digits: String = rest[colon + 1..]
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(n) = digits.parse::<u64>() {
            out.push(n);
        }
        rest = &rest[colon + 1..];
    }
    out
}

pub fn summarize_tls_rpt_report(text: &str) -> Result<TlsRptSummary, String> {
    check_size(text)?;
    if !text.trim_start().starts_with('{') {
        return Err("TLS-RPT report is not a JSON object".into());
    }
    let mut summary = TlsRptSummary {
        organization_name: json_string_fields(text, "organization-name", 1)
            .into_iter()
            .next(),
        report_id: json_string_fields(text, "report-id", 1).into_iter().next(),
        ..Default::default()
    };
    for domain in json_string_fields(text, "policy-domain", 32) {
        let domain = domain.to_ascii_lowercase();
        if is_domain_name(&domain) && !summary.policy_domains.contains(&domain) {
            summary.policy_domains.push(domain);
        }
    }
    summary.successful_sessions = json_u64_fields(text, "total-successful-session-count", 64)
        .into_iter()
        .fold(0u64, u64::saturating_add);
    summary.failed_sessions = json_u64_fields(text, "total-failure-session-count", 64)
        .into_iter()
        .fold(0u64, u64::saturating_add);
    for kind in json_string_fields(text, "result-type", 64) {
        if summary.failure_types.len() >= 16 {
            break;
        }
        if !summary.failure_types.contains(&kind) {
            summary.failure_types.push(kind);
        }
    }
    if summary.report_id.is_none() && summary.policy_domains.is_empty() {
        return Err(
            "TLS-RPT report carries neither report-id nor policy-domain; not summarizing".into(),
        );
    }
    Ok(summary)
}

// ------------------------------------------------------- posture planning

/// One-line-per-mechanism posture for a domain, from
/// caller-supplied record texts (`None` = not published /
/// not fetched; the summary says which mechanisms are
/// missing rather than guessing). For settings/diagnostics
/// UI; makes no network calls and changes nothing.
pub fn trust_posture_lines(
    domain: &str,
    bimi_txt: Option<&str>,
    mta_sts_txt: Option<&str>,
    mta_sts_policy: Option<&str>,
    tls_rpt_txt: Option<&str>,
) -> Vec<String> {
    let mut lines = vec![format!(
        "Mail trust posture for {domain} (records as supplied; nothing fetched)"
    )];
    match bimi_txt.map(parse_bimi_record) {
        None => lines.push("BIMI: no record supplied".into()),
        Some(Ok(rec)) if rec.asserts_no_logo => {
            lines.push("BIMI: published, explicitly asserts no logo".into())
        }
        Some(Ok(rec)) => lines.push(format!(
            "BIMI: logo {}, VMC {}",
            rec.logo_url.as_deref().unwrap_or("missing/unusable"),
            if rec.authority_url.is_some() {
                "present"
            } else {
                "absent"
            }
        )),
        Some(Err(e)) => lines.push(format!("BIMI: record invalid: {e}")),
    }
    match (
        mta_sts_txt.map(parse_mta_sts_txt),
        mta_sts_policy.map(parse_mta_sts_policy),
    ) {
        (None, _) => lines.push("MTA-STS: no TXT record supplied".into()),
        (Some(Err(e)), _) => lines.push(format!("MTA-STS: TXT record invalid: {e}")),
        (Some(Ok(txt)), None) => lines.push(format!(
            "MTA-STS: TXT id {} published; policy file not supplied (fetch {} to evaluate)",
            txt.id,
            mta_sts_policy_url(domain).unwrap_or_else(|| "the well-known policy URL".into())
        )),
        (Some(Ok(txt)), Some(Ok(policy))) => lines.push(format!(
            "MTA-STS: id {}, mode {}, {} mx pattern(s), max_age {}s",
            txt.id,
            policy.mode.as_str(),
            policy.mx_patterns.len(),
            policy.max_age_secs
        )),
        (Some(Ok(_)), Some(Err(e))) => lines.push(format!("MTA-STS: policy file invalid: {e}")),
    }
    match tls_rpt_txt.map(parse_tls_rpt_record) {
        None => lines.push("TLS-RPT: no record supplied; TLS failures go unreported".into()),
        Some(Ok(rec)) => lines.push(format!(
            "TLS-RPT: reports go to {}",
            rec.endpoints.join(", ")
        )),
        Some(Err(e)) => lines.push(format!("TLS-RPT: record invalid: {e}")),
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bimi_parse_and_display_gates() {
        let rec = parse_bimi_record(
            "v=BIMI1; l=https://example.com/logo.svg; a=https://example.com/vmc.pem",
        )
        .unwrap();
        assert_eq!(
            rec.logo_url.as_deref(),
            Some("https://example.com/logo.svg")
        );
        assert!(rec.authority_url.is_some());
        assert!(matches!(
            plan_bimi_display(Some(&rec), Some("reject"), true),
            BimiDisplayPlan::Show { has_vmc: true, .. }
        ));
        // Every gate hides: no DMARC pass, p=none, no record,
        // explicit no-logo.
        for plan in [
            plan_bimi_display(Some(&rec), Some("reject"), false),
            plan_bimi_display(Some(&rec), Some("none"), true),
            plan_bimi_display(Some(&rec), None, true),
            plan_bimi_display(None, Some("reject"), true),
        ] {
            assert!(matches!(plan, BimiDisplayPlan::Hide { .. }), "{plan:?}");
        }
        let no_logo = parse_bimi_record("v=BIMI1; l=").unwrap();
        assert!(no_logo.asserts_no_logo);
        assert!(matches!(
            plan_bimi_display(Some(&no_logo), Some("reject"), true),
            BimiDisplayPlan::Hide { .. }
        ));
        // http logo is dropped with a warning; bad version errors.
        let http = parse_bimi_record("v=BIMI1; l=http://example.com/logo.svg").unwrap();
        assert!(http.logo_url.is_none() && !http.warnings.is_empty());
        assert!(parse_bimi_record("v=BIMI2; l=https://example.com/l.svg").is_err());
        assert!(parse_bimi_record("l=https://example.com/l.svg").is_err());
        assert!(parse_bimi_record("v=BIMI1; v=BIMI1").is_err());
    }

    #[test]
    fn mta_sts_parse_match_and_decide() {
        assert_eq!(
            parse_mta_sts_txt("v=STSv1; id=2026121801").unwrap().id,
            "2026121801"
        );
        assert!(parse_mta_sts_txt("v=STSv1; id=has-dash").is_err());
        assert!(parse_mta_sts_txt("v=STSv1").is_err());
        let policy = parse_mta_sts_policy(
            "version: STSv1\nmode: enforce\nmx: mail.example.com\nmx: *.example.net\nmax_age: 604800\n",
        )
        .unwrap();
        assert_eq!(policy.mode, MtaStsMode::Enforce);
        assert!(mta_sts_mx_matches(&policy, "MAIL.example.com."));
        assert!(mta_sts_mx_matches(&policy, "mx1.example.net"));
        assert!(!mta_sts_mx_matches(&policy, "a.b.example.net"));
        assert!(!mta_sts_mx_matches(&policy, "example.net"));
        assert_eq!(
            plan_mta_sts_delivery(Some(&policy), "mail.example.com", true),
            MtaStsDecision::DeliverTls
        );
        assert!(matches!(
            plan_mta_sts_delivery(Some(&policy), "mail.example.com", false),
            MtaStsDecision::Refuse { .. }
        ));
        assert!(matches!(
            plan_mta_sts_delivery(Some(&policy), "other.example.org", true),
            MtaStsDecision::Refuse { .. }
        ));
        let testing = parse_mta_sts_policy(
            "version: STSv1\nmode: testing\nmx: mail.example.com\nmax_age: 99999999\n",
        )
        .unwrap();
        assert_eq!(testing.max_age_secs, MAX_MTA_STS_MAX_AGE);
        assert!(matches!(
            plan_mta_sts_delivery(Some(&testing), "mail.example.com", false),
            MtaStsDecision::DeliverAndReport { .. }
        ));
        assert!(matches!(
            plan_mta_sts_delivery(None, "mail.example.com", false),
            MtaStsDecision::NoPolicy { .. }
        ));
        assert_eq!(
            mta_sts_policy_url("Example.COM").as_deref(),
            Some("https://mta-sts.example.com/.well-known/mta-sts.txt")
        );
        assert!(mta_sts_policy_url("not a domain").is_none());
        assert!(parse_mta_sts_policy("mode: enforce\nmax_age: 1\n").is_err());
        assert!(parse_mta_sts_policy(
            "version: STSv1\nmode: enforce\nmx: *mail.example.com\nmax_age: 1\n"
        )
        .is_err());
    }

    #[test]
    fn tls_rpt_record_and_report_summary() {
        let rec = parse_tls_rpt_record(
            "v=TLSRPTv1; rua=mailto:tls-reports@example.com, https://example.com/tlsrpt, mailto:tls-reports@example.com",
        )
        .unwrap();
        assert_eq!(rec.endpoints.len(), 2);
        let bad = parse_tls_rpt_record("v=TLSRPTv1; rua=ftp://example.com/x").unwrap_err();
        assert!(bad.contains("no usable"), "{bad}");
        assert!(parse_tls_rpt_record("v=TLSRPTv1").is_err());
        let report = r#"{
          "organization-name": "Example Sender",
          "date-range": {"start-datetime": "2026-12-17T00:00:00Z",
                         "end-datetime": "2026-12-18T00:00:00Z"},
          "contact-info": "smtp-tls-reporting@example.net",
          "report-id": "2026-12-18-example",
          "policies": [{
            "policy": {"policy-type": "sts", "policy-domain": "example.com",
                       "mx-host": ["mail.example.com"]},
            "summary": {"total-successful-session-count": 120,
                        "total-failure-session-count": 3},
            "failure-details": [
              {"result-type": "certificate-expired", "failed-session-count": 2},
              {"result-type": "starttls-not-supported", "failed-session-count": 1},
              {"result-type": "certificate-expired", "failed-session-count": 1}
            ]
          }]
        }"#;
        let summary = summarize_tls_rpt_report(report).unwrap();
        assert_eq!(summary.organization_name.as_deref(), Some("Example Sender"));
        assert_eq!(summary.policy_domains, vec!["example.com".to_string()]);
        assert_eq!(summary.successful_sessions, 120);
        assert_eq!(summary.failed_sessions, 3);
        assert_eq!(
            summary.failure_types,
            vec![
                "certificate-expired".to_string(),
                "starttls-not-supported".to_string()
            ]
        );
        assert!(summarize_tls_rpt_report("not json").is_err());
        assert!(summarize_tls_rpt_report("{}").is_err());
    }

    #[test]
    fn posture_lines_are_honest_about_missing_records() {
        let lines = trust_posture_lines("example.com", None, None, None, None);
        assert_eq!(lines.len(), 4);
        assert!(lines[1].contains("no record supplied"));
        assert!(lines[3].contains("unreported"));
        let lines = trust_posture_lines(
            "example.com",
            Some("v=BIMI1; l=https://example.com/logo.svg"),
            Some("v=STSv1; id=abc123"),
            Some("version: STSv1\nmode: enforce\nmx: mail.example.com\nmax_age: 86400\n"),
            Some("v=TLSRPTv1; rua=mailto:tls@example.com"),
        );
        assert!(lines[1].contains("logo https://example.com/logo.svg"));
        assert!(lines[2].contains("mode enforce"));
        assert!(lines[3].contains("mailto:tls@example.com"));
    }
}
