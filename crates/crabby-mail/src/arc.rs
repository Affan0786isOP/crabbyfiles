//! ARC (Authenticated Received Chain, RFC 8617) structural
//! validation and trust/sealing planners.
//!
//! Honest scope: this is a bounded, pure parser/planner over the
//! `ARC-Authentication-Results` (AAR), `ARC-Message-Signature`
//! (AMS) and `ARC-Seal` (AS) header sets already present in a
//! message. It performs **no** cryptographic verification, no DNS
//! lookups and no network access: a chain reported here as
//! structurally valid has only passed the RFC 8617 section 5.2
//! shape checks (instance sequencing, complete sets, `cv=`
//! progression, required tags, `From` in the AMS `h=` list).
//! Signature verification against the sealers' published keys is
//! owed before any chain may be treated as authenticated, and
//! [`plan_arc_trust`] says so in every outcome: ARC is advisory
//! input to local policy, never a DMARC override by itself.
//! Nothing here sends, seals, or modifies a message;
//! [`plan_arc_seal`] only plans the next set for a host that owns
//! a signing key. No credentials, no telemetry.

use std::collections::BTreeMap;
use std::fmt;

/// RFC 8617 section 4.1.3: instance values run 1..=50.
pub const MAX_ARC_INSTANCES: u32 = 50;
pub const MAX_ARC_HEADER_BYTES: usize = 64 * 1024;
pub const MAX_ARC_HEADERS: usize = 3 * MAX_ARC_INSTANCES as usize;
pub const MAX_ARC_METHODS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArcError {
    TooLarge,
    TooManyHeaders,
    ControlCharacter,
    MalformedHeader(String),
    MissingInstance(String),
    InvalidInstance(String),
}

impl fmt::Display for ArcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArcError::TooLarge => write!(f, "ARC header exceeds {MAX_ARC_HEADER_BYTES} bytes"),
            ArcError::TooManyHeaders => write!(f, "more than {MAX_ARC_HEADERS} ARC headers"),
            ArcError::ControlCharacter => write!(f, "ARC headers contain control characters"),
            ArcError::MalformedHeader(h) => write!(f, "malformed ARC header: {h}"),
            ArcError::MissingInstance(h) => write!(f, "ARC header missing i= tag: {h}"),
            ArcError::InvalidInstance(v) => write!(f, "invalid ARC instance value: {v}"),
        }
    }
}
impl std::error::Error for ArcError {}
pub type ArcResult<T> = Result<T, ArcError>;

/// `cv=` chain-validation status recorded by a sealer (RFC 8617
/// section 4.1.3). `Other` is preserved, never coerced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainValidation {
    None,
    Pass,
    Fail,
    Other(String),
}

impl ChainValidation {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "none" => Self::None,
            "pass" => Self::Pass,
            "fail" => Self::Fail,
            other => Self::Other(other.to_string()),
        }
    }
    pub fn as_str(&self) -> &str {
        match self {
            Self::None => "none",
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Other(s) => s,
        }
    }
}

/// One `ARC-Authentication-Results` value: the authserv-id plus
/// the method=result pairs the sealer recorded. Values are kept
/// verbatim (lower-cased method names); interpreting them is the
/// job of `authentication`, not of chain validation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArcAuthResults {
    pub authserv_id: String,
    pub methods: Vec<(String, String)>,
}

impl ArcAuthResults {
    pub fn result_for(&self, method: &str) -> Option<&str> {
        self.methods
            .iter()
            .find(|(m, _)| m.eq_ignore_ascii_case(method))
            .map(|(_, r)| r.as_str())
    }
}

/// The DKIM-like tags of an `ARC-Message-Signature` we model.
/// Signature bytes are reduced to presence flags: this module
/// never verifies them, so retaining them would only invite a
/// caller to believe otherwise.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArcMessageSignature {
    pub domain: String,
    pub selector: String,
    pub algorithm: String,
    pub signed_headers: Vec<String>,
    pub body_hash_present: bool,
    pub signature_present: bool,
    pub timestamp: Option<i64>,
}

/// The tags of an `ARC-Seal` we model (signature presence only,
/// as above).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArcSeal {
    pub domain: String,
    pub selector: String,
    pub algorithm: String,
    pub chain_validation: Option<ChainValidation>,
    pub signature_present: bool,
    pub timestamp: Option<i64>,
}

/// One ARC set: the three headers sharing an instance value.
/// Missing members stay `None` so validation can name them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArcSet {
    pub instance: u32,
    pub auth_results: Option<ArcAuthResults>,
    pub message_signature: Option<ArcMessageSignature>,
    pub seal: Option<ArcSeal>,
}

impl ArcSet {
    fn empty(instance: u32) -> Self {
        Self {
            instance,
            auth_results: None,
            message_signature: None,
            seal: None,
        }
    }
    pub fn is_complete(&self) -> bool {
        self.auth_results.is_some() && self.message_signature.is_some() && self.seal.is_some()
    }
    /// The sealing domain, from the seal if present else the AMS.
    pub fn domain(&self) -> Option<&str> {
        if let Some(seal) = &self.seal {
            if !seal.domain.is_empty() {
                return Some(&seal.domain);
            }
        }
        self.message_signature
            .as_ref()
            .map(|ams| ams.domain.as_str())
            .filter(|d| !d.is_empty())
    }
}

/// A parsed chain, sets sorted by instance, plus duplicate-header
/// notes collected while parsing (a second header for the same
/// set/member is a structural defect, not a replacement).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArcChain {
    pub sets: Vec<ArcSet>,
    pub duplicates: Vec<String>,
}

impl ArcChain {
    pub fn is_empty(&self) -> bool {
        self.sets.is_empty()
    }
    pub fn highest_instance(&self) -> Option<u32> {
        self.sets.iter().map(|s| s.instance).max()
    }
    /// Sealing domains in instance order (gaps skipped).
    pub fn sealer_domains(&self) -> Vec<String> {
        self.sets
            .iter()
            .filter_map(|s| s.domain().map(str::to_string))
            .collect()
    }
}

fn check_bounds(raw: &str) -> ArcResult<()> {
    if raw.len() > MAX_ARC_HEADER_BYTES * 4 {
        return Err(ArcError::TooLarge);
    }
    if raw
        .chars()
        .any(|c| c.is_control() && c != '\r' && c != '\n' && c != '\t')
    {
        return Err(ArcError::ControlCharacter);
    }
    Ok(())
}

/// Split a `tag=value; tag=value` list (DKIM-style, RFC 6376
/// section 3.2). Values may contain `=` (base64 padding) and
/// folding whitespace; comments in parentheses are not modelled
/// and would make the affected tag value fail its shape check.
fn parse_tags(value: &str) -> Vec<(String, String)> {
    let mut tags = Vec::new();
    for part in value.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((name, val)) = part.split_once('=') {
            let name = name.trim().to_ascii_lowercase();
            let val: String = val.chars().filter(|c| !c.is_whitespace()).collect();
            if !name.is_empty() {
                tags.push((name, val));
            }
        }
    }
    tags
}

fn tag<'a>(tags: &'a [(String, String)], name: &str) -> Option<&'a str> {
    tags.iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

fn parse_instance(tags: &[(String, String)], header: &str) -> ArcResult<u32> {
    let raw = tag(tags, "i").ok_or_else(|| ArcError::MissingInstance(header.to_string()))?;
    let instance: u32 = raw
        .parse()
        .map_err(|_| ArcError::InvalidInstance(raw.to_string()))?;
    if instance == 0 || instance > MAX_ARC_INSTANCES {
        return Err(ArcError::InvalidInstance(raw.to_string()));
    }
    Ok(instance)
}

/// `i=1; authserv-id; spf=pass ...` — the authserv-id is the
/// first bare token after the instance tag; method results are
/// the remaining `method=result` pairs (property clauses after a
/// result, e.g. `smtp.mailfrom=...`, are kept as their own pairs
/// so nothing is silently dropped).
fn parse_aar(value: &str) -> ArcResult<(u32, ArcAuthResults)> {
    let mut segments = value.split(';');
    let first = segments.next().unwrap_or("");
    let instance = parse_instance(&parse_tags(first), "ARC-Authentication-Results")?;
    let mut aar = ArcAuthResults::default();
    for segment in segments {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }
        if aar.authserv_id.is_empty() && !segment.contains('=') {
            aar.authserv_id = segment
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            continue;
        }
        for token in segment.split_whitespace() {
            if let Some((method, result)) = token.split_once('=') {
                if aar.methods.len() >= MAX_ARC_METHODS {
                    break;
                }
                aar.methods.push((
                    method.trim().to_ascii_lowercase(),
                    result.trim().to_ascii_lowercase(),
                ));
            }
        }
    }
    Ok((instance, aar))
}

fn parse_ams(value: &str) -> ArcResult<(u32, ArcMessageSignature)> {
    let tags = parse_tags(value);
    let instance = parse_instance(&tags, "ARC-Message-Signature")?;
    Ok((
        instance,
        ArcMessageSignature {
            domain: tag(&tags, "d").unwrap_or("").to_ascii_lowercase(),
            selector: tag(&tags, "s").unwrap_or("").to_string(),
            algorithm: tag(&tags, "a").unwrap_or("").to_ascii_lowercase(),
            signed_headers: tag(&tags, "h")
                .unwrap_or("")
                .split(':')
                .map(|h| h.trim().to_ascii_lowercase())
                .filter(|h| !h.is_empty())
                .collect(),
            body_hash_present: tag(&tags, "bh").is_some_and(|v| !v.is_empty()),
            signature_present: tag(&tags, "b").is_some_and(|v| !v.is_empty()),
            timestamp: tag(&tags, "t").and_then(|v| v.parse().ok()),
        },
    ))
}

fn parse_seal(value: &str) -> ArcResult<(u32, ArcSeal)> {
    let tags = parse_tags(value);
    let instance = parse_instance(&tags, "ARC-Seal")?;
    Ok((
        instance,
        ArcSeal {
            domain: tag(&tags, "d").unwrap_or("").to_ascii_lowercase(),
            selector: tag(&tags, "s").unwrap_or("").to_string(),
            algorithm: tag(&tags, "a").unwrap_or("").to_ascii_lowercase(),
            chain_validation: tag(&tags, "cv").map(ChainValidation::parse),
            signature_present: tag(&tags, "b").is_some_and(|v| !v.is_empty()),
            timestamp: tag(&tags, "t").and_then(|v| v.parse().ok()),
        },
    ))
}

/// Parse ARC headers from `(name, value)` pairs (any case, any
/// order; non-ARC headers ignored). Duplicate set members are
/// recorded in [`ArcChain::duplicates`] and the first wins.
pub fn parse_arc_headers<'a, I>(headers: I) -> ArcResult<ArcChain>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let mut by_instance: BTreeMap<u32, ArcSet> = BTreeMap::new();
    let mut duplicates = Vec::new();
    let mut seen = 0usize;
    for (name, value) in headers {
        let kind = name.trim().to_ascii_lowercase();
        if !matches!(
            kind.as_str(),
            "arc-authentication-results" | "arc-message-signature" | "arc-seal"
        ) {
            continue;
        }
        seen += 1;
        if seen > MAX_ARC_HEADERS {
            return Err(ArcError::TooManyHeaders);
        }
        if value.len() > MAX_ARC_HEADER_BYTES {
            return Err(ArcError::TooLarge);
        }
        check_bounds(value)?;
        match kind.as_str() {
            "arc-authentication-results" => {
                let (instance, aar) = parse_aar(value)?;
                let set = by_instance
                    .entry(instance)
                    .or_insert_with(|| ArcSet::empty(instance));
                if set.auth_results.is_some() {
                    duplicates.push(format!("ARC-Authentication-Results i={instance}"));
                } else {
                    set.auth_results = Some(aar);
                }
            }
            "arc-message-signature" => {
                let (instance, ams) = parse_ams(value)?;
                let set = by_instance
                    .entry(instance)
                    .or_insert_with(|| ArcSet::empty(instance));
                if set.message_signature.is_some() {
                    duplicates.push(format!("ARC-Message-Signature i={instance}"));
                } else {
                    set.message_signature = Some(ams);
                }
            }
            _ => {
                let (instance, seal) = parse_seal(value)?;
                let set = by_instance
                    .entry(instance)
                    .or_insert_with(|| ArcSet::empty(instance));
                if set.seal.is_some() {
                    duplicates.push(format!("ARC-Seal i={instance}"));
                } else {
                    set.seal = Some(seal);
                }
            }
        }
    }
    Ok(ArcChain {
        sets: by_instance.into_values().collect(),
        duplicates,
    })
}

/// Parse ARC headers out of a raw header block (unfolding
/// continuation lines). Stops at the blank line ending headers.
pub fn parse_arc_header_block(raw: &str) -> ArcResult<ArcChain> {
    check_bounds(raw)?;
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in raw.lines() {
        if line.is_empty() {
            break;
        }
        if line.starts_with([' ', '\t']) {
            if let Some((_, value)) = headers.last_mut() {
                value.push(' ');
                value.push_str(line.trim());
            }
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_string(), value.trim().to_string()));
        }
    }
    parse_arc_headers(headers.iter().map(|(n, v)| (n.as_str(), v.as_str())))
}

/// One structural defect or caution. `fatal` defects break the
/// chain (RFC 8617 section 5.2: validation result `fail`);
/// cautions are reported but do not by themselves break it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArcIssue {
    pub instance: Option<u32>,
    pub fatal: bool,
    pub message: String,
}

impl ArcIssue {
    fn fatal(instance: Option<u32>, message: impl Into<String>) -> Self {
        Self {
            instance,
            fatal: true,
            message: message.into(),
        }
    }
    fn caution(instance: u32, message: impl Into<String>) -> Self {
        Self {
            instance: Some(instance),
            fatal: false,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArcVerdict {
    /// No ARC headers at all: the common case, not a failure.
    NoChain,
    /// Shape checks passed. NOT cryptographic verification.
    StructurallyValid,
    /// At least one fatal defect; the chain must not be trusted.
    Broken,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArcValidation {
    pub verdict: ArcVerdict,
    pub issues: Vec<ArcIssue>,
    /// Highest contiguous complete instance from 1, if any.
    pub contiguous_through: Option<u32>,
}

impl ArcValidation {
    pub fn fatal_issues(&self) -> impl Iterator<Item = &ArcIssue> {
        self.issues.iter().filter(|i| i.fatal)
    }
}

fn plausible_domain(domain: &str) -> bool {
    !domain.is_empty()
        && domain.len() <= 255
        && domain.contains('.')
        && domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
        && !domain.starts_with(['.', '-'])
        && !domain.ends_with(['.', '-'])
}

/// RFC 8617 section 5.2 structural checks, minus cryptography:
/// instances contiguous from 1, every set complete, `cv=none`
/// only at i=1, `cv=pass` required above it, a recorded
/// `cv=fail` is terminal, AMS must sign `From`, required tags
/// present, known-weak algorithms cautioned.
pub fn validate_arc_chain(chain: &ArcChain) -> ArcValidation {
    let mut issues = Vec::new();
    if chain.is_empty() {
        return ArcValidation {
            verdict: ArcVerdict::NoChain,
            issues,
            contiguous_through: None,
        };
    }
    for dup in &chain.duplicates {
        issues.push(ArcIssue::fatal(None, format!("duplicate header: {dup}")));
    }
    let mut contiguous_through = None;
    for (index, set) in chain.sets.iter().enumerate() {
        let expected = index as u32 + 1;
        if set.instance != expected {
            issues.push(ArcIssue::fatal(
                Some(set.instance),
                format!(
                    "instance gap: expected i={expected}, found i={}",
                    set.instance
                ),
            ));
        }
        if set.auth_results.is_none() {
            issues.push(ArcIssue::fatal(
                Some(set.instance),
                "missing ARC-Authentication-Results",
            ));
        }
        if set.message_signature.is_none() {
            issues.push(ArcIssue::fatal(
                Some(set.instance),
                "missing ARC-Message-Signature",
            ));
        }
        if set.seal.is_none() {
            issues.push(ArcIssue::fatal(Some(set.instance), "missing ARC-Seal"));
        }
        if let Some(ams) = &set.message_signature {
            if !plausible_domain(&ams.domain) {
                issues.push(ArcIssue::fatal(
                    Some(set.instance),
                    "ARC-Message-Signature d= missing or implausible",
                ));
            }
            if ams.selector.is_empty() {
                issues.push(ArcIssue::fatal(
                    Some(set.instance),
                    "ARC-Message-Signature s= missing",
                ));
            }
            if !ams.body_hash_present || !ams.signature_present {
                issues.push(ArcIssue::fatal(
                    Some(set.instance),
                    "ARC-Message-Signature bh=/b= missing",
                ));
            }
            if !ams.signed_headers.iter().any(|h| h == "from") {
                issues.push(ArcIssue::fatal(
                    Some(set.instance),
                    "ARC-Message-Signature h= does not sign From",
                ));
            }
            check_algorithm(set.instance, &ams.algorithm, &mut issues);
        }
        if let Some(seal) = &set.seal {
            if !plausible_domain(&seal.domain) {
                issues.push(ArcIssue::fatal(
                    Some(set.instance),
                    "ARC-Seal d= missing or implausible",
                ));
            }
            if seal.selector.is_empty() {
                issues.push(ArcIssue::fatal(Some(set.instance), "ARC-Seal s= missing"));
            }
            if !seal.signature_present {
                issues.push(ArcIssue::fatal(Some(set.instance), "ARC-Seal b= missing"));
            }
            check_algorithm(set.instance, &seal.algorithm, &mut issues);
            match (&seal.chain_validation, set.instance) {
                (None, _) => {
                    issues.push(ArcIssue::fatal(Some(set.instance), "ARC-Seal cv= missing"))
                }
                (Some(ChainValidation::None), 1) => {}
                (Some(ChainValidation::None), _) => issues.push(ArcIssue::fatal(
                    Some(set.instance),
                    "cv=none is only valid at i=1",
                )),
                (Some(ChainValidation::Pass), 1) => issues.push(ArcIssue::fatal(
                    Some(set.instance),
                    "cv=pass at i=1 claims a prior chain that cannot exist",
                )),
                (Some(ChainValidation::Pass), _) => {}
                (Some(ChainValidation::Fail), _) => issues.push(ArcIssue::fatal(
                    Some(set.instance),
                    "sealer recorded cv=fail; chain is terminally broken",
                )),
                (Some(ChainValidation::Other(v)), _) => issues.push(ArcIssue::fatal(
                    Some(set.instance),
                    format!("unknown cv= value: {v}"),
                )),
            }
            if let (Some(ams), true) = (&set.message_signature, !seal.domain.is_empty()) {
                if !ams.domain.is_empty() && ams.domain != seal.domain {
                    issues.push(ArcIssue::caution(
                        set.instance,
                        "AMS and ARC-Seal domains differ within one set",
                    ));
                }
            }
        }
        if set.instance == expected && set.is_complete() && contiguous_through == Some(expected - 1)
            || (expected == 1 && set.instance == 1 && set.is_complete())
        {
            contiguous_through = Some(expected);
        }
    }
    let broken = issues.iter().any(|i| i.fatal);
    ArcValidation {
        verdict: if broken {
            ArcVerdict::Broken
        } else {
            ArcVerdict::StructurallyValid
        },
        issues,
        contiguous_through,
    }
}

fn check_algorithm(instance: u32, algorithm: &str, issues: &mut Vec<ArcIssue>) {
    match algorithm {
        "rsa-sha256" | "ed25519-sha256" => {}
        "rsa-sha1" => issues.push(ArcIssue::caution(
            instance,
            "rsa-sha1 is weak; treat this set with suspicion",
        )),
        "" => issues.push(ArcIssue::fatal(Some(instance), "a= algorithm tag missing")),
        other => issues.push(ArcIssue::caution(
            instance,
            format!("unrecognised algorithm a={other}"),
        )),
    }
}

/// What local policy may do with this chain. Every variant is
/// advisory: without cryptographic verification (owed), ARC here
/// can explain a forwarding path but cannot authenticate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArcTrust {
    /// No chain: judge the message on SPF/DKIM/DMARC alone.
    NoChain,
    /// Broken chain: ignore ARC entirely; a broken chain is also
    /// a (weak) negative signal worth surfacing, never hiding.
    IgnoreBroken { reasons: Vec<String> },
    /// Structurally valid chain through a forwarding path. May
    /// inform local policy (e.g. explain a DMARC failure caused
    /// by a mailing list) only after signature verification,
    /// which this crate does not yet perform.
    AdvisoryOnly {
        sealers: Vec<String>,
        /// True when the most recent AAR recorded a DMARC pass,
        /// i.e. the message was aligned when last sealed.
        last_aar_dmarc_pass: bool,
        cautions: Vec<String>,
    },
}

pub fn plan_arc_trust(chain: &ArcChain) -> ArcTrust {
    let validation = validate_arc_chain(chain);
    match validation.verdict {
        ArcVerdict::NoChain => ArcTrust::NoChain,
        ArcVerdict::Broken => ArcTrust::IgnoreBroken {
            reasons: validation
                .fatal_issues()
                .map(|i| i.message.clone())
                .collect(),
        },
        ArcVerdict::StructurallyValid => {
            let last_aar_dmarc_pass = chain
                .sets
                .last()
                .and_then(|s| s.auth_results.as_ref())
                .and_then(|aar| aar.result_for("dmarc"))
                .is_some_and(|r| r == "pass");
            ArcTrust::AdvisoryOnly {
                sealers: chain.sealer_domains(),
                last_aar_dmarc_pass,
                cautions: validation
                    .issues
                    .iter()
                    .filter(|i| !i.fatal)
                    .map(|i| i.message.clone())
                    .collect(),
            }
        }
    }
}

/// Plan for adding our own ARC set when forwarding. Refuses when
/// the existing chain is broken (sealing over a broken chain
/// would launder it; RFC 8617 section 5.1.1 wants `cv=fail`
/// recorded instead, which needs a key this planner does not
/// hold) or when the instance space is exhausted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArcSealPlan {
    Seal {
        instance: u32,
        chain_validation: ChainValidation,
        domain: String,
        selector: String,
        /// Ordered steps for the host that owns the key.
        steps: Vec<String>,
    },
    Refuse {
        reason: String,
    },
}

pub fn plan_arc_seal(chain: &ArcChain, domain: &str, selector: &str) -> ArcSealPlan {
    let domain = domain.trim().to_ascii_lowercase();
    if !plausible_domain(&domain) {
        return ArcSealPlan::Refuse {
            reason: "sealing domain missing or implausible".to_string(),
        };
    }
    if selector.trim().is_empty() {
        return ArcSealPlan::Refuse {
            reason: "sealing selector missing".to_string(),
        };
    }
    let validation = validate_arc_chain(chain);
    if validation.verdict == ArcVerdict::Broken {
        return ArcSealPlan::Refuse {
            reason: "existing chain is broken; do not seal over it".to_string(),
        };
    }
    let instance = chain.highest_instance().unwrap_or(0) + 1;
    if instance > MAX_ARC_INSTANCES {
        return ArcSealPlan::Refuse {
            reason: format!("instance space exhausted at i={MAX_ARC_INSTANCES}"),
        };
    }
    let cv = if instance == 1 {
        ChainValidation::None
    } else {
        ChainValidation::Pass
    };
    ArcSealPlan::Seal {
        instance,
        chain_validation: cv.clone(),
        domain: domain.clone(),
        selector: selector.trim().to_string(),
        steps: vec![
            format!("record authentication results in ARC-Authentication-Results i={instance}"),
            format!(
                "sign with ARC-Message-Signature i={instance} d={domain} (h= must include From)"
            ),
            format!(
                "seal with ARC-Seal i={instance} d={domain} cv={}",
                cv.as_str()
            ),
            "prepend the new set above all existing ARC sets".to_string(),
        ],
    }
}

/// One-line, banner-safe summary. Names sealers (public header
/// data) but never signature material.
pub fn arc_summary(chain: &ArcChain) -> String {
    match plan_arc_trust(chain) {
        ArcTrust::NoChain => "no ARC chain".to_string(),
        ArcTrust::IgnoreBroken { reasons } => {
            format!("ARC chain broken ({} defect(s)); ignored", reasons.len())
        }
        ArcTrust::AdvisoryOnly {
            sealers,
            last_aar_dmarc_pass,
            ..
        } => format!(
            "ARC chain via {} (structure only, signatures unverified{})",
            sealers.join(" -> "),
            if last_aar_dmarc_pass {
                "; DMARC passed when last sealed"
            } else {
                ""
            }
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_headers(i: u32, domain: &str, cv: &str) -> Vec<(String, String)> {
        vec![
            (
                "ARC-Authentication-Results".into(),
                format!("i={i}; mx.{domain}; spf=pass smtp.mailfrom={domain}; dmarc=pass header.from={domain}"),
            ),
            (
                "ARC-Message-Signature".into(),
                format!("i={i}; a=rsa-sha256; c=relaxed/relaxed; d={domain}; s=arc1; h=from:to:subject; bh=abc123=; b=def456="),
            ),
            (
                "ARC-Seal".into(),
                format!("i={i}; a=rsa-sha256; cv={cv}; d={domain}; s=arc1; b=ghi789="),
            ),
        ]
    }

    fn chain(sets: Vec<Vec<(String, String)>>) -> ArcChain {
        let flat: Vec<(String, String)> = sets.into_iter().flatten().collect();
        parse_arc_headers(flat.iter().map(|(n, v)| (n.as_str(), v.as_str()))).unwrap()
    }

    #[test]
    fn valid_two_hop_chain_is_advisory_only() {
        let c = chain(vec![
            set_headers(1, "list.example.org", "none"),
            set_headers(2, "forwarder.example.net", "pass"),
        ]);
        let v = validate_arc_chain(&c);
        assert_eq!(v.verdict, ArcVerdict::StructurallyValid);
        assert_eq!(v.contiguous_through, Some(2));
        match plan_arc_trust(&c) {
            ArcTrust::AdvisoryOnly {
                sealers,
                last_aar_dmarc_pass,
                ..
            } => {
                assert_eq!(sealers, ["list.example.org", "forwarder.example.net"]);
                assert!(last_aar_dmarc_pass);
            }
            other => panic!("expected advisory, got {other:?}"),
        }
        assert!(arc_summary(&c).contains("signatures unverified"));
    }

    #[test]
    fn no_chain_is_not_a_failure() {
        let c = parse_arc_headers([("Subject", "hi"), ("From", "a@example.org")]).unwrap();
        assert_eq!(validate_arc_chain(&c).verdict, ArcVerdict::NoChain);
        assert_eq!(plan_arc_trust(&c), ArcTrust::NoChain);
    }

    #[test]
    fn gap_and_missing_member_break_chain() {
        let mut headers = set_headers(2, "list.example.org", "pass");
        headers.retain(|(n, _)| n != "ARC-Seal");
        let c = chain(vec![headers]);
        let v = validate_arc_chain(&c);
        assert_eq!(v.verdict, ArcVerdict::Broken);
        assert!(v.issues.iter().any(|i| i.message.contains("instance gap")));
        assert!(v
            .issues
            .iter()
            .any(|i| i.message.contains("missing ARC-Seal")));
    }

    #[test]
    fn cv_rules_enforced() {
        for (i, cv) in [(1, "pass"), (2, "none"), (1, "fail"), (1, "bogus")] {
            let mut sets = vec![set_headers(1, "a.example.org", "none")];
            if i == 2 {
                sets.push(set_headers(2, "b.example.org", cv));
            } else {
                sets = vec![set_headers(1, "a.example.org", cv)];
            }
            let c = chain(sets);
            assert_eq!(
                validate_arc_chain(&c).verdict,
                ArcVerdict::Broken,
                "i={i} cv={cv}"
            );
        }
    }

    #[test]
    fn unsigned_from_and_duplicate_break_chain() {
        let mut headers = set_headers(1, "a.example.org", "none");
        headers[1].1 = headers[1].1.replace("h=from:to:subject", "h=to:subject");
        headers.push(headers[2].clone());
        let c = chain(vec![headers]);
        let v = validate_arc_chain(&c);
        assert_eq!(v.verdict, ArcVerdict::Broken);
        assert!(v
            .issues
            .iter()
            .any(|i| i.message.contains("does not sign From")));
        assert!(v.issues.iter().any(|i| i.message.contains("duplicate")));
    }

    #[test]
    fn weak_algorithm_is_caution_not_fatal() {
        let mut headers = set_headers(1, "a.example.org", "none");
        for (_, value) in headers.iter_mut() {
            *value = value.replace("rsa-sha256", "rsa-sha1");
        }
        let c = chain(vec![headers]);
        let v = validate_arc_chain(&c);
        assert_eq!(v.verdict, ArcVerdict::StructurallyValid);
        assert!(v.issues.iter().all(|i| !i.fatal));
    }

    #[test]
    fn header_block_unfolds_and_stops_at_body() {
        let raw = "Subject: hi\r\nARC-Seal: i=1; a=rsa-sha256; cv=none;\r\n d=a.example.org; s=arc1; b=xyz=\r\nARC-Message-Signature: i=1; a=rsa-sha256; d=a.example.org; s=arc1; h=from; bh=q=; b=w=\r\nARC-Authentication-Results: i=1; mx.a.example.org; dmarc=fail\r\n\r\nARC-Seal: i=2; cv=pass\r\n";
        let c = parse_arc_header_block(raw).unwrap();
        assert_eq!(c.sets.len(), 1);
        assert_eq!(
            validate_arc_chain(&c).verdict,
            ArcVerdict::StructurallyValid
        );
        match plan_arc_trust(&c) {
            ArcTrust::AdvisoryOnly {
                last_aar_dmarc_pass,
                ..
            } => assert!(!last_aar_dmarc_pass),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn seal_plan_progression_and_refusals() {
        let empty = ArcChain::default();
        match plan_arc_seal(&empty, "Us.Example.org", "arc1") {
            ArcSealPlan::Seal {
                instance,
                chain_validation,
                domain,
                ..
            } => {
                assert_eq!(instance, 1);
                assert_eq!(chain_validation, ChainValidation::None);
                assert_eq!(domain, "us.example.org");
            }
            other => panic!("{other:?}"),
        }
        let one = chain(vec![set_headers(1, "a.example.org", "none")]);
        match plan_arc_seal(&one, "us.example.org", "arc1") {
            ArcSealPlan::Seal {
                instance,
                chain_validation,
                ..
            } => {
                assert_eq!(instance, 2);
                assert_eq!(chain_validation, ChainValidation::Pass);
            }
            other => panic!("{other:?}"),
        }
        let broken = chain(vec![set_headers(1, "a.example.org", "fail")]);
        assert!(matches!(
            plan_arc_seal(&broken, "us.example.org", "arc1"),
            ArcSealPlan::Refuse { .. }
        ));
        assert!(matches!(
            plan_arc_seal(&empty, "not a domain", "arc1"),
            ArcSealPlan::Refuse { .. }
        ));
        assert!(matches!(
            plan_arc_seal(&empty, "us.example.org", " "),
            ArcSealPlan::Refuse { .. }
        ));
    }

    #[test]
    fn malformed_inputs_error_not_panic() {
        assert!(parse_arc_headers([("ARC-Seal", "cv=none; d=a.example.org")]).is_err());
        assert!(parse_arc_headers([("ARC-Seal", "i=0; cv=none")]).is_err());
        assert!(parse_arc_headers([("ARC-Seal", "i=51; cv=pass")]).is_err());
        assert!(parse_arc_headers([("ARC-Seal", "i=x; cv=none")]).is_err());
        let huge = "x".repeat(MAX_ARC_HEADER_BYTES + 1);
        assert!(parse_arc_headers([("ARC-Seal", huge.as_str())]).is_err());
    }
}
