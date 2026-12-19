//! CardDAV transport + sync orchestration (Leap-26): the
//! host half the `carddav` planner was missing. Discovery
//! (principal -> addressbook-home-set -> collections),
//! full listing via addressbook-query (address-data inline,
//! so the three-way planner sees real remote hashes), then
//! conditional PUT/DELETE for uploads and local apply for
//! downloads. Conflicts are reported, never auto-resolved;
//! deletes only when the caller explicitly allows them.
//!
//! Security: HTTPS only, every href resolved against and
//! pinned to the configured server origin (an absolute href
//! to another host is refused by name - a hostile listing
//! must not redirect the credential), redirects are not
//! followed for authenticated requests, the password rides
//! only in the Authorization header to that origin and is
//! never persisted or logged, responses are size-capped.

use crate::carddav::{
    addressbook_home_request, apply_remote_cards, collection_list_request, delete_request,
    parse_card_listing, parse_discovery, plan_carddav_sync, principal_discovery_request,
    put_new_request, put_update_request, query_request, CardDavActionKind, CardDavPlanOptions,
    CardDavState, DavRequest, RemoteCard,
};
use crate::contacts::AddressBook;
use crate::jmap_sync::parse_https_url;
use std::io::{Read, Write};

pub const MAX_CARDDAV_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

/// Persisted CardDAV account config (never the password).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CardDavConfig {
    /// `https://host[:port][/path]` base the user entered.
    pub server_url: String,
    pub username: String,
    /// Discovered collection href (path or same-origin URL).
    pub collection_href: String,
    pub collection_name: String,
    pub last_sync_unix: Option<i64>,
    pub last_error: String,
    /// Serialized `CardDavState`; empty before first sync.
    pub state: String,
}

impl CardDavConfig {
    pub fn validate(&self) -> Result<String, String> {
        let parsed = parse_https_url(self.server_url.trim())
            .map_err(|_| "CardDAV server must be an https:// URL".to_string())?;
        if self.username.trim().is_empty() {
            return Err("CardDAV username is empty".into());
        }
        Ok(parsed.origin())
    }
}

#[derive(Clone, Debug)]
pub struct DavResponse {
    pub status: u16,
    pub etag: String,
    pub body: String,
}

/// Transport seam: production HTTPS, scripted in tests. The
/// authorization value is passed separately so request data
/// (which may be logged in errors) never carries it.
pub trait DavTransport {
    fn send(
        &self,
        url: &str,
        request: &DavRequest,
        authorization: Option<&str>,
    ) -> Result<DavResponse, String>;
}

pub struct HttpsDavTransport;

impl DavTransport for HttpsDavTransport {
    fn send(
        &self,
        url: &str,
        request: &DavRequest,
        authorization: Option<&str>,
    ) -> Result<DavResponse, String> {
        let parsed = parse_https_url(url).map_err(|_| "refusing non-HTTPS CardDAV URL")?;
        let host_header = match parsed.port {
            Some(p) => format!("{}:{p}", parsed.host),
            None => parsed.host.clone(),
        };
        let mut raw = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nAccept: application/xml, text/vcard\r\nConnection: close\r\n",
            request.method, parsed.path_and_query, host_header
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
        let roots = foundation::tls_client::RootStore::system_cached()
            .map_err(|e| format!("loading system trust roots: {e}"))?;
        let mut cfg = foundation::tls_client::TlsConnectConfig::new(roots);
        cfg.alpn = Vec::new();
        cfg.timeout = Some(std::time::Duration::from_secs(30));
        let host = parsed.host.trim_matches(['[', ']']);
        let mut stream =
            foundation::tls_client::TlsStream::connect(host, parsed.port.unwrap_or(443), &cfg)
                .map_err(|e| format!("connecting to {}: {e}", parsed.host))?;
        stream
            .write_all(raw.as_bytes())
            .map_err(|e| format!("sending CardDAV request: {e}"))?;
        stream.flush().ok();
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 16384];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    bytes.extend_from_slice(&chunk[..n]);
                    if bytes.len() > MAX_CARDDAV_RESPONSE_BYTES {
                        return Err("CardDAV response exceeds the size cap".into());
                    }
                }
                Err(e) => return Err(format!("reading CardDAV response: {e}")),
            }
        }
        parse_http_response(&bytes)
    }
}

fn parse_http_response(bytes: &[u8]) -> Result<DavResponse, String> {
    let split = bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("malformed HTTP response from CardDAV server")?;
    let head = String::from_utf8_lossy(&bytes[..split]).into_owned();
    let mut lines = head.lines();
    let status_line = lines.next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or("malformed HTTP status from CardDAV server")?;
    let mut etag = String::new();
    let mut chunked = false;
    let mut content_length: Option<usize> = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            match name.trim().to_ascii_lowercase().as_str() {
                "etag" => etag = value.trim().to_string(),
                "transfer-encoding" => chunked = value.to_ascii_lowercase().contains("chunked"),
                "content-length" => content_length = value.trim().parse().ok(),
                _ => {}
            }
        }
    }
    let body_bytes = &bytes[split + 4..];
    let decoded = if chunked {
        decode_chunked(body_bytes)?
    } else if let Some(len) = content_length {
        body_bytes[..len.min(body_bytes.len())].to_vec()
    } else {
        body_bytes.to_vec()
    };
    Ok(DavResponse {
        status,
        etag,
        body: String::from_utf8_lossy(&decoded).into_owned(),
    })
}

fn decode_chunked(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut rest = bytes;
    loop {
        let eol = rest
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("malformed chunked CardDAV response")?;
        let size_text = String::from_utf8_lossy(&rest[..eol]).into_owned();
        let size = usize::from_str_radix(size_text.trim().split(';').next().unwrap_or(""), 16)
            .map_err(|_| "malformed chunk size in CardDAV response")?;
        rest = &rest[eol + 2..];
        if size == 0 {
            break;
        }
        if rest.len() < size {
            return Err("truncated chunked CardDAV response".into());
        }
        out.extend_from_slice(&rest[..size]);
        if out.len() > MAX_CARDDAV_RESPONSE_BYTES {
            return Err("CardDAV response exceeds the size cap".into());
        }
        rest = &rest[size..];
        if rest.starts_with(b"\r\n") {
            rest = &rest[2..];
        }
    }
    Ok(out)
}

/// Resolve `href` against the pinned origin. Absolute hrefs
/// must be same-origin HTTPS; paths join the origin.
pub fn resolve_pinned(origin: &str, href: &str) -> Result<String, String> {
    let href = href.trim();
    if href.starts_with("https://") {
        let parsed = parse_https_url(href).map_err(|_| "invalid href from CardDAV server")?;
        if parsed.origin() != origin {
            return Err(format!(
                "CardDAV href to {} refused: not the configured server (host pinning)",
                parsed.host
            ));
        }
        Ok(href.to_string())
    } else if href.starts_with('/') && !href.starts_with("//") {
        Ok(format!("{origin}{href}"))
    } else {
        Err(format!(
            "CardDAV href {href:?} refused: not an absolute path"
        ))
    }
}

fn basic_auth(username: &str, password: &str) -> String {
    // Standard base64, no padding omission.
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let input = format!("{username}:{password}");
    let bytes = input.as_bytes();
    let mut out = String::from("Basic ");
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0] as u32,
            *chunk.get(1).unwrap_or(&0) as u32,
            *chunk.get(2).unwrap_or(&0) as u32,
        ];
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CardDavSyncReport {
    pub collection_name: String,
    pub uploaded: usize,
    pub downloaded: usize,
    pub deleted_remote: usize,
    pub deleted_local: usize,
    pub conflicts: Vec<String>,
    pub warnings: Vec<String>,
    pub summary: String,
}

struct Session<'a> {
    transport: &'a dyn DavTransport,
    origin: String,
    authorization: String,
}

impl Session<'_> {
    fn send(&self, request: &DavRequest) -> Result<DavResponse, String> {
        let url = resolve_pinned(&self.origin, &request.href)?;
        let response = self
            .transport
            .send(&url, request, Some(&self.authorization))?;
        if (300..400).contains(&response.status) {
            return Err(format!(
                "CardDAV server redirected {} {} (HTTP {}); redirects are not followed with credentials",
                request.method, request.href, response.status
            ));
        }
        if response.status == 401 || response.status == 403 {
            return Err(format!(
                "CardDAV server refused the credentials (HTTP {})",
                response.status
            ));
        }
        Ok(response)
    }
    fn send_ok(&self, request: &DavRequest, what: &str) -> Result<DavResponse, String> {
        let response = self.send(request)?;
        if !(200..300).contains(&response.status) && response.status != 207 {
            return Err(format!("{what} failed with HTTP {}", response.status));
        }
        Ok(response)
    }
}

/// Discover the address book collection: principal -> home
/// set -> first addressbook collection. When the config
/// already names a collection, discovery is skipped.
fn discover_collection(
    session: &Session,
    config: &CardDavConfig,
) -> Result<(String, String), String> {
    if !config.collection_href.trim().is_empty() {
        // Still pin-check it before any credential is sent.
        resolve_pinned(&session.origin, &config.collection_href)?;
        return Ok((
            config.collection_href.clone(),
            config.collection_name.clone(),
        ));
    }
    let base = parse_https_url(config.server_url.trim())
        .map_err(|_| "CardDAV server must be an https:// URL")?;
    let base_path = base.path_and_query.split('?').next().unwrap_or("/");
    let start = if base_path == "/" || base_path.is_empty() {
        "/.well-known/carddav".to_string()
    } else {
        base_path.to_string()
    };
    let principal_resp = session.send_ok(
        &principal_discovery_request(&start).map_err(|e| e.to_string())?,
        "CardDAV principal discovery",
    )?;
    let principal = parse_discovery(&principal_resp.body)
        .map_err(|e| e.to_string())?
        .principal_href;
    if principal.is_empty() {
        return Err("CardDAV server reported no current-user-principal".into());
    }
    resolve_pinned(&session.origin, &principal)?;
    let home_resp = session.send_ok(
        &addressbook_home_request(&principal).map_err(|e| e.to_string())?,
        "CardDAV addressbook-home discovery",
    )?;
    let home = parse_discovery(&home_resp.body)
        .map_err(|e| e.to_string())?
        .home_href;
    if home.is_empty() {
        return Err("CardDAV server reported no addressbook-home-set".into());
    }
    resolve_pinned(&session.origin, &home)?;
    let list_resp = session.send_ok(
        &collection_list_request(&home).map_err(|e| e.to_string())?,
        "CardDAV collection listing",
    )?;
    let discovery = parse_discovery(&list_resp.body).map_err(|e| e.to_string())?;
    let collection = discovery
        .collections
        .iter()
        .find(|c| c.is_addressbook)
        .ok_or("no address book collection found on the CardDAV server")?;
    resolve_pinned(&session.origin, &collection.href)?;
    Ok((collection.href.clone(), collection.display_name.clone()))
}

/// One full sync round. Mutates `book` and `config` (state,
/// collection, last sync/error) only with what the server
/// actually confirmed; per-card failures land in warnings
/// and keep their base state so the next round retries.
pub fn sync_carddav(
    transport: &dyn DavTransport,
    config: &mut CardDavConfig,
    book: &mut AddressBook,
    password: &str,
    allow_deletes: bool,
    now_unix: i64,
) -> Result<CardDavSyncReport, String> {
    let origin = config.validate()?;
    if password.is_empty() {
        return Err("enter the CardDAV password (it is never stored)".into());
    }
    let session = Session {
        transport,
        origin,
        authorization: basic_auth(config.username.trim(), password),
    };
    let outcome = sync_inner(&session, config, book, allow_deletes, now_unix);
    match &outcome {
        Ok(_) => {
            config.last_sync_unix = Some(now_unix);
            config.last_error.clear();
        }
        Err(e) => config.last_error = e.clone(),
    }
    outcome
}

fn sync_inner(
    session: &Session,
    config: &mut CardDavConfig,
    book: &mut AddressBook,
    allow_deletes: bool,
    now_unix: i64,
) -> Result<CardDavSyncReport, String> {
    let (collection_href, collection_name) = discover_collection(session, config)?;
    config.collection_href = collection_href.clone();
    if !collection_name.is_empty() {
        config.collection_name = collection_name.clone();
    }
    let mut state = if config.state.trim().is_empty() {
        CardDavState::new(&collection_href)
    } else {
        CardDavState::parse(&config.state).map_err(|e| format!("stored CardDAV state: {e}"))?
    };
    if state.collection_href != collection_href {
        // Collection changed: old base hashes describe another
        // book; start fresh rather than plan against them.
        state = CardDavState::new(&collection_href);
    }
    let listing_resp = session.send_ok(
        &query_request(&collection_href, None).map_err(|e| e.to_string())?,
        "CardDAV addressbook query",
    )?;
    let listing = parse_card_listing(&listing_resp.body).map_err(|e| e.to_string())?;
    if listing.truncated {
        return Err(
            "CardDAV listing was truncated by the server; refusing to plan against a partial book"
                .into(),
        );
    }
    // Pin-check every remote href before planning.
    for card in &listing.cards {
        resolve_pinned(&session.origin, &card.href)?;
    }
    let plan = plan_carddav_sync(
        book,
        &state,
        &listing.cards,
        CardDavPlanOptions {
            allow_deletes,
            full_listing: true,
        },
    );
    let mut report = CardDavSyncReport {
        collection_name: if collection_name.is_empty() {
            collection_href.clone()
        } else {
            collection_name
        },
        summary: plan.summary(),
        ..Default::default()
    };
    let remote_by_href: std::collections::BTreeMap<&str, &RemoteCard> =
        listing.cards.iter().map(|c| (c.href.as_str(), c)).collect();
    for action in &plan.actions {
        match action.kind {
            CardDavActionKind::UploadNew | CardDavActionKind::UploadUpdate => {
                let Some(contact) = book.contact(&action.uid).cloned() else {
                    continue;
                };
                let request = if action.kind == CardDavActionKind::UploadNew {
                    put_new_request(&collection_href, &contact)
                } else {
                    put_update_request(&action.href, &action.etag, &contact)
                }
                .map_err(|e| e.to_string())?;
                match session.send(&request) {
                    Ok(resp) if (200..300).contains(&resp.status) => {
                        report.uploaded += 1;
                        state.record_synced(&action.uid, &request.href, &resp.etag, &request.body);
                    }
                    Ok(resp) => report.warnings.push(format!(
                        "upload {} refused with HTTP {} (kept for next sync)",
                        contact.label(),
                        resp.status
                    )),
                    Err(e) => report
                        .warnings
                        .push(format!("upload {} failed: {e}", contact.label())),
                }
            }
            CardDavActionKind::DownloadNew | CardDavActionKind::DownloadUpdate => {
                let Some(card) = remote_by_href.get(action.href.as_str()) else {
                    continue;
                };
                let applied = apply_remote_cards(book, std::slice::from_ref(*card), now_unix);
                if applied.added + applied.updated > 0 {
                    report.downloaded += applied.added + applied.updated;
                    // Base hash must describe the local
                    // representation: the planner compares it
                    // against the contact's own vCard hash, and
                    // a server-normalized card (VERSION, params)
                    // would otherwise look like a local edit
                    // next round. Server edits still surface
                    // via the ETag.
                    if let Some(contact) = book.contact(&action.uid) {
                        let local_vcard =
                            crate::contacts::write_vcards(std::slice::from_ref(contact));
                        state.record_synced(&action.uid, &card.href, &card.etag, &local_vcard);
                    } else if let Some(vcard) = &card.vcard {
                        state.record_synced(&action.uid, &card.href, &card.etag, vcard);
                    }
                }
                report.warnings.extend(applied.warnings);
            }
            CardDavActionKind::DeleteRemote => {
                let request = delete_request(
                    &action.href,
                    if action.etag.is_empty() {
                        None
                    } else {
                        Some(&action.etag)
                    },
                )
                .map_err(|e| e.to_string())?;
                match session.send(&request) {
                    Ok(resp) if (200..300).contains(&resp.status) || resp.status == 404 => {
                        report.deleted_remote += 1;
                        state.forget(&action.uid);
                    }
                    Ok(resp) => report.warnings.push(format!(
                        "delete {} refused with HTTP {}",
                        action.uid, resp.status
                    )),
                    Err(e) => report.warnings.push(format!("delete {}: {e}", action.uid)),
                }
            }
            CardDavActionKind::DeleteLocal => {
                if book.remove(&action.uid) {
                    report.deleted_local += 1;
                }
                state.forget(&action.uid);
            }
            CardDavActionKind::Conflict => {
                report
                    .conflicts
                    .push(format!("{}: {}", action.uid, action.reason));
            }
            CardDavActionKind::Skip => {
                report
                    .warnings
                    .push(format!("{} skipped: {}", action.uid, action.reason));
            }
            CardDavActionKind::Unchanged => {
                // Adopt/refresh the base for identical cards.
                if let Some(card) = remote_by_href.get(action.href.as_str()) {
                    if let Some(vcard) = &card.vcard {
                        state.record_synced(&action.uid, &card.href, &card.etag, vcard);
                    }
                } else if book.contact(&action.uid).is_none() {
                    state.forget(&action.uid);
                }
            }
        }
    }
    state.collection_href = collection_href;
    config.state = state.serialize();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contacts::{Contact, ContactEmail, EmailKind};
    use std::cell::RefCell;

    struct Scripted {
        replies: RefCell<Vec<(u16, String, String)>>,
        seen: RefCell<Vec<(String, String, bool)>>,
    }
    impl DavTransport for Scripted {
        fn send(
            &self,
            url: &str,
            request: &DavRequest,
            authorization: Option<&str>,
        ) -> Result<DavResponse, String> {
            self.seen.borrow_mut().push((
                request.method.clone(),
                url.to_string(),
                authorization.is_some_and(|a| a.starts_with("Basic ")),
            ));
            let (status, etag, body) = self.replies.borrow_mut().remove(0);
            Ok(DavResponse { status, etag, body })
        }
    }

    fn contact(id: &str, name: &str, email: &str) -> Contact {
        let mut c = Contact::new(id, name);
        c.emails.push(ContactEmail {
            address: email.into(),
            kind: EmailKind::Home,
            preferred: true,
        });
        c
    }

    const PRINCIPAL: &str = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:"><D:response><D:href>/.well-known/carddav</D:href><D:propstat><D:prop><D:current-user-principal><D:href>/principals/user/</D:href></D:current-user-principal></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>"#;
    const HOME: &str = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:carddav"><D:response><D:href>/principals/user/</D:href><D:propstat><D:prop><C:addressbook-home-set><D:href>/books/user/</D:href></C:addressbook-home-set></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>"#;
    const COLLECTIONS: &str = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:carddav"><D:response><D:href>/books/user/personal/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/><C:addressbook/></D:resourcetype><D:displayname>Personal</D:displayname></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>"#;

    fn listing(cards: &[(&str, &str, &str)]) -> String {
        let mut out = String::from(
            r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:carddav">"#,
        );
        for (href, etag, vcard) in cards {
            out.push_str(&format!(
                "<D:response><D:href>{href}</D:href><D:propstat><D:prop><D:getetag>{etag}</D:getetag><C:address-data>{vcard}</C:address-data></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
            ));
        }
        out.push_str("</D:multistatus>");
        out
    }

    #[test]
    fn discovery_download_upload_and_state_round_trip() {
        let remote_vcard = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:remote-1\r\nFN:Remote Person\r\nEMAIL:remote@example.com\r\nEND:VCARD";
        let transport = Scripted {
            replies: RefCell::new(vec![
                (207, String::new(), PRINCIPAL.into()),
                (207, String::new(), HOME.into()),
                (207, String::new(), COLLECTIONS.into()),
                (
                    207,
                    String::new(),
                    listing(&[("/books/user/personal/remote-1.vcf", "\"e1\"", remote_vcard)]),
                ),
                (201, "\"e2\"".into(), String::new()), // PUT local-1
            ]),
            seen: RefCell::new(Vec::new()),
        };
        let mut config = CardDavConfig {
            server_url: "https://dav.example.com".into(),
            username: "user".into(),
            ..Default::default()
        };
        let mut book = AddressBook::new();
        book.add(contact("local-1", "Local Person", "local@example.com"), 100)
            .unwrap();
        let report =
            sync_carddav(&transport, &mut config, &mut book, "secret", false, 200).unwrap();
        assert_eq!(report.downloaded, 1);
        assert_eq!(report.uploaded, 1);
        assert_eq!(book.contacts.len(), 2);
        assert_eq!(config.collection_href, "/books/user/personal/");
        assert_eq!(config.last_sync_unix, Some(200));
        assert!(!config.state.contains("secret"));
        let seen = transport.seen.borrow();
        assert!(seen
            .iter()
            .all(|(_, url, auth)| { url.starts_with("https://dav.example.com") && *auth }));
        // Second round: everything unchanged, no PUT.
        let transport2 = Scripted {
            replies: RefCell::new(vec![(
                207,
                String::new(),
                listing(&[
                    ("/books/user/personal/remote-1.vcf", "\"e1\"", remote_vcard),
                    (
                        "/books/user/personal/local-1.vcf",
                        "\"e2\"",
                        &crate::contacts::write_vcards(&[book.contact("local-1").unwrap().clone()]),
                    ),
                ]),
            )]),
            seen: RefCell::new(Vec::new()),
        };
        let report2 =
            sync_carddav(&transport2, &mut config, &mut book, "secret", false, 300).unwrap();
        assert_eq!(report2.uploaded, 0);
        assert_eq!(report2.downloaded, 0);
        assert!(report2.conflicts.is_empty(), "{:?}", report2.conflicts);
    }

    #[test]
    fn cross_host_href_and_http_server_are_refused() {
        assert!(resolve_pinned("https://dav.example.com", "https://evil.example/x").is_err());
        assert!(resolve_pinned("https://dav.example.com", "//evil.example/x").is_err());
        assert_eq!(
            resolve_pinned("https://dav.example.com", "/books/").unwrap(),
            "https://dav.example.com/books/"
        );
        let mut config = CardDavConfig {
            server_url: "http://dav.example.com".into(),
            username: "user".into(),
            ..Default::default()
        };
        let mut book = AddressBook::new();
        let transport = Scripted {
            replies: RefCell::new(Vec::new()),
            seen: RefCell::new(Vec::new()),
        };
        assert!(sync_carddav(&transport, &mut config, &mut book, "secret", false, 1).is_err());
        assert!(transport.seen.borrow().is_empty());
    }
}
