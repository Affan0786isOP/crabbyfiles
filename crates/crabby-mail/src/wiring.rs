//! Live wiring between the account-setup UI, the credential
//! source, IMAP sync, and the SMTP offline outbox.
//!
//! Credential rules (enforced here, not left to the UI):
//! - A password is held only in memory for the session
//!   ([`SessionVault`]) or read once from the
//!   `CRABBY_MAIL_PASSWORD` environment variable at startup. It
//!   is never written to the JSON store, never logged, and its
//!   `Debug` output is redacted. There is no OS keychain backend
//!   yet; the UI labels the source honestly instead of implying
//!   one exists.
//! - Account setup refuses plaintext (`TlsMode::None`) server
//!   configs outright, matching the protocol layer's refusal to
//!   send credentials unencrypted.
//! - Saving an account never marks it Connected. Only a
//!   completed sync cycle does that; failures surface as
//!   Offline (network) or Failed with the server's scrubbed
//!   error text, and queued mail stays queued.
//!
//! Sent mail is APPENDed to the server Sent folder after the
//! SMTP drain (best-effort: delivery already happened, failures
//! surface as warnings), and [`IdleWatch`] + [`idle_round`]
//! drive IDLE push-triggered resync with a labeled polling
//! fallback when the server has no IDLE. The protocol layer also
//! implements EXPUNGE and CONDSTORE flag sync (not yet driven by
//! this wiring's sync cycle). Password / app-password auth is
//! what the dialog offers; XOAUTH2 SASL exists in the protocol
//! layer and the OAuth2 flow is designed in `crate::oauth`
//! (needs a registered client id + keychain storage before it
//! can be offered).

use std::fmt;

use crate::protocol::{
    send_queued, send_queued_with_client, sync_account, sync_with_client, DrainReport, ImapClient,
    MailError, QueueState, Secret, SmtpClient, SyncReport, Transport,
};
use crate::{is_valid_email, Account, MailStore, ServerConfig, SyncState, TlsMode};

/// Environment variable read once at startup for the account
/// password / app password. Session-only; never persisted.
pub const PASSWORD_ENV: &str = "CRABBY_MAIL_PASSWORD";

/// Newest messages imported per folder on each sync.
pub const SYNC_LIMIT_PER_FOLDER: usize = 100;

// ---------------------------------------------------------------- credentials

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialSourceKind {
    None,
    Environment,
    Session,
}

impl CredentialSourceKind {
    pub fn label(self) -> &'static str {
        match self {
            CredentialSourceKind::None => "no credential yet",
            CredentialSourceKind::Environment => {
                "password from CRABBY_MAIL_PASSWORD (session only, not saved)"
            }
            CredentialSourceKind::Session => "password held for this session only (not saved)",
        }
    }
}

/// In-memory credential holder. The value is overwritten on
/// clear/drop and never appears in `Debug`, logs, or the store.
pub struct SessionVault {
    value: Option<String>,
    kind: CredentialSourceKind,
}

impl SessionVault {
    pub fn empty() -> Self {
        Self {
            value: None,
            kind: CredentialSourceKind::None,
        }
    }

    /// Read `CRABBY_MAIL_PASSWORD` once. Empty counts as absent.
    pub fn from_env() -> Self {
        Self::from_env_value(std::env::var(PASSWORD_ENV).ok())
    }

    pub fn from_env_value(value: Option<String>) -> Self {
        match value {
            Some(v) if !v.is_empty() => Self {
                value: Some(v),
                kind: CredentialSourceKind::Environment,
            },
            _ => Self::empty(),
        }
    }

    pub fn set_session(&mut self, value: String) {
        self.clear();
        if !value.is_empty() {
            self.value = Some(value);
            self.kind = CredentialSourceKind::Session;
        }
    }

    pub fn clear(&mut self) {
        if let Some(mut v) = self.value.take() {
            // Best-effort overwrite of the live buffer.
            let bytes = unsafe { v.as_bytes_mut() };
            for b in bytes.iter_mut() {
                *b = 0;
            }
            std::hint::black_box(&v);
        }
        self.kind = CredentialSourceKind::None;
    }

    pub fn has_credential(&self) -> bool {
        self.value.as_deref().is_some_and(|v| !v.is_empty())
    }

    pub fn kind(&self) -> CredentialSourceKind {
        if self.has_credential() {
            self.kind
        } else {
            CredentialSourceKind::None
        }
    }

    /// A fresh `Secret` for one connect attempt.
    pub fn secret(&self) -> Option<Secret> {
        self.value
            .as_ref()
            .filter(|v| !v.is_empty())
            .map(|v| Secret::new(v.clone()))
    }
}

impl fmt::Debug for SessionVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "SessionVault {{ kind: {:?}, present: {} }}",
            self.kind(),
            self.has_credential()
        )
    }
}

impl Drop for SessionVault {
    fn drop(&mut self) {
        self.clear();
    }
}

// ---------------------------------------------------------------- account setup

/// Editable account-setup form. `password` lives only in this
/// struct until `apply` moves it into a `Secret`; it is masked
/// in the UI and never serialized.
#[derive(Clone)]
pub struct AccountSetupForm {
    pub display_name: String,
    pub email: String,
    pub imap_host: String,
    pub imap_port: String,
    pub imap_tls: TlsMode,
    pub imap_username: String,
    pub smtp_host: String,
    pub smtp_port: String,
    pub smtp_tls: TlsMode,
    pub smtp_username: String,
    pub password: String,
    /// Validation / server errors to show in the dialog.
    pub errors: Vec<String>,
    /// Non-error note (e.g. credential source, honest limits).
    pub notice: String,
}

impl fmt::Debug for AccountSetupForm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountSetupForm")
            .field("email", &self.email)
            .field("imap_host", &self.imap_host)
            .field("smtp_host", &self.smtp_host)
            .field("password", &"<redacted>")
            .finish()
    }
}

impl Default for AccountSetupForm {
    fn default() -> Self {
        Self {
            display_name: String::new(),
            email: String::new(),
            imap_host: String::new(),
            imap_port: "993".into(),
            imap_tls: TlsMode::ImplicitTls,
            imap_username: String::new(),
            smtp_host: String::new(),
            smtp_port: "587".into(),
            smtp_tls: TlsMode::StartTls,
            smtp_username: String::new(),
            password: String::new(),
            errors: Vec::new(),
            notice: String::new(),
        }
    }
}

impl AccountSetupForm {
    /// Prefill from an existing account (password stays blank;
    /// blank means "keep the credential already held").
    pub fn from_account(account: Option<&Account>) -> Self {
        let mut form = Self::default();
        if let Some(acc) = account {
            if acc.sync_state != SyncState::DemoLocal {
                form.display_name = acc.display_name.clone();
                form.email = acc.email.clone();
            }
            if let Some(imap) = &acc.imap {
                form.imap_host = imap.host.clone();
                form.imap_port = imap.port.to_string();
                form.imap_tls = imap.tls;
                form.imap_username = imap.username.clone();
            }
            if let Some(smtp) = &acc.smtp {
                form.smtp_host = smtp.host.clone();
                form.smtp_port = smtp.port.to_string();
                form.smtp_tls = smtp.tls;
                form.smtp_username = smtp.username.clone();
            }
        }
        form
    }

    /// Deterministic fake values for screenshot QA. The password
    /// is an obvious fake and renders masked.
    pub fn demo() -> Self {
        Self {
            display_name: "Demo User".into(),
            email: "demo@example.com".into(),
            imap_host: "imap.example.com".into(),
            imap_port: "993".into(),
            imap_tls: TlsMode::ImplicitTls,
            imap_username: "demo@example.com".into(),
            smtp_host: "smtp.example.com".into(),
            smtp_port: "587".into(),
            smtp_tls: TlsMode::StartTls,
            smtp_username: "demo@example.com".into(),
            password: "demo-app-password".into(),
            errors: Vec::new(),
            notice: "Screenshot demo values - no real account is contacted.".into(),
        }
    }

    fn username_or_email(&self, username: &str) -> String {
        let u = username.trim();
        if u.is_empty() {
            self.email.trim().to_string()
        } else {
            u.to_string()
        }
    }

    /// All validation errors, in field order. `has_credential`
    /// is true when the vault already holds a password, making
    /// the password field optional on re-save.
    pub fn validate(&self, has_credential: bool) -> Vec<String> {
        let mut errors = Vec::new();
        if !is_valid_email(self.email.trim()) {
            errors.push("Enter a valid email address.".into());
        }
        for (label, host, port, tls) in [
            ("IMAP", &self.imap_host, &self.imap_port, self.imap_tls),
            ("SMTP", &self.smtp_host, &self.smtp_port, self.smtp_tls),
        ] {
            if !is_valid_host(host.trim()) {
                errors.push(format!(
                    "{label} server must be a hostname like imap.example.com."
                ));
            }
            match port.trim().parse::<u32>() {
                Ok(p) if (1..=65535).contains(&p) => {}
                _ => errors.push(format!("{label} port must be between 1 and 65535.")),
            }
            if tls == TlsMode::None {
                errors.push(format!(
                    "{label} must use STARTTLS or implicit TLS; plaintext login is refused."
                ));
            }
        }
        for (label, username) in [
            ("IMAP username", &self.imap_username),
            ("SMTP username", &self.smtp_username),
        ] {
            if username
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
            {
                errors.push(format!("{label} must not contain spaces."));
            }
        }
        if self.password.is_empty() && !has_credential {
            errors.push(
                "Enter the account password or app password (held for this session only, never saved), or set CRABBY_MAIL_PASSWORD."
                    .into(),
            );
        }
        errors
    }

    /// Write the account into the store. Updates `existing_id`
    /// when it names a configured account; a demo account is
    /// left untouched and a fresh account is created instead, so
    /// demo mail never mixes into a real mailbox. Returns the
    /// account id and the typed password (when present),
    /// clearing the form's copy either way. The caller must move
    /// the password straight into a [`SessionVault`] and never
    /// log or persist it.
    pub fn apply(
        &mut self,
        store: &mut MailStore,
        existing_id: Option<&str>,
        has_credential: bool,
    ) -> Result<(String, Option<String>), Vec<String>> {
        let errors = self.validate(has_credential);
        if !errors.is_empty() {
            self.errors = errors.clone();
            return Err(errors);
        }
        self.errors.clear();
        let email = self.email.trim().to_string();
        let display_name = {
            let name = self.display_name.trim();
            if name.is_empty() {
                email.split('@').next().unwrap_or("Mail").to_string()
            } else {
                name.to_string()
            }
        };
        let reusable = existing_id.filter(|id| {
            store
                .account(id)
                .is_some_and(|a| a.sync_state != SyncState::DemoLocal)
        });
        let account_id = match reusable {
            Some(id) => id.to_string(),
            None => store.add_account(&display_name, &email),
        };
        let imap = ServerConfig {
            host: self.imap_host.trim().to_string(),
            port: self.imap_port.trim().parse().unwrap_or(993),
            tls: self.imap_tls,
            username: self.username_or_email(&self.imap_username),
        };
        let smtp = ServerConfig {
            host: self.smtp_host.trim().to_string(),
            port: self.smtp_port.trim().parse().unwrap_or(587),
            tls: self.smtp_tls,
            username: self.username_or_email(&self.smtp_username),
        };
        if let Some(acc) = store.accounts.iter_mut().find(|a| a.id == account_id) {
            acc.display_name = display_name;
            acc.email = email;
            acc.imap = Some(imap);
            acc.smtp = Some(smtp);
            // Configured, not connected: only a finished sync
            // cycle may claim Connected.
            acc.sync_state = SyncState::Offline;
        }
        let secret = if self.password.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.password))
        };
        Ok((account_id, secret))
    }
}

/// Hostname check for server fields: dot-separated labels of
/// letters/digits/hyphens (or `localhost`), no spaces, slashes,
/// or control characters that could break command framing.
pub fn is_valid_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    if host == "localhost" {
        return true;
    }
    if !host.contains('.') || host.starts_with('.') || host.ends_with('.') {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// True when the account has both servers configured.
pub fn account_is_configured(account: Option<&Account>) -> bool {
    account.is_some_and(|a| a.imap.is_some() && a.smtp.is_some())
}

// ---------------------------------------------------------------- queue status

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueueStatus {
    pub queued: usize,
    pub due: usize,
    pub deferred: usize,
    pub failed: usize,
    pub next_attempt_unix: Option<i64>,
    pub last_error: Option<String>,
}

impl QueueStatus {
    pub fn summarize(store: &MailStore, account_id: &str, now_unix: i64) -> Self {
        let mut status = QueueStatus::default();
        for entry in store
            .outbox_queue
            .iter()
            .filter(|q| q.account_id == account_id)
        {
            match entry.state {
                QueueState::Queued | QueueState::Sending => {
                    status.queued += 1;
                    if entry.is_due(now_unix) {
                        status.due += 1;
                    } else {
                        status.deferred += 1;
                        status.next_attempt_unix = Some(
                            status
                                .next_attempt_unix
                                .map_or(entry.next_attempt_unix, |n| {
                                    n.min(entry.next_attempt_unix)
                                }),
                        );
                    }
                }
                QueueState::Failed => status.failed += 1,
                QueueState::Sent => {}
            }
            if status.last_error.is_none() {
                status.last_error = entry.last_error.clone();
            }
        }
        status
    }

    pub fn is_empty(&self) -> bool {
        self.queued == 0 && self.failed == 0
    }

    /// Footer-ready summary, e.g. "Outbox: 2 queued (1 due,
    /// next retry in 5m), 1 failed - kept for retry".
    pub fn label(&self, now_unix: i64) -> String {
        if self.is_empty() {
            return "Outbox empty".into();
        }
        let mut parts = Vec::new();
        if self.queued > 0 {
            let mut detail = Vec::new();
            if self.due > 0 {
                detail.push(format!("{} due", self.due));
            }
            if let Some(next) = self.next_attempt_unix {
                detail.push(format!("next retry {}", retry_label(next, now_unix)));
            }
            if detail.is_empty() {
                parts.push(format!("{} queued", self.queued));
            } else {
                parts.push(format!("{} queued ({})", self.queued, detail.join(", ")));
            }
        }
        if self.failed > 0 {
            parts.push(format!("{} failed - kept for retry", self.failed));
        }
        format!("Outbox: {}", parts.join(", "))
    }
}

fn retry_label(next_attempt_unix: i64, now_unix: i64) -> String {
    let delta = next_attempt_unix - now_unix;
    if delta <= 0 {
        "now".into()
    } else if delta < 60 {
        format!("in {delta}s")
    } else if delta < 3600 {
        format!("in {}m", (delta + 59) / 60)
    } else {
        format!("in {}h", (delta + 3599) / 3600)
    }
}

// ---------------------------------------------------------------- sync session

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncPhase {
    NotConfigured,
    /// Configured with a credential; no cycle run yet.
    Ready,
    Connecting,
    Connected,
    Offline,
    Failed,
}

impl SyncPhase {
    pub fn label(self) -> &'static str {
        match self {
            SyncPhase::NotConfigured => "No account connected",
            SyncPhase::Ready => "Account configured - not synced yet",
            SyncPhase::Connecting => "Syncing (IMAP + Outbox)...",
            SyncPhase::Connected => "Connected via IMAP/SMTP over TLS",
            SyncPhase::Offline => "Offline - queued mail will retry",
            SyncPhase::Failed => "Sync failed - mail stays queued",
        }
    }
}

/// GUI-facing sync state machine. The window owns one of these;
/// a background thread runs the blocking cycle and reports a
/// [`CycleOutcome`] back, so the UI never blocks on the network
/// and never claims a state the cycle did not reach.
#[derive(Clone, Debug)]
pub struct SyncSession {
    pub phase: SyncPhase,
    pub last_error: Option<String>,
    pub last_summary: Option<String>,
    pub last_sync_unix: Option<i64>,
    pub queue: QueueStatus,
}

impl Default for SyncSession {
    fn default() -> Self {
        Self {
            phase: SyncPhase::NotConfigured,
            last_error: None,
            last_summary: None,
            last_sync_unix: None,
            queue: QueueStatus::default(),
        }
    }
}

impl SyncSession {
    pub fn refresh(&mut self, store: &MailStore, account_id: &str, now_unix: i64) {
        self.queue = QueueStatus::summarize(store, account_id, now_unix);
        if self.phase == SyncPhase::NotConfigured
            && account_is_configured(store.account(account_id))
        {
            self.phase = SyncPhase::Ready;
        }
    }

    /// Gate a cycle start. On refusal the phase/error describe
    /// exactly what is missing (setup vs credential).
    pub fn begin(
        &mut self,
        store: &MailStore,
        account_id: &str,
        has_credential: bool,
        now_unix: i64,
    ) -> Result<(), String> {
        self.refresh(store, account_id, now_unix);
        if self.phase == SyncPhase::Connecting {
            return Err("A sync is already running.".into());
        }
        if !account_is_configured(store.account(account_id)) {
            self.phase = SyncPhase::NotConfigured;
            self.last_error = Some(
                "No mail account configured yet. Open Account to add IMAP/SMTP servers.".into(),
            );
            return Err(self.last_error.clone().unwrap());
        }
        if !has_credential {
            self.phase = SyncPhase::Ready;
            self.last_error = Some(
                "No password available for this session. Open Account and enter it, or set CRABBY_MAIL_PASSWORD."
                    .into(),
            );
            return Err(self.last_error.clone().unwrap());
        }
        self.phase = SyncPhase::Connecting;
        self.last_error = None;
        Ok(())
    }

    pub fn finish(
        &mut self,
        store: &MailStore,
        account_id: &str,
        outcome: &CycleOutcome,
        now_unix: i64,
    ) {
        self.refresh(store, account_id, now_unix);
        self.last_summary = Some(outcome.summary());
        match (&outcome.error, outcome.offline) {
            (Some(err), true) => {
                self.phase = SyncPhase::Offline;
                self.last_error = Some(err.clone());
            }
            (Some(err), false) => {
                self.phase = SyncPhase::Failed;
                self.last_error = Some(err.clone());
            }
            (None, _) => {
                self.phase = SyncPhase::Connected;
                self.last_error = outcome.warning.clone();
                self.last_sync_unix = Some(now_unix);
            }
        }
    }

    /// One-line footer status: phase, queue, and last error.
    pub fn status_line(&self, now_unix: i64) -> String {
        let mut line = self.phase.label().to_string();
        if !self.queue.is_empty() {
            line.push_str(" - ");
            line.push_str(&self.queue.label(now_unix));
        }
        if let Some(err) = &self.last_error {
            line.push_str(" - ");
            line.push_str(err);
        } else if let Some(summary) = &self.last_summary {
            if self.phase == SyncPhase::Connected {
                line.push_str(" - ");
                line.push_str(summary);
            }
        }
        line
    }
}

// ---------------------------------------------------------------- cycle runner

#[derive(Clone, Debug, Default)]
pub struct CycleOutcome {
    pub sync: Option<SyncReport>,
    pub drain: Option<DrainReport>,
    /// Fatal for this cycle (sync failed; send not attempted,
    /// or send connect/auth failed after a good sync).
    pub error: Option<String>,
    /// Non-fatal: some queued entries failed and will retry.
    pub warning: Option<String>,
    /// True when the failure looks like no network link.
    pub offline: bool,
    /// True when SMTP was not contacted because nothing was due.
    pub smtp_skipped_nothing_due: bool,
    /// Sent messages APPENDed to the server Sent folder.
    pub appended_to_sent: usize,
}

impl CycleOutcome {
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(sync) = &self.sync {
            parts.push(format!(
                "synced {} folders, {} new, {} already present",
                sync.folders_synced, sync.imported, sync.already_present
            ));
            if !sync.folder_errors.is_empty() {
                parts.push(format!(
                    "{} folder(s) skipped: {}",
                    sync.folder_errors.len(),
                    sync.folder_errors.join("; ")
                ));
            }
        }
        if let Some(drain) = &self.drain {
            if !drain.sent_ids.is_empty() {
                parts.push(format!("sent {}", drain.sent_ids.len()));
            }
            if !drain.failed_ids.is_empty() {
                parts.push(format!(
                    "{} send(s) failed, will retry",
                    drain.failed_ids.len()
                ));
            }
            if drain.deferred > 0 {
                parts.push(format!("{} waiting for retry time", drain.deferred));
            }
        }
        if self.appended_to_sent > 0 {
            parts.push(format!("filed {} in server Sent", self.appended_to_sent));
        }
        if self.smtp_skipped_nothing_due {
            parts.push("Outbox empty, SMTP not contacted".into());
        }
        if parts.is_empty() {
            match &self.error {
                Some(err) => err.clone(),
                None => "nothing to do".into(),
            }
        } else {
            parts.join("; ")
        }
    }
}

fn outcome_error(err: &MailError) -> CycleOutcome {
    CycleOutcome {
        error: Some(err.to_string()),
        offline: matches!(err, MailError::Io(_)),
        ..CycleOutcome::default()
    }
}

/// One full cycle over already-connected clients (the mock
/// integration path): IMAP sync first, then drain due outbox
/// entries through the authenticated SMTP client. A sync
/// failure skips the send so queued mail is never half-tried
/// against a link that just proved dead.
pub fn perform_cycle_with_clients<T: Transport, U: Transport>(
    store: &mut MailStore,
    account_id: &str,
    secret: &Secret,
    now_unix: i64,
    imap: &mut ImapClient<T>,
    smtp: Option<&mut SmtpClient<U>>,
) -> CycleOutcome {
    let sync = match sync_with_client(
        store,
        account_id,
        imap,
        secret,
        now_unix,
        SYNC_LIMIT_PER_FOLDER,
    ) {
        Ok(report) => report,
        Err(e) => return outcome_error(&e),
    };
    let mut outcome = CycleOutcome {
        sync: Some(sync),
        ..CycleOutcome::default()
    };
    match smtp {
        Some(client) => {
            // Capture raw messages before the drain removes them,
            // so sent mail can be APPENDed to server Sent.
            let raw_by_id: std::collections::HashMap<String, String> = store
                .outbox_queue
                .iter()
                .map(|q| (q.id.clone(), q.raw_message.clone()))
                .collect();
            let drain = send_queued_with_client(store, account_id, client, now_unix);
            if !drain.failed_ids.is_empty() {
                outcome.warning = QueueStatus::summarize(store, account_id, now_unix)
                    .last_error
                    .map(|e| format!("send failed, will retry: {e}"));
            }
            let sent_raws: Vec<String> = drain
                .sent_ids
                .iter()
                .filter_map(|id| raw_by_id.get(id).cloned())
                .collect();
            let (appended, append_error) = append_sent_with_client(imap, &sent_raws);
            outcome.appended_to_sent = appended;
            if let Some(error) = append_error {
                outcome.warning = Some(match outcome.warning.take() {
                    Some(existing) => format!("{existing}; {error}"),
                    None => error,
                });
            }
            outcome.drain = Some(drain);
        }
        None => {
            outcome.smtp_skipped_nothing_due = true;
        }
    }
    outcome
}

/// Production cycle used by the GUI worker thread: connect
/// IMAP (TLS per config), sync every folder, then connect SMTP
/// and drain due outbox entries. Each leg reconnects so a
/// failure in one never leaves a half-open client behind.
pub fn perform_live_cycle(
    store: &mut MailStore,
    account_id: &str,
    secret: &Secret,
    now_unix: i64,
) -> CycleOutcome {
    let sync = match sync_account(store, account_id, secret, now_unix) {
        Ok(report) => report,
        Err(e) => return outcome_error(&e),
    };
    let due_before = store
        .outbox_queue
        .iter()
        .any(|q| q.account_id == account_id && q.is_due(now_unix));
    let mut outcome = CycleOutcome {
        sync: Some(sync),
        smtp_skipped_nothing_due: !due_before,
        ..CycleOutcome::default()
    };
    let raw_by_id: std::collections::HashMap<String, String> = store
        .outbox_queue
        .iter()
        .map(|q| (q.id.clone(), q.raw_message.clone()))
        .collect();
    match send_queued(store, account_id, secret, now_unix) {
        Ok(drain) => {
            if !drain.failed_ids.is_empty() {
                outcome.warning = QueueStatus::summarize(store, account_id, now_unix)
                    .last_error
                    .map(|e| format!("send failed, will retry: {e}"));
            }
            let sent_raws: Vec<String> = drain
                .sent_ids
                .iter()
                .filter_map(|id| raw_by_id.get(id).cloned())
                .collect();
            if !sent_raws.is_empty() {
                match append_sent_live(store, account_id, secret, &sent_raws) {
                    Ok(appended) => outcome.appended_to_sent = appended,
                    Err(error) => {
                        outcome.warning = Some(match outcome.warning.take() {
                            Some(existing) => format!("{existing}; {error}"),
                            None => error,
                        });
                    }
                }
            }
            outcome.drain = Some(drain);
        }
        Err(e) => {
            // Sync succeeded; only the send leg failed. Queued
            // entries are untouched and retry next cycle.
            outcome.error = Some(format!("IMAP synced, but SMTP failed: {e}"));
            outcome.offline = matches!(e, MailError::Io(_));
        }
    }
    outcome
}

/// Production APPEND leg: fresh IMAP connection, login, file
/// sent mail in server Sent, logout.
fn append_sent_live(
    store: &MailStore,
    account_id: &str,
    secret: &Secret,
    raw_messages: &[String],
) -> Result<usize, String> {
    let account = store
        .account(account_id)
        .ok_or_else(|| format!("unknown account {account_id}"))?;
    let config = account
        .imap
        .clone()
        .ok_or_else(|| "no IMAP server configured for APPEND".to_string())?;
    let mut client = ImapClient::connect(&config)
        .map_err(|e| format!("sent mail not filed in server Sent: {e}"))?;
    client
        .login(&config.username, secret)
        .map_err(|e| format!("sent mail not filed in server Sent: {e}"))?;
    let (appended, error) = append_sent_with_client(&mut client, raw_messages);
    let _ = client.logout();
    match error {
        Some(error) if appended == 0 => Err(error),
        _ => Ok(appended),
    }
}

// ---------------------------------------------------------------- IDLE watch

/// How long the watcher lets one IDLE session run before
/// re-issuing (RFC 2177: servers may drop idle connections
/// after 30 min; the protocol layer's own cap is
/// `crate::protocol::IDLE_REISSUE_SECS` = 29 min).
pub const IDLE_WATCH_REISSUE_SECS: i64 = 25 * 60;
/// Polling fallback interval when the server has no IDLE.
pub const POLL_FALLBACK_SECS: i64 = 5 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleState {
    Stopped,
    Watching,
    /// Folder changed; caller should run a sync cycle.
    ResyncNeeded,
    /// Connection lost; reconnect after the backoff.
    Backoff,
    /// Server has no IDLE; caller polls instead.
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleAction {
    Wait,
    Resync,
    Reissue,
    Reconnect { delay_secs: i64 },
    PollInstead,
}

/// Pure IDLE watch state machine: the GUI thread owns the
/// socket, this decides what events/deadlines mean. Backoff is
/// exponential (30s doubling, 5 min cap) and resets on a clean
/// IDLE session.
#[derive(Clone, Debug)]
pub struct IdleWatch {
    pub state: IdleState,
    pub watching_since_unix: Option<i64>,
    pub failures: u32,
    pub last_event: Option<String>,
}

impl Default for IdleWatch {
    fn default() -> Self {
        Self {
            state: IdleState::Stopped,
            watching_since_unix: None,
            failures: 0,
            last_event: None,
        }
    }
}

impl IdleWatch {
    pub fn start(&mut self, now_unix: i64) {
        self.state = IdleState::Watching;
        self.watching_since_unix = Some(now_unix);
    }

    pub fn stop(&mut self) {
        self.state = IdleState::Stopped;
        self.watching_since_unix = None;
    }

    pub fn mark_unsupported(&mut self) {
        self.state = IdleState::Unsupported;
        self.watching_since_unix = None;
    }

    /// Deadline check while watching.
    pub fn tick(&self, now_unix: i64) -> IdleAction {
        match self.state {
            IdleState::Watching => {
                let since = self.watching_since_unix.unwrap_or(now_unix);
                if now_unix - since >= IDLE_WATCH_REISSUE_SECS {
                    IdleAction::Reissue
                } else {
                    IdleAction::Wait
                }
            }
            IdleState::ResyncNeeded => IdleAction::Resync,
            IdleState::Unsupported => IdleAction::PollInstead,
            IdleState::Backoff => IdleAction::Reconnect {
                delay_secs: Self::backoff_secs(self.failures),
            },
            IdleState::Stopped => IdleAction::Wait,
        }
    }

    pub fn on_events(&mut self, events: &[crate::protocol::IdleEvent]) -> IdleAction {
        if events.iter().any(|e| e.needs_resync()) {
            self.state = IdleState::ResyncNeeded;
            self.last_event = Some(format!("{} update(s) via IDLE", events.len()));
            self.failures = 0;
            return IdleAction::Resync;
        }
        if events
            .iter()
            .any(|e| matches!(e, crate::protocol::IdleEvent::Bye(_)))
        {
            return self.on_failure("server closed the IDLE connection");
        }
        IdleAction::Wait
    }

    pub fn on_failure(&mut self, error: &str) -> IdleAction {
        self.failures = self.failures.saturating_add(1);
        self.state = IdleState::Backoff;
        self.watching_since_unix = None;
        self.last_event = Some(error.to_string());
        IdleAction::Reconnect {
            delay_secs: Self::backoff_secs(self.failures),
        }
    }

    pub fn backoff_secs(failures: u32) -> i64 {
        let shift = failures.saturating_sub(1).min(4);
        (30i64 << shift).min(300)
    }

    pub fn label(&self) -> &'static str {
        match self.state {
            IdleState::Stopped => "Push (IDLE) off",
            IdleState::Watching => "Watching for new mail (IDLE)",
            IdleState::ResyncNeeded => "New mail arrived (IDLE)",
            IdleState::Backoff => "IDLE reconnecting",
            IdleState::Unsupported => "Server has no IDLE; polling instead",
        }
    }
}

/// One IDLE round on an authenticated client: select the
/// folder, wait for an update or `timeout`, DONE. Returns the
/// events; `MailError::Unsupported` when the server has no IDLE
/// (caller falls back to polling and labels it).
pub fn idle_round<T: Transport>(
    client: &mut ImapClient<T>,
    folder: &str,
    timeout: std::time::Duration,
) -> Result<Vec<crate::protocol::IdleEvent>, MailError> {
    if !client.capabilities().is_empty() && !client.supports_idle() {
        return Err(MailError::Unsupported(
            "server does not advertise IDLE; fall back to polling".into(),
        ));
    }
    client.select(folder)?;
    client.idle_wait(timeout)
}

/// Append sent messages to the server Sent folder on an
/// authenticated client. Best-effort by design: the mail is
/// already delivered and filed locally, so failures are
/// reported as a warning, never as a send failure. Returns
/// (appended, first error).
pub fn append_sent_with_client<T: Transport>(
    client: &mut ImapClient<T>,
    raw_messages: &[String],
) -> (usize, Option<String>) {
    if raw_messages.is_empty() {
        return (0, None);
    }
    let sent_folder = client
        .list_folders()
        .ok()
        .and_then(|folders| {
            folders
                .into_iter()
                .find(|f| f.kind == crate::FolderKind::Sent)
                .map(|f| f.name)
        })
        .unwrap_or_else(|| "Sent".to_string());
    let flags = crate::Flags {
        read: true,
        ..crate::Flags::default()
    };
    let mut appended = 0usize;
    let mut first_error = None;
    for raw in raw_messages {
        match client.append(&sent_folder, &flags, None, raw.as_bytes()) {
            Ok(_) => appended += 1,
            Err(e) => {
                if first_error.is_none() {
                    first_error = Some(format!(
                        "sent mail could not be filed in server {sent_folder}: {e}"
                    ));
                }
            }
        }
    }
    (appended, first_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{OutgoingMessage, QueuedMessage};
    use crate::{demo_mailbox, Address, ComposeDraft, FolderKind};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::Duration;

    const NOW: i64 = 1_767_225_600;
    const FAKE_PASSWORD: &str = "fake-app-password-123";

    fn valid_form() -> AccountSetupForm {
        AccountSetupForm {
            display_name: "Demo User".into(),
            email: "demo@example.com".into(),
            imap_host: "imap.example.com".into(),
            imap_port: "993".into(),
            imap_tls: TlsMode::ImplicitTls,
            imap_username: String::new(),
            smtp_host: "smtp.example.com".into(),
            smtp_port: "587".into(),
            smtp_tls: TlsMode::StartTls,
            smtp_username: String::new(),
            password: FAKE_PASSWORD.into(),
            errors: Vec::new(),
            notice: String::new(),
        }
    }

    #[test]
    fn setup_validation_rejects_plaintext_bad_host_port_and_email() {
        let mut form = valid_form();
        assert!(
            form.validate(false).is_empty(),
            "{:?}",
            form.validate(false)
        );
        form.imap_tls = TlsMode::None;
        form.smtp_host = "not a host".into();
        form.smtp_port = "70000".into();
        form.email = "nope".into();
        form.password.clear();
        let errors = form.validate(false);
        assert_eq!(errors.len(), 5, "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("plaintext")));
        // Existing credential makes the password field optional.
        let mut form = valid_form();
        form.password.clear();
        assert!(form.validate(true).is_empty());
        assert!(!form.validate(false).is_empty());
        assert!(is_valid_host("imap.example.com"));
        assert!(is_valid_host("localhost"));
        assert!(!is_valid_host("-bad.example.com"));
        assert!(!is_valid_host("exa mple.com"));
        assert!(!is_valid_host("example"));
    }

    #[test]
    fn setup_apply_never_persists_password_and_never_claims_connected() {
        let mut store = demo_mailbox(NOW);
        let demo_id = store.accounts[0].id.clone();
        let mut form = valid_form();
        let (account_id, secret) = form.apply(&mut store, Some(&demo_id), false).unwrap();
        // Demo account untouched; a fresh account was created.
        assert_ne!(account_id, demo_id);
        assert_eq!(store.accounts.len(), 2);
        let acc = store.account(&account_id).unwrap();
        assert_eq!(acc.sync_state, SyncState::Offline);
        assert_eq!(acc.imap.as_ref().unwrap().username, "demo@example.com");
        assert_eq!(acc.smtp.as_ref().unwrap().port, 587);
        assert!(secret.is_some());
        assert!(form.password.is_empty(), "form copy cleared on apply");
        let serialized = store.serialize();
        assert!(
            !serialized.contains(FAKE_PASSWORD),
            "password must never reach the store"
        );
        // Re-apply updates the same configured account in place.
        let mut form = AccountSetupForm::from_account(store.account(&account_id));
        form.display_name = "Renamed".into();
        let (again, secret) = form.apply(&mut store, Some(&account_id), true).unwrap();
        assert_eq!(again, account_id);
        assert!(secret.is_none());
        assert_eq!(store.accounts.len(), 2);
        assert_eq!(store.account(&account_id).unwrap().display_name, "Renamed");
    }

    #[test]
    fn html_safe_text_strips_scripts_links_and_decodes_entities() {
        let html = "<html><head><title>Hi</title><style>p{}</style></head><body>            <h1>Report &amp; figures</h1><p>See <a href=\"https://evil.example/x\">the report</a> &lt;now&gt;.</p>            <ul><li>One</li><li>Two &#8212; done</li></ul>            <img src=\"https://evil.example/track.png\">            <script>steal()</script></body></html>";
        let text = crate::html_to_safe_text(html);
        assert!(text.contains("Report & figures"), "{text}");
        assert!(text.contains("See the report <now>."), "{text}");
        assert!(text.contains("- One"), "{text}");
        assert!(text.contains("- Two \u{2014} done"), "{text}");
        assert!(!text.contains("evil.example"), "{text}");
        assert!(!text.contains("steal"), "{text}");
        assert!(!text.contains("Hi"), "title dropped: {text}");
    }

    #[test]
    fn vault_sources_are_redacted_and_session_only() {
        let mut vault = SessionVault::from_env_value(Some(FAKE_PASSWORD.into()));
        assert_eq!(vault.kind(), CredentialSourceKind::Environment);
        assert!(vault.has_credential());
        let debug = format!("{vault:?}");
        assert!(!debug.contains(FAKE_PASSWORD), "{debug}");
        assert_eq!(
            format!("{:?}", vault.secret().unwrap()),
            "Secret(<redacted>)"
        );
        vault.set_session("other-fake".into());
        assert_eq!(vault.kind(), CredentialSourceKind::Session);
        vault.clear();
        assert!(!vault.has_credential());
        assert!(vault.secret().is_none());
        assert!(!SessionVault::from_env_value(Some(String::new())).has_credential());
        assert!(!SessionVault::from_env_value(None).has_credential());
    }

    #[test]
    fn queue_status_and_session_gates_are_honest() {
        let mut store = MailStore::new();
        let acc = store.add_account("Demo", "demo@example.com");
        let outgoing = OutgoingMessage {
            from: Address::new(Some("Demo"), "demo@example.com"),
            to: vec![Address::new(None, "maya@example.com")],
            cc: vec![],
            bcc: vec![],
            subject: "Hi".into(),
            body: "Body".into(),
            in_reply_to: None,
            message_id: Some("q-1@example.com".into()),
            date_unix: NOW,
        };
        let mut entry = QueuedMessage::new("q1", &acc, "d1", &outgoing, NOW).unwrap();
        entry.next_attempt_unix = NOW + 300;
        store.outbox_queue.push(entry);
        let mut failed = QueuedMessage::new("q2", &acc, "d2", &outgoing, NOW).unwrap();
        failed.state = QueueState::Failed;
        failed.last_error = Some("server refused: mailbox unavailable".into());
        store.outbox_queue.push(failed);

        let status = QueueStatus::summarize(&store, &acc, NOW);
        assert_eq!(status.queued, 1);
        assert_eq!(status.due, 0);
        assert_eq!(status.deferred, 1);
        assert_eq!(status.failed, 1);
        let label = status.label(NOW);
        assert!(label.contains("next retry in 5m"), "{label}");
        assert!(label.contains("1 failed"), "{label}");

        // Session refuses to start without config, then without
        // a credential, naming the missing piece each time.
        let mut session = SyncSession::default();
        let err = session.begin(&store, &acc, true, NOW).unwrap_err();
        assert!(err.contains("No mail account configured"), "{err}");
        assert_eq!(session.phase, SyncPhase::NotConfigured);
        store.accounts[0].imap = Some(ServerConfig {
            host: "imap.example.com".into(),
            port: 993,
            tls: TlsMode::ImplicitTls,
            username: "demo@example.com".into(),
        });
        store.accounts[0].smtp = Some(ServerConfig {
            host: "smtp.example.com".into(),
            port: 587,
            tls: TlsMode::StartTls,
            username: "demo@example.com".into(),
        });
        let err = session.begin(&store, &acc, false, NOW).unwrap_err();
        assert!(err.contains("No password available"), "{err}");
        session.begin(&store, &acc, true, NOW).unwrap();
        assert_eq!(session.phase, SyncPhase::Connecting);
        assert!(session.begin(&store, &acc, true, NOW).is_err());
    }

    // ---- mock servers (loopback only, fake credentials) ----

    struct MockTransport {
        tcp: TcpStream,
        encrypted: bool,
    }
    impl Read for MockTransport {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.tcp.read(buf)
        }
    }
    impl Write for MockTransport {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.tcp.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.tcp.flush()
        }
    }
    impl Transport for MockTransport {
        fn is_encrypted(&self) -> bool {
            self.encrypted
        }
        fn set_read_timeout(&mut self, timeout: Option<Duration>) -> crate::MailResult<()> {
            self.tcp
                .set_read_timeout(timeout)
                .map_err(crate::MailError::Io)
        }
        fn start_tls(&mut self, _host: &str) -> crate::MailResult<()> {
            self.encrypted = true;
            Ok(())
        }
    }

    fn mock_server<F>(handler: F) -> (u16, std::thread::JoinHandle<()>)
    where
        F: FnOnce(&mut BufReader<TcpStream>, &mut TcpStream) + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            handler(&mut reader, &mut writer);
        });
        (port, handle)
    }

    fn connect_mock(port: u16) -> MockTransport {
        let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        // Simulated completed TLS upgrade, like protocol tests.
        MockTransport {
            tcp,
            encrypted: true,
        }
    }

    fn send(w: &mut TcpStream, s: &str) {
        w.write_all(s.as_bytes()).unwrap();
        w.flush().unwrap();
    }
    fn recv(r: &mut BufReader<TcpStream>) -> String {
        let mut line = String::new();
        let _ = r.read_line(&mut line);
        line.trim_end_matches(['\r', '\n']).to_string()
    }

    const FULL_MSG: &str = "From: Maya Chen <maya@example.com>\r\n\
        To: demo@example.com\r\n\
        Subject: Wiring works\r\n\
        Date: Tue, 15 Dec 2026 10:00:00 +0000\r\n\
        Message-ID: <wire-1@example.com>\r\n\
        Content-Type: text/html; charset=utf-8\r\n\
        \r\n\
        <html><body><p>Hello <b>wired</b> world.</p>\
        <script>alert(1)</script></body></html>\r\n";

    fn imap_handler(auth_ok: bool) -> impl FnOnce(&mut BufReader<TcpStream>, &mut TcpStream) {
        move |r, w| {
            send(w, "* OK [CAPABILITY IMAP4rev1] mock ready\r\n");
            loop {
                let line = recv(r);
                if line.is_empty() {
                    return;
                }
                let tag = line.split_whitespace().next().unwrap_or("a000").to_string();
                let upper = line.to_ascii_uppercase();
                if upper.contains(" LOGIN") {
                    if auth_ok {
                        send(w, &format!("{tag} OK logged in\r\n"));
                    } else {
                        // Hostile echo of the password.
                        send(w, &format!("{tag} NO bad password in: {line}\r\n"));
                        return;
                    }
                } else if upper.contains(" LIST") {
                    send(w, "* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n");
                    send(w, "* LIST (\\HasNoChildren \\Sent) \"/\" \"Sent\"\r\n");
                    send(w, &format!("{tag} OK list done\r\n"));
                } else if upper.contains(" SELECT") {
                    send(w, "* 1 EXISTS\r\n* OK [UIDVALIDITY 55] validity\r\n");
                    send(w, &format!("{tag} OK [READ-WRITE] selected\r\n"));
                } else if upper.contains("UID SEARCH") {
                    send(w, "* SEARCH 7\r\n");
                    send(w, &format!("{tag} OK search done\r\n"));
                } else if upper.contains("UID FETCH") {
                    send(
                        w,
                        &format!(
                            "* 1 FETCH (UID 7 FLAGS () BODY[] {{{}}}\r\n",
                            FULL_MSG.len()
                        ),
                    );
                    send(w, FULL_MSG);
                    send(w, ")\r\n");
                    send(w, &format!("{tag} OK fetch done\r\n"));
                } else if upper.contains(" APPEND") {
                    // Literal: {n} then continuation, raw, CRLF.
                    let n: usize = line
                        .rsplit('{')
                        .next()
                        .and_then(|t| t.trim_end_matches('}').parse().ok())
                        .unwrap_or(0);
                    send(w, "+ ready for literal\r\n");
                    let mut buf = vec![0u8; n + 2];
                    use std::io::Read as _;
                    let _ = r.read_exact(&mut buf);
                    send(w, &format!("{tag} OK [APPENDUID 55 42] append done\r\n"));
                } else if upper.contains(" CAPABILITY") {
                    send(w, "* CAPABILITY IMAP4rev1 IDLE UIDPLUS AUTH=XOAUTH2\r\n");
                    send(w, &format!("{tag} OK capability done\r\n"));
                } else if upper.contains(" LOGOUT") {
                    send(w, "* BYE mock closing\r\n");
                    send(w, &format!("{tag} OK logout done\r\n"));
                    return;
                } else {
                    send(w, &format!("{tag} BAD unknown\r\n"));
                }
            }
        }
    }

    fn smtp_handler() -> impl FnOnce(&mut BufReader<TcpStream>, &mut TcpStream) {
        move |r, w| {
            send(w, "220 mock.example.com ESMTP ready\r\n");
            loop {
                let line = recv(r);
                if line.is_empty() {
                    return;
                }
                let upper = line.to_ascii_uppercase();
                if upper.starts_with("EHLO") || upper.starts_with("HELO") {
                    send(w, "250-mock.example.com greets you\r\n");
                    send(w, "250 AUTH PLAIN LOGIN\r\n");
                } else if upper.starts_with("AUTH PLAIN") {
                    send(w, "235 authentication successful\r\n");
                } else if upper.starts_with("MAIL FROM") || upper.starts_with("RCPT TO") {
                    send(w, "250 ok\r\n");
                } else if upper == "DATA" {
                    send(w, "354 go ahead\r\n");
                    loop {
                        if recv(r) == "." {
                            break;
                        }
                    }
                    send(w, "250 queued as WIRE1\r\n");
                } else if upper == "QUIT" {
                    send(w, "221 bye\r\n");
                    return;
                } else {
                    send(w, "502 not implemented\r\n");
                }
            }
        }
    }

    fn configured_store_with_queue() -> (MailStore, String) {
        let mut store = MailStore::new();
        let mut form = valid_form();
        let (acc, secret) = form.apply(&mut store, None, false).unwrap();
        assert!(secret.is_some());
        // Queue one outgoing message + its Outbox placeholder,
        // exactly as the compose path does.
        let draft = ComposeDraft::new("draft-wire", &acc, NOW);
        let outgoing = OutgoingMessage::from_draft(
            &{
                let mut d = draft.clone();
                d.to = vec!["maya@example.com".into()];
                d.subject = "Queued hello".into();
                d.body = "Sent through the mock.".into();
                d
            },
            Address::new(Some("Demo User"), "demo@example.com"),
            NOW,
        );
        store.outbox_queue.push(
            QueuedMessage::new("queue-draft-wire", &acc, "draft-wire", &outgoing, NOW).unwrap(),
        );
        let outbox = store
            .system_folder(&acc, FolderKind::Outbox)
            .unwrap()
            .id
            .clone();
        let mut msg = draft.to_message(
            &outbox,
            Address::new(Some("Demo User"), "demo@example.com"),
            NOW,
        );
        msg.id = "outbox-draft-wire".into();
        store.add_message(msg);
        (store, acc)
    }

    #[test]
    fn full_cycle_syncs_folders_and_drains_outbox_through_mocks() {
        let (mut store, acc) = configured_store_with_queue();
        let (imap_port, imap_server) = mock_server(imap_handler(true));
        let (smtp_port, smtp_server) = mock_server(smtp_handler());
        let secret = Secret::new(FAKE_PASSWORD);
        let mut imap = ImapClient::new(connect_mock(imap_port)).unwrap();
        let mut smtp = SmtpClient::new(connect_mock(smtp_port), "example.com").unwrap();
        smtp.authenticate("demo@example.com", &secret).unwrap();

        let mut session = SyncSession::default();
        session.begin(&store, &acc, true, NOW).unwrap();
        let outcome =
            perform_cycle_with_clients(&mut store, &acc, &secret, NOW, &mut imap, Some(&mut smtp));
        assert!(outcome.error.is_none(), "{:?}", outcome.error);
        let sync = outcome.sync.as_ref().unwrap();
        assert_eq!(sync.folders_synced, 2, "Inbox and Sent both sync");
        assert_eq!(sync.imported, 2);
        assert_eq!(outcome.drain.as_ref().unwrap().sent_ids.len(), 1);
        assert_eq!(
            outcome.appended_to_sent, 1,
            "sent mail APPENDed to server Sent"
        );
        assert!(outcome.warning.is_none(), "{:?}", outcome.warning);
        assert!(store.outbox_queue.is_empty());
        // Queued placeholder moved Outbox -> Sent.
        let sent_id = store
            .system_folder(&acc, FolderKind::Sent)
            .unwrap()
            .id
            .clone();
        assert_eq!(
            store.message("outbox-draft-wire").unwrap().folder_id,
            sent_id
        );
        // HTML-only import renders as safe text, script gone.
        let inbox_id = store
            .system_folder(&acc, FolderKind::Inbox)
            .unwrap()
            .id
            .clone();
        let imported = &store.folder_messages(&inbox_id)[0];
        assert!(imported.is_html_only());
        let body = imported.display_body();
        assert!(body.contains("Hello wired world."), "{body}");
        assert!(!body.contains("alert"), "{body}");

        session.finish(&store, &acc, &outcome, NOW);
        assert_eq!(session.phase, SyncPhase::Connected);
        assert_eq!(
            store.account(&acc).unwrap().sync_state,
            SyncState::Connected
        );
        let line = session.status_line(NOW);
        assert!(line.contains("Connected via IMAP/SMTP"), "{line}");
        assert!(line.contains("sent 1"), "{line}");
        assert!(line.contains("filed 1 in server Sent"), "{line}");
        assert!(!store.serialize().contains(FAKE_PASSWORD));

        let _ = imap.logout();
        smtp.quit();
        imap_server.join().unwrap();
        smtp_server.join().unwrap();
    }

    #[test]
    fn auth_failure_surfaces_scrubbed_error_and_keeps_queue() {
        let (mut store, acc) = configured_store_with_queue();
        let (imap_port, imap_server) = mock_server(imap_handler(false));
        let secret = Secret::new(FAKE_PASSWORD);
        let mut imap = ImapClient::new(connect_mock(imap_port)).unwrap();
        let outcome = perform_cycle_with_clients::<_, MockTransport>(
            &mut store, &acc, &secret, NOW, &mut imap, None,
        );
        let error = outcome.error.clone().unwrap();
        assert!(!error.contains(FAKE_PASSWORD), "leaked secret: {error}");
        assert_eq!(store.outbox_queue.len(), 1, "queue retained on failure");
        let mut session = SyncSession::default();
        session.finish(&store, &acc, &outcome, NOW);
        assert_eq!(session.phase, SyncPhase::Failed);
        assert!(session.status_line(NOW).contains("Outbox: 1 queued"));
        drop(imap);
        imap_server.join().unwrap();
    }

    #[test]
    fn idle_watch_state_machine() {
        use crate::protocol::IdleEvent;
        let mut watch = IdleWatch::default();
        assert_eq!(watch.tick(NOW), IdleAction::Wait);
        watch.start(NOW);
        assert_eq!(watch.tick(NOW + 60), IdleAction::Wait);
        assert_eq!(
            watch.tick(NOW + IDLE_WATCH_REISSUE_SECS),
            IdleAction::Reissue
        );
        assert_eq!(watch.on_events(&[IdleEvent::Exists(3)]), IdleAction::Resync);
        assert_eq!(watch.state, IdleState::ResyncNeeded);
        watch.start(NOW);
        assert_eq!(
            watch.on_failure("connection reset"),
            IdleAction::Reconnect { delay_secs: 30 }
        );
        assert_eq!(
            watch.on_failure("again"),
            IdleAction::Reconnect { delay_secs: 60 }
        );
        assert_eq!(IdleWatch::backoff_secs(99), 300);
        watch.mark_unsupported();
        assert_eq!(watch.tick(NOW), IdleAction::PollInstead);
        assert!(watch.label().contains("polling"));
    }
}
