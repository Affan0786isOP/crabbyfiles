//! Native X11/EWMH window control (Leap 8): apply host
//! focus/close requests to guest windows directly, the
//! in-guest counterpart of the window-control seam.
//!
//! Until now the seam only recorded validated host requests
//! to a file for a sync script to apply with external tools
//! (`wmctrl`, `swaymsg`). This module speaks the X11 wire
//! protocol directly over the display's Unix socket — pure
//! std, no spawn, no libX11 — reusing the enumerator's
//! connection (`crate::x11_enum`) with its identical
//! local-only/auth rules, and sends the EWMH client messages
//! a window manager acts on: `_NET_ACTIVE_WINDOW` to focus,
//! `_NET_CLOSE_WINDOW` to close, both addressed to the root
//! window with `SubstructureRedirectMask |
//! SubstructureNotifyMask` as the spec requires.
//!
//! Honesty rules:
//! - An EWMH window manager is required. No
//!   `_NET_CLIENT_LIST` (atom or property) means the WM does
//!   not maintain one: that is an error naming the gap, not
//!   a silent no-op. A missing `_NET_ACTIVE_WINDOW` /
//!   `_NET_CLOSE_WINDOW` atom likewise errors by name, but
//!   only for actions actually requested.
//! - Only window ids the WM itself lists in
//!   `_NET_CLIENT_LIST` are acted on. An id not in the list
//!   is refused and counted, never guessed at or sent
//!   anyway; id 0 and the root window are refused outright.
//! - Sending is best-effort: the WM may ignore a request
//!   (focus-stealing prevention, a window that vanished
//!   mid-apply). `applied` counts messages the server
//!   accepted without error — confirmed by a sync barrier
//!   before returning — not windows proven focused or
//!   closed; the host confirms outcomes via the window
//!   announcements it already receives.
//! - Local displays only, exactly as enumeration: a TCP
//!   display is refused by name, never silently dialled, and
//!   the auth cookie is never printed or logged.
//! - Every read is bounded and timed by the shared
//!   connection; the request batch itself is capped at
//!   [`MAX_WINDOW_CONTROL_REQUESTS`].

#[cfg(unix)]
use crate::guest_agent::MAX_WINDOWS;
#[cfg(unix)]
use crate::x11_enum::{connect_x11, connect_x11_at, XConn};
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::time::Duration;

/// Ceiling on window-control requests per apply call, so a
/// caller cannot queue an unbounded control burst at a
/// guest. Matches the transport queue cap of the same name
/// in `crate::guest_transport`; the CLI enforces it as a
/// usage error.
pub const MAX_WINDOW_CONTROL_REQUESTS: usize = 64;

/// One window-control action: ask the guest window manager
/// to focus or close a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowControlAction {
    Focus,
    Close,
}

impl WindowControlAction {
    /// Parse the wire/CLI spelling: exactly `"focus"` or
    /// `"close"`, nothing else.
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "focus" => Ok(Self::Focus),
            "close" => Ok(Self::Close),
            other => Err(format!(
                "unknown window-control action {other:?}; expected \"focus\" or \"close\""
            )),
        }
    }

    /// The wire/CLI spelling of this action.
    pub fn label(self) -> &'static str {
        match self {
            Self::Focus => "focus",
            Self::Close => "close",
        }
    }
}

/// Outcome of one apply call. `applied` counts client
/// messages sent and confirmed error-free by the sync
/// barrier (the WM may still ignore them);
/// `refused_unknown` counts requests whose window id was
/// not in the WM's `_NET_CLIENT_LIST` and so were not sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowControlReport {
    pub applied: usize,
    pub refused_unknown: usize,
}

const OP_SEND_EVENT: u8 = 25;
const OP_GET_INPUT_FOCUS: u8 = 43;
const CLIENT_MESSAGE: u8 = 33;
/// `SubstructureNotifyMask | SubstructureRedirectMask`: the
/// event mask EWMH client messages to the root window must
/// carry for the window manager to receive them.
#[cfg(unix)]
const EWMH_EVENT_MASK: u32 = (1 << 19) | (1 << 20);

#[cfg(unix)]
const NO_CLIENT_LIST: &str =
    "window manager does not maintain _NET_CLIENT_LIST (no EWMH window list)";

/// Fail fast on a batch that can never be sent as asked —
/// over the request ceiling or a zero window id — before
/// connecting, so a bad batch never touches the display.
fn validate_requests(requests: &[(WindowControlAction, u32)]) -> Result<(), String> {
    if requests.len() > MAX_WINDOW_CONTROL_REQUESTS {
        return Err(format!(
            "{} window-control requests, over the {MAX_WINDOW_CONTROL_REQUESTS} cap",
            requests.len()
        ));
    }
    for (action, id) in requests {
        if *id == 0 {
            return Err(format!(
                "window-control {} request for window id 0",
                action.label()
            ));
        }
    }
    Ok(())
}

/// Apply focus/close `requests` (window ids as the guest
/// reported them) on the display named by `spec` (a
/// `DISPLAY` value), reading auth from `$XAUTHORITY` or
/// `~/.Xauthority`. An empty batch is a no-op success and
/// does not connect.
#[cfg(unix)]
pub fn apply_x11_window_control(
    spec: &str,
    requests: &[(WindowControlAction, u32)],
) -> Result<WindowControlReport, String> {
    validate_requests(requests)?;
    if requests.is_empty() {
        return Ok(WindowControlReport::default());
    }
    let (mut conn, root) = connect_x11(spec)?;
    apply_on_conn(&mut conn, root, requests)
}

#[cfg(not(unix))]
pub fn apply_x11_window_control(
    _spec: &str,
    _requests: &[(WindowControlAction, u32)],
) -> Result<WindowControlReport, String> {
    Err("X11 window control is only available on Unix guests".into())
}

/// Apply focus/close `requests` over an already-located X
/// socket. Split from [`apply_x11_window_control`] so tests
/// can point it at a fixture server.
#[cfg(unix)]
pub fn apply_x11_window_control_at(
    socket: &Path,
    screen: usize,
    cookie: Option<&[u8]>,
    timeout: Duration,
    requests: &[(WindowControlAction, u32)],
) -> Result<WindowControlReport, String> {
    validate_requests(requests)?;
    if requests.is_empty() {
        return Ok(WindowControlReport::default());
    }
    let (mut conn, root) = connect_x11_at(socket, screen, cookie, timeout)?;
    apply_on_conn(&mut conn, root, requests)
}

#[cfg(unix)]
fn apply_on_conn(
    conn: &mut XConn,
    root: u32,
    requests: &[(WindowControlAction, u32)],
) -> Result<WindowControlReport, String> {
    for (action, id) in requests {
        if *id == root {
            return Err(format!(
                "window-control {} request targets the root window {root:#x}; refusing",
                action.label()
            ));
        }
    }
    let client_list_atom = conn.intern_atom("_NET_CLIENT_LIST")?;
    let active_atom = conn.intern_atom("_NET_ACTIVE_WINDOW")?;
    let close_atom = conn.intern_atom("_NET_CLOSE_WINDOW")?;
    if client_list_atom == 0 {
        return Err(NO_CLIENT_LIST.into());
    }
    // Only the atoms for actions actually requested are
    // required: a close-only batch works on a WM that never
    // defined _NET_ACTIVE_WINDOW, and vice versa.
    for (action, atom, name) in [
        (
            WindowControlAction::Focus,
            active_atom,
            "_NET_ACTIVE_WINDOW",
        ),
        (WindowControlAction::Close, close_atom, "_NET_CLOSE_WINDOW"),
    ] {
        if atom == 0 && requests.iter().any(|(a, _)| *a == action) {
            return Err(format!(
                "window manager does not define {name} (no EWMH {} control)",
                action.label()
            ));
        }
    }

    let (format, _ty, value) =
        conn.get_property(root, client_list_atom, (MAX_WINDOWS as u32 + 64) * 4)?;
    if format != 32 {
        return Err(NO_CLIENT_LIST.into());
    }
    let clients: Vec<u32> = value
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();

    let mut report = WindowControlReport::default();
    for (action, id) in requests {
        if !clients.contains(id) {
            // Not a window the WM manages (stale id, another
            // screen, already closed): refuse, never guess.
            report.refused_unknown += 1;
            continue;
        }
        // EWMH client-message payloads, source indication 2
        // (pager / other tool, which is what we are) and
        // CurrentTime (0): focus is [source, timestamp,
        // requestor's active window, 0, 0]; close is
        // [timestamp, source, 0, 0, 0].
        let (atom, data) = match action {
            WindowControlAction::Focus => (active_atom, [2, 0, 0, 0, 0]),
            WindowControlAction::Close => (close_atom, [0, 2, 0, 0, 0]),
        };
        conn.send(&send_event_request(root, *id, atom, data))?;
        report.applied += 1;
    }

    // Sync barrier: SendEvent has no reply, so a queued X
    // error (e.g. BadWindow for a window that vanished
    // mid-apply) would otherwise surface on some later read
    // or never. A round-trip request flushes it here; if it
    // errors, no applied count is claimed.
    conn.request(&[OP_GET_INPUT_FOCUS, 0, 1, 0])?;
    Ok(report)
}

/// One `SendEvent` request carrying a 32-byte
/// `ClientMessage` event: 44 bytes total (4 header, 4
/// destination, 4 event mask, 32 event), length field 11.
/// Propagate is false and the event's sequence number is 0,
/// as the protocol requires for synthesized events.
#[cfg(unix)]
fn send_event_request(root: u32, window: u32, atom: u32, data: [u32; 5]) -> [u8; 44] {
    let mut req = [0u8; 44];
    req[0] = OP_SEND_EVENT;
    req[1] = 0; // propagate: false
    req[2..4].copy_from_slice(&11u16.to_le_bytes());
    req[4..8].copy_from_slice(&root.to_le_bytes());
    req[8..12].copy_from_slice(&EWMH_EVENT_MASK.to_le_bytes());
    req[12] = CLIENT_MESSAGE;
    req[13] = 32; // format: 32-bit data
                  // req[14..16]: sequence number, 0 for synthesized events.
    req[16..20].copy_from_slice(&window.to_le_bytes());
    req[20..24].copy_from_slice(&atom.to_le_bytes());
    for (i, word) in data.iter().enumerate() {
        req[24 + i * 4..28 + i * 4].copy_from_slice(&word.to_le_bytes());
    }
    req
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    const ROOT: u32 = 0x100;
    const CLIENT_LIST_ATOM: u32 = 100;
    const ACTIVE_ATOM: u32 = 101;
    const CLOSE_ATOM: u32 = 102;

    /// Minimal fixture X server in the `x11_enum` test
    /// style: setup reply with one screen, InternAtom from a
    /// fixed table, GetProperty from a fixed (window,
    /// property) map, GetInputFocus reply, and every
    /// SendEvent request captured verbatim for assertion.
    struct FakeX {
        atoms: Vec<(String, u32)>,
        props: Vec<((u32, u32), (u8, u32, Vec<u8>))>,
    }

    fn spawn_fake(
        name: &str,
        fake: FakeX,
    ) -> (PathBuf, std::thread::JoinHandle<Vec<Vec<u8>>>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("crabby-x11wc-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("X0");
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut head = [0u8; 12];
            stream.read_exact(&mut head).unwrap();
            assert_eq!(head[0], b'l');
            let name_len = u16::from_le_bytes([head[6], head[7]]) as usize;
            let data_len = u16::from_le_bytes([head[8], head[9]]) as usize;
            let mut auth = vec![0u8; name_len.div_ceil(4) * 4 + data_len.div_ceil(4) * 4];
            stream.read_exact(&mut auth).unwrap();

            // Setup success: 8-byte head + 32-byte setup +
            // vendor + 1 format + 1 root (40 bytes).
            let vendor = b"FakeX";
            let mut extra = vec![0u8; 32];
            extra[4..8].copy_from_slice(&0x400000u32.to_le_bytes()); // rid base
            extra[8..12].copy_from_slice(&0x1fffffu32.to_le_bytes()); // rid mask
            extra[16..18].copy_from_slice(&(vendor.len() as u16).to_le_bytes());
            extra[20] = 1; // roots
            extra[21] = 1; // formats
            extra.extend_from_slice(vendor);
            extra.resize(extra.len() + vendor.len().div_ceil(4) * 4 - vendor.len(), 0);
            extra.extend_from_slice(&[0u8; 8]); // one pixmap format
            let mut root_rec = [0u8; 40];
            root_rec[0..4].copy_from_slice(&ROOT.to_le_bytes());
            extra.extend_from_slice(&root_rec);
            let mut reply = vec![1u8, 0];
            reply.extend_from_slice(&11u16.to_le_bytes());
            reply.extend_from_slice(&0u16.to_le_bytes());
            reply.extend_from_slice(&((extra.len() / 4) as u16).to_le_bytes());
            reply.extend_from_slice(&extra);
            stream.write_all(&reply).unwrap();

            let mut seq = 0u16;
            let mut sent_events: Vec<Vec<u8>> = Vec::new();
            loop {
                let mut req_head = [0u8; 4];
                if stream.read_exact(&mut req_head).is_err() {
                    break;
                }
                seq = seq.wrapping_add(1);
                let len = u16::from_le_bytes([req_head[2], req_head[3]]) as usize * 4;
                let mut req = req_head.to_vec();
                req.resize(len, 0);
                stream.read_exact(&mut req[4..]).unwrap();
                let mut out = vec![0u8; 32];
                out[0] = 1;
                out[2..4].copy_from_slice(&seq.to_le_bytes());
                match req[0] {
                    16 => {
                        // InternAtom
                        let name_len = u16::from_le_bytes([req[4], req[5]]) as usize;
                        let name = String::from_utf8_lossy(&req[8..8 + name_len]);
                        let atom = fake
                            .atoms
                            .iter()
                            .find(|(n, _)| n == &name)
                            .map(|(_, a)| *a)
                            .unwrap_or(0);
                        out[8..12].copy_from_slice(&atom.to_le_bytes());
                        stream.write_all(&out).unwrap();
                    }
                    20 => {
                        // GetProperty
                        let window = u32::from_le_bytes([req[4], req[5], req[6], req[7]]);
                        let property = u32::from_le_bytes([req[8], req[9], req[10], req[11]]);
                        match fake
                            .props
                            .iter()
                            .find(|((w, p), _)| *w == window && *p == property)
                        {
                            Some((_, (format, ty, value))) => {
                                out[1] = *format;
                                out[8..12].copy_from_slice(&ty.to_le_bytes());
                                let units = match format {
                                    8 => value.len(),
                                    16 => value.len() / 2,
                                    32 => value.len() / 4,
                                    _ => 0,
                                };
                                out[16..20].copy_from_slice(&(units as u32).to_le_bytes());
                                let padded = value.len().div_ceil(4) * 4;
                                out[4..8].copy_from_slice(&((padded / 4) as u32).to_le_bytes());
                                out.extend_from_slice(value);
                                out.resize(32 + padded, 0);
                                stream.write_all(&out).unwrap();
                            }
                            None => {
                                out[1] = 0;
                                stream.write_all(&out).unwrap();
                            }
                        }
                    }
                    OP_SEND_EVENT => sent_events.push(req),
                    OP_GET_INPUT_FOCUS => {
                        out[8..12].copy_from_slice(&ROOT.to_le_bytes());
                        stream.write_all(&out).unwrap();
                    }
                    other => panic!("unexpected opcode {other}"),
                }
            }
            sent_events
        });
        (socket, handle, dir)
    }

    fn u32s(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn ewmh_fake(clients: &[u32]) -> FakeX {
        FakeX {
            atoms: vec![
                ("_NET_CLIENT_LIST".into(), CLIENT_LIST_ATOM),
                ("_NET_ACTIVE_WINDOW".into(), ACTIVE_ATOM),
                ("_NET_CLOSE_WINDOW".into(), CLOSE_ATOM),
            ],
            props: vec![((ROOT, CLIENT_LIST_ATOM), (32, 33, u32s(clients)))],
        }
    }

    fn apply(
        socket: &Path,
        requests: &[(WindowControlAction, u32)],
    ) -> Result<WindowControlReport, String> {
        apply_x11_window_control_at(socket, 0, None, Duration::from_secs(5), requests)
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
    }

    #[test]
    fn action_parse_is_exact() {
        assert_eq!(
            WindowControlAction::parse("focus").unwrap(),
            WindowControlAction::Focus
        );
        assert_eq!(
            WindowControlAction::parse("close").unwrap(),
            WindowControlAction::Close
        );
        for bad in ["", "Focus", "raise", "focus ", " focus"] {
            assert!(
                WindowControlAction::parse(bad).is_err(),
                "must refuse {bad:?}"
            );
        }
    }

    #[test]
    fn validation_refuses_before_connecting() {
        // A socket path that does not exist: any connect
        // attempt would fail naming it, so these results
        // prove validation (and the empty no-op) happen
        // first.
        let missing = Path::new("/nonexistent/crabby-x11wc/X0");
        assert_eq!(
            apply(missing, &[]).unwrap(),
            WindowControlReport::default(),
            "empty batch is a no-op success without connecting"
        );
        let err = apply(missing, &[(WindowControlAction::Focus, 0)]).unwrap_err();
        assert!(err.contains("window id 0"), "{err}");
        let too_many = vec![(WindowControlAction::Close, 0x201); MAX_WINDOW_CONTROL_REQUESTS + 1];
        let err = apply(missing, &too_many).unwrap_err();
        assert!(err.contains("64"), "{err}");
    }

    #[test]
    fn focus_and_close_send_exact_ewmh_client_messages() {
        let (socket, server, dir) = spawn_fake("happy", ewmh_fake(&[0x201, 0x202]));
        let report = apply(
            &socket,
            &[
                (WindowControlAction::Focus, 0x201),
                (WindowControlAction::Close, 0x202),
            ],
        )
        .unwrap();
        assert_eq!(
            report,
            WindowControlReport {
                applied: 2,
                refused_unknown: 0
            }
        );
        let events = server.join().unwrap();
        assert_eq!(events.len(), 2);
        for (event, window, atom, data) in [
            (&events[0], 0x201, ACTIVE_ATOM, [2, 0, 0, 0, 0]),
            (&events[1], 0x202, CLOSE_ATOM, [0, 2, 0, 0, 0]),
        ] {
            assert_eq!(event.len(), 44, "SendEvent is 44 bytes");
            assert_eq!(event[0], OP_SEND_EVENT);
            assert_eq!(event[1], 0, "propagate false");
            assert_eq!(
                u16::from_le_bytes([event[2], event[3]]),
                11,
                "length field counts 4-byte units"
            );
            assert_eq!(u32_at(event, 4), ROOT, "destination is the root window");
            assert_eq!(u32_at(event, 8), 0x0018_0000, "EWMH event mask");
            assert_eq!(event[12], CLIENT_MESSAGE);
            assert_eq!(event[13], 32, "format 32");
            assert_eq!(
                u16::from_le_bytes([event[14], event[15]]),
                0,
                "synthesized sequence number"
            );
            assert_eq!(u32_at(event, 16), window);
            assert_eq!(u32_at(event, 20), atom);
            for (i, word) in data.iter().enumerate() {
                assert_eq!(u32_at(event, 24 + i * 4), *word, "data[{i}]");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_id_is_refused_and_not_sent() {
        let (socket, server, dir) = spawn_fake("unknown", ewmh_fake(&[0x201]));
        let report = apply(
            &socket,
            &[
                (WindowControlAction::Focus, 0x999),
                (WindowControlAction::Close, 0x201),
            ],
        )
        .unwrap();
        assert_eq!(
            report,
            WindowControlReport {
                applied: 1,
                refused_unknown: 1
            }
        );
        let events = server.join().unwrap();
        assert_eq!(events.len(), 1, "only the known window is sent");
        assert_eq!(u32_at(&events[0], 16), 0x201);
        assert_eq!(u32_at(&events[0], 20), CLOSE_ATOM);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn root_window_target_is_refused() {
        let (socket, server, dir) = spawn_fake("root", ewmh_fake(&[0x201]));
        let err = apply(&socket, &[(WindowControlAction::Close, ROOT)]).unwrap_err();
        assert!(err.contains("root window"), "{err}");
        assert!(server.join().unwrap().is_empty(), "nothing sent");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_action_atom_errors_only_for_requested_actions() {
        // No _NET_ACTIVE_WINDOW defined: a focus request
        // errors naming it and sends nothing...
        let mut fake = ewmh_fake(&[0x201]);
        fake.atoms.retain(|(name, _)| name != "_NET_ACTIVE_WINDOW");
        let (socket, server, dir) = spawn_fake("noactive", fake);
        let err = apply(&socket, &[(WindowControlAction::Focus, 0x201)]).unwrap_err();
        assert!(err.contains("_NET_ACTIVE_WINDOW"), "{err}");
        assert!(server.join().unwrap().is_empty(), "nothing sent");
        let _ = std::fs::remove_dir_all(&dir);

        // ...while a close-only batch on the same WM works.
        let mut fake = ewmh_fake(&[0x201]);
        fake.atoms.retain(|(name, _)| name != "_NET_ACTIVE_WINDOW");
        let (socket, server, dir) = spawn_fake("closeonly", fake);
        let report = apply(&socket, &[(WindowControlAction::Close, 0x201)]).unwrap();
        assert_eq!(report.applied, 1);
        assert_eq!(server.join().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_client_list_is_an_honest_error() {
        // Atom never defined.
        let (socket, server, dir) = spawn_fake(
            "nolistatom",
            FakeX {
                atoms: vec![],
                props: vec![],
            },
        );
        let err = apply(&socket, &[(WindowControlAction::Focus, 0x201)]).unwrap_err();
        assert_eq!(err, NO_CLIENT_LIST);
        assert!(server.join().unwrap().is_empty(), "nothing sent");
        let _ = std::fs::remove_dir_all(&dir);

        // Atom defined but the property is absent (format 0).
        let mut fake = ewmh_fake(&[0x201]);
        fake.props.clear();
        let (socket, server, dir) = spawn_fake("nolistprop", fake);
        let err = apply(&socket, &[(WindowControlAction::Focus, 0x201)]).unwrap_err();
        assert_eq!(err, NO_CLIENT_LIST);
        assert!(server.join().unwrap().is_empty(), "nothing sent");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
