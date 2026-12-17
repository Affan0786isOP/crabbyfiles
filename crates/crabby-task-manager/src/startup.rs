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
//! Honest limits: Windows (Run keys / Startup folder) has no
//! backend yet, so the scan reports `supported: false` with a
//! reason instead of an empty list that looks like "nothing
//! starts". No startup-impact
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
}

impl StartupSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "User",
            Self::System => "System",
        }
    }
}

/// Whether the entry will run at login, per the winning file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupStatus {
    Enabled,
    /// `Hidden=true` (the autostart spec's off switch) or the
    /// GNOME extension `X-GNOME-Autostart-enabled=false`.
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
}

impl StartupKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::XdgDesktop => "XDG autostart",
            Self::LaunchAgent => "LaunchAgent",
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
    /// always (via the user override), LaunchAgents only when
    /// the plist is the user's own.
    pub fn can_toggle(&self) -> bool {
        match self.kind {
            StartupKind::XdgDesktop => true,
            StartupKind::LaunchAgent => self.source == StartupSource::User,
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
    /// False when the platform has no backend (Windows):
    /// entries empty, `note` says why. When supported, `note`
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
    value
        .split(';')
        .map(|s| unescape(s.trim()))
        .filter(|s| !s.is_empty())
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
    for raw in text.lines() {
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
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .map(|p| p.join("autostart"))
            .collect(),
        _ => vec![PathBuf::from("/etc/xdg/autostart")],
    };
    (user_dir, system_dirs)
}

fn read_dir_entries(dir: &Path, source: StartupSource) -> Vec<StartupEntry> {
    let mut entries = Vec::new();
    let Ok(read) = std::fs::read_dir(dir) else {
        return entries;
    };
    for item in read.flatten() {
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
        let Ok(text) = std::fs::read_to_string(&path) else {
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
    entries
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
    for dir in system_dirs.iter().rev() {
        for entry in read_dir_entries(dir, StartupSource::System) {
            by_id.insert(entry.id.clone(), entry);
        }
    }
    for mut entry in read_dir_entries(user_dir, StartupSource::User) {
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
        note: None,
    }
}

/// Scan this machine's startup entries. Linux reads XDG
/// autostart, macOS reads LaunchAgents; elsewhere there is no
/// backend yet (Windows Run keys / Startup folder) and the scan
/// says so instead of pretending nothing starts.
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
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        StartupScan {
            supported: false,
            note: Some(
                "Startup apps are not available on this platform yet \
                 (Linux XDG autostart and macOS LaunchAgents are \
                 supported; Windows Run keys and the Startup \
                 folder are not)."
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
            .filter_map(|a| a.as_str())
            .map(quote_arg)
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
        Some(PlistValue::String(s)) => triggers.push(format!("session: {s}")),
        Some(PlistValue::Array(items)) => {
            let names: Vec<&str> = items.iter().filter_map(|i| i.as_str()).collect();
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
    Some(ParsedLaunchAgent {
        label,
        exec,
        disabled: get("Disabled").and_then(|v| v.as_bool()).unwrap_or(false),
        run_at_load,
        comment,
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
    let mut read_dir = |dir: &Path, source: StartupSource, entries: &mut Vec<StartupEntry>| {
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        for item in read.flatten() {
            let path = item.path();
            if path.extension().and_then(|e| e.to_str()) != Some("plist") {
                continue;
            }
            // Cap the read: a LaunchAgent plist is small; a huge
            // file is not one, whatever its name says.
            let Ok(bytes) = std::fs::read(&path) else {
                skipped += 1;
                continue;
            };
            if bytes.len() > 1_048_576 || bytes.starts_with(b"bplist00") {
                skipped += 1;
                continue;
            }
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
        note: (skipped > 0).then(|| {
            format!(
                "{skipped} plist{} skipped (binary, oversized or unreadable)",
                if skipped == 1 { "" } else { "s" }
            )
        }),
    }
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
    let want = if disabled { "<true/>" } else { "<false/>" };
    // Locate top-level <key>Disabled</key> occurrences: dict
    // depth 1 (inside the root dict, not a nested one).
    let mut occurrences: Vec<(usize, usize)> = Vec::new(); // (key start, value end)
    let mut depth = 0i32;
    let mut pos = 0usize;
    while pos < text.len() {
        let Some(rel) = text[pos..].find('<') else {
            break;
        };
        let at = pos + rel;
        let Some(end_rel) = text[at..].find('>') else {
            break;
        };
        let tag = &text[at..at + end_rel + 1];
        match tag {
            "<dict>" => depth += 1,
            "</dict>" => depth -= 1,
            "<key>" if depth == 1 && text[at..].starts_with("<key>Disabled</key>") => {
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
        let Some(root_close) = text.rfind("</dict>") else {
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
    Ok(out)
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

fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| format!("no parent directory for {}", path.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let tmp = dir.join(format!(
        ".{}.crabby-tmp-{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("entry"),
        std::process::id()
    ));
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot replace {}: {e}", path.display())
    })
}

fn set_launch_agent_enabled(entry: &StartupEntry, enabled: bool) -> Result<String, String> {
    if entry.source != StartupSource::User {
        return Err(format!(
            "{} is a system LaunchAgent ({}); editing it needs administrator \
             rights, and copying it into your LaunchAgents folder would \
             duplicate its label, so it stays read-only here.",
            entry.name,
            entry.path.display()
        ));
    }
    let bytes = std::fs::read(&entry.path)
        .map_err(|e| format!("cannot read {}: {e}", entry.path.display()))?;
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
/// refuse honestly. Returns a human summary of exactly what
/// was written where.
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
        return set_launch_agent_enabled(entry, enabled);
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
    let text = std::fs::read_to_string(&entry.path)
        .map_err(|e| format!("cannot read {}: {e}", entry.path.display()))?;
    let mut next = set_desktop_key(&text, "Hidden", if enabled { "false" } else { "true" });
    if text.contains("X-GNOME-Autostart-enabled") {
        next = set_desktop_key(
            &next,
            "X-GNOME-Autostart-enabled",
            if enabled { "true" } else { "false" },
        );
    }
    let target = user_dir.join(&entry.id);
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
}
