//! Clipboard logic shared by backends: target negotiation, owned-content
//! state, and the ICCCM INCR incremental-transfer state machines.
//! The X11 backend serves/consumes selections; this module is display-free.

/// Targets we offer when we own the clipboard, in preference order.
pub const OFFERED_TARGETS: [&str; 4] = [
    "TARGETS",
    "UTF8_STRING",
    "text/plain;charset=utf-8",
    "STRING",
];

/// Hard cap on clipboard payloads we own or accept. A selection
/// owner is another process: without a cap a hostile/buggy owner
/// can stream INCR chunks (or offer a giant property) until we
/// OOM. 64 MiB covers text and ordinary images.
pub const MAX_CLIPBOARD_BYTES: usize = 64 * 1024 * 1024;
/// Cap on TARGETS entries scanned (a real owner offers a handful).
pub const MAX_OFFERED_TARGETS: usize = 1024;

/// Pick the best target to request from another owner, given what it offers.
pub fn best_target<'a>(offered: &[&'a str]) -> Option<&'a str> {
    let offered = &offered[..offered.len().min(MAX_OFFERED_TARGETS)];
    for want in [
        "UTF8_STRING",
        "text/plain;charset=utf-8",
        "text/plain",
        "STRING",
        "TEXT",
    ] {
        if let Some(found) = offered.iter().find(|&&o| o == want) {
            return Some(found);
        }
    }
    None
}

/// Whether a requested target can be served from owned text.
pub fn can_serve(target: &str) -> bool {
    OFFERED_TARGETS.contains(&target) || target == "TEXT" || target == "text/plain"
}

/// Owned clipboard content state (what we serve on SelectionRequest).
#[derive(Clone, Debug, Default)]
pub struct OwnedClipboard {
    text: Option<String>,
}

impl OwnedClipboard {
    pub fn new() -> Self {
        Self::default()
    }
    /// Own `text`; oversize text is refused (and previous content
    /// cleared, so we never serve stale text the caller believes
    /// it replaced). Returns whether it was accepted.
    pub fn try_set(&mut self, text: String) -> bool {
        if text.len() > MAX_CLIPBOARD_BYTES {
            self.text = None;
            return false;
        }
        self.text = Some(text);
        true
    }
    pub fn set(&mut self, text: String) {
        let _ = self.try_set(text);
    }
    pub fn clear(&mut self) {
        self.text = None;
    }
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }
    pub fn owns(&self) -> bool {
        self.text.is_some()
    }

    /// Bytes to serve for a target, or None to refuse the conversion.
    /// TARGETS is served by the backend as an atom list, not bytes.
    pub fn serve(&self, target: &str) -> Option<Vec<u8>> {
        let text = self.text.as_ref()?;
        if can_serve(target) && target != "TARGETS" {
            Some(text.as_bytes().to_vec())
        } else {
            None
        }
    }
}

/// Payloads larger than this are served via INCR instead of one property
/// change (ICCCM: owners must use INCR when the data exceeds the server's
/// maximum request length; 256 KiB is safely below every server's limit
/// while keeping ordinary pastes single-shot).
pub const INCR_THRESHOLD: usize = 256 * 1024;
/// Bytes per INCR chunk.
pub const INCR_CHUNK: usize = 64 * 1024;

/// Sending side of an INCR transfer. The owner first sets the property to
/// type INCR with the total size, then, each time the requestor deletes
/// the property, replaces it with the next chunk; a zero-length chunk
/// ends the transfer.
#[derive(Clone, Debug)]
pub struct IncrSender {
    data: Vec<u8>,
    offset: usize,
    sent_final: bool,
}

impl IncrSender {
    pub fn new(data: Vec<u8>) -> Self {
        Self {
            data,
            offset: 0,
            sent_final: false,
        }
    }
    /// Total size to announce in the initial INCR property.
    pub fn total(&self) -> usize {
        self.data.len()
    }
    /// Next chunk to write, or `None` once the terminating empty chunk
    /// has been handed out.
    pub fn next_chunk(&mut self) -> Option<&[u8]> {
        if self.sent_final {
            return None;
        }
        if self.offset >= self.data.len() {
            self.sent_final = true;
            return Some(&[]);
        }
        let end = (self.offset + INCR_CHUNK).min(self.data.len());
        let chunk = &self.data[self.offset..end];
        self.offset = end;
        Some(chunk)
    }
    pub fn is_done(&self) -> bool {
        self.sent_final
    }
}

/// Receiving side of an INCR transfer: append chunks as they arrive;
/// an empty chunk completes the transfer.
#[derive(Clone, Debug, Default)]
pub struct IncrReceiver {
    data: Vec<u8>,
    done: bool,
    failed: bool,
    /// Total announced by the owner in the INCR property, when the
    /// backend read it. Chunks beyond it are a protocol violation.
    expected: Option<usize>,
}

impl IncrReceiver {
    pub fn new() -> Self {
        Self::default()
    }
    /// Receiver that also enforces the owner's announced total:
    /// an announced total over the cap fails immediately, and
    /// delivering more (or finishing with less) fails the transfer
    /// instead of delivering truncated/overlong data as complete.
    pub fn with_expected_total(expected: usize) -> Self {
        Self {
            failed: expected > MAX_CLIPBOARD_BYTES,
            expected: Some(expected),
            ..Self::default()
        }
    }
    /// Append one chunk. Returns true when the transfer is
    /// complete (terminator seen) *or* has failed; check
    /// [`Self::is_failed`] to tell them apart. Oversize data is
    /// dropped as it arrives so memory stays capped.
    pub fn push(&mut self, chunk: &[u8]) -> bool {
        if self.done || self.failed {
            return true;
        }
        if chunk.is_empty() {
            if self.expected.is_some_and(|e| e != self.data.len()) {
                self.failed = true;
                self.data = Vec::new();
            } else {
                self.done = true;
            }
            return true;
        }
        let over_cap = self.data.len().saturating_add(chunk.len()) > MAX_CLIPBOARD_BYTES;
        let over_expected = self
            .expected
            .is_some_and(|e| self.data.len().saturating_add(chunk.len()) > e);
        if over_cap || over_expected {
            self.failed = true;
            self.data = Vec::new();
            return true;
        }
        self.data.extend_from_slice(chunk);
        false
    }
    pub fn is_done(&self) -> bool {
        self.done
    }
    pub fn is_failed(&self) -> bool {
        self.failed
    }
    pub fn len(&self) -> usize {
        self.data.len()
    }
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
    /// Received bytes; empty when the transfer failed.
    pub fn into_data(self) -> Vec<u8> {
        if self.failed {
            Vec::new()
        } else {
            self.data
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_negotiation() {
        assert_eq!(best_target(&["STRING", "UTF8_STRING"]), Some("UTF8_STRING"));
        assert_eq!(best_target(&["text/plain"]), Some("text/plain"));
        assert_eq!(best_target(&["image/png"]), None);
        assert!(can_serve("UTF8_STRING") && can_serve("TARGETS") && !can_serve("image/png"));
    }

    #[test]
    fn owned_state() {
        let mut c = OwnedClipboard::new();
        assert!(!c.owns() && c.serve("UTF8_STRING").is_none());
        c.set("hello".into());
        assert!(c.owns());
        assert_eq!(c.serve("UTF8_STRING"), Some(b"hello".to_vec()));
        assert_eq!(c.serve("TARGETS"), None); // atom list, handled by backend
        assert_eq!(c.serve("image/png"), None);
        c.clear();
        assert!(!c.owns());
    }

    #[test]
    fn incr_round_trip() {
        // Just over a chunk boundary, plus an exact-multiple size.
        for size in [INCR_CHUNK + 1, INCR_CHUNK * 3, 1, 0] {
            let data: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            let mut sender = IncrSender::new(data.clone());
            assert_eq!(sender.total(), size);
            let mut receiver = IncrReceiver::new();
            let mut chunks = 0;
            while let Some(chunk) = sender.next_chunk() {
                assert!(chunk.len() <= INCR_CHUNK);
                chunks += 1;
                if receiver.push(chunk) {
                    break;
                }
            }
            assert!(receiver.is_done() && sender.is_done());
            assert_eq!(receiver.into_data(), data);
            // Full chunks + terminator (a partial chunk still needs one).
            assert_eq!(chunks, size.div_ceil(INCR_CHUNK) + 1);
            assert!(sender.next_chunk().is_none());
        }
    }

    #[test]
    fn incr_receiver_caps_and_expected_total() {
        let mut r = IncrReceiver::with_expected_total(5);
        assert!(!r.push(b"ab"));
        assert!(r.push(b"cdef")); // over announced total -> fail
        assert!(r.is_failed() && !r.is_done());
        assert!(r.into_data().is_empty());
        let mut r = IncrReceiver::with_expected_total(5);
        assert!(!r.push(b"ab"));
        assert!(r.push(b"")); // terminator early -> fail, not truncated paste
        assert!(r.is_failed());
        let mut r = IncrReceiver::with_expected_total(MAX_CLIPBOARD_BYTES + 1);
        assert!(r.is_failed());
        assert!(r.push(b"x"));
        // Unannounced stream is still capped (simulate with a
        // chunk that would cross the cap without allocating it:
        // expected-total path above covers the arithmetic; here a
        // small receiver accepts then terminates normally).
        let mut r = IncrReceiver::new();
        assert!(!r.push(b"hello"));
        assert!(r.push(b""));
        assert!(r.is_done() && !r.is_failed());
        assert_eq!(r.into_data(), b"hello");
        // Chunks after terminator are ignored.
        let mut r = IncrReceiver::new();
        assert!(r.push(b""));
        assert!(r.push(b"late"));
        assert!(r.into_data().is_empty());
    }

    #[test]
    fn owned_oversize_refused_and_targets_capped() {
        let mut c = OwnedClipboard::new();
        assert!(c.try_set("ok".into()));
        assert!(!c.try_set("x".repeat(MAX_CLIPBOARD_BYTES + 1)));
        assert!(!c.owns());
        let many: Vec<&str> = std::iter::repeat_n("image/png", MAX_OFFERED_TARGETS + 10)
            .chain(["UTF8_STRING"])
            .collect();
        assert_eq!(best_target(&many), None); // beyond scan cap
    }
}
