//! In-window vault create / unlock / add-entry form: the GUI
//! counterpart of the sealed-vault core in [`crate::vault`].
//!
//! This module is the testable state machine behind the dialog
//! in `main.rs`; it contains no drawing and no cryptography of
//! its own. Creating and unlocking go through
//! [`crate::vault::UnlockedVault::create`] /
//! [`crate::vault::UnlockedVault::unlock`] at production KDF
//! parameters (Argon2id defaults — nothing here weakens them),
//! and entries are added as ordinary login entries.
//!
//! What the form holds, and what it never exposes:
//! - While locked it holds only the typed fields. The master
//!   password, its confirmation, and the add-entry secret are
//!   only ever exposed masked; there is no accessor that
//!   returns them, and `Debug` redacts them.
//! - While unlocked it holds the [`crate::vault::UnlockedVault`]
//!   plus entry *summaries* (id, kind label, title, username).
//!   Summaries deliberately have no secret or TOTP field, so
//!   rendering the entry list cannot leak one.
//! - Every submit wipes the password and confirmation on every
//!   outcome; every add-entry attempt wipes the secret field on
//!   every outcome. Title/username (not secrets) are kept after
//!   a failed add so a retry does not retype them, and cleared
//!   on success, on lock, and on drop. Locking drops the
//!   unlocked vault (which wipes its key and entry secrets)
//!   and clears summaries and all fields.
//! - Messages carry no password, secret, or entry secret. The
//!   `Failed` message passes through the vault core's error,
//!   which by its own contract never echoes secret material;
//!   errors originating in this module are fixed strings.
//!
//! File handling, and its honest limits:
//! - Create refuses if `vault.crabvault` exists in *any* form
//!   (regular file, symlink — including dangling — directory,
//!   FIFO, …) and never overwrites it. `vault::save_sealed`
//!   must not be used for create: it stages a temp file and
//!   renames over the target, which is exactly right for
//!   re-sealing but would silently replace an existing vault
//!   (and a check-then-rename sequence races). Create therefore
//!   writes with `create_new` (`O_EXCL` on Unix, `0600` at
//!   creation there) directly at the final path, fsyncs the
//!   file, then fsyncs the parent directory on Unix. A handled
//!   error removes the partial file this call created (inode-
//!   checked on Unix) so a retry is not blocked; a crash or
//!   power loss mid-write can still leave a partial file,
//!   which then fails closed — create refuses with
//!   `AlreadyExists`, unlock refuses to parse it — until the
//!   user removes it by hand. It is never silently replaced.
//! - Add-entry re-seals with `vault::save_sealed`: unique
//!   `create_new` temp (`0600` on Unix), fsync, rename over the
//!   target, parent-directory fsync. A crash leaves the old or
//!   the new complete vault, never a torn one, and rename
//!   replaces a destination symlink itself rather than
//!   following it. If sealing or saving fails, the just-added
//!   entry is rolled back out of the in-memory vault, so the
//!   form never claims `Added` for something disk does not
//!   have and memory stays equal to the last saved state. One
//!   ambiguity remains: a parent-directory sync failure *after*
//!   the rename reports `Failed` even though the new file is
//!   already in place, so disk may hold the reported-failed
//!   entry until the next successful save re-seals from
//!   memory (without it). No `Added` is claimed either way.
//! - There is no inter-process locking. Two forms/processes
//!   unlocked on the same vault and adding concurrently are
//!   last-writer-wins; the loser's entry is lost, though every
//!   sealed file on disk stays complete and authenticated.
//!   The form remembers the state directory it created or
//!   unlocked from and refuses to add through a different one,
//!   so a stray path cannot rename a re-sealed vault over some
//!   other directory's vault; swapping the vault *file* itself
//!   between unlock and add is not detected (rename replaces
//!   whatever is there).
//! - Unlock reads through `vault::load_sealed`: bounded size,
//!   regular-file-only, symlink refused, group/other-writable
//!   and multi-hardlink files refused on Unix, `O_NOFOLLOW`
//!   open on Linux/macOS. On other Unix targets a stat/open
//!   swap race remains in that helper.
//! - On non-Unix targets there is no `0600` mode or parent-
//!   directory fsync here: the created file inherits the
//!   directory's ACLs. `create_new` exclusivity still holds.
//! - The form does not enforce the vault's idle auto-lock:
//!   the contract has no tick/poll call, and failing an add
//!   because the caller's clock jumped would be worse than
//!   useless. The GUI must call [`VaultForm::lock`] on idle,
//!   on dialog close, and on page change; dropping the form
//!   wipes everything too. Until then an unlocked form holds
//!   entry secrets in memory (inside the vault) and titles/
//!   usernames in summaries — that is what "unlocked" means.
//! - The mode is fixed at construction. After create + lock,
//!   the same form is still a create form (submitting again
//!   refuses with `AlreadyExists`); the GUI constructs a fresh
//!   unlock form to reopen the vault.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::vault::{self, UnlockedVault, VaultEntry};

/// File name of the sealed vault inside the state directory,
/// matching the rest of the Security Center.
const VAULT_FILE_NAME: &str = "vault.crabvault";

/// Typing bounds. The password bound is the vault's own master
/// password cap; title/username are capped well under the
/// vault's per-field cap (they are display strings, and a
/// multi-kilobyte title is a paste accident, not a title);
/// the entry secret may use the vault's full field bound so
/// the form never refuses a secret the vault would store.
const MAX_PASSWORD_BYTES: usize = vault::MAX_MASTER_PASSWORD_LEN;
const MAX_TITLE_BYTES: usize = 1024;
const MAX_USERNAME_BYTES: usize = 1024;
const MAX_SECRET_BYTES: usize = vault::MAX_FIELD_LEN;

/// Masked display cap, so a long secret does not overflow the
/// field (same cap as the TOTP form).
const MASK_CAP: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultFormMode {
    Create,
    Unlock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultFormField {
    Password,
    Confirm,
    Title,
    Username,
    Secret,
}

/// One entry as the list may show it. Deliberately has no
/// secret, TOTP, URL, or notes field: a summary can be
/// rendered, logged, or screenshotted without leaking the
/// credential it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultEntrySummary {
    pub id: u64,
    pub kind: String,
    pub title: String,
    pub username: String,
}

/// Outcome of one create/unlock/add/lock attempt, for display.
/// Never carries a password or an entry secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VaultFormMessage {
    Created,
    /// Unlocked; payload is the number of entries.
    Unlocked(usize),
    /// Entry added and persisted; payload is its id.
    Added(u64),
    Locked,
    PasswordRequired,
    PasswordTooShort,
    PasswordMismatch,
    TitleRequired,
    SecretRequired,
    NoStateDir,
    AlreadyExists,
    Failed(String),
}

impl VaultFormMessage {
    pub fn is_success(&self) -> bool {
        matches!(
            self,
            VaultFormMessage::Created
                | VaultFormMessage::Unlocked(_)
                | VaultFormMessage::Added(_)
                | VaultFormMessage::Locked
        )
    }

    /// Short audit-log label. Fixed strings only: the audit log
    /// must never receive the error text, let alone a secret.
    pub fn audit_label(&self) -> &'static str {
        match self {
            VaultFormMessage::Created => "created",
            VaultFormMessage::Unlocked(_) => "unlocked",
            VaultFormMessage::Added(_) => "added",
            VaultFormMessage::Locked => "locked",
            VaultFormMessage::PasswordRequired => "password required",
            VaultFormMessage::PasswordTooShort => "password too short",
            VaultFormMessage::PasswordMismatch => "password mismatch",
            VaultFormMessage::TitleRequired => "title required",
            VaultFormMessage::SecretRequired => "secret required",
            VaultFormMessage::NoStateDir => "no state directory",
            VaultFormMessage::AlreadyExists => "already exists",
            VaultFormMessage::Failed(_) => "failed closed",
        }
    }
}

pub struct VaultForm {
    mode: VaultFormMode,
    focus: VaultFormField,
    password: String,
    confirm: String,
    title: String,
    username: String,
    secret: String,
    unlocked: Option<UnlockedVault>,
    /// Canonical state directory the vault was created in or
    /// unlocked from; add-entry must name the same directory.
    unlocked_dir: Option<PathBuf>,
    entries: Vec<VaultEntrySummary>,
    message: Option<VaultFormMessage>,
}

impl std::fmt::Debug for VaultForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Lengths only for the non-secret fields too: a Debug
        // dump in a log should not become a copy of the entry
        // list. Secrets are redacted outright.
        f.debug_struct("VaultForm")
            .field("mode", &self.mode)
            .field("focus", &self.focus)
            .field("password", &"<redacted>")
            .field("confirm", &"<redacted>")
            .field("title_len", &self.title.len())
            .field("username_len", &self.username.len())
            .field("secret", &"<redacted>")
            .field("unlocked", &self.unlocked.is_some())
            .field("entries", &self.entries.len())
            .field("message", &self.message)
            .finish()
    }
}

impl Drop for VaultForm {
    fn drop(&mut self) {
        wipe(&mut self.password);
        wipe(&mut self.confirm);
        wipe(&mut self.secret);
        wipe(&mut self.title);
        wipe(&mut self.username);
        self.entries.clear();
        // `unlocked` drops after this and wipes its key and
        // entry secrets itself.
    }
}

fn wipe(s: &mut String) {
    // Best-effort, same caveat as the vault: overwrite the live
    // bytes (and spare capacity, which can hold bytes from
    // before an edit) before clearing, so the secret does not
    // linger in the freed allocation.
    unsafe {
        for b in s.as_bytes_mut() {
            std::ptr::write_volatile(b, 0);
        }
    }
    s.clear();
    let mut v = std::mem::take(s).into_bytes();
    for slot in v.spare_capacity_mut() {
        // SAFETY: valid, uniquely borrowed memory.
        unsafe { std::ptr::write_volatile(slot.as_mut_ptr(), 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// Overwrite the last character's bytes before popping it, so
/// backspacing a secret does not leave it in spare capacity.
fn backspace_wiping(s: &mut String) {
    if let Some(c) = s.chars().last() {
        let start = s.len() - c.len_utf8();
        unsafe {
            for b in s.as_bytes_mut()[start..].iter_mut() {
                std::ptr::write_volatile(b, 0);
            }
        }
    }
    s.pop();
}

fn masked(s: &str) -> String {
    "*".repeat(s.chars().count().min(MASK_CAP))
}

fn summaries(vault: &UnlockedVault) -> Vec<VaultEntrySummary> {
    vault
        .entries()
        .iter()
        .map(|e| VaultEntrySummary {
            id: e.id,
            kind: e.kind.label().to_string(),
            title: e.title.clone(),
            username: e.username.clone(),
        })
        .collect()
}

/// Ensure the create target directory exists as a real
/// directory. A symlink (even to a directory) or a non-
/// directory at the state-dir path is refused rather than
/// followed/used, and a directory we create is private
/// (`0700`) from birth on Unix. Existing directories are
/// left untouched. Residual race: a symlink swapped in
/// between the check and the exclusive file create inside it
/// would redirect the new file; the file create itself is
/// still exclusive, so nothing existing is overwritten.
fn ensure_state_dir(dir: &Path) -> Result<(), VaultFormMessage> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => return Ok(()),
        Ok(_) => {
            return Err(VaultFormMessage::Failed(
                "the state directory path is not a directory".into(),
            ))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(VaultFormMessage::Failed(format!(
                "could not inspect the state directory ({:?})",
                e.kind()
            )))
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| {
                VaultFormMessage::Failed(format!(
                    "could not create the state directory ({:?})",
                    e.kind()
                ))
            })?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir).map_err(|e| {
        VaultFormMessage::Failed(format!(
            "could not create the state directory ({:?})",
            e.kind()
        ))
    })?;
    // Re-check after creation: if something else won the race
    // and left a symlink or file there, refuse.
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => Ok(()),
        _ => Err(VaultFormMessage::Failed(
            "the state directory path is not a directory".into(),
        )),
    }
}

fn sync_parent_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::File::open(parent)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Remove a partial file this call created, after a handled
/// create error. On Unix the path is removed only if it is
/// still the same inode we created, so a swapped-in file is
/// never deleted by our cleanup.
fn remove_created_partial(path: &Path, file: &std::fs::File) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let ours = file.metadata().ok();
        let at_path = std::fs::symlink_metadata(path).ok();
        match (ours, at_path) {
            (Some(a), Some(b)) if a.dev() == b.dev() && a.ino() == b.ino() => {
                let _ = std::fs::remove_file(path);
            }
            _ => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        let _ = std::fs::remove_file(path);
    }
}

/// Create-exclusive write of a brand-new sealed vault. See the
/// module docs for why create must not use `save_sealed`'s
/// rename-over. `AlreadyExists` is returned if anything at all
/// is already at the path when the exclusive create runs.
fn write_new_vault(path: &Path, sealed: &[u8]) -> Result<(), VaultFormMessage> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            VaultFormMessage::AlreadyExists
        } else {
            VaultFormMessage::Failed(format!("could not create the vault file ({:?})", e.kind()))
        }
    })?;
    let result = file
        .write_all(sealed)
        .and_then(|()| file.sync_all())
        .and_then(|()| sync_parent_dir(path));
    if let Err(e) = result {
        remove_created_partial(path, &file);
        return Err(VaultFormMessage::Failed(format!(
            "could not write the vault file ({:?})",
            e.kind()
        )));
    }
    Ok(())
}

impl VaultForm {
    pub fn new(mode: VaultFormMode) -> Self {
        Self {
            mode,
            focus: VaultFormField::Password,
            password: String::new(),
            confirm: String::new(),
            title: String::new(),
            username: String::new(),
            secret: String::new(),
            unlocked: None,
            unlocked_dir: None,
            entries: Vec::new(),
            message: None,
        }
    }

    pub fn mode(&self) -> VaultFormMode {
        self.mode
    }

    pub fn focus(&self) -> VaultFormField {
        self.focus
    }

    /// Fields in tab order for the current state: password
    /// (plus confirmation when creating) while locked, the
    /// add-entry fields while unlocked.
    fn fields(&self) -> &'static [VaultFormField] {
        if self.unlocked.is_some() {
            &[
                VaultFormField::Title,
                VaultFormField::Username,
                VaultFormField::Secret,
            ]
        } else {
            match self.mode {
                VaultFormMode::Create => &[VaultFormField::Password, VaultFormField::Confirm],
                VaultFormMode::Unlock => &[VaultFormField::Password],
            }
        }
    }

    /// Move focus to `field` if it is part of the current
    /// state (e.g. `Confirm` only while creating and locked,
    /// `Title` only while unlocked). Returns whether focus
    /// moved; an inapplicable field leaves focus unchanged.
    pub fn focus_field(&mut self, field: VaultFormField) -> bool {
        if self.fields().contains(&field) {
            self.focus = field;
            true
        } else {
            false
        }
    }

    pub fn focus_next(&mut self) {
        let fields = self.fields();
        let at = fields.iter().position(|f| *f == self.focus).unwrap_or(0);
        self.focus = fields[(at + 1) % fields.len()];
    }

    /// Route one typed character into the focused field.
    /// Returns false when the character is refused: a control
    /// character anywhere, a control/format character in
    /// title/username (the vault would reject the entry), or
    /// the field's length bound.
    pub fn type_char(&mut self, c: char) -> bool {
        if c.is_control() {
            return false;
        }
        let (field, cap) = match self.focus {
            VaultFormField::Password => (&mut self.password, MAX_PASSWORD_BYTES),
            VaultFormField::Confirm => (&mut self.confirm, MAX_PASSWORD_BYTES),
            VaultFormField::Title => (&mut self.title, MAX_TITLE_BYTES),
            VaultFormField::Username => (&mut self.username, MAX_USERNAME_BYTES),
            VaultFormField::Secret => (&mut self.secret, MAX_SECRET_BYTES),
        };
        if matches!(self.focus, VaultFormField::Title | VaultFormField::Username)
            && matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{feff}')
        {
            return false;
        }
        if field.len() + c.len_utf8() > cap {
            return false;
        }
        field.push(c);
        true
    }

    pub fn backspace(&mut self) {
        match self.focus {
            VaultFormField::Password => backspace_wiping(&mut self.password),
            VaultFormField::Confirm => backspace_wiping(&mut self.confirm),
            VaultFormField::Title => {
                self.title.pop();
            }
            VaultFormField::Username => {
                self.username.pop();
            }
            VaultFormField::Secret => backspace_wiping(&mut self.secret),
        }
    }

    /// Masked password for display: one `*` per character,
    /// capped so a long password does not overflow the field.
    pub fn masked_password(&self) -> String {
        masked(&self.password)
    }

    pub fn masked_confirm(&self) -> String {
        masked(&self.confirm)
    }

    pub fn masked_secret(&self) -> String {
        masked(&self.secret)
    }

    /// The add-entry title as typed. Not a secret.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The add-entry username as typed. Not a secret.
    pub fn username(&self) -> &str {
        &self.username
    }

    pub fn message(&self) -> Option<&VaultFormMessage> {
        self.message.as_ref()
    }

    pub fn is_unlocked(&self) -> bool {
        self.unlocked.is_some()
    }

    /// Entry summaries while unlocked; empty while locked.
    /// Never contains a secret (see [`VaultEntrySummary`]).
    pub fn entries(&self) -> &[VaultEntrySummary] {
        &self.entries
    }

    fn record(&mut self, message: VaultFormMessage) -> VaultFormMessage {
        self.message = Some(message.clone());
        message
    }

    /// Create (mode `Create`) or unlock (mode `Unlock`) the
    /// vault in `state_dir`. The password and confirmation are
    /// wiped on every outcome, before this returns. On success
    /// the form is unlocked, summaries are populated (empty
    /// after create), and focus moves to the add-entry title.
    /// On failure the form stays locked with no summaries; a
    /// failed create leaves no vault file behind (see module
    /// docs for the crash-mid-write exception).
    pub fn submit(&mut self, state_dir: Option<&Path>, now_unix: u64) -> VaultFormMessage {
        let message = self.submit_inner(state_dir, now_unix);
        wipe(&mut self.password);
        wipe(&mut self.confirm);
        self.focus = if self.unlocked.is_some() {
            // Success, or a refused re-submit while unlocked:
            // either way the add-entry fields are what's live.
            if self.fields().contains(&self.focus) {
                self.focus
            } else {
                VaultFormField::Title
            }
        } else {
            VaultFormField::Password
        };
        self.record(message)
    }

    fn submit_inner(&mut self, state_dir: Option<&Path>, now_unix: u64) -> VaultFormMessage {
        if self.unlocked.is_some() {
            return VaultFormMessage::Failed(
                "the vault is already unlocked; lock it before creating or unlocking again".into(),
            );
        }
        if self.password.is_empty() {
            return VaultFormMessage::PasswordRequired;
        }
        if self.mode == VaultFormMode::Create {
            // Bytes, matching the vault's own minimum.
            if self.password.len() < vault::MIN_MASTER_PASSWORD_LEN {
                return VaultFormMessage::PasswordTooShort;
            }
            if !vault::ct_eq(self.password.as_bytes(), self.confirm.as_bytes()) {
                return VaultFormMessage::PasswordMismatch;
            }
        }
        let Some(dir) = state_dir else {
            return VaultFormMessage::NoStateDir;
        };
        match self.mode {
            VaultFormMode::Create => self.create_inner(dir, now_unix),
            VaultFormMode::Unlock => self.unlock_inner(dir, now_unix),
        }
    }

    fn create_inner(&mut self, dir: &Path, now_unix: u64) -> VaultFormMessage {
        if let Err(m) = ensure_state_dir(dir) {
            return m;
        }
        let path = dir.join(VAULT_FILE_NAME);
        // Refuse anything already there, in any form, before
        // spending KDF work. The exclusive create in
        // `write_new_vault` is the authoritative check; this
        // one only fails faster and cheaper.
        match std::fs::symlink_metadata(&path) {
            Ok(_) => return VaultFormMessage::AlreadyExists,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return VaultFormMessage::Failed(format!(
                    "could not inspect the vault path ({:?})",
                    e.kind()
                ))
            }
        }
        let mut rng = vault::OsRandom;
        let mut unlocked = match UnlockedVault::create(self.password.as_bytes(), &mut rng, now_unix)
        {
            Ok(v) => v,
            Err(e) => return VaultFormMessage::Failed(e.to_string()),
        };
        let sealed = match unlocked.seal(&mut rng) {
            Ok(bytes) => bytes,
            Err(e) => return VaultFormMessage::Failed(e.to_string()),
        };
        if let Err(m) = write_new_vault(&path, &sealed) {
            // `unlocked` drops here, wiping its key; no
            // partial success is claimed.
            return m;
        }
        self.entries = Vec::new();
        self.unlocked_dir = Some(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
        self.unlocked = Some(unlocked);
        VaultFormMessage::Created
    }

    fn unlock_inner(&mut self, dir: &Path, now_unix: u64) -> VaultFormMessage {
        let path = dir.join(VAULT_FILE_NAME);
        let sealed = match vault::load_sealed(&path) {
            Ok(bytes) => bytes,
            Err(e) => return VaultFormMessage::Failed(e.to_string()),
        };
        let unlocked = match UnlockedVault::unlock(&sealed, self.password.as_bytes(), now_unix) {
            Ok(v) => v,
            Err(e) => return VaultFormMessage::Failed(e.to_string()),
        };
        self.entries = summaries(&unlocked);
        let count = self.entries.len();
        self.unlocked_dir = Some(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
        self.unlocked = Some(unlocked);
        VaultFormMessage::Unlocked(count)
    }

    /// Add a login entry from the title/username/secret fields
    /// and persist it (re-seal + atomic save) before claiming
    /// success. Title and secret are required; title/username
    /// are trimmed, the secret is stored exactly as typed.
    /// The secret field is wiped on every outcome; title and
    /// username are kept on failure and cleared on success.
    /// If sealing or saving fails, the entry is rolled back
    /// out of memory so memory matches disk (see module docs
    /// for the one post-rename ambiguity).
    pub fn add_entry(&mut self, state_dir: Option<&Path>, now_unix: u64) -> VaultFormMessage {
        let message = self.add_entry_inner(state_dir, now_unix);
        wipe(&mut self.secret);
        match &message {
            VaultFormMessage::Added(_) => {
                wipe(&mut self.title);
                wipe(&mut self.username);
                self.focus = VaultFormField::Title;
            }
            VaultFormMessage::TitleRequired => self.focus = VaultFormField::Title,
            VaultFormMessage::SecretRequired => self.focus = VaultFormField::Secret,
            _ => {
                if self.unlocked.is_none() {
                    self.focus = VaultFormField::Password;
                }
            }
        }
        self.record(message)
    }

    fn add_entry_inner(&mut self, state_dir: Option<&Path>, now_unix: u64) -> VaultFormMessage {
        if self.unlocked.is_none() {
            return VaultFormMessage::Failed(
                "the vault is locked; unlock it before adding an entry".into(),
            );
        }
        let title = self.title.trim();
        if title.is_empty() {
            return VaultFormMessage::TitleRequired;
        }
        if self.secret.is_empty() {
            return VaultFormMessage::SecretRequired;
        }
        let Some(dir) = state_dir else {
            return VaultFormMessage::NoStateDir;
        };
        // Persist only into the directory this vault came
        // from; anything else would rename a re-sealed vault
        // over a different directory's vault file.
        let supplied = std::fs::canonicalize(dir).ok();
        if supplied.is_none() || supplied != self.unlocked_dir {
            return VaultFormMessage::Failed(
                "the state directory changed since unlock; lock and unlock again".into(),
            );
        }
        let entry = VaultEntry::new_login(title, self.username.trim(), &self.secret, now_unix);
        let vault = self.unlocked.as_mut().expect("checked unlocked above");
        let id = match vault.add(entry, now_unix) {
            Ok(id) => id,
            Err(e) => return VaultFormMessage::Failed(e.to_string()),
        };
        let mut rng = vault::OsRandom;
        let sealed = match vault.seal(&mut rng) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.rollback_added(id, now_unix);
                return VaultFormMessage::Failed(e.to_string());
            }
        };
        if let Err(e) = vault::save_sealed(&dir.join(VAULT_FILE_NAME), &sealed) {
            self.rollback_added(id, now_unix);
            return VaultFormMessage::Failed(e.to_string());
        }
        self.entries = summaries(self.unlocked.as_ref().expect("still unlocked"));
        VaultFormMessage::Added(id)
    }

    /// Undo a just-added entry after a seal/save failure. If
    /// the rollback itself somehow fails, memory can no longer
    /// be trusted to match disk, so fail closed: drop the
    /// unlocked vault and summaries, forcing a fresh unlock
    /// from what is actually on disk.
    fn rollback_added(&mut self, id: u64, now_unix: u64) {
        let removed = self
            .unlocked
            .as_mut()
            .map(|v| v.remove(id, now_unix))
            .unwrap_or(false);
        if removed {
            self.entries = summaries(self.unlocked.as_ref().expect("still unlocked"));
        } else if let Some(vault) = self.unlocked.take() {
            vault.lock();
            self.unlocked_dir = None;
            self.entries.clear();
        }
    }

    /// Lock the vault: drop the unlocked vault (wiping its key
    /// and entry secrets), clear summaries, and wipe/clear
    /// every field. Idempotent — locking a locked form still
    /// clears the fields and reports `Locked`.
    pub fn lock(&mut self) -> VaultFormMessage {
        if let Some(vault) = self.unlocked.take() {
            vault.lock();
        }
        self.unlocked_dir = None;
        self.entries.clear();
        wipe(&mut self.password);
        wipe(&mut self.confirm);
        wipe(&mut self.secret);
        wipe(&mut self.title);
        wipe(&mut self.username);
        self.focus = VaultFormField::Password;
        self.record(VaultFormMessage::Locked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    const NOW: u64 = 1_700_000_010;
    const MASTER: &str = "correct horse battery staple";
    const ENTRY_SECRET: &str = "entry-secret-do-not-leak";

    fn temp_dir(name: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "crabby-vault-gui-{name}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn type_into(form: &mut VaultForm, field: VaultFormField, text: &str) {
        assert!(form.focus_field(field), "field {field:?} not focusable");
        for c in text.chars() {
            assert!(form.type_char(c), "refused {c:?}");
        }
    }

    fn create_form(dir: &Path) -> VaultForm {
        let mut form = VaultForm::new(VaultFormMode::Create);
        type_into(&mut form, VaultFormField::Password, MASTER);
        type_into(&mut form, VaultFormField::Confirm, MASTER);
        assert_eq!(form.submit(Some(dir), NOW), VaultFormMessage::Created);
        form
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn create_add_lock_unlock_roundtrip() {
        let base = temp_dir("roundtrip");
        // Nonexistent nested state dir: create makes it.
        let dir = base.join("state");
        let mut form = create_form(&dir);
        assert!(form.is_unlocked());
        assert!(form.entries().is_empty());
        assert_eq!(form.masked_password(), "");
        assert_eq!(form.masked_confirm(), "");
        assert_eq!(form.focus(), VaultFormField::Title);
        assert_eq!(form.message(), Some(&VaultFormMessage::Created));
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::metadata(dir.join(VAULT_FILE_NAME)).unwrap();
            assert_eq!(meta.mode() & 0o777, 0o600);
            let dmeta = std::fs::metadata(&dir).unwrap();
            assert_eq!(dmeta.mode() & 0o777, 0o700);
        }

        type_into(&mut form, VaultFormField::Title, "Example Bank");
        type_into(&mut form, VaultFormField::Username, "user@example.com");
        type_into(&mut form, VaultFormField::Secret, ENTRY_SECRET);
        // Password field is not focusable while unlocked.
        assert!(!form.focus_field(VaultFormField::Password));
        assert_eq!(form.add_entry(Some(&dir), NOW), VaultFormMessage::Added(1));
        // Success clears all add-entry fields, secret included.
        assert_eq!(form.title(), "");
        assert_eq!(form.username(), "");
        assert_eq!(form.masked_secret(), "");
        assert_eq!(form.entries().len(), 1);
        let summary = &form.entries()[0];
        assert_eq!(summary.id, 1);
        assert_eq!(summary.kind, "Login");
        assert_eq!(summary.title, "Example Bank");
        assert_eq!(summary.username, "user@example.com");
        assert!(!format!("{summary:?}").contains(ENTRY_SECRET));
        assert!(!format!("{form:?}").contains(ENTRY_SECRET));

        // Sealed bytes contain neither secret nor master password.
        let sealed = std::fs::read(dir.join(VAULT_FILE_NAME)).unwrap();
        assert!(!contains(&sealed, ENTRY_SECRET.as_bytes()));
        assert!(!contains(&sealed, MASTER.as_bytes()));

        // Re-submit while unlocked fails closed, stays unlocked.
        match form.submit(Some(&dir), NOW) {
            VaultFormMessage::Failed(_) => {}
            other => panic!("expected Failed, got {other:?}"),
        }
        assert!(form.is_unlocked());
        assert_eq!(form.entries().len(), 1);

        // Lock clears summaries and fields; add then fails.
        type_into(&mut form, VaultFormField::Title, "Leftover");
        type_into(&mut form, VaultFormField::Secret, "leftover-secret");
        assert_eq!(form.lock(), VaultFormMessage::Locked);
        assert!(!form.is_unlocked());
        assert!(form.entries().is_empty());
        assert_eq!(form.title(), "");
        assert_eq!(form.masked_secret(), "");
        assert_eq!(form.focus(), VaultFormField::Password);
        match form.add_entry(Some(&dir), NOW) {
            VaultFormMessage::Failed(_) => {}
            other => panic!("expected Failed, got {other:?}"),
        }

        // Fresh unlock form: entry persisted, summary only.
        let mut form = VaultForm::new(VaultFormMode::Unlock);
        type_into(&mut form, VaultFormField::Password, MASTER);
        assert_eq!(form.submit(Some(&dir), NOW), VaultFormMessage::Unlocked(1));
        assert_eq!(form.masked_password(), "");
        assert_eq!(form.entries().len(), 1);
        assert_eq!(form.entries()[0].title, "Example Bank");
        assert!(!format!("{:?}", form.entries()).contains(ENTRY_SECRET));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn create_refuses_overwrite_in_any_form() {
        let dir = temp_dir("overwrite");
        let form = create_form(&dir);
        drop(form);
        let path = dir.join(VAULT_FILE_NAME);
        let before = std::fs::read(&path).unwrap();

        // Existing regular file: refused, bytes preserved.
        let mut form = VaultForm::new(VaultFormMode::Create);
        type_into(&mut form, VaultFormField::Password, "another password");
        type_into(&mut form, VaultFormField::Confirm, "another password");
        assert_eq!(
            form.submit(Some(&dir), NOW),
            VaultFormMessage::AlreadyExists
        );
        assert!(!form.is_unlocked());
        assert_eq!(form.masked_password(), "");
        assert_eq!(std::fs::read(&path).unwrap(), before);

        // Directory at the vault path: refused, left in place.
        let dir2 = temp_dir("overwrite-dir");
        std::fs::create_dir(dir2.join(VAULT_FILE_NAME)).unwrap();
        let mut form = VaultForm::new(VaultFormMode::Create);
        type_into(&mut form, VaultFormField::Password, MASTER);
        type_into(&mut form, VaultFormField::Confirm, MASTER);
        assert_eq!(
            form.submit(Some(&dir2), NOW),
            VaultFormMessage::AlreadyExists
        );
        assert!(dir2.join(VAULT_FILE_NAME).is_dir());

        // Symlink at the vault path (to a victim file, and
        // dangling): refused, target untouched.
        #[cfg(unix)]
        {
            let dir3 = temp_dir("overwrite-link");
            let victim = dir3.join("victim.txt");
            std::fs::write(&victim, b"victim bytes").unwrap();
            std::os::unix::fs::symlink(&victim, dir3.join(VAULT_FILE_NAME)).unwrap();
            let mut form = VaultForm::new(VaultFormMode::Create);
            type_into(&mut form, VaultFormField::Password, MASTER);
            type_into(&mut form, VaultFormField::Confirm, MASTER);
            assert_eq!(
                form.submit(Some(&dir3), NOW),
                VaultFormMessage::AlreadyExists
            );
            assert_eq!(std::fs::read(&victim).unwrap(), b"victim bytes");
            assert!(std::fs::symlink_metadata(dir3.join(VAULT_FILE_NAME))
                .unwrap()
                .file_type()
                .is_symlink());

            let dir4 = temp_dir("overwrite-dangling");
            std::os::unix::fs::symlink(dir4.join("nowhere"), dir4.join(VAULT_FILE_NAME)).unwrap();
            let mut form = VaultForm::new(VaultFormMode::Create);
            type_into(&mut form, VaultFormField::Password, MASTER);
            type_into(&mut form, VaultFormField::Confirm, MASTER);
            assert_eq!(
                form.submit(Some(&dir4), NOW),
                VaultFormMessage::AlreadyExists
            );
            let _ = std::fs::remove_dir_all(&dir3);
            let _ = std::fs::remove_dir_all(&dir4);
        }
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn create_validation_and_no_state_dir() {
        let dir = temp_dir("validation");
        // Empty password.
        let mut form = VaultForm::new(VaultFormMode::Create);
        assert_eq!(
            form.submit(Some(&dir), NOW),
            VaultFormMessage::PasswordRequired
        );
        // Too short (bytes), even with matching confirm.
        type_into(&mut form, VaultFormField::Password, "short");
        type_into(&mut form, VaultFormField::Confirm, "short");
        assert_eq!(
            form.submit(Some(&dir), NOW),
            VaultFormMessage::PasswordTooShort
        );
        assert_eq!(form.masked_password(), "");
        assert_eq!(form.masked_confirm(), "");
        // Mismatch (same length and different length).
        type_into(&mut form, VaultFormField::Password, MASTER);
        type_into(
            &mut form,
            VaultFormField::Confirm,
            "correct horse battery staplf",
        );
        assert_eq!(
            form.submit(Some(&dir), NOW),
            VaultFormMessage::PasswordMismatch
        );
        assert_eq!(form.masked_password(), "");
        assert_eq!(form.masked_confirm(), "");
        type_into(&mut form, VaultFormField::Password, MASTER);
        assert_eq!(
            form.submit(Some(&dir), NOW),
            VaultFormMessage::PasswordMismatch
        );
        // No state directory.
        type_into(&mut form, VaultFormField::Password, MASTER);
        type_into(&mut form, VaultFormField::Confirm, MASTER);
        assert_eq!(form.submit(None, NOW), VaultFormMessage::NoStateDir);
        assert_eq!(form.masked_password(), "");
        assert!(!form.is_unlocked());
        // Nothing was created by any refused attempt.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);

        // Unlock with no password / no state dir / missing vault.
        let mut form = VaultForm::new(VaultFormMode::Unlock);
        assert_eq!(
            form.submit(Some(&dir), NOW),
            VaultFormMessage::PasswordRequired
        );
        type_into(&mut form, VaultFormField::Password, MASTER);
        assert_eq!(form.submit(None, NOW), VaultFormMessage::NoStateDir);
        assert_eq!(form.masked_password(), "");
        type_into(&mut form, VaultFormField::Password, MASTER);
        match form.submit(Some(&dir), NOW) {
            VaultFormMessage::Failed(_) => {}
            other => panic!("expected Failed, got {other:?}"),
        }
        assert!(!form.is_unlocked());
        assert_eq!(form.masked_password(), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrong_password_fails_closed() {
        let dir = temp_dir("wrong");
        drop(create_form(&dir));
        let mut form = VaultForm::new(VaultFormMode::Unlock);
        type_into(&mut form, VaultFormField::Password, "wrong password here");
        match form.submit(Some(&dir), NOW) {
            VaultFormMessage::Failed(e) => {
                assert!(!e.contains("wrong password here"), "{e}");
            }
            other => panic!("expected Failed, got {other:?}"),
        }
        assert!(!form.is_unlocked());
        assert!(form.entries().is_empty());
        assert_eq!(form.masked_password(), "");
        assert_eq!(form.focus(), VaultFormField::Password);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn add_entry_validation_and_locked() {
        // Locked form: add fails, secret wiped, title kept.
        let mut form = VaultForm::new(VaultFormMode::Unlock);
        // Title/secret are not focusable while locked, so this
        // also covers a GUI calling add_entry out of turn.
        match form.add_entry(None, NOW) {
            VaultFormMessage::Failed(_) => {}
            other => panic!("expected Failed, got {other:?}"),
        }

        let dir = temp_dir("add-validation");
        let mut form = create_form(&dir);
        // Missing title (whitespace only counts as missing).
        type_into(&mut form, VaultFormField::Title, "   ");
        type_into(&mut form, VaultFormField::Secret, ENTRY_SECRET);
        assert_eq!(
            form.add_entry(Some(&dir), NOW),
            VaultFormMessage::TitleRequired
        );
        assert_eq!(form.masked_secret(), "", "secret wiped on failure");
        assert_eq!(form.focus(), VaultFormField::Title);
        // Missing secret; title kept for retry.
        type_into(&mut form, VaultFormField::Title, "Bank");
        assert_eq!(
            form.add_entry(Some(&dir), NOW),
            VaultFormMessage::SecretRequired
        );
        assert_eq!(form.focus(), VaultFormField::Secret);
        // No state dir; secret wiped, title/username kept.
        type_into(&mut form, VaultFormField::Username, "user");
        type_into(&mut form, VaultFormField::Secret, ENTRY_SECRET);
        assert_eq!(form.add_entry(None, NOW), VaultFormMessage::NoStateDir);
        assert_eq!(form.masked_secret(), "");
        assert!(form.title().contains("Bank"));
        assert_eq!(form.username(), "user");
        // Different state directory: refused, nothing written there.
        let other = temp_dir("add-other-dir");
        type_into(&mut form, VaultFormField::Secret, ENTRY_SECRET);
        match form.add_entry(Some(&other), NOW) {
            VaultFormMessage::Failed(_) => {}
            other_msg => panic!("expected Failed, got {other_msg:?}"),
        }
        assert_eq!(form.masked_secret(), "");
        assert_eq!(std::fs::read_dir(&other).unwrap().count(), 0);
        assert!(form.entries().is_empty());
        // Correct directory now succeeds; title was trimmed.
        type_into(&mut form, VaultFormField::Secret, ENTRY_SECRET);
        assert_eq!(form.add_entry(Some(&dir), NOW), VaultFormMessage::Added(1));
        assert_eq!(form.entries()[0].title, "Bank");

        // Add-entry typing bounds and format-character refusal.
        assert!(form.focus_field(VaultFormField::Title));
        assert!(!form.type_char('\u{202e}'), "bidi override refused");
        for _ in 0..MAX_TITLE_BYTES {
            assert!(form.type_char('t'));
        }
        assert!(!form.type_char('t'));
        assert!(form.focus_field(VaultFormField::Username));
        for _ in 0..MAX_USERNAME_BYTES {
            assert!(form.type_char('u'));
        }
        assert!(!form.type_char('u'));
        assert!(form.focus_field(VaultFormField::Secret));
        for _ in 0..MAX_SECRET_BYTES {
            assert!(form.type_char('s'));
        }
        assert!(!form.type_char('s'));
        assert_eq!(form.masked_secret().len(), MASK_CAP);
        assert!(!format!("{form:?}").contains("ssss"));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn add_entry_save_failure_rolls_back() {
        let dir = temp_dir("rollback");
        let mut form = create_form(&dir);
        // Replace the vault file with a directory: the atomic
        // rename in save_sealed must fail, and the entry must
        // be rolled back out of memory rather than claimed.
        // (Permission-based failure would not bite as root.)
        std::fs::remove_file(dir.join(VAULT_FILE_NAME)).unwrap();
        std::fs::create_dir(dir.join(VAULT_FILE_NAME)).unwrap();
        type_into(&mut form, VaultFormField::Title, "Bank");
        type_into(&mut form, VaultFormField::Username, "user");
        type_into(&mut form, VaultFormField::Secret, ENTRY_SECRET);
        let result = form.add_entry(Some(&dir), NOW);
        std::fs::remove_dir(dir.join(VAULT_FILE_NAME)).unwrap();
        match result {
            VaultFormMessage::Failed(_) => {}
            other => panic!("expected Failed, got {other:?}"),
        }
        assert!(form.is_unlocked(), "rollback keeps the vault unlocked");
        assert!(form.entries().is_empty(), "memory matches disk");
        assert_eq!(form.masked_secret(), "");
        assert_eq!(form.title(), "Bank", "title kept for retry");
        // Retry once the path is clear succeeds. The id is 2:
        // rollback removes the entry but does not recycle its
        // id, so a later entry can never alias the failed one.
        type_into(&mut form, VaultFormField::Secret, ENTRY_SECRET);
        assert_eq!(form.add_entry(Some(&dir), NOW), VaultFormMessage::Added(2));
        assert_eq!(form.entries().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn typing_bounds_focus_and_masking() {
        let mut form = VaultForm::new(VaultFormMode::Create);
        assert_eq!(form.focus(), VaultFormField::Password);
        // Add-entry fields are not focusable while locked.
        assert!(!form.focus_field(VaultFormField::Title));
        assert!(!form.focus_field(VaultFormField::Secret));
        // Control characters refused everywhere.
        assert!(!form.type_char('\n'));
        assert!(!form.type_char('\0'));
        type_into(&mut form, VaultFormField::Password, "p@ss word");
        assert_eq!(form.masked_password(), "*********");
        form.focus_next();
        assert_eq!(form.focus(), VaultFormField::Confirm);
        form.focus_next();
        assert_eq!(form.focus(), VaultFormField::Password);
        // Backspace edits the focused field.
        form.backspace();
        assert_eq!(form.masked_password(), "********");
        // Debug never echoes the password.
        let debug = format!("{form:?}");
        assert!(!debug.contains("p@ss"), "{debug}");

        // Password bound is the vault's 4096-byte cap.
        let mut form = VaultForm::new(VaultFormMode::Unlock);
        assert!(!form.focus_field(VaultFormField::Confirm));
        form.focus_next();
        assert_eq!(
            form.focus(),
            VaultFormField::Password,
            "single field cycles"
        );
        for _ in 0..MAX_PASSWORD_BYTES {
            assert!(form.type_char('a'));
        }
        assert!(!form.type_char('a'));
        assert_eq!(form.masked_password().len(), MASK_CAP);

        // Title/username caps and format-character refusal,
        // exercised on an unlocked form without KDF cost via
        // the locked-field refusal above; here just the caps
        // through a created vault would cost a derivation, so
        // assert the constants stay within the vault bound.
        assert!(MAX_TITLE_BYTES <= vault::MAX_FIELD_LEN);
        assert!(MAX_USERNAME_BYTES <= vault::MAX_FIELD_LEN);
        assert!(MAX_SECRET_BYTES <= vault::MAX_FIELD_LEN);
    }

    #[test]
    fn message_success_and_audit_labels() {
        let cases = [
            (VaultFormMessage::Created, true, "created"),
            (VaultFormMessage::Unlocked(3), true, "unlocked"),
            (VaultFormMessage::Added(7), true, "added"),
            (VaultFormMessage::Locked, true, "locked"),
            (
                VaultFormMessage::PasswordRequired,
                false,
                "password required",
            ),
            (
                VaultFormMessage::PasswordTooShort,
                false,
                "password too short",
            ),
            (
                VaultFormMessage::PasswordMismatch,
                false,
                "password mismatch",
            ),
            (VaultFormMessage::TitleRequired, false, "title required"),
            (VaultFormMessage::SecretRequired, false, "secret required"),
            (VaultFormMessage::NoStateDir, false, "no state directory"),
            (VaultFormMessage::AlreadyExists, false, "already exists"),
            (
                VaultFormMessage::Failed("boom".into()),
                false,
                "failed closed",
            ),
        ];
        for (message, success, label) in cases {
            assert_eq!(message.is_success(), success, "{message:?}");
            assert_eq!(message.audit_label(), label, "{message:?}");
            assert!(!message.audit_label().contains("boom"));
        }
    }
}
