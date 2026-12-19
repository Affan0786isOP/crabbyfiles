//! Copy one app profile between profile stores (`profile copy`).
//!
//! Planning is pure: [`plan_profile_copy`] clones the source
//! profile (optionally renamed), refuses unknown ids, invalid new
//! ids, destination id collisions, and settings that fail
//! [`validate_settings`], and collects non-blocking warnings about
//! what a copy cannot carry or verify. [`render_profile_copy_plan`]
//! renders the plan for a human. Neither function touches the
//! filesystem; the caller writes the destination store only on an
//! explicit execute, and the source store is never modified.
//!
//! Honesty / safety rules:
//! - Only the one profile is copied. The source store's global
//!   defaults are not carried over, and a referenced prefix or
//!   runtime is named verbatim, never verified or copied.
//! - The render never shows env values or argument values (keys
//!   and counts only): either may hold a secret. Notes are free
//!   text that may likewise hold anything, so the render shows
//!   only their length; the copy itself preserves them verbatim.
//! - Every stored string that is rendered (ids, name, matcher,
//!   labels, warnings) is control-char escaped, so stored text
//!   cannot inject fake lines or terminal escapes into the output.

use crate::profile::{
    validate_settings, AppProfile, CompatSettings, ProfileMatch, ProfileRuntime, ProfileStore,
};

/// A validated profile-copy plan: the profile as it will land in
/// the destination store (id already replaced), plus non-blocking
/// warnings the caller should surface before writing anything.
#[derive(Clone, Debug)]
pub struct ProfileCopyPlan {
    pub profile: AppProfile,
    pub warnings: Vec<String>,
}

/// Escape control characters (and line/paragraph separators and
/// bidi/format controls) so stored text renders on one line and
/// cannot forge output lines or terminal escapes. The crate's
/// `textfmt::esc` only covers `\\`, tab, CR, and LF (it is a
/// store-format escaper, not a display escaper), so display uses
/// this stricter local variant.
fn esc_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control()
                || matches!(
                    c,
                    '\u{2028}'
                        | '\u{2029}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{200b}'..='\u{200f}'
                        | '\u{feff}'
                ) =>
            {
                out.push_str(&format!("\\u{{{:x}}}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// Why `id` cannot be used as the copied profile's id, if it
/// cannot. The same rules apply whether the id came from `--as`
/// or is the source id carried over: a stored id with whitespace
/// or a leading `-` would be unusable (or flag-like) in the
/// destination, so refuse and let the caller rename with `--as`.
fn new_id_problem(id: &str) -> Option<&'static str> {
    if id.is_empty() {
        Some("it is empty")
    } else if id.starts_with('-') {
        Some("it starts with '-'")
    } else if id.chars().any(char::is_control) {
        Some("it contains control characters")
    } else if id.chars().any(char::is_whitespace) {
        Some("it contains whitespace")
    } else {
        None
    }
}

/// Last path segment, splitting on both `/` and `\` (stored exact
/// paths are Windows-style as often as POSIX-style).
fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Extension of a file name / path basename, without the dot.
/// `None` for no dot, a leading-dot name (`.exe` is a stem, not
/// an extension — same rule as `Path::extension`), or a trailing
/// dot.
fn file_extension(name_or_path: &str) -> Option<&str> {
    let base = basename(name_or_path);
    let (stem, ext) = base.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        None
    } else {
        Some(ext)
    }
}

/// How two matchers overlap, if they do: identical (same kind,
/// case-insensitive), an extension matcher covering a file-name /
/// exact-path matcher with that extension, or a file-name matcher
/// matching an exact path's basename. Non-identical matchers of
/// the same kind never both match one program, so they do not
/// overlap.
fn matcher_overlap(a: &ProfileMatch, b: &ProfileMatch) -> Option<&'static str> {
    use ProfileMatch::{ExactPath, Extension, FileName};
    match (a, b) {
        (ExactPath(x), ExactPath(y)) if x.eq_ignore_ascii_case(y) => {
            Some("identical exact-path matcher")
        }
        (FileName(x), FileName(y)) if x.eq_ignore_ascii_case(y) => {
            Some("identical file-name matcher")
        }
        (Extension(x), Extension(y)) if x.eq_ignore_ascii_case(y) => {
            Some("identical extension matcher")
        }
        (Extension(ext), FileName(name)) | (FileName(name), Extension(ext))
            if file_extension(name)
                .is_some_and(|e| e.eq_ignore_ascii_case(ext.trim_start_matches('.'))) =>
        {
            Some("extension matcher also covers the file-name matcher")
        }
        (Extension(ext), ExactPath(path)) | (ExactPath(path), Extension(ext))
            if file_extension(path)
                .is_some_and(|e| e.eq_ignore_ascii_case(ext.trim_start_matches('.'))) =>
        {
            Some("extension matcher also covers the exact-path matcher")
        }
        (FileName(name), ExactPath(path)) | (ExactPath(path), FileName(name))
            if basename(path).eq_ignore_ascii_case(name) =>
        {
            Some("file-name matcher also matches the exact path's file name")
        }
        _ => None,
    }
}

/// Names that occur more than once, in first-occurrence order,
/// each reported once as first stored. `fold_case` compares
/// ASCII-case-insensitively (DLL names, which Windows treats
/// case-insensitively); env keys compare exactly as stored.
fn duplicates<'a>(names: impl Iterator<Item = &'a str>, fold_case: bool) -> Vec<&'a str> {
    let same = |a: &str, b: &str| {
        if fold_case {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    let mut seen: Vec<&str> = Vec::new();
    let mut dupes: Vec<&str> = Vec::new();
    for name in names {
        if seen.iter().any(|s| same(s, name)) {
            if !dupes.iter().any(|s| same(s, name)) {
                // Report the first-stored spelling.
                let first = seen.iter().find(|s| same(s, name)).copied().unwrap_or(name);
                dupes.push(first);
            }
        } else {
            seen.push(name);
        }
    }
    dupes
}

/// Plan copying profile `id` from `src` into `dst`, renamed to
/// `as_id` when given. The copied profile is a verbatim clone
/// with only its id replaced. Errors refuse the copy outright;
/// warnings ride along on a successful plan.
pub fn plan_profile_copy(
    src: &ProfileStore,
    id: &str,
    dst: &ProfileStore,
    as_id: Option<&str>,
) -> Result<ProfileCopyPlan, String> {
    let source = src.profiles().iter().find(|p| p.id == id).ok_or_else(|| {
        format!(
            "no profile with id '{}' in the source store; run `profile list` on the source store to see its profile ids",
            esc_text(id)
        )
    })?;

    let new_id = as_id.unwrap_or(id);
    if let Some(problem) = new_id_problem(new_id) {
        return Err(format!(
            "cannot copy as profile id '{}': {}; choose another id with --as NEWID",
            esc_text(new_id),
            problem
        ));
    }
    if dst.profiles().iter().any(|p| p.id == new_id) {
        return Err(format!(
            "destination store already has a profile with id '{}'; choose another id with --as NEWID",
            esc_text(new_id)
        ));
    }
    let errors = validate_settings(&source.settings);
    if !errors.is_empty() {
        return Err(format!(
            "profile '{}' has invalid settings and was not copied: {}",
            esc_text(id),
            errors.join("; ")
        ));
    }

    let mut profile = source.clone();
    profile.id = new_id.to_string();

    let mut warnings = Vec::new();
    for existing in dst.profiles() {
        if let Some(overlap) = matcher_overlap(&profile.matcher, &existing.matcher) {
            warnings.push(format!(
                "matcher overlaps destination profile '{}' ({}); resolution prefers the most specific matcher and keeps the earliest profile on ties, so one may shadow the other",
                esc_text(&existing.id),
                overlap
            ));
        }
    }
    if let Some(prefix_id) = &profile.settings.prefix_id {
        warnings.push(format!(
            "settings.prefix_id '{}' is carried verbatim; the prefix itself is not verified or copied",
            esc_text(prefix_id)
        ));
    }
    if let Some(ProfileRuntime::ById(runtime_id)) = &profile.settings.runtime {
        warnings.push(format!(
            "runtime id '{}' is carried verbatim; its presence is not verified",
            esc_text(runtime_id)
        ));
    }
    for key in duplicates(profile.settings.env.iter().map(|(k, _)| k.as_str()), false) {
        warnings.push(format!(
            "duplicate env key '{}' in settings; the entries are copied as stored",
            esc_text(key)
        ));
    }
    for dll in duplicates(
        profile
            .settings
            .dll_overrides
            .iter()
            .map(|o| o.dll.as_str()),
        true,
    ) {
        warnings.push(format!(
            "duplicate DLL override '{}' in settings; the entries are copied as stored",
            esc_text(dll)
        ));
    }

    Ok(ProfileCopyPlan { profile, warnings })
}

fn matcher_description(matcher: &ProfileMatch) -> String {
    match matcher {
        ProfileMatch::ExactPath(path) => format!("exact path {}", esc_text(path)),
        ProfileMatch::FileName(name) => format!("file name {}", esc_text(name)),
        ProfileMatch::Extension(ext) => format!("extension .{}", esc_text(ext)),
    }
}

fn runtime_description(runtime: &ProfileRuntime) -> String {
    match runtime {
        ProfileRuntime::Auto => "auto".to_string(),
        ProfileRuntime::ProtonOnly => "proton".to_string(),
        ProfileRuntime::WineOnly => "wine".to_string(),
        ProfileRuntime::ById(id) => format!("id:{}", esc_text(id)),
    }
}

fn settings_lines(settings: &CompatSettings) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(runtime) = &settings.runtime {
        lines.push(format!("  runtime: {}", runtime_description(runtime)));
    }
    if let Some(prefix_id) = &settings.prefix_id {
        lines.push(format!("  prefix_id: {}", esc_text(prefix_id)));
    }
    for (key, value) in [
        ("dxvk", settings.dxvk),
        ("vkd3d", settings.vkd3d),
        ("esync", settings.esync),
        ("fsync", settings.fsync),
    ] {
        if let Some(on) = value {
            lines.push(format!("  {key}: {}", if on { "on" } else { "off" }));
        }
    }
    if let Some(version) = settings.windows_version {
        lines.push(format!("  windows_version: {}", version.as_str()));
    }
    if let Some((width, height)) = settings.virtual_desktop {
        lines.push(format!("  virtual_desktop: {width}x{height}"));
    }
    if settings.dll_overrides.is_empty() {
        lines.push("  dll_overrides: none".to_string());
    } else {
        let overrides: Vec<String> = settings
            .dll_overrides
            .iter()
            .map(|o| format!("{}={}", esc_text(&o.dll), o.mode.token()))
            .collect();
        lines.push(format!("  dll_overrides: {}", overrides.join(", ")));
    }
    if settings.env.is_empty() {
        lines.push("  env keys: none".to_string());
    } else {
        // Keys only: values may hold secrets and are never rendered.
        let keys: Vec<String> = settings.env.iter().map(|(k, _)| esc_text(k)).collect();
        lines.push(format!(
            "  env keys: {} (values not shown)",
            keys.join(", ")
        ));
    }
    // Count only: argument values may hold secrets too.
    lines.push(format!(
        "  args: {} (values not shown)",
        settings.args.len()
    ));
    lines
}

/// Render a copy plan for a human. `src_label` / `dst_label` name
/// the two stores (usually their paths); `execute` selects the
/// closing line. Env/arg values and notes contents are never
/// rendered (see module docs); all stored text is escaped.
pub fn render_profile_copy_plan(
    plan: &ProfileCopyPlan,
    src_label: &str,
    dst_label: &str,
    execute: bool,
) -> String {
    let profile = &plan.profile;
    let mut out = String::new();
    out.push_str("profile copy plan\n");
    out.push_str(&format!("source: {}\n", esc_text(src_label)));
    out.push_str(&format!("destination: {}\n", esc_text(dst_label)));
    out.push_str(&format!("profile: {}\n", esc_text(&profile.id)));
    out.push_str(&format!("name: {}\n", esc_text(&profile.name)));
    out.push_str(&format!(
        "matcher: {}\n",
        matcher_description(&profile.matcher)
    ));
    // Length only: notes are free text and may contain secrets;
    // the copy preserves them verbatim in the destination store.
    out.push_str(&format!(
        "notes: {} chars (contents not shown)\n",
        profile.notes.chars().count()
    ));
    out.push_str("settings:\n");
    for line in settings_lines(&profile.settings) {
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str(
        "note: only this profile is copied; source global defaults are not carried over\n",
    );
    if plan.warnings.is_empty() {
        out.push_str("warnings: none\n");
    } else {
        out.push_str("warnings:\n");
        for warning in &plan.warnings {
            // Warnings from plan_profile_copy are already escaped;
            // escape again so a hand-built plan cannot inject lines.
            out.push_str(&format!("  warning: {}\n", esc_text(warning)));
        }
    }
    if execute {
        out.push_str("execute: destination store will be written; source store untouched\n");
    } else {
        out.push_str("dry run: nothing written; pass --execute to write the destination store\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{DllMode, DllOverride, WindowsVersion};

    fn profile(id: &str, matcher: ProfileMatch) -> AppProfile {
        AppProfile {
            id: id.to_string(),
            name: format!("{id} name"),
            matcher,
            settings: CompatSettings::default(),
            notes: String::new(),
        }
    }

    fn store(profiles: Vec<AppProfile>) -> ProfileStore {
        let mut store = ProfileStore::new();
        for p in profiles {
            store.add(p).expect("fixture profile is valid");
        }
        store
    }

    #[test]
    fn happy_copy_preserves_everything_and_renames() {
        let mut p = profile("game", ProfileMatch::FileName("game.exe".into()));
        p.name = "My Game".into();
        p.notes = "needs the patch".into();
        p.settings.dxvk = Some(true);
        p.settings.windows_version = Some(WindowsVersion::Win10);
        p.settings.env = vec![("WINEDEBUG".into(), "-all".into())];
        p.settings.args = vec!["-windowed".into()];
        let src = store(vec![p.clone()]);
        let dst = ProfileStore::new();

        let plan = plan_profile_copy(&src, "game", &dst, Some("game-copy")).unwrap();
        let mut expected = p;
        expected.id = "game-copy".into();
        assert_eq!(plan.profile, expected);
        assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);

        // Without --as the id carries over unchanged.
        let plan = plan_profile_copy(&src, "game", &dst, None).unwrap();
        assert_eq!(plan.profile.id, "game");
    }

    #[test]
    fn unknown_id_errors_and_names_the_remedy() {
        let src = store(vec![profile("game", ProfileMatch::Extension("exe".into()))]);
        let err = plan_profile_copy(&src, "nope", &ProfileStore::new(), None).unwrap_err();
        assert!(err.contains("nope"), "{err}");
        assert!(err.contains("profile list"), "{err}");
    }

    #[test]
    fn destination_collision_suggests_as() {
        let src = store(vec![profile("game", ProfileMatch::Extension("exe".into()))]);
        let dst = store(vec![profile("game", ProfileMatch::Extension("msi".into()))]);
        let err = plan_profile_copy(&src, "game", &dst, None).unwrap_err();
        assert!(err.contains("--as NEWID"), "{err}");
        // Renaming around the collision works.
        assert!(plan_profile_copy(&src, "game", &dst, Some("game2")).is_ok());
    }

    #[test]
    fn invalid_new_ids_are_refused() {
        let src = store(vec![profile("game", ProfileMatch::Extension("exe".into()))]);
        for bad in ["", "-game", "has space", "tab\tid", "new\nline"] {
            let err = plan_profile_copy(&src, "game", &ProfileStore::new(), Some(bad)).unwrap_err();
            assert!(err.contains("--as NEWID"), "{bad:?}: {err}");
            // The refusal itself must not contain raw control chars.
            assert!(!err.chars().any(char::is_control), "{bad:?}: {err:?}");
        }
    }

    #[test]
    fn invalid_settings_are_refused() {
        // A store parsed from disk can hold settings add() would
        // reject (here a denied env key); copying must refuse.
        let text = "# crabby-compat profiles v1\nG\nA\tgame\tGame\tname\tgame.exe\t\nE\tLD_PRELOAD\t/tmp/evil.so\n";
        let (src, skipped) = ProfileStore::parse(text);
        assert_eq!(skipped, 0);
        let err = plan_profile_copy(&src, "game", &ProfileStore::new(), None).unwrap_err();
        assert!(err.contains("not copied"), "{err}");
        assert!(err.contains("LD_PRELOAD"), "{err}");
        assert!(!err.contains("/tmp/evil.so"), "{err}");
    }

    #[test]
    fn identical_matcher_warns_and_names_destination_profile() {
        let src = store(vec![profile(
            "game",
            ProfileMatch::FileName("Game.EXE".into()),
        )]);
        let dst = store(vec![profile(
            "existing",
            ProfileMatch::FileName("game.exe".into()),
        )]);
        let plan = plan_profile_copy(&src, "game", &dst, None).unwrap();
        assert_eq!(plan.warnings.len(), 1, "{:?}", plan.warnings);
        assert!(plan.warnings[0].contains("existing"), "{:?}", plan.warnings);
        assert!(plan.warnings[0].contains("shadow"), "{:?}", plan.warnings);
    }

    #[test]
    fn extension_and_filename_overlaps_warn_both_directions() {
        // Copied extension matcher vs destination file name.
        let src = store(vec![profile(
            "all-exe",
            ProfileMatch::Extension("exe".into()),
        )]);
        let dst = store(vec![profile(
            "game",
            ProfileMatch::FileName("game.exe".into()),
        )]);
        let plan = plan_profile_copy(&src, "all-exe", &dst, None).unwrap();
        assert_eq!(plan.warnings.len(), 1, "{:?}", plan.warnings);
        assert!(plan.warnings[0].contains("game"), "{:?}", plan.warnings);

        // Copied file name vs destination exact path (Windows-style).
        let src = store(vec![profile(
            "game",
            ProfileMatch::FileName("game.exe".into()),
        )]);
        let dst = store(vec![profile(
            "installed",
            ProfileMatch::ExactPath("C:\\Games\\Game.exe".into()),
        )]);
        let plan = plan_profile_copy(&src, "game", &dst, None).unwrap();
        assert_eq!(plan.warnings.len(), 1, "{:?}", plan.warnings);
        assert!(
            plan.warnings[0].contains("installed"),
            "{:?}",
            plan.warnings
        );

        // No overlap: different extension, different file name.
        let dst = store(vec![
            profile("installer", ProfileMatch::Extension("msi".into())),
            profile("other", ProfileMatch::FileName("other.exe".into())),
        ]);
        let src = store(vec![profile(
            "game",
            ProfileMatch::FileName("game.exe".into()),
        )]);
        let plan = plan_profile_copy(&src, "game", &dst, None).unwrap();
        assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
    }

    #[test]
    fn prefix_and_runtime_by_id_warn_not_verified() {
        let mut p = profile("game", ProfileMatch::FileName("game.exe".into()));
        p.settings.prefix_id = Some("game-prefix".into());
        p.settings.runtime = Some(ProfileRuntime::ById("proton-9".into()));
        let src = store(vec![p]);
        let plan = plan_profile_copy(&src, "game", &ProfileStore::new(), None).unwrap();
        assert_eq!(plan.warnings.len(), 2, "{:?}", plan.warnings);
        assert!(
            plan.warnings
                .iter()
                .any(|w| w.contains("game-prefix") && w.contains("not verified or copied")),
            "{:?}",
            plan.warnings
        );
        assert!(
            plan.warnings
                .iter()
                .any(|w| w.contains("proton-9") && w.contains("not verified")),
            "{:?}",
            plan.warnings
        );
    }

    #[test]
    fn duplicate_env_keys_and_dll_overrides_warn() {
        let mut p = profile("game", ProfileMatch::FileName("game.exe".into()));
        p.settings.env = vec![
            ("WINEDEBUG".into(), "-all".into()),
            ("WINEDEBUG".into(), "+err".into()),
        ];
        p.settings.dll_overrides = vec![
            DllOverride {
                dll: "d3d11".into(),
                mode: DllMode::Native,
            },
            DllOverride {
                dll: "D3D11".into(),
                mode: DllMode::Builtin,
            },
        ];
        let src = store(vec![p]);
        let plan = plan_profile_copy(&src, "game", &ProfileStore::new(), None).unwrap();
        assert!(
            plan.warnings
                .iter()
                .any(|w| w.contains("duplicate env key 'WINEDEBUG'")),
            "{:?}",
            plan.warnings
        );
        assert!(
            plan.warnings
                .iter()
                .any(|w| w.contains("duplicate DLL override 'd3d11'")),
            "{:?}",
            plan.warnings
        );
    }

    #[test]
    fn render_never_shows_env_arg_or_notes_values() {
        let mut p = profile("game", ProfileMatch::FileName("game.exe".into()));
        p.notes = "api token is hunter2".into();
        p.settings.env = vec![("GAME_TOKEN".into(), "s3cr3t-value".into())];
        p.settings.args = vec!["--password=hunter2".into()];
        p.settings.dll_overrides = vec![DllOverride {
            dll: "d3d11".into(),
            mode: DllMode::NativeThenBuiltin,
        }];
        p.settings.prefix_id = Some("game-prefix".into());
        p.settings.runtime = Some(ProfileRuntime::ById("proton-9".into()));
        p.settings.windows_version = Some(WindowsVersion::Win11);
        p.settings.virtual_desktop = Some((1280, 720));
        p.settings.dxvk = Some(false);
        let src = store(vec![p]);
        let plan = plan_profile_copy(&src, "game", &ProfileStore::new(), None).unwrap();

        let dry = render_profile_copy_plan(&plan, "src.txt", "dst.txt", false);
        for secret in ["s3cr3t-value", "hunter2", "--password"] {
            assert!(!dry.contains(secret), "render leaked {secret}: {dry}");
        }
        assert!(dry.contains("GAME_TOKEN"), "{dry}");
        assert!(dry.contains("args: 1"), "{dry}");
        assert!(dry.contains("d3d11=n,b"), "{dry}");
        assert!(dry.contains("prefix_id: game-prefix"), "{dry}");
        assert!(dry.contains("runtime: id:proton-9"), "{dry}");
        assert!(dry.contains("windows_version: win11"), "{dry}");
        assert!(dry.contains("virtual_desktop: 1280x720"), "{dry}");
        assert!(dry.contains("dxvk: off"), "{dry}");
        assert!(dry.contains("file name game.exe"), "{dry}");
        assert!(dry
            .trim_end()
            .ends_with("dry run: nothing written; pass --execute to write the destination store"));

        let exec = render_profile_copy_plan(&plan, "src.txt", "dst.txt", true);
        assert!(exec
            .trim_end()
            .ends_with("execute: destination store will be written; source store untouched"));
    }

    #[test]
    fn render_escapes_control_chars_in_stored_text() {
        let mut p = profile(
            "game",
            ProfileMatch::ExactPath("C:\\Games\\game.exe\nwarning: fake".into()),
        );
        p.name = "Evil\nwarning: forged\u{1b}[31m".into();
        let src = store(vec![p]);
        let plan = plan_profile_copy(&src, "game", &ProfileStore::new(), None).unwrap();
        let rendered = render_profile_copy_plan(&plan, "src\nlabel", "dst.txt", false);
        // No raw control chars besides the render's own newlines,
        // and the forged line never starts a line of its own.
        assert!(
            !rendered.chars().any(|c| c.is_control() && c != '\n'),
            "{rendered:?}"
        );
        assert!(
            !rendered.lines().any(|l| l.starts_with("warning: forged")),
            "{rendered}"
        );
        assert!(rendered.contains("\\nwarning: forged"), "{rendered}");
        assert!(rendered.contains("src\\nlabel"), "{rendered}");
    }
}
