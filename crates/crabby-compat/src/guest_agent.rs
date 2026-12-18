//! Guest-agent wire protocol for the seamless VM (Leap 8).
//!
//! `docs/COMPATIBILITY.md` named "no guest-agent communication"
//! as an honest limit: clipboard/window enforcement was said to
//! live in the guest agent, but no protocol existed for the host
//! to validate what an agent claims. This module is that
//! protocol — framing, message set, and a host-side session
//! validator — as pure encode/decode over byte slices.
//!
//! Honest limits: this module is the contract only — the
//! host-side socket transport lives in `guest_transport.rs`,
//! the guest-side agent binary (`crabby-guest-agent`) in
//! `guest_agent_daemon.rs`; a native display-protocol
//! enumerator inside the guest and live channel verification
//! remain owed, and the host refuses anything outside the
//! contract.
//!
//! Wire format: `u32` little-endian payload length (kind byte
//! included), one kind byte, then the body. Strings are `u16`
//! little-endian length + UTF-8, control characters refused so a
//! hostile guest cannot smuggle terminal escapes into host logs
//! or window titles. Clipboard payloads are raw bytes bounded by
//! [`ClipboardPolicy`]; drag-and-drop carries file *names* only,
//! never host paths.

use crate::vm::ClipboardPolicy;
use std::collections::BTreeSet;

pub const PROTOCOL_VERSION: u16 = 1;
/// Hard frame cap regardless of policy: kind byte + body.
pub const MAX_FRAME_BYTES: usize = 1024 * 1024 + 4096;
/// Cap on messages materialized by [`decode_stream`], so a capture
/// of minimum-size frames cannot expand into millions of messages.
pub const MAX_STREAM_MESSAGES: usize = 65_536;
pub const MAX_WINDOWS: usize = 256;
pub const MAX_TITLE_BYTES: usize = 512;
pub const MAX_NAME_BYTES: usize = 128;
pub const MAX_DRAG_FILES: usize = 64;

/// Capability bits negotiated in the hello handshake. Unknown
/// bits from a newer agent are masked off, not fatal; the
/// session only ever enables the intersection.
pub mod caps {
    pub const WINDOWS: u32 = 1 << 0;
    pub const CLIPBOARD: u32 = 1 << 1;
    pub const DRAG_DROP: u32 = 1 << 2;
    pub const HEARTBEAT: u32 = 1 << 3;
    pub const KNOWN: u32 = WINDOWS | CLIPBOARD | DRAG_DROP | HEARTBEAT;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardFormat {
    Text,
    Png,
    FileList,
}

impl ClipboardFormat {
    fn code(self) -> u8 {
        match self {
            Self::Text => 1,
            Self::Png => 2,
            Self::FileList => 3,
        }
    }
    fn from_code(code: u8) -> Result<Self, String> {
        match code {
            1 => Ok(Self::Text),
            2 => Ok(Self::Png),
            3 => Ok(Self::FileList),
            other => Err(format!("unknown clipboard format code {other}")),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Png => "png",
            Self::FileList => "file-list",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentMessage {
    /// Guest -> host, must be first. `caps` is a bitmask from
    /// [`caps`]; unknown bits are masked by the session.
    Hello {
        version: u16,
        agent_name: String,
        caps: u32,
    },
    /// Host -> guest reply: negotiated version + caps and the
    /// clipboard ceiling the guest must respect.
    HelloAck {
        version: u16,
        caps: u32,
        clipboard_max_bytes: u32,
    },
    WindowOpened {
        id: u32,
        title: String,
    },
    WindowFocused {
        id: u32,
    },
    WindowClosed {
        id: u32,
    },
    /// Guest -> host: no guest window holds focus any more
    /// (focus moved to a host window, the desktop, or nowhere)
    /// while the previously focused window stays open. Without
    /// this the host keeps the last focused window indefinitely.
    /// Idempotent: clearing when nothing is focused is accepted
    /// as a state assertion, not an error.
    WindowFocusCleared,
    /// Clipboard contents crossing the boundary. `guest_to_host`
    /// picks the direction the policy is checked against.
    Clipboard {
        guest_to_host: bool,
        format: ClipboardFormat,
        data: Vec<u8>,
    },
    /// Drag-and-drop offer: base names only. A name containing a
    /// path separator is refused at encode and decode — the
    /// guest never learns or dictates host paths.
    DragDropOffer {
        guest_to_host: bool,
        names: Vec<String>,
    },
    Heartbeat {
        seq: u64,
    },
    Shutdown {
        reason: String,
    },
    Error {
        code: u16,
        message: String,
    },
}

impl AgentMessage {
    fn kind(&self) -> u8 {
        match self {
            Self::Hello { .. } => 1,
            Self::HelloAck { .. } => 2,
            Self::WindowOpened { .. } => 3,
            Self::WindowFocused { .. } => 4,
            Self::WindowClosed { .. } => 5,
            Self::Clipboard { .. } => 6,
            Self::DragDropOffer { .. } => 7,
            Self::Heartbeat { .. } => 8,
            Self::Shutdown { .. } => 9,
            Self::Error { .. } => 10,
            Self::WindowFocusCleared => 11,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Self::Hello {
                version,
                agent_name,
                caps,
            } => format!("hello v{version} agent={agent_name:?} caps=0x{caps:08x}"),
            Self::HelloAck {
                version,
                caps,
                clipboard_max_bytes,
            } => format!(
                "hello-ack v{version} caps=0x{caps:08x} clipboard-max={clipboard_max_bytes}"
            ),
            Self::WindowOpened { id, title } => format!("window-opened id={id} title={title:?}"),
            Self::WindowFocused { id } => format!("window-focused id={id}"),
            Self::WindowClosed { id } => format!("window-closed id={id}"),
            Self::WindowFocusCleared => "window-focus-cleared".into(),
            Self::Clipboard {
                guest_to_host,
                format,
                data,
            } => format!(
                "clipboard {} {} {} bytes",
                if *guest_to_host {
                    "guest->host"
                } else {
                    "host->guest"
                },
                format.label(),
                data.len()
            ),
            Self::DragDropOffer {
                guest_to_host,
                names,
            } => format!(
                "drag-drop {} {} file(s)",
                if *guest_to_host {
                    "guest->host"
                } else {
                    "host->guest"
                },
                names.len()
            ),
            Self::Heartbeat { seq } => format!("heartbeat seq={seq}"),
            Self::Shutdown { reason } => format!("shutdown reason={reason:?}"),
            Self::Error { code, message } => format!("error code={code} message={message:?}"),
        }
    }
}

fn check_text(field: &str, value: &str, max_bytes: usize) -> Result<(), String> {
    if value.len() > max_bytes {
        return Err(format!(
            "{field} is {} bytes, over the {max_bytes}-byte cap",
            value.len()
        ));
    }
    // Control chars smuggle terminal escapes; bidi/format chars
    // (U+202A..202E, U+2066..2069, marks, BOM) spoof titles
    // visually without being control characters.
    if value.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                    | '\u{feff}'
            )
    }) {
        return Err(format!(
            "{field} contains control or bidi/format characters"
        ));
    }
    Ok(())
}

/// Validate a whole drag-drop name list against the
/// protocol rule: at most [`MAX_DRAG_FILES`] base names,
/// each passing [`check_drag_name`]. Empty is valid here
/// (the seam's "no current offer"); an offer message is
/// only ever sent with a non-empty list.
pub fn validate_drag_names(names: &[String]) -> Result<(), String> {
    if names.len() > MAX_DRAG_FILES {
        return Err(format!(
            "drag-drop offer has {} files, over the {MAX_DRAG_FILES} cap",
            names.len()
        ));
    }
    for name in names {
        check_drag_name(name)?;
    }
    Ok(())
}

pub(crate) fn check_drag_name(name: &str) -> Result<(), String> {
    check_text("drag-drop file name", name, MAX_NAME_BYTES)?;
    if name.is_empty() || name == "." || name == ".." {
        return Err(format!("drag-drop file name {name:?} is not a base name"));
    }
    if name.contains('/') || name.contains('\\') {
        return Err(format!(
            "drag-drop file name {name:?} contains a path separator; names only, never paths"
        ));
    }
    // Windows-hostile forms a host consumer would otherwise have
    // to sanitize at materialization time: NTFS alternate data
    // streams (`a.txt:evil`), reserved device names, and
    // trailing dot/space (silently stripped by Win32).
    if name.contains(':') {
        return Err(format!(
            "drag-drop file name {name:?} contains ':' (alternate data stream form)"
        ));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(format!(
            "drag-drop file name {name:?} ends with a dot or space"
        ));
    }
    // Win32 strips trailing spaces/dots from each component, so
    // `con .txt` is CON; COM0/LPT0 are reserved on modern Win32.
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches([' ', '.'])
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        return Err(format!(
            "drag-drop file name {name:?} is a reserved device name"
        ));
    }
    Ok(())
}

/// Clipboard payloads are validated by format at the session
/// boundary, not passed through as opaque bytes: text must be
/// UTF-8 without terminal escapes, a file list is one base name
/// per line (same rule as drag-drop), and PNG must carry the PNG
/// signature plus a sane IHDR. Anything else is refused before a
/// consumer sees it. Clipboard text is user content, so bidi/
/// format characters are deliberately allowed there (legitimate
/// RTL text uses them; refusing would corrupt pastes) — unlike
/// titles/names, which are chrome and refuse them. A consumer
/// rendering clipboard text must treat it as untrusted plain
/// text, never as markup or a terminal stream.
pub(crate) fn check_clipboard_payload(format: ClipboardFormat, data: &[u8]) -> Result<(), String> {
    match format {
        ClipboardFormat::Text => {
            let text = std::str::from_utf8(data)
                .map_err(|_| "clipboard text is not valid UTF-8".to_string())?;
            if text
                .chars()
                .any(|c| (c.is_control() && !matches!(c, '\n' | '\r' | '\t')) || c == '\u{feff}')
            {
                return Err("clipboard text contains control characters".into());
            }
            Ok(())
        }
        ClipboardFormat::FileList => {
            let text = std::str::from_utf8(data)
                .map_err(|_| "clipboard file list is not valid UTF-8".to_string())?;
            if text.is_empty() {
                return Err("clipboard file list is empty".into());
            }
            for line in text.lines() {
                check_drag_name(line)?;
            }
            Ok(())
        }
        ClipboardFormat::Png => {
            const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
            if !data.starts_with(PNG_SIGNATURE) {
                return Err("clipboard PNG payload lacks the PNG signature".into());
            }
            // Signature alone lets a truncated/hostile header
            // through: require the IHDR chunk (13-byte body) with
            // bounded dimensions. Chunk CRCs and IDAT are the
            // decoder's job; it must still decode defensively.
            if data.len() < 33 || &data[8..12] != 13u32.to_be_bytes() || &data[12..16] != b"IHDR" {
                return Err("clipboard PNG payload lacks a well-formed IHDR chunk".into());
            }
            let width = u32::from_be_bytes(data[16..20].try_into().unwrap());
            let height = u32::from_be_bytes(data[20..24].try_into().unwrap());
            if width == 0 || height == 0 || width > 16384 || height > 16384 {
                return Err(format!(
                    "clipboard PNG dimensions {width}x{height} are out of bounds"
                ));
            }
            Ok(())
        }
    }
}

fn put_str(out: &mut Vec<u8>, value: &str) {
    out.extend_from_slice(&(value.len() as u16).to_le_bytes());
    out.extend_from_slice(value.as_bytes());
}

/// Encode one message as a length-prefixed frame. Validation is
/// the same the decoder applies, so a locally built message that
/// would be refused on receipt fails here instead.
pub fn encode_message(msg: &AgentMessage) -> Result<Vec<u8>, String> {
    let mut body = vec![msg.kind()];
    match msg {
        AgentMessage::Hello {
            version,
            agent_name,
            caps,
        } => {
            check_text("agent name", agent_name, MAX_NAME_BYTES)?;
            body.extend_from_slice(&version.to_le_bytes());
            body.extend_from_slice(&caps.to_le_bytes());
            put_str(&mut body, agent_name);
        }
        AgentMessage::HelloAck {
            version,
            caps,
            clipboard_max_bytes,
        } => {
            body.extend_from_slice(&version.to_le_bytes());
            body.extend_from_slice(&caps.to_le_bytes());
            body.extend_from_slice(&clipboard_max_bytes.to_le_bytes());
        }
        AgentMessage::WindowOpened { id, title } => {
            check_text("window title", title, MAX_TITLE_BYTES)?;
            body.extend_from_slice(&id.to_le_bytes());
            put_str(&mut body, title);
        }
        AgentMessage::WindowFocused { id } | AgentMessage::WindowClosed { id } => {
            body.extend_from_slice(&id.to_le_bytes());
        }
        AgentMessage::WindowFocusCleared => {}
        AgentMessage::Clipboard {
            guest_to_host,
            format,
            data,
        } => {
            check_clipboard_payload(*format, data)?;
            body.push(u8::from(*guest_to_host));
            body.push(format.code());
            body.extend_from_slice(data);
        }
        AgentMessage::DragDropOffer {
            guest_to_host,
            names,
        } => {
            if names.len() > MAX_DRAG_FILES {
                return Err(format!(
                    "drag-drop offer has {} files, over the {MAX_DRAG_FILES} cap",
                    names.len()
                ));
            }
            body.push(u8::from(*guest_to_host));
            body.extend_from_slice(&(names.len() as u16).to_le_bytes());
            for name in names {
                check_drag_name(name)?;
                put_str(&mut body, name);
            }
        }
        AgentMessage::Heartbeat { seq } => body.extend_from_slice(&seq.to_le_bytes()),
        AgentMessage::Shutdown { reason } => {
            check_text("shutdown reason", reason, MAX_TITLE_BYTES)?;
            put_str(&mut body, reason);
        }
        AgentMessage::Error { code, message } => {
            check_text("error message", message, MAX_TITLE_BYTES)?;
            body.extend_from_slice(&code.to_le_bytes());
            put_str(&mut body, message);
        }
    }
    if body.len() > MAX_FRAME_BYTES {
        return Err(format!(
            "frame is {} bytes, over the {MAX_FRAME_BYTES}-byte cap",
            body.len()
        ));
    }
    let mut frame = Vec::with_capacity(4 + body.len());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|end| *end <= self.buf.len())
            .ok_or("truncated frame body")?;
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn text(&mut self, field: &str, max_bytes: usize) -> Result<String, String> {
        let len = self.u16()? as usize;
        let raw = self.take(len)?;
        let value = std::str::from_utf8(raw)
            .map_err(|_| format!("{field} is not valid UTF-8"))?
            .to_string();
        check_text(field, &value, max_bytes)?;
        Ok(value)
    }
    fn done(&self) -> Result<(), String> {
        if self.pos == self.buf.len() {
            Ok(())
        } else {
            Err(format!(
                "{} trailing byte(s) after message body",
                self.buf.len() - self.pos
            ))
        }
    }
}

/// Decode one frame from the front of `buf`, returning the
/// message and bytes consumed. A declared length over the cap
/// is refused before any body is trusted.
pub fn decode_frame(buf: &[u8]) -> Result<(AgentMessage, usize), String> {
    if buf.len() < 4 {
        return Err("truncated frame header".into());
    }
    let len = u32::from_le_bytes(buf[..4].try_into().unwrap()) as usize;
    if len == 0 {
        return Err("zero-length frame".into());
    }
    if len > MAX_FRAME_BYTES {
        return Err(format!(
            "declared frame length {len} is over the {MAX_FRAME_BYTES}-byte cap"
        ));
    }
    if buf.len() < 4 + len {
        return Err(format!(
            "truncated frame: declared {len} payload bytes, {} available",
            buf.len() - 4
        ));
    }
    let mut r = Reader {
        buf: &buf[4..4 + len],
        pos: 0,
    };
    let kind = r.u8()?;
    let msg = match kind {
        1 => AgentMessage::Hello {
            version: r.u16()?,
            caps: r.u32()?,
            agent_name: r.text("agent name", MAX_NAME_BYTES)?,
        },
        2 => AgentMessage::HelloAck {
            version: r.u16()?,
            caps: r.u32()?,
            clipboard_max_bytes: r.u32()?,
        },
        3 => AgentMessage::WindowOpened {
            id: r.u32()?,
            title: r.text("window title", MAX_TITLE_BYTES)?,
        },
        4 => AgentMessage::WindowFocused { id: r.u32()? },
        5 => AgentMessage::WindowClosed { id: r.u32()? },
        11 => AgentMessage::WindowFocusCleared,
        6 => {
            let direction = r.u8()?;
            let format = ClipboardFormat::from_code(r.u8()?)?;
            let data = r.take(r.buf.len() - r.pos)?.to_vec();
            check_clipboard_payload(format, &data)?;
            AgentMessage::Clipboard {
                guest_to_host: match direction {
                    0 => false,
                    1 => true,
                    other => return Err(format!("invalid clipboard direction byte {other}")),
                },
                format,
                data,
            }
        }
        7 => {
            let direction = r.u8()?;
            let count = r.u16()? as usize;
            if count > MAX_DRAG_FILES {
                return Err(format!(
                    "drag-drop offer has {count} files, over the {MAX_DRAG_FILES} cap"
                ));
            }
            let mut names = Vec::with_capacity(count);
            for _ in 0..count {
                let name = r.text("drag-drop file name", MAX_NAME_BYTES)?;
                check_drag_name(&name)?;
                names.push(name);
            }
            AgentMessage::DragDropOffer {
                guest_to_host: match direction {
                    0 => false,
                    1 => true,
                    other => return Err(format!("invalid drag-drop direction byte {other}")),
                },
                names,
            }
        }
        8 => AgentMessage::Heartbeat { seq: r.u64()? },
        9 => AgentMessage::Shutdown {
            reason: r.text("shutdown reason", MAX_TITLE_BYTES)?,
        },
        10 => AgentMessage::Error {
            code: r.u16()?,
            message: r.text("error message", MAX_TITLE_BYTES)?,
        },
        other => return Err(format!("unknown message kind {other}")),
    };
    r.done()?;
    Ok((msg, 4 + len))
}

/// Decode a whole captured stream; the first bad frame fails
/// the stream with its index named, and more than
/// [`MAX_STREAM_MESSAGES`] frames are refused rather than
/// materialized. Decoding is structural only: consumers must
/// still run messages through [`AgentSession::accept`], which
/// enforces negotiated caps, clipboard policy, and name/window
/// lifecycle — a decoded message is not a trusted one.
pub fn decode_stream(buf: &[u8]) -> Result<Vec<AgentMessage>, String> {
    let mut messages = Vec::new();
    let mut rest = buf;
    while !rest.is_empty() {
        if messages.len() >= MAX_STREAM_MESSAGES {
            return Err(format!(
                "stream exceeds the {MAX_STREAM_MESSAGES}-message cap"
            ));
        }
        let (msg, consumed) =
            decode_frame(rest).map_err(|e| format!("frame {}: {e}", messages.len()))?;
        messages.push(msg);
        rest = &rest[consumed..];
    }
    Ok(messages)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    AwaitingHello,
    Ready,
    Closed,
}

/// Host-side session validator. `SeamlessReady` in `vm.rs` is
/// only reachable after the agent connects; this is the check
/// that connection must pass — hello first, version pinned,
/// capabilities intersected, then every message held to the
/// negotiated caps and the clipboard policy.
#[derive(Debug)]
pub struct AgentSession {
    state: SessionState,
    negotiated_caps: u32,
    windows: BTreeSet<u32>,
    focused: Option<u32>,
    last_heartbeat: Option<u64>,
}

impl Default for AgentSession {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentSession {
    pub fn new() -> Self {
        Self {
            state: SessionState::AwaitingHello,
            negotiated_caps: 0,
            windows: BTreeSet::new(),
            focused: None,
            last_heartbeat: None,
        }
    }

    pub fn state(&self) -> SessionState {
        self.state
    }

    pub fn negotiated_caps(&self) -> u32 {
        self.negotiated_caps
    }

    pub fn open_windows(&self) -> usize {
        self.windows.len()
    }

    /// The window the guest last reported focused, if any.
    /// Cleared by `WindowFocusCleared`, by closing the focused
    /// window, and by shutdown.
    pub fn focused_window(&self) -> Option<u32> {
        self.focused
    }

    fn require_cap(&self, cap: u32, what: &str) -> Result<(), String> {
        if self.negotiated_caps & cap == 0 {
            return Err(format!(
                "{what} arrived but that capability was not negotiated"
            ));
        }
        Ok(())
    }

    /// Validate one inbound (guest -> host) message, returning
    /// the ack to send for a hello. Host-originated kinds
    /// (`HelloAck`, host->guest clipboard) are refused inbound.
    pub fn accept(
        &mut self,
        msg: &AgentMessage,
        policy: &ClipboardPolicy,
    ) -> Result<Option<AgentMessage>, String> {
        match self.state {
            SessionState::Closed => return Err("message after session closed".into()),
            SessionState::AwaitingHello => match msg {
                AgentMessage::Hello { version, caps, .. } => {
                    if *version != PROTOCOL_VERSION {
                        return Err(format!(
                            "agent protocol v{version}, host speaks v{PROTOCOL_VERSION}"
                        ));
                    }
                    self.negotiated_caps = caps & caps::KNOWN;
                    self.state = SessionState::Ready;
                    Ok(Some(AgentMessage::HelloAck {
                        version: PROTOCOL_VERSION,
                        caps: self.negotiated_caps,
                        // Advertise a ceiling only when guest->host
                        // clipboard can actually flow; otherwise 0
                        // (disabled), not a misleading promise.
                        clipboard_max_bytes: if policy.enabled && policy.guest_to_host {
                            policy.max_bytes.min(u32::MAX as usize) as u32
                        } else {
                            0
                        },
                    }))
                }
                other => Err(format!(
                    "first message must be hello, got {}",
                    other.describe()
                )),
            },
            SessionState::Ready => {
                match msg {
                    AgentMessage::Hello { .. } => {
                        return Err("duplicate hello in one session".into())
                    }
                    AgentMessage::HelloAck { .. } => {
                        return Err("hello-ack is host-originated, refused inbound".into())
                    }
                    AgentMessage::WindowOpened { id, .. } => {
                        self.require_cap(caps::WINDOWS, "window-opened")?;
                        if self.windows.contains(id) {
                            return Err(format!("window id {id} opened twice"));
                        }
                        if self.windows.len() >= MAX_WINDOWS {
                            return Err(format!("over the {MAX_WINDOWS} open-window cap"));
                        }
                        self.windows.insert(*id);
                    }
                    AgentMessage::WindowFocused { id } => {
                        self.require_cap(caps::WINDOWS, "window-focused")?;
                        if !self.windows.contains(id) {
                            return Err(format!("focus for unknown window id {id}"));
                        }
                        self.focused = Some(*id);
                    }
                    AgentMessage::WindowClosed { id } => {
                        self.require_cap(caps::WINDOWS, "window-closed")?;
                        if !self.windows.remove(id) {
                            return Err(format!("close for unknown window id {id}"));
                        }
                        if self.focused == Some(*id) {
                            self.focused = None;
                        }
                    }
                    AgentMessage::WindowFocusCleared => {
                        self.require_cap(caps::WINDOWS, "window-focus-cleared")?;
                        self.focused = None;
                    }
                    AgentMessage::Clipboard {
                        guest_to_host,
                        format,
                        data,
                    } => {
                        check_clipboard_payload(*format, data)?;
                        self.require_cap(caps::CLIPBOARD, "clipboard")?;
                        if !guest_to_host {
                            return Err(
                                "host->guest clipboard is host-originated, refused inbound".into(),
                            );
                        }
                        if !policy.enabled || !policy.guest_to_host {
                            return Err("guest->host clipboard disabled by policy".into());
                        }
                        if data.len() > policy.max_bytes {
                            return Err(format!(
                                "clipboard payload {} bytes over the {}-byte policy cap",
                                data.len(),
                                policy.max_bytes
                            ));
                        }
                    }
                    AgentMessage::DragDropOffer { guest_to_host, .. } => {
                        self.require_cap(caps::DRAG_DROP, "drag-drop")?;
                        if !guest_to_host {
                            return Err(
                                "host->guest drag-drop is host-originated, refused inbound".into(),
                            );
                        }
                        if !policy.enabled || !policy.guest_to_host {
                            return Err("guest->host drag-drop disabled by policy".into());
                        }
                    }
                    AgentMessage::Heartbeat { seq } => {
                        self.require_cap(caps::HEARTBEAT, "heartbeat")?;
                        if let Some(last) = self.last_heartbeat {
                            if *seq <= last {
                                return Err(format!(
                                    "heartbeat seq {seq} does not advance past {last}"
                                ));
                            }
                        }
                        self.last_heartbeat = Some(*seq);
                    }
                    AgentMessage::Shutdown { .. } => {
                        self.state = SessionState::Closed;
                        self.windows.clear();
                        self.focused = None;
                    }
                    AgentMessage::Error { .. } => {}
                }
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> ClipboardPolicy {
        ClipboardPolicy {
            enabled: true,
            host_to_guest: true,
            guest_to_host: true,
            max_bytes: 1024,
        }
    }

    fn hello(caps: u32) -> AgentMessage {
        AgentMessage::Hello {
            version: PROTOCOL_VERSION,
            agent_name: "crabby-guest-agent".into(),
            caps,
        }
    }

    #[test]
    fn round_trip_every_kind() {
        let messages = vec![
            hello(caps::KNOWN),
            AgentMessage::HelloAck {
                version: 1,
                caps: caps::WINDOWS,
                clipboard_max_bytes: 1024,
            },
            AgentMessage::WindowOpened {
                id: 7,
                title: "Notepad".into(),
            },
            AgentMessage::WindowFocused { id: 7 },
            AgentMessage::WindowClosed { id: 7 },
            AgentMessage::WindowFocusCleared,
            AgentMessage::Clipboard {
                guest_to_host: true,
                format: ClipboardFormat::Text,
                data: b"hello".to_vec(),
            },
            AgentMessage::DragDropOffer {
                guest_to_host: true,
                names: vec!["a.txt".into(), "b.png".into()],
            },
            AgentMessage::Heartbeat { seq: 42 },
            AgentMessage::Shutdown {
                reason: "guest reboot".into(),
            },
            AgentMessage::Error {
                code: 3,
                message: "vdagent missing".into(),
            },
        ];
        let mut stream = Vec::new();
        for msg in &messages {
            stream.extend_from_slice(&encode_message(msg).unwrap());
        }
        assert_eq!(decode_stream(&stream).unwrap(), messages);
    }

    #[test]
    fn hostile_frames_refused() {
        // Declared length over the cap: refused from the header.
        let mut buf = ((MAX_FRAME_BYTES + 1) as u32).to_le_bytes().to_vec();
        buf.push(8);
        assert!(decode_frame(&buf).unwrap_err().contains("over"));
        // Truncated body.
        let frame = encode_message(&AgentMessage::Heartbeat { seq: 1 }).unwrap();
        assert!(decode_frame(&frame[..frame.len() - 1])
            .unwrap_err()
            .contains("truncated"));
        // Unknown kind.
        let mut body = vec![99u8];
        body.extend_from_slice(&[0u8; 4]);
        let mut frame = (body.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(&body);
        assert!(decode_frame(&frame).unwrap_err().contains("unknown"));
        // Control characters in a title (terminal-escape smuggling).
        let bad = AgentMessage::WindowOpened {
            id: 1,
            title: "evil\u{1b}[31m".into(),
        };
        assert!(encode_message(&bad).is_err());
        // Drag-drop path instead of a name.
        let bad = AgentMessage::DragDropOffer {
            guest_to_host: true,
            names: vec!["../../etc/passwd".into()],
        };
        assert!(encode_message(&bad).unwrap_err().contains("separator"));
        // Trailing garbage after a valid frame fails the stream.
        let mut stream = encode_message(&hello(caps::KNOWN)).unwrap();
        stream.push(0);
        assert!(decode_stream(&stream).unwrap_err().contains("frame 1"));
        // A flood of minimum-size frames hits the message cap
        // instead of materializing without bound.
        let beat = encode_message(&AgentMessage::Heartbeat { seq: 1 }).unwrap();
        let flood = beat.repeat(MAX_STREAM_MESSAGES + 1);
        assert!(decode_stream(&flood).unwrap_err().contains("message cap"));
    }

    #[test]
    fn session_handshake_and_policy() {
        let mut session = AgentSession::new();
        // Anything before hello is refused.
        assert!(session
            .accept(&AgentMessage::Heartbeat { seq: 1 }, &policy())
            .is_err());
        // Wrong version refused.
        let mut wrong = hello(caps::KNOWN);
        if let AgentMessage::Hello { version, .. } = &mut wrong {
            *version = 99;
        }
        assert!(session.accept(&wrong, &policy()).is_err());
        // Unknown cap bits masked; ack carries the intersection.
        let ack = session
            .accept(&hello(caps::KNOWN | (1 << 30)), &policy())
            .unwrap()
            .unwrap();
        assert_eq!(
            ack,
            AgentMessage::HelloAck {
                version: PROTOCOL_VERSION,
                caps: caps::KNOWN,
                clipboard_max_bytes: 1024,
            }
        );
        assert_eq!(session.state(), SessionState::Ready);
        // Duplicate hello refused.
        assert!(session.accept(&hello(caps::KNOWN), &policy()).is_err());
        // Clipboard over the policy cap refused; within cap ok.
        let big = AgentMessage::Clipboard {
            guest_to_host: true,
            format: ClipboardFormat::Text,
            data: vec![b'x'; 1025],
        };
        assert!(session.accept(&big, &policy()).is_err());
        let small = AgentMessage::Clipboard {
            guest_to_host: true,
            format: ClipboardFormat::Text,
            data: b"ok".to_vec(),
        };
        assert!(session.accept(&small, &policy()).is_ok());
        // Policy-disabled clipboard refused even when negotiated.
        let off = ClipboardPolicy {
            enabled: false,
            host_to_guest: false,
            guest_to_host: false,
            max_bytes: 0,
        };
        assert!(session.accept(&small, &off).is_err());
        // Heartbeat must advance.
        assert!(session
            .accept(&AgentMessage::Heartbeat { seq: 5 }, &policy())
            .is_ok());
        assert!(session
            .accept(&AgentMessage::Heartbeat { seq: 5 }, &policy())
            .is_err());
        // Shutdown closes; later messages refused.
        assert!(session
            .accept(
                &AgentMessage::Shutdown {
                    reason: "done".into()
                },
                &policy()
            )
            .is_ok());
        assert_eq!(session.state(), SessionState::Closed);
        assert!(session
            .accept(&AgentMessage::Heartbeat { seq: 6 }, &policy())
            .is_err());
    }

    #[test]
    fn session_window_lifecycle_and_caps() {
        let mut session = AgentSession::new();
        session.accept(&hello(caps::WINDOWS), &policy()).unwrap();
        // Unnegotiated capability refused.
        assert!(session
            .accept(&AgentMessage::Heartbeat { seq: 1 }, &policy())
            .unwrap_err()
            .contains("not negotiated"));
        let open = AgentMessage::WindowOpened {
            id: 1,
            title: "App".into(),
        };
        assert!(session.accept(&open, &policy()).is_ok());
        assert!(session.accept(&open, &policy()).is_err()); // dup id
        assert!(session
            .accept(&AgentMessage::WindowFocused { id: 2 }, &policy())
            .is_err()); // unknown id
        assert!(session
            .accept(&AgentMessage::WindowClosed { id: 1 }, &policy())
            .is_ok());
        assert_eq!(session.open_windows(), 0);
        assert!(session
            .accept(&AgentMessage::WindowClosed { id: 1 }, &policy())
            .is_err()); // double close
    }

    #[test]
    fn session_focus_tracking_and_clear() {
        let mut session = AgentSession::new();
        session.accept(&hello(caps::WINDOWS), &policy()).unwrap();
        for id in [1, 2] {
            session
                .accept(
                    &AgentMessage::WindowOpened {
                        id,
                        title: format!("W{id}"),
                    },
                    &policy(),
                )
                .unwrap();
        }
        assert_eq!(session.focused_window(), None);
        // Clearing with nothing focused is an accepted no-op.
        session
            .accept(&AgentMessage::WindowFocusCleared, &policy())
            .unwrap();
        session
            .accept(&AgentMessage::WindowFocused { id: 1 }, &policy())
            .unwrap();
        assert_eq!(session.focused_window(), Some(1));
        // Focus moves, then clears while the window stays open.
        session
            .accept(&AgentMessage::WindowFocused { id: 2 }, &policy())
            .unwrap();
        session
            .accept(&AgentMessage::WindowFocusCleared, &policy())
            .unwrap();
        assert_eq!(session.focused_window(), None);
        assert_eq!(session.open_windows(), 2);
        // Closing the focused window clears focus too.
        session
            .accept(&AgentMessage::WindowFocused { id: 1 }, &policy())
            .unwrap();
        session
            .accept(&AgentMessage::WindowClosed { id: 1 }, &policy())
            .unwrap();
        assert_eq!(session.focused_window(), None);
        // Without the WINDOWS cap, focus-clear is refused.
        let mut bare = AgentSession::new();
        bare.accept(&hello(caps::HEARTBEAT), &policy()).unwrap();
        assert!(bare
            .accept(&AgentMessage::WindowFocusCleared, &policy())
            .unwrap_err()
            .contains("not negotiated"));
    }

    #[test]
    fn review_notes_hardening() {
        // Drag names: ADS, reserved, trailing dot/space refused.
        for bad in [
            "a.txt:evil",
            "CON",
            "con.txt",
            "COM1",
            "lpt9.log",
            "name.",
            "name ",
        ] {
            assert!(check_drag_name(bad).is_err(), "{bad}");
        }
        for good in ["report.pdf", "COM10.txt", "console.log"] {
            assert!(check_drag_name(good).is_ok(), "{good}");
        }
        // Bidi/format chars in titles refused.
        assert!(check_text("window title", "safe\u{202e}txt.exe", MAX_TITLE_BYTES).is_err());
        // Clipboard payloads validated by format.
        assert!(check_clipboard_payload(ClipboardFormat::Text, b"hi\nthere").is_ok());
        assert!(check_clipboard_payload(ClipboardFormat::Text, b"\x1b[31mred").is_err());
        assert!(check_clipboard_payload(ClipboardFormat::Text, &[0xff, 0xfe]).is_err());
        assert!(check_clipboard_payload(ClipboardFormat::FileList, b"a.txt\nb.pdf").is_ok());
        assert!(check_clipboard_payload(ClipboardFormat::FileList, b"/etc/passwd").is_err());
        assert!(check_clipboard_payload(ClipboardFormat::FileList, b"").is_err());
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&2u32.to_be_bytes());
        png.extend_from_slice(&3u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        assert!(check_clipboard_payload(ClipboardFormat::Png, &png).is_ok());
        assert!(check_clipboard_payload(ClipboardFormat::Png, b"not a png").is_err());
        // Signature-only and absurd dimensions refused.
        assert!(check_clipboard_payload(ClipboardFormat::Png, b"\x89PNG\r\n\x1a\nrest").is_err());
        let mut huge = png.clone();
        huge[16..20].copy_from_slice(&99999u32.to_be_bytes());
        assert!(check_clipboard_payload(ClipboardFormat::Png, &huge).is_err());
        // Clipboard text is user content: bidi marks allowed
        // (documented decision), control chars still refused.
        assert!(check_clipboard_payload(ClipboardFormat::Text, "a\u{202e}b".as_bytes()).is_ok());
        assert!(check_clipboard_payload(ClipboardFormat::Text, b"a\x1b[31mb").is_err());
        // COM0/LPT0 and stem-with-trailing-space reserved forms.
        for bad in ["COM0", "lpt0.txt", "con .txt", "aux .log"] {
            assert!(check_drag_name(bad).is_err(), "{bad}");
        }
        // Encode refuses what decode would.
        let bad = AgentMessage::Clipboard {
            guest_to_host: true,
            format: ClipboardFormat::Text,
            data: b"\x1b]8;;http://evil\x07".to_vec(),
        };
        assert!(encode_message(&bad).is_err());
        // HelloAck advertises 0 when guest->host cannot flow.
        let mut session = AgentSession::new();
        let mut pol = policy();
        pol.guest_to_host = false;
        let ack = session
            .accept(&hello(caps::CLIPBOARD), &pol)
            .unwrap()
            .unwrap();
        assert!(matches!(
            ack,
            AgentMessage::HelloAck {
                clipboard_max_bytes: 0,
                ..
            }
        ));
    }
}
