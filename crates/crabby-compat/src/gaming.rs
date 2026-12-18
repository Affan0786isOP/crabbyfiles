//! Settings gaming-profile import.
//!
//! `crates/crabby-shell/src/settings_gaming.rs` stores Proton/Wine
//! compatibility profiles and per-game assignments as preferences in
//! a plain `key=value` text form. This module is the compat-side
//! adapter: it parses the compat-relevant lines of that text
//! (`compat=`, `game=`, `default_compat_profile_id=`), re-validates
//! them with the same rules the Settings model enforces (a hand-edited
//! or stale file must not smuggle in what the UI would refuse), and
//! converts them into this crate's [`CompatSettings`] /
//! [`ProfileStore`] so a launch plan can actually consume them.
//!
//! Fields the compat layer cannot express are returned as explicit
//! notes, never silently dropped: a `native` runtime (no Wine/Proton
//! launch at all), a runtime version pin (runtime choice here is
//! Proton-only/Wine-only, not version-pinned), and the prefix path
//! (compat settings reference a *managed prefix id*; the path is
//! reported so the caller can register or resolve it).

use crate::profile::{
    validate_settings, AppProfile, CompatSettings, ProfileMatch, ProfileRuntime, ProfileStore,
};
use std::path::{Path, PathBuf};

pub const MAX_GAMING_COMPAT_PROFILES: usize = 32;
pub const MAX_GAMING_GAME_PROFILES: usize = 64;
/// Cap on input size: a settings file, not a data dump.
pub const MAX_GAMING_TEXT_BYTES: usize = 256 * 1024;

const FORBIDDEN_ENV_KEYS: [&str; 6] = [
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "LD_AUDIT",
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "PATH",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamingRuntime {
    Native,
    Proton,
    Wine,
}

impl GamingRuntime {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Proton => "proton",
            Self::Wine => "wine",
        }
    }
    fn from_str(s: &str) -> Option<Self> {
        match s {
            "native" => Some(Self::Native),
            "proton" => Some(Self::Proton),
            "wine" => Some(Self::Wine),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamingSync {
    None,
    Esync,
    Fsync,
}

impl GamingSync {
    fn from_str(s: &str) -> Option<Self> {
        match s {
            "none" => Some(Self::None),
            "esync" => Some(Self::Esync),
            "fsync" => Some(Self::Fsync),
            _ => None,
        }
    }
}

/// One Settings compat profile, as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GamingCompatProfile {
    pub id: String,
    pub name: String,
    pub runtime: GamingRuntime,
    pub version: String,
    pub dxvk: bool,
    pub vkd3d: bool,
    pub sync: GamingSync,
    /// Relative or `~/...` prefix/compatdata path; empty for native.
    pub prefix: String,
    pub env: Vec<(String, String)>,
    pub launch_args: Vec<String>,
}

/// One Settings per-game assignment (compat-relevant fields only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GamingGameAssignment {
    pub id: String,
    pub title: String,
    /// Executable basename, e.g. `game.exe`.
    pub executable: String,
    /// `None` inherits the default compat profile.
    pub compat_profile_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GamingCompatImport {
    pub profiles: Vec<GamingCompatProfile>,
    pub default_profile_id: Option<String>,
    pub games: Vec<GamingGameAssignment>,
}

impl GamingCompatImport {
    pub fn profile(&self, id: &str) -> Option<&GamingCompatProfile> {
        self.profiles.iter().find(|p| p.id == id)
    }
    pub fn default_profile(&self) -> Option<&GamingCompatProfile> {
        self.default_profile_id
            .as_deref()
            .and_then(|id| self.profile(id))
    }
}

fn is_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Relative path or `~/...`, never absolute, never escaping via `..`
/// (mirrors the Settings model's `is_safe_rel_path`).
fn is_safe_rel_path(s: &str) -> bool {
    if s.is_empty() || s.len() > 256 || s.contains('\\') || s.contains('\0') {
        return false;
    }
    let body = s.strip_prefix("~/").unwrap_or(s);
    !body.is_empty()
        && !body.starts_with('/')
        && body
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn is_basename(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != "."
        && s != ".."
        && !s.contains('/')
        && !s.contains('\\')
        && !s.contains('\0')
}

fn is_valid_env_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_uppercase() || b == b'_')
        && key
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && !FORBIDDEN_ENV_KEYS.contains(&key)
}

fn is_valid_launch_arg(arg: &str) -> bool {
    !arg.is_empty()
        && arg.len() <= 128
        && !arg
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || ";|&$`<>\\\"'".contains(c))
}

fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Parse one `compat=` value:
/// `id|name|runtime|version|dxvk|vkd3d|sync|prefix|env|args`
/// where env is `K=V;K=V` and args are space-separated tokens.
fn parse_compat_line(v: &str) -> Result<GamingCompatProfile, String> {
    let f: Vec<&str> = v.split('|').collect();
    if f.len() != 10 {
        return Err(format!("compat line has {} fields, expected 10", f.len()));
    }
    let runtime = GamingRuntime::from_str(f[2])
        .ok_or_else(|| format!("compat profile {:?}: unknown runtime {:?}", f[0], f[2]))?;
    let sync = GamingSync::from_str(f[6])
        .ok_or_else(|| format!("compat profile {:?}: unknown sync mode {:?}", f[0], f[6]))?;
    let dxvk = parse_bool(f[4])
        .ok_or_else(|| format!("compat profile {:?}: dxvk must be true/false", f[0]))?;
    let vkd3d = parse_bool(f[5])
        .ok_or_else(|| format!("compat profile {:?}: vkd3d must be true/false", f[0]))?;
    let mut env = Vec::new();
    for item in f[8].split(';').filter(|i| !i.is_empty()) {
        let (k, val) = item
            .split_once('=')
            .ok_or_else(|| format!("compat profile {:?}: env entry {item:?} has no '='", f[0]))?;
        env.push((k.to_string(), val.to_string()));
    }
    let launch_args: Vec<String> = f[9].split_whitespace().map(str::to_string).collect();
    let profile = GamingCompatProfile {
        id: f[0].to_string(),
        name: f[1].to_string(),
        runtime,
        version: f[3].to_string(),
        dxvk,
        vkd3d,
        sync,
        prefix: f[7].to_string(),
        env,
        launch_args,
    };
    validate_profile(&profile)?;
    Ok(profile)
}

fn validate_profile(p: &GamingCompatProfile) -> Result<(), String> {
    let at = |msg: &str| format!("compat profile {:?}: {msg}", p.id);
    if !is_slug(&p.id) {
        return Err(at("id must be a lowercase slug (a-z, 0-9, -, _)"));
    }
    if p.name.trim().is_empty() || p.name.len() > 64 || p.name.chars().any(char::is_control) {
        return Err(at("name must be 1..=64 characters, no controls"));
    }
    let version_ok = p.version.len() <= 32
        && p.version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'));
    if !version_ok {
        return Err(at(
            "version: letters, digits, '.', '-', '_', '+' only, max 32",
        ));
    }
    match p.runtime {
        GamingRuntime::Native => {
            if !p.version.is_empty() {
                return Err(at("native profiles have no runtime version"));
            }
            if !p.prefix.is_empty() {
                return Err(at("native profiles have no Wine prefix"));
            }
            if p.dxvk || p.vkd3d || p.sync != GamingSync::None {
                return Err(at("DXVK/VKD3D/esync/fsync do not apply to native"));
            }
        }
        GamingRuntime::Proton | GamingRuntime::Wine => {
            if p.version.is_empty() {
                return Err(at("Proton/Wine profiles need a version"));
            }
            if !is_safe_rel_path(&p.prefix) {
                return Err(at("prefix must be a relative or ~/ path without '..'"));
            }
        }
    }
    if p.env.len() > 32 {
        return Err(at("at most 32 env entries"));
    }
    let mut seen: Vec<&str> = Vec::new();
    for (k, v) in &p.env {
        if !is_valid_env_key(k) {
            return Err(at(
                "env keys must be UPPER_SNAKE and not loader/path overrides",
            ));
        }
        if seen.contains(&k.as_str()) {
            return Err(at("duplicate env key"));
        }
        seen.push(k);
        if v.len() > 256 || v.chars().any(|c| c.is_control() || c == '|' || c == ';') {
            return Err(at("env values max 256 chars, no control/'|'/';'"));
        }
    }
    if p.launch_args.len() > 32 || !p.launch_args.iter().all(|a| is_valid_launch_arg(a)) {
        return Err(at(
            "launch_args: at most 32 tokens, no whitespace or shell metacharacters",
        ));
    }
    Ok(())
}

/// Parse one `game=` value:
/// `id|title|executable|gpu|fps|compat_profile_id|game_mode`.
/// GPU/FPS/game-mode are Settings concerns; only the executable and
/// compat assignment cross into this crate.
fn parse_game_line(v: &str) -> Result<GamingGameAssignment, String> {
    let f: Vec<&str> = v.split('|').collect();
    if f.len() != 7 {
        return Err(format!("game line has {} fields, expected 7", f.len()));
    }
    if !is_slug(f[0]) {
        return Err(format!("game {:?}: id must be a lowercase slug", f[0]));
    }
    if f[1].trim().is_empty() || f[1].len() > 96 || f[1].chars().any(char::is_control) {
        return Err(format!("game {:?}: title must be 1..=96 characters", f[0]));
    }
    if !is_basename(f[2]) {
        return Err(format!(
            "game {:?}: executable must be a basename, not a path",
            f[0]
        ));
    }
    let compat_profile_id = if f[5].is_empty() {
        None
    } else if is_slug(f[5]) {
        Some(f[5].to_string())
    } else {
        return Err(format!(
            "game {:?}: compat profile id must be a lowercase slug",
            f[0]
        ));
    };
    Ok(GamingGameAssignment {
        id: f[0].to_string(),
        title: f[1].to_string(),
        executable: f[2].to_string(),
        compat_profile_id,
    })
}

/// Parse the compat-relevant lines of a GamingSettings text file.
/// Unrelated keys are ignored (they belong to other Settings
/// categories); malformed compat/game lines are errors, not skips —
/// a profile the user configured must never vanish silently.
pub fn parse_gaming_compat(text: &str) -> Result<GamingCompatImport, Vec<String>> {
    if text.len() > MAX_GAMING_TEXT_BYTES {
        return Err(vec![format!(
            "gaming settings text is {} bytes, cap is {MAX_GAMING_TEXT_BYTES}",
            text.len()
        )]);
    }
    let mut out = GamingCompatImport::default();
    let mut errors = Vec::new();
    for (lineno, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "compat" => match parse_compat_line(value) {
                Ok(p) => {
                    if out.profiles.iter().any(|existing| existing.id == p.id) {
                        errors.push(format!(
                            "line {}: duplicate compat profile id {:?}",
                            lineno + 1,
                            p.id
                        ));
                    } else {
                        out.profiles.push(p);
                    }
                }
                Err(e) => errors.push(format!("line {}: {e}", lineno + 1)),
            },
            "game" => match parse_game_line(value) {
                Ok(g) => {
                    if out.games.iter().any(|existing| existing.id == g.id) {
                        errors.push(format!("line {}: duplicate game id {:?}", lineno + 1, g.id));
                    } else {
                        out.games.push(g);
                    }
                }
                Err(e) => errors.push(format!("line {}: {e}", lineno + 1)),
            },
            "default_compat_profile_id" => {
                let id = value.trim();
                if is_slug(id) {
                    out.default_profile_id = Some(id.to_string());
                } else {
                    errors.push(format!(
                        "line {}: default_compat_profile_id must be a lowercase slug",
                        lineno + 1
                    ));
                }
            }
            _ => {}
        }
    }
    if out.profiles.len() > MAX_GAMING_COMPAT_PROFILES {
        errors.push(format!(
            "{} compat profiles, cap is {MAX_GAMING_COMPAT_PROFILES}",
            out.profiles.len()
        ));
    }
    if out.games.len() > MAX_GAMING_GAME_PROFILES {
        errors.push(format!(
            "{} game profiles, cap is {MAX_GAMING_GAME_PROFILES}",
            out.games.len()
        ));
    }
    if let Some(id) = &out.default_profile_id {
        if !out.profiles.is_empty() && out.profile(id).is_none() {
            errors.push(format!(
                "default_compat_profile_id {id:?} references an unknown compat profile"
            ));
        }
    }
    for g in &out.games {
        if let Some(id) = &g.compat_profile_id {
            if out.profile(id).is_none() {
                errors.push(format!(
                    "game {:?} references unknown compat profile {id:?}",
                    g.id
                ));
            }
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// Expand a stored prefix path against `home`. Relative paths are
/// taken relative to `home` (the Settings model stores them that
/// way); the result is a plain join — existence is not claimed.
pub fn expand_prefix_path(prefix: &str, home: &Path) -> PathBuf {
    match prefix.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => home.join(prefix),
    }
}

/// Convert one Settings compat profile to compat settings plus
/// notes for what cannot be expressed. `home` expands the prefix
/// path for the note; the settings themselves carry no prefix id
/// (registering the path as a managed prefix is the caller's step).
pub fn gaming_profile_to_settings(
    p: &GamingCompatProfile,
    home: &Path,
) -> (CompatSettings, Vec<String>) {
    let mut notes = Vec::new();
    let mut settings = CompatSettings::default();
    match p.runtime {
        GamingRuntime::Native => {
            notes.push(format!(
                "profile {:?} is native: no Wine/Proton launch applies; \
                 compat settings left unset",
                p.id
            ));
            settings.env = p.env.clone();
            settings.args = p.launch_args.clone();
            return (settings, notes);
        }
        GamingRuntime::Proton => settings.runtime = Some(ProfileRuntime::ProtonOnly),
        GamingRuntime::Wine => settings.runtime = Some(ProfileRuntime::WineOnly),
    }
    if !p.version.is_empty() {
        notes.push(format!(
            "profile {:?} pins {} version {:?}; compat runtime choice is \
             {}-only, not version-pinned — newest detected wins",
            p.id,
            p.runtime.as_str(),
            p.version,
            p.runtime.as_str()
        ));
    }
    settings.dxvk = Some(p.dxvk);
    settings.vkd3d = Some(p.vkd3d);
    match p.sync {
        GamingSync::Esync => {
            settings.esync = Some(true);
            settings.fsync = Some(false);
        }
        GamingSync::Fsync => {
            settings.esync = Some(false);
            settings.fsync = Some(true);
        }
        GamingSync::None => {
            settings.esync = Some(false);
            settings.fsync = Some(false);
        }
    }
    if !p.prefix.is_empty() {
        notes.push(format!(
            "profile {:?} prefix path {} is not a managed prefix id; \
             register it (prefix registry) before launch",
            p.id,
            expand_prefix_path(&p.prefix, home).display()
        ));
    }
    settings.env = p.env.clone();
    settings.args = p.launch_args.clone();
    (settings, notes)
}

/// Build a [`ProfileStore`] from an import: the default profile
/// becomes the global layer, each game with an explicit compat
/// assignment becomes a file-name profile. Games inheriting the
/// default need no profile entry. Returns the store plus all
/// conversion notes.
pub fn gaming_import_to_store(
    import: &GamingCompatImport,
    home: &Path,
) -> Result<(ProfileStore, Vec<String>), Vec<String>> {
    let mut store = ProfileStore::new();
    let mut notes = Vec::new();
    let mut errors = Vec::new();
    if let Some(default) = import.default_profile() {
        let (settings, mut n) = gaming_profile_to_settings(default, home);
        notes.append(&mut n);
        let errs = validate_settings(&settings);
        if errs.is_empty() {
            store.global = settings;
        } else {
            errors.extend(errs);
        }
    } else if import.default_profile_id.is_some() && import.profiles.is_empty() {
        notes.push(
            "default_compat_profile_id set but no compat profiles in file; \
             global layer left unset"
                .to_string(),
        );
    }
    for game in &import.games {
        let Some(profile_id) = &game.compat_profile_id else {
            continue;
        };
        if Some(profile_id.as_str()) == import.default_profile_id.as_deref() {
            continue;
        }
        let Some(profile) = import.profile(profile_id) else {
            errors.push(format!(
                "game {:?} references unknown compat profile {profile_id:?}",
                game.id
            ));
            continue;
        };
        let (settings, mut n) = gaming_profile_to_settings(profile, home);
        notes.append(&mut n);
        let app = AppProfile {
            id: format!("gaming-{}", game.id),
            name: game.title.clone(),
            matcher: ProfileMatch::FileName(game.executable.clone()),
            settings,
            notes: format!(
                "imported from Settings gaming profile {:?} ({})",
                profile.id, profile.name
            ),
        };
        if let Err(e) = store.add(app) {
            errors.push(format!("game {:?}: {e}", game.id));
        }
    }
    if errors.is_empty() {
        Ok((store, notes))
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SAMPLE: &str = "\
# gaming settings
game_mode.enabled=true
default_compat_profile_id=proton-stable
compat=native|Native|native||false|false|none|||
compat=proton-stable|Proton (stable)|proton|9.0|true|true|fsync|~/.local/share/crabby/compat/proton-stable|PROTON_LOG=1|-novid -windowed
compat=wine-staging|Wine Staging|wine|staging|true|false|esync|.local/share/crabby/compat/wine-staging||
game=example-game|Example Game|game.exe|discrete||wine-staging|
game=other|Other|other.exe|integrated|60||
";

    fn home() -> PathBuf {
        PathBuf::from("/home/tester")
    }

    #[test]
    fn parses_presets_and_games() {
        let import = parse_gaming_compat(SAMPLE).expect("sample parses");
        assert_eq!(import.profiles.len(), 3);
        assert_eq!(import.games.len(), 2);
        let proton = import.profile("proton-stable").unwrap();
        assert_eq!(proton.runtime, GamingRuntime::Proton);
        assert_eq!(proton.sync, GamingSync::Fsync);
        assert_eq!(proton.env, vec![("PROTON_LOG".into(), "1".into())]);
        assert_eq!(proton.launch_args, vec!["-novid", "-windowed"]);
        assert_eq!(import.default_profile().unwrap().id, "proton-stable");
        assert_eq!(
            import.games[0].compat_profile_id.as_deref(),
            Some("wine-staging")
        );
        assert_eq!(import.games[1].compat_profile_id, None);
    }

    #[test]
    fn rejects_what_settings_would_refuse() {
        for (text, needle) in [
            (
                "compat=x|X|proton|9.0|true|true|fsync|../escape||\n",
                "prefix",
            ),
            (
                "compat=x|X|wine|9.0|true|false|none|pfx|LD_PRELOAD=/tmp/evil.so|\n",
                "env keys",
            ),
            (
                "compat=x|X|native|9.0|false|false|none|||\n",
                "native profiles have no runtime version",
            ),
            (
                "compat=x|X|proton||true|true|fsync|pfx||\n",
                "need a version",
            ),
            (
                "compat=x|X|proton|9.0|true|true|fsync|pfx||a;rm\n",
                "launch_args",
            ),
            ("compat=only|three|fields\n", "expected 10"),
            (
                "compat=x|X|proton|9.0|true|true|fsync|pfx||\ncompat=x|Y|wine|9.0|true|false|none|pfx2||\n",
                "duplicate compat profile id",
            ),
            (
                "game=g|G|../game.exe|discrete|||\n",
                "basename",
            ),
            (
                "game=g|G|game.exe|discrete||missing-profile|\n",
                "unknown compat profile",
            ),
            (
                "default_compat_profile_id=missing\ncompat=x|X|native||false|false|none|||\n",
                "unknown compat profile",
            ),
        ] {
            let errors = parse_gaming_compat(text).expect_err("must refuse");
            assert!(
                errors.iter().any(|e| e.contains(needle)),
                "{text:?} errors {errors:?} should mention {needle:?}"
            );
        }
    }

    #[test]
    fn converts_to_store_with_notes() {
        let import = parse_gaming_compat(SAMPLE).unwrap();
        let (store, notes) = gaming_import_to_store(&import, &home()).unwrap();
        // Global layer is the proton-stable default.
        assert_eq!(store.global.runtime, Some(ProfileRuntime::ProtonOnly));
        assert_eq!(store.global.dxvk, Some(true));
        assert_eq!(store.global.fsync, Some(true));
        assert_eq!(store.global.esync, Some(false));
        // Version pin + prefix path are notes, not silent drops.
        assert!(
            notes.iter().any(|n| n.contains("version \"9.0\"")),
            "{notes:?}"
        );
        assert!(
            notes
                .iter()
                .any(|n| n.contains("/home/tester/.local/share/crabby/compat/proton-stable")),
            "{notes:?}"
        );
        // Per-game wine assignment resolves over the global layer.
        let resolved = store.resolve(Path::new("/games/game.exe"));
        assert_eq!(resolved.profile_id.as_deref(), Some("gaming-example-game"));
        assert_eq!(resolved.settings.runtime, Some(ProfileRuntime::WineOnly));
        assert_eq!(resolved.settings.esync, Some(true));
        assert_eq!(resolved.settings.fsync, Some(false));
        // Inheriting game gets the global layer only.
        let other = store.resolve(Path::new("/games/other.exe"));
        assert_eq!(other.profile_id, None);
        assert_eq!(other.settings.runtime, Some(ProfileRuntime::ProtonOnly));
    }

    #[test]
    fn native_default_leaves_runtime_unset_with_note() {
        let text = "\
default_compat_profile_id=native
compat=native|Native|native||false|false|none|||
";
        let import = parse_gaming_compat(text).unwrap();
        let (store, notes) = gaming_import_to_store(&import, &home()).unwrap();
        assert_eq!(store.global.runtime, None);
        assert!(notes.iter().any(|n| n.contains("is native")), "{notes:?}");
    }

    #[test]
    fn empty_and_unrelated_text_imports_empty() {
        let import = parse_gaming_compat("overlay.enabled=true\n").unwrap();
        assert!(import.profiles.is_empty());
        let (store, notes) = gaming_import_to_store(&import, &home()).unwrap();
        assert_eq!(store.global, CompatSettings::default());
        assert!(notes.is_empty());
    }
}
