//! `image status` managed-bridge contract: a registered
//! image is assessed read-only from the registry file, the
//! exit code mirrors readiness, and malformed flagless
//! invocations are usage errors (rc2) decided before the
//! registry file is read. Fixture images only — no
//! qemu-img or QEMU is spawned.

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
        "crabby-image-status-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Minimal valid qcow2 header (version 3), built the same
/// way the vmimage unit tests construct one.
fn qcow2_bytes(virtual_gib: u64) -> Vec<u8> {
    let mut b = vec![0u8; 1024];
    b[0..4].copy_from_slice(b"QFI\xfb");
    b[4..8].copy_from_slice(&3u32.to_be_bytes());
    b[20..24].copy_from_slice(&16u32.to_be_bytes()); // cluster_bits
    b[24..32].copy_from_slice(&(virtual_gib * 1024 * 1024 * 1024).to_be_bytes());
    b[100..104].copy_from_slice(&104u32.to_be_bytes()); // header_length
    b
}

/// Registry file text registering `id` at `disk`, in the
/// on-disk `image registry` format.
fn registry_text(id: &str, disk: &std::path::Path) -> String {
    format!(
        "# crabby-compat vm images v1\nI\t{id}\tWindows apps\t{}\twindows\t1700000000\t\n",
        disk.display()
    )
}

#[test]
fn ready_registered_image_exits_zero_and_changes_nothing() {
    let dir = fixture_dir("ready");
    let disk = dir.join("win.qcow2");
    std::fs::write(&disk, qcow2_bytes(20)).unwrap();
    let registry = dir.join("images.txt");
    let text = registry_text("win", &disk);
    std::fs::write(&registry, &text).unwrap();

    let out = run(&["image", "status", registry.to_str().unwrap(), "win"]);
    assert_eq!(
        code(&out),
        0,
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    let shown = stdout(&out);
    assert!(shown.contains("win"), "{shown}");
    // Read-only: registry and image bytes are untouched.
    assert_eq!(std::fs::read_to_string(&registry).unwrap(), text);
    assert_eq!(std::fs::read(&disk).unwrap(), qcow2_bytes(20));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_image_file_is_not_ready() {
    let dir = fixture_dir("missing-file");
    let disk = dir.join("gone.qcow2");
    let registry = dir.join("images.txt");
    std::fs::write(&registry, registry_text("win", &disk)).unwrap();

    let out = run(&["image", "status", registry.to_str().unwrap(), "win"]);
    assert_eq!(
        code(&out),
        1,
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    assert!(!stdout(&out).trim().is_empty(), "status must still render");
    assert!(!disk.exists(), "status must not create the image");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn symlinked_registered_path_is_not_ready_and_victim_intact() {
    let dir = fixture_dir("symlink");
    let victim = dir.join("victim.qcow2");
    std::fs::write(&victim, qcow2_bytes(20)).unwrap();
    let link = dir.join("win.qcow2");
    std::os::unix::fs::symlink(&victim, &link).unwrap();
    let registry = dir.join("images.txt");
    std::fs::write(&registry, registry_text("win", &link)).unwrap();

    let out = run(&["image", "status", registry.to_str().unwrap(), "win"]);
    assert_eq!(
        code(&out),
        1,
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    assert_eq!(std::fs::read(&victim).unwrap(), qcow2_bytes(20));
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink(),
        "the link itself must be left in place"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unknown_id_exits_one_with_registry_list_remedy() {
    let dir = fixture_dir("unknown");
    let disk = dir.join("win.qcow2");
    std::fs::write(&disk, qcow2_bytes(20)).unwrap();
    let registry = dir.join("images.txt");
    std::fs::write(&registry, registry_text("win", &disk)).unwrap();

    let out = run(&["image", "status", registry.to_str().unwrap(), "nope"]);
    assert_eq!(
        code(&out),
        1,
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    assert!(
        stderr(&out).contains("image registry list"),
        "{}",
        stderr(&out)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_registry_exits_one_and_is_never_created() {
    let dir = fixture_dir("missing-registry");
    let registry = dir.join("images.txt");

    let out = run(&["image", "status", registry.to_str().unwrap(), "win"]);
    assert_eq!(
        code(&out),
        1,
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    assert!(!registry.exists(), "status must not create the registry");

    // An unreadable registry (a directory in its place) is
    // likewise rc1, not a usage error or a panic.
    std::fs::create_dir(&registry).unwrap();
    let out = run(&["image", "status", registry.to_str().unwrap(), "win"]);
    assert_eq!(
        code(&out),
        1,
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_registry_lines_warn_like_registry_list() {
    let dir = fixture_dir("corrupt");
    let disk = dir.join("win.qcow2");
    std::fs::write(&disk, qcow2_bytes(20)).unwrap();
    let registry = dir.join("images.txt");
    let text = format!("not a registry line\n{}", registry_text("win", &disk));
    std::fs::write(&registry, &text).unwrap();

    let out = run(&["image", "status", registry.to_str().unwrap(), "win"]);
    assert_eq!(
        code(&out),
        0,
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    assert!(
        stdout(&out).contains("warning: 1 registry line(s) skipped as invalid"),
        "{}",
        stdout(&out)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn strict_args_are_usage_errors_before_registry_is_read() {
    let dir = fixture_dir("strict");
    // The registry path never exists: every malformed shape
    // must still be rc2, proving validation happens before
    // the file is read (a read would make these rc1).
    let registry = dir.join("images.txt");
    let reg = registry.to_str().unwrap();
    for args in [
        vec!["image", "status"],
        vec!["image", "status", reg],
        vec!["image", "status", reg, "win", "extra"],
        vec!["image", "status", reg, "win", "extra", "more"],
        vec!["image", "status", reg, "win", "--execute"],
        vec!["image", "status", reg, "win", "--bogus"],
        vec!["image", "status", "--bogus", "win"],
        vec!["image", "status", reg, "--bogus"],
        vec!["image", "status", "-x", "win"],
        vec!["image", "status", reg, "-x"],
        vec!["image", "status", "", "win"],
        vec!["image", "status", reg, ""],
        vec!["image", "status", "--", "win"],
        vec!["image", "status", reg, "--"],
        vec!["image", "statuz", reg, "win"],
        vec!["image", "--status", reg, "win"],
    ] {
        let out = run(&args);
        assert_eq!(
            code(&out),
            2,
            "{args:?} stdout: {} stderr: {}",
            stdout(&out),
            stderr(&out)
        );
    }
    assert!(!registry.exists(), "usage errors must create nothing");
    let _ = std::fs::remove_dir_all(&dir);
}
