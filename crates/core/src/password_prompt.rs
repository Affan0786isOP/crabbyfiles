//! Password-prompt state machine shared by the Archive GUI
//! and Explorer archive browsing.
//!
//! The core `*_with_password` archive APIs already decrypt
//! ZipCrypto / WinZip AES ZIP entries and AES-256 7z entries
//! (including header-encrypted 7z listing). This module is the
//! GUI-side contract around it: one modal prompt carrying the
//! pending action, a masked input buffer, a wrong-password
//! error state with retry, and cancel.
//!
//! Retention rules (the point of the type):
//! - The typed password lives only in this struct's buffer.
//!   It is never logged, persisted, put in a status string, or
//!   exposed through `Debug` (the impl is hand-written and
//!   redacted).
//! - [`PasswordPrompt::take_password`] hands the bytes to the
//!   caller for exactly one model call and scrubs the buffer;
//!   the caller scrubs its copy after the call
//!   ([`scrub_password`]). A rejected attempt therefore starts
//!   from an empty field, and a successful one leaves nothing
//!   behind: the next encrypted operation prompts again.
//! - Cancel and drop scrub the buffer too (best-effort: the
//!   bytes are overwritten before the allocation is released;
//!   this is not a guarantee against a hostile process reading
//!   freed memory, and is not claimed as one).

use crate::archive::ArchiveError;

/// Cap on typed password length. Real archive passwords are far
/// shorter; the cap keeps a stuck key / huge paste from growing
/// the buffer without bound.
pub const MAX_PASSWORD_CHARS: usize = 1024;

/// Best-effort overwrite of password bytes before release.
pub fn scrub_password(bytes: &mut [u8]) {
    bytes.fill(0);
    std::hint::black_box(bytes);
}

/// Whether `err` is the model asking for a password (encrypted
/// entry/header, none supplied). The GUI prompts on exactly
/// this; undecryptable formats (ZIP strong, compressed RAR)
/// refuse with a
/// different message and must NOT prompt for a password that
/// cannot help.
pub fn password_required(err: &ArchiveError) -> bool {
    err.to_string().contains("password required")
}

/// Whether `err` means the supplied password was rejected.
/// ZIP verifies (check byte / password-verification + HMAC +
/// CRC); 7z has no verifier, so its message is honestly
/// "wrong password or corrupt ..." — both contain the marker.
/// The GUI keeps the prompt open with this error for retry;
/// any other failure closes the prompt and is reported as-is.
pub fn wrong_password(err: &ArchiveError) -> bool {
    err.to_string().contains("wrong password")
}

/// The wrong-password error value, for callers whose model
/// API reports failure in-band (integrity test results) rather
/// than as an `Err`: lets them share the prompt's reject path
/// and [`wrong_password`] classification.
pub fn wrong_password_error() -> ArchiveError {
    ArchiveError::Invalid("wrong password or corrupt encrypted entry")
}

/// One modal password prompt plus the action waiting on it.
/// `A` is the GUI's pending-action type (open / preview /
/// extract / test); the prompt itself is format-agnostic.
pub struct PasswordPrompt<A> {
    action: Option<A>,
    /// Dialog heading, e.g. "Password required".
    pub title: String,
    /// What is protected and what will happen, e.g.
    /// "docs/secret.txt in mixed.zip is password-protected."
    /// Never contains the password.
    pub detail: String,
    input: String,
    error: Option<String>,
    attempts: u32,
}

impl<A> PasswordPrompt<A> {
    pub fn new(action: A, title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            action: Some(action),
            title: title.into(),
            detail: detail.into(),
            input: String::new(),
            error: None,
            attempts: 0,
        }
    }

    pub fn action(&self) -> &A {
        self.action.as_ref().expect("action present until cancel")
    }

    /// Failed submissions so far (0 on first showing).
    pub fn attempts(&self) -> u32 {
        self.attempts
    }

    /// Wrong-password message from the last attempt, if any.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_empty(&self) -> bool {
        self.input.is_empty()
    }

    pub fn char_count(&self) -> usize {
        self.input.chars().count()
    }

    /// The only rendering of the input the GUI may draw: one
    /// bullet per character, never the characters themselves.
    pub fn masked(&self) -> String {
        "\u{2022}".repeat(self.char_count())
    }

    /// Append typed/pasted text. Control characters (including
    /// newlines from a paste) are dropped, so Enter/Tab can
    /// never sneak into the password; length is capped.
    pub fn push_str(&mut self, text: &str) {
        for ch in text.chars() {
            if ch.is_control() {
                continue;
            }
            if self.char_count() >= MAX_PASSWORD_CHARS {
                break;
            }
            self.input.push(ch);
        }
    }

    /// Replace the whole input (AT EditableText SetTextContents):
    /// the old bytes are scrubbed before the new text lands, and
    /// the same control-character/length rules as typing apply.
    /// The replacement is never echoed back through any getter.
    pub fn replace(&mut self, text: &str) {
        self.scrub_input();
        self.push_str(text);
    }

    pub fn backspace(&mut self) {
        // Scrub the last character's bytes before truncating,
        // so a deleted character does not linger in the
        // allocation past the new length. (Zero bytes are valid
        // UTF-8, so the string stays well-formed throughout.)
        if let Some((start, ch)) = self.input.char_indices().next_back() {
            let end = start + ch.len_utf8();
            let buf = unsafe { self.input.as_bytes_mut() };
            scrub_password(&mut buf[start..end]);
            self.input.truncate(start);
        }
    }

    fn scrub_input(&mut self) {
        let buf = unsafe { self.input.as_bytes_mut() };
        scrub_password(buf);
        self.input.clear();
    }

    /// Take the password bytes for one model call, scrubbing
    /// the prompt's buffer and clearing any prior error. The
    /// prompt (and its pending action) stays alive so a
    /// wrong-password result can [`reject`](Self::reject) back
    /// into it for retry; on success the caller drops it.
    /// Empty input is a real submission (empty passwords
    /// exist), not a cancel.
    pub fn take_password(&mut self) -> Vec<u8> {
        let bytes = self.input.as_bytes().to_vec();
        self.scrub_input();
        self.error = None;
        bytes
    }

    /// Record a rejected attempt: error state shown, input
    /// already empty (taken), attempt counted. Returns the
    /// attempt count for status text.
    pub fn reject(&mut self, message: impl Into<String>) -> u32 {
        self.scrub_input();
        self.attempts += 1;
        self.error = Some(message.into());
        self.attempts
    }

    /// Cancel: scrub and hand the pending action back so the
    /// caller can report honestly what did not happen.
    pub fn cancel(mut self) -> A {
        self.scrub_input();
        self.action.take().expect("action present until cancel")
    }
}

impl<A> Drop for PasswordPrompt<A> {
    fn drop(&mut self) {
        self.scrub_input();
    }
}

impl<A> std::fmt::Debug for PasswordPrompt<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PasswordPrompt")
            .field("title", &self.title)
            .field("attempts", &self.attempts)
            .field("has_error", &self.error.is_some())
            .field("password", &"<redacted>")
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt() -> PasswordPrompt<&'static str> {
        PasswordPrompt::new("preview", "Password required", "secret.txt is protected.")
    }

    #[test]
    fn masking_never_shows_the_password() {
        let mut p = prompt();
        p.push_str("correct horse");
        assert_eq!(p.char_count(), 13);
        assert_eq!(p.masked(), "\u{2022}".repeat(13));
        assert!(!p.masked().contains("correct"));
        // Debug is redacted too (logs/status can never leak it).
        let dbg = format!("{p:?}");
        assert!(dbg.contains("<redacted>"), "{dbg}");
        assert!(!dbg.contains("correct"), "{dbg}");
        // Multi-byte characters mask as one bullet each.
        p.push_str("é🔑");
        assert_eq!(p.masked().chars().count(), 15);
    }

    #[test]
    fn submit_takes_bytes_and_leaves_nothing_retained() {
        let mut p = prompt();
        p.push_str("hunter2");
        let mut bytes = p.take_password();
        assert_eq!(bytes, b"hunter2");
        // Buffer scrubbed/emptied: a second take gets nothing,
        // and the field renders empty.
        assert!(p.is_empty());
        assert_eq!(p.masked(), "");
        assert!(p.take_password().is_empty());
        scrub_password(&mut bytes);
        assert!(bytes.iter().all(|b| *b == 0));
    }

    #[test]
    fn wrong_password_reject_keeps_prompt_for_retry() {
        let mut p = prompt();
        p.push_str("wrong");
        let _ = p.take_password();
        assert_eq!(p.reject("Wrong password. Try again."), 1);
        assert_eq!(p.attempts(), 1);
        assert_eq!(p.error(), Some("Wrong password. Try again."));
        assert!(p.is_empty(), "retry starts from an empty field");
        assert_eq!(*p.action(), "preview", "pending action survives retry");
        // Retry with the right password clears the error.
        p.push_str("right");
        assert_eq!(p.take_password(), b"right");
        assert_eq!(p.error(), None);
        assert_eq!(p.attempts(), 1);
    }

    #[test]
    fn cancel_returns_action_and_discards_input() {
        let mut p = prompt();
        p.push_str("never used");
        assert_eq!(p.cancel(), "preview");
    }

    #[test]
    fn editing_filters_controls_and_caps_length() {
        let mut p = prompt();
        p.push_str("a\nb\tc\r");
        assert_eq!(p.take_password(), b"abc");
        p.push_str(&"x".repeat(MAX_PASSWORD_CHARS + 50));
        assert_eq!(p.char_count(), MAX_PASSWORD_CHARS);
        p.backspace();
        assert_eq!(p.char_count(), MAX_PASSWORD_CHARS - 1);
        // Backspace on empty is a no-op, not a panic.
        let mut q = prompt();
        q.backspace();
        assert!(q.is_empty());
    }

    #[test]
    fn replace_scrubs_old_and_applies_typing_rules() {
        let mut p = prompt();
        p.push_str("old-password");
        p.replace("new\npass");
        assert_eq!(p.char_count(), 7);
        assert_eq!(p.take_password(), b"newpass");
        p.replace("");
        assert!(p.is_empty());
    }

    #[test]
    fn empty_password_is_a_submission_not_a_cancel() {
        let mut p = prompt();
        assert!(p.take_password().is_empty());
        assert_eq!(*p.action(), "preview");
    }

    #[test]
    fn error_classification_matches_model_messages() {
        let required = ArchiveError::Unsupported("password-protected entry (password required)");
        assert!(password_required(&required));
        assert!(!wrong_password(&required));
        for msg in [
            "wrong password for encrypted zip entry",
            "wrong password or corrupt encrypted zip entry",
            "wrong password or corrupt encrypted 7z entry",
            "wrong password or corrupt encrypted 7z header",
        ] {
            let err = ArchiveError::Invalid(msg);
            assert!(wrong_password(&err), "{msg}");
            assert!(!password_required(&err), "{msg}");
        }
        // Undecryptable formats must not prompt.
        for err in [
            ArchiveError::Unsupported("ZIP strong-encryption entry"),
            ArchiveError::Unsupported(
                "password-protected entry (decryption not supported for this format)",
            ),
            ArchiveError::Invalid("truncated zip"),
        ] {
            assert!(!password_required(&err), "{err}");
            assert!(!wrong_password(&err), "{err}");
        }
    }

    #[test]
    fn prompt_round_trip_against_real_encrypted_zip() {
        // End to end at the state-machine level: core asks,
        // wrong password rejects, right password reads, and
        // nothing is retained for the next operation.
        use crate::archive::read_archive_entry_with_password;
        use crate::zipcrypto::test_fixtures::{build_zip, FixtureEntry};
        let bytes = build_zip(&[FixtureEntry::encrypted(
            "secret.txt",
            b"classified contents",
            b"correct horse",
        )]);

        let err = read_archive_entry_with_password(&bytes, 0, None).unwrap_err();
        assert!(password_required(&err), "{err}");

        let mut p = PasswordPrompt::new(0usize, "Password required", "secret.txt");
        p.push_str("wrong");
        let mut pw = p.take_password();
        let err = read_archive_entry_with_password(&bytes, 0, Some(&pw)).unwrap_err();
        scrub_password(&mut pw);
        assert!(wrong_password(&err), "{err}");
        p.reject("Wrong password. Try again.");

        p.push_str("correct horse");
        let mut pw = p.take_password();
        let data = read_archive_entry_with_password(&bytes, 0, Some(&pw)).unwrap();
        scrub_password(&mut pw);
        assert_eq!(data, b"classified contents");
        assert!(p.is_empty());
        drop(p);
        // No retention: reading again without a password asks again.
        assert!(password_required(
            &read_archive_entry_with_password(&bytes, 0, None).unwrap_err()
        ));
    }
}
