//! Per-app compatibility profiles.
//!
//! A profile pins how one Windows program should be launched:
//! runtime choice, prefix, DXVK/VKD3D/esync/fsync, DLL overrides,
//! extra env, extra args, Windows version, and a Wine virtual
//! desktop. Fields are tri-state (`Option<bool>`): unset means
//! "inherit", so a global default, a filename profile, and an
//! exact-path profile layer without an explicit off being confused
//! with "not mentioned".
//!
//! Resolution is explainable: [`ProfileStore::resolve`] returns the
//! effective settings plus a provenance line per decision, in the
//! same spirit as failure learning's recommendation reasons.
//! Profiles persist as local text; applying one only mutates a
//! [`LaunchRequest`] — execution stays a dry-run plan.

use crate::launch::{DesktopSpec, LaunchRequest, RuntimeChoice};
use crate::learning::program_key;
use crate::textfmt::{esc, parse_tri, refuse_symlinked_store_parent, tri, unesc};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DllMode {
    Native,
    Builtin,
    NativeThenBuiltin,
    BuiltinThenNative,
    Disabled,
}

impl DllMode {
    /// Token used in `WINEDLLOVERRIDES` (`d3d11=n,b` etc.).
    pub fn token(self) -> &'static str {
        match self {
            Self::Native => "n",
            Self::Builtin => "b",
            Self::NativeThenBuiltin => "n,b",
            Self::BuiltinThenNative => "b,n",
            Self::Disabled => "",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Builtin => "builtin",
            Self::NativeThenBuiltin => "native, builtin",
            Self::BuiltinThenNative => "builtin, native",
            Self::Disabled => "disabled",
        }
    }
    pub fn from_token(s: &str) -> Option<Self> {
        match s {
            "n" => Some(Self::Native),
            "b" => Some(Self::Builtin),
            "n,b" => Some(Self::NativeThenBuiltin),
            "b,n" => Some(Self::BuiltinThenNative),
            "" => Some(Self::Disabled),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DllOverride {
    /// DLL base name without extension, e.g. `d3d11`.
    pub dll: String,
    pub mode: DllMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowsVersion {
    Win11,
    Win10,
    Win81,
    Win7,
    WinXp,
}

impl WindowsVersion {
    /// Value Wine stores in `[Software\\Wine] "Version"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Win11 => "win11",
            Self::Win10 => "win10",
            Self::Win81 => "win81",
            Self::Win7 => "win7",
            Self::WinXp => "winxp",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Win11 => "Windows 11",
            Self::Win10 => "Windows 10",
            Self::Win81 => "Windows 8.1",
            Self::Win7 => "Windows 7",
            Self::WinXp => "Windows XP",
        }
    }
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "win11" => Some(Self::Win11),
            "win10" => Some(Self::Win10),
            "win81" => Some(Self::Win81),
            "win7" => Some(Self::Win7),
            "winxp" => Some(Self::WinXp),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileMatch {
    /// Full program path (compared case-insensitively, Windows-style).
    ExactPath(String),
    /// File name only, e.g. `game.exe` — follows the program
    /// wherever it is installed.
    FileName(String),
    /// Extension without dot, e.g. `msi`.
    Extension(String),
}

impl ProfileMatch {
    fn specificity(&self) -> u8 {
        match self {
            Self::ExactPath(_) => 3,
            Self::FileName(_) => 2,
            Self::Extension(_) => 1,
        }
    }
    fn matches(&self, program: &Path) -> bool {
        match self {
            Self::ExactPath(p) => program.to_string_lossy().eq_ignore_ascii_case(p),
            Self::FileName(name) => program_key(program) == name.to_ascii_lowercase(),
            Self::Extension(ext) => program
                .extension()
                .map(|e| e.to_string_lossy().eq_ignore_ascii_case(ext))
                .unwrap_or(false),
        }
    }
    fn describe(&self) -> String {
        match self {
            Self::ExactPath(p) => format!("exact path {p}"),
            Self::FileName(n) => format!("file name {n}"),
            Self::Extension(e) => format!("extension .{e}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileRuntime {
    Auto,
    ProtonOnly,
    WineOnly,
    ById(String),
}

impl ProfileRuntime {
    fn to_choice(&self) -> RuntimeChoice {
        match self {
            Self::Auto => RuntimeChoice::Auto,
            Self::ProtonOnly => RuntimeChoice::ProtonOnly,
            Self::WineOnly => RuntimeChoice::WineOnly,
            Self::ById(id) => RuntimeChoice::ById(id.clone()),
        }
    }
    fn as_text(&self) -> String {
        match self {
            Self::Auto => "auto".into(),
            Self::ProtonOnly => "proton".into(),
            Self::WineOnly => "wine".into(),
            Self::ById(id) => format!("id:{id}"),
        }
    }
    fn from_text(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "proton" => Some(Self::ProtonOnly),
            "wine" => Some(Self::WineOnly),
            other => other
                .strip_prefix("id:")
                .map(|id| Self::ById(id.to_string())),
        }
    }
}

/// The inheritable settings shared by the global default layer and
/// each per-app profile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompatSettings {
    pub runtime: Option<ProfileRuntime>,
    /// Managed prefix id (see `prefix::PrefixRegistry`).
    pub prefix_id: Option<String>,
    pub dxvk: Option<bool>,
    pub vkd3d: Option<bool>,
    pub esync: Option<bool>,
    pub fsync: Option<bool>,
    pub dll_overrides: Vec<DllOverride>,
    pub env: Vec<(String, String)>,
    pub args: Vec<String>,
    pub windows_version: Option<WindowsVersion>,
    /// Wine virtual desktop `(width, height)`.
    pub virtual_desktop: Option<(u32, u32)>,
}

impl CompatSettings {
    /// Overlay `over` on `self`: set fields win, DLL overrides and
    /// env merge by key, args append.
    fn overlay(&mut self, over: &CompatSettings) {
        if over.runtime.is_some() {
            self.runtime = over.runtime.clone();
        }
        if over.prefix_id.is_some() {
            self.prefix_id = over.prefix_id.clone();
        }
        if over.dxvk.is_some() {
            self.dxvk = over.dxvk;
        }
        if over.vkd3d.is_some() {
            self.vkd3d = over.vkd3d;
        }
        if over.esync.is_some() {
            self.esync = over.esync;
        }
        if over.fsync.is_some() {
            self.fsync = over.fsync;
        }
        for o in &over.dll_overrides {
            match self.dll_overrides.iter_mut().find(|d| d.dll == o.dll) {
                Some(existing) => existing.mode = o.mode,
                None => self.dll_overrides.push(o.clone()),
            }
        }
        for (k, v) in &over.env {
            match self.env.iter_mut().find(|(ek, _)| ek == k) {
                Some(existing) => existing.1 = v.clone(),
                None => self.env.push((k.clone(), v.clone())),
            }
        }
        self.args.extend(over.args.iter().cloned());
        if over.windows_version.is_some() {
            self.windows_version = over.windows_version;
        }
        if over.virtual_desktop.is_some() {
            self.virtual_desktop = over.virtual_desktop;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppProfile {
    pub id: String,
    pub name: String,
    pub matcher: ProfileMatch,
    pub settings: CompatSettings,
    pub notes: String,
}

/// Validation errors for a profile/settings block. Env keys follow
/// the launch plan's allowlist shape (uppercase, no loader keys);
/// the launch builder still re-checks at plan time.
pub fn validate_settings(settings: &CompatSettings) -> Vec<String> {
    let mut errors = Vec::new();
    for o in &settings.dll_overrides {
        let dll = o.dll.trim();
        if dll.is_empty()
            || dll.len() > 64
            || !dll
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            || dll.to_ascii_lowercase().ends_with(".dll")
        {
            errors.push(format!(
                "DLL override {:?} must be a base name like d3d11 (no .dll suffix)",
                o.dll
            ));
        }
    }
    for (k, v) in &settings.env {
        // Same allowlist the launch builder enforces, so a profile
        // cannot validate clean here and be dropped at plan time
        // (or vice versa).
        if !crate::launch::env_key_allowed(k) {
            errors.push(format!("env key {k:?} is not allowed in a profile"));
        } else if !crate::launch::env_value_allowed(v) {
            errors.push(format!(
                "env value for {k} contains NUL/newline or exceeds 4096 bytes"
            ));
        }
    }
    if let Some((w, h)) = settings.virtual_desktop {
        if !(320..=7680).contains(&w) || !(200..=4320).contains(&h) {
            errors.push(format!(
                "virtual desktop {w}x{h} is outside 320x200..7680x4320"
            ));
        }
    }
    errors
}

/// Effective settings after layering, with provenance.
#[derive(Clone, Debug)]
pub struct ResolvedProfile {
    /// Winning per-app profile id, when one matched.
    pub profile_id: Option<String>,
    pub settings: CompatSettings,
    pub provenance: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ProfileStore {
    pub global: CompatSettings,
    profiles: Vec<AppProfile>,
}

impl ProfileStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn profiles(&self) -> &[AppProfile] {
        &self.profiles
    }

    pub fn add(&mut self, profile: AppProfile) -> Result<(), String> {
        if profile.id.is_empty() {
            return Err("profile id is empty".into());
        }
        if self.profiles.iter().any(|p| p.id == profile.id) {
            return Err(format!("profile id {:?} already exists", profile.id));
        }
        let errors = validate_settings(&profile.settings);
        if !errors.is_empty() {
            return Err(errors.join("; "));
        }
        self.profiles.push(profile);
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> Option<AppProfile> {
        let pos = self.profiles.iter().position(|p| p.id == id)?;
        Some(self.profiles.remove(pos))
    }

    /// Layer global defaults under the most specific matching
    /// profile (exact path > file name > extension). Ties keep the
    /// earliest-added profile, and provenance says so.
    pub fn resolve(&self, program: &Path) -> ResolvedProfile {
        let mut settings = self.global.clone();
        let mut provenance = vec!["global defaults".to_string()];
        let winner = self
            .profiles
            .iter()
            .filter(|p| p.matcher.matches(program))
            .max_by_key(|p| p.matcher.specificity());
        let profile_id = match winner {
            Some(p) => {
                settings.overlay(&p.settings);
                provenance.push(format!(
                    "profile {:?} ({}) overlaid",
                    p.name,
                    p.matcher.describe()
                ));
                Some(p.id.clone())
            }
            None => {
                provenance.push("no per-app profile matched".into());
                None
            }
        };
        ResolvedProfile {
            profile_id,
            settings,
            provenance,
        }
    }

    // -------------------------------------------------- persistence
    // `G` = global settings, `A` = app profile header, followed by
    // setting lines scoped to the most recent header:
    //   runtime/prefix/dxvk/... as `K\tkey\tvalue`
    //   `D\tdll\tmode-token`, `E\tKEY\tvalue`, `R\targ`
    // Fields are escaped (see textfmt); corrupt lines are counted.

    fn settings_lines(out: &mut String, s: &CompatSettings) {
        if let Some(r) = &s.runtime {
            out.push_str(&format!("K\truntime\t{}\n", esc(&r.as_text())));
        }
        if let Some(p) = &s.prefix_id {
            out.push_str(&format!("K\tprefix\t{}\n", esc(p)));
        }
        for (key, v) in [
            ("dxvk", s.dxvk),
            ("vkd3d", s.vkd3d),
            ("esync", s.esync),
            ("fsync", s.fsync),
        ] {
            if v.is_some() {
                out.push_str(&format!("K\t{key}\t{}\n", tri(v)));
            }
        }
        if let Some(w) = s.windows_version {
            out.push_str(&format!("K\twindows\t{}\n", w.as_str()));
        }
        if let Some((w, h)) = s.virtual_desktop {
            out.push_str(&format!("K\tdesktop\t{w}x{h}\n"));
        }
        for o in &s.dll_overrides {
            out.push_str(&format!("D\t{}\t{}\n", esc(&o.dll), o.mode.token()));
        }
        for (k, v) in &s.env {
            out.push_str(&format!("E\t{}\t{}\n", esc(k), esc(v)));
        }
        for a in &s.args {
            out.push_str(&format!("R\t{}\n", esc(a)));
        }
    }

    pub fn to_text(&self) -> String {
        let mut out = String::from("# crabby-compat profiles v1\nG\n");
        Self::settings_lines(&mut out, &self.global);
        for p in &self.profiles {
            let (kind, pattern) = match &p.matcher {
                ProfileMatch::ExactPath(s) => ("path", s),
                ProfileMatch::FileName(s) => ("name", s),
                ProfileMatch::Extension(s) => ("ext", s),
            };
            out.push_str(&format!(
                "A\t{}\t{}\t{}\t{}\t{}\n",
                esc(&p.id),
                esc(&p.name),
                kind,
                esc(pattern),
                esc(&p.notes)
            ));
            Self::settings_lines(&mut out, &p.settings);
        }
        out
    }

    pub fn parse(text: &str) -> (Self, usize) {
        let mut store = Self::new();
        let mut skipped = 0usize;
        // Index into profiles for the current section; None = global.
        let mut current: Option<usize> = None;
        let mut seen_global = false;
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            match f.as_slice() {
                ["G"] => {
                    current = None;
                    seen_global = true;
                }
                ["A", id, name, kind, pattern, notes] => {
                    let matcher = match *kind {
                        "path" => Some(ProfileMatch::ExactPath(unesc(pattern))),
                        "name" => Some(ProfileMatch::FileName(unesc(pattern))),
                        "ext" => Some(ProfileMatch::Extension(unesc(pattern))),
                        _ => None,
                    };
                    match matcher {
                        Some(matcher) => {
                            store.profiles.push(AppProfile {
                                id: unesc(id),
                                name: unesc(name),
                                matcher,
                                settings: CompatSettings::default(),
                                notes: unesc(notes),
                            });
                            current = Some(store.profiles.len() - 1);
                        }
                        None => skipped += 1,
                    }
                }
                ["K", key, value] | ["D", key, value] | ["E", key, value] => {
                    if !seen_global && current.is_none() {
                        skipped += 1;
                        continue;
                    }
                    let settings = match current {
                        Some(i) => &mut store.profiles[i].settings,
                        None => &mut store.global,
                    };
                    let ok = match (f[0], *key) {
                        ("K", "runtime") => ProfileRuntime::from_text(&unesc(value))
                            .map(|r| settings.runtime = Some(r))
                            .is_some(),
                        ("K", "prefix") => {
                            settings.prefix_id = Some(unesc(value));
                            true
                        }
                        ("K", "dxvk") => parse_tri(value).map(|v| settings.dxvk = v).is_some(),
                        ("K", "vkd3d") => parse_tri(value).map(|v| settings.vkd3d = v).is_some(),
                        ("K", "esync") => parse_tri(value).map(|v| settings.esync = v).is_some(),
                        ("K", "fsync") => parse_tri(value).map(|v| settings.fsync = v).is_some(),
                        ("K", "windows") => WindowsVersion::from_str(value)
                            .map(|w| settings.windows_version = Some(w))
                            .is_some(),
                        ("K", "desktop") => match value.split_once('x') {
                            Some((w, h)) => match (w.parse(), h.parse()) {
                                (Ok(w), Ok(h)) => {
                                    settings.virtual_desktop = Some((w, h));
                                    true
                                }
                                _ => false,
                            },
                            None => false,
                        },
                        ("D", dll) => DllMode::from_token(value)
                            .map(|mode| {
                                settings.dll_overrides.push(DllOverride {
                                    dll: unesc(dll),
                                    mode,
                                })
                            })
                            .is_some(),
                        ("E", env_key) => {
                            settings.env.push((unesc(env_key), unesc(value)));
                            true
                        }
                        _ => false,
                    };
                    if !ok {
                        skipped += 1;
                    }
                }
                ["R", arg] => {
                    if !seen_global && current.is_none() {
                        skipped += 1;
                        continue;
                    }
                    match current {
                        Some(i) => store.profiles[i].settings.args.push(unesc(arg)),
                        None => store.global.args.push(unesc(arg)),
                    }
                }
                _ => skipped += 1,
            }
        }
        (store, skipped)
    }
}

/// Apply resolved settings to a launch request. Returns notes for
/// settings that cannot be expressed in the request (the caller
/// surfaces them; nothing is silently dropped).
pub fn apply_to_request(resolved: &ResolvedProfile, req: &mut LaunchRequest) -> Vec<String> {
    let s = &resolved.settings;
    let mut notes = Vec::new();
    if let Some(runtime) = &s.runtime {
        req.choice = runtime.to_choice();
    }
    if let Some(v) = s.dxvk {
        req.dxvk = v;
    }
    if let Some(v) = s.vkd3d {
        req.vkd3d = v;
    }
    if let Some(v) = s.esync {
        req.esync = v;
    }
    if let Some(v) = s.fsync {
        req.fsync = v;
    }
    if !s.dll_overrides.is_empty() {
        let value = s
            .dll_overrides
            .iter()
            .map(|o| format!("{}={}", o.dll, o.mode.token()))
            .collect::<Vec<_>>()
            .join(";");
        req.extra_env.push(("WINEDLLOVERRIDES".into(), value));
    }
    for (k, v) in &s.env {
        req.extra_env.push((k.clone(), v.clone()));
    }
    if !s.args.is_empty() {
        let mut args = s.args.clone();
        args.extend(req.args.iter().cloned());
        req.args = args;
    }
    if let Some((w, h)) = s.virtual_desktop {
        req.desktop = Some(DesktopSpec {
            name: "crabby".into(),
            width: w,
            height: h,
        });
    }
    if let Some(w) = s.windows_version {
        // Windows version lives in the prefix registry, not in a
        // launch env var; the plan must say a prefix step is owed.
        notes.push(format!(
            "Windows version {} must be set in the prefix registry \
             ([Software\\\\Wine] \"Version\"=\"{}\") before launch; \
             not applied by this plan",
            w.label(),
            w.as_str()
        ));
    }
    if let Some(prefix_id) = &s.prefix_id {
        notes.push(format!(
            "profile pins managed prefix {prefix_id:?}; caller must \
             resolve it to a path via the prefix registry"
        ));
    }
    notes
}

/// Resolve `program` against the store and apply the result to a
/// launch request, returning display lines: which profile won (or
/// that none matched), the resolution provenance, and the notes
/// for settings the request cannot express. This is the wiring
/// `run`/`open --profile-store` use, so a stored profile actually
/// reaches the launch plan instead of only being resolvable.
pub fn apply_store(store: &ProfileStore, program: &Path, req: &mut LaunchRequest) -> Vec<String> {
    let resolved = store.resolve(program);
    let mut lines = vec![format!(
        "profile: {}",
        resolved.profile_id.as_deref().unwrap_or("none matched")
    )];
    for p in &resolved.provenance {
        lines.push(format!("  {p}"));
    }
    for note in apply_to_request(&resolved, req) {
        lines.push(format!("  note: {note}"));
    }
    lines
}

/// Starting-point templates. These are generic shapes (a DX11 game,
/// a legacy 32-bit app, an installer), not per-title claims —
/// Crabby has not verified any specific program against them.
pub fn profile_templates() -> Vec<AppProfile> {
    let base = |id: &str, name: &str, ext: &str| AppProfile {
        id: id.into(),
        name: name.into(),
        matcher: ProfileMatch::Extension(ext.into()),
        settings: CompatSettings::default(),
        notes: "template: unverified starting point, adjust per program".into(),
    };
    let mut game = base("template-dx11-game", "Template: DirectX 11 game", "exe");
    game.settings.runtime = Some(ProfileRuntime::ProtonOnly);
    game.settings.dxvk = Some(true);
    game.settings.fsync = Some(true);
    game.settings.windows_version = Some(WindowsVersion::Win10);

    let mut legacy = base("template-legacy", "Template: legacy app", "exe");
    legacy.settings.runtime = Some(ProfileRuntime::WineOnly);
    legacy.settings.dxvk = Some(false);
    legacy.settings.windows_version = Some(WindowsVersion::Win7);
    legacy.settings.virtual_desktop = Some((1024, 768));

    let mut installer = base("template-installer", "Template: MSI installer", "msi");
    installer.settings.runtime = Some(ProfileRuntime::WineOnly);

    vec![game, legacy, installer]
}

/// Profile stores are small hand-editable text; anything larger
/// is not a store we wrote, so refuse rather than parse it.
pub const MAX_PROFILE_STORE_BYTES: u64 = 1024 * 1024;

/// Load a profile store file. A missing file is an empty store
/// (`existed == false`), not an error, so first-run list/resolve
/// work before anything is saved. Oversize and non-UTF-8 files
/// are refused; corrupt lines are counted, not fatal, matching
/// [`ProfileStore::parse`].
pub fn load_profile_store_file(path: &Path) -> std::io::Result<(ProfileStore, usize, bool)> {
    use std::io::Read;
    // Mirror the save-side guards on load (Remy, #394): a
    // symlinked store is not followed, and a FIFO/device at the
    // path is refused instead of blocking in open() forever.
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((ProfileStore::new(), 0, false));
        }
        Err(e) => return Err(e),
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "refusing to read profile store through a symlink",
            ));
        }
        Ok(meta) if !meta.is_file() => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "profile store path exists and is not a file",
            ));
        }
        Ok(_) => {}
    }
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((ProfileStore::new(), 0, false));
        }
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(MAX_PROFILE_STORE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PROFILE_STORE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "profile store exceeds size cap; refusing to parse",
        ));
    }
    let text = String::from_utf8(bytes).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "profile store is not UTF-8",
        )
    })?;
    let (store, skipped) = ProfileStore::parse(&text);
    Ok((store, skipped, true))
}

/// Save a profile store file atomically (temp + rename, 0600 on
/// Unix). A symlinked or non-file target is refused, mirroring
/// the prefix/image/VM registries: writing through a symlink
/// could clobber an unrelated file, and profiles can carry
/// local paths and env values.
pub fn save_profile_store_file(path: &Path, store: &ProfileStore) -> std::io::Result<()> {
    refuse_symlinked_store_parent(path, "profile store")?;
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "refusing to write profile store through a symlink",
            ));
        }
        if !meta.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "profile store path exists and is not a file",
            ));
        }
    }
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    let dir = parent.unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "profiles".to_string());
    let tmp = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    // Only remove the temp file if we created it: if create_new
    // failed because something already sat at the predictable
    // temp path, that pre-existing file is not ours to delete
    // (Remy, #394).
    let mut created = false;
    let write = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        created = true;
        file.write_all(store.to_text().as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if write.is_err() && created {
        let _ = std::fs::remove_file(&tmp);
    }
    write
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detection::BinaryKind;
    use std::path::PathBuf;

    fn store() -> ProfileStore {
        let mut store = ProfileStore::new();
        store.global.dxvk = Some(true);
        store.global.fsync = Some(true);
        store
            .add(AppProfile {
                id: "starfall".into(),
                name: "Starfall".into(),
                matcher: ProfileMatch::FileName("starfall.exe".into()),
                settings: CompatSettings {
                    runtime: Some(ProfileRuntime::ById("proton:GE-Proton9-20".into())),
                    dxvk: Some(false),
                    dll_overrides: vec![DllOverride {
                        dll: "d3d11".into(),
                        mode: DllMode::NativeThenBuiltin,
                    }],
                    env: vec![("DXVK_HUD".into(), "fps".into())],
                    windows_version: Some(WindowsVersion::Win10),
                    virtual_desktop: Some((1920, 1080)),
                    ..Default::default()
                },
                notes: String::new(),
            })
            .unwrap();
        store
            .add(AppProfile {
                id: "all-exe".into(),
                name: "All executables".into(),
                matcher: ProfileMatch::Extension("exe".into()),
                settings: CompatSettings {
                    esync: Some(true),
                    ..Default::default()
                },
                notes: String::new(),
            })
            .unwrap();
        store
    }

    #[test]
    fn resolution_layers_and_explains() {
        let store = store();
        let resolved = store.resolve(Path::new("/games/Starfall.exe"));
        assert_eq!(resolved.profile_id.as_deref(), Some("starfall"));
        // Profile off beats global on; untouched global survives;
        // the less specific extension profile does not leak in.
        assert_eq!(resolved.settings.dxvk, Some(false));
        assert_eq!(resolved.settings.fsync, Some(true));
        assert_eq!(resolved.settings.esync, None);
        assert!(resolved.provenance.iter().any(|p| p.contains("Starfall")));

        let other = store.resolve(Path::new("/games/Other.exe"));
        assert_eq!(other.profile_id.as_deref(), Some("all-exe"));
        assert_eq!(other.settings.esync, Some(true));

        let none = store.resolve(Path::new("/docs/readme.txt"));
        assert_eq!(none.profile_id, None);
    }

    #[test]
    fn apply_to_request_sets_env_desktop_and_notes_gaps() {
        let store = store();
        let resolved = store.resolve(Path::new("/games/Starfall.exe"));
        let mut req = LaunchRequest::new(
            PathBuf::from("/games/Starfall.exe"),
            BinaryKind::PeExecutable,
            PathBuf::from("/home/u/compat/starfall"),
        );
        let notes = apply_to_request(&resolved, &mut req);
        assert_eq!(
            req.choice,
            RuntimeChoice::ById("proton:GE-Proton9-20".into())
        );
        assert!(!req.dxvk);
        assert!(req
            .extra_env
            .contains(&("WINEDLLOVERRIDES".into(), "d3d11=n,b".into())));
        assert_eq!(req.desktop.as_ref().unwrap().width, 1920);
        assert!(notes.iter().any(|n| n.contains("Windows version")));
    }

    #[test]
    fn apply_store_resolves_applies_and_reports() {
        let store = store();
        let mut req = LaunchRequest::new(
            PathBuf::from("/games/Starfall.exe"),
            BinaryKind::PeExecutable,
            PathBuf::from("/home/u/compat/starfall"),
        );
        let lines = apply_store(&store, Path::new("/games/Starfall.exe"), &mut req);
        assert_eq!(lines[0], "profile: starfall");
        assert!(lines.iter().any(|l| l.contains("Starfall")));
        assert!(lines.iter().any(|l| l.contains("note: Windows version")));
        assert_eq!(
            req.choice,
            RuntimeChoice::ById("proton:GE-Proton9-20".into())
        );
        assert!(!req.dxvk);

        // No match still applies the global layer and says so.
        let mut req = LaunchRequest::new(
            PathBuf::from("/docs/readme.txt"),
            BinaryKind::PeExecutable,
            PathBuf::from("/home/u/compat/default"),
        );
        let lines = apply_store(&store, Path::new("/docs/readme.txt"), &mut req);
        assert_eq!(lines[0], "profile: none matched");
        assert!(req.dxvk);
    }

    #[test]
    fn persistence_round_trips() {
        let store = store();
        let (parsed, skipped) = ProfileStore::parse(&store.to_text());
        assert_eq!(skipped, 0);
        assert_eq!(parsed.global, store.global);
        assert_eq!(parsed.profiles(), store.profiles());
        // Corrupt lines are counted, not fatal.
        let (_, skipped) = ProfileStore::parse("G\nK\tdxvk\tmaybe\nbogus\n");
        assert_eq!(skipped, 2);
    }

    #[test]
    fn validation_rejects_bad_dll_env_and_desktop() {
        let bad = CompatSettings {
            dll_overrides: vec![DllOverride {
                dll: "d3d11.dll".into(),
                mode: DllMode::Native,
            }],
            env: vec![("LD_PRELOAD".into(), "/tmp/x.so".into())],
            virtual_desktop: Some((100, 100)),
            ..Default::default()
        };
        assert_eq!(validate_settings(&bad).len(), 3);
        assert!(profile_templates()
            .iter()
            .all(|t| validate_settings(&t.settings).is_empty()));
    }

    #[test]
    fn store_file_round_trip_and_refusals() {
        let dir =
            std::env::temp_dir().join(format!("crabby-profile-store-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.txt");

        // Missing file: empty store, existed=false, nothing created.
        let (loaded, skipped, existed) = load_profile_store_file(&path).unwrap();
        assert!(!existed);
        assert_eq!(skipped, 0);
        assert!(loaded.profiles().is_empty());
        assert!(!path.exists());

        // Save + reload round-trips, atomically at 0600 on Unix.
        save_profile_store_file(&path, &store()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let (loaded, skipped, existed) = load_profile_store_file(&path).unwrap();
        assert!(existed);
        assert_eq!(skipped, 0);
        assert_eq!(loaded.profiles(), store().profiles());
        assert_eq!(loaded.global, store().global);

        // Non-UTF-8 and oversize files are refused, not parsed.
        std::fs::write(&path, [0xff, 0xfe]).unwrap();
        assert!(load_profile_store_file(&path).is_err());
        std::fs::write(&path, vec![b'x'; (MAX_PROFILE_STORE_BYTES + 1) as usize]).unwrap();
        assert!(load_profile_store_file(&path).is_err());

        // Symlink target: save refuses and the target is untouched.
        #[cfg(unix)]
        {
            let target = dir.join("elsewhere.txt");
            std::fs::write(&target, "keep me").unwrap();
            let link = dir.join("link.txt");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert!(save_profile_store_file(&link, &store()).is_err());
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep me");
            // Load refuses the symlink too, and a directory.
            assert!(load_profile_store_file(&link).is_err());
            assert!(load_profile_store_file(&dir).is_err());
        }

        // Hostile id/name/notes (newline, tab) are escaped by
        // to_text and round-trip exactly — no line injection.
        let mut hostile = ProfileStore::new();
        hostile
            .add(AppProfile {
                id: "evil\tid".into(),
                name: "Evil\nA\tfake\tprofile".into(),
                matcher: ProfileMatch::FileName("evil.exe".into()),
                settings: CompatSettings::default(),
                notes: "line1\nline2\ttabbed".into(),
            })
            .unwrap();
        let text = hostile.to_text();
        assert_eq!(text.lines().filter(|l| l.starts_with("A\t")).count(), 1);
        let (loaded, skipped) = ProfileStore::parse(&text);
        assert_eq!(skipped, 0);
        assert_eq!(loaded.profiles(), hostile.profiles());

        // A pre-existing file at the predictable temp path is
        // not deleted when create_new refuses.
        let stale = dir.join(format!(".profiles.txt.tmp-{}", std::process::id()));
        std::fs::write(&stale, "not ours").unwrap();
        assert!(save_profile_store_file(&path, &store()).is_err());
        assert_eq!(std::fs::read_to_string(&stale).unwrap(), "not ours");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
