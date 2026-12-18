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
    append_audit_log, audit_line, event_line, execution_gate_refusals, parse_manifest,
    parse_request, refuse_symlinked_dir_components, validate_request, ParsedManifest,
    MAX_REQUEST_BYTES,
};
use crabby_installer::manifest::Refusal;
use crabby_installer::probe::probe_live_system;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: crabby-installer-helper (--validate | --execute) \
                     [--request <file> | --socket <path>] [--audit-log <path>]\n\
                     One sealed-manifest request per invocation. --validate proves the\n\
                     plan against the helper's own probe; --execute additionally\n\
                     enumerates the execution gates that still refuse (no disk written).";

#[derive(Debug, PartialEq, Eq)]
enum Mode {
    Validate,
    Execute,
}

#[derive(Debug)]
struct Args {
    mode: Mode,
    request: Option<PathBuf>,
    socket: Option<PathBuf>,
    audit_log: Option<PathBuf>,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut mode: Option<Mode> = None;
    let mut request: Option<PathBuf> = None;
    let mut socket: Option<PathBuf> = None;
    let mut audit_log: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut take_value = |slot: &mut Option<PathBuf>, name: &str| -> Result<(), String> {
            if slot.is_some() {
                return Err(format!("{name} given twice"));
            }
            i += 1;
            let value = args.get(i).ok_or_else(|| format!("{name} needs a value"))?;
            if value.starts_with("--") {
                return Err(format!("{name} value {value:?} looks like a flag"));
            }
            *slot = Some(PathBuf::from(value));
            Ok(())
        };
        match arg.as_str() {
            "--validate" | "--execute" => {
                if mode.is_some() {
                    return Err("exactly one of --validate/--execute".into());
                }
                mode = Some(if arg == "--validate" {
                    Mode::Validate
                } else {
                    Mode::Execute
                });
            }
            "--request" => take_value(&mut request, "--request")?,
            "--socket" => take_value(&mut socket, "--socket")?,
            "--audit-log" => take_value(&mut audit_log, "--audit-log")?,
            other => return Err(format!("unknown argument {other:?}")),
        }
        i += 1;
    }
    if request.is_some() && socket.is_some() {
        return Err("--request and --socket are mutually exclusive".into());
    }
    Ok(Args {
        mode: mode.ok_or("exactly one of --validate/--execute is required")?,
        request,
        socket,
        audit_log,
    })
}

fn utf8_args<I: Iterator<Item = std::ffi::OsString>>(args: I) -> Result<Vec<String>, String> {
    args.map(|a| {
        a.into_string()
            .map_err(|_| "argument is not valid UTF-8".to_string())
    })
    .collect()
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

/// Serve exactly one request over a Unix socket the helper
/// binds itself: parent components must be plain directories,
/// an existing path is never replaced, the socket is 0600,
/// the read is bounded and timed, and the socket file is
/// removed afterwards. Peer-credential checking
/// (SO_PEERCRED) needs a libc binding this pure-std build
/// does not carry; it is owed before the execution backend
/// lands (docs/DISTRO_HELPER.md) — the 0600 socket in a
/// caller-owned directory plus polkit authorisation are the
/// current boundary, and validation never trusts the caller
/// either way.
#[cfg(unix)]
fn serve_one_socket(path: &std::path::Path) -> Result<(String, Box<dyn FnOnce(&str)>), String> {
    use std::io::Write;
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
    let (mut stream, _) = listener
        .accept()
        .map_err(|e| format!("accepting request: {e}"))?;
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .map_err(|e| format!("socket timeout: {e}"))?;
    let text = read_bounded(stream.try_clone().map_err(|e| e.to_string())?)?;
    let socket_path = path.to_path_buf();
    let respond = Box::new(move |events: &str| {
        let _ = stream.write_all(events.as_bytes());
        let _ = stream.shutdown(std::net::Shutdown::Both);
        drop(listener);
        let _ = std::fs::remove_file(&socket_path);
    });
    Ok((text, respond))
}

#[cfg(not(unix))]
fn serve_one_socket(_path: &std::path::Path) -> Result<(String, Box<dyn FnOnce(&str)>), String> {
    Err("--socket requires a Unix platform".into())
}

fn helper_uid() -> Option<u32> {
    // Effective uid from /proc/self/status (Linux); the audit
    // log records who the helper ran as. Absent elsewhere.
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("Uid:"))?;
    line.split_whitespace().nth(2)?.parse().ok()
}

fn run(args: Args) -> (String, u8) {
    let mut events = String::new();
    let (request_text, respond): (String, Option<Box<dyn FnOnce(&str)>>) =
        if let Some(socket) = &args.socket {
            match serve_one_socket(socket) {
                Ok((text, respond)) => (text, Some(respond)),
                Err(e) => {
                    events.push_str(&event_line("refused", &[("code", "socket")]));
                    eprintln!("crabby-installer-helper: {e}");
                    return (events, 1);
                }
            }
        } else if let Some(file) = &args.request {
            match std::fs::File::open(file)
                .map_err(|e| format!("request file {}: {e}", file.display()))
                .and_then(read_bounded)
            {
                Ok(text) => (text, None),
                Err(e) => {
                    events.push_str(&event_line("refused", &[("code", "request-read")]));
                    eprintln!("crabby-installer-helper: {e}");
                    return (events, 1);
                }
            }
        } else {
            match read_bounded(std::io::stdin()) {
                Ok(text) => (text, None),
                Err(e) => {
                    events.push_str(&event_line("refused", &[("code", "request-read")]));
                    eprintln!("crabby-installer-helper: {e}");
                    return (events, 1);
                }
            }
        };
    events.push_str(&event_line("request_received", &[]));

    let mut refusals: Vec<Refusal> = Vec::new();
    let mut manifest: Option<ParsedManifest> = None;
    match parse_request(&request_text) {
        Err(rs) => refusals.extend(rs),
        Ok(req) => match parse_manifest(&req.manifest_text) {
            Err(rs) => refusals.extend(rs),
            Ok(parsed) => {
                // The helper re-probes itself; GUI probe data
                // is display data, not evidence.
                let probed = probe_live_system();
                refusals.extend(validate_request(&req, &parsed, &probed.disks));
                manifest = Some(parsed);
            }
        },
    }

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
    }
    for r in &refusals {
        events.push_str(&event_line("refused", &[("code", r.code)]));
        eprintln!("refused [{}] {}", r.code, r.message);
    }
    let verdict = if refusals.is_empty() {
        "validated"
    } else {
        "refused"
    };
    events.push_str(&event_line("finished", &[("verdict", verdict)]));

    if let Some(log) = &args.audit_log {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs().to_string())
            .unwrap_or_else(|_| "-".into());
        let line = audit_line(&ts, helper_uid(), manifest.as_ref(), verdict, &refusals);
        if let Err(e) = append_audit_log(log, &line) {
            eprintln!("crabby-installer-helper: {e}");
            if let Some(respond) = respond {
                respond(&events);
            }
            return (events, 1);
        }
    }
    if let Some(respond) = respond {
        respond(&events);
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
    }
}
