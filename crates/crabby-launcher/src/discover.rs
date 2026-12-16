//! Discovery of installed apps outside the Crabby suite:
//!
//! - Linux: freedesktop `.desktop` files in the XDG application
//!   directories (real filesystem scan, parsed honestly).
//! - Windows: Start Menu folders. `.url` files and exported
//!   shortcut fixtures are parsed for their target; binary `.lnk`
//!   files are listed by name with `launchable == false` because
//!   this crate does not parse the Shell Link binary format yet.
//!   That limit is labelled in the UI, never papered over.
//!
//! Parsers are pure functions over text so fixtures can pin the
//! behavior in tests on any platform.

use std::path::{Path, PathBuf};

use crate::registry::{slugify, AppEntry, AppSource, Category, IconGlyph};

/// Split a freedesktop `Exec=` value into argv: quote handling,
/// backslash escapes inside quotes, and field-code removal
/// (`%f %F %u %U %i %c %k %v %m` dropped, `%%` is a literal `%`).
/// The result is an argv vector; it is never handed to a shell.
pub fn exec_argv(exec: &str) -> Vec<String> {
    let mut argv = Vec::new();
    let mut cur = String::new();
    let mut chars = exec.chars().peekable();
    let mut quoted = false;
    let mut has_token = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                has_token = true;
            }
            '\\' if quoted => {
                if let Some(n) = chars.next() {
                    // Inside quotes, \" \` \$ \\ are escapes; other
                    // backslashes stay literal per the spec.
                    if matches!(n, '"' | '`' | '$' | '\\') {
                        cur.push(n);
                    } else {
                        cur.push('\\');
                        cur.push(n);
                    }
                    has_token = true;
                }
            }
            '%' if !quoted => match chars.next() {
                Some('%') => {
                    cur.push('%');
                    has_token = true;
                }
                // Field code: dropped. A token that was only a
                // field code disappears entirely.
                _ => {}
            },
            c if c.is_whitespace() && !quoted => {
                if has_token || !cur.is_empty() {
                    argv.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            c => {
                cur.push(c);
                has_token = true;
            }
        }
    }
    if has_token || !cur.is_empty() {
        argv.push(cur);
    }
    argv.into_iter().filter(|a| !a.is_empty()).collect()
}

/// Parse one `.desktop` file's `[Desktop Entry]` group into a
/// registry entry. `id_stem` is the file stem (desktop-file id).
/// Returns `None` for non-Application entries, `NoDisplay` /
/// `Hidden` entries, and entries missing `Name` or `Exec`.
pub fn parse_desktop_entry(text: &str, id_stem: &str) -> Option<AppEntry> {
    let mut in_entry = false;
    let (mut name, mut exec, mut icon, mut comment, mut cats, mut keywords) = (
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
    );
    let (mut typ, mut nodisplay, mut hidden, mut terminal) = (String::new(), false, false, false);
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') || line.is_empty() {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        // Localized keys (Name[de]=...) are ignored; the plain
        // key is the canonical name in this model.
        if k.contains('[') {
            continue;
        }
        match k {
            "Name" if name.is_empty() => name = v.into(),
            "Exec" => exec = v.into(),
            "Icon" => icon = v.into(),
            "Comment" if comment.is_empty() => comment = v.into(),
            "Categories" => cats = v.into(),
            "Keywords" => keywords = v.replace(';', " "),
            "Type" => typ = v.into(),
            "NoDisplay" => nodisplay = v == "true",
            "Hidden" => hidden = v == "true",
            "Terminal" => terminal = v == "true",
            _ => {}
        }
    }
    if name.is_empty() || exec.is_empty() || nodisplay || hidden {
        return None;
    }
    if !typ.is_empty() && typ != "Application" {
        return None;
    }
    let argv = exec_argv(&exec);
    if argv.is_empty() {
        return None;
    }
    Some(AppEntry {
        id: format!("desktop:{}", slugify(id_stem)),
        name,
        description: comment,
        category: Category::from_desktop_categories(&cats),
        keywords: keywords.to_lowercase(),
        argv,
        icon: IconGlyph::Generic,
        icon_name: icon,
        source: AppSource::DesktopFile,
        terminal,
        launchable: true,
        note: if terminal {
            "Runs in a terminal.".into()
        } else {
            String::new()
        },
    })
}

/// XDG application directories, most specific first.
pub fn desktop_app_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(home) = std::env::var("XDG_DATA_HOME") {
        if !home.is_empty() {
            dirs.push(PathBuf::from(home).join("applications"));
        }
    } else if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    let xdg =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for d in xdg.split(':').filter(|s| !s.is_empty()) {
        dirs.push(Path::new(d).join("applications"));
    }
    dirs
}

/// Scan directories for `.desktop` files (one level; XDG also
/// allows subdirectories, which are scanned one level deep).
/// Earlier directories win on duplicate desktop-file ids, per
/// the freedesktop precedence rule.
pub fn discover_desktop_in_dirs(dirs: &[PathBuf]) -> Vec<AppEntry> {
    let mut out: Vec<AppEntry> = Vec::new();
    let scan = |dir: &Path, out: &mut Vec<AppEntry>| {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if p.is_dir() {
                continue;
            }
            if p.extension().is_some_and(|x| x == "desktop") {
                let stem = p
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if out
                    .iter()
                    .any(|a| a.id == format!("desktop:{}", slugify(&stem)))
                {
                    continue;
                }
                if let Ok(text) = std::fs::read_to_string(&p) {
                    if let Some(app) = parse_desktop_entry(&text, &stem) {
                        out.push(app);
                    }
                }
            }
        }
    };
    for dir in dirs {
        scan(dir, &mut out);
        if let Ok(rd) = std::fs::read_dir(dir) {
            let mut subs: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            subs.sort();
            for sub in subs {
                scan(&sub, &mut out);
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// Discover installed apps from the XDG application directories.
pub fn discover_desktop_apps() -> Vec<AppEntry> {
    discover_desktop_in_dirs(&desktop_app_dirs())
}

// ---------- Windows Start Menu model ----------

/// Per-user and all-users Start Menu program folders, from the
/// standard environment variables. Empty when neither is set
/// (for example on Linux), which the UI labels honestly.
pub fn start_menu_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.is_empty() {
            dirs.push(
                PathBuf::from(appdata)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
    }
    if let Ok(program_data) = std::env::var("ProgramData") {
        if !program_data.is_empty() {
            dirs.push(
                PathBuf::from(program_data)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
    }
    dirs
}

/// Parse a Windows Internet Shortcut (`.url`) file. The target
/// is a URL, launched through the registered handler by the OS;
/// here it is modelled as argv `["<url>"]` with a note, and the
/// launch plan refuses non-program targets (see `launch`).
pub fn parse_url_shortcut(text: &str, name: &str) -> Option<AppEntry> {
    let mut url = String::new();
    for line in text.lines() {
        if let Some((k, v)) = line.trim().split_once('=') {
            if k.trim().eq_ignore_ascii_case("URL") {
                url = v.trim().into();
            }
        }
    }
    if url.is_empty() || name.trim().is_empty() {
        return None;
    }
    Some(AppEntry {
        id: format!("startmenu:{}", slugify(name)),
        name: name.trim().to_string(),
        description: url.clone(),
        category: Category::Internet,
        keywords: "web link url".into(),
        argv: vec![url],
        icon: IconGlyph::Globe,
        icon_name: String::new(),
        source: AppSource::StartMenu,
        terminal: false,
        launchable: false,
        note: "Web shortcut: opens through the OS URL handler, not spawned directly.".into(),
    })
}

/// Parse an exported shortcut fixture: the plain-text form a
/// Start Menu export produces (`Name=`, `Target=`, `Arguments=`,
/// `Comment=`, `Folder=` lines). This is the testable model of a
/// `.lnk` target until the binary Shell Link format is parsed.
pub fn parse_shortcut_fixture(text: &str) -> Option<AppEntry> {
    let (mut name, mut target, mut args, mut comment, mut folder) = (
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
    );
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k.trim().to_ascii_lowercase().as_str() {
            "name" => name = v.trim().into(),
            "target" | "targetpath" => target = v.trim().into(),
            "arguments" | "args" => args = v.trim().into(),
            "comment" | "description" => comment = v.trim().into(),
            "folder" => folder = v.trim().into(),
            _ => {}
        }
    }
    if name.is_empty() || target.is_empty() {
        return None;
    }
    let mut argv = vec![target];
    argv.extend(split_windows_args(&args));
    Some(AppEntry {
        id: format!("startmenu:{}", slugify(&name)),
        name,
        description: comment,
        category: Category::from_label(&folder).unwrap_or(Category::Other),
        keywords: folder.to_lowercase(),
        argv,
        icon: IconGlyph::Generic,
        icon_name: String::new(),
        source: AppSource::StartMenu,
        terminal: false,
        launchable: true,
        note: String::new(),
    })
}

/// Split a Windows argument string into argv (double-quote
/// grouping, `\"` escape). Used for shortcut `Arguments=`.
pub fn split_windows_args(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = args.chars().peekable();
    let mut quoted = false;
    let mut has = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
                has = true;
            }
            '"' => {
                quoted = !quoted;
                has = true;
            }
            c if c.is_whitespace() && !quoted => {
                if has || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// A `.lnk` seen on disk whose binary target was not parsed:
/// listed by name, honestly not launchable from here.
pub fn lnk_placeholder(name: &str, folder: &str) -> AppEntry {
    AppEntry {
        id: format!("startmenu:{}", slugify(name)),
        name: name.trim().to_string(),
        description: if folder.is_empty() {
            "Start Menu shortcut".into()
        } else {
            format!("Start Menu shortcut in {folder}")
        },
        category: Category::from_label(folder).unwrap_or(Category::Other),
        keywords: folder.to_lowercase(),
        argv: Vec::new(),
        icon: IconGlyph::Generic,
        icon_name: String::new(),
        source: AppSource::StartMenu,
        terminal: false,
        launchable: false,
        note: "Shortcut target not parsed yet (.lnk binary format); listed for discovery only."
            .into(),
    }
}

/// Scan Start Menu folders recursively for `.url` shortcuts
/// (parsed), exported `.shortcut` fixtures (parsed) and `.lnk`
/// files (name-only placeholders). The immediate subfolder name
/// is used as the category hint.
pub fn discover_start_menu_in_dirs(dirs: &[PathBuf]) -> Vec<AppEntry> {
    fn walk(dir: &Path, folder: &str, depth: usize, out: &mut Vec<AppEntry>) {
        if depth > 4 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if p.is_dir() {
                let sub = p
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                walk(&p, &sub, depth + 1, out);
                continue;
            }
            let stem = p
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let ext = p
                .extension()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let entry = match ext.as_str() {
                "url" => std::fs::read_to_string(&p)
                    .ok()
                    .and_then(|t| parse_url_shortcut(&t, &stem)),
                "shortcut" => std::fs::read_to_string(&p)
                    .ok()
                    .and_then(|t| parse_shortcut_fixture(&t)),
                "lnk" => Some(lnk_placeholder(&stem, folder)),
                _ => None,
            };
            if let Some(e) = entry {
                if !out.iter().any(|a| a.id == e.id) {
                    out.push(e);
                }
            }
        }
    }
    let mut out = Vec::new();
    for dir in dirs {
        walk(dir, "", 0, &mut out);
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// Discover Start Menu entries from the standard folders.
pub fn discover_start_menu_apps() -> Vec<AppEntry> {
    discover_start_menu_in_dirs(&start_menu_dirs())
}

/// Demo discovered-app fixtures, used only in `--demo` / render
/// QA and labelled `DemoFixture` so the UI can say so. These are
/// parsed through the real parsers, not hand-built entries.
pub fn demo_discovered_fixtures() -> Vec<AppEntry> {
    let desktop_fixtures: &[(&str, &str)] = &[
        (
            "firefox",
            "[Desktop Entry]\nType=Application\nName=Firefox\nComment=Browse the web\nExec=firefox %u\nIcon=firefox\nCategories=Network;WebBrowser;\nKeywords=web;browser;internet;\n",
        ),
        (
            "libreoffice-writer",
            "[Desktop Entry]\nType=Application\nName=LibreOffice Writer\nComment=Word processor\nExec=libreoffice --writer %U\nIcon=libreoffice-writer\nCategories=Office;WordProcessor;\n",
        ),
        (
            "gimp",
            "[Desktop Entry]\nType=Application\nName=GIMP\nComment=Image editor\nExec=gimp %F\nIcon=gimp\nCategories=Graphics;RasterGraphics;\n",
        ),
        (
            "htop",
            "[Desktop Entry]\nType=Application\nName=htop\nComment=Process viewer\nExec=htop\nIcon=htop\nCategories=System;Monitor;\nTerminal=true\n",
        ),
    ];
    let mut out: Vec<AppEntry> = desktop_fixtures
        .iter()
        .filter_map(|(stem, text)| parse_desktop_entry(text, stem))
        .collect();
    if let Some(mut e) = parse_shortcut_fixture(
        "Name=Example Notes\nTarget=C:\\Program Files\\Example\\notes.exe\nArguments=--profile \"My Notes\"\nComment=Start Menu fixture\nFolder=Productivity\n",
    ) {
        e.source = AppSource::DemoFixture;
        out.push(e);
    }
    for e in &mut out {
        if e.source == AppSource::DesktopFile {
            e.source = AppSource::DemoFixture;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_parse_and_field_codes() {
        let text = "[Desktop Entry]\nType=Application\nName=Firefox\nName[de]=Firefox DE\nComment=Browse the web\nExec=firefox --new-window %u\nIcon=firefox\nCategories=Network;WebBrowser;\nKeywords=web;browser;\n";
        let app = parse_desktop_entry(text, "firefox").unwrap();
        assert_eq!(app.id, "desktop:firefox");
        assert_eq!(app.name, "Firefox");
        assert_eq!(app.argv, vec!["firefox", "--new-window"]);
        assert_eq!(app.category, Category::Internet);
        assert!(app.launchable);

        // Quoted program with spaces, %% literal, %i dropped.
        let text =
            "[Desktop Entry]\nName=Odd App\nExec=\"/opt/my app/run\" --title \"a b\" 100%% %i\n";
        let app = parse_desktop_entry(text, "odd").unwrap();
        assert_eq!(app.argv, vec!["/opt/my app/run", "--title", "a b", "100%"]);

        // Hidden / NoDisplay / non-application / missing fields.
        assert!(
            parse_desktop_entry("[Desktop Entry]\nName=X\nExec=x\nNoDisplay=true\n", "x").is_none()
        );
        assert!(parse_desktop_entry("[Desktop Entry]\nType=Link\nName=X\nExec=x\n", "x").is_none());
        assert!(parse_desktop_entry("[Desktop Entry]\nName=X\n", "x").is_none());
        // Keys outside [Desktop Entry] do not leak in.
        assert!(parse_desktop_entry("[Desktop Action new]\nName=X\nExec=x\n", "x").is_none());
    }

    #[test]
    fn start_menu_fixtures() {
        let url = parse_url_shortcut(
            "[InternetShortcut]\nURL=https://example.com/\n",
            "Example Site",
        )
        .unwrap();
        assert_eq!(url.source, AppSource::StartMenu);
        assert!(!url.launchable);
        assert!(url.note.contains("URL handler"));

        let fx = parse_shortcut_fixture(
            "Name=Example Notes\nTarget=C:\\Program Files\\Example\\notes.exe\nArguments=--profile \"My Notes\" --safe\nComment=Notes app\nFolder=Productivity\n",
        )
        .unwrap();
        assert_eq!(
            fx.argv,
            vec![
                "C:\\Program Files\\Example\\notes.exe",
                "--profile",
                "My Notes",
                "--safe"
            ]
        );
        assert_eq!(fx.category, Category::Productivity);
        assert!(fx.launchable);

        let lnk = lnk_placeholder("Some App", "Utilities");
        assert!(!lnk.launchable);
        assert!(lnk.argv.is_empty());
        assert!(lnk.note.contains("not parsed"));
    }

    #[test]
    fn discover_in_temp_dirs() {
        let base =
            std::env::temp_dir().join(format!("crabby-launcher-test-{}", std::process::id()));
        let apps = base.join("applications");
        let menu = base.join("Programs").join("Utilities");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::create_dir_all(&menu).unwrap();
        std::fs::write(
            apps.join("demo-one.desktop"),
            "[Desktop Entry]\nName=Demo One\nExec=demo-one\nCategories=Utility;\n",
        )
        .unwrap();
        std::fs::write(apps.join("ignore.txt"), "Name=Nope\n").unwrap();
        std::fs::write(
            menu.join("Site.url"),
            "[InternetShortcut]\nURL=https://example.com/\n",
        )
        .unwrap();
        std::fs::write(menu.join("Legacy App.lnk"), b"binary").unwrap();

        let found = discover_desktop_in_dirs(std::slice::from_ref(&apps));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Demo One");

        let menu_found = discover_start_menu_in_dirs(&[base.join("Programs")]);
        assert_eq!(menu_found.len(), 2);
        assert!(menu_found.iter().any(|a| a.name == "Site"));
        let legacy = menu_found.iter().find(|a| a.name == "Legacy App").unwrap();
        assert!(!legacy.launchable);
        assert_eq!(legacy.category, Category::Utilities);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn demo_fixtures_parse_through_real_parsers() {
        let fixtures = demo_discovered_fixtures();
        assert_eq!(fixtures.len(), 5);
        assert!(fixtures.iter().all(|a| a.source == AppSource::DemoFixture));
        let htop = fixtures.iter().find(|a| a.name == "htop").unwrap();
        assert!(htop.terminal);
    }
}
