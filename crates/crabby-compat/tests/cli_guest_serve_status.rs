//! `guest-agent serve --status-file` seam contract: the
//! counts-only snapshot tracks listening -> ended across a
//! real socket session, `guest-agent status` strictly reads
//! it back, and unwritable/symlinked seams refuse honestly.
//! Fixture socket/client only — no QEMU is spawned.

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
        "crabby-serve-status-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(unix)]
#[test]
fn status_tracks_listening_to_ended_and_reader_parses_it() {
    let dir = fixture_dir("live");
    let socket = dir.join("guest.sock");
    let status = dir.join("status.txt");
    let serve = Command::new(env!("CARGO_BIN_EXE_crabby-compat"))
        .args([
            "guest-agent",
            "serve",
            socket.to_str().unwrap(),
            "--timeout-secs",
            "10",
            "--accept-timeout-secs",
            "10",
            "--status-file",
            status.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn guest-agent serve");
    // The seam says listening before any guest connects.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Ok(text) = std::fs::read_to_string(&status) {
            if text.contains("state=listening") {
                assert!(text.contains("sessions-started=0"), "{text}");
                break;
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "status never reported listening"
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let client = run(&[
        "guest-agent",
        "client",
        socket.to_str().unwrap(),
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
    let text = std::fs::read_to_string(&status).unwrap();
    assert!(text.contains("state=ended"), "{text}");
    assert!(text.contains("stopped=max-sessions"), "{text}");
    assert!(text.contains("sessions-started=1"), "{text}");
    assert!(text.contains("sessions-clean=1"), "{text}");
    assert!(text.contains("sessions-failed=0"), "{text}");
    // Counts only: no socket path or titles in the seam.
    assert!(!text.contains(socket.to_str().unwrap()), "{text}");

    let read = run(&["guest-agent", "status", status.to_str().unwrap()]);
    assert_eq!(code(&read), 0, "reader: {}", stderr(&read));
    let shown = stdout(&read);
    assert!(shown.contains("state: ended"), "{shown}");
    assert!(shown.contains("1 started, 1 clean, 0 failed"), "{shown}");
    assert!(shown.contains("not proof"), "{shown}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn status_refusals_are_honest() {
    let dir = fixture_dir("refuse");
    let socket = dir.join("guest.sock");
    let status = dir.join("status.txt");

    // Duplicate --status-file is a usage error, nothing bound.
    let out = run(&[
        "guest-agent",
        "serve",
        socket.to_str().unwrap(),
        "--status-file",
        status.to_str().unwrap(),
        "--status-file",
        status.to_str().unwrap(),
    ]);
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(!socket.exists() && !status.exists());

    // Symlinked status file: serve refuses, victim intact,
    // socket removed rather than served without the seam.
    let victim = dir.join("victim.txt");
    std::fs::write(&victim, "keep me").unwrap();
    std::os::unix::fs::symlink(&victim, &status).unwrap();
    let out = run(&[
        "guest-agent",
        "serve",
        socket.to_str().unwrap(),
        "--status-file",
        status.to_str().unwrap(),
    ]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
    assert!(!socket.exists(), "refused serve must remove its socket");
    std::fs::remove_file(&status).unwrap();

    // Bind failure still publishes a failed snapshot.
    std::fs::write(&socket, b"occupied").unwrap();
    let out = run(&[
        "guest-agent",
        "serve",
        socket.to_str().unwrap(),
        "--status-file",
        status.to_str().unwrap(),
    ]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let text = std::fs::read_to_string(&status).unwrap();
    assert!(text.contains("state=failed"), "{text}");
    assert!(text.contains("stopped=bind-error"), "{text}");

    // Corrupt snapshot: reader refuses whole, never zeros.
    std::fs::write(&status, "state=ended\n").unwrap();
    let out = run(&["guest-agent", "status", status.to_str().unwrap()]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("refused"), "{}", stderr(&out));
    // Reader strict args.
    for args in [
        vec!["guest-agent", "status"],
        vec!["guest-agent", "status", status.to_str().unwrap(), "extra"],
        vec!["guest-agent", "status", "--bogus"],
    ] {
        assert_eq!(code(&run(&args)), 2, "{args:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
