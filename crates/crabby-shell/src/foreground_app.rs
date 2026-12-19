//! Foreground-app identity feed: the producer seam for the
//! exact app identity the family launch decision checks.
//!
//! Until now that identity only ever arrived as operator /
//! caller input (`FamilyConfig::app`, set by tests and by
//! nobody in production: the session-services CLI built
//! `FamilyConfig::new(child, None)`), so the published
//! family-gate seam always recorded `app none` and login/lock
//! launch readers always saw the app as unchecked
//! (`GateVerdict::UnknownApp`, fail-closed but never a real
//! per-app verdict). This module is the missing producer
//! side:
//!
//! * [`ForegroundAppSource`] is the abstraction a real
//!   producer implements: one reading of "which app is in
//!   the foreground now", or an honest unknown.
//! * [`FileForegroundAppSource`] is the in-repo producer
//!   seam that exists today: a small stamped file
//!   (`<settings dir>/applets/foreground-app.txt`, beside
//!   `family-gate.txt`) that a launcher/compositor/session
//!   component — or an operator, via
//!   `crabby-shell foreground-app --app NAME` — publishes
//!   with [`publish_foreground_app`], and that
//!   [`crate::session_services`] re-reads every tick by
//!   default, with no operator flag needed. The session
//!   loop then checks that identity against the child's
//!   allowed-apps list and publishes the verdict (including
//!   `app-not-allowed` naming the app) to the family-gate
//!   seam login/lock consult.
//! * [`FixedForegroundAppSource`] carries a caller-fixed
//!   identity (the old operator-input behaviour, kept as an
//!   explicit override), and [`ForegroundAppFeed`] is the
//!   cloneable enum form the session-services config holds.
//!
//! File format (fixed key order, tab-separated, trailing
//! newline), mirroring the family-gate seam:
//!
//! ```text
//! crabby-foreground-app 1
//! app<TAB><name|none>
//! writer-pid<TAB><N>
//! updated-epoch-secs<TAB><N>
//! ```
//!
//! `app none` is a producer saying "no app is foregrounded"
//! — an explicit unknown, not an allowed app. App identities
//! follow the family-gate rule: non-empty, at most 96 bytes,
//! control-free (tab/newline included, which keeps the line
//! format safe), and not the reserved `none`.
//!
//! Fail-closed reading: a missing file is an unknown with no
//! error (no producer has published yet — the normal state
//! until a launcher/compositor writes the seam). A present
//! but unusable file — symlinked parent or target,
//! non-regular, oversize, malformed, invalid identity,
//! clock-skewed stamp, or a stamp older than
//! [`MAX_FOREGROUND_APP_AGE_SECS`] — is also an unknown,
//! never a guessed or last-known identity, and carries the
//! reason in [`ForegroundAppReading::error`] so the loop can
//! surface it. Unknown identity preserves the existing
//! fail-closed chain end to end: the watcher claims no
//! allowed-apps check, the gate seam records `app none`, and
//! auth's `evaluate_launch` treats an unchecked app as
//! `UnknownApp` (launch-blocking), not allowed. A producer
//! must therefore refresh the stamp while an app stays
//! foregrounded (the gate seam's own cadence: refresh at
//! least every 120s, readers fail closed past 600s); a
//! one-shot publish ages out into unknown rather than
//! pinning a stale identity forever.
//!
//! Honest limits: there is still no real compositor,
//! launcher, or window-manager producer in this repo —
//! nothing observes the focused window and writes this file
//! on its own (the crabby-wm focus model and the compat
//! window feeds know window ids/titles, not family app
//! identities, and wiring either to this seam is owed, not
//! faked here). The file is owner-only (0600, guarded atomic
//! write) but not tamper-proof against the account that owns
//! it, same as the gate seam and usage record: a child who
//! can write the file can claim a different foreground app,
//! so this feed is only as trustworthy as the account
//! boundary around it. Identity is the exact string the
//! producer published; mapping window titles/classes to
//! allowed-apps names is the future producer's job.

use std::path::{Path, PathBuf};

use crate::settings_applet_backends::{read_bounded_regular, write_atomic_0600, BackendRoots};

/// Oldest stamp a reading still trusts, mirroring
/// `crabby_auth::family_gate::MAX_FAMILY_GATE_AGE_SECS`:
/// producers refresh well inside this (120s cadence),
/// readers fail closed past it.
pub const MAX_FOREGROUND_APP_AGE_SECS: u64 = 600;

/// How far ahead of the reader's clock a stamp may be before
/// it reads as clock-skewed, mirroring
/// `crabby_auth::family_gate::MAX_GATE_CLOCK_SKEW_SECS`.
pub const MAX_FOREGROUND_APP_CLOCK_SKEW_SECS: u64 = 120;

/// Whole-file cap for the seam. The format's largest legal
/// rendering is well under this; anything bigger is refused
/// whole rather than parsed partially. (The guarded read
/// underneath additionally bounds at its own larger cap and
/// refuses symlinks/non-regular files.)
const MAX_FOREGROUND_APP_BYTES: usize = 1024;

/// Seam file path: `<settings dir>/applets/foreground-app.txt`
/// (`state_dir` already is the `applets` directory, beside
/// `family-gate.txt` and `family-usage.txt`).
pub fn foreground_app_file(roots: &BackendRoots) -> PathBuf {
    roots.state_dir.join("foreground-app.txt")
}

/// Where a reading came from, for reporting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForegroundAppOrigin {
    /// Caller-fixed identity (operator input / override).
    Fixed,
    /// The file-backed producer seam.
    File,
    /// Feed disabled: identity deliberately not consulted.
    Disabled,
}

/// One reading of the foreground app identity. `app: None`
/// is unknown — no allowed-apps check may be claimed for
/// it. `error` is set only when a producer seam was present
/// but unusable (malformed/stale/skewed/hostile); a merely
/// absent producer is unknown with no error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForegroundAppReading {
    pub app: Option<String>,
    pub origin: ForegroundAppOrigin,
    pub error: Option<String>,
}

impl ForegroundAppReading {
    fn known(app: String, origin: ForegroundAppOrigin) -> Self {
        ForegroundAppReading {
            app: Some(app),
            origin,
            error: None,
        }
    }

    fn unknown(origin: ForegroundAppOrigin) -> Self {
        ForegroundAppReading {
            app: None,
            origin,
            error: None,
        }
    }

    fn unusable(origin: ForegroundAppOrigin, error: String) -> Self {
        ForegroundAppReading {
            app: None,
            origin,
            error: Some(error),
        }
    }
}

/// A producer of foreground-app identity. Implementations
/// must return an unknown reading rather than guessing when
/// the identity cannot be established freshly; `now` is the
/// caller's clock (epoch seconds), as elsewhere in the
/// session services, so tests never read a real clock.
pub trait ForegroundAppSource {
    fn current_foreground_app(&mut self, now_epoch_secs: i64) -> ForegroundAppReading;
}

/// Caller-fixed identity: the pre-feed operator-input
/// behaviour, kept as an explicit override. An invalid fixed
/// identity (empty, reserved, oversize, control characters)
/// reads as unknown with an error, never as a checked app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixedForegroundAppSource {
    app: Option<String>,
}

impl FixedForegroundAppSource {
    pub fn new(app: Option<&str>) -> Self {
        FixedForegroundAppSource {
            app: app.map(str::to_string),
        }
    }
}

impl ForegroundAppSource for FixedForegroundAppSource {
    fn current_foreground_app(&mut self, _now_epoch_secs: i64) -> ForegroundAppReading {
        match &self.app {
            None => ForegroundAppReading::unknown(ForegroundAppOrigin::Fixed),
            Some(app) => match validate_app(app) {
                Ok(()) => {
                    ForegroundAppReading::known(app.clone(), ForegroundAppOrigin::Fixed)
                }
                Err(error) => {
                    ForegroundAppReading::unusable(ForegroundAppOrigin::Fixed, error)
                }
            },
        }
    }
}

/// File-backed producer seam. See the module docs for the
/// format and the fail-closed reading rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileForegroundAppSource {
    path: PathBuf,
    max_age_secs: u64,
}

impl FileForegroundAppSource {
    /// A source reading `path` with the default
    /// [`MAX_FOREGROUND_APP_AGE_SECS`] freshness bound.
    pub fn new(path: PathBuf) -> Self {
        FileForegroundAppSource {
            path,
            max_age_secs: MAX_FOREGROUND_APP_AGE_SECS,
        }
    }

    /// The default seam location under `roots`.
    pub fn for_roots(roots: &BackendRoots) -> Self {
        FileForegroundAppSource::new(foreground_app_file(roots))
    }

    pub fn with_max_age_secs(mut self, max_age_secs: u64) -> Self {
        self.max_age_secs = max_age_secs;
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn max_age_secs(&self) -> u64 {
        self.max_age_secs
    }
}

impl ForegroundAppSource for FileForegroundAppSource {
    fn current_foreground_app(&mut self, now_epoch_secs: i64) -> ForegroundAppReading {
        let origin = ForegroundAppOrigin::File;
        let text = match read_bounded_regular(&self.path) {
            // No producer has published: unknown, not an error.
            Ok(None) => return ForegroundAppReading::unknown(origin),
            Ok(Some(text)) => text,
            Err(error) => return ForegroundAppReading::unusable(origin, error),
        };
        if text.len() > MAX_FOREGROUND_APP_BYTES {
            return ForegroundAppReading::unusable(
                origin,
                format!(
                    "{} exceeds {MAX_FOREGROUND_APP_BYTES} bytes; refusing whole",
                    self.path.display()
                ),
            );
        }
        let parsed = match parse_foreground_app(&text) {
            Ok(parsed) => parsed,
            Err(error) => {
                return ForegroundAppReading::unusable(
                    origin,
                    format!("{}: {error}", self.path.display()),
                )
            }
        };
        let now = now_epoch_secs.max(0) as u64;
        if parsed.updated_epoch_secs > now.saturating_add(MAX_FOREGROUND_APP_CLOCK_SKEW_SECS) {
            return ForegroundAppReading::unusable(
                origin,
                format!(
                    "{} stamp is clock-skewed ahead of the reader; identity unknown",
                    self.path.display()
                ),
            );
        }
        let age_secs = now.saturating_sub(parsed.updated_epoch_secs);
        if age_secs > self.max_age_secs {
            return ForegroundAppReading::unusable(
                origin,
                format!(
                    "{} is stale (age {age_secs}s exceeds {}s); identity unknown",
                    self.path.display(),
                    self.max_age_secs
                ),
            );
        }
        match parsed.app {
            Some(app) => ForegroundAppReading::known(app, origin),
            None => ForegroundAppReading::unknown(origin),
        }
    }
}

/// The cloneable feed form session-services configuration
/// holds. `Disabled` never consults a producer (identity
/// stays unknown); `Fixed` is the operator override; `File`
/// is the producer seam.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForegroundAppFeed {
    Disabled,
    Fixed(Option<String>),
    File(FileForegroundAppSource),
}

impl ForegroundAppSource for ForegroundAppFeed {
    fn current_foreground_app(&mut self, now_epoch_secs: i64) -> ForegroundAppReading {
        match self {
            ForegroundAppFeed::Disabled => {
                ForegroundAppReading::unknown(ForegroundAppOrigin::Disabled)
            }
            ForegroundAppFeed::Fixed(app) => {
                FixedForegroundAppSource::new(app.as_deref())
                    .current_foreground_app(now_epoch_secs)
            }
            ForegroundAppFeed::File(source) => source.current_foreground_app(now_epoch_secs),
        }
    }
}

fn validate_app(app: &str) -> Result<(), String> {
    if app.is_empty() || app.len() > 96 || app.chars().any(char::is_control) {
        return Err(format!(
            "invalid app: {app:?} (non-empty, at most 96 bytes, no control characters)"
        ));
    }
    if app == "none" {
        return Err("invalid app: \"none\" is reserved for no app foregrounded".into());
    }
    Ok(())
}

/// Render the seam text. Validates the identity exactly as
/// the reader does, so a producer cannot publish a file its
/// own reader would refuse.
pub fn render_foreground_app(
    app: Option<&str>,
    writer_pid: u32,
    updated_epoch_secs: u64,
) -> Result<String, String> {
    if let Some(app) = app {
        validate_app(app)?;
    }
    if writer_pid == 0 {
        return Err("invalid writer-pid: 0".into());
    }
    Ok(format!(
        "crabby-foreground-app 1\napp\t{}\nwriter-pid\t{writer_pid}\nupdated-epoch-secs\t{updated_epoch_secs}\n",
        app.unwrap_or("none")
    ))
}

/// Publish the current foreground app (or `None` for "no app
/// foregrounded") to the seam at `path`, with the same
/// guarded atomic 0600 write as the other applet state
/// files: symlinked parent/target refused, missing parents
/// created. This is the producer half a launcher/compositor
/// (or the `foreground-app` CLI) calls on every foreground
/// change and on the refresh cadence while an app stays
/// foregrounded.
pub fn publish_foreground_app(
    path: &Path,
    app: Option<&str>,
    writer_pid: u32,
    updated_epoch_secs: u64,
) -> Result<PathBuf, String> {
    let text = render_foreground_app(app, writer_pid, updated_epoch_secs)?;
    write_atomic_0600(path, &text)?;
    Ok(path.to_path_buf())
}

/// A parsed seam file. Freshness is the reader's judgement,
/// not the parser's, so the stamp is carried through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedForegroundApp {
    pub app: Option<String>,
    pub writer_pid: u32,
    pub updated_epoch_secs: u64,
}

fn parse_canonical_u64(what: &str, value: &str) -> Result<u64, String> {
    if value.is_empty()
        || !value.bytes().all(|b| b.is_ascii_digit())
        || (value.len() > 1 && value.starts_with('0'))
    {
        return Err(format!("invalid {what}: {value:?} (canonical decimal)"));
    }
    value
        .parse::<u64>()
        .map_err(|_| format!("invalid {what}: {value:?} (canonical decimal)"))
}

/// Strict parse: exact header, exact key order, exactly the
/// four lines, trailing newline. Anything else is refused
/// whole — a seam a producer did not write in this format
/// must not be half-read into an identity.
pub fn parse_foreground_app(text: &str) -> Result<ParsedForegroundApp, String> {
    let mut lines = text.split('\n');
    let header = lines.next().unwrap_or("");
    if header != "crabby-foreground-app 1" {
        return Err(format!("invalid header: {header:?}"));
    }
    let mut field = |key: &str| -> Result<&str, String> {
        let line = lines
            .next()
            .ok_or_else(|| format!("missing {key} line"))?;
        line.strip_prefix(key)
            .and_then(|rest| rest.strip_prefix('\t'))
            .ok_or_else(|| format!("invalid {key} line: {line:?}"))
    };
    let app_raw = field("app")?;
    let app = if app_raw == "none" {
        None
    } else {
        validate_app(app_raw)?;
        Some(app_raw.to_string())
    };
    let writer_pid_raw = field("writer-pid")?;
    let writer_pid = u32::try_from(parse_canonical_u64("writer-pid", writer_pid_raw)?)
        .map_err(|_| format!("invalid writer-pid: {writer_pid_raw:?}"))?;
    if writer_pid == 0 {
        return Err("invalid writer-pid: 0".into());
    }
    let updated_epoch_secs =
        parse_canonical_u64("updated-epoch-secs", field("updated-epoch-secs")?)?;
    // Exactly one trailing newline: the split must end with a
    // single empty remainder and nothing after it.
    match (lines.next(), lines.next()) {
        (Some(""), None) => Ok(ParsedForegroundApp {
            app,
            writer_pid,
            updated_epoch_secs,
        }),
        _ => Err("trailing data after updated-epoch-secs line".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir {
        base: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let base = std::env::temp_dir().join(format!(
                "crabby-foreground-app-{tag}-{}-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::create_dir_all(&base).unwrap();
            TempDir { base }
        }

        fn seam(&self) -> PathBuf {
            self.base.join("foreground-app.txt")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn publish_then_read_round_trips_identity_and_none() {
        let temp = TempDir::new("roundtrip");
        let path = temp.seam();
        publish_foreground_app(&path, Some("Reader: Kids"), 4242, 1_000_000).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "seam is owner-only");
        }
        let mut source = FileForegroundAppSource::new(path.clone());
        let reading = source.current_foreground_app(1_000_100);
        assert_eq!(reading.app.as_deref(), Some("Reader: Kids"));
        assert_eq!(reading.origin, ForegroundAppOrigin::File);
        assert_eq!(reading.error, None);
        // Explicit none: unknown, no error.
        publish_foreground_app(&path, None, 4242, 1_000_200).unwrap();
        let reading = source.current_foreground_app(1_000_300);
        assert_eq!(reading.app, None);
        assert_eq!(reading.error, None);
    }

    #[test]
    fn missing_file_is_unknown_without_error() {
        let temp = TempDir::new("missing");
        let mut source = FileForegroundAppSource::new(temp.seam());
        let reading = source.current_foreground_app(1_000_000);
        assert_eq!(reading.app, None);
        assert_eq!(reading.error, None);
    }

    #[test]
    fn stale_and_skewed_stamps_are_unknown_with_error() {
        let temp = TempDir::new("stale");
        let path = temp.seam();
        publish_foreground_app(&path, Some("Browser"), 7, 1_000_000).unwrap();
        let mut source = FileForegroundAppSource::new(path.clone());
        // Exactly at the bound still reads; past it, unknown.
        assert_eq!(
            source
                .current_foreground_app(1_000_000 + MAX_FOREGROUND_APP_AGE_SECS as i64)
                .app
                .as_deref(),
            Some("Browser")
        );
        let stale =
            source.current_foreground_app(1_000_001 + MAX_FOREGROUND_APP_AGE_SECS as i64);
        assert_eq!(stale.app, None);
        assert!(stale.error.unwrap().contains("stale"));
        // Stamp ahead of the reader beyond skew tolerance.
        let skewed = source.current_foreground_app(
            1_000_000 - MAX_FOREGROUND_APP_CLOCK_SKEW_SECS as i64 - 1,
        );
        assert_eq!(skewed.app, None);
        assert!(skewed.error.unwrap().contains("clock-skewed"));
        // Within skew tolerance still reads.
        assert_eq!(
            source
                .current_foreground_app(
                    1_000_000 - MAX_FOREGROUND_APP_CLOCK_SKEW_SECS as i64
                )
                .app
                .as_deref(),
            Some("Browser")
        );
        // A tighter configured bound is honoured.
        let mut tight = FileForegroundAppSource::new(path).with_max_age_secs(60);
        assert_eq!(tight.current_foreground_app(1_000_060).app.as_deref(), Some("Browser"));
        assert_eq!(tight.current_foreground_app(1_000_061).app, None);
    }

    #[test]
    fn malformed_and_hostile_files_are_unknown_with_error() {
        let temp = TempDir::new("malformed");
        let path = temp.seam();
        let mut source = FileForegroundAppSource::new(path.clone());
        for (tag, text) in [
            ("empty", ""),
            ("header", "crabby-foreground-app 2\napp\tPaint\nwriter-pid\t7\nupdated-epoch-secs\t1000000\n"),
            ("order", "crabby-foreground-app 1\nwriter-pid\t7\napp\tPaint\nupdated-epoch-secs\t1000000\n"),
            ("no-trailing", "crabby-foreground-app 1\napp\tPaint\nwriter-pid\t7\nupdated-epoch-secs\t1000000"),
            ("trailing", "crabby-foreground-app 1\napp\tPaint\nwriter-pid\t7\nupdated-epoch-secs\t1000000\nextra\n"),
            ("tab-in-app", "crabby-foreground-app 1\napp\tPa\tint\nwriter-pid\t7\nupdated-epoch-secs\t1000000\n"),
            ("empty-app", "crabby-foreground-app 1\napp\t\nwriter-pid\t7\nupdated-epoch-secs\t1000000\n"),
            ("pid-zero", "crabby-foreground-app 1\napp\tPaint\nwriter-pid\t0\nupdated-epoch-secs\t1000000\n"),
            ("pid-padded", "crabby-foreground-app 1\napp\tPaint\nwriter-pid\t007\nupdated-epoch-secs\t1000000\n"),
            ("epoch-signed", "crabby-foreground-app 1\napp\tPaint\nwriter-pid\t7\nupdated-epoch-secs\t+1000000\n"),
        ] {
            std::fs::write(&path, text).unwrap();
            let reading = source.current_foreground_app(1_000_000);
            assert_eq!(reading.app, None, "{tag}");
            assert!(reading.error.is_some(), "{tag}");
        }
        // Oversize is refused whole.
        let big = format!(
            "crabby-foreground-app 1\napp\t{}\nwriter-pid\t7\nupdated-epoch-secs\t1000000\n",
            "P".repeat(2048)
        );
        std::fs::write(&path, big).unwrap();
        let reading = source.current_foreground_app(1_000_000);
        assert_eq!(reading.app, None);
        assert!(reading.error.unwrap().contains("exceeds"));
        // Oversize identity within the file cap is still invalid.
        std::fs::write(
            &path,
            format!(
                "crabby-foreground-app 1\napp\t{}\nwriter-pid\t7\nupdated-epoch-secs\t1000000\n",
                "P".repeat(97)
            ),
        )
        .unwrap();
        assert_eq!(source.current_foreground_app(1_000_000).app, None);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_target_and_parent_are_refused() {
        let temp = TempDir::new("symlink");
        let victim = temp.base.join("victim.txt");
        publish_foreground_app(&victim, Some("Browser"), 7, 1_000_000).unwrap();
        let link = temp.seam();
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        let mut source = FileForegroundAppSource::new(link.clone());
        let reading = source.current_foreground_app(1_000_000);
        assert_eq!(reading.app, None);
        assert!(reading.error.unwrap().contains("symlink"));
        // Publishing through the link is refused too, victim intact.
        assert!(publish_foreground_app(&link, Some("Paint"), 7, 1_000_000).is_err());
        assert!(std::fs::read_to_string(&victim).unwrap().contains("Browser"));
        // Symlinked parent component.
        let real_dir = temp.base.join("real");
        std::fs::create_dir_all(&real_dir).unwrap();
        publish_foreground_app(&real_dir.join("foreground-app.txt"), Some("Paint"), 7, 1_000_000)
            .unwrap();
        let linked_dir = temp.base.join("linked");
        std::os::unix::fs::symlink(&real_dir, &linked_dir).unwrap();
        let mut source =
            FileForegroundAppSource::new(linked_dir.join("foreground-app.txt"));
        let reading = source.current_foreground_app(1_000_000);
        assert_eq!(reading.app, None);
        assert!(reading.error.is_some());
    }

    #[test]
    fn render_and_publish_validate_identity() {
        for bad in ["", "none", "a\tb", "a\nb"] {
            assert!(render_foreground_app(Some(bad), 7, 1).is_err(), "{bad:?}");
        }
        assert!(render_foreground_app(Some(&"P".repeat(97)), 7, 1).is_err());
        assert!(render_foreground_app(Some("Paint"), 0, 1).is_err());
        let text = render_foreground_app(Some("Paint"), 7, 1_000_000).unwrap();
        assert_eq!(
            parse_foreground_app(&text).unwrap(),
            ParsedForegroundApp {
                app: Some("Paint".into()),
                writer_pid: 7,
                updated_epoch_secs: 1_000_000,
            }
        );
    }

    #[test]
    fn fixed_and_disabled_feeds() {
        let mut fixed = ForegroundAppFeed::Fixed(Some("Paint".into()));
        assert_eq!(
            fixed.current_foreground_app(0).app.as_deref(),
            Some("Paint")
        );
        let mut invalid = ForegroundAppFeed::Fixed(Some("none".into()));
        let reading = invalid.current_foreground_app(0);
        assert_eq!(reading.app, None);
        assert!(reading.error.is_some());
        let mut disabled = ForegroundAppFeed::Disabled;
        let reading = disabled.current_foreground_app(0);
        assert_eq!(reading.app, None);
        assert_eq!(reading.origin, ForegroundAppOrigin::Disabled);
        assert_eq!(reading.error, None);
    }
}
