//! Host-side guest-agent transport (Leap 8).
//!
//! `guest_agent.rs` is the wire contract; this module is the
//! live channel the contract runs over. The shape is the one a
//! virtio-serial / SPICE vdagent-style channel presents to the
//! host: a byte stream the guest writes frames to and reads
//! host frames from. Here that stream is a Unix socket the
//! host binds (mode 0600, existing path refused); wiring the
//! same session loop to a real virtio-serial chardev and
//! shipping a guest-side agent remain owed, and nothing here
//! spawns QEMU or a guest binary.
//!
//! Safety rules, enforced before any allocation is trusted:
//! the 4-byte length header is checked against
//! [`MAX_FRAME_BYTES`] before the payload buffer exists, every
//! decoded message passes [`AgentSession::accept`] (hello
//! first, negotiated caps, clipboard policy), a protocol
//! violation gets one best-effort `Error` frame and ends the
//! session, and the session is bounded by a message cap so a
//! flooding guest cannot keep the host loop busy forever.
//! EOF exactly at a frame boundary after the hello is a clean
//! disconnect; EOF mid-frame or before the hello is an error.

use crate::guest_agent::{
    decode_frame, encode_message, AgentMessage, AgentSession, SessionState, MAX_FRAME_BYTES,
};
use crate::vm::ClipboardPolicy;
use std::io::{Read, Write};

/// Default per-session inbound message cap. At the 1 MiB
/// frame cap this still bounds total inbound bytes; callers
/// running a real channel pass their own limit.
pub const DEFAULT_MAX_MESSAGES: usize = 100_000;

/// What one served session did, for the caller's report.
/// Counts only — message contents are never retained.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportReport {
    pub messages: usize,
    pub negotiated_caps: u32,
    pub peak_windows: usize,
    /// True when the guest sent `Shutdown` or disconnected
    /// cleanly at a frame boundary after the hello.
    pub clean_close: bool,
    pub final_state: SessionState,
}

fn read_exact_or_eof<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<bool, String> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => {
                return if filled == 0 {
                    Ok(false)
                } else {
                    Err(format!(
                        "connection closed mid-frame ({filled} of {} bytes read)",
                        buf.len()
                    ))
                };
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("read failed: {e}")),
        }
    }
    Ok(true)
}

fn send<W: Write>(writer: &mut W, msg: &AgentMessage) -> Result<(), String> {
    let frame = encode_message(msg)?;
    writer
        .write_all(&frame)
        .and_then(|()| writer.flush())
        .map_err(|e| format!("write failed: {e}"))
}

/// Serve one guest-agent session over an already-connected
/// stream. `on_message` is called with each accepted message
/// (for logging/reporting); it cannot influence validation.
/// Returns the report on clean close, or the refusal reason
/// after sending one best-effort `Error` frame.
pub fn serve_session<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    policy: &ClipboardPolicy,
    max_messages: usize,
    on_message: &mut dyn FnMut(&AgentMessage),
) -> Result<TransportReport, String> {
    let mut session = AgentSession::new();
    let mut messages = 0usize;
    let mut peak_windows = 0usize;
    let result = serve_loop(
        reader,
        writer,
        policy,
        max_messages,
        on_message,
        &mut session,
        &mut messages,
        &mut peak_windows,
    );
    match result {
        Ok(clean_close) => Ok(TransportReport {
            messages,
            negotiated_caps: session.negotiated_caps(),
            peak_windows,
            clean_close,
            final_state: session.state(),
        }),
        Err(reason) => {
            // One best-effort error frame; the guest may
            // already be gone, so a failed write changes
            // nothing about the refusal.
            let _ = send(
                writer,
                &AgentMessage::Error {
                    code: 1,
                    message: reason.chars().take(200).collect(),
                },
            );
            Err(reason)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn serve_loop<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    policy: &ClipboardPolicy,
    max_messages: usize,
    on_message: &mut dyn FnMut(&AgentMessage),
    session: &mut AgentSession,
    messages: &mut usize,
    peak_windows: &mut usize,
) -> Result<bool, String> {
    loop {
        if *messages >= max_messages {
            return Err(format!(
                "session message cap of {max_messages} reached; closing"
            ));
        }
        let mut header = [0u8; 4];
        if !read_exact_or_eof(reader, &mut header)? {
            // EOF at a frame boundary.
            return match session.state() {
                SessionState::AwaitingHello => Err("guest disconnected before hello".into()),
                SessionState::Ready | SessionState::Closed => Ok(true),
            };
        }
        let len = u32::from_le_bytes(header) as usize;
        if len == 0 {
            return Err("zero-length frame".into());
        }
        if len > MAX_FRAME_BYTES {
            // Refused from the header: the payload buffer is
            // never allocated at the guest's say-so.
            return Err(format!(
                "declared frame length {len} is over the {MAX_FRAME_BYTES}-byte cap"
            ));
        }
        let mut frame = Vec::with_capacity(4 + len);
        frame.extend_from_slice(&header);
        frame.resize(4 + len, 0);
        if !read_exact_or_eof(reader, &mut frame[4..])? {
            return Err("connection closed before frame payload".into());
        }
        let (msg, consumed) = decode_frame(&frame)?;
        debug_assert_eq!(consumed, frame.len());
        let ack = session.accept(&msg, policy)?;
        *messages += 1;
        *peak_windows = (*peak_windows).max(session.open_windows());
        on_message(&msg);
        if let Some(ack) = ack {
            send(writer, &ack)?;
        }
        if session.state() == SessionState::Closed {
            return Ok(true);
        }
    }
}

/// Bind the host-side Unix socket a guest channel connects
/// to. An existing path (socket, file, or symlink) is
/// refused rather than unlinked — a stale socket is the
/// operator's to remove, and silently replacing a path is
/// how a channel gets hijacked. A symlinked parent component
/// is refused too: the socket (and its 0600 chmod) would
/// otherwise land in the link target. The socket is mode 0600:
/// only the host user may talk to the session loop.
#[cfg(unix)]
pub fn bind_guest_socket(
    path: &std::path::Path,
) -> Result<std::os::unix::net::UnixListener, String> {
    use std::os::unix::fs::PermissionsExt;
    if std::fs::symlink_metadata(path).is_ok() {
        return Err(format!(
            "{} already exists; refusing to replace it",
            path.display()
        ));
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            crate::detection::refuse_symlinked_dir_components(parent, "socket parent directory")?;
        }
    }
    let listener = std::os::unix::net::UnixListener::bind(path)
        .map_err(|e| format!("cannot bind {}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("cannot restrict {} to 0600: {e}", path.display()))?;
    Ok(listener)
}

/// Remove a socket this process bound, only if it is still
/// a socket (never a regular file someone swapped in).
#[cfg(unix)]
pub fn remove_guest_socket(path: &std::path::Path) {
    use std::os::unix::fs::FileTypeExt;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty()
            && crate::detection::refuse_symlinked_dir_components(parent, "socket parent directory")
                .is_err()
        {
            return;
        }
    }
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_socket() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guest_agent::{caps, ClipboardFormat, PROTOCOL_VERSION};
    use std::io::Cursor;

    fn policy() -> ClipboardPolicy {
        ClipboardPolicy {
            enabled: true,
            host_to_guest: true,
            guest_to_host: true,
            max_bytes: 1024,
        }
    }

    fn stream(msgs: &[AgentMessage]) -> Vec<u8> {
        msgs.iter()
            .flat_map(|m| encode_message(m).unwrap())
            .collect()
    }

    fn hello() -> AgentMessage {
        AgentMessage::Hello {
            version: PROTOCOL_VERSION,
            agent_name: "fixture-agent".into(),
            caps: caps::KNOWN,
        }
    }

    #[test]
    fn full_session_over_stream() {
        let inbound = stream(&[
            hello(),
            AgentMessage::WindowOpened {
                id: 1,
                title: "Notepad".into(),
            },
            AgentMessage::Heartbeat { seq: 1 },
            AgentMessage::Clipboard {
                guest_to_host: true,
                format: ClipboardFormat::Text,
                data: b"hello".to_vec(),
            },
            AgentMessage::WindowClosed { id: 1 },
            AgentMessage::Shutdown {
                reason: "guest exiting".into(),
            },
        ]);
        let mut reader = Cursor::new(inbound);
        let mut writer: Vec<u8> = Vec::new();
        let mut seen = Vec::new();
        let report = serve_session(
            &mut reader,
            &mut writer,
            &policy(),
            DEFAULT_MAX_MESSAGES,
            &mut |m| seen.push(m.describe()),
        )
        .unwrap();
        assert_eq!(report.messages, 6);
        assert_eq!(report.negotiated_caps, caps::KNOWN);
        assert_eq!(report.peak_windows, 1);
        assert!(report.clean_close);
        assert_eq!(report.final_state, SessionState::Closed);
        assert_eq!(seen.len(), 6);
        // Exactly one host frame went back: the hello ack.
        let (ack, consumed) = decode_frame(&writer).unwrap();
        assert_eq!(consumed, writer.len());
        assert!(matches!(ack, AgentMessage::HelloAck { .. }));
    }

    #[test]
    fn clean_eof_after_hello_and_errors_before() {
        let mut reader = Cursor::new(stream(&[hello()]));
        let mut writer: Vec<u8> = Vec::new();
        let report = serve_session(&mut reader, &mut writer, &policy(), 10, &mut |_| {}).unwrap();
        assert!(report.clean_close);
        assert_eq!(report.final_state, SessionState::Ready);

        let mut reader = Cursor::new(Vec::new());
        let mut writer: Vec<u8> = Vec::new();
        let err = serve_session(&mut reader, &mut writer, &policy(), 10, &mut |_| {}).unwrap_err();
        assert!(err.contains("before hello"), "{err}");
    }

    #[test]
    fn hostile_frames_refused_with_error_frame() {
        // Oversized declared length: refused from the header,
        // payload never read or allocated.
        let mut inbound = ((MAX_FRAME_BYTES + 1) as u32).to_le_bytes().to_vec();
        inbound.extend_from_slice(&[0u8; 8]);
        let mut reader = Cursor::new(inbound);
        let mut writer: Vec<u8> = Vec::new();
        let err = serve_session(&mut reader, &mut writer, &policy(), 10, &mut |_| {}).unwrap_err();
        assert!(err.contains("over the"), "{err}");
        let (frame, _) = decode_frame(&writer).unwrap();
        assert!(matches!(frame, AgentMessage::Error { code: 1, .. }));

        // Heartbeat before hello: session validator refusal.
        let mut reader = Cursor::new(stream(&[AgentMessage::Heartbeat { seq: 1 }]));
        let mut writer: Vec<u8> = Vec::new();
        let err = serve_session(&mut reader, &mut writer, &policy(), 10, &mut |_| {}).unwrap_err();
        assert!(err.contains("must be hello"), "{err}");

        // Truncated payload.
        let mut inbound = stream(&[hello()]);
        inbound.truncate(inbound.len() - 2);
        let mut reader = Cursor::new(inbound);
        let mut writer: Vec<u8> = Vec::new();
        let err = serve_session(&mut reader, &mut writer, &policy(), 10, &mut |_| {}).unwrap_err();
        assert!(err.contains("mid-frame"), "{err}");

        // Message cap closes a flooding guest.
        let mut msgs = vec![hello()];
        for seq in 1..=5 {
            msgs.push(AgentMessage::Heartbeat { seq });
        }
        let mut reader = Cursor::new(stream(&msgs));
        let mut writer: Vec<u8> = Vec::new();
        let err = serve_session(&mut reader, &mut writer, &policy(), 3, &mut |_| {}).unwrap_err();
        assert!(err.contains("message cap"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_round_trip_and_bind_refusals() {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixStream;
        let dir = std::env::temp_dir().join(format!(
            "crabby-guest-transport-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agent.sock");
        let listener = bind_guest_socket(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // Second bind on the same path is refused, not replaced.
        assert!(bind_guest_socket(&path).is_err());
        // Missing parent is refused.
        assert!(bind_guest_socket(&dir.join("nope/agent.sock")).is_err());
        // Symlinked parent is refused: the socket must not land
        // in the link target.
        let target = dir.join("target");
        std::fs::create_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&target, dir.join("linked")).unwrap();
        let err = bind_guest_socket(&dir.join("linked/agent.sock")).unwrap_err();
        assert!(err.contains("symlinked component"), "{err}");
        assert!(!target.join("agent.sock").exists());

        let client_path = path.clone();
        let guest = std::thread::spawn(move || {
            let mut sock = UnixStream::connect(&client_path).unwrap();
            sock.write_all(&stream(&[hello()])).unwrap();
            // Read the ack frame.
            let mut header = [0u8; 4];
            sock.read_exact(&mut header).unwrap();
            let len = u32::from_le_bytes(header) as usize;
            let mut payload = vec![0u8; len];
            sock.read_exact(&mut payload).unwrap();
            let mut frame = header.to_vec();
            frame.extend_from_slice(&payload);
            let (ack, _) = decode_frame(&frame).unwrap();
            assert!(matches!(ack, AgentMessage::HelloAck { .. }));
            sock.write_all(&stream(&[AgentMessage::Shutdown {
                reason: "done".into(),
            }]))
            .unwrap();
        });
        let (mut sock, _) = listener.accept().unwrap();
        let mut reader = sock.try_clone().unwrap();
        let report = serve_session(
            &mut reader,
            &mut sock,
            &policy(),
            DEFAULT_MAX_MESSAGES,
            &mut |_| {},
        )
        .unwrap();
        guest.join().unwrap();
        assert_eq!(report.messages, 2);
        assert!(report.clean_close);
        remove_guest_socket(&path);
        assert!(!path.exists());
        // A regular file at the path is never removed.
        std::fs::write(&path, b"not a socket").unwrap();
        remove_guest_socket(&path);
        assert!(path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
