//! Status assessment for a stored gaming-settings import.
//!
//! `gaming import` converts a Settings gaming file into compat
//! settings, but nothing resolved a stored file on its own: which
//! profile each game actually gets (its own assignment, the
//! default, a dangling reference, or nothing), and whether the
//! file is internally consistent at all. This module is that
//! read-only core for a `gaming status <settings.txt> [--game EXE]`
//! bridge: [`assess`] classifies problems (the file cannot be
//! honoured as stored) versus warnings (honoured, with the same
//! expressiveness limits `gaming.rs` notes on conversion),
//! [`resolve_game`] resolves one executable, and [`render`]
//! prints the whole picture with a final `ready: yes|no` verdict.
//!
//! Honesty rules: env *values* never render (keys only), launch
//! args render as a count only, and every piece of stored text is
//! escaped so a hostile name/title/executable cannot inject a
//! fake `ready:` line (or terminal escapes) into the output.

use crate::gaming::{
    GamingCompatImport, GamingCompatProfile, GamingGameAssignment, GamingRuntime, GamingSync,
};
use crate::textfmt::esc_display;

/// Problems block readiness; warnings do not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GamingAssessment {
    pub problems: Vec<String>,
    pub warnings: Vec<String>,
}

impl GamingAssessment {
    pub fn is_ready(&self) -> bool {
        self.problems.is_empty()
    }
}

/// One game's assignment resolved against the import's profiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedGame<'a> {
    pub assignment: &'a GamingGameAssignment,
    /// `None` when the referenced profile id dangles or there is
    /// nothing to inherit.
    pub profile: Option<&'a GamingCompatProfile>,
    /// The profile (or dangling reference) came from the default,
    /// not from the game's own assignment.
    pub via_default: bool,
}

/// How one assignment resolves, keeping the dangling id so render
/// can name it instead of collapsing it into "unresolved".
enum Resolution<'a> {
    Resolved(&'a GamingCompatProfile),
    Dangling(&'a str),
    Unresolved,
}

fn resolve_assignment<'a>(
    import: &'a GamingCompatImport,
    assignment: &'a GamingGameAssignment,
) -> (Resolution<'a>, bool) {
    // An explicit assignment never falls back to the default, even
    // when it dangles: silently launching under a different profile
    // than the one stored would be a lie about what was configured.
    if let Some(id) = &assignment.compat_profile_id {
        return match import.profile(id) {
            Some(profile) => (Resolution::Resolved(profile), false),
            None => (Resolution::Dangling(id), false),
        };
    }
    match &import.default_profile_id {
        Some(id) => match import.profile(id) {
            Some(profile) => (Resolution::Resolved(profile), true),
            None => (Resolution::Dangling(id), true),
        },
        None => (Resolution::Unresolved, false),
    }
}

/// Resolve one executable (matched case-insensitively, as Windows
/// executable names are) to its assignment and effective profile.
/// `None` means no assignment exists for that executable at all.
pub fn resolve_game<'a>(
    import: &'a GamingCompatImport,
    executable: &str,
) -> Option<ResolvedGame<'a>> {
    let assignment = import
        .games
        .iter()
        .find(|g| g.executable.eq_ignore_ascii_case(executable))?;
    let (resolution, via_default) = resolve_assignment(import, assignment);
    let profile = match resolution {
        Resolution::Resolved(profile) => Some(profile),
        Resolution::Dangling(_) | Resolution::Unresolved => None,
    };
    Some(ResolvedGame {
        assignment,
        profile,
        via_default,
    })
}

/// One problem per duplicated key, in first-seen order. `key`
/// normalises for comparison; the message names the first-seen
/// spelling and the total count.
fn duplicate_problems<'a>(
    items: impl Iterator<Item = &'a str>,
    key: impl Fn(&str) -> String,
    label: &str,
) -> Vec<String> {
    let mut seen: Vec<(String, &'a str, usize)> = Vec::new();
    for item in items {
        let k = key(item);
        match seen.iter_mut().find(|(existing, _, _)| *existing == k) {
            Some(entry) => entry.2 += 1,
            None => seen.push((k, item, 1)),
        }
    }
    seen.into_iter()
        .filter(|(_, _, count)| *count > 1)
        .map(|(_, first, count)| format!("duplicate {label} {first:?} ({count} entries)"))
        .collect()
}

/// Assess a stored import for internal consistency and for the
/// expressiveness limits a compat launch would hit.
pub fn assess(import: &GamingCompatImport) -> GamingAssessment {
    let mut problems = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    problems.extend(duplicate_problems(
        import.profiles.iter().map(|p| p.id.as_str()),
        str::to_string,
        "profile id",
    ));
    problems.extend(duplicate_problems(
        import.games.iter().map(|g| g.id.as_str()),
        str::to_string,
        "game id",
    ));
    problems.extend(duplicate_problems(
        import.games.iter().map(|g| g.executable.as_str()),
        |exe| exe.to_ascii_lowercase(),
        "executable",
    ));

    if let Some(id) = &import.default_profile_id {
        if import.profile(id).is_none() {
            problems.push(format!(
                "default profile {id:?} does not match any stored profile"
            ));
        }
    }
    for game in &import.games {
        match &game.compat_profile_id {
            Some(id) if import.profile(id).is_none() => {
                problems.push(format!(
                    "game {:?} references unknown compat profile {id:?}",
                    game.executable
                ));
            }
            None if import.default_profile_id.is_none() => {
                problems.push(format!(
                    "game {:?} has no compat profile and no default profile to inherit",
                    game.executable
                ));
            }
            _ => {}
        }
    }

    for profile in &import.profiles {
        if profile.runtime == GamingRuntime::Native {
            warnings.push(format!(
                "profile {:?} is native: no Wine/Proton launch applies",
                profile.id
            ));
        }
        if !profile.version.is_empty() {
            warnings.push(format!(
                "profile {:?} pins {} version {:?}; compat runtime choice cannot \
                 express a version pin",
                profile.id,
                profile.runtime.as_str(),
                profile.version
            ));
        }
        if !profile.prefix.is_empty() {
            warnings.push(format!(
                "profile {:?} prefix path {:?} is unmanaged; register or resolve \
                 a managed prefix before launch",
                profile.id, profile.prefix
            ));
        }
        let referenced = import
            .games
            .iter()
            .any(|g| g.compat_profile_id.as_deref() == Some(profile.id.as_str()));
        let is_default = import.default_profile_id.as_deref() == Some(profile.id.as_str());
        if !referenced && !is_default {
            warnings.push(format!(
                "profile {:?} is not referenced by any game and is not the default (unused)",
                profile.id
            ));
        }
    }
    // Identical warnings (e.g. from duplicate profile entries) say
    // nothing twice; keep first occurrence order.
    let mut deduped: Vec<String> = Vec::new();
    for warning in warnings {
        if !deduped.contains(&warning) {
            deduped.push(warning);
        }
    }

    GamingAssessment {
        problems,
        warnings: deduped,
    }
}

/// Escape stored text for one-line output via the shared
/// display escaper, so stored text can neither forge an output
/// line nor smuggle terminal escapes or bidi/format controls.
fn esc(text: &str) -> String {
    esc_display(text)
}

fn sync_str(sync: GamingSync) -> &'static str {
    match sync {
        GamingSync::None => "none",
        GamingSync::Esync => "esync",
        GamingSync::Fsync => "fsync",
    }
}

fn or_dash(text: &str) -> String {
    if text.is_empty() {
        "-".to_string()
    } else {
        esc(text)
    }
}

/// `profile=<id>`, `profile=<id> (via default)`,
/// `profile=<id> (dangling)`, or `profile=unresolved`.
fn resolution_text(resolution: &Resolution<'_>, via_default: bool) -> String {
    match resolution {
        Resolution::Resolved(profile) if via_default => {
            format!("profile={} (via default)", esc(&profile.id))
        }
        Resolution::Resolved(profile) => format!("profile={}", esc(&profile.id)),
        Resolution::Dangling(id) if via_default => {
            format!("profile={} (dangling, via default)", esc(id))
        }
        Resolution::Dangling(id) => format!("profile={} (dangling)", esc(id)),
        Resolution::Unresolved => "profile=unresolved".to_string(),
    }
}

/// Render the full status: profiles, default, games, an optional
/// focused resolution for `game`, then problems, warnings, and a
/// final line that is exactly `ready: yes` or `ready: no`.
pub fn render(
    import: &GamingCompatImport,
    assessment: &GamingAssessment,
    game: Option<&str>,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("profiles: {}\n", import.profiles.len()));
    for profile in &import.profiles {
        let env_keys = if profile.env.is_empty() {
            "-".to_string()
        } else {
            profile
                .env
                .iter()
                .map(|(key, _value)| esc(key))
                .collect::<Vec<_>>()
                .join(",")
        };
        out.push_str(&format!(
            "profile: id={} name={} runtime={} version={} dxvk={} vkd3d={} \
             sync={} prefix={} env_keys={} launch_args={}\n",
            esc(&profile.id),
            esc(&profile.name),
            profile.runtime.as_str(),
            or_dash(&profile.version),
            profile.dxvk,
            profile.vkd3d,
            sync_str(profile.sync),
            or_dash(&profile.prefix),
            env_keys,
            profile.launch_args.len(),
        ));
    }
    match &import.default_profile_id {
        None => out.push_str("default_profile: none\n"),
        Some(id) if import.profile(id).is_some() => {
            out.push_str(&format!("default_profile: {}\n", esc(id)));
        }
        Some(id) => {
            out.push_str(&format!("default_profile: {} (dangling)\n", esc(id)));
        }
    }
    out.push_str(&format!("games: {}\n", import.games.len()));
    for assignment in &import.games {
        let (resolution, via_default) = resolve_assignment(import, assignment);
        out.push_str(&format!(
            "game: executable={} title={} {}\n",
            esc(&assignment.executable),
            esc(&assignment.title),
            resolution_text(&resolution, via_default),
        ));
    }
    if let Some(executable) = game {
        match resolve_game(import, executable) {
            Some(resolved) => {
                let (resolution, via_default) = resolve_assignment(import, resolved.assignment);
                out.push_str(&format!(
                    "resolved_game: executable={} title={} {}\n",
                    esc(&resolved.assignment.executable),
                    esc(&resolved.assignment.title),
                    resolution_text(&resolution, via_default),
                ));
            }
            None => {
                out.push_str(&format!(
                    "resolved_game: executable={} no assignment\n",
                    esc(executable)
                ));
            }
        }
    }
    // Problem/warning text embeds stored ids and executables, so
    // it is escaped as a whole like every other stored field.
    for problem in &assessment.problems {
        out.push_str(&format!("problem: {}\n", esc(problem)));
    }
    for warning in &assessment.warnings {
        out.push_str(&format!("warning: {}\n", esc(warning)));
    }
    out.push_str(if assessment.is_ready() {
        "ready: yes\n"
    } else {
        "ready: no\n"
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str, runtime: GamingRuntime) -> GamingCompatProfile {
        GamingCompatProfile {
            id: id.to_string(),
            name: format!("{id} name"),
            runtime,
            version: String::new(),
            dxvk: false,
            vkd3d: false,
            sync: GamingSync::None,
            prefix: String::new(),
            env: Vec::new(),
            launch_args: Vec::new(),
        }
    }

    fn game(id: &str, executable: &str, profile: Option<&str>) -> GamingGameAssignment {
        GamingGameAssignment {
            id: id.to_string(),
            title: format!("{id} title"),
            executable: executable.to_string(),
            compat_profile_id: profile.map(str::to_string),
        }
    }

    /// A clean import: one referenced Proton profile, no default.
    fn clean() -> GamingCompatImport {
        GamingCompatImport {
            profiles: vec![profile("proton", GamingRuntime::Proton)],
            default_profile_id: None,
            games: vec![game("g1", "game.exe", Some("proton"))],
        }
    }

    #[test]
    fn clean_import_is_ready() {
        let import = clean();
        let assessment = assess(&import);
        assert!(assessment.is_ready(), "{assessment:?}");
        assert!(assessment.warnings.is_empty(), "{assessment:?}");
        let text = render(&import, &assessment, None);
        assert!(text.contains("profiles: 1\n"), "{text}");
        assert!(text.contains("default_profile: none\n"), "{text}");
        assert!(text.contains("games: 1\n"), "{text}");
        assert!(
            text.contains("game: executable=game.exe title=g1 title profile=proton\n"),
            "{text}"
        );
        assert!(text.ends_with("ready: yes\n"), "{text}");
    }

    #[test]
    fn dangling_default_is_a_problem() {
        let mut import = clean();
        import.default_profile_id = Some("missing".to_string());
        let assessment = assess(&import);
        assert!(!assessment.is_ready());
        assert!(
            assessment
                .problems
                .iter()
                .any(|p| p.contains("default profile \"missing\"")),
            "{assessment:?}"
        );
        let text = render(&import, &assessment, None);
        assert!(
            text.contains("default_profile: missing (dangling)\n"),
            "{text}"
        );
        assert!(text.ends_with("ready: no\n"), "{text}");
    }

    #[test]
    fn dangling_game_profile_is_a_problem() {
        let mut import = clean();
        import.games[0].compat_profile_id = Some("ghost".to_string());
        let assessment = assess(&import);
        assert!(
            assessment
                .problems
                .iter()
                .any(|p| p.contains("\"game.exe\"") && p.contains("\"ghost\"")),
            "{assessment:?}"
        );
        let text = render(&import, &assessment, Some("game.exe"));
        assert!(text.contains("profile=ghost (dangling)"), "{text}");
        assert!(text.ends_with("ready: no\n"), "{text}");
    }

    #[test]
    fn duplicates_are_problems_including_case_insensitive_executables() {
        let import = GamingCompatImport {
            profiles: vec![
                profile("proton", GamingRuntime::Proton),
                profile("proton", GamingRuntime::Wine),
            ],
            default_profile_id: Some("proton".to_string()),
            games: vec![
                game("g1", "Game.exe", Some("proton")),
                game("g1", "game.EXE", Some("proton")),
            ],
        };
        let assessment = assess(&import);
        for needle in [
            "duplicate profile id \"proton\"",
            "duplicate game id \"g1\"",
            "duplicate executable \"Game.exe\"",
        ] {
            assert!(
                assessment.problems.iter().any(|p| p.contains(needle)),
                "{needle:?} missing from {assessment:?}"
            );
        }
        assert!(!assessment.is_ready());
    }

    #[test]
    fn unresolved_game_is_a_problem_but_inheriting_is_not() {
        let mut import = clean();
        import.games[0].compat_profile_id = None;
        let assessment = assess(&import);
        assert!(
            assessment
                .problems
                .iter()
                .any(|p| p.contains("\"game.exe\"") && p.contains("no default")),
            "{assessment:?}"
        );
        let text = render(&import, &assessment, None);
        assert!(text.contains("profile=unresolved"), "{text}");

        // With a default to inherit, the same game is fine.
        import.default_profile_id = Some("proton".to_string());
        let assessment = assess(&import);
        assert!(assessment.is_ready(), "{assessment:?}");
        let text = render(&import, &assessment, None);
        assert!(text.contains("profile=proton (via default)"), "{text}");
    }

    #[test]
    fn native_version_prefix_and_unused_are_warnings_not_problems() {
        let mut native = profile("native", GamingRuntime::Native);
        native.version = "1.0".to_string();
        native.prefix = "prefixes/native".to_string();
        let import = GamingCompatImport {
            profiles: vec![native, profile("spare", GamingRuntime::Wine)],
            default_profile_id: Some("native".to_string()),
            games: vec![game("g1", "game.exe", None)],
        };
        let assessment = assess(&import);
        assert!(assessment.is_ready(), "{assessment:?}");
        for needle in [
            "is native: no Wine/Proton launch",
            "cannot express a version pin",
            "unmanaged; register or resolve a managed prefix",
            "\"spare\" is not referenced",
        ] {
            assert!(
                assessment.warnings.iter().any(|w| w.contains(needle)),
                "{needle:?} missing from {assessment:?}"
            );
        }
        // The default/referenced native profile is not "unused".
        assert!(
            !assessment
                .warnings
                .iter()
                .any(|w| w.contains("\"native\" is not referenced")),
            "{assessment:?}"
        );
        let text = render(&import, &assessment, None);
        assert!(text.contains("warning: "), "{text}");
        assert!(text.ends_with("ready: yes\n"), "{text}");
    }

    #[test]
    fn identical_warnings_are_deduped() {
        let import = GamingCompatImport {
            profiles: vec![
                profile("native", GamingRuntime::Native),
                profile("native", GamingRuntime::Native),
            ],
            default_profile_id: None,
            games: Vec::new(),
        };
        let assessment = assess(&import);
        let native_warnings = assessment
            .warnings
            .iter()
            .filter(|w| w.contains("is native"))
            .count();
        assert_eq!(native_warnings, 1, "{assessment:?}");
    }

    #[test]
    fn resolve_via_assignment_default_dangling_and_missing() {
        let mut import = clean();
        import.profiles.push(profile("wine", GamingRuntime::Wine));
        import.default_profile_id = Some("wine".to_string());
        import.games.push(game("g2", "other.exe", None));
        import.games.push(game("g3", "broken.exe", Some("ghost")));

        // Explicit assignment wins over the default; matching is
        // case-insensitive.
        let resolved = resolve_game(&import, "GAME.EXE").unwrap();
        assert_eq!(resolved.profile.map(|p| p.id.as_str()), Some("proton"));
        assert!(!resolved.via_default);

        // No assignment inherits the default.
        let resolved = resolve_game(&import, "other.exe").unwrap();
        assert_eq!(resolved.profile.map(|p| p.id.as_str()), Some("wine"));
        assert!(resolved.via_default);

        // A dangling explicit assignment does not fall back.
        let resolved = resolve_game(&import, "broken.exe").unwrap();
        assert!(resolved.profile.is_none());
        assert!(!resolved.via_default);

        // No assignment at all.
        assert!(resolve_game(&import, "absent.exe").is_none());
        let text = render(&import, &assess(&import), Some("absent.exe"));
        assert!(
            text.contains("resolved_game: executable=absent.exe no assignment\n"),
            "{text}"
        );
    }

    #[test]
    fn resolve_via_dangling_default_and_unresolved() {
        let mut import = clean();
        import.games[0].compat_profile_id = None;
        import.default_profile_id = Some("missing".to_string());
        let resolved = resolve_game(&import, "game.exe").unwrap();
        assert!(resolved.profile.is_none());
        assert!(resolved.via_default);
        let text = render(&import, &assess(&import), Some("game.exe"));
        assert!(
            text.contains("profile=missing (dangling, via default)"),
            "{text}"
        );

        import.default_profile_id = None;
        let resolved = resolve_game(&import, "game.exe").unwrap();
        assert!(resolved.profile.is_none());
        assert!(!resolved.via_default);
    }

    #[test]
    fn env_values_and_launch_args_never_render() {
        let mut import = clean();
        import.profiles[0].env = vec![
            ("PROTON_LOG".to_string(), "s3cr3t-value".to_string()),
            ("DXVK_HUD".to_string(), "full".to_string()),
        ];
        import.profiles[0].launch_args = vec!["-token".to_string(), "hunter2".to_string()];
        let text = render(&import, &assess(&import), None);
        assert!(text.contains("env_keys=PROTON_LOG,DXVK_HUD"), "{text}");
        assert!(text.contains("launch_args=2"), "{text}");
        assert!(!text.contains("s3cr3t-value"), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
        assert!(!text.contains("-token"), "{text}");
    }

    #[test]
    fn profile_line_shows_states_and_dashes() {
        let mut import = clean();
        import.profiles[0].version = "9.0".to_string();
        import.profiles[0].dxvk = true;
        import.profiles[0].sync = GamingSync::Fsync;
        import.profiles[0].prefix = "~/.local/share/compat/proton".to_string();
        let text = render(&import, &assess(&import), None);
        assert!(
            text.contains(
                "profile: id=proton name=proton name runtime=proton version=9.0 \
                 dxvk=true vkd3d=false sync=fsync \
                 prefix=~/.local/share/compat/proton env_keys=- launch_args=0\n"
            ),
            "{text}"
        );

        let import = clean();
        let text = render(&import, &assess(&import), None);
        assert!(text.contains("version=-"), "{text}");
        assert!(text.contains("prefix=-"), "{text}");
        assert!(text.contains("sync=none"), "{text}");
    }

    #[test]
    fn control_characters_cannot_forge_a_ready_line() {
        let mut import = clean();
        import.profiles[0].name = "evil\nready: yes".to_string();
        import.games[0].title = "x\r\nready: yes\u{1b}[31m".to_string();
        import.games[0].executable = "game.exe\nready: yes".to_string();
        import.games[0].compat_profile_id = Some("ghost\nready: yes".to_string());
        let assessment = assess(&import);
        assert!(!assessment.is_ready());
        let text = render(&import, &assessment, Some("game.exe\nready: yes"));
        let ready_lines: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("ready:"))
            .collect();
        assert_eq!(ready_lines, vec!["ready: no"], "{text}");
        assert!(text.ends_with("ready: no\n"), "{text}");
        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert!(text.contains("evil\\nready: yes"), "{text}");
    }

    #[test]
    fn render_escapes_bidi_and_separators_cannot_forge_ready() {
        let evil = "evil\nready: yes\u{1b}[2K\u{202e}\u{2028}\u{2066}ready: yes";
        let mut import = clean();
        import.profiles[0].id = evil.to_string();
        import.profiles[0].name = evil.to_string();
        import.profiles[0].version = evil.to_string();
        import.profiles[0].prefix = evil.to_string();
        import.profiles[0].env = vec![(evil.to_string(), "secret".to_string())];
        import.default_profile_id = Some(evil.to_string());
        import.games[0].title = evil.to_string();
        import.games[0].executable = evil.to_string();
        import.games[0].compat_profile_id = Some(evil.to_string());
        let assessment = GamingAssessment {
            problems: vec![evil.to_string()],
            warnings: vec![evil.to_string()],
        };
        let text = render(&import, &assessment, Some(evil));
        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert!(!text.contains('\u{202e}'), "{text:?}");
        assert!(!text.contains('\u{2028}'), "{text:?}");
        assert!(!text.contains('\u{2066}'), "{text:?}");
        assert!(!text.contains("secret"), "env value leaked: {text:?}");
        assert!(
            !text.lines().any(|line| line == "ready: yes"),
            "forged ready line: {text:?}"
        );
        assert!(text.contains("\\u{202e}"), "{text:?}");
        assert!(text.ends_with("ready: no\n"), "{text:?}");
    }
}
