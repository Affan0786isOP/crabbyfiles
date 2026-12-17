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
//! Honest limits: Windows (Run keys / Startup folder) and macOS
//! (Login Items / LaunchAgents) have no backend yet, so the scan
//! reports `supported: false` with a reason instead of an empty
//! list that looks like "nothing starts". No startup-impact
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
    pub status: StartupStatus,
    /// True when a user file shadows a system file of the same
    /// name (the usual result of disabling a system entry here).
    pub overrides_system: bool,
    /// `OnlyShowIn=` desktops, empty when unrestricted.
    pub only_show_in: Vec<String>,
    /// `NotShowIn=` desktops, empty when unrestricted.
    pub not_show_in: Vec<String>,
}

impl StartupEntry {
    /// One-line restriction note, when the entry only applies to
    /// (or never to) named desktops.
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
    /// Directory enable/disable writes overrides into.
    pub user_dir: PathBuf,
    pub system_dirs: Vec<PathBuf>,
    /// False off Linux: no backend, entries empty, `note` says why.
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
        format!(
            "{} startup apps · {} enabled",
            self.entries.len(),
            self.enabled_count()
        )
    }

    /// Why the list is empty, for the UI — never a bare blank.
    pub fn empty_message(&self) -> String {
        if !self.supported {
            return self.summary_label();
        }
        let mut dirs = vec![self.user_dir.display().to_string()];
        dirs.extend(self.system_dirs.iter().map(|d| d.display().to_string()));
        format!(
            "No autostart entries found in {}. Apps that start at login put a .desktop file there.",
            dirs.join(" or ")
        )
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
        user_dir: user_dir.to_path_buf(),
        system_dirs: system_dirs.to_vec(),
        supported: true,
        note: None,
    }
}

/// Scan this machine's autostart directories. Off Linux there is
/// no backend yet (Windows Run keys, macOS Login Items), and the
/// scan says so instead of pretending nothing starts.
pub fn scan_startup() -> StartupScan {
    #[cfg(target_os = "linux")]
    {
        let (user_dir, system_dirs) = autostart_dirs_from_env(|k| std::env::var(k).ok());
        scan_startup_in(&user_dir, &system_dirs)
    }
    #[cfg(not(target_os = "linux"))]
    {
        StartupScan {
            supported: false,
            note: Some(
                "Startup apps are not available on this platform yet \
                 (Linux XDG autostart is supported; Windows Run keys \
                 and macOS Login Items are not)."
                    .into(),
            ),
            ..Default::default()
        }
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

/// Enable or disable one entry by writing the user override —
/// never by editing a system file. The override starts from the
/// winning file's current contents (so Name/Exec/Icon and any
/// vendor keys survive) with `Hidden` (and the GNOME key, when
/// present in the file) flipped. Returns a human summary of
/// exactly what was written where.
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
}
