//! Privileged installer helper binary (gate 1).
//!
//! One request per invocation: a sealed manifest plus the
//! user's typed device confirmation and approved digest,
//! arriving over a Unix socket (`--socket`, the IPC surface
//! the GUI uses under polkit authorisation
//! `org.crabbyfiles.installer.execute`), a request file, or
//! stdin. The helper re-validates everything itself
//! (`crabby_installer::helper`), streams structured progress
//! events, and appends an audit record.
//!
//! Destructive execution is still refused: gates 3 (QEMU) and
//! 5 (real hardware) are unmet and this is a prototype build,
//! so `--execute` validates, then enumerates the remaining
//! gates and writes nothing. No disk is opened by this binary.

use crabby_installer::helper::{
    append_audit_log, audit_line, event_line, execution_gate_refusals, install_secrets_refusals,
    parse_manifest, parse_request, peer_policy_refusal, refuse_symlinked_dir_components,
    secret_requirements, validate_binding, validate_request, InstallSecrets, ParsedManifest,
    PeerCred, Secret, MAX_REQUEST_BYTES, MAX_SECRET_BYTES,
};
use crabby_installer::helper_exec::{
    execute_sandbox, execute_sandbox_journaled, execute_sandbox_resume,
};
use crabby_installer::journal_placement::{
    canonical_journal_path, prepare_journal_parent, JournalSource,
};
use crabby_installer::manifest::Refusal;
use crabby_installer::probe::probe_live_system;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: crabby-installer-helper (--validate | --execute | \
                     --execute-sandbox <image> --target-root <dir> \
                     [--journal <path> | --journal-state-dir <dir>] [--resume]) \
                     [--request <file> | --socket <path>] [--audit-log <path>] \
                     [--allow-uid <uid>] [--user-password-fd <fd>] \
                     [--luks-passphrase-fd <fd> | --secret-fd <fd>]\n\
                     One sealed-manifest request per invocation. --validate proves the\n\
                     plan against the helper's own probe; --execute additionally\n\
                     enumerates the execution gates that still refuse (no disk written).\n\
                     --journal-state-dir <dir> is only valid with --execute-sandbox,\n\
                     conflicts with --journal, and places the journal at the canonical\n\
                     <dir>/install-journal.txt (canonical state dir:\n\
                     /var/lib/crabby-installer). The journal parent is prepared\n\
                     (created 0700, a symlinked parent refused) before a journaled\n\
                     run executes anything.\n\
                     --resume is only valid with --execute-sandbox and --journal <path>\n\
                     or --journal-state-dir <dir>, and resumes an interrupted\n\
                     journaled sandbox run instead of starting a fresh one.\n\
                     Socket peers are checked against --allow-uid (or PKEXEC_UID under\n\
                     polkit) before the request is read; --allow-uid is only valid\n\
                     with --socket. Two secrets, each on its own inherited fd read\n\
                     to EOF after the request (user password first, then LUKS):\n\
                     the user password, always required at execute, on\n\
                     --user-password-fd; the LUKS passphrase, required at execute\n\
                     iff the plan encrypts, on --luks-passphrase-fd (legacy alias\n\
                     --secret-fd, mutually exclusive with it). Secrets never travel\n\
                     in the request itself, and validation takes neither: it\n\
                     reports secret_required kind=user-password|luks-passphrase\n\
                     for what execute will need.";

#[derive(Debug, PartialEq, Eq)]
enum Mode {
    Validate,
    Execute,
    ExecuteSandbox,
}

#[derive(Debug)]
struct Args {
    mode: Mode,
    request: Option<PathBuf>,
    socket: Option<PathBuf>,
    audit_log: Option<PathBuf>,
    allow_uid: Option<u32>,
    user_password_fd: Option<i32>,
    luks_passphrase_fd: Option<i32>,
    sandbox_image: Option<PathBuf>,
    target_root: Option<PathBuf>,
    journal: Option<PathBuf>,
    /// Raw `--journal-state-dir` value when the journal path
    /// above was resolved canonically from it; `None` for an
    /// explicit `--journal` (or no journal).
    journal_state_dir: Option<PathBuf>,
    resume: bool,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut mode: Option<Mode> = None;
    let mut request: Option<PathBuf> = None;
    let mut socket: Option<PathBuf> = None;
    let mut audit_log: Option<PathBuf> = None;
    let mut allow_uid: Option<u32> = None;
    let mut user_password_fd: Option<i32> = None;
    let mut luks_passphrase_fd: Option<i32> = None;
    // Which spelling supplied the LUKS fd, so the legacy
    // --secret-fd alias and --luks-passphrase-fd refuse
    // together (and each refuses twice) instead of one
    // silently winning.
    let mut luks_fd_flag: Option<&'static str> = None;
    let mut sandbox_image: Option<PathBuf> = None;
    let mut target_root: Option<PathBuf> = None;
    let mut journal: Option<PathBuf> = None;
    let mut journal_state_dir: Option<PathBuf> = None;
    let mut resume = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut take_value = |slot: &mut Option<PathBuf>, name: &str| -> Result<(), String> {
            if slot.is_some() {
                return Err(format!("{name} given twice"));
            }
            i += 1;
            let value = args.get(i).ok_or_else(|| format!("{name} needs a value"))?;
            if value.is_empty() {
                return Err(format!("{name} value is empty"));
            }
            if value.starts_with("--") {
                return Err(format!("{name} value {value:?} looks like a flag"));
            }
            *slot = Some(PathBuf::from(value));
            Ok(())
        };
        match arg.as_str() {
            "--validate" | "--execute" | "--execute-sandbox" => {
                if mode.is_some() {
                    return Err("exactly one of --validate/--execute/--execute-sandbox".into());
                }
                mode = Some(match arg.as_str() {
                    "--validate" => Mode::Validate,
                    "--execute" => Mode::Execute,
                    _ => Mode::ExecuteSandbox,
                });
                if arg == "--execute-sandbox" {
                    take_value(&mut sandbox_image, "--execute-sandbox")?;
                }
            }
            "--target-root" => take_value(&mut target_root, "--target-root")?,
            "--journal" => take_value(&mut journal, "--journal")?,
            "--journal-state-dir" => take_value(&mut journal_state_dir, "--journal-state-dir")?,
            "--resume" => {
                if resume {
                    return Err("--resume given twice".into());
                }
                resume = true;
            }
            "--request" => take_value(&mut request, "--request")?,
            "--socket" => take_value(&mut socket, "--socket")?,
            "--audit-log" => take_value(&mut audit_log, "--audit-log")?,
            "--allow-uid" | "--user-password-fd" | "--luks-passphrase-fd" | "--secret-fd" => {
                let name = arg.clone();
                i += 1;
                let value = args.get(i).ok_or_else(|| format!("{name} needs a value"))?;
                // Digits only: a single-dash value ("-1",
                // "-7"), a leading '+', or any flag-shaped
                // value is a usage error, never a number
                // that happens to parse.
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(format!(
                        "{name} {value:?} is not a {}",
                        if name == "--allow-uid" {
                            "uid"
                        } else {
                            "file descriptor"
                        }
                    ));
                }
                if name == "--allow-uid" {
                    if allow_uid.is_some() {
                        return Err("--allow-uid given twice".into());
                    }
                    allow_uid = Some(
                        value
                            .parse::<u32>()
                            .map_err(|_| format!("--allow-uid {value:?} is not a uid"))?,
                    );
                } else {
                    let fd = value
                        .parse::<i32>()
                        .map_err(|_| format!("{name} {value:?} is not a file descriptor"))?;
                    if fd < 3 {
                        return Err(format!("{name} must be an inherited fd >= 3"));
                    }
                    if name == "--user-password-fd" {
                        if user_password_fd.is_some() {
                            return Err("--user-password-fd given twice".into());
                        }
                        user_password_fd = Some(fd);
                    } else {
                        // --secret-fd is the legacy alias for
                        // the LUKS passphrase fd only; the two
                        // spellings are mutually exclusive.
                        match luks_fd_flag {
                            Some(prev) if prev == name => {
                                return Err(format!("{name} given twice"));
                            }
                            Some(_) => {
                                return Err("--luks-passphrase-fd and --secret-fd are mutually \
                                     exclusive (same LUKS passphrase fd)"
                                    .into());
                            }
                            None => {}
                        }
                        luks_fd_flag = Some(if name == "--secret-fd" {
                            "--secret-fd"
                        } else {
                            "--luks-passphrase-fd"
                        });
                        luks_passphrase_fd = Some(fd);
                    }
                }
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
        i += 1;
    }
    if request.is_some() && socket.is_some() {
        return Err("--request and --socket are mutually exclusive".into());
    }
    if allow_uid.is_some() && socket.is_none() {
        return Err("--allow-uid is only valid with --socket".into());
    }
    if user_password_fd.is_some() && user_password_fd == luks_passphrase_fd {
        return Err("--user-password-fd and the LUKS passphrase fd must be different fds".into());
    }
    let mode = mode.ok_or("exactly one of --validate/--execute/--execute-sandbox is required")?;
    if mode == Mode::ExecuteSandbox && target_root.is_none() {
        return Err("--execute-sandbox requires --target-root <dir>".into());
    }
    if mode != Mode::ExecuteSandbox && target_root.is_some() {
        return Err("--target-root is only valid with --execute-sandbox".into());
    }
    if journal.is_some() && journal_state_dir.is_some() {
        return Err("--journal and --journal-state-dir are mutually exclusive".into());
    }
    if mode != Mode::ExecuteSandbox && journal.is_some() {
        return Err("--journal is only valid with --execute-sandbox".into());
    }
    if mode != Mode::ExecuteSandbox && journal_state_dir.is_some() {
        return Err("--journal-state-dir is only valid with --execute-sandbox".into());
    }
    if resume && mode != Mode::ExecuteSandbox {
        return Err("--resume is only valid with --execute-sandbox".into());
    }
    if resume && journal.is_none() && journal_state_dir.is_none() {
        return Err("--resume requires --journal <path> or --journal-state-dir <dir>".into());
    }
    // Resolve the canonical journal path now so a relative
    // or empty state dir is a usage error (rc2) before any
    // request is read, exactly like the other parser refusals.
    let journal = match &journal_state_dir {
        Some(dir) => {
            let dir = dir
                .to_str()
                .ok_or("--journal-state-dir is not valid UTF-8")?;
            Some(
                canonical_journal_path(Some(dir))
                    .map_err(|e| format!("--journal-state-dir {dir:?}: {e}"))?,
            )
        }
        None => journal,
    };
    Ok(Args {
        mode,
        request,
        socket,
        audit_log,
        allow_uid,
        user_password_fd,
        luks_passphrase_fd,
        sandbox_image,
        target_root,
        journal,
        journal_state_dir,
        resume,
    })
}

fn utf8_args<I: Iterator<Item = std::ffi::OsString>>(args: I) -> Result<Vec<String>, String> {
    args.map(|a| {
        a.into_string()
            .map_err(|_| "argument is not valid UTF-8".to_string())
    })
    .collect()
}

/// `--request <file>`: the named file itself, never a
/// symlink target, fifo, or device. The privileged helper
/// must not block on a planted fifo or read a swapped-in
/// link; stdin/socket request paths are unaffected.
fn read_request_file(path: &std::path::Path) -> Result<String, String> {
    let file = crabby_installer::open_nofollow_regular_file(path)
        .map_err(|e| format!("request file {}: {e}", path.display()))?;
    read_bounded(file)
}

fn read_bounded<R: Read>(reader: R) -> Result<String, String> {
    let mut buf = Vec::new();
    reader
        .take(MAX_REQUEST_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("reading request: {e}"))?;
    if buf.len() > MAX_REQUEST_BYTES {
        return Err(format!(
            "request exceeds {MAX_REQUEST_BYTES} bytes; refusing whole"
        ));
    }
    String::from_utf8(buf).map_err(|_| "request is not valid UTF-8".to_string())
}

/// One accepted socket session. The peer's kernel-reported
/// credentials (SO_PEERCRED) are captured at accept time and
/// checked against the allow policy before a single request
/// byte is read; the socket is 0600 in a plain-directory
/// parent, an existing path is never replaced, reads are
/// bounded and timed, and the socket file is removed when
/// the session responds.
#[cfg(unix)]
struct SocketSession {
    stream: std::os::unix::net::UnixStream,
    listener: std::os::unix::net::UnixListener,
    path: PathBuf,
    peer: PeerCred,
}

#[cfg(unix)]
fn accept_one_socket(path: &std::path::Path) -> Result<SocketSession, String> {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    refuse_symlinked_dir_components(path)?;
    if std::fs::symlink_metadata(path).is_ok() {
        return Err(format!(
            "socket path {} already exists; refusing to replace it",
            path.display()
        ));
    }
    let listener =
        UnixListener::bind(path).map_err(|e| format!("binding socket {}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("socket {} permissions: {e}", path.display()))?;
    let (stream, _) = listener
        .accept()
        .map_err(|e| format!("accepting request: {e}"))?;
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .map_err(|e| format!("socket timeout: {e}"))?;
    let peer = peer_cred(&stream)?;
    Ok(SocketSession {
        stream,
        listener,
        path: path.to_path_buf(),
        peer,
    })
}

/// SO_PEERCRED (Linux/Android). std's `peer_cred` is still
/// unstable, so this is the same direct-libc pattern the
/// core crate uses for openat: no new dependency, kernel
/// fills the struct at connect time. Platforms without it
/// fail closed: no peer check, no socket mode.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn peer_cred(stream: &std::os::unix::net::UnixStream) -> Result<PeerCred, String> {
    use std::os::fd::AsRawFd;
    #[repr(C)]
    #[derive(Default)]
    struct UCred {
        pid: i32,
        uid: u32,
        gid: u32,
    }
    extern "C" {
        fn getsockopt(
            fd: i32,
            level: i32,
            optname: i32,
            optval: *mut std::ffi::c_void,
            optlen: *mut u32,
        ) -> i32;
    }
    const SOL_SOCKET: i32 = 1;
    const SO_PEERCRED: i32 = 17;
    let mut cred = UCred::default();
    let mut len = std::mem::size_of::<UCred>() as u32;
    // SAFETY: cred/len are valid out-params for the call;
    // the fd is the accepted stream's own descriptor.
    let rc = unsafe {
        getsockopt(
            stream.as_raw_fd(),
            SOL_SOCKET,
            SO_PEERCRED,
            &mut cred as *mut UCred as *mut std::ffi::c_void,
            &mut len,
        )
    };
    if rc != 0 || len as usize != std::mem::size_of::<UCred>() {
        return Err(format!(
            "reading peer credentials: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(PeerCred {
        pid: (cred.pid > 0).then_some(cred.pid),
        uid: cred.uid,
        gid: cred.gid,
    })
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
fn peer_cred(_stream: &std::os::unix::net::UnixStream) -> Result<PeerCred, String> {
    Err("peer credentials (SO_PEERCRED) unavailable on this platform; refusing socket mode".into())
}

#[cfg(unix)]
impl SocketSession {
    fn read_request(&mut self) -> Result<String, String> {
        read_bounded(self.stream.try_clone().map_err(|e| e.to_string())?)
    }

    fn respond(mut self, events: &str) {
        use std::io::Write;
        let _ = self.stream.write_all(events.as_bytes());
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        drop(self.listener);
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(not(unix))]
struct SocketSession {
    peer: PeerCred,
}

#[cfg(not(unix))]
fn accept_one_socket(_path: &std::path::Path) -> Result<SocketSession, String> {
    Err("--socket requires a Unix platform".into())
}

#[cfg(not(unix))]
impl SocketSession {
    fn read_request(&mut self) -> Result<String, String> {
        Err("--socket requires a Unix platform".into())
    }

    fn respond(self, _events: &str) {}
}

/// Read one secret from its inherited fd, bounded, after
/// the request has been received (the GUI writes the
/// request, then the user password, then the LUKS
/// passphrase, closing each pipe). The fd is duplicated so
/// the caller's descriptor table is left as found; the
/// bytes are validated by `Secret::from_bytes` and never
/// logged. `flag` names the fd in errors only.
#[cfg(unix)]
fn read_secret_fd(fd: i32, flag: &str) -> Result<Secret, String> {
    use std::os::fd::BorrowedFd;
    // SAFETY: fd comes from a secret-fd flag, an inherited
    // descriptor the launcher created for this invocation;
    // it is only borrowed long enough to duplicate it.
    let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
    let owned = borrowed
        .try_clone_to_owned()
        .map_err(|e| format!("{flag} fd {fd}: {e}"))?;
    let mut buf = Vec::new();
    std::fs::File::from(owned)
        .take(MAX_SECRET_BYTES as u64 + 3)
        .read_to_end(&mut buf)
        .map_err(|e| format!("reading {flag} fd: {e}"))?;
    Secret::from_bytes(buf)
}

#[cfg(not(unix))]
fn read_secret_fd(_fd: i32, flag: &str) -> Result<Secret, String> {
    Err(format!("{flag} requires a Unix platform"))
}

fn helper_uid() -> Option<u32> {
    // Effective uid from /proc/self/status (Linux); the audit
    // log records who the helper ran as. Absent elsewhere.
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("Uid:"))?;
    line.split_whitespace().nth(2)?.parse().ok()
}

fn write_audit(
    args: &Args,
    peer: Option<&PeerCred>,
    manifest: Option<&ParsedManifest>,
    verdict: &str,
    refusals: &[Refusal],
) -> Result<(), String> {
    if let Some(log) = &args.audit_log {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs().to_string())
            .unwrap_or_else(|_| "-".into());
        let line = audit_line(&ts, helper_uid(), peer, manifest, verdict, refusals);
        append_audit_log(log, &line)?;
    }
    Ok(())
}

/// The uid whose socket peer is authorised: explicit
/// `--allow-uid`, else `PKEXEC_UID` from the helper's own
/// environment (set by pkexec when polkit launched us; the
/// peer cannot forge our environment).
fn effective_allow_uid(args: &Args) -> Option<u32> {
    args.allow_uid.or_else(|| {
        std::env::var("PKEXEC_UID")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
    })
}

/// Fresh machine-id from the OS entropy source, bounded
/// read. No fallback invention: without entropy the sandbox
/// execution refuses.
fn draw_machine_id() -> Result<String, String> {
    let mut buf = [0u8; 16];
    let mut file = std::fs::File::open("/dev/urandom")
        .map_err(|e| format!("entropy source /dev/urandom: {e}"))?;
    file.read_exact(&mut buf)
        .map_err(|e| format!("entropy source /dev/urandom: {e}"))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

fn run(args: Args) -> (String, u8) {
    let mut events = String::new();
    let mut session: Option<SocketSession> = None;
    let mut peer: Option<PeerCred> = None;
    let request_text: String = if let Some(socket) = &args.socket {
        match accept_one_socket(socket) {
            Ok(mut sess) => {
                peer = Some(sess.peer);
                // Peer check before a single request byte is
                // read: an unauthorised peer learns nothing
                // and its request is never parsed.
                if let Some(r) =
                    peer_policy_refusal(&sess.peer, helper_uid(), effective_allow_uid(&args))
                {
                    events.push_str(&event_line("refused", &[("code", r.code)]));
                    events.push_str(&event_line("finished", &[("verdict", "refused")]));
                    eprintln!("refused [{}] {}", r.code, r.message);
                    if let Err(e) = write_audit(&args, peer.as_ref(), None, "refused", &[r]) {
                        eprintln!("crabby-installer-helper: {e}");
                    }
                    sess.respond(&events);
                    return (events, 1);
                }
                match sess.read_request() {
                    Ok(text) => {
                        session = Some(sess);
                        text
                    }
                    Err(e) => {
                        events.push_str(&event_line("refused", &[("code", "socket")]));
                        eprintln!("crabby-installer-helper: {e}");
                        sess.respond(&events);
                        return (events, 1);
                    }
                }
            }
            Err(e) => {
                events.push_str(&event_line("refused", &[("code", "socket")]));
                eprintln!("crabby-installer-helper: {e}");
                return (events, 1);
            }
        }
    } else if let Some(file) = &args.request {
        match read_request_file(file) {
            Ok(text) => text,
            Err(e) => {
                events.push_str(&event_line("refused", &[("code", "request-read")]));
                eprintln!("crabby-installer-helper: {e}");
                return (events, 1);
            }
        }
    } else {
        match read_bounded(std::io::stdin()) {
            Ok(text) => text,
            Err(e) => {
                events.push_str(&event_line("refused", &[("code", "request-read")]));
                eprintln!("crabby-installer-helper: {e}");
                return (events, 1);
            }
        }
    };
    events.push_str(&event_line("request_received", &[]));

    // Secrets next, before parsing, in protocol order:
    // request, then user password, then LUKS passphrase. The
    // GUI writes in that order and closes each pipe, so it
    // never blocks on a full pipe while we decide. Shape
    // errors refuse per secret; the bytes are held only in
    // the redacted InstallSecrets wrapper.
    let mut refusals: Vec<Refusal> = Vec::new();
    let mut secrets = InstallSecrets::none();
    for (fd, flag, label, slot) in [
        (
            args.user_password_fd,
            "--user-password-fd",
            "user password",
            &mut secrets.user_password,
        ),
        (
            args.luks_passphrase_fd,
            "--luks-passphrase-fd",
            "LUKS passphrase",
            &mut secrets.luks_passphrase,
        ),
    ] {
        if let Some(fd) = fd {
            match read_secret_fd(fd, flag) {
                Ok(secret) => *slot = Some(secret),
                Err(e) => refusals.push(Refusal {
                    code: "secret-invalid",
                    message: format!("{label}: {e}"),
                }),
            }
        }
    }

    let mut manifest: Option<ParsedManifest> = None;
    match parse_request(&request_text) {
        Err(rs) => refusals.extend(rs),
        Ok(req) => match parse_manifest(&req.manifest_text) {
            Err(rs) => refusals.extend(rs),
            Ok(parsed) => {
                if args.mode == Mode::ExecuteSandbox {
                    // The sandbox image is not the probed
                    // disk: envelope binding still applies,
                    // probe identity does not (and is not
                    // claimed).
                    refusals.extend(validate_binding(&req, &parsed));
                } else {
                    // The helper re-probes itself; GUI probe
                    // data is display data, not evidence.
                    let probed = probe_live_system();
                    refusals.extend(validate_request(&req, &parsed, &probed.disks));
                }
                // Two-secret gate: execute and execute-sandbox
                // take exactly the required set (user password
                // always, LUKS iff encrypting); validation
                // takes neither and instead reports what
                // execute will require, per secret not
                // supplied.
                let executing = matches!(args.mode, Mode::Execute | Mode::ExecuteSandbox);
                refusals.extend(install_secrets_refusals(&parsed, &secrets, executing));
                if !executing {
                    let required = secret_requirements(&parsed);
                    let supplied = secrets.presence();
                    if required.user_password && !supplied.user_password {
                        events
                            .push_str(&event_line("secret_required", &[("kind", "user-password")]));
                    }
                    if required.luks_passphrase && !supplied.luks_passphrase {
                        events.push_str(&event_line(
                            "secret_required",
                            &[("kind", "luks-passphrase")],
                        ));
                    }
                }
                manifest = Some(parsed);
            }
        },
    }
    // The user password's one consumer is the sandbox
    // executor below, which hashes it (SHA-512-crypt) into
    // the target shadow entry; both secrets are cleared
    // immediately after that block, whatever the outcome.
    // Real execution is still gate-refused and the LUKS
    // passphrase has no cryptsetup consumer yet, so in
    // every other mode they are cleared unused. Neither is
    // ever stored or logged.

    let validated = refusals.is_empty();
    if validated {
        let m = manifest.as_ref().expect("validated implies parsed");
        events.push_str(&event_line(
            "validated",
            &[("digest", &m.digest_hex), ("target", &m.disk_device)],
        ));
        if args.mode == Mode::Execute {
            refusals.extend(execution_gate_refusals());
        }
        if args.mode == Mode::ExecuteSandbox {
            // Validation already enforced the two-secret
            // presence rules, so the user password is here;
            // refuse rather than execute without it if that
            // invariant is ever broken. The executor hashes
            // it into the target shadow entry; only the hash
            // reaches the tree.
            match (draw_machine_id(), secrets.user_password.as_ref()) {
                (Ok(machine_id), Some(user_password)) => {
                    let image = args.sandbox_image.as_ref().expect("sandbox image parsed");
                    let root = args.target_root.as_ref().expect("target root parsed");
                    let outcome = match &args.journal {
                        Some(journal) => {
                            let path = journal.display().to_string();
                            let mut fields: Vec<(&str, &str)> = vec![("path", &path)];
                            if args.journal_state_dir.is_some() {
                                fields.push(("source", JournalSource::Canonical.as_str()));
                            }
                            if args.resume {
                                fields.push(("resume", "true"));
                            }
                            events.push_str(&event_line("journal", &fields));
                            // Prepare the journal parent
                            // (guarded 0700 creation, symlinked
                            // parent refused) before executing
                            // anything: a journal that cannot
                            // be placed safely must not leave a
                            // half-recorded run behind.
                            match prepare_journal_parent(journal) {
                                Err(e) => Err(vec![Refusal {
                                    code: "journal-parent",
                                    message: e,
                                }]),
                                Ok(()) if args.resume => execute_sandbox_resume(
                                    m,
                                    image,
                                    root,
                                    &machine_id,
                                    user_password,
                                    journal,
                                ),
                                Ok(()) => execute_sandbox_journaled(
                                    m,
                                    image,
                                    root,
                                    &machine_id,
                                    user_password,
                                    journal,
                                ),
                            }
                        }
                        None => execute_sandbox(m, image, root, &machine_id, user_password),
                    };
                    match outcome {
                        Ok(outcome) => {
                            for event in &outcome.events {
                                events.push_str(event);
                            }
                        }
                        Err(rs) => refusals.extend(rs),
                    }
                }
                (Err(e), _) => refusals.push(Refusal {
                    code: "machine-id-entropy",
                    message: e,
                }),
                (Ok(_), None) => refusals.push(Refusal {
                    code: "user-password-missing",
                    message: "execution requires the user password on \
                              --user-password-fd; it is never in the plan"
                        .into(),
                }),
            }
        }
    }
    // Both secrets are cleared (overwritten) as soon as
    // their one possible consumer above has run, whatever
    // the outcome, and dropped before events/audit finish.
    secrets.clear();
    drop(secrets);
    for r in &refusals {
        events.push_str(&event_line("refused", &[("code", r.code)]));
        eprintln!("refused [{}] {}", r.code, r.message);
    }
    let verdict = if !refusals.is_empty() {
        "refused"
    } else if args.mode == Mode::ExecuteSandbox {
        "sandbox-executed"
    } else {
        "validated"
    };
    events.push_str(&event_line("finished", &[("verdict", verdict)]));

    let audit_result = write_audit(&args, peer.as_ref(), manifest.as_ref(), verdict, &refusals);
    if let Some(sess) = session {
        sess.respond(&events);
    }
    if let Err(e) = audit_result {
        eprintln!("crabby-installer-helper: {e}");
        return (events, 1);
    }
    (events, if refusals.is_empty() { 0 } else { 1 })
}

fn main() -> ExitCode {
    let raw = match utf8_args(std::env::args_os().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-installer-helper: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if raw.iter().any(|a| a == "--help" || a == "-h") {
        if raw.len() == 1 {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        eprintln!("crabby-installer-helper: --help takes no other arguments\n{USAGE}");
        return ExitCode::from(2);
    }
    match parse_args(&raw) {
        Ok(args) => {
            let (events, code) = run(args);
            print!("{events}");
            ExitCode::from(code)
        }
        Err(e) => {
            eprintln!("crabby-installer-helper: {e}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn strict_args() {
        assert!(parse_args(&args(&["--validate"])).is_ok());
        assert!(parse_args(&args(&["--execute", "--socket", "/run/x.sock"])).is_ok());
        assert!(parse_args(&args(&[])).is_err());
        assert!(parse_args(&args(&["--validate", "--execute"])).is_err());
        assert!(parse_args(&args(&["--validate", "--validate"])).is_err());
        assert!(parse_args(&args(&["--validate", "--bogus"])).is_err());
        assert!(parse_args(&args(&["--validate", "extra"])).is_err());
        assert!(parse_args(&args(&["--validate", "--request"])).is_err());
        assert!(parse_args(&args(&["--validate", "--request", "--execute"])).is_err());
        assert!(parse_args(&args(&["--validate", "--request", "a", "--request", "b"])).is_err());
        assert!(parse_args(&args(&["--validate", "--request", "a", "--socket", "b"])).is_err());
        let two_secret = parse_args(&args(&[
            "--execute",
            "--socket",
            "/run/x.sock",
            "--allow-uid",
            "1000",
            "--user-password-fd",
            "3",
            "--luks-passphrase-fd",
            "4",
        ]))
        .unwrap();
        assert_eq!(two_secret.allow_uid, Some(1000));
        assert_eq!(two_secret.user_password_fd, Some(3));
        assert_eq!(two_secret.luks_passphrase_fd, Some(4));
        // --secret-fd is the LUKS alias, landing in the same slot.
        let alias = parse_args(&args(&[
            "--execute",
            "--user-password-fd",
            "3",
            "--secret-fd",
            "7",
        ]))
        .unwrap();
        assert_eq!(alias.luks_passphrase_fd, Some(7));
        // --allow-uid without --socket is a usage error.
        assert!(parse_args(&args(&["--execute", "--allow-uid", "1000"])).is_err());
        assert!(parse_args(&args(&[
            "--validate",
            "--request",
            "r.txt",
            "--allow-uid",
            "1000"
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute",
            "--socket",
            "/run/x.sock",
            "--allow-uid",
            "root"
        ]))
        .is_err());
        // Single-dash / signed / flag-shaped values refuse.
        for bad in ["-1", "-1000", "+1000", "--socket", ""] {
            assert!(
                parse_args(&args(&[
                    "--execute",
                    "--socket",
                    "/run/x.sock",
                    "--allow-uid",
                    bad
                ]))
                .is_err(),
                "--allow-uid {bad:?}"
            );
            assert!(
                parse_args(&args(&["--execute", "--user-password-fd", bad])).is_err(),
                "--user-password-fd {bad:?}"
            );
            assert!(
                parse_args(&args(&["--execute", "--luks-passphrase-fd", bad])).is_err(),
                "--luks-passphrase-fd {bad:?}"
            );
            assert!(
                parse_args(&args(&["--execute", "--secret-fd", bad])).is_err(),
                "--secret-fd {bad:?}"
            );
        }
        assert!(parse_args(&args(&[
            "--execute",
            "--socket",
            "/run/x.sock",
            "--allow-uid"
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute",
            "--socket",
            "/run/x.sock",
            "--allow-uid",
            "1",
            "--allow-uid",
            "2"
        ]))
        .is_err());
        // fd < 3, non-numeric, duplicates, alias conflict and
        // identical fds all refuse, for every spelling.
        for flag in ["--user-password-fd", "--luks-passphrase-fd", "--secret-fd"] {
            for bad in ["0", "1", "2", "x"] {
                assert!(
                    parse_args(&args(&["--execute", flag, bad])).is_err(),
                    "{flag} {bad}"
                );
            }
            assert!(
                parse_args(&args(&["--execute", flag, "7", flag, "8"])).is_err(),
                "{flag} twice"
            );
            assert!(
                parse_args(&args(&["--execute", flag])).is_err(),
                "{flag} bare"
            );
        }
        assert!(parse_args(&args(&[
            "--execute",
            "--luks-passphrase-fd",
            "4",
            "--secret-fd",
            "7"
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute",
            "--secret-fd",
            "7",
            "--luks-passphrase-fd",
            "4"
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute",
            "--user-password-fd",
            "3",
            "--luks-passphrase-fd",
            "3"
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute",
            "--user-password-fd",
            "7",
            "--secret-fd",
            "7"
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target"
        ]))
        .is_ok());
        assert!(parse_args(&args(&["--execute-sandbox", "disk.img"])).is_err());
        let journaled = parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--journal",
            "install.journal",
        ]))
        .unwrap();
        assert_eq!(
            journaled.journal.as_deref(),
            Some(std::path::Path::new("install.journal"))
        );
        assert!(parse_args(&args(&["--validate", "--journal", "j"])).is_err());
        assert!(parse_args(&args(&["--execute", "--journal", "j"])).is_err());
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--journal",
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--journal",
            "a",
            "--journal",
            "b",
        ]))
        .is_err());
        let resumed = parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--journal",
            "install.journal",
            "--resume",
        ]))
        .unwrap();
        assert!(resumed.resume);
        assert_eq!(
            resumed.journal.as_deref(),
            Some(std::path::Path::new("install.journal"))
        );
        // --resume may precede --journal; order does not matter.
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--resume",
            "--journal",
            "install.journal",
        ]))
        .is_ok());
        assert!(!journaled.resume);
        assert!(journaled.journal_state_dir.is_none());
        // --journal-state-dir resolves the canonical journal
        // path inside the named state dir.
        let canonical = parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--journal-state-dir",
            "/var/lib/crabby-installer",
        ]))
        .unwrap();
        assert_eq!(
            canonical.journal.as_deref(),
            Some(std::path::Path::new(
                "/var/lib/crabby-installer/install-journal.txt"
            ))
        );
        assert_eq!(
            canonical.journal_state_dir.as_deref(),
            Some(std::path::Path::new("/var/lib/crabby-installer"))
        );
        assert!(!canonical.resume);
        // --resume is allowed with --journal-state-dir, in
        // either order.
        let canonical_resumed = parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--resume",
            "--journal-state-dir",
            "/var/lib/crabby-installer",
        ]))
        .unwrap();
        assert!(canonical_resumed.resume);
        assert_eq!(
            canonical_resumed.journal.as_deref(),
            Some(std::path::Path::new(
                "/var/lib/crabby-installer/install-journal.txt"
            ))
        );
        // --journal-state-dir is sandbox-only and conflicts
        // with --journal, whichever order they arrive in.
        assert!(parse_args(&args(&[
            "--validate",
            "--journal-state-dir",
            "/var/lib/crabby-installer",
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute",
            "--journal-state-dir",
            "/var/lib/crabby-installer",
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--journal",
            "install.journal",
            "--journal-state-dir",
            "/var/lib/crabby-installer",
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--journal-state-dir",
            "/var/lib/crabby-installer",
            "--journal",
            "install.journal",
        ]))
        .is_err());
        // Missing, repeated, empty, flag-shaped and relative
        // state-dir values are usage errors, like --journal.
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--journal-state-dir",
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--journal-state-dir",
            "/var/lib/crabby-installer",
            "--journal-state-dir",
            "/var/lib/other",
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--journal-state-dir",
            "",
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--journal",
            "",
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--journal-state-dir",
            "--resume",
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--journal-state-dir",
            "relative/state",
        ]))
        .is_err());
        // --resume without --journal is a usage error.
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--resume",
        ]))
        .is_err());
        // Repeated --resume is a usage error.
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "disk.img",
            "--target-root",
            "target",
            "--journal",
            "install.journal",
            "--resume",
            "--resume",
        ]))
        .is_err());
        // --resume with --validate/--execute is a usage error,
        // with or without --journal.
        assert!(parse_args(&args(&["--validate", "--resume"])).is_err());
        assert!(parse_args(&args(&["--execute", "--resume"])).is_err());
        assert!(parse_args(&args(&["--validate", "--journal", "j", "--resume"])).is_err());
        assert!(parse_args(&args(&["--execute", "--journal", "j", "--resume"])).is_err());
        assert!(parse_args(&args(&["--validate", "--target-root", "target"])).is_err());
        assert!(parse_args(&args(&[
            "--execute-sandbox",
            "a.img",
            "--execute-sandbox",
            "b.img",
            "--target-root",
            "t"
        ]))
        .is_err());
    }

    #[test]
    fn request_file_refuses_symlink_and_fifo() {
        let dir =
            std::env::temp_dir().join(format!("crabby-helper-request-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.join("request.txt");
        std::fs::write(&real, "hello\n").unwrap();
        assert_eq!(read_request_file(&real).unwrap(), "hello\n");
        #[cfg(unix)]
        {
            let link = dir.join("link.txt");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert!(read_request_file(&link).is_err());
            let fifo = dir.join("fifo");
            assert!(std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success());
            // Must refuse promptly, never block on open.
            assert!(read_request_file(&fifo).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
