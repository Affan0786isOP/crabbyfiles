//! `vm firmware` managed OVMF code/vars bridge contract:
//! a registered VM is resolved to its saved firmware spec;
//! plan/status are read-only (status exits 0 only when both
//! files are ready), init-vars/reset-vars are dry-run
//! unless `--execute`, reset requires the operator-asserted
//! `--state stopped`, and arguments are validated strictly
//! (exit 2) before the registry is read. Fixture files
//! only — no QEMU/OVMF is spawned or validated.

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

struct Fixture {
    dir: std::path::PathBuf,
    registry: String,
    code_path: std::path::PathBuf,
    vars_path: std::path::PathBuf,
    template: std::path::PathBuf,
}

/// Register one VM named `win`; with `with_firmware` its
/// spec carries code/vars paths inside the fixture dir
/// (neither file is created here — each test arranges the
/// on-disk state it probes). The vars template fixture is
/// always written.
fn fixture(with_firmware: bool) -> Fixture {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "crabby-vm-firmware-test-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let disk = dir.join("disk.qcow2");
    std::fs::write(&disk, b"fixture").unwrap();
    let registry = dir.join("vms.txt");
    let code_path = dir.join("OVMF_CODE.fd");
    let vars_path = dir.join("win_VARS.fd");
    let template = dir.join("OVMF_VARS.fd");
    std::fs::write(&template, b"vars-template").unwrap();
    let mut args = vec![
        "vm",
        "registry",
        "add",
        registry.to_str().unwrap(),
        "win",
        "--disk",
        disk.to_str().unwrap(),
    ];
    let code_arg = code_path.to_str().unwrap().to_string();
    let vars_arg = vars_path.to_str().unwrap().to_string();
    if with_firmware {
        args.extend_from_slice(&["--firmware-code", &code_arg, "--firmware-vars", &vars_arg]);
    }
    let out = run(&args);
    assert_eq!(code(&out), 0, "registry add: {}", stderr(&out));
    Fixture {
        dir,
        registry: registry.to_str().unwrap().to_string(),
        code_path,
        vars_path,
        template,
    }
}

impl Fixture {
    fn firmware(&self, action: &str, extra: &[&str]) -> Output {
        let mut args = vec!["vm", "firmware", self.registry.as_str(), "win", action];
        args.extend_from_slice(extra);
        run(&args)
    }
}

#[test]
fn plan_and_status_ready_and_missing() {
    let fx = fixture(true);
    // Both files missing: plan still prints (rc0, read-only,
    // creates nothing); status reports not-ready (rc1).
    let out = fx.firmware("plan", &[]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(!stdout(&out).trim().is_empty(), "plan printed nothing");
    assert!(!fx.code_path.exists() && !fx.vars_path.exists());
    let out = fx.firmware("status", &[]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    assert!(!stdout(&out).trim().is_empty(), "status printed nothing");
    assert!(!fx.code_path.exists() && !fx.vars_path.exists());

    // Only the code file present: still not ready.
    std::fs::write(&fx.code_path, b"code").unwrap();
    let out = fx.firmware("status", &[]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let out = fx.firmware("plan", &[]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));

    // Both present: ready, rc0; plan unchanged rc0.
    std::fs::write(&fx.vars_path, b"vars").unwrap();
    let out = fx.firmware("status", &[]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let out = fx.firmware("plan", &[]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(std::fs::read(&fx.vars_path).unwrap(), b"vars");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn init_vars_dry_run_then_execute() {
    let fx = fixture(true);
    std::fs::write(&fx.code_path, b"code").unwrap();
    let template = fx.template.to_str().unwrap();
    // Dry run (default): reports, writes nothing.
    let out = fx.firmware("init-vars", &["--template", template]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(!stdout(&out).trim().is_empty());
    assert!(!fx.vars_path.exists(), "dry run created the vars file");
    // Execute: copies the template to the per-VM vars path.
    let out = fx.firmware("init-vars", &["--template", template, "--execute"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        std::fs::read(&fx.vars_path).unwrap(),
        b"vars-template",
        "executed init-vars must copy the template bytes"
    );
    // Template itself untouched; status now ready.
    assert_eq!(std::fs::read(&fx.template).unwrap(), b"vars-template");
    let out = fx.firmware("status", &[]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn reset_vars_requires_stopped_and_replaces_only_on_execute() {
    let fx = fixture(true);
    std::fs::write(&fx.code_path, b"code").unwrap();
    std::fs::write(&fx.vars_path, b"old-vars").unwrap();
    let template = fx.template.to_str().unwrap();
    // Without --state stopped: usage rc2, vars untouched.
    let out = fx.firmware("reset-vars", &["--template", template]);
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert_eq!(std::fs::read(&fx.vars_path).unwrap(), b"old-vars");
    let out = fx.firmware(
        "reset-vars",
        &["--template", template, "--state", "running"],
    );
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert_eq!(std::fs::read(&fx.vars_path).unwrap(), b"old-vars");
    // Dry run with the assertion: reports, replaces nothing.
    let out = fx.firmware(
        "reset-vars",
        &["--template", template, "--state", "stopped"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        std::fs::read(&fx.vars_path).unwrap(),
        b"old-vars",
        "dry run replaced the vars file"
    );
    // Execute: vars replaced with the template bytes.
    let out = fx.firmware(
        "reset-vars",
        &["--template", template, "--state", "stopped", "--execute"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(std::fs::read(&fx.vars_path).unwrap(), b"vars-template");
    assert_eq!(std::fs::read(&fx.template).unwrap(), b"vars-template");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn no_firmware_spec_is_refused_for_every_action() {
    let fx = fixture(false);
    let template = fx.template.to_str().unwrap();
    for (action, extra) in [
        ("plan", vec![]),
        ("status", vec![]),
        ("init-vars", vec!["--template", template]),
        (
            "reset-vars",
            vec!["--template", template, "--state", "stopped"],
        ),
    ] {
        let out = fx.firmware(action, &extra);
        assert_eq!(code(&out), 1, "{action}: {}", stderr(&out));
        assert!(
            stderr(&out).contains("refused:"),
            "{action}: {}",
            stderr(&out)
        );
    }
    assert!(!fx.vars_path.exists());
    // Unknown VM is likewise rc1.
    let out = run(&["vm", "firmware", &fx.registry, "nope", "plan"]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("no VM named"), "{}", stderr(&out));
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn strict_args_before_registry_is_read() {
    // A nonexistent registry proves validation happens
    // first: reading it would be rc1, never rc2.
    let missing_registry = "/nonexistent-crabby-vm-firmware-registry/vms.txt";
    for args in [
        vec!["vm", "firmware", missing_registry, "win", "bogus"],
        vec!["vm", "firmware", missing_registry, "win"],
        vec!["vm", "firmware", missing_registry],
        vec!["vm", "firmware", missing_registry, "win", "plan", "extra"],
        // plan/status take no flags at all.
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "plan",
            "--execute",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "status",
            "--template",
            "t.fd",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "plan",
            "--state",
            "stopped",
        ],
        // init-vars: template required, --state forbidden,
        // no repeats, no unknown flags, no extra positionals.
        vec!["vm", "firmware", missing_registry, "win", "init-vars"],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "init-vars",
            "--execute",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "init-vars",
            "--template",
            "t.fd",
            "--state",
            "stopped",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "init-vars",
            "--template",
            "a.fd",
            "--template",
            "b.fd",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "init-vars",
            "--template",
            "t.fd",
            "--execute",
            "--execute",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "init-vars",
            "--template",
            "t.fd",
            "--bogus",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "init-vars",
            "--template",
            "t.fd",
            "extra",
        ],
        // Missing/empty/flag-swallowing template values.
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "init-vars",
            "--template",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "init-vars",
            "--template",
            "",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "init-vars",
            "--template",
            "--execute",
        ],
        // reset-vars: template + exactly --state stopped.
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "reset-vars",
            "--state",
            "stopped",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "reset-vars",
            "--template",
            "t.fd",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "reset-vars",
            "--template",
            "t.fd",
            "--state",
            "running",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "reset-vars",
            "--template",
            "t.fd",
            "--state",
            "stopped",
            "--state",
            "stopped",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "reset-vars",
            "--template",
            "t.fd",
            "--state",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "reset-vars",
            "--template",
            "t.fd",
            "--state",
            "",
        ],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains("usage:"), "{args:?}");
        assert!(
            stderr(&out).contains("vm firmware <registry.txt> <name>"),
            "{args:?}: {}",
            stderr(&out)
        );
    }
    // Accepted forms pass validation and only then read the
    // registry (rc1, not usage).
    for args in [
        vec!["vm", "firmware", missing_registry, "win", "plan"],
        vec!["vm", "firmware", missing_registry, "win", "status"],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "init-vars",
            "--template",
            "t.fd",
        ],
        vec![
            "vm",
            "firmware",
            missing_registry,
            "win",
            "reset-vars",
            "--state",
            "stopped",
            "--template",
            "t.fd",
            "--execute",
        ],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 1, "{args:?}: {}", stderr(&out));
    }
}

#[cfg(unix)]
#[test]
fn symlinked_vars_is_not_ready_and_victim_intact() {
    let fx = fixture(true);
    std::fs::write(&fx.code_path, b"code").unwrap();
    let victim = fx.dir.join("victim.fd");
    std::fs::write(&victim, b"victim").unwrap();
    std::os::unix::fs::symlink(&victim, &fx.vars_path).unwrap();
    // Status refuses to call a symlinked vars file ready.
    let out = fx.firmware("status", &[]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    assert_eq!(std::fs::read(&victim).unwrap(), b"victim");
    assert!(
        fx.vars_path
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink(),
        "status replaced the symlink"
    );
    // Plan still prints read-only and touches nothing.
    let out = fx.firmware("plan", &[]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(std::fs::read(&victim).unwrap(), b"victim");
    let _ = std::fs::remove_dir_all(&fx.dir);
}
