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
//! Identity aliasing: a producer publishes its own identity
//! vocabulary — a window manager reports `WM_CLASS` values
//! like `Firefox` or `org.mozilla.firefox` — while the
//! family allowed-apps list holds user-entered exact
//! strings (`Browser`, say). An operator-maintained alias
//! file beside the seam
//! (`<settings dir>/applets/foreground-app-aliases.txt`)
//! maps the former to the latter, one mapping per line:
//!
//! ```text
//! # producer identity<TAB>allowed-apps identity
//! Firefox<TAB>Browser
//! org.mozilla.firefox<TAB>Browser
//! ```
//!
//! `#` comment lines and blank lines are allowed; both
//! sides must pass the same identity validation as the seam
//! (so `none` can be neither side), duplicate producer keys
//! are corrupt, and the file is capped at
//! [`MAX_FOREGROUND_APP_ALIASES`] entries and
//! [`MAX_FOREGROUND_APP_ALIASES_BYTES`] bytes, read through
//! the same guarded bounded read as the seam (symlink,
//! non-regular, and oversize refused). Resolution in
//! [`FileForegroundAppSource`] is exact-match only — no
//! case folding, no trimming, no title matching — and:
//!
//! * alias file absent: the published identity is used
//!   unchanged (the pre-alias behaviour);
//! * alias file present and valid: a matching producer
//!   identity reads as its allowed-apps identity, a
//!   non-matching one unchanged;
//! * alias file present but corrupt or unreadable: fail
//!   closed. A published identity reads as unknown with an
//!   error naming the alias file — the raw producer
//!   identity is never silently trusted once the operator
//!   has configured a mapping. `app none` (and a missing
//!   seam) still reads as unknown, but a corrupt alias
//!   file's error is surfaced on that reading too, so the
//!   broken mapping is visible before an app appears; a
//!   seam that is itself unusable reports its own error
//!   and the alias file is not consulted.
//!
//! The writer half is [`add_foreground_app_alias`] /
//! [`remove_foreground_app_alias`] behind
//! `crabby-shell foreground-app-alias --list|--add
//! PRODUCER --allowed NAME|--remove PRODUCER [--execute]
//! [--file PATH]`: dry-run by default, identities validated
//! against this reader contract before the file is read,
//! the planned file re-parsed through the reader before
//! any write, a corrupt or symlinked existing file refused
//! (never silently overwritten) with the remedy named, and
//! the write itself the same guarded atomic 0600 write as
//! the seam, re-read afterwards to prove what landed.
//! Concurrent writers are not locked against each other —
//! two simultaneous adds can lose one mapping to the later
//! rename — so this stays a one-operator-at-a-time tool,
//! like hand-editing was. An identity beginning with `--`
//! cannot be passed as a CLI value (the strict flag parser
//! reads it as a flag, as with `foreground-app --app`);
//! such an entry can still be hand-written and is then
//! listed and read normally, but not added or removed
//! through the CLI.
//!
//! The caller-fixed override ([`FixedForegroundAppSource`])
//! is not alias-resolved: operator input is already in
//! allowed-apps vocabulary.
//!
//! Honest limits: crabby-wm now reads the focused window's
//! `WM_CLASS` (see its EWMH module), but wiring it to
//! publish this seam is separate work, owed, not faked
//! here; until then the publisher is the CLI/operator or
//! another session component. The alias file's writer is
//! `crabby-shell foreground-app-alias` (list/add/remove,
//! dry-run unless `--execute`; see
//! [`add_foreground_app_alias`]), so the operator no longer
//! hand-edits a fail-closed file; a producer identity
//! starting with `#` still cannot be an alias key (the line
//! would read as a comment, and the writer refuses it);
//! such an identity passes through unmapped. The seam file
//! is owner-only (0600, guarded atomic write) but neither
//! it nor the
//! alias file is tamper-proof against the account that owns
//! them, same as the gate seam and usage record: a child
//! who can write either can claim a different foreground
//! app or remap one, so this feed is only as trustworthy
//! as the account boundary around it.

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

/// Most alias entries the alias file may carry. Far more
/// than a family's app list needs; the cap keeps a hostile
/// or runaway file from being parsed unboundedly.
pub const MAX_FOREGROUND_APP_ALIASES: usize = 256;

/// Whole-file cap for the alias file. The largest legal
/// rendering (256 entries of two 96-byte identities) is
/// under 50 KiB; the headroom is for comments. Anything
/// bigger is refused whole rather than parsed partially.
/// (The guarded read underneath additionally bounds at its
/// own larger cap and refuses symlinks/non-regular files.)
pub const MAX_FOREGROUND_APP_ALIASES_BYTES: usize = 64 * 1024;

/// Alias file path: `<settings dir>/applets/
/// foreground-app-aliases.txt`, beside the seam file.
pub fn foreground_app_aliases_file(roots: &BackendRoots) -> PathBuf {
    roots.state_dir.join("foreground-app-aliases.txt")
}

/// Alias file path beside a given seam file: the seam's
/// directory plus `foreground-app-aliases.txt`. This is how
/// [`FileForegroundAppSource`] locates the alias file for
/// whatever seam path it was constructed with.
pub fn foreground_app_aliases_file_beside(seam_path: &Path) -> PathBuf {
    seam_path.with_file_name("foreground-app-aliases.txt")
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
                Ok(()) => ForegroundAppReading::known(app.clone(), ForegroundAppOrigin::Fixed),
                Err(error) => ForegroundAppReading::unusable(ForegroundAppOrigin::Fixed, error),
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

    /// Where this source looks for the operator's
    /// producer-identity → allowed-apps-identity aliases:
    /// beside the seam file (see the module docs).
    pub fn alias_path(&self) -> PathBuf {
        foreground_app_aliases_file_beside(&self.path)
    }

    fn load_aliases(&self) -> Result<Option<ForegroundAppAliases>, String> {
        load_foreground_app_aliases(&self.alias_path())
    }

    /// Unknown reading for "no identity published" (`app
    /// none` or no seam file yet). The identity stays
    /// unknown either way, but a present-but-corrupt alias
    /// file still surfaces its error here so the operator's
    /// broken mapping is visible before an app appears.
    fn unknown_checking_aliases(&self, origin: ForegroundAppOrigin) -> ForegroundAppReading {
        match self.load_aliases() {
            Ok(_) => ForegroundAppReading::unknown(origin),
            Err(error) => ForegroundAppReading::unusable(origin, error),
        }
    }
}

impl ForegroundAppSource for FileForegroundAppSource {
    fn current_foreground_app(&mut self, now_epoch_secs: i64) -> ForegroundAppReading {
        let origin = ForegroundAppOrigin::File;
        let text = match read_bounded_regular(&self.path) {
            // No producer has published: unknown, not an
            // error (unless the alias file is corrupt).
            Ok(None) => return self.unknown_checking_aliases(origin),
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
            Some(app) => match self.load_aliases() {
                // No alias file: producer identity unchanged.
                Ok(None) => ForegroundAppReading::known(app, origin),
                // Exact-match mapping; a miss is unchanged.
                Ok(Some(aliases)) => {
                    ForegroundAppReading::known(aliases.resolve(&app).to_string(), origin)
                }
                // Operator configured a mapping but it is
                // unusable: fail closed rather than silently
                // trusting the raw producer identity.
                Err(error) => ForegroundAppReading::unusable(origin, error),
            },
            // `app none` stays none regardless of aliases;
            // a corrupt alias file's error is still noted.
            None => self.unknown_checking_aliases(origin),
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
                FixedForegroundAppSource::new(app.as_deref()).current_foreground_app(now_epoch_secs)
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

/// Parsed producer-identity → allowed-apps-identity
/// aliases, in file order. Producer keys are unique
/// (duplicates are corrupt at parse time), so resolution
/// is unambiguous.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForegroundAppAliases {
    entries: Vec<(String, String)>,
}

impl ForegroundAppAliases {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `(producer identity, allowed-apps identity)` pairs,
    /// in file order.
    pub fn entries(&self) -> &[(String, String)] {
        &self.entries
    }

    /// The allowed-apps identity mapped from `producer`,
    /// if any. Exact match only: no case folding, no
    /// trimming.
    pub fn get(&self, producer: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(key, _)| key == producer)
            .map(|(_, value)| value.as_str())
    }

    /// Resolve a published producer identity to the
    /// identity the allowed-apps check should see: the
    /// mapped identity on an exact key match, otherwise
    /// `identity` unchanged.
    pub fn resolve<'a>(&'a self, identity: &'a str) -> &'a str {
        self.get(identity).unwrap_or(identity)
    }
}

/// Parse alias-file text: one
/// `<producer-identity><TAB><allowed-apps-identity>`
/// mapping per line, `#` comment lines and blank lines
/// allowed, a trailing newline optional, CRLF line endings
/// tolerated. Neither side is trimmed — identities are
/// exact strings, spaces included — and both sides must
/// pass the seam's identity validation (non-empty, at most
/// 96 bytes, control-free, not the reserved `none`, so
/// `app none` can never be mapped into an app). A line
/// without exactly one tab, an invalid side, a duplicate
/// producer key, more than [`MAX_FOREGROUND_APP_ALIASES`]
/// entries, or text over
/// [`MAX_FOREGROUND_APP_ALIASES_BYTES`] is corrupt and
/// refused whole, with the offending line named.
pub fn parse_foreground_app_aliases(text: &str) -> Result<ForegroundAppAliases, String> {
    if text.len() > MAX_FOREGROUND_APP_ALIASES_BYTES {
        return Err(format!(
            "alias file exceeds {MAX_FOREGROUND_APP_ALIASES_BYTES} bytes; refusing whole"
        ));
    }
    let mut entries: Vec<(String, String)> = Vec::new();
    for (index, raw_line) in text.split('\n').enumerate() {
        let line_no = index + 1;
        // Tolerate CRLF: a trailing '\r' can never be part
        // of a legal identity (control character).
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let (producer, allowed) = line.split_once('\t').ok_or_else(|| {
            format!("line {line_no}: expected <producer-identity><TAB><allowed-apps-identity>")
        })?;
        validate_app(producer).map_err(|error| format!("line {line_no}: producer {error}"))?;
        validate_app(allowed).map_err(|error| format!("line {line_no}: allowed-apps {error}"))?;
        if entries.iter().any(|(key, _)| key == producer) {
            return Err(format!(
                "line {line_no}: duplicate producer identity {producer:?}"
            ));
        }
        if entries.len() >= MAX_FOREGROUND_APP_ALIASES {
            return Err(format!(
                "line {line_no}: more than {MAX_FOREGROUND_APP_ALIASES} alias entries; refusing whole"
            ));
        }
        entries.push((producer.to_string(), allowed.to_string()));
    }
    Ok(ForegroundAppAliases { entries })
}

/// Load the alias file at `path` through the same guarded
/// bounded read as the seam: `Ok(None)` when absent (no
/// mapping configured), `Ok(Some(_))` when present and
/// valid, and `Err` naming the file when present but
/// unusable — symlinked, non-regular, oversize, non-UTF-8,
/// or corrupt. Callers must fail closed on `Err`, never
/// fall back to the raw producer identity.
pub fn load_foreground_app_aliases(path: &Path) -> Result<Option<ForegroundAppAliases>, String> {
    Ok(load_foreground_app_alias_text(path)?.map(|(_, aliases)| aliases))
}

/// [`load_foreground_app_aliases`] plus the raw text, for
/// the writer: an add/remove edits the operator's file
/// surgically (comments and blank lines survive) rather
/// than re-rendering it canonically over their notes.
fn load_foreground_app_alias_text(
    path: &Path,
) -> Result<Option<(String, ForegroundAppAliases)>, String> {
    match read_bounded_regular(path)? {
        None => Ok(None),
        Some(text) => parse_foreground_app_aliases(&text)
            .map(|aliases| Some((text, aliases)))
            .map_err(|error| format!("{}: {error}", path.display())),
    }
}

/// Validate a producer identity as an alias key, exactly as
/// the reader would judge the left side of a mapping line —
/// plus the one representability rule the reader cannot
/// state: a producer starting with `#` would render as a
/// comment line and silently map nothing, so the writer
/// refuses it instead of writing a dead entry.
pub fn validate_foreground_app_alias_producer(producer: &str) -> Result<(), String> {
    validate_app(producer).map_err(|error| format!("producer {error}"))?;
    if producer.starts_with('#') {
        return Err(format!(
            "invalid producer identity {producer:?}: a leading '#' would read as a comment \
             line, so it cannot be an alias key"
        ));
    }
    Ok(())
}

/// Validate both sides of a proposed alias exactly as the
/// reader would judge the rendered mapping line: non-empty,
/// at most 96 bytes, control-free (tab/newline included),
/// not the reserved `none`, and a producer that is not a
/// comment in disguise. Identities are otherwise exact
/// strings — spaces and case are preserved, never trimmed
/// or folded.
pub fn validate_foreground_app_alias(producer: &str, allowed: &str) -> Result<(), String> {
    validate_foreground_app_alias_producer(producer)?;
    validate_app(allowed).map_err(|error| format!("allowed-apps {error}"))
}

/// Render alias entries in the reader's format (header
/// comment, then one `<producer><TAB><allowed>` line per
/// entry). Every entry is validated as
/// [`validate_foreground_app_alias`], duplicate producers
/// and both reader caps (entries and whole-file bytes) are
/// refused, and the rendering is re-parsed through
/// [`parse_foreground_app_aliases`] and compared entry for
/// entry before it is returned — a rendering the reader
/// would refuse or read back differently is an error here,
/// never a file on disk.
pub fn render_foreground_app_aliases(entries: &[(String, String)]) -> Result<String, String> {
    if entries.len() > MAX_FOREGROUND_APP_ALIASES {
        return Err(format!(
            "more than {MAX_FOREGROUND_APP_ALIASES} alias entries; refusing whole"
        ));
    }
    let mut text = String::from("# producer identity\tallowed-apps identity\n");
    for (index, (producer, allowed)) in entries.iter().enumerate() {
        validate_foreground_app_alias(producer, allowed)
            .map_err(|error| format!("entry {}: {error}", index + 1))?;
        if entries[..index].iter().any(|(key, _)| key == producer) {
            return Err(format!("duplicate producer identity {producer:?}"));
        }
        text.push_str(producer);
        text.push('\t');
        text.push_str(allowed);
        text.push('\n');
    }
    if text.len() > MAX_FOREGROUND_APP_ALIASES_BYTES {
        return Err(format!(
            "alias file exceeds {MAX_FOREGROUND_APP_ALIASES_BYTES} bytes; refusing whole"
        ));
    }
    let parsed = parse_foreground_app_aliases(&text)?;
    if parsed.entries() != entries {
        return Err("rendered alias file does not read back as the same entries; refusing".into());
    }
    Ok(text)
}

/// The outcome of an alias add/remove, planned or written.
/// `entries` is the alias set the file holds (or, on a dry
/// run, would hold) after the change; `written` is true
/// only when `execute` was given and the guarded write
/// landed and re-read as exactly `entries`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForegroundAppAliasChange {
    pub path: PathBuf,
    pub entries: ForegroundAppAliases,
    /// The allowed-apps identity added, or the one the
    /// removed producer used to map to.
    pub allowed: String,
    /// Whether an alias file was already present.
    pub existed: bool,
    pub written: bool,
}

/// A present-but-unusable alias file is never silently
/// overwritten by the writer — that would destroy the
/// operator's mapping to "fix" it. The refusal names the
/// remedy instead.
fn refuse_unusable_alias_file(path: &Path, error: String) -> String {
    format!(
        "{error}; refusing to modify {} — fix it by hand, or move it (or a symlinked \
         parent) aside and re-run; nothing written",
        path.display()
    )
}

/// Shared tail of add/remove: prove the candidate text
/// reads back through the real reader as exactly the
/// expected entries (caps included), then — only on
/// `execute` — write it with the guarded atomic 0600 write
/// (temp `create_new` beside the target, rename, symlinked
/// parent/target refused, missing parents created guarded)
/// and re-read the file through the reader to prove what
/// landed is what was planned. A dry run creates nothing,
/// not even a missing parent directory.
fn finish_foreground_app_alias_change(
    path: &Path,
    candidate: &str,
    expected: Vec<(String, String)>,
    allowed: String,
    existed: bool,
    execute: bool,
) -> Result<ForegroundAppAliasChange, String> {
    let parsed = parse_foreground_app_aliases(candidate)
        .map_err(|error| format!("{}: {error}; nothing written", path.display()))?;
    if parsed.entries() != expected.as_slice() {
        return Err(format!(
            "{}: planned alias file does not read back as the planned entries; nothing written",
            path.display()
        ));
    }
    if !execute {
        return Ok(ForegroundAppAliasChange {
            path: path.to_path_buf(),
            entries: parsed,
            allowed,
            existed,
            written: false,
        });
    }
    write_atomic_0600(path, candidate)?;
    match load_foreground_app_aliases(path) {
        Ok(Some(landed)) if landed.entries() == expected.as_slice() => {
            Ok(ForegroundAppAliasChange {
                path: path.to_path_buf(),
                entries: landed,
                allowed,
                existed,
                written: true,
            })
        }
        Ok(_) => Err(format!(
            "{} was written but does not re-read as the planned entries; \
             check for a concurrent writer",
            path.display()
        )),
        Err(error) => Err(format!(
            "{} was written but cannot be re-read: {error}",
            path.display()
        )),
    }
}

/// Plan (and, only with `execute`, perform) adding one
/// producer → allowed-apps alias. Both identities are
/// validated before the file is read. An absent file plans
/// a fresh canonical rendering; a present valid file keeps
/// its existing text (comments included) with the new
/// mapping appended. A producer that already has an alias
/// is refused — never silently replaced, even with the
/// same mapping — with the remove-first remedy named; a
/// present-but-corrupt or symlinked file is refused with
/// the fix-or-move-aside remedy and left byte-for-byte
/// intact; the entry and byte caps refuse the whole add.
pub fn add_foreground_app_alias(
    path: &Path,
    producer: &str,
    allowed: &str,
    execute: bool,
) -> Result<ForegroundAppAliasChange, String> {
    validate_foreground_app_alias(producer, allowed)?;
    let existing = load_foreground_app_alias_text(path)
        .map_err(|error| refuse_unusable_alias_file(path, error))?;
    let existed = existing.is_some();
    let mut expected: Vec<(String, String)> = existing
        .as_ref()
        .map(|(_, aliases)| aliases.entries().to_vec())
        .unwrap_or_default();
    if let Some((_, current)) = expected.iter().find(|(key, _)| key == producer) {
        return Err(format!(
            "{}: producer {producer:?} already maps to {current:?}; \
             remove that alias first to change it; nothing written",
            path.display()
        ));
    }
    if expected.len() >= MAX_FOREGROUND_APP_ALIASES {
        return Err(format!(
            "{}: already holds {MAX_FOREGROUND_APP_ALIASES} alias entries (the reader cap); \
             remove one before adding; nothing written",
            path.display()
        ));
    }
    expected.push((producer.to_string(), allowed.to_string()));
    let candidate = match &existing {
        None => render_foreground_app_aliases(&expected)?,
        Some((text, _)) => {
            let mut candidate = text.clone();
            if !candidate.is_empty() && !candidate.ends_with('\n') {
                candidate.push('\n');
            }
            candidate.push_str(producer);
            candidate.push('\t');
            candidate.push_str(allowed);
            candidate.push('\n');
            candidate
        }
    };
    finish_foreground_app_alias_change(
        path,
        &candidate,
        expected,
        allowed.to_string(),
        existed,
        execute,
    )
}

/// Plan (and, only with `execute`, perform) removing the
/// alias for one exact producer identity. The producer is
/// validated before the file is read; the matching mapping
/// line is dropped and the rest of the file (comments,
/// other entries, line endings) is preserved as written,
/// so removing the last alias leaves a present, valid,
/// comments-only file that maps nothing. An absent file or
/// an unmapped producer is refused by name (nothing is
/// created), and a present-but-corrupt or symlinked file
/// is refused with the fix-or-move-aside remedy and left
/// byte-for-byte intact.
pub fn remove_foreground_app_alias(
    path: &Path,
    producer: &str,
    execute: bool,
) -> Result<ForegroundAppAliasChange, String> {
    validate_foreground_app_alias_producer(producer)?;
    let existing = load_foreground_app_alias_text(path)
        .map_err(|error| refuse_unusable_alias_file(path, error))?;
    let Some((text, aliases)) = existing else {
        return Err(format!(
            "{}: no alias file exists, so producer {producer:?} has no alias to remove; \
             nothing written",
            path.display()
        ));
    };
    let Some(allowed) = aliases.get(producer).map(str::to_string) else {
        return Err(format!(
            "{}: producer {producer:?} has no alias ({} present); nothing written",
            path.display(),
            aliases.len()
        ));
    };
    let expected: Vec<(String, String)> = aliases
        .entries()
        .iter()
        .filter(|(key, _)| key != producer)
        .cloned()
        .collect();
    // Drop exactly the matching mapping line, keeping every
    // other byte (comments, blanks, CRLF endings) as the
    // operator wrote it. Duplicates cannot exist here: the
    // load above already refused a corrupt file.
    let mut candidate = String::with_capacity(text.len());
    let mut dropped = 0usize;
    for chunk in text.split_inclusive('\n') {
        let line = chunk.strip_suffix('\n').unwrap_or(chunk);
        let line = line.strip_suffix('\r').unwrap_or(line);
        let is_target = !line.trim().is_empty()
            && !line.starts_with('#')
            && line.split_once('\t').map(|(key, _)| key) == Some(producer);
        if is_target {
            dropped += 1;
        } else {
            candidate.push_str(chunk);
        }
    }
    if dropped != 1 {
        return Err(format!(
            "{}: planned removal matched {dropped} mapping lines for {producer:?}; \
             nothing written",
            path.display()
        ));
    }
    finish_foreground_app_alias_change(path, &candidate, expected, allowed, true, execute)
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
        let line = lines.next().ok_or_else(|| format!("missing {key} line"))?;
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

        fn aliases(&self) -> PathBuf {
            self.base.join("foreground-app-aliases.txt")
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
        let stale = source.current_foreground_app(1_000_001 + MAX_FOREGROUND_APP_AGE_SECS as i64);
        assert_eq!(stale.app, None);
        assert!(stale.error.unwrap().contains("stale"));
        // Stamp ahead of the reader beyond skew tolerance.
        let skewed = source
            .current_foreground_app(1_000_000 - MAX_FOREGROUND_APP_CLOCK_SKEW_SECS as i64 - 1);
        assert_eq!(skewed.app, None);
        assert!(skewed.error.unwrap().contains("clock-skewed"));
        // Within skew tolerance still reads.
        assert_eq!(
            source
                .current_foreground_app(1_000_000 - MAX_FOREGROUND_APP_CLOCK_SKEW_SECS as i64)
                .app
                .as_deref(),
            Some("Browser")
        );
        // A tighter configured bound is honoured.
        let mut tight = FileForegroundAppSource::new(path).with_max_age_secs(60);
        assert_eq!(
            tight.current_foreground_app(1_000_060).app.as_deref(),
            Some("Browser")
        );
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
        assert!(std::fs::read_to_string(&victim)
            .unwrap()
            .contains("Browser"));
        // Symlinked parent component.
        let real_dir = temp.base.join("real");
        std::fs::create_dir_all(&real_dir).unwrap();
        publish_foreground_app(
            &real_dir.join("foreground-app.txt"),
            Some("Paint"),
            7,
            1_000_000,
        )
        .unwrap();
        let linked_dir = temp.base.join("linked");
        std::os::unix::fs::symlink(&real_dir, &linked_dir).unwrap();
        let mut source = FileForegroundAppSource::new(linked_dir.join("foreground-app.txt"));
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
    fn alias_absent_file_leaves_identity_unchanged() {
        let temp = TempDir::new("alias-absent");
        let path = temp.seam();
        assert_eq!(load_foreground_app_aliases(&temp.aliases()).unwrap(), None);
        publish_foreground_app(&path, Some("Firefox"), 7, 1_000_000).unwrap();
        let mut source = FileForegroundAppSource::new(path);
        assert_eq!(source.alias_path(), temp.aliases());
        let reading = source.current_foreground_app(1_000_000);
        assert_eq!(reading.app.as_deref(), Some("Firefox"));
        assert_eq!(reading.error, None);
    }

    #[test]
    fn alias_mapping_hit_miss_and_exactness() {
        let temp = TempDir::new("alias-hit-miss");
        let path = temp.seam();
        std::fs::write(
            temp.aliases(),
            "Firefox\tBrowser\norg.mozilla.firefox\tBrowser\n",
        )
        .unwrap();
        let mut source = FileForegroundAppSource::new(path.clone());
        // Hit, both producer spellings.
        for producer in ["Firefox", "org.mozilla.firefox"] {
            publish_foreground_app(&path, Some(producer), 7, 1_000_000).unwrap();
            let reading = source.current_foreground_app(1_000_000);
            assert_eq!(reading.app.as_deref(), Some("Browser"), "{producer}");
            assert_eq!(reading.error, None);
        }
        // Miss: unchanged. Exact match only — case and
        // trailing space do not fold onto the key.
        for producer in ["Paint", "firefox", "Firefox "] {
            publish_foreground_app(&path, Some(producer), 7, 1_000_000).unwrap();
            let reading = source.current_foreground_app(1_000_000);
            assert_eq!(reading.app.as_deref(), Some(producer), "{producer:?}");
            assert_eq!(reading.error, None);
        }
        // An empty (comments-only) alias file maps nothing.
        std::fs::write(temp.aliases(), "# nothing mapped yet\n").unwrap();
        publish_foreground_app(&path, Some("Firefox"), 7, 1_000_000).unwrap();
        assert_eq!(
            source.current_foreground_app(1_000_000).app.as_deref(),
            Some("Firefox")
        );
    }

    #[test]
    fn alias_comments_blanks_and_crlf_parse() {
        let aliases = parse_foreground_app_aliases(
            "# producer\tallowed\n\nFirefox\tBrowser\r\n   \n# trailing comment\nPaint\tDrawing",
        )
        .unwrap();
        assert_eq!(aliases.len(), 2);
        assert!(!aliases.is_empty());
        assert_eq!(
            aliases.entries(),
            [
                ("Firefox".to_string(), "Browser".to_string()),
                ("Paint".to_string(), "Drawing".to_string()),
            ]
        );
        assert_eq!(aliases.get("Firefox"), Some("Browser"));
        assert_eq!(aliases.get("firefox"), None);
        assert_eq!(aliases.resolve("Firefox"), "Browser");
        assert_eq!(aliases.resolve("Terminal"), "Terminal");
        assert!(parse_foreground_app_aliases("").unwrap().is_empty());
    }

    #[test]
    fn alias_duplicate_producer_is_corrupt_and_fails_closed() {
        let temp = TempDir::new("alias-duplicate");
        let path = temp.seam();
        let text = "Firefox\tBrowser\nFirefox\tWeb\n";
        let error = parse_foreground_app_aliases(text).unwrap_err();
        assert!(error.contains("duplicate"), "{error}");
        assert!(error.contains("line 2"), "{error}");
        std::fs::write(temp.aliases(), text).unwrap();
        publish_foreground_app(&path, Some("Firefox"), 7, 1_000_000).unwrap();
        let mut source = FileForegroundAppSource::new(path);
        let reading = source.current_foreground_app(1_000_000);
        // Never the raw identity, never either mapping.
        assert_eq!(reading.app, None);
        let error = reading.error.unwrap();
        assert!(error.contains("foreground-app-aliases.txt"), "{error}");
        assert!(error.contains("duplicate"), "{error}");
    }

    #[test]
    fn alias_invalid_sides_are_corrupt() {
        for (tag, text) in [
            ("no-tab", "Firefox Browser\n"),
            ("empty-producer", "\tBrowser\n"),
            ("empty-allowed", "Firefox\t\n"),
            ("none-producer", "none\tBrowser\n"),
            ("none-allowed", "Firefox\tnone\n"),
            ("extra-tab", "Firefox\tBrow\tser\n"),
            ("control", "Fire\u{7}fox\tBrowser\n"),
        ] {
            let error = parse_foreground_app_aliases(text).unwrap_err();
            assert!(error.contains("line 1"), "{tag}: {error}");
        }
        let oversize_side = format!("{}\tBrowser\n", "F".repeat(97));
        assert!(parse_foreground_app_aliases(&oversize_side).is_err());
        let oversize_allowed = format!("Firefox\t{}\n", "B".repeat(97));
        assert!(parse_foreground_app_aliases(&oversize_allowed).is_err());
        // A corrupt alias file fails the reading closed even
        // when the published identity has no entry at all.
        let temp = TempDir::new("alias-invalid-e2e");
        std::fs::write(temp.aliases(), "not a mapping\n").unwrap();
        publish_foreground_app(&temp.seam(), Some("Paint"), 7, 1_000_000).unwrap();
        let mut source = FileForegroundAppSource::new(temp.seam());
        let reading = source.current_foreground_app(1_000_000);
        assert_eq!(reading.app, None);
        assert!(reading
            .error
            .unwrap()
            .contains("foreground-app-aliases.txt"));
    }

    #[test]
    fn alias_entry_and_byte_caps() {
        let at_cap: String = (0..MAX_FOREGROUND_APP_ALIASES)
            .map(|i| format!("Producer{i}\tAllowed{i}\n"))
            .collect();
        assert_eq!(
            parse_foreground_app_aliases(&at_cap).unwrap().len(),
            MAX_FOREGROUND_APP_ALIASES
        );
        let over_cap = format!("{at_cap}OneMore\tAllowed\n");
        let error = parse_foreground_app_aliases(&over_cap).unwrap_err();
        assert!(error.contains("alias entries"), "{error}");
        // Byte cap: comment padding past the cap is refused
        // whole, at parse level and through the file.
        let padded = format!(
            "#{}\nFirefox\tBrowser\n",
            "x".repeat(MAX_FOREGROUND_APP_ALIASES_BYTES)
        );
        assert!(parse_foreground_app_aliases(&padded)
            .unwrap_err()
            .contains("exceeds"));
        let temp = TempDir::new("alias-oversize");
        std::fs::write(temp.aliases(), &padded).unwrap();
        publish_foreground_app(&temp.seam(), Some("Firefox"), 7, 1_000_000).unwrap();
        let mut source = FileForegroundAppSource::new(temp.seam());
        let reading = source.current_foreground_app(1_000_000);
        assert_eq!(reading.app, None);
        assert!(reading.error.unwrap().contains("exceeds"));
    }

    #[cfg(unix)]
    #[test]
    fn alias_symlinked_file_is_refused_and_fails_closed() {
        let temp = TempDir::new("alias-symlink");
        let victim = temp.base.join("victim-aliases.txt");
        std::fs::write(&victim, "Firefox\tBrowser\n").unwrap();
        std::os::unix::fs::symlink(&victim, temp.aliases()).unwrap();
        publish_foreground_app(&temp.seam(), Some("Firefox"), 7, 1_000_000).unwrap();
        let mut source = FileForegroundAppSource::new(temp.seam());
        let reading = source.current_foreground_app(1_000_000);
        assert_eq!(reading.app, None);
        assert!(reading.error.unwrap().contains("symlink"));
    }

    #[test]
    fn alias_none_stays_none_and_corrupt_alias_surfaces() {
        let temp = TempDir::new("alias-none");
        let path = temp.seam();
        let mut source = FileForegroundAppSource::new(path.clone());
        // Valid alias file: none is none, no error.
        std::fs::write(temp.aliases(), "Firefox\tBrowser\n").unwrap();
        publish_foreground_app(&path, None, 7, 1_000_000).unwrap();
        let reading = source.current_foreground_app(1_000_000);
        assert_eq!(reading.app, None);
        assert_eq!(reading.error, None);
        // Corrupt alias file: still none, error noted.
        std::fs::write(temp.aliases(), "Firefox\tBrowser\nFirefox\tWeb\n").unwrap();
        let reading = source.current_foreground_app(1_000_000);
        assert_eq!(reading.app, None);
        assert!(reading
            .error
            .unwrap()
            .contains("foreground-app-aliases.txt"));
        // Missing seam with corrupt alias file: unknown,
        // error noted, so the mapping gets fixed early.
        std::fs::remove_file(&path).unwrap();
        let reading = source.current_foreground_app(1_000_000);
        assert_eq!(reading.app, None);
        assert!(reading
            .error
            .unwrap()
            .contains("foreground-app-aliases.txt"));
        // Missing seam with the alias file removed too:
        // back to the plain no-producer unknown.
        std::fs::remove_file(temp.aliases()).unwrap();
        let reading = source.current_foreground_app(1_000_000);
        assert_eq!(reading.app, None);
        assert_eq!(reading.error, None);
    }

    #[test]
    fn alias_end_to_end_publish_and_read() {
        let temp = TempDir::new("alias-e2e");
        let roots = BackendRoots {
            state_dir: temp.base.clone(),
            config_home: temp.base.clone(),
        };
        assert_eq!(foreground_app_aliases_file(&roots), temp.aliases());
        assert_eq!(
            foreground_app_aliases_file_beside(&foreground_app_file(&roots)),
            temp.aliases()
        );
        std::fs::write(
            foreground_app_aliases_file(&roots),
            "# WM_CLASS -> family name\norg.mozilla.firefox\tBrowser\n",
        )
        .unwrap();
        // Producer publishes its WM_CLASS identity; the
        // reading carries the allowed-apps identity.
        publish_foreground_app(
            &foreground_app_file(&roots),
            Some("org.mozilla.firefox"),
            4242,
            1_000_000,
        )
        .unwrap();
        let mut feed = ForegroundAppFeed::File(FileForegroundAppSource::for_roots(&roots));
        let reading = feed.current_foreground_app(1_000_100);
        assert_eq!(reading.app.as_deref(), Some("Browser"));
        assert_eq!(reading.origin, ForegroundAppOrigin::File);
        assert_eq!(reading.error, None);
    }

    #[test]
    fn alias_writer_add_dry_run_then_execute_round_trips_through_reader() {
        let temp = TempDir::new("alias-writer-add");
        // Missing parent chain: a dry run creates nothing,
        // not even directories; --execute creates it guarded.
        let path = temp.base.join("applets").join("foreground-app-aliases.txt");
        let plan =
            add_foreground_app_alias(&path, "org.mozilla.firefox", "Browser", false).unwrap();
        assert!(!plan.written);
        assert!(!plan.existed);
        assert_eq!(
            plan.entries.entries(),
            [("org.mozilla.firefox".to_string(), "Browser".to_string())]
        );
        assert!(!path.exists());
        assert!(
            !temp.base.join("applets").exists(),
            "dry run creates no parent"
        );
        let done = add_foreground_app_alias(&path, "org.mozilla.firefox", "Browser", true).unwrap();
        assert!(done.written);
        assert!(!done.existed);
        assert_eq!(done.allowed, "Browser");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "alias file is owner-only");
        }
        // Round-trip through the real reader, and end to end:
        // the producer seam publishes the WM_CLASS identity,
        // the reading carries the allowed-apps identity.
        assert_eq!(
            load_foreground_app_aliases(&path)
                .unwrap()
                .unwrap()
                .entries(),
            done.entries.entries()
        );
        let seam = path.with_file_name("foreground-app.txt");
        publish_foreground_app(&seam, Some("org.mozilla.firefox"), 7, 1_000_000).unwrap();
        let mut source = FileForegroundAppSource::new(seam);
        let reading = source.current_foreground_app(1_000_000);
        assert_eq!(reading.app.as_deref(), Some("Browser"));
        assert_eq!(reading.error, None);
    }

    #[test]
    fn alias_writer_preserves_comments_and_exact_identities() {
        let temp = TempDir::new("alias-writer-preserve");
        let path = temp.aliases();
        // Operator notes, a CRLF entry, and no trailing
        // newline: an add appends without rewriting any of it.
        let original = "# family mapping\r\nFirefox\tBrowser\r\n# paint below";
        std::fs::write(&path, original).unwrap();
        let done = add_foreground_app_alias(&path, " Paint App ", "Drawing: Kids", true).unwrap();
        assert!(done.written && done.existed);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(original), "{text:?}");
        assert!(
            text.ends_with("# paint below\n Paint App \tDrawing: Kids\n"),
            "{text:?}"
        );
        // Exact identities: surrounding spaces are part of
        // the key, case is not folded.
        let aliases = load_foreground_app_aliases(&path).unwrap().unwrap();
        assert_eq!(aliases.get(" Paint App "), Some("Drawing: Kids"));
        assert_eq!(aliases.get("Paint App"), None);
        assert_eq!(aliases.get("firefox"), None);
        // Remove drops only the matching line; the comments
        // and the CRLF entry survive byte-for-byte.
        let removed = remove_foreground_app_alias(&path, " Paint App ", true).unwrap();
        assert!(removed.written);
        assert_eq!(removed.allowed, "Drawing: Kids");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# family mapping\r\nFirefox\tBrowser\r\n# paint below\n"
        );
        // Removing the last alias leaves a present, valid,
        // comments-only file that maps nothing (not a
        // deleted file, not a corrupt one).
        remove_foreground_app_alias(&path, "Firefox", true).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# family mapping\r\n# paint below\n"
        );
        assert!(load_foreground_app_aliases(&path)
            .unwrap()
            .unwrap()
            .is_empty());
        // A dry-run remove plans without writing.
        add_foreground_app_alias(&path, "Firefox", "Browser", true).unwrap();
        let before = std::fs::read_to_string(&path).unwrap();
        let plan = remove_foreground_app_alias(&path, "Firefox", false).unwrap();
        assert!(!plan.written);
        assert!(plan.entries.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn alias_writer_duplicate_and_missing_are_refused_intact() {
        let temp = TempDir::new("alias-writer-duplicate");
        let path = temp.aliases();
        std::fs::write(&path, "Firefox\tBrowser\n").unwrap();
        for execute in [false, true] {
            // Same mapping and different mapping alike: never
            // silently replaced, remedy named, file intact.
            for allowed in ["Browser", "Web"] {
                let error =
                    add_foreground_app_alias(&path, "Firefox", allowed, execute).unwrap_err();
                assert!(error.contains("already maps to"), "{error}");
                assert!(error.contains("remove that alias first"), "{error}");
            }
            let error = remove_foreground_app_alias(&path, "Paint", execute).unwrap_err();
            assert!(error.contains("has no alias"), "{error}");
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "Firefox\tBrowser\n"
            );
        }
        // Absent file: remove refuses and creates nothing.
        let absent = temp.base.join("nope").join("foreground-app-aliases.txt");
        let error = remove_foreground_app_alias(&absent, "Firefox", true).unwrap_err();
        assert!(error.contains("no alias file exists"), "{error}");
        assert!(!absent.exists());
        assert!(!temp.base.join("nope").exists());
    }

    #[test]
    fn alias_writer_corrupt_existing_is_refused_victim_intact() {
        let temp = TempDir::new("alias-writer-corrupt");
        let path = temp.aliases();
        for corrupt in [
            "not a mapping\n",
            "Firefox\tBrowser\nFirefox\tWeb\n",
            "none\tBrowser\n",
            "Firefox\tnone\n",
        ] {
            std::fs::write(&path, corrupt).unwrap();
            for execute in [false, true] {
                let error =
                    add_foreground_app_alias(&path, "Paint", "Drawing", execute).unwrap_err();
                assert!(error.contains("refusing to modify"), "{error}");
                assert!(error.contains("fix it by hand"), "{error}");
                assert!(error.contains("move it"), "{error}");
                let error = remove_foreground_app_alias(&path, "Firefox", execute).unwrap_err();
                assert!(error.contains("refusing to modify"), "{error}");
                // Never silently overwritten to "fix" it.
                assert_eq!(std::fs::read_to_string(&path).unwrap(), corrupt);
            }
        }
        // Non-UTF-8 and a directory at the target refuse too.
        std::fs::write(&path, [0xff, 0xfe, b'\n']).unwrap();
        assert!(add_foreground_app_alias(&path, "Paint", "Drawing", true).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), [0xff, 0xfe, b'\n']);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(add_foreground_app_alias(&path, "Paint", "Drawing", true).is_err());
        assert!(path.is_dir(), "directory target left alone");
    }

    #[cfg(unix)]
    #[test]
    fn alias_writer_symlink_target_and_parent_victims_intact() {
        let temp = TempDir::new("alias-writer-symlink");
        // Symlinked target: the victim is never written
        // through, on dry run or execute, add or remove.
        let victim = temp.base.join("victim.txt");
        std::fs::write(&victim, "Firefox\tBrowser\n").unwrap();
        std::os::unix::fs::symlink(&victim, temp.aliases()).unwrap();
        for execute in [false, true] {
            assert!(
                add_foreground_app_alias(&temp.aliases(), "Paint", "Drawing", execute).is_err()
            );
            assert!(remove_foreground_app_alias(&temp.aliases(), "Firefox", execute).is_err());
            assert_eq!(
                std::fs::read_to_string(&victim).unwrap(),
                "Firefox\tBrowser\n"
            );
            assert!(temp
                .aliases()
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink());
        }
        // Symlinked parent: nothing is created in the real
        // directory behind the link.
        let real_dir = temp.base.join("real");
        std::fs::create_dir_all(&real_dir).unwrap();
        let linked_dir = temp.base.join("linked");
        std::os::unix::fs::symlink(&real_dir, &linked_dir).unwrap();
        let through_link = linked_dir.join("foreground-app-aliases.txt");
        for execute in [false, true] {
            assert!(add_foreground_app_alias(&through_link, "Paint", "Drawing", execute).is_err());
        }
        assert!(!real_dir.join("foreground-app-aliases.txt").exists());
    }

    #[test]
    fn alias_writer_validation_matrix_and_render_round_trip() {
        // Reader-contract validation, before any file read:
        // these refuse even against a path that does not exist.
        let missing = Path::new("/nonexistent-crabby/foreground-app-aliases.txt");
        for (producer, allowed) in [
            ("", "Browser"),
            ("Firefox", ""),
            ("none", "Browser"),
            ("Firefox", "none"),
            ("Fire\tfox", "Browser"),
            ("Firefox", "Brow\nser"),
            ("Fire\u{7}fox", "Browser"),
            ("#Firefox", "Browser"),
        ] {
            assert!(
                validate_foreground_app_alias(producer, allowed).is_err(),
                "{producer:?} -> {allowed:?}"
            );
            assert!(add_foreground_app_alias(missing, producer, allowed, true).is_err());
        }
        assert!(validate_foreground_app_alias(&"F".repeat(97), "Browser").is_err());
        assert!(validate_foreground_app_alias("Firefox", &"B".repeat(97)).is_err());
        assert!(validate_foreground_app_alias_producer("#Firefox").is_err());
        assert!(remove_foreground_app_alias(missing, "none", true).is_err());
        // Reader-legal edges pass: 96 bytes, a '#' allowed
        // side, spaces and case kept exact.
        assert!(validate_foreground_app_alias(&"F".repeat(96), &"B".repeat(96)).is_ok());
        assert!(validate_foreground_app_alias("Firefox", "#Browser").is_ok());
        assert!(validate_foreground_app_alias(" Firefox ", "Browser App").is_ok());
        // Canonical render round-trips through the reader,
        // empty included; duplicates and caps refuse.
        let entries = vec![
            ("Firefox".to_string(), "Browser".to_string()),
            ("org.mozilla.firefox".to_string(), "Browser".to_string()),
        ];
        let text = render_foreground_app_aliases(&entries).unwrap();
        assert_eq!(
            parse_foreground_app_aliases(&text).unwrap().entries(),
            entries
        );
        assert!(
            parse_foreground_app_aliases(&render_foreground_app_aliases(&[]).unwrap())
                .unwrap()
                .is_empty()
        );
        let duplicate = vec![
            ("Firefox".to_string(), "Browser".to_string()),
            ("Firefox".to_string(), "Web".to_string()),
        ];
        assert!(render_foreground_app_aliases(&duplicate)
            .unwrap_err()
            .contains("duplicate"));
    }

    #[test]
    fn alias_writer_entry_and_byte_caps_refuse_whole() {
        let temp = TempDir::new("alias-writer-caps");
        let path = temp.aliases();
        // At the entry cap, one more add refuses whole.
        let at_cap: String = (0..MAX_FOREGROUND_APP_ALIASES)
            .map(|i| format!("Producer{i}\tAllowed{i}\n"))
            .collect();
        std::fs::write(&path, &at_cap).unwrap();
        let error = add_foreground_app_alias(&path, "OneMore", "Allowed", true).unwrap_err();
        assert!(error.contains("reader cap"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), at_cap);
        // Removing at the cap still works, then adding fits.
        remove_foreground_app_alias(&path, "Producer0", true).unwrap();
        add_foreground_app_alias(&path, "OneMore", "Allowed", true).unwrap();
        assert_eq!(
            load_foreground_app_aliases(&path).unwrap().unwrap().len(),
            MAX_FOREGROUND_APP_ALIASES
        );
        // Byte cap: comment padding that leaves the existing
        // file valid but no room for the new line refuses the
        // add whole, file intact.
        let padded = format!("#{}\n", "x".repeat(MAX_FOREGROUND_APP_ALIASES_BYTES - 8));
        assert!(padded.len() <= MAX_FOREGROUND_APP_ALIASES_BYTES);
        std::fs::write(&path, &padded).unwrap();
        let error = add_foreground_app_alias(&path, "Firefox", "Browser", true).unwrap_err();
        assert!(error.contains("exceeds"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), padded);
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
