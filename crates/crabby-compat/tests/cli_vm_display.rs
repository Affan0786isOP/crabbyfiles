//! `vm display` managed SPICE display contract plus the raw
//! `spice client` command: a registered VM is resolved to
//! its saved SPICE socket; plan/status are read-only (status
//! probes without connecting), client is dry-run unless
//! `--execute`, and an executed client spawns only the
//! guarded argv. Fixture socket and a fake `remote-viewer`
//! script only — no QEMU and no real SPICE session.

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
    client_bin: String,
    marker: std::path::PathBuf,
}

fn fixture(with_socket: bool) -> Fixture {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "crabby-vm-display-test-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    // The SPICE socket parent must not be group/world
    // accessible (chunk-4 guard); make the fixture dir 0700.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let disk = dir.join("disk.qcow2");
    std::fs::write(&disk, b"fixture").unwrap();
    let registry = dir.join("vms.txt");
    let socket = dir.join("spice.sock");
    // Fake SPICE client: proves a spawn by writing the
    // marker and echoing its argv, exits 0.
    let marker = dir.join("client-ran");
    let client = dir.join("remote-viewer");
    std::fs::write(
        &client,
        format!(
            "#!/bin/sh\necho \"fake spice client: $@\"\ntouch \"{}\"\n",
            marker.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&client, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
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
        args.push("--spice-socket");
        args.push(&socket_arg);
    }
    let out = run(&args);
    assert_eq!(code(&out), 0, "registry add: {}", stderr(&out));
    Fixture {
        dir,
        registry: registry.to_str().unwrap().to_string(),
        socket,
        client_bin: client.to_str().unwrap().to_string(),
        marker,
    }
}

#[test]
fn plan_resolves_saved_socket_and_equivalent_command() {
    let fx = fixture(true);
    let out = run(&["vm", "display", &fx.registry, "win", "plan"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("spice socket:"), "{text}");
    assert!(text.contains(fx.socket.to_str().unwrap()), "{text}");
    assert!(text.contains("clipboard policy: enabled"), "{text}");
    assert!(
        text.contains(&format!(
            "equivalent raw command: crabby-compat spice client --socket {}",
            fx.socket.to_str().unwrap()
        )),
        "{text}"
    );
    assert!(
        text.contains("QEMU binds this socket at VM start"),
        "{text}"
    );
    assert!(text.contains("dry run; nothing spawned"), "{text}");
    assert!(!fx.socket.exists(), "plan must not create the socket");
    assert!(!fx.marker.exists(), "plan must not spawn a client");

    // --client/--client-bin are allowed on plan and show up
    // in the equivalent command.
    let out = run(&[
        "vm",
        "display",
        &fx.registry,
        "win",
        "plan",
        "--client",
        "spicy",
        "--client-bin",
        &fx.client_bin,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("--client spicy"), "{text}");
    assert!(
        text.contains(&format!("--client-bin {}", fx.client_bin)),
        "{text}"
    );
    assert!(!fx.marker.exists(), "plan must not spawn a client");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[cfg(unix)]
#[test]
fn status_probes_without_connecting() {
    let fx = fixture(true);
    // Absent: not ready, rc1, remedy named.
    let out = run(&["vm", "display", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("absent:"), "{text}");
    assert!(text.contains("vm-run --registry"), "{text}");

    // A bound socket reports present with the stale-socket
    // caveat and is left untouched (status must not connect
    // to what would be QEMU's SPICE server).
    let listener = std::os::unix::net::UnixListener::bind(&fx.socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let out = run(&["vm", "display", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("present:"), "{text}");
    assert!(text.contains("not proof a VM is running"), "{text}");
    assert!(
        matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "status connected to the socket"
    );
    drop(listener);
    let _ = std::fs::remove_file(&fx.socket);

    // A regular file at the path is refused, victim intact.
    std::fs::write(&fx.socket, b"victim").unwrap();
    let out = run(&["vm", "display", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("refused:"), "{}", stderr(&out));
    assert_eq!(std::fs::read(&fx.socket).unwrap(), b"victim");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[cfg(unix)]
#[test]
fn spice_client_dry_run_spawns_nothing_and_execute_spawns_fake() {
    let fx = fixture(true);
    let socket = fx.socket.to_str().unwrap().to_string();
    let _listener = std::os::unix::net::UnixListener::bind(&fx.socket).unwrap();

    // Dry run prints the plan/argv and spawns nothing.
    let out = run(&[
        "spice",
        "client",
        "--socket",
        &socket,
        "--client-bin",
        &fx.client_bin,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("spice client: remote-viewer"), "{text}");
    assert!(text.contains("argv:"), "{text}");
    assert!(text.contains(&fx.client_bin), "{text}");
    assert!(text.contains("dry run; nothing spawned"), "{text}");
    assert!(!fx.marker.exists(), "dry run spawned the client");

    // --execute spawns the fake client exactly once, rc0.
    let out = run(&[
        "spice",
        "client",
        "--socket",
        &socket,
        "--client-bin",
        &fx.client_bin,
        "--timeout-secs",
        "10",
        "--execute",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("fake spice client:"), "{text}");
    assert!(text.contains("client exited with code 0"), "{text}");
    assert!(fx.marker.exists(), "execute did not spawn the client");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[cfg(unix)]
#[test]
fn vm_display_client_dry_run_uses_saved_socket() {
    let fx = fixture(true);
    let _listener = std::os::unix::net::UnixListener::bind(&fx.socket).unwrap();
    let out = run(&[
        "vm",
        "display",
        &fx.registry,
        "win",
        "client",
        "--client-bin",
        &fx.client_bin,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains(fx.socket.to_str().unwrap()), "{text}");
    assert!(text.contains("argv:"), "{text}");
    assert!(text.contains("dry run; nothing spawned"), "{text}");
    assert!(!fx.marker.exists(), "dry run spawned the client");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn refusals_and_strict_args() {
    let fx = fixture(true);
    let socket = fx.socket.to_str().unwrap().to_string();
    // Unknown VM.
    let out = run(&["vm", "display", &fx.registry, "nope", "plan"]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("no VM named"), "{}", stderr(&out));
    // Strict args: rc2.
    for args in [
        vec!["vm", "display", &fx.registry, "win", "bogus"],
        vec!["vm", "display", &fx.registry, "win", "status", "--execute"],
        vec![
            "vm",
            "display",
            &fx.registry,
            "win",
            "status",
            "--timeout-secs",
            "5",
        ],
        vec!["vm", "display", &fx.registry, "win", "plan", "--execute"],
        vec![
            "vm",
            "display",
            &fx.registry,
            "win",
            "plan",
            "--timeout-secs",
            "5",
        ],
        vec![
            "vm",
            "display",
            &fx.registry,
            "win",
            "client",
            "--client",
            "bogus",
        ],
        vec![
            "vm",
            "display",
            &fx.registry,
            "win",
            "client",
            "--client-bin",
        ],
        vec!["vm", "display", &fx.registry, "win", "client", "--bogus"],
        vec!["vm", "display", &fx.registry, "win"],
        vec!["vm", "display", &fx.registry],
        vec!["spice", "client", "--socket", &socket, "--socket", &socket],
        vec!["spice", "client", "--socket", &socket, "--bogus"],
        vec!["spice", "client", "--socket"],
        vec!["spice", "client", "--client", "bogus", "--socket", &socket],
        vec!["spice", "client", "--client-bin", &fx.client_bin],
        vec![
            "spice",
            "client",
            "--socket",
            &socket,
            "--timeout-secs",
            "0",
        ],
        vec![
            "spice",
            "client",
            "--socket",
            &socket,
            "--execute",
            "--execute",
        ],
        vec!["spice", "bogus"],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
    }
    assert!(!fx.marker.exists(), "strict-arg refusal spawned a client");
    let _ = std::fs::remove_dir_all(&fx.dir);

    // Validation happens before the registry is read: a
    // nonexistent registry would be rc1, never rc2.
    let missing_registry = "/nonexistent-crabby-vm-display-registry/vms.txt";
    for args in [
        vec![
            "vm",
            "display",
            missing_registry,
            "win",
            "status",
            "--execute",
        ],
        vec![
            "vm",
            "display",
            missing_registry,
            "win",
            "client",
            "--client",
            "bogus",
        ],
        vec!["vm", "display", missing_registry, "win", "bogus"],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains("usage:"), "{args:?}");
        assert!(
            stderr(&out).contains("vm display <registry.txt>"),
            "{args:?}: {}",
            stderr(&out)
        );
    }

    // Spec without a SPICE socket is refused with the
    // remedy, for every action.
    let fx = fixture(false);
    for action in ["plan", "status", "client"] {
        let out = run(&["vm", "display", &fx.registry, "win", action]);
        assert_eq!(code(&out), 1, "{action}");
        assert!(
            stderr(&out).contains("without --spice-socket"),
            "{action}: {}",
            stderr(&out)
        );
    }
    let _ = std::fs::remove_dir_all(&fx.dir);
}
