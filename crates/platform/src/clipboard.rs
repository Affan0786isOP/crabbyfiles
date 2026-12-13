//! Clipboard logic shared by backends: target negotiation + owned-content state.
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
}
