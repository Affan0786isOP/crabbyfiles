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
                // v2 stamp: real writer pid and bound-socket
                // identity, published after bind.
                assert!(text.starts_with("crabby-guest-serve-status 2\n"), "{text}");
                assert!(!text.contains("writer-pid=0\n"), "{text}");
                assert!(!text.contains("updated-epoch-secs=0\n"), "{text}");
                assert!(!text.contains("socket-dev=0\n"), "{text}");
                assert!(!text.contains("socket-ino=0\n"), "{text}");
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
    // Terminal snapshot whose writer has exited: freshness
    // says writer-gone, but terminal state keeps rc0.
    assert!(shown.contains("freshness: writer-gone"), "{shown}");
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
    // Bind-error publish is stamped but socket-unbound.
    assert!(!text.contains("writer-pid=0\n"), "{text}");
    assert!(text.contains("socket-dev=0\n"), "{text}");
    assert!(text.contains("socket-ino=0\n"), "{text}");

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

#[cfg(unix)]
#[test]
fn status_freshness_exit_codes() {
    use crabby_compat::guest_serve_status::{GuestServeStatus, ServeState, ServeStopped};

    let dir = fixture_dir("freshness");
    let status = dir.join("status.txt");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let write = |snapshot: GuestServeStatus| {
        std::fs::write(&status, snapshot.render()).unwrap();
    };
    let live_with_pid = |writer_pid: u64| GuestServeStatus {
        writer_pid,
        updated_epoch_secs: now,
        ..GuestServeStatus::default()
    };

    // v2 live snapshot, dead writer: claims listening but
    // the stamp proves it stale -> rc1.
    write(live_with_pid(4_000_000_000));
    let out = run(&["guest-agent", "status", status.to_str().unwrap()]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let shown = stdout(&out);
    assert!(shown.contains("state: listening"), "{shown}");
    assert!(shown.contains("freshness: writer-gone"), "{shown}");
    assert!(shown.contains("writer pid 4000000000"), "{shown}");
    assert!(shown.contains("stale"), "{shown}");

    // v2 live snapshot, live writer (pid 1), socket
    // identity unbound (0/0): rc0, freshness live.
    write(live_with_pid(1));
    let out = run(&["guest-agent", "status", status.to_str().unwrap()]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let shown = stdout(&out);
    assert!(shown.contains("freshness: live"), "{shown}");
    assert!(shown.contains("writer pid 1"), "{shown}");

    // Legacy v1 live snapshot: no stamp, freshness
    // unknown, old rc0 behaviour kept.
    std::fs::write(
        &status,
        "crabby-guest-serve-status 1\n\
         state=listening\n\
         stopped=none\n\
         sessions-started=0\n\
         sessions-clean=0\n\
         sessions-failed=0\n\
         messages=0\n\
         peak-windows=0\n\
         files-received=0\n\
         files-sent=0\n\
         files-aborted=0\n\
         files-retained-for-resume=0\n\
         window-control-sent=0\n\
         window-control-unsent=0\n",
    )
    .unwrap();
    let out = run(&["guest-agent", "status", status.to_str().unwrap()]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let shown = stdout(&out);
    assert!(shown.contains("freshness: legacy snapshot"), "{shown}");
    assert!(shown.contains("freshness unknown"), "{shown}");

    // Terminal snapshot with a dead writer is not stale
    // news: writer-gone printed, rc0 kept.
    write(GuestServeStatus {
        state: ServeState::Ended,
        stopped: ServeStopped::MaxSessions,
        sessions_started: 1,
        sessions_clean: 1,
        writer_pid: 4_000_000_000,
        updated_epoch_secs: now,
        ..GuestServeStatus::default()
    });
    let out = run(&["guest-agent", "status", status.to_str().unwrap()]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(
        stdout(&out).contains("freshness: writer-gone"),
        "{}",
        stdout(&out)
    );
    let _ = std::fs::remove_dir_all(&dir);
}
