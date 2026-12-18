//! Local IPC transport: authenticated Unix-domain socket on
//! Unix, authenticated named pipe on Windows.
//!
//! Security model — there is deliberately **no network**
//! listener** (no TCP, loopback or otherwise):
//!
//! - The socket lives in a host-chosen directory (runtime dir)
//!   and is created mode `0600`; only the same OS user can
//!   connect at all. On Windows the pipe name is derived from
//!   the canonical directory, created with
//!   `FILE_FLAG_FIRST_PIPE_INSTANCE` (a pre-created/squatted
//!   pipe fails the bind instead of being adopted) and an
//!   explicit protected DACL granting only the current user
//!   (plus SYSTEM/administrators) — the default pipe DACL
//!   would let Everyone read. Remote clients are rejected
//!   (`PIPE_REJECT_REMOTE_CLIENTS`). A spare pipe instance is
//!   kept open at all times so the name never becomes free
//!   for another process to squat between connections.
//! - Every request must present a bearer token the server
//!   generated at startup into a `0600` token file next to the
//!   socket (on Windows: in the host-chosen directory, which
//!   the host must keep user-private, e.g. under
//!   `%LOCALAPPDATA%`). Comparison is constant-time. A
//!   wrong/missing token is refused before dispatch and audited.
//! - One request per connection, one bounded JSON line each
//!   way, with a read timeout — no long-lived unauthenticated
//!   sessions, no framing ambiguity.
//! - Grants, confirmation, audit, and undo go through the
//!   host gate ([`crate::host`]), identical to MCP. The bearer
//!   token authenticates *which local process may ask*; the
//!   host-owned session bound to the server decides actor
//!   identity and grants; host approval decides mutations.
//!   `actor`, `confirmed`, or `permissions` fields in a
//!   request envelope are ignored — a client cannot assert
//!   identity or approve itself. Confirmation-gated actions
//!   are two-step: request returns a plan + single-use token,
//!   then the same action/arguments plus
//!   `confirmation_token` executes it once after host
//!   approval.
//!
//! Other platforms return `Unsupported` rather than falling
//! back to TCP.

use crate::host::{Host, SessionId};
use crate::json::Json;

/// One IPC request envelope. Deliberately has no actor,
/// confirmation, or permission fields: those are host-owned
/// (see module docs). `confirmation_token` presents a token
/// issued by an earlier planned request.
pub fn request_json(
    token: &str,
    action: &str,
    arguments: Json,
    dry_run: bool,
    confirmation_token: Option<&str>,
) -> Json {
    let mut pairs = vec![
        ("token", Json::s(token)),
        ("action", Json::s(action)),
        ("arguments", arguments),
        ("dry_run", Json::Bool(dry_run)),
    ];
    if let Some(confirmation_token) = confirmation_token {
        pairs.push(("confirmation_token", Json::s(confirmation_token)));
    }
    Json::obj(pairs)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Dispatch one parsed IPC request through the host gate.
/// Transport-independent so it is unit-testable without sockets.
/// The session is the server's; envelope fields asserting
/// actor/confirmation/permissions are never read.
pub fn handle_request(
    host: &mut Host,
    session: &SessionId,
    expected_token: &str,
    request: &Json,
    now_unix: i64,
) -> Json {
    let actor = host
        .session_actor(session)
        .unwrap_or("ipc-client")
        .to_string();
    let error_reply = |code: &str, message: &str| {
        Json::obj(vec![
            ("ok", Json::Bool(false)),
            (
                "error",
                Json::obj(vec![("code", Json::s(code)), ("message", Json::s(message))]),
            ),
        ])
    };
    // Authentication first, and it reveals nothing about
    // envelope validity: a non-string/missing/wrong token is
    // simply unauthenticated. The presented action is
    // recorded for the audit trail (bounded/sanitized by the
    // registry's audit field caps).
    let presented = request.get("token").and_then(Json::as_str).unwrap_or("");
    if expected_token.is_empty()
        || !constant_time_eq(presented.as_bytes(), expected_token.as_bytes())
    {
        let action = request
            .get("action")
            .and_then(Json::as_str)
            .unwrap_or("<none>");
        host.registry_mut().record_external_denial(
            &actor,
            action,
            "unauthenticated IPC request refused".into(),
            now_unix,
        );
        return error_reply(
            "unauthenticated",
            "missing or invalid IPC token; request refused",
        );
    }
    // Authenticated: strict envelope types, fail closed. A
    // type-confused field must never silently default into
    // execution — `dry_run: "true"` used to mean "not a dry
    // run", a non-string confirmation token used to be
    // ignored and re-planned, and `dry_run: true` presented
    // together with a token used to execute the mutation.
    // Unknown envelope keys stay ignored (actor/confirmed/
    // permissions assertions authorize nothing; see module
    // docs), but every known field must be well-typed.
    let invalid = |host: &mut Host, action: &str, message: &str| {
        host.registry_mut().record_external_denial(
            &actor,
            action,
            format!("invalid IPC envelope refused: {message}"),
            now_unix,
        );
        error_reply("invalid_input", message)
    };
    let Some(action) = request.get("action").and_then(Json::as_str) else {
        return invalid(host, "<none>", "action must be a string");
    };
    if action.is_empty()
        || action.len() > 128
        || !action
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_'))
    {
        return invalid(host, action, "action id is malformed");
    }
    let action = action.to_string();
    let arguments = match request.get("arguments") {
        None => Json::obj(vec![]),
        Some(args @ Json::Obj(_)) => args.clone(),
        Some(_) => return invalid(host, &action, "arguments must be a JSON object"),
    };
    let dry_run = match request.get("dry_run") {
        None => false,
        Some(value) => match value.as_bool() {
            Some(flag) => flag,
            None => return invalid(host, &action, "dry_run must be a boolean"),
        },
    };
    let confirmation_token = match request.get("confirmation_token") {
        None => None,
        Some(value) => match value.as_str() {
            Some(token) if !token.is_empty() && token.len() <= 128 => Some(token.to_string()),
            _ => {
                return invalid(
                    host,
                    &action,
                    "confirmation_token must be a non-empty string",
                )
            }
        },
    };
    if dry_run && confirmation_token.is_some() {
        return invalid(
            host,
            &action,
            "dry_run and confirmation_token are mutually exclusive",
        );
    }
    let outcome = match &confirmation_token {
        Some(token) => host
            .execute(session, token, &action, &arguments, now_unix)
            .map(|result| (false, result)),
        None => host
            .request(session, &action, &arguments, dry_run, now_unix)
            .map(|outcome| outcome.to_json()),
    };
    match outcome {
        Ok((false, result)) => Json::obj(vec![("ok", Json::Bool(true)), ("result", result)]),
        Ok((true, error)) => Json::obj(vec![("ok", Json::Bool(false)), ("error", error)]),
        Err(e) => Json::obj(vec![("ok", Json::Bool(false)), ("error", e.to_json())]),
    }
}

/// Generate a fresh 256-bit hex token from the OS RNG
/// (foundation's audited path: `/dev/urandom` on Unix,
/// `BCryptGenRandom` on Windows).
pub fn generate_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    foundation::tls::fill_random(&mut bytes).map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::Other,
            format!("OS randomness unavailable for IPC token: {e:?}"),
        )
    })?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The endpoint a client connects to for a server bound in
/// `dir`: `<dir>/crabby-agent.sock` on Unix, the derived
/// named-pipe path on Windows.
pub fn endpoint_path(dir: &std::path::Path) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        std::path::PathBuf::from(pipe_name_for_dir(dir))
    }
    #[cfg(not(windows))]
    {
        dir.join("crabby-agent.sock")
    }
}

/// Named-pipe name for a server directory. Derived from the
/// canonicalized directory (lowercased, `\\?\` prefix
/// stripped: Windows paths are case-insensitive) so server
/// and client agree without a discovery file, and distinct
/// directories get distinct pipes. The name itself is not a
/// secret — the DACL, first-instance creation, and bearer
/// token are the security boundary.
#[cfg_attr(not(windows), allow(dead_code))] // exercised by tests off Windows
pub(crate) fn pipe_name_for_dir(dir: &std::path::Path) -> String {
    let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut key = canonical.to_string_lossy().to_lowercase();
    if let Some(stripped) = key.strip_prefix(r"\\?\") {
        key = stripped.to_string();
    }
    let digest = crabby_core::sha256_hex(key.as_bytes());
    format!(r"\\.\pipe\crabby-agent-{}", &digest[..32])
}

/// Read the token a server wrote into its directory. The
/// token file is a credential: refuse a symlink or non-file
/// (a planted link must not redirect the read) and bound the
/// size, so a hostile/broken directory cannot park an
/// unbounded file in the client's memory.
pub fn read_token(dir: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read as _;
    let path = dir.join("crabby-agent.token");
    let meta = std::fs::symlink_metadata(&path)?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 4096 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "token path is not a small regular file; refusing",
        ));
    }
    let mut text = String::new();
    std::fs::File::open(&path)?
        .take(4097)
        .read_to_string(&mut text)?;
    Ok(text.trim().to_string())
}

#[cfg(unix)]
mod unix {
    use super::*;
    use crate::json::MAX_JSON_BYTES;
    use std::io::{BufReader, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// Bound IPC server. Dropping removes socket + token file.
    pub struct IpcServer {
        listener: UnixListener,
        socket_path: PathBuf,
        token_path: PathBuf,
        token: String,
    }

    impl IpcServer {
        /// Bind `dir/crabby-agent.sock`, write `dir/crabby-agent.token`
        /// (both 0600). Fails if a socket already exists there —
        /// the host decides whether a stale one may be removed.
        pub fn bind(dir: &Path) -> std::io::Result<IpcServer> {
            std::fs::create_dir_all(dir)?;
            #[cfg(unix)]
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
            let socket_path = dir.join("crabby-agent.sock");
            let token_path = dir.join("crabby-agent.token");
            let listener = UnixListener::bind(&socket_path)?;
            std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))?;
            let token = generate_token()?;
            // Atomic 0600 creation, never following a planted
            // symlink: refuse a symlink/non-file token path,
            // remove a stale regular file, then create_new with
            // the final mode (no write-then-chmod window where
            // the token sits at default permissions). Mirrors
            // the Windows pipe server's token handling.
            if let Ok(meta) = std::fs::symlink_metadata(&token_path) {
                if meta.file_type().is_symlink() || !meta.is_file() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "token path exists and is not a regular file; refusing",
                    ));
                }
                std::fs::remove_file(&token_path)?;
            }
            {
                use std::os::unix::fs::OpenOptionsExt;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&token_path)?;
                file.write_all(token.as_bytes())?;
            }
            Ok(IpcServer {
                listener,
                socket_path,
                token_path,
                token,
            })
        }

        pub fn socket_path(&self) -> &Path {
            &self.socket_path
        }
        pub fn token_path(&self) -> &Path {
            &self.token_path
        }
        pub fn token(&self) -> &str {
            &self.token
        }

        /// Serve until `max_requests` handled (None = forever).
        /// Sequential by design: the registry is single-threaded
        /// so audit/undo order is total.
        pub fn serve(
            &self,
            host: &mut Host,
            session: &SessionId,
            max_requests: Option<usize>,
            now: &dyn Fn() -> i64,
        ) -> std::io::Result<()> {
            let mut handled = 0usize;
            for stream in self.listener.incoming() {
                let stream = stream?;
                self.handle_conn(host, session, stream, now)?;
                handled += 1;
                if max_requests.is_some_and(|max| handled >= max) {
                    return Ok(());
                }
            }
            Ok(())
        }

        fn handle_conn(
            &self,
            host: &mut Host,
            session: &SessionId,
            stream: UnixStream,
            now: &dyn Fn() -> i64,
        ) -> std::io::Result<()> {
            stream.set_read_timeout(Some(Duration::from_secs(10)))?;
            let mut reader = BufReader::new(stream.try_clone()?);
            let mut line = String::new();
            // Bounded read: one frame, capped.
            let mut limited = std::io::Read::take(&mut reader, (MAX_JSON_BYTES + 2) as u64);
            std::io::BufRead::read_line(&mut limited, &mut line)?;
            let response = match Json::parse(line.trim()) {
                Ok(request) => handle_request(host, session, &self.token, &request, now()),
                Err(e) => {
                    // Malformed/oversized frames are refused
                    // before authentication, but not silently:
                    // probing the socket leaves an audit trail
                    // like a bad token does. The frame content
                    // itself is never recorded.
                    if !line.trim().is_empty() {
                        let actor = host
                            .session_actor(session)
                            .unwrap_or("ipc-client")
                            .to_string();
                        host.registry_mut().record_external_denial(
                            &actor,
                            "<malformed>",
                            format!("malformed IPC frame refused ({} bytes)", line.len()),
                            now(),
                        );
                    }
                    Json::obj(vec![
                        ("ok", Json::Bool(false)),
                        (
                            "error",
                            Json::obj(vec![
                                ("code", Json::s("invalid_input")),
                                ("message", Json::s(format!("bad request frame: {e}"))),
                            ]),
                        ),
                    ])
                }
            };
            let mut writer = stream;
            writeln!(writer, "{}", response.to_string_compact())?;
            writer.flush()
        }
    }

    impl Drop for IpcServer {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.socket_path);
            let _ = std::fs::remove_file(&self.token_path);
        }
    }

    /// Send one request to a bound server and read its reply.
    pub fn client_call(socket_path: &Path, request: &Json) -> std::io::Result<Json> {
        let stream = UnixStream::connect(socket_path)?;
        stream.set_read_timeout(Some(Duration::from_secs(30)))?;
        let mut writer = stream.try_clone()?;
        writeln!(writer, "{}", request.to_string_compact())?;
        writer.flush()?;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        // Bounded like the server frame: a hostile/broken
        // server must not stream unbounded data into the client.
        let mut limited = std::io::Read::take(&mut reader, (MAX_JSON_BYTES + 2) as u64);
        std::io::BufRead::read_line(&mut limited, &mut line)?;
        Json::parse(line.trim())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }
}

#[cfg(unix)]
pub use unix::{client_call, IpcServer};

#[cfg(windows)]
#[path = "ipc_windows.rs"]
mod windows;
#[cfg(windows)]
pub use windows::{client_call, IpcServer};

#[cfg(not(any(unix, windows)))]
pub fn unsupported() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "local IPC transport needs Unix sockets or Windows named pipes; use MCP stdio on this platform",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_name_is_stable_and_dir_specific() {
        let a = pipe_name_for_dir(std::path::Path::new("/tmp/crabby-ipc-a"));
        let b = pipe_name_for_dir(std::path::Path::new("/tmp/crabby-ipc-b"));
        assert!(a.starts_with(r"\\.\pipe\crabby-agent-"), "{a}");
        assert_eq!(a.len(), r"\\.\pipe\crabby-agent-".len() + 32);
        assert_ne!(a, b);
        assert_eq!(
            a,
            pipe_name_for_dir(std::path::Path::new("/tmp/crabby-ipc-a"))
        );
    }

    #[test]
    fn token_is_256_bit_hex() {
        let token = generate_token().unwrap();
        assert_eq!(token.len(), 64);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(token, generate_token().unwrap());
    }

    struct GatedApp;
    impl crate::bus::SemanticApp for GatedApp {
        fn app_id(&self) -> &'static str {
            "clock"
        }
        fn descriptors(&self) -> Vec<crate::bus::ActionDescriptor> {
            vec![crate::bus::ActionDescriptor {
                id: "clock.add_alarm".into(),
                app: "clock".into(),
                name: "add_alarm".into(),
                description: "add an alarm".into(),
                mutates: true,
                requires_confirmation: true,
                available: true,
                sensitive: false,
                host_confirmation_only: false,
                input_schema: Json::obj(vec![]),
            }]
        }
        fn plan(&mut self, _action: &str, _args: &Json) -> Result<String, crate::bus::BusError> {
            Ok("add alarm".into())
        }
        fn call(
            &mut self,
            _action: &str,
            _args: &Json,
            _confirmed: bool,
            _now: i64,
        ) -> Result<crate::bus::CallOutcome, crate::bus::BusError> {
            Ok(crate::bus::CallOutcome::read(Json::obj(vec![(
                "added",
                Json::Bool(true),
            )])))
        }
        fn undo(
            &mut self,
            _token: &crate::bus::UndoToken,
            _now: i64,
        ) -> Result<Json, crate::bus::BusError> {
            Ok(Json::obj(vec![]))
        }
    }

    fn host_and_session() -> (Host, SessionId) {
        let mut registry = crate::bus::Registry::new();
        registry.register(Box::new(GatedApp));
        registry.grant("clock.*");
        let mut host = Host::new(registry);
        let session = host.open_session("agent", vec!["clock.*".into()]).unwrap();
        (host, session)
    }

    fn error_code(reply: &Json) -> &str {
        reply
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(Json::as_str)
            .unwrap_or("")
    }

    #[test]
    fn envelope_type_confusion_fails_closed() {
        let (mut host, session) = host_and_session();
        // dry_run as a string must not silently mean "execute".
        for frame in [
            r#"{"token":"right","action":"clock.add_alarm","arguments":{},"dry_run":"true"}"#,
            r#"{"token":"right","action":"clock.add_alarm","arguments":[],"dry_run":false}"#,
            r#"{"token":"right","action":"clock.add_alarm","arguments":{},"confirmation_token":42}"#,
            r#"{"token":"right","action":"Clock Add!","arguments":{}}"#,
            r#"{"token":"right","arguments":{}}"#,
        ] {
            let request = Json::parse(frame).unwrap();
            let reply = handle_request(&mut host, &session, "right", &request, 100);
            assert_eq!(
                reply.get("ok").and_then(Json::as_bool),
                Some(false),
                "{frame}"
            );
            assert_eq!(error_code(&reply), "invalid_input", "{frame}");
        }
        // Every refusal was audited.
        assert!(
            host.registry()
                .audit_log()
                .iter()
                .filter(|e| e.detail.contains("invalid IPC envelope"))
                .count()
                >= 5
        );
        // A non-string bearer token is unauthenticated, not invalid.
        let request =
            Json::parse(r#"{"token":42,"action":"clock.add_alarm","arguments":{}}"#).unwrap();
        let reply = handle_request(&mut host, &session, "right", &request, 101);
        assert_eq!(error_code(&reply), "unauthenticated");
    }

    #[test]
    fn dry_run_with_token_does_not_execute() {
        let (mut host, session) = host_and_session();
        let request = request_json("right", "clock.add_alarm", Json::obj(vec![]), false, None);
        let reply = handle_request(&mut host, &session, "right", &request, 100);
        let token = reply
            .get("error")
            .and_then(|e| e.get("confirmation_token"))
            .and_then(Json::as_str)
            .unwrap()
            .to_string();
        host.approve(&token, 101).unwrap();
        // Ambiguous frame: refused, token not consumed.
        let ambiguous = request_json(
            "right",
            "clock.add_alarm",
            Json::obj(vec![]),
            true,
            Some(&token),
        );
        let reply = handle_request(&mut host, &session, "right", &ambiguous, 102);
        assert_eq!(error_code(&reply), "invalid_input");
        // The same token still executes exactly once afterwards.
        let execute = request_json(
            "right",
            "clock.add_alarm",
            Json::obj(vec![]),
            false,
            Some(&token),
        );
        let reply = handle_request(&mut host, &session, "right", &execute, 103);
        assert_eq!(
            reply.get("ok").and_then(Json::as_bool),
            Some(true),
            "{reply:?}"
        );
        let replay = handle_request(&mut host, &session, "right", &execute, 104);
        assert_eq!(error_code(&replay), "confirmation_replayed");
    }

    #[cfg(unix)]
    #[test]
    fn read_token_refuses_symlink_and_oversize() {
        let dir =
            std::env::temp_dir().join(format!("crabby-ipc-token-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("crabby-agent.token"), "abc123\n").unwrap();
        assert_eq!(read_token(&dir).unwrap(), "abc123");
        std::fs::remove_file(dir.join("crabby-agent.token")).unwrap();
        std::os::unix::fs::symlink("/etc/hostname", dir.join("crabby-agent.token")).unwrap();
        assert!(read_token(&dir).is_err());
        std::fs::remove_file(dir.join("crabby-agent.token")).unwrap();
        std::fs::write(dir.join("crabby-agent.token"), "x".repeat(5000)).unwrap();
        assert!(read_token(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
