//! IMAP (RFC 3501 subset) and SMTP submission (RFC 5321/6409
//! subset) over the suite's own TLS 1.3 client
//! (`foundation::tls_client`), plus the persistent offline outbox
//! queue.
//!
//! Security rules enforced here, not left to callers:
//! - Passwords travel only inside [`Secret`], whose `Debug` is
//!   redacted and whose bytes are overwritten on drop. Secrets are
//!   never logged, never put in errors (server text is scrubbed of
//!   the secret before it can reach an error), and never persisted
//!   (the offline queue stores envelope + raw message only).
//! - Credentials are refused on a plaintext transport: `LOGIN` /
//!   `AUTH` require implicit TLS or a completed STARTTLS upgrade,
//!   and a server advertising `LOGINDISABLED` is honoured. There is
//!   no downgrade path: `TlsMode::StartTls` fails if the server
//!   does not offer STARTTLS.
//! - STARTTLS upgrade refuses to proceed if plaintext bytes are
//!   still buffered past the tagged OK / 220 reply (response
//!   injection guard).
//! - Every value interpolated into a command or header is checked
//!   for CR/LF/control injection; IMAP strings are quoted+escaped,
//!   SMTP DATA is dot-stuffed, Bcc never appears in the raw message.
//! - Response sizes are capped (line 64 KiB, literal 32 MiB,
//!   SMTP reply 64 lines) so a hostile server cannot OOM the client.
//!
//! IMAP IDLE (RFC 2177) and APPEND/APPENDUID are implemented and
//! wired in `crate::wiring` (push-triggered resync, sent mail
//! filed in the server Sent folder). SASL XOAUTH2 is implemented
//! for IMAP and SMTP; the OAuth2 authorization flow itself is
//! designed in `crate::oauth` / docs/CRABBY_MAIL_OAUTH.md and
//! needs a registered client id before it can be offered in UI.
//!
//! Honest limits: no CONDSTORE/QRESYNC, no SASL-IR/CRAM-MD5,
//! and TLS is the foundation TLS
//! 1.3-only client (servers requiring TLS 1.2 will fail the
//! handshake). Account setup and the session/env credential
//! source live in `crate::wiring`; until an account is
//! configured the window opens on the labeled demo mailbox.

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use foundation::tls_client::{RootStore, TlsConnectConfig, TlsStream};

use crate::{
    base64_encode, civil_from_days, is_valid_email, parse_mime_message, Address, ComposeDraft,
    Flags, FolderKind, MailStore, ParsedMessage, ServerConfig, SyncState, TlsMode,
};

pub const MAX_LINE: usize = 64 * 1024;
pub const MAX_LITERAL: usize = 32 * 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------- secret

/// A password held only for the duration of a connect. Not
/// `Clone`, redacted `Debug`, bytes overwritten on drop.
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Secret {
        Secret(value.into())
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        // Best-effort overwrite; not a guarantee against copies the
        // allocator already made, but keeps the live buffer clean.
        let bytes = unsafe { self.0.as_bytes_mut() };
        for b in bytes.iter_mut() {
            *b = 0;
        }
        std::hint::black_box(&self.0);
    }
}

/// Scrub a secret (and its base64 form) out of server-supplied
/// text before that text can reach an error or the UI.
fn scrub(text: &str, secret: Option<&Secret>) -> String {
    let mut out = text.to_string();
    if let Some(s) = secret {
        if !s.0.is_empty() {
            out = out.replace(&s.0, "<redacted>");
            let b64 = base64_encode(s.0.as_bytes());
            if b64.len() >= 4 {
                out = out.replace(&b64, "<redacted>");
            }
        }
    }
    out.chars().take(300).collect()
}

// ---------------------------------------------------------------- errors / state

#[derive(Debug)]
pub enum MailError {
    Io(io::Error),
    Tls(String),
    Protocol(String),
    /// Server refused a command; text is secret-scrubbed.
    Server(String),
    AuthFailed(String),
    /// Credentials would have crossed a plaintext connection.
    InsecureTransport(&'static str),
    InvalidInput(String),
    UnknownAccount(String),
    NotConfigured(&'static str),
    /// Recognized but not offered by this server (e.g. no IDLE).
    Unsupported(String),
}

impl fmt::Display for MailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MailError::Io(e) => write!(f, "network error: {e}"),
            MailError::Tls(m) => write!(f, "TLS error: {m}"),
            MailError::Protocol(m) => write!(f, "protocol error: {m}"),
            MailError::Server(m) => write!(f, "server refused: {m}"),
            MailError::AuthFailed(m) => write!(f, "authentication failed: {m}"),
            MailError::InsecureTransport(m) => {
                write!(f, "refusing to send credentials unencrypted: {m}")
            }
            MailError::InvalidInput(m) => write!(f, "invalid input: {m}"),
            MailError::UnknownAccount(id) => write!(f, "unknown account {id}"),
            MailError::NotConfigured(m) => write!(f, "not configured: {m}"),
            MailError::Unsupported(m) => write!(f, "unsupported: {m}"),
        }
    }
}
impl std::error::Error for MailError {}
impl From<io::Error> for MailError {
    fn from(e: io::Error) -> Self {
        MailError::Io(e)
    }
}

pub type MailResult<T> = Result<T, MailError>;

fn proto<T>(msg: impl Into<String>) -> MailResult<T> {
    Err(MailError::Protocol(msg.into()))
}
fn invalid<T>(msg: impl Into<String>) -> MailResult<T> {
    Err(MailError::InvalidInput(msg.into()))
}

/// Connection lifecycle, surfaced to the UI instead of a fake
/// green dot. `Offline` means queued work is waiting for a link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    TlsHandshaking,
    Authenticating,
    Connected,
    Selected(String),
    Offline,
    Failed(String),
}

impl ConnectionState {
    pub fn label(&self) -> String {
        match self {
            ConnectionState::Disconnected => "Not connected".into(),
            ConnectionState::Connecting => "Connecting...".into(),
            ConnectionState::TlsHandshaking => "Securing connection (TLS)...".into(),
            ConnectionState::Authenticating => "Signing in...".into(),
            ConnectionState::Connected => "Connected".into(),
            ConnectionState::Selected(f) => format!("Connected - {f}"),
            ConnectionState::Offline => "Offline - mail will queue".into(),
            ConnectionState::Failed(m) => format!("Connection failed: {m}"),
        }
    }
    pub fn is_connected(&self) -> bool {
        matches!(
            self,
            ConnectionState::Connected | ConnectionState::Selected(_)
        )
    }
}

// ---------------------------------------------------------------- transport

/// A byte stream that knows whether it is encrypted and can be
/// upgraded in place for STARTTLS. Tests inject a mock transport
/// over a loopback socket; production uses [`RealTransport`].
pub trait Transport: Read + Write {
    fn is_encrypted(&self) -> bool;
    /// Set the read timeout (IDLE polling). Default: unsupported
    /// transports keep their existing behavior.
    fn set_read_timeout(&mut self, _timeout: Option<Duration>) -> MailResult<()> {
        Ok(())
    }
    /// Upgrade a plaintext stream to TLS for `host` (SNI +
    /// certificate hostname verification).
    fn start_tls(&mut self, host: &str) -> MailResult<()>;
}

enum Inner {
    Plain(TcpStream),
    Tls(Box<TlsStream>),
}

/// Production transport: plain TCP, or the foundation TLS 1.3
/// client for implicit TLS / STARTTLS upgrade.
pub struct RealTransport {
    inner: Option<Inner>,
}

impl RealTransport {
    pub fn is_encrypted(&self) -> bool {
        matches!(self.inner, Some(Inner::Tls(_)))
    }
}

impl Read for RealTransport {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.inner {
            Some(Inner::Plain(s)) => s.read(buf),
            Some(Inner::Tls(s)) => s.read(buf),
            None => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "transport closed",
            )),
        }
    }
}
impl Write for RealTransport {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.inner {
            Some(Inner::Plain(s)) => s.write(buf),
            Some(Inner::Tls(s)) => s.write(buf),
            None => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "transport closed",
            )),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match &mut self.inner {
            Some(Inner::Plain(s)) => s.flush(),
            Some(Inner::Tls(s)) => s.flush(),
            None => Ok(()),
        }
    }
}

fn tls_config() -> MailResult<TlsConnectConfig> {
    let roots = RootStore::system_cached()
        .map_err(|e| MailError::Tls(format!("loading system trust roots: {e}")))?;
    let mut cfg = TlsConnectConfig::new(roots);
    cfg.alpn = Vec::new(); // mail protocols do not negotiate ALPN here
    cfg.timeout = Some(IO_TIMEOUT);
    Ok(cfg)
}

impl Transport for RealTransport {
    fn is_encrypted(&self) -> bool {
        RealTransport::is_encrypted(self)
    }
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> MailResult<()> {
        match &mut self.inner {
            Some(Inner::Plain(tcp)) => tcp.set_read_timeout(timeout).map_err(MailError::Io),
            Some(Inner::Tls(tls)) => tls.set_read_timeout(timeout).map_err(MailError::Io),
            None => Ok(()),
        }
    }
    fn start_tls(&mut self, host: &str) -> MailResult<()> {
        match self.inner.take() {
            Some(Inner::Plain(tcp)) => {
                let tls = TlsStream::connect_over(tcp, host, &tls_config()?)
                    .map_err(|e| MailError::Tls(e.to_string()))?;
                self.inner = Some(Inner::Tls(Box::new(tls)));
                Ok(())
            }
            other => {
                self.inner = other;
                proto("STARTTLS on an already-encrypted or closed transport")
            }
        }
    }
}

fn validate_host(host: &str) -> MailResult<()> {
    if host.is_empty()
        || host.len() > 253
        || host
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '/' || c == '@')
    {
        return invalid(format!("bad server host {host:?}"));
    }
    Ok(())
}

fn tcp_connect(host: &str, port: u16) -> MailResult<TcpStream> {
    validate_host(host)?;
    if port == 0 {
        return invalid("server port is 0");
    }
    let mut last: Option<io::Error> = None;
    for addr in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, IO_TIMEOUT) {
            Ok(s) => {
                s.set_read_timeout(Some(IO_TIMEOUT))?;
                s.set_write_timeout(Some(IO_TIMEOUT))?;
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last = Some(e),
        }
    }
    Err(MailError::Io(last.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "host did not resolve")
    })))
}

/// Open the production transport for a server config. Implicit
/// TLS handshakes immediately; StartTls/None return plaintext and
/// the protocol client performs (or refuses) the upgrade.
pub fn connect_transport(config: &ServerConfig) -> MailResult<RealTransport> {
    match config.tls {
        TlsMode::ImplicitTls => {
            validate_host(&config.host)?;
            let tls = TlsStream::connect(&config.host, config.port, &tls_config()?)
                .map_err(|e| MailError::Tls(e.to_string()))?;
            Ok(RealTransport {
                inner: Some(Inner::Tls(Box::new(tls))),
            })
        }
        TlsMode::StartTls | TlsMode::None => Ok(RealTransport {
            inner: Some(Inner::Plain(tcp_connect(&config.host, config.port)?)),
        }),
    }
}

// ---------------------------------------------------------------- buffered line IO

struct Conn<T: Transport> {
    t: T,
    buf: Vec<u8>,
    pos: usize,
}

impl<T: Transport> Conn<T> {
    fn new(t: T) -> Self {
        Conn {
            t,
            buf: Vec::new(),
            pos: 0,
        }
    }
    fn buffered(&self) -> usize {
        self.buf.len() - self.pos
    }
    fn fill(&mut self) -> MailResult<bool> {
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        let mut chunk = [0u8; 8192];
        let n = self.t.read(&mut chunk)?;
        if n == 0 {
            return Ok(false);
        }
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(true)
    }
    /// One CRLF/LF-terminated line, terminator stripped.
    fn read_line(&mut self) -> MailResult<Vec<u8>> {
        loop {
            if let Some(i) = self.buf[self.pos..].iter().position(|&b| b == b'\n') {
                let end = self.pos + i;
                let mut line = self.buf[self.pos..end].to_vec();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                self.pos = end + 1;
                if line.len() > MAX_LINE {
                    return proto("server line exceeds 64 KiB cap");
                }
                return Ok(line);
            }
            if self.buffered() > MAX_LINE {
                return proto("server line exceeds 64 KiB cap");
            }
            if !self.fill()? {
                return Err(MailError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "server closed the connection",
                )));
            }
        }
    }
    fn read_exact(&mut self, n: usize) -> MailResult<Vec<u8>> {
        if n > MAX_LITERAL {
            return proto(format!("literal of {n} bytes exceeds 32 MiB cap"));
        }
        let mut out = Vec::with_capacity(n);
        while out.len() < n {
            let avail = self.buffered();
            if avail > 0 {
                let take = avail.min(n - out.len());
                out.extend_from_slice(&self.buf[self.pos..self.pos + take]);
                self.pos += take;
            } else if !self.fill()? {
                return Err(MailError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "server closed inside a literal",
                )));
            }
        }
        Ok(out)
    }
    fn write_line(&mut self, line: &str) -> MailResult<()> {
        self.t.write_all(line.as_bytes())?;
        self.t.write_all(b"\r\n")?;
        self.t.flush()?;
        Ok(())
    }
    fn write_all(&mut self, data: &[u8]) -> MailResult<()> {
        self.t.write_all(data)?;
        self.t.flush()?;
        Ok(())
    }
    /// STARTTLS upgrade with the injection guard: nothing may be
    /// buffered past the upgrade reply.
    fn upgrade_tls(&mut self, host: &str) -> MailResult<()> {
        if self.buffered() > 0 {
            return proto("plaintext bytes buffered past STARTTLS reply; refusing upgrade");
        }
        self.t.start_tls(host)
    }
}

fn check_no_injection(what: &str, value: &str) -> MailResult<()> {
    if value.chars().any(|c| c.is_control()) {
        return invalid(format!("{what} contains control characters"));
    }
    Ok(())
}

/// IMAP quoted-string with `\` and `"` escaped.
fn imap_quote(value: &str) -> MailResult<String> {
    check_no_injection("IMAP string", value)?;
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    Ok(out)
}

/// Parse a quoted string at the start of `s`; returns
/// (unescaped value, remainder after the closing quote).
fn parse_quoted(s: &str) -> Option<(String, &str)> {
    let s = s.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                let (_, next) = chars.next()?;
                out.push(next);
            }
            '"' => return Some((out, &s[i + 1..])),
            _ => out.push(c),
        }
    }
    None
}

// ---------------------------------------------------------------- IMAP

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteFolder {
    pub name: String,
    pub delimiter: Option<String>,
    pub attributes: Vec<String>,
    pub kind: FolderKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectInfo {
    pub exists: u32,
    pub recent: u32,
    pub uid_validity: Option<u64>,
    pub uid_next: Option<u64>,
    pub read_only: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RemoteMessage {
    pub seq: u32,
    pub uid: Option<u64>,
    pub flags: Flags,
    pub size_bytes: Option<u64>,
    pub internal_date: Option<String>,
    /// Parsed headers (fetch_headers) or full message (fetch_message).
    pub parsed: ParsedMessage,
    /// Raw literal bytes as received (headers block or RFC 5322).
    pub raw: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImapSearch {
    pub unseen_only: bool,
    pub flagged_only: bool,
    pub from_contains: Option<String>,
    pub subject_contains: Option<String>,
    pub text_contains: Option<String>,
    /// RFC 3501 date, e.g. `1-Dec-2026` (validated, no injection).
    pub since: Option<String>,
}

impl ImapSearch {
    fn to_criteria(&self) -> MailResult<String> {
        let mut parts: Vec<String> = Vec::new();
        if self.unseen_only {
            parts.push("UNSEEN".into());
        }
        if self.flagged_only {
            parts.push("FLAGGED".into());
        }
        if let Some(v) = &self.from_contains {
            parts.push(format!("FROM {}", imap_quote(v)?));
        }
        if let Some(v) = &self.subject_contains {
            parts.push(format!("SUBJECT {}", imap_quote(v)?));
        }
        if let Some(v) = &self.text_contains {
            parts.push(format!("TEXT {}", imap_quote(v)?));
        }
        if let Some(v) = &self.since {
            if v.is_empty() || !v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return invalid(format!("bad SINCE date {v:?}"));
            }
            parts.push(format!("SINCE {v}"));
        }
        if parts.is_empty() {
            parts.push("ALL".into());
        }
        Ok(parts.join(" "))
    }
}

pub fn flags_to_imap(flags: &Flags) -> String {
    let mut parts = Vec::new();
    if flags.read {
        parts.push("\\Seen");
    }
    if flags.answered {
        parts.push("\\Answered");
    }
    if flags.flagged {
        parts.push("\\Flagged");
    }
    if flags.deleted {
        parts.push("\\Deleted");
    }
    if flags.draft {
        parts.push("\\Draft");
    }
    format!("({})", parts.join(" "))
}

pub fn parse_imap_flags(list: &str) -> Flags {
    let lower = list.to_ascii_lowercase();
    Flags {
        read: lower.contains("\\seen"),
        flagged: lower.contains("\\flagged"),
        answered: lower.contains("\\answered"),
        draft: lower.contains("\\draft"),
        deleted: lower.contains("\\deleted"),
    }
}

struct ImapLine {
    text: String,
    literals: Vec<Vec<u8>>,
}

/// Result of an APPEND; UID fields present only with UIDPLUS.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AppendResult {
    pub uid_validity: Option<u64>,
    pub uid: Option<u64>,
}

fn parse_appenduid(text: &str) -> AppendResult {
    let upper = text.to_ascii_uppercase();
    let Some(i) = upper.find("[APPENDUID ") else {
        return AppendResult::default();
    };
    let rest = &text[i + 11..];
    let end = rest.find(']').unwrap_or(rest.len());
    let mut parts = rest[..end].split_whitespace();
    AppendResult {
        uid_validity: parts.next().and_then(|n| n.parse::<u64>().ok()),
        uid: parts.next().and_then(|n| n.parse::<u64>().ok()),
    }
}

/// One untagged update received while idling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdleEvent {
    Exists(u32),
    Recent(u32),
    Expunge(u32),
    /// `* n FETCH (...)` flag/content update (raw line kept).
    Fetch(String),
    Bye(String),
    Timeout,
    Other(String),
}

impl IdleEvent {
    /// True when the folder changed and a resync is worthwhile.
    pub fn needs_resync(&self) -> bool {
        matches!(
            self,
            IdleEvent::Exists(_)
                | IdleEvent::Recent(_)
                | IdleEvent::Expunge(_)
                | IdleEvent::Fetch(_)
        )
    }
}

fn parse_idle_event(text: &str) -> IdleEvent {
    let upper = text.to_ascii_uppercase();
    if upper.starts_with("* BYE") {
        return IdleEvent::Bye(scrub(text, None));
    }
    let mut parts = text.split_whitespace();
    if parts.next() == Some("*") {
        if let Some(n) = parts.next().and_then(|n| n.parse::<u32>().ok()) {
            return match parts.next().unwrap_or("").to_ascii_uppercase().as_str() {
                "EXISTS" => IdleEvent::Exists(n),
                "RECENT" => IdleEvent::Recent(n),
                "EXPUNGE" => IdleEvent::Expunge(n),
                "FETCH" => IdleEvent::Fetch(scrub(text, None)),
                _ => IdleEvent::Other(scrub(text, None)),
            };
        }
    }
    IdleEvent::Other(scrub(text, None))
}

pub struct ImapClient<T: Transport> {
    conn: Conn<T>,
    tag: u32,
    state: ConnectionState,
    capabilities: Vec<String>,
    selected: Option<String>,
    idle_tag: Option<String>,
}

impl ImapClient<RealTransport> {
    /// Connect per the account's IMAP config, performing the
    /// STARTTLS upgrade when configured (never downgrading).
    pub fn connect(config: &ServerConfig) -> MailResult<Self> {
        let transport = connect_transport(config)?;
        let mut client = ImapClient::new(transport)?;
        if config.tls == TlsMode::StartTls {
            client.start_tls(&config.host)?;
        }
        Ok(client)
    }
}

impl<T: Transport> ImapClient<T> {
    /// Wrap a transport and consume the greeting.
    pub fn new(transport: T) -> MailResult<Self> {
        let mut client = ImapClient {
            conn: Conn::new(transport),
            tag: 0,
            state: ConnectionState::Connecting,
            capabilities: Vec::new(),
            selected: None,
            idle_tag: None,
        };
        let greeting = client.read_line()?;
        let upper = greeting.text.to_ascii_uppercase();
        if upper.starts_with("* BYE") {
            client.state = ConnectionState::Failed("server refused connection".into());
            return Err(MailError::Server(scrub(&greeting.text, None)));
        }
        if !(upper.starts_with("* OK") || upper.starts_with("* PREAUTH")) {
            return proto(format!(
                "unexpected IMAP greeting: {}",
                scrub(&greeting.text, None)
            ));
        }
        client.capabilities = parse_capability_bracket(&greeting.text);
        client.state = if upper.starts_with("* PREAUTH") {
            ConnectionState::Connected
        } else {
            ConnectionState::Disconnected
        };
        Ok(client)
    }

    pub fn state(&self) -> &ConnectionState {
        &self.state
    }
    pub fn capabilities(&self) -> &[String] {
        &self.capabilities
    }
    pub fn is_encrypted(&self) -> bool {
        self.conn.t.is_encrypted()
    }

    fn read_line(&mut self) -> MailResult<ImapLine> {
        // A line may end in a literal marker `{n}`; the literal
        // bytes follow, then the rest of the response line. Loop
        // so multi-literal responses assemble into one record with
        // \u{1}N\u{1} placeholders marking each literal.
        let mut text = String::new();
        let mut literals = Vec::new();
        loop {
            let raw = self.conn.read_line()?;
            let line = String::from_utf8_lossy(&raw).into_owned();
            if let Some(n) = trailing_literal_len(&line) {
                let head = line[..line.rfind('{').unwrap()].to_string();
                text.push_str(&head);
                text.push_str(&format!("\u{1}{}\u{1}", literals.len()));
                literals.push(self.conn.read_exact(n)?);
                // Continuation of the same response follows.
                continue;
            }
            text.push_str(&line);
            return Ok(ImapLine { text, literals });
        }
    }

    /// Run a tagged command; returns untagged lines. `secret` is
    /// only used to scrub server text out of errors.
    fn command(&mut self, cmd: &str, secret: Option<&Secret>) -> MailResult<Vec<ImapLine>> {
        self.tag += 1;
        let tag = format!("a{:03}", self.tag);
        self.conn.write_line(&format!("{tag} {cmd}"))?;
        let mut untagged = Vec::new();
        loop {
            let line = self.read_line()?;
            if let Some(rest) = line.text.strip_prefix(&format!("{tag} ")) {
                let upper = rest.to_ascii_uppercase();
                if upper.starts_with("OK") {
                    // Refresh capabilities if the OK carried them.
                    let caps = parse_capability_bracket(&line.text);
                    if !caps.is_empty() {
                        self.capabilities = caps;
                    }
                    return Ok(untagged);
                }
                if upper.starts_with("NO") || upper.starts_with("BAD") {
                    return Err(MailError::Server(scrub(rest, secret)));
                }
                return proto(format!(
                    "unexpected tagged reply: {}",
                    scrub(&line.text, secret)
                ));
            }
            if line.text.to_ascii_uppercase().starts_with("* BYE") {
                self.state = ConnectionState::Disconnected;
                return Err(MailError::Server(scrub(&line.text, secret)));
            }
            if line.text.starts_with("+ ") || line.text == "+" {
                return proto("unexpected IMAP continuation request");
            }
            untagged.push(line);
            if untagged.len() > 100_000 {
                return proto("too many untagged responses");
            }
        }
    }

    pub fn capability(&mut self) -> MailResult<Vec<String>> {
        let lines = self.command("CAPABILITY", None)?;
        for line in &lines {
            let upper = line.text.to_ascii_uppercase();
            if let Some(i) = upper.find("* CAPABILITY") {
                self.capabilities = line.text[i + 12..]
                    .split_whitespace()
                    .map(|c| c.to_ascii_uppercase())
                    .collect();
            }
        }
        Ok(self.capabilities.clone())
    }

    fn has_cap(&self, cap: &str) -> bool {
        self.capabilities.iter().any(|c| c == cap)
    }

    /// STARTTLS upgrade (RFC 3501 §6.2.1): requires the capability,
    /// then re-reads capabilities on the encrypted channel.
    pub fn start_tls(&mut self, host: &str) -> MailResult<()> {
        if self.is_encrypted() {
            return Ok(());
        }
        if self.capabilities.is_empty() {
            self.capability()?;
        }
        if !self.has_cap("STARTTLS") {
            return Err(MailError::InsecureTransport(
                "server does not offer STARTTLS and plaintext login is refused",
            ));
        }
        self.state = ConnectionState::TlsHandshaking;
        self.command("STARTTLS", None)?;
        self.conn.upgrade_tls(host)?;
        self.capabilities.clear();
        self.capability()?;
        self.state = ConnectionState::Disconnected;
        Ok(())
    }

    pub fn login(&mut self, username: &str, secret: &Secret) -> MailResult<()> {
        check_no_injection("username", username)?;
        if username.is_empty() || secret.is_empty() {
            return invalid("username and password are required");
        }
        if !self.is_encrypted() {
            return Err(MailError::InsecureTransport(
                "IMAP LOGIN requires implicit TLS or STARTTLS",
            ));
        }
        if self.has_cap("LOGINDISABLED") {
            return Err(MailError::InsecureTransport(
                "server advertises LOGINDISABLED on this connection",
            ));
        }
        self.state = ConnectionState::Authenticating;
        let cmd = format!(
            "LOGIN {} {}",
            imap_quote(username)?,
            imap_quote(secret.expose())?
        );
        match self.command(&cmd, Some(secret)) {
            Ok(_) => {
                self.state = ConnectionState::Connected;
                // Capabilities change after login on many servers.
                let _ = self.capability();
                Ok(())
            }
            Err(MailError::Server(m)) => {
                self.state = ConnectionState::Failed("sign-in refused".into());
                Err(MailError::AuthFailed(scrub(&m, Some(secret))))
            }
            Err(e) => {
                self.state = ConnectionState::Failed("sign-in failed".into());
                Err(e)
            }
        }
    }

    pub fn list_folders(&mut self) -> MailResult<Vec<RemoteFolder>> {
        let lines = self.command("LIST \"\" \"*\"", None)?;
        let mut out = Vec::new();
        for line in &lines {
            if let Some(folder) = parse_list_line(&line.text) {
                out.push(folder);
            }
        }
        Ok(out)
    }

    pub fn select(&mut self, folder: &str) -> MailResult<SelectInfo> {
        self.select_inner(folder, false)
    }
    pub fn examine(&mut self, folder: &str) -> MailResult<SelectInfo> {
        self.select_inner(folder, true)
    }

    fn select_inner(&mut self, folder: &str, read_only: bool) -> MailResult<SelectInfo> {
        let verb = if read_only { "EXAMINE" } else { "SELECT" };
        let lines = self.command(&format!("{verb} {}", imap_quote(folder)?), None)?;
        let mut info = SelectInfo {
            read_only,
            ..SelectInfo::default()
        };
        for line in &lines {
            let upper = line.text.to_ascii_uppercase();
            if upper.ends_with(" EXISTS") {
                info.exists = nth_number(&line.text).unwrap_or(0) as u32;
            } else if upper.ends_with(" RECENT") {
                info.recent = nth_number(&line.text).unwrap_or(0) as u32;
            } else if upper.contains("UIDVALIDITY") {
                info.uid_validity = bracket_number(&line.text, "UIDVALIDITY");
            } else if upper.contains("UIDNEXT") {
                info.uid_next = bracket_number(&line.text, "UIDNEXT");
            } else if upper.contains("[READ-ONLY]") {
                info.read_only = true;
            }
        }
        self.selected = Some(folder.to_string());
        self.state = ConnectionState::Selected(folder.to_string());
        Ok(info)
    }

    /// UID SEARCH in the selected folder.
    pub fn search(&mut self, criteria: &ImapSearch) -> MailResult<Vec<u64>> {
        let lines = self.command(&format!("UID SEARCH {}", criteria.to_criteria()?), None)?;
        let mut out = Vec::new();
        for line in &lines {
            let upper = line.text.to_ascii_uppercase();
            if let Some(i) = upper.find("* SEARCH") {
                out.extend(
                    line.text[i + 8..]
                        .split_whitespace()
                        .filter_map(|n| n.parse::<u64>().ok()),
                );
            }
        }
        Ok(out)
    }

    fn fetch(&mut self, uid_set: &str, items: &str) -> MailResult<Vec<RemoteMessage>> {
        if uid_set.is_empty()
            || !uid_set
                .chars()
                .all(|c| c.is_ascii_digit() || c == ':' || c == ',' || c == '*')
        {
            return invalid(format!("bad UID set {uid_set:?}"));
        }
        let lines = self.command(&format!("UID FETCH {uid_set} ({items})"), None)?;
        let mut out = Vec::new();
        for line in lines {
            if let Some(msg) = parse_fetch_line(line) {
                out.push(msg);
            }
        }
        Ok(out)
    }

    /// Headers + flags + size for a UID set (`1:*`, `4,9`, `12`).
    /// BODY.PEEK so fetching never marks mail read server-side.
    pub fn fetch_headers(&mut self, uid_set: &str) -> MailResult<Vec<RemoteMessage>> {
        self.fetch(
            uid_set,
            "UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS \
             (FROM TO CC SUBJECT DATE MESSAGE-ID IN-REPLY-TO REFERENCES)]",
        )
    }

    /// Full RFC 5322 message for one UID, parsed via the existing
    /// MIME parser.
    pub fn fetch_message(&mut self, uid: u64) -> MailResult<Option<RemoteMessage>> {
        let mut msgs = self.fetch(
            &uid.to_string(),
            "UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[]",
        )?;
        Ok(if msgs.is_empty() {
            None
        } else {
            Some(msgs.remove(0))
        })
    }

    /// Add/remove flags on one UID (`UID STORE`). `\Recent` is
    /// server-owned and never sent.
    pub fn store_flags(
        &mut self,
        uid: u64,
        add: &Flags,
        remove: &Flags,
    ) -> MailResult<Option<Flags>> {
        let mut last = None;
        for (sign, flags) in [('+', add), ('-', remove)] {
            let list = flags_to_imap(flags);
            if list == "()" {
                continue;
            }
            let lines = self.command(&format!("UID STORE {uid} {sign}FLAGS {list}"), None)?;
            for line in lines {
                if let Some(msg) = parse_fetch_line(line) {
                    last = Some(msg.flags);
                }
            }
        }
        Ok(last)
    }

    /// APPEND a raw RFC 5322 message to a folder (RFC 3501
    /// §6.3.11), e.g. filing sent mail in the server Sent folder.
    /// Returns APPENDUID data when the server offers UIDPLUS.
    pub fn append(
        &mut self,
        folder: &str,
        flags: &Flags,
        internal_date: Option<&str>,
        raw: &[u8],
    ) -> MailResult<AppendResult> {
        if raw.len() > MAX_LITERAL {
            return invalid("message too large to APPEND (32 MiB cap)");
        }
        if let Some(date) = internal_date {
            if date
                .chars()
                .any(|c| !(c.is_ascii_alphanumeric() || " :+-".contains(c)))
            {
                return invalid("bad APPEND internal date");
            }
        }
        self.tag += 1;
        let tag = format!("a{:03}", self.tag);
        let mut cmd = format!("{tag} APPEND {}", imap_quote(folder)?);
        let flag_list = flags_to_imap(flags);
        if flag_list != "()" {
            cmd.push_str(&format!(" {flag_list}"));
        }
        if let Some(date) = internal_date {
            cmd.push_str(&format!(" \"{date}\""));
        }
        cmd.push_str(&format!(" {{{}}}", raw.len()));
        self.conn.write_line(&cmd)?;
        // Wait for the continuation request (untagged lines may
        // precede it).
        loop {
            let line = self.read_line()?;
            if line.text.starts_with('+') {
                break;
            }
            if let Some(rest) = line.text.strip_prefix(&format!("{tag} ")) {
                return Err(MailError::Server(scrub(rest, None)));
            }
            if line.text.to_ascii_uppercase().starts_with("* BYE") {
                self.state = ConnectionState::Disconnected;
                return Err(MailError::Server(scrub(&line.text, None)));
            }
        }
        self.conn.write_all(raw)?;
        self.conn.write_all(b"\r\n")?;
        loop {
            let line = self.read_line()?;
            if let Some(rest) = line.text.strip_prefix(&format!("{tag} ")) {
                let upper = rest.to_ascii_uppercase();
                if upper.starts_with("OK") {
                    return Ok(parse_appenduid(&line.text));
                }
                if upper.starts_with("NO") || upper.starts_with("BAD") {
                    return Err(MailError::Server(scrub(rest, None)));
                }
                return proto(format!(
                    "unexpected APPEND reply: {}",
                    scrub(&line.text, None)
                ));
            }
            if line.text.to_ascii_uppercase().starts_with("* BYE") {
                self.state = ConnectionState::Disconnected;
                return Err(MailError::Server(scrub(&line.text, None)));
            }
        }
    }

    /// Whether the server advertised IDLE (RFC 2177).
    pub fn supports_idle(&self) -> bool {
        self.has_cap("IDLE")
    }

    /// Enter IDLE on the selected folder. Pair with
    /// [`ImapClient::idle_poll`] and [`ImapClient::idle_done`];
    /// re-issue at least every 25 minutes (servers may drop
    /// idle connections after 30).
    pub fn idle_start(&mut self) -> MailResult<()> {
        if self.idle_tag.is_some() {
            return proto("already in IDLE");
        }
        if self.selected.is_none() {
            return proto("IDLE requires a selected folder");
        }
        if !self.capabilities.is_empty() && !self.has_cap("IDLE") {
            return Err(MailError::Unsupported(
                "server does not advertise IDLE; fall back to polling".into(),
            ));
        }
        self.tag += 1;
        let tag = format!("a{:03}", self.tag);
        self.conn.write_line(&format!("{tag} IDLE"))?;
        loop {
            let line = self.read_line()?;
            if line.text.starts_with('+') {
                self.idle_tag = Some(tag);
                return Ok(());
            }
            if let Some(rest) = line.text.strip_prefix(&format!("{tag} ")) {
                return Err(MailError::Server(scrub(rest, None)));
            }
            // Untagged updates before continuation are dropped
            // here; the caller resyncs after IDLE anyway.
        }
    }

    /// Wait up to `timeout` for one untagged IDLE update.
    /// `IdleEvent::Timeout` means nothing arrived; the IDLE
    /// session stays open.
    pub fn idle_poll(&mut self, timeout: Duration) -> MailResult<IdleEvent> {
        if self.idle_tag.is_none() {
            return proto("not in IDLE");
        }
        self.conn.t.set_read_timeout(Some(timeout))?;
        let result = self.read_line();
        let _ = self.conn.t.set_read_timeout(Some(IO_TIMEOUT));
        match result {
            Ok(line) => Ok(parse_idle_event(&line.text)),
            Err(MailError::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(IdleEvent::Timeout)
            }
            Err(e) => {
                self.idle_tag = None;
                Err(e)
            }
        }
    }

    /// Leave IDLE (sends DONE) and collect any final updates.
    pub fn idle_done(&mut self) -> MailResult<Vec<IdleEvent>> {
        let Some(tag) = self.idle_tag.take() else {
            return proto("not in IDLE");
        };
        self.conn.write_line("DONE")?;
        let mut events = Vec::new();
        loop {
            let line = self.read_line()?;
            if let Some(rest) = line.text.strip_prefix(&format!("{tag} ")) {
                let upper = rest.to_ascii_uppercase();
                if upper.starts_with("OK") {
                    return Ok(events);
                }
                return Err(MailError::Server(scrub(rest, None)));
            }
            events.push(parse_idle_event(&line.text));
            if events.len() > 10_000 {
                return proto("too many IDLE updates");
            }
        }
    }

    /// Convenience: IDLE until the first real update or
    /// `timeout`, then DONE. Returns the updates seen (empty on
    /// timeout). This is the push-notification primitive the
    /// wiring layer loops on.
    pub fn idle_wait(&mut self, timeout: Duration) -> MailResult<Vec<IdleEvent>> {
        self.idle_start()?;
        let deadline = std::time::Instant::now() + timeout;
        let mut events = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match self.idle_poll(remaining) {
                Ok(IdleEvent::Timeout) => break,
                Ok(event) => {
                    let bye = matches!(event, IdleEvent::Bye(_));
                    events.push(event);
                    if bye {
                        self.idle_tag = None;
                        return Ok(events);
                    }
                    break;
                }
                Err(e) => {
                    let _ = self.idle_done();
                    return Err(e);
                }
            }
        }
        events.extend(self.idle_done()?);
        Ok(events)
    }

    /// SASL XOAUTH2 (Google/Microsoft OAuth2 bearer tokens).
    /// Encrypted transports only; the token is scrubbed from
    /// every error, including the server's JSON error challenge.
    pub fn authenticate_xoauth2(
        &mut self,
        username: &str,
        access_token: &Secret,
    ) -> MailResult<()> {
        check_no_injection("username", username)?;
        if username.is_empty() || access_token.is_empty() {
            return invalid("username and access token are required");
        }
        if !self.is_encrypted() {
            return Err(MailError::InsecureTransport(
                "XOAUTH2 requires implicit TLS or STARTTLS",
            ));
        }
        if !self.capabilities.is_empty()
            && !self.has_cap("AUTH=XOAUTH2")
            && !self.has_cap("XOAUTH2")
        {
            return Err(MailError::AuthFailed(
                "server does not advertise AUTH=XOAUTH2".into(),
            ));
        }
        self.state = ConnectionState::Authenticating;
        self.tag += 1;
        let tag = format!("a{:03}", self.tag);
        let initial = crate::oauth::xoauth2_initial_response(username, access_token.expose());
        self.conn
            .write_line(&format!("{tag} AUTHENTICATE XOAUTH2 {initial}"))?;
        loop {
            let line = self.read_line()?;
            if line.text.starts_with('+') {
                // Error challenge (base64 JSON): answer empty to
                // receive the tagged NO, per the XOAUTH2 spec.
                self.conn.write_line("")?;
                continue;
            }
            if let Some(rest) = line.text.strip_prefix(&format!("{tag} ")) {
                let upper = rest.to_ascii_uppercase();
                if upper.starts_with("OK") {
                    self.state = ConnectionState::Connected;
                    let caps = parse_capability_bracket(&line.text);
                    if !caps.is_empty() {
                        self.capabilities = caps;
                    }
                    let _ = self.capability();
                    return Ok(());
                }
                self.state = ConnectionState::Failed("sign-in refused".into());
                return Err(MailError::AuthFailed(scrub(rest, Some(access_token))));
            }
            if line.text.to_ascii_uppercase().starts_with("* BYE") {
                self.state = ConnectionState::Disconnected;
                return Err(MailError::AuthFailed(scrub(&line.text, Some(access_token))));
            }
        }
    }

    pub fn noop(&mut self) -> MailResult<()> {
        self.command("NOOP", None).map(|_| ())
    }

    pub fn logout(&mut self) -> MailResult<()> {
        // Server replies * BYE then tagged OK; tolerate either.
        self.tag += 1;
        let tag = format!("a{:03}", self.tag);
        let _ = self.conn.write_line(&format!("{tag} LOGOUT"));
        for _ in 0..4 {
            match self.read_line() {
                Ok(line) if line.text.starts_with(&format!("{tag} ")) => break,
                Ok(_) => continue,
                Err(_) => break,
            }
        }
        self.state = ConnectionState::Disconnected;
        self.selected = None;
        Ok(())
    }
}

fn trailing_literal_len(line: &str) -> Option<usize> {
    let line = line.trim_end();
    if !line.ends_with('}') {
        return None;
    }
    let open = line.rfind('{')?;
    let inner = &line[open + 1..line.len() - 1];
    let inner = inner.strip_suffix('+').unwrap_or(inner);
    if inner.is_empty() || !inner.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    inner.parse::<usize>().ok()
}

fn parse_capability_bracket(text: &str) -> Vec<String> {
    let upper = text.to_ascii_uppercase();
    let Some(i) = upper.find("[CAPABILITY") else {
        return Vec::new();
    };
    let rest = &text[i + 11..];
    let end = rest.find(']').unwrap_or(rest.len());
    rest[..end]
        .split_whitespace()
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn nth_number(text: &str) -> Option<u64> {
    text.split_whitespace().find_map(|w| w.parse::<u64>().ok())
}

fn bracket_number(text: &str, key: &str) -> Option<u64> {
    let upper = text.to_ascii_uppercase();
    let i = upper.find(key)? + key.len();
    text[i..]
        .split(|c: char| !c.is_ascii_digit())
        .find(|s| !s.is_empty())
        .and_then(|s| s.parse::<u64>().ok())
}

fn folder_kind(name: &str, attributes: &[String]) -> FolderKind {
    for attr in attributes {
        match attr.to_ascii_lowercase().as_str() {
            "\\sent" => return FolderKind::Sent,
            "\\drafts" => return FolderKind::Drafts,
            "\\trash" => return FolderKind::Trash,
            "\\junk" => return FolderKind::Spam,
            "\\archive" | "\\all" => return FolderKind::Archive,
            "\\inbox" => return FolderKind::Inbox,
            _ => {}
        }
    }
    let leaf = name.rsplit(['/', '.']).next().unwrap_or(name);
    match leaf.to_ascii_lowercase().as_str() {
        "inbox" => FolderKind::Inbox,
        "sent" | "sent items" | "sent mail" => FolderKind::Sent,
        "drafts" | "draft" => FolderKind::Drafts,
        "trash" | "deleted" | "deleted items" => FolderKind::Trash,
        "spam" | "junk" | "junk e-mail" => FolderKind::Spam,
        "archive" | "all mail" => FolderKind::Archive,
        _ => FolderKind::Custom,
    }
}

fn parse_list_line(text: &str) -> Option<RemoteFolder> {
    // * LIST (\HasNoChildren \Sent) "/" "Sent"
    let upper = text.to_ascii_uppercase();
    let start = upper.find("* LIST ")? + 7;
    let rest = text[start..].trim_start();
    let rest = rest.strip_prefix('(')?;
    let close = rest.find(')')?;
    let attributes: Vec<String> = rest[..close]
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let mut rest = rest[close + 1..].trim_start();
    let delimiter = if let Some(r) = rest.strip_prefix("NIL") {
        rest = r.trim_start();
        None
    } else if rest.starts_with('"') {
        let (delim, r) = parse_quoted(rest)?;
        rest = r.trim_start();
        Some(delim)
    } else {
        return None;
    };
    let name = if rest.starts_with('"') {
        parse_quoted(rest)?.0
    } else {
        rest.trim().to_string()
    };
    if name.is_empty() {
        return None;
    }
    let kind = folder_kind(&name, &attributes);
    Some(RemoteFolder {
        name,
        delimiter,
        attributes,
        kind,
    })
}

fn parse_fetch_line(line: ImapLine) -> Option<RemoteMessage> {
    // * 3 FETCH (UID 42 FLAGS (\Seen) RFC822.SIZE 123 BODY[...] {n}\u{1}0\u{1})
    let upper = line.text.to_ascii_uppercase();
    if !upper.contains(" FETCH (") && !upper.contains(" FETCH(") {
        // STORE replies use the same shape; anything else is not a
        // message record.
        return None;
    }
    let seq = nth_number(&line.text).unwrap_or(0) as u32;
    let uid = {
        let mut found = None;
        let words: Vec<&str> = line.text.split_whitespace().collect();
        for pair in words.windows(2) {
            if pair[0].trim_start_matches('(').eq_ignore_ascii_case("UID") {
                found = pair[1]
                    .trim_matches(|c: char| !c.is_ascii_digit())
                    .parse::<u64>()
                    .ok();
            }
        }
        found
    };
    let flags = match (upper.find("FLAGS ("), line.text.find(')')) {
        (Some(i), _) => {
            let rest = &line.text[i + 7..];
            let end = rest.find(')').unwrap_or(rest.len());
            parse_imap_flags(&rest[..end])
        }
        _ => Flags::default(),
    };
    let size_bytes = bracket_number(&line.text, "RFC822.SIZE");
    let internal_date = upper.find("INTERNALDATE ").and_then(|i| {
        let rest = line.text[i + 13..].trim_start();
        parse_quoted(rest).map(|(v, _)| v)
    });
    let raw = line.literals.into_iter().next().unwrap_or_default();
    let raw_text = String::from_utf8_lossy(&raw).into_owned();
    // Header-only literals have no blank line; give the MIME
    // parser one so headers and (empty) body split correctly.
    let to_parse = if raw_text.contains("\n\n") || raw_text.contains("\r\n\r\n") {
        raw_text
    } else {
        format!("{raw_text}\r\n\r\n")
    };
    Some(RemoteMessage {
        seq,
        uid,
        flags,
        size_bytes,
        internal_date,
        parsed: parse_mime_message(&to_parse),
        raw,
    })
}

// ---------------------------------------------------------------- outgoing message

#[derive(Clone, Debug, PartialEq)]
pub struct OutgoingMessage {
    pub from: Address,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    pub body: String,
    pub in_reply_to: Option<String>,
    pub message_id: Option<String>,
    pub date_unix: i64,
}

fn encode_header_text(value: &str) -> String {
    if value.is_ascii() {
        value.to_string()
    } else {
        format!("=?UTF-8?B?{}?=", base64_encode(value.as_bytes()))
    }
}

fn format_address_header(addr: &Address) -> MailResult<String> {
    check_no_injection("address", &addr.email)?;
    if !is_valid_email(&addr.email) {
        return invalid(format!("invalid email address {:?}", addr.email));
    }
    match &addr.name {
        Some(name) if !name.trim().is_empty() => {
            check_no_injection("display name", name)?;
            Ok(format!(
                "{} <{}>",
                encode_header_text(name.trim()),
                addr.email
            ))
        }
        _ => Ok(addr.email.clone()),
    }
}

pub fn format_rfc2822_date(unix: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{}, {:02} {} {} {:02}:{:02}:{:02} +0000",
        DAYS[days.rem_euclid(7) as usize],
        d,
        MONTHS[(m - 1) as usize],
        y,
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

impl OutgoingMessage {
    pub fn from_draft(draft: &ComposeDraft, from: Address, now_unix: i64) -> OutgoingMessage {
        let parse = |list: &[String]| {
            list.iter()
                .flat_map(|t| crate::parse_address_list(t))
                .collect::<Vec<_>>()
        };
        OutgoingMessage {
            from,
            to: parse(&draft.to),
            cc: parse(&draft.cc),
            bcc: parse(&draft.bcc),
            subject: draft.subject.clone(),
            body: draft.body.clone(),
            in_reply_to: draft.in_reply_to.clone(),
            message_id: None,
            date_unix: now_unix,
        }
    }

    /// Envelope recipients (To+Cc+Bcc), de-duplicated.
    pub fn recipients(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for addr in self.to.iter().chain(&self.cc).chain(&self.bcc) {
            if !out.iter().any(|e| e.eq_ignore_ascii_case(&addr.email)) {
                out.push(addr.email.clone());
            }
        }
        out
    }

    /// Build the RFC 5322 message. Bcc is envelope-only and never
    /// written into the headers; CR/LF in any header field is an
    /// error, not silently stripped.
    pub fn build_raw(&self) -> MailResult<String> {
        check_no_injection("subject", &self.subject)?;
        if self.to.is_empty() && self.cc.is_empty() && self.bcc.is_empty() {
            return invalid("message has no recipients");
        }
        let mut out = String::new();
        out.push_str(&format!("From: {}\r\n", format_address_header(&self.from)?));
        let join = |list: &[Address]| -> MailResult<String> {
            list.iter()
                .map(format_address_header)
                .collect::<MailResult<Vec<_>>>()
                .map(|v| v.join(", "))
        };
        if !self.to.is_empty() {
            out.push_str(&format!("To: {}\r\n", join(&self.to)?));
        }
        if !self.cc.is_empty() {
            out.push_str(&format!("Cc: {}\r\n", join(&self.cc)?));
        }
        out.push_str(&format!(
            "Subject: {}\r\n",
            encode_header_text(self.subject.trim())
        ));
        out.push_str(&format!(
            "Date: {}\r\n",
            format_rfc2822_date(self.date_unix)
        ));
        if let Some(mid) = &self.message_id {
            check_no_injection("Message-ID", mid)?;
            out.push_str(&format!(
                "Message-ID: <{}>\r\n",
                mid.trim_matches(['<', '>'])
            ));
        }
        if let Some(irt) = &self.in_reply_to {
            check_no_injection("In-Reply-To", irt)?;
            out.push_str(&format!(
                "In-Reply-To: <{}>\r\n",
                irt.trim_matches(['<', '>'])
            ));
        }
        out.push_str("MIME-Version: 1.0\r\n");
        out.push_str("Content-Type: text/plain; charset=utf-8\r\n");
        out.push_str("Content-Transfer-Encoding: 8bit\r\n");
        out.push_str("\r\n");
        let body = self.body.replace("\r\n", "\n").replace('\r', "\n");
        out.push_str(&body.replace('\n', "\r\n"));
        if !out.ends_with("\r\n") {
            out.push_str("\r\n");
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------- SMTP

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmtpReceipt {
    pub accepted: Vec<String>,
    pub rejected: Vec<(String, String)>,
    /// Server's final 250 text (usually carries a queue id).
    pub server_reply: String,
}

struct SmtpReply {
    code: u16,
    lines: Vec<String>,
}

pub struct SmtpClient<T: Transport> {
    conn: Conn<T>,
    state: ConnectionState,
    extensions: Vec<String>,
    ehlo_domain: String,
}

impl SmtpClient<RealTransport> {
    pub fn connect(config: &ServerConfig, ehlo_domain: &str) -> MailResult<Self> {
        let transport = connect_transport(config)?;
        let mut client = SmtpClient::new(transport, ehlo_domain)?;
        if config.tls == TlsMode::StartTls {
            client.start_tls(&config.host)?;
        }
        Ok(client)
    }
}

impl<T: Transport> SmtpClient<T> {
    pub fn new(transport: T, ehlo_domain: &str) -> MailResult<Self> {
        check_no_injection("EHLO domain", ehlo_domain)?;
        if ehlo_domain.is_empty() || ehlo_domain.contains(char::is_whitespace) {
            return invalid(format!("bad EHLO domain {ehlo_domain:?}"));
        }
        let mut client = SmtpClient {
            conn: Conn::new(transport),
            state: ConnectionState::Connecting,
            extensions: Vec::new(),
            ehlo_domain: ehlo_domain.to_string(),
        };
        let greeting = client.read_reply()?;
        if greeting.code != 220 {
            client.state = ConnectionState::Failed("server refused connection".into());
            return Err(MailError::Server(scrub(&greeting.lines.join(" "), None)));
        }
        client.ehlo()?;
        client.state = ConnectionState::Disconnected;
        Ok(client)
    }

    pub fn state(&self) -> &ConnectionState {
        &self.state
    }
    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }
    pub fn is_encrypted(&self) -> bool {
        self.conn.t.is_encrypted()
    }
    fn has_ext(&self, name: &str) -> bool {
        self.extensions
            .iter()
            .any(|e| e.split_whitespace().next() == Some(name))
    }
    fn auth_mechanisms(&self) -> Vec<String> {
        self.extensions
            .iter()
            .find(|e| e.starts_with("AUTH "))
            .map(|e| e[5..].split_whitespace().map(str::to_string).collect())
            .unwrap_or_default()
    }

    fn read_reply(&mut self) -> MailResult<SmtpReply> {
        let mut lines = Vec::new();
        loop {
            let raw = self.conn.read_line()?;
            let line = String::from_utf8_lossy(&raw).into_owned();
            if line.len() < 3 || !line[..3].chars().all(|c| c.is_ascii_digit()) {
                return proto(format!("malformed SMTP reply: {}", scrub(&line, None)));
            }
            let code: u16 = line[..3].parse().unwrap();
            let sep = line.as_bytes().get(3).copied();
            lines.push(line[4.min(line.len())..].to_string());
            if lines.len() > 64 {
                return proto("SMTP reply exceeds 64 lines");
            }
            match sep {
                Some(b'-') => continue,
                Some(b' ') | None => return Ok(SmtpReply { code, lines }),
                _ => return proto("malformed SMTP reply separator"),
            }
        }
    }

    fn expect(
        &mut self,
        codes: &[u16],
        what: &str,
        secret: Option<&Secret>,
    ) -> MailResult<SmtpReply> {
        let reply = self.read_reply()?;
        if codes.contains(&reply.code) {
            Ok(reply)
        } else if reply.code == 535 || reply.code == 530 {
            Err(MailError::AuthFailed(scrub(
                &format!("{} {}", reply.code, reply.lines.join(" ")),
                secret,
            )))
        } else {
            Err(MailError::Server(scrub(
                &format!("{what}: {} {}", reply.code, reply.lines.join(" ")),
                secret,
            )))
        }
    }

    fn ehlo(&mut self) -> MailResult<()> {
        self.conn
            .write_line(&format!("EHLO {}", self.ehlo_domain))?;
        let reply = self.read_reply()?;
        if reply.code != 250 {
            // Pre-ESMTP server: HELO, no extensions (so no AUTH,
            // no STARTTLS — credential sending will refuse).
            self.conn
                .write_line(&format!("HELO {}", self.ehlo_domain))?;
            self.expect(&[250], "HELO", None)?;
            self.extensions.clear();
            return Ok(());
        }
        // First line is the server greeting/domain; the rest are
        // extensions. Some servers put extensions on every line.
        self.extensions = reply
            .lines
            .iter()
            .skip(1)
            .map(|l| l.trim().to_ascii_uppercase())
            .filter(|l| !l.is_empty())
            .collect();
        Ok(())
    }

    pub fn start_tls(&mut self, host: &str) -> MailResult<()> {
        if self.is_encrypted() {
            return Ok(());
        }
        if !self.has_ext("STARTTLS") {
            return Err(MailError::InsecureTransport(
                "server does not offer STARTTLS and plaintext AUTH is refused",
            ));
        }
        self.state = ConnectionState::TlsHandshaking;
        self.conn.write_line("STARTTLS")?;
        self.expect(&[220], "STARTTLS", None)?;
        self.conn.upgrade_tls(host)?;
        self.extensions.clear();
        self.ehlo()?;
        self.state = ConnectionState::Disconnected;
        Ok(())
    }

    /// AUTH PLAIN preferred, AUTH LOGIN fallback. Encrypted only.
    pub fn authenticate(&mut self, username: &str, secret: &Secret) -> MailResult<()> {
        check_no_injection("username", username)?;
        if username.is_empty() || secret.is_empty() {
            return invalid("username and password are required");
        }
        if !self.is_encrypted() {
            return Err(MailError::InsecureTransport(
                "SMTP AUTH requires implicit TLS or STARTTLS",
            ));
        }
        let mechs = self.auth_mechanisms();
        self.state = ConnectionState::Authenticating;
        let result = if mechs.iter().any(|m| m == "PLAIN") {
            let token = base64_encode(format!("\0{}\0{}", username, secret.expose()).as_bytes());
            self.conn.write_line(&format!("AUTH PLAIN {token}"))?;
            self.expect(&[235], "AUTH PLAIN", Some(secret))
        } else if mechs.iter().any(|m| m == "LOGIN") {
            self.conn.write_line("AUTH LOGIN")?;
            self.expect(&[334], "AUTH LOGIN", Some(secret))?;
            self.conn.write_line(&base64_encode(username.as_bytes()))?;
            self.expect(&[334], "AUTH LOGIN username", Some(secret))?;
            self.conn
                .write_line(&base64_encode(secret.expose().as_bytes()))?;
            self.expect(&[235], "AUTH LOGIN password", Some(secret))
        } else {
            Err(MailError::AuthFailed(
                "server offers no supported AUTH mechanism (PLAIN/LOGIN)".into(),
            ))
        };
        match result {
            Ok(_) => {
                self.state = ConnectionState::Connected;
                Ok(())
            }
            Err(e) => {
                self.state = ConnectionState::Failed("sign-in refused".into());
                Err(e)
            }
        }
    }

    /// AUTH XOAUTH2 with an OAuth2 access token. Encrypted only;
    /// a 334 error challenge is answered empty per spec.
    pub fn authenticate_xoauth2(
        &mut self,
        username: &str,
        access_token: &Secret,
    ) -> MailResult<()> {
        check_no_injection("username", username)?;
        if username.is_empty() || access_token.is_empty() {
            return invalid("username and access token are required");
        }
        if !self.is_encrypted() {
            return Err(MailError::InsecureTransport(
                "SMTP XOAUTH2 requires implicit TLS or STARTTLS",
            ));
        }
        let mechs = self.auth_mechanisms();
        if !mechs.is_empty() && !mechs.iter().any(|m| m == "XOAUTH2") {
            return Err(MailError::AuthFailed(
                "server does not advertise AUTH XOAUTH2".into(),
            ));
        }
        self.state = ConnectionState::Authenticating;
        let initial = crate::oauth::xoauth2_initial_response(username, access_token.expose());
        let result = (|| -> MailResult<SmtpReply> {
            self.conn.write_line(&format!("AUTH XOAUTH2 {initial}"))?;
            let reply = self.read_reply()?;
            if reply.code == 334 {
                self.conn.write_line("")?;
                return self.expect(&[235], "AUTH XOAUTH2", Some(access_token));
            }
            if reply.code == 235 {
                return Ok(reply);
            }
            Err(MailError::AuthFailed(scrub(
                &format!("{} {}", reply.code, reply.lines.join(" ")),
                Some(access_token),
            )))
        })();
        match result {
            Ok(_) => {
                self.state = ConnectionState::Connected;
                Ok(())
            }
            Err(e) => {
                self.state = ConnectionState::Failed("sign-in refused".into());
                Err(e)
            }
        }
    }

    /// Submit one message: MAIL FROM, RCPT TO per recipient
    /// (partial rejection is reported, not hidden), DATA with
    /// dot-stuffing.
    pub fn send(
        &mut self,
        envelope_from: &str,
        recipients: &[String],
        raw_message: &str,
    ) -> MailResult<SmtpReceipt> {
        check_no_injection("envelope sender", envelope_from)?;
        if !is_valid_email(envelope_from) {
            return invalid(format!("invalid envelope sender {envelope_from:?}"));
        }
        if recipients.is_empty() {
            return invalid("no envelope recipients");
        }
        for rcpt in recipients {
            check_no_injection("recipient", rcpt)?;
            if !is_valid_email(rcpt) {
                return invalid(format!("invalid recipient {rcpt:?}"));
            }
        }
        self.conn
            .write_line(&format!("MAIL FROM:<{envelope_from}>"))?;
        self.expect(&[250], "MAIL FROM", None)?;
        let mut accepted = Vec::new();
        let mut rejected = Vec::new();
        for rcpt in recipients {
            self.conn.write_line(&format!("RCPT TO:<{rcpt}>"))?;
            let reply = self.read_reply()?;
            if reply.code == 250 || reply.code == 251 {
                accepted.push(rcpt.clone());
            } else {
                rejected.push((
                    rcpt.clone(),
                    scrub(&format!("{} {}", reply.code, reply.lines.join(" ")), None),
                ));
            }
        }
        if accepted.is_empty() {
            let _ = self.conn.write_line("RSET");
            let _ = self.read_reply();
            return Err(MailError::Server(format!(
                "all recipients rejected: {}",
                rejected
                    .iter()
                    .map(|(r, why)| format!("{r} ({why})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        self.conn.write_line("DATA")?;
        self.expect(&[354], "DATA", None)?;
        let normalized = raw_message.replace("\r\n", "\n").replace('\r', "\n");
        let mut payload = String::new();
        for line in normalized.split('\n') {
            if line.starts_with('.') {
                payload.push('.');
            }
            payload.push_str(line);
            payload.push_str("\r\n");
        }
        // split() leaves a trailing empty piece when raw ends with
        // a newline, which already produced the final CRLF above.
        payload.push_str(".\r\n");
        self.conn.write_all(payload.as_bytes())?;
        let reply = self.expect(&[250], "message body", None)?;
        Ok(SmtpReceipt {
            accepted,
            rejected,
            server_reply: scrub(&reply.lines.join(" "), None),
        })
    }

    pub fn send_outgoing(&mut self, msg: &OutgoingMessage) -> MailResult<SmtpReceipt> {
        let raw = msg.build_raw()?;
        self.send(&msg.from.email, &msg.recipients(), &raw)
    }

    pub fn quit(&mut self) {
        let _ = self.conn.write_line("QUIT");
        let _ = self.read_reply();
        self.state = ConnectionState::Disconnected;
    }
}

fn ehlo_domain_for(email: &str) -> String {
    email
        .rsplit('@')
        .next()
        .filter(|d| {
            !d.is_empty()
                && d.contains('.')
                && d.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        })
        .unwrap_or("crabby.local")
        .to_string()
}

// ---------------------------------------------------------------- offline queue

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueState {
    Queued,
    Sending,
    /// Gave up after max attempts; retained for manual retry.
    Failed,
    Sent,
}

impl QueueState {
    pub fn label(self) -> &'static str {
        match self {
            QueueState::Queued => "Queued in Outbox - will send when connected",
            QueueState::Sending => "Sending...",
            QueueState::Failed => "Sending failed - kept in Outbox for retry",
            QueueState::Sent => "Sent",
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            QueueState::Queued => "queued",
            QueueState::Sending => "sending",
            QueueState::Failed => "failed",
            QueueState::Sent => "sent",
        }
    }
    pub fn from_str(s: &str) -> Option<QueueState> {
        match s {
            "queued" => Some(QueueState::Queued),
            // A crash mid-send must not strand mail in Sending.
            "sending" => Some(QueueState::Queued),
            "failed" => Some(QueueState::Failed),
            "sent" => Some(QueueState::Sent),
            _ => None,
        }
    }
}

pub const MAX_QUEUE_ATTEMPTS: u32 = 8;

/// One persisted outbox entry: envelope + raw message only.
/// Deliberately no credential field of any kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedMessage {
    pub id: String,
    pub account_id: String,
    pub draft_id: String,
    pub envelope_from: String,
    pub recipients: Vec<String>,
    pub raw_message: String,
    pub queued_unix: i64,
    pub attempts: u32,
    pub next_attempt_unix: i64,
    pub state: QueueState,
    pub last_error: Option<String>,
}

impl QueuedMessage {
    pub fn new(
        id: &str,
        account_id: &str,
        draft_id: &str,
        msg: &OutgoingMessage,
        now_unix: i64,
    ) -> MailResult<QueuedMessage> {
        Ok(QueuedMessage {
            id: id.to_string(),
            account_id: account_id.to_string(),
            draft_id: draft_id.to_string(),
            envelope_from: msg.from.email.clone(),
            recipients: msg.recipients(),
            raw_message: msg.build_raw()?,
            queued_unix: now_unix,
            attempts: 0,
            next_attempt_unix: now_unix,
            state: QueueState::Queued,
            last_error: None,
        })
    }

    pub fn is_due(&self, now_unix: i64) -> bool {
        self.state == QueueState::Queued && self.next_attempt_unix <= now_unix
    }

    /// Exponential backoff: 30s, 60s, ... capped at 1h.
    pub fn backoff_secs(attempts: u32) -> i64 {
        let shift = attempts.saturating_sub(1).min(7);
        (30i64 << shift).min(3600)
    }

    fn record_failure(&mut self, now_unix: i64, error: &MailError) {
        self.attempts += 1;
        self.last_error = Some(scrub(&error.to_string(), None));
        if self.attempts >= MAX_QUEUE_ATTEMPTS {
            self.state = QueueState::Failed;
        } else {
            self.state = QueueState::Queued;
            self.next_attempt_unix = now_unix + Self::backoff_secs(self.attempts);
        }
    }

    /// Manual retry of a failed entry.
    pub fn requeue(&mut self, now_unix: i64) {
        self.attempts = 0;
        self.state = QueueState::Queued;
        self.next_attempt_unix = now_unix;
        self.last_error = None;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrainReport {
    pub sent_ids: Vec<String>,
    pub failed_ids: Vec<String>,
    pub deferred: usize,
}

/// Attempt every due queue entry through `send`. Sent entries are
/// removed; failures stay with backoff. The caller persists the
/// store before/after so a crash cannot lose or duplicate mail
/// silently (at-least-once: a crash after server 250 but before
/// persist can re-send, which is the safe direction for mail).
pub fn drain_queue<F>(
    queue: &mut Vec<QueuedMessage>,
    account_id: &str,
    now_unix: i64,
    mut send: F,
) -> DrainReport
where
    F: FnMut(&QueuedMessage) -> MailResult<SmtpReceipt>,
{
    let mut report = DrainReport::default();
    let mut i = 0;
    while i < queue.len() {
        if queue[i].account_id != account_id {
            i += 1;
            continue;
        }
        if !queue[i].is_due(now_unix) {
            if queue[i].state == QueueState::Queued {
                report.deferred += 1;
            }
            i += 1;
            continue;
        }
        queue[i].state = QueueState::Sending;
        match send(&queue[i].clone()) {
            Ok(_) => {
                report.sent_ids.push(queue[i].id.clone());
                queue.remove(i);
            }
            Err(e) => {
                queue[i].record_failure(now_unix, &e);
                report.failed_ids.push(queue[i].id.clone());
                i += 1;
            }
        }
    }
    report
}

// ---------------------------------------------------------------- store integration

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub folders_seen: usize,
    pub folders_created: usize,
    /// Folders actually SELECTed and imported from.
    pub folders_synced: usize,
    /// Per-folder failures (secret-scrubbed); other folders
    /// still sync. Login/LIST failures remain fatal.
    pub folder_errors: Vec<String>,
    pub inbox_exists: u32,
    pub imported: usize,
    pub already_present: usize,
    pub uid_validity: Option<u64>,
}

/// Log in over an already-connected IMAP client, mirror the
/// folder list, and import the newest `limit` messages (full
/// body) from every remote folder except a remote Outbox,
/// de-duplicated per folder by UIDVALIDITY+UID label and by
/// Message-ID. Existing messages get their flags refreshed. A
/// folder that fails to SELECT/SEARCH/fetch is recorded in
/// `folder_errors` and skipped; login and LIST failures are
/// fatal for the cycle.
pub fn sync_with_client<T: Transport>(
    store: &mut MailStore,
    account_id: &str,
    client: &mut ImapClient<T>,
    secret: &Secret,
    now_unix: i64,
    limit: usize,
) -> MailResult<SyncReport> {
    let account = store
        .account(account_id)
        .cloned()
        .ok_or_else(|| MailError::UnknownAccount(account_id.to_string()))?;
    let config = account.imap.clone().ok_or(MailError::NotConfigured(
        "no IMAP server configured for this account",
    ))?;
    let mut report = SyncReport::default();
    let result = (|| -> MailResult<()> {
        client.login(&config.username, secret)?;
        let mut remote_folders = client.list_folders()?;
        report.folders_seen = remote_folders.len();
        for remote in &remote_folders {
            let exists = store
                .account_folders(account_id)
                .iter()
                .any(|f| f.name.eq_ignore_ascii_case(&remote.name));
            let system_exists = remote.kind != FolderKind::Custom
                && store.system_folder(account_id, remote.kind).is_some();
            if !exists && !system_exists {
                if store
                    .add_custom_folder(account_id, &remote.name, None)
                    .is_ok()
                {
                    report.folders_created += 1;
                }
            }
        }
        if !remote_folders.iter().any(|f| f.kind == FolderKind::Inbox) {
            remote_folders.insert(
                0,
                RemoteFolder {
                    name: "INBOX".to_string(),
                    delimiter: None,
                    attributes: Vec::new(),
                    kind: FolderKind::Inbox,
                },
            );
        }
        // Inbox first so a partial failure still lands new mail.
        remote_folders.sort_by_key(|f| if f.kind == FolderKind::Inbox { 0 } else { 1 });
        for remote in &remote_folders {
            if remote.kind == FolderKind::Outbox {
                continue;
            }
            let local_id = if remote.kind != FolderKind::Custom {
                store
                    .system_folder(account_id, remote.kind)
                    .map(|f| f.id.clone())
            } else {
                store
                    .account_folders(account_id)
                    .iter()
                    .find(|f| f.name.eq_ignore_ascii_case(&remote.name))
                    .map(|f| f.id.clone())
            };
            let Some(local_id) = local_id else {
                report
                    .folder_errors
                    .push(format!("{}: no local folder", remote.name));
                continue;
            };
            match sync_one_folder(
                store,
                account_id,
                client,
                remote,
                &local_id,
                now_unix,
                limit,
                &mut report,
            ) {
                Ok(()) => report.folders_synced += 1,
                Err(e) => report.folder_errors.push(format!(
                    "{}: {}",
                    remote.name,
                    scrub(&e.to_string(), Some(secret))
                )),
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            if let Some(acc) = store.accounts.iter_mut().find(|a| a.id == account_id) {
                acc.sync_state = SyncState::Connected;
            }
            Ok(report)
        }
        Err(e) => {
            if let Some(acc) = store.accounts.iter_mut().find(|a| a.id == account_id) {
                acc.sync_state = match e {
                    MailError::Io(_) => SyncState::Offline,
                    _ => SyncState::Failed,
                };
            }
            Err(e)
        }
    }
}

/// Import the newest `limit` messages of one selected folder.
#[allow(clippy::too_many_arguments)]
fn sync_one_folder<T: Transport>(
    store: &mut MailStore,
    account_id: &str,
    client: &mut ImapClient<T>,
    remote: &RemoteFolder,
    local_id: &str,
    now_unix: i64,
    limit: usize,
    report: &mut SyncReport,
) -> MailResult<()> {
    let info = client.select(&remote.name)?;
    if remote.kind == FolderKind::Inbox {
        report.inbox_exists = info.exists;
        report.uid_validity = info.uid_validity;
    }
    let mut uids = client.search(&ImapSearch::default())?;
    uids.sort_unstable();
    let take_from = uids.len().saturating_sub(limit.max(1));
    for uid in &uids[take_from..] {
        // Inbox keeps the legacy label shape so stores synced by
        // the Inbox-only code still de-duplicate.
        let label = if remote.kind == FolderKind::Inbox {
            format!(
                "imap:{}:{}",
                info.uid_validity.map(|v| v.to_string()).unwrap_or_default(),
                uid
            )
        } else {
            format!(
                "imap:{}:{}:{}",
                remote.name.to_ascii_lowercase(),
                info.uid_validity.map(|v| v.to_string()).unwrap_or_default(),
                uid
            )
        };
        let existing = store.messages.iter().position(|m| {
            m.account_id == account_id
                && m.folder_id == local_id
                && m.labels.iter().any(|l| l == &label)
        });
        if let Some(pos) = existing {
            report.already_present += 1;
            // Refresh flags from a cheap header fetch.
            if let Ok(headers) = client.fetch_headers(&uid.to_string()) {
                if let Some(h) = headers.first() {
                    store.messages[pos].flags = h.flags;
                }
            }
            continue;
        }
        let Some(message) = client.fetch_message(*uid)? else {
            continue;
        };
        let mid = message.parsed.message_id.clone();
        if let Some(mid) = &mid {
            if store.messages.iter().any(|m| {
                m.account_id == account_id
                    && m.folder_id == local_id
                    && m.message_id_header.as_deref() == Some(mid.as_str())
            }) {
                report.already_present += 1;
                continue;
            }
        }
        let flags = message.flags;
        let mut msg = message.parsed.into_message(account_id, local_id, now_unix);
        msg.flags = flags;
        msg.labels.push(label);
        store.add_message(msg);
        report.imported += 1;
    }
    Ok(())
}

/// Production IMAP sync: connect (TLS per config), sync, log out.
/// The secret is supplied by the caller from the session/env
/// credential source at connect time and is never stored.
pub fn sync_account(
    store: &mut MailStore,
    account_id: &str,
    secret: &Secret,
    now_unix: i64,
) -> MailResult<SyncReport> {
    let config = store
        .account(account_id)
        .ok_or_else(|| MailError::UnknownAccount(account_id.to_string()))?
        .imap
        .clone()
        .ok_or(MailError::NotConfigured(
            "no IMAP server configured for this account",
        ))?;
    if let Some(acc) = store.accounts.iter_mut().find(|a| a.id == account_id) {
        acc.sync_state = SyncState::Connecting;
    }
    let mut client = match ImapClient::connect(&config) {
        Ok(c) => c,
        Err(e) => {
            if let Some(acc) = store.accounts.iter_mut().find(|a| a.id == account_id) {
                acc.sync_state = match e {
                    MailError::Io(_) => SyncState::Offline,
                    _ => SyncState::Failed,
                };
            }
            return Err(e);
        }
    };
    let result = sync_with_client(store, account_id, &mut client, secret, now_unix, 100);
    let _ = client.logout();
    result
}

/// Drain due outbox entries through an authenticated SMTP
/// client; sent mail moves Outbox -> Sent in the local store.
pub fn send_queued_with_client<T: Transport>(
    store: &mut MailStore,
    account_id: &str,
    client: &mut SmtpClient<T>,
    now_unix: i64,
) -> DrainReport {
    // Collect draft ids of entries that will be attempted so sent
    // ones can be moved after the drain removes them.
    let draft_by_id: std::collections::HashMap<String, String> = store
        .outbox_queue
        .iter()
        .map(|q| (q.id.clone(), q.draft_id.clone()))
        .collect();
    let report = drain_queue(&mut store.outbox_queue, account_id, now_unix, |entry| {
        client.send(&entry.envelope_from, &entry.recipients, &entry.raw_message)
    });
    if let Some(sent_id) = store
        .system_folder(account_id, FolderKind::Sent)
        .map(|f| f.id.clone())
    {
        for sent in &report.sent_ids {
            if let Some(draft_id) = draft_by_id.get(sent) {
                let outbox_msg = format!("outbox-{draft_id}");
                if let Some(msg) = store.messages.iter_mut().find(|m| m.id == outbox_msg) {
                    msg.folder_id = sent_id.clone();
                    msg.flags.read = true;
                }
            }
        }
    }
    report
}

/// Production queued-send: connect + AUTH + drain. When nothing
/// is due this still verifies the connection only if asked via
/// `force_connect`; otherwise it is a no-op offline.
pub fn send_queued(
    store: &mut MailStore,
    account_id: &str,
    secret: &Secret,
    now_unix: i64,
) -> MailResult<DrainReport> {
    let account = store
        .account(account_id)
        .cloned()
        .ok_or_else(|| MailError::UnknownAccount(account_id.to_string()))?;
    let config = account.smtp.clone().ok_or(MailError::NotConfigured(
        "no SMTP server configured for this account",
    ))?;
    if !store
        .outbox_queue
        .iter()
        .any(|q| q.account_id == account_id && q.is_due(now_unix))
    {
        return Ok(DrainReport {
            deferred: store
                .outbox_queue
                .iter()
                .filter(|q| q.account_id == account_id && q.state == QueueState::Queued)
                .count(),
            ..DrainReport::default()
        });
    }
    let mut client = SmtpClient::connect(&config, &ehlo_domain_for(&account.email))?;
    client.authenticate(&config.username, secret)?;
    let report = send_queued_with_client(store, account_id, &mut client, now_unix);
    client.quit();
    Ok(report)
}

/// One-shot SMTP submission of a single message (connect, AUTH,
/// send, QUIT). Compose normally goes through the offline queue
/// instead so mail survives being offline.
pub fn send_message(
    config: &ServerConfig,
    secret: &Secret,
    msg: &OutgoingMessage,
) -> MailResult<SmtpReceipt> {
    let mut client = SmtpClient::connect(config, &ehlo_domain_for(&msg.from.email))?;
    client.authenticate(&config.username, secret)?;
    let receipt = client.send_outgoing(msg);
    client.quit();
    receipt
}

// ---------------------------------------------------------------- mock-server tests
// No real account, host, or credential is used anywhere below:
// servers are loopback sockets scripted in-process, passwords are
// obvious fakes, and the test transport simulates the STARTTLS
// upgrade by flipping its encrypted flag (the real upgrade runs
// the foundation TLS handshake and needs a TLS server fixture).

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread;

    /// Loopback transport; `start_tls` simulates a completed
    /// upgrade so protocol logic can be tested without certs.
    struct MockTransport {
        tcp: TcpStream,
        encrypted: bool,
    }
    impl Read for MockTransport {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.tcp.read(buf)
        }
    }
    impl Write for MockTransport {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.tcp.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.tcp.flush()
        }
    }
    impl Transport for MockTransport {
        fn is_encrypted(&self) -> bool {
            self.encrypted
        }
        fn set_read_timeout(&mut self, timeout: Option<Duration>) -> MailResult<()> {
            self.tcp.set_read_timeout(timeout).map_err(MailError::Io)
        }
        fn start_tls(&mut self, _host: &str) -> MailResult<()> {
            self.encrypted = true;
            Ok(())
        }
    }

    type Transcript = Arc<Mutex<Vec<String>>>;

    /// Spawn a one-connection mock server. `handler` receives the
    /// buffered reader/writer and the shared transcript of every
    /// line the client sent.
    fn mock_server<F>(handler: F) -> (u16, Transcript, thread::JoinHandle<()>)
    where
        F: FnOnce(&mut BufReader<TcpStream>, &mut TcpStream, &Transcript) + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let transcript: Transcript = Arc::new(Mutex::new(Vec::new()));
        let t2 = transcript.clone();
        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            handler(&mut reader, &mut writer, &t2);
        });
        (port, transcript, handle)
    }

    fn send(w: &mut TcpStream, s: &str) {
        w.write_all(s.as_bytes()).unwrap();
        w.flush().unwrap();
    }
    fn recv(r: &mut BufReader<TcpStream>, t: &Transcript) -> String {
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        let line = line.trim_end_matches(['\r', '\n']).to_string();
        t.lock().unwrap().push(line.clone());
        line
    }
    fn tag_of(line: &str) -> &str {
        line.split_whitespace().next().unwrap_or("a000")
    }
    fn connect_mock(port: u16, encrypted: bool) -> MockTransport {
        let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        MockTransport { tcp, encrypted }
    }

    const HEADER_BLOCK: &str = "From: Maya Chen <maya@example.com>\r\n\
        To: demo@crabby.local\r\n\
        Subject: Quarterly report\r\n\
        Date: Tue, 15 Dec 2026 10:00:00 +0000\r\n\
        Message-ID: <msg-42@example.com>\r\n";
    const FULL_MSG: &str = "From: Maya Chen <maya@example.com>\r\n\
        To: demo@crabby.local\r\n\
        Subject: Quarterly report\r\n\
        Date: Tue, 15 Dec 2026 10:00:00 +0000\r\n\
        Message-ID: <msg-42@example.com>\r\n\
        Content-Type: text/plain; charset=utf-8\r\n\
        \r\n\
        Hello (with parens) and a line\r\n\
        .dot-leading body line\r\n\
        Bye\r\n";

    /// Generic IMAP responder keyed on the command verb, so tests
    /// can drive any client sequence. `auth_ok=false` echoes the
    /// password back in the NO reply (hostile server) to prove
    /// error scrubbing.
    fn imap_handler(
        auth_ok: bool,
    ) -> impl FnOnce(&mut BufReader<TcpStream>, &mut TcpStream, &Transcript) {
        move |r, w, t| {
            send(
                w,
                "* OK [CAPABILITY IMAP4rev1 STARTTLS LOGINDISABLED] mock ready\r\n",
            );
            let mut tls = false;
            loop {
                let line = recv(r, t);
                if line.is_empty() {
                    return;
                }
                let tag = tag_of(&line).to_string();
                let upper = line.to_ascii_uppercase();
                if upper.contains(" CAPABILITY") {
                    if tls {
                        send(
                            w,
                            "* CAPABILITY IMAP4rev1 AUTH=PLAIN AUTH=XOAUTH2 IDLE UIDPLUS\r\n",
                        );
                    } else {
                        send(w, "* CAPABILITY IMAP4rev1 STARTTLS LOGINDISABLED\r\n");
                    }
                    send(w, &format!("{tag} OK capability done\r\n"));
                } else if upper.contains(" STARTTLS") {
                    tls = true;
                    send(w, &format!("{tag} OK begin TLS\r\n"));
                } else if upper.contains(" LOGIN") {
                    if auth_ok {
                        send(w, &format!("{tag} OK [CAPABILITY IMAP4rev1] logged in\r\n"));
                    } else {
                        // Hostile echo: password is last quoted arg.
                        send(w, &format!("{tag} NO bad password in: {line}\r\n"));
                        return;
                    }
                } else if upper.contains(" LIST") {
                    send(w, "* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n");
                    send(w, "* LIST (\\HasNoChildren \\Sent) \"/\" \"Sent\"\r\n");
                    send(w, "* LIST (\\HasChildren) \"/\" \"Projects\"\r\n");
                    send(w, "* LIST (\\HasNoChildren \\Junk) \"/\" \"Spam\"\r\n");
                    send(w, &format!("{tag} OK list done\r\n"));
                } else if upper.contains(" SELECT") || upper.contains(" EXAMINE") {
                    send(w, "* 2 EXISTS\r\n* 1 RECENT\r\n");
                    send(w, "* OK [UIDVALIDITY 777] validity\r\n");
                    send(w, "* OK [UIDNEXT 43] next\r\n");
                    send(
                        w,
                        "* FLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft)\r\n",
                    );
                    send(w, &format!("{tag} OK [READ-WRITE] selected\r\n"));
                } else if upper.contains("UID SEARCH") {
                    send(w, "* SEARCH 41 42\r\n");
                    send(w, &format!("{tag} OK search done\r\n"));
                } else if upper.contains("UID FETCH") && upper.contains("HEADER.FIELDS") {
                    send(
                        w,
                        &format!(
                            "* 2 FETCH (UID 42 FLAGS (\\Seen \\Flagged) RFC822.SIZE {} \
                             INTERNALDATE \"15-Dec-2026 10:00:00 +0000\" \
                             BODY[HEADER.FIELDS (FROM TO CC SUBJECT DATE MESSAGE-ID \
                             IN-REPLY-TO REFERENCES)] {{{}}}\r\n",
                            FULL_MSG.len(),
                            HEADER_BLOCK.len()
                        ),
                    );
                    send(w, HEADER_BLOCK);
                    send(w, ")\r\n");
                    send(w, &format!("{tag} OK fetch done\r\n"));
                } else if upper.contains("UID FETCH") {
                    send(
                        w,
                        &format!(
                            "* 2 FETCH (UID 42 FLAGS (\\Flagged) RFC822.SIZE {} \
                             BODY[] {{{}}}\r\n",
                            FULL_MSG.len(),
                            FULL_MSG.len()
                        ),
                    );
                    send(w, FULL_MSG);
                    send(w, ")\r\n");
                    send(w, &format!("{tag} OK fetch done\r\n"));
                } else if upper.contains("UID STORE") {
                    send(w, "* 2 FETCH (UID 42 FLAGS (\\Seen \\Flagged))\r\n");
                    send(w, &format!("{tag} OK store done\r\n"));
                } else if upper.contains(" APPEND") {
                    let n: usize = line
                        .rsplit('{')
                        .next()
                        .and_then(|x| x.trim_end_matches('}').parse().ok())
                        .unwrap_or(0);
                    send(w, "+ ready for literal\r\n");
                    let mut buf = vec![0u8; n + 2];
                    use std::io::Read as _;
                    let _ = r.read_exact(&mut buf);
                    t.lock()
                        .unwrap()
                        .push(format!("APPEND> {}", String::from_utf8_lossy(&buf)));
                    send(w, &format!("{tag} OK [APPENDUID 777 99] append done\r\n"));
                } else if upper.contains(" IDLE") {
                    send(w, "+ idling\r\n");
                    send(w, "* 3 EXISTS\r\n");
                    let done = recv(r, t);
                    assert_eq!(done, "DONE");
                    send(w, &format!("{tag} OK idle done\r\n"));
                } else if upper.contains("AUTHENTICATE XOAUTH2") {
                    if line.contains("dXNlcj1yZWplY3RAZXhhbXBs") {
                        send(w, "+ eyJzdGF0dXMiOiI0MDEifQ==\r\n");
                        let _empty = recv(r, t);
                        send(w, &format!("{tag} NO [AUTHENTICATIONFAILED] bad token\r\n"));
                    } else {
                        send(w, &format!("{tag} OK authenticated\r\n"));
                    }
                } else if upper.contains(" LOGOUT") {
                    send(w, "* BYE mock closing\r\n");
                    send(w, &format!("{tag} OK logout done\r\n"));
                    return;
                } else if upper.contains(" NOOP") {
                    send(w, &format!("{tag} OK noop\r\n"));
                } else {
                    send(w, &format!("{tag} BAD unknown command\r\n"));
                }
            }
        }
    }

    #[test]
    fn imap_full_flow_over_starttls() {
        let (port, transcript, server) = mock_server(imap_handler(true));
        let mut client = ImapClient::new(connect_mock(port, false)).unwrap();
        assert!(!client.is_encrypted());
        client.start_tls("imap.example.com").unwrap();
        assert!(client.is_encrypted());
        let secret = Secret::new("fake-password-123");
        client.login("demo@crabby.local", &secret).unwrap();
        assert_eq!(client.state(), &ConnectionState::Connected);

        let folders = client.list_folders().unwrap();
        assert_eq!(folders.len(), 4);
        assert_eq!(folders[0].kind, FolderKind::Inbox);
        assert_eq!(folders[1].kind, FolderKind::Sent);
        assert_eq!(folders[2].kind, FolderKind::Custom);
        assert_eq!(folders[3].kind, FolderKind::Spam);
        assert_eq!(folders[0].delimiter.as_deref(), Some("/"));

        let info = client.select("INBOX").unwrap();
        assert_eq!(info.exists, 2);
        assert_eq!(info.uid_validity, Some(777));
        assert_eq!(info.uid_next, Some(43));
        assert_eq!(client.state(), &ConnectionState::Selected("INBOX".into()));

        let uids = client
            .search(&ImapSearch {
                unseen_only: true,
                from_contains: Some("maya \"quoted\"".into()),
                ..ImapSearch::default()
            })
            .unwrap();
        assert_eq!(uids, vec![41, 42]);

        let headers = client.fetch_headers("42").unwrap();
        assert_eq!(headers.len(), 1);
        assert_eq!(headers[0].uid, Some(42));
        assert!(headers[0].flags.read && headers[0].flags.flagged);
        assert_eq!(headers[0].parsed.subject, "Quarterly report");
        assert_eq!(
            headers[0].parsed.from.as_ref().unwrap().email,
            "maya@example.com"
        );
        assert_eq!(
            headers[0].parsed.message_id.as_deref(),
            Some("msg-42@example.com")
        );

        let full = client.fetch_message(42).unwrap().unwrap();
        assert!(full.parsed.body_text.contains("Hello (with parens)"));
        assert!(full.parsed.body_text.contains(".dot-leading"));
        assert!(full.flags.flagged && !full.flags.read);

        let flags = client
            .store_flags(
                42,
                &Flags {
                    read: true,
                    ..Flags::default()
                },
                &Flags::default(),
            )
            .unwrap()
            .unwrap();
        assert!(flags.read && flags.flagged);

        client.noop().unwrap();
        client.logout().unwrap();
        assert_eq!(client.state(), &ConnectionState::Disconnected);
        server.join().unwrap();

        let sent = transcript.lock().unwrap().join("\n");
        // Search term was quoted+escaped, not injected.
        assert!(
            sent.contains("UNSEEN FROM \"maya \\\"quoted\\\"\""),
            "{sent}"
        );
        assert!(sent.contains("UID STORE 42 +FLAGS (\\Seen)"), "{sent}");
        assert!(sent.contains("BODY.PEEK[]"), "{sent}");
    }

    #[test]
    fn imap_login_refused_on_plaintext_before_any_bytes() {
        let (port, transcript, server) = mock_server(|r, w, t| {
            send(w, "* OK [CAPABILITY IMAP4rev1 LOGINDISABLED] mock\r\n");
            // Client must not send LOGIN; it will just disconnect.
            let _ = recv(r, t);
        });
        let mut client = ImapClient::new(connect_mock(port, false)).unwrap();
        let err = client
            .login("demo@crabby.local", &Secret::new("fake-password-123"))
            .unwrap_err();
        assert!(matches!(err, MailError::InsecureTransport(_)), "{err}");
        drop(client);
        server.join().unwrap();
        assert!(
            transcript.lock().unwrap().iter().all(|l| l.is_empty()),
            "no command (and no password) may cross plaintext"
        );
    }

    #[test]
    fn imap_auth_failure_scrubs_echoed_secret() {
        let (port, _t, server) = mock_server(imap_handler(false));
        let mut client = ImapClient::new(connect_mock(port, false)).unwrap();
        client.start_tls("imap.example.com").unwrap();
        let secret = Secret::new("fake-password-123");
        assert_eq!(format!("{secret:?}"), "Secret(<redacted>)");
        let err = client.login("demo@crabby.local", &secret).unwrap_err();
        assert!(matches!(err, MailError::AuthFailed(_)), "{err}");
        assert!(
            !err.to_string().contains("fake-password-123"),
            "error leaked secret: {err}"
        );
        server.join().unwrap();
    }

    #[test]
    fn imap_oversized_literal_rejected_without_reading_it() {
        let (port, _t, server) = mock_server(|r, w, t| {
            send(w, "* OK mock\r\n");
            let line = recv(r, t);
            let tag = tag_of(&line).to_string();
            send(w, "* 1 FETCH (UID 1 BODY[] {999999999}\r\n");
            // Client should error on the cap, not wait for bytes.
            let _ = tag;
        });
        let mut client = ImapClient::new(connect_mock(port, true)).unwrap();
        let err = client.fetch_message(1).unwrap_err();
        assert!(err.to_string().contains("cap"), "{err}");
        drop(client);
        server.join().unwrap();
    }

    #[test]
    fn sync_imports_dedupes_and_creates_folders() {
        let (port, _t, server) = mock_server(imap_handler(true));
        let mut store = MailStore::new();
        let acc = store.add_account("Demo", "demo@crabby.local");
        store.accounts[0].imap = Some(ServerConfig {
            host: "imap.example.com".into(),
            port: 993,
            tls: TlsMode::ImplicitTls,
            username: "demo@crabby.local".into(),
        });
        let mut client = ImapClient::new(connect_mock(port, false)).unwrap();
        client.start_tls("imap.example.com").unwrap();
        let report = sync_with_client(
            &mut store,
            &acc,
            &mut client,
            &Secret::new("fake-password-123"),
            1_700_000_000,
            100,
        )
        .unwrap();
        assert_eq!(report.folders_seen, 4);
        assert_eq!(report.folders_created, 1, "only Projects is new");
        assert_eq!(
            report.folders_synced, 4,
            "every folder syncs, not just Inbox"
        );
        assert!(
            report.folder_errors.is_empty(),
            "{:?}",
            report.folder_errors
        );
        // SEARCH returns 41 and 42 per folder; the mock serves
        // the same message for both, so per-folder Message-ID
        // dedupe keeps one copy in each of the four folders.
        assert_eq!(report.imported, 4);
        assert_eq!(report.already_present, 4);
        assert_eq!(store.accounts[0].sync_state, SyncState::Connected);
        let inbox = store.system_folder(&acc, FolderKind::Inbox).unwrap();
        let msgs = store.folder_messages(&inbox.id);
        assert_eq!(msgs.len(), 1);
        let sent = store.system_folder(&acc, FolderKind::Sent).unwrap();
        assert_eq!(store.folder_messages(&sent.id).len(), 1);
        assert_eq!(msgs[0].subject, "Quarterly report");
        assert!(msgs[0].labels.iter().any(|l| l == "imap:777:41"));
        client.logout().unwrap();
        server.join().unwrap();
        // Persisted store must not contain the password anywhere.
        assert!(!store.serialize().contains("fake-password-123"));
    }

    // ---------------- SMTP mock ----------------

    /// SMTP responder. `auth_plain=false` advertises only LOGIN.
    /// Captures DATA payload lines into the transcript prefixed
    /// with "DATA> ".
    fn smtp_handler(
        auth_plain: bool,
    ) -> impl FnOnce(&mut BufReader<TcpStream>, &mut TcpStream, &Transcript) {
        move |r, w, t| {
            send(w, "220 mock.example.com ESMTP ready\r\n");
            let mut authed = false;
            loop {
                let line = recv(r, t);
                if line.is_empty() {
                    return;
                }
                let upper = line.to_ascii_uppercase();
                if upper.starts_with("EHLO") || upper.starts_with("HELO") {
                    send(w, "250-mock.example.com greets you\r\n");
                    if !authed {
                        send(w, "250-STARTTLS\r\n");
                    }
                    if auth_plain {
                        send(w, "250-AUTH PLAIN LOGIN XOAUTH2\r\n");
                    } else {
                        send(w, "250-AUTH LOGIN\r\n");
                    }
                    send(w, "250 SIZE 10485760\r\n");
                } else if upper == "STARTTLS" {
                    send(w, "220 ready to start TLS\r\n");
                } else if upper.starts_with("AUTH XOAUTH2") {
                    if line.contains("YmFkdG9rZW4") {
                        send(w, "334 eyJzdGF0dXMiOiI0MDEifQ==\r\n");
                        let _empty = recv(r, t);
                        send(w, "535 authentication failed\r\n");
                    } else {
                        authed = true;
                        send(w, "235 authentication successful\r\n");
                    }
                } else if upper.starts_with("AUTH PLAIN") {
                    authed = true;
                    send(w, "235 authentication successful\r\n");
                } else if upper == "AUTH LOGIN" {
                    send(w, "334 VXNlcm5hbWU6\r\n");
                    let _user = recv(r, t);
                    send(w, "334 UGFzc3dvcmQ6\r\n");
                    let _pass = recv(r, t);
                    authed = true;
                    send(w, "235 authentication successful\r\n");
                } else if upper.starts_with("MAIL FROM") {
                    send(w, "250 sender ok\r\n");
                } else if upper.starts_with("RCPT TO") {
                    if upper.contains("REJECT@") {
                        send(w, "550 mailbox unavailable\r\n");
                    } else {
                        send(w, "250 recipient ok\r\n");
                    }
                } else if upper == "DATA" {
                    send(w, "354 end with <CR><LF>.<CR><LF>\r\n");
                    loop {
                        let data_line = recv(r, t);
                        t.lock().unwrap().push(format!("DATA> {data_line}"));
                        if data_line == "." {
                            break;
                        }
                    }
                    send(w, "250 queued as ABC123\r\n");
                } else if upper == "RSET" {
                    send(w, "250 reset ok\r\n");
                } else if upper == "QUIT" {
                    send(w, "221 bye\r\n");
                    return;
                } else {
                    send(w, "502 command not implemented\r\n");
                }
            }
        }
    }

    fn outgoing() -> OutgoingMessage {
        OutgoingMessage {
            from: Address::new(Some("Demo User"), "demo@crabby.local"),
            to: vec![Address::new(Some("Maya"), "maya@example.com")],
            cc: vec![],
            bcc: vec![Address::new(None, "hidden@example.com")],
            subject: "Report ready".into(),
            body: "Hi Maya,\n.hidden dot line\nDone.".into(),
            in_reply_to: Some("msg-42@example.com".into()),
            message_id: Some("out-1@crabby.local".into()),
            date_unix: 1_765_000_000,
        }
    }

    #[test]
    fn smtp_full_flow_starttls_auth_plain_dotstuffing() {
        let (port, transcript, server) = mock_server(smtp_handler(true));
        let mut client = SmtpClient::new(connect_mock(port, false), "crabby.local").unwrap();
        client.start_tls("smtp.example.com").unwrap();
        assert!(client.is_encrypted());
        client
            .authenticate("demo@crabby.local", &Secret::new("fake-password-123"))
            .unwrap();
        assert_eq!(client.state(), &ConnectionState::Connected);
        let mut msg = outgoing();
        msg.to.push(Address::new(None, "reject@example.com"));
        let receipt = client.send_outgoing(&msg).unwrap();
        assert_eq!(
            receipt.accepted,
            vec!["maya@example.com", "hidden@example.com"]
        );
        assert_eq!(receipt.rejected.len(), 1);
        assert_eq!(receipt.rejected[0].0, "reject@example.com");
        assert!(receipt.server_reply.contains("ABC123"));
        client.quit();
        server.join().unwrap();

        let sent = transcript.lock().unwrap().join("\n");
        // AUTH PLAIN token decodes to \0user\0password.
        let token = sent
            .lines()
            .find(|l| l.starts_with("AUTH PLAIN "))
            .unwrap()
            .trim_start_matches("AUTH PLAIN ");
        let decoded = crate::base64_decode(token).unwrap();
        assert_eq!(decoded, b"\0demo@crabby.local\0fake-password-123");
        // Dot-stuffing, Bcc absent from DATA but present as RCPT.
        assert!(sent.contains("DATA> ..hidden dot line"), "{sent}");
        assert!(!sent.contains("DATA> Bcc"), "{sent}");
        assert!(sent.contains("RCPT TO:<hidden@example.com>"), "{sent}");
        assert!(sent.contains("DATA> Subject: Report ready"), "{sent}");
        assert!(sent.contains("DATA> In-Reply-To: <msg-42@example.com>"));
    }

    #[test]
    fn smtp_auth_login_fallback_and_plaintext_refusal() {
        // Plaintext: AUTH must refuse before sending anything.
        let (port, transcript, server) = mock_server(smtp_handler(false));
        let mut client = SmtpClient::new(connect_mock(port, false), "crabby.local").unwrap();
        let err = client
            .authenticate("demo@crabby.local", &Secret::new("fake-password-123"))
            .unwrap_err();
        assert!(matches!(err, MailError::InsecureTransport(_)), "{err}");
        // Now upgrade and use AUTH LOGIN.
        client.start_tls("smtp.example.com").unwrap();
        client
            .authenticate("demo@crabby.local", &Secret::new("fake-password-123"))
            .unwrap();
        client.quit();
        server.join().unwrap();
        let sent = transcript.lock().unwrap().join("\n");
        assert!(sent.contains("AUTH LOGIN"), "{sent}");
        // Password crossed only base64-encoded, after STARTTLS.
        let starttls_at = sent.find("STARTTLS").unwrap();
        let pass_at = sent.find(&base64_encode(b"fake-password-123")).unwrap();
        assert!(pass_at > starttls_at);
    }

    #[test]
    fn header_and_command_injection_rejected() {
        let mut msg = outgoing();
        msg.subject = "Hi\r\nBcc: victim@example.com".into();
        assert!(msg.build_raw().is_err());
        let mut msg = outgoing();
        msg.to = vec![Address::new(None, "a@example.com\r\nDATA")];
        assert!(msg.build_raw().is_err());
        assert!(imap_quote("INBOX\r\nLOGOUT").is_err());
        assert_eq!(imap_quote("a\"b\\c").unwrap(), "\"a\\\"b\\\\c\"");
        assert!(ImapSearch {
            since: Some("1-Dec-2026\r\nLOGOUT".into()),
            ..ImapSearch::default()
        }
        .to_criteria()
        .is_err());
        // Non-ASCII subject is encoded-word, never raw header bytes.
        let mut msg = outgoing();
        msg.subject = "Grüße 🦀".into();
        let raw = msg.build_raw().unwrap();
        assert!(raw.contains("Subject: =?UTF-8?B?"), "{raw}");
    }

    #[test]
    fn offline_queue_drain_backoff_and_persistence() {
        let mut store = MailStore::new();
        let acc = store.add_account("Demo", "demo@crabby.local");
        let entry = QueuedMessage::new("q1", &acc, "draft-1", &outgoing(), 1000).unwrap();
        store.outbox_queue.push(entry);
        // Persistence round-trip; no secret exists to leak.
        let back = MailStore::deserialize(&store.serialize()).unwrap();
        assert_eq!(back.outbox_queue, store.outbox_queue);

        // Failing drain: stays queued with backoff, error recorded.
        let report = drain_queue(&mut store.outbox_queue, &acc, 1000, |_| {
            Err(MailError::Io(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                "offline",
            )))
        });
        assert_eq!(report.failed_ids, vec!["q1"]);
        assert_eq!(store.outbox_queue.len(), 1);
        assert_eq!(store.outbox_queue[0].attempts, 1);
        assert_eq!(store.outbox_queue[0].next_attempt_unix, 1030);
        assert_eq!(store.outbox_queue[0].state, QueueState::Queued);

        // Not yet due: deferred, sender not called.
        let report = drain_queue(&mut store.outbox_queue, &acc, 1010, |_| {
            panic!("must not send before backoff expires")
        });
        assert_eq!(report.deferred, 1);

        // Due again and succeeding: removed from queue.
        let report = drain_queue(&mut store.outbox_queue, &acc, 1030, |entry| {
            assert_eq!(entry.envelope_from, "demo@crabby.local");
            Ok(SmtpReceipt {
                accepted: entry.recipients.clone(),
                rejected: vec![],
                server_reply: "queued".into(),
            })
        });
        assert_eq!(report.sent_ids, vec!["q1"]);
        assert!(store.outbox_queue.is_empty());

        // Exhaustion -> Failed, retained; requeue resets.
        let mut q = QueuedMessage::new("q2", &acc, "d2", &outgoing(), 0).unwrap();
        for i in 0..MAX_QUEUE_ATTEMPTS {
            q.record_failure(i as i64 * 10_000, &MailError::Protocol("x".into()));
        }
        assert_eq!(q.state, QueueState::Failed);
        q.requeue(5000);
        assert_eq!(q.state, QueueState::Queued);
        assert_eq!(q.attempts, 0);
        // Crash-recovery: persisted Sending loads as Queued.
        assert_eq!(QueueState::from_str("sending"), Some(QueueState::Queued));
        assert_eq!(QueuedMessage::backoff_secs(1), 30);
        assert_eq!(QueuedMessage::backoff_secs(20), 3600);
    }

    #[test]
    fn queued_send_through_mock_smtp_moves_outbox_to_sent() {
        let (port, _t, server) = mock_server(smtp_handler(true));
        let mut store = MailStore::new();
        let acc = store.add_account("Demo", "demo@crabby.local");
        let outbox_id = store
            .system_folder(&acc, FolderKind::Outbox)
            .unwrap()
            .id
            .clone();
        let draft = ComposeDraft::new("draft-9", &acc, 1000);
        let mut msg = draft.to_message(
            &outbox_id,
            Address::new(Some("Demo User"), "demo@crabby.local"),
            1000,
        );
        msg.id = "outbox-draft-9".into();
        store.add_message(msg);
        store
            .outbox_queue
            .push(QueuedMessage::new("q9", &acc, "draft-9", &outgoing(), 1000).unwrap());
        let mut client = SmtpClient::new(connect_mock(port, true), "crabby.local").unwrap();
        client
            .authenticate("demo@crabby.local", &Secret::new("fake-password-123"))
            .unwrap();
        let report = send_queued_with_client(&mut store, &acc, &mut client, 1000);
        assert_eq!(report.sent_ids, vec!["q9"]);
        assert!(store.outbox_queue.is_empty());
        let sent_id = store
            .system_folder(&acc, FolderKind::Sent)
            .unwrap()
            .id
            .clone();
        assert_eq!(store.message("outbox-draft-9").unwrap().folder_id, sent_id);
        client.quit();
        server.join().unwrap();
    }

    #[test]
    fn real_transport_plaintext_login_refused() {
        // Production transport (not the mock) against a loopback
        // server with TlsMode::None: greeting works, LOGIN refuses.
        let (port, transcript, server) = mock_server(|r, w, t| {
            send(w, "* OK [CAPABILITY IMAP4rev1 LOGINDISABLED] mock\r\n");
            let _ = recv(r, t);
        });
        let config = ServerConfig {
            host: "127.0.0.1".into(),
            port,
            tls: TlsMode::None,
            username: "demo@crabby.local".into(),
        };
        let mut client = ImapClient::connect(&config).unwrap();
        assert!(!client.is_encrypted());
        let err = client
            .login("demo@crabby.local", &Secret::new("fake-password-123"))
            .unwrap_err();
        assert!(matches!(err, MailError::InsecureTransport(_)));
        drop(client);
        server.join().unwrap();
        assert!(transcript.lock().unwrap().iter().all(|l| l.is_empty()));
    }

    #[test]
    fn imap_append_idle_and_xoauth2() {
        let (port, transcript, server) = mock_server(imap_handler(true));
        let mut client = ImapClient::new(connect_mock(port, false)).unwrap();
        client.start_tls("imap.example.com").unwrap();
        client
            .authenticate_xoauth2("demo@gmail.com", &Secret::new("token-abc"))
            .unwrap();
        assert!(client.supports_idle());
        client.select("INBOX").unwrap();
        let events = client.idle_wait(Duration::from_secs(2)).unwrap();
        assert_eq!(events, vec![IdleEvent::Exists(3)]);
        let raw = "From: demo@gmail.com\r\nSubject: Filed\r\n\r\nBody\r\n";
        let appended = client
            .append(
                "Sent",
                &Flags {
                    read: true,
                    ..Flags::default()
                },
                None,
                raw.as_bytes(),
            )
            .unwrap();
        assert_eq!(appended.uid_validity, Some(777));
        assert_eq!(appended.uid, Some(99));
        client.logout().unwrap();
        server.join().unwrap();
        let sent = transcript.lock().unwrap().join("\n");
        assert!(sent.contains("AUTHENTICATE XOAUTH2 "), "{sent}");
        assert!(
            !sent.contains("token-abc"),
            "token only base64 SASL: {sent}"
        );
        assert!(sent.contains("APPEND> From: demo@gmail.com"), "{sent}");
        assert!(sent.contains("DONE"), "{sent}");
    }

    #[test]
    fn xoauth2_failure_scrubs_token() {
        let (port, _t, server) = mock_server(imap_handler(true));
        let mut client = ImapClient::new(connect_mock(port, false)).unwrap();
        client.start_tls("imap.example.com").unwrap();
        // "badtoken" base64 fragment triggers mock rejection; the
        // error must not echo the token itself.
        let err = client
            .authenticate_xoauth2("reject@example.com", &Secret::new("badtoken"))
            .unwrap_err();
        assert!(!err.to_string().contains("badtoken"), "{err}");
        drop(client);
        server.join().unwrap();

        let (port, _t, server) = mock_server(smtp_handler(true));
        let mut smtp = SmtpClient::new(connect_mock(port, true), "crabby.local").unwrap();
        smtp.authenticate_xoauth2("demo@gmail.com", &Secret::new("token-abc"))
            .unwrap();
        smtp.quit();
        server.join().unwrap();
    }

    #[test]
    fn idle_timeout_returns_no_updates() {
        let (port, _t, server) = mock_server(|r, w, t| {
            send(w, "* OK [CAPABILITY IMAP4rev1 IDLE] mock\r\n");
            loop {
                let line = recv(r, t);
                if line.is_empty() {
                    return;
                }
                let tag = tag_of(&line).to_string();
                let upper = line.to_ascii_uppercase();
                if upper.contains(" CAPABILITY") {
                    send(w, "* CAPABILITY IMAP4rev1 IDLE\r\n");
                    send(w, &format!("{tag} OK cap\r\n"));
                } else if upper.contains(" LOGIN") {
                    send(w, &format!("{tag} OK logged in\r\n"));
                } else if upper.contains(" SELECT") {
                    send(w, "* 1 EXISTS\r\n");
                    send(w, &format!("{tag} OK selected\r\n"));
                } else if upper.contains(" IDLE") {
                    send(w, "+ idling\r\n");
                    // Stay silent; client times out and sends DONE.
                    let done = recv(r, t);
                    assert_eq!(done, "DONE");
                    send(w, &format!("{tag} OK idle done\r\n"));
                } else if upper.contains(" LOGOUT") {
                    send(w, &format!("{tag} OK bye\r\n"));
                    return;
                } else {
                    send(w, &format!("{tag} BAD unknown\r\n"));
                }
            }
        });
        let mut client = ImapClient::new(connect_mock(port, true)).unwrap();
        client
            .login("demo@crabby.local", &Secret::new("fake-password-123"))
            .unwrap();
        client.select("INBOX").unwrap();
        let events = client.idle_wait(Duration::from_millis(300)).unwrap();
        assert!(events.is_empty(), "timeout yields no updates: {events:?}");
        client.logout().unwrap();
        server.join().unwrap();
    }

    #[test]
    fn date_format_and_flag_round_trip() {
        assert_eq!(format_rfc2822_date(0), "Thu, 01 Jan 1970 00:00:00 +0000");
        // Round-trip through the existing parser.
        let parsed = crate::parse_rfc2822_date(&format_rfc2822_date(1_765_000_000));
        assert_eq!(parsed, Some(1_765_000_000));
        let flags = Flags {
            read: true,
            flagged: true,
            ..Flags::default()
        };
        assert_eq!(flags_to_imap(&flags), "(\\Seen \\Flagged)");
        assert_eq!(parse_imap_flags("\\Seen \\Flagged \\Recent"), flags);
        assert_eq!(
            ConnectionState::Selected("INBOX".into()).label(),
            "Connected - INBOX"
        );
    }
}
