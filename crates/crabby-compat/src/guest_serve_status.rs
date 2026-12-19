//! Counts-only status seam for the host guest-agent serve loop.
//!
//! `guest-agent serve` / `vm guest serve` report their counters
//! only in the final stdout report, so a shell or UI consumer
//! cannot tell whether the host channel is listening, serving
//! a session, or finished while it runs. This module is that
//! seam: a strict, fixed-key-order text snapshot the serve
//! loop rewrites atomically (0600, symlinked target/parent
//! refused) on listen, on each session start/end, and at the
//! end of the run.
//!
//! The snapshot carries counts and state tokens only — never
//! window titles, file names, clipboard contents, socket
//! paths, or error strings (a failed session is a count, not
//! its reason; the reason stays on the serve process's
//! stderr). Parsing is strict: exact header, exact keys in
//! order, canonical decimal counts, known state/stopped
//! tokens, and cross-field consistency (clean + failed never
//! exceeds started; a terminal state must name how it
//! stopped, a live state must not). Anything else is corrupt
//! and refused whole, never read as zeros.
//!
//! Honest limits: the file is a snapshot, not a heartbeat —
//! a serve process killed mid-session leaves a stale
//! `serving` snapshot behind, and nothing here proves the
//! writer is still alive. Consumers must treat it as
//! last-reported state. The file is owner-only (0600) but
//! not tamper-proof against the owning account.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Hard cap on a status snapshot. A valid one is a few
/// hundred bytes; anything larger is corrupt or hostile.
pub const MAX_SERVE_STATUS_BYTES: u64 = 4096;

const HEADER: &str = "crabby-guest-serve-status 1";

/// Where the serve loop is in its lifecycle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ServeState {
    /// Socket bound, waiting for a guest connection.
    #[default]
    Listening,
    /// A guest session is in progress.
    Serving,
    /// The run finished (see `stopped`).
    Ended,
    /// The run failed before/at accept (see `stopped`).
    Failed,
}

impl ServeState {
    pub fn token(self) -> &'static str {
        match self {
            ServeState::Listening => "listening",
            ServeState::Serving => "serving",
            ServeState::Ended => "ended",
            ServeState::Failed => "failed",
        }
    }

    fn from_token(token: &str) -> Option<Self> {
        match token {
            "listening" => Some(ServeState::Listening),
            "serving" => Some(ServeState::Serving),
            "ended" => Some(ServeState::Ended),
            "failed" => Some(ServeState::Failed),
            _ => None,
        }
    }

    fn is_terminal(self) -> bool {
        matches!(self, ServeState::Ended | ServeState::Failed)
    }
}

/// Why a serve run stopped accepting. `None` while live.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ServeStopped {
    #[default]
    None,
    MaxSessions,
    AcceptTimeout,
    AcceptError,
    BindError,
    StatusError,
}

impl ServeStopped {
    pub fn token(self) -> &'static str {
        match self {
            ServeStopped::None => "none",
            ServeStopped::MaxSessions => "max-sessions",
            ServeStopped::AcceptTimeout => "accept-timeout",
            ServeStopped::AcceptError => "accept-error",
            ServeStopped::BindError => "bind-error",
            ServeStopped::StatusError => "status-error",
        }
    }

    fn from_token(token: &str) -> Option<Self> {
        match token {
            "none" => Some(ServeStopped::None),
            "max-sessions" => Some(ServeStopped::MaxSessions),
            "accept-timeout" => Some(ServeStopped::AcceptTimeout),
            "accept-error" => Some(ServeStopped::AcceptError),
            "bind-error" => Some(ServeStopped::BindError),
            "status-error" => Some(ServeStopped::StatusError),
            _ => None,
        }
    }
}

/// One counts-only snapshot of a serve run. Cumulative over
/// every session the run has served so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GuestServeStatus {
    pub state: ServeState,
    pub stopped: ServeStopped,
    pub sessions_started: u64,
    pub sessions_clean: u64,
    pub sessions_failed: u64,
    pub messages: u64,
    pub peak_windows: u64,
    pub files_received: u64,
    pub files_sent: u64,
    pub files_aborted: u64,
    pub files_retained_for_resume: u64,
    pub window_control_sent: u64,
    pub window_control_unsent: u64,
}

impl GuestServeStatus {
    /// Fold one finished session's report counts in. A failed
    /// session contributes only its failure count: its partial
    /// counters are not in the error report, and inventing
    /// them would overstate what was proven.
    pub fn record_session(&mut self, report: &crate::guest_transport::TransportReport) {
        self.sessions_clean = self.sessions_clean.saturating_add(1);
        self.messages = self.messages.saturating_add(report.messages as u64);
        self.peak_windows = self.peak_windows.max(report.peak_windows as u64);
        self.files_received = self
            .files_received
            .saturating_add(report.files_received.len() as u64);
        self.files_sent = self
            .files_sent
            .saturating_add(report.files_sent.len() as u64);
        self.files_aborted = self
            .files_aborted
            .saturating_add(report.files_aborted as u64);
        self.files_retained_for_resume = self
            .files_retained_for_resume
            .saturating_add(report.files_retained_for_resume.len() as u64);
        self.window_control_sent = self
            .window_control_sent
            .saturating_add(report.window_control_sent as u64);
        // Unsent is a per-session remainder of the same queue
        // re-offered across sessions, so the latest session's
        // remainder replaces, never accumulates.
        self.window_control_unsent = report.window_control_unsent as u64;
    }

    pub fn record_failed_session(&mut self) {
        self.sessions_failed = self.sessions_failed.saturating_add(1);
    }

    fn validate(&self) -> Result<(), String> {
        if self
            .sessions_clean
            .checked_add(self.sessions_failed)
            .is_none_or(|done| done > self.sessions_started)
        {
            return Err("clean + failed sessions exceed started".into());
        }
        if self.state.is_terminal() && self.stopped == ServeStopped::None {
            return Err("terminal state without a stopped reason".into());
        }
        if !self.state.is_terminal() && self.stopped != ServeStopped::None {
            return Err("live state with a stopped reason".into());
        }
        if self.state == ServeState::Serving
            && self.sessions_clean + self.sessions_failed >= self.sessions_started
        {
            return Err("serving state without a session in progress".into());
        }
        Ok(())
    }

    /// Render the strict snapshot text (fixed key order,
    /// trailing newline).
    pub fn render(&self) -> String {
        format!(
            "{HEADER}\n\
             state={}\n\
             stopped={}\n\
             sessions-started={}\n\
             sessions-clean={}\n\
             sessions-failed={}\n\
             messages={}\n\
             peak-windows={}\n\
             files-received={}\n\
             files-sent={}\n\
             files-aborted={}\n\
             files-retained-for-resume={}\n\
             window-control-sent={}\n\
             window-control-unsent={}\n",
            self.state.token(),
            self.stopped.token(),
            self.sessions_started,
            self.sessions_clean,
            self.sessions_failed,
            self.messages,
            self.peak_windows,
            self.files_received,
            self.files_sent,
            self.files_aborted,
            self.files_retained_for_resume,
            self.window_control_sent,
            self.window_control_unsent,
        )
    }

    /// Parse a snapshot strictly. Any deviation — header,
    /// key set/order, non-canonical count, unknown token,
    /// inconsistent fields, trailing junk — is an error.
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() as u64 > MAX_SERVE_STATUS_BYTES {
            return Err("status snapshot over the size cap".into());
        }
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return Err("status snapshot header missing or unknown".into());
        }
        // Exactly one trailing newline, no blank lines.
        if !text.ends_with('\n') || text.ends_with("\n\n") || text.contains('\r') {
            return Err("status snapshot line endings are not canonical".into());
        }
        fn field<'a>(lines: &mut std::str::Lines<'a>, key: &str) -> Result<&'a str, String> {
            let line = lines
                .next()
                .ok_or_else(|| format!("status snapshot missing {key}"))?;
            line.strip_prefix(key)
                .and_then(|rest| rest.strip_prefix('='))
                .ok_or_else(|| format!("status snapshot expected {key}=, got {line:?}"))
        }
        fn count(lines: &mut std::str::Lines<'_>, key: &str) -> Result<u64, String> {
            let raw = field(lines, key)?;
            // Canonical decimal: digits only, no sign, no
            // leading zero unless the value is exactly zero.
            if raw.is_empty()
                || !raw.bytes().all(|b| b.is_ascii_digit())
                || (raw.len() > 1 && raw.starts_with('0'))
            {
                return Err(format!("status snapshot {key} is not a canonical count"));
            }
            raw.parse::<u64>()
                .map_err(|_| format!("status snapshot {key} overflows"))
        }
        let state_raw = field(&mut lines, "state")?;
        let state = ServeState::from_token(state_raw)
            .ok_or_else(|| format!("status snapshot unknown state {state_raw:?}"))?;
        let stopped_raw = field(&mut lines, "stopped")?;
        let stopped = ServeStopped::from_token(stopped_raw)
            .ok_or_else(|| format!("status snapshot unknown stopped {stopped_raw:?}"))?;
        let status = GuestServeStatus {
            state,
            stopped,
            sessions_started: count(&mut lines, "sessions-started")?,
            sessions_clean: count(&mut lines, "sessions-clean")?,
            sessions_failed: count(&mut lines, "sessions-failed")?,
            messages: count(&mut lines, "messages")?,
            peak_windows: count(&mut lines, "peak-windows")?,
            files_received: count(&mut lines, "files-received")?,
            files_sent: count(&mut lines, "files-sent")?,
            files_aborted: count(&mut lines, "files-aborted")?,
            files_retained_for_resume: count(&mut lines, "files-retained-for-resume")?,
            window_control_sent: count(&mut lines, "window-control-sent")?,
            window_control_unsent: count(&mut lines, "window-control-unsent")?,
        };
        if lines.next().is_some() {
            return Err("status snapshot has trailing lines".into());
        }
        status.validate()?;
        Ok(status)
    }
}

/// Write `status` to `path` atomically at 0600, refusing a
/// symlinked target or parent components and a non-file
/// target (victim intact in every refusal). The parent must
/// already exist; nothing is created but the temp file,
/// which is renamed over the target.
pub fn write_serve_status(path: &Path, status: &GuestServeStatus) -> Result<(), String> {
    status.validate()?;
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to write serve status through symlink {}",
                path.display()
            ));
        }
        if !meta.is_file() {
            return Err(format!("{} exists and is not a file", path.display()));
        }
    }
    let parent: PathBuf = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    crate::detection::refuse_symlinked_dir_components(&parent, "serve status parent directory")?;
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("{} has no file name", path.display()))?
        .to_string_lossy()
        .into_owned();
    let data = status.render();
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut last_collision = String::new();
    for _ in 0..16 {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp = parent.join(format!(
            ".{file_name}.crabby-tmp-{}-{nanos}-{seq}",
            std::process::id()
        ));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = match opts.open(&tmp) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                last_collision = format!("cannot create {}: {e}", tmp.display());
                continue;
            }
            Err(e) => return Err(format!("cannot create {}: {e}", tmp.display())),
        };
        use std::io::Write;
        let written = file
            .write_all(data.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()));
        drop(file);
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        return std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("cannot replace {}: {e}", path.display())
        });
    }
    Err(format!(
        "cannot create a unique serve-status temp file next to {}: {last_collision}",
        path.display()
    ))
}

/// Read and strictly parse the snapshot at `path`, refusing
/// symlinks, non-regular files, and oversize content
/// without following or blocking on a planted fifo.
pub fn read_serve_status(path: &Path) -> Result<GuestServeStatus, String> {
    use std::io::Read;
    let file = crate::textfmt::open_store_file(path, "serve status")
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(MAX_SERVE_STATUS_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if bytes.len() as u64 > MAX_SERVE_STATUS_BYTES {
        return Err(format!("{} is over the status size cap", path.display()));
    }
    let text =
        String::from_utf8(bytes).map_err(|_| format!("{} is not valid UTF-8", path.display()))?;
    GuestServeStatus::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> GuestServeStatus {
        GuestServeStatus {
            state: ServeState::Ended,
            stopped: ServeStopped::MaxSessions,
            sessions_started: 2,
            sessions_clean: 1,
            sessions_failed: 1,
            messages: 42,
            peak_windows: 3,
            files_received: 1,
            files_sent: 2,
            files_aborted: 1,
            files_retained_for_resume: 1,
            window_control_sent: 1,
            window_control_unsent: 1,
        }
    }

    #[test]
    fn render_parse_round_trips_and_is_counts_only() {
        let status = sample();
        let text = status.render();
        assert_eq!(GuestServeStatus::parse(&text).unwrap(), status);
        // No paths, names, or free text can appear: every
        // line is header or key=token/count.
        for line in text.lines().skip(1) {
            let (key, value) = line.split_once('=').unwrap();
            assert!(key.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'));
            assert!(value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-'));
        }
        let live = GuestServeStatus::default();
        assert_eq!(GuestServeStatus::parse(&live.render()).unwrap(), live);
    }

    #[test]
    fn parse_refuses_every_deviation() {
        let text = sample().render();
        for bad in [
            text.replace(HEADER, "crabby-guest-serve-status 2"),
            text.replace("state=ended", "state=done"),
            text.replace("stopped=max-sessions", "stopped=none"),
            text.replace("sessions-clean=1", "sessions-clean=01"),
            text.replace("sessions-clean=1", "sessions-clean=-1"),
            text.replace("sessions-clean=1", "sessions-clean=2"),
            text.replace("messages=42", "messages=99999999999999999999999"),
            text.replace("peak-windows=3\n", ""),
            format!("{text}extra=1\n"),
            text.trim_end().to_string(),
            format!("{text}\n"),
            text.replace("state=ended", "state=serving"),
            text.replace("stopped=max-sessions", "stopped=whenever"),
            String::new(),
        ] {
            assert!(GuestServeStatus::parse(&bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn write_read_guarded_atomic_0600() {
        let dir = std::env::temp_dir().join(format!(
            "crabby-serve-status-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("status.txt");
        write_serve_status(&path, &GuestServeStatus::default()).unwrap();
        assert_eq!(
            read_serve_status(&path).unwrap(),
            GuestServeStatus::default()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // Rewrite replaces in place.
        write_serve_status(&path, &sample()).unwrap();
        assert_eq!(read_serve_status(&path).unwrap(), sample());
        // Symlink target refused, victim intact; reader too.
        #[cfg(unix)]
        {
            let victim = dir.join("victim.txt");
            std::fs::write(&victim, "keep me").unwrap();
            let link = dir.join("link.txt");
            std::os::unix::fs::symlink(&victim, &link).unwrap();
            assert!(write_serve_status(&link, &sample()).is_err());
            assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
            assert!(read_serve_status(&link).is_err());
            // Directory target refused.
            assert!(write_serve_status(&dir, &sample()).is_err());
        }
        // Missing parent creates nothing.
        let orphan = dir.join("nope").join("status.txt");
        assert!(write_serve_status(&orphan, &sample()).is_err());
        assert!(!dir.join("nope").exists());
        // Corrupt content refused whole, not read as zeros.
        std::fs::write(&path, "state=ended\n").unwrap();
        assert!(read_serve_status(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
