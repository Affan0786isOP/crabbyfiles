//! Sender authentication trust surface (Leap-8): what the
//! receiving server recorded about SPF / DKIM / DMARC for an
//! incoming message, turned into one honest verdict the reading
//! pane can banner and agents can query.
//!
//! Sources, all already in the message headers (no network, no
//! DNS, no crypto of our own):
//! - `Authentication-Results` (RFC 8601): the receiving server's
//!   own verdicts. Only the *first* (topmost) header is trusted:
//!   each MTA prepends its own, so the topmost is the one added
//!   closest to us; anything below it could have been injected
//!   by the sender. The `authserv-id` is preserved so the user
//!   can see whose verdict this is.
//! - `Received-SPF` (RFC 7208): used only when the topmost
//!   `Authentication-Results` carries no `spf=` result.
//! - `DKIM-Signature` (RFC 6376): presence and signing domain
//!   (`d=`) only. We do **not** verify signatures ourselves and
//!   never claim to; a signature with no server verdict is
//!   reported as unverified, not as a pass.
//!
//! Alignment follows DMARC relaxed alignment (RFC 7489): the
//! authenticated domain must share an organizational domain
//! with the `From:` domain. The organizational domain is
//! approximated as the last two labels, extended to three for a
//! small built-in list of common two-level public suffixes
//! (`co.uk`, `com.au`, ...). That approximation is labelled in
//! the summary; a full public-suffix list is not bundled.
//!
//! A display-name spoof check runs alongside: a `From:` display
//! name that itself contains an e-mail address or a bare domain
//! different from the real sender domain (the classic
//! `"support@paypal.example" <x@evil.example>` trick) is a
//! warning even when DMARC passes for the real domain.

use crate::Address;

/// Largest header value considered; longer values are truncated
/// before parsing so a hostile header cannot make us scan
/// unbounded text.
pub const MAX_AUTH_HEADER_BYTES: usize = 8192;
/// Most method results kept from one header.
pub const MAX_AUTH_METHODS: usize = 16;
/// Most `DKIM-Signature` domains kept.
pub const MAX_DKIM_SIGNATURES: usize = 8;

/// One method's result token (RFC 8601 result keywords, plus
/// the SPF-only `softfail`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthResult {
    Pass,
    Fail,
    SoftFail,
    Neutral,
    None,
    TempError,
    PermError,
    Policy,
    /// A result keyword we do not model; kept honest rather
    /// than coerced into a known value.
    Other,
}

impl AuthResult {
    pub fn parse(token: &str) -> AuthResult {
        match token.trim().to_ascii_lowercase().as_str() {
            "pass" => AuthResult::Pass,
            "fail" => AuthResult::Fail,
            "softfail" => AuthResult::SoftFail,
            "neutral" => AuthResult::Neutral,
            "none" => AuthResult::None,
            "temperror" => AuthResult::TempError,
            "permerror" => AuthResult::PermError,
            "policy" => AuthResult::Policy,
            _ => AuthResult::Other,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            AuthResult::Pass => "pass",
            AuthResult::Fail => "fail",
            AuthResult::SoftFail => "softfail",
            AuthResult::Neutral => "neutral",
            AuthResult::None => "none",
            AuthResult::TempError => "temperror",
            AuthResult::PermError => "permerror",
            AuthResult::Policy => "policy",
            AuthResult::Other => "other",
        }
    }
}

/// One `method=result` entry from `Authentication-Results`
/// (or the synthesized SPF entry from `Received-SPF`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MethodOutcome {
    /// Lowercase method name: `spf`, `dkim`, `dmarc`, `arc`,
    /// `iprev`, `auth`, ...
    pub method: String,
    pub result: AuthResult,
    /// Domain the result is about, when the header says so:
    /// `header.d` for DKIM, the domain of `smtp.mailfrom` for
    /// SPF, `header.from` for DMARC. Lowercase, sanitized.
    pub domain: Option<String>,
    /// Full identity when present (`smtp.mailfrom`,
    /// `header.i`), sanitized; never a secret.
    pub identity: Option<String>,
}

/// The one verdict shown to the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthVerdict {
    /// DMARC passed, or an aligned SPF/DKIM pass stands.
    Verified,
    /// Something is off (misalignment, softfail, display-name
    /// spoof shape, DKIM failure) but nothing proves forgery.
    Caution,
    /// DMARC failed, or SPF failed with no aligned pass.
    Failed,
    /// Headers were present but carried no usable verdict, or
    /// only an unverified DKIM signature.
    Unknown,
}

impl AuthVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            AuthVerdict::Verified => "verified",
            AuthVerdict::Caution => "caution",
            AuthVerdict::Failed => "failed",
            AuthVerdict::Unknown => "unknown",
        }
    }

    pub fn parse(token: &str) -> Option<AuthVerdict> {
        match token {
            "verified" => Some(AuthVerdict::Verified),
            "caution" => Some(AuthVerdict::Caution),
            "failed" => Some(AuthVerdict::Failed),
            "unknown" => Some(AuthVerdict::Unknown),
            _ => None,
        }
    }

    /// i18n key for the short label.
    pub fn label_key(self) -> &'static str {
        match self {
            AuthVerdict::Verified => "auth_verified",
            AuthVerdict::Caution => "auth_caution",
            AuthVerdict::Failed => "auth_failed",
            AuthVerdict::Unknown => "auth_unknown",
        }
    }

    /// i18n key for the reading-pane banner, when one is owed.
    /// Verified/unknown mail gets no banner (no alarm fatigue).
    pub fn banner_key(self) -> Option<&'static str> {
        match self {
            AuthVerdict::Failed => Some("auth_banner_failed"),
            AuthVerdict::Caution => Some("auth_banner_caution"),
            AuthVerdict::Verified | AuthVerdict::Unknown => None,
        }
    }
}

/// Why the verdict came out as it did; stable codes so the UI
/// and agents can localize/explain without parsing prose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthReason {
    DmarcPass,
    DmarcFail,
    DkimAlignedPass,
    SpfAlignedPass,
    SpfFail,
    DkimFail,
    /// A method passed, but for a domain that does not align
    /// with `From:` (mailing lists and forwarders do this).
    MisalignedPass,
    /// SPF/DKIM/DMARC present but neutral/none/softfail/error.
    Inconclusive,
    /// A DKIM signature exists but no server verdict does.
    SignatureUnverified,
    /// Display name embeds a different address/domain.
    DisplayNameMismatch,
    /// `Reply-To:` domain differs from `From:` (informational;
    /// never changes the verdict on its own).
    ReplyToDiffers,
    /// Auth headers existed but none parsed into a verdict.
    Unparseable,
}

impl AuthReason {
    pub fn as_str(self) -> &'static str {
        match self {
            AuthReason::DmarcPass => "dmarc-pass",
            AuthReason::DmarcFail => "dmarc-fail",
            AuthReason::DkimAlignedPass => "dkim-aligned-pass",
            AuthReason::SpfAlignedPass => "spf-aligned-pass",
            AuthReason::SpfFail => "spf-fail",
            AuthReason::DkimFail => "dkim-fail",
            AuthReason::MisalignedPass => "misaligned-pass",
            AuthReason::Inconclusive => "inconclusive",
            AuthReason::SignatureUnverified => "signature-unverified",
            AuthReason::DisplayNameMismatch => "display-name-mismatch",
            AuthReason::ReplyToDiffers => "reply-to-differs",
            AuthReason::Unparseable => "unparseable",
        }
    }

    pub fn parse(token: &str) -> Option<AuthReason> {
        Some(match token {
            "dmarc-pass" => AuthReason::DmarcPass,
            "dmarc-fail" => AuthReason::DmarcFail,
            "dkim-aligned-pass" => AuthReason::DkimAlignedPass,
            "spf-aligned-pass" => AuthReason::SpfAlignedPass,
            "spf-fail" => AuthReason::SpfFail,
            "dkim-fail" => AuthReason::DkimFail,
            "misaligned-pass" => AuthReason::MisalignedPass,
            "inconclusive" => AuthReason::Inconclusive,
            "signature-unverified" => AuthReason::SignatureUnverified,
            "display-name-mismatch" => AuthReason::DisplayNameMismatch,
            "reply-to-differs" => AuthReason::ReplyToDiffers,
            "unparseable" => AuthReason::Unparseable,
            _ => return None,
        })
    }
}

/// Everything recorded about one message's sender
/// authentication. Stored on the message (see
/// [`SenderAuthentication::to_store_string`]); `None` on a
/// message means no auth headers were present at import time
/// (local/demo/older-store mail), which is not a failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SenderAuthentication {
    pub verdict: AuthVerdict,
    /// `authserv-id` of the trusted (topmost) header.
    pub authserv_id: Option<String>,
    /// Lowercase domain of the `From:` address.
    pub from_domain: String,
    pub spf: Option<MethodOutcome>,
    pub dkim: Vec<MethodOutcome>,
    pub dmarc: Option<MethodOutcome>,
    /// Other methods (`arc`, `iprev`, `auth`, ...) as recorded.
    pub other_methods: Vec<MethodOutcome>,
    /// Signing domains from `DKIM-Signature: d=` (presence
    /// only; not a verification claim).
    pub dkim_signature_domains: Vec<String>,
    pub display_name_warning: bool,
    pub reply_to_domain: Option<String>,
    pub reasons: Vec<AuthReason>,
}

impl SenderAuthentication {
    /// One-line English detail for the reading pane / agents,
    /// e.g. `SPF pass (example.com), DKIM pass (example.com),
    /// DMARC pass - recorded by mx.example.com`. Chrome labels
    /// are localized via i18n; this detail line stays English
    /// like other sync/status detail.
    pub fn summary_line(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let mut push = |o: &MethodOutcome| {
            let label = o.method.to_ascii_uppercase();
            match &o.domain {
                Some(d) => parts.push(format!("{label} {} ({d})", o.result.as_str())),
                None => parts.push(format!("{label} {}", o.result.as_str())),
            }
        };
        if let Some(o) = &self.spf {
            push(o);
        }
        for o in &self.dkim {
            push(o);
        }
        if let Some(o) = &self.dmarc {
            push(o);
        }
        for o in &self.other_methods {
            push(o);
        }
        if parts.is_empty() && !self.dkim_signature_domains.is_empty() {
            parts.push(format!(
                "DKIM signature present ({}) - not verified by Crabby Mail",
                self.dkim_signature_domains.join(", ")
            ));
        }
        if self.display_name_warning {
            parts.push("display name names a different address/domain".to_string());
        }
        let mut line = if parts.is_empty() {
            "no usable authentication results".to_string()
        } else {
            parts.join(", ")
        };
        if let Some(id) = &self.authserv_id {
            line.push_str(&format!(" - recorded by {id}"));
        }
        line
    }

    /// Compact versioned store form. Every field was sanitized
    /// at parse time to exclude the delimiters used here.
    pub fn to_store_string(&self) -> String {
        let outcome = |o: &MethodOutcome| {
            format!(
                "{}:{}:{}:{}",
                o.method,
                o.result.as_str(),
                o.domain.as_deref().unwrap_or(""),
                o.identity.as_deref().unwrap_or("")
            )
        };
        let list = |v: &[MethodOutcome]| v.iter().map(outcome).collect::<Vec<_>>().join(",");
        format!(
            "v1|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.verdict.as_str(),
            self.authserv_id.as_deref().unwrap_or(""),
            self.from_domain,
            self.spf.as_ref().map(outcome).unwrap_or_default(),
            list(&self.dkim),
            self.dmarc.as_ref().map(outcome).unwrap_or_default(),
            list(&self.other_methods),
            self.dkim_signature_domains.join(","),
            if self.display_name_warning { "1" } else { "0" },
            self.reply_to_domain.as_deref().unwrap_or(""),
            self.reasons
                .iter()
                .map(|r| r.as_str())
                .collect::<Vec<_>>()
                .join(","),
        )
    }

    pub fn from_store_string(raw: &str) -> Option<SenderAuthentication> {
        let fields: Vec<&str> = raw.split('|').collect();
        if fields.len() != 12 || fields[0] != "v1" {
            return None;
        }
        let outcome = |s: &str| -> Option<MethodOutcome> {
            if s.is_empty() {
                return None;
            }
            let p: Vec<&str> = s.split(':').collect();
            if p.len() != 4 || p[0].is_empty() {
                return None;
            }
            Some(MethodOutcome {
                method: sanitize_token(p[0])?,
                result: AuthResult::parse(p[1]),
                domain: sanitize_domain(p[2]),
                identity: sanitize_identity(p[3]),
            })
        };
        let list = |s: &str| -> Vec<MethodOutcome> {
            if s.is_empty() {
                return Vec::new();
            }
            s.split(',')
                .filter_map(outcome)
                .take(MAX_AUTH_METHODS)
                .collect()
        };
        Some(SenderAuthentication {
            verdict: AuthVerdict::parse(fields[1])?,
            authserv_id: sanitize_token(fields[2]),
            from_domain: sanitize_domain(fields[3]).unwrap_or_default(),
            spf: outcome(fields[4]),
            dkim: list(fields[5]),
            dmarc: outcome(fields[6]),
            other_methods: list(fields[7]),
            dkim_signature_domains: fields[8]
                .split(',')
                .filter_map(sanitize_domain)
                .take(MAX_DKIM_SIGNATURES)
                .collect(),
            display_name_warning: fields[9] == "1",
            reply_to_domain: sanitize_domain(fields[10]),
            reasons: fields[11]
                .split(',')
                .filter_map(AuthReason::parse)
                .collect(),
        })
    }
}

/// Lowercase domain part of an address, if it has one.
pub fn domain_of(email: &str) -> Option<String> {
    let (_, domain) = email.rsplit_once('@')?;
    sanitize_domain(domain)
}

/// Keep only domain-safe characters; `None` when nothing
/// domain-like remains. Also the store-string safety gate:
/// delimiters (`|`, `,`, `:`) can never survive this.
fn sanitize_domain(raw: &str) -> Option<String> {
    let d: String = raw
        .trim()
        .trim_matches(|c| c == '<' || c == '>' || c == '"' || c == '\'')
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
        .take(253)
        .collect();
    let d = d.trim_matches('.').to_string();
    if d.is_empty() || !d.contains('.') && d != "localhost" {
        // A bare label can still be a real internal domain;
        // keep it only if it is a plausible single label.
        if d.is_empty() {
            return None;
        }
    }
    Some(d)
}

fn sanitize_token(raw: &str) -> Option<String> {
    let t: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '/'))
        .take(128)
        .collect();
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

fn sanitize_identity(raw: &str) -> Option<String> {
    let t: String = raw
        .trim()
        .trim_matches(|c| c == '<' || c == '>' || c == '"')
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@' | '+' | '='))
        .take(254)
        .collect();
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

/// Common two-level public suffixes, so relaxed alignment does
/// not treat `a.example.co.uk` and `b.other.co.uk` as aligned.
/// Deliberately small and labelled an approximation; the full
/// public-suffix list is not bundled.
const TWO_LEVEL_SUFFIXES: &[&str] = &[
    "ac.uk", "co.uk", "gov.uk", "org.uk", "com.au", "net.au", "org.au", "co.nz", "org.nz",
    "com.br", "com.cn", "com.tw", "co.jp", "co.kr", "co.in", "com.mx", "com.ar", "co.za", "com.sg",
    "com.hk", "com.pl", "com.tr",
];

/// Organizational domain approximation (see module docs).
pub fn organizational_domain(domain: &str) -> String {
    let labels: Vec<&str> = domain
        .trim_matches('.')
        .split('.')
        .filter(|l| !l.is_empty())
        .collect();
    if labels.len() <= 2 {
        return labels.join(".");
    }
    let last_two = labels[labels.len() - 2..].join(".");
    if TWO_LEVEL_SUFFIXES.contains(&last_two.as_str()) && labels.len() >= 3 {
        labels[labels.len() - 3..].join(".")
    } else {
        last_two
    }
}

/// DMARC relaxed alignment between two domains.
pub fn domains_aligned(a: &str, b: &str) -> bool {
    !a.is_empty()
        && !b.is_empty()
        && organizational_domain(&a.to_ascii_lowercase())
            == organizational_domain(&b.to_ascii_lowercase())
}

/// Strip RFC 5322 comments (nested, backslash-escaped) outside
/// quoted strings, replacing each with a space.
fn strip_comments(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    let mut depth = 0usize;
    let mut in_quote = false;
    while let Some(c) = chars.next() {
        if depth > 0 {
            match c {
                '\\' => {
                    chars.next();
                }
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => {
                in_quote = !in_quote;
                out.push(c);
            }
            '\\' if in_quote => {
                out.push(c);
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            '(' if !in_quote => {
                depth = 1;
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    out
}

/// Split on `sep` outside quoted strings.
fn split_outside_quotes(value: &str, sep: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_quote = false;
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                in_quote = !in_quote;
                cur.push(c);
            }
            '\\' if in_quote => {
                cur.push(c);
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c if c == sep && !in_quote => {
                parts.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    parts
}

fn unquote(value: &str) -> String {
    let v = value.trim();
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        let mut out = String::new();
        let mut chars = v[1..v.len() - 1].chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else {
                out.push(c);
            }
        }
        out
    } else {
        v.to_string()
    }
}

/// Parse one `Authentication-Results` value into its
/// authserv-id and method outcomes. `None` when the value has
/// no authserv-id segment at all.
pub fn parse_authentication_results(value: &str) -> Option<(Option<String>, Vec<MethodOutcome>)> {
    let bounded: String = value.chars().take(MAX_AUTH_HEADER_BYTES).collect();
    let cleaned = strip_comments(&bounded);
    let segments = split_outside_quotes(&cleaned, ';');
    let first = segments.first()?.trim();
    if first.is_empty() {
        return None;
    }
    // authserv-id may carry a version number: `mx.example 1`.
    let authserv_id = sanitize_token(first.split_whitespace().next().unwrap_or(""));
    let mut outcomes = Vec::new();
    for segment in segments.iter().skip(1) {
        if outcomes.len() >= MAX_AUTH_METHODS {
            break;
        }
        let segment = segment.trim();
        if segment.is_empty() || segment.eq_ignore_ascii_case("none") {
            continue;
        }
        // `method=result props...` ; method may carry a
        // version (`dkim/1=pass` in old drafts).
        let mut tokens = segment.split_whitespace();
        let Some(head) = tokens.next() else { continue };
        let Some((method_raw, result_raw)) = head.split_once('=') else {
            continue;
        };
        let method = method_raw
            .split('/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if method.is_empty()
            || !method
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            continue;
        }
        let mut domain = None;
        let mut identity = None;
        for prop in tokens {
            let Some((key, val)) = prop.split_once('=') else {
                continue;
            };
            let val = unquote(val);
            match (method.as_str(), key.to_ascii_lowercase().as_str()) {
                ("dkim", "header.d") => domain = sanitize_domain(&val),
                ("dkim", "header.i") => {
                    identity = sanitize_identity(&val);
                    if domain.is_none() {
                        domain = domain_of(&val);
                    }
                }
                ("spf", "smtp.mailfrom") => {
                    identity = sanitize_identity(&val);
                    domain = domain_of(&val).or_else(|| sanitize_domain(&val));
                }
                ("spf", "smtp.helo") => {
                    if domain.is_none() {
                        domain = sanitize_domain(&val);
                    }
                }
                ("dmarc", "header.from") => {
                    domain = sanitize_domain(&val).or_else(|| domain_of(&val));
                }
                (_, "header.from") => {
                    if domain.is_none() {
                        domain = sanitize_domain(&val).or_else(|| domain_of(&val));
                    }
                }
                _ => {}
            }
        }
        outcomes.push(MethodOutcome {
            method,
            result: AuthResult::parse(result_raw),
            domain,
            identity,
        });
    }
    Some((authserv_id, outcomes))
}

/// Parse a `Received-SPF` value (RFC 7208) into a synthesized
/// SPF outcome. The envelope sender domain comes from the
/// `envelope-from=` property when present.
pub fn parse_received_spf(value: &str) -> Option<MethodOutcome> {
    let bounded: String = value.chars().take(MAX_AUTH_HEADER_BYTES).collect();
    let cleaned = strip_comments(&bounded);
    let mut parts = cleaned.splitn(2, ';');
    let result_token = parts.next()?.trim().split_whitespace().next()?;
    if result_token.is_empty() {
        return None;
    }
    let mut identity = None;
    let mut domain = None;
    if let Some(props) = parts.next() {
        for prop in split_outside_quotes(props, ';') {
            if let Some((key, val)) = prop.trim().split_once('=') {
                if key.trim().eq_ignore_ascii_case("envelope-from") {
                    let val = unquote(val.trim());
                    identity = sanitize_identity(&val);
                    domain = domain_of(&val);
                }
            }
        }
    }
    Some(MethodOutcome {
        method: "spf".to_string(),
        result: AuthResult::parse(result_token),
        domain,
        identity,
    })
}

/// Signing domain (`d=`) of one `DKIM-Signature` value.
/// Presence only: this never verifies the signature.
pub fn parse_dkim_signature_domain(value: &str) -> Option<String> {
    let bounded: String = value.chars().take(MAX_AUTH_HEADER_BYTES).collect();
    for tag in split_outside_quotes(&strip_comments(&bounded), ';') {
        if let Some((key, val)) = tag.trim().split_once('=') {
            if key.trim().eq_ignore_ascii_case("d") {
                return sanitize_domain(&unquote(val.trim()));
            }
        }
    }
    None
}

/// True when the display name itself names a different
/// address/domain than the real sender: it contains an
/// e-mail-shaped token with another domain, or it is exactly
/// a bare domain different from the sender's.
pub fn display_name_mismatch(from: &Address) -> bool {
    let Some(name) = from.name.as_deref() else {
        return false;
    };
    let Some(from_domain) = domain_of(&from.email) else {
        return false;
    };
    let name = name.trim();
    // E-mail-shaped token inside the name.
    for token in name.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'')) {
        if let Some(d) = domain_of(token.trim_matches(|c| matches!(c, ',' | ';' | '(' | ')'))) {
            if token.contains('@') && !domains_aligned(&d, &from_domain) {
                return true;
            }
        }
    }
    // The whole name is a bare domain (`paypal.example`) that
    // is not the sender's domain.
    let bare = name.trim_matches(|c| matches!(c, '"' | '\'' | '<' | '>'));
    if !bare.contains(char::is_whitespace)
        && bare.contains('.')
        && bare
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        && sanitize_domain(bare).is_some_and(|d| !domains_aligned(&d, &from_domain))
    {
        return true;
    }
    false
}

/// Evaluate sender authentication for one incoming message.
///
/// `auth_results` are the raw `Authentication-Results` values
/// in header order; only the first (topmost, closest to us) is
/// trusted. Returns `None` when there is nothing to report at
/// all (no auth headers, no signature, no display-name
/// warning), so local/demo mail stays banner-free.
pub fn evaluate_sender_authentication(
    from: &Address,
    reply_to: Option<&Address>,
    auth_results: &[String],
    received_spf: Option<&str>,
    dkim_signatures: &[String],
) -> Option<SenderAuthentication> {
    let from_domain = domain_of(&from.email).unwrap_or_default();
    let display_warning = display_name_mismatch(from);
    let reply_to_domain = reply_to.and_then(|a| domain_of(&a.email));
    let reply_differs = reply_to_domain
        .as_deref()
        .is_some_and(|d| !from_domain.is_empty() && !domains_aligned(d, &from_domain));

    let mut authserv_id = None;
    let mut spf = None;
    let mut dkim = Vec::new();
    let mut dmarc = None;
    let mut other_methods = Vec::new();
    let mut saw_auth_header = false;

    if let Some(top) = auth_results.first() {
        saw_auth_header = true;
        if let Some((id, outcomes)) = parse_authentication_results(top) {
            authserv_id = id;
            for outcome in outcomes {
                match outcome.method.as_str() {
                    "spf" => {
                        if spf.is_none() {
                            spf = Some(outcome);
                        } else {
                            other_methods.push(outcome);
                        }
                    }
                    "dkim" => dkim.push(outcome),
                    "dmarc" => {
                        if dmarc.is_none() {
                            dmarc = Some(outcome);
                        } else {
                            other_methods.push(outcome);
                        }
                    }
                    _ => other_methods.push(outcome),
                }
            }
        }
    }
    if spf.is_none() {
        if let Some(raw) = received_spf {
            saw_auth_header = true;
            spf = parse_received_spf(raw);
        }
    }
    let mut dkim_signature_domains: Vec<String> = Vec::new();
    for sig in dkim_signatures.iter().take(MAX_DKIM_SIGNATURES) {
        if let Some(d) = parse_dkim_signature_domain(sig) {
            if !dkim_signature_domains.contains(&d) {
                dkim_signature_domains.push(d);
            }
        }
    }

    if !saw_auth_header && dkim_signature_domains.is_empty() && !display_warning {
        return None;
    }

    let aligned_pass = |o: &MethodOutcome| {
        o.result == AuthResult::Pass
            && o.domain
                .as_deref()
                .is_some_and(|d| domains_aligned(d, &from_domain))
    };
    let any_pass = |o: &MethodOutcome| o.result == AuthResult::Pass;

    let mut reasons: Vec<AuthReason> = Vec::new();
    let dkim_aligned = dkim.iter().any(aligned_pass);
    let spf_aligned = spf.as_ref().is_some_and(aligned_pass);
    let misaligned = dkim.iter().any(|o| any_pass(o) && !aligned_pass(o))
        || spf
            .as_ref()
            .is_some_and(|o| any_pass(o) && !aligned_pass(o));
    let spf_failed = spf.as_ref().is_some_and(|o| o.result == AuthResult::Fail);
    let dkim_failed = !dkim.is_empty() && dkim.iter().all(|o| o.result == AuthResult::Fail);

    let mut verdict = if dmarc.as_ref().is_some_and(|o| o.result == AuthResult::Pass) {
        reasons.push(AuthReason::DmarcPass);
        AuthVerdict::Verified
    } else if dmarc.as_ref().is_some_and(|o| o.result == AuthResult::Fail) {
        reasons.push(AuthReason::DmarcFail);
        AuthVerdict::Failed
    } else if dkim_aligned || spf_aligned {
        if dkim_aligned {
            reasons.push(AuthReason::DkimAlignedPass);
        }
        if spf_aligned {
            reasons.push(AuthReason::SpfAlignedPass);
        }
        AuthVerdict::Verified
    } else if spf_failed {
        reasons.push(AuthReason::SpfFail);
        if dkim_failed {
            reasons.push(AuthReason::DkimFail);
        }
        AuthVerdict::Failed
    } else if misaligned || dkim_failed {
        if misaligned {
            reasons.push(AuthReason::MisalignedPass);
        }
        if dkim_failed {
            reasons.push(AuthReason::DkimFail);
        }
        AuthVerdict::Caution
    } else if spf.is_some() || !dkim.is_empty() || dmarc.is_some() {
        reasons.push(AuthReason::Inconclusive);
        AuthVerdict::Caution
    } else if !dkim_signature_domains.is_empty() {
        reasons.push(AuthReason::SignatureUnverified);
        AuthVerdict::Unknown
    } else if saw_auth_header {
        reasons.push(AuthReason::Unparseable);
        AuthVerdict::Unknown
    } else {
        AuthVerdict::Unknown
    };

    if display_warning {
        reasons.push(AuthReason::DisplayNameMismatch);
        if verdict == AuthVerdict::Verified || verdict == AuthVerdict::Unknown {
            verdict = AuthVerdict::Caution;
        }
    }
    if reply_differs {
        reasons.push(AuthReason::ReplyToDiffers);
    }

    Some(SenderAuthentication {
        verdict,
        authserv_id,
        from_domain,
        spf,
        dkim,
        dmarc,
        other_methods,
        dkim_signature_domains,
        display_name_warning: display_warning,
        reply_to_domain,
        reasons,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(name: Option<&str>, email: &str) -> Address {
        Address::new(name, email)
    }

    fn eval(
        from: &Address,
        auth: &[&str],
        received_spf: Option<&str>,
        sigs: &[&str],
    ) -> Option<SenderAuthentication> {
        evaluate_sender_authentication(
            from,
            None,
            &auth.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            received_spf,
            &sigs.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        )
    }

    #[test]
    fn dmarc_pass_is_verified_with_authserv_and_domains() {
        let from = addr(Some("Example Bank"), "alerts@bank.example.com");
        let a = eval(
            &from,
            &[
                "mx.crabby.example; spf=pass smtp.mailfrom=bounce@bank.example.com; \
               dkim=pass header.d=bank.example.com header.i=@bank.example.com; \
               dmarc=pass header.from=bank.example.com",
            ],
            None,
            &[],
        )
        .unwrap();
        assert_eq!(a.verdict, AuthVerdict::Verified);
        assert_eq!(a.authserv_id.as_deref(), Some("mx.crabby.example"));
        assert_eq!(a.reasons, vec![AuthReason::DmarcPass]);
        assert_eq!(
            a.spf.as_ref().unwrap().domain.as_deref(),
            Some("bank.example.com")
        );
        assert!(a.summary_line().contains("DMARC pass"));
        assert!(a.summary_line().contains("recorded by mx.crabby.example"));
        assert_eq!(a.verdict.banner_key(), None);
    }

    #[test]
    fn dmarc_fail_is_failed_and_banners() {
        let from = addr(None, "alerts@bank.example.com");
        let a = eval(
            &from,
            &["mx.example; dmarc=fail header.from=bank.example.com; spf=fail smtp.mailfrom=x@evil.example.net"],
            None,
            &[],
        )
        .unwrap();
        assert_eq!(a.verdict, AuthVerdict::Failed);
        assert_eq!(a.verdict.banner_key(), Some("auth_banner_failed"));
        assert!(a.reasons.contains(&AuthReason::DmarcFail));
    }

    #[test]
    fn aligned_dkim_pass_without_dmarc_is_verified() {
        let from = addr(None, "news@mail.example.com");
        let a = eval(
            &from,
            &["mx.example; dkim=pass header.d=example.com"],
            None,
            &[],
        )
        .unwrap();
        assert_eq!(a.verdict, AuthVerdict::Verified);
        assert_eq!(a.reasons, vec![AuthReason::DkimAlignedPass]);
    }

    #[test]
    fn misaligned_pass_is_caution_not_failed() {
        // Mailing-list shape: DKIM passes for the list domain.
        let from = addr(None, "poster@example.com");
        let a = eval(
            &from,
            &["mx.example; dkim=pass header.d=lists.example.net; spf=pass smtp.mailfrom=list@lists.example.net"],
            None,
            &[],
        )
        .unwrap();
        assert_eq!(a.verdict, AuthVerdict::Caution);
        assert_eq!(a.reasons, vec![AuthReason::MisalignedPass]);
        assert_eq!(a.verdict.banner_key(), Some("auth_banner_caution"));
    }

    #[test]
    fn spf_fail_without_aligned_pass_is_failed() {
        let from = addr(None, "a@example.com");
        let a = eval(
            &from,
            &["mx.example; spf=fail smtp.mailfrom=a@example.com; dkim=none"],
            None,
            &[],
        )
        .unwrap();
        assert_eq!(a.verdict, AuthVerdict::Failed);
        assert!(a.reasons.contains(&AuthReason::SpfFail));
    }

    #[test]
    fn softfail_and_neutral_are_caution() {
        let from = addr(None, "a@example.com");
        for token in ["softfail", "neutral", "none", "temperror"] {
            let header = format!("mx.example; spf={token} smtp.mailfrom=a@example.com");
            let a = eval(&from, &[&header], None, &[]).unwrap();
            assert_eq!(a.verdict, AuthVerdict::Caution, "{token}");
            assert_eq!(a.reasons, vec![AuthReason::Inconclusive], "{token}");
        }
    }

    #[test]
    fn only_topmost_authentication_results_is_trusted() {
        // A sender-injected header below ours claims dmarc=pass;
        // the topmost (ours) says fail and must win.
        let from = addr(None, "a@bank.example.com");
        let a = eval(
            &from,
            &[
                "mx.ours.example; dmarc=fail header.from=bank.example.com",
                "mx.evil.example; dmarc=pass header.from=bank.example.com",
            ],
            None,
            &[],
        )
        .unwrap();
        assert_eq!(a.verdict, AuthVerdict::Failed);
        assert_eq!(a.authserv_id.as_deref(), Some("mx.ours.example"));
    }

    #[test]
    fn received_spf_fills_in_only_without_spf_result() {
        let from = addr(None, "a@example.com");
        let a = eval(
            &from,
            &["mx.example; dkim=none"],
            Some(
                "Pass (mx.example: domain of a@example.com designates 192.0.2.1) \
                  client-ip=192.0.2.1; envelope-from=a@example.com; helo=example.com;",
            ),
            &[],
        )
        .unwrap();
        assert_eq!(a.verdict, AuthVerdict::Verified);
        assert_eq!(a.reasons, vec![AuthReason::SpfAlignedPass]);

        // With an spf= result present, Received-SPF is ignored.
        let b = eval(
            &from,
            &["mx.example; spf=fail smtp.mailfrom=a@example.com"],
            Some("Pass; envelope-from=a@example.com;"),
            &[],
        )
        .unwrap();
        assert_eq!(b.verdict, AuthVerdict::Failed);
    }

    #[test]
    fn dkim_signature_without_verdict_is_unknown_not_pass() {
        let from = addr(None, "a@example.com");
        let a = eval(
            &from,
            &[],
            None,
            &["v=1; a=rsa-sha256; d=example.com; s=sel1; bh=abc=; b=def="],
        )
        .unwrap();
        assert_eq!(a.verdict, AuthVerdict::Unknown);
        assert_eq!(a.reasons, vec![AuthReason::SignatureUnverified]);
        assert_eq!(a.dkim_signature_domains, vec!["example.com"]);
        assert!(a.summary_line().contains("not verified"));
        assert_eq!(a.verdict.banner_key(), None);
    }

    #[test]
    fn no_headers_no_warning_is_none() {
        let from = addr(Some("Alice"), "alice@example.com");
        assert_eq!(eval(&from, &[], None, &[]), None);
    }

    #[test]
    fn display_name_spoof_warns_even_when_dmarc_passes() {
        let from = addr(Some("support@bank.example.com"), "x@evil.example.net");
        let a = eval(
            &from,
            &["mx.example; dmarc=pass header.from=evil.example.net"],
            None,
            &[],
        )
        .unwrap();
        assert_eq!(a.verdict, AuthVerdict::Caution);
        assert!(a.display_name_warning);
        assert!(a.reasons.contains(&AuthReason::DisplayNameMismatch));

        // Bare-domain display name, no auth headers at all.
        let from2 = addr(Some("bank.example.com"), "x@evil.example.net");
        let b = eval(&from2, &[], None, &[]).unwrap();
        assert_eq!(b.verdict, AuthVerdict::Caution);
        assert!(b.display_name_warning);

        // Same-domain display name is fine.
        let from3 = addr(Some("support@bank.example.com"), "help@bank.example.com");
        assert!(!display_name_mismatch(&from3));
        let from4 = addr(Some("Bank Example"), "help@bank.example.com");
        assert!(!display_name_mismatch(&from4));
    }

    #[test]
    fn reply_to_difference_is_informational_only() {
        let from = addr(None, "a@example.com");
        let reply = addr(None, "b@other.example.net");
        let a = evaluate_sender_authentication(
            &from,
            Some(&reply),
            &["mx.example; dmarc=pass header.from=example.com".to_string()],
            None,
            &[],
        )
        .unwrap();
        assert_eq!(a.verdict, AuthVerdict::Verified);
        assert!(a.reasons.contains(&AuthReason::ReplyToDiffers));
        assert_eq!(a.reply_to_domain.as_deref(), Some("other.example.net"));
    }

    #[test]
    fn comments_quotes_and_versions_parse() {
        let (id, outcomes) = parse_authentication_results(
            "mx.example 1; spf=pass (comment; with semicolon) \
             smtp.mailfrom=\"bounce@Example.COM\"; \
             dkim=pass header.d=example.com; arc=pass; iprev=pass",
        )
        .unwrap();
        assert_eq!(id.as_deref(), Some("mx.example"));
        assert_eq!(outcomes.len(), 4);
        assert_eq!(outcomes[0].domain.as_deref(), Some("example.com"));
        assert_eq!(outcomes[2].method, "arc");
    }

    #[test]
    fn unparseable_and_none_headers_are_unknown() {
        let from = addr(None, "a@example.com");
        let a = eval(&from, &["mx.example; none"], None, &[]).unwrap();
        assert_eq!(a.verdict, AuthVerdict::Unknown);
        assert_eq!(a.reasons, vec![AuthReason::Unparseable]);
        let b = eval(&from, &[""], None, &[]).unwrap();
        assert_eq!(b.verdict, AuthVerdict::Unknown);
    }

    #[test]
    fn alignment_relaxed_with_two_level_suffixes() {
        assert!(domains_aligned("mail.example.com", "example.com"));
        assert!(domains_aligned("a.example.co.uk", "example.co.uk"));
        assert!(!domains_aligned("a.example.co.uk", "other.co.uk"));
        assert!(!domains_aligned("example.com", "example.net"));
        assert!(!domains_aligned("", "example.com"));
        assert_eq!(organizational_domain("a.b.example.com"), "example.com");
        assert_eq!(organizational_domain("example.com"), "example.com");
    }

    #[test]
    fn hostile_headers_are_bounded_and_sanitized() {
        let from = addr(None, "a@example.com");
        let many = format!(
            "mx.example; {}",
            (0..100)
                .map(|i| format!("dkim=pass header.d=d{i}.example.com"))
                .collect::<Vec<_>>()
                .join("; ")
        );
        let a = eval(&from, &[&many], None, &[]).unwrap();
        assert!(a.dkim.len() <= MAX_AUTH_METHODS);
        // Delimiters cannot survive into the store form.
        let evil = eval(
            &from,
            &["mx|evil,example; spf=pass smtp.mailfrom=\"a|b,c:d@example.com\""],
            None,
            &[],
        )
        .unwrap();
        let stored = evil.to_store_string();
        assert_eq!(stored.matches('|').count(), 11);
        assert!(SenderAuthentication::from_store_string(&stored).is_some());
    }

    #[test]
    fn store_string_round_trips() {
        let from = addr(Some("support@bank.example.com"), "x@evil.example.net");
        let reply = addr(None, "y@other.example.org");
        let a = evaluate_sender_authentication(
            &from,
            Some(&reply),
            &[
                "mx.example; spf=softfail smtp.mailfrom=x@evil.example.net; \
               dkim=fail header.d=evil.example.net; arc=pass"
                    .to_string(),
            ],
            None,
            &["v=1; d=evil.example.net; s=s1; b=zz".to_string()],
        )
        .unwrap();
        let back = SenderAuthentication::from_store_string(&a.to_store_string()).unwrap();
        assert_eq!(back, a);
        assert_eq!(SenderAuthentication::from_store_string("v2|nope"), None);
        assert_eq!(SenderAuthentication::from_store_string(""), None);
        assert_eq!(
            SenderAuthentication::from_store_string("v1|bogus||||||||||"),
            None
        );
    }
}
