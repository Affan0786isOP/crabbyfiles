//! Live CalDAV sync: HTTPS transport + one-round sync engine.
//!
//! [`crate::caldav`] builds requests and plans actions;
//! [`crate::sync_session`] owns state transitions. This module
//! is the host wiring between them: it executes requests over
//! the foundation TLS 1.3 client (HTTPS only; plain HTTP only
//! for loopback test servers, enforced by
//! [`ServerUrl::parse`]), runs discovery
//! (principal -> calendar-home-set -> calendar list), plans
//! one round against an RFC 6578 sync-collection listing
//! (initial sync with an empty token, then incremental rounds
//! carrying the stored token; full calendar-query listing as
//! the fallback for servers without sync-collection, expired
//! tokens, truncated replies, or a round that must relearn an
//! ETag), and applies uploads (conditional PUT), downloads
//! (calendar-multiget), and deletes (conditional DELETE). The
//! sync token advances only when the whole round applied
//! cleanly, so a partial round replays idempotently.
//!
//! Safety rules:
//! - The credential is supplied per sync by the caller, sent
//!   only as an Authorization header to the configured
//!   origin, never persisted, and scrubbed from error text.
//!   Authentication negotiates per [`crate::dav_auth`]:
//!   Basic/Digest for passwords, Bearer for OAuth tokens.
//! - Redirects are followed only within the same origin,
//!   except the unauthenticated `/.well-known/caldav`
//!   discovery probe (RFC 6764), which carries no credential
//!   and may land on the provider's real DAV host (iCloud
//!   style); authenticated requests then go to that origin.
//! - Conflicts (both sides changed, 412) are recorded in the
//!   session for explicit user resolution; nothing is
//!   silently overwritten.
//! - Local edits are detected by content hash, so GUI edits
//!   made between rounds upload even though the GUI does not
//!   mark every mutation dirty by hand.
//! - Response bodies are capped; a hostile server cannot
//!   exhaust memory.

use std::collections::BTreeMap;
use std::io::{Read, Write};

use crate::caldav::{
    calendar_home_request, calendar_list_request, calendar_multiget_request,
    calendar_query_request, calendar_sync_token_request, classify_status, delete_event_request,
    first_href, parse_multistatus, plan_sync, principal_discovery_request, put_event_request_to,
    sync_collection_request, CalDavRequest, LocalState, RemoteResource, ResponseClass, ServerUrl,
    SyncAction,
};
use crate::datetime::DateTime;
use crate::dav_auth::{
    best_digest_challenge, parse_challenges, preemptive_header, AuthMode, DavCredential,
    DigestResponder,
};
use crate::ics::{parse_ics, write_ics};
use crate::model::{Calendar, CalendarStore};
use crate::persist::CalDavMeta;
use crate::sync_session::{SyncOutcome, SyncSession};

pub const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalDavResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl CalDavResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Transport seam: production is [`HttpsTransport`]; tests use
/// scripted mocks and a loopback HTTP server. Implementations
/// must not log the Authorization header. `authorization` is
/// `None` for the unauthenticated well-known discovery probe
/// and for Digest mode before the server challenges.
pub trait CalDavTransport {
    fn send(
        &self,
        request: &CalDavRequest,
        authorization: Option<&str>,
    ) -> Result<CalDavResponse, String>;
}

/// Production transport over the foundation TLS 1.3 client.
/// Plain HTTP is refused except loopback (local test servers).
pub struct HttpsTransport;

impl CalDavTransport for HttpsTransport {
    fn send(
        &self,
        request: &CalDavRequest,
        authorization: Option<&str>,
    ) -> Result<CalDavResponse, String> {
        let url = ServerUrl::parse(&request.url).map_err(|e| e.to_string())?;
        let host_header = match url.port {
            Some(p) => format!("{}:{p}", url.host),
            None => url.host.clone(),
        };
        let mut raw = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nAccept: application/xml, text/calendar\r\nConnection: close\r\n",
            request.method, url.path, host_header
        );
        if let Some(authorization) = authorization {
            if authorization.contains(['\r', '\n']) {
                return Err("refusing Authorization header with CR/LF".into());
            }
            raw.push_str(&format!("Authorization: {authorization}\r\n"));
        }
        for (k, v) in &request.headers {
            if k.contains(['\r', '\n']) || v.contains(['\r', '\n']) {
                return Err("refusing header with CR/LF".into());
            }
            raw.push_str(&format!("{k}: {v}\r\n"));
        }
        raw.push_str(&format!(
            "Content-Length: {}\r\n\r\n{}",
            request.body.len(),
            request.body
        ));

        let port = url
            .port
            .unwrap_or(if url.scheme == "https" { 443 } else { 80 });
        let mut response_bytes = Vec::new();
        if url.scheme == "https" {
            let roots = foundation::tls_client::RootStore::system_cached()
                .map_err(|e| format!("loading system trust roots: {e}"))?;
            let mut cfg = foundation::tls_client::TlsConnectConfig::new(roots);
            cfg.alpn = Vec::new();
            cfg.timeout = Some(std::time::Duration::from_secs(30));
            let host = url.host.trim_matches(['[', ']']);
            let mut stream = foundation::tls_client::TlsStream::connect(host, port, &cfg)
                .map_err(|e| format!("connecting to {}: {e}", url.host))?;
            stream
                .write_all(raw.as_bytes())
                .map_err(|e| format!("sending CalDAV request: {e}"))?;
            stream.flush().ok();
            read_capped(&mut stream, &mut response_bytes)?;
        } else {
            // Loopback only (ServerUrl::parse enforces it).
            let host = url.host.trim_matches(['[', ']']);
            let mut stream = std::net::TcpStream::connect((host, port))
                .map_err(|e| format!("connecting to {}: {e}", url.host))?;
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(30)))
                .ok();
            stream
                .write_all(raw.as_bytes())
                .map_err(|e| format!("sending CalDAV request: {e}"))?;
            stream.flush().ok();
            read_capped(&mut stream, &mut response_bytes)?;
        }
        parse_http_response(&response_bytes)
    }
}

fn read_capped(stream: &mut impl Read, out: &mut Vec<u8>) -> Result<(), String> {
    let mut chunk = [0u8; 16384];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                out.extend_from_slice(&chunk[..n]);
                if out.len() > MAX_RESPONSE_BYTES {
                    return Err(format!(
                        "CalDAV response exceeds the {} MiB cap",
                        MAX_RESPONSE_BYTES / (1024 * 1024)
                    ));
                }
            }
            Err(e) => return Err(format!("reading CalDAV response: {e}")),
        }
    }
}

/// Parse an HTTP/1.1 response (status, headers, body with
/// Content-Length or chunked transfer encoding).
pub fn parse_http_response(raw: &[u8]) -> Result<CalDavResponse, String> {
    let text = String::from_utf8_lossy(raw);
    let split = text
        .find("\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response from CalDAV server".to_string())?;
    let (head, body) = text.split_at(split + 4);
    let mut lines = head.lines();
    let status_line = lines.next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("malformed HTTP status line {status_line:?}"))?;
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let chunked = headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked")
    });
    let body = if chunked {
        decode_chunked(body)?
    } else {
        body.to_string()
    };
    Ok(CalDavResponse {
        status,
        headers,
        body,
    })
}

fn decode_chunked(body: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = body;
    loop {
        let line_end = rest
            .find("\r\n")
            .ok_or_else(|| "malformed chunked CalDAV response".to_string())?;
        let size =
            usize::from_str_radix(rest[..line_end].split(';').next().unwrap_or("").trim(), 16)
                .map_err(|_| "malformed chunk size in CalDAV response".to_string())?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            break;
        }
        if rest.len() < size {
            return Err("truncated chunked CalDAV response".into());
        }
        out.push_str(&rest[..size]);
        rest = rest[size..].strip_prefix("\r\n").unwrap_or(&rest[size..]);
        if out.len() > MAX_RESPONSE_BYTES {
            return Err("CalDAV response exceeds the size cap".into());
        }
    }
    Ok(out)
}

/// FNV-1a content hash of an event's canonical ICS form
/// (fixed DTSTAMP), for local-edit detection between rounds.
pub fn event_content_hash(calendar: &Calendar, event: &crate::model::Event) -> String {
    events_content_hash(calendar, std::slice::from_ref(event))
}

/// Content hash of a whole series resource (master + every
/// RECURRENCE-ID override sharing the UID), components sorted by
/// internal id so store order cannot change the hash. A CalDAV
/// resource holds all components of one UID, so sync state,
/// hashing, upload and download are all keyed by UID, not by
/// component id.
pub fn events_content_hash(calendar: &Calendar, events: &[crate::model::Event]) -> String {
    let mut sorted: Vec<crate::model::Event> = events.to_vec();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    let ics = write_ics(calendar, &sorted, DateTime::from_epoch_seconds_utc(0));
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in ics.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// HTTP auth scheme that carried the round
    /// (`Basic`/`Digest`/`Bearer`), once known.
    pub auth_scheme: Option<&'static str>,
    pub calendar_name: String,
    pub uploaded: usize,
    pub downloaded: usize,
    pub deleted_remote: usize,
    pub deleted_local: usize,
    pub conflicts: usize,
    pub unchanged: usize,
    /// True when this round listed only changes since the stored
    /// RFC 6578 sync token (false = initial/full listing).
    pub incremental: bool,
    pub warnings: Vec<String>,
}

impl SyncReport {
    pub fn summary(&self) -> String {
        format!(
            "CalDAV {}: {} uploaded, {} downloaded, {} deleted on server, {} deleted locally, {} unchanged{}",
            if self.calendar_name.is_empty() {
                "sync"
            } else {
                &self.calendar_name
            },
            self.uploaded,
            self.downloaded,
            self.deleted_remote,
            self.deleted_local,
            self.unchanged,
            format!(
                "{}{}",
                if self.incremental {
                    " (incremental)"
                } else {
                    ""
                },
                if self.conflicts > 0 {
                    format!(", {} conflict(s) need your choice", self.conflicts)
                } else {
                    String::new()
                }
            ) + &match self.auth_scheme {
                Some(scheme) => format!(" via {scheme} auth"),
                None => String::new(),
            }
        )
    }
}

fn scrub(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        text.to_string()
    } else {
        text.replace(secret, "[redacted]")
    }
}

/// Per-round authentication state: the credential plus, once
/// the server challenges with Digest, the responder whose
/// nonce-count increments per request.
struct AuthSession {
    credential: DavCredential,
    digest: Option<DigestResponder>,
    /// Digest challenges answered so far (initial + stale
    /// retries); bounded so a hostile server cannot loop us.
    digest_answers: u32,
    /// Scheme that last got a non-401 response, for reports.
    negotiated: Option<&'static str>,
}

impl AuthSession {
    fn new(credential: DavCredential) -> AuthSession {
        AuthSession {
            credential,
            digest: None,
            digest_answers: 0,
            negotiated: None,
        }
    }

    fn secret(&self) -> &str {
        self.credential.secret()
    }

    /// Authorization header for one request (Digest is
    /// per-method/URI/body, so it is computed here, never
    /// cached as a static string).
    fn header_for(
        &mut self,
        base: &ServerUrl,
        request: &CalDavRequest,
    ) -> Result<Option<String>, String> {
        if let Some(responder) = &mut self.digest {
            let uri = request
                .url
                .strip_prefix(&base.origin())
                .unwrap_or(&request.url)
                .to_string();
            return responder
                .authorization(request.method, &uri, &request.body)
                .map(Some);
        }
        preemptive_header(&self.credential)
    }

    /// A 401 arrived. Decide whether to retry the same
    /// request with a negotiated header (`Ok(true)`), surface
    /// the 401 to the caller (`Ok(false)`), or fail with an
    /// honest explanation the status alone cannot carry
    /// (`Err`, e.g. Bearer-only server, expired token).
    fn on_unauthorized(&mut self, response: &CalDavResponse) -> Result<bool, String> {
        let header_values: Vec<String> = response
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("www-authenticate"))
            .map(|(_, v)| v.clone())
            .collect();
        let challenges = parse_challenges(&header_values);
        match self.credential.mode {
            AuthMode::Bearer => {
                let detail = challenges
                    .iter()
                    .find(|c| c.scheme == "bearer")
                    .and_then(|c| c.param("error"))
                    .map(|e| format!(" (error: {e})"))
                    .unwrap_or_default();
                Err(format!(
                    "CalDAV server rejected the OAuth access token{detail}; \
                     it has likely expired or been revoked - sync again to mint \
                     a fresh one from the shared OAuth vault, or sign in again"
                ))
            }
            AuthMode::Basic => Ok(false),
            AuthMode::Auto | AuthMode::Digest => {
                if let Some(digest) = best_digest_challenge(&challenges) {
                    let digest = digest?;
                    let already_answering = self.digest.is_some();
                    if already_answering && !digest.stale {
                        // We already answered this realm/nonce
                        // family and were refused: wrong
                        // password, not a negotiation step.
                        return Ok(false);
                    }
                    if self.digest_answers >= 3 {
                        return Ok(false);
                    }
                    self.digest_answers += 1;
                    self.digest = Some(DigestResponder::new(
                        digest,
                        &self.credential.username,
                        self.credential.secret(),
                    )?);
                    return Ok(true);
                }
                if challenges.iter().any(|c| c.scheme == "bearer") {
                    return Err("CalDAV server requires OAuth Bearer authentication \
                         (it accepts no password); switch this account's \
                         auth mode to Bearer and leave the token blank to mint one \
                         from the shared OAuth sign-in"
                        .into());
                }
                if self.credential.mode == AuthMode::Digest
                    && challenges.iter().any(|c| c.scheme == "basic")
                {
                    return Err("CalDAV server offers only Basic authentication; \
                         switch this account's auth mode to Auto or Basic"
                        .into());
                }
                Ok(false)
            }
        }
    }

    fn note_success(&mut self) {
        self.negotiated = Some(if self.digest.is_some() {
            "Digest"
        } else {
            match self.credential.mode {
                AuthMode::Bearer => "Bearer",
                _ => "Basic",
            }
        });
    }
}

/// Send one request following same-origin redirects (DAV
/// discovery commonly redirects) and answering one Digest
/// challenge round, returning the final response whatever
/// its status. Callers that must inspect an error body
/// (sync-collection token/report refusals) use this directly.
fn send_following_redirects(
    transport: &dyn CalDavTransport,
    base: &ServerUrl,
    mut request: CalDavRequest,
    auth: &mut AuthSession,
    what: &str,
) -> Result<CalDavResponse, String> {
    // Redirects (<=4) and Digest answers (<=3, enforced in
    // AuthSession) share one bounded loop.
    for _ in 0..8 {
        let header = auth.header_for(base, &request)?;
        let response = transport
            .send(&request, header.as_deref())
            .map_err(|e| scrub(&e, auth.secret()))?;
        if response.status == 401 && auth.on_unauthorized(&response)? {
            continue;
        }
        if matches!(response.status, 301 | 302 | 307 | 308) {
            if let Some(location) = response.header("location") {
                request.url = base
                    .resolve_href(location)
                    .map_err(|e| format!("{what}: {e}"))?;
                continue;
            }
        }
        if response.status != 401 {
            auth.note_success();
        }
        return Ok(response);
    }
    Err(format!("{what}: too many redirects/auth challenges"))
}

/// Honest error text for a non-success status (never echoes
/// the response body, which could reflect credentials back).
fn status_error(what: &str, response: &CalDavResponse, auth: &AuthSession) -> String {
    match classify_status(response.status) {
        ResponseClass::AuthFailed => {
            let who = match auth.credential.mode {
                AuthMode::Bearer => "OAuth access token",
                AuthMode::Digest => "username/password (Digest)",
                _ => "username/password",
            };
            format!(
                "{what}: server rejected the {who} (HTTP {})",
                response.status
            )
        }
        ResponseClass::NotFound => {
            format!("{what}: not found on the server (HTTP {})", response.status)
        }
        class => scrub(
            &format!(
                "{what}: server returned HTTP {} ({class:?})",
                response.status
            ),
            auth.secret(),
        ),
    }
}

/// Send one request and require a success status.
fn send_checked(
    transport: &dyn CalDavTransport,
    base: &ServerUrl,
    request: CalDavRequest,
    auth: &mut AuthSession,
    what: &str,
) -> Result<CalDavResponse, String> {
    let response = send_following_redirects(transport, base, request, auth, what)?;
    match classify_status(response.status) {
        ResponseClass::Ok | ResponseClass::MultiStatus => Ok(response),
        _ => Err(status_error(what, &response, auth)),
    }
}

/// Discover the calendar collection to sync: the configured
/// URL if set, otherwise principal -> home-set -> first
/// calendar (preferring a name match with the local calendar).
/// Returns the effective base (well-known discovery may move
/// it to another origin), the collection URL, and its name.
fn discover_calendar(
    transport: &dyn CalDavTransport,
    base: &ServerUrl,
    meta: &CalDavMeta,
    auth: &mut AuthSession,
) -> Result<(ServerUrl, String, String), String> {
    if !meta.calendar_url.is_empty() {
        let url = base
            .resolve_href(&meta.calendar_url)
            .map_err(|e| e.to_string())?;
        return Ok((base.clone(), url, meta.calendar_name.clone()));
    }
    let principal = match send_checked(
        transport,
        base,
        principal_discovery_request(base),
        auth,
        "CalDAV principal discovery",
    ) {
        Ok(principal) => (base.clone(), principal),
        Err(e) => {
            // RFC 6764: a bare origin that does not answer
            // principal discovery may still publish
            // /.well-known/caldav pointing at the real DAV
            // service (iCloud, Fastmail-style setups).
            match well_known_base(transport, base) {
                Some(discovered) if discovered.collection_url() != base.collection_url() => {
                    let principal = send_checked(
                        transport,
                        &discovered,
                        principal_discovery_request(&discovered),
                        auth,
                        "CalDAV principal discovery",
                    )?;
                    (discovered, principal)
                }
                _ => return Err(e),
            }
        }
    };
    let (base, principal) = principal;
    let principal_href = first_href(&principal.body)
        .ok_or_else(|| "CalDAV discovery: no current-user-principal in response".to_string())?;
    let principal_url = base
        .resolve_href(&principal_href)
        .map_err(|e| e.to_string())?;
    let home = send_checked(
        transport,
        &base,
        calendar_home_request(principal_url),
        auth,
        "CalDAV calendar-home discovery",
    )?;
    let home_href = first_href(&home.body)
        .ok_or_else(|| "CalDAV discovery: no calendar-home-set in response".to_string())?;
    let home_url = base.resolve_href(&home_href).map_err(|e| e.to_string())?;
    let list = send_checked(
        transport,
        &base,
        calendar_list_request(home_url),
        auth,
        "CalDAV calendar list",
    )?;
    let parsed = parse_multistatus(&list.body).map_err(|e| e.to_string())?;
    let calendars: Vec<_> = parsed.resources.iter().filter(|r| r.is_calendar).collect();
    if calendars.is_empty() {
        return Err("CalDAV discovery: the server lists no calendars for this account".into());
    }
    let chosen = calendars
        .iter()
        .find(|r| {
            r.display_name
                .as_deref()
                .map(|n| n.eq_ignore_ascii_case(&meta.calendar_name))
                .unwrap_or(false)
        })
        .unwrap_or(&calendars[0]);
    let url = base.resolve_href(&chosen.href).map_err(|e| e.to_string())?;
    Ok((
        base,
        url,
        chosen
            .display_name
            .clone()
            .unwrap_or_else(|| "Calendar".into()),
    ))
}

/// RFC 6764 `/.well-known/caldav` probe: unauthenticated
/// (no credential ever rides it), following redirects across
/// origins because that is the point of the mechanism, but
/// only to HTTPS targets (loopback HTTP test servers
/// excepted, via `ServerUrl::parse`) and never to a URL with
/// embedded credentials or a query. Returns the base the
/// redirect chain lands on, or `None` when the probe does
/// not produce a usable DAV base.
fn well_known_base(transport: &dyn CalDavTransport, base: &ServerUrl) -> Option<ServerUrl> {
    if base.path != "/" {
        // The user configured a specific path; second-guessing
        // it with well-known discovery would sync elsewhere.
        return None;
    }
    let url = format!("{}/.well-known/caldav", base.origin());
    for _ in 0..4 {
        let request = CalDavRequest {
            method: "GET",
            url: url.clone(),
            headers: Vec::new(),
            body: String::new(),
        };
        let response = transport.send(&request, None).ok()?;
        if matches!(response.status, 301 | 302 | 307 | 308) {
            let location = response.header("location")?;
            // The redirect target IS the DAV service root
            // (RFC 6764); return it without probing it
            // unauthenticated - authenticated principal
            // discovery verifies it next. Validate first:
            // HTTPS (or loopback HTTP), no embedded
            // credentials, no query.
            let target = if location.starts_with("http://") || location.starts_with("https://") {
                location.to_string()
            } else if location.starts_with('/') {
                format!("{}{location}", base.origin())
            } else {
                return None;
            };
            return ServerUrl::parse(&target).ok();
        }
        // Landed: a 207/200/401 here means a DAV service
        // answered at this URL (401 = it wants auth, which
        // the authenticated discovery retry will supply).
        if matches!(response.status, 200 | 207 | 401) {
            return ServerUrl::parse(&url).ok();
        }
        return None;
    }
    None
}

/// One round's remote listing: the resources to plan against,
/// the token to store if the round applies cleanly, and whether
/// absence from `resources` means "unchanged" (incremental) or
/// "gone" (full/initial listing).
struct Listing {
    resources: Vec<RemoteResource>,
    token: Option<String>,
    incremental: bool,
    warnings: Vec<String>,
}

fn resolve_resources(
    base: &ServerUrl,
    calendar_url: &str,
    parsed: Vec<RemoteResource>,
) -> Vec<RemoteResource> {
    let collection = calendar_url.trim_end_matches('/');
    parsed
        .into_iter()
        .filter_map(|mut resource| {
            resource.href = base
                .resolve_href(&resource.href)
                .unwrap_or_else(|_| resource.href.clone());
            // Some servers include the collection itself in
            // sync-collection replies; it is not an event.
            if resource.is_calendar || resource.href.trim_end_matches('/') == collection {
                None
            } else {
                Some(resource)
            }
        })
        .collect()
}

/// Full calendar-query listing. When `capture_token` is set, the
/// collection's current sync token is read first (best effort),
/// so the next round can go incremental and anything changing
/// between the capture and the listing replays instead of being
/// skipped.
fn full_listing(
    transport: &dyn CalDavTransport,
    base: &ServerUrl,
    calendar_url: &str,
    capture_token: bool,
    auth: &mut AuthSession,
    mut warnings: Vec<String>,
) -> Result<Listing, String> {
    let token = if capture_token {
        match send_checked(
            transport,
            base,
            calendar_sync_token_request(calendar_url.to_string()),
            auth,
            "CalDAV sync-token read",
        ) {
            Ok(resp) => parse_multistatus(&resp.body).ok().and_then(|ms| {
                ms.sync_token
                    .or_else(|| ms.resources.into_iter().find_map(|r| r.sync_token))
            }),
            // Best effort only: a server without the property (or
            // refusing the PROPFIND) still gets a correct full
            // listing; an auth failure resurfaces on the query.
            Err(_) => None,
        }
    } else {
        None
    };
    let listing = send_checked(
        transport,
        base,
        calendar_query_request(calendar_url.to_string(), None),
        auth,
        "CalDAV calendar query",
    )?;
    let parsed = parse_multistatus(&listing.body).map_err(|e| e.to_string())?;
    if token.is_none() && capture_token {
        warnings
            .push("server gave no sync token; next round will list the full calendar again".into());
    }
    Ok(Listing {
        resources: resolve_resources(base, calendar_url, parsed.resources),
        token,
        incremental: false,
        warnings,
    })
}

/// True when a sync-collection refusal means the report itself is
/// unsupported (as opposed to an expired token or a real error):
/// RFC 3253 `supported-report` errors, 405/501 for the REPORT
/// method, or a bare 400/403 naming the report.
fn sync_report_unsupported(response: &CalDavResponse) -> bool {
    matches!(response.status, 405 | 501)
        || (matches!(response.status, 400 | 403)
            && (response.body.contains("supported-report")
                || response.body.contains("sync-collection")))
}

/// Fetch this round's listing, preferring RFC 6578
/// sync-collection: incremental when a token is stored, initial
/// (empty token, every member) otherwise. Falls back to a full
/// calendar-query listing when the server does not support the
/// report (remembered in the session), when a stored token has
/// expired (one initial-sync retry first), when the reply is
/// truncated, or when the session demands a full listing to
/// relearn an ETag. Auth failures never fall back.
fn fetch_listing(
    transport: &dyn CalDavTransport,
    base: &ServerUrl,
    calendar_url: &str,
    session: &mut SyncSession,
    auth: &mut AuthSession,
) -> Result<Listing, String> {
    let mut warnings = Vec::new();
    if session.sync_unsupported {
        return full_listing(transport, base, calendar_url, false, auth, warnings);
    }
    if session.needs_full_listing {
        // A previous upload returned no ETag; only a full set
        // relearns it. Still capture a fresh token first.
        return full_listing(transport, base, calendar_url, true, auth, warnings);
    }
    let mut token = session.sync_token.clone().unwrap_or_default();
    let mut incremental = session.sync_token.is_some();
    loop {
        let response = send_following_redirects(
            transport,
            base,
            sync_collection_request(calendar_url.to_string(), &token),
            auth,
            "CalDAV sync-collection",
        )?;
        match classify_status(response.status) {
            ResponseClass::Ok | ResponseClass::MultiStatus => {
                let parsed = parse_multistatus(&response.body).map_err(|e| e.to_string())?;
                if parsed.truncated {
                    warnings.push(
                        "server truncated the sync-collection reply; using a full listing".into(),
                    );
                    return full_listing(transport, base, calendar_url, true, auth, warnings);
                }
                if parsed.sync_token.is_none() {
                    warnings.push(
                        "server returned no new sync token; changes will replay next round".into(),
                    );
                }
                return Ok(Listing {
                    resources: resolve_resources(base, calendar_url, parsed.resources),
                    token: parsed.sync_token,
                    incremental,
                    warnings,
                });
            }
            // DAV error markers win over the generic status class:
            // RFC 6578 reports an expired token as 403, which
            // classify_status otherwise reads as an auth failure.
            _ if incremental && response.body.contains("valid-sync-token") => {
                // RFC 6578: the stored token is no longer valid.
                // Drop it and retry once as an initial sync, which
                // returns every member plus a fresh token.
                warnings.push("stored sync token expired; doing a full resync".into());
                session.sync_token = None;
                token = String::new();
                incremental = false;
            }
            _ if sync_report_unsupported(&response) => {
                warnings
                    .push("server does not support sync-collection; using full listings".into());
                session.sync_unsupported = true;
                session.sync_token = None;
                return full_listing(transport, base, calendar_url, false, auth, warnings);
            }
            _ => {
                // Includes genuine 401/403 auth failures, which
                // never fall back to a full listing.
                return Err(status_error("CalDAV sync-collection", &response, auth));
            }
        }
    }
}

/// Run one full sync round for the configured local calendar.
/// `meta` and `session` are updated in place (discovered URL,
/// ETags, hashes, conflicts, last-sync/error); the caller
/// persists them. `now_unix` stamps DTSTAMP/last-sync. The
/// secret is a password or, when `meta.auth_mode` is
/// `bearer`, an OAuth access token.
pub fn sync_once(
    transport: &dyn CalDavTransport,
    store: &mut CalendarStore,
    meta: &mut CalDavMeta,
    session: &mut SyncSession,
    password: &str,
    now_unix: i64,
) -> Result<SyncReport, String> {
    let credential = DavCredential::new(
        AuthMode::parse(&meta.auth_mode),
        meta.username.trim(),
        password,
    );
    sync_once_with_credential(transport, store, meta, session, credential, now_unix)
}

/// [`sync_once`] with an explicit credential (mode included).
pub fn sync_once_with_credential(
    transport: &dyn CalDavTransport,
    store: &mut CalendarStore,
    meta: &mut CalDavMeta,
    session: &mut SyncSession,
    credential: DavCredential,
    now_unix: i64,
) -> Result<SyncReport, String> {
    let secret = credential.secret().to_string();
    let result = sync_round(transport, store, meta, session, credential, now_unix);
    match &result {
        Ok(_) => {
            meta.last_sync_unix = Some(now_unix);
            meta.last_error = String::new();
        }
        Err(e) => {
            meta.last_error = scrub(e, &secret);
            session.finish_round(false, None);
        }
    }
    result
}

fn sync_round(
    transport: &dyn CalDavTransport,
    store: &mut CalendarStore,
    meta: &mut CalDavMeta,
    session: &mut SyncSession,
    credential: DavCredential,
    now_unix: i64,
) -> Result<SyncReport, String> {
    if meta.server_url.trim().is_empty() || meta.username.trim().is_empty() {
        return Err("CalDAV server URL and username are required".into());
    }
    if credential.is_empty_secret() {
        return Err(if credential.mode.secret_is_token() {
            "CalDAV OAuth access token is required (session only, never stored)".into()
        } else {
            "CalDAV password is required (session only, never stored)".into()
        });
    }
    let configured_base = ServerUrl::parse(meta.server_url.trim()).map_err(|e| e.to_string())?;
    // A previously discovered collection may live on another
    // origin (well-known redirect); resolve against its
    // origin so hrefs from that host are accepted.
    let base = if meta.calendar_url.starts_with("http") {
        ServerUrl::parse(&meta.calendar_url).unwrap_or_else(|_| configured_base.clone())
    } else {
        configured_base.clone()
    };
    let local_calendar = store
        .calendar(&meta.local_calendar_id)
        .cloned()
        .or_else(|| store.calendars.first().cloned())
        .ok_or_else(|| "no local calendar to sync into".to_string())?;
    meta.local_calendar_id = local_calendar.id.clone();
    let mut auth = AuthSession::new(credential);

    let (base, calendar_url, calendar_name) = discover_calendar(transport, &base, meta, &mut auth)?;
    if base.origin() != configured_base.origin() {
        // Well-known discovery landed on the provider's real
        // DAV host; record it so the dialog shows where sync
        // actually goes.
        meta.server_url = base.collection_url();
    }
    meta.calendar_url = calendar_url.clone();
    if meta.calendar_name.is_empty() {
        meta.calendar_name = calendar_name.clone();
    }

    // RFC 6578 sync-collection when possible (incremental with
    // the stored token, initial otherwise), full calendar-query
    // listing as the fallback. See fetch_listing.
    let listing = fetch_listing(transport, &base, &calendar_url, session, &mut auth)?;
    if !listing.incremental {
        // A full member set was fetched, satisfying any
        // relearn-an-ETag demand; uploads below may re-raise it.
        session.needs_full_listing = false;
    }
    let remote_resources = listing.resources.clone();

    // Reconcile local state: new events, hash-detected edits,
    // and tombstones for events deleted since the last round.
    let local_events: Vec<_> = store
        .events
        .iter()
        .filter(|e| e.calendar_id == local_calendar.id)
        .cloned()
        .collect();
    // Group components by series UID: one CalDAV resource per UID.
    let mut groups: BTreeMap<String, Vec<crate::model::Event>> = BTreeMap::new();
    for event in &local_events {
        groups
            .entry(event.uid().to_string())
            .or_default()
            .push(event.clone());
    }
    let mut hashes: BTreeMap<String, String> = BTreeMap::new();
    for (uid, components) in &groups {
        let hash = events_content_hash(&local_calendar, components);
        hashes.insert(uid.clone(), hash.clone());
        match session.local.get_mut(uid) {
            Some(state) => {
                if session.hashes.get(uid).map(|h| h != &hash).unwrap_or(false) {
                    state.dirty = true;
                }
                state.deleted = false;
            }
            None => {
                session.upsert_local(LocalState {
                    uid: uid.clone(),
                    href: None,
                    etag: None,
                    dirty: true,
                    deleted: false,
                });
            }
        }
    }
    let local_ids: Vec<String> = groups.keys().cloned().collect();
    for state in session.local.values_mut() {
        if !local_ids.contains(&state.uid) && state.etag.is_some() {
            state.deleted = true;
            state.dirty = true;
        }
    }
    // Never-uploaded tombstones simply vanish.
    session
        .local
        .retain(|uid, state| local_ids.contains(uid) || state.etag.is_some());

    if !listing.incremental {
        // ETag relearn: an event uploaded/downloaded in an earlier
        // round whose server ETag was never learned has state with
        // an href but no ETag, which the planner would read as a
        // conflict against the very resource we wrote. When the
        // local copy is clean and its content hash still matches
        // the hash recorded at that sync, the listed resource at
        // our href is that same content: adopt its ETag. A dirty
        // or hash-mismatched copy stays a genuine conflict.
        for state in session.local.values_mut() {
            if state.etag.is_some() || state.dirty || state.deleted {
                continue;
            }
            let Some(href) = state.href.clone() else {
                continue;
            };
            let hash_matches = session
                .hashes
                .get(&state.uid)
                .zip(hashes.get(&state.uid))
                .map(|(recorded, current)| recorded == current)
                .unwrap_or(false);
            if !hash_matches {
                continue;
            }
            if let Some(remote) = remote_resources
                .iter()
                .find(|r| r.href == href && !r.deleted)
            {
                state.etag = remote.etag.clone();
            }
        }
    }
    let actions = plan_sync(
        &session.local_states(),
        &remote_resources,
        listing.incremental,
    );
    let mut report = SyncReport {
        auth_scheme: auth.negotiated,
        calendar_name: calendar_name.clone(),
        incremental: listing.incremental,
        warnings: listing.warnings.clone(),
        ..SyncReport::default()
    };
    let stamp = DateTime::from_epoch_seconds_utc(now_unix);

    // Downloads first (one multiget), so a later upload
    // conflict cannot leave the local copy stale. Track
    // completeness: if any listed change could not be applied,
    // the sync token is held so the next round replays it
    // instead of skipping past it forever.
    let download_hrefs: Vec<String> = actions
        .iter()
        .filter_map(|a| match a {
            SyncAction::Download(href) | SyncAction::DownloadUpdate(href) => Some(href.clone()),
            _ => None,
        })
        .collect();
    let mut downloads_complete = true;
    if !download_hrefs.is_empty() {
        let href_paths: Vec<String> = download_hrefs
            .iter()
            .map(|h| {
                h.strip_prefix(&base.origin())
                    .map(str::to_string)
                    .unwrap_or_else(|| h.clone())
            })
            .collect();
        let fetched = send_checked(
            transport,
            &base,
            calendar_multiget_request(calendar_url.clone(), &href_paths),
            &mut auth,
            "CalDAV download",
        )?;
        let parsed = parse_multistatus(&fetched.body).map_err(|e| e.to_string())?;
        let mut applied_hrefs: Vec<String> = Vec::new();
        for resource in &parsed.resources {
            let href = base
                .resolve_href(&resource.href)
                .unwrap_or_else(|_| resource.href.clone());
            if !download_hrefs.contains(&href) {
                continue;
            }
            let Some(data) = &resource.calendar_data else {
                downloads_complete = false;
                report.warnings.push(format!(
                    "server returned no calendar data for {href}; will retry next round"
                ));
                continue;
            };
            // ETag from the multiget, else the listing's: a
            // downloaded event recorded without an ETag would
            // look never-uploaded next round and duplicate.
            let etag = resource.etag.clone().or_else(|| {
                remote_resources
                    .iter()
                    .find(|r| r.href == href)
                    .and_then(|r| r.etag.clone())
            });
            match parse_ics(
                data,
                &local_calendar.id,
                &local_calendar.name,
                &local_calendar.color_hex,
            ) {
                Ok(import) => {
                    // Zero events with warnings is a non-VEVENT
                    // member (VTODO/VJOURNAL, which sync-collection
                    // cannot filter out): handled, not a failure.
                    applied_hrefs.push(href.clone());
                    // One resource = one series: replace every
                    // local component of each downloaded UID so
                    // stale overrides cannot survive a download.
                    let mut by_uid: BTreeMap<String, Vec<crate::model::Event>> = BTreeMap::new();
                    for mut event in import.events {
                        event.calendar_id = local_calendar.id.clone();
                        by_uid
                            .entry(event.uid().to_string())
                            .or_default()
                            .push(event);
                    }
                    for (uid, components) in by_uid {
                        hashes.insert(
                            uid.clone(),
                            events_content_hash(&local_calendar, &components),
                        );
                        store
                            .events
                            .retain(|e| !(e.uid() == uid && e.calendar_id == local_calendar.id));
                        for event in components {
                            store.add_event(event);
                        }
                        session.apply(
                            SyncOutcome::Downloaded {
                                uid,
                                href: href.clone(),
                                etag: etag.clone(),
                            },
                            0,
                            0,
                        );
                        if etag.is_none() {
                            session.needs_full_listing = true;
                        }
                        report.downloaded += 1;
                    }
                    report.warnings.extend(import.warnings);
                }
                Err(e) => {
                    downloads_complete = false;
                    report
                        .warnings
                        .push(format!("skipped unreadable remote event {href}: {e}"));
                }
            }
        }
        for href in &download_hrefs {
            if !applied_hrefs.contains(href) {
                downloads_complete = false;
            }
        }
        if !downloads_complete {
            report
                .warnings
                .push("some remote changes could not be applied; sync token held for retry".into());
        }
    }

    for action in &actions {
        match action {
            SyncAction::UploadNew(uid) | SyncAction::UploadUpdate(uid, _, _) => {
                let components: Vec<crate::model::Event> = store
                    .events
                    .iter()
                    .filter(|e| e.uid() == uid && e.calendar_id == local_calendar.id)
                    .cloned()
                    .collect();
                if components.is_empty() {
                    continue;
                }
                let ics = write_ics(&local_calendar, &components, stamp);
                let (href, etag) = match action {
                    SyncAction::UploadUpdate(_, href, etag) => (href.clone(), Some(etag.clone())),
                    _ => (
                        format!(
                            "{}/{}",
                            calendar_url.trim_end_matches('/'),
                            crate::caldav::resource_name_for_uid(uid)
                        ),
                        None,
                    ),
                };
                let request = put_event_request_to(href.clone(), &ics, etag.as_deref());
                match send_following_redirects(transport, &base, request, &mut auth, "CalDAV write")
                {
                    Ok(response)
                        if matches!(classify_status(response.status), ResponseClass::Ok) =>
                    {
                        if let Some(state) = session.local.get_mut(uid) {
                            state.href = Some(href);
                        }
                        session.apply(
                            SyncOutcome::Uploaded {
                                uid: uid.clone(),
                                etag: response.header("etag").map(str::to_string),
                            },
                            0,
                            0,
                        );
                        report.uploaded += 1;
                    }
                    Ok(response)
                        if classify_status(response.status)
                            == ResponseClass::PreconditionFailed =>
                    {
                        let remote_etag = remote_resources
                            .iter()
                            .find(|r| r.href == href)
                            .and_then(|r| r.etag.clone());
                        session.apply(
                            SyncOutcome::Conflict {
                                uid: uid.clone(),
                                remote_etag,
                            },
                            0,
                            0,
                        );
                        report.conflicts += 1;
                    }
                    Ok(response) => {
                        return Err(format!(
                            "CalDAV upload of {uid}: server returned HTTP {}",
                            response.status
                        ));
                    }
                    Err(e) => return Err(e),
                }
            }
            SyncAction::DeleteRemote(uid, href, etag) => {
                let request = delete_event_request(href.clone(), etag.as_deref());
                match send_following_redirects(transport, &base, request, &mut auth, "CalDAV write")
                {
                    Ok(response)
                        if matches!(
                            classify_status(response.status),
                            ResponseClass::Ok | ResponseClass::NotFound
                        ) =>
                    {
                        session.apply(SyncOutcome::DeletedRemote { uid: uid.clone() }, 0, 0);
                        hashes.remove(uid);
                        report.deleted_remote += 1;
                    }
                    Ok(response)
                        if classify_status(response.status)
                            == ResponseClass::PreconditionFailed =>
                    {
                        session.apply(
                            SyncOutcome::Conflict {
                                uid: uid.clone(),
                                remote_etag: etag.clone(),
                            },
                            0,
                            0,
                        );
                        report.conflicts += 1;
                    }
                    Ok(response) => {
                        return Err(format!(
                            "CalDAV delete of {uid}: server returned HTTP {}",
                            response.status
                        ));
                    }
                    Err(e) => return Err(e),
                }
            }
            SyncAction::DeleteLocal(uid) => {
                store.remove_series(uid);
                session.apply(SyncOutcome::DeletedLocal { uid: uid.clone() }, 0, 0);
                hashes.remove(uid);
                report.deleted_local += 1;
            }
            SyncAction::Conflict(uid) => {
                let remote_etag = session
                    .local
                    .get(uid)
                    .and_then(|s| s.href.clone())
                    .and_then(|href| {
                        remote_resources
                            .iter()
                            .find(|r| r.href == href)
                            .and_then(|r| r.etag.clone())
                    });
                session.apply(
                    SyncOutcome::Conflict {
                        uid: uid.clone(),
                        remote_etag,
                    },
                    0,
                    0,
                );
                report.conflicts += 1;
            }
            SyncAction::Forget(uid) => {
                // Tombstone whose server copy is already gone:
                // drop the sync state, nothing to send or count.
                session.local.remove(uid);
                hashes.remove(uid);
            }
            SyncAction::Unchanged(_) => report.unchanged += 1,
            SyncAction::Download(_) | SyncAction::DownloadUpdate(_) => {}
        }
    }

    session.hashes = hashes;
    // The token advances only when every listed change applied
    // and no conflict is outstanding; otherwise it is held and
    // the next round replays the same changes idempotently
    // (conditional writes, ETag-matched downloads).
    session.finish_round(
        report.conflicts == 0 && downloads_complete,
        listing.token.clone(),
    );
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datetime::Date;
    use crate::model::Event;
    use std::cell::RefCell;

    const NOW: i64 = 1_797_422_400;

    fn store_with_event() -> CalendarStore {
        let mut store = CalendarStore::new();
        store.add_calendar(Calendar::new("personal", "Personal", "#F06423"));
        store.add_event(Event::new(
            "ev-1@crabby",
            "personal",
            "Standup",
            DateTime::at(Date::new(2026, 12, 16).unwrap(), 9, 30),
            DateTime::at(Date::new(2026, 12, 16).unwrap(), 10, 0),
        ));
        store
    }

    fn meta() -> CalDavMeta {
        CalDavMeta {
            server_url: "https://dav.example.com/".into(),
            username: "ada@example.com".into(),
            calendar_url: "https://dav.example.com/cal/personal/".into(),
            calendar_name: "Personal".into(),
            local_calendar_id: "personal".into(),
            ..CalDavMeta::default()
        }
    }

    struct MockTransport {
        responses: RefCell<Vec<CalDavResponse>>,
        requests: RefCell<Vec<CalDavRequest>>,
        authorizations: RefCell<Vec<Option<String>>>,
    }

    impl MockTransport {
        fn new(responses: Vec<CalDavResponse>) -> Self {
            MockTransport {
                responses: RefCell::new(responses),
                requests: RefCell::new(Vec::new()),
                authorizations: RefCell::new(Vec::new()),
            }
        }
    }

    impl CalDavTransport for MockTransport {
        fn send(
            &self,
            request: &CalDavRequest,
            authorization: Option<&str>,
        ) -> Result<CalDavResponse, String> {
            self.authorizations
                .borrow_mut()
                .push(authorization.map(str::to_string));
            self.requests.borrow_mut().push(request.clone());
            let mut responses = self.responses.borrow_mut();
            if responses.is_empty() {
                return Err("mock: no scripted response".into());
            }
            Ok(responses.remove(0))
        }
    }

    fn multistatus(inner: &str) -> CalDavResponse {
        CalDavResponse {
            status: 207,
            headers: Vec::new(),
            body: format!(
                "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\">{inner}</d:multistatus>"
            ),
        }
    }

    #[test]
    fn sync_uploads_new_event_conditionally_and_records_etag() {
        let mut store = store_with_event();
        let mut meta = meta();
        let mut session = SyncSession::new();
        let transport = MockTransport::new(vec![
            multistatus(""), // empty listing
            CalDavResponse {
                status: 201,
                headers: vec![("ETag".into(), "\"v1\"".into())],
                body: String::new(),
            },
        ]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert_eq!(report.uploaded, 1);
        assert_eq!(meta.last_sync_unix, Some(NOW));
        let requests = transport.requests.borrow();
        assert_eq!(requests[1].method, "PUT");
        assert!(requests[1]
            .headers
            .iter()
            .any(|(k, v)| k == "If-None-Match" && v == "*"));
        assert!(requests[1].body.contains("UID:ev-1@crabby"));
        let state = &session.local["ev-1@crabby"];
        assert_eq!(state.etag.as_deref(), Some("\"v1\""));
        assert!(!state.dirty);
        assert!(session.hashes.contains_key("ev-1@crabby"));
    }

    #[test]
    fn sync_downloads_remote_event_and_detects_local_edit_next_round() {
        let mut store = CalendarStore::new();
        store.add_calendar(Calendar::new("personal", "Personal", "#F06423"));
        let mut meta = meta();
        let mut session = SyncSession::new();
        let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:remote-1\r\nDTSTART:20261217T090000Z\r\nDTEND:20261217T100000Z\r\nSUMMARY:Remote event\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let listing = multistatus(
            "<d:response><d:href>/cal/personal/remote-1.ics</d:href><d:propstat><d:prop><d:getetag>\"r1\"</d:getetag></d:prop></d:propstat></d:response>",
        );
        let fetched = multistatus(&format!(
            "<d:response><d:href>/cal/personal/remote-1.ics</d:href><d:propstat><d:prop><d:getetag>\"r1\"</d:getetag><c:calendar-data>{ics}</c:calendar-data></d:prop></d:propstat></d:response>"
        ));
        let transport = MockTransport::new(vec![listing, fetched]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert_eq!(report.downloaded, 1, "warnings: {:?}", report.warnings);
        assert_eq!(store.event("remote-1").unwrap().title, "Remote event");

        // Local edit -> next round uploads with If-Match.
        store.events[0].title = "Edited locally".into();
        let listing = multistatus(
            "<d:response><d:href>/cal/personal/remote-1.ics</d:href><d:propstat><d:prop><d:getetag>\"r1\"</d:getetag></d:prop></d:propstat></d:response>",
        );
        let transport = MockTransport::new(vec![
            listing,
            CalDavResponse {
                status: 204,
                headers: vec![("ETag".into(), "\"r2\"".into())],
                body: String::new(),
            },
        ]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert_eq!(report.uploaded, 1);
        let requests = transport.requests.borrow();
        assert!(requests[1]
            .headers
            .iter()
            .any(|(k, v)| k == "If-Match" && v == "\"r1\""));
        assert!(requests[1].body.contains("Edited locally"));
    }

    #[test]
    fn sync_conflict_never_overwrites_and_auth_error_is_honest() {
        let mut store = store_with_event();
        let mut meta = meta();
        let mut session = SyncSession::new();
        session.upsert_local(LocalState {
            uid: "ev-1@crabby".into(),
            href: Some("https://dav.example.com/cal/personal/ev-1%40crabby.ics".into()),
            etag: Some("\"old\"".into()),
            dirty: true,
            deleted: false,
        });
        session.hashes.insert("ev-1@crabby".into(), "stale".into());
        let listing = multistatus(
            "<d:response><d:href>/cal/personal/ev-1%40crabby.ics</d:href><d:propstat><d:prop><d:getetag>\"new\"</d:getetag></d:prop></d:propstat></d:response>",
        );
        let transport = MockTransport::new(vec![listing]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert_eq!(report.conflicts, 1);
        assert_eq!(report.uploaded, 0, "conflict must not upload");
        assert_eq!(session.conflicts.len(), 1);
        assert_eq!(session.conflicts[0].remote_etag.as_deref(), Some("\"new\""));

        // Auth failure: no password in the error, last_error set.
        let transport = MockTransport::new(vec![CalDavResponse {
            status: 401,
            headers: Vec::new(),
            body: "bad password hunter2".into(),
        }]);
        let err = sync_once(
            &transport,
            &mut store,
            &mut meta,
            &mut session,
            "hunter2",
            NOW,
        )
        .unwrap_err();
        assert!(!err.contains("hunter2"), "{err}");
        assert!(!meta.last_error.contains("hunter2"));
    }

    #[test]
    fn http_response_parsing_chunked_and_headers() {
        let raw = b"HTTP/1.1 207 Multi-Status\r\nETag: \"x\"\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let response = parse_http_response(raw).unwrap();
        assert_eq!(response.status, 207);
        assert_eq!(response.header("etag"), Some("\"x\""));
        assert_eq!(response.body, "hello world");
        assert!(parse_http_response(b"garbage").is_err());
    }

    fn seeded_clean(
        store: &mut CalendarStore,
        session: &mut SyncSession,
        uid: &str,
        title: &str,
        etag: &str,
    ) {
        let cal = Calendar::new("personal", "Personal", "#F06423");
        let event = Event::new(
            uid,
            "personal",
            title,
            DateTime::at(Date::new(2026, 12, 17).unwrap(), 9, 0),
            DateTime::at(Date::new(2026, 12, 17).unwrap(), 10, 0),
        );
        session
            .hashes
            .insert(uid.into(), event_content_hash(&cal, &event));
        store.add_event(event);
        session.upsert_local(LocalState {
            uid: uid.into(),
            href: Some(format!("https://dav.example.com/cal/personal/{uid}.ics")),
            etag: Some(etag.into()),
            dirty: false,
            deleted: false,
        });
    }

    fn ics_event(uid: &str, title: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20261217T090000Z\r\nDTEND:20261217T100000Z\r\nSUMMARY:{title}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    }

    #[test]
    fn incremental_round_applies_change_and_tombstone_and_advances_token() {
        let mut store = CalendarStore::new();
        store.add_calendar(Calendar::new("personal", "Personal", "#F06423"));
        let mut session = SyncSession::new();
        session.sync_token = Some("tok-1".into());
        seeded_clean(&mut store, &mut session, "remote-1", "Old title", "\"r1\"");
        seeded_clean(&mut store, &mut session, "gone-1", "Going away", "\"g1\"");
        let mut meta = meta();
        // Only the changed + deleted members come back, plus the
        // collection itself (which must be ignored) and the new
        // top-level token.
        let changes = multistatus(
            "<d:response><d:href>/cal/personal/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>\
             <d:response><d:href>/cal/personal/remote-1.ics</d:href><d:propstat><d:prop><d:getetag>\"r2\"</d:getetag><d:getcontenttype>text/calendar; charset=utf-8</d:getcontenttype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>\
             <d:response><d:href>/cal/personal/gone-1.ics</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>\
             <d:sync-token>tok-2</d:sync-token>",
        );
        let fetched = multistatus(&format!(
            "<d:response><d:href>/cal/personal/remote-1.ics</d:href><d:propstat><d:prop><d:getetag>\"r2\"</d:getetag><c:calendar-data>{}</c:calendar-data></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>",
            ics_event("remote-1", "New title")
        ));
        let transport = MockTransport::new(vec![changes, fetched]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert!(report.incremental);
        assert_eq!(report.downloaded, 1, "warnings: {:?}", report.warnings);
        assert_eq!(report.deleted_local, 1);
        assert_eq!(store.event("remote-1").unwrap().title, "New title");
        assert!(store.event("gone-1").is_none());
        assert_eq!(session.sync_token.as_deref(), Some("tok-2"));
        assert_eq!(session.local["remote-1"].etag.as_deref(), Some("\"r2\""));
        let requests = transport.requests.borrow();
        assert!(
            requests[0].body.contains("sync-collection"),
            "{}",
            requests[0].body
        );
        assert!(requests[0]
            .body
            .contains("<d:sync-token>tok-1</d:sync-token>"));
        assert!(report.summary().contains("(incremental)"));
    }

    #[test]
    fn expired_token_retries_as_initial_sync() {
        let mut store = CalendarStore::new();
        store.add_calendar(Calendar::new("personal", "Personal", "#F06423"));
        let mut session = SyncSession::new();
        session.sync_token = Some("tok-old".into());
        seeded_clean(&mut store, &mut session, "remote-1", "Kept", "\"r1\"");
        let mut meta = meta();
        let transport = MockTransport::new(vec![
            CalDavResponse {
                status: 403,
                headers: Vec::new(),
                body: "<?xml version=\"1.0\"?><d:error xmlns:d=\"DAV:\"><d:valid-sync-token/></d:error>".into(),
            },
            multistatus(
                "<d:response><d:href>/cal/personal/remote-1.ics</d:href><d:propstat><d:prop><d:getetag>\"r1\"</d:getetag></d:prop></d:propstat></d:response><d:sync-token>tok-new</d:sync-token>",
            ),
        ]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert!(!report.incremental, "initial resync is a full listing");
        assert_eq!(report.unchanged, 1);
        assert_eq!(session.sync_token.as_deref(), Some("tok-new"));
        assert!(report.warnings.iter().any(|w| w.contains("expired")));
        let requests = transport.requests.borrow();
        assert_eq!(requests.len(), 2);
        assert!(
            requests[1].body.contains("<d:sync-token></d:sync-token>"),
            "{}",
            requests[1].body
        );
    }

    #[test]
    fn unsupported_sync_report_falls_back_and_is_remembered() {
        let mut store = store_with_event();
        let mut meta = meta();
        let mut session = SyncSession::new();
        let transport = MockTransport::new(vec![
            CalDavResponse {
                status: 400,
                headers: Vec::new(),
                body: "<d:error xmlns:d=\"DAV:\"><d:supported-report/></d:error>".into(),
            },
            multistatus(""), // calendar-query listing
            CalDavResponse {
                status: 201,
                headers: vec![("ETag".into(), "\"v1\"".into())],
                body: String::new(),
            },
        ]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert_eq!(report.uploaded, 1);
        assert!(!report.incremental);
        assert!(session.sync_unsupported);
        assert!(session.sync_token.is_none());
        {
            let requests = transport.requests.borrow();
            assert!(
                requests[1].body.contains("calendar-query"),
                "{}",
                requests[1].body
            );
        }
        // Next round goes straight to the full listing.
        let transport = MockTransport::new(vec![multistatus(
            "<d:response><d:href>/cal/personal/ev-1%40crabby.ics</d:href><d:propstat><d:prop><d:getetag>\"v1\"</d:getetag></d:prop></d:propstat></d:response>",
        )]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert_eq!(report.unchanged, 1);
        let requests = transport.requests.borrow();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].body.contains("calendar-query"));
    }

    #[test]
    fn truncated_sync_reply_falls_back_and_captures_token() {
        let mut store = store_with_event();
        let mut meta = meta();
        let mut session = SyncSession::new();
        let transport = MockTransport::new(vec![
            multistatus(
                "<d:response><d:href>/cal/personal/</d:href><d:status>HTTP/1.1 507 Insufficient Storage</d:status><d:error><d:number-of-matches-within-limits/></d:error></d:response><d:sync-token>tok-partial</d:sync-token>",
            ),
            // PROPFIND sync-token capture (before the listing).
            multistatus(
                "<d:response><d:href>/cal/personal/</d:href><d:propstat><d:prop><d:sync-token>tok-cap</d:sync-token></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>",
            ),
            multistatus(""), // calendar-query listing
            CalDavResponse {
                status: 201,
                headers: vec![("ETag".into(), "\"v1\"".into())],
                body: String::new(),
            },
        ]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert_eq!(report.uploaded, 1);
        assert!(!report.incremental);
        assert_eq!(session.sync_token.as_deref(), Some("tok-cap"));
        assert!(report.warnings.iter().any(|w| w.contains("truncated")));
        let requests = transport.requests.borrow();
        assert_eq!(requests[1].method, "PROPFIND");
        assert!(requests[2].body.contains("calendar-query"));
    }

    #[test]
    fn incomplete_download_holds_token_until_replay_succeeds() {
        let mut store = CalendarStore::new();
        store.add_calendar(Calendar::new("personal", "Personal", "#F06423"));
        let mut meta = meta();
        let mut session = SyncSession::new();
        session.sync_token = Some("tok-1".into());
        let changes = || {
            multistatus(
                "<d:response><d:href>/cal/personal/remote-1.ics</d:href><d:propstat><d:prop><d:getetag>\"r1\"</d:getetag></d:prop></d:propstat></d:response><d:sync-token>tok-2</d:sync-token>",
            )
        };
        // Multiget returns the href without calendar-data.
        let transport = MockTransport::new(vec![
            changes(),
            multistatus(
                "<d:response><d:href>/cal/personal/remote-1.ics</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>",
            ),
        ]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert_eq!(report.downloaded, 0);
        assert_eq!(
            session.sync_token.as_deref(),
            Some("tok-1"),
            "token must not skip past an unapplied change"
        );
        assert!(report.warnings.iter().any(|w| w.contains("token held")));
        // Replay with a good multiget applies and advances.
        let fetched = multistatus(&format!(
            "<d:response><d:href>/cal/personal/remote-1.ics</d:href><d:propstat><d:prop><d:getetag>\"r1\"</d:getetag><c:calendar-data>{}</c:calendar-data></d:prop></d:propstat></d:response>",
            ics_event("remote-1", "Arrived")
        ));
        let transport = MockTransport::new(vec![changes(), fetched]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert_eq!(report.downloaded, 1);
        assert_eq!(session.sync_token.as_deref(), Some("tok-2"));
        assert_eq!(session.failure_streak, 0);
    }

    #[test]
    fn incremental_local_tombstone_still_deletes_remote() {
        let mut store = CalendarStore::new();
        store.add_calendar(Calendar::new("personal", "Personal", "#F06423"));
        let mut meta = meta();
        let mut session = SyncSession::new();
        session.sync_token = Some("tok-1".into());
        // Deleted locally since the last round; absent from the
        // incremental reply means unchanged on the server, so the
        // delete must still propagate.
        session.upsert_local(LocalState {
            uid: "del-1".into(),
            href: Some("https://dav.example.com/cal/personal/del-1.ics".into()),
            etag: Some("\"e1\"".into()),
            dirty: true,
            deleted: true,
        });
        let transport = MockTransport::new(vec![
            multistatus("<d:sync-token>tok-2</d:sync-token>"),
            CalDavResponse {
                status: 204,
                headers: Vec::new(),
                body: String::new(),
            },
        ]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert!(report.incremental);
        assert_eq!(report.deleted_remote, 1);
        assert!(!session.local.contains_key("del-1"));
        assert_eq!(session.sync_token.as_deref(), Some("tok-2"));
        let requests = transport.requests.borrow();
        assert_eq!(requests[1].method, "DELETE");
        assert!(requests[1]
            .headers
            .iter()
            .any(|(k, v)| k == "If-Match" && v == "\"e1\""));
    }

    #[test]
    fn initial_sync_skips_non_calendar_members() {
        let mut store = CalendarStore::new();
        store.add_calendar(Calendar::new("personal", "Personal", "#F06423"));
        let mut meta = meta();
        let mut session = SyncSession::new();
        let listing = multistatus(
            "<d:response><d:href>/cal/personal/photo.png</d:href><d:propstat><d:prop><d:getetag>\"p1\"</d:getetag><d:getcontenttype>image/png</d:getcontenttype></d:prop></d:propstat></d:response>\
             <d:response><d:href>/cal/personal/task.ics</d:href><d:propstat><d:prop><d:getetag>\"t1\"</d:getetag><d:getcontenttype>text/calendar</d:getcontenttype></d:prop></d:propstat></d:response>\
             <d:response><d:href>/cal/personal/remote-1.ics</d:href><d:propstat><d:prop><d:getetag>\"r1\"</d:getetag><d:getcontenttype>text/calendar</d:getcontenttype></d:prop></d:propstat></d:response>\
             <d:sync-token>tok-1</d:sync-token>",
        );
        let vtodo = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:task-1\r\nSUMMARY:Buy milk\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
        let fetched = multistatus(&format!(
            "<d:response><d:href>/cal/personal/task.ics</d:href><d:propstat><d:prop><d:getetag>\"t1\"</d:getetag><c:calendar-data>{vtodo}</c:calendar-data></d:prop></d:propstat></d:response>\
             <d:response><d:href>/cal/personal/remote-1.ics</d:href><d:propstat><d:prop><d:getetag>\"r1\"</d:getetag><c:calendar-data>{}</c:calendar-data></d:prop></d:propstat></d:response>",
            ics_event("remote-1", "Real event")
        ));
        let transport = MockTransport::new(vec![listing, fetched]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert_eq!(report.downloaded, 1, "warnings: {:?}", report.warnings);
        assert!(store.event("remote-1").is_some());
        assert_eq!(
            session.sync_token.as_deref(),
            Some("tok-1"),
            "VTODO/attachment members are handled, not failures"
        );
        let requests = transport.requests.borrow();
        assert!(
            !requests[1].body.contains("photo.png"),
            "attachment must not be downloaded: {}",
            requests[1].body
        );
    }

    #[test]
    fn upload_without_etag_relearns_it_on_full_listing() {
        let mut store = store_with_event();
        let mut meta = meta();
        let mut session = SyncSession::new();
        // Initial sync: empty collection with a token; the PUT
        // returns no ETag.
        let transport = MockTransport::new(vec![
            multistatus("<d:sync-token>tok-1</d:sync-token>"),
            CalDavResponse {
                status: 201,
                headers: Vec::new(),
                body: String::new(),
            },
        ]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert_eq!(report.uploaded, 1);
        assert!(session.needs_full_listing);
        assert_eq!(session.sync_token.as_deref(), Some("tok-1"));
        assert!(session.local["ev-1@crabby"].etag.is_none());
        // The flag and token survive persistence.
        let mut session = SyncSession::deserialize(&session.serialize()).unwrap();
        assert!(session.needs_full_listing);
        // Next round: token capture + full listing relearns the
        // ETag (hash-verified adoption, not a false conflict).
        let transport = MockTransport::new(vec![
            multistatus(
                "<d:response><d:href>/cal/personal/</d:href><d:propstat><d:prop><d:sync-token>tok-2</d:sync-token></d:prop></d:propstat></d:response>",
            ),
            multistatus(
                "<d:response><d:href>/cal/personal/ev-1%40crabby.ics</d:href><d:propstat><d:prop><d:getetag>\"v1\"</d:getetag></d:prop></d:propstat></d:response>",
            ),
        ]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert!(!report.incremental);
        assert_eq!(report.conflicts, 0, "warnings: {:?}", report.warnings);
        assert_eq!(report.unchanged, 1);
        assert!(!session.needs_full_listing);
        assert_eq!(session.local["ev-1@crabby"].etag.as_deref(), Some("\"v1\""));
        assert_eq!(session.sync_token.as_deref(), Some("tok-2"));
        let requests = transport.requests.borrow();
        assert_eq!(requests[0].method, "PROPFIND");
        assert!(requests[1].body.contains("calendar-query"));
    }

    fn unauthorized(challenge: &str) -> CalDavResponse {
        CalDavResponse {
            status: 401,
            headers: vec![("WWW-Authenticate".into(), challenge.into())],
            body: String::new(),
        }
    }

    const DIGEST_CHALLENGE: &str =
        "Digest realm=\"dav\", nonce=\"nonce-123\", qop=\"auth\", algorithm=SHA-256";

    #[test]
    fn auto_mode_upgrades_basic_to_digest_on_challenge() {
        let mut store = store_with_event();
        let mut meta = meta();
        let mut session = SyncSession::new();
        let transport = MockTransport::new(vec![
            unauthorized(DIGEST_CHALLENGE),
            multistatus(""),
            CalDavResponse {
                status: 201,
                headers: vec![("ETag".into(), "\"v1\"".into())],
                body: String::new(),
            },
        ]);
        let report = sync_once(
            &transport,
            &mut store,
            &mut meta,
            &mut session,
            "hunter2",
            NOW,
        )
        .unwrap();
        assert_eq!(report.uploaded, 1);
        assert_eq!(report.auth_scheme, Some("Digest"));
        assert!(report.summary().contains("via Digest auth"));
        let auths = transport.authorizations.borrow();
        assert_eq!(auths.len(), 3, "{auths:?}");
        assert!(auths[0].as_deref().unwrap().starts_with("Basic "));
        let listing_auth = auths[1].as_deref().unwrap();
        assert!(listing_auth.starts_with("Digest "), "{listing_auth}");
        assert!(listing_auth.contains("nc=00000001"), "{listing_auth}");
        assert!(listing_auth.contains("algorithm=SHA-256"), "{listing_auth}");
        let put_auth = auths[2].as_deref().unwrap();
        assert!(put_auth.contains("nc=00000002"), "{put_auth}");
        assert!(
            put_auth.contains("uri=\"/cal/personal/ev-1%40crabby.ics\""),
            "{put_auth}"
        );
        for header in auths.iter().flatten() {
            assert!(
                !header.contains("hunter2"),
                "password never on wire: {header}"
            );
        }
    }

    #[test]
    fn digest_mode_sends_no_preemptive_credential_and_wrong_password_stops() {
        let mut store = store_with_event();
        let mut meta = meta();
        meta.auth_mode = "digest".into();
        let mut session = SyncSession::new();
        let transport = MockTransport::new(vec![
            unauthorized(DIGEST_CHALLENGE),
            multistatus(""),
            CalDavResponse {
                status: 201,
                headers: vec![("ETag".into(), "\"v1\"".into())],
                body: String::new(),
            },
        ]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert_eq!(report.auth_scheme, Some("Digest"));
        let auths = transport.authorizations.borrow();
        assert_eq!(auths[0], None, "Digest mode waits for the challenge");
        assert!(auths[1].as_deref().unwrap().starts_with("Digest "));
        drop(auths);

        let transport = MockTransport::new(vec![
            unauthorized(DIGEST_CHALLENGE),
            unauthorized(DIGEST_CHALLENGE),
        ]);
        let err = sync_once(
            &transport,
            &mut store,
            &mut meta,
            &mut session,
            "wrong",
            NOW,
        )
        .unwrap_err();
        assert!(err.contains("Digest"), "{err}");
        assert!(!err.contains("wrong"), "{err}");
        assert_eq!(transport.requests.borrow().len(), 2);
    }

    #[test]
    fn bearer_mode_and_bearer_only_server_are_honest() {
        let mut store = store_with_event();
        let mut meta = meta();
        meta.auth_mode = "bearer".into();
        let mut session = SyncSession::new();
        let transport = MockTransport::new(vec![
            multistatus(""),
            CalDavResponse {
                status: 201,
                headers: vec![("ETag".into(), "\"v1\"".into())],
                body: String::new(),
            },
        ]);
        let report = sync_once(
            &transport,
            &mut store,
            &mut meta,
            &mut session,
            "ya29.token-1",
            NOW,
        )
        .unwrap();
        assert_eq!(report.auth_scheme, Some("Bearer"));
        assert!(transport
            .authorizations
            .borrow()
            .iter()
            .all(|a| a.as_deref() == Some("Bearer ya29.token-1")));

        let transport = MockTransport::new(vec![unauthorized(
            "Bearer error=\"invalid_token\", error_description=\"expired\"",
        )]);
        let err = sync_once(
            &transport,
            &mut store,
            &mut meta,
            &mut session,
            "ya29.token-1",
            NOW,
        )
        .unwrap_err();
        assert!(err.contains("expired"), "{err}");
        assert!(!err.contains("ya29.token-1"), "{err}");

        meta.auth_mode = "auto".into();
        let transport = MockTransport::new(vec![unauthorized("Bearer realm=\"caldav\"")]);
        let err =
            sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap_err();
        assert!(err.contains("switch"), "{err}");
        assert!(err.contains("Bearer"), "{err}");
        assert_eq!(transport.requests.borrow().len(), 1);
    }

    #[test]
    fn well_known_discovery_lands_on_real_dav_host_without_leaking_credential() {
        let mut store = store_with_event();
        let mut meta = meta();
        meta.server_url = "https://example.com/".into();
        meta.calendar_url = String::new();
        meta.calendar_name = String::new();
        let mut session = SyncSession::new();
        let transport = MockTransport::new(vec![
            CalDavResponse {
                status: 404,
                headers: Vec::new(),
                body: String::new(),
            },
            CalDavResponse {
                status: 301,
                headers: vec![("Location".into(), "https://dav.example.net/dav/".into())],
                body: String::new(),
            },
            multistatus(
                "<d:response><d:href>/dav/</d:href><d:propstat><d:prop>\
                 <d:current-user-principal><d:href>/principals/ada/</d:href>\
                 </d:current-user-principal></d:prop></d:propstat></d:response>",
            ),
            multistatus(
                "<d:response><d:href>/principals/ada/</d:href><d:propstat><d:prop>\
                 <c:calendar-home-set><d:href>/calendars/ada/</d:href>\
                 </c:calendar-home-set></d:prop></d:propstat></d:response>",
            ),
            multistatus(
                "<d:response><d:href>/calendars/ada/personal/</d:href><d:propstat><d:prop>\
                 <d:displayname>Personal</d:displayname>\
                 <d:resourcetype><d:collection/><c:calendar/></d:resourcetype>\
                 </d:prop></d:propstat></d:response>",
            ),
            multistatus(""),
            CalDavResponse {
                status: 201,
                headers: vec![("ETag".into(), "\"v1\"".into())],
                body: String::new(),
            },
        ]);
        let report = sync_once(&transport, &mut store, &mut meta, &mut session, "pw", NOW).unwrap();
        assert_eq!(report.uploaded, 1);
        assert_eq!(meta.server_url, "https://dav.example.net/dav/");
        assert_eq!(
            meta.calendar_url,
            "https://dav.example.net/calendars/ada/personal/"
        );
        let requests = transport.requests.borrow();
        let auths = transport.authorizations.borrow();
        assert_eq!(requests[1].method, "GET");
        assert_eq!(requests[1].url, "https://example.com/.well-known/caldav");
        assert_eq!(auths[1], None, "well-known probe carries no credential");
        assert!(
            requests[2].url.starts_with("https://dav.example.net/"),
            "{}",
            requests[2].url
        );
        assert!(auths[2].as_deref().unwrap().starts_with("Basic "));
    }

    #[test]
    fn loopback_http_transport_round_trip() {
        use std::io::Read as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            assert!(request.starts_with("PROPFIND /cal/ HTTP/1.1"), "{request}");
            assert!(request.contains("Authorization: Basic "));
            stream
                .write_all(b"HTTP/1.1 207 Multi-Status\r\nContent-Length: 2\r\n\r\nok")
                .unwrap();
        });
        let transport = HttpsTransport;
        let request = CalDavRequest {
            method: "PROPFIND",
            url: format!("http://127.0.0.1:{port}/cal/"),
            headers: vec![("Depth".into(), "0".into())],
            body: String::new(),
        };
        let response = transport
            .send(
                &request,
                Some(&crate::caldav::basic_auth_header("ada", "pw")),
            )
            .unwrap();
        assert_eq!(response.status, 207);
        assert_eq!(response.body, "ok");
        server.join().unwrap();
        // Plain HTTP to a non-loopback host is refused.
        let request = CalDavRequest {
            method: "PROPFIND",
            url: "http://dav.example.com/cal/".into(),
            headers: Vec::new(),
            body: String::new(),
        };
        assert!(transport.send(&request, Some("Basic x")).is_err());
    }
}
