//! Live CalDAV sync: HTTPS transport + one-round sync engine.
//!
//! [`crate::caldav`] builds requests and plans actions;
//! [`crate::sync_session`] owns state transitions. This module
//! is the host wiring between them: it executes requests over
//! the foundation TLS 1.3 client (HTTPS only; plain HTTP only
//! for loopback test servers, enforced by
//! [`ServerUrl::parse`]), runs discovery
//! (principal -> calendar-home-set -> calendar list), plans
//! one round against the full calendar-query listing, and
//! applies uploads (conditional PUT), downloads
//! (calendar-multiget), and deletes (conditional DELETE).
//!
//! Safety rules:
//! - The password is supplied per sync by the caller, sent
//!   only as an Authorization header to the configured
//!   origin, never persisted, and scrubbed from error text.
//! - Redirects are followed only within the same origin.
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
    basic_auth_header, calendar_home_request, calendar_list_request, calendar_multiget_request,
    calendar_query_request, classify_status, delete_event_request, first_href, parse_multistatus,
    plan_sync, principal_discovery_request, put_event_request_to, CalDavRequest, LocalState,
    ResponseClass, ServerUrl, SyncAction,
};
use crate::datetime::DateTime;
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
/// must not log the Authorization header.
pub trait CalDavTransport {
    fn send(&self, request: &CalDavRequest, authorization: &str) -> Result<CalDavResponse, String>;
}

/// Production transport over the foundation TLS 1.3 client.
/// Plain HTTP is refused except loopback (local test servers).
pub struct HttpsTransport;

impl CalDavTransport for HttpsTransport {
    fn send(&self, request: &CalDavRequest, authorization: &str) -> Result<CalDavResponse, String> {
        let url = ServerUrl::parse(&request.url).map_err(|e| e.to_string())?;
        let host_header = match url.port {
            Some(p) => format!("{}:{p}", url.host),
            None => url.host.clone(),
        };
        let mut raw = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nAuthorization: {}\r\nAccept: application/xml, text/calendar\r\nConnection: close\r\n",
            request.method, url.path, host_header, authorization
        );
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
    let ics = write_ics(
        calendar,
        std::slice::from_ref(event),
        DateTime::from_epoch_seconds_utc(0),
    );
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in ics.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub calendar_name: String,
    pub uploaded: usize,
    pub downloaded: usize,
    pub deleted_remote: usize,
    pub deleted_local: usize,
    pub conflicts: usize,
    pub unchanged: usize,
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
            if self.conflicts > 0 {
                format!(", {} conflict(s) need your choice", self.conflicts)
            } else {
                String::new()
            }
        )
    }
}

fn scrub(text: &str, password: &str) -> String {
    if password.is_empty() {
        text.to_string()
    } else {
        text.replace(password, "[redacted]")
    }
}

/// Send one request, following same-origin redirects (DAV
/// discovery commonly redirects), and classify the status.
fn send_checked(
    transport: &dyn CalDavTransport,
    base: &ServerUrl,
    mut request: CalDavRequest,
    authorization: &str,
    password: &str,
    what: &str,
) -> Result<CalDavResponse, String> {
    for _ in 0..4 {
        let response = transport
            .send(&request, authorization)
            .map_err(|e| scrub(&e, password))?;
        if matches!(response.status, 301 | 302 | 307 | 308) {
            if let Some(location) = response.header("location") {
                request.url = base
                    .resolve_href(location)
                    .map_err(|e| format!("{what}: {e}"))?;
                continue;
            }
        }
        return match classify_status(response.status) {
            ResponseClass::Ok | ResponseClass::MultiStatus => Ok(response),
            ResponseClass::AuthFailed => Err(format!(
                "{what}: server rejected the username/password (HTTP {})",
                response.status
            )),
            ResponseClass::NotFound => Err(format!(
                "{what}: not found on the server (HTTP {})",
                response.status
            )),
            class => Err(scrub(
                &format!(
                    "{what}: server returned HTTP {} ({class:?})",
                    response.status
                ),
                password,
            )),
        };
    }
    Err(format!("{what}: too many redirects"))
}

/// Discover the calendar collection to sync: the configured
/// URL if set, otherwise principal -> home-set -> first
/// calendar (preferring a name match with the local calendar).
fn discover_calendar(
    transport: &dyn CalDavTransport,
    base: &ServerUrl,
    meta: &CalDavMeta,
    authorization: &str,
    password: &str,
) -> Result<(String, String), String> {
    if !meta.calendar_url.is_empty() {
        let url = base
            .resolve_href(&meta.calendar_url)
            .map_err(|e| e.to_string())?;
        return Ok((url, meta.calendar_name.clone()));
    }
    let principal = send_checked(
        transport,
        base,
        principal_discovery_request(base),
        authorization,
        password,
        "CalDAV principal discovery",
    )?;
    let principal_href = first_href(&principal.body)
        .ok_or_else(|| "CalDAV discovery: no current-user-principal in response".to_string())?;
    let principal_url = base
        .resolve_href(&principal_href)
        .map_err(|e| e.to_string())?;
    let home = send_checked(
        transport,
        base,
        calendar_home_request(principal_url),
        authorization,
        password,
        "CalDAV calendar-home discovery",
    )?;
    let home_href = first_href(&home.body)
        .ok_or_else(|| "CalDAV discovery: no calendar-home-set in response".to_string())?;
    let home_url = base.resolve_href(&home_href).map_err(|e| e.to_string())?;
    let list = send_checked(
        transport,
        base,
        calendar_list_request(home_url),
        authorization,
        password,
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
        url,
        chosen
            .display_name
            .clone()
            .unwrap_or_else(|| "Calendar".into()),
    ))
}

/// Run one full sync round for the configured local calendar.
/// `meta` and `session` are updated in place (discovered URL,
/// ETags, hashes, conflicts, last-sync/error); the caller
/// persists them. `now_unix` stamps DTSTAMP/last-sync.
pub fn sync_once(
    transport: &dyn CalDavTransport,
    store: &mut CalendarStore,
    meta: &mut CalDavMeta,
    session: &mut SyncSession,
    password: &str,
    now_unix: i64,
) -> Result<SyncReport, String> {
    let result = sync_round(transport, store, meta, session, password, now_unix);
    match &result {
        Ok(_) => {
            meta.last_sync_unix = Some(now_unix);
            meta.last_error = String::new();
        }
        Err(e) => {
            meta.last_error = scrub(e, password);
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
    password: &str,
    now_unix: i64,
) -> Result<SyncReport, String> {
    if meta.server_url.trim().is_empty() || meta.username.trim().is_empty() {
        return Err("CalDAV server URL and username are required".into());
    }
    if password.is_empty() {
        return Err("CalDAV password is required (session only, never stored)".into());
    }
    let base = ServerUrl::parse(meta.server_url.trim()).map_err(|e| e.to_string())?;
    let local_calendar = store
        .calendar(&meta.local_calendar_id)
        .cloned()
        .or_else(|| store.calendars.first().cloned())
        .ok_or_else(|| "no local calendar to sync into".to_string())?;
    meta.local_calendar_id = local_calendar.id.clone();
    let authorization = basic_auth_header(meta.username.trim(), password);

    let (calendar_url, calendar_name) =
        discover_calendar(transport, &base, meta, &authorization, password)?;
    meta.calendar_url = calendar_url.clone();
    if meta.calendar_name.is_empty() {
        meta.calendar_name = calendar_name.clone();
    }

    // Full listing (href + ETag). Incremental sync-collection
    // is a later optimization; full listing is always correct.
    let listing = send_checked(
        transport,
        &base,
        calendar_query_request(calendar_url.clone(), None),
        &authorization,
        password,
        "CalDAV calendar query",
    )?;
    let remote = parse_multistatus(&listing.body).map_err(|e| e.to_string())?;
    let mut remote_resources = Vec::new();
    for mut resource in remote.resources {
        resource.href = base
            .resolve_href(&resource.href)
            .unwrap_or_else(|_| resource.href.clone());
        remote_resources.push(resource);
    }

    // Reconcile local state: new events, hash-detected edits,
    // and tombstones for events deleted since the last round.
    let local_events: Vec<_> = store
        .events
        .iter()
        .filter(|e| e.calendar_id == local_calendar.id)
        .cloned()
        .collect();
    let mut hashes: BTreeMap<String, String> = BTreeMap::new();
    for event in &local_events {
        let hash = event_content_hash(&local_calendar, event);
        hashes.insert(event.id.clone(), hash.clone());
        match session.local.get_mut(&event.id) {
            Some(state) => {
                if session
                    .hashes
                    .get(&event.id)
                    .map(|h| h != &hash)
                    .unwrap_or(false)
                {
                    state.dirty = true;
                }
                state.deleted = false;
            }
            None => {
                session.upsert_local(LocalState {
                    uid: event.id.clone(),
                    href: None,
                    etag: None,
                    dirty: true,
                    deleted: false,
                });
            }
        }
    }
    let local_ids: Vec<String> = local_events.iter().map(|e| e.id.clone()).collect();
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

    let actions = plan_sync(&session.local_states(), &remote_resources, false);
    let mut report = SyncReport {
        calendar_name: calendar_name.clone(),
        ..SyncReport::default()
    };
    let stamp = DateTime::from_epoch_seconds_utc(now_unix);

    // Downloads first (one multiget), so a later upload
    // conflict cannot leave the local copy stale.
    let download_hrefs: Vec<String> = actions
        .iter()
        .filter_map(|a| match a {
            SyncAction::Download(href) | SyncAction::DownloadUpdate(href) => Some(href.clone()),
            _ => None,
        })
        .collect();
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
            &authorization,
            password,
            "CalDAV download",
        )?;
        let parsed = parse_multistatus(&fetched.body).map_err(|e| e.to_string())?;
        for resource in &parsed.resources {
            let Some(data) = &resource.calendar_data else {
                continue;
            };
            let href = base
                .resolve_href(&resource.href)
                .unwrap_or_else(|_| resource.href.clone());
            match parse_ics(
                data,
                &local_calendar.id,
                &local_calendar.name,
                &local_calendar.color_hex,
            ) {
                Ok(import) => {
                    for mut event in import.events {
                        event.calendar_id = local_calendar.id.clone();
                        let uid = event.id.clone();
                        hashes.insert(uid.clone(), event_content_hash(&local_calendar, &event));
                        store.add_event(event);
                        session.apply(
                            SyncOutcome::Downloaded {
                                uid,
                                href: href.clone(),
                                etag: resource.etag.clone(),
                            },
                            0,
                            0,
                        );
                        report.downloaded += 1;
                    }
                    report.warnings.extend(import.warnings);
                }
                Err(e) => report
                    .warnings
                    .push(format!("skipped unreadable remote event {href}: {e}")),
            }
        }
    }

    for action in &actions {
        match action {
            SyncAction::UploadNew(uid) | SyncAction::UploadUpdate(uid, _, _) => {
                let Some(event) = store.event(uid).cloned() else {
                    continue;
                };
                let ics = write_ics(&local_calendar, std::slice::from_ref(&event), stamp);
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
                match transport.send(&request, &authorization) {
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
                    Err(e) => return Err(scrub(&e, password)),
                }
            }
            SyncAction::DeleteRemote(uid, href, etag) => {
                let request = delete_event_request(href.clone(), etag.as_deref());
                match transport.send(&request, &authorization) {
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
                    Err(e) => return Err(scrub(&e, password)),
                }
            }
            SyncAction::DeleteLocal(uid) => {
                store.remove_event(uid);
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
            SyncAction::Unchanged(_) => report.unchanged += 1,
            SyncAction::Download(_) | SyncAction::DownloadUpdate(_) => {}
        }
    }

    session.hashes = hashes;
    session.finish_round(report.conflicts == 0, remote.sync_token.clone());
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
    }

    impl MockTransport {
        fn new(responses: Vec<CalDavResponse>) -> Self {
            MockTransport {
                responses: RefCell::new(responses),
                requests: RefCell::new(Vec::new()),
            }
        }
    }

    impl CalDavTransport for MockTransport {
        fn send(
            &self,
            request: &CalDavRequest,
            authorization: &str,
        ) -> Result<CalDavResponse, String> {
            assert!(authorization.starts_with("Basic "), "auth header present");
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
            .send(&request, &basic_auth_header("ada", "pw"))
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
        assert!(transport.send(&request, "Basic x").is_err());
    }
}
