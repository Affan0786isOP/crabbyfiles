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
//! File transfer (opt-in, see [`ServeFileOptions`]) receives
//! guest files into a configured inbox and offers host files
//! one at a time; storage/digest failures abort that transfer
//! with a reason, never the session, and nothing is stored
//! under an offered name until size and SHA-256 verify.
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

use crate::file_transfer::{FileReceiver, FileSender};
use crate::guest_agent::{
    decode_frame, encode_message, AgentMessage, AgentSession, FileTransferPolicy, SessionState,
    MAX_FRAME_BYTES,
};
use crate::vm::ClipboardPolicy;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;

/// Default per-session inbound message cap. At the 1 MiB
/// frame cap this still bounds total inbound bytes; callers
/// running a real channel pass their own limit. File chunks
/// count toward it, so a caller receiving large files raises
/// it (a 512 MiB file at 256 KiB chunks is 2048 frames).
pub const DEFAULT_MAX_MESSAGES: usize = 100_000;

/// What one served session did, for the caller's report.
/// Counts and base names only — message contents are never
/// retained.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportReport {
    pub messages: usize,
    pub negotiated_caps: u32,
    pub peak_windows: usize,
    /// True when the guest sent `Shutdown` or disconnected
    /// cleanly at a frame boundary after the hello.
    pub clean_close: bool,
    pub final_state: SessionState,
    /// Guest -> host files verified and stored in the inbox.
    pub files_received: Vec<String>,
    /// Host -> guest files the guest confirmed stored.
    pub files_sent: Vec<String>,
    /// Transfers aborted by either side (policy, storage,
    /// digest, or guest refusal), counted once each.
    pub files_aborted: usize,
}

/// File-transfer configuration for [`serve_session_with_files`].
/// Both directions opt-in: no `inbox` = guest offers aborted
/// with a reason; empty `send_files` = nothing offered.
#[derive(Clone, Debug)]
pub struct ServeFileOptions {
    pub policy: FileTransferPolicy,
    pub inbox: Option<PathBuf>,
    pub send_files: Vec<PathBuf>,
}

impl Default for ServeFileOptions {
    fn default() -> Self {
        Self {
            policy: FileTransferPolicy::disabled(),
            inbox: None,
            send_files: Vec::new(),
        }
    }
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
/// after sending one best-effort `Error` frame. File transfer
/// is disabled; see [`serve_session_with_files`].
pub fn serve_session<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    policy: &ClipboardPolicy,
    max_messages: usize,
    on_message: &mut dyn FnMut(&AgentMessage),
) -> Result<TransportReport, String> {
    serve_session_with_files(
        reader,
        writer,
        policy,
        &ServeFileOptions::default(),
        max_messages,
        on_message,
    )
}

/// [`serve_session`] plus file transfer: guest offers are
/// received into `files.inbox` (accepted only when the inbox
/// is configured and the receiver can begin; otherwise
/// aborted with a reason the guest can log), and each path in
/// `files.send_files` is offered host -> guest one at a time
/// after the hello, streaming on the guest's accept and
/// counting as sent only on its `FileStored`. A guest abort
/// of a sent file is recorded and the next file is offered;
/// it does not kill the session. Receiver storage/digest
/// failures abort that transfer, not the session; protocol
/// violations still end it.
pub fn serve_session_with_files<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    policy: &ClipboardPolicy,
    files: &ServeFileOptions,
    max_messages: usize,
    on_message: &mut dyn FnMut(&AgentMessage),
) -> Result<TransportReport, String> {
    // Open (and hash) send files before the session starts so
    // a bad path fails fast, not mid-handshake.
    let mut senders = Vec::new();
    for path in &files.send_files {
        senders.push(FileSender::open(path, files.policy.max_file_bytes)?);
    }
    let mut session = AgentSession::new();
    let mut state = ServeState {
        messages: 0,
        peak_windows: 0,
        files_received: Vec::new(),
        files_sent: Vec::new(),
        files_aborted: 0,
    };
    let result = serve_loop(
        reader,
        writer,
        policy,
        files,
        senders,
        max_messages,
        on_message,
        &mut session,
        &mut state,
    );
    match result {
        Ok(clean_close) => Ok(TransportReport {
            messages: state.messages,
            negotiated_caps: session.negotiated_caps(),
            peak_windows: state.peak_windows,
            clean_close,
            final_state: session.state(),
            files_received: state.files_received,
            files_sent: state.files_sent,
            files_aborted: state.files_aborted,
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

#[derive(Default)]
struct ServeState {
    messages: usize,
    peak_windows: usize,
    files_received: Vec<String>,
    files_sent: Vec<String>,
    files_aborted: usize,
}

#[allow(clippy::too_many_arguments)]
fn serve_loop<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    policy: &ClipboardPolicy,
    files: &ServeFileOptions,
    mut senders: Vec<FileSender>,
    max_messages: usize,
    on_message: &mut dyn FnMut(&AgentMessage),
    session: &mut AgentSession,
    state: &mut ServeState,
) -> Result<bool, String> {
    let mut receivers: BTreeMap<u32, FileReceiver> = BTreeMap::new();
    // Host -> guest send queue: one active transfer at a time,
    // offered after the hello-ack. Ids start high so they do
    // not collide with a guest that counts from 1 (collision
    // is still validated, never assumed away).
    let mut next_send_id: u32 = 0x8000_0000;
    let mut active_send: Option<(u32, FileSender)> = None;
    let mut send_queue: std::collections::VecDeque<FileSender> = senders.drain(..).collect();

    loop {
        if state.messages >= max_messages {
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
        let ack = session.accept(&msg, policy, &files.policy)?;
        state.messages += 1;
        state.peak_windows = state.peak_windows.max(session.open_windows());
        on_message(&msg);
        if let Some(ack) = ack {
            send(writer, &ack)?;
        }

        match &msg {
            AgentMessage::FileOffer {
                transfer_id,
                name,
                size,
                sha256,
                ..
            } => {
                let reply = match &files.inbox {
                    Some(inbox) => match FileReceiver::begin(
                        inbox,
                        *transfer_id,
                        name,
                        *size,
                        *sha256,
                        files.policy.max_file_bytes,
                    ) {
                        Ok(receiver) => {
                            session.accept_file_transfer(*transfer_id)?;
                            receivers.insert(*transfer_id, receiver);
                            AgentMessage::FileAccept {
                                transfer_id: *transfer_id,
                            }
                        }
                        Err(reason) => {
                            session.abort_file_transfer(*transfer_id);
                            state.files_aborted += 1;
                            AgentMessage::FileAbort {
                                transfer_id: *transfer_id,
                                reason: reason.chars().take(200).collect(),
                            }
                        }
                    },
                    None => {
                        session.abort_file_transfer(*transfer_id);
                        state.files_aborted += 1;
                        AgentMessage::FileAbort {
                            transfer_id: *transfer_id,
                            reason: "no file inbox configured".into(),
                        }
                    }
                };
                send(writer, &reply)?;
            }
            AgentMessage::FileChunk {
                transfer_id,
                offset,
                data,
            } => {
                if let Some(receiver) = receivers.get_mut(transfer_id) {
                    if let Err(reason) = receiver.write_chunk(*offset, data) {
                        if let Some(receiver) = receivers.remove(transfer_id) {
                            receiver.abort();
                        }
                        session.abort_file_transfer(*transfer_id);
                        state.files_aborted += 1;
                        send(
                            writer,
                            &AgentMessage::FileAbort {
                                transfer_id: *transfer_id,
                                reason: reason.chars().take(200).collect(),
                            },
                        )?;
                    }
                }
            }
            AgentMessage::FileComplete { transfer_id } => {
                if let Some(receiver) = receivers.remove(transfer_id) {
                    let name = receiver.name().to_string();
                    let reply = match receiver.finish() {
                        Ok(_) => {
                            state.files_received.push(name);
                            AgentMessage::FileStored {
                                transfer_id: *transfer_id,
                            }
                        }
                        Err(reason) => {
                            state.files_aborted += 1;
                            AgentMessage::FileAbort {
                                transfer_id: *transfer_id,
                                reason: reason.chars().take(200).collect(),
                            }
                        }
                    };
                    send(writer, &reply)?;
                }
            }
            AgentMessage::FileAccept { transfer_id } => {
                if let Some((active_id, sender)) = &mut active_send {
                    if *active_id == *transfer_id {
                        while let Some(chunk) = sender.next_chunk(*transfer_id) {
                            let chunk = chunk?;
                            if let AgentMessage::FileChunk { data, .. } = &chunk {
                                session.note_file_chunk_sent(*transfer_id, data.len() as u64)?;
                            }
                            send(writer, &chunk)?;
                        }
                        session.note_file_complete_sent(*transfer_id)?;
                        send(
                            writer,
                            &AgentMessage::FileComplete {
                                transfer_id: *transfer_id,
                            },
                        )?;
                    }
                }
            }
            AgentMessage::FileStored { transfer_id } => {
                if let Some((active_id, sender)) = &active_send {
                    if *active_id == *transfer_id {
                        state.files_sent.push(sender.name().to_string());
                        active_send = None;
                    }
                }
            }
            AgentMessage::FileAbort { transfer_id, .. } => {
                if let Some(receiver) = receivers.remove(transfer_id) {
                    receiver.abort();
                }
                if let Some((active_id, _)) = &active_send {
                    if *active_id == *transfer_id {
                        active_send = None;
                    }
                }
                state.files_aborted += 1;
            }
            _ => {}
        }

        // Offer the next queued host -> guest file once the
        // session is ready and no send is active.
        if session.state() == SessionState::Ready && active_send.is_none() {
            if let Some(sender) = send_queue.pop_front() {
                let id = next_send_id;
                next_send_id = next_send_id.wrapping_add(1);
                session.note_file_offer_sent(id, sender.size(), &files.policy)?;
                let offer = sender.offer(id, false);
                send(writer, &offer)?;
                active_send = Some((id, sender));
            }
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

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-guest-transport-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn file_options(inbox: Option<PathBuf>, send_files: Vec<PathBuf>) -> ServeFileOptions {
        ServeFileOptions {
            policy: FileTransferPolicy::permissive(),
            inbox,
            send_files,
        }
    }

    #[test]
    fn guest_file_received_into_inbox_and_confirmed() {
        let inbox = temp_dir("inbox");
        let data = b"guest bytes over the wire".to_vec();
        let inbound = stream(&[
            hello(),
            AgentMessage::FileOffer {
                transfer_id: 1,
                guest_to_host: true,
                name: "note.txt".into(),
                size: data.len() as u64,
                sha256: crate::file_transfer::sha256(&data),
            },
            AgentMessage::FileChunk {
                transfer_id: 1,
                offset: 0,
                data: data.clone(),
            },
            AgentMessage::FileComplete { transfer_id: 1 },
            AgentMessage::Shutdown {
                reason: "done".into(),
            },
        ]);
        let mut reader = Cursor::new(inbound);
        let mut writer: Vec<u8> = Vec::new();
        let report = serve_session_with_files(
            &mut reader,
            &mut writer,
            &policy(),
            &file_options(Some(inbox.clone()), Vec::new()),
            DEFAULT_MAX_MESSAGES,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(report.files_received, vec!["note.txt".to_string()]);
        assert_eq!(report.files_aborted, 0);
        assert_eq!(std::fs::read(inbox.join("note.txt")).unwrap(), data);
        let replies = crate::guest_agent::decode_stream(&writer).unwrap();
        assert!(matches!(replies[0], AgentMessage::HelloAck { .. }));
        assert!(matches!(
            replies[1],
            AgentMessage::FileAccept { transfer_id: 1 }
        ));
        assert!(matches!(
            replies[2],
            AgentMessage::FileStored { transfer_id: 1 }
        ));
        let _ = std::fs::remove_dir_all(&inbox);
    }

    #[test]
    fn guest_file_aborted_without_inbox_or_on_digest_mismatch() {
        let data = b"abc".to_vec();
        let offer = AgentMessage::FileOffer {
            transfer_id: 1,
            guest_to_host: true,
            name: "a.bin".into(),
            size: 3,
            sha256: crate::file_transfer::sha256(b"xyz"),
        };
        // No inbox: offer aborted, session continues to shutdown.
        let inbound = stream(&[
            hello(),
            offer.clone(),
            AgentMessage::Shutdown {
                reason: "done".into(),
            },
        ]);
        let mut reader = Cursor::new(inbound);
        let mut writer: Vec<u8> = Vec::new();
        let report = serve_session_with_files(
            &mut reader,
            &mut writer,
            &policy(),
            &file_options(None, Vec::new()),
            DEFAULT_MAX_MESSAGES,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(report.files_aborted, 1);
        assert!(report.files_received.is_empty());
        let replies = crate::guest_agent::decode_stream(&writer).unwrap();
        assert!(matches!(
            &replies[1],
            AgentMessage::FileAbort { reason, .. } if reason.contains("no file inbox")
        ));
        // Digest mismatch: chunks accepted, complete rejected,
        // nothing stored, session still clean.
        let inbox = temp_dir("mismatch");
        let inbound = stream(&[
            hello(),
            offer,
            AgentMessage::FileChunk {
                transfer_id: 1,
                offset: 0,
                data,
            },
            AgentMessage::FileComplete { transfer_id: 1 },
            AgentMessage::Shutdown {
                reason: "done".into(),
            },
        ]);
        let mut reader = Cursor::new(inbound);
        let mut writer: Vec<u8> = Vec::new();
        let report = serve_session_with_files(
            &mut reader,
            &mut writer,
            &policy(),
            &file_options(Some(inbox.clone()), Vec::new()),
            DEFAULT_MAX_MESSAGES,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(report.files_aborted, 1);
        assert!(report.clean_close);
        assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&inbox);
    }

    #[test]
    fn host_file_offered_and_counted_sent_on_stored() {
        let dir = temp_dir("send");
        let path = dir.join("host.bin");
        let data: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        // Guest script: hello, accept the host offer (id starts
        // at 0x8000_0000), confirm stored, shutdown. The host
        // streams chunks between accept and stored; the stream
        // fixture pre-scripts the replies in order.
        let inbound = stream(&[
            hello(),
            AgentMessage::FileAccept {
                transfer_id: 0x8000_0000,
            },
            AgentMessage::FileStored {
                transfer_id: 0x8000_0000,
            },
            AgentMessage::Shutdown {
                reason: "done".into(),
            },
        ]);
        let mut reader = Cursor::new(inbound);
        let mut writer: Vec<u8> = Vec::new();
        let report = serve_session_with_files(
            &mut reader,
            &mut writer,
            &policy(),
            &file_options(None, vec![path]),
            DEFAULT_MAX_MESSAGES,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(report.files_sent, vec!["host.bin".to_string()]);
        let frames = crate::guest_agent::decode_stream(&writer).unwrap();
        // ack, offer, chunk(s), complete.
        assert!(matches!(frames[0], AgentMessage::HelloAck { .. }));
        match &frames[1] {
            AgentMessage::FileOffer {
                transfer_id,
                guest_to_host,
                name,
                size,
                sha256,
            } => {
                assert_eq!(*transfer_id, 0x8000_0000);
                assert!(!guest_to_host);
                assert_eq!(name, "host.bin");
                assert_eq!(*size, data.len() as u64);
                assert_eq!(*sha256, crate::file_transfer::sha256(&data));
            }
            other => panic!("expected offer, got {}", other.describe()),
        }
        let mut reassembled = Vec::new();
        for frame in &frames[2..] {
            if let AgentMessage::FileChunk { data, .. } = frame {
                reassembled.extend_from_slice(data);
            }
        }
        assert_eq!(reassembled, data);
        assert!(matches!(
            frames.last().unwrap(),
            AgentMessage::FileComplete { .. }
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
