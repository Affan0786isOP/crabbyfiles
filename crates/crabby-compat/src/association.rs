//! `.exe` (and friends) file association: what happens when the
//! user double-clicks a Windows program in CrabbyFiles.
//!
//! Real parts: the decision function classifies the actual file
//! (structural PE/MSI check from `detection`), resolves `.lnk`
//! shortcuts by parsing the shortcut format, reads the system's
//! current `mimeapps.list` defaults from injectable config dirs,
//! and can install Crabby's association into a caller-supplied
//! config directory (writing `applications/crabby-compat.desktop`
//! and patching `mimeapps.list` there — never the real home
//! unless the caller passes it after user confirmation).
//!
//! Honest limits: installing an association does not launch
//! anything; the decision returns what *should* happen. The CLI
//! `open` target is a dry-run plan unless `--execute` is given,
//! and only a Launch decision may execute (through the same
//! guarded plan/execute path as `run`). A renamed text file
//! with an `.exe` extension is rejected, not launched.

use crate::detection::{classify_windows_binary, BinaryKind, PeArch};
use crate::profile::ProfileStore;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handler {
    /// Crabby compatibility (profile + runtime plan).
    CrabbyCompat,
    /// Always ask the user first.
    Ask,
    /// Route to the seamless VM instead of Wine/Proton.
    SeamlessVm,
    /// Do not open with any compatibility handler.
    None,
}

impl Handler {
    pub fn label(self) -> &'static str {
        match self {
            Self::CrabbyCompat => "Crabby Compatibility",
            Self::Ask => "Ask each time",
            Self::SeamlessVm => "Seamless VM",
            Self::None => "No handler",
        }
    }
}

/// Extensions Crabby associates, with the MIME type used in
/// `mimeapps.list` / the `.desktop` entry. This is Crabby's table,
/// aligned with shared-mime-info names where they exist.
pub const ASSOCIATED_EXTENSIONS: &[(&str, &str)] = &[
    ("exe", "application/x-ms-dos-executable"),
    ("com", "application/x-ms-dos-executable"),
    ("scr", "application/x-ms-dos-executable"),
    ("msi", "application/x-msi"),
    ("bat", "application/x-wine-extension-cmd"),
    ("cmd", "application/x-wine-extension-cmd"),
    ("lnk", "application/x-ms-shortcut"),
];

pub fn mime_for_extension(ext: &str) -> Option<&'static str> {
    let ext = ext.to_ascii_lowercase();
    ASSOCIATED_EXTENSIONS
        .iter()
        .find(|(e, _)| *e == ext)
        .map(|(_, mime)| *mime)
}

#[derive(Clone, Debug)]
pub struct AssociationTable {
    /// Per-extension overrides; unlisted associated extensions use
    /// the default handler.
    overrides: Vec<(String, Handler)>,
    pub default_handler: Handler,
}

impl Default for AssociationTable {
    fn default() -> Self {
        Self {
            overrides: Vec::new(),
            default_handler: Handler::CrabbyCompat,
        }
    }
}

impl AssociationTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, extension: &str, handler: Handler) {
        let ext = extension.trim_start_matches('.').to_ascii_lowercase();
        match self.overrides.iter_mut().find(|(e, _)| *e == ext) {
            Some(existing) => existing.1 = handler,
            None => self.overrides.push((ext, handler)),
        }
    }

    /// Handler for an extension, or `None` when the extension is
    /// not a Windows-program extension Crabby associates at all.
    pub fn handler_for(&self, extension: &str) -> Option<Handler> {
        let ext = extension.trim_start_matches('.').to_ascii_lowercase();
        mime_for_extension(&ext)?;
        Some(
            self.overrides
                .iter()
                .find(|(e, _)| *e == ext)
                .map(|(_, h)| *h)
                .unwrap_or(self.default_handler),
        )
    }
}

// ---------------------------------------------------------- decision

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenDecision {
    /// Build a launch plan (profile already resolved when a store
    /// was supplied).
    Launch {
        kind: BinaryKind,
        arch: Option<PeArch>,
        profile_id: Option<String>,
        reasons: Vec<String>,
    },
    AskUser {
        reason: String,
    },
    SeamlessVm {
        reason: String,
    },
    /// Not a Windows program, or association says no handler.
    Reject {
        reason: String,
    },
}

/// Decide what double-clicking `path` should do. `head` is the
/// file's first bytes (caller reads them; classification is
/// structural, so a renamed text file is rejected here).
pub fn decide_open(
    path: &Path,
    head: &[u8],
    table: &AssociationTable,
    profiles: Option<&ProfileStore>,
) -> OpenDecision {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let Some(handler) = table.handler_for(&ext) else {
        return OpenDecision::Reject {
            reason: format!(".{ext} is not a Windows program extension Crabby associates"),
        };
    };
    if ext == "lnk" {
        return match parse_lnk_target(head) {
            Some(target) => OpenDecision::AskUser {
                reason: format!(
                    "shortcut points at {target}; resolve it to a local \
                     program before deciding (the target may not exist here)"
                ),
            },
            None => OpenDecision::Reject {
                reason: "shortcut has no readable local target".into(),
            },
        };
    }
    let (kind, arch) = classify_windows_binary(path, head);
    if kind == BinaryKind::NotWindows {
        return OpenDecision::Reject {
            reason: format!(
                "{} has a .{ext} name but is not a valid Windows program \
                 (structural check failed); refusing to offer a launch",
                path.display()
            ),
        };
    }
    match handler {
        Handler::None => OpenDecision::Reject {
            reason: format!(".{ext} association is set to no handler"),
        },
        Handler::Ask => OpenDecision::AskUser {
            reason: format!(".{ext} association is set to ask each time"),
        },
        Handler::SeamlessVm => OpenDecision::SeamlessVm {
            reason: format!(".{ext} association routes to the seamless VM"),
        },
        Handler::CrabbyCompat => {
            let mut reasons = vec![format!(
                ".{ext} handled by Crabby Compatibility ({kind:?}{})",
                arch.map(|a| format!(", {}", a.label())).unwrap_or_default()
            )];
            let profile_id = profiles.and_then(|store| {
                let resolved = store.resolve(path);
                reasons.extend(resolved.provenance.iter().cloned());
                resolved.profile_id
            });
            if kind == BinaryKind::MsiInstaller || kind == BinaryKind::BatchScript {
                reasons.push(
                    "MSI/batch run through Wine host tools (msiexec/cmd), \
                     not Proton directly"
                        .into(),
                );
            }
            OpenDecision::Launch {
                kind,
                arch,
                profile_id,
                reasons,
            }
        }
    }
}

// ------------------------------------------------------- .lnk parsing

fn u16le(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(off)?, *b.get(off + 1)?]))
}
fn u32le(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(off)?,
        *b.get(off + 1)?,
        *b.get(off + 2)?,
        *b.get(off + 3)?,
    ]))
}

/// Extract the local target path from a Windows `.lnk` shortcut.
/// Parses the documented shell-link structure: 76-byte header,
/// optional IDList, then LinkInfo with LocalBasePath (ANSI, or
/// Unicode when the LinkInfo header is large enough to carry the
/// Unicode offset). Bounds-checked throughout; returns `None` for
/// anything malformed rather than guessing.
pub fn parse_lnk_target(bytes: &[u8]) -> Option<String> {
    const CLSID: [u8; 16] = [
        0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x46,
    ];
    if bytes.len() < 76 || u32le(bytes, 0)? != 0x4C || bytes[4..20] != CLSID {
        return None;
    }
    let flags = u32le(bytes, 0x14)?;
    let has_id_list = flags & 0x1 != 0;
    let has_link_info = flags & 0x2 != 0;
    if !has_link_info {
        return None;
    }
    let mut off = 76usize;
    if has_id_list {
        let size = u16le(bytes, off)? as usize;
        off = off.checked_add(2)?.checked_add(size)?;
    }
    let link_info_size = u32le(bytes, off)? as usize;
    let header_size = u32le(bytes, off + 4)? as usize;
    if link_info_size < 0x1C || off.checked_add(link_info_size)? > bytes.len() {
        return None;
    }
    let info = &bytes[off..off + link_info_size];
    // Unicode LocalBasePath offset exists when header >= 0x24.
    if header_size >= 0x24 {
        if let Some(uni_off) = u32le(info, 0x1C) {
            if uni_off > 0 {
                if let Some(s) = read_utf16z(info, uni_off as usize) {
                    if !s.is_empty() {
                        return Some(s);
                    }
                }
            }
        }
    }
    let ansi_off = u32le(info, 0x10)? as usize;
    if ansi_off == 0 || ansi_off >= info.len() {
        return None;
    }
    let end = info[ansi_off..].iter().position(|&c| c == 0)? + ansi_off;
    let target = String::from_utf8_lossy(&info[ansi_off..end]).into_owned();
    if target.is_empty() {
        None
    } else {
        Some(target)
    }
}

fn read_utf16z(bytes: &[u8], off: usize) -> Option<String> {
    let mut units = Vec::new();
    let mut i = off;
    loop {
        let unit = u16le(bytes, i)?;
        if unit == 0 {
            break;
        }
        units.push(unit);
        i += 2;
        if units.len() > 4096 {
            return None;
        }
    }
    String::from_utf16(&units).ok()
}

// ------------------------------------------------- freedesktop wiring

pub const DESKTOP_ID: &str = "crabby-compat.desktop";

/// The `.desktop` entry that makes Crabby the handler. `Exec`
/// points at the crabby-compat binary with `%f` (single file);
/// quoting follows the desktop-entry spec for paths with spaces.
pub fn render_desktop_entry(exec_path: &Path) -> String {
    let exec = exec_path.to_string_lossy();
    let quoted = if exec.contains(char::is_whitespace) {
        format!("\"{}\"", exec.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        exec.into_owned()
    };
    let mimes: Vec<&str> = ASSOCIATED_EXTENSIONS.iter().map(|(_, m)| *m).collect();
    let mut unique: Vec<&str> = Vec::new();
    for m in mimes {
        if !unique.contains(&m) {
            unique.push(m);
        }
    }
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Crabby Compatibility\n\
         Comment=Run Windows programs with Proton/Wine\n\
         Exec={quoted} open %f\n\
         Icon=crabbyfiles\n\
         Terminal=false\n\
         Categories=Utility;\n\
         MimeType={};\n",
        unique.join(";")
    )
}

/// Parse `mimeapps.list` into `(mime, desktop_ids)` for the
/// `[Default Applications]` and `[Added Associations]` sections.
pub fn parse_mimeapps(text: &str) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    let mut in_section = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_section = matches!(line, "[Default Applications]" | "[Added Associations]");
            continue;
        }
        if !in_section || line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((mime, ids)) = line.split_once('=') {
            out.push((
                mime.trim().to_string(),
                ids.split(';')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect(),
            ));
        }
    }
    out
}

/// Current default handler for a MIME type, searching config dirs
/// in priority order (first `mimeapps.list` that names one wins,
/// matching freedesktop lookup closely enough for display).
pub fn current_default(config_dirs: &[PathBuf], mime: &str) -> Option<String> {
    for dir in config_dirs {
        if let Ok(text) = std::fs::read_to_string(dir.join("mimeapps.list")) {
            for (m, ids) in parse_mimeapps(&text) {
                if m == mime {
                    if let Some(first) = ids.first() {
                        return Some(first.clone());
                    }
                }
            }
        }
    }
    None
}

/// Pure transform: return `mimeapps.list` text with `desktop_id`
/// as the default for each associated MIME type, preserving
/// unrelated lines and sections.
pub fn patch_mimeapps(existing: &str, desktop_id: &str) -> String {
    let mimes: Vec<&str> = {
        let mut v: Vec<&str> = Vec::new();
        for (_, m) in ASSOCIATED_EXTENSIONS {
            if !v.contains(m) {
                v.push(m);
            }
        }
        v
    };
    let mut lines: Vec<String> = Vec::new();
    let mut in_default = false;
    let mut saw_default = false;
    let mut written: Vec<&str> = Vec::new();
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            if in_default {
                // Flush defaults not yet written before next section.
                for mime in &mimes {
                    if !written.contains(mime) {
                        lines.push(format!("{mime}={desktop_id};"));
                        written.push(mime);
                    }
                }
            }
            in_default = trimmed == "[Default Applications]";
            if in_default {
                saw_default = true;
            }
            lines.push(line.to_string());
            continue;
        }
        if in_default {
            if let Some((mime, _)) = trimmed.split_once('=') {
                let mime = mime.trim();
                if mimes.contains(&mime) {
                    if !written.contains(&mime) {
                        lines.push(format!("{mime}={desktop_id};"));
                        written.push(mime);
                    }
                    continue; // replaced (or duplicate dropped)
                }
            }
        }
        lines.push(line.to_string());
    }
    if in_default {
        for mime in &mimes {
            if !written.contains(mime) {
                lines.push(format!("{mime}={desktop_id};"));
                written.push(mime);
            }
        }
    }
    if !saw_default {
        if !lines.is_empty() && !lines.last().unwrap().is_empty() {
            lines.push(String::new());
        }
        lines.push("[Default Applications]".into());
        for mime in &mimes {
            lines.push(format!("{mime}={desktop_id};"));
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Install the association into a caller-supplied config directory
/// (e.g. `~/.config` after user confirmation, or a fixture dir in
/// tests). Returns the files written. This is the one place in
/// the crate that writes outside its own text stores, and it only
/// writes under `config_dir`.
pub fn install_association(config_dir: &Path, exec_path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let apps_dir = config_dir.join("applications");
    std::fs::create_dir_all(&apps_dir)?;
    let desktop_path = apps_dir.join(DESKTOP_ID);
    std::fs::write(&desktop_path, render_desktop_entry(exec_path))?;
    let mimeapps_path = config_dir.join("mimeapps.list");
    let existing = std::fs::read_to_string(&mimeapps_path).unwrap_or_default();
    std::fs::write(&mimeapps_path, patch_mimeapps(&existing, DESKTOP_ID))?;
    Ok(vec![desktop_path, mimeapps_path])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detection::testutil::fixture_dir;

    fn pe_bytes() -> Vec<u8> {
        let mut b = vec![0u8; 0x100];
        b[0] = b'M';
        b[1] = b'Z';
        b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        b[0x80..0x84].copy_from_slice(b"PE\0\0");
        b[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        b
    }

    fn lnk_bytes(target: &str) -> Vec<u8> {
        let mut b = vec![0u8; 76];
        b[0..4].copy_from_slice(&0x4Cu32.to_le_bytes());
        b[4..20].copy_from_slice(&[
            0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x46,
        ]);
        b[0x14..0x18].copy_from_slice(&0x2u32.to_le_bytes()); // HasLinkInfo
                                                              // LinkInfo: header 0x1C, LocalBasePath right after header.
        let path_off = 0x1Cusize;
        let mut info = vec![0u8; path_off];
        info.extend_from_slice(target.as_bytes());
        info.push(0);
        let size = info.len() as u32;
        info[0..4].copy_from_slice(&size.to_le_bytes());
        info[4..8].copy_from_slice(&0x1Cu32.to_le_bytes());
        info[0x10..0x14].copy_from_slice(&(path_off as u32).to_le_bytes());
        b.extend_from_slice(&info);
        b
    }

    #[test]
    fn decision_classifies_and_honors_table() {
        let table = AssociationTable::new();
        match decide_open(Path::new("/g/Game.exe"), &pe_bytes(), &table, None) {
            OpenDecision::Launch { kind, arch, .. } => {
                assert_eq!(kind, BinaryKind::PeExecutable);
                assert_eq!(arch, Some(PeArch::X86_64));
            }
            other => panic!("expected launch, got {other:?}"),
        }
        // Renamed text file is rejected despite the extension.
        assert!(matches!(
            decide_open(
                Path::new("/g/fake.exe"),
                b"hello world, plain text",
                &table,
                None
            ),
            OpenDecision::Reject { .. }
        ));
        // Unknown extension and per-extension overrides.
        assert!(matches!(
            decide_open(Path::new("/g/readme.txt"), b"hi", &table, None),
            OpenDecision::Reject { .. }
        ));
        let mut table = AssociationTable::new();
        table.set("exe", Handler::Ask);
        assert!(matches!(
            decide_open(Path::new("/g/Game.exe"), &pe_bytes(), &table, None),
            OpenDecision::AskUser { .. }
        ));
        table.set(".exe", Handler::SeamlessVm);
        assert!(matches!(
            decide_open(Path::new("/g/Game.exe"), &pe_bytes(), &table, None),
            OpenDecision::SeamlessVm { .. }
        ));
    }

    #[test]
    fn lnk_target_parses_and_garbage_fails() {
        let lnk = lnk_bytes("C:\\Games\\Starfall\\Starfall.exe");
        assert_eq!(
            parse_lnk_target(&lnk).as_deref(),
            Some("C:\\Games\\Starfall\\Starfall.exe")
        );
        assert_eq!(parse_lnk_target(b"not a shortcut"), None);
        let table = AssociationTable::new();
        match decide_open(Path::new("/g/Starfall.lnk"), &lnk, &table, None) {
            OpenDecision::AskUser { reason } => assert!(reason.contains("Starfall.exe")),
            other => panic!("expected ask, got {other:?}"),
        }
    }

    #[test]
    fn mimeapps_patch_preserves_and_installs() {
        let existing = "[Default Applications]\ntext/plain=editor.desktop;\napplication/x-msi=old.desktop;\n\n[Added Associations]\nimage/png=viewer.desktop;\n";
        let patched = patch_mimeapps(existing, DESKTOP_ID);
        assert!(patched.contains("text/plain=editor.desktop;"));
        assert!(patched.contains("image/png=viewer.desktop;"));
        assert!(patched.contains(&format!("application/x-msi={DESKTOP_ID};")));
        assert!(patched.contains(&format!("application/x-ms-dos-executable={DESKTOP_ID};")));
        assert!(!patched.contains("old.desktop"));

        let home = fixture_dir("assoc");
        let config = home.join("config");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("mimeapps.list"), existing).unwrap();
        let written = install_association(&config, Path::new("/usr/bin/crabby-compat")).unwrap();
        assert_eq!(written.len(), 2);
        assert_eq!(
            current_default(
                std::slice::from_ref(&config),
                "application/x-ms-dos-executable"
            )
            .as_deref(),
            Some(DESKTOP_ID)
        );
        let entry = std::fs::read_to_string(config.join("applications").join(DESKTOP_ID)).unwrap();
        assert!(entry.contains("Exec=/usr/bin/crabby-compat open %f"));
        let _ = std::fs::remove_dir_all(&home);
    }
}
