//! `vm tpm` managed TPM bridge contract: a registered VM
//! is resolved to its saved `tpm-socket`; plan/status are
//! read-only (status never connects), serve is dry-run
//! unless `--execute`, and an executed serve runs the
//! guarded swtpm supervisor on that socket with an
//! operator-supplied state dir. Fixture socket and a
//! fake-`swtpm` script only — no real swtpm or QEMU.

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
    socket: std::path::PathBuf,
    state_dir: std::path::PathBuf,
}

impl Fixture {
    fn state_arg(&self) -> String {
        self.state_dir.to_str().unwrap().to_string()
    }
}

fn fixture(with_socket: bool) -> Fixture {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "crabby-vm-tpm-test-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    // The swtpm socket parent must not be group/world
    // accessible (chunk-4 guard); make the fixture dir 0700.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let disk = dir.join("disk.qcow2");
    std::fs::write(&disk, b"fixture").unwrap();
    let registry = dir.join("vms.txt");
    let socket = dir.join("tpm.sock");
    let mut args = vec![
        "vm",
        "registry",
        "add",
        registry.to_str().unwrap(),
        "win",
        "--disk",
        disk.to_str().unwrap(),
    ];
    let socket_arg;
    if with_socket {
        socket_arg = socket.to_str().unwrap().to_string();
        args.push("--tpm-socket");
        args.push(&socket_arg);
    }
    let out = run(&args);
    assert_eq!(code(&out), 0, "registry add: {}", stderr(&out));
    Fixture {
        state_dir: dir.join("tpm-state"),
        dir,
        registry: registry.to_str().unwrap().to_string(),
        socket,
    }
}

#[test]
fn plan_resolves_saved_socket_and_creates_nothing() {
    let fx = fixture(true);
    let state = fx.state_arg();
    let out = run(&[
        "vm",
        "tpm",
        &fx.registry,
        "win",
        "plan",
        "--state-dir",
        &state,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.contains(&format!("tpm socket: {}", fx.socket.display())),
        "{text}"
    );
    assert!(text.contains(&state), "{text}");
    // The QEMU side of the bridge, and the raw equivalent.
    assert!(text.contains("id=chrtpm"), "{text}");
    assert!(text.contains("tpm serve --socket"), "{text}");
    assert!(text.contains(fx.socket.to_str().unwrap()), "{text}");
    assert!(text.to_lowercase().contains("dry"), "{text}");
    assert!(!fx.socket.exists(), "plan must not create the socket");
    assert!(!fx.state_dir.exists(), "plan must not create the state dir");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn plan_and_serve_require_state_dir() {
    let fx = fixture(true);
    for action in ["plan", "serve"] {
        let out = run(&["vm", "tpm", &fx.registry, "win", action]);
        assert_eq!(code(&out), 2, "{action}: {}", stderr(&out));
        assert!(stderr(&out).contains("usage:"), "{action}");
    }
    assert!(!fx.socket.exists());
    assert!(!fx.state_dir.exists());
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[cfg(unix)]
#[test]
fn status_probes_without_connecting() {
    let fx = fixture(true);
    // Absent: rc1, remedy names the managed serve route.
    let out = run(&["vm", "tpm", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(text.contains(fx.socket.to_str().unwrap()), "{text}");
    assert!(text.contains("vm tpm"), "{text}");

    // A bound socket reports present with the stale caveat
    // and is left untouched (status must not connect: a
    // connect would land on the swtpm control channel).
    let listener = std::os::unix::net::UnixListener::bind(&fx.socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let out = run(&["vm", "tpm", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("present"), "{text}");
    assert!(text.contains("stale"), "{text}");
    assert!(
        matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "status connected to the socket"
    );
    drop(listener);
    let _ = std::fs::remove_file(&fx.socket);

    // A symlink to a real socket is refused, both intact:
    // following it would probe (or later replace) a socket
    // the spec does not own.
    let real = fx.dir.join("real.sock");
    let listener = std::os::unix::net::UnixListener::bind(&real).unwrap();
    listener.set_nonblocking(true).unwrap();
    std::os::unix::fs::symlink(&real, &fx.socket).unwrap();
    let out = run(&["vm", "tpm", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1, "{}", stdout(&out));
    assert!(
        std::fs::symlink_metadata(&fx.socket)
            .unwrap()
            .file_type()
            .is_symlink(),
        "symlink must be left in place"
    );
    assert!(real.exists(), "symlink target must be left in place");
    assert!(
        matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "status connected through the symlink"
    );
    drop(listener);
    let _ = std::fs::remove_file(&fx.socket);
    let _ = std::fs::remove_file(&real);

    // A regular file at the path is refused, victim intact.
    std::fs::write(&fx.socket, b"victim").unwrap();
    let out = run(&["vm", "tpm", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1);
    assert_eq!(std::fs::read(&fx.socket).unwrap(), b"victim");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn serve_dry_run_spawns_and_creates_nothing() {
    let fx = fixture(true);
    let state = fx.state_arg();
    let out = run(&[
        "vm",
        "tpm",
        &fx.registry,
        "win",
        "serve",
        "--state-dir",
        &state,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("dry run: nothing spawned"), "{text}");
    assert!(text.contains(fx.socket.to_str().unwrap()), "{text}");
    assert!(!fx.socket.exists(), "dry run must not bind the socket");
    assert!(
        !fx.state_dir.exists(),
        "dry run must not create the state dir"
    );
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[cfg(unix)]
#[test]
fn execute_serve_runs_supervisor_and_keeps_state() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture(true);
    let state = fx.state_arg();
    // Fake swtpm mirroring src/swtpm.rs tests: records argv,
    // binds the requested control socket, then sleeps like
    // the real daemon from the supervisor's point of view.
    // The supervisor requires an absolute executable named
    // `swtpm`, hence the fixture name.
    let bin = fx.dir.join("swtpm");
    std::fs::write(
        &bin,
        "#!/bin/sh\n\
         printf '%s\\n' \"$@\" > \"$(dirname \"$0\")/argv.txt\"\n\
         for a in \"$@\"; do case \"$a\" in type=unixio,path=*) S=${a#type=unixio,path=};; esac; done\n\
         exec python3 -c 'import socket,sys,time; s=socket.socket(socket.AF_UNIX); s.bind(sys.argv[1]); s.listen(1); time.sleep(30)' \"$S\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bin_arg = bin.to_str().unwrap().to_string();

    let out = run(&[
        "vm",
        "tpm",
        &fx.registry,
        "win",
        "serve",
        "--state-dir",
        &state,
        "--swtpm",
        &bin_arg,
        "--timeout-secs",
        "1",
        "--execute",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("stopped"), "{text}");
    assert!(!fx.socket.exists(), "socket removed on stop");
    assert!(fx.state_dir.is_dir(), "state dir kept across stop");
    // The supervisor spawned exactly the planned argv shape
    // against the saved socket and the given state dir.
    let recorded = std::fs::read_to_string(fx.dir.join("argv.txt")).unwrap();
    assert!(recorded.contains(&format!("dir={state}")), "{recorded}");
    assert!(
        recorded.contains(&format!("type=unixio,path={}", fx.socket.to_str().unwrap())),
        "{recorded}"
    );
    let _ = std::fs::remove_dir_all(&fx.dir);

    // --execute with a swtpm that is not there refuses
    // (rc1) and binds nothing.
    let fx = fixture(true);
    let state = fx.state_arg();
    let missing = fx.dir.join("no-such").join("swtpm");
    let out = run(&[
        "vm",
        "tpm",
        &fx.registry,
        "win",
        "serve",
        "--state-dir",
        &state,
        "--swtpm",
        missing.to_str().unwrap(),
        "--timeout-secs",
        "1",
        "--execute",
    ]);
    assert_eq!(code(&out), 1, "{}", stdout(&out));
    assert!(!fx.socket.exists());
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn refusals_and_strict_args() {
    let fx = fixture(true);
    let state = fx.state_arg();
    // Unknown VM.
    let out = run(&[
        "vm",
        "tpm",
        &fx.registry,
        "nope",
        "plan",
        "--state-dir",
        &state,
    ]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("no VM named"), "{}", stderr(&out));
    let out = run(&["vm", "tpm", &fx.registry, "nope", "status"]);
    assert_eq!(code(&out), 1);

    // Strict args: rc2. --swtpm/--timeout-secs/--execute are
    // serve-only, status takes no flags at all, repeats and
    // unknown/missing values are usage errors.
    let reg = fx.registry.as_str();
    for args in [
        vec!["vm", "tpm", reg, "win", "bogus"],
        vec!["vm", "tpm", reg, "win"],
        vec!["vm", "tpm", reg],
        vec![
            "vm",
            "tpm",
            reg,
            "win",
            "plan",
            "--state-dir",
            &state,
            "--execute",
        ],
        vec![
            "vm",
            "tpm",
            reg,
            "win",
            "plan",
            "--state-dir",
            &state,
            "--swtpm",
            "/bin/swtpm",
        ],
        vec![
            "vm",
            "tpm",
            reg,
            "win",
            "plan",
            "--state-dir",
            &state,
            "--timeout-secs",
            "5",
        ],
        vec!["vm", "tpm", reg, "win", "status", "--state-dir", &state],
        vec!["vm", "tpm", reg, "win", "status", "--execute"],
        vec!["vm", "tpm", reg, "win", "status", "extra"],
        vec![
            "vm",
            "tpm",
            reg,
            "win",
            "serve",
            "--state-dir",
            &state,
            "--bogus",
        ],
        vec![
            "vm",
            "tpm",
            reg,
            "win",
            "plan",
            "--state-dir",
            &state,
            "--state-dir",
            &state,
        ],
        vec![
            "vm",
            "tpm",
            reg,
            "win",
            "serve",
            "--state-dir",
            &state,
            "--execute",
            "--execute",
        ],
        vec![
            "vm",
            "tpm",
            reg,
            "win",
            "serve",
            "--state-dir",
            &state,
            "--swtpm",
            "/a/swtpm",
            "--swtpm",
            "/b/swtpm",
        ],
        vec![
            "vm",
            "tpm",
            reg,
            "win",
            "serve",
            "--state-dir",
            &state,
            "--timeout-secs",
            "5",
            "--timeout-secs",
            "6",
        ],
        vec![
            "vm",
            "tpm",
            reg,
            "win",
            "serve",
            "--state-dir",
            &state,
            "--timeout-secs",
            "3601",
        ],
        vec![
            "vm",
            "tpm",
            reg,
            "win",
            "serve",
            "--state-dir",
            &state,
            "--timeout-secs",
            "soon",
        ],
        vec!["vm", "tpm", reg, "win", "plan", "--state-dir"],
        vec![
            "vm",
            "tpm",
            reg,
            "win",
            "serve",
            "--state-dir",
            &state,
            "--swtpm",
        ],
        vec!["vm", "tpm", reg, "win", "plan", "--state-dir", "--execute"],
        vec![
            "vm",
            "tpm",
            reg,
            "win",
            "plan",
            "extra",
            "--state-dir",
            &state,
        ],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
    }
    assert!(!fx.socket.exists(), "usage errors create nothing");
    assert!(!fx.state_dir.exists(), "usage errors create nothing");
    let _ = std::fs::remove_dir_all(&fx.dir);

    // Spec without a TPM socket is refused with the
    // re-register remedy, for every action.
    let fx = fixture(false);
    let state = fx.state_arg();
    for args in [
        vec![
            "vm",
            "tpm",
            fx.registry.as_str(),
            "win",
            "plan",
            "--state-dir",
            &state,
        ],
        vec!["vm", "tpm", fx.registry.as_str(), "win", "status"],
        vec![
            "vm",
            "tpm",
            fx.registry.as_str(),
            "win",
            "serve",
            "--state-dir",
            &state,
        ],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 1, "{args:?}: {}", stdout(&out));
        assert!(
            stderr(&out).contains("--tpm-socket"),
            "{args:?}: {}",
            stderr(&out)
        );
        assert!(
            stderr(&out).contains("re-register"),
            "{args:?}: {}",
            stderr(&out)
        );
    }
    assert!(!fx.state_dir.exists());
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn strict_args_validated_before_registry_read() {
    // A nonexistent registry proves validation happens
    // first: reading it would be rc1, never rc2.
    let missing_registry = "/nonexistent-crabby-vm-tpm-registry/vms.txt";
    for args in [
        vec!["vm", "tpm", missing_registry, "win", "plan"],
        vec!["vm", "tpm", missing_registry, "win", "serve"],
        vec![
            "vm",
            "tpm",
            missing_registry,
            "win",
            "status",
            "--state-dir",
            "/tmp/x",
        ],
        vec!["vm", "tpm", missing_registry, "win", "status", "--bogus"],
        vec![
            "vm",
            "tpm",
            missing_registry,
            "win",
            "plan",
            "--state-dir",
            "/tmp/x",
            "--execute",
        ],
        vec![
            "vm",
            "tpm",
            missing_registry,
            "win",
            "plan",
            "--state-dir",
            "/tmp/x",
            "--state-dir",
            "/tmp/y",
        ],
        vec![
            "vm",
            "tpm",
            missing_registry,
            "win",
            "serve",
            "--state-dir",
            "/tmp/x",
            "--timeout-secs",
            "3601",
        ],
        vec![
            "vm",
            "tpm",
            missing_registry,
            "win",
            "serve",
            "--state-dir",
            "/tmp/x",
            "--bogus",
        ],
        vec!["vm", "tpm", missing_registry, "win", "bogus"],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains("usage:"), "{args:?}");
    }
    // Well-formed forms pass validation and only then read
    // the registry (rc1, not usage).
    for args in [
        vec![
            "vm",
            "tpm",
            missing_registry,
            "win",
            "plan",
            "--state-dir",
            "/tmp/x",
        ],
        vec!["vm", "tpm", missing_registry, "win", "status"],
        vec![
            "vm",
            "tpm",
            missing_registry,
            "win",
            "serve",
            "--state-dir",
            "/tmp/x",
        ],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 1, "{args:?}: {}", stderr(&out));
    }
}
