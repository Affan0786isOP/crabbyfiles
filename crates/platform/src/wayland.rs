//! Wayland protocol notes + pure wire-format codec.
//!
//! This module is the groundwork for a native Wayland backend (the Linux
//! backend currently speaks X11; XWayland covers Wayland desktops in the
//! meantime). It implements no socket I/O: just the message framing and the
//! `wl_display` / `wl_registry` handshake messages, as pure functions that
//! can be unit-tested without a compositor.
//!
//! ## Protocol summary
//!
//! - Transport: a Unix stream socket at `$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY`
//!   (`$WAYLAND_DISPLAY` defaults to `wayland-0`; it may also be an absolute
//!   path). File descriptors travel out-of-band via `SCM_RIGHTS` ancillary
//!   data and never appear in the byte stream.
//! - Every message is: `object_id: u32`, then a word packing
//!   `size: u16` (total bytes, header included) in the high half and
//!   `opcode: u16` in the low half, then the arguments. All integers are in
//!   host byte order (little-endian on every platform we target).
//! - Argument types: `int`/`uint`/`object`/`new_id` are 4 bytes; `fixed` is
//!   a signed 24.8 fixed-point number in 4 bytes; `string` is a `u32`
//!   length *including* the terminating NUL, the bytes, then padding to a
//!   4-byte boundary (a length of 0 means null); `array` is a `u32` byte
//!   length, the bytes, then the same padding. A generic `new_id` (used by
//!   `wl_registry.bind`) is encoded as interface `string`, `version: u32`,
//!   then the id `u32`.
//! - Object id 1 is always `wl_display`. Client-allocated ids start at 2;
//!   the compositor allocates from `0xff000000`. When the compositor sends
//!   `wl_display.delete_id`, the client may reuse that id.
//!
//! ## Handshake
//!
//! 1. Client sends `wl_display.get_registry` (opcode 1) with a fresh id.
//! 2. Compositor replies with one `wl_registry.global` event (opcode 0) per
//!    advertised global: numeric name, interface string, version. Interfaces
//!    we will bind include `wl_compositor`, `wl_shm`, `wl_seat`,
//!    `xdg_wm_base`, `wl_data_device_manager` and `zwp_text_input_manager_v3`.
//! 3. Client binds what it needs with `wl_registry.bind` (opcode 0).
//! 4. Client sends `wl_display.sync` (opcode 0) with a fresh `wl_callback`
//!    id; when `wl_callback.done` (opcode 0) arrives, every global that
//!    existed at connect time has been delivered, so binding decisions can
//!    be made.
//! 5. Fatal protocol errors arrive as `wl_display.error` (opcode 0) with the
//!    offending object id, a code, and a human-readable message; the
//!    compositor then disconnects.

/// Object id of `wl_display`, fixed by the protocol.
pub const WL_DISPLAY_ID: u32 = 1;
/// First id a client may allocate.
pub const FIRST_CLIENT_ID: u32 = 2;
/// First id the compositor allocates from.
pub const FIRST_SERVER_ID: u32 = 0xff00_0000;

/// Header size: object id + size/opcode word.
pub const HEADER_LEN: usize = 8;

// Opcodes.
pub const WL_DISPLAY_SYNC: u16 = 0;
pub const WL_DISPLAY_GET_REGISTRY: u16 = 1;
pub const WL_DISPLAY_EVENT_ERROR: u16 = 0;
pub const WL_DISPLAY_EVENT_DELETE_ID: u16 = 1;
pub const WL_REGISTRY_BIND: u16 = 0;
pub const WL_REGISTRY_EVENT_GLOBAL: u16 = 0;
pub const WL_REGISTRY_EVENT_GLOBAL_REMOVE: u16 = 1;
pub const WL_CALLBACK_EVENT_DONE: u16 = 0;

/// Signed 24.8 fixed-point number (`fixed` argument type).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fixed(pub i32);

impl Fixed {
    pub fn from_int(v: i32) -> Self {
        Fixed(v << 8)
    }
    pub fn to_int(self) -> i32 {
        self.0 >> 8
    }
    pub fn from_f64(v: f64) -> Self {
        Fixed((v * 256.0).round() as i32)
    }
    pub fn to_f64(self) -> f64 {
        self.0 as f64 / 256.0
    }
}

/// One framed Wayland message (header + raw argument payload).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub object_id: u32,
    pub opcode: u16,
    pub payload: Vec<u8>,
}

impl Message {
    pub fn new(object_id: u32, opcode: u16, payload: Vec<u8>) -> Self {
        Self {
            object_id,
            opcode,
            payload,
        }
    }

    /// Total wire size, header included.
    pub fn wire_len(&self) -> usize {
        HEADER_LEN + self.payload.len()
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        let size = self.wire_len();
        debug_assert!(size <= u16::MAX as usize, "Wayland message too large");
        out.extend_from_slice(&self.object_id.to_le_bytes());
        let word = ((size as u32) << 16) | self.opcode as u32;
        out.extend_from_slice(&word.to_le_bytes());
        out.extend_from_slice(&self.payload);
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.wire_len());
        self.encode(&mut out);
        out
    }
}

/// Decode one message from the front of `bytes`.
///
/// Returns the message and the number of bytes consumed, or `None` if the
/// buffer holds an incomplete message or a malformed header (size smaller
/// than the header). Callers streaming from a socket should wait for more
/// bytes on `None` unless the size field itself is invalid, which
/// [`header_size`] can distinguish.
pub fn decode_message(bytes: &[u8]) -> Option<(Message, usize)> {
    let size = header_size(bytes)?;
    if bytes.len() < size {
        return None;
    }
    let object_id = u32::from_le_bytes(bytes[0..4].try_into().ok()?);
    let word = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    let opcode = (word & 0xFFFF) as u16;
    Some((
        Message {
            object_id,
            opcode,
            payload: bytes[HEADER_LEN..size].to_vec(),
        },
        size,
    ))
}

/// The total size declared by a message header, if a full header is present
/// and the size is sane (>= header, multiple of 4 as the protocol requires
/// of every argument).
pub fn header_size(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < HEADER_LEN {
        return None;
    }
    let word = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    let size = (word >> 16) as usize;
    if size < HEADER_LEN || size % 4 != 0 {
        return None;
    }
    Some(size)
}

/// Builds a message argument payload.
#[derive(Clone, Debug, Default)]
pub struct ArgWriter {
    buf: Vec<u8>,
}

impl ArgWriter {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn uint(&mut self, v: u32) -> &mut Self {
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn int(&mut self, v: i32) -> &mut Self {
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn fixed(&mut self, v: Fixed) -> &mut Self {
        self.int(v.0)
    }
    /// Object reference; 0 is null.
    pub fn object(&mut self, id: u32) -> &mut Self {
        self.uint(id)
    }
    /// Typed `new_id`: just the id (interface known from the signature).
    pub fn new_id(&mut self, id: u32) -> &mut Self {
        self.uint(id)
    }
    /// Generic `new_id` (as in `wl_registry.bind`): interface, version, id.
    pub fn generic_new_id(&mut self, interface: &str, version: u32, id: u32) -> &mut Self {
        self.string(Some(interface));
        self.uint(version);
        self.uint(id)
    }
    pub fn string(&mut self, v: Option<&str>) -> &mut Self {
        match v {
            None => self.uint(0),
            Some(s) => {
                let len = s.len() + 1; // includes NUL
                self.uint(len as u32);
                self.buf.extend_from_slice(s.as_bytes());
                self.buf.push(0);
                self.pad_to_4(len);
                self
            }
        }
    }
    pub fn array(&mut self, v: &[u8]) -> &mut Self {
        self.uint(v.len() as u32);
        self.buf.extend_from_slice(v);
        self.pad_to_4(v.len());
        self
    }
    fn pad_to_4(&mut self, len: usize) {
        let pad = (4 - len % 4) % 4;
        self.buf.extend(std::iter::repeat_n(0u8, pad));
    }
    pub fn finish(self) -> Vec<u8> {
        self.buf
    }
}

/// Reads arguments from a message payload. Every getter returns `None` on
/// truncation or malformed data instead of panicking.
#[derive(Clone, Debug)]
pub struct ArgReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> ArgReader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }
    pub fn is_empty(&self) -> bool {
        self.remaining() == 0
    }
    pub fn uint(&mut self) -> Option<u32> {
        let bytes = self.take(4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    }
    pub fn int(&mut self) -> Option<i32> {
        Some(self.uint()? as i32)
    }
    pub fn fixed(&mut self) -> Option<Fixed> {
        Some(Fixed(self.int()?))
    }
    pub fn object(&mut self) -> Option<u32> {
        self.uint()
    }
    pub fn new_id(&mut self) -> Option<u32> {
        self.uint()
    }
    /// `Ok(None)` inside means a null string; outer `None` means malformed.
    pub fn string(&mut self) -> Option<Option<String>> {
        let len = self.uint()? as usize;
        if len == 0 {
            return Some(None);
        }
        let raw = self.take_padded(len)?;
        if raw.last() != Some(&0) {
            return None;
        }
        let s = std::str::from_utf8(&raw[..len - 1]).ok()?;
        Some(Some(s.to_owned()))
    }
    pub fn array(&mut self) -> Option<Vec<u8>> {
        let len = self.uint()? as usize;
        Some(self.take_padded(len)?.to_vec())
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.remaining() < n {
            return None;
        }
        let out = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Some(out)
    }
    fn take_padded(&mut self, len: usize) -> Option<&'a [u8]> {
        let padded = len.div_ceil(4) * 4;
        let raw = self.take(padded)?;
        Some(&raw[..len])
    }
}

/// Allocates client object ids, reusing ids the compositor has retired via
/// `wl_display.delete_id`.
#[derive(Clone, Debug)]
pub struct IdAllocator {
    next: u32,
    free: Vec<u32>,
}

impl Default for IdAllocator {
    fn default() -> Self {
        Self::new()
    }
}

impl IdAllocator {
    pub fn new() -> Self {
        Self {
            next: FIRST_CLIENT_ID,
            free: Vec::new(),
        }
    }
    pub fn alloc(&mut self) -> u32 {
        if let Some(id) = self.free.pop() {
            return id;
        }
        let id = self.next;
        self.next += 1;
        debug_assert!(self.next < FIRST_SERVER_ID, "client id space exhausted");
        id
    }
    /// Mark an id reusable (after `wl_display.delete_id` for it).
    pub fn release(&mut self, id: u32) {
        if id >= FIRST_CLIENT_ID && id < FIRST_SERVER_ID && !self.free.contains(&id) {
            self.free.push(id);
        }
    }
}

// ---------------------------------------------------------------------------
// Handshake messages
// ---------------------------------------------------------------------------

/// `wl_display.sync(callback_id)` — roundtrip marker.
pub fn encode_sync(callback_id: u32) -> Message {
    let mut w = ArgWriter::new();
    w.new_id(callback_id);
    Message::new(WL_DISPLAY_ID, WL_DISPLAY_SYNC, w.finish())
}

/// `wl_display.get_registry(registry_id)` — first message of the handshake.
pub fn encode_get_registry(registry_id: u32) -> Message {
    let mut w = ArgWriter::new();
    w.new_id(registry_id);
    Message::new(WL_DISPLAY_ID, WL_DISPLAY_GET_REGISTRY, w.finish())
}

/// `wl_registry.bind(name, interface, version, new_id)`.
pub fn encode_bind(
    registry_id: u32,
    name: u32,
    interface: &str,
    version: u32,
    new_id: u32,
) -> Message {
    let mut w = ArgWriter::new();
    w.uint(name);
    w.generic_new_id(interface, version, new_id);
    Message::new(registry_id, WL_REGISTRY_BIND, w.finish())
}

/// A global advertised by the compositor (`wl_registry.global`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Global {
    pub name: u32,
    pub interface: String,
    pub version: u32,
}

/// Events of the handshake phase, decoded from raw messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandshakeEvent {
    /// `wl_display.error`: fatal; compositor disconnects after this.
    DisplayError {
        object_id: u32,
        code: u32,
        message: String,
    },
    /// `wl_display.delete_id`: the id may be reused.
    DeleteId(u32),
    /// `wl_registry.global`.
    Global(Global),
    /// `wl_registry.global_remove`.
    GlobalRemove(u32),
    /// `wl_callback.done`: all prior requests have been processed.
    CallbackDone { callback_id: u32, data: u32 },
    /// Anything else, passed through untouched.
    Other(Message),
}

/// Decode a message as a handshake event. `registry_id` / `callback_id` are
/// the ids the client allocated for those objects; messages for other
/// objects come back as [`HandshakeEvent::Other`]. Malformed payloads for
/// known events also fall back to `Other` so nothing is silently dropped.
pub fn decode_handshake_event(msg: Message, registry_id: u32, callback_id: u32) -> HandshakeEvent {
    let mut r = ArgReader::new(&msg.payload);
    let decoded = match (msg.object_id, msg.opcode) {
        (WL_DISPLAY_ID, WL_DISPLAY_EVENT_ERROR) => (|| {
            Some(HandshakeEvent::DisplayError {
                object_id: r.object()?,
                code: r.uint()?,
                message: r.string()??,
            })
        })(),
        (WL_DISPLAY_ID, WL_DISPLAY_EVENT_DELETE_ID) => r.uint().map(HandshakeEvent::DeleteId),
        (id, WL_REGISTRY_EVENT_GLOBAL) if id == registry_id => (|| {
            Some(HandshakeEvent::Global(Global {
                name: r.uint()?,
                interface: r.string()??,
                version: r.uint()?,
            }))
        })(),
        (id, WL_REGISTRY_EVENT_GLOBAL_REMOVE) if id == registry_id => {
            r.uint().map(HandshakeEvent::GlobalRemove)
        }
        (id, WL_CALLBACK_EVENT_DONE) if id == callback_id => {
            r.uint().map(|data| HandshakeEvent::CallbackDone {
                callback_id: id,
                data,
            })
        }
        _ => None,
    };
    decoded.unwrap_or(HandshakeEvent::Other(msg))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_registry_wire_bytes() {
        // id=1, size=12, opcode=1, new_id=2
        let bytes = encode_get_registry(2).to_bytes();
        assert_eq!(bytes, vec![1, 0, 0, 0, 1, 0, 12, 0, 2, 0, 0, 0]);
    }

    #[test]
    fn sync_roundtrip() {
        let bytes = encode_sync(7).to_bytes();
        let (msg, consumed) = decode_message(&bytes).unwrap();
        assert_eq!(consumed, bytes.len());
        assert_eq!(msg.object_id, WL_DISPLAY_ID);
        assert_eq!(msg.opcode, WL_DISPLAY_SYNC);
        assert_eq!(ArgReader::new(&msg.payload).new_id(), Some(7));
    }

    #[test]
    fn bind_encodes_generic_new_id() {
        let msg = encode_bind(2, 5, "wl_compositor", 6, 3);
        let mut r = ArgReader::new(&msg.payload);
        assert_eq!(r.uint(), Some(5)); // global name
        assert_eq!(r.string(), Some(Some("wl_compositor".to_string())));
        assert_eq!(r.uint(), Some(6)); // version
        assert_eq!(r.new_id(), Some(3));
        assert!(r.is_empty());
        // Payload stays 4-byte aligned.
        assert_eq!(msg.wire_len() % 4, 0);
    }

    #[test]
    fn string_padding_and_null() {
        let mut w = ArgWriter::new();
        w.string(Some("ab")); // len 3 incl NUL + 1 pad
        w.string(None);
        w.uint(42);
        let payload = w.finish();
        assert_eq!(payload.len(), 4 + 4 + 4 + 4);
        let mut r = ArgReader::new(&payload);
        assert_eq!(r.string(), Some(Some("ab".to_string())));
        assert_eq!(r.string(), Some(None));
        assert_eq!(r.uint(), Some(42));
    }

    #[test]
    fn array_and_fixed_roundtrip() {
        let mut w = ArgWriter::new();
        w.array(&[1, 2, 3, 4, 5]);
        w.fixed(Fixed::from_f64(-1.5));
        w.int(-7);
        let payload = w.finish();
        let mut r = ArgReader::new(&payload);
        assert_eq!(r.array(), Some(vec![1, 2, 3, 4, 5]));
        assert_eq!(r.fixed().unwrap().to_f64(), -1.5);
        assert_eq!(r.int(), Some(-7));
        assert_eq!(Fixed::from_int(3).to_int(), 3);
    }

    #[test]
    fn truncated_and_malformed_input() {
        assert_eq!(decode_message(&[]), None);
        assert_eq!(decode_message(&[1, 0, 0, 0, 1, 0]), None); // short header
        let full = encode_get_registry(2).to_bytes();
        assert_eq!(decode_message(&full[..10]), None); // incomplete body
                                                       // Size smaller than header is malformed.
        let mut bad = full.clone();
        bad[6] = 4;
        bad[7] = 0;
        assert_eq!(header_size(&bad), None);
        assert_eq!(decode_message(&bad), None);
        // Reader overruns return None, never panic.
        let mut r = ArgReader::new(&[1, 2]);
        assert_eq!(r.uint(), None);
        let mut r = ArgReader::new(&[100, 0, 0, 0, b'x']);
        assert_eq!(r.string(), None);
    }

    #[test]
    fn concatenated_messages_decode_in_sequence() {
        let mut stream = encode_get_registry(2).to_bytes();
        stream.extend_from_slice(&encode_sync(3).to_bytes());
        let (first, n) = decode_message(&stream).unwrap();
        assert_eq!(first.opcode, WL_DISPLAY_GET_REGISTRY);
        let (second, m) = decode_message(&stream[n..]).unwrap();
        assert_eq!(second.opcode, WL_DISPLAY_SYNC);
        assert_eq!(n + m, stream.len());
    }

    #[test]
    fn registry_global_event_decodes() {
        // Build a wl_registry.global as the compositor would send it.
        let mut w = ArgWriter::new();
        w.uint(9);
        w.string(Some("xdg_wm_base"));
        w.uint(6);
        let msg = Message::new(2, WL_REGISTRY_EVENT_GLOBAL, w.finish());
        let event = decode_handshake_event(msg, 2, 3);
        assert_eq!(
            event,
            HandshakeEvent::Global(Global {
                name: 9,
                interface: "xdg_wm_base".to_string(),
                version: 6,
            })
        );
    }

    #[test]
    fn display_error_and_delete_id_decode() {
        let mut w = ArgWriter::new();
        w.object(4);
        w.uint(1);
        w.string(Some("invalid object"));
        let msg = Message::new(WL_DISPLAY_ID, WL_DISPLAY_EVENT_ERROR, w.finish());
        assert_eq!(
            decode_handshake_event(msg, 2, 3),
            HandshakeEvent::DisplayError {
                object_id: 4,
                code: 1,
                message: "invalid object".to_string(),
            }
        );

        let mut w = ArgWriter::new();
        w.uint(3);
        let msg = Message::new(WL_DISPLAY_ID, WL_DISPLAY_EVENT_DELETE_ID, w.finish());
        assert_eq!(
            decode_handshake_event(msg, 2, 3),
            HandshakeEvent::DeleteId(3)
        );
    }

    #[test]
    fn callback_done_and_unknown_passthrough() {
        let mut w = ArgWriter::new();
        w.uint(12345);
        let msg = Message::new(3, WL_CALLBACK_EVENT_DONE, w.finish());
        assert_eq!(
            decode_handshake_event(msg, 2, 3),
            HandshakeEvent::CallbackDone {
                callback_id: 3,
                data: 12345
            }
        );

        let other = Message::new(99, 4, vec![0, 0, 0, 0]);
        assert_eq!(
            decode_handshake_event(other.clone(), 2, 3),
            HandshakeEvent::Other(other)
        );
    }

    #[test]
    fn id_allocator_reuses_released_ids() {
        let mut ids = IdAllocator::new();
        assert_eq!(ids.alloc(), 2);
        assert_eq!(ids.alloc(), 3);
        assert_eq!(ids.alloc(), 4);
        ids.release(3);
        assert_eq!(ids.alloc(), 3);
        ids.release(1); // wl_display: never reusable
        ids.release(3);
        ids.release(3); // double release is harmless
        assert_eq!(ids.alloc(), 3);
        assert_eq!(ids.alloc(), 5);
    }
}
