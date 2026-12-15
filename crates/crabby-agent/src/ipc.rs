//! Local IPC transport: authenticated Unix-domain socket.
//!
//! Security model — there is deliberately **no network
//! listener** (no TCP, loopback or otherwise):
//!
//! - The socket lives in a host-chosen directory (runtime dir)
//!   and is created mode `0600`; only the same OS user can
//!   connect at all.
//! - Every request must present a bearer token the server
//!   generated at startup into a `0600` token file next to the
//!   socket. Comparison is constant-time. A wrong/missing
//!   token is refused before dispatch and audited.
//! - One request per connection, one bounded JSON line each
//!   way, with a read timeout — no long-lived unauthenticated
//!   sessions, no framing ambiguity.
//! - Grants, confirmation prompts, audit, and undo are the
//!   registry's, identical to MCP. The token authenticates
//!   *which local process may ask*; grants decide *what it may
//!   do*; the server-side prompt decides mutations.
//!
//! Windows named pipes are not implemented yet (the single-
//! instance guard in `platform` shows the pattern); `serve`
//! returns `Unsupported` there rather than falling back to TCP.

use crate::bus::{CallOptions, Registry};
use crate::json::{Json, MAX_JSON_BYTES};

/// One IPC request envelope.
pub fn request_json(
    token: &str,
    actor: &str,
    action: &str,
    arguments: Json,
    opts: CallOptions,
) -> Json {
    Json::obj(vec![
        ("token", Json::s(token)),
        ("actor", Json::s(actor)),
        ("action", Json::s(action)),
        ("arguments", arguments),
        ("dry_run", Json::Bool(opts.dry_run)),
        ("confirmed", Json::Bool(opts.confirmed)),
    ])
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

/// Dispatch one parsed IPC request against the registry.
/// Transport-independent so it is unit-testable without sockets.
pub fn handle_request(
    registry: &mut Registry,
    expected_token: &str,
    request: &Json,
    now_unix: i64,
) -> Json {
    let actor = request
        .get("actor")
        .and_then(Json::as_str)
        .unwrap_or("ipc-client");
    let presented = request.get("token").and_then(Json::as_str).unwrap_or("");
    if expected_token.is_empty()
        || !constant_time_eq(presented.as_bytes(), expected_token.as_bytes())
    {
        let action = request
            .get("action")
            .and_then(Json::as_str)
            .unwrap_or("<none>");
        registry.record_external_denial(
            actor,
            action,
            "unauthenticated IPC request refused".into(),
            now_unix,
        );
        return Json::obj(vec![
            ("ok", Json::Bool(false)),
            (
                "error",
                Json::obj(vec![
                    ("code", Json::s("unauthenticated")),
                    (
                        "message",
                        Json::s("missing or invalid IPC token; request refused"),
                    ),
                ]),
            ),
        ]);
    }
    let action = request.get("action").and_then(Json::as_str).unwrap_or("");
    let arguments = request
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| Json::obj(vec![]));
    let opts = CallOptions {
        dry_run: request
            .get("dry_run")
            .and_then(Json::as_bool)
            .unwrap_or(false),
        confirmed: request
            .get("confirmed")
            .and_then(Json::as_bool)
            .unwrap_or(false),
    };
    match registry.call(actor, action, &arguments, opts, now_unix) {
        Ok(result) => Json::obj(vec![("ok", Json::Bool(true)), ("result", result)]),
        Err(e) => Json::obj(vec![("ok", Json::Bool(false)), ("error", e.to_json())]),
    }
}

/// Generate a fresh 256-bit hex token from the OS RNG.
#[cfg(unix)]
pub fn generate_token() -> std::io::Result<String> {
    use std::io::Read as _;
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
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
            std::fs::write(&token_path, &token)?;
            std::fs::set_permissions(&token_path, std::fs::Permissions::from_mode(0o600))?;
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
            registry: &mut Registry,
            max_requests: Option<usize>,
            now: &dyn Fn() -> i64,
        ) -> std::io::Result<()> {
            let mut handled = 0usize;
            for stream in self.listener.incoming() {
                let stream = stream?;
                self.handle_conn(registry, stream, now)?;
                handled += 1;
                if max_requests.is_some_and(|max| handled >= max) {
                    return Ok(());
                }
            }
            Ok(())
        }

        fn handle_conn(
            &self,
            registry: &mut Registry,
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
                Ok(request) => handle_request(registry, &self.token, &request, now()),
                Err(e) => Json::obj(vec![
                    ("ok", Json::Bool(false)),
                    (
                        "error",
                        Json::obj(vec![
                            ("code", Json::s("invalid_input")),
                            ("message", Json::s(format!("bad request frame: {e}"))),
                        ]),
                    ),
                ]),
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
        reader.read_line(&mut line)?;
        Json::parse(line.trim())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }

    /// Read the token a server wrote next to its socket.
    pub fn read_token(dir: &Path) -> std::io::Result<String> {
        Ok(std::fs::read_to_string(dir.join("crabby-agent.token"))?
            .trim()
            .to_string())
    }
}

#[cfg(unix)]
pub use unix::{client_call, read_token, IpcServer};

#[cfg(not(unix))]
pub fn unsupported() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "local IPC transport is Unix-socket only for now; use MCP stdio on this platform",
    )
}
