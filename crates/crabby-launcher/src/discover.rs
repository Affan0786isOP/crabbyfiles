//! Discovery of installed apps outside the Crabby suite:
//!
//! - Linux: freedesktop `.desktop` files in the XDG application
//!   directories (real filesystem scan, parsed honestly).
//! - Windows: Start Menu folders. `.url` files and exported
//!   shortcut fixtures are parsed for their target, and binary
//!   `.lnk` files are parsed with the pure-Rust Shell Link
//!   parser in [`crate::lnk`]. A parsed `.lnk` shows its real
//!   target (and working directory / icon location); it is
//!   launchable only when the shell-free spawner can run that
//!   target directly — documents, batch files, network targets,
//!   elevation requests and the like stay honestly
//!   non-launchable with the reason in the entry note, as do
//!   malformed `.lnk` files, which are listed by name only.
//!
//! Parsers are pure functions over text/bytes so fixtures can
//! pin the behavior in tests on any platform.

use std::path::{Path, PathBuf};

use crate::lnk::{parse_lnk, MAX_LNK_BYTES};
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
        working_dir: None,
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
        working_dir: None,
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
/// `Comment=`, `Folder=` lines). Kept alongside the binary
/// `.lnk` parser for exports that only carry the text form.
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
        working_dir: None,
        icon: IconGlyph::Generic,
        icon_name: String::new(),
        source: AppSource::StartMenu,
        terminal: false,
        launchable: true,
        note: String::new(),
    })
}

/// Split a Windows argument string into argv, following the
/// `CommandLineToArgvW` rules the target program will apply:
/// double quotes group, and backslashes are literal except
/// before a quote (`2n` backslashes + quote = `n` backslashes
/// and a delimiter, `2n+1` = `n` backslashes and a literal
/// quote). Used for shortcut `Arguments=`. The result is argv
/// data only; it is never handed to a shell.
pub fn split_windows_args(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = args.chars().peekable();
    let mut quoted = false;
    let mut has = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let mut count = 1;
                while chars.peek() == Some(&'\\') {
                    chars.next();
                    count += 1;
                }
                if chars.peek() == Some(&'"') {
                    chars.next();
                    for _ in 0..count / 2 {
                        cur.push('\\');
                    }
                    if count % 2 == 1 {
                        cur.push('"');
                    } else {
                        quoted = !quoted;
                    }
                } else {
                    for _ in 0..count {
                        cur.push('\\');
                    }
                }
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

/// A `.lnk` seen on disk whose binary target could not be
/// parsed (malformed, truncated or over the size cap): listed
/// by name, honestly not launchable from here.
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
        working_dir: None,
        icon: IconGlyph::Generic,
        icon_name: String::new(),
        source: AppSource::StartMenu,
        terminal: false,
        launchable: false,
        note: "Shortcut target could not be parsed (malformed or unsupported .lnk); listed for discovery only."
            .into(),
    }
}

/// Expand `%VAR%` environment references in a shortcut path,
/// one pass, case-insensitively (Windows variable names are
/// case-insensitive). Returns the expanded string and whether
/// any reference could not be resolved; unresolved references
/// are left in place so the detail strip shows the real stored
/// target, and the caller marks the entry not launchable.
fn expand_env_vars(s: &str) -> (String, bool) {
    let mut out = String::with_capacity(s.len());
    let mut unresolved = false;
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            out.push_str(&rest[start..]);
            return (out, unresolved);
        };
        let name = &after[..end];
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '(' | ')' | '-' | ' '))
        {
            out.push('%');
            rest = after;
            continue;
        }
        let value = std::env::var(name).ok().or_else(|| {
            std::env::vars_os()
                .find(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case(name))
                .map(|(_, v)| v.to_string_lossy().into_owned())
        });
        match value {
            Some(v) if !v.is_empty() => out.push_str(&v),
            _ => {
                unresolved = true;
                out.push('%');
                out.push_str(name);
                out.push('%');
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    (out, unresolved)
}

/// True for drive-letter (`C:\...`), UNC (`\\server\share`) and
/// rooted (`\...`, `/...`) Windows paths.
fn is_windows_absolute(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || s.starts_with("\\\\")
        || s.starts_with('\\')
        || s.starts_with('/')
}

/// Resolve a stored relative target against the folder holding
/// the `.lnk`, lexically (`.` / `..` folded, no filesystem
/// access, symlinks not followed).
fn resolve_relative(lnk_dir: &Path, relative: &str) -> String {
    let base = lnk_dir.to_string_lossy();
    let sep = if base.contains('\\') { '\\' } else { '/' };
    let mut comps: Vec<String> = base
        .split(['\\', '/'])
        .filter(|c| !c.is_empty())
        .map(str::to_string)
        .collect();
    // A drive letter or UNC server/share pair cannot be popped
    // past by `..`.
    let floor = if comps.first().is_some_and(|c| c.ends_with(':')) {
        1
    } else if base.starts_with("\\\\") {
        2.min(comps.len())
    } else {
        0
    };
    for comp in relative.split(['\\', '/']) {
        match comp {
            "" | "." => {}
            ".." => {
                if comps.len() > floor {
                    comps.pop();
                }
            }
            other => comps.push(other.to_string()),
        }
    }
    let joined = comps.join(&sep.to_string());
    if base.starts_with("\\\\") {
        format!("\\\\{joined}")
    } else if comps.first().is_some_and(|c| c.ends_with(':')) {
        // `C:` + components; the root separator matters.
        let (drive, rest) = joined.split_at(2.min(joined.len()));
        if rest.is_empty() {
            format!("{drive}{sep}")
        } else {
            format!("{drive}{sep}{}", rest.trim_start_matches(['\\', '/']))
        }
    } else if base.starts_with('/') || base.starts_with('\\') {
        format!("{sep}{joined}")
    } else {
        joined
    }
}

fn target_basename(target: &str) -> &str {
    target.rsplit(['\\', '/']).next().unwrap_or(target)
}

/// Parse a binary `.lnk` shortcut into a registry entry. `name`
/// is the file stem, `folder` the Start Menu subfolder hint and
/// `lnk_dir` the folder holding the `.lnk` (used to resolve a
/// stored relative path). Returns `None` when the bytes are not
/// a parseable Shell Link; discovery then lists a placeholder.
///
/// The entry always shows the parsed target in its argv/detail.
/// It is `launchable` only when the shell-free spawner can run
/// the target directly: a local `.exe`/`.com` program (after
/// environment expansion and relative resolution) with no
/// elevation request. Documents, folders, batch/installer
/// targets, network targets, protocol targets, advertised MSI
/// shortcuts and unresolved environment references are shown
/// honestly as not launchable here, with the reason in `note`.
pub fn parse_lnk_shortcut(
    bytes: &[u8],
    name: &str,
    folder: &str,
    lnk_dir: Option<&Path>,
) -> Option<AppEntry> {
    if name.trim().is_empty() {
        return None;
    }
    let lnk = parse_lnk(bytes)?;

    // Pick the target: LinkInfo first, stored relative path as
    // the fallback (resolved against the .lnk folder if known).
    let mut reasons: Vec<String> = Vec::new();
    let raw_target = if let Some(t) = &lnk.target {
        Some(t.clone())
    } else if let Some(rel) = &lnk.relative_path {
        if is_windows_absolute(rel) {
            Some(rel.clone())
        } else if let Some(dir) = lnk_dir {
            Some(resolve_relative(dir, rel))
        } else {
            reasons
                .push("its target is a relative path and the shortcut location is unknown".into());
            Some(rel.clone())
        }
    } else {
        reasons.push(
            "it has no local or relative target path (ID-list-only shortcuts are not resolved)"
                .into(),
        );
        None
    };

    let (target, target_unresolved_env) = match &raw_target {
        Some(t) => {
            let (expanded, unresolved) = expand_env_vars(t);
            (Some(expanded), unresolved)
        }
        None => (None, false),
    };
    let (working_dir, working_unresolved_env) = match &lnk.working_directory {
        Some(w) => {
            let (expanded, unresolved) = expand_env_vars(w);
            (Some(expanded), unresolved)
        }
        None => (None, false),
    };
    let icon_name = lnk
        .icon_location
        .as_deref()
        .map(|i| expand_env_vars(i).0)
        .unwrap_or_default();

    if let Some(t) = &target {
        if lnk.run_as_user {
            reasons
                .push("it asks to run elevated (RunAsUser), which the launcher does not do".into());
        }
        if lnk.has_darwin_id {
            reasons.push(
                "it is an advertised MSI shortcut whose real target is resolved by Windows Installer"
                    .into(),
            );
        }
        if lnk.target_is_network {
            reasons
                .push("its target is on a network share, which the launcher does not spawn".into());
        }
        if target_unresolved_env {
            reasons.push("its target contains an environment variable that is not set here".into());
        }
        if working_unresolved_env {
            reasons.push(
                "its working directory contains an environment variable that is not set here"
                    .into(),
            );
        }
        if t.contains("://")
            || (t.contains(':') && !is_windows_absolute(t) && !t.starts_with("\\\\"))
        {
            reasons.push(
                "its target is a protocol/URL handled by the OS, not spawned directly".into(),
            );
        } else {
            let base = target_basename(t);
            let ext = base
                .rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .unwrap_or_default();
            if ext != "exe" && ext != "com" {
                reasons.push(format!(
                    "its target ({base}) is not a directly spawnable program; the OS handler would open it"
                ));
            }
        }
        if t.contains('"') {
            reasons.push("its target path contains a quote character".into());
        }
    }

    let launchable = target.is_some() && reasons.is_empty();
    let mut argv: Vec<String> = Vec::new();
    if let Some(t) = &target {
        argv.push(t.clone());
        if let Some(args) = &lnk.arguments {
            argv.extend(split_windows_args(args));
        }
    }

    let mut note = if launchable {
        "Parsed .lnk target.".to_string()
    } else if target.is_some() {
        format!(
            "Parsed .lnk target, not launchable here: {}.",
            reasons.join("; ")
        )
    } else {
        format!("Parsed .lnk, not launchable here: {}.", reasons.join("; "))
    };
    if let Some(w) = &working_dir {
        note.push_str(&format!(" Working directory: {w}."));
    }
    if !icon_name.is_empty() {
        note.push_str(&format!(" Icon: {icon_name}."));
    }

    let description = lnk.name.clone().unwrap_or_else(|| {
        if folder.is_empty() {
            "Start Menu shortcut".into()
        } else {
            format!("Start Menu shortcut in {folder}")
        }
    });
    let mut keywords = format!("{} lnk shortcut", folder.to_lowercase());
    if let Some(t) = &target {
        keywords.push(' ');
        keywords.push_str(&target_basename(t).to_lowercase());
    }

    Some(AppEntry {
        id: format!("startmenu:{}", slugify(name)),
        name: name.trim().to_string(),
        description,
        category: Category::from_label(folder).unwrap_or(Category::Other),
        keywords,
        argv,
        working_dir,
        icon: IconGlyph::Generic,
        icon_name,
        source: AppSource::StartMenu,
        terminal: false,
        launchable,
        note,
    })
}

/// Read and parse one `.lnk` file from disk, capped at
/// [`MAX_LNK_BYTES`]; unreadable, oversized or malformed files
/// degrade to the honest name-only placeholder.
fn lnk_entry_from_disk(path: &Path, name: &str, folder: &str) -> AppEntry {
    use std::io::Read;
    let parsed = std::fs::File::open(path).ok().and_then(|f| {
        let mut buf = Vec::new();
        f.take((MAX_LNK_BYTES + 1) as u64)
            .read_to_end(&mut buf)
            .ok()?;
        if buf.len() > MAX_LNK_BYTES {
            return None;
        }
        parse_lnk_shortcut(&buf, name, folder, path.parent())
    });
    parsed.unwrap_or_else(|| lnk_placeholder(name, folder))
}

/// Scan Start Menu folders recursively for `.url` shortcuts
/// (parsed), exported `.shortcut` fixtures (parsed) and `.lnk`
/// files (binary-parsed; malformed ones degrade to name-only
/// placeholders). The immediate subfolder name is used as the
/// category hint.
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
                "lnk" => Some(lnk_entry_from_disk(&p, &stem, folder)),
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
    if let Some(mut e) = parse_lnk_shortcut(
        &crate::lnk::demo_lnk_bytes(),
        "Example Shortcut",
        "Productivity",
        None,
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
        assert!(lnk.note.contains("could not be parsed"));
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
        std::fs::write(
            menu.join("Legacy App.lnk"),
            crate::lnk::build_lnk(&crate::lnk::LnkFixture {
                unicode: true,
                local_base: Some("C:\\Legacy\\legacy.exe"),
                common_suffix: Some(""),
                arguments: Some("--old"),
                ..crate::lnk::LnkFixture::default()
            }),
        )
        .unwrap();
        std::fs::write(menu.join("Broken.lnk"), b"binary").unwrap();

        let found = discover_desktop_in_dirs(std::slice::from_ref(&apps));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Demo One");

        let menu_found = discover_start_menu_in_dirs(&[base.join("Programs")]);
        assert_eq!(menu_found.len(), 3);
        assert!(menu_found.iter().any(|a| a.name == "Site"));
        let legacy = menu_found.iter().find(|a| a.name == "Legacy App").unwrap();
        assert!(legacy.launchable);
        assert_eq!(legacy.argv, vec!["C:\\Legacy\\legacy.exe", "--old"]);
        assert_eq!(legacy.category, Category::Utilities);
        let broken = menu_found.iter().find(|a| a.name == "Broken").unwrap();
        assert!(!broken.launchable);
        assert!(broken.argv.is_empty());
        assert!(broken.note.contains("could not be parsed"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn lnk_entry_launchable_and_honest_refusals() {
        use crate::lnk::{build_lnk, LnkFixture};
        let entry = |fx: LnkFixture<'_>| {
            let bytes = build_lnk(&fx);
            parse_lnk_shortcut(&bytes, "Tool", "Utilities", None).unwrap_or_else(|| {
                panic!(
                    "fixture did not parse: local={:?} network={:?} relative={:?} bytes={}",
                    fx.local_base,
                    fx.network_name,
                    fx.relative_path,
                    bytes.len()
                )
            })
        };

        // Plain local .exe with args/working dir/icon: launchable,
        // target and extras shown, working dir carried for the plan.
        let e = entry(LnkFixture {
            unicode: true,
            local_base: Some("C:\\Apps\\tool.exe"),
            common_suffix: Some(""),
            name: Some("The tool"),
            working_directory: Some("C:\\Apps"),
            arguments: Some("--profile \"My Notes\""),
            icon_location: Some("C:\\Apps\\tool.exe,0"),
            ..LnkFixture::default()
        });
        assert!(e.launchable);
        assert_eq!(e.argv, vec!["C:\\Apps\\tool.exe", "--profile", "My Notes"]);
        assert_eq!(e.working_dir.as_deref(), Some("C:\\Apps"));
        assert_eq!(e.icon_name, "C:\\Apps\\tool.exe,0");
        assert_eq!(e.description, "The tool");
        assert!(e.note.contains("Parsed .lnk target"));
        assert!(crate::launch::plan_for(&e, &[]).is_ok());

        // Document / batch targets: target shown, not launchable.
        for target in [
            "C:\\Docs\\report.docx",
            "C:\\Apps\\run.bat",
            "C:\\Apps\\setup.msi",
        ] {
            let e = entry(LnkFixture {
                local_base: Some(target),
                common_suffix: Some(""),
                ..LnkFixture::default()
            });
            assert!(!e.launchable, "{target}");
            assert_eq!(e.argv, vec![target]);
            assert!(e.note.contains("not launchable here"), "{}", e.note);
            assert!(crate::launch::plan_for(&e, &[]).is_err());
        }

        // Elevation, advertised MSI and network targets refuse.
        let e = entry(LnkFixture {
            local_base: Some("C:\\Apps\\tool.exe"),
            common_suffix: Some(""),
            run_as_user: true,
            ..LnkFixture::default()
        });
        assert!(!e.launchable && e.note.contains("elevated"));
        let e = entry(LnkFixture {
            local_base: Some("C:\\Apps\\tool.exe"),
            common_suffix: Some(""),
            has_darwin_id: true,
            ..LnkFixture::default()
        });
        assert!(!e.launchable && e.note.contains("MSI"));
        let e = entry(LnkFixture {
            network_name: Some("\\\\server\\share"),
            common_suffix: Some("tool.exe"),
            ..LnkFixture::default()
        });
        assert!(!e.launchable && e.note.contains("network share"));
        assert_eq!(e.argv, vec!["\\\\server\\share\\tool.exe"]);

        // Unresolved environment variable: shown as stored, refused.
        let e = entry(LnkFixture {
            local_base: Some("%CRABBY_NO_SUCH_VAR_XYZ%\\tool.exe"),
            common_suffix: Some(""),
            ..LnkFixture::default()
        });
        assert!(!e.launchable && e.note.contains("environment variable"));
        assert_eq!(e.argv, vec!["%CRABBY_NO_SUCH_VAR_XYZ%\\tool.exe"]);

        // Resolved environment variable expands and can launch.
        let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        if std::env::var(var).is_ok() {
            let target = format!("%{var}%\\tool.exe");
            let e = entry(LnkFixture {
                local_base: Some(&target),
                common_suffix: Some(""),
                ..LnkFixture::default()
            });
            assert!(e.launchable, "{}", e.note);
            assert!(!e.argv[0].contains('%'));
        }

        // ID-list-only shortcut: parsed, but no target to show.
        let e = entry(LnkFixture {
            id_list: true,
            name: Some("Mystery"),
            ..LnkFixture::default()
        });
        assert!(!e.launchable && e.argv.is_empty());
        assert!(e.note.contains("ID-list-only"));

        // Malformed bytes are not an entry at all (placeholder path).
        assert!(parse_lnk_shortcut(b"binary", "Tool", "", None).is_none());
        assert!(parse_lnk_shortcut(&[], "Tool", "", None).is_none());
    }

    #[test]
    fn lnk_relative_target_resolution() {
        use crate::lnk::{build_lnk, LnkFixture};
        let bytes = build_lnk(&LnkFixture {
            relative_path: Some("..\\Apps\\tool.exe"),
            ..LnkFixture::default()
        });
        // Resolved against the folder holding the .lnk.
        let e = parse_lnk_shortcut(
            &bytes,
            "Tool",
            "",
            Some(Path::new("C:\\Users\\x\\Start Menu\\Programs")),
        )
        .unwrap();
        assert!(e.launchable, "{}", e.note);
        assert_eq!(e.argv, vec!["C:\\Users\\x\\Start Menu\\Apps\\tool.exe"]);
        // Without a known location it is shown but not launched.
        let e = parse_lnk_shortcut(&bytes, "Tool", "", None).unwrap();
        assert!(!e.launchable);
        assert_eq!(e.argv, vec!["..\\Apps\\tool.exe"]);
        assert!(e.note.contains("relative path"));
    }

    #[test]
    fn windows_args_splitting_rules() {
        assert_eq!(
            split_windows_args("--profile \"My Notes\" --safe"),
            vec!["--profile", "My Notes", "--safe"]
        );
        // Backslashes are literal except before a quote.
        assert_eq!(split_windows_args("C:\\Apps\\tool"), vec!["C:\\Apps\\tool"]);
        assert_eq!(split_windows_args("\\\"quoted\\\""), vec!["\"quoted\""]);
        assert_eq!(
            split_windows_args("\"C:\\Program Files\\\\\""),
            vec!["C:\\Program Files\\"]
        );
        assert_eq!(split_windows_args("\"\" x"), vec!["", "x"]);
        assert!(split_windows_args("   ").is_empty());
    }

    #[test]
    fn demo_fixtures_parse_through_real_parsers() {
        let fixtures = demo_discovered_fixtures();
        assert_eq!(fixtures.len(), 6);
        assert!(fixtures.iter().all(|a| a.source == AppSource::DemoFixture));
        let htop = fixtures.iter().find(|a| a.name == "htop").unwrap();
        assert!(htop.terminal);
        // The demo .lnk went through the real binary parser.
        let lnk = fixtures
            .iter()
            .find(|a| a.name == "Example Shortcut")
            .unwrap();
        assert!(lnk.launchable);
        assert_eq!(
            lnk.argv,
            vec![
                "C:\\Program Files\\Example\\shortcut.exe",
                "--profile",
                "My Notes"
            ]
        );
        assert_eq!(
            lnk.working_dir.as_deref(),
            Some("C:\\Program Files\\Example")
        );
    }
}
