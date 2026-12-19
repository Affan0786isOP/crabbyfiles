//! Transport/request-metadata security policies that sit next
//! to [`crate::web_security`] (CSP/CORS/SRI/mixed content):
//! HTTP Strict Transport Security, Referrer-Policy, and
//! `X-Content-Type-Options: nosniff` MIME blocking.
//!
//! Before this module none of the three existed: a site that
//! sent `Strict-Transport-Security` was still reachable over
//! plain http on the next typed/linked navigation (sslstrip
//! surface), no `Referer` header was ever sent (sites that
//! gate on it, and CSRF referer checks, saw a header real
//! browsers always send under the default policy), and a
//! `nosniff` script/stylesheet response was executed/applied
//! whatever its `Content-Type` said (the exact MIME-confusion
//! XSS nosniff exists to stop).
//!
//! What is real:
//! * HSTS (RFC 6797): `Strict-Transport-Security` is observed
//!   only on https responses, first header wins, `max-age`
//!   required (quoted or bare, digits only, clamped to two
//!   years), `includeSubDomains`, `max-age=0` removes the
//!   host's own policy, IP-literal/localhost hosts ignored,
//!   entry cap with soonest-expiry eviction, persisted by
//!   [`crate::netstate`] next to the cookie jar. Known-host
//!   http URLs are rewritten to https before any network
//!   traffic (navigations, subresources, `fetch()`, redirect
//!   hops) in the engine fetch choke points.
//! * Referrer-Policy: all eight policies, header parsing
//!   (comma list, last recognized token wins), `<meta
//!   name="referrer">`, per-element `referrerpolicy` /
//!   `rel="noreferrer"` where the loader captures them, and
//!   the fetch() `referrer`/`referrerPolicy` init. Default is
//!   `strict-origin-when-cross-origin`, the modern browser
//!   default. Fragments and userinfo never leave; downgrade
//!   (https page to http target) suppresses or trims exactly
//!   as each policy requires.
//! * nosniff: script/worker loads require a JavaScript MIME
//!   essence and stylesheet loads require `text/css` when the
//!   response carries `X-Content-Type-Options: nosniff`
//!   (Fetch/MIME-sniffing spec lists); a missing or wrong
//!   type blocks the load instead of sniffing.
//!
//! Honest limits: no HSTS preload list (a first visit to a
//! host that was never seen over https can still start on
//! http if the user/link asks for http, exactly like a
//! browser without the host in its preload list); no
//! `Permissions-Policy`, COOP/COEP/CORP, or
//! `X-Frame-Options` enforcement yet (there is no iframe
//! model to frame-bust, and no powerful-feature surface for
//! Permissions-Policy to gate beyond the existing permission
//! planner); referrer policy of a stylesheet's own `@import`
//! chain uses the document policy (the CSS `referrerpolicy`
//! descriptor is not modeled).

use std::collections::HashMap;

use crate::url::{is_local_host, parse_absolute, ParsedUrl};

/// Hostile-input caps.
pub const MAX_HSTS_ENTRIES: usize = 1024;
pub const MAX_HSTS_MAX_AGE_SECS: i64 = 2 * 365 * 24 * 60 * 60;
pub const MAX_REFERRER_BYTES: usize = 8192;

// ------------------------------------------------------------------ referrer policy

/// Referrer-Policy values (W3C Referrer Policy). The empty
/// string in markup means "use the document/default policy"
/// and is represented by callers keeping their current value,
/// not by a variant here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReferrerPolicy {
    NoReferrer,
    NoReferrerWhenDowngrade,
    Origin,
    OriginWhenCrossOrigin,
    SameOrigin,
    StrictOrigin,
    #[default]
    StrictOriginWhenCrossOrigin,
    UnsafeUrl,
}

impl ReferrerPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            ReferrerPolicy::NoReferrer => "no-referrer",
            ReferrerPolicy::NoReferrerWhenDowngrade => "no-referrer-when-downgrade",
            ReferrerPolicy::Origin => "origin",
            ReferrerPolicy::OriginWhenCrossOrigin => "origin-when-cross-origin",
            ReferrerPolicy::SameOrigin => "same-origin",
            ReferrerPolicy::StrictOrigin => "strict-origin",
            ReferrerPolicy::StrictOriginWhenCrossOrigin => "strict-origin-when-cross-origin",
            ReferrerPolicy::UnsafeUrl => "unsafe-url",
        }
    }

    /// Parse one policy token (attribute value). Empty or
    /// unrecognized values return `None` (caller keeps the
    /// inherited policy, per spec).
    pub fn parse_token(value: &str) -> Option<ReferrerPolicy> {
        Some(match value.trim().to_ascii_lowercase().as_str() {
            "no-referrer" => ReferrerPolicy::NoReferrer,
            "no-referrer-when-downgrade" => ReferrerPolicy::NoReferrerWhenDowngrade,
            "origin" => ReferrerPolicy::Origin,
            "origin-when-cross-origin" => ReferrerPolicy::OriginWhenCrossOrigin,
            "same-origin" => ReferrerPolicy::SameOrigin,
            "strict-origin" => ReferrerPolicy::StrictOrigin,
            "strict-origin-when-cross-origin" => ReferrerPolicy::StrictOriginWhenCrossOrigin,
            "unsafe-url" => ReferrerPolicy::UnsafeUrl,
            _ => return None,
        })
    }

    /// Parse a `Referrer-Policy` header / meta content value:
    /// a comma-separated list where the last recognized token
    /// wins (so a site can list a fallback then a newer
    /// policy). `None` when nothing is recognized.
    pub fn parse_header(value: &str) -> Option<ReferrerPolicy> {
        let mut found = None;
        for token in value.split(',').take(16) {
            if let Some(policy) = ReferrerPolicy::parse_token(token) {
                found = Some(policy);
            }
        }
        found
    }

    /// Policy from response headers (last header wins, each
    /// parsed as a token list).
    pub fn from_headers(headers: &[(String, String)]) -> Option<ReferrerPolicy> {
        let mut found = None;
        for (name, value) in headers {
            if name.eq_ignore_ascii_case("referrer-policy") {
                if let Some(policy) = ReferrerPolicy::parse_header(value) {
                    found = Some(policy);
                }
            }
        }
        found
    }
}

fn effective_port(url: &ParsedUrl) -> u16 {
    url.port
        .unwrap_or(if url.scheme == "https" { 443 } else { 80 })
}

fn same_origin(a: &ParsedUrl, b: &ParsedUrl) -> bool {
    a.scheme == b.scheme && a.host == b.host && effective_port(a) == effective_port(b)
}

/// https referrer to a non-trustworthy http target. Loopback
/// http is potentially trustworthy, so it is not a downgrade.
fn is_downgrade(referrer: &ParsedUrl, target: &ParsedUrl) -> bool {
    referrer.scheme == "https" && target.scheme == "http" && !is_local_host(&target.host)
}

/// Full referrer URL with fragment and any userinfo removed.
/// `ParsedUrl` does not model userinfo separately, so an
/// authority containing `@` is rebuilt from the parsed parts
/// (which drops it) rather than echoing the raw string.
fn full_referrer(referrer: &ParsedUrl) -> String {
    let mut out = referrer.origin();
    out.push_str(&referrer.path);
    if let Some(query) = &referrer.query {
        out.push('?');
        out.push_str(query);
    }
    out
}

fn origin_referrer(referrer: &ParsedUrl) -> String {
    format!("{}/", referrer.origin())
}

/// Compute the `Referer` header value for a request from
/// `referrer_url` (the document/worker issuing it) to
/// `target_url` under `policy`. `None` means send no header.
/// Only http/https referrers and targets participate; a
/// `file:`/`data:` document never leaks its URL.
pub fn referrer_header(
    policy: ReferrerPolicy,
    referrer_url: &str,
    target_url: &str,
) -> Option<String> {
    if referrer_url.len() > MAX_REFERRER_BYTES {
        return None;
    }
    let referrer = parse_absolute(referrer_url)?;
    let target = parse_absolute(target_url)?;
    if !matches!(referrer.scheme.as_str(), "http" | "https")
        || !matches!(target.scheme.as_str(), "http" | "https")
    {
        return None;
    }
    let same = same_origin(&referrer, &target);
    let downgrade = is_downgrade(&referrer, &target);
    let value = match policy {
        ReferrerPolicy::NoReferrer => return None,
        ReferrerPolicy::NoReferrerWhenDowngrade => {
            if downgrade {
                return None;
            }
            full_referrer(&referrer)
        }
        ReferrerPolicy::Origin => origin_referrer(&referrer),
        ReferrerPolicy::OriginWhenCrossOrigin => {
            if same {
                full_referrer(&referrer)
            } else {
                origin_referrer(&referrer)
            }
        }
        ReferrerPolicy::SameOrigin => {
            if !same {
                return None;
            }
            full_referrer(&referrer)
        }
        ReferrerPolicy::StrictOrigin => {
            if downgrade {
                return None;
            }
            origin_referrer(&referrer)
        }
        ReferrerPolicy::StrictOriginWhenCrossOrigin => {
            if downgrade {
                return None;
            }
            if same {
                full_referrer(&referrer)
            } else {
                origin_referrer(&referrer)
            }
        }
        ReferrerPolicy::UnsafeUrl => full_referrer(&referrer),
    };
    // Header-splitting guard: a referrer with raw CR/LF/space
    // (hostile authored URL that survived parsing) is dropped
    // whole rather than escaped into a different URL.
    if value.contains(['\r', '\n', '\0', ' ']) || value.len() > MAX_REFERRER_BYTES {
        return None;
    }
    Some(value)
}

// ------------------------------------------------------------------ HSTS

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HstsEntry {
    expiry_unix: i64,
    include_subdomains: bool,
}

/// Known-host HSTS policies (RFC 6797 section 8). Keyed by
/// lowercase host; subdomain coverage comes from an ancestor
/// entry with `includeSubDomains`.
#[derive(Clone, Debug, Default)]
pub struct HstsStore {
    entries: HashMap<String, HstsEntry>,
}

fn is_ip_literal(host: &str) -> bool {
    host.parse::<std::net::IpAddr>().is_ok()
}

/// Hosts HSTS may apply to: real DNS names only. RFC 6797
/// ignores IP literals; localhost is excluded too (it is
/// already potentially trustworthy, and pinning it would
/// break local development servers).
fn hsts_host_ok(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.contains('.')
        && !is_ip_literal(host)
        && !is_local_host(host)
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-'])
        && !host.contains("..")
}

impl HstsStore {
    pub fn new() -> Self {
        HstsStore::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) -> usize {
        let n = self.entries.len();
        self.entries.clear();
        n
    }

    fn prune_expired(&mut self, now_unix: i64) {
        self.entries.retain(|_, e| e.expiry_unix > now_unix);
    }

    /// Observe a response's `Strict-Transport-Security`
    /// header. Only https responses count (an http response
    /// must not be able to pin or unpin a host), only the
    /// first STS header is processed, and a malformed header
    /// (no `max-age`, duplicate directives, non-digit
    /// max-age) is ignored whole. Returns true when the
    /// store changed (caller persists).
    pub fn observe_response(
        &mut self,
        response_url: &str,
        headers: &[(String, String)],
        now_unix: i64,
    ) -> bool {
        let Some(parsed) = parse_absolute(response_url) else {
            return false;
        };
        if parsed.scheme != "https" || !hsts_host_ok(&parsed.host) {
            return false;
        }
        let Some((_, value)) = headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("strict-transport-security"))
        else {
            return false;
        };
        if value.len() > 1024 {
            return false;
        }
        let mut max_age: Option<i64> = None;
        let mut include_subdomains = false;
        let mut seen_include = false;
        for directive in value.split(';') {
            let directive = directive.trim();
            if directive.is_empty() {
                continue;
            }
            let (name, arg) = match directive.split_once('=') {
                Some((name, arg)) => (name.trim(), Some(arg.trim())),
                None => (directive, None),
            };
            match name.to_ascii_lowercase().as_str() {
                "max-age" => {
                    if max_age.is_some() {
                        return false; // duplicate directive: invalid header
                    }
                    let Some(arg) = arg else { return false };
                    let arg = arg
                        .strip_prefix('"')
                        .and_then(|a| a.strip_suffix('"'))
                        .unwrap_or(arg);
                    if arg.is_empty() || !arg.bytes().all(|b| b.is_ascii_digit()) {
                        return false;
                    }
                    // Saturating parse: a 40-digit max-age is
                    // clamped, not an overflow or a rejection.
                    let mut secs: i64 = 0;
                    for digit in arg.bytes() {
                        secs = secs
                            .saturating_mul(10)
                            .saturating_add(i64::from(digit - b'0'));
                        if secs >= MAX_HSTS_MAX_AGE_SECS {
                            secs = MAX_HSTS_MAX_AGE_SECS;
                            break;
                        }
                    }
                    max_age = Some(secs);
                }
                "includesubdomains" => {
                    if seen_include {
                        return false;
                    }
                    seen_include = true;
                    include_subdomains = true;
                }
                // `preload` and unknown directives are ignored
                // (no preload list is shipped; see module docs).
                _ => {}
            }
        }
        let Some(max_age) = max_age else {
            return false;
        };
        self.prune_expired(now_unix);
        if max_age == 0 {
            // Removes this host's own policy. An ancestor's
            // includeSubDomains policy still applies, as in
            // browsers: a subdomain cannot unpin its parent.
            return self.entries.remove(&parsed.host).is_some();
        }
        let entry = HstsEntry {
            expiry_unix: now_unix.saturating_add(max_age),
            include_subdomains,
        };
        let changed = self.entries.get(&parsed.host) != Some(&entry);
        if !self.entries.contains_key(&parsed.host) && self.entries.len() >= MAX_HSTS_ENTRIES {
            // Evict the soonest-expiring entry rather than
            // refusing the new pin outright.
            if let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.expiry_unix)
                .map(|(host, _)| host.clone())
            {
                self.entries.remove(&victim);
            }
        }
        self.entries.insert(parsed.host, entry);
        changed
    }

    /// Is `host` pinned to https at `now_unix` (exact entry,
    /// or an ancestor with `includeSubDomains`)?
    pub fn is_pinned(&mut self, host: &str, now_unix: i64) -> bool {
        self.prune_expired(now_unix);
        let host = host.to_ascii_lowercase();
        if self.entries.contains_key(&host) {
            return true;
        }
        let mut rest = host.as_str();
        while let Some((_, parent)) = rest.split_once('.') {
            if let Some(entry) = self.entries.get(parent) {
                if entry.include_subdomains {
                    return true;
                }
            }
            rest = parent;
        }
        false
    }

    /// Rewrite an http URL to https when its host is pinned.
    /// Port 80 becomes the https default; any other explicit
    /// port is kept (RFC 6797 section 8.3). `None` when no
    /// rewrite applies.
    pub fn upgrade_url(&mut self, url: &str, now_unix: i64) -> Option<String> {
        let parsed = parse_absolute(url)?;
        if parsed.scheme != "http" || !self.is_pinned(&parsed.host, now_unix) {
            return None;
        }
        let mut upgraded = parsed.clone();
        upgraded.scheme = "https".to_string();
        if upgraded.port == Some(80) {
            upgraded.port = None;
        }
        Some(upgraded.display())
    }

    /// Tab-separated `host \t expiry \t include-subdomains`
    /// lines, sorted for stable diffs. Same on-disk shape as
    /// the cookie jar file.
    pub fn serialize(&self, now_unix: i64) -> String {
        let mut rows: Vec<(&String, &HstsEntry)> = self
            .entries
            .iter()
            .filter(|(_, e)| e.expiry_unix > now_unix)
            .collect();
        rows.sort_by(|a, b| a.0.cmp(b.0));
        let mut out = String::new();
        for (host, entry) in rows {
            out.push_str(&format!(
                "{host}\t{}\t{}\n",
                entry.expiry_unix,
                u8::from(entry.include_subdomains)
            ));
        }
        out
    }

    /// Load a serialized store. Hostile/corrupt lines are
    /// skipped, never fatal; expiry is clamped to the same
    /// two-year ceiling as a live header.
    pub fn deserialize(text: &str, now_unix: i64) -> HstsStore {
        let mut store = HstsStore::new();
        for line in text.lines().take(MAX_HSTS_ENTRIES * 2) {
            let mut parts = line.split('\t');
            let (Some(host), Some(expiry), Some(include)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let host = host.trim().to_ascii_lowercase();
            let Ok(expiry) = expiry.trim().parse::<i64>() else {
                continue;
            };
            if !hsts_host_ok(&host) || expiry <= now_unix {
                continue;
            }
            if store.entries.len() >= MAX_HSTS_ENTRIES && !store.entries.contains_key(&host) {
                continue;
            }
            store.entries.insert(
                host,
                HstsEntry {
                    expiry_unix: expiry.min(now_unix.saturating_add(MAX_HSTS_MAX_AGE_SECS)),
                    include_subdomains: include.trim() == "1",
                },
            );
        }
        store
    }
}

// ------------------------------------------------------------------ nosniff

/// JavaScript MIME type essences (MIME Sniffing spec).
const JS_MIME_ESSENCES: &[&str] = &[
    "application/ecmascript",
    "application/javascript",
    "application/x-ecmascript",
    "application/x-javascript",
    "text/ecmascript",
    "text/javascript",
    "text/javascript1.0",
    "text/javascript1.1",
    "text/javascript1.2",
    "text/javascript1.3",
    "text/javascript1.4",
    "text/javascript1.5",
    "text/jscript",
    "text/livescript",
    "text/x-ecmascript",
    "text/x-javascript",
];

/// What a nosniff check is guarding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NosniffKind {
    Script,
    Style,
}

impl NosniffKind {
    fn label(self) -> &'static str {
        match self {
            NosniffKind::Script => "script",
            NosniffKind::Style => "stylesheet",
        }
    }
    fn mime_ok(self, essence: &str) -> bool {
        match self {
            NosniffKind::Script => JS_MIME_ESSENCES.contains(&essence),
            NosniffKind::Style => essence == "text/css",
        }
    }
}

pub fn has_nosniff(headers: &[(String, String)]) -> bool {
    headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("x-content-type-options")
            && value.trim().eq_ignore_ascii_case("nosniff")
    })
}

/// MIME essence of the response `Content-Type` (lowercase,
/// parameters stripped), or empty when absent.
pub fn content_type_essence(headers: &[(String, String)]) -> String {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map(|(_, value)| {
            value
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
        .unwrap_or_default()
}

/// `Some(reason)` when `nosniff` blocks this load: the
/// response declared `X-Content-Type-Options: nosniff` and
/// its Content-Type is not a valid essence for the kind
/// (missing type blocks too; sniffing is exactly what the
/// header forbids). Without nosniff this never blocks --
/// the engine's existing content-type gating applies.
pub fn nosniff_block(headers: &[(String, String)], kind: NosniffKind) -> Option<String> {
    if !has_nosniff(headers) {
        return None;
    }
    let essence = content_type_essence(headers);
    if kind.mime_ok(&essence) {
        None
    } else {
        Some(format!(
            "{} blocked by X-Content-Type-Options: nosniff (Content-Type: {})",
            kind.label(),
            if essence.is_empty() {
                "missing"
            } else {
                essence.as_str()
            }
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn referrer_default_policy_matrix() {
        let p = ReferrerPolicy::default();
        assert_eq!(p, ReferrerPolicy::StrictOriginWhenCrossOrigin);
        // Same-origin: full URL minus fragment.
        assert_eq!(
            referrer_header(
                p,
                "https://example.com/a/b?x=1#frag",
                "https://example.com/c"
            ),
            Some("https://example.com/a/b?x=1".into())
        );
        // Cross-origin: origin only.
        assert_eq!(
            referrer_header(p, "https://example.com/a?x=1", "https://other.example/c"),
            Some("https://example.com/".into())
        );
        // Downgrade: nothing.
        assert_eq!(
            referrer_header(p, "https://example.com/a", "http://example.com/c"),
            None
        );
        // Loopback http is trustworthy, not a downgrade.
        assert_eq!(
            referrer_header(p, "https://example.com/a", "http://127.0.0.1:8080/c"),
            Some("https://example.com/".into())
        );
    }

    #[test]
    fn referrer_each_policy() {
        let from = "https://example.com/secret?token=1";
        let cross = "https://other.example/";
        let down = "http://other.example/";
        let same = "https://example.com/other";
        assert_eq!(
            referrer_header(ReferrerPolicy::NoReferrer, from, same),
            None
        );
        assert_eq!(
            referrer_header(ReferrerPolicy::NoReferrerWhenDowngrade, from, cross),
            Some(from.into())
        );
        assert_eq!(
            referrer_header(ReferrerPolicy::NoReferrerWhenDowngrade, from, down),
            None
        );
        assert_eq!(
            referrer_header(ReferrerPolicy::Origin, from, same),
            Some("https://example.com/".into())
        );
        assert_eq!(
            referrer_header(ReferrerPolicy::OriginWhenCrossOrigin, from, same),
            Some(from.into())
        );
        assert_eq!(
            referrer_header(ReferrerPolicy::OriginWhenCrossOrigin, from, cross),
            Some("https://example.com/".into())
        );
        assert_eq!(
            referrer_header(ReferrerPolicy::SameOrigin, from, cross),
            None
        );
        assert_eq!(
            referrer_header(ReferrerPolicy::StrictOrigin, from, down),
            None
        );
        assert_eq!(
            referrer_header(ReferrerPolicy::UnsafeUrl, from, down),
            Some(from.into())
        );
        // Non-web referrers/targets never participate.
        assert_eq!(
            referrer_header(ReferrerPolicy::UnsafeUrl, "file:///home/u/secret", same),
            None
        );
        assert_eq!(
            referrer_header(ReferrerPolicy::UnsafeUrl, from, "data:text/html,x"),
            None
        );
    }

    #[test]
    fn referrer_policy_parsing() {
        assert_eq!(
            ReferrerPolicy::parse_header("unsafe-url, strict-origin"),
            Some(ReferrerPolicy::StrictOrigin)
        );
        assert_eq!(
            ReferrerPolicy::parse_header("bogus, same-origin, also-bogus"),
            Some(ReferrerPolicy::SameOrigin)
        );
        assert_eq!(ReferrerPolicy::parse_header("bogus"), None);
        assert_eq!(ReferrerPolicy::parse_token(""), None);
        assert_eq!(
            ReferrerPolicy::from_headers(&headers(&[
                ("Referrer-Policy", "no-referrer"),
                ("referrer-policy", "origin"),
            ])),
            Some(ReferrerPolicy::Origin)
        );
    }

    #[test]
    fn hsts_observe_and_upgrade() {
        let mut store = HstsStore::new();
        assert!(store.observe_response(
            "https://example.com/",
            &headers(&[(
                "Strict-Transport-Security",
                "max-age=31536000; includeSubDomains"
            )]),
            NOW
        ));
        assert_eq!(
            store
                .upgrade_url("http://example.com/path?q=1", NOW)
                .as_deref(),
            Some("https://example.com/path?q=1")
        );
        assert_eq!(
            store
                .upgrade_url("http://deep.sub.example.com:80/a", NOW)
                .as_deref(),
            Some("https://deep.sub.example.com/a")
        );
        // Non-80 explicit port is kept.
        assert_eq!(
            store
                .upgrade_url("http://example.com:8080/a", NOW)
                .as_deref(),
            Some("https://example.com:8080/a")
        );
        assert_eq!(store.upgrade_url("http://other.example/", NOW), None);
        assert_eq!(store.upgrade_url("https://example.com/", NOW), None);
        // Expired pin no longer upgrades.
        assert_eq!(
            store.upgrade_url("http://example.com/", NOW + 31_536_001),
            None
        );
    }

    #[test]
    fn hsts_without_include_subdomains_is_host_only() {
        let mut store = HstsStore::new();
        store.observe_response(
            "https://example.com/",
            &headers(&[("strict-transport-security", "max-age=3600")]),
            NOW,
        );
        assert!(store.is_pinned("example.com", NOW));
        assert!(!store.is_pinned("sub.example.com", NOW));
        assert!(!store.is_pinned("badexample.com", NOW));
        assert!(!store.is_pinned("example.com.evil.example", NOW));
    }

    #[test]
    fn hsts_rejects_http_malformed_and_ip() {
        let mut store = HstsStore::new();
        let sts = headers(&[("Strict-Transport-Security", "max-age=3600")]);
        // http response cannot pin.
        assert!(!store.observe_response("http://example.com/", &sts, NOW));
        // IP literal / localhost ignored.
        assert!(!store.observe_response("https://127.0.0.1/", &sts, NOW));
        assert!(!store.observe_response("https://localhost/", &sts, NOW));
        for bad in [
            "includeSubDomains",
            "max-age=",
            "max-age=-5",
            "max-age=12x",
            "max-age=10; max-age=20",
            "max-age=10; includeSubDomains; includeSubDomains",
        ] {
            assert!(
                !store.observe_response(
                    "https://example.com/",
                    &headers(&[("Strict-Transport-Security", bad)]),
                    NOW
                ),
                "{bad}"
            );
        }
        assert!(store.is_empty());
        // Quoted max-age and unknown directives are fine;
        // absurd max-age clamps instead of overflowing.
        assert!(store.observe_response(
            "https://example.com/",
            &headers(&[(
                "Strict-Transport-Security",
                "max-age=\"99999999999999999999999\"; preload; future-thing=1"
            )]),
            NOW
        ));
        assert!(store.is_pinned("example.com", NOW + MAX_HSTS_MAX_AGE_SECS - 1));
        assert!(!store.is_pinned("example.com", NOW + MAX_HSTS_MAX_AGE_SECS + 1));
    }

    #[test]
    fn hsts_max_age_zero_removes_own_policy_only() {
        let mut store = HstsStore::new();
        store.observe_response(
            "https://example.com/",
            &headers(&[(
                "Strict-Transport-Security",
                "max-age=3600; includeSubDomains",
            )]),
            NOW,
        );
        store.observe_response(
            "https://sub.example.com/",
            &headers(&[("Strict-Transport-Security", "max-age=3600")]),
            NOW,
        );
        // Subdomain tries to unpin itself: parent policy stands.
        assert!(store.observe_response(
            "https://sub.example.com/",
            &headers(&[("Strict-Transport-Security", "max-age=0")]),
            NOW
        ));
        assert!(store.is_pinned("sub.example.com", NOW));
        // Parent unpins: everything goes.
        assert!(store.observe_response(
            "https://example.com/",
            &headers(&[("Strict-Transport-Security", "max-age=0")]),
            NOW
        ));
        assert!(!store.is_pinned("example.com", NOW));
        assert!(!store.is_pinned("sub.example.com", NOW));
    }

    #[test]
    fn hsts_first_header_wins_and_serialize_roundtrip() {
        let mut store = HstsStore::new();
        store.observe_response(
            "https://example.com/",
            &headers(&[
                ("Strict-Transport-Security", "max-age=3600"),
                ("Strict-Transport-Security", "max-age=0"),
            ]),
            NOW,
        );
        assert!(store.is_pinned("example.com", NOW));
        store.observe_response(
            "https://other.example/",
            &headers(&[(
                "Strict-Transport-Security",
                "max-age=7200; includeSubDomains",
            )]),
            NOW,
        );
        let text = store.serialize(NOW);
        let mut loaded = HstsStore::deserialize(&text, NOW);
        assert_eq!(loaded.len(), 2);
        assert!(loaded.is_pinned("sub.other.example", NOW));
        // Hostile lines are skipped, expiry clamped.
        let hostile = format!(
            "evil\t{}\t1\nno-tabs-here\nexample.com\t{}\t1\n127.0.0.1\t{}\t1\n",
            NOW + 999_999_999,
            NOW + 999_999_999,
            NOW + 3600
        );
        let mut loaded = HstsStore::deserialize(&hostile, NOW);
        assert_eq!(loaded.len(), 1);
        assert!(!loaded.is_pinned("example.com", NOW + MAX_HSTS_MAX_AGE_SECS + 1));
    }

    #[test]
    fn hsts_entry_cap_evicts_soonest_expiry() {
        let mut store = HstsStore::new();
        for i in 0..MAX_HSTS_ENTRIES {
            store.observe_response(
                &format!("https://h{i}.example/"),
                &headers(&[(
                    "Strict-Transport-Security",
                    &format!("max-age={}", 3600 + i),
                )]),
                NOW,
            );
        }
        assert_eq!(store.len(), MAX_HSTS_ENTRIES);
        store.observe_response(
            "https://new.example/",
            &headers(&[("Strict-Transport-Security", "max-age=99999")]),
            NOW,
        );
        assert_eq!(store.len(), MAX_HSTS_ENTRIES);
        assert!(store.is_pinned("new.example", NOW));
        assert!(!store.is_pinned("h0.example", NOW));
    }

    #[test]
    fn nosniff_script_and_style() {
        let ok_script = headers(&[
            ("X-Content-Type-Options", "nosniff"),
            ("Content-Type", "text/javascript; charset=utf-8"),
        ]);
        assert_eq!(nosniff_block(&ok_script, NosniffKind::Script), None);
        let html_script = headers(&[
            ("x-content-type-options", "NoSniff"),
            ("content-type", "text/html"),
        ]);
        assert!(nosniff_block(&html_script, NosniffKind::Script).is_some());
        let no_type = headers(&[("X-Content-Type-Options", "nosniff")]);
        assert!(nosniff_block(&no_type, NosniffKind::Script).is_some());
        assert!(nosniff_block(&no_type, NosniffKind::Style).is_some());
        let ok_style = headers(&[
            ("X-Content-Type-Options", "nosniff"),
            ("Content-Type", "text/css"),
        ]);
        assert_eq!(nosniff_block(&ok_style, NosniffKind::Style), None);
        // text/plain stylesheet under nosniff blocks; without
        // nosniff nothing here blocks (existing gating applies).
        let plain_style = headers(&[
            ("X-Content-Type-Options", "nosniff"),
            ("Content-Type", "text/plain"),
        ]);
        assert!(nosniff_block(&plain_style, NosniffKind::Style).is_some());
        let no_header = headers(&[("Content-Type", "text/html")]);
        assert_eq!(nosniff_block(&no_header, NosniffKind::Script), None);
    }
}
