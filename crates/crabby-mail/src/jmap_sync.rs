//! Live JMAP sync + submission (Leap-23): the host wiring
//! between the [`crate::jmap`] planning layer and the local
//! store.
//!
//! Honest scope: session discovery (RFC 8620 section 2,
//! well-known URL, HTTPS redirects only), Bearer token or
//! HTTP Basic app-password auth, `Mailbox/get`, initial
//! `Email/query` + `Email/get` sync into the local store,
//! incremental `Email/changes` rounds against the persisted
//! state string (full resync when the server cannot
//! calculate changes), and outbox submission via blob upload
//! + `Email/import` + `EmailSubmission/set` with
//! `onSuccessUpdateEmail` filing into Sent. Sending refuses
//! by name when the session offers no submission capability
//! or no identity/mailbox to file into; it never fakes a
//! sent state.
//!
//! Safety rules:
//! - HTTPS only, everywhere: discovery, redirects, and every
//!   session endpoint. A plaintext or credential-bearing URL
//!   is refused before any bytes move.
//! - After discovery, requests are pinned to the session
//!   object's own endpoints (api/upload/download templates);
//!   a method call can only ever POST to `apiUrl`.
//! - The credential is supplied per cycle by the caller, sent
//!   only as an Authorization header, never persisted, and
//!   scrubbed from every error string. `Debug` is redacted.
//! - Response bodies are capped; a hostile server cannot
//!   exhaust memory. Attachment bodies are not downloaded
//!   during sync (metadata only, like oversized IMAP parts);
//!   blob download is available on the client for the GUI
//!   fetch path.
//! - Real-server proof (a live JMAP provider account) is
//!   owed and not claimed; tests use a scripted transport
//!   with hand-built RFC-shaped fixtures.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{Read, Write};

use crate::jmap::{
    build_request, expand_download_url, expand_upload_url, local_folder_for_role, negotiate,
    parse_changes, parse_email_summary, parse_identity, parse_mailbox, parse_response,
    parse_session, parse_set_result, plan_email_query, plan_get, plan_submission, MethodCall,
    Session, CAP_CORE, CAP_MAIL, CAP_SUBMISSION,
};
use crate::protocol::{drain_queue, DrainReport, MailError, SmtpReceipt, SyncReport};
use crate::{
    base64_encode, Address, Attachment, Folder, FolderKind, FolderStatus, JmapAuthMode, Json,
    MailStore, Message,
};

pub const MAX_JMAP_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
/// Initial-sync cap per mailbox (newest first). The state
/// string still advances, so later rounds are incremental;
/// older mail beyond the cap is a named limit, not silent
/// completeness (see docs/CRABBY_MAIL.md).
pub const JMAP_SYNC_LIMIT_PER_MAILBOX: u64 = 200;
const MAX_REDIRECTS: usize = 5;
const MAX_CHANGES_ROUNDS: usize = 20;

// ---------------------------------------------------------------- auth

/// Per-cycle JMAP credential. Never persisted; `Debug`
/// redacted; scrubbed from errors via [`JmapAuth::scrub`].
#[derive(Clone)]
pub enum JmapAuth {
    Bearer(String),
    Basic { username: String, password: String },
}

impl fmt::Debug for JmapAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JmapAuth::Bearer(_) => write!(f, "JmapAuth::Bearer(<redacted>)"),
            JmapAuth::Basic { username, .. } => {
                write!(
                    f,
                    "JmapAuth::Basic {{ username: {username:?}, password: <redacted> }}"
                )
            }
        }
    }
}

impl JmapAuth {
    /// Build from the account's configured mode and the vault
    /// secret (token or app password). An OAuth access token
    /// is always a Bearer token, whatever the mode says.
    pub fn from_secret(
        mode: JmapAuthMode,
        username: &str,
        secret: &str,
        is_oauth: bool,
    ) -> JmapAuth {
        if is_oauth || mode == JmapAuthMode::Bearer {
            JmapAuth::Bearer(secret.to_string())
        } else {
            JmapAuth::Basic {
                username: username.to_string(),
                password: secret.to_string(),
            }
        }
    }

    pub fn kind_label(&self) -> &'static str {
        match self {
            JmapAuth::Bearer(_) => "Bearer token",
            JmapAuth::Basic { .. } => "Basic (app password)",
        }
    }

    fn authorization_header(&self) -> Result<String, String> {
        let value = match self {
            JmapAuth::Bearer(token) => {
                if token.is_empty() || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
                    return Err(
                        "JMAP Bearer token is empty or contains whitespace; refusing to send it"
                            .into(),
                    );
                }
                format!("Bearer {token}")
            }
            JmapAuth::Basic { username, password } => {
                if username.contains(':')
                    || username.chars().any(|c| c.is_control())
                    || password.chars().any(|c| c.is_control())
                {
                    return Err(
                        "JMAP Basic username/password contains control characters; refusing".into(),
                    );
                }
                format!(
                    "Basic {}",
                    base64_encode(format!("{username}:{password}").as_bytes())
                )
            }
        };
        Ok(value)
    }

    /// Remove the secret (and its Basic base64 form) from
    /// server/transport error text before it is shown or
    /// stored.
    pub fn scrub(&self, text: &str) -> String {
        let mut out = text.to_string();
        let secrets: Vec<String> = match self {
            JmapAuth::Bearer(token) => vec![token.clone()],
            JmapAuth::Basic { username, password } => vec![
                password.clone(),
                base64_encode(format!("{username}:{password}").as_bytes()),
            ],
        };
        for secret in secrets {
            if secret.len() >= 4 {
                out = out.replace(&secret, "<redacted>");
            }
        }
        out
    }
}

// ---------------------------------------------------------------- transport

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JmapHttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JmapHttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl JmapHttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Transport seam: production is [`HttpsJmapTransport`];
/// tests use a scripted mock. Implementations must not log
/// the Authorization header.
pub trait JmapTransport {
    fn send(&self, request: &JmapHttpRequest) -> Result<JmapHttpResponse, String>;
}

/// Production transport over the foundation TLS 1.3 client.
/// HTTPS only; there is no plaintext or loopback exception
/// for JMAP (credentials and mail never cross cleartext).
pub struct HttpsJmapTransport;

impl JmapTransport for HttpsJmapTransport {
    fn send(&self, request: &JmapHttpRequest) -> Result<JmapHttpResponse, String> {
        let url = parse_https_url(&request.url)?;
        let host_header = match url.port {
            Some(p) => format!("{}:{p}", url.host),
            None => url.host.clone(),
        };
        let mut raw = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nConnection: close\r\n",
            request.method, url.path_and_query, host_header
        );
        for (k, v) in &request.headers {
            if k.contains(['\r', '\n']) || v.contains(['\r', '\n']) {
                return Err("refusing header with CR/LF".into());
            }
            raw.push_str(&format!("{k}: {v}\r\n"));
        }
        raw.push_str(&format!("Content-Length: {}\r\n\r\n", request.body.len()));
        let mut bytes = raw.into_bytes();
        bytes.extend_from_slice(&request.body);

        let roots = foundation::tls_client::RootStore::system_cached()
            .map_err(|e| format!("loading system trust roots: {e}"))?;
        let mut cfg = foundation::tls_client::TlsConnectConfig::new(roots);
        cfg.alpn = Vec::new();
        cfg.timeout = Some(std::time::Duration::from_secs(30));
        let host = url.host.trim_matches(['[', ']']);
        let mut stream =
            foundation::tls_client::TlsStream::connect(host, url.port.unwrap_or(443), &cfg)
                .map_err(|e| format!("connecting to {}: {e}", url.host))?;
        stream
            .write_all(&bytes)
            .map_err(|e| format!("sending JMAP request: {e}"))?;
        stream.flush().ok();
        let mut response_bytes = Vec::new();
        let mut chunk = [0u8; 16384];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    response_bytes.extend_from_slice(&chunk[..n]);
                    if response_bytes.len() > MAX_JMAP_RESPONSE_BYTES + 65536 {
                        return Err(format!(
                            "JMAP response exceeds the {} MiB cap",
                            MAX_JMAP_RESPONSE_BYTES / (1024 * 1024)
                        ));
                    }
                }
                Err(e) => return Err(format!("reading JMAP response: {e}")),
            }
        }
        parse_http_response(&response_bytes)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpsUrl {
    pub host: String,
    pub port: Option<u16>,
    pub path_and_query: String,
}

impl HttpsUrl {
    /// Origin for pinning comparisons (host lowercased,
    /// default port normalized away).
    pub fn origin(&self) -> String {
        match self.port {
            Some(p) if p != 443 => format!("https://{}:{p}", self.host.to_ascii_lowercase()),
            _ => format!("https://{}", self.host.to_ascii_lowercase()),
        }
    }
}

/// Strict HTTPS URL parse: no userinfo, no fragment, no
/// whitespace/control characters, explicit host.
pub fn parse_https_url(url: &str) -> Result<HttpsUrl, String> {
    if url.len() > 8192 || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("JMAP URL is too long or contains whitespace".into());
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "JMAP URL must start with https:// - plaintext is refused".to_string())?;
    if rest.contains('#') {
        return Err("JMAP URL must not carry a fragment".into());
    }
    let (authority, path) = match rest.find(['/', '?']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err("JMAP URL must name a host without embedded credentials".into());
    }
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        // IPv6 literal.
        let end = stripped
            .find(']')
            .ok_or_else(|| "JMAP URL has a malformed IPv6 host".to_string())?;
        let host = format!("[{}]", &stripped[..end]);
        let tail = &stripped[end + 1..];
        let port = if tail.is_empty() {
            None
        } else if let Some(p) = tail.strip_prefix(':') {
            Some(
                p.parse::<u16>()
                    .map_err(|_| "JMAP URL port is invalid".to_string())?,
            )
        } else {
            return Err("JMAP URL authority is malformed".into());
        };
        (host, port)
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => (
                h.to_string(),
                Some(
                    p.parse::<u16>()
                        .map_err(|_| "JMAP URL port is invalid".to_string())?,
                ),
            ),
            _ => (authority.to_string(), None),
        }
    };
    if host.is_empty() {
        return Err("JMAP URL must name a host".into());
    }
    let path_and_query = if path.starts_with('?') {
        format!("/{path}")
    } else {
        path.to_string()
    };
    Ok(HttpsUrl {
        host,
        port,
        path_and_query,
    })
}

/// Resolve a redirect Location against the current URL.
/// HTTPS only: a downgrade or credential-bearing target is
/// refused by name.
fn resolve_redirect(current: &str, location: &str) -> Result<String, String> {
    let location = location.trim();
    if location.starts_with("https://") {
        parse_https_url(location)?;
        return Ok(location.to_string());
    }
    if location.contains("://") {
        return Err(format!(
            "JMAP redirect to a non-HTTPS URL refused: {}",
            location.chars().take(80).collect::<String>()
        ));
    }
    let base = parse_https_url(current)?;
    let origin = base.origin();
    if let Some(path) = location.strip_prefix('/') {
        return Ok(format!("{origin}/{path}"));
    }
    // Relative to the current path's directory.
    let dir = match base.path_and_query.rfind('/') {
        Some(i) => &base.path_and_query[..=i],
        None => "/",
    };
    Ok(format!("{origin}{dir}{location}"))
}

fn parse_http_response(raw: &[u8]) -> Result<JmapHttpResponse, String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response from JMAP server".to_string())?;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut body = raw[split + 4..].to_vec();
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
    if chunked {
        body = decode_chunked(&body)?;
    } else if let Some(len) = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
    {
        body.truncate(len);
    }
    if body.len() > MAX_JMAP_RESPONSE_BYTES {
        return Err(format!(
            "JMAP response exceeds the {} MiB cap",
            MAX_JMAP_RESPONSE_BYTES / (1024 * 1024)
        ));
    }
    Ok(JmapHttpResponse {
        status,
        headers,
        body,
    })
}

fn decode_chunked(body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let line_end = rest
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| "malformed chunked JMAP response".to_string())?;
        let size_text = String::from_utf8_lossy(&rest[..line_end]).into_owned();
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| "malformed chunk size in JMAP response".to_string())?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if rest.len() < size + 2 {
            return Err("truncated chunked JMAP response".into());
        }
        out.extend_from_slice(&rest[..size]);
        if out.len() > MAX_JMAP_RESPONSE_BYTES {
            return Err("JMAP response exceeds the size cap".into());
        }
        rest = &rest[size + 2..];
    }
}

// ---------------------------------------------------------------- client

/// Authenticated JMAP client over a transport seam. The
/// session object is fetched once per cycle; every later
/// request is pinned to its endpoints.
pub struct JmapClient<'a> {
    transport: &'a dyn JmapTransport,
    auth: JmapAuth,
    session_url: String,
    session: Option<Session>,
}

impl<'a> JmapClient<'a> {
    pub fn new(
        transport: &'a dyn JmapTransport,
        auth: JmapAuth,
        session_url: &str,
    ) -> Result<JmapClient<'a>, String> {
        parse_https_url(session_url)?;
        Ok(JmapClient {
            transport,
            auth,
            session_url: session_url.to_string(),
            session: None,
        })
    }

    fn scrub(&self, text: &str) -> String {
        self.auth.scrub(text)
    }

    fn send_authed(
        &self,
        method: &str,
        url: &str,
        content_type: Option<&str>,
        body: Vec<u8>,
    ) -> Result<JmapHttpResponse, String> {
        parse_https_url(url)?;
        let mut headers = vec![(
            "Authorization".to_string(),
            self.auth.authorization_header()?,
        )];
        if let Some(ct) = content_type {
            headers.push(("Content-Type".to_string(), ct.to_string()));
        }
        let request = JmapHttpRequest {
            method: method.to_string(),
            url: url.to_string(),
            headers,
            body,
        };
        self.transport.send(&request).map_err(|e| self.scrub(&e))
    }

    /// Fetch and validate the session object, following
    /// HTTPS redirects (the well-known URL commonly redirects
    /// to the provider's real session endpoint; the
    /// credential is re-applied at each hop because the user
    /// pointed discovery at their provider, and a downgrade
    /// is refused). After this, requests pin to the session
    /// endpoints.
    pub fn discover(&mut self) -> Result<&Session, String> {
        let mut url = self.session_url.clone();
        for _ in 0..=MAX_REDIRECTS {
            let response = self.send_authed("GET", &url, None, Vec::new())?;
            match response.status {
                200 => {
                    let session = parse_session(&response.body_text())
                        .map_err(|e| self.scrub(&format!("JMAP session object: {e}")))?;
                    // parse_session already enforces https +
                    // credential-free endpoints; re-check with
                    // the strict parser for pinning.
                    for endpoint in [&session.api_url, &session.upload_url, &session.download_url] {
                        let probe = endpoint
                            .replace("{accountId}", "probe")
                            .replace("{blobId}", "probe")
                            .replace("{name}", "probe")
                            .replace("{type}", "text/plain");
                        parse_https_url(&probe)
                            .map_err(|e| format!("JMAP session endpoint refused: {e}"))?;
                    }
                    self.session = Some(session);
                    return Ok(self.session.as_ref().unwrap());
                }
                301 | 302 | 303 | 307 | 308 => {
                    let location = response
                        .header("location")
                        .ok_or_else(|| "JMAP discovery redirect without Location".to_string())?
                        .to_string();
                    url = resolve_redirect(&url, &location)?;
                }
                401 | 403 => {
                    return Err(format!(
                        "JMAP authentication failed (HTTP {}): the {} was refused; check the token/app password in Account setup",
                        response.status,
                        self.auth.kind_label()
                    ));
                }
                status => {
                    return Err(self.scrub(&format!(
                        "JMAP session discovery failed (HTTP {status}): {}",
                        response.body_text().chars().take(200).collect::<String>()
                    )));
                }
            }
        }
        Err("JMAP session discovery redirected too many times".into())
    }

    pub fn session(&self) -> Option<&Session> {
        self.session.as_ref()
    }

    /// One method-call request, POSTed only to the session
    /// `apiUrl`. Method-level errors surface by type.
    pub fn call(
        &self,
        using: &[&str],
        calls: &[MethodCall],
    ) -> Result<crate::jmap::Response, String> {
        let session = self
            .session
            .as_ref()
            .ok_or_else(|| "JMAP session not discovered yet".to_string())?;
        let body = build_request(session, using, calls).map_err(|e| e.to_string())?;
        let response = self.send_authed(
            "POST",
            &session.api_url.clone(),
            Some("application/json"),
            body.into_bytes(),
        )?;
        match response.status {
            200 => parse_response(&response.body_text())
                .map_err(|e| self.scrub(&format!("JMAP response: {e}"))),
            401 | 403 => Err(format!(
                "JMAP authentication failed (HTTP {}): the {} was refused",
                response.status,
                self.auth.kind_label()
            )),
            status => Err(self.scrub(&format!(
                "JMAP request failed (HTTP {status}): {}",
                response.body_text().chars().take(200).collect::<String>()
            ))),
        }
    }

    fn call_one(&self, using: &[&str], name: &str, args: Json) -> Result<Json, String> {
        let response = self.call(
            using,
            &[MethodCall {
                name: name.to_string(),
                args,
                call_id: "c0".into(),
            }],
        )?;
        if let Some(kind) = response.error_for("c0") {
            let detail = response
                .for_call("c0")
                .first()
                .and_then(|r| r.args.get("description"))
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string();
            return Err(self.scrub(&format!(
                "JMAP {name} refused ({kind}){}",
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            )));
        }
        response
            .for_call("c0")
            .first()
            .map(|r| r.args.clone())
            .ok_or_else(|| format!("JMAP {name} returned no result"))
    }

    /// Upload a blob (raw message for submission) to the
    /// session upload endpoint; returns the blob id.
    pub fn upload_blob(
        &self,
        account_id: &str,
        content_type: &str,
        bytes: &[u8],
    ) -> Result<String, String> {
        let session = self
            .session
            .as_ref()
            .ok_or_else(|| "JMAP session not discovered yet".to_string())?;
        if session.limits.max_size_upload > 0 && bytes.len() as u64 > session.limits.max_size_upload
        {
            return Err(format!(
                "message is {} bytes, over the server maxSizeUpload {}",
                bytes.len(),
                session.limits.max_size_upload
            ));
        }
        let url = expand_upload_url(&session.upload_url, account_id).map_err(|e| e.to_string())?;
        let response = self.send_authed("POST", &url, Some(content_type), bytes.to_vec())?;
        if response.status != 201 && response.status != 200 {
            return Err(self.scrub(&format!(
                "JMAP blob upload failed (HTTP {}): {}",
                response.status,
                response.body_text().chars().take(200).collect::<String>()
            )));
        }
        let parsed = crate::parse_json(&response.body_text())
            .map_err(|e| format!("JMAP upload response: {e}"))?;
        parsed
            .get("blobId")
            .and_then(Json::as_str)
            .map(str::to_string)
            .ok_or_else(|| "JMAP upload response carried no blobId".to_string())
    }

    /// Download a blob from the session download endpoint
    /// (attachment fetch path).
    pub fn download_blob(
        &self,
        account_id: &str,
        blob_id: &str,
        name: &str,
        mime: &str,
    ) -> Result<Vec<u8>, String> {
        let session = self
            .session
            .as_ref()
            .ok_or_else(|| "JMAP session not discovered yet".to_string())?;
        let url = expand_download_url(&session.download_url, account_id, blob_id, name, mime)
            .map_err(|e| e.to_string())?;
        let response = self.send_authed("GET", &url, None, Vec::new())?;
        if response.status != 200 {
            return Err(self.scrub(&format!(
                "JMAP blob download failed (HTTP {})",
                response.status
            )));
        }
        Ok(response.body)
    }
}

// ---------------------------------------------------------------- sync

fn label_for_email(email_id: &str) -> String {
    format!("jmap:{email_id}")
}

fn email_id_from_labels(labels: &[String]) -> Option<&str> {
    labels.iter().find_map(|l| l.strip_prefix("jmap:"))
}

/// RFC 3339 UTCDate -> unix seconds, bounded and strict
/// enough for `receivedAt`/`sentAt` (offset forms accepted).
pub fn parse_jmap_date(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20 || bytes.get(4) != Some(&b'-') || bytes.get(10) != Some(&b'T') {
        return None;
    }
    let num = |from: usize, len: usize| -> Option<i64> { text.get(from..from + len)?.parse().ok() };
    let (year, month, day) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (hour, min, sec) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return None;
    }
    // Days since epoch (civil calendar algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let mut unix = days * 86400 + hour * 3600 + min * 60 + sec;
    // Offset suffix: Z or +HH:MM / -HH:MM (fractional seconds
    // may precede it).
    let tail = &text[19..];
    let tail = tail.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    if tail == "Z" || tail.is_empty() {
        return Some(unix);
    }
    let sign = match tail.as_bytes().first() {
        Some(b'+') => 1,
        Some(b'-') => -1,
        _ => return None,
    };
    let oh: i64 = tail.get(1..3)?.parse().ok()?;
    let om: i64 = tail.get(4..6)?.parse().ok()?;
    unix -= sign * (oh * 3600 + om * 60);
    Some(unix)
}

const EMAIL_PROPERTIES: &[&str] = &[
    "id",
    "blobId",
    "threadId",
    "mailboxIds",
    "keywords",
    "size",
    "receivedAt",
    "messageId",
    "inReplyTo",
    "references",
    "from",
    "to",
    "cc",
    "bcc",
    "replyTo",
    "subject",
    "preview",
    "hasAttachment",
    "attachments",
    "textBody",
    "htmlBody",
    "bodyValues",
];

/// Map one Email object (summary + body values) into a local
/// message in `folder_id`.
fn message_from_jmap(
    account_id: &str,
    folder_id: &str,
    obj: &Json,
    now_unix: i64,
) -> Result<Message, String> {
    let summary = parse_email_summary(obj).map_err(|e| e.to_string())?;
    let body_values = obj.get("bodyValues").cloned().unwrap_or(Json::Null);
    let body_part = |key: &str| -> String {
        let mut out = String::new();
        if let Some(parts) = obj.get(key).and_then(Json::as_arr) {
            for part in parts {
                if let Some(part_id) = part.get("partId").and_then(Json::as_str) {
                    if let Some(value) = body_values
                        .get(part_id)
                        .and_then(|v| v.get("value"))
                        .and_then(Json::as_str)
                    {
                        if !out.is_empty() {
                            out.push('\n');
                        }
                        out.push_str(value);
                    }
                }
            }
        }
        out
    };
    let body_text = body_part("textBody");
    let html = body_part("htmlBody");
    let attachments = obj
        .get("attachments")
        .and_then(Json::as_arr)
        .map(|items| {
            items
                .iter()
                .map(|a| {
                    Attachment::metadata(
                        a.get("name").and_then(Json::as_str).unwrap_or("attachment"),
                        a.get("type")
                            .and_then(Json::as_str)
                            .unwrap_or("application/octet-stream"),
                        a.get("size").and_then(Json::as_u64).unwrap_or(0),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let mut labels = vec![label_for_email(&summary.id)];
    // Unknown keywords survive as labels so a later push or
    // filter can still see them; system keywords became flags.
    for kw in &summary.unknown_keywords {
        labels.push(format!("kw:{kw}"));
    }
    // Attachment blob ids ride as labels for the fetch path.
    for blob in &summary.attachment_blob_ids {
        labels.push(format!("jmap-blob:{blob}"));
    }
    Ok(Message {
        id: String::new(),
        account_id: account_id.to_string(),
        folder_id: folder_id.to_string(),
        message_id_header: summary.message_id.first().cloned(),
        in_reply_to: summary.in_reply_to.first().cloned(),
        references: summary.references.clone(),
        from: summary
            .from
            .first()
            .cloned()
            .unwrap_or_else(|| Address::new(Some("Unknown sender"), "unknown@invalid")),
        to: summary.to.clone(),
        cc: summary.cc.clone(),
        bcc: summary.bcc.clone(),
        subject: summary.subject.clone(),
        date_unix: parse_jmap_date(&summary.received_at).unwrap_or(now_unix),
        body_text: if body_text.is_empty() && !summary.preview.is_empty() && html.is_empty() {
            // Preview-only honesty: the server gave no body
            // part; show the preview rather than blank.
            summary.preview.clone()
        } else {
            body_text
        },
        body_html: if html.is_empty() { None } else { Some(html) },
        flags: summary.flags,
        attachments,
        labels,
        modseq: None,
        list_unsubscribe: None,
        list_unsubscribe_post: false,
        list_id: None,
        auto_submitted: None,
        authentication: None,
        autocrypt: None,
        autocrypt_gossip: Vec::new(),
    })
}

/// Role priority when an email sits in several mailboxes:
/// the local model files a message in exactly one folder.
fn role_priority(role: Option<&str>) -> u8 {
    match role {
        Some("inbox") => 0,
        Some("sent") => 1,
        Some("drafts") => 2,
        Some("archive") => 3,
        Some("spam") | Some("junk") => 4,
        Some("trash") => 5,
        _ => 6,
    }
}

/// One JMAP sync round into the local store. Returns the
/// same report shape as IMAP sync so the GUI session/status
/// surfaces stay transport-agnostic.
pub fn sync_jmap_account(
    store: &mut MailStore,
    account_id: &str,
    transport: &dyn JmapTransport,
    auth: JmapAuth,
    now_unix: i64,
) -> Result<SyncReport, String> {
    let config = store
        .account(account_id)
        .and_then(|a| a.jmap.clone())
        .ok_or_else(|| format!("account {account_id} has no JMAP configuration"))?;
    let mut client = JmapClient::new(transport, auth, &config.session_url)?;
    let session = client.discover()?.clone();
    let negotiation = negotiate(&session, &[CAP_CORE, CAP_MAIL, CAP_SUBMISSION]);
    if !negotiation.can_read_mail {
        return Err(format!(
            "JMAP server does not offer mail for this account ({}); nothing synced",
            if negotiation.missing.is_empty() {
                "no primary mail account".to_string()
            } else {
                format!("missing {}", negotiation.missing.join(", "))
            }
        ));
    }
    let remote_account = session
        .primary_account(CAP_MAIL)
        .map(|a| a.id.clone())
        .unwrap();
    let mut report = SyncReport::default();

    // --- Mailboxes ---
    let mailbox_args = client.call_one(
        &[CAP_CORE, CAP_MAIL],
        "Mailbox/get",
        plan_get(
            &session,
            &remote_account,
            None,
            Some(&[
                "id",
                "name",
                "parentId",
                "role",
                "sortOrder",
                "totalEmails",
                "unreadEmails",
                "isSubscribed",
            ]),
        )
        .map_err(|e| e.to_string())?,
    )?;
    let mailbox_state = mailbox_args
        .get("state")
        .and_then(Json::as_str)
        .map(str::to_string);
    let mut mailboxes = Vec::new();
    for item in mailbox_args
        .get("list")
        .and_then(Json::as_arr)
        .unwrap_or(&[])
    {
        match parse_mailbox(item) {
            Ok(mb) => mailboxes.push(mb),
            Err(e) => report.folder_errors.push(format!("skipped a mailbox: {e}")),
        }
    }
    report.folders_seen = mailboxes.len();

    // Map remote mailboxes to local folders (role -> system
    // folder; otherwise a custom folder matched by remote id,
    // created on first sight; parent links resolved after).
    let mut folder_by_mailbox: BTreeMap<String, String> = BTreeMap::new();
    let mut role_by_mailbox: BTreeMap<String, Option<String>> = BTreeMap::new();
    for mb in &mailboxes {
        role_by_mailbox.insert(mb.id.clone(), mb.role.clone());
        let kind = mb
            .role
            .as_deref()
            .and_then(local_folder_for_role)
            .and_then(FolderKind::from_str);
        let local_id = if let Some(kind) = kind {
            match store.system_folder(account_id, kind) {
                Some(folder) => folder.id.clone(),
                None => continue,
            }
        } else if let Some(existing) = store
            .folders
            .iter()
            .find(|f| f.account_id == account_id && f.remote_id.as_deref() == Some(&mb.id))
        {
            existing.id.clone()
        } else {
            let id = format!("{account_id}-jmap-{}", mb.id);
            if store.folder(&id).is_none() {
                store.folders.push(Folder {
                    id: id.clone(),
                    account_id: account_id.to_string(),
                    name: if mb.name.is_empty() {
                        "Mailbox".into()
                    } else {
                        mb.name.clone()
                    },
                    kind: FolderKind::Custom,
                    parent_id: None,
                    remote_status: None,
                    remote_id: Some(mb.id.clone()),
                });
                report.folders_created += 1;
            }
            id
        };
        // Refresh name/counts from the server listing.
        if let Some(folder) = store.folders.iter_mut().find(|f| f.id == local_id) {
            folder.remote_id = Some(mb.id.clone());
            if folder.kind == FolderKind::Custom && !mb.name.is_empty() {
                folder.name = mb.name.clone();
            }
            folder.remote_status = Some(FolderStatus {
                messages: Some(mb.total_emails),
                unseen: Some(mb.unread_emails),
                ..FolderStatus::default()
            });
        }
        folder_by_mailbox.insert(mb.id.clone(), local_id);
    }
    // Parent links for custom folders.
    for mb in &mailboxes {
        if let (Some(local), Some(parent_remote)) =
            (folder_by_mailbox.get(&mb.id), mb.parent_id.as_ref())
        {
            if let Some(parent_local) = folder_by_mailbox.get(parent_remote) {
                let (local, parent_local) = (local.clone(), parent_local.clone());
                if local != parent_local {
                    if let Some(folder) = store.folders.iter_mut().find(|f| f.id == local) {
                        if folder.kind == FolderKind::Custom {
                            folder.parent_id = Some(parent_local);
                        }
                    }
                }
            }
        }
    }
    report.folders_synced = folder_by_mailbox.len();
    if let Some(inbox) = mailboxes
        .iter()
        .find(|m| m.role.as_deref() == Some("inbox"))
    {
        report.inbox_exists = inbox.total_emails.min(u64::from(u32::MAX)) as u32;
    }

    let pick_folder = |mailbox_ids: &[String]| -> Option<String> {
        mailbox_ids
            .iter()
            .filter_map(|id| {
                folder_by_mailbox.get(id).map(|f| {
                    (
                        role_priority(role_by_mailbox.get(id).and_then(|r| r.as_deref())),
                        f.clone(),
                    )
                })
            })
            .min_by_key(|(prio, _)| *prio)
            .map(|(_, f)| f)
    };

    let fetch_emails = |client: &JmapClient, ids: &[String]| -> Result<Vec<Json>, String> {
        let mut out = Vec::new();
        for chunk in ids.chunks(100) {
            let mut args = plan_get(
                &session,
                &remote_account,
                Some(chunk),
                Some(EMAIL_PROPERTIES),
            )
            .map_err(|e| e.to_string())?;
            if let Json::Obj(pairs) = &mut args {
                pairs.push(("fetchTextBodyValues".into(), Json::Bool(true)));
                pairs.push(("fetchHTMLBodyValues".into(), Json::Bool(true)));
                pairs.push(("maxBodyValueBytes".into(), Json::Num(1_048_576.0)));
            }
            let result = client.call_one(&[CAP_CORE, CAP_MAIL], "Email/get", args)?;
            if let Some(list) = result.get("list").and_then(Json::as_arr) {
                out.extend(list.iter().cloned());
            }
        }
        Ok(out)
    };

    let apply_email =
        |store: &mut MailStore, report: &mut SyncReport, obj: &Json| -> Result<(), String> {
            let summary = parse_email_summary(obj).map_err(|e| e.to_string())?;
            let Some(folder_id) = pick_folder(&summary.mailbox_ids) else {
                return Ok(()); // in no mapped mailbox; not filed locally
            };
            let existing = store.messages.iter().position(|m| {
                m.account_id == account_id
                    && email_id_from_labels(&m.labels) == Some(summary.id.as_str())
            });
            let mut message = message_from_jmap(account_id, &folder_id, obj, now_unix)?;
            match existing {
                Some(index) => {
                    let old = &store.messages[index];
                    let flags_changed = old.flags != message.flags;
                    message.id = old.id.clone();
                    // Preserve local-only labels the server does
                    // not know about (user labels, imap identity
                    // from a previous account type).
                    for label in &old.labels {
                        if !label.starts_with("jmap:")
                            && !label.starts_with("jmap-blob:")
                            && !label.starts_with("kw:")
                            && !message.labels.contains(label)
                        {
                            message.labels.push(label.clone());
                        }
                    }
                    store.messages[index] = message;
                    if flags_changed {
                        report.flags_refreshed += 1;
                    }
                    report.already_present += 1;
                }
                None => {
                    store.add_message(message);
                    report.imported += 1;
                }
            }
            Ok(())
        };

    // --- Emails: incremental changes or initial query ---
    let stored_state = config
        .email_state
        .clone()
        .filter(|_| config.remote_account_id.as_deref() == Some(&remote_account));
    let mut new_email_state: Option<String> = None;
    let mut did_incremental = false;
    if let Some(since) = &stored_state {
        let mut since = since.clone();
        for _ in 0..MAX_CHANGES_ROUNDS {
            let args = crate::jmap::plan_changes(&remote_account, &since, Some(500))
                .map_err(|e| e.to_string())?;
            let result = client.call_one(&[CAP_CORE, CAP_MAIL], "Email/changes", args)?;
            let changes = parse_changes(&result);
            if changes.cannot_calculate {
                break;
            }
            did_incremental = true;
            let mut fetch_ids = changes.created.clone();
            fetch_ids.extend(changes.updated.iter().cloned());
            for obj in fetch_emails(&client, &fetch_ids)? {
                apply_email(store, &mut report, &obj)?;
            }
            for destroyed in &changes.destroyed {
                let before = store.messages.len();
                store.messages.retain(|m| {
                    !(m.account_id == account_id
                        && email_id_from_labels(&m.labels) == Some(destroyed.as_str()))
                });
                report.removed += before - store.messages.len();
            }
            since = changes.new_state.clone();
            new_email_state = Some(changes.new_state);
            if !changes.has_more {
                break;
            }
        }
    }
    if !did_incremental {
        // Initial sync (or cannotCalculateChanges): newest
        // page per mailbox, then record the Email state from
        // a query response so the next round is incremental.
        let mut seen_ids: Vec<String> = Vec::new();
        for mb in &mailboxes {
            if !folder_by_mailbox.contains_key(&mb.id) {
                continue;
            }
            let filter = Json::Obj(vec![("inMailbox".into(), Json::Str(mb.id.clone()))]);
            let args = plan_email_query(
                &session,
                &remote_account,
                Some(filter),
                "receivedAt",
                false,
                0,
                JMAP_SYNC_LIMIT_PER_MAILBOX,
                false,
            )
            .map_err(|e| e.to_string())?;
            let result = client.call_one(&[CAP_CORE, CAP_MAIL], "Email/query", args)?;
            if let Some(state) = result.get("queryState").and_then(Json::as_str) {
                let _ = state; // queryState is not the Email state
            }
            for id in result
                .get("ids")
                .and_then(Json::as_arr)
                .unwrap_or(&[])
                .iter()
                .filter_map(Json::as_str)
            {
                if !seen_ids.iter().any(|s| s == id) {
                    seen_ids.push(id.to_string());
                }
            }
        }
        // Email state via a zero-id get (state is returned on
        // every /get response).
        let state_args = plan_get(&session, &remote_account, Some(&[]), Some(&["id"]))
            .map_err(|e| e.to_string())?;
        let state_result = client.call_one(&[CAP_CORE, CAP_MAIL], "Email/get", state_args)?;
        new_email_state = state_result
            .get("state")
            .and_then(Json::as_str)
            .map(str::to_string);
        for obj in fetch_emails(&client, &seen_ids)? {
            apply_email(store, &mut report, &obj)?;
        }
    }

    // Record session facts for the next round + dialog.
    if let Some(acc) = store.accounts.iter_mut().find(|a| a.id == account_id) {
        if let Some(jmap) = &mut acc.jmap {
            jmap.api_url = Some(session.api_url.clone());
            jmap.remote_account_id = Some(remote_account);
            if new_email_state.is_some() {
                jmap.email_state = new_email_state;
            }
            if mailbox_state.is_some() {
                jmap.mailbox_state = mailbox_state;
            }
        }
        acc.sync_state = crate::SyncState::Connected;
    }
    Ok(report)
}

/// Fetch one metadata-only JMAP attachment blob on demand
/// (the GUI click-to-fetch path). The blob id recorded at
/// sync time selects the attachment; size is verified
/// against the stored metadata and the refetch cap, and
/// bytes that fit the local store cap are backfilled.
pub fn fetch_jmap_attachment(
    store: &mut MailStore,
    account_id: &str,
    message_id: &str,
    attachment_index: usize,
    transport: &dyn JmapTransport,
    auth: JmapAuth,
) -> Result<crate::protocol::AttachmentRefetch, String> {
    let config = store
        .account(account_id)
        .and_then(|a| a.jmap.clone())
        .ok_or_else(|| format!("account {account_id} has no JMAP configuration"))?;
    let msg = store
        .message(message_id)
        .filter(|m| m.account_id == account_id)
        .cloned()
        .ok_or_else(|| format!("unknown message {message_id}"))?;
    let att = msg
        .attachments
        .get(attachment_index)
        .cloned()
        .ok_or_else(|| format!("message has no attachment #{attachment_index}"))?;
    if att.has_data() {
        return Err("attachment bytes are already stored locally".into());
    }
    if att.size_bytes > crate::MAX_REFETCH_ATTACHMENT_BYTES as u64 {
        return Err(format!(
            "{} is {} - over the on-demand fetch cap, so it stays metadata only",
            att.filename,
            att.size_label()
        ));
    }
    let blob_id = msg
        .labels
        .iter()
        .filter_map(|l| l.strip_prefix("jmap-blob:"))
        .nth(attachment_index)
        .map(str::to_string)
        .ok_or_else(|| {
            format!(
                "{} is metadata only and no JMAP blob is recorded for it; sync again, then click to fetch",
                att.filename
            )
        })?;
    let mut client = JmapClient::new(transport, auth, &config.session_url)?;
    let session = client.discover()?.clone();
    let remote_account = session
        .primary_account(CAP_MAIL)
        .map(|a| a.id.clone())
        .ok_or_else(|| "JMAP session has no primary mail account".to_string())?;
    let data = client.download_blob(&remote_account, &blob_id, &att.filename, &att.content_type)?;
    if att.size_bytes > 0 && data.len() as u64 != att.size_bytes {
        return Err(format!(
            "JMAP blob size mismatch for {}: metadata says {} bytes, server sent {}",
            att.filename,
            att.size_bytes,
            data.len()
        ));
    }
    if data.len() <= crate::MAX_STORED_ATTACHMENT_BYTES {
        if let Some(stored) = store
            .message_mut(message_id)
            .and_then(|m| m.attachments.get_mut(attachment_index))
        {
            stored.data = data.clone();
        }
    }
    Ok(crate::protocol::AttachmentRefetch {
        filename: att.filename.clone(),
        content_type: att.content_type.clone(),
        data,
        mime_section: "jmap-blob".into(),
        remote_folder: "JMAP".into(),
        uid: 0,
    })
}

// ---------------------------------------------------------------- submission

/// Drain due outbox entries for a JMAP account via blob
/// upload + `Email/import` + `EmailSubmission/set`.
/// Refuses by name (entries stay queued) when the session
/// offers no submission capability, the account is
/// read-only, or no identity/mailbox can file the sent copy.
pub fn submit_jmap_queued(
    store: &mut MailStore,
    account_id: &str,
    transport: &dyn JmapTransport,
    auth: JmapAuth,
    now_unix: i64,
) -> Result<DrainReport, String> {
    let config = store
        .account(account_id)
        .and_then(|a| a.jmap.clone())
        .ok_or_else(|| format!("account {account_id} has no JMAP configuration"))?;
    let email = store
        .account(account_id)
        .map(|a| a.email.clone())
        .unwrap_or_default();
    let mut client = JmapClient::new(transport, auth, &config.session_url)?;
    let session = client.discover()?.clone();
    if !session.has_capability(CAP_SUBMISSION) {
        return Err(
            "JMAP server offers no EmailSubmission capability; mail stays queued, not sent".into(),
        );
    }
    let remote_account = session
        .primary_account(CAP_MAIL)
        .map(|a| a.id.clone())
        .ok_or_else(|| "JMAP session has no primary mail account; mail stays queued".to_string())?;
    if session
        .account(&remote_account)
        .is_some_and(|a| a.is_read_only)
    {
        return Err("JMAP account is read-only; mail stays queued, not sent".into());
    }

    // Identity + filing mailboxes.
    let identity_args = client.call_one(
        &[CAP_CORE, CAP_SUBMISSION],
        "Identity/get",
        plan_get(&session, &remote_account, None, None).map_err(|e| e.to_string())?,
    )?;
    let identities: Vec<_> = identity_args
        .get("list")
        .and_then(Json::as_arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(|i| parse_identity(i).ok())
        .collect();
    let mailbox_args = client.call_one(
        &[CAP_CORE, CAP_MAIL],
        "Mailbox/get",
        plan_get(&session, &remote_account, None, Some(&["id", "role"]))
            .map_err(|e| e.to_string())?,
    )?;
    let mut drafts_id: Option<String> = None;
    let mut sent_id: Option<String> = None;
    for item in mailbox_args
        .get("list")
        .and_then(Json::as_arr)
        .unwrap_or(&[])
    {
        if let Ok(mb) = parse_mailbox(item) {
            match mb.role.as_deref() {
                Some("drafts") => drafts_id = Some(mb.id),
                Some("sent") => sent_id = Some(mb.id),
                _ => {}
            }
        }
    }
    let import_mailbox = drafts_id
        .clone()
        .or_else(|| sent_id.clone())
        .ok_or_else(|| {
            "JMAP account has no Drafts or Sent mailbox to file into; mail stays queued".to_string()
        })?;

    let client_ref = &client;
    let report = drain_queue(&mut store.outbox_queue, account_id, now_unix, |queued| {
        let identity = identities
            .iter()
            .find(|i| i.email.eq_ignore_ascii_case(&queued.envelope_from))
            .or_else(|| {
                identities
                    .iter()
                    .find(|i| i.email.eq_ignore_ascii_case(&email))
            })
            .or_else(|| identities.first())
            .ok_or_else(|| {
                MailError::Unsupported(
                    "JMAP account has no Identity to send as; mail stays queued".into(),
                )
            })?;
        let blob_id = client_ref
            .upload_blob(
                &remote_account,
                "message/rfc822",
                queued.raw_message.as_bytes(),
            )
            .map_err(MailError::Protocol)?;
        // Import into Drafts (or Sent) as a draft, then
        // submit; onSuccessUpdateEmail files it into Sent
        // and clears $draft.
        let import_obj = Json::Obj(vec![
            ("blobId".into(), Json::Str(blob_id)),
            (
                "mailboxIds".into(),
                Json::Obj(vec![(import_mailbox.clone(), Json::Bool(true))]),
            ),
            (
                "keywords".into(),
                Json::Obj(vec![
                    ("$draft".into(), Json::Bool(true)),
                    ("$seen".into(), Json::Bool(true)),
                ]),
            ),
        ]);
        // Email/import has its own argument shape (not a
        // /set), built directly.
        let import_result = client_ref
            .call_one(
                &[CAP_CORE, CAP_MAIL],
                "Email/import",
                Json::Obj(vec![
                    ("accountId".into(), Json::Str(remote_account.clone())),
                    (
                        "emails".into(),
                        Json::Obj(vec![("imported".into(), import_obj)]),
                    ),
                ]),
            )
            .map_err(MailError::Protocol)?;
        let import_set = parse_set_result(&import_result);
        let email_id = import_set.created.get("imported").cloned().ok_or_else(|| {
            let kind = import_set
                .not_created
                .get("imported")
                .cloned()
                .unwrap_or_else(|| "unknown".into());
            MailError::Server(format!("JMAP Email/import refused ({kind})"))
        })?;
        let mut submission_args = plan_submission(
            &session,
            &remote_account,
            &identity.id,
            &email_id,
            &queued.envelope_from,
            &queued.recipients,
            None,
        )
        .map_err(|e| MailError::Protocol(e.to_string()))?;
        if let (Json::Obj(pairs), Some(sent)) = (&mut submission_args, &sent_id) {
            let mut patch = vec![
                (format!("mailboxIds/{sent}"), Json::Bool(true)),
                ("keywords/$draft".into(), Json::Null),
            ];
            if let Some(drafts) = &drafts_id {
                if drafts != sent {
                    patch.push((format!("mailboxIds/{drafts}"), Json::Null));
                }
            }
            pairs.push((
                "onSuccessUpdateEmail".into(),
                Json::Obj(vec![("#submission".into(), Json::Obj(patch))]),
            ));
        }
        let submission_result = client_ref
            .call_one(
                &[CAP_CORE, CAP_SUBMISSION],
                "EmailSubmission/set",
                submission_args,
            )
            .map_err(MailError::Protocol)?;
        let submission_set = parse_set_result(&submission_result);
        if submission_set.created.contains_key("submission") {
            Ok(SmtpReceipt {
                accepted: queued.recipients.clone(),
                rejected: Vec::new(),
                server_reply: "JMAP EmailSubmission accepted".into(),
                enhanced_code: None,
                body_transport: crate::protocol::SmtpBodyTransport::Data,
                pipelined_envelope: false,
                dsn_requested: false,
                smtputf8_used: false,
            })
        } else {
            let kind = submission_set
                .not_created
                .get("submission")
                .cloned()
                .unwrap_or_else(|| "unknown".into());
            Err(MailError::Server(format!(
                "JMAP EmailSubmission refused ({kind}); mail stays queued"
            )))
        }
    });
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const SESSION_JSON: &str = r#"{
      "capabilities": {
        "urn:ietf:params:jmap:core": {"maxSizeUpload": 50000000, "maxConcurrentUpload": 4,
          "maxSizeRequest": 10000000, "maxConcurrentRequests": 4, "maxCallsInRequest": 16,
          "maxObjectsInGet": 500, "maxObjectsInSet": 500,
          "collationAlgorithms": ["i;ascii-numeric"]},
        "urn:ietf:params:jmap:mail": {},
        "urn:ietf:params:jmap:submission": {}
      },
      "accounts": {"A1": {"name": "demo@example.com", "isPersonal": true, "isReadOnly": false,
        "accountCapabilities": {
          "urn:ietf:params:jmap:mail": {"emailQuerySortOptions": ["receivedAt"]},
          "urn:ietf:params:jmap:submission": {}}}},
      "primaryAccounts": {"urn:ietf:params:jmap:mail": "A1", "urn:ietf:params:jmap:submission": "A1"},
      "username": "demo@example.com",
      "apiUrl": "https://jmap.example.com/api/",
      "downloadUrl": "https://jmap.example.com/download/{accountId}/{blobId}/{name}?type={type}",
      "uploadUrl": "https://jmap.example.com/upload/{accountId}/",
      "eventSourceUrl": "https://jmap.example.com/eventsource/?types={types}&closeafter={closeafter}&ping={ping}",
      "state": "sess1"
    }"#;

    fn response(status: u16, body: &str) -> JmapHttpResponse {
        JmapHttpResponse {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    fn method_response(name: &str, args: &str) -> String {
        format!(r#"{{"methodResponses":[["{name}",{args},"c0"]],"sessionState":"sess1"}}"#)
    }

    /// Scripted transport: routes by URL + method name in the
    /// request body, records every request for pinning/auth
    /// assertions.
    struct Scripted {
        routes: Vec<(String, JmapHttpResponse)>,
        seen: RefCell<Vec<JmapHttpRequest>>,
    }
    impl Scripted {
        fn new(routes: Vec<(&str, JmapHttpResponse)>) -> Scripted {
            Scripted {
                routes: routes
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
                seen: RefCell::new(Vec::new()),
            }
        }
    }
    impl JmapTransport for Scripted {
        fn send(&self, request: &JmapHttpRequest) -> Result<JmapHttpResponse, String> {
            self.seen.borrow_mut().push(request.clone());
            let body = String::from_utf8_lossy(&request.body).into_owned();
            for (key, resp) in &self.routes {
                if request.url.contains(key) || body.contains(key) {
                    return Ok(resp.clone());
                }
            }
            Err(format!(
                "no scripted route for {} {}",
                request.method, request.url
            ))
        }
    }

    fn store_with_jmap() -> (MailStore, String) {
        let mut store = MailStore::new();
        let acc = store.add_account("Demo", "demo@example.com");
        store.accounts[0].jmap = Some(crate::JmapAccountConfig::new(
            "https://example.com/.well-known/jmap",
            "demo@example.com",
            JmapAuthMode::Bearer,
        ));
        (store, acc)
    }

    const MAILBOXES: &str = r#"{"accountId":"A1","state":"mb1","list":[
      {"id":"mb-inbox","name":"Inbox","parentId":null,"role":"inbox","sortOrder":1,"totalEmails":2,"unreadEmails":1,"isSubscribed":true},
      {"id":"mb-sent","name":"Sent","parentId":null,"role":"sent","sortOrder":2,"totalEmails":0,"unreadEmails":0,"isSubscribed":true},
      {"id":"mb-drafts","name":"Drafts","parentId":null,"role":"drafts","sortOrder":3,"totalEmails":0,"unreadEmails":0,"isSubscribed":true},
      {"id":"mb-proj","name":"Projects","parentId":null,"role":null,"sortOrder":9,"totalEmails":1,"unreadEmails":0,"isSubscribed":true}
    ],"notFound":[]}"#;

    const EMAIL_1: &str = r#"{"id":"e1","blobId":"b1","threadId":"t1",
      "mailboxIds":{"mb-inbox":true},"keywords":{"$seen":true,"custom-kw":true},
      "size":1234,"receivedAt":"2026-12-18T10:00:00Z",
      "messageId":["m1@example.com"],"inReplyTo":[],"references":[],
      "from":[{"name":"Alice","email":"alice@example.com"}],
      "to":[{"name":null,"email":"demo@example.com"}],"cc":[],"bcc":[],
      "subject":"Hello JMAP","preview":"hi there","hasAttachment":true,
      "attachments":[{"blobId":"att1","name":"spec.pdf","type":"application/pdf","size":42}],
      "textBody":[{"partId":"1","type":"text/plain"}],
      "htmlBody":[{"partId":"2","type":"text/html"}],
      "bodyValues":{"1":{"value":"hi there\nbody","isTruncated":false},
                    "2":{"value":"<p>hi there</p>","isTruncated":false}}}"#;

    #[test]
    fn discovery_redirects_https_only_and_pins_api() {
        let transport = Scripted::new(vec![
            (
                "example.com/.well-known/jmap",
                JmapHttpResponse {
                    status: 308,
                    headers: vec![("location".into(), "https://jmap.example.com/session".into())],
                    body: Vec::new(),
                },
            ),
            ("jmap.example.com/session", response(200, SESSION_JSON)),
            (
                "Mailbox/get",
                response(200, &method_response("Mailbox/get", MAILBOXES)),
            ),
            (
                "Email/query",
                response(
                    200,
                    &method_response(
                        "Email/query",
                        r#"{"accountId":"A1","queryState":"q1","ids":["e1"],"total":1}"#,
                    ),
                ),
            ),
            (
                "Email/get",
                response(
                    200,
                    &method_response(
                        "Email/get",
                        &format!(
                            r#"{{"accountId":"A1","state":"es1","list":[{EMAIL_1}],"notFound":[]}}"#
                        ),
                    ),
                ),
            ),
        ]);
        let (mut store, acc) = store_with_jmap();
        let report = sync_jmap_account(
            &mut store,
            &acc,
            &transport,
            JmapAuth::Bearer("tok-secret-123".into()),
            1_700_000_000,
        )
        .unwrap();
        assert_eq!(report.imported, 1);
        assert_eq!(report.folders_seen, 4);
        let msg = store
            .messages
            .iter()
            .find(|m| m.subject == "Hello JMAP")
            .expect("synced message");
        assert!(msg.flags.read);
        assert!(msg.labels.iter().any(|l| l == "jmap:e1"));
        assert!(msg.labels.iter().any(|l| l == "kw:custom-kw"));
        assert!(msg.labels.iter().any(|l| l == "jmap-blob:att1"));
        assert_eq!(msg.body_text, "hi there\nbody");
        assert_eq!(msg.attachments.len(), 1);
        assert!(!msg.attachments[0].has_data());
        // Custom mailbox became a local folder with remote id.
        assert!(store
            .folders
            .iter()
            .any(|f| f.name == "Projects" && f.remote_id.as_deref() == Some("mb-proj")));
        // State recorded for incremental rounds.
        let cfg = store.accounts[0].jmap.as_ref().unwrap();
        assert_eq!(cfg.email_state.as_deref(), Some("es1"));
        assert_eq!(cfg.remote_account_id.as_deref(), Some("A1"));
        // Every request carried the Bearer header and stayed
        // on https; method calls pinned to apiUrl.
        for req in transport.seen.borrow().iter() {
            assert!(req.url.starts_with("https://"), "{}", req.url);
            assert!(req
                .headers
                .iter()
                .any(|(k, v)| k == "Authorization" && v == "Bearer tok-secret-123"));
            if req.method == "POST" {
                assert_eq!(req.url, "https://jmap.example.com/api/");
            }
        }
    }

    #[test]
    fn incremental_changes_update_and_destroy() {
        let (mut store, acc) = store_with_jmap();
        store.accounts[0].jmap.as_mut().unwrap().remote_account_id = Some("A1".into());
        store.accounts[0].jmap.as_mut().unwrap().email_state = Some("es1".into());
        // Seed a local copy of e1 and a doomed e2.
        let inbox = store
            .system_folder(&acc, FolderKind::Inbox)
            .unwrap()
            .id
            .clone();
        for (id, subject) in [("e1", "old"), ("e2", "doomed")] {
            let mut msg =
                crate::parse_mime_message("From: a@example.com\r\nSubject: x\r\n\r\nbody\r\n")
                    .into_message(&acc, &inbox, 1_700_000_000);
            msg.subject = subject.into();
            msg.labels = vec![label_for_email(id)];
            store.add_message(msg);
        }
        let updated = EMAIL_1.replace("Hello JMAP", "Hello updated");
        let transport = Scripted::new(vec![
            ("example.com/.well-known/jmap", response(200, SESSION_JSON)),
            (
                "Mailbox/get",
                response(200, &method_response("Mailbox/get", MAILBOXES)),
            ),
            (
                "Email/changes",
                response(
                    200,
                    &method_response(
                        "Email/changes",
                        r#"{"accountId":"A1","oldState":"es1","newState":"es2","hasMoreChanges":false,"created":[],"updated":["e1"],"destroyed":["e2"]}"#,
                    ),
                ),
            ),
            (
                "Email/get",
                response(
                    200,
                    &method_response(
                        "Email/get",
                        &format!(
                            r#"{{"accountId":"A1","state":"es2","list":[{updated}],"notFound":[]}}"#
                        ),
                    ),
                ),
            ),
        ]);
        let report = sync_jmap_account(
            &mut store,
            &acc,
            &transport,
            JmapAuth::Bearer("tok".into()),
            1_700_000_100,
        )
        .unwrap();
        assert_eq!(report.removed, 1);
        assert!(store.messages.iter().all(|m| m.subject != "doomed"));
        assert!(store.messages.iter().any(|m| m.subject == "Hello updated"));
        assert_eq!(
            store.accounts[0]
                .jmap
                .as_ref()
                .unwrap()
                .email_state
                .as_deref(),
            Some("es2")
        );
    }

    #[test]
    fn auth_failure_and_downgrade_refused_without_leaking_secret() {
        // 401 with the secret echoed by a hostile server.
        let transport = Scripted::new(vec![(
            "example.com/.well-known/jmap",
            response(401, "bad token tok-secret-123"),
        )]);
        let (mut store, acc) = store_with_jmap();
        let err = sync_jmap_account(
            &mut store,
            &acc,
            &transport,
            JmapAuth::Bearer("tok-secret-123".into()),
            1_700_000_000,
        )
        .unwrap_err();
        assert!(err.contains("authentication failed"), "{err}");
        assert!(!err.contains("tok-secret-123"), "{err}");

        // Redirect downgrade to http is refused by name.
        let transport = Scripted::new(vec![(
            "example.com/.well-known/jmap",
            JmapHttpResponse {
                status: 302,
                headers: vec![("location".into(), "http://jmap.example.com/session".into())],
                body: Vec::new(),
            },
        )]);
        let err = sync_jmap_account(
            &mut store,
            &acc,
            &transport,
            JmapAuth::Bearer("tok-secret-123".into()),
            1_700_000_000,
        )
        .unwrap_err();
        assert!(err.contains("non-HTTPS"), "{err}");

        // Basic auth header shape + scrub of base64 form.
        let auth = JmapAuth::Basic {
            username: "demo@example.com".into(),
            password: "app-pw-456".into(),
        };
        let header = auth.authorization_header().unwrap();
        assert!(header.starts_with("Basic "));
        let scrubbed = auth.scrub(&format!("echo {header} app-pw-456"));
        assert!(!scrubbed.contains("app-pw-456"), "{scrubbed}");
        assert!(!format!("{auth:?}").contains("app-pw-456"));
    }

    #[test]
    fn submission_uploads_imports_and_submits() {
        let (mut store, acc) = store_with_jmap();
        store.outbox_queue.push(crate::QueuedMessage {
            id: "q1".into(),
            account_id: acc.clone(),
            draft_id: "d1".into(),
            envelope_from: "demo@example.com".into(),
            recipients: vec!["alice@example.com".into()],
            raw_message:
                "From: demo@example.com\r\nTo: alice@example.com\r\nSubject: Hi\r\n\r\nbody\r\n"
                    .into(),
            queued_unix: 1_700_000_000,
            attempts: 0,
            next_attempt_unix: 1_700_000_000,
            state: crate::QueueState::Queued,
            last_error: None,
        });
        let transport = Scripted::new(vec![
            ("example.com/.well-known/jmap", response(200, SESSION_JSON)),
            (
                "Identity/get",
                response(
                    200,
                    &method_response(
                        "Identity/get",
                        r#"{"accountId":"A1","state":"i1","list":[{"id":"id1","name":"Demo","email":"demo@example.com"}],"notFound":[]}"#,
                    ),
                ),
            ),
            (
                "Mailbox/get",
                response(200, &method_response("Mailbox/get", MAILBOXES)),
            ),
            (
                "/upload/",
                response(
                    201,
                    r#"{"accountId":"A1","blobId":"blob9","type":"message/rfc822","size":10}"#,
                ),
            ),
            (
                "Email/import",
                response(
                    200,
                    &method_response(
                        "Email/import",
                        r#"{"accountId":"A1","oldState":"es1","newState":"es2","created":{"imported":{"id":"e9","blobId":"blob9","threadId":"t9","size":10}},"notCreated":{}}"#,
                    ),
                ),
            ),
            (
                "EmailSubmission/set",
                response(
                    200,
                    &method_response(
                        "EmailSubmission/set",
                        r#"{"accountId":"A1","oldState":"ss1","newState":"ss2","created":{"submission":{"id":"sub1"}},"notCreated":{}}"#,
                    ),
                ),
            ),
        ]);
        let report = submit_jmap_queued(
            &mut store,
            &acc,
            &transport,
            JmapAuth::Bearer("tok".into()),
            1_700_000_100,
        )
        .unwrap();
        assert_eq!(report.sent_ids, vec!["q1".to_string()]);
        assert!(store.outbox_queue.is_empty());
        // Submission carried onSuccessUpdateEmail filing.
        let submission = transport
            .seen
            .borrow()
            .iter()
            .find(|r| String::from_utf8_lossy(&r.body).contains("EmailSubmission/set"))
            .expect("submission request")
            .clone();
        let body = String::from_utf8_lossy(&submission.body).into_owned();
        assert!(body.contains("onSuccessUpdateEmail"), "{body}");
        assert!(body.contains("mailboxIds/mb-sent"), "{body}");
        assert!(body.contains("alice@example.com"), "{body}");
    }

    #[test]
    fn submission_refuses_by_name_without_capability() {
        let no_submission = SESSION_JSON.replace(
            r#""urn:ietf:params:jmap:submission": {}"#,
            r#""urn:example:other": {}"#,
        );
        let (mut store, acc) = store_with_jmap();
        store.outbox_queue.push(crate::QueuedMessage {
            id: "q1".into(),
            account_id: acc.clone(),
            draft_id: "d1".into(),
            envelope_from: "demo@example.com".into(),
            recipients: vec!["alice@example.com".into()],
            raw_message: "From: demo@example.com\r\n\r\nbody\r\n".into(),
            queued_unix: 1_700_000_000,
            attempts: 0,
            next_attempt_unix: 1_700_000_000,
            state: crate::QueueState::Queued,
            last_error: None,
        });
        let transport = Scripted::new(vec![(
            "example.com/.well-known/jmap",
            response(200, &no_submission),
        )]);
        let err = submit_jmap_queued(
            &mut store,
            &acc,
            &transport,
            JmapAuth::Bearer("tok".into()),
            1_700_000_100,
        )
        .unwrap_err();
        assert!(err.contains("no EmailSubmission capability"), "{err}");
        assert_eq!(store.outbox_queue.len(), 1, "entry stays queued");
    }

    #[test]
    fn date_and_url_parsing() {
        assert_eq!(parse_jmap_date("2026-12-18T10:00:00Z"), Some(1_797_588_000));
        assert_eq!(
            parse_jmap_date("2026-12-18T12:00:00+02:00"),
            parse_jmap_date("2026-12-18T10:00:00Z")
        );
        assert_eq!(parse_jmap_date("not a date"), None);
        assert!(parse_https_url("http://example.com/").is_err());
        assert!(parse_https_url("https://user:pw@example.com/").is_err());
        assert_eq!(
            parse_https_url("https://jmap.example.com/api/")
                .unwrap()
                .origin(),
            "https://jmap.example.com"
        );
        assert_eq!(
            resolve_redirect("https://example.com/.well-known/jmap", "/session").unwrap(),
            "https://example.com/session"
        );
    }
}
