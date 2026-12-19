//! In-window TOTP enroll/verify entry form: the GUI counterpart
//! of the headless `--totp-enroll` / `--totp-verify` path.
//!
//! This module is the testable state machine behind the dialog
//! in `main.rs`; it contains no drawing and no cryptography of
//! its own. Submitting calls exactly the landed core
//! ([`crate::totp_verify::enroll_from_vault`] /
//! [`crate::totp_verify::verify_from_vault`]), so the GUI
//! inherits its contract unchanged: vault unlock with the
//! master password, MAC-bound replay persistence before any
//! acceptance is reported, persisted throttling, and
//! fail-closed errors for missing/corrupt/foreign state, a
//! locked or unreadable vault, or an unknown entry.
//!
//! Secret handling:
//! - The master password and the code are only ever exposed
//!   masked ([`TotpEntryForm::masked_password`] /
//!   [`TotpEntryForm::masked_code`]); there is no accessor that
//!   returns them, and `Debug` redacts them.
//! - Every submit attempt — success, rejection, lockout,
//!   validation failure, missing state directory — wipes and
//!   clears both secret fields before returning. Cancelling or
//!   dropping the form wipes them too. The entry id is not a
//!   secret and is kept so a retry does not retype it.
//! - Messages carry no password, code, counter or secret. The
//!   `Failed` message passes through the core error, which by
//!   its own contract never echoes secret material.
//!
//! Local validation (entry id shape, non-empty password, code
//! is 6–8 digits) happens before the core is called, so an
//! obvious typo does not consume a throttled attempt or a
//! replay counter. A well-formed but wrong code still goes to
//! the core and counts toward throttling, exactly as headless.

use std::path::Path;

use crate::totp_verify::{self, TotpVerifyOutcome};

/// Bounds mirroring the headless stdin reader (4096 bytes) and
/// the vault entry-id space, so the GUI cannot build an input
/// the headless path would refuse as oversized.
const MAX_PASSWORD_BYTES: usize = 4096;
const MAX_ENTRY_ID_DIGITS: usize = 20;
/// Stored TOTP parameters allow 6–8 digits (see
/// [`crate::vault::TotpParams`]); the form accepts that range
/// and lets the core judge the exact length for the entry.
const MIN_CODE_DIGITS: usize = 6;
const MAX_CODE_DIGITS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TotpFormMode {
    Enroll,
    Verify,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TotpFormField {
    EntryId,
    Password,
    Code,
}

/// Outcome of one submit attempt, for display. Never carries
/// the password, the code, a counter, or secret material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TotpFormMessage {
    Enrolled(u64),
    Accepted(u64),
    Rejected(u64),
    Replay(u64),
    LockedOut {
        entry_id: u64,
        retry_after_secs: u64,
    },
    InvalidEntryId,
    PasswordRequired,
    InvalidCode,
    NoStateDir,
    Failed(String),
}

impl TotpFormMessage {
    pub fn is_success(&self) -> bool {
        matches!(
            self,
            TotpFormMessage::Enrolled(_) | TotpFormMessage::Accepted(_)
        )
    }

    /// Short audit-log label. Fixed strings only: the audit log
    /// must never receive the error text, let alone a secret.
    pub fn audit_label(&self) -> &'static str {
        match self {
            TotpFormMessage::Enrolled(_) => "enrolled",
            TotpFormMessage::Accepted(_) => "accepted",
            TotpFormMessage::Rejected(_) => "rejected",
            TotpFormMessage::Replay(_) => "replay refused",
            TotpFormMessage::LockedOut { .. } => "locked out",
            TotpFormMessage::InvalidEntryId => "invalid entry id",
            TotpFormMessage::PasswordRequired => "password required",
            TotpFormMessage::InvalidCode => "invalid code shape",
            TotpFormMessage::NoStateDir => "no state directory",
            TotpFormMessage::Failed(_) => "failed closed",
        }
    }

    /// Entry id the attempt named, when it parsed as one.
    pub fn entry_id(&self) -> Option<u64> {
        match self {
            TotpFormMessage::Enrolled(id)
            | TotpFormMessage::Accepted(id)
            | TotpFormMessage::Rejected(id)
            | TotpFormMessage::Replay(id)
            | TotpFormMessage::LockedOut { entry_id: id, .. } => Some(*id),
            _ => None,
        }
    }
}

pub struct TotpEntryForm {
    mode: TotpFormMode,
    entry_id: String,
    password: String,
    code: String,
    focus: TotpFormField,
    message: Option<TotpFormMessage>,
}

impl std::fmt::Debug for TotpEntryForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TotpEntryForm")
            .field("mode", &self.mode)
            .field("entry_id", &self.entry_id)
            .field("password", &"<redacted>")
            .field("code", &"<redacted>")
            .field("focus", &self.focus)
            .field("message", &self.message)
            .finish()
    }
}

impl Drop for TotpEntryForm {
    fn drop(&mut self) {
        wipe(&mut self.password);
        wipe(&mut self.code);
    }
}

fn wipe(s: &mut String) {
    // Best-effort, same caveat as the vault: overwrite the
    // live bytes before clearing so the secret does not linger
    // in the freed allocation.
    unsafe {
        for b in s.as_bytes_mut() {
            std::ptr::write_volatile(b, 0);
        }
    }
    s.clear();
}

impl TotpEntryForm {
    pub fn new(mode: TotpFormMode) -> Self {
        Self {
            mode,
            entry_id: String::new(),
            password: String::new(),
            code: String::new(),
            focus: TotpFormField::EntryId,
            message: None,
        }
    }

    pub fn mode(&self) -> TotpFormMode {
        self.mode
    }

    pub fn focus(&self) -> TotpFormField {
        self.focus
    }

    pub fn message(&self) -> Option<&TotpFormMessage> {
        self.message.as_ref()
    }

    /// The entry id as typed. Not a secret.
    pub fn entry_id_text(&self) -> &str {
        &self.entry_id
    }

    /// Masked password for display: one `*` per character,
    /// capped so a long password does not overflow the field.
    pub fn masked_password(&self) -> String {
        "*".repeat(self.password.chars().count().min(48))
    }

    /// Masked code for display. A one-time code is still a
    /// credential while valid, so it is never echoed either.
    pub fn masked_code(&self) -> String {
        "*".repeat(self.code.chars().count())
    }

    pub fn password_is_empty(&self) -> bool {
        self.password.is_empty()
    }

    pub fn code_is_empty(&self) -> bool {
        self.code.is_empty()
    }

    /// Fields in tab order for this mode (enroll has no code).
    fn fields(&self) -> &'static [TotpFormField] {
        match self.mode {
            TotpFormMode::Enroll => &[TotpFormField::EntryId, TotpFormField::Password],
            TotpFormMode::Verify => &[
                TotpFormField::EntryId,
                TotpFormField::Password,
                TotpFormField::Code,
            ],
        }
    }

    pub fn set_focus(&mut self, field: TotpFormField) {
        if self.fields().contains(&field) {
            self.focus = field;
        }
    }

    pub fn focus_next(&mut self) {
        let fields = self.fields();
        let at = fields.iter().position(|f| *f == self.focus).unwrap_or(0);
        self.focus = fields[(at + 1) % fields.len()];
    }

    pub fn focus_prev(&mut self) {
        let fields = self.fields();
        let at = fields.iter().position(|f| *f == self.focus).unwrap_or(0);
        self.focus = fields[(at + fields.len() - 1) % fields.len()];
    }

    /// Route one typed character into the focused field.
    /// Returns false when the character is refused for that
    /// field (non-digit in id/code, control character or the
    /// length bound in the password).
    pub fn push_char(&mut self, c: char) -> bool {
        match self.focus {
            TotpFormField::EntryId => {
                if c.is_ascii_digit() && self.entry_id.len() < MAX_ENTRY_ID_DIGITS {
                    self.entry_id.push(c);
                    true
                } else {
                    false
                }
            }
            TotpFormField::Password => {
                if !c.is_control() && self.password.len() + c.len_utf8() <= MAX_PASSWORD_BYTES {
                    self.password.push(c);
                    true
                } else {
                    false
                }
            }
            TotpFormField::Code => {
                if self.mode == TotpFormMode::Verify
                    && c.is_ascii_digit()
                    && self.code.len() < MAX_CODE_DIGITS
                {
                    self.code.push(c);
                    true
                } else {
                    false
                }
            }
        }
    }

    pub fn backspace(&mut self) {
        match self.focus {
            TotpFormField::EntryId => {
                self.entry_id.pop();
            }
            TotpFormField::Password => {
                // Overwrite the removed character's bytes too,
                // not just the live string.
                if let Some(c) = self.password.chars().last() {
                    let start = self.password.len() - c.len_utf8();
                    unsafe {
                        for b in self.password.as_bytes_mut()[start..].iter_mut() {
                            std::ptr::write_volatile(b, 0);
                        }
                    }
                }
                self.password.pop();
            }
            TotpFormField::Code => {
                self.code.pop();
            }
        }
    }

    /// Wipe and clear both secret fields (cancel path; submit
    /// does this itself on every outcome).
    pub fn clear_secrets(&mut self) {
        wipe(&mut self.password);
        wipe(&mut self.code);
    }

    fn parse_entry_id(&self) -> Option<u64> {
        // Canonical decimal, same shape the CLI parser accepts:
        // no sign, no leading zeros, no zero id.
        if self.entry_id.is_empty()
            || (self.entry_id.len() > 1 && self.entry_id.starts_with('0'))
            || !self.entry_id.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        match self.entry_id.parse::<u64>() {
            Ok(id) if id > 0 => Some(id),
            _ => None,
        }
    }

    /// Submit through the landed core. `state_dir` is the
    /// Security Center state directory holding `vault.crabvault`
    /// and the replay/throttle state; `None` fails closed
    /// without calling the core. Both secret fields are wiped
    /// and cleared on every outcome, before this returns.
    pub fn submit(&mut self, state_dir: Option<&Path>, now_unix: u64) -> TotpFormMessage {
        let message = self.submit_inner(state_dir, now_unix);
        self.clear_secrets();
        // Land focus where the retry starts: the id when it did
        // not parse, otherwise the (now cleared) password.
        self.focus = match message {
            TotpFormMessage::InvalidEntryId => TotpFormField::EntryId,
            _ => TotpFormField::Password,
        };
        self.message = Some(message.clone());
        message
    }

    fn submit_inner(&mut self, state_dir: Option<&Path>, now_unix: u64) -> TotpFormMessage {
        let Some(entry_id) = self.parse_entry_id() else {
            return TotpFormMessage::InvalidEntryId;
        };
        if self.password.is_empty() {
            return TotpFormMessage::PasswordRequired;
        }
        if self.mode == TotpFormMode::Verify
            && !(MIN_CODE_DIGITS..=MAX_CODE_DIGITS).contains(&self.code.len())
        {
            // Shape only; the core counts a well-formed wrong
            // code toward throttling exactly as headless does.
            return TotpFormMessage::InvalidCode;
        }
        let Some(dir) = state_dir else {
            return TotpFormMessage::NoStateDir;
        };
        match self.mode {
            TotpFormMode::Enroll => {
                match totp_verify::enroll_from_vault(
                    dir,
                    self.password.as_bytes(),
                    entry_id,
                    now_unix,
                ) {
                    Ok(()) => TotpFormMessage::Enrolled(entry_id),
                    Err(e) => TotpFormMessage::Failed(e),
                }
            }
            TotpFormMode::Verify => match totp_verify::verify_from_vault(
                dir,
                self.password.as_bytes(),
                entry_id,
                &self.code,
                now_unix,
            ) {
                Ok(TotpVerifyOutcome::Accepted) => TotpFormMessage::Accepted(entry_id),
                Ok(TotpVerifyOutcome::Rejected) => TotpFormMessage::Rejected(entry_id),
                Ok(TotpVerifyOutcome::Replay) => TotpFormMessage::Replay(entry_id),
                Ok(TotpVerifyOutcome::LockedOut { retry_after_secs }) => {
                    TotpFormMessage::LockedOut {
                        entry_id,
                        retry_after_secs,
                    }
                }
                Err(e) => TotpFormMessage::Failed(e),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::{UnlockedVault, VaultEntry};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    const SECRET: &[u8] = b"12345678901234567890";
    const NOW: u64 = 1_700_000_010;
    const MASTER: &str = "correct horse battery staple";

    fn temp_dir(name: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("crabby-totp-gui-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn type_text(form: &mut TotpEntryForm, text: &str) {
        for c in text.chars() {
            assert!(form.push_char(c), "refused {c:?}");
        }
    }

    fn fill(form: &mut TotpEntryForm, entry_id: &str, password: &str, code: &str) {
        form.set_focus(TotpFormField::EntryId);
        type_text(form, entry_id);
        form.set_focus(TotpFormField::Password);
        type_text(form, password);
        if form.mode() == TotpFormMode::Verify {
            form.set_focus(TotpFormField::Code);
            type_text(form, code);
        }
    }

    fn vault_with_totp_entry(dir: &Path) -> u64 {
        let mut rng = crate::vault::OsRandom;
        let mut unlocked = UnlockedVault::create(MASTER.as_bytes(), &mut rng, NOW).unwrap();
        let mut e = VaultEntry::new_login("Example Bank", "user@example.com", "pw", NOW);
        e.totp_secret_base32 = Some(crate::totp::base32_encode(SECRET));
        let id = unlocked.add(e, NOW).unwrap();
        let sealed = unlocked.seal(&mut rng).unwrap();
        drop(unlocked);
        crate::vault::save_sealed(&dir.join("vault.crabvault"), &sealed).unwrap();
        id
    }

    fn code_at(unix: u64) -> String {
        crate::totp::totp_at(SECRET, unix, 30, 6, crate::totp::TotpAlgorithm::Sha1).unwrap()
    }

    #[test]
    fn typing_routes_by_field_and_secrets_stay_masked() {
        let mut form = TotpEntryForm::new(TotpFormMode::Verify);
        // Entry id and code take digits only, bounded.
        assert!(form.push_char('7'));
        assert!(!form.push_char('a'));
        assert!(!form.push_char('-'));
        form.focus_next();
        assert_eq!(form.focus(), TotpFormField::Password);
        type_text(&mut form, "p@ss word");
        assert!(!form.push_char('\n'));
        assert!(!form.push_char('\0'));
        form.focus_next();
        assert_eq!(form.focus(), TotpFormField::Code);
        type_text(&mut form, "12345678");
        assert!(!form.push_char('9'), "code is capped at 8 digits");
        form.focus_next();
        assert_eq!(form.focus(), TotpFormField::EntryId);
        form.focus_prev();
        assert_eq!(form.focus(), TotpFormField::Code);
        // Masked display and Debug never echo the secrets.
        assert_eq!(form.masked_password(), "*********");
        assert_eq!(form.masked_code(), "********");
        let debug = format!("{form:?}");
        assert!(!debug.contains("p@ss"), "{debug}");
        assert!(!debug.contains("12345678"), "{debug}");
        // Backspace edits the focused field.
        form.backspace();
        assert_eq!(form.masked_code(), "*******");
        form.set_focus(TotpFormField::Password);
        form.backspace();
        assert_eq!(form.masked_password(), "********");
    }

    #[test]
    fn enroll_form_has_no_code_field() {
        let mut form = TotpEntryForm::new(TotpFormMode::Enroll);
        form.set_focus(TotpFormField::Code);
        assert_eq!(form.focus(), TotpFormField::EntryId);
        form.focus_next();
        assert_eq!(form.focus(), TotpFormField::Password);
        form.focus_next();
        assert_eq!(form.focus(), TotpFormField::EntryId);
    }

    #[test]
    fn validation_failures_clear_secrets_and_touch_no_state() {
        let dir = temp_dir("validation");
        // Bad entry id (leading zero).
        let mut form = TotpEntryForm::new(TotpFormMode::Verify);
        fill(&mut form, "07", MASTER, "123456");
        assert_eq!(
            form.submit(Some(&dir), NOW),
            TotpFormMessage::InvalidEntryId
        );
        assert!(form.password_is_empty() && form.code_is_empty());
        assert_eq!(form.focus(), TotpFormField::EntryId);
        // Empty password.
        let mut form = TotpEntryForm::new(TotpFormMode::Verify);
        fill(&mut form, "7", "", "123456");
        assert_eq!(
            form.submit(Some(&dir), NOW),
            TotpFormMessage::PasswordRequired
        );
        assert!(form.code_is_empty());
        // Malformed code shape: refused locally, so it cannot
        // consume a throttled attempt in the core.
        let mut form = TotpEntryForm::new(TotpFormMode::Verify);
        fill(&mut form, "7", MASTER, "12345");
        assert_eq!(form.submit(Some(&dir), NOW), TotpFormMessage::InvalidCode);
        assert!(form.password_is_empty() && form.code_is_empty());
        // No state directory: fail closed, secrets cleared.
        let mut form = TotpEntryForm::new(TotpFormMode::Verify);
        fill(&mut form, "7", MASTER, "123456");
        assert_eq!(form.submit(None, NOW), TotpFormMessage::NoStateDir);
        assert!(form.password_is_empty() && form.code_is_empty());
        // None of the refused attempts created verifier state.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gui_enroll_then_verify_accepts_once_then_replay() {
        let dir = temp_dir("e2e");
        let id = vault_with_totp_entry(&dir);
        let id_text = id.to_string();

        let mut form = TotpEntryForm::new(TotpFormMode::Enroll);
        fill(&mut form, &id_text, MASTER, "");
        assert_eq!(form.submit(Some(&dir), NOW), TotpFormMessage::Enrolled(id));
        assert!(form.password_is_empty());

        // Wrong master password (locked vault): fail closed,
        // code not consumed, fields cleared.
        let code = code_at(NOW);
        let mut form = TotpEntryForm::new(TotpFormMode::Verify);
        fill(&mut form, &id_text, "wrong password here", &code);
        match form.submit(Some(&dir), NOW) {
            TotpFormMessage::Failed(_) => {}
            other => panic!("expected Failed, got {other:?}"),
        }
        assert!(form.password_is_empty() && form.code_is_empty());

        // Correct password: accepted once, then replay refused,
        // through the same persisted core state as headless.
        let mut form = TotpEntryForm::new(TotpFormMode::Verify);
        fill(&mut form, &id_text, MASTER, &code);
        assert_eq!(form.submit(Some(&dir), NOW), TotpFormMessage::Accepted(id));
        assert!(form.password_is_empty() && form.code_is_empty());
        let mut form = TotpEntryForm::new(TotpFormMode::Verify);
        fill(&mut form, &id_text, MASTER, &code);
        assert_eq!(form.submit(Some(&dir), NOW), TotpFormMessage::Replay(id));
        assert!(form.password_is_empty() && form.code_is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
