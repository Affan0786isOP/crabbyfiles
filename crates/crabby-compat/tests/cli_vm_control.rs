//! `vm control` managed-lifecycle contract: a registered VM is
//! resolved to its saved QMP socket; dry run opens nothing,
//! `--execute` speaks QMP to that socket only. Fixture QMP
//! server only — no QEMU is spawned or signalled.

use std::io::{BufRead, BufReader, Write};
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

fn fixture(with_socket: bool) -> Fixture {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "crabby-vm-control-test-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let disk = dir.join("disk.qcow2");
    std::fs::write(&disk, b"fixture").unwrap();
    let registry = dir.join("vms.txt");
    let socket = dir.join("qmp.sock");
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
        args.push("--qmp-socket");
        args.push(&socket_arg);
    }
    let out = run(&args);
    assert_eq!(code(&out), 0, "registry add: {}", stderr(&out));
    Fixture {
        dir,
        registry: registry.to_str().unwrap().to_string(),
        socket,
    }
}

/// Fake QMP server: greeting, capabilities ack, then a
/// query-status-shaped return for any command. Returns the
/// command lines received (after negotiation).
#[cfg(unix)]
fn fake_qmp(socket: &std::path::Path) -> std::sync::mpsc::Receiver<Vec<String>> {
    use std::os::unix::net::UnixListener;
    let listener = UnixListener::bind(socket).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut seen = Vec::new();
        if let Ok((stream, _)) = listener.accept() {
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let _ = writeln!(
                writer,
                r#"{{"QMP":{{"version":{{"major":9,"minor":1,"micro":0}},"capabilities":["oob"]}}}}"#
            );
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                let trimmed = line.trim().to_string();
                line.clear();
                if trimmed.contains("qmp_capabilities") {
                    let _ = writeln!(writer, r#"{{"return":{{}},"id":1}}"#);
                } else {
                    seen.push(trimmed);
                    let _ = writeln!(
                        writer,
                        r#"{{"return":{{"status":"running","running":true}},"id":2}}"#
                    );
                    break;
                }
            }
        }
        let _ = tx.send(seen);
    });
    rx
}

#[test]
fn dry_run_resolves_saved_socket_and_opens_nothing() {
    let fx = fixture(true);
    let out = run(&["vm", "control", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("would connect to QMP socket"), "{text}");
    assert!(text.contains("query-status"), "{text}");
    assert!(text.contains("dry run"), "{text}");
    assert!(!fx.socket.exists(), "dry run must not create the socket");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[cfg(unix)]
#[test]
fn execute_status_and_pause_speak_qmp_to_saved_socket() {
    let fx = fixture(true);
    let rx = fake_qmp(&fx.socket);
    let out = run(&["vm", "control", &fx.registry, "win", "status", "--execute"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("state: running (running: true)"), "{text}");
    let seen = rx.recv().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].contains("query-status"), "{seen:?}");
    let _ = std::fs::remove_file(&fx.socket);

    let rx = fake_qmp(&fx.socket);
    let out = run(&["vm", "control", &fx.registry, "win", "pause", "--execute"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let seen = rx.recv().unwrap();
    assert!(seen[0].contains("\"stop\""), "{seen:?}");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn refusals_and_strict_args() {
    let fx = fixture(true);
    // Unknown VM.
    let out = run(&["vm", "control", &fx.registry, "nope", "status"]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("no VM named"), "{}", stderr(&out));
    // Execute against a socket QEMU has not created.
    let out = run(&["vm", "control", &fx.registry, "win", "status", "--execute"]);
    assert_eq!(code(&out), 1);
    assert!(
        stderr(&out).contains("is \"win\" running"),
        "{}",
        stderr(&out)
    );
    // Strict args: rc2.
    for args in [
        vec!["vm", "control", &fx.registry, "win", "status", "tag"],
        vec!["vm", "control", &fx.registry, "win", "snapshot-save"],
        vec!["vm", "control", &fx.registry, "win", "bogus"],
        vec![
            "vm",
            "control",
            &fx.registry,
            "win",
            "status",
            "--execute",
            "--execute",
        ],
        vec![
            "vm",
            "control",
            &fx.registry,
            "win",
            "status",
            "--timeout-secs",
            "5",
            "--timeout-secs",
            "6",
        ],
        vec!["vm", "control", &fx.registry, "win", "status", "--bogus"],
        vec!["vm", "control", &fx.registry, "win"],
    ] {
        let out = run(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
    }
    // Snapshot with tag dry-runs.
    let out = run(&[
        "vm",
        "control",
        &fx.registry,
        "win",
        "snapshot-save",
        "before-update",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(stdout(&out).contains("before-update"), "{}", stdout(&out));
    let _ = std::fs::remove_dir_all(&fx.dir);

    // Spec without a QMP socket is refused with the remedy.
    let fx = fixture(false);
    let out = run(&["vm", "control", &fx.registry, "win", "status"]);
    assert_eq!(code(&out), 1);
    assert!(
        stderr(&out).contains("without --qmp-socket"),
        "{}",
        stderr(&out)
    );
    let _ = std::fs::remove_dir_all(&fx.dir);
}
