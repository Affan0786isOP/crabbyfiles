//! `vm looking-glass` managed Looking Glass bridge
//! contract: a registered VM is resolved to its saved
//! shm path/resolution; plan/status are read-only (status
//! probes shm metadata only, never opens content), client
//! is dry-run unless `--execute` (which needs an explicit
//! `--client-dir`, as the raw client does), and a spec
//! without `--looking-glass` is refused. Fixture files and
//! a fake client script only — no QEMU, no real Looking
//! Glass client, no guest host service.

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
    shm: std::path::PathBuf,
}

/// Register `win` (1920x1080, so a 32 MiB shm) through the
/// registry file, exactly as an operator would; the shm
/// file itself is not created.
fn fixture(with_looking_glass: bool) -> Fixture {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "crabby-vm-looking-glass-test-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let disk = dir.join("disk.qcow2");
    std::fs::write(&disk, b"fixture").unwrap();
    let registry = dir.join("vms.txt");
    let shm = dir.join("looking-glass-shm");
    let mut args = vec![
        "vm",
        "registry",
        "add",
        registry.to_str().unwrap(),
        "win",
        "--disk",
        disk.to_str().unwrap(),
    ];
    let lg_arg;
    if with_looking_glass {
        lg_arg = format!("1920x1080:{}", shm.display());
        args.push("--looking-glass");
        args.push(&lg_arg);
    }
    let out = run(&args);
    assert_eq!(code(&out), 0, "registry add: {}", stderr(&out));
    Fixture {
        dir,
        registry: registry.to_str().unwrap().to_string(),
        shm,
    }
}

#[test]
fn plan_resolves_saved_shm_and_policy() {
    let fx = fixture(true);
    let out = run(&["vm", "looking-glass", &fx.registry, "win", "plan"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("vm: win (Windows)"), "{text}");
    assert!(
        text.contains(&format!("shm path: {}", fx.shm.display())),
        "{text}"
    );
    assert!(text.contains("resolution: 1920x1080"), "{text}");
    assert!(text.contains("shm size: 32 MiB (33554432 bytes)"), "{text}");
    // Equivalent raw client command carries the saved spec.
    assert!(
        text.contains(&format!(
            "equivalent raw command: crabby-compat looking-glass client \
             --client-dir DIR --width 1920 --height 1080 --shm {} \
             --spice-port 5900",
            fx.shm.display()
        )),
        "{text}"
    );
    // Honest notes: GPU + host service + guest app, and
    // prepare/write-config are separate steps.
    assert!(text.contains("passed-through GPU"), "{text}");
    assert!(text.contains("host service/app"), "{text}");
    assert!(
        text.contains("prepare and write-config are separate"),
        "{text}"
    );
    assert!(text.contains("looking-glass prepare"), "{text}");
    assert!(text.contains("looking-glass write-config"), "{text}");
    assert!(text.contains("read-only plan"), "{text}");
    assert!(!fx.shm.exists(), "plan must not create the shm file");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn spec_without_looking_glass_is_refused() {
    let fx = fixture(false);
    for action in ["plan", "status", "client"] {
        let out = run(&["vm", "looking-glass", &fx.registry, "win", action]);
        assert_eq!(code(&out), 1, "{action}: {}", stderr(&out));
        assert!(
            stderr(&out).contains("without --looking-glass"),
            "{action}: {}",
            stderr(&out)
        );
        assert!(
            stderr(&out).contains("--looking-glass WxH:/abs/shm-path"),
            "{action}: {}",
            stderr(&out)
        );
    }
    // Unknown VM is also rc1, not usage.
    let out = run(&["vm", "looking-glass", &fx.registry, "nope", "plan"]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("no VM named"), "{}", stderr(&out));
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn status_probes_shm_metadata_only() {
    let fx = fixture(true);
    // Absent: not ready, rc1, prepare remedy named, and
    // status creates nothing.
    let out = run(&["vm", "looking-glass", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("absent:"), "{text}");
    assert!(text.contains("looking-glass prepare"), "{text}");
    assert!(!fx.shm.exists(), "status must not create the shm file");

    // Present at exactly the expected size: rc0, size vs
    // expected named, content left alone.
    let file = std::fs::File::create(&fx.shm).unwrap();
    file.set_len(32 * 1024 * 1024).unwrap();
    drop(file);
    let out = run(&["vm", "looking-glass", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("present:"), "{text}");
    assert!(
        text.contains("33554432 bytes (expected 33554432 bytes, 32 MiB for 1920x1080)"),
        "{text}"
    );
    assert!(text.contains("content not opened"), "{text}");
    assert_eq!(std::fs::metadata(&fx.shm).unwrap().len(), 32 * 1024 * 1024);

    // Wrong size: rc1, mismatch named with both sizes,
    // victim intact (never resized or truncated).
    std::fs::write(&fx.shm, b"victim").unwrap();
    let out = run(&["vm", "looking-glass", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1);
    let err = stderr(&out);
    assert!(err.contains("size mismatch"), "{err}");
    assert!(err.contains("is 6 bytes, expected 33554432 bytes"), "{err}");
    assert_eq!(std::fs::read(&fx.shm).unwrap(), b"victim");
    let _ = std::fs::remove_file(&fx.shm);

    // A directory at the path is non-regular: rc1, intact.
    std::fs::create_dir(&fx.shm).unwrap();
    let out = run(&["vm", "looking-glass", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1);
    assert!(
        stderr(&out).contains("not a regular file"),
        "{}",
        stderr(&out)
    );
    assert!(fx.shm.is_dir());
    let _ = std::fs::remove_dir(&fx.shm);
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[cfg(unix)]
#[test]
fn status_refuses_symlink_victim_intact() {
    let fx = fixture(true);
    // Even a symlink to an exact-size file is refused and
    // its target is untouched.
    let target = fx.dir.join("target");
    let file = std::fs::File::create(&target).unwrap();
    file.set_len(32 * 1024 * 1024).unwrap();
    drop(file);
    std::os::unix::fs::symlink(&target, &fx.shm).unwrap();
    let out = run(&["vm", "looking-glass", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("symlink"), "{}", stderr(&out));
    assert_eq!(std::fs::metadata(&target).unwrap().len(), 32 * 1024 * 1024);
    assert!(fx.shm.symlink_metadata().unwrap().file_type().is_symlink());
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn strict_args_before_registry() {
    // A nonexistent registry proves validation happens
    // first: reading it would be rc1, never rc2.
    let missing = "/nonexistent-crabby-vm-looking-glass-registry/vms.txt";
    for args in [
        vec!["vm", "looking-glass", missing, "win", "bogus"],
        vec!["vm", "looking-glass", missing, "win"],
        vec!["vm", "looking-glass", missing],
        // plan/status accept no client flags at all.
        vec!["vm", "looking-glass", missing, "win", "plan", "--execute"],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "status",
            "--client-dir",
            "DIR",
        ],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "status",
            "--timeout-secs",
            "5",
        ],
        vec!["vm", "looking-glass", missing, "win", "plan", "extra"],
        // Unknown flags, including spec-override attempts:
        // width/height/shm always come from the saved spec.
        vec!["vm", "looking-glass", missing, "win", "client", "--bogus"],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--width",
            "800",
        ],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--shm",
            "/dev/shm/other",
        ],
        vec!["vm", "looking-glass", missing, "win", "client", "extra"],
        // Missing / flag-swallowing values.
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--client-dir",
        ],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--client",
            "--execute",
        ],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--timeout-secs",
        ],
        // Bad timeouts: canonical decimal 1..=3600 only.
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--timeout-secs",
            "0",
        ],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--timeout-secs",
            "3601",
        ],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--timeout-secs",
            "007",
        ],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--timeout-secs",
            "+5",
        ],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--timeout-secs",
            "abc",
        ],
        // Bad SPICE ports and the --no-spice conflict.
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--spice-port",
            "80",
        ],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--spice-port",
            "65536",
        ],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--spice-port",
            "5900",
            "--no-spice",
        ],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--no-spice",
            "--spice-port",
            "5900",
        ],
        // Repeated flags.
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--execute",
            "--execute",
            "--client-dir",
            "DIR",
        ],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--timeout-secs",
            "5",
            "--timeout-secs",
            "6",
        ],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--client-dir",
            "a/looking-glass",
            "--client-dir",
            "b/looking-glass",
        ],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--no-spice",
            "--no-spice",
        ],
        // --execute without --client-dir: no implicit home.
        vec!["vm", "looking-glass", missing, "win", "client", "--execute"],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains("usage:"), "{args:?}");
        assert!(
            stderr(&out).contains("vm looking-glass <registry.txt> <name>"),
            "{args:?}: {}",
            stderr(&out)
        );
    }
    // The accepted forms pass validation and only then read
    // the registry (rc1, not usage).
    for args in [
        vec!["vm", "looking-glass", missing, "win", "plan"],
        vec!["vm", "looking-glass", missing, "win", "client"],
        vec![
            "vm",
            "looking-glass",
            missing,
            "win",
            "client",
            "--client-dir",
            "cfg/looking-glass",
            "--no-spice",
            "--timeout-secs",
            "3600",
            "--execute",
        ],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 1, "{args:?}: {}", stderr(&out));
    }
}

#[test]
fn client_dry_run_without_client_dir() {
    let fx = fixture(true);
    // No --client-dir: unresolved spawn plan from the saved
    // spec, no preflight claimed, nothing spawned/created.
    let out = run(&["vm", "looking-glass", &fx.registry, "win", "client"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("would spawn looking-glass client"), "{text}");
    assert!(text.contains("1920x1080"), "{text}");
    assert!(text.contains(fx.shm.to_str().unwrap()), "{text}");
    assert!(text.contains("32 MiB, 33554432 bytes"), "{text}");
    assert!(text.contains("spice 127.0.0.1:5900"), "{text}");
    assert!(text.contains("not preflighted"), "{text}");
    assert!(text.contains("dry run"), "{text}");
    assert!(!fx.shm.exists());

    // Flags shape the plan; the spec still owns dims/shm.
    let out = run(&[
        "vm",
        "looking-glass",
        &fx.registry,
        "win",
        "client",
        "--no-spice",
        "--timeout-secs",
        "30",
        "--client",
        "/opt/lg/looking-glass-client",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("spice off"), "{text}");
    assert!(text.contains("30s timeout"), "{text}");
    assert!(
        text.contains("--client /opt/lg/looking-glass-client"),
        "{text}"
    );
    assert!(text.contains("--no-spice"), "{text}");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[cfg(unix)]
#[test]
fn client_preflight_dry_run_and_execute_fake_client() {
    use std::os::unix::fs::PermissionsExt;

    let fx = fixture(true);
    let client_dir = fx.dir.join("config").join("looking-glass");
    std::fs::create_dir_all(&client_dir).unwrap();
    let client_dir_arg = client_dir.to_str().unwrap().to_string();
    let fake = fx.dir.join("looking-glass-client");
    std::fs::write(&fake, "#!/bin/sh\necho fake-client-ran\nexit 0\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let fake_arg = fake.to_str().unwrap().to_string();

    // Nothing set up: preflight refuses (missing ini + shm),
    // dry run and execute alike, nothing spawned.
    for extra in [&[][..], &["--execute"][..]] {
        let mut args = vec![
            "vm",
            "looking-glass",
            &fx.registry,
            "win",
            "client",
            "--client-dir",
            &client_dir_arg,
            "--client",
            &fake_arg,
        ];
        args.extend_from_slice(extra);
        let out = run(&args);
        assert_eq!(code(&out), 1, "{extra:?}: {}", stderr(&out));
        assert!(stderr(&out).contains("refused:"), "{}", stderr(&out));
        assert!(!stdout(&out).contains("fake-client-ran"));
    }

    // Exact config + exact-size shm: preflight passes.
    std::fs::write(
        client_dir.join("client.ini"),
        format!(
            "[app]\nshmFile={}\n[spice]\nhost=127.0.0.1\nport=5900\n",
            fx.shm.display()
        ),
    )
    .unwrap();
    let file = std::fs::File::create(&fx.shm).unwrap();
    file.set_len(32 * 1024 * 1024).unwrap();
    drop(file);

    let out = run(&[
        "vm",
        "looking-glass",
        &fx.registry,
        "win",
        "client",
        "--client-dir",
        &client_dir_arg,
        "--client",
        &fake_arg,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("looking-glass client:"), "{text}");
    assert!(text.contains(&fake_arg), "{text}");
    assert!(text.contains("XDG_CONFIG_HOME="), "{text}");
    assert!(text.contains("preflight passed"), "{text}");
    assert!(!text.contains("fake-client-ran"), "dry run spawned: {text}");

    // --execute spawns the (fake) client through the same
    // guarded path; a bounded timeout keeps the test honest.
    let out = run(&[
        "vm",
        "looking-glass",
        &fx.registry,
        "win",
        "client",
        "--client-dir",
        &client_dir_arg,
        "--client",
        &fake_arg,
        "--timeout-secs",
        "10",
        "--execute",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(stdout(&out).contains("fake-client-ran"), "{}", stdout(&out));
    let _ = std::fs::remove_dir_all(&fx.dir);
}
