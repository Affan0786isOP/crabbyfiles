//! Guest-side agent daemon (Leap 8): the long-running half of
//! the guest-agent protocol that `docs/COMPATIBILITY.md` listed
//! as owed. `guest_agent_client.rs` speaks the protocol as a
//! one-shot scripted client; this module is the session loop a
//! real guest runs: handshake, heartbeat, window/clipboard
//! change announcements, inbound host clipboard/shutdown
//! handling, over any byte stream — a Unix socket (host-side
//! `guest-agent serve` during development) or the virtio-serial
//! device (`/dev/virtio-ports/org.crabbyfiles.guest-agent.0`)
//! inside a guest.
//!
//! Honest capability model: the agent only offers caps it can
//! actually serve in this build. Heartbeat is always real.
//! Window enumeration and clipboard access need a display
//! protocol implementation this pure-std build does not have,
//! so they are served through explicit operator seams — a
//! windows feed file an external enumerator maintains, and a
//! clipboard file a guest clipboard bridge syncs — and the
//! corresponding cap is offered only when its seam is
//! configured. With no seams the agent honestly offers
//! heartbeat only; it never invents windows or clipboard
//! contents. Drag-and-drop is not offered (no source), and
//! inbound drag-drop offers are recorded, never materialized
//! as files. Evidence is fixture hosts over real sockets;
//! no live guest channel has been verified.

use crate::guest_agent::{caps, AgentMessage, ClipboardFormat, MAX_TITLE_BYTES, MAX_WINDOWS};
use crate::guest_agent_client::{read_frame, write_frame, ClientSession, FrameReadError};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Default virtio-serial port name planned by
/// `virtio_serial.rs`; inside a Linux guest udev exposes it
/// under `/dev/virtio-ports/`.
pub const VIRTIO_PORT_NAME: &str = "org.crabbyfiles.guest-agent.0";
pub const DEFAULT_DEVICE_PATH: &str = "/dev/virtio-ports/org.crabbyfiles.guest-agent.0";

/// Windows feed / clipboard seam file caps. The feed is one
/// line per window, so 256 KiB is far past `MAX_WINDOWS`
/// titles; clipboard matches the protocol ceiling.
pub const MAX_FEED_BYTES: u64 = 256 * 1024;
pub const MAX_CLIPBOARD_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug)]
pub struct GuestAgentConfig {
    pub agent_name: String,
    /// Operator-maintained windows feed (see
    /// [`parse_windows_feed`]). `None` = windows cap not
    /// offered.
    pub windows_feed: Option<PathBuf>,
    /// Clipboard bridge file. `None` = clipboard cap not
    /// offered.
    pub clipboard_file: Option<PathBuf>,
    pub heartbeat_interval: Duration,
    pub poll_interval: Duration,
    /// Stop cleanly after this long (`None` = run until host
    /// shutdown, EOF, or error). Bounds test/operator runs.
    pub max_runtime: Option<Duration>,
}

impl Default for GuestAgentConfig {
    fn default() -> Self {
        Self {
            agent_name: "crabby-guest-agent".into(),
            windows_feed: None,
            clipboard_file: None,
            heartbeat_interval: Duration::from_secs(5),
            poll_interval: Duration::from_millis(250),
            max_runtime: None,
        }
    }
}

/// Caps this configuration can honestly serve.
pub fn offered_caps(config: &GuestAgentConfig) -> u32 {
    let mut offered = caps::HEARTBEAT;
    if config.windows_feed.is_some() {
        offered |= caps::WINDOWS;
    }
    if config.clipboard_file.is_some() {
        offered |= caps::CLIPBOARD;
    }
    offered
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayKind {
    Wayland,
    X11,
    None,
}

impl DisplayKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wayland => "wayland",
            Self::X11 => "x11",
            Self::None => "none",
        }
    }
}

/// What the guest environment actually offers, probed without
/// connecting anything. Display presence is reported for
/// operator visibility; it does not by itself enable the
/// windows/clipboard caps (no display protocol in this
/// build — see module docs).
#[derive(Clone, Debug)]
pub struct GuestEnvironment {
    pub display: DisplayKind,
    pub virtio_port: Option<PathBuf>,
}

pub fn probe_environment() -> GuestEnvironment {
    let display = if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        DisplayKind::Wayland
    } else if std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()) {
        DisplayKind::X11
    } else {
        DisplayKind::None
    };
    let device = PathBuf::from(DEFAULT_DEVICE_PATH);
    let virtio_port = device.exists().then_some(device);
    GuestEnvironment {
        display,
        virtio_port,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestWindow {
    pub id: u32,
    pub title: String,
    pub focused: bool,
}

/// Parse the windows feed: one window per line,
/// `id<TAB>title` or `id<TAB>title<TAB>focused`. Blank lines
/// and `#` comments are skipped. Duplicate ids, more than
/// `MAX_WINDOWS` windows, more than one focused window, and
/// titles the wire protocol would refuse are errors — the
/// daemon keeps its last good state on a feed error instead
/// of announcing garbage.
pub fn parse_windows_feed(text: &str) -> Result<Vec<GuestWindow>, String> {
    let mut windows: Vec<GuestWindow> = Vec::new();
    let mut focused_seen = false;
    for (index, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split('\t');
        let id_part = parts.next().unwrap_or("");
        let title = parts
            .next()
            .ok_or_else(|| format!("feed line {}: missing title", index + 1))?;
        let focused = match parts.next() {
            None => false,
            Some("focused") => true,
            Some(other) => {
                return Err(format!(
                    "feed line {}: unknown third field {other:?} (want \"focused\")",
                    index + 1
                ))
            }
        };
        if parts.next().is_some() {
            return Err(format!("feed line {}: too many fields", index + 1));
        }
        let id: u32 = id_part
            .parse()
            .map_err(|_| format!("feed line {}: bad window id {id_part:?}", index + 1))?;
        if title.len() > MAX_TITLE_BYTES {
            return Err(format!(
                "feed line {}: title is {} bytes, over the {MAX_TITLE_BYTES}-byte cap",
                index + 1,
                title.len()
            ));
        }
        if windows.iter().any(|w| w.id == id) {
            return Err(format!("feed line {}: duplicate window id {id}", index + 1));
        }
        if focused {
            if focused_seen {
                return Err(format!(
                    "feed line {}: more than one focused window",
                    index + 1
                ));
            }
            focused_seen = true;
        }
        windows.push(GuestWindow {
            id,
            title: title.to_string(),
            focused,
        });
        if windows.len() > MAX_WINDOWS {
            return Err(format!("feed lists over the {MAX_WINDOWS} window cap"));
        }
    }
    Ok(windows)
}

/// Window lifecycle messages turning `old` into `new`: closes
/// first (gone or retitled — the protocol has no retitle, so
/// a title change is close+open), then opens, then focus.
pub fn diff_windows(old: &[GuestWindow], new: &[GuestWindow]) -> Vec<AgentMessage> {
    let old_by_id: BTreeMap<u32, &GuestWindow> = old.iter().map(|w| (w.id, w)).collect();
    let new_by_id: BTreeMap<u32, &GuestWindow> = new.iter().map(|w| (w.id, w)).collect();
    let mut msgs = Vec::new();
    for w in old {
        match new_by_id.get(&w.id) {
            None => msgs.push(AgentMessage::WindowClosed { id: w.id }),
            Some(n) if n.title != w.title => msgs.push(AgentMessage::WindowClosed { id: w.id }),
            Some(_) => {}
        }
    }
    for w in new {
        match old_by_id.get(&w.id) {
            None => msgs.push(AgentMessage::WindowOpened {
                id: w.id,
                title: w.title.clone(),
            }),
            Some(o) if o.title != w.title => msgs.push(AgentMessage::WindowOpened {
                id: w.id,
                title: w.title.clone(),
            }),
            Some(_) => {}
        }
    }
    let old_focus = old.iter().find(|w| w.focused).map(|w| w.id);
    let new_focus = new.iter().find(|w| w.focused).map(|w| w.id);
    if let Some(id) = new_focus {
        if old_focus != Some(id) {
            msgs.push(AgentMessage::WindowFocused { id });
        }
    }
    msgs
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndReason {
    HostShutdown,
    HostError,
    HostClosed,
    MaxRuntime,
}

impl EndReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::HostShutdown => "host-shutdown",
            Self::HostError => "host-error",
            Self::HostClosed => "host-closed",
            Self::MaxRuntime => "max-runtime",
        }
    }
}

#[derive(Debug)]
pub struct GuestAgentReport {
    pub offered_caps: u32,
    pub negotiated_caps: u32,
    pub clipboard_max_bytes: u32,
    pub heartbeats_sent: u64,
    pub window_messages_sent: u64,
    pub clipboard_sent: u64,
    pub clipboard_received: u64,
    pub drag_offers_received: u64,
    pub feed_errors: u64,
    pub end_reason: EndReason,
}

fn read_seam_file(path: &Path, cap: u64) -> Result<Vec<u8>, String> {
    let file = crate::textfmt::open_regular_file(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let mut buf = Vec::new();
    file.take(cap + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if buf.len() as u64 > cap {
        return Err(format!(
            "{} is over the {cap}-byte seam cap; refusing whole",
            path.display()
        ));
    }
    Ok(buf)
}

fn read_windows_feed(path: &Path) -> Result<Vec<GuestWindow>, String> {
    let bytes = read_seam_file(path, MAX_FEED_BYTES)?;
    let text =
        String::from_utf8(bytes).map_err(|_| format!("{} is not valid UTF-8", path.display()))?;
    parse_windows_feed(&text)
}

/// Atomically replace the clipboard seam file with inbound
/// host clipboard bytes: temp file in the same directory,
/// 0600 on Unix, rename over. A symlinked parent component
/// is refused so a planted link cannot redirect the write;
/// the seam file itself is replaced by rename, never
/// followed.
fn write_clipboard_file(path: &Path, data: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    crate::detection::refuse_symlinked_dir_components(parent, "clipboard file parent directory")?;
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("{} has no file name", path.display()))?
        .to_string_lossy();
    let tmp = parent.join(format!(".{file_name}.crabby-tmp-{}", std::process::id()));
    let write_tmp = |tmp: &Path| -> Result<(), String> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(tmp)
            .map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
        f.write_all(data)
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        f.sync_all()
            .map_err(|e| format!("cannot sync {}: {e}", tmp.display()))?;
        Ok(())
    };
    if let Err(e) = write_tmp(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot replace {}: {e}", path.display())
    })
}

enum Inbound {
    Message(AgentMessage),
    Closed,
    Failed(String),
}

/// Run one guest-agent session over an already-connected
/// stream split into reader/writer halves (Unix socket
/// `try_clone`, virtio-serial device `try_clone`, or a test
/// pipe). Handshakes, announces the initial window/clipboard
/// state for negotiated caps, then loops: heartbeat on
/// interval, seam polling for changes, inbound host messages
/// validated by [`ClientSession`] before anything is acted
/// on. Ends on host shutdown/error, clean EOF, or
/// `max_runtime`; protocol violations by the host are
/// errors, never silently absorbed.
pub fn run_guest_agent<R, W>(
    mut reader: R,
    mut writer: W,
    config: &GuestAgentConfig,
) -> Result<GuestAgentReport, String>
where
    R: Read + Send + 'static,
    W: Write,
{
    if config.heartbeat_interval.is_zero() || config.poll_interval.is_zero() {
        return Err("heartbeat and poll intervals must be non-zero".into());
    }
    // Validate seams before connecting the session so a bad
    // feed/clipboard path fails fast, not mid-handshake.
    let mut windows: Vec<GuestWindow> = Vec::new();
    if let Some(feed) = &config.windows_feed {
        windows = read_windows_feed(feed)?;
    }
    let mut clipboard_state: Option<Vec<u8>> = None;
    if let Some(file) = &config.clipboard_file {
        // A missing clipboard file is an empty clipboard, not
        // an error: the bridge may create it later. Present
        // but non-regular/oversize is an error.
        match read_seam_file(file, MAX_CLIPBOARD_FILE_BYTES) {
            Ok(bytes) => clipboard_state = Some(bytes),
            Err(_) if !file.exists() => clipboard_state = None,
            Err(e) => return Err(e),
        }
    }

    let offered = offered_caps(config);
    let mut session = ClientSession::new(offered);
    let hello = session.hello(&config.agent_name)?;

    let (tx, rx) = mpsc::channel::<Inbound>();
    std::thread::spawn(move || loop {
        match read_frame(&mut reader) {
            Ok(Some(msg)) => {
                if tx.send(Inbound::Message(msg)).is_err() {
                    break;
                }
            }
            Ok(None) => {
                let _ = tx.send(Inbound::Closed);
                break;
            }
            Err(FrameReadError::Timeout { partial: false }) => continue,
            Err(e) => {
                let _ = tx.send(Inbound::Failed(e.into_message()));
                break;
            }
        }
    });

    write_frame(&mut writer, &hello)?;
    let started = Instant::now();
    let handshake_deadline = started + Duration::from_secs(30);
    let ack = loop {
        let remaining = handshake_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("timed out waiting for host hello-ack".into());
        }
        match rx.recv_timeout(remaining) {
            Ok(Inbound::Message(msg)) => break msg,
            Ok(Inbound::Closed) => return Err("host closed the connection before hello-ack".into()),
            Ok(Inbound::Failed(e)) => return Err(e),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err("timed out waiting for host hello-ack".into())
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("host closed the connection before hello-ack".into())
            }
        }
    };
    session.accept_ack(&ack)?;
    let negotiated = session.negotiated_caps().unwrap_or(0);

    let mut report = GuestAgentReport {
        offered_caps: offered,
        negotiated_caps: negotiated,
        clipboard_max_bytes: session.clipboard_max_bytes(),
        heartbeats_sent: 0,
        window_messages_sent: 0,
        clipboard_sent: 0,
        clipboard_received: 0,
        drag_offers_received: 0,
        feed_errors: 0,
        end_reason: EndReason::HostClosed,
    };

    let send =
        |writer: &mut W, session: &mut ClientSession, msg: &AgentMessage| -> Result<(), String> {
            session.check_outbound(msg)?;
            write_frame(writer, msg)
        };

    // Initial state announcement for negotiated caps.
    if negotiated & caps::WINDOWS != 0 {
        for msg in diff_windows(&[], &windows) {
            send(&mut writer, &mut session, &msg)?;
            report.window_messages_sent += 1;
        }
    }
    let mut last_clipboard_sent: Option<Vec<u8>> = None;
    if negotiated & caps::CLIPBOARD != 0 {
        if let Some(bytes) = &clipboard_state {
            if !bytes.is_empty() && bytes.len() <= session.clipboard_max_bytes() as usize {
                send(
                    &mut writer,
                    &mut session,
                    &AgentMessage::Clipboard {
                        guest_to_host: true,
                        format: ClipboardFormat::Text,
                        data: bytes.clone(),
                    },
                )?;
                report.clipboard_sent += 1;
                last_clipboard_sent = Some(bytes.clone());
            }
        }
    }

    let mut heartbeat_seq: u64 = 0;
    let mut next_heartbeat = Instant::now() + config.heartbeat_interval;
    // Send the first heartbeat promptly so the host sees
    // liveness without waiting a full interval.
    if negotiated & caps::HEARTBEAT != 0 {
        heartbeat_seq += 1;
        send(
            &mut writer,
            &mut session,
            &AgentMessage::Heartbeat { seq: heartbeat_seq },
        )?;
        report.heartbeats_sent += 1;
    }

    loop {
        if let Some(max) = config.max_runtime {
            if started.elapsed() >= max {
                report.end_reason = EndReason::MaxRuntime;
                break;
            }
        }
        match rx.recv_timeout(config.poll_interval) {
            Ok(Inbound::Message(msg)) => {
                let is_shutdown = matches!(msg, AgentMessage::Shutdown { .. });
                let is_error = matches!(msg, AgentMessage::Error { .. });
                session.accept_inbound(&msg)?;
                match &msg {
                    AgentMessage::Clipboard { data, .. } => {
                        if let Some(file) = &config.clipboard_file {
                            write_clipboard_file(file, data)?;
                            clipboard_state = Some(data.clone());
                            // Echo suppression: what the host
                            // just gave us is not re-announced
                            // as a guest clipboard change.
                            last_clipboard_sent = Some(data.clone());
                            report.clipboard_received += 1;
                        }
                    }
                    AgentMessage::DragDropOffer { .. } => {
                        // Names only; nothing is materialized
                        // in the guest filesystem.
                        report.drag_offers_received += 1;
                    }
                    _ => {}
                }
                if is_shutdown {
                    report.end_reason = EndReason::HostShutdown;
                    break;
                }
                if is_error {
                    report.end_reason = EndReason::HostError;
                    break;
                }
            }
            Ok(Inbound::Closed) => {
                report.end_reason = EndReason::HostClosed;
                break;
            }
            Ok(Inbound::Failed(e)) => return Err(e),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                report.end_reason = EndReason::HostClosed;
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }

        if negotiated & caps::HEARTBEAT != 0 && Instant::now() >= next_heartbeat {
            heartbeat_seq += 1;
            send(
                &mut writer,
                &mut session,
                &AgentMessage::Heartbeat { seq: heartbeat_seq },
            )?;
            report.heartbeats_sent += 1;
            next_heartbeat = Instant::now() + config.heartbeat_interval;
        }

        if negotiated & caps::WINDOWS != 0 {
            if let Some(feed) = &config.windows_feed {
                match read_windows_feed(feed) {
                    Ok(current) => {
                        if current != windows {
                            for msg in diff_windows(&windows, &current) {
                                send(&mut writer, &mut session, &msg)?;
                                report.window_messages_sent += 1;
                            }
                            windows = current;
                        }
                    }
                    Err(_) => {
                        // Keep last good state; a torn feed
                        // write must not flap every window.
                        report.feed_errors += 1;
                    }
                }
            }
        }

        if negotiated & caps::CLIPBOARD != 0 {
            if let Some(file) = &config.clipboard_file {
                match read_seam_file(file, MAX_CLIPBOARD_FILE_BYTES) {
                    Ok(bytes) => {
                        let changed = last_clipboard_sent.as_deref() != Some(bytes.as_slice())
                            && clipboard_state.as_deref() != Some(bytes.as_slice());
                        if changed {
                            if bytes.len() <= session.clipboard_max_bytes() as usize
                                && session.clipboard_max_bytes() > 0
                            {
                                send(
                                    &mut writer,
                                    &mut session,
                                    &AgentMessage::Clipboard {
                                        guest_to_host: true,
                                        format: ClipboardFormat::Text,
                                        data: bytes.clone(),
                                    },
                                )?;
                                report.clipboard_sent += 1;
                                last_clipboard_sent = Some(bytes.clone());
                            }
                            clipboard_state = Some(bytes);
                        }
                    }
                    Err(_) if !file.exists() => {}
                    Err(_) => {
                        report.feed_errors += 1;
                    }
                }
            }
        }
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guest_agent::PROTOCOL_VERSION;

    #[test]
    fn feed_parse_accepts_and_refuses() {
        let ok = parse_windows_feed("# comment\n1\tEditor\n2\tTerminal\tfocused\n").unwrap();
        assert_eq!(ok.len(), 2);
        assert!(ok[1].focused);
        assert!(parse_windows_feed("1\tA\n1\tB\n").is_err(), "duplicate id");
        assert!(parse_windows_feed("x\tA\n").is_err(), "bad id");
        assert!(parse_windows_feed("1\n").is_err(), "missing title");
        assert!(parse_windows_feed("1\tA\tfocused\n2\tB\tfocused\n").is_err());
        assert!(parse_windows_feed("1\tA\tbogus\n").is_err());
        assert!(parse_windows_feed(&format!("1\t{}\n", "x".repeat(MAX_TITLE_BYTES + 1))).is_err());
        assert_eq!(parse_windows_feed("").unwrap().len(), 0);
    }

    #[test]
    fn diff_covers_open_close_retitle_focus() {
        let old = vec![
            GuestWindow {
                id: 1,
                title: "A".into(),
                focused: true,
            },
            GuestWindow {
                id: 2,
                title: "B".into(),
                focused: false,
            },
        ];
        let new = vec![
            GuestWindow {
                id: 1,
                title: "A2".into(),
                focused: false,
            },
            GuestWindow {
                id: 3,
                title: "C".into(),
                focused: true,
            },
        ];
        let msgs = diff_windows(&old, &new);
        assert_eq!(
            msgs,
            vec![
                AgentMessage::WindowClosed { id: 1 },
                AgentMessage::WindowClosed { id: 2 },
                AgentMessage::WindowOpened {
                    id: 1,
                    title: "A2".into()
                },
                AgentMessage::WindowOpened {
                    id: 3,
                    title: "C".into()
                },
                AgentMessage::WindowFocused { id: 3 },
            ]
        );
        assert!(diff_windows(&old, &old).is_empty());
    }

    #[test]
    fn offered_caps_reflect_seams_only() {
        let bare = GuestAgentConfig::default();
        assert_eq!(offered_caps(&bare), caps::HEARTBEAT);
        let full = GuestAgentConfig {
            windows_feed: Some(PathBuf::from("/tmp/feed")),
            clipboard_file: Some(PathBuf::from("/tmp/clip")),
            ..GuestAgentConfig::default()
        };
        assert_eq!(
            offered_caps(&full),
            caps::HEARTBEAT | caps::WINDOWS | caps::CLIPBOARD
        );
    }

    #[cfg(unix)]
    #[test]
    fn session_loop_against_fake_host() {
        use crate::guest_agent::{decode_frame, encode_message};
        use std::os::unix::net::UnixStream;

        let dir =
            std::env::temp_dir().join(format!("crabby-guest-agent-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let feed = dir.join("windows.txt");
        let clip = dir.join("clipboard.txt");
        std::fs::write(&feed, "7\tEditor\tfocused\n").unwrap();
        std::fs::write(&clip, "hello from guest").unwrap();

        let (host, guest) = UnixStream::pair().unwrap();
        let config = GuestAgentConfig {
            windows_feed: Some(feed.clone()),
            clipboard_file: Some(clip.clone()),
            heartbeat_interval: Duration::from_millis(50),
            poll_interval: Duration::from_millis(10),
            max_runtime: Some(Duration::from_secs(10)),
            ..GuestAgentConfig::default()
        };
        let guest_reader = guest.try_clone().unwrap();
        let agent = std::thread::spawn(move || run_guest_agent(guest_reader, guest, &config));

        let mut host_read = host.try_clone().unwrap();
        let mut host_write = host;
        let read_msg = |stream: &mut UnixStream| -> AgentMessage {
            let mut header = [0u8; 4];
            stream.read_exact(&mut header).unwrap();
            let len = u32::from_le_bytes(header) as usize;
            let mut buf = header.to_vec();
            buf.resize(4 + len, 0);
            stream.read_exact(&mut buf[4..]).unwrap();
            decode_frame(&buf).unwrap().0
        };

        // Hello offers exactly the seam-backed caps.
        match read_msg(&mut host_read) {
            AgentMessage::Hello { caps: offered, .. } => {
                assert_eq!(offered, caps::HEARTBEAT | caps::WINDOWS | caps::CLIPBOARD)
            }
            other => panic!("expected hello, got {}", other.describe()),
        }
        let ack = AgentMessage::HelloAck {
            version: PROTOCOL_VERSION,
            caps: caps::HEARTBEAT | caps::WINDOWS | caps::CLIPBOARD,
            clipboard_max_bytes: 1024,
        };
        host_write
            .write_all(&encode_message(&ack).unwrap())
            .unwrap();

        // Initial announcement: window open + focus, clipboard,
        // first heartbeat (order: windows, clipboard, heartbeat).
        let mut seen = Vec::new();
        for _ in 0..4 {
            seen.push(read_msg(&mut host_read).describe());
        }
        assert!(
            seen.iter().any(|s| s.contains("window-opened id=7")),
            "{seen:?}"
        );
        assert!(
            seen.iter().any(|s| s.contains("window-focused id=7")),
            "{seen:?}"
        );
        assert!(
            seen.iter().any(|s| s.contains("clipboard guest->host")),
            "{seen:?}"
        );
        assert!(seen.iter().any(|s| s.contains("heartbeat")), "{seen:?}");

        // Host clipboard lands in the seam file, not echoed back.
        let inbound = AgentMessage::Clipboard {
            guest_to_host: false,
            format: ClipboardFormat::Text,
            data: b"from host".to_vec(),
        };
        host_write
            .write_all(&encode_message(&inbound).unwrap())
            .unwrap();
        // Guest clipboard change is announced.
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(std::fs::read(&clip).unwrap(), b"from host");
        std::fs::write(&clip, "guest again").unwrap();

        // Feed change: window closes.
        std::fs::write(&feed, "").unwrap();

        // Collect until we see the clipboard + close, then shut down.
        host_read
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut got_clip = false;
        let mut got_close = false;
        for _ in 0..40 {
            if got_clip && got_close {
                break;
            }
            match read_msg(&mut host_read) {
                AgentMessage::Clipboard { data, .. } => {
                    assert_eq!(data, b"guest again");
                    got_clip = true;
                }
                AgentMessage::WindowClosed { id: 7 } => got_close = true,
                AgentMessage::Heartbeat { .. } => {}
                other => panic!("unexpected {}", other.describe()),
            }
        }
        assert!(got_clip && got_close);

        let shutdown = AgentMessage::Shutdown {
            reason: "test done".into(),
        };
        host_write
            .write_all(&encode_message(&shutdown).unwrap())
            .unwrap();
        let report = agent.join().unwrap().unwrap();
        assert_eq!(report.end_reason, EndReason::HostShutdown);
        assert_eq!(report.clipboard_received, 1);
        assert_eq!(report.clipboard_sent, 2);
        assert!(report.heartbeats_sent >= 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn host_granting_unoffered_caps_is_refused() {
        use crate::guest_agent::encode_message;
        use std::os::unix::net::UnixStream;

        let (host, guest) = UnixStream::pair().unwrap();
        let config = GuestAgentConfig {
            max_runtime: Some(Duration::from_secs(5)),
            ..GuestAgentConfig::default()
        };
        let guest_reader = guest.try_clone().unwrap();
        let agent = std::thread::spawn(move || run_guest_agent(guest_reader, guest, &config));
        let mut host_read = host.try_clone().unwrap();
        let mut host_write = host;
        let mut header = [0u8; 4];
        host_read.read_exact(&mut header).unwrap();
        let len = u32::from_le_bytes(header) as usize;
        let mut buf = vec![0u8; len];
        host_read.read_exact(&mut buf).unwrap();
        // Bare config offers heartbeat only; host grants clipboard.
        let ack = AgentMessage::HelloAck {
            version: PROTOCOL_VERSION,
            caps: caps::HEARTBEAT | caps::CLIPBOARD,
            clipboard_max_bytes: 1024,
        };
        host_write
            .write_all(&encode_message(&ack).unwrap())
            .unwrap();
        let result = agent.join().unwrap();
        assert!(result.is_err(), "unoffered cap grant must refuse");
    }
}
