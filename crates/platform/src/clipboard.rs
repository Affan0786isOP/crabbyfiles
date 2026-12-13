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

/// Pick the best target to request from another owner, given what it offers.
pub fn best_target<'a>(offered: &[&'a str]) -> Option<&'a str> {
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
    pub fn set(&mut self, text: String) {
        self.text = Some(text);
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
}

impl IncrReceiver {
    pub fn new() -> Self {
        Self::default()
    }
    /// Append one chunk. Returns true when the transfer is complete
    /// (the chunk was the zero-length terminator).
    pub fn push(&mut self, chunk: &[u8]) -> bool {
        if chunk.is_empty() {
            self.done = true;
        } else if !self.done {
            self.data.extend_from_slice(chunk);
        }
        self.done
    }
    pub fn is_done(&self) -> bool {
        self.done
    }
    pub fn into_data(self) -> Vec<u8> {
        self.data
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
}
