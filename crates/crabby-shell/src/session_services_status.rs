//! Session-services status seam: a small counts-only
//! snapshot of a [`crate::session_services_loop::run_loop`]
//! run that other components (a status CLI, a tray applet, a
//! supervisor) can read without linking the loop or talking
//! to the running process.
//!
//! Format (fixed key order, tab-separated, trailing
//! newline):
//!
//! ```text
//! crabby-session-services-status<TAB>1
//! state<TAB>starting|running|finished
//! started_epoch_secs<TAB><i64>
//! updated_epoch_secs<TAB><i64>
//! ticks<TAB><u64>
//! executed<TAB><u64>
//! refusals<TAB><u64>
//! failures<TAB><u64>
//! family_blocks<TAB><u64>
//! family_gate_publishes<TAB><u64>
//! family_gate_errors<TAB><u64>
//! audit_errors<TAB><u64>
//! status_errors<TAB><u64>
//! next_wake_delay_secs<TAB><i64 >= 0, or empty for none>
//! dry_run<TAB>0|1
//! family_child_configured<TAB>0|1
//! ```
//!
//! Counts and flags only: no child names, titles, paths, or
//! secrets ever enter the file, so a reader needs no family
//! model to display it. [`SessionServicesStatus::parse`] is
//! strict — exact header, exact key order and set, canonical
//! decimals (no leading zeros, signs only where negative is
//! meaningful, no spaces), `updated_epoch_secs` never before
//! `started_epoch_secs`, and a 4096-byte input cap — so a
//! truncated, hand-edited, or foreign file is refused whole
//! rather than half-read. [`publish_status`] mirrors the
//! family-gate seam's guarded atomic write (same-directory
//! temp file plus rename, 0600 on unix, symlinked parent
//! components or target and non-regular targets refused,
//! victim intact on refusal), except the parent directory
//! must already exist: publishing never creates directories.
//! It also refuses a status [`SessionServicesStatus::parse`]
//! would reject, so the seam never holds an unparseable
//! snapshot. [`load_status`] is the bounded, regular-file
//! only, no-follow read.
//!
//! Honest limits: this is a snapshot, not liveness proof. A
//! `running` file whose process died stays `running` with a
//! stale `updated_epoch_secs`; a reader that cares must
//! judge freshness from that timestamp (and `next_wake`
//! bounds when the next update is due). A failed publish
//! cannot record itself in the file — the loop counts it in
//! `status_errors` and the next successful publish carries
//! the count. The file is owner-only (0600) but not
//! tamper-proof against the account that owns it, same as
//! the family-gate seam.

use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

/// Largest status file [`load_status`] will read and
/// largest input [`SessionServicesStatus::parse`] accepts.
/// A rendered status is a few hundred bytes; anything
/// bigger is not one.
const MAX_STATUS_BYTES: usize = 4096;

/// Where a session-services run is in its lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionServicesState {
    /// Published before the first tick.
    Starting,
    /// Published after each tick.
    Running,
    /// Published when the loop returns.
    Finished,
}

impl SessionServicesState {
    /// The seam token for this state.
    pub fn as_str(&self) -> &'static str {
        match self {
            SessionServicesState::Starting => "starting",
            SessionServicesState::Running => "running",
            SessionServicesState::Finished => "finished",
        }
    }

    fn from_token(token: &str) -> Option<SessionServicesState> {
        match token {
            "starting" => Some(SessionServicesState::Starting),
            "running" => Some(SessionServicesState::Running),
            "finished" => Some(SessionServicesState::Finished),
            _ => None,
        }
    }
}

/// One counts-only snapshot of a session-services run. The
/// counters mirror [`crate::session_services_loop::LoopSummary`]
/// cumulatively up to `updated_epoch_secs`; `status_errors`
/// counts failed publishes of this very seam (see the module
/// docs for why a failure only appears in a later snapshot).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionServicesStatus {
    pub state: SessionServicesState,
    pub started_epoch_secs: i64,
    pub updated_epoch_secs: i64,
    pub ticks: u64,
    pub executed: u64,
    pub refusals: u64,
    pub failures: u64,
    pub family_blocks: u64,
    pub family_gate_publishes: u64,
    pub family_gate_errors: u64,
    pub audit_errors: u64,
    pub status_errors: u64,
    pub next_wake_delay_secs: Option<i64>,
    pub dry_run: bool,
    pub family_child_configured: bool,
}

impl SessionServicesStatus {
    /// Render the seam text: header line, then the fields in
    /// struct order as tab-separated key/value lines, with a
    /// trailing newline. `next_wake_delay_secs: None` renders
    /// as an empty value; booleans render as `0`/`1`. Pure:
    /// renders whatever it is given, even a status
    /// [`Self::parse`] would refuse (see [`publish_status`],
    /// which validates before writing).
    pub fn render(&self) -> String {
        let next_wake = self
            .next_wake_delay_secs
            .map_or_else(String::new, |delay| delay.to_string());
        format!(
            "crabby-session-services-status\t1\n\
             state\t{}\n\
             started_epoch_secs\t{}\n\
             updated_epoch_secs\t{}\n\
             ticks\t{}\n\
             executed\t{}\n\
             refusals\t{}\n\
             failures\t{}\n\
             family_blocks\t{}\n\
             family_gate_publishes\t{}\n\
             family_gate_errors\t{}\n\
             audit_errors\t{}\n\
             status_errors\t{}\n\
             next_wake_delay_secs\t{next_wake}\n\
             dry_run\t{}\n\
             family_child_configured\t{}\n",
            self.state.as_str(),
            self.started_epoch_secs,
            self.updated_epoch_secs,
            self.ticks,
            self.executed,
            self.refusals,
            self.failures,
            self.family_blocks,
            self.family_gate_publishes,
            self.family_gate_errors,
            self.audit_errors,
            self.status_errors,
            u8::from(self.dry_run),
            u8::from(self.family_child_configured),
        )
    }

    /// Parse seam text strictly: exact header, exact key
    /// order and set, canonical decimals, booleans only
    /// `0`/`1`, `next_wake_delay_secs` empty or a canonical
    /// non-negative integer, `updated_epoch_secs` not before
    /// `started_epoch_secs`, trailing newline required, and
    /// at most 4096 bytes of input. Anything else is refused
    /// whole with a reason.
    pub fn parse(text: &str) -> Result<SessionServicesStatus, String> {
        if text.len() > MAX_STATUS_BYTES {
            return Err(format!(
                "session-services status exceeds {MAX_STATUS_BYTES} bytes; refusing whole"
            ));
        }
        let Some(body) = text.strip_suffix('\n') else {
            return Err("session-services status has no trailing newline; refusing".into());
        };
        let lines: Vec<&str> = body.split('\n').collect();
        if lines.len() != 16 {
            return Err(format!(
                "session-services status has {} lines, expected 16; refusing",
                lines.len()
            ));
        }
        if lines[0] != "crabby-session-services-status\t1" {
            return Err(format!(
                "invalid session-services status header: {:?}",
                lines[0]
            ));
        }
        // Value of the line at `index`, whose key must be
        // exactly `key`: fixed order is part of the format,
        // so a swapped, renamed, or duplicated key refuses.
        let value = |index: usize, key: &str| -> Result<&str, String> {
            let Some((found_key, found_value)) = lines[index].split_once('\t') else {
                return Err(format!(
                    "session-services status line {} has no tab; refusing",
                    index + 1
                ));
            };
            if found_key != key {
                return Err(format!(
                    "session-services status line {} key is {found_key:?}, expected {key:?}; refusing",
                    index + 1
                ));
            }
            if found_value.contains('\t') {
                return Err(format!(
                    "session-services status {key} value contains a tab; refusing"
                ));
            }
            Ok(found_value)
        };
        let state_token = value(1, "state")?;
        let state = SessionServicesState::from_token(state_token)
            .ok_or_else(|| format!("invalid session-services state: {state_token:?}"))?;
        let started_epoch_secs = parse_canonical_i64(value(2, "started_epoch_secs")?)
            .map_err(|e| format!("started_epoch_secs: {e}"))?;
        let updated_epoch_secs = parse_canonical_i64(value(3, "updated_epoch_secs")?)
            .map_err(|e| format!("updated_epoch_secs: {e}"))?;
        if updated_epoch_secs < started_epoch_secs {
            return Err(format!(
                "updated_epoch_secs {updated_epoch_secs} is before started_epoch_secs {started_epoch_secs}; refusing"
            ));
        }
        let count = |index: usize, key: &str| -> Result<u64, String> {
            parse_canonical_u64(value(index, key)?).map_err(|e| format!("{key}: {e}"))
        };
        let next_wake_raw = value(13, "next_wake_delay_secs")?;
        let next_wake_delay_secs = if next_wake_raw.is_empty() {
            None
        } else {
            let delay = parse_canonical_i64(next_wake_raw)
                .map_err(|e| format!("next_wake_delay_secs: {e}"))?;
            if delay < 0 {
                return Err(format!(
                    "next_wake_delay_secs {delay} is negative; refusing"
                ));
            }
            Some(delay)
        };
        let flag = |index: usize, key: &str| -> Result<bool, String> {
            match value(index, key)? {
                "0" => Ok(false),
                "1" => Ok(true),
                other => Err(format!("{key}: invalid boolean {other:?} (0 or 1)")),
            }
        };
        Ok(SessionServicesStatus {
            state,
            started_epoch_secs,
            updated_epoch_secs,
            ticks: count(4, "ticks")?,
            executed: count(5, "executed")?,
            refusals: count(6, "refusals")?,
            failures: count(7, "failures")?,
            family_blocks: count(8, "family_blocks")?,
            family_gate_publishes: count(9, "family_gate_publishes")?,
            family_gate_errors: count(10, "family_gate_errors")?,
            audit_errors: count(11, "audit_errors")?,
            status_errors: count(12, "status_errors")?,
            next_wake_delay_secs,
            dry_run: flag(14, "dry_run")?,
            family_child_configured: flag(15, "family_child_configured")?,
        })
    }
}

/// Canonical unsigned decimal: digits only, no sign, no
/// spaces, no leading zero unless the value is exactly `0`,
/// and within `u64`.
fn parse_canonical_u64(raw: &str) -> Result<u64, String> {
    if raw.is_empty()
        || !raw.bytes().all(|b| b.is_ascii_digit())
        || (raw.len() > 1 && raw.starts_with('0'))
    {
        return Err(format!("invalid canonical decimal {raw:?}"));
    }
    raw.parse::<u64>()
        .map_err(|_| format!("decimal {raw:?} overflows u64"))
}

/// Canonical signed decimal: an optional `-` (never `+`),
/// then a canonical unsigned magnitude; `-0` is refused.
fn parse_canonical_i64(raw: &str) -> Result<i64, String> {
    let magnitude = raw.strip_prefix('-').unwrap_or(raw);
    if magnitude.is_empty()
        || !magnitude.bytes().all(|b| b.is_ascii_digit())
        || (magnitude.len() > 1 && magnitude.starts_with('0'))
        || raw == "-0"
    {
        return Err(format!("invalid canonical decimal {raw:?}"));
    }
    raw.parse::<i64>()
        .map_err(|_| format!("decimal {raw:?} overflows i64"))
}

/// Refuse when any component of `dir` is a `..`, a symlink,
/// a non-directory, or missing: the parent must already
/// exist as plain directories, so a planted link cannot
/// redirect the publish and publishing creates nothing.
/// Mirrors the applet backends' component guard, except
/// missing components refuse instead of being created later.
fn refuse_bad_parent_components(dir: &Path) -> io::Result<()> {
    let mut cur = PathBuf::new();
    for comp in dir.components() {
        if comp == Component::ParentDir {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "{} contains a parent-directory component; refusing",
                    dir.display()
                ),
            ));
        }
        cur.push(comp.as_os_str());
        let md = std::fs::symlink_metadata(&cur).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!(
                    "status parent {} does not exist or cannot be stat'ed: {e}",
                    cur.display()
                ),
            )
        })?;
        if md.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is a symlink; refusing", cur.display()),
            ));
        }
        if !md.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is not a directory; refusing", cur.display()),
            ));
        }
    }
    Ok(())
}

/// Publish `status` to `path` with the guarded atomic write:
/// the parent directory must already exist as plain
/// directories (no symlinked components, no `..`), an
/// existing target must be a regular file (a symlink or
/// anything else is refused, victim intact), the snapshot
/// is written to a same-directory temp file (`create_new`,
/// 0600 on unix), synced, and renamed over the target. A
/// status [`SessionServicesStatus::parse`] would refuse
/// (`updated` before `started`, a negative next wake) is an
/// [`io::ErrorKind::InvalidInput`] error and nothing is
/// written, so the seam never holds an unparseable snapshot.
pub fn publish_status(path: &Path, status: &SessionServicesStatus) -> io::Result<()> {
    if status.updated_epoch_secs < status.started_epoch_secs {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "updated_epoch_secs {} is before started_epoch_secs {}; refusing to publish",
                status.updated_epoch_secs, status.started_epoch_secs
            ),
        ));
    }
    if let Some(delay) = status.next_wake_delay_secs {
        if delay < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("next_wake_delay_secs {delay} is negative; refusing to publish"),
            ));
        }
    }
    let Some(file_name) = path.file_name() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} has no file name; refusing", path.display()),
        ));
    };
    let dir = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    refuse_bad_parent_components(dir)?;
    match std::fs::symlink_metadata(path) {
        Ok(md) => {
            if md.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "{} is a symlink; refusing to write through it",
                        path.display()
                    ),
                ));
            }
            if !md.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{} is not a regular file; refusing", path.display()),
                ));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(io::Error::new(
                e.kind(),
                format!("could not stat {}: {e}", path.display()),
            ));
        }
    }
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(
        ".{}.tmp-{}-{nonce}-{}",
        file_name.to_string_lossy(),
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let write_tmp = |tmp: &Path| -> io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // The open mode is masked by umask; pin 0600
            // exactly before any content lands.
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(status.render().as_bytes())?;
        file.sync_all()
    };
    if let Err(e) = write_tmp(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(io::Error::new(
            e.kind(),
            format!("could not write {}: {e}", tmp.display()),
        ));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io::Error::new(
            e.kind(),
            format!("could not rename onto {}: {e}", path.display()),
        )
    })
}

/// Load and strictly parse the status at `path`: bounded to
/// 4096 bytes, regular files only, symlinks and fifos
/// refused rather than followed or blocked on
/// (`O_NOFOLLOW|O_NONBLOCK` on unix, so a swap after the
/// stat cannot redirect or hang the read), strict UTF-8,
/// then [`SessionServicesStatus::parse`]. A missing file is
/// an error, like any other refusal.
pub fn load_status(path: &Path) -> Result<SessionServicesStatus, String> {
    match std::fs::symlink_metadata(path) {
        Ok(md) => {
            if md.file_type().is_symlink() {
                return Err(format!(
                    "{} is a symlink; refusing to read it",
                    path.display()
                ));
            }
            if !md.is_file() {
                return Err(format!(
                    "{} is not a regular file; refusing",
                    path.display()
                ));
            }
        }
        Err(e) => {
            return Err(format!("could not stat {}: {e}", path.display()));
        }
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW|O_NONBLOCK: even if the path was swapped
        // for a symlink or fifo after the stat, the open
        // refuses the link and cannot block. Values are
        // platform-specific (Linux vs macOS/BSD), mirroring
        // the applet backends' bounded read.
        #[cfg(target_os = "linux")]
        const FLAGS: i32 = 0o400000 | 0o4000; // O_NOFOLLOW | O_NONBLOCK
        #[cfg(not(target_os = "linux"))]
        const FLAGS: i32 = 0x0100 | 0x0004; // O_NOFOLLOW | O_NONBLOCK
        opts.custom_flags(FLAGS);
    }
    let mut file = opts
        .open(path)
        .map_err(|e| format!("could not open {}: {e}", path.display()))?;
    let md = file
        .metadata()
        .map_err(|e| format!("could not stat {}: {e}", path.display()))?;
    if !md.is_file() {
        return Err(format!(
            "{} is not a regular file; refusing",
            path.display()
        ));
    }
    let mut buf = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_STATUS_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("could not read {}: {e}", path.display()))?;
    if buf.len() > MAX_STATUS_BYTES {
        return Err(format!(
            "{} exceeds {MAX_STATUS_BYTES} bytes; refusing whole",
            path.display()
        ));
    }
    let text = String::from_utf8(buf)
        .map_err(|_| format!("{} is not valid UTF-8; refusing", path.display()))?;
    SessionServicesStatus::parse(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    /// Unique temp directory, removed on drop (the
    /// session-services loop tests' fixture shape).
    struct TempDir {
        base: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let base = std::env::temp_dir().join(format!(
                "crabby-ssstatus-{tag}-{}-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::create_dir_all(&base).unwrap();
            TempDir { base }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn sample() -> SessionServicesStatus {
        SessionServicesStatus {
            state: SessionServicesState::Running,
            started_epoch_secs: 1_700_000_000,
            updated_epoch_secs: 1_700_000_120,
            ticks: 3,
            executed: 2,
            refusals: 1,
            failures: 0,
            family_blocks: 1,
            family_gate_publishes: 2,
            family_gate_errors: 1,
            audit_errors: 4,
            status_errors: 5,
            next_wake_delay_secs: Some(60),
            dry_run: true,
            family_child_configured: false,
        }
    }

    #[test]
    fn render_exact_bytes_and_parse_round_trip() {
        assert_eq!(SessionServicesState::Starting.as_str(), "starting");
        assert_eq!(SessionServicesState::Running.as_str(), "running");
        assert_eq!(SessionServicesState::Finished.as_str(), "finished");
        let status = sample();
        let text = status.render();
        assert_eq!(
            text,
            "crabby-session-services-status\t1\n\
             state\trunning\n\
             started_epoch_secs\t1700000000\n\
             updated_epoch_secs\t1700000120\n\
             ticks\t3\n\
             executed\t2\n\
             refusals\t1\n\
             failures\t0\n\
             family_blocks\t1\n\
             family_gate_publishes\t2\n\
             family_gate_errors\t1\n\
             audit_errors\t4\n\
             status_errors\t5\n\
             next_wake_delay_secs\t60\n\
             dry_run\t1\n\
             family_child_configured\t0\n"
        );
        assert_eq!(SessionServicesStatus::parse(&text).unwrap(), status);

        // None next wake renders as an empty value; negative
        // epochs (pre-1970) and zero are canonical.
        let mut status = sample();
        status.state = SessionServicesState::Finished;
        status.started_epoch_secs = -120;
        status.updated_epoch_secs = 0;
        status.next_wake_delay_secs = None;
        status.dry_run = false;
        status.family_child_configured = true;
        let text = status.render();
        assert!(text.contains("next_wake_delay_secs\t\n"), "{text:?}");
        assert!(text.contains("started_epoch_secs\t-120\n"), "{text:?}");
        assert_eq!(SessionServicesStatus::parse(&text).unwrap(), status);
    }

    #[test]
    fn parse_refuses_noncanonical_and_malformed() {
        let good = sample().render();
        let swapped = good.replace("ticks\t3\nexecuted\t2\n", "executed\t2\nticks\t3\n");
        let cases: Vec<String> = vec![
            // Header: wrong name, wrong version, space
            // separator, missing.
            good.replacen(
                "crabby-session-services-status\t1",
                "crabby-session-services-status\t2",
                1,
            ),
            good.replacen(
                "crabby-session-services-status\t1",
                "crabby-session-services-status 1",
                1,
            ),
            good.replacen("crabby-session-services-status\t1\n", "", 1),
            // No trailing newline; extra line; missing line;
            // blank line; CRLF.
            good.trim_end_matches('\n').to_string(),
            format!("{good}extra\t1\n"),
            good.replacen("ticks\t3\n", "", 1),
            good.replacen("ticks\t3\n", "ticks\t3\n\n", 1),
            good.replace('\n', "\r\n"),
            // Key order swapped; key renamed; key duplicated
            // over another; no tab; extra tab in value.
            swapped,
            good.replacen("ticks\t3", "tick\t3", 1),
            good.replacen("executed\t2", "ticks\t2", 1),
            good.replacen("ticks\t3", "ticks 3", 1),
            good.replacen("ticks\t3", "ticks\t3\t0", 1),
            // State token.
            good.replacen("state\trunning", "state\tRunning", 1),
            good.replacen("state\trunning", "state\tstopped", 1),
            good.replacen("state\trunning", "state\t", 1),
            // Canonical decimals: leading zeros, plus,
            // spaces, empty, sign on a count, overflow.
            good.replacen("ticks\t3", "ticks\t03", 1),
            good.replacen("ticks\t3", "ticks\t+3", 1),
            good.replacen("ticks\t3", "ticks\t 3", 1),
            good.replacen("ticks\t3", "ticks\t3 ", 1),
            good.replacen("ticks\t3", "ticks\t", 1),
            good.replacen("ticks\t3", "ticks\t-1", 1),
            good.replacen("ticks\t3", "ticks\t18446744073709551616", 1),
            good.replacen(
                "started_epoch_secs\t1700000000",
                "started_epoch_secs\t01700000000",
                1,
            ),
            good.replacen(
                "started_epoch_secs\t1700000000",
                "started_epoch_secs\t+1700000000",
                1,
            ),
            good.replacen(
                "started_epoch_secs\t1700000000",
                "started_epoch_secs\t9223372036854775808",
                1,
            ),
            good.replacen(
                "started_epoch_secs\t1700000000",
                "started_epoch_secs\t-0",
                1,
            ),
            // updated before started.
            good.replacen(
                "updated_epoch_secs\t1700000120",
                "updated_epoch_secs\t1699999999",
                1,
            ),
            // next wake: negative, leading zero, token.
            good.replacen("next_wake_delay_secs\t60", "next_wake_delay_secs\t-1", 1),
            good.replacen("next_wake_delay_secs\t60", "next_wake_delay_secs\t060", 1),
            good.replacen("next_wake_delay_secs\t60", "next_wake_delay_secs\tnone", 1),
            // Booleans only 0/1.
            good.replacen("dry_run\t1", "dry_run\t2", 1),
            good.replacen("dry_run\t1", "dry_run\ttrue", 1),
            good.replacen("dry_run\t1", "dry_run\t", 1),
            good.replacen(
                "family_child_configured\t0",
                "family_child_configured\t00",
                1,
            ),
            // Oversize input refuses whole.
            format!("{good}{}", "x".repeat(4096)),
            "x".repeat(4097),
            String::new(),
        ];
        for case in &cases {
            assert!(
                SessionServicesStatus::parse(case).is_err(),
                "must refuse: {case:?}"
            );
        }
        // Boundary values that must parse: u64/i64 extremes,
        // zero delay, updated == started.
        let mut status = sample();
        status.ticks = u64::MAX;
        status.started_epoch_secs = i64::MIN;
        status.updated_epoch_secs = i64::MIN;
        status.next_wake_delay_secs = Some(0);
        assert_eq!(
            SessionServicesStatus::parse(&status.render()).unwrap(),
            status
        );
    }

    #[test]
    fn publish_load_round_trip_mode_and_replace() {
        let temp = TempDir::new("roundtrip");
        let path = temp.base.join("session-services-status.txt");
        let status = sample();
        publish_status(&path, &status).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), status.render());
        assert_eq!(load_status(&path).unwrap(), status);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // Republishing replaces the snapshot atomically and
        // leaves no temp file behind.
        let mut next = sample();
        next.state = SessionServicesState::Finished;
        next.next_wake_delay_secs = None;
        publish_status(&path, &next).unwrap();
        assert_eq!(load_status(&path).unwrap(), next);
        let entries: Vec<_> = std::fs::read_dir(&temp.base)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries.len(), 1, "{entries:?}");
    }

    #[test]
    fn publish_missing_parent_and_invalid_status_write_nothing() {
        let temp = TempDir::new("missing-parent");
        let path = temp.base.join("nope").join("status.txt");
        assert!(publish_status(&path, &sample()).is_err());
        assert!(!temp.base.join("nope").exists(), "parent not created");

        // A status parse would refuse is never published;
        // the existing snapshot stays intact.
        let path = temp.base.join("status.txt");
        publish_status(&path, &sample()).unwrap();
        let mut backwards = sample();
        backwards.updated_epoch_secs = backwards.started_epoch_secs - 1;
        let error = publish_status(&path, &backwards).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        let mut negative_wake = sample();
        negative_wake.next_wake_delay_secs = Some(-1);
        assert!(publish_status(&path, &negative_wake).is_err());
        assert_eq!(load_status(&path).unwrap(), sample());

        // A directory as target is refused, left in place.
        let dir_target = temp.base.join("a-directory");
        std::fs::create_dir_all(&dir_target).unwrap();
        assert!(publish_status(&dir_target, &sample()).is_err());
        assert!(dir_target.is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn publish_symlinked_target_and_parent_refused_victim_intact() {
        let temp = TempDir::new("symlink");
        let victim = temp.base.join("victim.txt");
        std::fs::write(&victim, "victim\n").unwrap();
        let path = temp.base.join("status.txt");
        std::os::unix::fs::symlink(&victim, &path).unwrap();
        assert!(publish_status(&path, &sample()).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "victim\n");
        // Loading through the symlink refuses too.
        assert!(load_status(&path).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "victim\n");

        // Symlinked parent component: cannot redirect.
        let victim_dir = temp.base.join("victim-dir");
        std::fs::create_dir_all(&victim_dir).unwrap();
        let linked_dir = temp.base.join("linked-dir");
        std::os::unix::fs::symlink(&victim_dir, &linked_dir).unwrap();
        assert!(publish_status(&linked_dir.join("status.txt"), &sample()).is_err());
        assert!(!victim_dir.join("status.txt").exists());
    }

    #[test]
    fn load_refuses_missing_oversize_and_non_utf8() {
        let temp = TempDir::new("load-refusals");
        assert!(load_status(&temp.base.join("missing.txt")).is_err());

        let oversize = temp.base.join("oversize.txt");
        std::fs::write(&oversize, "x".repeat(4097)).unwrap();
        assert!(load_status(&oversize).is_err());

        let non_utf8 = temp.base.join("non-utf8.txt");
        std::fs::write(&non_utf8, [0xff, 0xfe, b'\n']).unwrap();
        assert!(load_status(&non_utf8).is_err());

        // A directory is not a regular file.
        assert!(load_status(&temp.base).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn load_fifo_refused_without_blocking() {
        let temp = TempDir::new("fifo");
        let fifo = temp.base.join("status.fifo");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        unsafe {
            assert_eq!(libc_mkfifo(c.as_ptr(), 0o600), 0);
        }
        // Would block forever if opened naively; the
        // regular-file check plus O_NONBLOCK refuse it.
        assert!(load_status(&fifo).is_err());
        // Publishing onto a fifo refuses as well.
        assert!(publish_status(&fifo, &sample()).is_err());
    }

    #[cfg(unix)]
    extern "C" {
        #[link_name = "mkfifo"]
        fn libc_mkfifo(path: *const std::os::raw::c_char, mode: u32) -> i32;
    }
}
