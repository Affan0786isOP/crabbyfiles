//! `vm disk` managed disk-bridge contract: a registered
//! VM is resolved to its saved disk path; plan/status/
//! inspect are read-only probes, mutating actions require
//! an exact-path image-registry entry plus the operator's
//! `--state stopped` assertion and are dry-run unless
//! `--execute`. Fixture disk/registries and a fake
//! `qemu-img` on PATH only — no QEMU is spawned and no
//! real qemu-img runs.

use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_crabby-compat"))
        .args(args)
        .output()
        .expect("spawn crabby-compat")
}

fn run_with_path(args: &[&str], path: &std::ffi::OsStr) -> Output {
    Command::new(env!("CARGO_BIN_EXE_crabby-compat"))
        .args(args)
        .env("PATH", path)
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

/// Minimal valid qcow2 header (version 3), mirroring the
/// vmimage unit-test fixture: magic plus big-endian
/// cluster_bits / virtual size, everything else zero.
fn qcow2_bytes(virtual_gib: u64) -> Vec<u8> {
    let mut b = vec![0u8; 1024];
    b[0..4].copy_from_slice(b"QFI\xfb");
    b[4..8].copy_from_slice(&3u32.to_be_bytes());
    b[20..24].copy_from_slice(&16u32.to_be_bytes());
    b[24..32].copy_from_slice(&(virtual_gib * 1024 * 1024 * 1024).to_be_bytes());
    b[100..104].copy_from_slice(&104u32.to_be_bytes()); // header_length
    b
}

struct Fixture {
    dir: std::path::PathBuf,
    registry: String,
    disk: std::path::PathBuf,
}

fn fixture() -> Fixture {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "crabby-vm-disk-test-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let disk = dir.join("disk.qcow2");
    std::fs::write(&disk, qcow2_bytes(20)).unwrap();
    let registry = dir.join("vms.txt");
    let out = run(&[
        "vm",
        "registry",
        "add",
        registry.to_str().unwrap(),
        "win",
        "--disk",
        disk.to_str().unwrap(),
    ]);
    assert_eq!(code(&out), 0, "registry add: {}", stderr(&out));
    Fixture {
        dir,
        registry: registry.to_str().unwrap().to_string(),
        disk,
    }
}

/// A fake `qemu-img` so the tool probe succeeds; dry runs
/// never execute it.
fn fake_qemu_img_path(dir: &std::path::Path) -> std::ffi::OsString {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let tool = bin.join("qemu-img");
    std::fs::write(&tool, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut paths = vec![bin];
    if let Some(existing) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(paths).unwrap()
}

#[test]
fn plan_status_inspect_ready_and_missing() {
    let fx = fixture();
    let disk_arg = fx.disk.to_str().unwrap().to_string();

    let out = run(&["vm", "disk", &fx.registry, "win", "plan"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(stdout(&out).contains(&disk_arg), "{}", stdout(&out));

    let out = run(&["vm", "disk", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(stdout(&out).contains(&disk_arg), "{}", stdout(&out));

    let out = run(&["vm", "disk", &fx.registry, "win", "inspect"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains(&disk_arg), "{text}");
    assert!(text.contains("qcow2"), "{text}");

    // Missing disk: plan still renders (rc0), status and
    // inspect report not-ready (rc1), nothing recreated.
    std::fs::remove_file(&fx.disk).unwrap();
    let out = run(&["vm", "disk", &fx.registry, "win", "plan"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(stdout(&out).contains(&disk_arg), "{}", stdout(&out));
    for action in ["status", "inspect"] {
        let out = run(&["vm", "disk", &fx.registry, "win", action]);
        assert_eq!(code(&out), 1, "{action}: {}", stdout(&out));
    }
    assert!(!fx.disk.exists(), "read-only actions create nothing");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[cfg(unix)]
#[test]
fn symlink_disk_status_refused_victim_intact() {
    let fx = fixture();
    std::fs::remove_file(&fx.disk).unwrap();
    let victim = fx.dir.join("victim.qcow2");
    std::fs::write(&victim, qcow2_bytes(20)).unwrap();
    let before = std::fs::read(&victim).unwrap();
    std::os::unix::fs::symlink(&victim, &fx.disk).unwrap();

    let out = run(&["vm", "disk", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1, "{}", stdout(&out));
    assert_eq!(std::fs::read(&victim).unwrap(), before, "victim intact");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn snapshot_create_dry_run_via_exact_path_image_entry() {
    let fx = fixture();
    let images = fx.dir.join("images.txt");
    let images_arg = images.to_str().unwrap().to_string();
    let out = run(&[
        "image",
        "registry",
        "add",
        &images_arg,
        fx.disk.to_str().unwrap(),
    ]);
    assert_eq!(code(&out), 0, "image registry add: {}", stderr(&out));
    let registry_before = std::fs::read(&images).unwrap();
    let disk_before = std::fs::read(&fx.disk).unwrap();

    let path = fake_qemu_img_path(&fx.dir);
    let out = run_with_path(
        &[
            "vm",
            "disk",
            &fx.registry,
            "win",
            "snapshot-create",
            "before-update",
            "--image-registry",
            &images_arg,
            "--state",
            "stopped",
        ],
        &path,
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("step:"), "{text}");
    assert!(text.contains("dry run"), "{text}");
    assert_eq!(
        std::fs::read(&images).unwrap(),
        registry_before,
        "dry run must not update the image registry"
    );
    assert_eq!(std::fs::read(&fx.disk).unwrap(), disk_before);
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn no_image_entry_refused_with_remedy() {
    let fx = fixture();
    // An image registry that exists but holds no entry for
    // the spec's exact disk path.
    let images = fx.dir.join("images.txt");
    std::fs::write(&images, "").unwrap();
    let images_arg = images.to_str().unwrap().to_string();

    let out = run(&[
        "vm",
        "disk",
        &fx.registry,
        "win",
        "snapshot-create",
        "before-update",
        "--image-registry",
        &images_arg,
        "--state",
        "stopped",
    ]);
    assert_eq!(code(&out), 1, "{}", stdout(&out));
    let err = stderr(&out);
    assert!(err.contains("refused:"), "{err}");
    assert!(
        err.contains(fx.disk.to_str().unwrap()),
        "remedy names the unregistered disk path: {err}"
    );
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn unknown_vm_refused() {
    let fx = fixture();
    let out = run(&["vm", "disk", &fx.registry, "nope", "status"]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("no VM named"), "{}", stderr(&out));
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn strict_args_validated_before_registry_read() {
    // A nonexistent registry proves validation happens
    // first: reading it would be rc1, never rc2.
    let missing = "/nonexistent-crabby-vm-disk-registry/vms.txt";
    for args in [
        // Unknown action / missing pieces.
        vec!["vm", "disk", missing, "win", "bogus"],
        vec!["vm", "disk", missing, "win"],
        vec!["vm", "disk", missing],
        // Mutating flags on read-only actions.
        vec!["vm", "disk", missing, "win", "plan", "--execute"],
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "status",
            "--image-registry",
            "images.txt",
        ],
        vec![
            "vm", "disk", missing, "win", "inspect", "--state", "stopped",
        ],
        // Extra operand on read-only, missing/extra operand
        // on mutating.
        vec!["vm", "disk", missing, "win", "plan", "extra"],
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "clone",
            "--image-registry",
            "images.txt",
            "--state",
            "stopped",
        ],
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "clone",
            "a.qcow2",
            "b.qcow2",
            "--image-registry",
            "images.txt",
            "--state",
            "stopped",
        ],
        // Missing required mutating flags.
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "snapshot-create",
            "snap",
            "--state",
            "stopped",
        ],
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "snapshot-create",
            "snap",
            "--image-registry",
            "images.txt",
        ],
        // --state must be exactly `stopped`.
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "resize",
            "40",
            "--image-registry",
            "images.txt",
            "--state",
            "running",
        ],
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "resize",
            "40",
            "--image-registry",
            "images.txt",
            "--state",
            "failed",
        ],
        // Repeated and unknown flags, missing flag values.
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "clone",
            "a.qcow2",
            "--image-registry",
            "images.txt",
            "--image-registry",
            "other.txt",
            "--state",
            "stopped",
        ],
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "clone",
            "a.qcow2",
            "--image-registry",
            "images.txt",
            "--state",
            "stopped",
            "--execute",
            "--execute",
        ],
        vec!["vm", "disk", missing, "win", "status", "--bogus"],
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "clone",
            "a.qcow2",
            "--image-registry",
        ],
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "clone",
            "a.qcow2",
            "--image-registry",
            "--state",
            "stopped",
        ],
        // Invalid snapshot name and non-canonical resize.
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "snapshot-create",
            "bad/name",
            "--image-registry",
            "images.txt",
            "--state",
            "stopped",
        ],
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "resize",
            "0",
            "--image-registry",
            "images.txt",
            "--state",
            "stopped",
        ],
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "resize",
            "040",
            "--image-registry",
            "images.txt",
            "--state",
            "stopped",
        ],
        vec![
            "vm",
            "disk",
            missing,
            "win",
            "resize",
            "+40",
            "--image-registry",
            "images.txt",
            "--state",
            "stopped",
        ],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains("usage:"), "{args:?}");
        assert!(stderr(&out).contains("vm disk"), "{args:?}");
    }
    // A well-formed mutating invocation passes validation
    // and only then reads the registry (rc1, not usage).
    let out = run(&[
        "vm",
        "disk",
        missing,
        "win",
        "snapshot-create",
        "snap",
        "--image-registry",
        "images.txt",
        "--state",
        "stopped",
    ]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
}
