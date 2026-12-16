//! Providers: apps, files, settings, actions, calculator,
//! clipboard. Each declares its honest [`SourceStatus`]:
//!
//! - Files can be a **live scan** of a bounded home subset
//!   (real names/sizes/mtimes) or a labelled demo fixture.
//! - Apps/settings/actions are **catalogs**: the entries are
//!   real Crabby suite destinations, but launching them needs
//!   the shell integration that does not exist yet, so
//!   executing explains that instead of pretending.
//! - Calculator is fully real (own evaluator, copy works).
//! - Clipboard is demo/injected entries until it is wired to
//!   the Crabby Clipboard store; labelled as such.

use std::path::{Path, PathBuf};

use crate::calc;
use crate::model::{
    human_size, relative_time, Category, ItemAction, Preview, Provider, SearchItem, SourceStatus,
};

fn item(
    id: String,
    title: &str,
    subtitle: String,
    category: Category,
    keywords: &[&str],
    provider: &str,
    status: SourceStatus,
    action: ItemAction,
    preview: Preview,
) -> SearchItem {
    SearchItem {
        id,
        title: title.to_string(),
        subtitle,
        category,
        keywords: keywords.iter().map(|s| s.to_string()).collect(),
        provider: provider.to_string(),
        status,
        action,
        preview,
        sensitive: false,
        rank_hint: None,
    }
}

fn preview(heading: &str, body: &[&str], meta: &[(&str, String)]) -> Preview {
    Preview {
        heading: heading.to_string(),
        body: body.iter().map(|s| s.to_string()).collect(),
        meta: meta
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    }
}

// ---------- apps (catalog) ----------

pub struct AppsProvider;

const APPS: &[(&str, &str, &str, &[&str])] = &[
    (
        "files",
        "CrabbyFiles",
        "File explorer",
        &["explorer", "folders", "finder"],
    ),
    (
        "terminal",
        "Crabby Terminal",
        "Shell and command line",
        &["shell", "console", "cli", "prompt"],
    ),
    (
        "text-editor",
        "Crabby Text Editor",
        "Plain-text editing",
        &["notepad", "edit", "write"],
    ),
    (
        "calculator",
        "Crabby Calculator",
        "Standard, scientific, converter",
        &["math", "calc", "convert"],
    ),
    (
        "clipboard",
        "Crabby Clipboard",
        "Clipboard history with masking",
        &["copy", "paste", "history"],
    ),
    ("notes", "Crabby Notes", "Quick notes", &["memo", "jot"]),
    (
        "calendar",
        "Crabby Calendar",
        "Events and reminders",
        &["schedule", "agenda"],
    ),
    (
        "clock",
        "Crabby Clock",
        "World clock, timers, alarms",
        &["timer", "alarm", "stopwatch"],
    ),
    (
        "paint",
        "Crabby Paint",
        "Draw and annotate",
        &["draw", "image", "sketch"],
    ),
    (
        "image-viewer",
        "Crabby Image Viewer",
        "Photos and pictures",
        &["photo", "picture", "gallery"],
    ),
    (
        "media",
        "Crabby Media",
        "Music and video player",
        &["music", "video", "player"],
    ),
    (
        "browser",
        "Crabby Browser",
        "Web browser",
        &["web", "internet"],
    ),
    ("mail", "Crabby Mail", "Email", &["email", "inbox"]),
    ("pdf", "Crabby PDF", "PDF reader", &["document", "reader"]),
    (
        "archive",
        "Crabby Archive",
        "Zip and archive manager",
        &["zip", "compress", "extract"],
    ),
    (
        "backup",
        "Crabby Backup",
        "Backups and restore points",
        &["restore", "snapshot"],
    ),
    (
        "task-manager",
        "Crabby Task Manager",
        "Processes and performance",
        &["processes", "cpu", "memory"],
    ),
    (
        "store",
        "Crabby Store",
        "Apps and updates",
        &["install", "download", "updates"],
    ),
    (
        "security",
        "Crabby Security",
        "Protection centre",
        &["antivirus", "firewall", "privacy"],
    ),
    (
        "shell",
        "Crabby Shell",
        "Launcher, taskbar and desktop",
        &["desktop", "launcher", "taskbar"],
    ),
];

impl Provider for AppsProvider {
    fn id(&self) -> &'static str {
        "apps"
    }
    fn label(&self) -> &'static str {
        "Apps"
    }
    fn category(&self) -> Category {
        Category::App
    }
    fn status(&self) -> SourceStatus {
        SourceStatus::Catalog
    }
    fn note(&self) -> String {
        "Crabby suite catalog; OS installed-apps scan and launching need shell integration".into()
    }
    fn items(&self, _query: &str) -> Vec<SearchItem> {
        APPS.iter()
            .map(|(id, name, desc, kw)| {
                item(
                    format!("apps:{id}"),
                    name,
                    desc.to_string(),
                    Category::App,
                    kw,
                    "Apps",
                    SourceStatus::Catalog,
                    ItemAction::LaunchApp(id.to_string()),
                    preview(
                        name,
                        &[desc, "Launching from the overlay needs the Crabby Shell integration; this catalog entry does not start the app yet."],
                        &[("Category", "App".into()), ("Source", "Catalog only".into()), ("Binary", format!("crabby-{id}"))],
                    ),
                )
            })
            .collect()
    }
}

// ---------- settings (catalog) ----------

pub struct SettingsProvider;

const SETTINGS: &[(&str, &str, &str, &[&str])] = &[
    (
        "appearance",
        "Appearance",
        "Theme: Light, Dark or Glass",
        &["theme", "dark mode", "glass", "colour", "color"],
    ),
    (
        "wallpaper",
        "Wallpaper",
        "Desktop background",
        &["background", "desktop picture"],
    ),
    (
        "display",
        "Display",
        "Resolution, scaling, night light",
        &["monitor", "screen", "brightness"],
    ),
    (
        "network",
        "Network and Wi-Fi",
        "Connections and VPN",
        &["wifi", "internet", "ethernet", "vpn"],
    ),
    (
        "bluetooth",
        "Bluetooth and Devices",
        "Paired devices",
        &["pair", "headphones", "keyboard", "mouse"],
    ),
    (
        "sound",
        "Sound",
        "Output, input and volume",
        &["audio", "speakers", "microphone", "volume"],
    ),
    (
        "notifications",
        "Notifications",
        "Alerts and do not disturb",
        &["alerts", "dnd", "focus"],
    ),
    (
        "privacy",
        "Privacy and Security",
        "Permissions, camera, microphone",
        &["permissions", "camera", "location"],
    ),
    (
        "accounts",
        "Accounts",
        "Users and sign-in",
        &["user", "login", "password"],
    ),
    (
        "accessibility",
        "Accessibility",
        "Text size, contrast, keyboard",
        &["a11y", "magnifier", "contrast"],
    ),
    (
        "keyboard",
        "Keyboard and Shortcuts",
        "Layouts and hotkeys",
        &["hotkey", "shortcut", "layout"],
    ),
    (
        "search",
        "Search Indexing",
        "What Crabby Search indexes",
        &["index", "spotlight", "overlay"],
    ),
    (
        "about",
        "About This Device",
        "Version and hardware",
        &["version", "system info"],
    ),
];

impl Provider for SettingsProvider {
    fn id(&self) -> &'static str {
        "settings"
    }
    fn label(&self) -> &'static str {
        "Settings"
    }
    fn category(&self) -> Category {
        Category::Setting
    }
    fn status(&self) -> SourceStatus {
        SourceStatus::Catalog
    }
    fn note(&self) -> String {
        "Settings catalog; opening pages needs the shell settings app".into()
    }
    fn items(&self, _query: &str) -> Vec<SearchItem> {
        SETTINGS.iter()
            .map(|(id, name, desc, kw)| {
                item(
                    format!("settings:{id}"),
                    name,
                    format!("Settings · {desc}"),
                    Category::Setting,
                    kw,
                    "Settings",
                    SourceStatus::Catalog,
                    ItemAction::OpenSetting(id.to_string()),
                    preview(
                        name,
                        &[desc, "This is a catalog entry: the shell settings app does not expose deep links yet, so Enter explains instead of opening."],
                        &[("Category", "Setting".into()), ("Source", "Catalog only".into())],
                    ),
                )
            })
            .collect()
    }
}

// ---------- actions ----------

pub struct ActionsProvider;

const ACTIONS: &[(&str, &str, &str, &[&str], bool)] = &[
    // (id, title, subtitle, keywords, wired-inside-overlay)
    (
        "theme-light",
        "Switch to Light theme",
        "Action · applies immediately",
        &["appearance", "bright"],
        true,
    ),
    (
        "theme-dark",
        "Switch to Dark theme",
        "Action · applies immediately",
        &["appearance", "night"],
        true,
    ),
    (
        "theme-glass",
        "Switch to Glass theme",
        "Action · applies immediately",
        &["appearance", "translucent"],
        true,
    ),
    (
        "clear-recents",
        "Clear search recents",
        "Action · undoable",
        &["history", "frequents", "reset"],
        true,
    ),
    (
        "lock-screen",
        "Lock screen",
        "Action · needs shell integration",
        &["lock", "sign out"],
        false,
    ),
    (
        "sleep",
        "Sleep",
        "Action · needs shell integration",
        &["suspend", "power"],
        false,
    ),
    (
        "restart",
        "Restart",
        "Action · needs shell integration",
        &["reboot", "power"],
        false,
    ),
    (
        "shut-down",
        "Shut down",
        "Action · needs shell integration",
        &["power off"],
        false,
    ),
    (
        "empty-trash",
        "Empty trash",
        "Action · needs shell integration",
        &["recycle bin", "delete"],
        false,
    ),
    (
        "screenshot",
        "Take a screenshot",
        "Action · needs shell integration",
        &["capture", "snip"],
        false,
    ),
    (
        "new-folder",
        "New folder in CrabbyFiles",
        "Action · needs shell integration",
        &["create", "directory"],
        false,
    ),
    (
        "open-terminal-here",
        "Open terminal in home folder",
        "Action · needs shell integration",
        &["shell", "console"],
        false,
    ),
];

impl Provider for ActionsProvider {
    fn id(&self) -> &'static str {
        "actions"
    }
    fn label(&self) -> &'static str {
        "Actions"
    }
    fn category(&self) -> Category {
        Category::Action
    }
    fn status(&self) -> SourceStatus {
        SourceStatus::Catalog
    }
    fn note(&self) -> String {
        "Theme and clear-recents work now; system actions need shell integration".into()
    }
    fn items(&self, _query: &str) -> Vec<SearchItem> {
        ACTIONS.iter()
            .map(|(id, name, desc, kw, wired)| {
                let body = if *wired {
                    "This action runs inside the overlay right away."
                } else {
                    "Catalog entry only: the shell/OS hookup for this action does not exist yet, so Enter explains instead of acting."
                };
                item(
                    format!("actions:{id}"),
                    name,
                    desc.to_string(),
                    Category::Action,
                    kw,
                    "Actions",
                    if *wired { SourceStatus::Live } else { SourceStatus::Catalog },
                    ItemAction::RunAction(id.to_string()),
                    preview(
                        name,
                        &[body],
                        &[
                            ("Category", "Action".into()),
                            ("Source", if *wired { "Works now".into() } else { "Catalog only".into() }),
                        ],
                    ),
                )
            })
            .collect()
    }
}

// ---------- calculator (real) ----------

pub struct CalculatorProvider;

impl Provider for CalculatorProvider {
    fn id(&self) -> &'static str {
        "calculator"
    }
    fn label(&self) -> &'static str {
        "Calculator"
    }
    fn category(&self) -> Category {
        Category::Calculator
    }
    fn status(&self) -> SourceStatus {
        SourceStatus::Live
    }
    fn note(&self) -> String {
        "Real evaluator; Enter copies the result".into()
    }
    fn items(&self, query: &str) -> Vec<SearchItem> {
        if !calc::looks_like_math(query) {
            return Vec::new();
        }
        calculator_item(query).into_iter().collect()
    }
}

pub fn calculator_item(query: &str) -> Option<SearchItem> {
    let value = calc::evaluate(query)?;
    let result = calc::format_result(value);
    let expr = query.trim().trim_start_matches('=').trim().to_string();
    Some(item(
        format!("calculator:{expr}"),
        &format!("{expr} = {result}"),
        "Calculator · Enter copies the result".into(),
        Category::Calculator,
        &["math", "equals"],
        "Calculator",
        SourceStatus::Live,
        ItemAction::CopyText(result.clone()),
        preview(
            &result,
            &[&format!("{expr} = {result}"), "Enter copies the result to the clipboard. Open Crabby Calculator for units, history and scientific mode."],
            &[("Category", "Calculator".into()), ("Source", "Live".into())],
        ),
    ))
}

/// Rebuild a calculator item from its id (agent execute path).
pub fn calculator_item_from_id(id: &str) -> Option<SearchItem> {
    id.strip_prefix("calculator:").and_then(calculator_item)
}

// ---------- clipboard (demo / injected) ----------

pub struct ClipboardProvider {
    pub entries: Vec<String>,
    pub status: SourceStatus,
}

impl ClipboardProvider {
    pub fn demo() -> Self {
        Self {
            entries: vec![
                "https://crabbyfiles.com/download".into(),
                "cargo test --manifest-path crates/crabby-search/Cargo.toml".into(),
                "Meeting notes: ship the search overlay, then wire the shell hotkey.".into(),
                "#f06423".into(),
                "Quarterly report draft - final numbers pending review".into(),
            ],
            status: SourceStatus::Demo,
        }
    }
    pub fn not_wired() -> Self {
        Self {
            entries: Vec::new(),
            status: SourceStatus::NotWired,
        }
    }
    pub fn injected(entries: Vec<String>) -> Self {
        Self {
            entries,
            status: SourceStatus::Live,
        }
    }
}

impl Provider for ClipboardProvider {
    fn id(&self) -> &'static str {
        "clipboard"
    }
    fn label(&self) -> &'static str {
        "Clipboard"
    }
    fn category(&self) -> Category {
        Category::Clipboard
    }
    fn status(&self) -> SourceStatus {
        self.status
    }
    fn note(&self) -> String {
        match self.status {
            SourceStatus::Demo => "Demo entries; not your real clipboard".into(),
            SourceStatus::NotWired => {
                "Not wired to Crabby Clipboard store yet; no entries shown".into()
            }
            _ => "Entries supplied by the host app".into(),
        }
    }
    fn items(&self, _query: &str) -> Vec<SearchItem> {
        self.entries
            .iter()
            .enumerate()
            .map(|(i, text)| {
                let title: String = text.chars().take(64).collect();
                let mut it = item(
                    format!("clipboard:{i}"),
                    &title,
                    format!("Clipboard · {} chars · Enter copies", text.chars().count()),
                    Category::Clipboard,
                    &["copy", "paste"],
                    "Clipboard",
                    self.status,
                    ItemAction::CopyText(text.clone()),
                    preview(
                        "Clipboard entry",
                        &[
                            text.as_str(),
                            "Enter copies this entry back to the clipboard.",
                        ],
                        &[
                            ("Category", "Clipboard".into()),
                            ("Source", self.status.label().into()),
                            ("Size", format!("{} chars", text.chars().count())),
                        ],
                    ),
                );
                it.sensitive = looks_sensitive(text);
                it
            })
            .collect()
    }
}

/// Lightweight secret shape check (full detection lives in
/// Crabby Clipboard; duplicated minimal shapes here so agent
/// masking works without a cross-crate dependency).
pub fn looks_sensitive(text: &str) -> bool {
    let t = text.trim();
    const PREFIXES: &[&str] = &[
        "ghp_",
        "gho_",
        "github_pat_",
        "sk-",
        "AKIA",
        "xoxb-",
        "-----BEGIN",
    ];
    if PREFIXES.iter().any(|p| t.starts_with(p)) {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    (lower.contains("api_key") || lower.contains("password") || lower.contains("secret"))
        && t.contains('=')
}

// ---------- files: live bounded scan or demo fixture ----------

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified_unix: i64,
}

pub struct FilesProvider {
    pub entries: Vec<FileEntry>,
    pub status: SourceStatus,
    pub root_label: String,
    pub now_unix: i64,
}

impl FilesProvider {
    /// Real scan: bounded walk (depth, count) of `roots`,
    /// skipping hidden entries and build/VCS noise. Reads
    /// names and metadata only, never file contents.
    pub fn scan(roots: &[PathBuf], max_depth: usize, max_entries: usize, now_unix: i64) -> Self {
        let mut entries = Vec::new();
        for root in roots {
            walk(root, 0, max_depth, max_entries, &mut entries);
            if entries.len() >= max_entries {
                break;
            }
        }
        let root_label = roots
            .iter()
            .map(|r| r.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        Self {
            entries,
            status: SourceStatus::Live,
            root_label,
            now_unix,
        }
    }

    /// Default live roots: home plus the usual document
    /// folders when they exist (subset, not a full-disk index).
    pub fn scan_home(now_unix: i64) -> Self {
        Self::scan(&home_document_roots(), 3, 4000, now_unix)
    }

    pub fn demo(now_unix: i64) -> Self {
        let day = 86_400;
        let mk = |path: &str, is_dir: bool, size: u64, age_days: i64| FileEntry {
            path: PathBuf::from(path),
            is_dir,
            size,
            modified_unix: now_unix - age_days * day,
        };
        Self {
            entries: vec![
                mk("~/Documents/Quarterly report.pdf", false, 2_400_000, 1),
                mk("~/Documents/Search overlay spec.md", false, 18_240, 0),
                mk("~/Documents/Budget 2026.xlsx", false, 96_000, 3),
                mk("~/Downloads/crabbyfiles-setup.zip", false, 14_800_000, 2),
                mk("~/Pictures/Terminal screenshot.png", false, 840_000, 5),
                mk("~/Projects/crabby-search", true, 0, 0),
                mk("~/Projects/terminal-notes.txt", false, 4_096, 7),
                mk("~/Documents/Resume - Roshan.pdf", false, 210_000, 12),
                mk("~/Music/Focus playlist.m3u", false, 2_048, 20),
                mk("~/Documents/Travel itinerary.pdf", false, 320_000, 9),
            ],
            status: SourceStatus::Demo,
            root_label: "demo fixture".into(),
            now_unix,
        }
    }
}

fn walk(dir: &Path, depth: usize, max_depth: usize, max_entries: usize, out: &mut Vec<FileEntry>) {
    if depth > max_depth || out.len() >= max_entries {
        return;
    }
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
    children.sort();
    for path in children {
        if out.len() >= max_entries {
            return;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.starts_with('.')
            || matches!(name.as_str(), "target" | "node_modules" | "__pycache__")
        {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        let modified_unix = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        out.push(FileEntry {
            path: path.clone(),
            is_dir: meta.is_dir(),
            size: meta.len(),
            modified_unix,
        });
        if meta.is_dir() {
            walk(&path, depth + 1, max_depth, max_entries, out);
        }
    }
}

impl Provider for FilesProvider {
    fn id(&self) -> &'static str {
        "files"
    }
    fn label(&self) -> &'static str {
        "Files"
    }
    fn category(&self) -> Category {
        Category::File
    }
    fn status(&self) -> SourceStatus {
        self.status
    }
    fn note(&self) -> String {
        match self.status {
            SourceStatus::Live => format!(
                "Live scan of {} ({} entries, names + metadata only)",
                self.root_label,
                self.entries.len()
            ),
            _ => "Demo fixture files; run without --demo for a live home scan".into(),
        }
    }
    fn items(&self, _query: &str) -> Vec<SearchItem> {
        self.entries
            .iter()
            .map(|e| {
                let name = e
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| e.path.display().to_string());
                let parent = e
                    .path
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                let kind = if e.is_dir {
                    "Folder".to_string()
                } else {
                    e.path
                        .extension()
                        .map(|x| format!("{} file", x.to_string_lossy().to_uppercase()))
                        .unwrap_or_else(|| "File".into())
                };
                let modified = if e.modified_unix > 0 {
                    relative_time(self.now_unix, e.modified_unix)
                } else {
                    "unknown".into()
                };
                item(
                    format!("files:{}", e.path.display()),
                    &name,
                    format!("{kind} · {parent}"),
                    Category::File,
                    &[if e.is_dir { "folder directory" } else { "document" }],
                    "Files",
                    self.status,
                    ItemAction::OpenPath(e.path.display().to_string()),
                    preview(
                        &name,
                        &[
                            &e.path.display().to_string(),
                            "Opening from the overlay needs Crabby Shell / CrabbyFiles integration; Enter explains instead of opening for now.",
                        ],
                        &[
                            ("Category", "File".into()),
                            ("Source", self.status.label().into()),
                            ("Kind", kind),
                            ("Size", if e.is_dir { "-".into() } else { human_size(e.size) }),
                            ("Modified", modified),
                        ],
                    ),
                )
            })
            .collect()
    }
}

// ---------- assembly ----------

/// Demo engine providers: fixture files + demo clipboard,
/// labelled everywhere. Catalogs and calculator are the same
/// as live (they are catalogs by nature).
pub fn demo_providers(now_unix: i64) -> Vec<Box<dyn Provider>> {
    vec![
        Box::new(AppsProvider),
        Box::new(FilesProvider::demo(now_unix)),
        Box::new(SettingsProvider),
        Box::new(ActionsProvider),
        Box::new(CalculatorProvider),
        Box::new(ClipboardProvider::demo()),
    ]
}

/// Default live file roots: home `Documents`/`Downloads`/
/// `Desktop` when they exist, else home itself, else none.
pub fn home_document_roots() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let mut roots = Vec::new();
    if let Some(home) = home {
        for sub in ["Documents", "Downloads", "Desktop"] {
            let p = home.join(sub);
            if p.is_dir() {
                roots.push(p);
            }
        }
        if roots.is_empty() {
            roots.push(home);
        }
    }
    roots
}

/// Live providers: real bounded home scan for files;
/// clipboard honestly not wired; catalogs as labelled.
pub fn live_providers(now_unix: i64, scan_root: Option<PathBuf>) -> Vec<Box<dyn Provider>> {
    let files = match scan_root {
        Some(root) => FilesProvider::scan(&[root], 3, 4000, now_unix),
        None => FilesProvider::scan_home(now_unix),
    };
    vec![
        Box::new(AppsProvider),
        Box::new(files),
        Box::new(SettingsProvider),
        Box::new(ActionsProvider),
        Box::new(CalculatorProvider),
        Box::new(ClipboardProvider::not_wired()),
    ]
}

/// Live providers with the persistent CrabbyFiles index for
/// files (operator + content search, ranked; see
/// `crate::file_search`). With `cache_path`, the index is
/// loaded and incrementally updated instead of re-crawled.
/// Indexing is synchronous here; progress/cancellation are
/// available on `IndexedFilesProvider` directly.
pub fn live_providers_indexed(
    scan_root: Option<PathBuf>,
    cache_path: Option<PathBuf>,
) -> Result<Vec<Box<dyn Provider>>, crabby_core::IndexError> {
    let roots = match scan_root {
        Some(root) => vec![root],
        None => home_document_roots(),
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let files = match cache_path {
        Some(cache) => {
            crate::file_search::IndexedFilesProvider::open_or_build(roots, cache, &|_| {}, &cancel)?
        }
        None => crate::file_search::IndexedFilesProvider::build(roots, &|_| {}, &cancel)?,
    };
    Ok(vec![
        Box::new(AppsProvider),
        Box::new(files),
        Box::new(SettingsProvider),
        Box::new(ActionsProvider),
        Box::new(CalculatorProvider),
        Box::new(ClipboardProvider::not_wired()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Engine;

    const NOW: i64 = 1_797_372_330;

    #[test]
    fn ranking_across_providers() {
        let engine = Engine::new(demo_providers(NOW));
        let results = engine.search("terminal", None, 10, NOW);
        assert_eq!(results[0].item.id, "apps:terminal");
        // Calculator beats everything for math.
        let results = engine.search("128*46", None, 10, NOW);
        assert_eq!(results[0].item.category, Category::Calculator);
        assert!(results[0].item.title.contains("5888"));
        // Prefix scopes.
        let results = engine.search("file:report", None, 10, NOW);
        assert!(results.iter().all(|r| r.item.category == Category::File));
        assert!(results[0].item.title.contains("report"));
        let results = engine.search(">theme", None, 10, NOW);
        assert!(results.iter().all(|r| r.item.category == Category::Action));
        // Keyword match: "wifi" finds the network setting.
        let results = engine.search("wifi", None, 10, NOW);
        assert_eq!(results[0].item.id, "settings:network");
        // Multi-token AND.
        let results = engine.search("crabby terminal", None, 10, NOW);
        assert_eq!(results[0].item.id, "apps:terminal");
        assert!(engine.search("zzzzqq", None, 10, NOW).is_empty());
    }

    #[test]
    fn empty_query_recents_first() {
        let mut engine = Engine::new(demo_providers(NOW));
        engine.history.record("apps:calculator", NOW - 60);
        engine.history.record("apps:terminal", NOW - 3600);
        let results = engine.search("", None, 8, NOW);
        assert_eq!(results[0].item.id, "apps:calculator");
        assert_eq!(results[1].item.id, "apps:terminal");
        // Frecency reorders a near-tie query.
        let mut engine = Engine::new(demo_providers(NOW));
        for _ in 0..8 {
            engine.history.record("settings:search", NOW - 60);
        }
        let results = engine.search("search", None, 10, NOW);
        assert_eq!(results[0].item.id, "settings:search");
    }

    #[test]
    fn live_scan_reads_real_files() {
        let dir = std::env::temp_dir().join(format!("crabby-search-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("alpha-report.txt"), b"hello").unwrap();
        std::fs::write(dir.join("sub/beta.md"), b"# hi").unwrap();
        std::fs::write(dir.join(".hidden"), b"x").unwrap();
        let provider = FilesProvider::scan(&[dir.clone()], 3, 100, NOW);
        assert_eq!(provider.status(), SourceStatus::Live);
        let titles: Vec<String> = provider.items("").iter().map(|i| i.title.clone()).collect();
        assert!(titles.contains(&"alpha-report.txt".to_string()));
        assert!(titles.contains(&"beta.md".to_string()));
        assert!(!titles.contains(&".hidden".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn honest_statuses() {
        let live = live_providers(NOW, Some(PathBuf::from("/nonexistent-crabby-search")));
        let notes: Vec<_> = live.iter().map(|p| (p.id(), p.status())).collect();
        assert!(notes.contains(&("files", SourceStatus::Live)));
        assert!(notes.contains(&("clipboard", SourceStatus::NotWired)));
        assert!(notes.contains(&("apps", SourceStatus::Catalog)));
        assert!(notes.contains(&("calculator", SourceStatus::Live)));
    }
}
