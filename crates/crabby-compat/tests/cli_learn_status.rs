//! `learn status <store> [--program KEY]`: store-consistency
//! assessment plus one program's learned state. Strict rc2
//! validation precedes any file read, a missing store is rc1
//! and never created, corrupt lines are warned and block
//! readiness, stored text cannot forge the final ready line,
//! and rc0 means exactly "ready".

use std::path::PathBuf;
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

fn fixture_store(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    std::env::temp_dir().join(format!(
        "crabby-compat-learn-status-{tag}-{}-{}.txt",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ))
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn write_store(tag: &str, text: &str) -> PathBuf {
    let path = fixture_store(tag);
    std::fs::write(&path, text).unwrap();
    path
}

#[test]
fn status_validates_strictly_before_reading_the_store() {
    // Every malformed shape is rc2 against a nonexistent store,
    // proving validation precedes the file read, and creates
    // nothing.
    let store = fixture_store("strict");
    let _ = std::fs::remove_file(&store);
    let s = store.to_str().unwrap();
    for args in [
        vec!["learn", "status"],
        vec!["learn", "status", s, "extra"],
        vec!["learn", "status", s, "game.exe"],
        vec!["learn", "status", s, "--bogus", "game.exe"],
        vec!["learn", "status", s, "--program"],
        vec!["learn", "status", s, "--program", ""],
        vec!["learn", "status", s, "--program", "--all"],
        vec!["learn", "status", s, "--program", "/"],
        vec!["learn", "status", s, "--program", ".."],
        vec!["learn", "status", s, "--program", "bad\u{7}key.exe"],
        vec![
            "learn",
            "status",
            s,
            "--program",
            "game.exe",
            "--program",
            "other.exe",
        ],
        vec!["learn", "status", "", "--program", "game.exe"],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
        assert!(!store.exists(), "malformed status created {s}: {args:?}");
    }
}

#[test]
fn missing_store_is_rc1_and_never_created() {
    let store = fixture_store("missing");
    let _ = std::fs::remove_file(&store);
    let s = store.to_str().unwrap();
    for args in [
        vec!["learn", "status", s],
        vec!["learn", "status", s, "--program", "game.exe"],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 1, "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains("learn consent"), "{}", stderr(&out));
        assert!(!store.exists(), "status created a missing store");
    }
}

#[test]
fn ready_store_exits_zero_with_verdict_last() {
    let text = format!(
        "C\ton\nF\tgame.exe\twine:wine\tmissing-dll\t{}\tsecret-signature-text\n\
         S\tother.exe\tproton:P\t2\n",
        now_unix() - 60
    );
    let store = write_store("ready", &text);
    let out = run(&["learn", "status", store.to_str().unwrap()]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let shown = stdout(&out);
    assert!(shown.contains("consent: on (recording locally)"), "{shown}");
    assert!(shown.contains("problems: 0"), "{shown}");
    assert!(shown.trim_end().ends_with("learn status: ready"), "{shown}");
    // Stderr signature text is never printed, only lengths.
    assert!(!shown.contains("secret-signature-text"), "{shown}");
    // Read-only: the store is byte-identical afterwards.
    assert_eq!(std::fs::read_to_string(&store).unwrap(), text);
    let _ = std::fs::remove_file(&store);
}

#[test]
fn consent_off_with_records_is_not_ready() {
    let store = write_store(
        "consent-off",
        &format!(
            "C\toff\nF\tgame.exe\twine:wine\tcrash\t{}\tsegfault\n",
            now_unix() - 60
        ),
    );
    let out = run(&["learn", "status", store.to_str().unwrap()]);
    assert_eq!(code(&out), 1, "{}", stdout(&out));
    let shown = stdout(&out);
    assert!(shown.contains("consent is off"), "{shown}");
    assert!(shown.contains("learn forget"), "{shown}");
    assert!(shown.trim_end().ends_with("problem(s))"), "{shown}");
    let _ = std::fs::remove_file(&store);
}

#[test]
fn corrupt_lines_are_warned_and_block_readiness() {
    let store = write_store(
        "corrupt",
        &format!(
            "C\ton\ngarbage line\nF\tgame.exe\twine:wine\tcrash\t{}\tsegfault\n",
            now_unix() - 60
        ),
    );
    let out = run(&["learn", "status", store.to_str().unwrap()]);
    assert_eq!(code(&out), 1, "{}", stdout(&out));
    assert!(
        stderr(&out).contains("skipped 1 corrupt store line(s)"),
        "{}",
        stderr(&out)
    );
    let shown = stdout(&out);
    assert!(
        shown.contains("1 corrupt store line(s) were skipped"),
        "{shown}"
    );
    assert!(
        !shown.lines().any(|l| l == "learn status: ready"),
        "{shown}"
    );
    let _ = std::fs::remove_file(&store);
}

#[test]
fn program_resolution_shows_history_and_recommendation() {
    let store = write_store(
        "program",
        &format!(
            "C\ton\n\
             F\tgame.exe\twine:wine\tmissing-dll\t{}\tlibrary a.dll not found\n\
             S\tgame.exe\tproton:P\t2\n",
            now_unix() - 60
        ),
    );
    let s = store.to_str().unwrap();
    // A path resolves by its lowercase file-name key, like the
    // other learn subcommands. Mixed success+failure is a
    // warning, so this still exits 0.
    let out = run(&["learn", "status", s, "--program", "/games/Game.exe"]);
    assert_eq!(code(&out), 0, "{} {}", stdout(&out), stderr(&out));
    let shown = stdout(&out);
    assert!(shown.contains("program: game.exe"), "{shown}");
    assert!(shown.contains("known: yes"), "{shown}");
    assert!(shown.contains("excluded: no"), "{shown}");
    assert!(shown.contains("runtime: wine:wine failures=1"), "{shown}");
    assert!(
        shown.contains("runtime: proton:P failures=0 successes=2"),
        "{shown}"
    );
    assert!(shown.contains("recommendation:"), "{shown}");
    assert!(shown.trim_end().ends_with("learn status: ready"), "{shown}");
    let _ = std::fs::remove_file(&store);
}

#[test]
fn unknown_program_is_rc1_with_show_remedy() {
    let store = write_store("unknown", "C\ton\nS\tgame.exe\tproton:P\t1\n");
    let out = run(&[
        "learn",
        "status",
        store.to_str().unwrap(),
        "--program",
        "nope.exe",
    ]);
    assert_eq!(code(&out), 1, "{}", stdout(&out));
    let shown = stdout(&out);
    assert!(shown.contains("known: no"), "{shown}");
    assert!(shown.contains("learn show"), "{shown}");
    assert!(
        !shown.lines().any(|l| l == "learn status: ready"),
        "{shown}"
    );
    let _ = std::fs::remove_file(&store);
}

#[test]
fn excluded_only_program_resolves_and_stays_ready() {
    let store = write_store("excluded", "C\ton\nX\twork.exe\n");
    let out = run(&[
        "learn",
        "status",
        store.to_str().unwrap(),
        "--program",
        "work.exe",
    ]);
    assert_eq!(code(&out), 0, "{}", stdout(&out));
    let shown = stdout(&out);
    assert!(shown.contains("known: yes"), "{shown}");
    assert!(shown.contains("excluded: yes"), "{shown}");
    assert!(shown.contains("recording allowed: no"), "{shown}");
    let _ = std::fs::remove_file(&store);
}

#[test]
fn stored_text_cannot_forge_the_ready_line() {
    // Planted program key + signature carrying CR, an escape
    // sequence, and the verdict text. The report must escape
    // the key, never print the signature, and end not-ready.
    let store = write_store(
        "forged",
        &format!(
            "C\ton\nF\tbad\u{1b}[2K\rlearn status: ready\twine:wine\tcrash\t{}\t\
             \u{1b}[2K\rlearn status: ready topsecret\n",
            now_unix() - 60
        ),
    );
    let out = run(&["learn", "status", store.to_str().unwrap()]);
    assert_eq!(code(&out), 1, "{}", stdout(&out));
    let shown = stdout(&out);
    assert!(!shown.contains('\u{1b}'), "raw escape: {shown:?}");
    assert!(!shown.contains('\r'), "raw CR: {shown:?}");
    assert!(!shown.contains("topsecret"), "signature leaked: {shown}");
    assert!(
        !shown.lines().any(|l| l == "learn status: ready"),
        "forged ready line: {shown}"
    );
    assert!(shown.contains("\\u{1b}"), "escaped form shown: {shown}");
    let _ = std::fs::remove_file(&store);
}
