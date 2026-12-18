//! CLI strictness for `classify` and `learn`: malformed
//! invocations are usage errors (rc2), and `learn` validates
//! before touching the store file.

use std::path::PathBuf;
use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_crabby-compat"))
        .args(args)
        .output()
        .expect("spawn crabby-compat")
}

fn rc(args: &[&str]) -> i32 {
    run(args).status.code().unwrap_or(-1)
}

fn temp_store(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "crabby-compat-learn-strict-{tag}-{}.txt",
        std::process::id()
    ))
}

#[test]
fn classify_requires_code_and_text() {
    // Missing code, missing text, and a non-numeric code used
    // to classify silently as "no exit code" with rc0.
    assert_eq!(rc(&["classify"]), 2);
    assert_eq!(rc(&["classify", "1"]), 2);
    assert_eq!(rc(&["classify", "abc", "some failure"]), 2);
    assert_eq!(rc(&["classify", "1", ""]), 2);
    assert_eq!(rc(&["classify", "1", "   "]), 2);
    // Valid forms still classify.
    assert_eq!(rc(&["classify", "1", "some failure"]), 0);
    assert_eq!(rc(&["classify", "none", "some failure"]), 0);
    assert_eq!(rc(&["classify", "-1", "some", "failure", "text"]), 0);
}

#[test]
fn learn_validates_before_touching_store() {
    let store = temp_store("validate");
    let _ = std::fs::remove_file(&store);
    let s = store.to_str().unwrap();
    // Every malformed shape is rc2 and creates nothing.
    for args in [
        vec!["learn", "bogus", s],
        vec!["learn", "show", s, "extra"],
        vec!["learn", "consent", s, "maybe"],
        vec!["learn", "consent", s, "on", "extra"],
        vec!["learn", "record-failure", s, "prog", "wine", "abc"],
        vec![
            "learn",
            "record-failure",
            s,
            "prog",
            "wine",
            "1",
            "--bogus",
            "f",
        ],
        vec!["learn", "record-success", s, "prog"],
        vec!["learn", "recommend", s],
        vec!["learn", "forget", s, "prog", "extra"],
        vec!["learn", "prune", s, "--older-than-days", "-1"],
        vec!["learn", "prune", s, "--bogus", "3"],
    ] {
        assert_eq!(rc(&args), 2, "{args:?}");
        assert!(!store.exists(), "malformed learn created {s}: {args:?}");
    }
    // Valid shapes still work: show on a missing store is
    // read-only rc0, consent creates it.
    assert_eq!(rc(&["learn", "show", s]), 0);
    assert!(!store.exists());
    assert_eq!(rc(&["learn", "consent", s, "on"]), 0);
    assert!(store.exists());
    let _ = std::fs::remove_file(&store);
}
