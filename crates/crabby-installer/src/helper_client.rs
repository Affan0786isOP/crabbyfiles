//! GUI-side privileged-helper invocation (gate 1 client).
//!
//! The helper (`helper.rs` + `crabby-installer-helper`) trusts
//! nothing from the GUI; this module is the GUI's half of that
//! contract. It preflights the sealed manifest locally
//! (strict parse, envelope binding, secret-presence rules) so
//! a plan that cannot pass never triggers a polkit prompt,
//! then launches the helper — under `pkexec` by default, so
//! polkit action `org.crabbyfiles.installer.execute`
//! (`auth_admin`) authorises it and the helper learns the
//! authorised uid from `PKEXEC_UID` — with a one-shot Unix
//! socket inside a private 0700 directory. The request
//! envelope travels over that socket; a LUKS passphrase, when
//! the plan needs one, travels only on an inherited pipe fd
//! (`--secret-fd 3`), never in argv, the request, events, or
//! logs. The helper's structured event stream is parsed
//! strictly and bounded; the verdict and refusal codes are
//! the outcome the GUI renders. The GUI cannot steer the
//! helper beyond the one sealed request.
//!
//! Honest limit: `--execute` still ends in the helper's gate
//! refusals (gates 3/5 unmet, prototype build); this client
//! changes nothing about that. It exists so the invocation
//! surface is real and tested before the execution backend
//! is allowed to write a disk.

use crate::helper::{
    parse_manifest, render_request, secret_presence_refusal, validate_binding, HelperRequest,
    ParsedManifest, Secret,
};
use crate::manifest::Refusal;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Which helper mode to invoke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperMode {
    Validate,
    Execute,
}

impl HelperMode {
    pub fn flag(self) -> &'static str {
        match self {
            HelperMode::Validate => "--validate",
            HelperMode::Execute => "--execute",
        }
    }
}

/// One helper invocation. `secret` is consumed by the call
/// and dropped (overwritten) afterwards.
pub struct HelperInvocation {
    pub mode: HelperMode,
    /// Absolute path to `crabby-installer-helper`. pkexec
    /// refuses relative program paths, and the GUI must not
    /// let `PATH` choose a privileged binary.
    pub helper_path: PathBuf,
    /// Launch via `pkexec` (polkit). Tests and an already-root
    /// live session may disable it; the helper's peer policy
    /// still applies either way.
    pub use_pkexec: bool,
    pub audit_log: Option<PathBuf>,
    pub secret: Option<Secret>,
    /// Parent for the private socket directory. Defaults to
    /// `$XDG_RUNTIME_DIR`, else the system temp dir.
    pub socket_parent: Option<PathBuf>,
    pub timeout: Duration,
}

impl HelperInvocation {
    pub fn new(mode: HelperMode, helper_path: PathBuf) -> Self {
        HelperInvocation {
            mode,
            helper_path,
            use_pkexec: true,
            audit_log: None,
            secret: None,
            socket_parent: None,
            timeout: Duration::from_secs(120),
        }
    }
}

/// One parsed helper progress event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperEvent {
    pub kind: String,
    pub fields: Vec<(String, String)>,
}

impl HelperEvent {
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// What the helper decided, as reported on its event stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperOutcome {
    pub verdict: String,
    pub refusal_codes: Vec<String>,
    pub events: Vec<HelperEvent>,
    pub exit_code: Option<i32>,
}

impl HelperOutcome {
    pub fn refused(&self) -> bool {
        self.verdict == "refused"
    }
}

/// Client-side preflight: the same strict parse, envelope
/// binding and secret-presence rules the helper applies,
/// checked before any polkit prompt. A refusal here means
/// the helper is never launched.
pub fn preflight(
    request: &HelperRequest,
    mode: HelperMode,
    secret_present: bool,
) -> Result<ParsedManifest, Vec<Refusal>> {
    let manifest = parse_manifest(&request.manifest_text)?;
    let mut refusals = validate_binding(request, &manifest);
    if let Some(r) = secret_presence_refusal(&manifest, secret_present, mode == HelperMode::Execute)
    {
        refusals.push(r);
    }
    if refusals.is_empty() {
        Ok(manifest)
    } else {
        Err(refusals)
    }
}

/// The exact argv the invocation will run (secret material is
/// never part of it; `--secret-fd 3` names the inherited pipe
/// only). Pure, so the GUI can show/log the plan safely.
pub fn plan_argv(inv: &HelperInvocation, socket_path: &Path) -> Vec<String> {
    let mut argv: Vec<String> = Vec::new();
    if inv.use_pkexec {
        argv.push("pkexec".to_string());
    }
    argv.push(inv.helper_path.display().to_string());
    argv.push(inv.mode.flag().to_string());
    argv.push("--socket".to_string());
    argv.push(socket_path.display().to_string());
    if let Some(log) = &inv.audit_log {
        argv.push("--audit-log".to_string());
        argv.push(log.display().to_string());
    }
    if inv.secret.is_some() {
        argv.push("--secret-fd".to_string());
        argv.push("3".to_string());
    }
    argv
}

/// Strict parser for the helper's event stream
/// (`event=<kind> key=value ...`, one per line, values drawn
/// from the helper's sanitised alphabet). Anything else is a
/// protocol error, not something to render.
pub fn parse_events(text: &str) -> Result<Vec<HelperEvent>, String> {
    const MAX_EVENTS: usize = 4096;
    let mut events = Vec::new();
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        if events.len() >= MAX_EVENTS {
            return Err("helper event stream exceeds bound".into());
        }
        let mut parts = line.split(' ');
        let head = parts.next().unwrap_or("");
        let kind = head
            .strip_prefix("event=")
            .filter(|k| {
                !k.is_empty()
                    && k.bytes()
                        .all(|b| b.is_ascii_lowercase() || b == b'_' || b.is_ascii_digit())
            })
            .ok_or_else(|| format!("malformed helper event line {line:?}"))?;
        let mut fields = Vec::new();
        for part in parts {
            let (k, v) = part
                .split_once('=')
                .ok_or_else(|| format!("malformed helper event field {part:?}"))?;
            if k.is_empty()
                || !k
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b == b'_' || b.is_ascii_digit())
                || v.bytes().any(|b| b <= b' ' || b == b'=')
            {
                return Err(format!("malformed helper event field {part:?}"));
            }
            fields.push((k.to_string(), v.to_string()));
        }
        events.push(HelperEvent {
            kind: kind.to_string(),
            fields,
        });
    }
    Ok(events)
}

/// Verdict + refusal codes from a parsed event stream. A
/// stream without a `finished` verdict is a protocol error:
/// the GUI must not guess whether an install ran.
pub fn outcome_from_events(
    events: Vec<HelperEvent>,
    exit_code: Option<i32>,
) -> Result<HelperOutcome, String> {
    let verdict = events
        .iter()
        .rev()
        .find(|e| e.kind == "finished")
        .and_then(|e| e.field("verdict"))
        .ok_or("helper event stream has no finished verdict")?
        .to_string();
    let refusal_codes = events
        .iter()
        .filter(|e| e.kind == "refused")
        .filter_map(|e| e.field("code").map(str::to_string))
        .collect();
    Ok(HelperOutcome {
        verdict,
        refusal_codes,
        events,
        exit_code,
    })
}

/// Where the helper binary lives when the caller does not say:
/// `$CRABBY_INSTALLER_HELPER`, else beside the current
/// executable (suite staging puts it there), else the live
/// image's libexec path.
pub fn default_helper_path() -> PathBuf {
    if let Some(p) = std::env::var_os("CRABBY_INSTALLER_HELPER") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("crabby-installer-helper");
            if sibling.exists() {
                return sibling;
            }
        }
    }
    PathBuf::from("/usr/libexec/crabbyfiles/crabby-installer-helper")
}

/// Run one invocation end to end. Preflight refusals return
/// as `Err` with every refusal code, before anything spawns.
pub fn invoke(request: &HelperRequest, inv: HelperInvocation) -> Result<HelperOutcome, String> {
    if !inv.helper_path.is_absolute() {
        return Err(format!(
            "helper path {} is not absolute; refusing to let PATH choose a privileged binary",
            inv.helper_path.display()
        ));
    }
    preflight(request, inv.mode, inv.secret.is_some()).map_err(|rs| {
        rs.iter()
            .map(|r| format!("[{}] {}", r.code, r.message))
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    #[cfg(unix)]
    {
        unix::invoke(request, inv)
    }
    #[cfg(not(unix))]
    {
        let _ = (request, inv);
        Err("helper invocation requires Unix sockets and polkit".into())
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    const MAX_EVENT_BYTES: u64 = 1_048_576;

    struct PrivateDir(PathBuf);
    impl Drop for PrivateDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn private_socket_dir(parent: &Path) -> Result<PrivateDir, String> {
        // The parent must be a plain directory: a symlinked
        // runtime dir would let someone else plant the socket.
        let meta = std::fs::symlink_metadata(parent)
            .map_err(|e| format!("socket parent {}: {e}", parent.display()))?;
        if !meta.is_dir() {
            return Err(format!(
                "socket parent {} is not a plain directory",
                parent.display()
            ));
        }
        for attempt in 0..64u32 {
            let dir = parent.join(format!("crabby-helper-{}-{attempt}", std::process::id()));
            match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Ok(PrivateDir(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("create {}: {e}", dir.display())),
            }
        }
        Err("could not create a private socket directory".into())
    }

    fn make_pipe() -> Result<(i32, i32), String> {
        let mut fds = [0i32; 2];
        // SAFETY: pipe(2) writes two fds into the array.
        let rc = unsafe { libc_pipe(fds.as_mut_ptr()) };
        if rc != 0 {
            return Err(format!(
                "pipe for secret fd: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok((fds[0], fds[1]))
    }

    extern "C" {
        #[link_name = "pipe"]
        fn libc_pipe(fds: *mut i32) -> i32;
        #[link_name = "dup2"]
        fn libc_dup2(old: i32, new: i32) -> i32;
        #[link_name = "close"]
        fn libc_close(fd: i32) -> i32;
    }

    pub fn invoke(request: &HelperRequest, inv: HelperInvocation) -> Result<HelperOutcome, String> {
        let parent = inv
            .socket_parent
            .clone()
            .or_else(|| std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from))
            .unwrap_or_else(std::env::temp_dir);
        let dir = private_socket_dir(&parent)?;
        let socket_path = dir.0.join("helper.sock");
        if socket_path.as_os_str().as_bytes().len() >= 100 {
            return Err(format!(
                "socket path {} too long for a Unix socket",
                socket_path.display()
            ));
        }
        let argv = plan_argv(&inv, &socket_path);
        let deadline = Instant::now() + inv.timeout;

        let secret_pipe = if inv.secret.is_some() {
            Some(make_pipe()?)
        } else {
            None
        };
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some((read_end, write_end)) = secret_pipe {
            // SAFETY: pre_exec runs in the forked child before
            // exec; only async-signal-safe fd calls are made.
            // The secret read end becomes fd 3 (what
            // --secret-fd names); both pipe originals close so
            // EOF arrives when the parent closes its write end.
            unsafe {
                cmd.pre_exec(move || {
                    if libc_dup2(read_end, 3) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if read_end != 3 {
                        libc_close(read_end);
                    }
                    if write_end != 3 {
                        libc_close(write_end);
                    }
                    Ok(())
                });
            }
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("launch {}: {e}", argv.join(" ")))?;
        let secret_write = secret_pipe.map(|(read_end, write_end)| {
            // SAFETY: parent's copy of the read end; the child
            // owns its dup. Closing ours is required for EOF.
            unsafe { libc_close(read_end) };
            write_end
        });

        let result = exchange(
            &mut child,
            &socket_path,
            request,
            &inv,
            secret_write,
            deadline,
        );
        if let Some(fd) = secret_write {
            // SAFETY: our write end, closed exactly once here
            // (exchange writes the secret before returning).
            unsafe { libc_close(fd) };
        }
        let outcome = result?;
        Ok(outcome)
    }

    fn exchange(
        child: &mut std::process::Child,
        socket_path: &Path,
        request: &HelperRequest,
        inv: &HelperInvocation,
        secret_write: Option<i32>,
        deadline: Instant,
    ) -> Result<HelperOutcome, String> {
        // Wait for the helper to bind its socket (pkexec may
        // sit on an auth prompt first; the deadline covers it).
        let mut stream = loop {
            match UnixStream::connect(socket_path) {
                Ok(s) => break s,
                Err(_) => {
                    if let Some(status) = child
                        .try_wait()
                        .map_err(|e| format!("wait for helper: {e}"))?
                    {
                        let mut err = String::new();
                        if let Some(mut stderr) = child.stderr.take() {
                            let _ = stderr.by_ref().take(8192).read_to_string(&mut err);
                        }
                        return Err(format!(
                            "helper exited ({status}) before accepting: {}",
                            err.trim()
                        ));
                    }
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("timed out waiting for helper socket".into());
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        stream
            .set_read_timeout(Some(remaining.max(Duration::from_millis(1))))
            .map_err(|e| format!("socket timeout: {e}"))?;
        stream
            .write_all(render_request(request).as_bytes())
            .map_err(|e| format!("send request to helper: {e}"))?;
        stream
            .shutdown(std::net::Shutdown::Write)
            .map_err(|e| format!("close request side: {e}"))?;
        // Secret next, mirroring the helper's read order. It
        // fits the pipe buffer, so this cannot block on the
        // helper still validating.
        if let Some(secret) = &inv.secret {
            let fd = secret_write.ok_or("secret pipe missing")?;
            let written = write_secret(fd, secret);
            // SAFETY: our write end, closed exactly once;
            // EOF is how the helper knows the secret is whole.
            unsafe { libc_close(fd) };
            written?;
        } else if let Some(fd) = secret_write {
            // SAFETY: pipe created only when a secret exists,
            // so this is unreachable in practice; close anyway.
            unsafe { libc_close(fd) };
        }
        let mut text = String::new();
        Read::by_ref(&mut stream)
            .take(MAX_EVENT_BYTES + 1)
            .read_to_string(&mut text)
            .map_err(|e| format!("read helper events: {e}"))?;
        if text.len() as u64 > MAX_EVENT_BYTES {
            let _ = child.kill();
            let _ = child.wait();
            return Err("helper event stream exceeds bound".into());
        }
        // Reap with the same deadline; a helper that answered
        // but will not exit is killed, and its verdict stands.
        let exit_code = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.code(),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        break child.wait().ok().and_then(|s| s.code());
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(format!("wait for helper: {e}")),
            }
        };
        outcome_from_events(parse_events(&text)?, exit_code)
    }

    fn write_secret(fd: i32, secret: &Secret) -> Result<(), String> {
        let mut bytes = secret.expose().to_vec();
        bytes.push(b'\n');
        // SAFETY: fd is our pipe write end; write(2) on it
        // with a bounded buffer. Loop over partial writes.
        let mut written = 0;
        while written < bytes.len() {
            let n = unsafe { libc_write(fd, bytes[written..].as_ptr(), bytes.len() - written) };
            if n <= 0 {
                for b in &mut bytes {
                    *b = 0;
                }
                return Err(format!(
                    "write secret to helper: {}",
                    std::io::Error::last_os_error()
                ));
            }
            written += n as usize;
        }
        for b in &mut bytes {
            *b = 0;
        }
        Ok(())
    }

    extern "C" {
        #[link_name = "write"]
        fn libc_write(fd: i32, buf: *const u8, count: usize) -> isize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::build_manifest;
    use crate::model::InstallerState;

    fn request(encrypt: bool) -> HelperRequest {
        let mut state = InstallerState::demo();
        state.erase_acknowledged = true;
        state.encrypt_root = encrypt;
        let m = build_manifest(&state).unwrap();
        HelperRequest {
            typed_device: m.disk_device.clone(),
            approved_digest: m.digest_hex.clone(),
            manifest_text: m.render_text(),
        }
    }

    #[test]
    fn preflight_refuses_before_any_prompt() {
        // Valid plan passes.
        assert!(preflight(&request(false), HelperMode::Execute, false).is_ok());
        // Wrong typed device: binding refusal, no spawn.
        let mut bad = request(false);
        bad.typed_device = "/dev/sdz".into();
        let rs = preflight(&bad, HelperMode::Validate, false).unwrap_err();
        assert!(rs.iter().any(|r| r.code.contains("typed")), "{rs:?}");
        // Encrypting execute without secret: secret-missing.
        let rs = preflight(&request(true), HelperMode::Execute, false).unwrap_err();
        assert!(rs.iter().any(|r| r.code == "secret-missing"), "{rs:?}");
        // Validate without secret is allowed (told it will be
        // required); secret for a plain plan refuses.
        assert!(preflight(&request(true), HelperMode::Validate, false).is_ok());
        let rs = preflight(&request(false), HelperMode::Validate, true).unwrap_err();
        assert!(rs.iter().any(|r| r.code == "secret-unexpected"), "{rs:?}");
    }

    #[test]
    fn plan_argv_never_carries_secret_material() {
        let mut inv = HelperInvocation::new(
            HelperMode::Execute,
            PathBuf::from("/usr/libexec/crabbyfiles/crabby-installer-helper"),
        );
        inv.audit_log = Some(PathBuf::from("/var/log/crabby-helper.log"));
        inv.secret = Some(Secret::from_bytes(b"hunter2".to_vec()).unwrap());
        let argv = plan_argv(
            &inv,
            Path::new("/run/user/1000/crabby-helper-1-0/helper.sock"),
        );
        assert_eq!(
            argv,
            vec![
                "pkexec",
                "/usr/libexec/crabbyfiles/crabby-installer-helper",
                "--execute",
                "--socket",
                "/run/user/1000/crabby-helper-1-0/helper.sock",
                "--audit-log",
                "/var/log/crabby-helper.log",
                "--secret-fd",
                "3",
            ]
        );
        assert!(!argv.join(" ").contains("hunter2"));
        inv.use_pkexec = false;
        inv.secret = None;
        let argv = plan_argv(&inv, Path::new("/tmp/x/helper.sock"));
        assert_eq!(argv[0], "/usr/libexec/crabbyfiles/crabby-installer-helper");
        assert!(!argv.iter().any(|a| a == "--secret-fd"));
    }

    #[test]
    fn event_stream_parses_strictly_and_yields_verdict() {
        let text = "event=request_received\nevent=refused code=target-unprobed\nevent=finished verdict=refused\n";
        let outcome = outcome_from_events(parse_events(text).unwrap(), Some(1)).unwrap();
        assert!(outcome.refused());
        assert_eq!(outcome.refusal_codes, vec!["target-unprobed"]);
        assert_eq!(outcome.exit_code, Some(1));
        // Forged/malformed lines refuse, missing verdict refuses.
        assert!(parse_events("hello\n").is_err());
        assert!(parse_events("event=refused code=a b\n").is_err());
        assert!(parse_events("event=Refused\n").is_err());
        assert!(
            outcome_from_events(parse_events("event=request_received\n").unwrap(), None).is_err()
        );
    }

    #[test]
    fn relative_helper_path_refused() {
        let inv = HelperInvocation::new(
            HelperMode::Validate,
            PathBuf::from("crabby-installer-helper"),
        );
        let err = invoke(&request(false), inv).unwrap_err();
        assert!(err.contains("not absolute"), "{err}");
    }
}
