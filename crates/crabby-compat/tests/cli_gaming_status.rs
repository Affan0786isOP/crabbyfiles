//! `gaming status <settings.txt> [--game <exe>]` CLI contract:
//! strict argument validation (exit 2) before any file read,
//! missing/unparseable settings exit 1 without creating the
//! file, and the rendered `ready: yes|no` line governs the
//! exit code. Fixture settings text only — nothing is written
//! or launched, and env values must never reach stdout.

use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_crabby-compat"))
        .args(args)
        .output()
        .expect("spawn crabby-compat")
}

fn code(out: &Output) -> i32 {
    out.status.code().expect("exit code")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn fixture_dir(tag: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "crabby-gaming-status-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A ready settings file in the exact GamingSettings text form
/// `gaming.rs` parses: a Proton default carrying an env entry,
/// a Wine profile, one game assigned to Wine explicitly, and
/// one game inheriting the default.
const READY: &str = "\
# gaming settings
game_mode.enabled=true
default_compat_profile_id=proton-stable
compat=proton-stable|Proton (stable)|proton|9.0|true|true|fsync|~/.local/share/crabby/compat/proton-stable|PROTON_LOG=1;CRABBY_SECRET_TOKEN=hunter2-secret-value|-novid
compat=wine-staging|Wine Staging|wine|staging|true|false|esync|.local/share/crabby/compat/wine-staging||
game=example-game|Example Game|game.exe|discrete||wine-staging|
game=other|Other|other.exe|integrated|60||
";

#[test]
fn strict_args_are_usage_errors_before_any_file_read() {
    let dir = fixture_dir("strict");
    let missing = dir.join("settings.txt");
    let p = missing.to_str().unwrap();
    // Every malformed form is a usage error (exit 2) even
    // though the settings path does not exist: validation
    // precedes the file read, and the file is never created.
    let cases: Vec<Vec<&str>> = vec![
        vec!["gaming"],
        vec!["gaming", "bogus", p],
        vec!["gaming", "status"],
        vec!["gaming", "status", ""],
        vec!["gaming", "status", "--game", "game.exe"],
        vec!["gaming", "status", p, "extra"],
        vec!["gaming", "status", p, "--bogus"],
        vec!["gaming", "status", p, "--execute"],
        vec!["gaming", "status", p, "--store", "profiles.txt"],
        vec!["gaming", "status", p, "--program", "game.exe"],
        vec!["gaming", "status", p, "--game"],
        vec!["gaming", "status", p, "--game", ""],
        vec!["gaming", "status", p, "--game", "--execute"],
        vec!["gaming", "status", p, "--game=game.exe"],
        vec![
            "gaming",
            "status",
            p,
            "--game",
            "game.exe",
            "--game",
            "other.exe",
        ],
        vec!["gaming", "status", p, "--game", "game.exe", "extra"],
    ];
    assert!(cases.len() >= 12);
    for args in &cases {
        let out = run(args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
        assert!(!missing.exists(), "{args:?} created the settings file");
    }
    // The usage text documents the status form.
    let out = run(&["gaming", "status"]);
    assert!(
        stderr(&out).contains("gaming status <settings.txt> [--game <exe>]"),
        "{}",
        stderr(&out)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_settings_file_exits_1_and_is_not_created() {
    let dir = fixture_dir("missing");
    let missing = dir.join("settings.txt");
    let p = missing.to_str().unwrap();
    for args in [
        vec!["gaming", "status", p],
        vec!["gaming", "status", p, "--game", "game.exe"],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 1, "{args:?}: {}", stderr(&out));
        assert!(!missing.exists(), "{args:?} created the settings file");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ready_settings_report_ready_and_resolve_games() {
    let dir = fixture_dir("ready");
    let settings = dir.join("settings.txt");
    std::fs::write(&settings, READY).unwrap();
    let p = settings.to_str().unwrap();

    let out = run(&["gaming", "status", p]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let shown = stdout(&out);
    assert!(shown.contains("ready: yes"), "{shown}");
    // Env keys are named; env values never reach stdout.
    assert!(shown.contains("CRABBY_SECRET_TOKEN"), "{shown}");
    assert!(!shown.contains("hunter2-secret-value"), "{shown}");

    // Explicit per-game assignment (Wine) resolves.
    let out = run(&["gaming", "status", p, "--game", "game.exe"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(stdout(&out).contains("ready: yes"), "{}", stdout(&out));

    // Assignment inheriting the default profile resolves too.
    let out = run(&["gaming", "status", p, "--game", "other.exe"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(stdout(&out).contains("ready: yes"), "{}", stdout(&out));

    // An executable with no assignment is not ready, names
    // the executable, and points at the remedy.
    let out = run(&["gaming", "status", p, "--game", "unknown.exe"]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let shown = stdout(&out);
    assert!(shown.contains("unknown.exe"), "{shown}");
    assert!(shown.contains("Settings"), "{shown}");

    // Status is read-only: the settings file is untouched.
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), READY);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dangling_default_is_not_ready() {
    let dir = fixture_dir("dangling-default");
    let settings = dir.join("settings.txt");
    let p = settings.to_str().unwrap();

    // Default id set but no compat profiles at all: the file
    // parses, and the assessment must call it not ready.
    std::fs::write(&settings, "default_compat_profile_id=missing\n").unwrap();
    let out = run(&["gaming", "status", p]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    assert!(stdout(&out).contains("ready: no"), "{}", stdout(&out));

    // Default id dangling beside real profiles is refused by
    // the parser itself, still exit 1.
    std::fs::write(
        &settings,
        "default_compat_profile_id=missing\n\
         compat=native|Native|native||false|false|none|||\n",
    )
    .unwrap();
    let out = run(&["gaming", "status", p]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    assert!(
        stderr(&out).contains("unknown compat profile"),
        "{}",
        stderr(&out)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dangling_game_profile_is_not_ready() {
    let dir = fixture_dir("dangling-game");
    let settings = dir.join("settings.txt");
    let p = settings.to_str().unwrap();

    // Explicit assignment to a profile that does not exist:
    // the parser refuses the file, exit 1.
    std::fs::write(
        &settings,
        "default_compat_profile_id=native\n\
         compat=native|Native|native||false|false|none|||\n\
         game=example-game|Example Game|game.exe|discrete||missing-profile|\n",
    )
    .unwrap();
    let out = run(&["gaming", "status", p, "--game", "game.exe"]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    assert!(
        stderr(&out).contains("unknown compat profile"),
        "{}",
        stderr(&out)
    );

    // Assignment inheriting a default that does not resolve
    // (default id set, no profiles): the game resolves to no
    // profile and the report says not ready.
    std::fs::write(
        &settings,
        "default_compat_profile_id=missing\n\
         game=example-game|Example Game|game.exe|discrete|||\n",
    )
    .unwrap();
    let out = run(&["gaming", "status", p, "--game", "game.exe"]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    assert!(stdout(&out).contains("ready: no"), "{}", stdout(&out));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parse_errors_exit_1_without_leaking_env_values() {
    let dir = fixture_dir("parse-error");
    let settings = dir.join("settings.txt");
    std::fs::write(
        &settings,
        "compat=x|X|bogus|9.0|true|true|fsync|pfx|CRABBY_SECRET_TOKEN=hunter2-secret-value|\n",
    )
    .unwrap();
    let out = run(&["gaming", "status", settings.to_str().unwrap()]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    assert!(stderr(&out).contains("unknown runtime"), "{}", stderr(&out));
    assert!(!stdout(&out).contains("hunter2-secret-value"));
    assert!(!stderr(&out).contains("hunter2-secret-value"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gaming_import_dry_run_still_works() {
    let dir = fixture_dir("import");
    let settings = dir.join("settings.txt");
    std::fs::write(&settings, READY).unwrap();
    let p = settings.to_str().unwrap();
    let out = run(&["gaming", "import", p]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(stdout(&out).contains("dry run"), "{}", stdout(&out));
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), READY);
    let _ = std::fs::remove_dir_all(&dir);
}
