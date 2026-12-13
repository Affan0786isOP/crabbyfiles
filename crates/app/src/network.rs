//! Network locations: browse SMB / WebDAV / FTP / HTTP(S) servers in a
//! virtual listing, on top of the core clients (`crabby_core::net`,
//! `crabby_core::smb`). Std-only, no dependencies above the OS.
//!
//! Saved connections (name, protocol, URL, username) persist in
//! `network.toml` in the config dir. **Passwords are never written to
//! disk** — they live only in memory for the running session
//! (`NetworkState::session_passwords`), so reconnecting after a restart
//! asks for the password again.
//!
//! Honest limits: operations run synchronously on the UI thread (a slow
//! server will pause the window; core timeouts bound this), HTTP(S)
//! listings are read-only autoindex parsing, SMB has no signing/
//! encryption (core limit — servers requiring signing will reject us),
//! and uploads/downloads are whole-file in memory.

use crate::*;
use crabby_core::net::{percent_decode, percent_encode, DavClient, DavEntry, FtpClient, FtpEntry};
use crabby_core::smb::{self, CreateRequest, DirEntry as SmbDirEntry};
use crabby_core::{HttpClient, NtlmCredentials, SmbClient, Url};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Protocol {
    Smb,
    WebDav,
    Ftp,
    Http,
}

impl Protocol {
    pub(crate) const ALL: [Protocol; 4] = [
        Protocol::Smb,
        Protocol::WebDav,
        Protocol::Ftp,
        Protocol::Http,
    ];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Protocol::Smb => "SMB",
            Protocol::WebDav => "WebDAV",
            Protocol::Ftp => "FTP",
            Protocol::Http => "HTTP",
        }
    }
    pub(crate) fn id(self) -> &'static str {
        match self {
            Protocol::Smb => "smb",
            Protocol::WebDav => "webdav",
            Protocol::Ftp => "ftp",
            Protocol::Http => "http",
        }
    }
    pub(crate) fn from_id(id: &str) -> Option<Protocol> {
        Protocol::ALL.into_iter().find(|p| p.id() == id)
    }
    /// Example URL shown in the connect dialog.
    fn example(self) -> &'static str {
        match self {
            Protocol::Smb => "smb://server/share",
            Protocol::WebDav => "https://server.example/dav",
            Protocol::Ftp => "ftp://ftp.example/pub",
            Protocol::Http => "https://example.com/files/",
        }
    }
    fn writable(self) -> bool {
        self != Protocol::Http
    }
}

/// A saved connection. Deliberately has **no password field**.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SavedConnection {
    pub name: String,
    pub protocol: Protocol,
    /// URL with any password stripped from userinfo.
    pub url: String,
    pub username: String,
}

impl SavedConnection {
    fn key(&self) -> String {
        format!("{}|{}|{}", self.protocol.id(), self.url, self.username)
    }
}

/// One entry in a remote listing, protocol-neutral.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemoteEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Unix seconds; 0 when the protocol/server doesn't provide it.
    pub modified_unix: i64,
}

impl RemoteEntry {
    fn kind_label(&self) -> &'static str {
        if self.is_dir {
            "Folder"
        } else {
            let ext = self
                .name
                .rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .unwrap_or_default();
            crabby_core::Kind::from_extension(&ext).label()
        }
    }
}

// ---- pure mapping helpers (unit-tested) ----------------------------------

/// Join a remote directory path (`""` = root) with a child name.
pub(crate) fn join_remote(dir: &str, name: &str) -> String {
    let dir = dir.trim_matches('/');
    if dir.is_empty() {
        name.trim_matches('/').to_string()
    } else {
        format!("{dir}/{}", name.trim_matches('/'))
    }
}

/// Parent of a remote path; `None` at the root.
pub(crate) fn parent_remote(path: &str) -> Option<String> {
    let path = path.trim_matches('/');
    match path.rfind('/') {
        Some(i) => Some(path[..i].to_string()),
        None if path.is_empty() => None,
        None => Some(String::new()),
    }
}

/// Strip the password (and username) from a URL's userinfo for storage.
/// Returns (clean_url, username_from_url).
pub(crate) fn strip_url_credentials(raw: &str) -> (String, Option<String>) {
    let Some((scheme, rest)) = raw.split_once("://") else {
        return (raw.to_string(), None);
    };
    let (authority, tail) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    match authority.rsplit_once('@') {
        Some((userinfo, hostport)) => {
            let user = userinfo.split(':').next().unwrap_or("");
            (
                format!("{scheme}://{hostport}{tail}"),
                if user.is_empty() {
                    None
                } else {
                    Some(percent_decode(user))
                },
            )
        }
        None => (raw.to_string(), None),
    }
}

/// Infer the protocol from an explicit URL scheme. `http(s)` is
/// ambiguous (WebDAV vs plain HTTP listing) and returns `None` so the
/// dialog's selected protocol decides.
pub(crate) fn protocol_from_url(raw: &str) -> Option<Protocol> {
    let scheme = raw.split("://").next()?.to_ascii_lowercase();
    match scheme.as_str() {
        "smb" | "cifs" => Some(Protocol::Smb),
        "ftp" => Some(Protocol::Ftp),
        "dav" | "davs" | "webdav" | "webdavs" => Some(Protocol::WebDav),
        _ => None,
    }
}

/// Normalize a user-typed address into a full URL for `protocol`:
/// adds the scheme when missing and maps dav://→http:// etc.
pub(crate) fn normalize_url(protocol: Protocol, raw: &str) -> String {
    let raw = raw.trim();
    if let Some((scheme, rest)) = raw.split_once("://") {
        let scheme = match scheme.to_ascii_lowercase().as_str() {
            "dav" | "webdav" => "http".to_string(),
            "davs" | "webdavs" => "https".to_string(),
            "cifs" => "smb".to_string(),
            other => other.to_string(),
        };
        format!("{scheme}://{rest}")
    } else {
        let scheme = match protocol {
            Protocol::Smb => "smb",
            Protocol::Ftp => "ftp",
            Protocol::WebDav | Protocol::Http => "https",
        };
        format!("{scheme}://{raw}")
    }
}

pub(crate) fn dav_to_remote(entries: &[DavEntry], dir: &str) -> Vec<RemoteEntry> {
    // PROPFIND depth-1 includes the collection itself; drop the entry
    // whose name matches the directory's own last segment when it is
    // the first/self entry (href ends with the dir path).
    let dir_trim = dir.trim_matches('/');
    entries
        .iter()
        .enumerate()
        .filter(|(idx, e)| {
            let href = e.href.trim_matches('/');
            // Self entry: href path ends with the requested dir (or is
            // empty/root) and it is a collection.
            !(e.is_collection
                && (href.is_empty()
                    || (!dir_trim.is_empty() && href.ends_with(dir_trim))
                    || (dir_trim.is_empty()
                        && href.rsplit('/').count() <= 1
                        && entries.len() > 1
                        && *idx == 0)))
        })
        .filter(|(_, e)| !e.display_name.is_empty())
        .map(|(_, e)| RemoteEntry {
            name: e.display_name.clone(),
            is_dir: e.is_collection,
            size: e.content_length.unwrap_or(0),
            modified_unix: e.last_modified.as_deref().map(parse_http_date).unwrap_or(0),
        })
        .collect()
}

pub(crate) fn ftp_to_remote(entries: &[FtpEntry]) -> Vec<RemoteEntry> {
    entries
        .iter()
        .filter(|e| e.name != "." && e.name != "..")
        .map(|e| RemoteEntry {
            name: e.name.clone(),
            is_dir: e.is_dir,
            size: e.size,
            modified_unix: 0, // FTP LIST dates are locale-ish text; skip
        })
        .collect()
}

pub(crate) fn smb_to_remote(entries: &[SmbDirEntry]) -> Vec<RemoteEntry> {
    entries
        .iter()
        .filter(|e| e.name != "." && e.name != "..")
        .map(|e| RemoteEntry {
            name: e.name.clone(),
            is_dir: e.is_dir,
            size: e.size,
            modified_unix: e.modified_unix().max(0),
        })
        .collect()
}

/// Parse an HTTP autoindex page (Apache/nginx `autoindex` style):
/// collect `<a href="...">` links, skipping parent/sort/query links.
/// Trailing `/` marks a folder.
pub(crate) fn parse_http_listing(html: &str) -> Vec<RemoteEntry> {
    let mut out: Vec<RemoteEntry> = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut rest = lower.as_str();
    let mut orig_rest = html;
    while let Some(pos) = rest.find("href") {
        rest = &rest[pos + 4..];
        orig_rest = &orig_rest[pos + 4..];
        let trimmed = rest.trim_start();
        let skipped = rest.len() - trimmed.len();
        rest = trimmed;
        orig_rest = &orig_rest[skipped..];
        if !rest.starts_with('=') {
            continue;
        }
        rest = rest[1..].trim_start();
        orig_rest = orig_rest[1..].trim_start();
        let (href, consumed) =
            if let Some(q) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
                match rest[1..].find(q) {
                    Some(end) => (&orig_rest[1..1 + end], end + 2),
                    None => break,
                }
            } else {
                let end = rest
                    .find(|c: char| c.is_whitespace() || c == '>')
                    .unwrap_or(rest.len());
                (&orig_rest[..end], end)
            };
        rest = &rest[consumed.min(rest.len())..];
        orig_rest = &orig_rest[consumed.min(orig_rest.len())..];
        let href = href.trim();
        if href.is_empty()
            || href.starts_with('?')
            || href.starts_with('#')
            || href == "../"
            || href == ".."
            || href.contains("://")
            || href.starts_with("mailto:")
        {
            continue;
        }
        let is_dir = href.ends_with('/');
        let name = percent_decode(href.trim_matches('/'));
        // Only direct children (no nested paths), no dot-segments.
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            continue;
        }
        if out.iter().any(|e: &RemoteEntry| e.name == name) {
            continue;
        }
        out.push(RemoteEntry {
            name,
            is_dir,
            size: 0,
            modified_unix: 0,
        });
    }
    out
}

/// Best-effort RFC 1123 date → unix seconds (WebDAV getlastmodified).
pub(crate) fn parse_http_date(s: &str) -> i64 {
    // "Wed, 21 Oct 2015 07:28:00 GMT"
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() < 5 {
        return 0;
    }
    let day: i64 = parts[1].parse().unwrap_or(0);
    let month: i64 = match parts[2] {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return 0,
    };
    let year: i64 = parts[3].parse().unwrap_or(0);
    let mut hms = parts[4].split(':');
    let (h, m, sec): (i64, i64, i64) = (
        hms.next().and_then(|v| v.parse().ok()).unwrap_or(0),
        hms.next().and_then(|v| v.parse().ok()).unwrap_or(0),
        hms.next().and_then(|v| v.parse().ok()).unwrap_or(0),
    );
    if day == 0 || year < 1970 {
        return 0;
    }
    // Days from civil (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (month + 9).rem_euclid(12);
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    days * 86400 + h * 3600 + m * 60 + sec
}

pub(crate) fn sort_remote(entries: &mut [RemoteEntry]) {
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| crabby_core::entry::natural_cmp(&a.name, &b.name))
    });
}

// ---- saved connections persistence (no passwords, ever) ------------------

fn network_path() -> PathBuf {
    if let Some(p) = std::env::var_os("CRABBY_NETWORK_FILE") {
        return PathBuf::from(p);
    }
    settings::config_dir().join("network.toml")
}

pub(crate) fn serialize_saved(saved: &[SavedConnection]) -> String {
    let mut cfg = foundation::Config::new();
    for (i, c) in saved.iter().enumerate() {
        cfg.set(
            &format!("connection.{i}.name"),
            foundation::ConfigValue::String(c.name.clone()),
        );
        cfg.set(
            &format!("connection.{i}.protocol"),
            foundation::ConfigValue::String(c.protocol.id().to_string()),
        );
        cfg.set(
            &format!("connection.{i}.url"),
            foundation::ConfigValue::String(c.url.clone()),
        );
        cfg.set(
            &format!("connection.{i}.username"),
            foundation::ConfigValue::String(c.username.clone()),
        );
    }
    cfg.serialize()
}

pub(crate) fn parse_saved(text: &str) -> Vec<SavedConnection> {
    let Ok(cfg) = foundation::Config::parse(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for i in 0..256 {
        let Some(url) = cfg.get_string(&format!("connection.{i}.url")) else {
            break;
        };
        let protocol = cfg
            .get_string(&format!("connection.{i}.protocol"))
            .and_then(Protocol::from_id)
            .unwrap_or(Protocol::WebDav);
        // Defence in depth: strip credentials even if a hand-edited
        // file contains them; never resurrect a stored password.
        let (url, _) = strip_url_credentials(url);
        out.push(SavedConnection {
            name: cfg
                .get_string(&format!("connection.{i}.name"))
                .unwrap_or("Connection")
                .to_string(),
            protocol,
            url,
            username: cfg
                .get_string(&format!("connection.{i}.username"))
                .unwrap_or("")
                .to_string(),
        });
    }
    out
}

fn load_saved() -> Vec<SavedConnection> {
    std::fs::read_to_string(network_path())
        .map(|t| parse_saved(&t))
        .unwrap_or_default()
}

fn store_saved(saved: &[SavedConnection]) {
    let path = network_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&path, serialize_saved(saved));
}

// ---- live session ----------------------------------------------------------

enum Client {
    Dav(DavClient),
    Ftp(FtpClient),
    Smb(Box<SmbClient>),
    Http { client: HttpClient, base: Url },
}

pub(crate) struct RemoteSession {
    pub name: String,
    pub protocol: Protocol,
    /// Display URL (no password).
    pub url: String,
    /// Current directory relative to the connection root ("" = root).
    pub dir: String,
    pub entries: Vec<RemoteEntry>,
    pub selected: Option<usize>,
    pub scroll: f32,
    pub status: String,
    client: Client,
    /// Path prefix inside the share/server root (SMB share subpath,
    /// FTP initial dir, DAV/HTTP base path is in the client).
    root_prefix: String,
}

impl RemoteSession {
    fn full(&self, rel: &str) -> String {
        join_remote(&self.root_prefix, rel)
    }

    fn list(&mut self, dir: &str) -> Result<Vec<RemoteEntry>, String> {
        let full_dir = self.full(dir);
        let mut entries = match &mut self.client {
            Client::Dav(dav) => {
                let raw = dav
                    .propfind(dir, 1)
                    .map_err(|e| format!("WebDAV list failed: {e}"))?;
                dav_to_remote(&raw, dir)
            }
            Client::Ftp(ftp) => {
                let path = full_dir.clone();
                let raw = ftp
                    .list(Some(&format!("/{path}")))
                    .map_err(|e| format!("FTP list failed: {e}"))?;
                ftp_to_remote(&raw)
            }
            Client::Smb(smb) => {
                let path = full_dir.replace('/', "\\");
                let raw = smb
                    .list(&path)
                    .map_err(|e| format!("SMB list failed: {e}"))?;
                smb_to_remote(&raw)
            }
            Client::Http { client, base } => {
                let mut url = base.clone();
                let base_path = base.path.trim_end_matches('/');
                url.path = if dir.is_empty() {
                    format!("{base_path}/")
                } else {
                    format!("{base_path}/{}/", percent_encode(dir))
                };
                let url_string = format!("{}://{}{}", url.scheme, url.host_header(), url.path);
                let resp = client
                    .get(&url_string)
                    .map_err(|e| format!("HTTP list failed: {e}"))?;
                if !resp.is_success() {
                    return Err(format!("HTTP {} {}", resp.status, resp.reason));
                }
                parse_http_listing(&resp.text())
            }
        };
        sort_remote(&mut entries);
        Ok(entries)
    }

    fn refresh(&mut self) {
        match self.list(&self.dir.clone()) {
            Ok(entries) => {
                self.status = format!("{} items", entries.len());
                self.entries = entries;
                self.selected = None;
                self.scroll = 0.0;
            }
            Err(e) => self.status = e,
        }
    }

    fn download(&mut self, rel: &str) -> Result<Vec<u8>, String> {
        let full = self.full(rel);
        match &mut self.client {
            Client::Dav(dav) => dav.get(rel).map_err(|e| format!("Download failed: {e}")),
            Client::Ftp(ftp) => ftp
                .retr(&format!("/{}", full))
                .map_err(|e| format!("Download failed: {e}")),
            Client::Smb(smb) => smb
                .read_file(&full.replace('/', "\\"))
                .map_err(|e| format!("Download failed: {e}")),
            Client::Http { client, base } => {
                let url = format!(
                    "{}://{}{}/{}",
                    base.scheme,
                    base.host_header(),
                    base.path.trim_end_matches('/'),
                    percent_encode(rel)
                );
                let resp = client
                    .get(&url)
                    .map_err(|e| format!("Download failed: {e}"))?;
                if resp.is_success() {
                    Ok(resp.body)
                } else {
                    Err(format!("HTTP {} {}", resp.status, resp.reason))
                }
            }
        }
    }

    fn upload(&mut self, rel: &str, data: &[u8]) -> Result<(), String> {
        let full = self.full(rel);
        match &mut self.client {
            Client::Dav(dav) => dav
                .put(rel, data)
                .map_err(|e| format!("Upload failed: {e}")),
            Client::Ftp(ftp) => ftp
                .stor(&format!("/{}", full), data)
                .map_err(|e| format!("Upload failed: {e}")),
            Client::Smb(smb) => smb
                .write_file(&full.replace('/', "\\"), data)
                .map_err(|e| format!("Upload failed: {e}")),
            Client::Http { .. } => Err("HTTP locations are read-only".into()),
        }
    }

    fn delete(&mut self, rel: &str, is_dir: bool) -> Result<(), String> {
        let full = self.full(rel);
        match &mut self.client {
            Client::Dav(dav) => dav.delete(rel).map_err(|e| format!("Delete failed: {e}")),
            Client::Ftp(ftp) => {
                if is_dir {
                    return Err("FTP folder delete (RMD) not supported by core client".into());
                }
                ftp.delete(&format!("/{}", full))
                    .map_err(|e| format!("Delete failed: {e}"))
            }
            Client::Smb(smb) => {
                let req = CreateRequest {
                    desired_access: smb::access::DELETE | smb::access::SYNCHRONIZE,
                    file_attributes: 0,
                    share_access: 0x7,
                    create_disposition: smb::disposition::OPEN,
                    create_options: smb::create_options::DELETE_ON_CLOSE
                        | if is_dir {
                            smb::create_options::DIRECTORY_FILE
                        } else {
                            smb::create_options::NON_DIRECTORY_FILE
                        },
                    name: full.replace('/', "\\"),
                };
                let created = smb
                    .create(&req)
                    .map_err(|e| format!("Delete failed: {e}"))?;
                smb.close(&created.file_id)
                    .map_err(|e| format!("Delete failed: {e}"))
            }
            Client::Http { .. } => Err("HTTP locations are read-only".into()),
        }
    }

    fn mkdir(&mut self, rel: &str) -> Result<(), String> {
        let full = self.full(rel);
        match &mut self.client {
            Client::Dav(dav) => dav
                .mkcol(rel)
                .map_err(|e| format!("New folder failed: {e}")),
            Client::Ftp(ftp) => ftp
                .mkdir(&format!("/{}", full))
                .map_err(|e| format!("New folder failed: {e}")),
            Client::Smb(smb) => {
                let req = CreateRequest {
                    desired_access: smb::access::FILE_READ_ATTRIBUTES | smb::access::SYNCHRONIZE,
                    file_attributes: smb::file_attributes::DIRECTORY,
                    share_access: 0x7,
                    create_disposition: smb::disposition::CREATE,
                    create_options: smb::create_options::DIRECTORY_FILE,
                    name: full.replace('/', "\\"),
                };
                let created = smb
                    .create(&req)
                    .map_err(|e| format!("New folder failed: {e}"))?;
                smb.close(&created.file_id)
                    .map_err(|e| format!("New folder failed: {e}"))
            }
            Client::Http { .. } => Err("HTTP locations are read-only".into()),
        }
    }
}

/// Connect (blocking) and list the root. `password` is used in memory
/// only and never persisted.
fn connect(conn: &SavedConnection, password: &str) -> Result<RemoteSession, String> {
    let url = normalize_url(conn.protocol, &conn.url);
    let parsed = Url::parse(&url).map_err(|e| format!("Bad URL: {e}"))?;
    let username = if conn.username.is_empty() {
        parsed.username.clone().unwrap_or_default()
    } else {
        conn.username.clone()
    };
    let (client, root_prefix) = match conn.protocol {
        Protocol::WebDav => {
            // Embed credentials in the base URL for Basic auth; the
            // DavClient is in-memory only.
            let mut base = url.clone();
            if !username.is_empty() {
                let (clean, _) = strip_url_credentials(&url);
                if let Some((scheme, rest)) = clean.split_once("://") {
                    base = format!(
                        "{scheme}://{}:{}@{rest}",
                        percent_encode(&username),
                        percent_encode(password)
                    );
                }
            }
            let dav = DavClient::new(&base).map_err(|e| format!("Bad WebDAV URL: {e}"))?;
            (Client::Dav(dav), String::new())
        }
        Protocol::Http => {
            let mut base = parsed.clone();
            if !username.is_empty() {
                base.username = Some(username.clone());
                base.password = Some(password.to_string());
            }
            (
                Client::Http {
                    client: HttpClient::default(),
                    base,
                },
                String::new(),
            )
        }
        Protocol::Ftp => {
            let mut ftp = FtpClient::connect(&parsed.host, parsed.port)
                .map_err(|e| format!("FTP connect failed: {e}"))?;
            let user = if username.is_empty() {
                "anonymous".to_string()
            } else {
                username.clone()
            };
            let pass = if password.is_empty() && username.is_empty() {
                "anonymous@crabbyfiles"
            } else {
                password
            };
            ftp.login(&user, pass)
                .map_err(|e| format!("FTP login failed: {e}"))?;
            (Client::Ftp(ftp), parsed.path.trim_matches('/').to_string())
        }
        Protocol::Smb => {
            // smb://host/share[/sub/path]
            let mut segments = parsed.path.trim_matches('/').splitn(2, '/');
            let share = segments.next().unwrap_or("");
            if share.is_empty() {
                return Err("SMB URL needs a share: smb://server/share".into());
            }
            let sub = segments.next().unwrap_or("").to_string();
            let port = if url.contains(&format!(":{}", parsed.port)) && parsed.port != 80 {
                parsed.port
            } else {
                445
            };
            let mut smb = SmbClient::connect(&parsed.host, port)
                .map_err(|e| format!("SMB connect failed: {e}"))?;
            smb.negotiate()
                .map_err(|e| format!("SMB negotiate failed: {e}"))?;
            let (domain, user) = match username.split_once('\\') {
                Some((d, u)) => (d.to_string(), u.to_string()),
                None => (String::new(), username.clone()),
            };
            smb.session_setup(&NtlmCredentials {
                user,
                domain,
                password: password.to_string(),
                workstation: "CRABBY".to_string(),
            })
            .map_err(|e| format!("SMB login failed: {e}"))?;
            smb.tree_connect(&format!("\\\\{}\\{}", parsed.host, share))
                .map_err(|e| format!("SMB share connect failed: {e}"))?;
            (Client::Smb(Box::new(smb)), sub)
        }
    };
    let (display_url, _) = strip_url_credentials(&url);
    let mut session = RemoteSession {
        name: conn.name.clone(),
        protocol: conn.protocol,
        url: display_url,
        dir: String::new(),
        entries: Vec::new(),
        selected: None,
        scroll: 0.0,
        status: String::new(),
        client,
        root_prefix,
    };
    let entries = session.list("")?;
    session.status = format!("{} items", entries.len());
    session.entries = entries;
    Ok(session)
}

// ---- app state + dialog ----------------------------------------------------

pub(crate) struct ConnectDlg {
    pub protocol: Protocol,
    pub url: TextField,
    pub username: TextField,
    pub password: TextField,
    /// 0 = url, 1 = username, 2 = password
    pub focus: usize,
    pub save: bool,
    pub error: String,
}

pub(crate) struct NetworkState {
    pub saved: Vec<SavedConnection>,
    /// Passwords remembered for this run only — never persisted.
    pub session_passwords: HashMap<String, String>,
    pub session: Option<RemoteSession>,
    pub dialog: Option<ConnectDlg>,
}

impl NetworkState {
    pub(crate) fn load() -> Self {
        NetworkState {
            saved: load_saved(),
            session_passwords: HashMap::new(),
            session: None,
            dialog: None,
        }
    }
}

impl App {
    pub(crate) fn open_network_dialog(&mut self, preset: Option<&SavedConnection>) {
        let (protocol, url, username) = match preset {
            Some(c) => (c.protocol, c.url.clone(), c.username.clone()),
            None => (
                Protocol::WebDav,
                std::env::var("CRABBY_NETWORK_URL").unwrap_or_default(),
                String::new(),
            ),
        };
        let mut url_field = TextField::new(ui::WidgetId(40), "Server address");
        url_field.set_text(url);
        let mut user_field = TextField::new(ui::WidgetId(41), "Username (optional)");
        user_field.set_text(username);
        self.network.dialog = Some(ConnectDlg {
            protocol,
            url: url_field,
            username: user_field,
            password: TextField::new(ui::WidgetId(42), "Password (session only)"),
            focus: if preset.is_some() { 2 } else { 0 },
            save: true,
            error: String::new(),
        });
        self.focus = Focus::None;
    }

    fn network_connect_from_dialog(&mut self) {
        let Some(dlg) = &self.network.dialog else {
            return;
        };
        let raw_url = dlg.url.text().trim().to_string();
        if raw_url.is_empty() {
            if let Some(d) = &mut self.network.dialog {
                d.error = "Enter a server address".into();
            }
            return;
        }
        let protocol = protocol_from_url(&raw_url).unwrap_or(dlg.protocol);
        let (clean_url, url_user) = strip_url_credentials(&normalize_url(protocol, &raw_url));
        let username = {
            let typed = dlg.username.text().trim().to_string();
            if typed.is_empty() {
                url_user.unwrap_or_default()
            } else {
                typed
            }
        };
        let password = dlg.password.text().to_string();
        let save = dlg.save;
        let host = Url::parse(&clean_url)
            .map(|u| u.host)
            .unwrap_or_else(|_| clean_url.clone());
        let conn = SavedConnection {
            name: format!("{} ({})", host, protocol.label()),
            protocol,
            url: clean_url,
            username,
        };
        match connect(&conn, &password) {
            Ok(session) => {
                self.network.session_passwords.insert(conn.key(), password);
                if save && !self.network.saved.iter().any(|c| c.key() == conn.key()) {
                    self.network.saved.push(conn);
                    store_saved(&self.network.saved);
                }
                self.tab().status = format!("Connected to {}", session.url);
                self.archive.session = None;
                self.network.session = Some(session);
                self.network.dialog = None;
                self.dual = false;
            }
            Err(e) => {
                if let Some(d) = &mut self.network.dialog {
                    d.error = e;
                }
            }
        }
    }

    /// Clicking a saved connection: reconnect directly if we still hold
    /// its password for this session, else open the dialog for it.
    pub(crate) fn network_open_saved(&mut self, idx: usize) {
        let Some(conn) = self.network.saved.get(idx).cloned() else {
            return;
        };
        if let Some(password) = self.network.session_passwords.get(&conn.key()).cloned() {
            match connect(&conn, &password) {
                Ok(session) => {
                    self.tab().status = format!("Connected to {}", session.url);
                    self.archive.session = None;
                    self.network.session = Some(session);
                    self.dual = false;
                    return;
                }
                Err(e) => self.tab().status = e,
            }
        }
        self.open_network_dialog(Some(&conn));
    }

    /// Debug hook (CRABBY_NETWORK_CONNECT): connect with no credentials,
    /// protocol from CRABBY_NETWORK_PROTOCOL or the URL scheme.
    pub(crate) fn network_connect_url(&mut self, raw: &str) {
        let protocol = std::env::var("CRABBY_NETWORK_PROTOCOL")
            .ok()
            .and_then(|v| Protocol::from_id(&v.to_ascii_lowercase()))
            .or_else(|| protocol_from_url(raw))
            .unwrap_or(Protocol::Http);
        let (url, user) = strip_url_credentials(&normalize_url(protocol, raw));
        let conn = SavedConnection {
            name: format!(
                "{} ({})",
                Url::parse(&url).map(|u| u.host).unwrap_or_default(),
                protocol.label()
            ),
            protocol,
            url,
            username: user.unwrap_or_default(),
        };
        match connect(&conn, "") {
            Ok(session) => {
                self.tab().status = format!("Connected to {}", session.url);
                self.archive.session = None;
                self.network.session = Some(session);
            }
            Err(e) => self.tab().status = e,
        }
    }

    pub(crate) fn network_disconnect(&mut self) {
        if let Some(s) = self.network.session.take() {
            self.tab().status = format!("Disconnected from {}", s.url);
        }
    }

    fn network_open_entry(&mut self, idx: usize) {
        let Some(session) = &mut self.network.session else {
            return;
        };
        let Some(entry) = session.entries.get(idx).cloned() else {
            return;
        };
        if entry.is_dir {
            let dir = join_remote(&session.dir, &entry.name);
            match session.list(&dir) {
                Ok(entries) => {
                    session.dir = dir;
                    session.status = format!("{} items", entries.len());
                    session.entries = entries;
                    session.selected = None;
                    session.scroll = 0.0;
                }
                Err(e) => session.status = e,
            }
        } else {
            // Download to a temp file and open it with the OS handler.
            let rel = join_remote(&session.dir, &entry.name);
            match session.download(&rel) {
                Ok(bytes) => {
                    let dir = std::env::temp_dir().join("crabbyfiles-network");
                    let _ = std::fs::create_dir_all(&dir);
                    let path = dir.join(&entry.name);
                    match std::fs::write(&path, &bytes) {
                        Ok(()) => {
                            session.status = format!(
                                "Downloaded {} ({}), opening…",
                                entry.name,
                                format_size(bytes.len() as u64)
                            );
                            let _ = platform::shell::open_path(&path);
                        }
                        Err(e) => session.status = format!("Save failed: {e}"),
                    }
                }
                Err(e) => session.status = e,
            }
        }
    }

    fn network_up(&mut self) {
        if let Some(session) = &mut self.network.session {
            if let Some(parent) = parent_remote(&session.dir.clone()) {
                match session.list(&parent) {
                    Ok(entries) => {
                        session.dir = parent;
                        session.status = format!("{} items", entries.len());
                        session.entries = entries;
                        session.selected = None;
                        session.scroll = 0.0;
                    }
                    Err(e) => session.status = e,
                }
            }
        }
    }

    fn network_delete_selected(&mut self) {
        if let Some(session) = &mut self.network.session {
            if !session.protocol.writable() {
                session.status = "HTTP locations are read-only".into();
                return;
            }
            if let Some(entry) = session
                .selected
                .and_then(|i| session.entries.get(i).cloned())
            {
                let rel = join_remote(&session.dir, &entry.name);
                match session.delete(&rel, entry.is_dir) {
                    Ok(()) => {
                        session.refresh();
                        session.status = format!("Deleted {}", entry.name);
                    }
                    Err(e) => session.status = e,
                }
            }
        }
    }

    fn network_new_folder(&mut self) {
        if let Some(session) = &mut self.network.session {
            if !session.protocol.writable() {
                session.status = "HTTP locations are read-only".into();
                return;
            }
            let mut name = "New Folder".to_string();
            let mut n = 2;
            while session.entries.iter().any(|e| e.name == name) {
                name = format!("New Folder ({n})");
                n += 1;
            }
            let rel = join_remote(&session.dir, &name);
            match session.mkdir(&rel) {
                Ok(()) => {
                    session.refresh();
                    session.status = format!("Created {name}");
                }
                Err(e) => session.status = e,
            }
        }
    }

    /// Paste local files into the remote folder (upload). Returns true
    /// when a network session consumed the paste.
    pub(crate) fn network_paste(&mut self, text: &str) -> bool {
        if self.network.session.is_none() {
            return false;
        }
        let lines: Vec<&str> = if let Some(rest) = text.strip_prefix(CLIP_MARKER) {
            rest.lines().skip(1).collect()
        } else {
            text.lines().collect()
        };
        let session = self.network.session.as_mut().unwrap();
        if !session.protocol.writable() {
            session.status = "HTTP locations are read-only".into();
            return true;
        }
        let mut done = 0usize;
        let mut errors = Vec::new();
        for line in lines {
            let line = line.trim().trim_start_matches("file://");
            if line.is_empty() {
                continue;
            }
            let src = PathBuf::from(line);
            let Some(name) = src.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            if src.is_dir() {
                errors.push(format!("{name}: folder upload not supported yet"));
                continue;
            }
            match std::fs::read(&src) {
                Ok(bytes) => {
                    let rel = join_remote(&session.dir, &name);
                    match session.upload(&rel, &bytes) {
                        Ok(()) => done += 1,
                        Err(e) => errors.push(e),
                    }
                }
                Err(e) => errors.push(format!("{name}: {e}")),
            }
        }
        session.refresh();
        session.status = if errors.is_empty() {
            format!("Uploaded {done} item(s)")
        } else {
            format!("Uploaded {done}, errors: {}", errors.join("; "))
        };
        true
    }

    // ---- input -------------------------------------------------------------
    /// Some(quit) if the connect dialog or remote listing consumed it.
    pub(crate) fn network_key(&mut self, key: Key, mods: Modifiers) -> Option<bool> {
        if self.network.dialog.is_some() {
            match key {
                Key::Escape => self.network.dialog = None,
                Key::Tab => {
                    if let Some(d) = &mut self.network.dialog {
                        d.focus = (d.focus + if mods.shift { 2 } else { 1 }) % 3;
                    }
                }
                Key::Enter => self.network_connect_from_dialog(),
                _ => {
                    if let Some(d) = &mut self.network.dialog {
                        let field = match d.focus {
                            0 => &mut d.url,
                            1 => &mut d.username,
                            _ => &mut d.password,
                        };
                        Self::edit_field_key(field, key, mods);
                    }
                }
            }
            return Some(false);
        }
        if self.network.session.is_some() && self.focus == Focus::None {
            match key {
                Key::Up | Key::Down => {
                    if let Some(s) = &mut self.network.session {
                        if !s.entries.is_empty() {
                            let cur = s.selected.unwrap_or(0) as isize;
                            let next = if key == Key::Down { cur + 1 } else { cur - 1 };
                            s.selected = Some(next.clamp(0, s.entries.len() as isize - 1) as usize);
                        }
                    }
                    return Some(false);
                }
                Key::Enter => {
                    if let Some(idx) = self.network.session.as_ref().and_then(|s| s.selected) {
                        self.network_open_entry(idx);
                    }
                    return Some(false);
                }
                Key::Backspace => {
                    self.network_up();
                    return Some(false);
                }
                Key::Delete => {
                    self.network_delete_selected();
                    return Some(false);
                }
                Key::F(5) => {
                    if let Some(s) = &mut self.network.session {
                        s.refresh();
                    }
                    return Some(false);
                }
                Key::Escape => {
                    self.network_disconnect();
                    return Some(false);
                }
                Key::Char('n' | 'N') if mods.primary() && mods.shift => {
                    self.network_new_folder();
                    return Some(false);
                }
                _ => {}
            }
        }
        None
    }

    pub(crate) fn network_text(&mut self, s: &str) -> bool {
        if let Some(d) = &mut self.network.dialog {
            match d.focus {
                0 => d.url.insert(s),
                1 => d.username.insert(s),
                _ => d.password.insert(s),
            }
            return true;
        }
        false
    }

    // ---- layout --------------------------------------------------------------
    fn connect_rect(w: f32, h: f32) -> Rect {
        let bw = 520.0f32.min(w - 48.0).max(320.0);
        let bh = 456.0f32.min(h - 48.0).max(360.0);
        Rect::new((w - bw) / 2.0, (h - bh) / 2.0, bw, bh)
    }
    fn chip_rect(r: Rect, i: usize) -> Rect {
        let cw = (r.width() - 48.0 - 24.0) / 4.0;
        Rect::new(
            r.left() + 24.0 + i as f32 * (cw + 8.0),
            r.top() + 84.0,
            cw,
            36.0,
        )
    }
    fn dlg_field_rect(r: Rect, i: usize) -> Rect {
        Rect::new(
            r.left() + 24.0,
            r.top() + 152.0 + i as f32 * 64.0,
            r.width() - 48.0,
            36.0,
        )
    }
    fn save_rect(r: Rect) -> Rect {
        Rect::new(r.left() + 24.0, r.top() + 340.0, 320.0, 28.0)
    }
    fn connect_btn_rect(r: Rect) -> Rect {
        Rect::new(r.right() - 24.0 - 140.0, r.bottom() - 60.0, 140.0, 36.0)
    }
    fn cancel_btn_rect(r: Rect) -> Rect {
        // Right-aligned pair with Connect (8px gap), WinUI style.
        Rect::new(r.right() - 24.0 - 258.0, r.bottom() - 60.0, 110.0, 36.0)
    }

    /// Sidebar NETWORK rows: (rect, saved-index or None for Connect…).
    pub(crate) fn network_sidebar_rows(&self, h: f32) -> (f32, Vec<(Rect, Option<usize>)>) {
        // Below the PINNED section when favorites exist (zero-height
        // otherwise, so the layout is unchanged without favorites).
        let header_y = self.pinned_sidebar_bottom(h) + 14.0;
        let card_y = h - STATUS_H - self.terminal.height() - 104.0;
        let mut rows = Vec::new();
        let mut y = header_y + 18.0;
        // Connect… first, then saved connections that fit above the card.
        rows.push((
            Rect::new(self.sidebar_x() + 10.0, y, SIDEBAR_W - 20.0, 36.0),
            None,
        ));
        y += 42.0;
        for i in 0..self.network.saved.len() {
            if y + 36.0 > card_y - 8.0 {
                break;
            }
            rows.push((
                Rect::new(self.sidebar_x() + 10.0, y, SIDEBAR_W - 20.0, 36.0),
                Some(i),
            ));
            y += 42.0;
        }
        (header_y, rows)
    }

    pub(crate) fn network_sidebar_click(&mut self, x: f32, y: f32, h: f32) -> bool {
        let (_, rows) = self.network_sidebar_rows(h);
        for (r, idx) in rows {
            if r.contains(Point::new(x, y)) {
                match idx {
                    None => self.open_network_dialog(None),
                    Some(i) => self.network_open_saved(i),
                }
                return true;
            }
        }
        false
    }

    pub(crate) fn network_click(&mut self, x: f32, y: f32, w: f32, h: f32) -> bool {
        if self.network.dialog.is_some() {
            let r = Self::connect_rect(w, h);
            let pt = Point::new(x, y);
            if Self::connect_btn_rect(r).contains(pt) {
                self.network_connect_from_dialog();
            } else if Self::cancel_btn_rect(r).contains(pt) || !r.contains(pt) {
                self.network.dialog = None;
            } else if Self::save_rect(r).contains(pt) {
                if let Some(d) = &mut self.network.dialog {
                    d.save = !d.save;
                }
            } else {
                for (i, proto) in Protocol::ALL.iter().enumerate() {
                    if Self::chip_rect(r, i).contains(pt) {
                        if let Some(d) = &mut self.network.dialog {
                            d.protocol = *proto;
                        }
                        return true;
                    }
                }
                for i in 0..3 {
                    if Self::dlg_field_rect(r, i).contains(pt) {
                        if let Some(d) = &mut self.network.dialog {
                            d.focus = i;
                        }
                        break;
                    }
                }
            }
            return true;
        }
        // Remote listing rows.
        if self.network.session.is_some()
            && x >= self.content_left(w)
            && x < self.content_right(w)
            && y >= content_top()
        {
            // Disconnect button (header right) handled in header zone;
            // here: row select / double-click open.
            let row_h = self.row_h();
            let top = content_top();
            let scroll = self
                .network
                .session
                .as_ref()
                .map(|s| s.scroll)
                .unwrap_or(0.0);
            let idx = ((y - top + scroll) / row_h).floor();
            if idx >= 0.0 {
                let idx = idx as usize;
                let entry = self
                    .network
                    .session
                    .as_ref()
                    .and_then(|s| s.entries.get(idx).cloned());
                if let Some(entry) = entry {
                    if let Some(s) = &mut self.network.session {
                        s.selected = Some(idx);
                    }
                    let key = PathBuf::from(format!(
                        "net://{}/{}",
                        self.network
                            .session
                            .as_ref()
                            .map(|s| s.dir.clone())
                            .unwrap_or_default(),
                        entry.name
                    ));
                    let now = Instant::now();
                    let double = matches!(&self.last_click, Some((p, t)) if *p == key && now.duration_since(*t) < Duration::from_millis(450));
                    self.last_click = Some((key, now));
                    if double || self.settings.single_click {
                        self.network_open_entry(idx);
                    }
                    return true;
                }
            }
            return true;
        }
        false
    }

    pub(crate) fn network_wheel(&mut self, delta_y: f32) -> bool {
        let row_h = self.row_h();
        if let Some(s) = &mut self.network.session {
            let max = (s.entries.len() as f32 * row_h).max(0.0);
            s.scroll = (s.scroll + delta_y * 3.0).clamp(0.0, max);
            return true;
        }
        false
    }

    // ---- drawing -------------------------------------------------------------
    pub(crate) fn draw_network_sidebar(&self, p: &mut Painter, text: &TextRenderer, h: f32) {
        let t = &self.theme;
        let (header_y, rows) = self.network_sidebar_rows(h);
        let header = i18n::t("sidebar.network");
        text.draw(
            p.framebuffer(),
            &header,
            sidebar_text_x(text, &header, 11.0, self.win_w, 18.0),
            header_y + 12.0,
            11.0,
            t.text_muted,
        );
        for (r, idx) in rows {
            let (label, active) = match idx {
                None => (i18n::t("sidebar.connect"), false),
                Some(i) => {
                    let c = &self.network.saved[i];
                    let active = self
                        .network
                        .session
                        .as_ref()
                        .map(|s| s.url == c.url && s.protocol == c.protocol)
                        .unwrap_or(false);
                    (c.name.clone(), active)
                }
            };
            if active || r.contains(self.hover) {
                p.rounded_rect(
                    r,
                    8.0,
                    if active {
                        t.surface_selected
                    } else {
                        t.surface_hover
                    },
                );
            }
            let rtl = i18n::is_rtl();
            crate::icons::glyph(
                p,
                Rect::new(
                    if rtl {
                        r.right() - 30.0
                    } else {
                        r.left() + 10.0
                    },
                    r.top() + 8.0,
                    20.0,
                    20.0,
                ),
                crate::icons::Glyph::Globe,
                t.accent,
            );
            let fitted = text.fit(&label, t.font_size, r.width() - 48.0);
            text.draw(
                p.framebuffer(),
                &fitted,
                if rtl {
                    r.right() - 42.0 - text.width(&fitted, t.font_size)
                } else {
                    r.left() + 42.0
                },
                r.top() + 24.0,
                t.font_size,
                t.text,
            );
        }
    }

    pub(crate) fn draw_network_listing(
        &self,
        p: &mut Painter,
        text: &TextRenderer,
        right: f32,
        top: f32,
        content_h: f32,
    ) {
        let Some(s) = &self.network.session else {
            return;
        };
        let t = &self.theme;
        let list_x = self.content_left(self.win_w);
        let list_w = right - list_x;
        if s.entries.is_empty() {
            let msg = "This folder is empty";
            text.draw(
                p.framebuffer(),
                msg,
                list_x + (list_w - text.width(msg, 14.0)) / 2.0,
                top + 64.0,
                14.0,
                t.text_muted,
            );
            return;
        }
        let row_h = self.row_h();
        let first = (s.scroll / row_h).floor().max(0.0) as usize;
        let visible = (content_h / row_h).ceil() as usize + 1;
        for i in first..(first + visible).min(s.entries.len()) {
            let e = &s.entries[i];
            let y = top + i as f32 * row_h - s.scroll;
            if s.selected == Some(i) {
                p.rounded_rect(
                    Rect::new(list_x + 10.0, y + 2.0, list_w - 20.0, row_h - 4.0),
                    8.0,
                    t.surface_selected,
                );
            }
            p.rounded_rect(
                Rect::new(list_x + 18.0, y + (row_h - 22.0) / 2.0, 22.0, 22.0),
                5.0,
                if e.is_dir {
                    t.accent.with_alpha(70)
                } else {
                    t.surface_hover
                },
            );
            text.draw(
                p.framebuffer(),
                &text.fit(&e.name, t.font_size, (list_w * 0.44 - 74.0).max(40.0)),
                list_x + 58.0,
                y + row_h / 2.0 + 5.0,
                t.font_size,
                t.text,
            );
            text.draw(
                p.framebuffer(),
                &text.fit(
                    e.kind_label(),
                    13.0,
                    (right - 230.0 - (list_x + list_w * 0.44) - 16.0).max(24.0),
                ),
                list_x + list_w * 0.44,
                y + row_h / 2.0 + 5.0,
                13.0,
                t.text_muted,
            );
            let size = if e.is_dir {
                "—".to_string()
            } else {
                format_size(e.size)
            };
            text.draw(
                p.framebuffer(),
                &size,
                right - 230.0,
                y + row_h / 2.0 + 5.0,
                13.0,
                t.text_muted,
            );
            if e.modified_unix > 0 {
                text.draw(
                    p.framebuffer(),
                    &crabby_core::entry::format_date(e.modified_unix),
                    right - 160.0,
                    y + row_h / 2.0 + 5.0,
                    13.0,
                    t.text_muted,
                );
            }
        }
    }

    pub(crate) fn draw_connect_dialog(&self, p: &mut Painter, text: &TextRenderer, w: f32, h: f32) {
        let Some(dlg) = &self.network.dialog else {
            return;
        };
        let t = &self.theme;
        p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::from_argb_u32(0x6600_0000));
        let r = Self::connect_rect(w, h);
        p.shadow(
            r,
            8.0,
            Point::new(0.0, 8.0),
            24.0,
            Color::from_argb_u32(0x3800_0000),
        );
        p.rounded_rect(r, 8.0, t.surface);
        p.border(r, 8.0, 1.0, t.border);
        text.draw(
            p.framebuffer(),
            &text.fit("Connect to network location", 20.0, r.width() - 48.0),
            r.left() + 24.0,
            r.top() + 44.0,
            20.0,
            t.text,
        );
        text.draw(
            p.framebuffer(),
            "Protocol",
            r.left() + 24.0,
            r.top() + 76.0,
            12.5,
            t.text_muted,
        );
        for (i, proto) in Protocol::ALL.iter().enumerate() {
            let chip = Self::chip_rect(r, i);
            let on = dlg.protocol == *proto;
            p.rounded_rect(
                chip,
                6.0,
                if on {
                    t.surface_selected
                } else {
                    t.surface_hover
                },
            );
            if on {
                p.border(chip, 6.0, 1.0, t.accent);
            } else {
                p.border(chip, 6.0, 1.0, t.border);
            }
            let tw = text.width(proto.label(), 13.0);
            text.draw(
                p.framebuffer(),
                proto.label(),
                chip.left() + (chip.width() - tw) / 2.0,
                chip.center().y + 5.0,
                13.0,
                if on { t.accent } else { t.text },
            );
        }
        let labels = ["Server address", "Username", "Password"];
        let hints = [
            dlg.protocol.example(),
            "optional — blank for guest/anonymous",
            "kept in memory for this session only, never saved",
        ];
        for i in 0..3 {
            let fr = Self::dlg_field_rect(r, i);
            text.draw(
                p.framebuffer(),
                labels[i],
                fr.left(),
                fr.top() - 8.0,
                12.5,
                t.text_muted,
            );
            if i == 2 {
                // Masked password field.
                p.rounded_rect(fr, 6.0, t.control);
                p.border(
                    fr,
                    6.0,
                    if dlg.focus == 2 { 2.0 } else { 1.0 },
                    if dlg.focus == 2 { t.accent } else { t.border },
                );
                let shown = if dlg.password.text().is_empty() {
                    hints[2].to_string()
                } else {
                    "•".repeat(dlg.password.text().chars().count().min(40))
                };
                text.draw(
                    p.framebuffer(),
                    &text.fit(&shown, t.font_size, fr.width() - 24.0),
                    fr.left() + 12.0,
                    fr.center().y + 5.0,
                    t.font_size,
                    if dlg.password.text().is_empty() {
                        t.text_muted
                    } else {
                        t.text
                    },
                );
            } else {
                let field = if i == 0 { &dlg.url } else { &dlg.username };
                if field.text().is_empty() {
                    // Draw with hint as placeholder via a temp field.
                    let mut tmp = TextField::new(ui::WidgetId(90 + i as u32), hints[i]);
                    tmp.set_text("");
                    self.draw_field(p, text, fr, &tmp, dlg.focus == i);
                } else {
                    self.draw_field(p, text, fr, field, dlg.focus == i);
                }
            }
        }
        // Save toggle
        let sr = Self::save_rect(r);
        let box_r = Rect::new(sr.left(), sr.center().y - 10.0, 20.0, 20.0);
        p.rounded_rect(box_r, 5.0, if dlg.save { t.accent } else { t.control });
        p.border(box_r, 5.0, 1.0, if dlg.save { t.accent } else { t.border });
        if dlg.save {
            let c = box_r.center();
            p.line(
                Point::new(c.x - 5.0, c.y + 0.5),
                Point::new(c.x - 1.5, c.y + 4.0),
                2.0,
                t.accent_text,
            );
            p.line(
                Point::new(c.x - 1.5, c.y + 4.0),
                Point::new(c.x + 5.5, c.y - 4.5),
                2.0,
                t.accent_text,
            );
        }
        text.draw(
            p.framebuffer(),
            &text.fit(
                "Save connection (password is not saved)",
                13.5,
                r.width() - 48.0 - 30.0,
            ),
            sr.left() + 30.0,
            sr.center().y + 5.0,
            13.5,
            t.text,
        );
        if !dlg.error.is_empty() {
            // Own line between the save row and the buttons; it used
            // to sit on top of the checkbox row.
            text.draw(
                p.framebuffer(),
                &text.fit(&dlg.error, 12.5, r.width() - 48.0),
                r.left() + 24.0,
                r.bottom() - 72.0,
                12.5,
                t.danger,
            );
        }
        let cancel = Self::cancel_btn_rect(r);
        p.rounded_rect(cancel, 6.0, t.control);
        p.border(cancel, 6.0, 1.0, t.border);
        text.draw(
            p.framebuffer(),
            "Cancel",
            cancel.center().x - text.width("Cancel", 13.5) / 2.0,
            cancel.center().y + 5.0,
            13.5,
            t.text,
        );
        let btn = Self::connect_btn_rect(r);
        p.rounded_rect(btn, 6.0, t.accent);
        text.draw(
            p.framebuffer(),
            "Connect",
            btn.center().x - text.width("Connect", 13.5) / 2.0,
            btn.center().y + 5.0,
            13.5,
            t.accent_text,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_paths_join_and_parent() {
        assert_eq!(join_remote("", "a.txt"), "a.txt");
        assert_eq!(join_remote("docs", "a.txt"), "docs/a.txt");
        assert_eq!(join_remote("/docs/", "/a.txt"), "docs/a.txt");
        assert_eq!(parent_remote(""), None);
        assert_eq!(parent_remote("docs"), Some(String::new()));
        assert_eq!(parent_remote("a/b/c"), Some("a/b".to_string()));
    }

    #[test]
    fn credentials_stripped_from_saved_url() {
        let (clean, user) = strip_url_credentials("https://alice:s3cret@host.example/dav");
        assert_eq!(clean, "https://host.example/dav");
        assert_eq!(user.as_deref(), Some("alice"));
        let (clean, user) = strip_url_credentials("smb://server/share");
        assert_eq!(clean, "smb://server/share");
        assert_eq!(user, None);
    }

    #[test]
    fn saved_roundtrip_never_contains_password() {
        let saved = vec![SavedConnection {
            name: "nas (SMB)".into(),
            protocol: Protocol::Smb,
            url: "smb://nas/share".into(),
            username: "alice".into(),
        }];
        let text = serialize_saved(&saved);
        assert!(!text.to_lowercase().contains("password"));
        assert_eq!(parse_saved(&text), saved);
        // Even a hand-edited file with credentials in the URL is cleaned.
        let dirty = "[connection.0]\nname = \"x\"\nprotocol = \"webdav\"\nurl = \"https://bob:hunter2@h/dav\"\nusername = \"bob\"\n";
        let parsed = parse_saved(dirty);
        assert_eq!(parsed[0].url, "https://h/dav");
        assert!(!format!("{:?}", parsed).contains("hunter2"));
    }

    #[test]
    fn protocol_inference_and_normalize() {
        assert_eq!(protocol_from_url("smb://s/share"), Some(Protocol::Smb));
        assert_eq!(protocol_from_url("ftp://s/"), Some(Protocol::Ftp));
        assert_eq!(protocol_from_url("davs://s/"), Some(Protocol::WebDav));
        assert_eq!(protocol_from_url("https://s/"), None);
        assert_eq!(
            normalize_url(Protocol::WebDav, "dav://h/dav"),
            "http://h/dav"
        );
        assert_eq!(normalize_url(Protocol::Smb, "nas/share"), "smb://nas/share");
        assert_eq!(normalize_url(Protocol::Ftp, "ftp://h/pub"), "ftp://h/pub");
    }

    #[test]
    fn dav_mapping_drops_self_and_maps_fields() {
        let entries = vec![
            DavEntry {
                href: "/dav/docs/".into(),
                display_name: "docs".into(),
                is_collection: true,
                content_length: None,
                content_type: None,
                last_modified: None,
                etag: None,
            },
            DavEntry {
                href: "/dav/docs/report.pdf".into(),
                display_name: "report.pdf".into(),
                is_collection: false,
                content_length: Some(1234),
                content_type: Some("application/pdf".into()),
                last_modified: Some("Wed, 21 Oct 2015 07:28:00 GMT".into()),
                etag: None,
            },
            DavEntry {
                href: "/dav/docs/sub/".into(),
                display_name: "sub".into(),
                is_collection: true,
                content_length: None,
                content_type: None,
                last_modified: None,
                etag: None,
            },
        ];
        let mapped = dav_to_remote(&entries, "docs");
        assert_eq!(mapped.len(), 2);
        assert_eq!(mapped[0].name, "report.pdf");
        assert_eq!(mapped[0].size, 1234);
        assert_eq!(mapped[0].modified_unix, 1445412480);
        assert!(mapped[1].is_dir);
    }

    #[test]
    fn ftp_and_smb_mapping() {
        let ftp = vec![
            FtpEntry {
                name: ".".into(),
                is_dir: true,
                is_symlink: false,
                size: 0,
                permissions: "drwxr-xr-x".into(),
                modified: String::new(),
            },
            FtpEntry {
                name: "file.txt".into(),
                is_dir: false,
                is_symlink: false,
                size: 42,
                permissions: "-rw-r--r--".into(),
                modified: String::new(),
            },
        ];
        let mapped = ftp_to_remote(&ftp);
        assert_eq!(mapped.len(), 1);
        assert_eq!(mapped[0].size, 42);

        let smb = vec![SmbDirEntry {
            name: "Photos".into(),
            is_dir: true,
            size: 0,
            allocation_size: 0,
            file_attributes: 0x10,
            creation_time: 0,
            last_access_time: 0,
            last_write_time: 132223104000000000, // 2020-01-01 UTC
            change_time: 0,
            file_index: 0,
            file_id: None,
        }];
        let mapped = smb_to_remote(&smb);
        assert!(mapped[0].is_dir);
        assert_eq!(mapped[0].modified_unix, 1577836800);
    }

    #[test]
    fn http_autoindex_parsing() {
        let html = r#"<html><head><title>Index of /files</title></head><body>
        <a href="?C=N;O=D">Name</a> <a href="../">Parent Directory</a>
        <a href="docs/">docs/</a> <a href="my%20file.txt">my file.txt</a>
        <a href='single.pdf'>single.pdf</a> <a href="https://elsewhere/x">x</a>
        <a href="docs/">dup</a></body></html>"#;
        let entries = parse_http_listing(html);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["docs", "my file.txt", "single.pdf"]);
        assert!(entries[0].is_dir);
        assert!(!entries[1].is_dir);
    }

    #[test]
    fn http_date_parsing() {
        assert_eq!(parse_http_date("Wed, 21 Oct 2015 07:28:00 GMT"), 1445412480);
        assert_eq!(parse_http_date("garbage"), 0);
        assert_eq!(parse_http_date("Thu, 01 Jan 1970 00:00:00 GMT"), 0);
    }
}
