//! Gate-1 helper peer/secret end-to-end: spawn the real
//! `crabby-installer-helper` binary, connect to its socket
//! as this test process, and prove SO_PEERCRED policy runs
//! before the request is read; prove the secret-fd plumbing
//! refuses execution without a LUKS secret and accepts one
//! supplied on an inherited fd (never via the request).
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

#[test]
fn execute_without_luks_secret_refuses_and_with_secret_fd_proceeds() {
    let dir = temp_dir("secret");
    let req = dir.join("request.txt");
    std::fs::write(&req, sealed_request(true)).unwrap();

    // No secret fd: execution refuses secret-missing.
    let out = Command::new(env!("CARGO_BIN_EXE_crabby-installer-helper"))
        .args(["--execute", "--request", req.to_str().unwrap()])
        .output()
        .unwrap();
    let events = String::from_utf8_lossy(&out.stdout);
    assert!(events.contains("code=secret-missing"), "{events}");
    assert_eq!(out.status.code(), Some(1));

    // Secret on an inherited fd (a pipe dup'd to fd 7 in the
    // child via a shell-free pre_exec): secret-missing gone,
    // the secret bytes appear nowhere in events or stderr.
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let (secret_r, mut secret_w) = std::io::pipe().unwrap();
    let secret_r_fd = secret_r.as_raw_fd();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_crabby-installer-helper"));
    cmd.args([
        "--execute",
        "--request",
        req.to_str().unwrap(),
        "--secret-fd",
        "7",
    ])
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(move || {
            if libc_dup2(secret_r_fd, 7) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn().unwrap();
    drop(secret_r);
    secret_w
        .write_all(b"correct horse battery staple\n")
        .unwrap();
    drop(secret_w);
    let out = child.wait_with_output().unwrap();
    let events = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!events.contains("secret-missing"), "{events}");
    assert!(!events.contains("correct horse"), "{events}");
    assert!(!stderr.contains("correct horse"), "{stderr}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// dup2 without a libc crate, same pattern as the helper's
/// getsockopt.
fn libc_dup2(oldfd: i32, newfd: i32) -> i32 {
    extern "C" {
        fn dup2(oldfd: i32, newfd: i32) -> i32;
    }
    unsafe { dup2(oldfd, newfd) }
}
