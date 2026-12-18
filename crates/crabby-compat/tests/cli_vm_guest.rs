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
