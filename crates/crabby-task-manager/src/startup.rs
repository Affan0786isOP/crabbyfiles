//! Startup apps: the Task Manager "Startup" tab backend.
//!
//! On Linux this reads the freedesktop autostart directories
//! (`$XDG_CONFIG_HOME/autostart`, default `~/.config/autostart`,
//! shadowing each `$XDG_CONFIG_DIRS/autostart`, default
//! `/etc/xdg/autostart`) exactly the way desktop environments
//! resolve them: a user file with the same name as a system file
//! wins, and `Hidden=true` in the winning file means the app does
//! not start. Enable/disable therefore never edits a system file:
//! it writes (or rewrites) the user override, preserving every
//! other line of the file it touches, atomically (temp + rename).
//!
//! On macOS this reads the LaunchAgents directories
//! (`~/Library/LaunchAgents`, `/Library/LaunchAgents`,
//! `/System/Library/LaunchAgents`): XML plists parsed by the
//! pure parser below, `Disabled=true` is the off switch, and
//! the trigger keys (`RunAtLoad`, `KeepAlive`, intervals,
//! calendar, watch paths) are reported as written — an agent
//! with no trigger is labelled on-demand, not "runs at login".
//! Only the user's own agents can be toggled (the `Disabled`
//! key is rewritten in place, atomically); system agents are
//! read-only here because editing them needs administrator
//! rights and copying one into the user folder would duplicate
//! its label. LaunchDaemons (boot-time, root) and Login Items
//! (managed by macOS, no plist) are not shown, and binary
//! plists are counted as skipped, never guessed at.
//!
//! On Windows this reads the per-user and common (all-users)
//! Startup folders: files directly in a folder run at login,
//! and files under a `Disabled` subfolder are listed as
//! disabled. That subfolder is this tab's own convention, not
//! a Windows mechanism — Windows does not launch files from
//! Startup subfolders, so moving a user file there stops it
//! starting while keeping it recoverable, but other tools
//! will not see a "disabled" state for it. Only user-folder
//! entries can be toggled (by that move, never overwriting);
//! common-folder entries are read-only because changing them
//! affects every user and needs administrator rights.
//!
//! Honest limits: the Windows registry Run keys and the
//! `StartupApproved` state Task Manager itself writes are not
//! read, so an app Windows starts (or suppresses) that way is
//! not shown (or may show enabled here while Windows has it
//! suppressed). `.lnk` shortcut targets are not resolved — the
//! shortcut file itself is what is listed, never a guessed
//! target. This backend has never run on real Windows; it is
//! pure path/file logic tested on Linux with temp directories.
//! No startup-impact
//! figure is shown: impact would need measured boot timings we
//! do not collect, and an invented Low/Medium/High would be a
//! guess dressed as data. `OnlyShowIn`/`NotShowIn` are reported
//! as written; whether the current desktop matches is the
//! desktop's call, so an entry restricted to another desktop is
//! labelled, not silently dropped or called enabled-for-here.

use std::path::{Path, PathBuf};

/// Where the winning `.desktop` file lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupSource {
    /// `$XDG_CONFIG_HOME/autostart` — the user's own file (or an
    /// override this tab wrote to shadow a system entry).
    User,
    /// A system autostart directory (`/etc/xdg/autostart` …).
    System,
    /// The Windows common (all-users) Startup folder.
    Common,
}

impl StartupSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "User",
            Self::System => "System",
            Self::Common => "Common",
        }
    }
}

/// Whether the entry will run at login, per the winning file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupStatus {
    Enabled,
    /// `Hidden=true` (the autostart spec's off switch), the
    /// GNOME extension `X-GNOME-Autostart-enabled=false`, a
    /// LaunchAgent `Disabled=true`, or a Windows Startup file
    /// parked in the `Disabled` subfolder.
    Disabled,
}

impl StartupStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Enabled => "Enabled",
            Self::Disabled => "Disabled",
        }
    }
    pub fn is_enabled(self) -> bool {
        self == Self::Enabled
    }
}

/// Which login-persistence mechanism an entry came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StartupKind {
    /// Linux freedesktop `.desktop` autostart file.
    #[default]
    XdgDesktop,
    /// macOS launchd LaunchAgent `.plist`.
    LaunchAgent,
    /// Windows Startup-folder file (shortcut, executable, …).
    WindowsStartupFolder,
}

impl StartupKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::XdgDesktop => "XDG autostart",
            Self::LaunchAgent => "LaunchAgent",
            Self::WindowsStartupFolder => "Windows Startup folder",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupEntry {
    /// File name (`foo.desktop`); the shadowing key.
    pub id: String,
    pub name: String,
    pub comment: String,
    /// `Exec=` as written (field codes like `%U` kept verbatim).
    pub exec: String,
    pub icon: String,
    /// The winning file's path.
    pub path: PathBuf,
    pub source: StartupSource,
    pub kind: StartupKind,
    pub status: StartupStatus,
    /// True when a user file shadows a system file of the same
    /// name (the usual result of disabling a system entry here).
    /// For LaunchAgents: a user agent whose label also exists in
    /// a system directory (both are listed; launchd duplicate-
    /// label resolution is not claimed).
    pub overrides_system: bool,
    /// `OnlyShowIn=` desktops, empty when unrestricted.
    pub only_show_in: Vec<String>,
    /// `NotShowIn=` desktops, empty when unrestricted.
    pub not_show_in: Vec<String>,
}

impl StartupEntry {
    /// One-line restriction note, when the entry only applies to
    /// (or never to) named desktops.
    /// Whether Enable/Disable can act on this entry: XDG entries
    /// always (via the user override); LaunchAgents and Windows
    /// Startup files only when they are the user's own.
    pub fn can_toggle(&self) -> bool {
        match self.kind {
            StartupKind::XdgDesktop => true,
            StartupKind::LaunchAgent | StartupKind::WindowsStartupFolder => {
                self.source == StartupSource::User
            }
        }
    }

    pub fn restriction_label(&self) -> Option<String> {
        if !self.only_show_in.is_empty() {
            Some(format!("only on {}", self.only_show_in.join(", ")))
        } else if !self.not_show_in.is_empty() {
            Some(format!("not on {}", self.not_show_in.join(", ")))
        } else {
            None
        }
    }
}

/// One scan of the autostart directories.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartupScan {
    pub entries: Vec<StartupEntry>,
    pub kind: StartupKind,
    /// Directory enable/disable writes overrides into.
    pub user_dir: PathBuf,
    pub system_dirs: Vec<PathBuf>,
    /// False when the platform has no backend (or its folders
    /// cannot be located): entries empty, `note` says why.
    /// When supported, `note`
    /// may still carry a caveat (e.g. skipped binary plists).
    pub supported: bool,
    pub note: Option<String>,
}

impl StartupScan {
    pub fn enabled_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.status.is_enabled())
            .count()
    }

    pub fn summary_label(&self) -> String {
        if !self.supported {
            return self
                .note
                .clone()
                .unwrap_or_else(|| "Startup apps are not available on this platform".into());
        }
        let base = format!(
            "{} startup apps · {} enabled",
            self.entries.len(),
            self.enabled_count()
        );
        match &self.note {
            Some(note) => format!("{base} · {note}"),
            None => base,
        }
    }

    /// Why the list is empty, for the UI — never a bare blank.
    pub fn empty_message(&self) -> String {
        if !self.supported {
            return self.summary_label();
        }
        let mut dirs = vec![self.user_dir.display().to_string()];
        dirs.extend(self.system_dirs.iter().map(|d| d.display().to_string()));
        match self.kind {
            StartupKind::XdgDesktop => format!(
                "No autostart entries found in {}. Apps that start at login put a .desktop file there.",
                dirs.join(" or ")
            ),
            StartupKind::LaunchAgent => format!(
                "No LaunchAgents found in {}. Apps that start at login put a .plist there.                  LaunchDaemons and Login Items are not shown.",
                dirs.join(" or ")
            ),
            StartupKind::WindowsStartupFolder => format!(
                "No Startup folder entries found in {}. Apps that start at login put a shortcut or program there. Registry Run keys are not shown.",
                dirs.join(" or ")
            ),
        }
    }
}

/// The fields of one `.desktop` file this tab needs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedDesktop {
    pub name: String,
    pub comment: String,
    pub exec: String,
    pub icon: String,
    pub hidden: bool,
    pub gnome_autostart_enabled: Option<bool>,
    pub only_show_in: Vec<String>,
    pub not_show_in: Vec<String>,
}

/// Unescape a desktop-entry string value (`\s \n \t \r \\`).
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn parse_list(value: &str) -> Vec<String> {
    // Bounded during collection, not after: a hostile value
    // of `a;a;a;…` must not materialise 100k items first.
    value
        .split(';')
        .map(|s| unescape(s.trim()))
        .filter(|s| !s.is_empty())
        .take(64)
        .map(|s| crate::bounded::truncate_chars(&s, crate::bounded::MAX_NAME_CHARS))
        .collect()
}

/// Parse the `[Desktop Entry]` group of a `.desktop` file.
/// Returns `None` when there is no such group, when `Type=` is
/// present and not `Application` (links/directories never
/// autostart), or when neither `Name=` nor `Exec=` is present
/// (nothing identifiable to show). Localized keys (`Name[de]=`)
/// are ignored; the unlocalized value is what every desktop
/// falls back to. Later duplicate keys win, matching how
/// desktop parsers read the file.
pub fn parse_desktop_entry(text: &str) -> Option<ParsedDesktop> {
    let mut parsed = ParsedDesktop::default();
    let mut in_group = false;
    let mut saw_group = false;
    let mut type_ok = true;
    for raw in text.lines().take(8_192) {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_group = line == "[Desktop Entry]";
            saw_group |= in_group;
            continue;
        }
        if !in_group {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match key {
            "Type" => type_ok = value == "Application",
            "Name" => parsed.name = unescape(value),
            "Comment" => parsed.comment = unescape(value),
            "Exec" => parsed.exec = value.to_string(),
            "Icon" => parsed.icon = unescape(value),
            "Hidden" => parsed.hidden = parse_bool(value).unwrap_or(false),
            "X-GNOME-Autostart-enabled" => {
                parsed.gnome_autostart_enabled = parse_bool(value);
            }
            "OnlyShowIn" => parsed.only_show_in = parse_list(value),
            "NotShowIn" => parsed.not_show_in = parse_list(value),
            _ => {}
        }
    }
    if !saw_group || !type_ok || (parsed.name.is_empty() && parsed.exec.is_empty()) {
        return None;
    }
    // Field bounds: the file is size-capped, but one field
    // could still be the whole 256 KiB. Exec is redacted as
    // well as truncated — it is a command line, and this
    // parsed form feeds display and the agent surface. (The
    // toggle rewrite re-reads the file itself, so redaction
    // here cannot corrupt a written override.)
    parsed.name = crate::bounded::truncate_chars(&parsed.name, crate::bounded::MAX_NAME_CHARS);
    parsed.comment =
        crate::bounded::truncate_chars(&parsed.comment, crate::bounded::MAX_NAME_CHARS);
    parsed.icon = crate::bounded::truncate_chars(&parsed.icon, crate::bounded::MAX_NAME_CHARS);
    parsed.exec = crate::bounded::truncate_chars(
        &crate::bounded::redact_cmdline(&parsed.exec),
        crate::bounded::MAX_CMDLINE_CHARS,
    );
    parsed.only_show_in.truncate(64);
    parsed.not_show_in.truncate(64);
    Some(parsed)
}

/// Set `key=value` inside the `[Desktop Entry]` group, preserving
/// every other line byte-for-byte. An existing key line in the
/// group is replaced (first occurrence; later duplicates in the
/// group are dropped so the value read back is unambiguous);
/// otherwise the key is inserted right after the group header.
/// A file with no `[Desktop Entry]` group gets one prepended.
pub fn set_desktop_key(text: &str, key: &str, value: &str) -> String {
    let new_line = format!("{key}={value}");
    // First pass: does the group already carry the key? If not,
    // the new line goes right after the group header so a human
    // opening the override sees the state change first.
    let mut in_group = false;
    let mut key_exists = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_group = line == "[Desktop Entry]";
            continue;
        }
        if in_group {
            if let Some((k, _)) = line.split_once('=') {
                key_exists |= k.trim() == key;
            }
        }
    }
    let mut out: Vec<String> = Vec::new();
    let mut in_group = false;
    let mut saw_group = false;
    let mut written = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_group = line == "[Desktop Entry]";
            saw_group |= in_group;
            out.push(raw.to_string());
            if in_group && !key_exists && !written {
                out.push(new_line.clone());
                written = true;
            }
            continue;
        }
        if in_group {
            if let Some((k, _)) = line.split_once('=') {
                if k.trim() == key {
                    if !written {
                        out.push(new_line.clone());
                        written = true;
                    }
                    continue; // drop duplicates of the key we set
                }
            }
        }
        out.push(raw.to_string());
    }
    if !saw_group {
        let mut head = vec!["[Desktop Entry]".to_string(), new_line];
        head.extend(out);
        out = head;
    }
    let mut joined = out.join("\n");
    joined.push('\n');
    joined
}

/// Autostart directories from an environment lookup, so tests
/// inject values instead of mutating the process environment.
/// Returns `(user_dir, system_dirs)`; relative XDG values are
/// ignored per the basedir spec (they must be absolute).
pub fn autostart_dirs_from_env(get: impl Fn(&str) -> Option<String>) -> (PathBuf, Vec<PathBuf>) {
    let absolute = |v: Option<String>| v.map(PathBuf::from).filter(|p| p.is_absolute());
    let config_home = absolute(get("XDG_CONFIG_HOME")).or_else(|| {
        get("HOME")
            .filter(|h| !h.is_empty())
            .map(|h| PathBuf::from(h).join(".config"))
    });
    let user_dir = config_home
        .unwrap_or_else(|| PathBuf::from(".config"))
        .join("autostart");
    let system_dirs = match get("XDG_CONFIG_DIRS") {
        Some(dirs) if !dirs.trim().is_empty() => dirs
            .split(':')
            .take(32)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .map(|p| p.join("autostart"))
            .collect(),
        _ => vec![PathBuf::from("/etc/xdg/autostart")],
    };
    (user_dir, system_dirs)
}

/// Scan bounds: a hostile or corrupted autostart directory
/// (planted files, a bind-mount loop, a sync folder gone wrong)
/// must not make the Startup tab materialise unbounded entries
/// or file contents. Real autostart folders hold tens of files;
/// these caps are generous headroom, and hitting one is
/// reported in the scan note, never silent.
pub const MAX_STARTUP_ENTRIES_PER_DIR: usize = 1024;
/// Directory items examined per folder before giving up, so a
/// folder with millions of non-entry files cannot stall a scan.
pub const MAX_STARTUP_DIR_ITEMS: usize = 8192;
/// Largest `.desktop` file read (real ones are a few KiB).
pub const MAX_DESKTOP_BYTES: u64 = 256 * 1024;
/// Largest LaunchAgent plist read (real ones are a few KiB).
pub const MAX_PLIST_BYTES: u64 = 1024 * 1024;

/// Read at most `cap` bytes of a regular file. Non-regular
/// files (FIFOs, devices, sockets — opening one could block
/// forever) are refused before opening; the `take(cap + 1)`
/// bound holds even if the file grows after the metadata
/// check, and oversize is an error, never a silent truncation
/// that a later rewrite would bake in.
fn read_bounded_bytes(path: &Path, cap: u64) -> Result<Vec<u8>, String> {
    // Race-safe capped read (crate::bounded): O_NONBLOCK +
    // fstat on the opened handle, so a FIFO/device swapped
    // in after the directory scan cannot block or be
    // materialised, and oversize is an error, never a silent
    // truncation a later rewrite would bake in.
    crate::bounded::read_capped(path, cap)
}

fn read_bounded_text(path: &Path, cap: u64) -> Result<String, String> {
    let bytes = read_bounded_bytes(path, cap)?;
    String::from_utf8(bytes).map_err(|_| format!("{} is not valid UTF-8 text", path.display()))
}

/// Canonical parent of `path` must be one of `expected`
/// (canonicalised the same way, so symlinked config/home
/// directories still match). Used before toggle writes: an
/// entry whose path was tampered with to point outside the
/// scanned startup folders is refused, not edited/moved.
fn canonical_parent_in(path: &Path, expected: &[&Path]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("no parent directory for {}", path.display()))?;
    let parent = parent
        .canonicalize()
        .map_err(|e| format!("cannot resolve {}: {e}", parent.display()))?;
    for dir in expected {
        if let Ok(dir) = dir.canonicalize() {
            if parent == dir {
                return Ok(());
            }
        }
    }
    Err(format!(
        "{} is not in an expected startup folder; refusing to modify it",
        path.display()
    ))
}

fn read_dir_entries(dir: &Path, source: StartupSource) -> (Vec<StartupEntry>, bool) {
    let mut entries = Vec::new();
    let mut truncated = false;
    let Ok(read) = std::fs::read_dir(dir) else {
        return (entries, truncated);
    };
    for (examined, item) in read.flatten().enumerate() {
        if examined >= MAX_STARTUP_DIR_ITEMS || entries.len() >= MAX_STARTUP_ENTRIES_PER_DIR {
            truncated = true;
            break;
        }
        let path = item.path();
        if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
            continue;
        }
        let Some(id) = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        // Bounded: an oversized/non-regular .desktop file is
        // skipped, never materialised whole.
        let Ok(text) = read_bounded_text(&path, MAX_DESKTOP_BYTES) else {
            continue;
        };
        let Some(parsed) = parse_desktop_entry(&text) else {
            continue;
        };
        let disabled = parsed.hidden || parsed.gnome_autostart_enabled == Some(false);
        entries.push(StartupEntry {
            name: if parsed.name.is_empty() {
                id.trim_end_matches(".desktop").to_string()
            } else {
                parsed.name
            },
            id,
            comment: parsed.comment,
            exec: parsed.exec,
            icon: parsed.icon,
            path,
            source,
            kind: StartupKind::XdgDesktop,
            status: if disabled {
                StartupStatus::Disabled
            } else {
                StartupStatus::Enabled
            },
            overrides_system: false,
            only_show_in: parsed.only_show_in,
            not_show_in: parsed.not_show_in,
        });
    }
    (entries, truncated)
}

/// Scan explicit directories (the testable core): system dirs in
/// order (earlier wins among themselves, per the basedir spec),
/// then the user dir shadowing any same-named system entry.
/// Sorted by name, case-insensitively, then id.
pub fn scan_startup_in(user_dir: &Path, system_dirs: &[PathBuf]) -> StartupScan {
    let mut by_id: std::collections::HashMap<String, StartupEntry> =
        std::collections::HashMap::new();
    // Later system dirs have lower precedence: insert in reverse
    // so the first-listed directory's entry is the one kept.
    let mut truncated = false;
    for dir in system_dirs.iter().rev() {
        let (found, cut) = read_dir_entries(dir, StartupSource::System);
        truncated |= cut;
        for entry in found {
            by_id.insert(entry.id.clone(), entry);
        }
    }
    let (user_entries, cut) = read_dir_entries(user_dir, StartupSource::User);
    truncated |= cut;
    for mut entry in user_entries {
        entry.overrides_system = by_id.contains_key(&entry.id);
        by_id.insert(entry.id.clone(), entry);
    }
    let mut entries: Vec<StartupEntry> = by_id.into_values().collect();
    entries.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    StartupScan {
        entries,
        kind: StartupKind::XdgDesktop,
        user_dir: user_dir.to_path_buf(),
        system_dirs: system_dirs.to_vec(),
        supported: true,
        note: truncated.then(|| {
            format!(
                "scan truncated at {MAX_STARTUP_ENTRIES_PER_DIR} entries per folder                  (oversized .desktop files are skipped)"
            )
        }),
    }
}

/// Scan this machine's startup entries. Linux reads XDG
/// autostart, macOS reads LaunchAgents, Windows reads the
/// Startup folders; elsewhere there is no backend yet and the
/// scan says so instead of pretending nothing starts.
pub fn scan_startup() -> StartupScan {
    #[cfg(target_os = "linux")]
    {
        let (user_dir, system_dirs) = autostart_dirs_from_env(|k| std::env::var(k).ok());
        scan_startup_in(&user_dir, &system_dirs)
    }
    #[cfg(target_os = "macos")]
    {
        match launch_agent_dirs_from_env(std::env::var("HOME").ok().as_deref()) {
            Some((user_dir, system_dirs)) => scan_launch_agents_in(&user_dir, &system_dirs),
            None => StartupScan {
                kind: StartupKind::LaunchAgent,
                supported: false,
                note: Some(
                    "HOME is not set, so the LaunchAgents folders cannot be located.".into(),
                ),
                ..Default::default()
            },
        }
    }
    #[cfg(target_os = "windows")]
    {
        let (user_dir, common_dir) = windows_startup_dirs_from_env(|k| std::env::var(k).ok());
        if user_dir.as_os_str().is_empty() && common_dir.as_os_str().is_empty() {
            StartupScan {
                kind: StartupKind::WindowsStartupFolder,
                supported: false,
                note: Some(
                    "APPDATA and ProgramData are not set, so the Windows \
                     Startup folders cannot be located."
                        .into(),
                ),
                ..Default::default()
            }
        } else {
            scan_windows_startup_dirs(&user_dir, &common_dir)
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        StartupScan {
            supported: false,
            note: Some(
                "Startup apps are not available on this platform yet \
                 (Linux XDG autostart, macOS LaunchAgents and the \
                 Windows Startup folders are supported)."
                    .into(),
            ),
            ..Default::default()
        }
    }
}

/// One value from an XML property list. Only the shapes a
/// LaunchAgent uses are modelled; `data`/`date` keep their raw
/// text so nothing is silently reinterpreted.
#[derive(Clone, Debug, PartialEq)]
pub enum PlistValue {
    String(String),
    Bool(bool),
    Integer(i64),
    Real(f64),
    Array(Vec<PlistValue>),
    Dict(Vec<(String, PlistValue)>),
    Other(String),
}

impl PlistValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[PlistValue]> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }
}

/// Look up `key` in a parsed plist dict. Later duplicate keys
/// win, matching how the desktop-entry parser above reads.
pub fn plist_get<'a>(dict: &'a [(String, PlistValue)], key: &str) -> Option<&'a PlistValue> {
    dict.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Decode XML entities in plist text (`&amp;` etc. and numeric
/// character references). Unknown entities are kept verbatim
/// rather than failing the whole file.
fn decode_xml_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(end) = tail.find(';').filter(|e| *e <= 12) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Minimal strict XML-plist parser: enough for launchd plists,
/// with depth/element caps so a hostile or corrupt file fails
/// closed (`None`) instead of looping or ballooning. Binary
/// plists (`bplist00`) are not parsed here; callers count them
/// as skipped.
struct PlistParser<'a> {
    text: &'a str,
    pos: usize,
    elements: usize,
}

impl<'a> PlistParser<'a> {
    const MAX_DEPTH: usize = 32;
    const MAX_ELEMENTS: usize = 10_000;

    fn rest(&self) -> &'a str {
        &self.text[self.pos..]
    }

    /// Skip whitespace, comments, processing instructions and
    /// the DOCTYPE (whose internal subset may contain `>`).
    fn skip_misc(&mut self) -> Option<()> {
        loop {
            let rest = self.rest();
            let trimmed = rest.trim_start();
            self.pos += rest.len() - trimmed.len();
            let rest = self.rest();
            if let Some(tail) = rest.strip_prefix("<!--") {
                self.pos += rest.len() - tail.len() + tail.find("-->")? + 3;
            } else if let Some(tail) = rest.strip_prefix("<?") {
                self.pos += rest.len() - tail.len() + tail.find("?>")? + 2;
            } else if rest.starts_with("<!DOCTYPE") {
                // Scan to the closing '>' outside any [ ] subset.
                let mut depth = 0i32;
                let mut end = None;
                for (i, c) in rest.char_indices() {
                    match c {
                        '[' => depth += 1,
                        ']' => depth -= 1,
                        '>' if depth <= 0 => {
                            end = Some(i + 1);
                            break;
                        }
                        _ => {}
                    }
                }
                self.pos += end?;
            } else {
                return Some(());
            }
        }
    }

    /// Read one tag: returns (name, is_close, is_self_closing).
    fn tag(&mut self) -> Option<(&'a str, bool, bool)> {
        let rest = self.rest();
        if !rest.starts_with('<') {
            return None;
        }
        let end = rest.find('>')?;
        let inner = &rest[1..end];
        self.pos += end + 1;
        let (inner, close) = match inner.strip_prefix('/') {
            Some(t) => (t, true),
            None => (inner, false),
        };
        let (inner, self_closing) = match inner.strip_suffix('/') {
            Some(t) => (t, true),
            None => (inner, false),
        };
        let name = inner.split_whitespace().next()?;
        if name.is_empty() || name.starts_with('!') || name.starts_with('?') {
            return None;
        }
        Some((name, close, self_closing))
    }

    /// Text up to the matching close tag of a scalar element,
    /// with CDATA sections unwrapped and entities decoded.
    fn scalar_text(&mut self, name: &str) -> Option<String> {
        let close = format!("</{name}>");
        let mut out = String::new();
        loop {
            let rest = self.rest();
            if let Some(tail) = rest.strip_prefix("<![CDATA[") {
                let end = tail.find("]]>")?;
                out.push_str(&tail[..end]);
                self.pos += rest.len() - tail.len() + end + 3;
            } else if rest.starts_with(&close) {
                self.pos += close.len();
                return Some(decode_xml_entities(&out));
            } else {
                let lt = rest.find('<')?;
                out.push_str(&rest[..lt]);
                self.pos += lt;
                if !self.rest().starts_with("<![CDATA[") && !self.rest().starts_with(&close) {
                    return None; // nested tag inside a scalar
                }
            }
        }
    }

    fn value(&mut self, depth: usize) -> Option<PlistValue> {
        if depth > Self::MAX_DEPTH {
            return None;
        }
        self.elements += 1;
        if self.elements > Self::MAX_ELEMENTS {
            return None;
        }
        self.skip_misc()?;
        let (name, close, self_closing) = self.tag()?;
        if close {
            return None;
        }
        match name {
            "dict" => {
                let mut pairs = Vec::new();
                if self_closing {
                    return Some(PlistValue::Dict(pairs));
                }
                loop {
                    self.skip_misc()?;
                    if self.rest().starts_with("</dict>") {
                        self.pos += "</dict>".len();
                        return Some(PlistValue::Dict(pairs));
                    }
                    let (kname, kclose, kself) = self.tag()?;
                    if kname != "key" || kclose {
                        return None;
                    }
                    let key = if kself {
                        String::new()
                    } else {
                        self.scalar_text("key")?
                    };
                    let val = self.value(depth + 1)?;
                    pairs.push((key, val));
                }
            }
            "array" => {
                let mut items = Vec::new();
                if self_closing {
                    return Some(PlistValue::Array(items));
                }
                loop {
                    self.skip_misc()?;
                    if self.rest().starts_with("</array>") {
                        self.pos += "</array>".len();
                        return Some(PlistValue::Array(items));
                    }
                    items.push(self.value(depth + 1)?);
                }
            }
            "string" => Some(PlistValue::String(if self_closing {
                String::new()
            } else {
                self.scalar_text("string")?
            })),
            "true" | "false" => {
                if !self_closing {
                    // Tolerate <true></true> spelling.
                    let _ = self.scalar_text(name)?;
                }
                Some(PlistValue::Bool(name == "true"))
            }
            "integer" => {
                let t = if self_closing {
                    String::new()
                } else {
                    self.scalar_text("integer")?
                };
                Some(PlistValue::Integer(t.trim().parse().ok()?))
            }
            "real" => {
                let t = if self_closing {
                    String::new()
                } else {
                    self.scalar_text("real")?
                };
                Some(PlistValue::Real(t.trim().parse().ok()?))
            }
            "data" | "date" => Some(PlistValue::Other(if self_closing {
                String::new()
            } else {
                self.scalar_text(name)?.trim().to_string()
            })),
            _ => None,
        }
    }
}

/// Parse an XML plist whose root is a dict (every LaunchAgent).
/// `None` on anything malformed, a non-dict root, or trailing
/// content after `</plist>`.
pub fn parse_plist_dict(text: &str) -> Option<Vec<(String, PlistValue)>> {
    let mut parser = PlistParser {
        text,
        pos: 0,
        elements: 0,
    };
    parser.skip_misc()?;
    let (name, close, self_closing) = parser.tag()?;
    if name != "plist" || close || self_closing {
        return None;
    }
    let root = parser.value(0)?;
    parser.skip_misc()?;
    if !parser.rest().starts_with("</plist>") {
        return None;
    }
    parser.pos += "</plist>".len();
    parser.skip_misc()?;
    if !parser.rest().trim().is_empty() {
        return None;
    }
    match root {
        PlistValue::Dict(pairs) => Some(pairs),
        _ => None,
    }
}

/// The fields of one LaunchAgent plist this tab needs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedLaunchAgent {
    pub label: String,
    /// ProgramArguments joined for display (arguments containing
    /// whitespace are double-quoted), or `Program` as written.
    pub exec: String,
    pub disabled: bool,
    pub run_at_load: bool,
    /// Human trigger summary, e.g. "runs at login · kept alive";
    /// "on demand — does not run at login" when nothing starts
    /// the job by itself.
    pub comment: String,
}

fn format_interval(seconds: i64) -> String {
    if seconds > 0 && seconds % 3600 == 0 {
        format!("every {}h", seconds / 3600)
    } else if seconds > 0 && seconds % 60 == 0 {
        format!("every {}m", seconds / 60)
    } else {
        format!("every {seconds}s")
    }
}

fn quote_arg(arg: &str) -> String {
    if arg.is_empty() || arg.chars().any(|c| c.is_whitespace() || c == '"') {
        format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        arg.to_string()
    }
}

/// Parse one LaunchAgent plist. `None` when the plist is
/// malformed or carries no `Label` (launchd requires one;
/// without it there is nothing identifiable to show).
pub fn parse_launch_agent(text: &str) -> Option<ParsedLaunchAgent> {
    let dict = parse_plist_dict(text)?;
    let get = |k: &str| plist_get(&dict, k);
    let label = get("Label")?.as_str()?.trim().to_string();
    if label.is_empty() {
        return None;
    }
    let exec = match get("ProgramArguments").and_then(|v| v.as_array()) {
        Some(args) if !args.is_empty() => args
            .iter()
            .take(crate::bounded::MAX_ARGS)
            .filter_map(|a| a.as_str())
            .map(|a| {
                quote_arg(&crate::bounded::truncate_chars(
                    a,
                    crate::bounded::MAX_ARG_CHARS,
                ))
            })
            .collect::<Vec<_>>()
            .join(" "),
        _ => get("Program")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
    };
    let run_at_load = get("RunAtLoad").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut triggers: Vec<String> = Vec::new();
    if run_at_load {
        triggers.push("runs at login".into());
    }
    match get("KeepAlive") {
        Some(PlistValue::Bool(true)) => triggers.push("kept alive".into()),
        Some(PlistValue::Dict(_)) => triggers.push("kept alive (conditional)".into()),
        _ => {}
    }
    if let Some(PlistValue::Integer(n)) = get("StartInterval") {
        triggers.push(format_interval(*n));
    }
    if get("StartCalendarInterval").is_some() {
        triggers.push("on a calendar schedule".into());
    }
    if get("WatchPaths").is_some() {
        triggers.push("watches paths".into());
    }
    if get("QueueDirectories").is_some() {
        triggers.push("watches a folder queue".into());
    }
    if get("StartOnMount").and_then(|v| v.as_bool()) == Some(true) {
        triggers.push("when a volume mounts".into());
    }
    match get("LimitLoadToSessionType") {
        Some(PlistValue::String(s)) => triggers.push(format!(
            "session: {}",
            crate::bounded::truncate_chars(s, crate::bounded::MAX_NAME_CHARS)
        )),
        Some(PlistValue::Array(items)) => {
            let names: Vec<String> = items
                .iter()
                .take(16)
                .filter_map(|i| i.as_str())
                .map(|n| crate::bounded::truncate_chars(n, crate::bounded::MAX_NAME_CHARS))
                .collect();
            if !names.is_empty() {
                triggers.push(format!("sessions: {}", names.join(", ")));
            }
        }
        _ => {}
    }
    let comment = if triggers.is_empty() {
        "on demand — does not run at login".to_string()
    } else {
        triggers.join(" · ")
    };
    // Same field bounds as the desktop parser: the plist is
    // size-capped, but one field could still be most of it,
    // and exec is a command line — redact before display,
    // search or the agent surface. (The toggle rewrite
    // re-reads the file itself, so this cannot corrupt it.)
    Some(ParsedLaunchAgent {
        label: crate::bounded::truncate_chars(&label, crate::bounded::MAX_NAME_CHARS),
        exec: crate::bounded::truncate_chars(
            &crate::bounded::redact_cmdline(&exec),
            crate::bounded::MAX_CMDLINE_CHARS,
        ),
        disabled: get("Disabled").and_then(|v| v.as_bool()).unwrap_or(false),
        run_at_load,
        comment: crate::bounded::truncate_chars(&comment, crate::bounded::MAX_NAME_CHARS),
    })
}

/// LaunchAgents directories for a home directory:
/// `(user_dir, system_dirs)`. `None` without a usable HOME.
pub fn launch_agent_dirs_from_env(home: Option<&str>) -> Option<(PathBuf, Vec<PathBuf>)> {
    let home = home.filter(|h| !h.trim().is_empty())?;
    Some((
        PathBuf::from(home).join("Library/LaunchAgents"),
        vec![
            PathBuf::from("/Library/LaunchAgents"),
            PathBuf::from("/System/Library/LaunchAgents"),
        ],
    ))
}

/// Scan explicit LaunchAgents directories (the testable core).
/// Unlike XDG there is no shadowing rule to apply: a user agent
/// and a system agent with the same label are both listed (the
/// user one flagged), because which one launchd honours is not
/// something this tab can claim. Binary or malformed plists are
/// counted in the scan note, never silently dropped.
pub fn scan_launch_agents_in(user_dir: &Path, system_dirs: &[PathBuf]) -> StartupScan {
    let mut entries: Vec<StartupEntry> = Vec::new();
    let mut skipped = 0usize;
    let mut truncated = false;
    let mut read_dir = |dir: &Path, source: StartupSource, entries: &mut Vec<StartupEntry>| {
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        let mut in_dir = 0usize;
        for (examined, item) in read.flatten().enumerate() {
            if examined >= MAX_STARTUP_DIR_ITEMS || in_dir >= MAX_STARTUP_ENTRIES_PER_DIR {
                truncated = true;
                break;
            }
            let path = item.path();
            if path.extension().and_then(|e| e.to_str()) != Some("plist") {
                continue;
            }
            // Bounded read: a LaunchAgent plist is small; a huge
            // (or non-regular) file is not one, whatever its name
            // says, and is never materialised whole.
            let Ok(bytes) = read_bounded_bytes(&path, MAX_PLIST_BYTES) else {
                skipped += 1;
                continue;
            };
            if bytes.starts_with(b"bplist00") {
                skipped += 1;
                continue;
            }
            in_dir += 1;
            let Some(parsed) = std::str::from_utf8(&bytes)
                .ok()
                .and_then(parse_launch_agent)
            else {
                skipped += 1;
                continue;
            };
            entries.push(StartupEntry {
                // Path is the unique key: labels can repeat across
                // directories and both copies stay listed.
                id: path.display().to_string(),
                name: parsed.label,
                comment: parsed.comment,
                exec: parsed.exec,
                icon: String::new(),
                path,
                source,
                kind: StartupKind::LaunchAgent,
                status: if parsed.disabled {
                    StartupStatus::Disabled
                } else {
                    StartupStatus::Enabled
                },
                overrides_system: false,
                only_show_in: Vec::new(),
                not_show_in: Vec::new(),
            });
        }
    };
    for dir in system_dirs {
        read_dir(dir, StartupSource::System, &mut entries);
    }
    let system_labels: std::collections::HashSet<String> =
        entries.iter().map(|e| e.name.clone()).collect();
    let before = entries.len();
    read_dir(user_dir, StartupSource::User, &mut entries);
    for entry in &mut entries[before..] {
        entry.overrides_system = system_labels.contains(&entry.name);
    }
    entries.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    StartupScan {
        entries,
        kind: StartupKind::LaunchAgent,
        user_dir: user_dir.to_path_buf(),
        system_dirs: system_dirs.to_vec(),
        supported: true,
        note: {
            let mut parts: Vec<String> = Vec::new();
            if skipped > 0 {
                parts.push(format!(
                    "{skipped} plist{} skipped (binary, oversized or unreadable)",
                    if skipped == 1 { "" } else { "s" }
                ));
            }
            if truncated {
                parts.push(format!(
                    "scan truncated at {MAX_STARTUP_ENTRIES_PER_DIR} entries per folder"
                ));
            }
            (!parts.is_empty()).then(|| parts.join("; "))
        },
    }
}

/// Windows Startup folders from an environment lookup, so tests
/// inject values instead of mutating the process environment.
/// Returns `(user_dir, common_dir)`:
/// `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup`
/// and the `%ProgramData%` equivalent. A missing/blank variable
/// yields an empty path for that scope (the scan then simply
/// finds nothing there); relative values are rejected the same
/// way, since a Startup folder is never relative to wherever
/// this process happens to run. Path segments are joined one by
/// one so the separators are the host's — this logic is tested
/// on Linux, where the same joins produce `/`-separated paths.
pub fn windows_startup_dirs_from_env(get: impl Fn(&str) -> Option<String>) -> (PathBuf, PathBuf) {
    let startup_under = |base: Option<String>| match base {
        Some(base) if !base.trim().is_empty() && Path::new(&base).is_absolute() => {
            PathBuf::from(base)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("Startup")
        }
        _ => PathBuf::new(),
    };
    (
        startup_under(get("APPDATA")),
        startup_under(get("ProgramData")),
    )
}

/// Names never listed from a Windows Startup folder: Explorer's
/// own bookkeeping (`desktop.ini`, thumbnail caches) and
/// dotfiles, which on Windows are hidden/system-ish by
/// convention rather than login programs someone placed there.
/// Compared case-insensitively, as Windows file names are.
fn is_skipped_windows_startup_name(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower.starts_with('.')
        || matches!(
            lower.as_str(),
            "desktop.ini" | "thumbs.db" | "ehthumbs.db" | "ehthumbs_vista.db"
        )
}

fn read_windows_startup_dir(
    dir: &Path,
    source: StartupSource,
    scope: &str,
    entries: &mut Vec<StartupEntry>,
) -> bool {
    let mut truncated = false;
    // Enabled files sit directly in the folder; disabled ones
    // are parked in its `Disabled` subfolder (this tab's
    // convention — see the module docs). Only that one
    // subfolder is looked into; other subfolders and their
    // contents are not startup entries.
    for (folder, status) in [
        (dir.to_path_buf(), StartupStatus::Enabled),
        (dir.join("Disabled"), StartupStatus::Disabled),
    ] {
        let Ok(read) = std::fs::read_dir(&folder) else {
            continue;
        };
        let mut in_folder = 0usize;
        for (examined, item) in read.flatten().enumerate() {
            if examined >= MAX_STARTUP_DIR_ITEMS || in_folder >= MAX_STARTUP_ENTRIES_PER_DIR {
                truncated = true;
                break;
            }
            let path = item.path();
            if !path.is_file() {
                continue;
            }
            in_folder += 1;
            let Some(file_name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            if is_skipped_windows_startup_name(&file_name) {
                continue;
            }
            let is_shortcut = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
            let name = path
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| file_name.clone());
            let name = crate::bounded::truncate_chars(&name, crate::bounded::MAX_NAME_CHARS);
            entries.push(StartupEntry {
                // Scope + state + file name: the same file name
                // can exist enabled and disabled, and in both
                // scopes, and every copy stays listed.
                id: format!(
                    "{scope}:{}:{file_name}",
                    if status.is_enabled() {
                        "enabled"
                    } else {
                        "disabled"
                    }
                ),
                name,
                comment: if is_shortcut {
                    "Shortcut (.lnk) — target not resolved".into()
                } else {
                    format!(
                        "File in the {} Startup folder",
                        source.label().to_ascii_lowercase()
                    )
                },
                // The file itself, as written. A .lnk's binary
                // target is never parsed or guessed at.
                exec: crate::bounded::truncate_chars(
                    &path.display().to_string(),
                    crate::bounded::MAX_CMDLINE_CHARS,
                ),
                icon: String::new(),
                path,
                source,
                kind: StartupKind::WindowsStartupFolder,
                status,
                // Windows runs both scopes; neither shadows the
                // other, so this is never an override.
                overrides_system: false,
                only_show_in: Vec::new(),
                not_show_in: Vec::new(),
            });
        }
    }
    truncated
}

/// Scan explicit Windows Startup folders (the testable core):
/// the per-user folder and the common (all-users) folder, each
/// with its `Disabled` subfolder listed as disabled. Missing
/// folders scan as empty. Sorted by name, case-insensitively,
/// then id. The note carries the backend's limits so the UI
/// summary states them instead of implying full coverage.
pub fn scan_windows_startup_dirs(user_dir: &Path, common_dir: &Path) -> StartupScan {
    let mut entries = Vec::new();
    let truncated = read_windows_startup_dir(user_dir, StartupSource::User, "user", &mut entries)
        | read_windows_startup_dir(common_dir, StartupSource::Common, "common", &mut entries);
    entries.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    StartupScan {
        entries,
        kind: StartupKind::WindowsStartupFolder,
        user_dir: user_dir.to_path_buf(),
        system_dirs: if common_dir.as_os_str().is_empty() {
            Vec::new()
        } else {
            vec![common_dir.to_path_buf()]
        },
        supported: true,
        note: Some(if truncated {
            format!(
                "Startup folders only — registry Run keys and StartupApproved \
                 are not read, and .lnk targets are not resolved; \
                 scan truncated at {MAX_STARTUP_ENTRIES_PER_DIR} entries per folder"
            )
        } else {
            "Startup folders only — registry Run keys and StartupApproved \
             are not read, and .lnk targets are not resolved"
                .into()
        }),
    }
}

fn set_windows_startup_enabled(
    entry: &StartupEntry,
    enabled: bool,
    user_dir: &Path,
) -> Result<String, String> {
    if entry.source != StartupSource::User {
        return Err(format!(
            "{} is in the common (all-users) Startup folder ({}); moving it \
             would change what starts for every user and needs administrator \
             rights, so it stays read-only here.",
            entry.name,
            entry.path.display()
        ));
    }
    // Path traversal guard, as for XDG ids: only a plain file
    // name from a directory listing may be moved.
    let Some(file_name) = entry
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
    else {
        return Err(format!(
            "refusing startup entry with no file name: {}",
            entry.path.display()
        ));
    };
    if file_name.contains('/')
        || file_name.contains('\\')
        || is_skipped_windows_startup_name(&file_name)
        || !entry.id.starts_with("user:")
        || !entry.id.ends_with(&format!(":{file_name}"))
    {
        return Err(format!("refusing suspicious startup id {:?}", entry.id));
    }
    if !entry.path.is_file() {
        return Err(format!(
            "{} no longer exists; refresh the list.",
            entry.path.display()
        ));
    }
    let parent = entry
        .path
        .parent()
        .ok_or_else(|| format!("no parent directory for {}", entry.path.display()))?;
    let in_disabled = parent
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("Disabled"));
    // The Startup root this entry belongs to, whichever side of
    // the Disabled subfolder it currently sits on.
    let root = if in_disabled {
        parent.parent().unwrap_or(parent)
    } else {
        parent
    };
    // Canonical compare (when both resolve) so a symlinked
    // Startup folder still matches, while a root elsewhere —
    // however it is spelled — is refused.
    let root_matches = if user_dir.as_os_str().is_empty() {
        true
    } else {
        match (root.canonicalize(), user_dir.canonicalize()) {
            (Ok(r), Ok(u)) => r == u,
            _ => root == user_dir,
        }
    };
    if !root_matches {
        return Err(format!(
            "{} is not in the user Startup folder ({}); refusing to move it.",
            entry.path.display(),
            user_dir.display()
        ));
    }
    let dest_dir = if enabled {
        root.to_path_buf()
    } else {
        root.join("Disabled")
    };
    let dest = dest_dir.join(&file_name);
    if dest == entry.path {
        return Ok(format!(
            "{} is already {}.",
            entry.name,
            if enabled { "enabled" } else { "disabled" }
        ));
    }
    // Never overwrite: an enabled and a disabled copy of the
    // same file name can both exist, and clobbering either
    // would destroy a program the user placed there.
    if dest.symlink_metadata().is_ok() {
        return Err(format!(
            "cannot {} {}: {} already exists, and moving would overwrite it. \
             Remove or rename one of the two files first.",
            if enabled { "enable" } else { "disable" },
            entry.name,
            dest.display()
        ));
    }
    // A planted symlink named `Disabled` must not redirect
    // the move outside the user Startup folder.
    if let Ok(meta) = dest_dir.symlink_metadata() {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to move {}: {} is a symlink, not a folder.",
                entry.name,
                dest_dir.display()
            ));
        }
    }
    std::fs::create_dir_all(&dest_dir)
        .map_err(|e| format!("cannot create {}: {e}", dest_dir.display()))?;
    // Re-check after creating the folder, immediately before
    // the rename (which would otherwise replace on Unix).
    if dest.symlink_metadata().is_ok() {
        return Err(format!(
            "cannot {} {}: {} already exists, and moving would overwrite it.",
            if enabled { "enable" } else { "disable" },
            entry.name,
            dest.display()
        ));
    }
    std::fs::rename(&entry.path, &dest).map_err(|e| {
        format!(
            "cannot move {} to {}: {e}",
            entry.path.display(),
            dest.display()
        )
    })?;
    Ok(format!(
        "{} {} — moved {} to {} (takes effect at next login; the Disabled \
         subfolder is this tab's convention, not a Windows setting).",
        entry.name,
        if enabled { "enabled" } else { "disabled" },
        entry.path.display(),
        dest.display()
    ))
}

/// Set the top-level `Disabled` key of a LaunchAgent plist,
/// preserving every other byte. An existing top-level key has
/// its `<true/>`/`<false/>` flipped (duplicate top-level keys
/// are removed so the value read back is unambiguous); a
/// missing key is inserted before the root `</dict>`. Refuses
/// text that does not parse as a LaunchAgent, and a `Disabled`
/// value that is not a boolean.
pub fn set_plist_disabled(text: &str, disabled: bool) -> Result<String, String> {
    if parse_launch_agent(text).is_none() {
        return Err("not a parseable LaunchAgent plist; refusing to edit it".into());
    }
    // The parsed view is authoritative for the value type: a
    // `Disabled` key spelled with entities/CDATA still counts,
    // and a non-boolean value is refused even if the byte
    // scanner below would not recognise the key spelling.
    if let Some(dict) = parse_plist_dict(text) {
        if let Some(v) = plist_get(&dict, "Disabled") {
            if v.as_bool().is_none() {
                return Err("the Disabled key does not hold a boolean; refusing to edit it".into());
            }
        }
    }
    let want = if disabled { "<true/>" } else { "<false/>" };
    // Locate top-level <key>Disabled</key> occurrences: dict
    // depth 1 (inside the root dict, not a nested one).
    // Comments, CDATA, processing instructions and the DOCTYPE
    // are skipped as units — a `<dict>` or `</dict>` spelled
    // inside one is text, not structure, and must not move the
    // depth or become the insertion point. Tags may carry
    // attributes (`<dict …>`), as the parser allows.
    let mut occurrences: Vec<(usize, usize)> = Vec::new(); // (key start, value end)
    let mut depth = 0i32;
    let mut root_close: Option<usize> = None;
    let mut pos = 0usize;
    while pos < text.len() {
        let Some(rel) = text[pos..].find('<') else {
            break;
        };
        let at = pos + rel;
        let rest = &text[at..];
        // Skip non-element markup as a unit.
        let skip_to = if rest.starts_with("<!--") {
            rest.find("-->").map(|e| at + e + 3)
        } else if rest.starts_with("<![CDATA[") {
            rest.find("]]>").map(|e| at + e + 3)
        } else if rest.starts_with("<?") {
            rest.find("?>").map(|e| at + e + 2)
        } else if rest.starts_with("<!DOCTYPE") {
            // Closing '>' outside any [ ] internal subset.
            let mut subset = 0i32;
            let mut end = None;
            for (i, c) in rest.char_indices() {
                match c {
                    '[' => subset += 1,
                    ']' => subset -= 1,
                    '>' if subset <= 0 => {
                        end = Some(at + i + 1);
                        break;
                    }
                    _ => {}
                }
            }
            end
        } else {
            None
        };
        if let Some(next) = skip_to {
            pos = next;
            continue;
        }
        let Some(end_rel) = rest.find('>') else {
            break;
        };
        let inner = &rest[1..end_rel];
        let (inner, close) = match inner.strip_prefix('/') {
            Some(t) => (t, true),
            None => (inner, false),
        };
        let self_closing = inner.trim_end().ends_with('/');
        let name = inner.split_whitespace().next().unwrap_or("");
        let name = name.strip_suffix('/').unwrap_or(name);
        match (name, close, self_closing) {
            ("dict", false, false) => depth += 1,
            ("dict", true, _) => {
                if depth == 1 && root_close.is_none() {
                    root_close = Some(at);
                }
                depth -= 1;
            }
            ("key", false, false) if depth == 1 && rest.starts_with("<key>Disabled</key>") => {
                let after = at + "<key>Disabled</key>".len();
                let tail = text[after..].trim_start();
                let value_start = text.len() - tail.len();
                let mut value_end = None;
                for spelling in ["<true/>", "<false/>", "<true></true>", "<false></false>"] {
                    if tail.starts_with(spelling) {
                        value_end = Some(value_start + spelling.len());
                        break;
                    }
                }
                let Some(value_end) = value_end else {
                    return Err(
                        "the Disabled key does not hold a boolean; refusing to edit it".into(),
                    );
                };
                occurrences.push((at, value_end));
            }
            _ => {}
        }
        pos = at + end_rel + 1;
    }
    if occurrences.is_empty() {
        // Insert before the root dict's own close tag (found
        // structurally above), never before a `</dict>`
        // spelled inside a trailing comment/CDATA.
        let Some(root_close) = root_close else {
            return Err("plist has no root </dict>; refusing to edit it".into());
        };
        let mut out = String::with_capacity(text.len() + 48);
        out.push_str(&text[..root_close]);
        out.push_str(&format!("\t<key>Disabled</key>\n\t{want}\n"));
        out.push_str(&text[root_close..]);
        return Ok(out);
    }
    // Rewrite back to front so earlier offsets stay valid:
    // first occurrence gets the new value, duplicates are cut.
    let mut out = text.to_string();
    for (i, (key_start, value_end)) in occurrences.iter().enumerate().rev() {
        if i == 0 {
            let key_end = key_start + "<key>Disabled</key>".len();
            let between = &text[key_end..*value_end];
            let ws_len = between.len() - between.trim_start().len();
            out.replace_range(
                *key_start..*value_end,
                &format!("<key>Disabled</key>{}{want}", &between[..ws_len]),
            );
        } else {
            out.replace_range(*key_start..*value_end, "");
        }
    }
    // Verify the edit landed as intended before reporting
    // success: a spelling the scanner could not rewrite must
    // be an honest error, not a claimed toggle.
    match parse_launch_agent(&out) {
        Some(p) if p.disabled == disabled => Ok(out),
        _ => Err("could not rewrite the Disabled key unambiguously; refusing to edit it".into()),
    }
}

/// Case-insensitive substring filter over name, comment, exec
/// and id — the same fields the tab shows.
pub fn filter_startup<'a>(entries: &'a [StartupEntry], query: &str) -> Vec<&'a StartupEntry> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return entries.iter().collect();
    }
    entries
        .iter()
        .filter(|e| {
            e.name.to_ascii_lowercase().contains(&q)
                || e.comment.to_ascii_lowercase().contains(&q)
                || e.exec.to_ascii_lowercase().contains(&q)
                || e.id.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

/// Atomically replace `path` with `text`: unique temp file in
/// the same directory created with `create_new` (a planted
/// symlink at a predictable temp name is never followed — the
/// name is unguessable and creation fails rather than opening
/// an existing file), fsync, rename over the destination
/// (rename replaces a destination symlink itself, never its
/// target), fsync the directory. Permissions: an existing
/// regular file's mode is preserved; a new file (or a replaced
/// symlink) is owner-only `0600` on Unix, since autostart
/// overrides/plists can carry sensitive Exec/environment data.
pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        // Bare file name: the temp file lives beside it in cwd.
        Some(_) => Path::new("."),
        None => return Err(format!("no parent directory for {}", path.display())),
    };
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    // Preserve an existing regular file's Unix mode; anything
    // else (new file, symlink, dangling link) gets 0600.
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        match path.symlink_metadata() {
            Ok(meta) if meta.file_type().is_file() => meta.permissions().mode() & 0o777,
            _ => 0o600,
        }
    };
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut last_err = String::new();
    for _ in 0..64 {
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp = dir.join(format!(
            ".{}.crabby-tmp-{}-{nanos}-{n}",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("entry"),
            std::process::id()
        ));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(mode);
        }
        let mut file = match opts.open(&tmp) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                last_err = e.to_string();
                continue;
            }
            Err(e) => return Err(format!("cannot create {}: {e}", tmp.display())),
        };
        // OpenOptions mode is masked by umask; set the exact
        // mode on the temp file so preserved permissions and
        // the 0600 default are what actually lands.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(e) = file.set_permissions(std::fs::Permissions::from_mode(mode)) {
                drop(file);
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("cannot set permissions on {}: {e}", tmp.display()));
            }
        }
        let written = file
            .write_all(text.as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("cannot write {}: {e}", tmp.display()));
        }
        return std::fs::rename(&tmp, path)
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                format!("cannot replace {}: {e}", path.display())
            })
            .and_then(|()| {
                // Durability of the rename itself (Unix; a
                // directory handle cannot be synced this way on
                // Windows, where rename is still atomic).
                #[cfg(unix)]
                {
                    if let Ok(dir_file) = std::fs::File::open(dir) {
                        let _ = dir_file.sync_all();
                    }
                }
                Ok(())
            });
    }
    Err(format!(
        "could not create a unique temp file in {}: {last_err}",
        dir.display()
    ))
}

fn set_launch_agent_enabled(
    entry: &StartupEntry,
    enabled: bool,
    user_dir: &Path,
) -> Result<String, String> {
    if entry.source != StartupSource::User {
        return Err(format!(
            "{} is a system LaunchAgent ({}); editing it needs administrator \
             rights, and copying it into your LaunchAgents folder would \
             duplicate its label, so it stays read-only here.",
            entry.name,
            entry.path.display()
        ));
    }
    // The entry must still live directly in the user's
    // LaunchAgents folder (canonicalised, so a symlinked home
    // still matches) and be a plain .plist file — a tampered
    // path outside the scanned folders is never edited.
    canonical_parent_in(&entry.path, &[user_dir])?;
    if entry.path.extension().and_then(|e| e.to_str()) != Some("plist") {
        return Err(format!(
            "refusing non-plist LaunchAgent path {}",
            entry.path.display()
        ));
    }
    if entry
        .path
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(format!(
            "{} is a symlink; refusing to rewrite it in place",
            entry.path.display()
        ));
    }
    let bytes = read_bounded_bytes(&entry.path, MAX_PLIST_BYTES)?;
    if bytes.starts_with(b"bplist00") {
        return Err(format!(
            "{} is a binary plist; it cannot be rewritten safely here.",
            entry.path.display()
        ));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        format!(
            "{} is not UTF-8 XML; refusing to edit it.",
            entry.path.display()
        )
    })?;
    let next = set_plist_disabled(text, !enabled)?;
    write_atomic(&entry.path, &next)?;
    Ok(format!(
        "{} {} — set Disabled={} in {} (takes effect at next login).",
        entry.name,
        if enabled { "enabled" } else { "disabled" },
        !enabled,
        entry.path.display()
    ))
}

/// Enable or disable one entry. XDG entries write the user
/// override — never edit a system file; the override starts
/// from the winning file's current contents (so Name/Exec/Icon
/// and any vendor keys survive) with `Hidden` (and the GNOME
/// key, when present in the file) flipped. LaunchAgents flip
/// the `Disabled` key in the user's own plist; system agents
/// refuse honestly. Windows Startup files move into or out of
/// the user folder's `Disabled` subfolder, never overwriting;
/// common-folder entries refuse honestly. Returns a human
/// summary of exactly what was written or moved where.
pub fn set_startup_enabled(
    entry: &StartupEntry,
    enabled: bool,
    user_dir: &Path,
) -> Result<String, String> {
    if entry.status.is_enabled() == enabled {
        return Ok(format!(
            "{} is already {}.",
            entry.name,
            entry.status.label().to_ascii_lowercase()
        ));
    }
    if entry.kind == StartupKind::LaunchAgent {
        return set_launch_agent_enabled(entry, enabled, user_dir);
    }
    if entry.kind == StartupKind::WindowsStartupFolder {
        return set_windows_startup_enabled(entry, enabled, user_dir);
    }
    // Path traversal guard: the id comes from a directory listing,
    // but refuse anything that is not a plain .desktop file name
    // before joining it onto the user dir.
    if entry.id.contains('/')
        || entry.id.contains('\\')
        || !entry.id.ends_with(".desktop")
        || entry.id.starts_with('.')
    {
        return Err(format!("refusing suspicious startup id {:?}", entry.id));
    }
    // The winning file's name must be the id being toggled,
    // and a user entry must still live directly in the user
    // autostart folder (canonicalised). A system entry's
    // directory is not known here, so for those the basename
    // match plus the bounded read are the guard; the write
    // itself only ever lands in `user_dir` under the plain id.
    if entry.path.file_name().and_then(|n| n.to_str()) != Some(entry.id.as_str()) {
        return Err(format!(
            "startup entry path {} does not match its id {:?}; refusing",
            entry.path.display(),
            entry.id
        ));
    }
    if entry.source == StartupSource::User {
        canonical_parent_in(&entry.path, &[user_dir])?;
    }
    let text = read_bounded_text(&entry.path, MAX_DESKTOP_BYTES)?;
    let mut next = set_desktop_key(&text, "Hidden", if enabled { "false" } else { "true" });
    if text.contains("X-GNOME-Autostart-enabled") {
        next = set_desktop_key(
            &next,
            "X-GNOME-Autostart-enabled",
            if enabled { "true" } else { "false" },
        );
    }
    let target = user_dir.join(&entry.id);
    // No-clobber: when the winning entry is a system file, a
    // regular file already sitting at the user-override path
    // is one the scan could not use (corrupt, oversized,
    // non-UTF-8, not a desktop entry) or one created since
    // the scan. Overwriting it would silently destroy it;
    // refuse and let the user move it aside. A symlink there
    // is replaced itself by the atomic rename (its target is
    // never written), and a user entry's own file is the
    // intended rewrite. Non-regular targets (FIFO, directory)
    // are never rename-replaced either.
    if let Ok(meta) = target.symlink_metadata() {
        let ft = meta.file_type();
        if !ft.is_file() && !ft.is_symlink() {
            return Err(format!(
                "not overwriting {}: it is not a regular file",
                target.display()
            ));
        }
        if ft.is_file() && entry.source != StartupSource::User {
            return Err(format!(
                "not overwriting {}: a user override already exists but was not \
                 readable as a startup entry (corrupt or oversized?); move it \
                 aside first",
                target.display()
            ));
        }
    }
    write_atomic(&target, &next)?;
    Ok(format!(
        "{} {} — wrote {} (takes effect at next login).",
        entry.name,
        if enabled { "enabled" } else { "disabled" },
        target.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("crabby-tm-startup-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, name: &str, text: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), text).unwrap();
    }

    const APP: &str = "[Desktop Entry]\nType=Application\nName=Sync Thing\n\
                       Comment=Keeps files in sync\nExec=sync-thing --daemon %U\n\
                       Icon=sync-thing\n";

    #[test]
    fn parses_desktop_entry_fields_and_escapes() {
        let p = parse_desktop_entry(
            "# comment\n[Desktop Entry]\nType=Application\n\
             Name[de]=Synchronisieren\nName=Sync\\sThing\n\
             Comment=Line\\none\nExec=sync --flag\nHidden=false\n\
             OnlyShowIn=GNOME;KDE;\n[X-Custom]\nName=Wrong Group\n",
        )
        .unwrap();
        assert_eq!(p.name, "Sync Thing");
        assert_eq!(p.comment, "Line\none");
        assert_eq!(p.exec, "sync --flag");
        assert!(!p.hidden);
        assert_eq!(p.only_show_in, vec!["GNOME", "KDE"]);
    }

    #[test]
    fn rejects_non_applications_and_empty_files() {
        assert!(
            parse_desktop_entry("[Desktop Entry]\nType=Link\nName=X\nURL=http://e\n").is_none()
        );
        assert!(parse_desktop_entry("[Other]\nName=X\nExec=y\n").is_none());
        assert!(parse_desktop_entry("[Desktop Entry]\nType=Application\n").is_none());
        assert!(parse_desktop_entry("").is_none());
        // Exec alone is identifiable enough (name falls back to id).
        assert!(parse_desktop_entry("[Desktop Entry]\nExec=thing\n").is_some());
    }

    #[test]
    fn set_desktop_key_preserves_other_lines_and_groups() {
        let text = "[Desktop Entry]\nType=Application\nName=Sync\nHidden=false\n\
                    Hidden=false\n[Desktop Action open]\nExec=sync open\nHidden=true\n";
        let out = set_desktop_key(text, "Hidden", "true");
        assert!(out.contains("Name=Sync\nHidden=true\n[Desktop Action open]"));
        // The action group's Hidden is untouched, duplicates gone.
        assert_eq!(out.matches("Hidden=true").count(), 2);
        assert!(!out.contains("Hidden=false"));
        // Missing key is inserted into the group, not appended to EOF.
        let out = set_desktop_key(APP, "Hidden", "true");
        let hidden_at = out.find("Hidden=true").unwrap();
        assert!(hidden_at < out.find("Exec=").unwrap());
        assert!(out.contains("Exec=sync-thing --daemon %U"));
        // No group at all: one is created.
        let out = set_desktop_key("Name=X\n", "Hidden", "true");
        assert!(out.starts_with("[Desktop Entry]\nHidden=true\n"));
    }

    // XDG autostart is the Linux/Unix backend (`scan_startup`
    // only calls this there); its colon-separated, Unix-rooted
    // values are not host paths on Windows, where the Startup
    // folder test below covers the equivalent logic.
    #[cfg(unix)]
    #[test]
    fn dirs_honour_xdg_and_ignore_relative_values() {
        let env = |k: &str| match k {
            "XDG_CONFIG_HOME" => Some("/home/u/.cfg".into()),
            "XDG_CONFIG_DIRS" => Some("/etc/xdg:/opt/xdg".into()),
            "HOME" => Some("/home/u".into()),
            _ => None,
        };
        let (user, system) = autostart_dirs_from_env(env);
        assert_eq!(user, PathBuf::from("/home/u/.cfg/autostart"));
        assert_eq!(
            system,
            vec![
                PathBuf::from("/etc/xdg/autostart"),
                PathBuf::from("/opt/xdg/autostart")
            ]
        );
        let env = |k: &str| match k {
            "XDG_CONFIG_HOME" => Some("relative/cfg".into()),
            "HOME" => Some("/home/u".into()),
            _ => None,
        };
        let (user, system) = autostart_dirs_from_env(env);
        assert_eq!(user, PathBuf::from("/home/u/.config/autostart"));
        assert_eq!(system, vec![PathBuf::from("/etc/xdg/autostart")]);
    }

    #[test]
    fn scan_applies_user_shadowing_and_status() {
        let base = temp_dir("scan");
        let (user, sys) = (base.join("user"), base.join("sys"));
        write(&sys, "sync.desktop", APP);
        write(
            &sys,
            "chat.desktop",
            "[Desktop Entry]\nType=Application\nName=Chat\nExec=chat\n",
        );
        // User override disables the system sync entry.
        write(
            &user,
            "sync.desktop",
            "[Desktop Entry]\nType=Application\nName=Sync Thing\nExec=sync-thing\nHidden=true\n",
        );
        write(
            &user,
            "mine.desktop",
            "[Desktop Entry]\nType=Application\nName=My Script\nExec=/home/u/script.sh\nX-GNOME-Autostart-enabled=false\n",
        );
        write(&user, "notes.txt", "not a desktop file");
        write(&sys, "broken.desktop", "garbage");
        let scan = scan_startup_in(&user, std::slice::from_ref(&sys));
        assert!(scan.supported);
        assert_eq!(scan.entries.len(), 3);
        // Sorted by name: Chat, My Script, Sync Thing.
        assert_eq!(scan.entries[0].name, "Chat");
        assert_eq!(scan.entries[0].status, StartupStatus::Enabled);
        assert_eq!(scan.entries[0].source, StartupSource::System);
        assert_eq!(scan.entries[1].status, StartupStatus::Disabled);
        let sync = &scan.entries[2];
        assert_eq!(sync.status, StartupStatus::Disabled);
        assert_eq!(sync.source, StartupSource::User);
        assert!(sync.overrides_system);
        assert_eq!(scan.enabled_count(), 1);
        assert_eq!(scan.summary_label(), "3 startup apps · 1 enabled");
        assert_eq!(filter_startup(&scan.entries, "sync").len(), 1);
        assert_eq!(filter_startup(&scan.entries, "CHAT").len(), 1);
        assert_eq!(filter_startup(&scan.entries, "").len(), 3);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn disable_system_entry_writes_user_override_then_enable_flips_it() {
        let base = temp_dir("toggle");
        let (user, sys) = (base.join("user"), base.join("sys"));
        write(&sys, "sync.desktop", APP);
        let scan = scan_startup_in(&user, std::slice::from_ref(&sys));
        let entry = scan.entries[0].clone();
        let msg = set_startup_enabled(&entry, false, &user).unwrap();
        assert!(msg.contains("disabled"), "{msg}");
        // System file untouched; override carries the original keys.
        assert_eq!(
            std::fs::read_to_string(sys.join("sync.desktop")).unwrap(),
            APP
        );
        let over = std::fs::read_to_string(user.join("sync.desktop")).unwrap();
        assert!(over.contains("Hidden=true"));
        assert!(over.contains("Exec=sync-thing --daemon %U"));
        assert!(over.contains("Icon=sync-thing"));
        let scan = scan_startup_in(&user, std::slice::from_ref(&sys));
        assert_eq!(scan.entries[0].status, StartupStatus::Disabled);
        // Enabling flips the same override back.
        let msg = set_startup_enabled(&scan.entries[0], true, &user).unwrap();
        assert!(msg.contains("enabled"), "{msg}");
        let scan = scan_startup_in(&user, std::slice::from_ref(&sys));
        assert_eq!(scan.entries[0].status, StartupStatus::Enabled);
        // No-op when already in the requested state.
        let msg = set_startup_enabled(&scan.entries[0], true, &user).unwrap();
        assert!(msg.contains("already enabled"), "{msg}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn toggle_refuses_suspicious_ids() {
        let entry = StartupEntry {
            id: "../evil.desktop".into(),
            name: "Evil".into(),
            comment: String::new(),
            exec: "evil".into(),
            icon: String::new(),
            path: PathBuf::from("/nonexistent/evil.desktop"),
            source: StartupSource::System,
            kind: StartupKind::XdgDesktop,
            status: StartupStatus::Enabled,
            overrides_system: false,
            only_show_in: Vec::new(),
            not_show_in: Vec::new(),
        };
        let err = set_startup_enabled(&entry, false, Path::new("/tmp")).unwrap_err();
        assert!(err.contains("refusing"), "{err}");
    }

    #[test]
    fn empty_and_unsupported_scans_explain_themselves() {
        let base = temp_dir("empty");
        let scan = scan_startup_in(&base.join("user"), &[base.join("sys")]);
        assert!(scan.entries.is_empty());
        assert!(scan.empty_message().contains("No autostart entries"));
        assert!(scan.empty_message().contains("autostart"));
        let unsupported = StartupScan {
            supported: false,
            note: Some("no backend".into()),
            ..Default::default()
        };
        assert_eq!(unsupported.summary_label(), "no backend");
        assert_eq!(unsupported.empty_message(), "no backend");
        let _ = std::fs::remove_dir_all(&base);
    }
    const AGENT: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
        <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
        \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
        <plist version=\"1.0\">\n<dict>\n\
        \t<key>Label</key>\n\t<string>com.example.CloudSync</string>\n\
        \t<key>ProgramArguments</key>\n\t<array>\n\
        \t\t<string>/Applications/Cloud Sync.app/Contents/MacOS/sync</string>\n\
        \t\t<string>--daemon</string>\n\t</array>\n\
        \t<key>RunAtLoad</key>\n\t<true/>\n\
        \t<key>KeepAlive</key>\n\t<dict><key>NetworkState</key><true/></dict>\n\
        </dict>\n</plist>\n";

    #[test]
    fn parses_launch_agent_label_exec_and_triggers() {
        let p = parse_launch_agent(AGENT).unwrap();
        assert_eq!(p.label, "com.example.CloudSync");
        assert_eq!(
            p.exec,
            "\"/Applications/Cloud Sync.app/Contents/MacOS/sync\" --daemon"
        );
        assert!(p.run_at_load);
        assert!(!p.disabled);
        assert_eq!(p.comment, "runs at login · kept alive (conditional)");
        // Program-only, interval + calendar + session, entities.
        let p = parse_launch_agent(
            "<plist><dict><key>Label</key><string>com.example.T&amp;T</string>\
             <key>Program</key><string>/usr/local/bin/tt</string>\
             <key>StartInterval</key><integer>3600</integer>\
             <key>Disabled</key><true/>\
             <key>LimitLoadToSessionType</key><string>Aqua</string>\
             </dict></plist>",
        )
        .unwrap();
        assert_eq!(p.label, "com.example.T&T");
        assert_eq!(p.exec, "/usr/local/bin/tt");
        assert!(p.disabled);
        assert_eq!(p.comment, "every 1h · session: Aqua");
        // No trigger at all is on-demand, never "runs at login".
        let p = parse_launch_agent(
            "<plist><dict><key>Label</key><string>com.example.Idle</string>\
             <key>Program</key><string>/bin/idle</string></dict></plist>",
        )
        .unwrap();
        assert_eq!(p.comment, "on demand — does not run at login");
        // No Label / malformed / non-dict root / trailing junk.
        assert!(parse_launch_agent(
            "<plist><dict><key>Program</key>\
            <string>/bin/x</string></dict></plist>"
        )
        .is_none());
        assert!(parse_launch_agent("<plist><dict><key>Label</key>").is_none());
        assert!(parse_launch_agent("<plist><array/></plist>").is_none());
        assert!(parse_launch_agent(&format!("{AGENT}junk")).is_none());
        assert!(parse_launch_agent("bplist00 garbage").is_none());
    }

    #[test]
    fn leap5_launch_agent_exec_redacted_and_fields_bounded() {
        // ProgramArguments is a command line: credential values
        // must not reach display/search/agent, exactly like the
        // desktop Exec path already guaranteed.
        let long_label = "x".repeat(5000);
        let text = format!(
            "<plist><dict><key>Label</key><string>{long_label}</string>\
             <key>ProgramArguments</key><array>\
             <string>/usr/local/bin/sync</string>\
             <string>--token</string><string>secret-token-xyz</string>\
             <string>--password=hunter2</string></array>\
             </dict></plist>"
        );
        let p = parse_launch_agent(&text).unwrap();
        assert!(!p.exec.contains("secret-token-xyz"), "{}", p.exec);
        assert!(!p.exec.contains("hunter2"), "{}", p.exec);
        assert!(
            p.exec.contains("--token \u{2022}\u{2022}\u{2022}"),
            "{}",
            p.exec
        );
        assert!(p.label.chars().count() <= crate::bounded::MAX_NAME_CHARS + 1);
        assert!(p.exec.chars().count() <= crate::bounded::MAX_CMDLINE_CHARS + 1);
        assert!(p.comment.chars().count() <= crate::bounded::MAX_NAME_CHARS + 1);
    }

    #[test]
    fn plist_parser_caps_depth_and_rejects_mismatched_tags() {
        let mut deep = String::from("<plist>");
        for _ in 0..64 {
            deep.push_str("<array>");
        }
        assert!(parse_plist_dict(&deep).is_none());
        assert!(
            parse_plist_dict("<plist><dict><key>A</key><string>x</array></dict></plist>").is_none()
        );
        // CDATA and numeric entities decode.
        let dict = parse_plist_dict(
            "<plist><dict><key>Label</key>\
             <string><![CDATA[com.example.A&B]]></string>\
             <key>Note</key><string>&#65;&#x42;</string></dict></plist>",
        )
        .unwrap();
        assert_eq!(
            plist_get(&dict, "Label").and_then(|v| v.as_str()),
            Some("com.example.A&B")
        );
        assert_eq!(
            plist_get(&dict, "Note").and_then(|v| v.as_str()),
            Some("AB")
        );
    }

    #[test]
    fn scan_launch_agents_lists_both_copies_and_counts_skips() {
        let base = temp_dir("agents");
        let (user, sys) = (base.join("user"), base.join("sys"));
        write(&user, "com.example.CloudSync.plist", AGENT);
        write(
            &sys,
            "com.example.CloudSync.plist",
            "<plist><dict><key>Label</key><string>com.example.CloudSync</string>\
             <key>Program</key><string>/usr/local/bin/sync</string>\
             <key>RunAtLoad</key><true/></dict></plist>",
        );
        write(
            &sys,
            "com.apple.thing.plist",
            "<plist><dict><key>Label</key><string>com.apple.thing</string>\
             <key>Program</key><string>/usr/libexec/thing</string>\
             <key>Disabled</key><true/></dict></plist>",
        );
        write(&user, "binary.plist", "bplist00\u{0}\u{1}binary");
        write(&user, "broken.plist", "<plist><dict>");
        write(&user, "notes.txt", "not a plist");
        let scan = scan_launch_agents_in(&user, std::slice::from_ref(&sys));
        assert!(scan.supported);
        assert_eq!(scan.kind, StartupKind::LaunchAgent);
        // Both CloudSync copies stay listed; nothing is shadowed away.
        assert_eq!(scan.entries.len(), 3);
        assert_eq!(scan.enabled_count(), 2);
        let user_sync = scan
            .entries
            .iter()
            .find(|e| e.source == StartupSource::User)
            .unwrap();
        assert!(user_sync.overrides_system);
        assert!(user_sync.can_toggle());
        let apple = scan
            .entries
            .iter()
            .find(|e| e.name == "com.apple.thing")
            .unwrap();
        assert_eq!(apple.status, StartupStatus::Disabled);
        assert!(!apple.can_toggle());
        // Binary + broken counted in the note and the summary.
        let note = scan.note.clone().unwrap();
        assert!(note.contains("2 plists skipped"), "{note}");
        assert!(scan.summary_label().contains("2 plists skipped"));
        assert_eq!(filter_startup(&scan.entries, "cloudsync").len(), 2);
        // Empty scan explains itself, LaunchDaemons included.
        let empty = scan_launch_agents_in(&base.join("none"), &[]);
        assert!(empty.empty_message().contains("No LaunchAgents"));
        assert!(empty.empty_message().contains("LaunchDaemons"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn toggle_user_launch_agent_flips_disabled_and_system_refuses() {
        let base = temp_dir("agent-toggle");
        let (user, sys) = (base.join("user"), base.join("sys"));
        write(&user, "com.example.CloudSync.plist", AGENT);
        write(
            &sys,
            "com.apple.thing.plist",
            "<plist><dict><key>Label</key><string>com.apple.thing</string>\
             <key>Program</key><string>/usr/libexec/thing</string></dict></plist>",
        );
        let scan = scan_launch_agents_in(&user, std::slice::from_ref(&sys));
        let mine = scan
            .entries
            .iter()
            .find(|e| e.source == StartupSource::User)
            .unwrap()
            .clone();
        let msg = set_startup_enabled(&mine, false, &user).unwrap();
        assert!(msg.contains("Disabled=true"), "{msg}");
        let text = std::fs::read_to_string(user.join("com.example.CloudSync.plist")).unwrap();
        // Everything else preserved byte-for-byte.
        assert!(text.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert!(text.contains("com.example.CloudSync"));
        let scan = scan_launch_agents_in(&user, std::slice::from_ref(&sys));
        let mine = scan
            .entries
            .iter()
            .find(|e| e.source == StartupSource::User)
            .unwrap()
            .clone();
        assert_eq!(mine.status, StartupStatus::Disabled);
        let msg = set_startup_enabled(&mine, true, &user).unwrap();
        assert!(msg.contains("Disabled=false"), "{msg}");
        // System agent refuses and its file is untouched.
        let before = std::fs::read_to_string(sys.join("com.apple.thing.plist")).unwrap();
        let apple = scan
            .entries
            .iter()
            .find(|e| e.source == StartupSource::System)
            .unwrap()
            .clone();
        let err = set_startup_enabled(&apple, false, &user).unwrap_err();
        assert!(err.contains("read-only"), "{err}");
        assert_eq!(
            std::fs::read_to_string(sys.join("com.apple.thing.plist")).unwrap(),
            before
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn set_plist_disabled_handles_nested_and_duplicate_keys() {
        // A nested Disabled (inside KeepAlive) is not the switch.
        let text = "<plist><dict><key>Label</key><string>com.example.X</string>\
                    <key>KeepAlive</key><dict><key>Disabled</key><false/></dict>\
                    </dict></plist>";
        let out = set_plist_disabled(text, true).unwrap();
        assert!(parse_launch_agent(&out).unwrap().disabled);
        assert!(out.contains("<dict><key>Disabled</key><false/></dict>"));
        // Duplicate top-level keys collapse to one unambiguous value.
        let text = "<plist><dict><key>Label</key><string>com.example.X</string>\
                    <key>Disabled</key><true/><key>Disabled</key><false/>\
                    </dict></plist>";
        let out = set_plist_disabled(text, true).unwrap();
        assert_eq!(out.matches("<key>Disabled</key>").count(), 1);
        assert!(parse_launch_agent(&out).unwrap().disabled);
        // Non-boolean Disabled and unparseable text refuse.
        let text = "<plist><dict><key>Label</key><string>com.example.X</string>\
                    <key>Disabled</key><string>yes</string></dict></plist>";
        assert!(set_plist_disabled(text, true).is_err());
        assert!(set_plist_disabled("not a plist", true).is_err());
    }

    #[test]
    fn launch_agent_dirs_need_a_home() {
        let (user, system) = launch_agent_dirs_from_env(Some("/Users/u")).unwrap();
        assert_eq!(user, PathBuf::from("/Users/u/Library/LaunchAgents"));
        assert_eq!(
            system,
            vec![
                PathBuf::from("/Library/LaunchAgents"),
                PathBuf::from("/System/Library/LaunchAgents")
            ]
        );
        assert!(launch_agent_dirs_from_env(None).is_none());
        assert!(launch_agent_dirs_from_env(Some("  ")).is_none());
    }

    #[test]
    fn leap5_toggle_refuses_to_clobber_corrupt_user_override() {
        let base = temp_dir("corrupt-override");
        let (user, sys) = (base.join("user"), base.join("sys"));
        write(
            &sys,
            "sync.desktop",
            "[Desktop Entry]\nType=Application\nName=Sync\nExec=sync\n",
        );
        // A user override the scan cannot parse: the system
        // entry wins the listing, but toggling must not
        // silently destroy the unreadable override.
        write(&user, "sync.desktop", "not a desktop file at all");
        let scan = scan_startup_in(&user, std::slice::from_ref(&sys));
        assert_eq!(scan.entries.len(), 1);
        assert_eq!(scan.entries[0].source, StartupSource::System);
        let err = set_startup_enabled(&scan.entries[0], false, &user).unwrap_err();
        assert!(err.contains("not overwriting"), "{err}");
        assert_eq!(
            std::fs::read_to_string(user.join("sync.desktop")).unwrap(),
            "not a desktop file at all"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn leap5_set_plist_disabled_ignores_markup_in_comments_and_cdata() {
        // `</dict>`/`Disabled` spelled inside comments and
        // CDATA are text, not structure: insertion must land
        // in the root dict and read back disabled.
        let text = "<plist><dict>\
            <key>Label</key><string>com.example.X</string>\
            <key>Note</key><string><![CDATA[</dict><key>Disabled</key><false/>]]></string>\
            <!-- </dict> <key>Disabled</key><false/> -->\
            </dict></plist><!-- </dict> -->";
        let out = set_plist_disabled(text, true).unwrap();
        assert!(parse_launch_agent(&out).unwrap().disabled, "{out}");
        // Nested dict with attributes must not be mistaken
        // for the root: its Disabled is not the top-level key.
        let text = "<plist><dict><key>Label</key><string>com.example.X</string>\
            <key>KeepAlive</key><dict data-x=\"1\"><key>Disabled</key><false/></dict>\
            </dict></plist>";
        let out = set_plist_disabled(text, true).unwrap();
        assert!(parse_launch_agent(&out).unwrap().disabled, "{out}");
        assert!(
            out.contains("<dict data-x=\"1\"><key>Disabled</key><false/></dict>"),
            "{out}"
        );
        // Entity-spelled key with a non-boolean value refuses.
        let text = "<plist><dict><key>Label</key><string>com.example.X</string>\
            <key>Dis&#97;bled</key><string>yes</string></dict></plist>";
        assert!(set_plist_disabled(text, true).is_err());
    }

    #[test]
    fn scan_windows_startup_dirs_lists_scopes_and_disabled() {
        let base = temp_dir("win-scan");
        let (user, common) = (base.join("user"), base.join("common"));
        write(&user, "Sync Thing.lnk", "fake shortcut bytes");
        write(&user, "helper.bat", "@echo off\n");
        write(&user.join("Disabled"), "Old App.lnk", "fake shortcut bytes");
        write(&common, "Company Agent.exe", "fake exe");
        write(
            &common.join("Disabled"),
            "Retired.lnk",
            "fake shortcut bytes",
        );
        // Explorer bookkeeping and dotfiles are not entries.
        write(&user, "desktop.ini", "[.ShellClassInfo]\n");
        write(&common, "Desktop.INI", "[.ShellClassInfo]\n");
        write(&user, "Thumbs.db", "cache");
        write(&user, ".hidden", "hidden");
        // Other subfolders are not looked into.
        write(&user.join("Stuff"), "Nested.lnk", "fake shortcut bytes");
        let scan = scan_windows_startup_dirs(&user, &common);
        assert!(scan.supported);
        assert_eq!(scan.kind, StartupKind::WindowsStartupFolder);
        assert_eq!(scan.user_dir, user);
        assert_eq!(scan.system_dirs, vec![common.clone()]);
        assert_eq!(scan.entries.len(), 5, "{:?}", scan.entries);
        assert_eq!(scan.enabled_count(), 3);
        let by_id = |id: &str| scan.entries.iter().find(|e| e.id == id).unwrap();
        let sync = by_id("user:enabled:Sync Thing.lnk");
        assert_eq!(sync.name, "Sync Thing");
        assert_eq!(sync.source, StartupSource::User);
        assert_eq!(sync.source.label(), "User");
        assert_eq!(sync.status, StartupStatus::Enabled);
        assert!(sync.can_toggle());
        // The shortcut file itself is the command; no target
        // is parsed out of the .lnk or invented.
        assert_eq!(sync.exec, user.join("Sync Thing.lnk").display().to_string());
        assert!(
            sync.comment.contains("target not resolved"),
            "{}",
            sync.comment
        );
        let old = by_id("user:disabled:Old App.lnk");
        assert_eq!(old.status, StartupStatus::Disabled);
        assert_eq!(old.path, user.join("Disabled").join("Old App.lnk"));
        let agent = by_id("common:enabled:Company Agent.exe");
        assert_eq!(agent.source, StartupSource::Common);
        assert_eq!(agent.source.label(), "Common");
        assert!(!agent.can_toggle());
        assert_eq!(
            by_id("common:disabled:Retired.lnk").status,
            StartupStatus::Disabled
        );
        assert!(!scan.entries.iter().any(|e| e.name.contains("desktop")));
        assert!(scan.note.as_deref().unwrap().contains("Run keys"));
        assert!(scan.summary_label().contains("5 startup apps · 3 enabled"));
        // Missing folders scan as empty and explain themselves.
        let empty = scan_windows_startup_dirs(&base.join("no-user"), &base.join("no-common"));
        assert!(empty.entries.is_empty());
        assert!(empty.empty_message().contains("No Startup folder entries"));
        assert!(empty.empty_message().contains("Run keys are not shown"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn windows_startup_dirs_come_from_appdata_and_programdata() {
        // Host-absolute roots: `/Users/u` is not absolute on
        // Windows (no drive), so it is rightly rejected there.
        #[cfg(windows)]
        let (appdata, program_data) = (r"C:\Users\u\AppData\Roaming", r"C:\ProgramData");
        #[cfg(not(windows))]
        let (appdata, program_data) = ("/Users/u/AppData/Roaming", "/ProgramData");
        let env = |k: &str| match k {
            "APPDATA" => Some(appdata.into()),
            "ProgramData" => Some(program_data.into()),
            _ => None,
        };
        let startup_under = |base: &str| {
            PathBuf::from(base)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("Startup")
        };
        let (user, common) = windows_startup_dirs_from_env(env);
        assert_eq!(user, startup_under(appdata));
        assert_eq!(common, startup_under(program_data));
        // Missing or relative values locate nothing for that scope.
        let (user, common) = windows_startup_dirs_from_env(|_| None);
        assert!(user.as_os_str().is_empty() && common.as_os_str().is_empty());
        let env = |k: &str| match k {
            "APPDATA" => Some("relative/Roaming".into()),
            _ => None,
        };
        assert!(windows_startup_dirs_from_env(env).0.as_os_str().is_empty());
    }

    #[test]
    fn toggle_windows_user_entry_moves_into_and_out_of_disabled() {
        let base = temp_dir("win-toggle");
        let (user, common) = (base.join("user"), base.join("common"));
        write(&user, "Sync Thing.lnk", "shortcut-bytes");
        let scan = scan_windows_startup_dirs(&user, &common);
        let entry = scan.entries[0].clone();
        // Disable creates Disabled/ and moves the file there.
        let msg = set_startup_enabled(&entry, false, &user).unwrap();
        assert!(msg.contains("disabled"), "{msg}");
        assert!(!user.join("Sync Thing.lnk").exists());
        assert_eq!(
            std::fs::read_to_string(user.join("Disabled").join("Sync Thing.lnk")).unwrap(),
            "shortcut-bytes"
        );
        let scan = scan_windows_startup_dirs(&user, &common);
        assert_eq!(scan.entries[0].status, StartupStatus::Disabled);
        assert_eq!(scan.entries[0].id, "user:disabled:Sync Thing.lnk");
        // Enable moves it back; round-trip is lossless.
        let msg = set_startup_enabled(&scan.entries[0], true, &user).unwrap();
        assert!(msg.contains("enabled"), "{msg}");
        assert_eq!(
            std::fs::read_to_string(user.join("Sync Thing.lnk")).unwrap(),
            "shortcut-bytes"
        );
        let scan = scan_windows_startup_dirs(&user, &common);
        assert_eq!(scan.entries[0].status, StartupStatus::Enabled);
        // No-op when already in the requested state.
        let msg = set_startup_enabled(&scan.entries[0], true, &user).unwrap();
        assert!(msg.contains("already enabled"), "{msg}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn toggle_windows_refuses_symlinked_disabled_dir() {
        let base = temp_dir("win-symlink");
        let (user, common) = (base.join("user"), base.join("common"));
        let elsewhere = base.join("elsewhere");
        write(&user, "App.lnk", "bytes");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, user.join("Disabled")).unwrap();
        let scan = scan_windows_startup_dirs(&user, &common);
        let entry = scan.entries[0].clone();
        let err = set_startup_enabled(&entry, false, &user).unwrap_err();
        assert!(err.contains("symlink"), "{err}");
        assert!(user.join("App.lnk").exists());
        assert!(!elsewhere.join("App.lnk").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn toggle_windows_refuses_overwrite_and_common_scope() {
        let base = temp_dir("win-refuse");
        let (user, common) = (base.join("user"), base.join("common"));
        // Same file name on both sides: disabling must not
        // clobber the parked copy, and vice versa.
        write(&user, "App.lnk", "enabled-copy");
        write(&user.join("Disabled"), "App.lnk", "disabled-copy");
        write(&common, "Company Agent.exe", "fake exe");
        let scan = scan_windows_startup_dirs(&user, &common);
        assert_eq!(scan.entries.len(), 3);
        let enabled = scan
            .entries
            .iter()
            .find(|e| e.id == "user:enabled:App.lnk")
            .unwrap()
            .clone();
        let err = set_startup_enabled(&enabled, false, &user).unwrap_err();
        assert!(err.contains("already exists"), "{err}");
        assert!(err.contains("overwrite"), "{err}");
        let disabled = scan
            .entries
            .iter()
            .find(|e| e.id == "user:disabled:App.lnk")
            .unwrap()
            .clone();
        let err = set_startup_enabled(&disabled, true, &user).unwrap_err();
        assert!(err.contains("already exists"), "{err}");
        // Both copies untouched by the refusals.
        assert_eq!(
            std::fs::read_to_string(user.join("App.lnk")).unwrap(),
            "enabled-copy"
        );
        assert_eq!(
            std::fs::read_to_string(user.join("Disabled").join("App.lnk")).unwrap(),
            "disabled-copy"
        );
        // Common-scope entries are read-only, file untouched.
        let agent = scan
            .entries
            .iter()
            .find(|e| e.source == StartupSource::Common)
            .unwrap()
            .clone();
        let err = set_startup_enabled(&agent, false, &user).unwrap_err();
        assert!(err.contains("read-only"), "{err}");
        assert!(err.contains("every user"), "{err}");
        assert!(common.join("Company Agent.exe").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_skips_oversized_entries_and_caps_count() {
        let base = temp_dir("bounds");
        let (user, sys) = (base.join("user"), base.join("sys"));
        write(&user, "ok.desktop", APP);
        // Oversized .desktop: skipped, not materialised/parsed.
        let big = format!(
            "[Desktop Entry]\nType=Application\nName=Big\nExec=big\n#{}",
            "x".repeat((MAX_DESKTOP_BYTES + 1) as usize)
        );
        write(&user, "big.desktop", &big);
        let scan = scan_startup_in(&user, std::slice::from_ref(&sys));
        assert_eq!(scan.entries.len(), 1);
        assert_eq!(scan.entries[0].id, "ok.desktop");
        // Oversized plist: skipped and counted in the note.
        let agents = base.join("agents");
        write(
            &agents,
            "com.example.Big.plist",
            &"x".repeat((MAX_PLIST_BYTES + 1) as usize),
        );
        let scan = scan_launch_agents_in(&agents, &[]);
        assert!(scan.entries.is_empty());
        assert!(
            scan.note
                .as_deref()
                .unwrap_or("")
                .contains("1 plist skipped"),
            "{:?}",
            scan.note
        );
        // Entry-count cap: truncated, and the note says so.
        let many = base.join("many");
        std::fs::create_dir_all(&many).unwrap();
        for i in 0..(MAX_STARTUP_ENTRIES_PER_DIR + 5) {
            std::fs::write(
                many.join(format!("app{i:04}.desktop")),
                "[Desktop Entry]\nType=Application\nName=App\nExec=app\n",
            )
            .unwrap();
        }
        let scan = scan_startup_in(&many, &[]);
        assert_eq!(scan.entries.len(), MAX_STARTUP_ENTRIES_PER_DIR);
        assert!(
            scan.note.as_deref().unwrap_or("").contains("truncated"),
            "{:?}",
            scan.note
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn toggle_never_follows_planted_temp_or_dest_symlinks() {
        let base = temp_dir("symlinks");
        let (user, sys) = (base.join("user"), base.join("sys"));
        write(&sys, "sync.desktop", APP);
        std::fs::create_dir_all(&user).unwrap();
        let victim = base.join("victim.txt");
        std::fs::write(&victim, "keep me\n").unwrap();
        // Old predictable temp name, planted as a symlink.
        let planted = user.join(format!(".sync.desktop.crabby-tmp-{}", std::process::id()));
        std::os::unix::fs::symlink(&victim, &planted).unwrap();
        // Destination override itself is a symlink to the victim.
        std::os::unix::fs::symlink(&victim, user.join("sync.desktop")).unwrap();
        let scan = scan_startup_in(&user, std::slice::from_ref(&sys));
        // The symlinked override shadows in the scan (its target
        // is not a desktop file, so the system entry wins the
        // listing only if the override does not parse).
        let entry = scan
            .entries
            .iter()
            .find(|e| e.id == "sync.desktop")
            .unwrap()
            .clone();
        set_startup_enabled(&entry, false, &user).unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me\n");
        let over = user.join("sync.desktop");
        assert!(!over.symlink_metadata().unwrap().file_type().is_symlink());
        assert!(std::fs::read_to_string(&over)
            .unwrap()
            .contains("Hidden=true"));
        // New override file is owner-only.
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&over).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn toggle_refuses_entries_outside_expected_dirs() {
        let base = temp_dir("outside");
        let (user, elsewhere) = (base.join("user"), base.join("elsewhere"));
        std::fs::create_dir_all(&user).unwrap();
        // XDG user entry whose path is outside the user dir.
        write(&elsewhere, "sync.desktop", APP);
        let entry = StartupEntry {
            id: "sync.desktop".into(),
            name: "Sync Thing".into(),
            comment: String::new(),
            exec: "sync-thing".into(),
            icon: String::new(),
            path: elsewhere.join("sync.desktop"),
            source: StartupSource::User,
            kind: StartupKind::XdgDesktop,
            status: StartupStatus::Enabled,
            overrides_system: false,
            only_show_in: Vec::new(),
            not_show_in: Vec::new(),
        };
        let err = set_startup_enabled(&entry, false, &user).unwrap_err();
        assert!(err.contains("expected startup folder"), "{err}");
        assert!(!user.join("sync.desktop").exists());
        // LaunchAgent outside the user LaunchAgents dir.
        let plist = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>com.example.Sync</string>\n\t<key>RunAtLoad</key>\n\t<true/>\n</dict>\n</plist>\n";
        write(&elsewhere, "com.example.Sync.plist", plist);
        let entry = StartupEntry {
            id: elsewhere
                .join("com.example.Sync.plist")
                .display()
                .to_string(),
            name: "com.example.Sync".into(),
            comment: String::new(),
            exec: String::new(),
            icon: String::new(),
            path: elsewhere.join("com.example.Sync.plist"),
            source: StartupSource::User,
            kind: StartupKind::LaunchAgent,
            status: StartupStatus::Enabled,
            overrides_system: false,
            only_show_in: Vec::new(),
            not_show_in: Vec::new(),
        };
        let err = set_startup_enabled(&entry, false, &user).unwrap_err();
        assert!(err.contains("expected startup folder"), "{err}");
        assert_eq!(
            std::fs::read_to_string(elsewhere.join("com.example.Sync.plist")).unwrap(),
            plist
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
