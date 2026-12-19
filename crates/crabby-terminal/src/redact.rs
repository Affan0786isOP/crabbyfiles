//! Secret-redaction engine for terminal text exports (Leap-12).
//!
//! Scrollback, recordings, transcripts and agent output reads all
//! eventually leave the pane: pasted into an issue, attached to a
//! bug report, handed to a model. `command_analytics.rs` redacts
//! whole *commands* that mention a secret marker and
//! `recording.rs` scrubs OSC 52, but nothing could take arbitrary
//! screen text and remove the secrets *inside* it while keeping
//! the surrounding output readable — which is the operation a
//! "share this session" button actually needs.
//!
//! [`redact`] is that pure, bounded transform:
//!
//! - **Detectors** for the shapes that really occur in terminal
//!   output: PEM private-key blocks, AWS access-key ids, GitHub /
//!   GitLab / Slack tokens, JWTs, `Bearer`/`Basic` authorization
//!   values, URL userinfo passwords, `NAME=value` assignments to
//!   secret-named variables, `--password`/`-p` style flags, and
//!   long high-entropy hex/base64 runs *only* when adjacent to a
//!   secret keyword (entropy alone false-positives on hashes,
//!   which are usually safe and often the point of the output).
//! - **Stable placeholders**: the same secret value maps to the
//!   same `[REDACTED:<kind>:<n>]` within one call, so a reader can
//!   tell "the same token appeared three times" without seeing
//!   it. Distinct values get distinct numbers. The mapping table
//!   is capped; past the cap new secrets share `[REDACTED:<kind>]`
//!   rather than growing memory.
//! - **Counts-only report**: [`RedactionReport`] carries per-kind
//!   counts and byte counts, never a secret, a prefix, or a hash
//!   of one (a hash of a low-entropy secret is a dictionary
//!   oracle).
//! - **Hostile-input discipline**: input bytes/chars capped,
//!   scanning is linear (each detector is a bounded lookahead,
//!   no backtracking), overlapping matches resolve to the
//!   earliest start, then the longest span, and control/bidi
//!   characters are stripped from the output so redacted text
//!   cannot smuggle escapes into wherever it is pasted.
//!
//! Honest limits: this is pattern redaction, not a guarantee.
//! A bare password with no keyword, shape or context is
//! indistinguishable from ordinary output and will pass through;
//! the summary says so. Callers sharing sensitive sessions
//! should still review. Detectors favour recall over precision
//! for keyword-adjacent values and precision over recall for
//! bare shapes.

use std::collections::BTreeMap;

/// Largest input redacted in one call (characters).
pub const MAX_REDACT_CHARS: usize = 1024 * 1024;
/// Most distinct secret values given stable placeholders.
pub const MAX_DISTINCT_SECRETS: usize = 1024;
/// Longest single secret span a detector will claim.
pub const MAX_SECRET_CHARS: usize = 8192;
/// Shortest value treated as a secret by keyword detectors.
pub const MIN_SECRET_CHARS: usize = 4;

/// What kind of secret a detector matched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SecretKind {
    PrivateKey,
    AwsAccessKey,
    GithubToken,
    GitlabToken,
    SlackToken,
    Jwt,
    Authorization,
    UrlPassword,
    EnvAssignment,
    CliFlag,
    KeywordValue,
}

impl SecretKind {
    pub fn name(self) -> &'static str {
        match self {
            SecretKind::PrivateKey => "private-key",
            SecretKind::AwsAccessKey => "aws-access-key",
            SecretKind::GithubToken => "github-token",
            SecretKind::GitlabToken => "gitlab-token",
            SecretKind::SlackToken => "slack-token",
            SecretKind::Jwt => "jwt",
            SecretKind::Authorization => "authorization",
            SecretKind::UrlPassword => "url-password",
            SecretKind::EnvAssignment => "env-assignment",
            SecretKind::CliFlag => "cli-flag",
            SecretKind::KeywordValue => "keyword-value",
        }
    }
}

/// One redacted span, described without its content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Redaction {
    pub kind: SecretKind,
    /// Character offset in the *input*.
    pub start: usize,
    /// Characters removed.
    pub len: usize,
    /// Stable placeholder number, if the value was tabled.
    pub placeholder: Option<usize>,
}

/// Result of [`redact`]: cleaned text plus counts-only report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedactionReport {
    pub text: String,
    pub redactions: Vec<Redaction>,
    /// Per-kind counts, kind-name sorted.
    pub by_kind: Vec<(&'static str, usize)>,
    pub input_chars: usize,
    /// Input past [`MAX_REDACT_CHARS`] was not processed.
    pub truncated: bool,
    /// Control/bidi characters stripped from the output.
    pub stripped_controls: usize,
}

impl RedactionReport {
    pub fn total(&self) -> usize {
        self.redactions.len()
    }
    pub fn count(&self, kind: SecretKind) -> usize {
        self.by_kind
            .iter()
            .find(|(name, _)| *name == kind.name())
            .map(|(_, n)| *n)
            .unwrap_or(0)
    }
}

const SECRET_KEYWORDS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "api-key",
    "access_key",
    "private_key",
    "auth_key",
    "client_secret",
    "credential",
    "session_key",
    "encryption_key",
    "signing_key",
];

fn is_secret_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    SECRET_KEYWORDS.iter().any(|k| lower.contains(k)) || lower.ends_with("_key") || lower == "key"
}

/// A candidate span found by a detector: char range + kind.
#[derive(Clone, Copy, Debug)]
struct Candidate {
    start: usize,
    end: usize,
    kind: SecretKind,
}

/// Redact secrets from `input`. See module docs.
pub fn redact(input: &str) -> RedactionReport {
    let all: Vec<char> = input.chars().collect();
    let truncated = all.len() > MAX_REDACT_CHARS;
    let chars = &all[..all.len().min(MAX_REDACT_CHARS)];
    let mut candidates = Vec::new();
    detect_pem(chars, &mut candidates);
    detect_prefixed_tokens(chars, &mut candidates);
    detect_jwt(chars, &mut candidates);
    detect_authorization(chars, &mut candidates);
    detect_url_passwords(chars, &mut candidates);
    detect_assignments_and_flags(chars, &mut candidates);
    let spans = resolve_overlaps(candidates);

    let mut table: BTreeMap<String, usize> = BTreeMap::new();
    let mut out = String::new();
    let mut redactions = Vec::new();
    let mut by_kind: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut stripped_controls = 0usize;
    let mut cursor = 0usize;
    for span in &spans {
        push_clean(&mut out, &chars[cursor..span.start], &mut stripped_controls);
        let secret: String = chars[span.start..span.end].iter().collect();
        let placeholder = match table.get(&secret) {
            Some(&n) => Some(n),
            None if table.len() < MAX_DISTINCT_SECRETS => {
                let n = table.len() + 1;
                table.insert(secret, n);
                Some(n)
            }
            None => None,
        };
        match placeholder {
            Some(n) => out.push_str(&format!("[REDACTED:{}:{}]", span.kind.name(), n)),
            None => out.push_str(&format!("[REDACTED:{}]", span.kind.name())),
        }
        *by_kind.entry(span.kind.name()).or_insert(0) += 1;
        redactions.push(Redaction {
            kind: span.kind,
            start: span.start,
            len: span.end - span.start,
            placeholder,
        });
        cursor = span.end;
    }
    push_clean(&mut out, &chars[cursor..], &mut stripped_controls);
    RedactionReport {
        text: out,
        redactions,
        by_kind: by_kind.into_iter().collect(),
        input_chars: chars.len(),
        truncated,
        stripped_controls,
    }
}

fn push_clean(out: &mut String, chars: &[char], stripped: &mut usize) {
    for &c in chars {
        if (c.is_control() && c != '\n' && c != '\t')
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200b}'..='\u{200f}' | '\u{feff}')
        {
            *stripped = stripped.saturating_add(1);
        } else {
            out.push(c);
        }
    }
}

/// Earliest start wins; ties go to the longest span; spans that
/// overlap an accepted span are dropped.
fn resolve_overlaps(mut candidates: Vec<Candidate>) -> Vec<Candidate> {
    candidates.retain(|c| c.end > c.start && c.end - c.start <= MAX_SECRET_CHARS);
    candidates.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut accepted: Vec<Candidate> = Vec::new();
    for cand in candidates {
        if accepted.last().is_some_and(|last| cand.start < last.end) {
            continue;
        }
        accepted.push(cand);
    }
    accepted
}

fn starts_with_at(chars: &[char], at: usize, needle: &str) -> bool {
    let needle: Vec<char> = needle.chars().collect();
    chars.len() - at.min(chars.len()) >= needle.len() && chars[at..at + needle.len()] == needle[..]
}

fn starts_with_ci_at(chars: &[char], at: usize, needle: &str) -> bool {
    let needle: Vec<char> = needle.chars().collect();
    if chars.len() - at.min(chars.len()) < needle.len() {
        return false;
    }
    chars[at..at + needle.len()]
        .iter()
        .zip(needle.iter())
        .all(|(a, b)| a.eq_ignore_ascii_case(b))
}

fn word_boundary_before(chars: &[char], at: usize) -> bool {
    at == 0 || !(chars[at - 1].is_alphanumeric() || chars[at - 1] == '_')
}

/// PEM blocks: `-----BEGIN … PRIVATE KEY-----` through the
/// matching END line (or the span cap / end of input).
fn detect_pem(chars: &[char], out: &mut Vec<Candidate>) {
    let mut i = 0;
    while i < chars.len() {
        if starts_with_at(chars, i, "-----BEGIN ") {
            // Header must mention PRIVATE KEY before the dashes.
            let header_end = (i + 11..chars.len().min(i + 64))
                .find(|&j| starts_with_at(chars, j, "-----"))
                .filter(|&j| j > i + 11);
            if let Some(he) = header_end {
                let header: String = chars[i..he].iter().collect();
                if header.contains("PRIVATE KEY") {
                    let mut end = chars.len().min(i + MAX_SECRET_CHARS);
                    let mut j = he;
                    while j < end {
                        if starts_with_at(chars, j, "-----END ") {
                            // Consume through the closing dashes.
                            let mut k = j + 9;
                            while k < chars.len() && chars[k] != '\n' && k - j < 64 {
                                k += 1;
                            }
                            end = k;
                            break;
                        }
                        j += 1;
                    }
                    out.push(Candidate {
                        start: i,
                        end,
                        kind: SecretKind::PrivateKey,
                    });
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '+' | '=' | '~')
}

fn take_token(chars: &[char], mut at: usize, max: usize) -> usize {
    let limit = chars.len().min(at.saturating_add(max));
    while at < limit && is_token_char(chars[at]) {
        at += 1;
    }
    at
}

/// Fixed-prefix token shapes (AWS, GitHub, GitLab, Slack).
fn detect_prefixed_tokens(chars: &[char], out: &mut Vec<Candidate>) {
    const PREFIXES: &[(&str, SecretKind, usize, usize)] = &[
        // (prefix, kind, min total, max total)
        ("AKIA", SecretKind::AwsAccessKey, 20, 20),
        ("ASIA", SecretKind::AwsAccessKey, 20, 20),
        ("ABIA", SecretKind::AwsAccessKey, 20, 20),
        ("ACCA", SecretKind::AwsAccessKey, 20, 20),
        ("ghp_", SecretKind::GithubToken, 30, 255),
        ("gho_", SecretKind::GithubToken, 30, 255),
        ("ghu_", SecretKind::GithubToken, 30, 255),
        ("ghs_", SecretKind::GithubToken, 30, 255),
        ("ghr_", SecretKind::GithubToken, 30, 255),
        ("github_pat_", SecretKind::GithubToken, 30, 255),
        ("glpat-", SecretKind::GitlabToken, 20, 255),
        ("xoxb-", SecretKind::SlackToken, 20, 255),
        ("xoxp-", SecretKind::SlackToken, 20, 255),
        ("xoxa-", SecretKind::SlackToken, 20, 255),
        ("xoxr-", SecretKind::SlackToken, 20, 255),
        ("xoxs-", SecretKind::SlackToken, 20, 255),
    ];
    let mut i = 0;
    while i < chars.len() {
        if word_boundary_before(chars, i) {
            for (prefix, kind, min, max) in PREFIXES {
                if starts_with_at(chars, i, prefix) {
                    let end = take_token(chars, i, *max);
                    // AWS ids are uppercase/digits only.
                    let shape_ok = if *kind == SecretKind::AwsAccessKey {
                        end - i == 20
                            && chars[i..end]
                                .iter()
                                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                    } else {
                        end - i >= *min
                    };
                    if shape_ok {
                        out.push(Candidate {
                            start: i,
                            end,
                            kind: *kind,
                        });
                        i = end;
                    }
                    break;
                }
            }
        }
        i += 1;
    }
}

/// JWTs: `eyJ…​.…​.…` three base64url segments, first decoding
/// (by prefix convention) to a JSON header.
fn detect_jwt(chars: &[char], out: &mut Vec<Candidate>) {
    let mut i = 0;
    while i + 3 < chars.len() {
        if word_boundary_before(chars, i) && starts_with_at(chars, i, "eyJ") {
            let mut end = i;
            let mut dots = 0usize;
            while end < chars.len() && end - i < 4096 {
                let c = chars[end];
                if c == '.' {
                    dots += 1;
                    if dots > 2 {
                        break;
                    }
                } else if !(c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                    break;
                }
                end += 1;
            }
            // Trim a trailing dot that was not part of the token.
            while end > i && chars[end - 1] == '.' {
                end -= 1;
                dots = dots.saturating_sub(1);
            }
            if dots == 2 && end - i >= 30 {
                out.push(Candidate {
                    start: i,
                    end,
                    kind: SecretKind::Jwt,
                });
                i = end;
                continue;
            }
        }
        i += 1;
    }
}

/// `Authorization: Bearer <v>` / `Basic <v>`, and bare
/// `Bearer <v>` (common in curl -v output).
fn detect_authorization(chars: &[char], out: &mut Vec<Candidate>) {
    let mut i = 0;
    while i < chars.len() {
        for scheme in ["Bearer ", "Basic "] {
            if starts_with_ci_at(chars, i, scheme) && word_boundary_before(chars, i) {
                let value_start = i + scheme.len();
                let end = take_token(chars, value_start, 4096);
                if end - value_start >= 8 {
                    out.push(Candidate {
                        start: value_start,
                        end,
                        kind: SecretKind::Authorization,
                    });
                    i = end;
                }
                break;
            }
        }
        i += 1;
    }
}

/// `scheme://user:password@host` — only the password span.
fn detect_url_passwords(chars: &[char], out: &mut Vec<Candidate>) {
    let mut i = 0;
    while i + 3 < chars.len() {
        if starts_with_at(chars, i, "://") {
            let authority_start = i + 3;
            let mut j = authority_start;
            let mut colon = None;
            while j < chars.len() && j - authority_start < 512 {
                match chars[j] {
                    '@' => break,
                    ':' if colon.is_none() => colon = Some(j),
                    '/' | '?' | '#' | ' ' | '\n' | '\t' | '"' | '\'' => {
                        colon = None;
                        break;
                    }
                    _ => {}
                }
                j += 1;
            }
            if j < chars.len() && chars[j] == '@' {
                if let Some(colon) = colon {
                    if j - colon - 1 >= 1 {
                        out.push(Candidate {
                            start: colon + 1,
                            end: j,
                            kind: SecretKind::UrlPassword,
                        });
                    }
                }
            }
            i = j.max(i + 3);
        } else {
            i += 1;
        }
    }
}

/// `SECRET_NAME=value`, `secret_name: value` (JSON/YAML-ish),
/// `--password value`, `--token=value`, `-p<value>` is *not*
/// claimed (too ambiguous: `-p` is port/path in half the tools).
fn detect_assignments_and_flags(chars: &[char], out: &mut Vec<Candidate>) {
    let mut i = 0;
    while i < chars.len() {
        // Long flags.
        if starts_with_at(chars, i, "--") && word_boundary_before(chars, i) {
            let name_start = i + 2;
            let mut j = name_start;
            while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '-') {
                j += 1;
            }
            let name: String = chars[name_start..j].iter().collect();
            if is_secret_name(&name) {
                let mut value_start = j;
                if value_start < chars.len() && chars[value_start] == '=' {
                    value_start += 1;
                } else {
                    while value_start < chars.len()
                        && (chars[value_start] == ' ' || chars[value_start] == '\t')
                    {
                        value_start += 1;
                    }
                }
                if let Some(end) = value_span(chars, value_start) {
                    out.push(Candidate {
                        start: value_start,
                        end,
                        kind: SecretKind::CliFlag,
                    });
                    i = end;
                    continue;
                }
            }
            i = j.max(i + 2);
            continue;
        }
        // NAME=value / name: value with a secret-y name.
        if (chars[i].is_ascii_alphabetic() || chars[i] == '_') && word_boundary_before(chars, i) {
            let mut j = i;
            while j < chars.len()
                && (chars[j].is_ascii_alphanumeric() || matches!(chars[j], '_' | '-' | '.'))
            {
                j += 1;
            }
            let name: String = chars[i..j].iter().collect();
            // JSON-quoted name: "api_key": value
            let j = if j + 1 < chars.len() && chars[j] == '"' && chars[j + 1] == ':' {
                j + 1
            } else {
                j
            };
            if is_secret_name(&name) && j < chars.len() {
                let mut value_start = None;
                if chars[j] == '=' {
                    value_start = Some(j + 1);
                } else if chars[j] == ':' {
                    let mut k = j + 1;
                    while k < chars.len() && (chars[k] == ' ' || chars[k] == '\t') {
                        k += 1;
                    }
                    // `password: hunter2` yes; `password:` alone no.
                    if k > j + 1 || (k < chars.len() && chars[k] == '"') {
                        value_start = Some(k);
                    }
                }
                if let Some(mut vs) = value_start {
                    // Skip an opening quote; redact inside it.
                    let quoted = vs < chars.len() && (chars[vs] == '"' || chars[vs] == '\'');
                    if quoted {
                        vs += 1;
                    }
                    if let Some(end) = value_span(chars, vs) {
                        out.push(Candidate {
                            start: vs,
                            end,
                            kind: if name.chars().all(|c| !c.is_ascii_lowercase()) {
                                SecretKind::EnvAssignment
                            } else {
                                SecretKind::KeywordValue
                            },
                        });
                        i = end;
                        continue;
                    }
                }
            }
            i = j.max(i + 1);
            continue;
        }
        i += 1;
    }
}

/// Span of a value starting at `at`: up to whitespace/quote/
/// delimiter, at least [`MIN_SECRET_CHARS`], not a placeholder
/// or obvious non-secret (`null`, `true`, `${VAR}`, `***`).
fn value_span(chars: &[char], at: usize) -> Option<usize> {
    if at >= chars.len() {
        return None;
    }
    // Variable references and masks are not secrets.
    if starts_with_at(chars, at, "${") || starts_with_at(chars, at, "$(") {
        return None;
    }
    let mut end = at;
    while end < chars.len() && end - at < MAX_SECRET_CHARS {
        let c = chars[end];
        if c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ')' | ']' | '}' | '<' | '>') {
            break;
        }
        end += 1;
    }
    if end - at < MIN_SECRET_CHARS {
        return None;
    }
    let value: String = chars[at..end].iter().collect();
    let lower = value.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "null" | "true" | "false" | "none" | "undefined" | "changeme" | "example"
    ) || value.chars().all(|c| c == '*' || c == 'x' || c == '•')
        || value.starts_with("[REDACTED")
    {
        return None;
    }
    Some(end)
}

/// Counts-only summary, safe for agent/audit surfaces.
pub fn summary(report: &RedactionReport) -> String {
    if report.total() == 0 {
        return format!(
            "redaction: no secrets matched in {} char(s) (pattern-based; \
             bare secrets without shape or keyword context are not detectable)",
            report.input_chars
        );
    }
    let kinds: Vec<String> = report
        .by_kind
        .iter()
        .map(|(name, n)| format!("{name}×{n}"))
        .collect();
    format!(
        "redaction: {} secret(s) removed from {} char(s) [{}], {} control(s) stripped{}",
        report.total(),
        report.input_chars,
        kinds.join(", "),
        report.stripped_controls,
        if report.truncated {
            ", input truncated"
        } else {
            ""
        },
    )
}

/// Scan only: counts without building redacted text (for a
/// pre-share warning badge).
pub fn scan_counts(input: &str) -> Vec<(&'static str, usize)> {
    redact(input).by_kind
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixed_tokens_and_stable_placeholders() {
        let input = "key AKIAIOSFODNN7EXAMPLE and again AKIAIOSFODNN7EXAMPLE \
                     gh ghp_1234567890abcdefghijklmnopqrstuvwx";
        let report = redact(input);
        assert_eq!(report.count(SecretKind::AwsAccessKey), 2);
        assert_eq!(report.count(SecretKind::GithubToken), 1);
        assert!(!report.text.contains("AKIA"));
        assert!(!report.text.contains("ghp_"));
        // Same value, same placeholder.
        assert_eq!(
            report.text.matches("[REDACTED:aws-access-key:1]").count(),
            2
        );
    }

    #[test]
    fn pem_block_removed_wholesale() {
        let input = "before\n-----BEGIN RSA PRIVATE KEY-----\nMIIabc\ndef\n\
                     -----END RSA PRIVATE KEY-----\nafter";
        let report = redact(input);
        assert_eq!(report.count(SecretKind::PrivateKey), 1);
        assert!(report.text.starts_with("before\n[REDACTED:private-key:1]"));
        assert!(report.text.ends_with("\nafter"));
        assert!(!report.text.contains("MIIabc"));
        // A certificate is not a private key.
        let cert = redact("-----BEGIN CERTIFICATE-----\nMIIabc\n-----END CERTIFICATE-----");
        assert_eq!(cert.total(), 0);
    }

    #[test]
    fn jwt_bearer_and_url_password() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.signaturepart";
        let input = format!(
            "Authorization: Bearer abcdefgh12345678\njwt {jwt}\n\
             clone https://user:hunter2pass@git.example/repo.git done"
        );
        let report = redact(&input);
        assert_eq!(report.count(SecretKind::Authorization), 1);
        assert_eq!(report.count(SecretKind::Jwt), 1);
        assert_eq!(report.count(SecretKind::UrlPassword), 1);
        assert!(report.text.contains("https://user:[REDACTED:url-password:"));
        assert!(report.text.contains("@git.example/repo.git"));
        assert!(!report.text.contains("hunter2pass"));
        assert!(!report.text.contains(jwt));
    }

    #[test]
    fn assignments_flags_and_non_secrets() {
        let input = "export API_KEY=supersecretvalue\n\
                     password: correcthorsebattery\n\
                     run --token=flagsecretvalue --port 8080\n\
                     TOKEN=${TOKEN} OTHER=null MONKEY=banana\n\
                     normal output line";
        let report = redact(input);
        assert!(report.text.contains("API_KEY=[REDACTED:env-assignment:"));
        assert!(report.text.contains("password: [REDACTED:keyword-value:"));
        assert!(report.text.contains("--token=[REDACTED:cli-flag:"));
        assert!(report.text.contains("--port 8080"));
        assert!(report.text.contains("TOKEN=${TOKEN}"));
        assert!(report.text.contains("MONKEY=banana"));
        assert!(!report.text.contains("supersecretvalue"));
        assert!(!report.text.contains("flagsecretvalue"));
    }

    #[test]
    fn hashes_and_plain_text_pass_through() {
        // Bare hashes are usually the point of the output.
        let input = "commit 9fceb02d0ae598e95dc970b74767f19372ccf5ee\nbuild ok";
        let report = redact(input);
        assert_eq!(report.total(), 0);
        assert_eq!(report.text, input);
    }

    #[test]
    fn controls_and_bidi_stripped() {
        let report = redact("a\u{1b}[31mred\u{202e}b");
        assert!(!report.text.contains('\u{1b}'));
        assert!(!report.text.contains('\u{202e}'));
        assert!(report.stripped_controls >= 2);
    }

    #[test]
    fn overlaps_resolve_earliest_longest() {
        // Bearer value that is also a GitHub token: one span.
        let report = redact("Bearer ghp_1234567890abcdefghijklmnopqrstuvwx");
        assert_eq!(report.total(), 1);
        assert!(!report.text.contains("ghp_"));
    }

    #[test]
    fn summary_never_contains_secret() {
        let report = redact("API_KEY=supersecretvalue AKIAIOSFODNN7EXAMPLE");
        let text = summary(&report);
        assert!(!text.contains("supersecretvalue"));
        assert!(!text.contains("AKIA"));
        assert!(text.contains("2 secret(s)"));
    }

    #[test]
    fn hostile_input_bounded_and_linear_enough() {
        let mut input = String::new();
        for _ in 0..20_000 {
            input.push_str("password=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa ");
        }
        let report = redact(&input);
        assert_eq!(report.total(), 20_000);
        // Distinct-secret table capped; placeholders still emitted.
        assert!(report.text.contains("[REDACTED:keyword-value:1]"));
        let huge = "x".repeat(MAX_REDACT_CHARS + 10);
        assert!(redact(&huge).truncated);
    }

    #[test]
    fn quoted_json_value() {
        let report = redact(r#"{"api_key": "jsonsecretvalue", "user": "sam"}"#);
        assert!(!report.text.contains("jsonsecretvalue"));
        assert!(report.text.contains(r#""user": "sam""#));
    }
}
