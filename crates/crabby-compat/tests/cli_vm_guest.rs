//! `vm guest` managed guest-agent channel contract: a
//! registered VM is resolved to its saved guest-agent
//! socket and clipboard policy; plan/status are read-only,
//! serve is dry-run unless `--execute`, and an executed
//! serve speaks the guest-agent protocol on that socket
//! only. Fixture socket/client only — no QEMU is spawned.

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
}

fn fixture(with_socket: bool, extra: &[&str]) -> Fixture {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "crabby-vm-guest-test-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let disk = dir.join("disk.qcow2");
    std::fs::write(&disk, b"fixture").unwrap();
    let registry = dir.join("vms.txt");
    let socket = dir.join("guest.sock");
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
        args.push("--guest-agent-socket");
        args.push(&socket_arg);
    }
    args.extend_from_slice(extra);
    let out = run(&args);
    assert_eq!(code(&out), 0, "registry add: {}", stderr(&out));
    Fixture {
        dir,
        registry: registry.to_str().unwrap().to_string(),
        socket,
    }
}

#[test]
fn plan_resolves_saved_socket_and_policy() {
    let fx = fixture(true, &[]);
    let out = run(&["vm", "guest", &fx.registry, "win", "plan"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("guest-agent socket:"), "{text}");
    assert!(text.contains(fx.socket.to_str().unwrap()), "{text}");
    assert!(text.contains("clipboard policy: enabled"), "{text}");
    assert!(text.contains("server=off"), "{text}");
    assert!(!fx.socket.exists(), "plan must not create the socket");
    let _ = std::fs::remove_dir_all(&fx.dir);

    // A spec registered --no-clipboard is honoured by the
    // bridge (raw guest-agent serve has no spec and cannot).
    let fx = fixture(true, &["--no-clipboard", "--no-seamless", "--no-drag"]);
    let out = run(&["vm", "guest", &fx.registry, "win", "plan"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.contains("clipboard policy: disabled by spec"),
        "{text}"
    );
    assert!(text.contains("all seamless features are off"), "{text}");
    let out = run(&["vm", "guest", &fx.registry, "win", "serve"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("would bind guest-agent socket"), "{text}");
    assert!(
        text.contains("clipboard policy: disabled by spec"),
        "{text}"
    );
    assert!(text.contains("dry run"), "{text}");
    assert!(!fx.socket.exists(), "dry run must not bind the socket");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[cfg(unix)]
#[test]
fn status_probes_without_connecting() {
    let fx = fixture(true, &[]);
    // Absent: not ready, rc1, remedy named.
    let out = run(&["vm", "guest", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    assert!(stdout(&out).contains("absent:"), "{}", stdout(&out));

    // A bound socket reports present and is left untouched
    // (status must not consume a guest session).
    let listener = std::os::unix::net::UnixListener::bind(&fx.socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let out = run(&["vm", "guest", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(stdout(&out).contains("present:"), "{}", stdout(&out));
    assert!(
        matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "status connected to the socket"
    );
    drop(listener);
    let _ = std::fs::remove_file(&fx.socket);

    // A regular file at the path is refused, victim intact.
    std::fs::write(&fx.socket, b"victim").unwrap();
    let out = run(&["vm", "guest", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("not a socket"), "{}", stderr(&out));
    assert_eq!(std::fs::read(&fx.socket).unwrap(), b"victim");

    // A symlink at the path is refused, target intact.
    let _ = std::fs::remove_file(&fx.socket);
    let target = fx.dir.join("target");
    std::fs::write(&target, b"victim").unwrap();
    std::os::unix::fs::symlink(&target, &fx.socket).unwrap();
    let out = run(&["vm", "guest", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("symlink"), "{}", stderr(&out));
    assert_eq!(std::fs::read(&target).unwrap(), b"victim");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[cfg(unix)]
#[test]
fn execute_serve_speaks_guest_protocol_on_saved_socket() {
    let fx = fixture(true, &[]);
    let mut serve = Command::new(env!("CARGO_BIN_EXE_crabby-compat"))
        .args([
            "vm",
            "guest",
            &fx.registry,
            "win",
            "serve",
            "--execute",
            "--timeout-secs",
            "10",
            "--accept-timeout-secs",
            "10",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn vm guest serve");
    // Wait for the bind (bounded).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !fx.socket.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "serve never bound the saved socket"
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let client = run(&[
        "guest-agent",
        "client",
        fx.socket.to_str().unwrap(),
        "--execute",
        "--caps",
        "heartbeat",
        "--heartbeat",
        "1",
        "--timeout-secs",
        "5",
    ]);
    assert_eq!(code(&client), 0, "client: {}", stderr(&client));
    let out = serve.wait_with_output().expect("serve exits");
    assert_eq!(code(&out), 0, "serve: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("listening on"), "{text}");
    assert!(text.contains("1/1 session(s) clean"), "{text}");
    assert!(!fx.socket.exists(), "serve removes its socket on exit");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn refusals_and_strict_args() {
    let fx = fixture(true, &[]);
    // Unknown VM.
    let out = run(&["vm", "guest", &fx.registry, "nope", "plan"]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("no VM named"), "{}", stderr(&out));
    // Strict args: rc2, registry untouched.
    for args in [
        vec!["vm", "guest", &fx.registry, "win", "bogus"],
        vec!["vm", "guest", &fx.registry, "win", "plan", "--execute"],
        vec!["vm", "guest", &fx.registry, "win", "status", "extra"],
        vec![
            "vm",
            "guest",
            &fx.registry,
            "win",
            "serve",
            "--execute",
            "--execute",
        ],
        vec![
            "vm",
            "guest",
            &fx.registry,
            "win",
            "serve",
            "--timeout-secs",
            "5",
            "--timeout-secs",
            "6",
        ],
        vec!["vm", "guest", &fx.registry, "win", "serve", "--bogus"],
        vec![
            "vm",
            "guest",
            &fx.registry,
            "win",
            "serve",
            "--focus-window",
            "0",
        ],
        vec!["vm", "guest", &fx.registry, "win"],
        vec!["vm", "guest", &fx.registry],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
    }
    // Raw serve still refuses --execute (it binds at once).
    let out = run(&[
        "guest-agent",
        "serve",
        fx.socket.to_str().unwrap(),
        "--execute",
    ]);
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(!fx.socket.exists());
    let _ = std::fs::remove_dir_all(&fx.dir);

    // Spec without a guest-agent socket is refused with the
    // remedy, for every action.
    let fx = fixture(false, &[]);
    for action in ["plan", "status", "serve"] {
        let out = run(&["vm", "guest", &fx.registry, "win", action]);
        assert_eq!(code(&out), 1, "{action}");
        assert!(
            stderr(&out).contains("without --guest-agent-socket"),
            "{action}: {}",
            stderr(&out)
        );
    }
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn status_status_file_strict_args_before_registry() {
    // A nonexistent registry proves validation happens
    // first: reading it would be rc1, never rc2.
    let missing_registry = "/nonexistent-crabby-vm-guest-registry/vms.txt";
    for args in [
        vec!["vm", "guest", missing_registry, "win", "status", "--bogus"],
        vec!["vm", "guest", missing_registry, "win", "status", "extra"],
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "status",
            "--status-file",
            "a.txt",
            "--status-file",
            "b.txt",
        ],
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "status",
            "--status-file",
        ],
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "status",
            "--status-file",
            "--bogus",
        ],
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "status",
            "--status-file",
            "",
        ],
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "status",
            "--status-file",
            "a.txt",
            "extra",
        ],
        // Freshness flags are only valid after
        // --status-file: alone, before it, repeated, or
        // with a missing/non-canonical value is usage.
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "status",
            "--require-stamp",
        ],
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "status",
            "--max-age-secs",
            "60",
        ],
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "status",
            "--require-stamp",
            "--status-file",
            "a.txt",
        ],
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "status",
            "--status-file",
            "a.txt",
            "--require-stamp",
            "--require-stamp",
        ],
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "status",
            "--status-file",
            "a.txt",
            "--max-age-secs",
        ],
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "status",
            "--status-file",
            "a.txt",
            "--max-age-secs",
            "060",
        ],
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "status",
            "--status-file",
            "a.txt",
            "--max-age-secs",
            "-1",
        ],
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "status",
            "--status-file",
            "a.txt",
            "--max-age-secs",
            "60",
            "--max-age-secs",
            "61",
        ],
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "status",
            "--status-file",
            "a.txt",
            "--bogus",
        ],
        // plan still rejects every rest arg.
        vec![
            "vm",
            "guest",
            missing_registry,
            "win",
            "plan",
            "--status-file",
            "a.txt",
        ],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains("usage:"), "{args:?}");
        assert!(
            stderr(&out)
                .contains("status [--status-file PATH [--require-stamp] [--max-age-secs N]]"),
            "{args:?}: {}",
            stderr(&out)
        );
    }
    // The accepted forms pass validation and only then
    // read the registry (rc1, not usage): bare
    // --status-file, plus either freshness flag, plus
    // both in either order.
    for rest in [
        vec!["--status-file", "a.txt"],
        vec!["--status-file", "a.txt", "--require-stamp"],
        vec!["--status-file", "a.txt", "--max-age-secs", "60"],
        vec![
            "--status-file",
            "a.txt",
            "--require-stamp",
            "--max-age-secs",
            "0",
        ],
        vec![
            "--status-file",
            "a.txt",
            "--max-age-secs",
            "60",
            "--require-stamp",
        ],
    ] {
        let mut args = vec!["vm", "guest", missing_registry, "win", "status"];
        args.extend(rest);
        let out = run(&args);
        assert_eq!(code(&out), 1, "{args:?}: {}", stderr(&out));
    }
}

#[cfg(unix)]
#[test]
fn status_with_status_file_combines_socket_and_seam() {
    use crabby_compat::guest_serve_status::{GuestServeStatus, ServeState, ServeStopped};

    let fx = fixture(true, &[]);
    let status_path = fx.dir.join("status.txt");
    let status_arg = status_path.to_str().unwrap().to_string();
    let write_seam = |status: GuestServeStatus| {
        std::fs::write(&status_path, status.render()).unwrap();
    };
    let ended = GuestServeStatus {
        state: ServeState::Ended,
        stopped: ServeStopped::MaxSessions,
        sessions_started: 1,
        sessions_clean: 1,
        messages: 3,
        ..GuestServeStatus::default()
    };

    // Plan advertises the managed status form.
    let out = run(&["vm", "guest", &fx.registry, "win", "plan"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.contains("status [--status-file PATH [--require-stamp] [--max-age-secs N]]"),
        "{text}"
    );
    assert!(text.contains("last-reported"), "{text}");

    // Without the flag, status is unchanged: absent, rc1.
    let out = run(&["vm", "guest", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    assert!(stdout(&out).contains("absent:"), "{}", stdout(&out));
    assert!(!stdout(&out).contains("state:"), "{}", stdout(&out));

    // Absent socket + ended seam: both verdicts, rc1, and
    // the two agree so no inconsistency note.
    write_seam(ended);
    let out = run(&[
        "vm",
        "guest",
        &fx.registry,
        "win",
        "status",
        "--status-file",
        &status_arg,
    ]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("absent:"), "{text}");
    assert!(text.contains("state: ended"), "{text}");
    assert!(text.contains("stopped: max-sessions"), "{text}");
    assert!(
        text.contains("sessions: 1 started, 1 clean, 0 failed"),
        "{text}"
    );
    assert!(text.contains("messages 3, peak 0 window(s)"), "{text}");
    assert!(text.contains("window control sent 0, unsent 0"), "{text}");
    assert!(text.contains("note: last-reported snapshot"), "{text}");
    assert!(!text.contains("inconsistent"), "{text}");
    assert!(!text.contains("socket may be stale"), "{text}");

    // Absent socket + listening seam: inconsistent, rc1.
    write_seam(GuestServeStatus::default());
    let out = run(&[
        "vm",
        "guest",
        &fx.registry,
        "win",
        "status",
        "--status-file",
        &status_arg,
    ]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("absent:"), "{text}");
    assert!(text.contains("state: listening"), "{text}");
    assert!(text.contains("inconsistent"), "{text}");

    // Absent socket + corrupt seam: socket verdict still
    // printed, seam refused on stderr, rc1.
    std::fs::write(&status_path, "state=ended\n").unwrap();
    let out = run(&[
        "vm",
        "guest",
        &fx.registry,
        "win",
        "status",
        "--status-file",
        &status_arg,
    ]);
    assert_eq!(code(&out), 1);
    assert!(stdout(&out).contains("absent:"), "{}", stdout(&out));
    assert!(stderr(&out).contains("refused:"), "{}", stderr(&out));

    // Present socket + serving seam: the only rc0.
    let listener = std::os::unix::net::UnixListener::bind(&fx.socket).unwrap();
    write_seam(GuestServeStatus {
        state: ServeState::Serving,
        sessions_started: 1,
        messages: 3,
        ..GuestServeStatus::default()
    });
    let out = run(&[
        "vm",
        "guest",
        &fx.registry,
        "win",
        "status",
        "--status-file",
        &status_arg,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("present:"), "{text}");
    assert!(text.contains("state: serving"), "{text}");
    assert!(
        text.contains("sessions: 1 started, 0 clean, 0 failed"),
        "{text}"
    );
    assert!(!text.contains("inconsistent"), "{text}");
    assert!(!text.contains("socket may be stale"), "{text}");
    // Unstamped seam: legacy freshness, old rc0 kept.
    assert!(text.contains("freshness: legacy snapshot"), "{text}");

    // Present socket + live seam whose v2 stamp names a
    // dead writer: two stale artefacts no longer agree
    // into rc0.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    write_seam(GuestServeStatus {
        state: ServeState::Serving,
        sessions_started: 1,
        writer_pid: 4_000_000_000,
        updated_epoch_secs: now,
        ..GuestServeStatus::default()
    });
    let out = run(&[
        "vm",
        "guest",
        &fx.registry,
        "win",
        "status",
        "--status-file",
        &status_arg,
    ]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("present:"), "{text}");
    assert!(text.contains("state: serving"), "{text}");
    assert!(text.contains("freshness: writer-gone"), "{text}");
    assert!(text.contains("stale"), "{text}");

    // Present socket + live seam stamped by a live writer
    // (pid 1, socket identity unbound 0/0): rc0, live.
    write_seam(GuestServeStatus {
        state: ServeState::Serving,
        sessions_started: 1,
        writer_pid: 1,
        updated_epoch_secs: now,
        ..GuestServeStatus::default()
    });
    let out = run(&[
        "vm",
        "guest",
        &fx.registry,
        "win",
        "status",
        "--status-file",
        &status_arg,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("freshness: live"), "{text}");
    assert!(text.contains("writer pid 1"), "{text}");

    // Present socket + live seam stamped with a different
    // socket identity: socket-mismatch, rc1, even though
    // the writer pid is alive.
    write_seam(GuestServeStatus {
        state: ServeState::Serving,
        sessions_started: 1,
        writer_pid: 1,
        updated_epoch_secs: now,
        socket_dev: 1,
        socket_ino: 1,
        ..GuestServeStatus::default()
    });
    let out = run(&[
        "vm",
        "guest",
        &fx.registry,
        "win",
        "status",
        "--status-file",
        &status_arg,
    ]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("present:"), "{text}");
    assert!(text.contains("freshness: socket-mismatch"), "{text}");
    assert!(text.contains("stale"), "{text}");

    // Present socket + legacy v1 serving seam: rc0 with
    // the unknown-freshness caveat.
    std::fs::write(
        &status_path,
        "crabby-guest-serve-status 1\n\
         state=serving\n\
         stopped=none\n\
         sessions-started=1\n\
         sessions-clean=0\n\
         sessions-failed=0\n\
         messages=3\n\
         peak-windows=0\n\
         files-received=0\n\
         files-sent=0\n\
         files-aborted=0\n\
         files-retained-for-resume=0\n\
         window-control-sent=0\n\
         window-control-unsent=0\n",
    )
    .unwrap();
    let out = run(&[
        "vm",
        "guest",
        &fx.registry,
        "win",
        "status",
        "--status-file",
        &status_arg,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("freshness: legacy snapshot"), "{text}");
    assert!(text.contains("freshness unknown"), "{text}");

    // Present socket + ended seam: socket may be stale, rc1.
    write_seam(ended);
    let out = run(&[
        "vm",
        "guest",
        &fx.registry,
        "win",
        "status",
        "--status-file",
        &status_arg,
    ]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("present:"), "{text}");
    assert!(text.contains("state: ended"), "{text}");
    assert!(text.contains("socket may be stale"), "{text}");

    // Present socket + missing seam: verdict printed, seam
    // refused, rc1 (not the socket-only rc0).
    let missing_arg = fx.dir.join("missing-status.txt");
    let out = run(&[
        "vm",
        "guest",
        &fx.registry,
        "win",
        "status",
        "--status-file",
        missing_arg.to_str().unwrap(),
    ]);
    assert_eq!(code(&out), 1);
    assert!(stdout(&out).contains("present:"), "{}", stdout(&out));
    assert!(stderr(&out).contains("refused:"), "{}", stderr(&out));

    drop(listener);
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[cfg(unix)]
#[test]
fn status_freshness_flags_compose_with_socket_probe() {
    use crabby_compat::guest_serve_status::GuestServeStatus;

    let fx = fixture(true, &[]);
    let status_path = fx.dir.join("status.txt");
    let status_arg = status_path.to_str().unwrap().to_string();
    let write_seam = |status: GuestServeStatus| {
        std::fs::write(&status_path, status.render()).unwrap();
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    // Serving seam, live writer (pid 1), socket identity
    // unbound (0/0); only the stamp time varies.
    let stamped_serving = |updated_epoch_secs: u64| GuestServeStatus {
        state: crabby_compat::guest_serve_status::ServeState::Serving,
        sessions_started: 1,
        writer_pid: 1,
        updated_epoch_secs,
        ..GuestServeStatus::default()
    };
    fn status_args<'a>(registry: &'a str, status_arg: &'a str, flags: &[&'a str]) -> Vec<&'a str> {
        let mut args = vec![
            "vm",
            "guest",
            registry,
            "win",
            "status",
            "--status-file",
            status_arg,
        ];
        args.extend_from_slice(flags);
        args
    }

    let listener = std::os::unix::net::UnixListener::bind(&fx.socket).unwrap();

    // Present socket + legacy v1 serving seam: rc0 without
    // the flag, rc1 under --require-stamp.
    std::fs::write(
        &status_path,
        "crabby-guest-serve-status 1\n\
         state=serving\n\
         stopped=none\n\
         sessions-started=1\n\
         sessions-clean=0\n\
         sessions-failed=0\n\
         messages=3\n\
         peak-windows=0\n\
         files-received=0\n\
         files-sent=0\n\
         files-aborted=0\n\
         files-retained-for-resume=0\n\
         window-control-sent=0\n\
         window-control-unsent=0\n",
    )
    .unwrap();
    let out = run(&status_args(
        &fx.registry,
        &status_arg,
        &["--require-stamp"],
    ));
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("present:"), "{text}");
    assert!(text.contains("freshness: legacy snapshot"), "{text}");
    assert!(text.contains("migration window"), "{text}");
    assert!(text.contains("--require-stamp refuses"), "{text}");

    // Present socket + stamped serving seam, identity
    // unbound: rc0, and the unverified identity is said
    // out loud; age advisory without --max-age-secs.
    write_seam(stamped_serving(now));
    let out = run(&status_args(
        &fx.registry,
        &status_arg,
        &["--require-stamp"],
    ));
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("freshness: live"), "{text}");
    assert!(
        text.contains("socket identity is unbound in the snapshot and was not verified"),
        "{text}"
    );
    assert!(text.contains("age is advisory"), "{text}");

    // Identity bound to the socket actually present (this
    // test process as writer): rc0, no unbound note.
    let mut bound = stamped_serving(now);
    bound.stamp(Some(&fx.socket));
    write_seam(bound);
    let out = run(&status_args(&fx.registry, &status_arg, &[]));
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("freshness: live"), "{text}");
    assert!(!text.contains("unbound"), "{text}");

    // --max-age-secs composes with the probe: old live
    // seam rc1 stale-age despite the present socket,
    // within the bound rc0.
    write_seam(stamped_serving(now - 3600));
    let out = run(&status_args(
        &fx.registry,
        &status_arg,
        &["--max-age-secs", "60"],
    ));
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("present:"), "{text}");
    assert!(text.contains("freshness: stale-age"), "{text}");
    assert!(text.contains("exceeds --max-age-secs 60"), "{text}");
    write_seam(stamped_serving(now));
    let out = run(&status_args(
        &fx.registry,
        &status_arg,
        &["--max-age-secs", "3600", "--require-stamp"],
    ));
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(stdout(&out).contains("freshness: live"), "{}", stdout(&out));

    // A stamp far ahead of the reader clock is clock-skew
    // rc1 even with the socket present.
    write_seam(stamped_serving(now + 100_000));
    let out = run(&status_args(&fx.registry, &status_arg, &[]));
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("present:"), "{text}");
    assert!(text.contains("freshness: clock-skew"), "{text}");
    assert!(text.contains("ahead of reader clock by"), "{text}");

    drop(listener);
    let _ = std::fs::remove_dir_all(&fx.dir);
}
