//! File backends for the Control Panel applet settings modules.
//!
//! The 17 applet modules (Advanced/env, Scheduler, Optimize,
//! Troubleshooting, Storage Spaces, Policy, Config Editor, Color,
//! Fonts, Character Map, Remote, Power Plans, Phone/Modem,
//! Graphics Diagnostic, Family, Explorer Options, Speech) shipped
//! as pure models: registry writes stored `ext.<module>.*`
//! overrides and honestly reported "(no backend applies it yet)".
//! This module is the backend half for the 16 modules with a
//! text form (Graphics Diagnostic is a report model with no
//! persisted state, so it stays report-only):
//!
//! * Each module gets a guarded backend state file
//!   (`<settings dir>/applets/<module>.txt`, atomic 0600 write,
//!   bounded regular-file read, symlinked parent/target refusal)
//!   holding the module's canonical model text merged with the
//!   confirmed overrides and re-validated through the module's
//!   own parser. Rows overlay backend state under overrides, so
//!   the panel shows what the backend actually holds.
//! * Where a real external consumer exists, the canonical state
//!   is also synced to it: env user scope ->
//!   `environment.d/50-crabby.conf` (systemd user session),
//!   hidden fonts -> a fontconfig reject conf, scheduler tasks
//!   -> systemd user timer/service units (written, never
//!   enabled or run from here; the enable argv is reported).
//!   Color assignments persist in the state file only — colord
//!   is not driven, and the sync report says so.
//! * Honesty: a write reports "applied" only for files actually
//!   written. Overrides whose key/value the model parser does
//!   not accept stay stored-only and are counted in the report,
//!   never silently claimed as applied.

use std::path::{Path, PathBuf};

use crate::settings;
use crate::{
    settings_charmap, settings_color, settings_config_editor, settings_env,
    settings_explorer_options, settings_family, settings_fonts, settings_optimize,
    settings_phone_modem, settings_policy, settings_power_plans, settings_remote,
    settings_scheduler, settings_speech, settings_storage_spaces, settings_troubleshoot,
};

/// Applet modules with a backend state file. `graphics_diag`
/// is deliberately absent: it renders a diagnostic report and
/// has no persisted settings state to apply.
pub const APPLET_BACKEND_MODULES: &[&str] = &[
    "advanced",
    "scheduler",
    "optimize",
    "troubleshooting",
    "storage_spaces",
    "policy",
    "config_editor",
    "color",
    "fonts",
    "charmap",
    "remote",
    "power_plans",
    "phone_modem",
    "family",
    "explorer_options",
    "speech",
];

pub fn has_backend(module: &str) -> bool {
    APPLET_BACKEND_MODULES.contains(&module)
}

/// Where backend files live. Injectable so tests never touch
/// the real config home.
#[derive(Clone, Debug)]
pub struct BackendRoots {
    /// `<settings file dir>/applets` — per-module state files.
    pub state_dir: PathBuf,
    /// XDG config home — external syncs (environment.d,
    /// fontconfig, systemd user units) live under here.
    pub config_home: PathBuf,
}

pub fn default_roots() -> BackendRoots {
    let settings_path = settings::Settings::file_path();
    let state_dir = settings_path
        .parent()
        .map(|p| p.join("applets"))
        .unwrap_or_else(|| PathBuf::from("applets"));
    // XDG spec: a relative XDG_CONFIG_HOME must be ignored, or
    // external syncs would land relative to the process cwd.
    let config_home = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| settings::home_dir().join(".config"));
    BackendRoots {
        state_dir,
        config_home,
    }
}

const MAX_STATE_BYTES: u64 = 1024 * 1024;

// ------------------------------------------------------------ guarded IO

/// Refuse when any existing component of `dir` is a symlink or
/// not a directory, so a planted link cannot redirect backend
/// writes out of the config tree. Missing components are fine
/// (created later, then re-checked by the caller path).
fn refuse_symlinked_components(dir: &Path) -> Result<(), String> {
    let mut cur = PathBuf::new();
    for comp in dir.components() {
        // A `..` component resolves through whatever precedes
        // it, so it can walk out of the intended tree even
        // when every named component is a plain directory.
        if comp == std::path::Component::ParentDir {
            return Err(format!(
                "{} contains a parent-directory component; refusing",
                dir.display()
            ));
        }
        cur.push(comp.as_os_str());
        match std::fs::symlink_metadata(&cur) {
            Ok(md) => {
                if md.file_type().is_symlink() {
                    return Err(format!("{} is a symlink; refusing", cur.display()));
                }
                if !md.is_dir() {
                    return Err(format!("{} is not a directory; refusing", cur.display()));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("could not stat {}: {e}", cur.display())),
        }
    }
    Ok(())
}

/// Bounded regular-file read: a fifo/device/symlink at the path
/// is refused, never opened-and-blocked-on or followed.
pub(crate) fn read_bounded_regular(path: &Path) -> Result<Option<String>, String> {
    use std::io::Read;
    // A symlinked parent component redirects the read just
    // as surely as a symlinked final component.
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            refuse_symlinked_components(parent)?;
        }
    }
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
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("could not stat {}: {e}", path.display())),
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
        // crabby-compat's open_no_follow.
        #[cfg(target_os = "linux")]
        const FLAGS: i32 = 0o400000 | 0o4000; // O_NOFOLLOW | O_NONBLOCK
        #[cfg(not(target_os = "linux"))]
        const FLAGS: i32 = 0x0100 | 0x0004; // O_NOFOLLOW | O_NONBLOCK
        opts.custom_flags(FLAGS);
    }
    let mut f = opts
        .open(path)
        .map_err(|e| format!("could not open {}: {e}", path.display()))?;
    let md = f
        .metadata()
        .map_err(|e| format!("could not stat {}: {e}", path.display()))?;
    if !md.is_file() {
        return Err(format!(
            "{} is not a regular file; refusing",
            path.display()
        ));
    }
    let mut buf = Vec::new();
    f.by_ref()
        .take(MAX_STATE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("could not read {}: {e}", path.display()))?;
    if buf.len() as u64 > MAX_STATE_BYTES {
        return Err(format!(
            "{} exceeds {MAX_STATE_BYTES} bytes; refusing whole",
            path.display()
        ));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| format!("{} is not valid UTF-8; refusing", path.display()))
}

/// Atomic owner-only write: parent components must be plain
/// directories, an existing symlink target is refused, the temp
/// file is `create_new` 0600 beside the target, then renamed.
pub(crate) fn write_atomic_0600(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    refuse_symlinked_components(dir)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    refuse_symlinked_components(dir)?;
    if let Ok(md) = std::fs::symlink_metadata(path) {
        if md.file_type().is_symlink() {
            return Err(format!(
                "{} is a symlink; refusing to write through it",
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
    // Temp name carries pid + a process-wide counter + a
    // time nonce, and creation is create_new with retry on
    // collision: a colliding temp belongs to another writer
    // and is never deleted or truncated by us. Only a temp
    // we created is ever removed, and only on our failure.
    let mut last_err: Option<std::io::Error> = None;
    for _ in 0..16 {
        let tmp = temp_path(dir, path);
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = match opts.open(&tmp) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                last_err = Some(e);
                continue;
            }
            Err(e) => return Err(format!("could not write {}: {e}", tmp.display())),
        };
        let write_result = (|| -> std::io::Result<()> {
            // Pin 0600 after open as well: mode() is masked
            // by umask on some paths and ignored entirely
            // where the platform does not honour it.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            f.write_all(text.as_bytes())?;
            f.sync_all()
        })();
        if let Err(e) = write_result {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("could not write {}: {e}", tmp.display()));
        }
        drop(f);
        return match std::fs::rename(&tmp, path) {
            Ok(()) => {
                // Fsync the parent so the rename itself is
                // durable, not just the file contents.
                #[cfg(unix)]
                {
                    if let Ok(d) = std::fs::File::open(dir) {
                        let _ = d.sync_all();
                    }
                }
                Ok(())
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(format!("could not rename onto {}: {e}", path.display()))
            }
        };
    }
    Err(format!(
        "could not create a temp file beside {}: {}",
        path.display(),
        last_err.map(|e| e.to_string()).unwrap_or_default()
    ))
}

fn temp_path(dir: &Path, path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    dir.join(format!(
        ".{}.tmp-{}-{nonce}-{n}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ))
}

/// Guarded removal for stale generated files (scheduler units,
/// empty fontconfig conf): only a plain regular file is removed;
/// a symlink or anything else is left alone and reported.
pub(crate) fn remove_regular(path: &Path) -> Result<bool, String> {
    // Refuse through a symlinked parent: the file that
    // would be removed is the victim at the end of the
    // link, not a generated file of ours. A missing parent
    // is fine (nothing to remove).
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && parent.exists() {
            refuse_symlinked_components(parent)?;
        }
    }
    match std::fs::symlink_metadata(path) {
        Ok(md) if md.is_file() && !md.file_type().is_symlink() => std::fs::remove_file(path)
            .map(|()| true)
            .map_err(|e| format!("could not remove {}: {e}", path.display())),
        Ok(_) => Err(format!(
            "{} is not a plain regular file; leaving it alone",
            path.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("could not stat {}: {e}", path.display())),
    }
}

// ------------------------------------------------------------ model text

fn default_text(module: &str) -> Option<String> {
    Some(match module {
        "advanced" => settings_env::EnvSettings::default().to_text(),
        "scheduler" => settings_scheduler::SchedulerSettings::default().to_text(),
        "optimize" => settings_optimize::OptimizeSettings::default().to_text(),
        "troubleshooting" => settings_troubleshoot::TroubleshootSettings::default().to_text(),
        "storage_spaces" => settings_storage_spaces::StorageSpacesSettings::default().to_text(),
        "policy" => settings_policy::PolicySettings::default().to_text(),
        "config_editor" => settings_config_editor::ConfigEditorSettings::default().to_text(),
        "color" => settings_color::ColorSettings::default().to_text(),
        "fonts" => settings_fonts::FontsSettings::default().to_text(),
        "charmap" => settings_charmap::CharmapSettings::default().to_text(),
        "remote" => settings_remote::RemoteSettings::default().to_text(),
        "power_plans" => settings_power_plans::PowerPlanSet::default().to_text(),
        "phone_modem" => settings_phone_modem::PhoneModemSettings::default().to_text(),
        "family" => settings_family::FamilySettings::default().to_text(),
        "explorer_options" => settings_explorer_options::ExplorerSettings::default().to_text(),
        "speech" => settings_speech::SpeechSettings::default().to_text(),
        _ => return None,
    })
}

/// Parse through the module's own parser and re-serialize:
/// the canonical text the backend persists. Returns the
/// canonical text plus how many input lines the parser dropped.
fn canonical_text(module: &str, text: &str) -> Result<(String, usize), String> {
    macro_rules! plain {
        ($t:ty) => {{
            // Counted parse: oversize is corrupt (Err), and
            // skipped/corrupt lines are reported, never
            // collapsed into clean defaults.
            let (s, skipped) = <$t>::from_text_counted(text)?;
            (s.to_text(), skipped)
        }};
    }
    macro_rules! counted {
        ($t:ty) => {{
            let (s, skipped) = <$t>::from_text(text).map_err(|e| format!("{e:?}"))?;
            (s.to_text(), skipped)
        }};
    }
    Ok(match module {
        "advanced" => plain!(settings_env::EnvSettings),
        "scheduler" => plain!(settings_scheduler::SchedulerSettings),
        "optimize" => plain!(settings_optimize::OptimizeSettings),
        "troubleshooting" => plain!(settings_troubleshoot::TroubleshootSettings),
        "storage_spaces" => plain!(settings_storage_spaces::StorageSpacesSettings),
        "policy" => plain!(settings_policy::PolicySettings),
        "config_editor" => plain!(settings_config_editor::ConfigEditorSettings),
        "color" => counted!(settings_color::ColorSettings),
        "fonts" => plain!(settings_fonts::FontsSettings),
        "charmap" => plain!(settings_charmap::CharmapSettings),
        "remote" => counted!(settings_remote::RemoteSettings),
        "power_plans" => counted!(settings_power_plans::PowerPlanSet),
        "phone_modem" => counted!(settings_phone_modem::PhoneModemSettings),
        "family" => counted!(settings_family::FamilySettings),
        "explorer_options" => counted!(settings_explorer_options::ExplorerSettings),
        "speech" => counted!(settings_speech::SpeechSettings),
        _ => return Err(format!("{module} has no applet backend")),
    })
}

pub fn state_file(roots: &BackendRoots, module: &str) -> PathBuf {
    roots.state_dir.join(format!("{module}.txt"))
}

/// Tri-state backend state load. The distinction matters:
/// *missing* means "never configured" (defaults are the
/// honest answer), while *corrupt* means a state file exists
/// but cannot be trusted (hostile symlink/fifo, oversize,
/// non-UTF-8, or a parser refusal). Collapsing corrupt into
/// missing is how a damaged `family.txt` became "no profile,
/// unrestricted" and a damaged `policy.txt` became
/// "unconfigured, agent access allowed" — gates must match
/// on this type and fail closed on `Corrupt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StateLoad {
    Missing,
    Present {
        canonical: String,
        /// Lines the module parser dropped. Non-zero means
        /// the file was only partially understood; safety
        /// consumers must treat that as corrupt, and sync
        /// refuses to overwrite it (see `sync_module`).
        skipped: usize,
    },
    Corrupt(String),
}

pub fn load_state(roots: &BackendRoots, module: &str) -> StateLoad {
    if !has_backend(module) {
        return StateLoad::Corrupt(format!("{module} has no applet backend"));
    }
    match read_bounded_regular(&state_file(roots, module)) {
        Ok(None) => StateLoad::Missing,
        Ok(Some(text)) => match canonical_text(module, &text) {
            Ok((canonical, skipped)) => StateLoad::Present { canonical, skipped },
            Err(reason) => StateLoad::Corrupt(reason),
        },
        Err(reason) => StateLoad::Corrupt(reason),
    }
}

/// Canonical backend state text when present and parseable.
/// Lossy convenience for display/overlay paths only: corrupt
/// and missing both read as `None`. Anything making a
/// safety decision must use [`load_state`] instead.
pub fn load_state_text(roots: &BackendRoots, module: &str) -> Option<String> {
    match load_state(roots, module) {
        StateLoad::Present { canonical, .. } => Some(canonical),
        StateLoad::Missing | StateLoad::Corrupt(_) => None,
    }
}

/// Scalar `key=value` pairs from the canonical backend state,
/// for the registry row overlay.
pub fn state_scalars(roots: &BackendRoots, module: &str) -> Vec<(String, String)> {
    let Some(text) = load_state_text(roots, module) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.to_string()))
        .collect()
}

/// Explicit reset: remove a module's backend state file
/// (guarded: plain regular file, no symlinked parent) so
/// the next sync starts from defaults. This is the only
/// sanctioned way past a corrupt state file — sync itself
/// refuses to overwrite one.
pub fn reset_module_state(roots: &BackendRoots, module: &str) -> Result<bool, String> {
    if !has_backend(module) {
        return Err(format!("{module} has no applet backend"));
    }
    remove_regular(&state_file(roots, module))
}

// ------------------------------------------------------------ sync

#[derive(Clone, Debug, Default)]
pub struct SyncReport {
    pub state_file: PathBuf,
    /// External-consumer files actually written/removed.
    pub external: Vec<PathBuf>,
    pub notes: Vec<String>,
    /// Overrides merged into the canonical backend state.
    pub merged: usize,
    /// Overrides the model parser would not accept; they stay
    /// stored-only in the settings file.
    pub unmerged: usize,
    /// Lines the module parser dropped from the merged text.
    pub skipped_lines: usize,
}

impl SyncReport {
    /// Honest one-line suffix for the apply status.
    pub fn suffix(&self) -> String {
        let mut s = format!("backend state applied to {}", self.state_file.display());
        for p in &self.external {
            s.push_str(&format!("; synced {}", p.display()));
        }
        if self.unmerged > 0 {
            s.push_str(&format!(
                "; {} override(s) not accepted by the model stay stored-only",
                self.unmerged
            ));
        }
        for n in &self.notes {
            s.push_str(&format!("; {n}"));
        }
        s
    }
}

/// Merge confirmed overrides (native key -> stored value) into
/// the module's backend state, validate through the module
/// parser, persist atomically, and sync external consumers.
///
/// Integrity rules:
/// * Corrupt existing state (unreadable, oversize, hostile
///   symlink/fifo, parser refusal, or any skipped line) is
///   never overwritten: sync fails and the file is preserved
///   byte-for-byte. Recovery is the explicit
///   [`reset_module_state`], then sync from defaults.
/// * Override keys are deduped (last wins, duplicates noted).
/// * Keys/values carrying control characters are refused as
///   unmerged — CR/tab/etc. could forge extra state lines.
///   The one documented allowance is tab inside a *value*
///   (env/config values legitimately contain tabs and their
///   parsers escape them); keys allow no controls at all.
/// * `merged` counts only overrides whose value survives
///   canonicalization (see `override_survives`), not merely
///   keys that happen to exist in the canonical text.
pub fn sync_module(
    roots: &BackendRoots,
    module: &str,
    overrides: &[(String, String)],
) -> Result<SyncReport, String> {
    if !has_backend(module) {
        return Err(format!("{module} has no applet backend"));
    }
    let base = match load_state(roots, module) {
        StateLoad::Missing => {
            default_text(module).ok_or_else(|| format!("{module} has no applet backend"))?
        }
        StateLoad::Present {
            canonical,
            skipped: 0,
        } => canonical,
        StateLoad::Present { skipped, .. } => {
            return Err(format!(
                "{module} backend state is partially corrupt ({skipped} line(s) the parser                  drops); refusing to overwrite it — reset the module state explicitly to recover"
            ));
        }
        StateLoad::Corrupt(reason) => {
            return Err(format!(
                "{module} backend state is corrupt ({reason}); refusing to overwrite it —                  reset the module state explicitly to recover"
            ));
        }
    };
    // Dedupe override keys, last occurrence wins.
    let mut deduped: Vec<(String, String)> = Vec::new();
    let mut duplicates = 0usize;
    for (key, value) in overrides {
        if let Some(slot) = deduped.iter_mut().find(|(k, _)| k == key) {
            slot.1 = value.clone();
            duplicates += 1;
        } else {
            deduped.push((key.clone(), value.clone()));
        }
    }
    let base_lines: Vec<String> = base.lines().map(str::to_string).collect();
    let mut lines = base_lines.clone();
    // (key, translated value) for overrides actually applied
    // to the merged text; refused ones never enter it.
    let mut applied: Vec<(String, String)> = Vec::new();
    for (key, value) in &deduped {
        if key.is_empty()
            || key.contains('=')
            || key.chars().any(|c| c.is_control())
            || value.chars().any(|c| c.is_control() && c != '\t')
        {
            continue;
        }
        let pos = lines
            .iter()
            .position(|l| l.split_once('=').map(|(k, _)| k.trim()) == Some(key.as_str()));
        let existing = pos.map(|i| lines[i].clone());
        let translated = translate_override(key, value, existing.as_deref());
        match pos {
            Some(i) => lines[i] = format!("{key}={translated}"),
            None => lines.push(format!("{key}={translated}")),
        }
        applied.push((key.clone(), translated));
    }
    let (canonical, skipped) = canonical_text(module, &lines.join("\n"))?;
    // Probes canonicalize per override; bound that work
    // for pathological override sets (exact-match counting
    // still applies beyond the cap).
    let allow_probes = applied.len() <= 256;
    let merged = applied
        .iter()
        .filter(|(key, translated)| {
            override_survives(
                module,
                &base_lines,
                &canonical,
                key,
                translated,
                allow_probes,
            )
        })
        .count();
    let mut report = SyncReport {
        state_file: state_file(roots, module),
        merged,
        unmerged: deduped.len() - merged,
        skipped_lines: skipped,
        ..Default::default()
    };
    if duplicates > 0 {
        report
            .notes
            .push(format!("{duplicates} duplicate override key(s) ignored"));
    }
    write_atomic_0600(&report.state_file, &format!("{canonical}\n"))?;
    dispatch_external(roots, module, &canonical, &mut report)?;
    Ok(report)
}

/// Sync the external consumers for one module's canonical
/// state. Shared by [`sync_module`] and the reset/clear
/// resync ([`clear_module_keys`]) so a cleared value reaches
/// the same files a written value did.
fn dispatch_external(
    roots: &BackendRoots,
    module: &str,
    canonical: &str,
    report: &mut SyncReport,
) -> Result<(), String> {
    match module {
        "advanced" => sync_env(roots, canonical, report),
        "fonts" => sync_fonts(roots, canonical, report),
        "scheduler" => sync_scheduler(roots, canonical, report),
        "color" => {
            report
                .notes
                .push("color assignments persist in backend state; colord is not driven".into());
            Ok(())
        }
        _ => crate::settings_applet_consumers::sync_consumers(roots, module, canonical, report),
    }
}

/// Reset/clear resync: revert `keys` (native model keys whose
/// stored overrides were just cleared) to their model-default
/// lines in the backend state, persist, and re-sync external
/// consumers — so rows and consumer files stop serving the
/// cleared value instead of the stale merged one. Keys with
/// no default line (per-item lines such as env vars or
/// scheduler tasks) are dropped. All other backend state —
/// including model data that never came from an override —
/// is preserved.
///
/// Integrity matches [`sync_module`]: corrupt or partially
/// corrupt existing state is refused, never overwritten;
/// recovery is the explicit [`reset_module_state`]. A missing
/// state file resyncs from defaults (external consumers may
/// still hold stale files from an earlier state).
pub fn clear_module_keys(
    roots: &BackendRoots,
    module: &str,
    keys: &[String],
) -> Result<SyncReport, String> {
    if !has_backend(module) {
        return Err(format!("{module} has no applet backend"));
    }
    let default = default_text(module).ok_or_else(|| format!("{module} has no applet backend"))?;
    let base = match load_state(roots, module) {
        StateLoad::Missing => default.clone(),
        StateLoad::Present {
            canonical,
            skipped: 0,
        } => canonical,
        StateLoad::Present { skipped, .. } => {
            return Err(format!(
                "{module} backend state is partially corrupt ({skipped} line(s) the parser \
                 drops); refusing to overwrite it — reset the module state explicitly to recover"
            ));
        }
        StateLoad::Corrupt(reason) => {
            return Err(format!(
                "{module} backend state is corrupt ({reason}); refusing to overwrite it — \
                 reset the module state explicitly to recover"
            ));
        }
    };
    let default_lines: Vec<&str> = default.lines().collect();
    let mut reverted = 0usize;
    let mut lines: Vec<String> = Vec::new();
    for line in base.lines() {
        let key = line.split_once('=').map(|(k, _)| k.trim());
        match key {
            Some(k) if keys.iter().any(|c| c == k) => {
                reverted += 1;
                if let Some(d) = default_lines
                    .iter()
                    .find(|l| l.split_once('=').map(|(dk, _)| dk.trim()) == Some(k))
                {
                    lines.push((*d).to_string());
                }
            }
            _ => lines.push(line.to_string()),
        }
    }
    let (canonical, skipped) = canonical_text(module, &lines.join("\n"))?;
    if skipped > 0 {
        return Err(format!(
            "{module} resync after clear dropped {skipped} line(s); state left unchanged"
        ));
    }
    let mut report = SyncReport {
        state_file: state_file(roots, module),
        ..Default::default()
    };
    write_atomic_0600(&report.state_file, &format!("{canonical}\n"))?;
    dispatch_external(roots, module, &canonical, &mut report)?;
    report.notes.push(format!(
        "resynced after clear: {reverted} backend line(s) reverted to defaults"
    ));
    Ok(report)
}

/// Applet modules whose round-2 host executor is wired to
/// confirmed writes and clear/reset resync. The other applet
/// modules have no host executor (state/consumer files only,
/// reported as such); the round-2 executors for non-applet
/// pages (accounts, devices, display, gaming, notifications,
/// personalization, power, sound, system_update) are not
/// applet-backend modules and remain unconsumed — wiring them
/// needs per-page model reconstruction from overrides, owed.
pub const APPLET_HOST_EXECUTOR_MODULES: &[&str] = &["advanced", "explorer_options", "speech"];

/// Run a module's round-2 host executor against its current
/// clean backend state. `None` for modules without one.
/// Corrupt/partially corrupt state yields a refused outcome
/// naming the reason — the executor never runs on state the
/// parser only partly understood, and missing state means
/// model defaults (the honest post-reset value).
pub fn applet_host_outcome(
    roots: &BackendRoots,
    module: &str,
    runner: &dyn crate::settings_backends::CommandRunner,
    os: crate::settings_personalization::OsKind,
) -> Option<crate::settings_backends::HostOutcome> {
    if !APPLET_HOST_EXECUTOR_MODULES.contains(&module) {
        return None;
    }
    let canonical = match load_state(roots, module) {
        StateLoad::Missing => match default_text(module) {
            Some(d) => d,
            None => return None,
        },
        StateLoad::Present {
            canonical,
            skipped: 0,
        } => canonical,
        StateLoad::Present { skipped, .. } => {
            let mut a = crate::settings_backends::HostApply::new();
            a.leg_refused(
                "host executor",
                &format!(
                    "{module} backend state is partially corrupt ({skipped} dropped line(s)); \
                     not applying it to the host"
                ),
            );
            return Some(a.finish("Applet host"));
        }
        StateLoad::Corrupt(reason) => {
            let mut a = crate::settings_backends::HostApply::new();
            a.leg_refused(
                "host executor",
                &format!(
                    "{module} backend state is corrupt ({reason}); not applying it to the host"
                ),
            );
            return Some(a.finish("Applet host"));
        }
    };
    Some(match module {
        "advanced" => settings_env::apply_env_host_with(
            runner,
            os,
            &settings_env::EnvSettings::from_text(&canonical),
        ),
        "explorer_options" => {
            let (settings, _) = settings_explorer_options::ExplorerSettings::from_text(&canonical)
                .unwrap_or_default();
            settings_explorer_options::apply_explorer_options_host_with(
                runner,
                os,
                &settings.options,
            )
        }
        "speech" => {
            let (settings, _) =
                settings_speech::SpeechSettings::from_text(&canonical).unwrap_or_default();
            settings_speech::apply_speech_host_with(runner, os, &settings)
        }
        _ => return None,
    })
}

/// Translate a stored override value into model-text form:
/// toggle on/off -> true/false when the existing line is
/// boolean, and a percent-stepper value ("50%") -> the bare
/// number ("50") when the existing line is numeric or the
/// key is a `_pct` key. Anything else passes through and
/// the parser decides.
fn translate_override(key: &str, value: &str, existing_line: Option<&str>) -> String {
    let existing_value = existing_line.and_then(|l| l.split_once('=').map(|(_, v)| v));
    match (existing_value, value) {
        (Some("true" | "false"), "on") => return "true".to_string(),
        (Some("true" | "false"), "off") => return "false".to_string(),
        _ => {}
    }
    if let Some(bare) = value.strip_suffix('%') {
        let numeric_existing = existing_value.is_some_and(|v| v.trim().parse::<f64>().is_ok());
        if (numeric_existing || key.ends_with("_pct")) && bare.trim().parse::<f64>().is_ok() {
            return bare.trim().to_string();
        }
    }
    value.to_string()
}

fn canonical_value<'a>(canonical: &'a str, key: &str) -> Option<&'a str> {
    canonical
        .lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == key)
        .map(|(_, v)| v)
}

/// Whether one applied override's value survived
/// canonicalization into `canonical`:
///
/// * exact key=value present in the canonical text, or
/// * a single-override probe (base + just this override)
///   canonicalizes with zero skipped lines, contains the
///   key, and yields the same canonical value as the full
///   merge — covering parser normalization/escaping/clamping
///   of an accepted value.
///
/// A garbage value the parser drops fails both: it is absent
/// or reverted in the full merge, and its probe either
/// skips the line or disagrees with the merged value. (The
/// old key-presence count claimed such overrides merged
/// whenever the key existed with a default value.)
fn override_survives(
    module: &str,
    base_lines: &[String],
    canonical: &str,
    key: &str,
    translated: &str,
    allow_probe: bool,
) -> bool {
    if canonical_value(canonical, key) == Some(translated) {
        return true;
    }
    if !allow_probe {
        return false;
    }
    let Some(merged_value) = canonical_value(canonical, key) else {
        return false;
    };
    let mut probe_lines: Vec<String> = base_lines.to_vec();
    match probe_lines
        .iter()
        .position(|l| l.split_once('=').map(|(k, _)| k.trim()) == Some(key))
    {
        Some(i) => probe_lines[i] = format!("{key}={translated}"),
        None => probe_lines.push(format!("{key}={translated}")),
    }
    match canonical_text(module, &probe_lines.join("\n")) {
        Ok((probe, 0)) => canonical_value(&probe, key) == Some(merged_value),
        _ => false,
    }
}

// ------------------------------------------------------------ external syncs

fn sync_env(roots: &BackendRoots, canonical: &str, report: &mut SyncReport) -> Result<(), String> {
    let settings = settings_env::EnvSettings::from_text(canonical);
    let mut out = String::from(
        "# Generated by CrabbyFiles Settings (Advanced / environment).\n\
         # User-scope variables for the systemd user session.\n",
    );
    let mut refused = 0usize;
    for v in &settings.set.user {
        // environment.d is line-based and systemd expands
        // it: any control character in name or value (tab
        // included here — the merge-time tab allowance does
        // not extend to this file) refuses the variable.
        if !settings_env::valid_name(&v.name)
            || v.name.chars().any(|c| c.is_control())
            || v.value.chars().any(|c| c.is_control())
        {
            refused += 1;
            continue;
        }
        // environment.d: quote when the value needs it; systemd
        // expands $VAR inside double quotes, so escape $ and ".
        if v.value.is_empty()
            || v.value
                .chars()
                .any(|c| c.is_whitespace() || matches!(c, '#' | '"' | '\'' | '$' | '\\'))
        {
            let q = v
                .value
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('$', "$$");
            out.push_str(&format!("{}=\"{q}\"\n", v.name));
        } else {
            out.push_str(&format!("{}={}\n", v.name, v.value));
        }
    }
    let path = roots
        .config_home
        .join("environment.d")
        .join("50-crabby.conf");
    write_atomic_0600(&path, &out)?;
    report.external.push(path);
    if !settings.set.system.is_empty() {
        report.notes.push(format!(
            "{} system-scope variable(s) not written (needs admin); user scope synced",
            settings.set.system.len()
        ));
    }
    if refused > 0 {
        report.notes.push(format!(
            "{refused} variable(s) refused for environment.d (unsafe value)"
        ));
    }
    report
        .notes
        .push("takes effect at next login (systemd user session)".into());
    Ok(())
}

fn xml_escape(s: &str) -> String {
    // Covers both quote kinds and control characters
    // (invalid in XML 1.0 even as character references, so
    // they become U+FFFD rather than breaking the document
    // or smuggling markup through a font family name).
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out
}

fn sync_fonts(
    roots: &BackendRoots,
    canonical: &str,
    report: &mut SyncReport,
) -> Result<(), String> {
    let settings = settings_fonts::FontsSettings::from_text(canonical);
    let mut hidden: Vec<String> = settings
        .inventory
        .faces
        .iter()
        .filter(|f| !f.enabled)
        .map(|f| f.family.clone())
        .collect();
    hidden.sort();
    hidden.dedup();
    let path = roots
        .config_home
        .join("fontconfig")
        .join("conf.d")
        .join("50-crabby-hidden.conf");
    if hidden.is_empty() {
        if remove_regular(&path)? {
            report.external.push(path);
            report
                .notes
                .push("no hidden fonts; fontconfig hide conf removed".into());
        }
        return Ok(());
    }
    let mut out = String::from(
        "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"fonts.dtd\">\n\
         <!-- Generated by CrabbyFiles Settings (Fonts): hidden families. -->\n<fontconfig>\n",
    );
    for family in &hidden {
        out.push_str(&format!(
            "  <selectfont><rejectfont><pattern><patelt name=\"family\"><string>{}</string></patelt></pattern></rejectfont></selectfont>\n",
            xml_escape(family)
        ));
    }
    out.push_str("</fontconfig>\n");
    write_atomic_0600(&path, &out)?;
    report.external.push(path);
    report.notes.push(format!(
        "{} hidden famil{} rejected via fontconfig",
        hidden.len(),
        if hidden.len() == 1 { "y" } else { "ies" }
    ));
    Ok(())
}

/// Quote one ExecStart token. systemd splits ExecStart on
/// whitespace, treats `;` as a command separator (oneshot
/// units may chain commands), expands `$VAR`/`${VAR}` and
/// `%` specifiers, and honours prefix characters
/// (`-`, `+`, `!`, `@`, `:`) on the program token. Any
/// token carrying whitespace, controls, or shell/systemd
/// metacharacters (`; & | < > ( ) $ \` " ' # ~ * ? [ ] { }
/// ! ^`) is double-quoted with `\\`, `"` escaped and `$`
/// doubled (literal dollar); `%` is always doubled.
/// `is_program` additionally quotes a leading prefix char.
fn systemd_quote(arg: &str, is_program: bool) -> String {
    let needs_quote = arg.is_empty()
        || arg.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(
                    c,
                    ';' | '&'
                        | '|'
                        | '<'
                        | '>'
                        | '('
                        | ')'
                        | '$'
                        | '`'
                        | '"'
                        | '\''
                        | '#'
                        | '~'
                        | '*'
                        | '?'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '!'
                        | '^'
                        | '\\'
                )
        })
        || (is_program && arg.starts_with(['-', '+', '!', '@', ':']));
    // Controls cannot appear in a unit file line at all;
    // validated tasks never carry them, and quoting alone
    // would not neutralise a raw newline.
    let cleaned: String = arg
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let arg = cleaned.replace('%', "%%").replace('$', "$$");
    if needs_quote {
        format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        arg
    }
}

/// Unit `Description=` value: every control character (not
/// just newline) becomes a space, so a task name cannot
/// forge extra unit directives.
fn unit_description(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn on_calendar(trigger: settings_scheduler::Trigger) -> Option<String> {
    use settings_scheduler::Trigger;
    Some(match trigger {
        Trigger::Daily { hour, min } => format!("*-*-* {hour:02}:{min:02}:00"),
        Trigger::Weekly { days, hour, min } => {
            const NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
            let list: Vec<&str> = (0..7)
                .filter(|d| days & (1 << d) != 0)
                .map(|d| NAMES[d])
                .collect();
            if list.is_empty() {
                return None;
            }
            format!("{} *-*-* {hour:02}:{min:02}:00", list.join(","))
        }
        Trigger::Monthly { day, hour, min } => format!("*-*-{day:02} {hour:02}:{min:02}:00"),
        Trigger::Interval { .. } | Trigger::AtLogon | Trigger::AtBoot => return None,
    })
}

fn sync_scheduler(
    roots: &BackendRoots,
    canonical: &str,
    report: &mut SyncReport,
) -> Result<(), String> {
    use settings_scheduler::{MissedPolicy, Trigger};
    let settings = settings_scheduler::SchedulerSettings::from_text(canonical);
    let unit_dir = roots.config_home.join("systemd").join("user");
    let mut desired: Vec<String> = Vec::new();
    if settings.scheduler.enabled {
        for task in settings.scheduler.tasks.iter().filter(|t| t.enabled) {
            if !settings_scheduler::valid_task_id(&task.id)
                || !settings_scheduler::valid_program(&task.program)
                || task.name.chars().any(|c| c.is_control())
                || task.args.iter().any(|a| a.chars().any(|c| c.is_control()))
            {
                report
                    .notes
                    .push(format!("task {} refused (invalid id/program)", task.id));
                continue;
            }
            let base = format!("crabby-task-{}", task.id);
            let exec = std::iter::once(systemd_quote(&task.program, true))
                .chain(task.args.iter().map(|a| systemd_quote(a, false)))
                .collect::<Vec<_>>()
                .join(" ");
            let service = format!(
                "# Generated by CrabbyFiles Settings (Task Scheduler).\n\
                 [Unit]\nDescription=CrabbyFiles task: {}\n\n\
                 [Service]\nType=oneshot\nExecStart={exec}\n",
                unit_description(&task.name)
            );
            let service_path = unit_dir.join(format!("{base}.service"));
            write_atomic_0600(&service_path, &service)?;
            report.external.push(service_path);
            desired.push(format!("{base}.service"));
            let timer_body = match task.trigger {
                Trigger::AtLogon => None,
                Trigger::AtBoot => Some("[Timer]\nOnBootSec=1min\n".to_string()),
                // minutes==0 is invalid (validate() refuses
                // it); never emit OnUnitActiveSec=0min.
                Trigger::Interval { minutes: 0, .. } => None,
                Trigger::Interval { minutes, .. } => Some(format!(
                    "[Timer]\nOnBootSec=1min\nOnUnitActiveSec={minutes}min\n"
                )),
                t => on_calendar(t).map(|cal| {
                    let persistent = if task.missed == MissedPolicy::RunOnce {
                        "Persistent=true\n"
                    } else {
                        ""
                    };
                    format!("[Timer]\nOnCalendar={cal}\n{persistent}")
                }),
            };
            match timer_body {
                Some(body) => {
                    let timer = format!(
                        "# Generated by CrabbyFiles Settings (Task Scheduler).\n\
                         [Unit]\nDescription=CrabbyFiles task timer: {}\n\n{body}\n\
                         [Install]\nWantedBy=timers.target\n",
                        unit_description(&task.name)
                    );
                    let timer_path = unit_dir.join(format!("{base}.timer"));
                    write_atomic_0600(&timer_path, &timer)?;
                    report.external.push(timer_path);
                    desired.push(format!("{base}.timer"));
                }
                None => {
                    // AtLogon: the service itself is wanted by the
                    // user session target.
                    let service = format!(
                        "# Generated by CrabbyFiles Settings (Task Scheduler).\n\
                         [Unit]\nDescription=CrabbyFiles task: {}\n\n\
                         [Service]\nType=oneshot\nExecStart={exec}\n\n\
                         [Install]\nWantedBy=default.target\n",
                        unit_description(&task.name)
                    );
                    let service_path = unit_dir.join(format!("{base}.service"));
                    write_atomic_0600(&service_path, &service)?;
                }
            }
        }
    }
    // Remove stale generated units (disabled/removed tasks, or
    // the scheduler master switch off). Only our own naming
    // pattern, only plain regular files.
    if let Ok(entries) = std::fs::read_dir(&unit_dir) {
        // Cap the scan: a hostile/huge unit dir must not
        // turn stale-unit cleanup into unbounded work.
        const MAX_UNIT_SCAN: usize = 1024;
        let mut names: Vec<String> = Vec::new();
        let mut truncated = false;
        for entry in entries.flatten() {
            if names.len() >= MAX_UNIT_SCAN {
                truncated = true;
                break;
            }
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        if truncated {
            report.notes.push(format!(
                "stale-unit scan capped at {MAX_UNIT_SCAN} entries; some stale units may remain"
            ));
        }
        names.sort();
        for name in names {
            let ours = name.starts_with("crabby-task-")
                && (name.ends_with(".timer") || name.ends_with(".service"));
            if ours && !desired.contains(&name) {
                let path = unit_dir.join(&name);
                match remove_regular(&path) {
                    Ok(true) => report.external.push(path),
                    Ok(false) => {}
                    Err(e) => report.notes.push(e),
                }
            }
        }
    }
    if !desired.is_empty() {
        report.notes.push(
            "units written, not enabled: run `systemctl --user daemon-reload` and \
             `systemctl --user enable --now <unit>` to activate"
                .into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots(tag: &str) -> BackendRoots {
        let base = std::env::temp_dir().join(format!(
            "crabby-appletbe-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        BackendRoots {
            state_dir: base.join("applets"),
            config_home: base.join("config"),
        }
    }

    #[test]
    fn every_backend_module_round_trips_default() {
        for module in APPLET_BACKEND_MODULES {
            let text = default_text(module).expect("default text");
            let (canonical, _) = canonical_text(module, &text).expect("canonical");
            let (again, _) = canonical_text(module, &canonical).expect("re-canonical");
            assert_eq!(canonical, again, "{module} canonical form must be stable");
        }
        assert!(!has_backend("graphics_diag"));
        assert!(!has_backend("display"));
    }

    #[test]
    fn sync_persists_state_and_overlay_scalars() {
        let r = roots("state");
        let report =
            sync_module(&r, "fonts", &[("fonts.show_hidden".into(), "on".into())]).expect("sync");
        assert_eq!(report.merged, 1);
        assert_eq!(report.unmerged, 0);
        let scalars = state_scalars(&r, "fonts");
        assert!(scalars.contains(&("fonts.show_hidden".into(), "true".into())));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&report.state_file)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn unaccepted_override_stays_stored_only_and_is_counted() {
        let r = roots("unmerged");
        let report =
            sync_module(&r, "fonts", &[("fonts.nonexistent".into(), "on".into())]).expect("sync");
        assert_eq!(report.merged, 0);
        assert_eq!(report.unmerged, 1);
        assert!(report.suffix().contains("stored-only"));
    }

    #[test]
    fn env_sync_writes_environment_d_user_scope_only() {
        let r = roots("env");
        // Seed state with user + system vars through the model.
        let mut s = settings_env::EnvSettings::default();
        s.set
            .set(settings_env::Scope::User, "CRABBY_TEST", "hello world")
            .unwrap();
        s.set
            .set(settings_env::Scope::System, "CRABBY_SYS", "nope")
            .unwrap();
        std::fs::create_dir_all(&r.state_dir).unwrap();
        std::fs::write(state_file(&r, "advanced"), s.to_text()).unwrap();
        let report = sync_module(&r, "advanced", &[]).expect("sync");
        let conf = r.config_home.join("environment.d/50-crabby.conf");
        let text = std::fs::read_to_string(&conf).unwrap();
        assert!(text.contains("CRABBY_TEST=\"hello world\""), "{text}");
        assert!(!text.contains("CRABBY_SYS"), "{text}");
        assert!(report.notes.iter().any(|n| n.contains("system-scope")));
    }

    #[test]
    fn scheduler_sync_writes_units_and_removes_stale() {
        let r = roots("sched");
        let mut s = settings_scheduler::SchedulerSettings::default();
        s.scheduler
            .add(settings_scheduler::Task {
                id: "backup".into(),
                name: "Nightly backup".into(),
                program: "/usr/bin/crabby-backup".into(),
                args: vec!["--quiet".into()],
                trigger: settings_scheduler::Trigger::Daily { hour: 2, min: 30 },
                enabled: true,
                missed: settings_scheduler::MissedPolicy::RunOnce,
                last_run: None,
                last_result: None,
            })
            .unwrap();
        std::fs::create_dir_all(&r.state_dir).unwrap();
        std::fs::write(state_file(&r, "scheduler"), s.to_text()).unwrap();
        // Stale unit from a removed task + a foreign unit.
        let unit_dir = r.config_home.join("systemd/user");
        std::fs::create_dir_all(&unit_dir).unwrap();
        std::fs::write(unit_dir.join("crabby-task-gone.timer"), "stale").unwrap();
        std::fs::write(unit_dir.join("other.timer"), "foreign").unwrap();
        let report = sync_module(&r, "scheduler", &[]).expect("sync");
        let timer = std::fs::read_to_string(unit_dir.join("crabby-task-backup.timer")).unwrap();
        assert!(timer.contains("OnCalendar=*-*-* 02:30:00"), "{timer}");
        assert!(timer.contains("Persistent=true"), "{timer}");
        let service = std::fs::read_to_string(unit_dir.join("crabby-task-backup.service")).unwrap();
        assert!(
            service.contains("ExecStart=/usr/bin/crabby-backup --quiet"),
            "{service}"
        );
        assert!(!unit_dir.join("crabby-task-gone.timer").exists());
        assert!(unit_dir.join("other.timer").exists());
        assert!(report.notes.iter().any(|n| n.contains("not enabled")));
    }

    #[test]
    fn fonts_sync_writes_and_removes_hide_conf() {
        let r = roots("fonts");
        let mut s = settings_fonts::FontsSettings::default();
        s.inventory
            .install(settings_fonts::FontFace {
                family: "Comic <Sans>".into(),
                style: "Regular".into(),
                weight: 400,
                format: settings_fonts::FontFormat::TrueType,
                source: settings_fonts::FontSource::System,
                enabled: false,
            })
            .unwrap();
        std::fs::create_dir_all(&r.state_dir).unwrap();
        std::fs::write(state_file(&r, "fonts"), s.to_text()).unwrap();
        sync_module(&r, "fonts", &[]).expect("sync");
        let conf = r
            .config_home
            .join("fontconfig/conf.d/50-crabby-hidden.conf");
        let text = std::fs::read_to_string(&conf).unwrap();
        assert!(text.contains("Comic &lt;Sans&gt;"), "{text}");
        // Unhide: back to defaults -> conf removed.
        std::fs::write(
            state_file(&r, "fonts"),
            settings_fonts::FontsSettings::default().to_text(),
        )
        .unwrap();
        sync_module(&r, "fonts", &[]).expect("sync2");
        assert!(!conf.exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_state_parent_and_target_refused_victim_intact() {
        let r = roots("symlink");
        let victim = r.state_dir.parent().unwrap().join("victim");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::create_dir_all(r.state_dir.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&victim, &r.state_dir).unwrap();
        let err = sync_module(&r, "fonts", &[]).expect_err("symlinked parent refused");
        assert!(err.contains("symlink"), "{err}");
        assert!(!victim.join("fonts.txt").exists());

        let r2 = roots("symlink2");
        std::fs::create_dir_all(&r2.state_dir).unwrap();
        let victim_file = r2.state_dir.parent().unwrap().join("victim.txt");
        std::fs::write(&victim_file, "keep me").unwrap();
        std::os::unix::fs::symlink(&victim_file, state_file(&r2, "fonts")).unwrap();
        assert!(load_state_text(&r2, "fonts").is_none());
        let err = sync_module(&r2, "fonts", &[]).expect_err("symlinked target refused");
        assert!(err.contains("symlink"), "{err}");
        assert_eq!(std::fs::read_to_string(&victim_file).unwrap(), "keep me");
    }

    #[cfg(unix)]
    #[test]
    fn fifo_state_file_refused_without_blocking() {
        let r = roots("fifo");
        std::fs::create_dir_all(&r.state_dir).unwrap();
        let path = state_file(&r, "fonts");
        let c = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        unsafe {
            assert_eq!(libc_mkfifo(c.as_ptr(), 0o600), 0);
        }
        assert!(load_state_text(&r, "fonts").is_none());
        assert!(sync_module(&r, "fonts", &[]).is_err());
    }

    #[test]
    fn parent_dir_component_in_root_refused() {
        let r = roots("parentdir");
        std::fs::create_dir_all(&r.state_dir).unwrap();
        let escaping = r.state_dir.join("..").join("applets");
        let err = refuse_symlinked_components(&escaping).expect_err(".. refused");
        assert!(err.contains("parent-directory"), "{err}");
        // The plain path itself is still accepted.
        refuse_symlinked_components(&r.state_dir).expect("plain dir ok");
    }

    #[cfg(unix)]
    extern "C" {
        #[link_name = "mkfifo"]
        fn libc_mkfifo(path: *const std::os::raw::c_char, mode: u32) -> i32;
    }
}

#[cfg(test)]
mod integrity_tests {
    use super::*;

    fn roots(tag: &str) -> BackendRoots {
        let base = std::env::temp_dir().join(format!(
            "crabby-appletbe-int-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        BackendRoots {
            state_dir: base.join("applets"),
            config_home: base.join("config"),
        }
    }

    fn seed(r: &BackendRoots, module: &str, text: &str) {
        std::fs::create_dir_all(&r.state_dir).unwrap();
        std::fs::write(state_file(r, module), text).unwrap();
    }

    #[test]
    fn tri_state_missing_present_corrupt() {
        let r = roots("tri");
        assert_eq!(load_state(&r, "family"), StateLoad::Missing);
        seed(&r, "family", "family.child=Kid:under-13:-:-:true:true::\n");
        match load_state(&r, "family") {
            StateLoad::Present { skipped, .. } => assert_eq!(skipped, 0),
            other => panic!("expected Present, got {other:?}"),
        }
        // Partially corrupt: present with skipped > 0.
        seed(&r, "family", "garbage line\n");
        match load_state(&r, "family") {
            StateLoad::Present { skipped, .. } => assert!(skipped >= 1),
            other => panic!("expected Present+skipped, got {other:?}"),
        }
        // Oversize plain-module state is Corrupt, not defaults.
        seed(
            &r,
            "optimize",
            &"x".repeat(settings_optimize::MAX_TEXT_BYTES + 1),
        );
        assert!(matches!(load_state(&r, "optimize"), StateLoad::Corrupt(_)));
        assert!(load_state_text(&r, "optimize").is_none());
    }

    #[test]
    fn sync_refuses_to_overwrite_corrupt_state_until_reset() {
        let r = roots("corrupt-sync");
        seed(&r, "fonts", "fonts.show_hidden=banana\n");
        let before = std::fs::read_to_string(state_file(&r, "fonts")).unwrap();
        let err = sync_module(&r, "fonts", &[]).expect_err("corrupt state preserved");
        assert!(err.contains("refusing to overwrite"), "{err}");
        assert_eq!(
            std::fs::read_to_string(state_file(&r, "fonts")).unwrap(),
            before,
            "file preserved byte-for-byte"
        );
        // Explicit reset is the recovery path.
        assert!(reset_module_state(&r, "fonts").unwrap());
        sync_module(&r, "fonts", &[]).expect("sync after reset");
        // Oversize corrupt too.
        seed(&r, "policy", &"x".repeat(200_000));
        assert!(sync_module(&r, "policy", &[]).is_err());
    }

    #[test]
    fn merged_counting_only_surviving_values() {
        let r = roots("merged");
        // Garbage bool: key exists in canonical with the
        // default value, but the override did not survive.
        let report = sync_module(
            &r,
            "fonts",
            &[("fonts.show_hidden".into(), "banana".into())],
        )
        .unwrap();
        assert_eq!(report.merged, 0);
        assert_eq!(report.unmerged, 1);
        // Percent stepper translates to the bare number.
        let report = sync_module(
            &r,
            "optimize",
            &[("optimize.defrag_min_fragmentation_pct".into(), "50%".into())],
        )
        .unwrap();
        assert_eq!(report.merged, 1);
        assert!(state_scalars(&r, "optimize")
            .contains(&("optimize.defrag_min_fragmentation_pct".into(), "50".into())));
        // Normalized numeric (leading zero) survives via probe.
        let report = sync_module(
            &r,
            "optimize",
            &[("optimize.defrag_min_fragmentation_pct".into(), "050".into())],
        )
        .unwrap();
        assert_eq!(report.merged, 1);
        // Duplicate keys deduped, last wins, noted.
        let report = sync_module(
            &r,
            "fonts",
            &[
                ("fonts.show_hidden".into(), "off".into()),
                ("fonts.show_hidden".into(), "on".into()),
            ],
        )
        .unwrap();
        assert_eq!(report.merged, 1);
        assert_eq!(report.unmerged, 0);
        assert!(report.notes.iter().any(|n| n.contains("duplicate")));
        assert!(state_scalars(&r, "fonts").contains(&("fonts.show_hidden".into(), "true".into())));
    }

    #[test]
    fn control_chars_in_override_keys_values_refused_tab_value_allowed() {
        let r = roots("controls");
        let report = sync_module(
            &r,
            "advanced",
            &[
                ("user.BAD\r".into(), "on".into()),
                ("user.OK".into(), "a\rb".into()),
                ("user.OK".into(), "a\tb".into()),
            ],
        )
        .unwrap();
        // CR key is refused; the two OK values dedupe to
        // the tab one (documented value allowance), merging.
        assert_eq!(report.merged, 1);
        assert_eq!(report.unmerged, 1);
        let report = sync_module(
            &r,
            "fonts",
            &[("fonts.preview".into(), "a\nfonts.show_hidden=true".into())],
        )
        .unwrap();
        assert_eq!(report.merged, 0, "newline forgery refused");
    }

    #[test]
    fn systemd_quote_metachars_and_description_controls() {
        assert_eq!(systemd_quote("--quiet", false), "--quiet");
        assert_eq!(systemd_quote("a;b", false), "\"a;b\"");
        assert_eq!(systemd_quote("a&b|c", false), "\"a&b|c\"");
        assert_eq!(systemd_quote("$HOME/x", false), "\"$$HOME/x\"");
        assert_eq!(systemd_quote("a b", false), "\"a b\"");
        assert_eq!(systemd_quote("100%", false), "100%%");
        assert_eq!(systemd_quote("-evil", true), "\"-evil\"");
        assert_eq!(systemd_quote("-evil", false), "-evil");
        assert_eq!(systemd_quote("/usr/bin/ok", true), "/usr/bin/ok");
        assert_eq!(unit_description("a\nb\rc\td\u{7}e"), "a b c d e");
    }

    #[test]
    fn xml_escape_quotes_and_controls() {
        assert_eq!(
            xml_escape("A'B\"C<D>&E\u{1}F"),
            "A&apos;B&quot;C&lt;D&gt;&amp;E\u{fffd}F"
        );
    }

    #[test]
    fn env_sync_refuses_control_values() {
        let r = roots("envctl");
        let mut s = settings_env::EnvSettings::default();
        // Tab is allowed by the model but refused for
        // environment.d.
        s.set
            .set(settings_env::Scope::User, "TABBED", "a\tb")
            .unwrap();
        s.set.set(settings_env::Scope::User, "PLAIN", "ok").unwrap();
        seed(&r, "advanced", &s.to_text());
        let report = sync_module(&r, "advanced", &[]).unwrap();
        let conf =
            std::fs::read_to_string(r.config_home.join("environment.d/50-crabby.conf")).unwrap();
        assert!(conf.contains("PLAIN=ok"), "{conf}");
        assert!(!conf.contains("TABBED"), "{conf}");
        assert!(report.notes.iter().any(|n| n.contains("refused")));
    }

    #[test]
    fn temp_paths_unique() {
        let dir = Path::new("/tmp");
        let target = Path::new("/tmp/state.txt");
        assert_ne!(temp_path(dir, target), temp_path(dir, target));
    }

    #[cfg(unix)]
    #[test]
    fn remove_regular_refuses_symlinked_parent_victim_intact() {
        let r = roots("rmsymlink");
        let victim_dir = r.config_home.join("victim");
        std::fs::create_dir_all(&victim_dir).unwrap();
        std::fs::write(victim_dir.join("crabby-task-x.timer"), "keep").unwrap();
        let unit_dir = r.config_home.join("systemd/user");
        std::fs::create_dir_all(unit_dir.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&victim_dir, &unit_dir).unwrap();
        let err = remove_regular(&unit_dir.join("crabby-task-x.timer"))
            .expect_err("symlinked parent refused");
        assert!(err.contains("symlink"), "{err}");
        assert_eq!(
            std::fs::read_to_string(victim_dir.join("crabby-task-x.timer")).unwrap(),
            "keep"
        );
        // Scheduler sync through the symlinked unit dir also
        // leaves the victim alone (stale removal refused).
        let report = sync_module(&r, "scheduler", &[]).unwrap();
        assert!(victim_dir.join("crabby-task-x.timer").exists());
        assert!(report.notes.iter().any(|n| n.contains("symlink")));
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_collision_does_not_delete_other_temp() {
        // Pre-create a pile of plausible temp names is not
        // feasible; instead verify a foreign temp-like file
        // beside the target survives our write untouched and
        // the target lands 0600.
        let r = roots("tmpkeep");
        std::fs::create_dir_all(&r.state_dir).unwrap();
        let foreign = r.state_dir.join(".fonts.txt.tmp-999-1-0");
        std::fs::write(&foreign, "other writer").unwrap();
        sync_module(&r, "fonts", &[]).unwrap();
        assert_eq!(std::fs::read_to_string(&foreign).unwrap(), "other writer");
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(state_file(&r, "fonts"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn clear_module_keys_reverts_state_and_external_consumers() {
        // Scalar key: cleared override returns to the model
        // default in backend state (row overlay source), other
        // state preserved.
        let r = roots("clearfonts");
        sync_module(
            &r,
            "fonts",
            &[
                ("fonts.show_hidden".into(), "on".into()),
                ("fonts.preview".into(), "Crabby".into()),
            ],
        )
        .expect("sync");
        assert!(state_scalars(&r, "fonts").contains(&("fonts.show_hidden".into(), "true".into())));
        clear_module_keys(&r, "fonts", &["fonts.show_hidden".into()]).expect("clear resync");
        let scalars = state_scalars(&r, "fonts");
        assert!(
            scalars.contains(&("fonts.show_hidden".into(), "false".into())),
            "{scalars:?}"
        );
        assert!(
            scalars
                .iter()
                .any(|(k, v)| k == "fonts.preview" && v.contains("Crabby")),
            "non-cleared state preserved: {scalars:?}"
        );
        // Per-item key with an external consumer: clearing the
        // env var drops its line and rewrites environment.d
        // without it.
        let r = roots("clearenv");
        sync_module(&r, "advanced", &[("user.CRABBY_DEMO".into(), "1".into())]).expect("sync env");
        let env_file = r.config_home.join("environment.d/50-crabby.conf");
        assert!(std::fs::read_to_string(&env_file)
            .unwrap()
            .contains("CRABBY_DEMO"));
        clear_module_keys(&r, "advanced", &["user.CRABBY_DEMO".into()]).expect("clear env");
        assert!(!std::fs::read_to_string(&env_file)
            .unwrap()
            .contains("CRABBY_DEMO"));
        assert!(!load_state_text(&r, "advanced")
            .unwrap()
            .contains("CRABBY_DEMO"));
        // Charmap copy buffer clear removes the clipboard seam.
        let r = roots("clearcharmap");
        let mut s = settings_charmap::CharmapSettings::default();
        s.pick('Ω').unwrap();
        std::fs::create_dir_all(&r.state_dir).unwrap();
        std::fs::write(state_file(&r, "charmap"), s.to_text()).unwrap();
        sync_module(&r, "charmap", &[]).expect("sync charmap");
        let seam = crate::settings_applet_consumers::clipboard_seam_file(&r);
        assert!(seam.exists());
        clear_module_keys(&r, "charmap", &["charmap.copy".into()]).expect("clear charmap");
        assert!(!seam.exists(), "seam removed after clear resync");
        // Missing state resyncs from defaults instead of
        // leaving external consumers stale.
        let r = roots("clearmissing");
        clear_module_keys(&r, "fonts", &["fonts.show_hidden".into()]).expect("clear missing");
        assert!(state_scalars(&r, "fonts").contains(&("fonts.show_hidden".into(), "false".into())));
    }

    #[test]
    fn clear_module_keys_refuses_corrupt_state() {
        let r = roots("clearcorrupt");
        std::fs::create_dir_all(&r.state_dir).unwrap();
        let corrupt = "charmap.block=No Such Block\ncharmap.favorites=U+D800\n";
        std::fs::write(state_file(&r, "charmap"), corrupt).unwrap();
        // Counted charmap parse: partially corrupt, sync and
        // clear-resync both refuse and preserve the file.
        match load_state(&r, "charmap") {
            StateLoad::Present { skipped, .. } => assert_eq!(skipped, 2),
            other => panic!("expected partially corrupt, got {other:?}"),
        }
        assert!(sync_module(&r, "charmap", &[]).is_err());
        let err = clear_module_keys(&r, "charmap", &["charmap.copy".into()])
            .expect_err("clear refuses corrupt");
        assert!(err.contains("partially corrupt"), "{err}");
        assert_eq!(
            std::fs::read_to_string(state_file(&r, "charmap")).unwrap(),
            corrupt
        );
        // Explicit reset is the recovery path, then resync works.
        assert!(reset_module_state(&r, "charmap").unwrap());
        clear_module_keys(&r, "charmap", &["charmap.copy".into()]).expect("resync after reset");
    }

    #[test]
    fn applet_host_executor_dispatch_with_fixtures() {
        use crate::settings_backends::{CommandOutput, HostStatus, MockRunner};
        use crate::settings_personalization::OsKind;
        // Env: user var in backend state reaches systemctl.
        let r = roots("hostenv");
        sync_module(&r, "advanced", &[("user.CRABBY_DEMO".into(), "a b".into())])
            .expect("sync env");
        let mock = MockRunner::new().on(
            &["systemctl", "--user", "set-environment", "CRABBY_DEMO=a b"],
            CommandOutput::ok(""),
        );
        let out = applet_host_outcome(&r, "advanced", &mock, OsKind::Linux).expect("executor");
        assert_eq!(mock.calls().len(), 1);
        assert_ne!(out.status, HostStatus::Unavailable, "{}", out.message);
        // After clear resync the executor no longer sets it.
        clear_module_keys(&r, "advanced", &["user.CRABBY_DEMO".into()]).expect("clear");
        let mock = MockRunner::new();
        let out = applet_host_outcome(&r, "advanced", &mock, OsKind::Linux).expect("executor");
        assert!(mock.calls().is_empty(), "cleared var not re-applied");
        assert!(out.message.contains("no user variables"), "{}", out.message);
        // Speech: enabled state drives the GNOME screen-reader
        // leg (gsettings set + read-back get). Enabled requires
        // a calibrated active profile, so seed that fixture.
        let r = roots("hostspeech");
        std::fs::create_dir_all(&r.state_dir).unwrap();
        std::fs::write(
            state_file(&r, "speech"),
            "speech.enabled=true\nspeech.start_on_login=true\n\
             speech.active_profile=Sam\n\
             speech.profile=Sam:en-US:Headset Mic:calibrated:3:60\n",
        )
        .unwrap();
        let mock = MockRunner::new()
            .on(
                &[
                    "gsettings",
                    "set",
                    "org.gnome.desktop.a11y.applications",
                    "screen-reader-enabled",
                    "true",
                ],
                CommandOutput::ok(""),
            )
            .on(
                &[
                    "gsettings",
                    "get",
                    "org.gnome.desktop.a11y.applications",
                    "screen-reader-enabled",
                ],
                CommandOutput::ok("true\n"),
            );
        let out = applet_host_outcome(&r, "speech", &mock, OsKind::Linux).expect("executor");
        assert_eq!(mock.calls().len(), 2, "{}", out.message);
        // Explorer options: hidden-files legs run.
        let r = roots("hostexplorer");
        sync_module(
            &r,
            "explorer_options",
            &[("explorer.show_hidden_files".into(), "on".into())],
        )
        .expect("sync explorer");
        let mock = MockRunner::new();
        let _ =
            applet_host_outcome(&r, "explorer_options", &mock, OsKind::Linux).expect("executor");
        assert!(
            mock.calls()
                .iter()
                .any(|c| c.join(" ").contains("show-hidden-files true")),
            "{:?}",
            mock.calls()
        );
        // Modules without a host executor: None, never faked.
        assert!(applet_host_outcome(&r, "charmap", &MockRunner::new(), OsKind::Linux).is_none());
        assert!(applet_host_outcome(&r, "remote", &MockRunner::new(), OsKind::Linux).is_none());
        // Corrupt state: refused outcome, executor not run.
        let r = roots("hostcorrupt");
        std::fs::create_dir_all(&r.state_dir).unwrap();
        std::fs::write(state_file(&r, "speech"), "speech.enabled=banana\n").unwrap();
        let mock = MockRunner::new();
        let out = applet_host_outcome(&r, "speech", &mock, OsKind::Linux).expect("outcome");
        assert!(mock.calls().is_empty());
        assert!(out.message.contains("corrupt"), "{}", out.message);
    }
}
