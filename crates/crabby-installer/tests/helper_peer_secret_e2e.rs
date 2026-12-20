//! Gate-1 helper peer/secret end-to-end: spawn the real
//! `crabby-installer-helper` binary, connect to its socket
//! as this test process, and prove SO_PEERCRED policy runs
//! before the request is read; prove the two-secret fd
//! plumbing (user password always at execute, LUKS
//! passphrase iff encrypting, `--secret-fd` as its alias)
//! refuses missing secrets per kind, accepts both on
//! inherited fds in protocol order, reports
//! `secret_required` kinds on validate, and refuses
//! `--allow-uid` without `--socket` as a usage error.
//! Secrets never travel via the request.
//! Nothing here touches a disk; the demo manifest's target
//! does not exist on the test host, so validation refusals
//! about the target are expected and asserted only where
//! they are the point.

#![cfg(unix)]

use crabby_installer::helper::{render_request, HelperRequest};
use crabby_installer::manifest::build_manifest;
use crabby_installer::model::InstallerState;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

fn sealed_request(encrypt: bool) -> String {
    let mut state = InstallerState::demo();
    state.erase_acknowledged = true;
    state.encrypt_root = encrypt;
    let m = build_manifest(&state).unwrap();
    render_request(&HelperRequest {
        typed_device: m.disk_device.clone(),
        approved_digest: m.digest_hex.clone(),
        manifest_text: m.render_text(),
    })
}

fn my_uid() -> u32 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("Uid:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("crabby-helper-e2e-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn spawn_helper(args: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_crabby-installer-helper"))
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn wait_socket(path: &PathBuf) {
    for _ in 0..200 {
        if path.exists() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("helper socket {} never appeared", path.display());
}

#[test]
fn socket_peer_refused_before_request_is_read() {
    let dir = temp_dir("peer-refuse");
    let sock = dir.join("helper.sock");
    let audit = dir.join("audit.log");
    let wrong_uid = (my_uid() + 1).to_string();
    let child = spawn_helper(&[
        "--validate",
        "--socket",
        sock.to_str().unwrap(),
        "--allow-uid",
        &wrong_uid,
        "--audit-log",
        audit.to_str().unwrap(),
    ]);
    wait_socket(&sock);
    // Connect and send nothing: a peer refusal must arrive
    // without the helper waiting for (or reading) a request.
    let mut stream = UnixStream::connect(&sock).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let mut events = String::new();
    stream.read_to_string(&mut events).unwrap();
    assert!(events.contains("code=peer-not-allowed"), "{events}");
    assert!(!events.contains("request_received"), "{events}");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let audit = std::fs::read_to_string(&audit).unwrap();
    assert!(audit.contains(&format!("peer_uid={}", my_uid())), "{audit}");
    assert!(audit.contains("refusals=peer-not-allowed"), "{audit}");
    assert!(!sock.exists(), "socket file removed after session");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn socket_peer_allowed_reaches_validation() {
    let dir = temp_dir("peer-allow");
    let sock = dir.join("helper.sock");
    let audit = dir.join("audit.log");
    let uid = my_uid().to_string();
    let child = spawn_helper(&[
        "--validate",
        "--socket",
        sock.to_str().unwrap(),
        "--allow-uid",
        &uid,
        "--audit-log",
        audit.to_str().unwrap(),
    ]);
    wait_socket(&sock);
    let mut stream = UnixStream::connect(&sock).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    stream.write_all(sealed_request(false).as_bytes()).unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let mut events = String::new();
    stream.read_to_string(&mut events).unwrap();
    assert!(events.contains("request_received"), "{events}");
    assert!(!events.contains("peer-not-allowed"), "{events}");
    let _ = child.wait_with_output().unwrap();
    let audit = std::fs::read_to_string(&audit).unwrap();
    assert!(audit.contains(&format!("peer_uid={uid}")), "{audit}");
    assert!(audit.contains("peer_pid="), "{audit}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Run the helper with secret pipes dup'd onto chosen fds
/// in the child (staged via fds 20+ so a pipe read end that
/// happens to equal another secret's target cannot clobber
/// it). Secrets are written in the order given — protocol
/// order is user password, then LUKS — each writer dropped
/// for EOF before the next, mirroring the GUI client.
fn run_with_secret_fds(args: &[&str], secrets: &[(&str, i32, &[u8])]) -> std::process::Output {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let mut full_args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let mut pipes = Vec::new();
    let mut staged: Vec<(i32, i32)> = Vec::new();
    for (flag, target, _) in secrets {
        full_args.push(flag.to_string());
        full_args.push(target.to_string());
        let (read_end, write_end) = std::io::pipe().unwrap();
        staged.push((read_end.as_raw_fd(), *target));
        pipes.push((read_end, write_end));
    }
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_crabby-installer-helper"));
    cmd.args(&full_args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(move || {
            // Stage every read end at 20+ first, then dup2
            // onto the named targets.
            for (index, (read_fd, _)) in staged.iter().enumerate() {
                if libc_dup2(*read_fd, 20 + index as i32) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            for (index, (_, target)) in staged.iter().enumerate() {
                if libc_dup2(20 + index as i32, *target) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let child = cmd.spawn().unwrap();
    for ((read_end, mut write_end), (_, _, bytes)) in pipes.into_iter().zip(secrets.iter()) {
        drop(read_end);
        write_end.write_all(bytes).unwrap();
        drop(write_end);
    }
    child.wait_with_output().unwrap()
}

#[test]
fn execute_two_secret_missing_codes_and_two_fd_delivery() {
    let dir = temp_dir("secret");
    let req = dir.join("request.txt");
    std::fs::write(&req, sealed_request(true)).unwrap();
    let req = req.to_str().unwrap();

    // No secret fds: both missing codes, per kind.
    let out = Command::new(env!("CARGO_BIN_EXE_crabby-installer-helper"))
        .args(["--execute", "--request", req])
        .output()
        .unwrap();
    let events = String::from_utf8_lossy(&out.stdout);
    assert!(events.contains("code=user-password-missing"), "{events}");
    assert!(events.contains("code=luks-passphrase-missing"), "{events}");
    assert_eq!(out.status.code(), Some(1));

    // LUKS only, via the --secret-fd alias: user code stays,
    // LUKS code goes.
    let out = run_with_secret_fds(
        &["--execute", "--request", req],
        &[("--secret-fd", 7, b"correct horse battery staple\n")],
    );
    let events = String::from_utf8_lossy(&out.stdout);
    assert!(events.contains("code=user-password-missing"), "{events}");
    assert!(!events.contains("luks-passphrase-missing"), "{events}");
    assert!(!events.contains("correct horse"), "{events}");

    // Both secrets on separate fds, user first: neither
    // missing code, neither secret leaks to events/stderr.
    let out = run_with_secret_fds(
        &["--execute", "--request", req],
        &[
            ("--user-password-fd", 7, b"user-password-value\n"),
            ("--luks-passphrase-fd", 8, b"correct horse battery staple\n"),
        ],
    );
    let events = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!events.contains("user-password-missing"), "{events}");
    assert!(!events.contains("luks-passphrase-missing"), "{events}");
    assert!(!events.contains("correct horse"), "{events}");
    assert!(!events.contains("user-password-value"), "{events}");
    assert!(!stderr.contains("correct horse"), "{stderr}");
    assert!(!stderr.contains("user-password-value"), "{stderr}");

    // Plain plan with only the user password: no missing
    // codes (LUKS forbidden, not required).
    let plain = dir.join("plain.txt");
    std::fs::write(&plain, sealed_request(false)).unwrap();
    let out = run_with_secret_fds(
        &["--execute", "--request", plain.to_str().unwrap()],
        &[("--user-password-fd", 7, b"user-password-value\n")],
    );
    let events = String::from_utf8_lossy(&out.stdout);
    assert!(!events.contains("user-password-missing"), "{events}");
    assert!(!events.contains("luks-passphrase"), "{events}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validate_reports_secret_required_kinds() {
    let dir = temp_dir("validate-kinds");
    // Encrypting: both kinds, user first.
    let req = dir.join("request.txt");
    std::fs::write(&req, sealed_request(true)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_crabby-installer-helper"))
        .args(["--validate", "--request", req.to_str().unwrap()])
        .output()
        .unwrap();
    let events = String::from_utf8_lossy(&out.stdout);
    let user_at = events
        .find("event=secret_required kind=user-password")
        .unwrap_or_else(|| panic!("{events}"));
    let luks_at = events
        .find("event=secret_required kind=luks-passphrase")
        .unwrap_or_else(|| panic!("{events}"));
    assert!(user_at < luks_at, "{events}");
    // Plain: user kind only.
    let plain = dir.join("plain.txt");
    std::fs::write(&plain, sealed_request(false)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_crabby-installer-helper"))
        .args(["--validate", "--request", plain.to_str().unwrap()])
        .output()
        .unwrap();
    let events = String::from_utf8_lossy(&out.stdout);
    assert!(
        events.contains("event=secret_required kind=user-password"),
        "{events}"
    );
    assert!(!events.contains("kind=luks-passphrase"), "{events}");
    // Validate with a secret supplied refuses it as
    // unexpected instead of reporting it required.
    let out = run_with_secret_fds(
        &["--validate", "--request", plain.to_str().unwrap()],
        &[("--user-password-fd", 7, b"user-password-value\n")],
    );
    let events = String::from_utf8_lossy(&out.stdout);
    assert!(events.contains("code=user-password-unexpected"), "{events}");
    assert!(!events.contains("kind=user-password"), "{events}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn usage_errors_exit_2() {
    // --allow-uid without --socket.
    for args in [
        vec!["--validate", "--allow-uid", "1000"],
        vec!["--execute", "--request", "r.txt", "--allow-uid", "1000"],
        // Alias conflict, identical fds, fd < 3, single-dash.
        vec!["--execute", "--luks-passphrase-fd", "4", "--secret-fd", "7"],
        vec![
            "--execute",
            "--user-password-fd",
            "7",
            "--luks-passphrase-fd",
            "7",
        ],
        vec!["--execute", "--user-password-fd", "2"],
        vec!["--execute", "--user-password-fd", "-7"],
        vec!["--execute", "--secret-fd", "-1"],
        vec![
            "--execute",
            "--user-password-fd",
            "3",
            "--user-password-fd",
            "5",
        ],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_crabby-installer-helper"))
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("usage:"), "{args:?}: {stderr}");
    }
}

/// dup2 without a libc crate, same pattern as the helper's
/// getsockopt.
fn libc_dup2(oldfd: i32, newfd: i32) -> i32 {
    extern "C" {
        fn dup2(oldfd: i32, newfd: i32) -> i32;
    }
    unsafe { dup2(oldfd, newfd) }
}
