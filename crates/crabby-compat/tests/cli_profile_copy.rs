//! `profile copy` CLI contract: dry-run by default (destination
//! never created, existing destination byte-for-byte unchanged),
//! `--execute` copies one profile between stores, `--as` renames
//! (including duplicating within one store), collisions and
//! unknown ids refuse, malformed invocations are usage errors
//! before any file is read, and env values are never printed.
//! Fixture stores only — nothing is launched.

use std::path::PathBuf;
use std::process::{Command, Output};

const SECRET: &str = "s3cr3t-env-value-do-not-print";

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

struct Fixture {
    dir: PathBuf,
    src: PathBuf,
    dst: PathBuf,
}

/// A hand-written store in the profile.rs text format: one
/// file-name profile `game` carrying an env entry whose value
/// must never appear in copy output.
fn seed_src(path: &PathBuf) {
    std::fs::write(
        path,
        format!(
            "# crabby-compat profiles v1\nG\n\
             A\tgame\tGame One\tname\tgame.exe\tseeded fixture\n\
             E\tDXVK_HUD\t{SECRET}\n"
        ),
    )
    .unwrap();
}

fn fixture() -> Fixture {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "crabby-profile-copy-test-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("src.txt");
    seed_src(&src);
    let dst = dir.join("dst.txt");
    Fixture { dir, src, dst }
}

impl Fixture {
    fn copy(&self, extra: &[&str]) -> Output {
        let mut args = vec![
            "profile",
            "copy",
            self.src.to_str().unwrap(),
            "game",
            self.dst.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        run(&args)
    }

    fn cleanup(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn dry_run_does_not_create_or_touch_destination() {
    let fx = fixture();
    let src_before = std::fs::read(&fx.src).unwrap();

    let out = fx.copy(&[]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(!stdout(&out).is_empty(), "dry run prints the plan");
    assert!(!fx.dst.exists(), "dry run must not create the destination");
    assert_eq!(std::fs::read(&fx.src).unwrap(), src_before);

    // An existing destination stays byte-for-byte unchanged.
    std::fs::write(&fx.dst, "# crabby-compat profiles v1\nG\n").unwrap();
    let dst_before = std::fs::read(&fx.dst).unwrap();
    let out = fx.copy(&["--as", "game-copy"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(std::fs::read(&fx.dst).unwrap(), dst_before);
    assert_eq!(std::fs::read(&fx.src).unwrap(), src_before);
    fx.cleanup();
}

#[test]
fn execute_copies_profile_and_leaves_source_unchanged() {
    let fx = fixture();
    let src_before = std::fs::read(&fx.src).unwrap();

    let out = fx.copy(&["--execute"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(
        stdout(&out).contains("copied profile \"game\""),
        "{}",
        stdout(&out)
    );
    assert_eq!(std::fs::read(&fx.src).unwrap(), src_before);

    let list = run(&["profile", "list", fx.dst.to_str().unwrap()]);
    assert_eq!(code(&list), 0, "{}", stderr(&list));
    let listed = stdout(&list);
    assert!(listed.contains("game"), "{listed}");
    assert!(listed.contains("1 profile(s)"), "{listed}");

    let resolve = run(&["profile", "resolve", fx.dst.to_str().unwrap(), "game.exe"]);
    assert_eq!(code(&resolve), 0, "{}", stderr(&resolve));
    assert!(stdout(&resolve).contains("game"), "{}", stdout(&resolve));
    fx.cleanup();
}

#[test]
fn as_rename_and_collision_refusal() {
    let fx = fixture();
    let out = fx.copy(&["--execute"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));

    // Same id again: collision refuses, destination unchanged.
    let dst_before = std::fs::read(&fx.dst).unwrap();
    let out = fx.copy(&["--execute"]);
    assert_eq!(code(&out), 1, "{}", stdout(&out));
    assert!(stderr(&out).contains("refused"), "{}", stderr(&out));
    assert_eq!(std::fs::read(&fx.dst).unwrap(), dst_before);

    // Renamed copy lands alongside the first.
    let out = fx.copy(&["--as", "game-two", "--execute"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let list = run(&["profile", "list", fx.dst.to_str().unwrap()]);
    let listed = stdout(&list);
    assert!(listed.contains("game-two"), "{listed}");
    assert!(listed.contains("2 profile(s)"), "{listed}");

    // Duplicating within one store: allowed with --as, refused
    // without it.
    let same = fx.src.to_str().unwrap();
    let out = run(&["profile", "copy", same, "game", same, "--execute"]);
    assert_eq!(code(&out), 1, "{}", stdout(&out));
    let out = run(&[
        "profile",
        "copy",
        same,
        "game",
        same,
        "--as",
        "game-dup",
        "--execute",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let list = run(&["profile", "list", same]);
    assert!(stdout(&list).contains("game-dup"), "{}", stdout(&list));
    fx.cleanup();
}

#[test]
fn unknown_id_and_missing_source_refuse_without_creating() {
    let fx = fixture();
    let out = run(&[
        "profile",
        "copy",
        fx.src.to_str().unwrap(),
        "nope",
        fx.dst.to_str().unwrap(),
        "--execute",
    ]);
    assert_eq!(code(&out), 1, "{}", stdout(&out));
    assert!(stderr(&out).contains("refused"), "{}", stderr(&out));
    assert!(!fx.dst.exists());

    let missing = fx.dir.join("missing-src.txt");
    let out = run(&[
        "profile",
        "copy",
        missing.to_str().unwrap(),
        "game",
        fx.dst.to_str().unwrap(),
        "--execute",
    ]);
    assert_eq!(code(&out), 1, "{}", stdout(&out));
    assert!(stderr(&out).contains("refused"), "{}", stderr(&out));
    assert!(!missing.exists(), "source store is never created");
    assert!(!fx.dst.exists());
    fx.cleanup();
}

#[test]
fn strict_args_validated_before_any_file_read() {
    let fx = fixture();
    // Every form points at a nonexistent source: usage (2), not
    // refusal (1), proves validation precedes the file read.
    let src = fx.dir.join("nonexistent.txt");
    let src = src.to_str().unwrap();
    let dst = fx.dst.to_str().unwrap();
    for args in [
        vec!["profile", "copy"],
        vec!["profile", "copy", src],
        vec!["profile", "copy", src, "game"],
        vec!["profile", "copy", src, "game", dst, "extra"],
        vec!["profile", "copy", src, "game", dst, "--bogus"],
        vec![
            "profile",
            "copy",
            src,
            "game",
            dst,
            "--execute",
            "--execute",
        ],
        vec!["profile", "copy", src, "game", dst, "--as"],
        vec!["profile", "copy", src, "game", dst, "--as", "--execute"],
        vec![
            "profile", "copy", src, "game", dst, "--as", "a", "--as", "b",
        ],
        vec!["profile", "copy", src, "bad id", dst],
        vec!["profile", "copy", src, "-game", dst],
        vec!["profile", "copy", src, "", dst],
        vec!["profile", "copy", src, "game", dst, "--as", "bad id"],
        vec!["profile", "copy", src, "game", dst, "--as", "-x"],
        vec!["profile", "copy", src, "game", "--execute"],
        vec!["profile", "copy", "--execute", "game", dst],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stdout(&out));
    }
    assert!(!fx.dst.exists());
    fx.cleanup();
}

#[test]
fn env_value_never_printed_but_copied() {
    let fx = fixture();
    let out = fx.copy(&[]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(!stdout(&out).contains(SECRET), "{}", stdout(&out));
    assert!(!stderr(&out).contains(SECRET), "{}", stderr(&out));

    let out = fx.copy(&["--execute"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(!stdout(&out).contains(SECRET), "{}", stdout(&out));
    assert!(!stderr(&out).contains(SECRET), "{}", stderr(&out));
    // The value itself is copied into the destination store.
    let dst_text = std::fs::read_to_string(&fx.dst).unwrap();
    assert!(dst_text.contains(SECRET), "{dst_text}");
    fx.cleanup();
}

#[test]
fn corrupt_lines_warn_on_stderr() {
    let fx = fixture();
    let mut text = std::fs::read_to_string(&fx.src).unwrap();
    text.push_str("this is not a profile line\n");
    std::fs::write(&fx.src, text).unwrap();
    let out = fx.copy(&[]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(stderr(&out).contains("corrupt"), "{}", stderr(&out));
    assert!(!fx.dst.exists());
    fx.cleanup();
}
