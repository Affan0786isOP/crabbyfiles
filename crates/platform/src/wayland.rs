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
        // Saturating: `v << 8` overflowed for |v| >= 2^23 (panic
        // in debug, silent wrap to a wrong coordinate in release).
        Fixed(v.saturating_mul(256))
    }
    pub fn to_int(self) -> i32 {
        self.0 >> 8
    }
    pub fn from_f64(v: f64) -> Self {
        if !v.is_finite() {
            return Fixed(0);
        }
        Fixed((v * 256.0).round().clamp(i32::MIN as f64, i32::MAX as f64) as i32)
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

    /// Whether this message can be represented on the wire at all
    /// (size fits the u16 header field, 4-byte aligned, non-zero
    /// object id).
    pub fn is_wire_valid(&self) -> bool {
        self.object_id != 0 && self.wire_len() <= u16::MAX as usize && self.wire_len() % 4 == 0
    }

    /// Encode, or `None` without touching `out` when the message
    /// cannot be represented. Previously an oversize payload was
    /// silently truncated into the size field in release builds,
    /// corrupting every following message on the stream.
    pub fn try_encode(&self, out: &mut Vec<u8>) -> Option<()> {
        if !self.is_wire_valid() {
            return None;
        }
        let size = self.wire_len();
        out.extend_from_slice(&self.object_id.to_le_bytes());
        let word = ((size as u32) << 16) | self.opcode as u32;
        out.extend_from_slice(&word.to_le_bytes());
        out.extend_from_slice(&self.payload);
        Some(())
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        // Best-effort legacy form: an unrepresentable message is
        // dropped whole rather than emitted corrupt.
        let _ = self.try_encode(out);
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.wire_len().min(u16::MAX as usize));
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
    if object_id == 0 {
        return None; // 0 is the null object, never a sender
    }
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
    /// Largest string/array argument we will encode: a whole
    /// Wayland message is at most 64 KiB, so anything larger can
    /// never be sent and is refused instead of truncated.
    pub const MAX_ARG_BYTES: usize = 60 * 1024;

    pub fn try_string(&mut self, v: Option<&str>) -> Option<&mut Self> {
        match v {
            None => Some(self.uint(0)),
            Some(s) => {
                // Interior NUL would truncate the string at the
                // compositor while we believe we sent it whole.
                if s.len() > Self::MAX_ARG_BYTES || s.contains('\0') {
                    return None;
                }
                let len = s.len() + 1; // includes NUL
                self.uint(len as u32);
                self.buf.extend_from_slice(s.as_bytes());
                self.buf.push(0);
                self.pad_to_4(len);
                Some(self)
            }
        }
    }
    pub fn string(&mut self, v: Option<&str>) -> &mut Self {
        // Legacy infallible form: unencodable strings become null,
        // never a truncated/corrupt argument.
        if self.try_string(v).is_none() {
            self.uint(0);
        }
        self
    }
    pub fn try_array(&mut self, v: &[u8]) -> Option<&mut Self> {
        if v.len() > Self::MAX_ARG_BYTES {
            return None;
        }
        self.uint(v.len() as u32);
        self.buf.extend_from_slice(v);
        self.pad_to_4(v.len());
        Some(self)
    }
    pub fn array(&mut self, v: &[u8]) -> &mut Self {
        if self.try_array(v).is_none() {
            self.uint(0);
        }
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
        if len > ArgWriter::MAX_ARG_BYTES + 1 {
            return None;
        }
        let raw = self.take_padded(len)?;
        if raw.last() != Some(&0) {
            return None;
        }
        let s = std::str::from_utf8(&raw[..len - 1]).ok()?;
        if s.contains('\0') {
            return None; // interior NUL: not a valid Wayland string
        }
        Some(Some(s.to_owned()))
    }
    pub fn array(&mut self) -> Option<Vec<u8>> {
        let len = self.uint()? as usize;
        if len > ArgWriter::MAX_ARG_BYTES {
            return None;
        }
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
        // Checked: on 32-bit, div_ceil*4 overflows for len near
        // u32::MAX (a hostile length word).
        let padded = len.checked_add(3)? & !3;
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
    free_set: std::collections::HashSet<u32>,
}

/// Cap on remembered reusable ids. A compositor spamming
/// `delete_id` for distinct ids must not grow this without bound;
/// ids past the cap are simply leaked (never reused), which is
/// safe because the client id space is huge.
pub const MAX_FREE_IDS: usize = 65_536;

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
            free_set: std::collections::HashSet::new(),
        }
    }
    /// Allocate, or `None` when the client id space is exhausted.
    /// Exhaustion previously walked into the server id range (and
    /// eventually wrapped to 0) in release builds.
    pub fn try_alloc(&mut self) -> Option<u32> {
        if let Some(id) = self.free.pop() {
            self.free_set.remove(&id);
            return Some(id);
        }
        if self.next >= FIRST_SERVER_ID {
            return None;
        }
        let id = self.next;
        self.next += 1;
        Some(id)
    }
    /// Allocate; returns 0 (the null object, unusable on the wire
    /// and rejected by [`Message::try_encode`]) on exhaustion
    /// instead of inventing an id in the server's range.
    pub fn alloc(&mut self) -> u32 {
        self.try_alloc().unwrap_or(0)
    }
    /// Mark an id reusable (after `wl_display.delete_id` for it).
    /// Only ids we actually allocated (`id < next`) are accepted:
    /// a hostile/buggy compositor must not make us "reuse" an id
    /// that is still live or was never ours.
    pub fn release(&mut self, id: u32) {
        if id >= FIRST_CLIENT_ID
            && id < self.next
            && self.free.len() < MAX_FREE_IDS
            && self.free_set.insert(id)
        {
            self.free.push(id);
        }
    }
    pub fn free_count(&self) -> usize {
        self.free.len()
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
    // Trailing bytes mean the payload was not really this event;
    // pass it through as Other instead of half-decoding it.
    let decoded = decoded.filter(|_| r.is_empty());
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

    #[test]
    fn hostile_wire_inputs() {
        assert_eq!(Fixed::from_int(i32::MAX).0, i32::MAX);
        assert_eq!(Fixed::from_f64(f64::NAN), Fixed(0));
        assert_eq!(Fixed::from_f64(1e30).0, i32::MAX);
        // Oversize / unaligned / null-object messages never encode.
        let big = Message::new(2, 0, vec![0u8; 70_000]);
        let mut out = Vec::new();
        assert_eq!(big.try_encode(&mut out), None);
        assert!(out.is_empty() && big.to_bytes().is_empty());
        assert!(!Message::new(0, 0, vec![]).is_wire_valid());
        assert!(!Message::new(2, 0, vec![0u8; 3]).is_wire_valid());
        // Null sender id does not decode.
        let mut bytes = encode_sync(7).to_bytes();
        bytes[0..4].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(decode_message(&bytes), None);
        // Every truncation of a valid message: no panic, no decode
        // until complete.
        let full = encode_bind(2, 5, "wl_compositor", 6, 3).to_bytes();
        for len in 0..full.len() {
            assert_eq!(decode_message(&full[..len]), None, "len {len}");
        }
        // Interior NUL / oversize strings and arrays are refused.
        let mut w = ArgWriter::new();
        assert!(w.try_string(Some("a\0b")).is_none());
        assert!(w
            .try_array(&vec![0u8; ArgWriter::MAX_ARG_BYTES + 1])
            .is_none());
        let mut w = ArgWriter::new();
        w.string(Some("a\0b"));
        assert_eq!(ArgReader::new(&w.finish()).string(), Some(None));
        // Hostile length words in a reader.
        let mut payload = u32::MAX.to_le_bytes().to_vec();
        payload.extend_from_slice(&[0u8; 16]);
        assert_eq!(ArgReader::new(&payload).string(), None);
        assert_eq!(ArgReader::new(&payload).array(), None);
    }

    #[test]
    fn id_allocator_exhaustion_and_forged_release() {
        let mut ids = IdAllocator::new();
        ids.release(500); // never allocated: ignored
        assert_eq!(ids.free_count(), 0);
        let a = ids.alloc();
        ids.release(a);
        ids.release(a); // duplicate release: one copy only
        assert_eq!(ids.free_count(), 1);
        assert_eq!(ids.alloc(), a);
        ids.next = FIRST_SERVER_ID;
        assert_eq!(ids.try_alloc(), None);
        assert_eq!(ids.alloc(), 0);
    }
}
