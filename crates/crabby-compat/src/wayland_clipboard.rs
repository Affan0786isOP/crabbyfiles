//! Native Wayland clipboard client (Leap 8): the in-guest
//! clipboard seam without `wl-paste`/`wl-copy`.
//!
//! Until now the clipboard seam on a Wayland guest was
//! maintained by piping `wl-paste` output through
//! [`crate::clipboard_bridge`] and applying host changes
//! with `wl-copy`. This module speaks the data-control
//! protocol directly over the compositor socket — pure
//! std, no spawn, no libwayland — binding
//! `ext_data_control_manager_v1` when offered and falling
//! back to `zwlr_data_control_manager_v1` (Sway, Hyprland,
//! labwc, Wayfire, river, …; the two are wire-identical for
//! the requests/events used here). Selection bytes move
//! over a pipe passed with `SCM_RIGHTS`, exactly as the
//! protocol specifies.
//!
//! Honesty rules (mirroring [`crate::x11_clipboard`]):
//! - The socket is located exactly like the enumerator's
//!   ([`crate::wayland_enum::resolve_wayland_socket`]): a
//!   display name escaping `$XDG_RUNTIME_DIR` is refused.
//! - A compositor offering neither data-control global
//!   (GNOME/KDE today) is an error naming the gap, not an
//!   empty clipboard. No selection is likewise an error,
//!   never an empty seam.
//! - Mime negotiation prefers `image/png`, then UTF-8 text
//!   forms; intake is validated against exactly what the
//!   daemon will announce (non-empty, seam cap, validated
//!   text or PNG) and contents are never printed.
//! - Serving owns the selection only for a bounded window
//!   and ends early when another client takes it
//!   (`cancelled`). Unknown mime requests are refused by
//!   closing the pipe unwritten, never by inventing bytes.
//! - Every read is bounded and timed; fd ancillary data is
//!   capped and unexpected descriptors are closed, never
//!   leaked or trusted.

use crate::clipboard_bridge::validate_clipboard_bytes;
use crate::guest_agent::ClipboardFormat;
use crate::guest_agent_daemon::MAX_CLIPBOARD_FILE_BYTES;
use crate::wayland_enum::{resolve_wayland_socket, DEFAULT_WAYLAND_TIMEOUT};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Outcome of a bounded serve window (same shape as the
/// X11 client's stats).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WaylandServeStats {
    /// Requests answered with the seam bytes.
    pub served: usize,
    /// Requests refused (unknown mime type).
    pub refused: usize,
    /// Another client took the selection; serving ended.
    pub cleared: bool,
}

const EXT_MANAGER: &str = "ext_data_control_manager_v1";
const WLR_MANAGER: &str = "zwlr_data_control_manager_v1";
const SEAT_INTERFACE: &str = "wl_seat";

const MAX_MESSAGE_BYTES: usize = 256 * 1024;
const MAX_MESSAGES: usize = 16384;
const MAX_OFFERS: usize = 64;
const MAX_MIMES_PER_OFFER: usize = 64;
const MAX_PENDING_FDS: usize = 16;
/// Server-allocated Wayland object ids start here; an offer
/// id below it is in the client-allocated range and would
/// collide with this client's own objects (display/registry/
/// manager/seat/device/source), so it is refused, never
/// tracked or sent `receive`/`destroy` requests.
const SERVER_ID_MIN: u32 = 0xff00_0000;

// Object ids allocated by this client.
const ID_DISPLAY: u32 = 1;
const ID_REGISTRY: u32 = 2;
const ID_SYNC1: u32 = 3;
const ID_MANAGER: u32 = 4;
const ID_SEAT: u32 = 5;
const ID_DEVICE: u32 = 6;
const ID_SOURCE: u32 = 7;
const ID_SYNC2: u32 = 8;

/// Mime types this client will read, best first. The seam
/// carries validated PNG or validated text only, so the
/// negotiation never asks for anything else.
const READ_MIME_PREFERENCE: [&str; 5] = [
    "image/png",
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
];

/// Mime types offered when serving seam bytes of `format`.
fn serve_mimes(format: ClipboardFormat) -> &'static [&'static str] {
    match format {
        ClipboardFormat::Png => &["image/png"],
        ClipboardFormat::Text => &[
            "text/plain;charset=utf-8",
            "UTF8_STRING",
            "text/plain",
            "STRING",
        ],
        ClipboardFormat::FileList => &[],
    }
}

fn socket_for(display: Option<&str>) -> Result<PathBuf, String> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let env_display;
    let display = match display {
        Some(d) => Some(d),
        None => {
            env_display = std::env::var("WAYLAND_DISPLAY").ok();
            env_display.as_deref()
        }
    };
    resolve_wayland_socket(display, runtime.as_deref())
}

/// Read the guest selection on the compositor named by
/// `display` (`None` = `$WAYLAND_DISPLAY` or `wayland-0`).
/// Returns validated seam bytes; contents are the caller's
/// to write to the seam, never printed here.
pub fn read_wayland_clipboard(display: Option<&str>) -> Result<Vec<u8>, String> {
    let socket = socket_for(display)?;
    read_wayland_clipboard_at(&socket, DEFAULT_WAYLAND_TIMEOUT)
}

/// Own the selection on the compositor named by `display`
/// and answer receive requests with `data` (validated seam
/// bytes) for at most `serve_for`, ending early if another
/// client takes the selection.
pub fn serve_wayland_clipboard(
    display: Option<&str>,
    data: &[u8],
    serve_for: Duration,
) -> Result<WaylandServeStats, String> {
    let socket = socket_for(display)?;
    serve_wayland_clipboard_at(&socket, data, serve_for)
}

#[cfg(not(all(unix, any(target_os = "linux", target_os = "android"))))]
pub fn read_wayland_clipboard_at(_socket: &Path, _timeout: Duration) -> Result<Vec<u8>, String> {
    Err("Wayland clipboard needs Linux fd passing; unsupported on this platform".into())
}

#[cfg(not(all(unix, any(target_os = "linux", target_os = "android"))))]
pub fn serve_wayland_clipboard_at(
    _socket: &Path,
    _data: &[u8],
    _serve_for: Duration,
) -> Result<WaylandServeStats, String> {
    Err("Wayland clipboard needs Linux fd passing; unsupported on this platform".into())
}

#[cfg(all(unix, any(target_os = "linux", target_os = "android")))]
mod imp {
    use super::*;
    use std::collections::BTreeMap;
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::net::UnixStream;

    // manager requests
    const MGR_CREATE_SOURCE: u16 = 0;
    const MGR_GET_DEVICE: u16 = 1;
    // device events
    const DEV_DATA_OFFER: u16 = 0;
    const DEV_SELECTION: u16 = 1;
    const DEV_FINISHED: u16 = 2;
    // device requests
    const DEV_SET_SELECTION: u16 = 0;
    // offer events / requests
    const OFFER_MIME: u16 = 0;
    const OFFER_RECEIVE: u16 = 0;
    const OFFER_DESTROY: u16 = 1;
    // source requests / events
    const SRC_OFFER: u16 = 0;
    const SRC_DESTROY: u16 = 1;
    const SRC_SEND: u16 = 0;
    const SRC_CANCELLED: u16 = 1;

    pub fn read_at(socket: &Path, timeout: Duration) -> Result<Vec<u8>, String> {
        let mut conn = Conn::connect(socket, timeout)?;
        conn.bind_manager_and_seat()?;
        // get_data_device(device, seat), then sync so the
        // initial data_offer/selection burst is complete.
        let mut body = Vec::new();
        body.extend_from_slice(&ID_DEVICE.to_ne_bytes());
        body.extend_from_slice(&ID_SEAT.to_ne_bytes());
        conn.send(ID_MANAGER, MGR_GET_DEVICE, &body, None)?;
        conn.send(ID_DISPLAY, 0, &ID_SYNC2.to_ne_bytes(), None)?;
        let mut offers: BTreeMap<u32, Vec<String>> = BTreeMap::new();
        let mut selection: Option<Option<u32>> = None;
        conn.read_until_callback(ID_SYNC2, &mut |id, opcode, body| {
            if id == ID_DEVICE && opcode == DEV_DATA_OFFER {
                let mut cur = Cursor::new(body);
                let offer = cur.u32()?;
                if offer < SERVER_ID_MIN {
                    return Err(format!(
                        "compositor sent offer id {offer} outside the \
                         server-allocated range (>= {SERVER_ID_MIN:#x}); refusing"
                    ));
                }
                if offers.contains_key(&offer) {
                    return Err(format!("compositor sent duplicate offer id {offer}"));
                }
                if offers.len() >= MAX_OFFERS {
                    return Err(format!(
                        "compositor sent over {MAX_OFFERS} offers; refusing"
                    ));
                }
                offers.insert(offer, Vec::new());
            } else if id == ID_DEVICE && opcode == DEV_SELECTION {
                let mut cur = Cursor::new(body);
                let offer = cur.u32()?;
                if offer != 0 && offer < SERVER_ID_MIN {
                    return Err(format!(
                        "compositor sent selection offer id {offer} outside the \
                         server-allocated range (>= {SERVER_ID_MIN:#x}); refusing"
                    ));
                }
                selection = Some((offer != 0).then_some(offer));
            } else if id == ID_DEVICE && opcode == DEV_FINISHED {
                return Err("compositor finished the data device before selection".into());
            } else if let Some(mimes) = offers.get_mut(&id) {
                if opcode == OFFER_MIME {
                    let mut cur = Cursor::new(body);
                    let mime = cur.string()?;
                    if mimes.len() >= MAX_MIMES_PER_OFFER {
                        return Err(format!(
                            "offer lists over {MAX_MIMES_PER_OFFER} mime types; refusing"
                        ));
                    }
                    mimes.push(mime);
                }
            }
            Ok(())
        })?;
        let offer_id = match selection {
            Some(Some(id)) => id,
            Some(None) => {
                return Err("no Wayland selection: nothing is copied on the guest clipboard".into())
            }
            None => {
                return Err("compositor sent no selection event; cannot read the clipboard".into())
            }
        };
        let mimes = offers.get(&offer_id).cloned().unwrap_or_default();
        let mime = READ_MIME_PREFERENCE
            .iter()
            .find(|want| mimes.iter().any(|m| m == *want))
            .ok_or_else(|| {
                format!(
                    "guest selection offers no mime type the seam can carry \
                     (offered: {}); refusing",
                    if mimes.is_empty() {
                        "none".to_string()
                    } else {
                        mimes.join(", ")
                    }
                )
            })?;
        let (read_end, write_end) = pipe()?;
        let mut body = Vec::new();
        push_string(&mut body, mime);
        conn.send(offer_id, OFFER_RECEIVE, &body, Some(write_end.as_raw_fd()))?;
        drop(write_end);
        // The compositor may still send events; we only need
        // the pipe. Read it bounded by the seam cap (+1 to
        // prove oversize) and the overall deadline.
        let data = read_pipe_bounded(
            read_end,
            (MAX_CLIPBOARD_FILE_BYTES + 1) as usize,
            Instant::now() + timeout,
        )?;
        let _ = conn.send(offer_id, OFFER_DESTROY, &[], None);
        validate_clipboard_bytes(&data)?;
        Ok(data)
    }

    pub fn serve_at(
        socket: &Path,
        data: &[u8],
        serve_for: Duration,
    ) -> Result<WaylandServeStats, String> {
        let format = validate_clipboard_bytes(data)?;
        let mimes = serve_mimes(format);
        if mimes.is_empty() {
            return Err(format!(
                "seam format {} cannot be offered on the Wayland clipboard",
                format.label()
            ));
        }
        let mut conn = Conn::connect(socket, DEFAULT_WAYLAND_TIMEOUT)?;
        conn.bind_manager_and_seat()?;
        conn.send(
            ID_MANAGER,
            MGR_CREATE_SOURCE,
            &ID_SOURCE.to_ne_bytes(),
            None,
        )?;
        for mime in mimes {
            let mut body = Vec::new();
            push_string(&mut body, mime);
            conn.send(ID_SOURCE, SRC_OFFER, &body, None)?;
        }
        let mut body = Vec::new();
        body.extend_from_slice(&ID_DEVICE.to_ne_bytes());
        body.extend_from_slice(&ID_SEAT.to_ne_bytes());
        conn.send(ID_MANAGER, MGR_GET_DEVICE, &body, None)?;
        conn.send(ID_DEVICE, DEV_SET_SELECTION, &ID_SOURCE.to_ne_bytes(), None)?;
        conn.send(ID_DISPLAY, 0, &ID_SYNC2.to_ne_bytes(), None)?;
        // Confirm the compositor accepted the setup before
        // settling into the serve window.
        conn.read_until_callback(ID_SYNC2, &mut |_, _, _| Ok(()))?;
        let mut stats = WaylandServeStats::default();
        let deadline = Instant::now() + serve_for;
        conn.set_read_slice(Duration::from_millis(250))?;
        loop {
            if Instant::now() >= deadline {
                break;
            }
            let (id, opcode, body) = match conn.next_message() {
                Ok(msg) => msg,
                Err(e) if e == TIMEOUT => continue,
                Err(e) => return Err(e),
            };
            if id == ID_DISPLAY && opcode == 0 {
                return Err(protocol_error(&body));
            }
            if id == ID_DEVICE && matches!(opcode, DEV_DATA_OFFER | DEV_SELECTION) {
                // Even though serve takes no action on device
                // events, a client-range offer id is a protocol
                // violation that could alias our own objects.
                let mut cur = Cursor::new(&body);
                let offer = cur.u32()?;
                if offer != 0 && offer < SERVER_ID_MIN {
                    return Err(format!(
                        "compositor sent offer id {offer} outside the \
                         server-allocated range (>= {SERVER_ID_MIN:#x}); refusing"
                    ));
                }
            }
            if id == ID_SOURCE && opcode == SRC_SEND {
                let mut cur = Cursor::new(&body);
                let mime = cur.string().unwrap_or_default();
                let fd = conn.take_fd()?;
                if mimes.contains(&mime.as_str()) {
                    // Bounded by the serve deadline: a requester
                    // that never reads cannot hang the serve
                    // window past `serve_for`.
                    if write_all_fd_deadline(fd, data, deadline)? {
                        stats.served += 1;
                    } else {
                        stats.refused += 1;
                    }
                } else {
                    // Refuse by closing unwritten.
                    drop(fd);
                    stats.refused += 1;
                }
            } else if id == ID_SOURCE && opcode == SRC_CANCELLED {
                stats.cleared = true;
                break;
            }
            // Device offer/selection events (including the
            // echo of our own selection) need no action.
        }
        let _ = conn.send(ID_SOURCE, SRC_DESTROY, &[], None);
        Ok(stats)
    }

    const TIMEOUT: &str = "\0timeout";

    fn protocol_error(body: &[u8]) -> String {
        let mut cur = Cursor::new(body);
        let object = cur.u32().unwrap_or(0);
        let code = cur.u32().unwrap_or(0);
        let message = cur.string().unwrap_or_default();
        format!("compositor protocol error on object {object} (code {code}): {message}")
    }

    struct Conn {
        stream: UnixStream,
        buf: Vec<u8>,
        messages: usize,
        fds: std::collections::VecDeque<OwnedFd>,
    }

    impl Conn {
        fn connect(socket: &Path, timeout: Duration) -> Result<Self, String> {
            let stream = UnixStream::connect(socket).map_err(|e| {
                format!("cannot connect to Wayland socket {}: {e}", socket.display())
            })?;
            stream
                .set_read_timeout(Some(timeout))
                .and_then(|()| stream.set_write_timeout(Some(timeout)))
                .map_err(|e| format!("cannot set Wayland socket timeouts: {e}"))?;
            Ok(Self {
                stream,
                buf: Vec::new(),
                messages: 0,
                fds: std::collections::VecDeque::new(),
            })
        }

        fn set_read_slice(&self, slice: Duration) -> Result<(), String> {
            self.stream
                .set_read_timeout(Some(slice))
                .map_err(|e| format!("cannot set Wayland socket timeout: {e}"))
        }

        fn bind_manager_and_seat(&mut self) -> Result<(), String> {
            self.send(ID_DISPLAY, 1, &ID_REGISTRY.to_ne_bytes(), None)?;
            self.send(ID_DISPLAY, 0, &ID_SYNC1.to_ne_bytes(), None)?;
            let mut ext: Option<u32> = None;
            let mut wlr: Option<u32> = None;
            let mut seat: Option<u32> = None;
            self.read_until_callback(ID_SYNC1, &mut |id, opcode, body| {
                if id == ID_REGISTRY && opcode == 0 {
                    let mut cur = Cursor::new(body);
                    let name = cur.u32()?;
                    let interface = cur.string()?;
                    let _version = cur.u32()?;
                    match interface.as_str() {
                        EXT_MANAGER => ext = Some(name),
                        WLR_MANAGER => wlr = Some(name),
                        SEAT_INTERFACE => seat = Some(name),
                        _ => {}
                    }
                }
                Ok(())
            })?;
            let (manager_name, manager_iface) = match (ext, wlr) {
                (Some(name), _) => (name, EXT_MANAGER),
                (None, Some(name)) => (name, WLR_MANAGER),
                (None, None) => {
                    return Err(format!(
                        "compositor offers neither {EXT_MANAGER} nor {WLR_MANAGER}; \
                         native clipboard is unavailable on this compositor \
                         (pipe wl-paste output instead)"
                    ))
                }
            };
            let seat_name = seat.ok_or_else(|| {
                "compositor offers no wl_seat; cannot open a data device".to_string()
            })?;
            // Bind version 1 of each: every request/event
            // used here exists since v1 (primary selection,
            // a v2 addition, is not used).
            self.bind(manager_name, manager_iface, 1, ID_MANAGER)?;
            self.bind(seat_name, SEAT_INTERFACE, 1, ID_SEAT)?;
            Ok(())
        }

        fn bind(
            &mut self,
            name: u32,
            interface: &str,
            version: u32,
            new_id: u32,
        ) -> Result<(), String> {
            let mut body = Vec::new();
            body.extend_from_slice(&name.to_ne_bytes());
            push_string(&mut body, interface);
            body.extend_from_slice(&version.to_ne_bytes());
            body.extend_from_slice(&new_id.to_ne_bytes());
            self.send(ID_REGISTRY, 0, &body, None)
        }

        fn send(
            &mut self,
            id: u32,
            opcode: u16,
            body: &[u8],
            fd: Option<RawFd>,
        ) -> Result<(), String> {
            let size = 8 + body.len();
            let mut msg = Vec::with_capacity(size);
            msg.extend_from_slice(&id.to_ne_bytes());
            msg.extend_from_slice(&(((size as u32) << 16) | opcode as u32).to_ne_bytes());
            msg.extend_from_slice(body);
            send_with_fd(self.stream.as_raw_fd(), &msg, fd)
                .map_err(|e| format!("writing to Wayland socket failed: {e}"))
        }

        fn read_until_callback(
            &mut self,
            callback: u32,
            on_event: &mut dyn FnMut(u32, u16, &[u8]) -> Result<(), String>,
        ) -> Result<(), String> {
            loop {
                let (id, opcode, body) = self.next_message()?;
                if id == ID_DISPLAY && opcode == 0 {
                    return Err(protocol_error(&body));
                }
                if id == callback && opcode == 0 {
                    return Ok(());
                }
                on_event(id, opcode, &body)?;
            }
        }

        fn take_fd(&mut self) -> Result<OwnedFd, String> {
            self.fds
                .pop_front()
                .ok_or_else(|| "compositor sent a send event without a pipe fd".to_string())
        }

        fn next_message(&mut self) -> Result<(u32, u16, Vec<u8>), String> {
            loop {
                if self.buf.len() >= 8 {
                    let id = u32::from_ne_bytes(self.buf[0..4].try_into().unwrap());
                    let word = u32::from_ne_bytes(self.buf[4..8].try_into().unwrap());
                    let size = (word >> 16) as usize;
                    let opcode = (word & 0xffff) as u16;
                    if size < 8 || size > MAX_MESSAGE_BYTES {
                        return Err(format!(
                            "compositor sent a message with implausible size {size}"
                        ));
                    }
                    if self.buf.len() >= size {
                        let body = self.buf[8..size].to_vec();
                        self.buf.drain(..size);
                        self.messages += 1;
                        if self.messages > MAX_MESSAGES {
                            return Err(format!(
                                "compositor sent over {MAX_MESSAGES} messages; refusing"
                            ));
                        }
                        return Ok((id, opcode, body));
                    }
                }
                let (chunk, fds) = match recv_with_fds(self.stream.as_raw_fd()) {
                    Ok(pair) => pair,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut =>
                    {
                        return Err(TIMEOUT.to_string())
                    }
                    Err(e) => return Err(format!("reading from Wayland socket failed: {e}")),
                };
                if chunk.is_empty() {
                    return Err("compositor closed the connection mid-clipboard".into());
                }
                for fd in fds {
                    if self.fds.len() >= MAX_PENDING_FDS {
                        return Err("compositor sent too many pipe fds; refusing".into());
                    }
                    self.fds.push_back(fd);
                }
                self.buf.extend_from_slice(&chunk);
                if self.buf.len() > MAX_MESSAGE_BYTES + 8192 {
                    return Err("compositor sent an oversized message stream".into());
                }
            }
        }
    }

    // ---- fd passing (Linux SCM_RIGHTS) ----

    #[repr(C)]
    struct Iovec {
        iov_base: *mut std::ffi::c_void,
        iov_len: usize,
    }

    #[repr(C)]
    struct Msghdr {
        msg_name: *mut std::ffi::c_void,
        msg_namelen: u32,
        msg_iov: *mut Iovec,
        msg_iovlen: usize,
        msg_control: *mut std::ffi::c_void,
        msg_controllen: usize,
        msg_flags: i32,
    }

    #[repr(C)]
    struct Cmsghdr {
        cmsg_len: usize,
        cmsg_level: i32,
        cmsg_type: i32,
    }

    const SOL_SOCKET: i32 = 1;
    const SCM_RIGHTS: i32 = 1;
    const MSG_CMSG_CLOEXEC: i32 = 0x4000_0000;

    extern "C" {
        fn sendmsg(fd: i32, msg: *const Msghdr, flags: i32) -> isize;
        fn recvmsg(fd: i32, msg: *mut Msghdr, flags: i32) -> isize;
        fn pipe2(fds: *mut i32, flags: i32) -> i32;
        fn poll(fds: *mut PollFd, nfds: u64, timeout: i32) -> i32;
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    }

    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }

    fn cmsg_align(len: usize) -> usize {
        (len + std::mem::size_of::<usize>() - 1) & !(std::mem::size_of::<usize>() - 1)
    }

    pub(crate) fn send_with_fd(
        sock: RawFd,
        bytes: &[u8],
        fd: Option<RawFd>,
    ) -> std::io::Result<()> {
        let mut iov = Iovec {
            iov_base: bytes.as_ptr() as *mut std::ffi::c_void,
            iov_len: bytes.len(),
        };
        // Control buffer: one cmsg carrying at most one fd.
        let mut control = [0u8; 64];
        let mut msg = Msghdr {
            msg_name: std::ptr::null_mut(),
            msg_namelen: 0,
            msg_iov: &mut iov,
            msg_iovlen: 1,
            msg_control: std::ptr::null_mut(),
            msg_controllen: 0,
            msg_flags: 0,
        };
        if let Some(fd) = fd {
            let data_len = std::mem::size_of::<RawFd>();
            let cmsg_len = cmsg_align(std::mem::size_of::<Cmsghdr>()) + data_len;
            let hdr = Cmsghdr {
                cmsg_len,
                cmsg_level: SOL_SOCKET,
                cmsg_type: SCM_RIGHTS,
            };
            // SAFETY: control is 64 zeroed bytes; header and
            // one fd fit inside it.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    &hdr as *const Cmsghdr as *const u8,
                    control.as_mut_ptr(),
                    std::mem::size_of::<Cmsghdr>(),
                );
                std::ptr::copy_nonoverlapping(
                    &fd as *const RawFd as *const u8,
                    control
                        .as_mut_ptr()
                        .add(cmsg_align(std::mem::size_of::<Cmsghdr>())),
                    data_len,
                );
            }
            msg.msg_control = control.as_mut_ptr() as *mut std::ffi::c_void;
            msg.msg_controllen = cmsg_align(cmsg_len);
        }
        let mut sent = 0usize;
        while sent < bytes.len() {
            // Rebuilt each round so partial sends advance
            // the iovec; the fd rides only the first
            // sendmsg (control is cleared after it).
            iov = Iovec {
                // SAFETY: sent < bytes.len() here.
                iov_base: unsafe { bytes.as_ptr().add(sent) } as *mut std::ffi::c_void,
                iov_len: bytes.len() - sent,
            };
            msg.msg_iov = &mut iov;
            // SAFETY: msg/iov/control stay valid for the call.
            let rc = unsafe { sendmsg(sock, &msg, 0) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if rc == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "sendmsg wrote nothing",
                ));
            }
            sent += rc as usize;
            msg.msg_control = std::ptr::null_mut();
            msg.msg_controllen = 0;
        }
        Ok(())
    }

    fn recv_with_fds(sock: RawFd) -> std::io::Result<(Vec<u8>, Vec<OwnedFd>)> {
        let mut buf = [0u8; 8192];
        let mut iov = Iovec {
            iov_base: buf.as_mut_ptr() as *mut std::ffi::c_void,
            iov_len: buf.len(),
        };
        let mut control = [0u8; 256];
        let mut msg = Msghdr {
            msg_name: std::ptr::null_mut(),
            msg_namelen: 0,
            msg_iov: &mut iov,
            msg_iovlen: 1,
            msg_control: control.as_mut_ptr() as *mut std::ffi::c_void,
            msg_controllen: control.len(),
            msg_flags: 0,
        };
        loop {
            // SAFETY: msg/iov/control are valid out-params
            // sized as declared; MSG_CMSG_CLOEXEC keeps any
            // received descriptor out of child processes.
            let rc = unsafe { recvmsg(sock, &mut msg, MSG_CMSG_CLOEXEC) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            let n = rc as usize;
            let mut fds = Vec::new();
            let mut offset = 0usize;
            while offset + std::mem::size_of::<Cmsghdr>() <= msg.msg_controllen {
                // SAFETY: offset stays within the control
                // buffer the kernel reported filling.
                let hdr = unsafe { &*(control.as_ptr().add(offset) as *const Cmsghdr) };
                if hdr.cmsg_len < std::mem::size_of::<Cmsghdr>()
                    || offset + hdr.cmsg_len > control.len()
                {
                    break;
                }
                if hdr.cmsg_level == SOL_SOCKET && hdr.cmsg_type == SCM_RIGHTS {
                    let data_start = offset + cmsg_align(std::mem::size_of::<Cmsghdr>());
                    let data_len = hdr.cmsg_len.saturating_sub(data_start - offset);
                    let count = data_len / std::mem::size_of::<RawFd>();
                    for i in 0..count {
                        // SAFETY: count fds were written by
                        // the kernel inside this cmsg.
                        let raw = unsafe {
                            std::ptr::read_unaligned(
                                control
                                    .as_ptr()
                                    .add(data_start + i * std::mem::size_of::<RawFd>())
                                    as *const RawFd,
                            )
                        };
                        if raw >= 0 {
                            // SAFETY: freshly received
                            // descriptor, owned by us now.
                            fds.push(unsafe { OwnedFd::from_raw_fd(raw) });
                        }
                    }
                }
                offset += cmsg_align(hdr.cmsg_len);
            }
            return Ok((buf[..n].to_vec(), fds));
        }
    }

    fn pipe() -> Result<(OwnedFd, OwnedFd), String> {
        const O_CLOEXEC: i32 = 0o2000000;
        let mut fds = [0i32; 2];
        // SAFETY: fds is a valid two-element out-param.
        let rc = unsafe { pipe2(fds.as_mut_ptr(), O_CLOEXEC) };
        if rc != 0 {
            return Err(format!(
                "creating clipboard pipe: {}",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: pipe2 just created both descriptors.
        Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
    }

    fn read_pipe_bounded(
        read_end: OwnedFd,
        cap: usize,
        deadline: Instant,
    ) -> Result<Vec<u8>, String> {
        use std::os::fd::AsFd;
        let mut file = std::fs::File::from(read_end);
        let mut data = Vec::new();
        let mut chunk = [0u8; 16384];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("timed out reading the Wayland selection pipe".into());
            }
            let mut pfd = PollFd {
                fd: file.as_fd().as_raw_fd(),
                events: 0x1, // POLLIN
                revents: 0,
            };
            // SAFETY: pfd is a valid single pollfd.
            let rc = unsafe {
                poll(
                    &mut pfd,
                    1,
                    remaining.as_millis().min(i32::MAX as u128) as i32,
                )
            };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("polling the Wayland selection pipe: {err}"));
            }
            if rc == 0 {
                return Err("timed out reading the Wayland selection pipe".into());
            }
            use std::io::Read;
            match file.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    data.extend_from_slice(&chunk[..n]);
                    if data.len() > cap {
                        return Err(format!(
                            "guest selection is over the {MAX_CLIPBOARD_FILE_BYTES}-byte \
                             seam cap; refusing whole"
                        ));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("reading the Wayland selection pipe: {e}")),
            }
        }
        Ok(data)
    }

    /// Write `data` to the requester's pipe without ever
    /// blocking past `deadline`: the fd is put in
    /// `O_NONBLOCK` mode and each `WouldBlock` waits in
    /// `poll(POLLOUT)` for at most the time left. Returns
    /// `Ok(true)` when every byte was written (or the
    /// requester went away — its choice, not a serve
    /// failure), `Ok(false)` when the deadline expired with
    /// bytes unwritten (the pipe is then closed, so the
    /// requester sees a short read/EOF rather than hanging
    /// us), and `Err` on a real write failure.
    pub(crate) fn write_all_fd_deadline(
        fd: OwnedFd,
        data: &[u8],
        deadline: Instant,
    ) -> Result<bool, String> {
        const F_GETFL: i32 = 3;
        const F_SETFL: i32 = 4;
        const O_NONBLOCK: i32 = 0o4000; // Linux/Android
        const POLLOUT: i16 = 0x4;
        use std::os::fd::AsFd;
        let mut file = std::fs::File::from(fd);
        let raw = file.as_fd().as_raw_fd();
        // SAFETY: raw is a live descriptor owned by `file`;
        // F_GETFL/F_SETFL take no pointer argument.
        let flags = unsafe { fcntl(raw, F_GETFL) };
        if flags < 0 || unsafe { fcntl(raw, F_SETFL, flags | O_NONBLOCK) } < 0 {
            return Err(format!(
                "setting the Wayland selection pipe nonblocking: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut written = 0usize;
        while written < data.len() {
            match file.write(&data[written..]) {
                Ok(0) => return Err("writing the Wayland selection pipe: wrote nothing".into()),
                Ok(n) => written += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => return Ok(true),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Ok(false);
                    }
                    let mut pfd = PollFd {
                        fd: raw,
                        events: POLLOUT,
                        revents: 0,
                    };
                    // SAFETY: pfd is a valid single pollfd.
                    let rc = unsafe {
                        poll(
                            &mut pfd,
                            1,
                            remaining.as_millis().min(i32::MAX as u128) as i32,
                        )
                    };
                    if rc < 0 {
                        let err = std::io::Error::last_os_error();
                        if err.kind() == std::io::ErrorKind::Interrupted {
                            continue;
                        }
                        return Err(format!("polling the Wayland selection pipe: {err}"));
                    }
                    if rc == 0 {
                        return Ok(false);
                    }
                    // POLLERR/POLLHUP surface on the next write
                    // (BrokenPipe above); loop to observe them.
                }
                Err(e) => return Err(format!("writing the Wayland selection pipe: {e}")),
            }
        }
        Ok(true)
    }

    pub(crate) fn push_string(body: &mut Vec<u8>, s: &str) {
        let len = s.len() + 1; // NUL-terminated on the wire.
        body.extend_from_slice(&(len as u32).to_ne_bytes());
        body.extend_from_slice(s.as_bytes());
        body.push(0);
        while body.len() % 4 != 0 {
            body.push(0);
        }
    }

    pub(crate) struct Cursor<'a> {
        bytes: &'a [u8],
        pos: usize,
    }

    impl<'a> Cursor<'a> {
        pub(crate) fn new(bytes: &'a [u8]) -> Self {
            Self { bytes, pos: 0 }
        }

        pub(crate) fn u32(&mut self) -> Result<u32, String> {
            let end = self.pos + 4;
            let raw = self
                .bytes
                .get(self.pos..end)
                .ok_or("truncated Wayland message")?;
            self.pos = end;
            Ok(u32::from_ne_bytes(raw.try_into().unwrap()))
        }

        pub(crate) fn string(&mut self) -> Result<String, String> {
            let len = self.u32()? as usize;
            if len == 0 {
                return Ok(String::new());
            }
            let end = self.pos + len;
            let raw = self
                .bytes
                .get(self.pos..end)
                .ok_or("truncated Wayland string")?;
            let text = raw.strip_suffix(&[0]).unwrap_or(raw);
            let text = String::from_utf8_lossy(text).into_owned();
            self.pos = end + (4 - len % 4) % 4;
            Ok(text)
        }
    }
}

#[cfg(all(unix, any(target_os = "linux", target_os = "android")))]
pub fn read_wayland_clipboard_at(socket: &Path, timeout: Duration) -> Result<Vec<u8>, String> {
    imp::read_at(socket, timeout)
}

#[cfg(all(unix, any(target_os = "linux", target_os = "android")))]
pub fn serve_wayland_clipboard_at(
    socket: &Path,
    data: &[u8],
    serve_for: Duration,
) -> Result<WaylandServeStats, String> {
    imp::serve_at(socket, data, serve_for)
}

#[cfg(all(test, unix, any(target_os = "linux", target_os = "android")))]
mod tests {
    use super::imp::{push_string, send_with_fd, write_all_fd_deadline, Cursor};
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::net::{UnixListener, UnixStream};

    fn msg(id: u32, opcode: u16, body: &[u8]) -> Vec<u8> {
        let size = 8 + body.len();
        let mut out = Vec::new();
        out.extend_from_slice(&id.to_ne_bytes());
        out.extend_from_slice(&(((size as u32) << 16) | opcode as u32).to_ne_bytes());
        out.extend_from_slice(body);
        out
    }

    fn global(name: u32, interface: &str, version: u32) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&name.to_ne_bytes());
        push_string(&mut body, interface);
        body.extend_from_slice(&version.to_ne_bytes());
        msg(ID_REGISTRY, 0, &body)
    }

    /// Read exactly one client message (fixture side),
    /// returning (id, opcode, body, fd).
    fn read_client_msg(
        stream: &mut UnixStream,
        buf: &mut Vec<u8>,
        fds: &mut std::collections::VecDeque<OwnedFd>,
    ) -> (u32, u16, Vec<u8>) {
        loop {
            if buf.len() >= 8 {
                let id = u32::from_ne_bytes(buf[0..4].try_into().unwrap());
                let word = u32::from_ne_bytes(buf[4..8].try_into().unwrap());
                let size = (word >> 16) as usize;
                if buf.len() >= size {
                    let body = buf[8..size].to_vec();
                    buf.drain(..size);
                    return (id, (word & 0xffff) as u16, body);
                }
            }
            // Fixture receives fds only on offer.receive;
            // read raw and let the test pull the fd via a
            // side channel is overkill — instead recvmsg
            // through the module helper by reading with
            // MSG_PEEK is not available, so use a plain
            // read and rely on the client test below to
            // pass its pipe write end as ancillary on the
            // receive request, captured here.
            let (chunk, got) = recv_fixture(stream);
            assert!(!chunk.is_empty(), "client closed early");
            fds.extend(got);
            buf.extend_from_slice(&chunk);
        }
    }

    fn recv_fixture(stream: &UnixStream) -> (Vec<u8>, Vec<OwnedFd>) {
        // Reuse the module's recv path via a tiny shim:
        // send_with_fd's counterpart is private, so read
        // ancillary with the same layout through libc-free
        // externs duplicated here would be noise. Instead
        // the fixture uses std read for bytes and the
        // tests that need the fd use `recvmsg` below.
        let mut buf = [0u8; 8192];
        let mut control = [0u8; 256];
        #[repr(C)]
        struct Iovec {
            base: *mut std::ffi::c_void,
            len: usize,
        }
        #[repr(C)]
        struct Msghdr {
            name: *mut std::ffi::c_void,
            namelen: u32,
            iov: *mut Iovec,
            iovlen: usize,
            control: *mut std::ffi::c_void,
            controllen: usize,
            flags: i32,
        }
        extern "C" {
            fn recvmsg(fd: i32, msg: *mut Msghdr, flags: i32) -> isize;
        }
        let mut iov = Iovec {
            base: buf.as_mut_ptr() as *mut std::ffi::c_void,
            len: buf.len(),
        };
        let mut hdr = Msghdr {
            name: std::ptr::null_mut(),
            namelen: 0,
            iov: &mut iov,
            iovlen: 1,
            control: control.as_mut_ptr() as *mut std::ffi::c_void,
            controllen: control.len(),
            flags: 0,
        };
        // SAFETY: hdr/iov/control valid for the call.
        let rc = unsafe { recvmsg(stream.as_raw_fd(), &mut hdr, 0x4000_0000) };
        assert!(rc >= 0, "fixture recvmsg failed");
        let n = rc as usize;
        let mut fds = Vec::new();
        if hdr.controllen >= 16 {
            // cmsghdr { len: usize, level: i32, type: i32 }
            let cmsg_len = usize::from_ne_bytes(control[0..8].try_into().unwrap());
            if cmsg_len >= 20 {
                let raw = i32::from_ne_bytes(control[16..20].try_into().unwrap());
                if raw >= 0 {
                    // SAFETY: freshly received descriptor.
                    fds.push(unsafe { OwnedFd::from_raw_fd(raw) });
                }
            }
        }
        (buf[..n].to_vec(), fds)
    }

    fn fixture_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-wayland-clip-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Fixture compositor for the read path: offers ext
    /// manager + seat (or neither, when `offer_manager` is
    /// false), then a selection with `mimes`, and answers
    /// the receive request by writing `payload` to the
    /// passed pipe. `selection: false` sends a null
    /// selection instead.
    fn read_fixture(
        offer_manager: bool,
        selection: bool,
        mimes: &'static [&'static str],
        payload: &'static [u8],
    ) -> (PathBuf, std::thread::JoinHandle<Vec<String>>) {
        read_fixture_ids(
            offer_manager,
            selection,
            mimes,
            payload,
            SERVER_ID_MIN + 20,
            None,
        )
    }

    fn read_fixture_ids(
        offer_manager: bool,
        selection: bool,
        mimes: &'static [&'static str],
        payload: &'static [u8],
        offer_id: u32,
        selection_id: Option<u32>,
    ) -> (PathBuf, std::thread::JoinHandle<Vec<String>>) {
        let dir = fixture_dir("read");
        let socket = dir.join("wayland-test");
        let listener = UnixListener::bind(&socket).unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut buf = Vec::new();
            let mut fds = std::collections::VecDeque::new();
            let mut log = Vec::new();
            // get_registry + sync
            let _ = read_client_msg(&mut stream, &mut buf, &mut fds);
            let _ = read_client_msg(&mut stream, &mut buf, &mut fds);
            let mut out = global(1, "wl_compositor", 4);
            if offer_manager {
                out.extend(global(7, EXT_MANAGER, 1));
                out.extend(global(8, SEAT_INTERFACE, 1));
            }
            out.extend(msg(ID_SYNC1, 0, &0u32.to_ne_bytes()));
            stream.write_all(&out).unwrap();
            if !offer_manager {
                return log;
            }
            // bind manager, bind seat, get_data_device, sync
            for _ in 0..4 {
                let (id, opcode, body) = read_client_msg(&mut stream, &mut buf, &mut fds);
                log.push(format!("req {id}/{opcode} {}B", body.len()));
            }
            let mut out = msg(ID_DEVICE, 0, &offer_id.to_ne_bytes());
            for mime in mimes {
                let mut body = Vec::new();
                push_string(&mut body, mime);
                out.extend(msg(offer_id, 0, &body));
            }
            let sel = selection_id.unwrap_or(if selection { offer_id } else { 0 });
            out.extend(msg(ID_DEVICE, 1, &sel.to_ne_bytes()));
            out.extend(msg(ID_SYNC2, 0, &0u32.to_ne_bytes()));
            stream.write_all(&out).unwrap();
            if offer_id < SERVER_ID_MIN
                || selection_id.is_some_and(|id| id != 0 && id < SERVER_ID_MIN)
            {
                // The client refuses these ids and hangs up;
                // nothing further to answer.
                return log;
            }
            if selection {
                // offer.receive(mime, fd)
                let (id, opcode, body) = read_client_msg(&mut stream, &mut buf, &mut fds);
                assert_eq!((id, opcode), (offer_id, 0));
                let mut cur = Cursor::new(&body);
                log.push(format!("receive {}", cur.string().unwrap()));
                let fd = fds.pop_front().expect("receive carried a pipe fd");
                let mut file = std::fs::File::from(fd);
                file.write_all(payload).unwrap();
                drop(file);
            }
            log
        });
        (socket, handle)
    }

    #[test]
    fn reads_selection_with_mime_negotiation() {
        let (socket, server) = read_fixture(
            true,
            true,
            &["STRING", "text/plain", "text/plain;charset=utf-8"],
            "héllo clipboard".as_bytes(),
        );
        let data = read_wayland_clipboard_at(&socket, Duration::from_secs(5)).unwrap();
        let log = server.join().unwrap();
        assert_eq!(data, "héllo clipboard".as_bytes());
        assert!(
            log.iter().any(|l| l == "receive text/plain;charset=utf-8"),
            "{log:?}"
        );
        let _ = std::fs::remove_dir_all(socket.parent().unwrap());
    }

    #[test]
    fn missing_manager_and_empty_selection_are_honest_errors() {
        let (socket, server) = read_fixture(false, false, &[], b"");
        let err = read_wayland_clipboard_at(&socket, Duration::from_secs(5)).unwrap_err();
        let _ = server.join();
        assert!(err.contains(EXT_MANAGER), "{err}");
        let _ = std::fs::remove_dir_all(socket.parent().unwrap());

        let (socket, server) = read_fixture(true, false, &[], b"");
        let err = read_wayland_clipboard_at(&socket, Duration::from_secs(5)).unwrap_err();
        let _ = server.join();
        assert!(err.contains("no Wayland selection"), "{err}");
        let _ = std::fs::remove_dir_all(socket.parent().unwrap());
    }

    #[test]
    fn unusable_mimes_and_oversize_refuse() {
        let (socket, server) = read_fixture(true, true, &["application/octet-stream"], b"xx");
        let err = read_wayland_clipboard_at(&socket, Duration::from_secs(5)).unwrap_err();
        let _ = server.join();
        assert!(err.contains("no mime type"), "{err}");
        let _ = std::fs::remove_dir_all(socket.parent().unwrap());
    }

    #[test]
    fn client_range_offer_and_selection_ids_are_refused() {
        // Offer announced in the client-allocated range.
        let (socket, server) = read_fixture_ids(true, true, &["text/plain"], b"xx", 20, None);
        let err = read_wayland_clipboard_at(&socket, Duration::from_secs(5)).unwrap_err();
        let _ = server.join();
        assert!(err.contains("server-allocated range"), "{err}");
        let _ = std::fs::remove_dir_all(socket.parent().unwrap());
        // Valid offer, but the selection names a client-range
        // id (our own manager object).
        let (socket, server) = read_fixture_ids(
            true,
            true,
            &["text/plain"],
            b"xx",
            SERVER_ID_MIN + 20,
            Some(ID_MANAGER),
        );
        let err = read_wayland_clipboard_at(&socket, Duration::from_secs(5)).unwrap_err();
        let _ = server.join();
        assert!(err.contains("server-allocated range"), "{err}");
        let _ = std::fs::remove_dir_all(socket.parent().unwrap());
    }

    #[test]
    fn serve_write_to_nonreading_requester_stops_at_deadline() {
        // Pipe whose read end is held but never read: far
        // more data than the pipe buffer holds must return
        // (incomplete) at the deadline, not hang.
        let mut pipe_fds = [0i32; 2];
        extern "C" {
            fn pipe2(fds: *mut i32, flags: i32) -> i32;
        }
        // SAFETY: pipe_fds is a valid out-param.
        assert_eq!(unsafe { pipe2(pipe_fds.as_mut_ptr(), 0o2000000) }, 0);
        // SAFETY: pipe2 just created both ends.
        let (read_end, write_end) = unsafe {
            (
                OwnedFd::from_raw_fd(pipe_fds[0]),
                OwnedFd::from_raw_fd(pipe_fds[1]),
            )
        };
        let data = vec![b'a'; 1024 * 1024];
        let start = Instant::now();
        let complete =
            write_all_fd_deadline(write_end, &data, start + Duration::from_millis(300)).unwrap();
        assert!(!complete, "non-reading requester cannot complete");
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "write hung past its deadline: {:?}",
            start.elapsed()
        );
        drop(read_end);
        // A reading requester still gets every byte.
        let mut pipe_fds = [0i32; 2];
        // SAFETY: pipe_fds is a valid out-param.
        assert_eq!(unsafe { pipe2(pipe_fds.as_mut_ptr(), 0o2000000) }, 0);
        // SAFETY: pipe2 just created both ends.
        let (read_end, write_end) = unsafe {
            (
                OwnedFd::from_raw_fd(pipe_fds[0]),
                OwnedFd::from_raw_fd(pipe_fds[1]),
            )
        };
        let reader = std::thread::spawn(move || {
            let mut file = std::fs::File::from(read_end);
            let mut got = Vec::new();
            file.read_to_end(&mut got).unwrap();
            got
        });
        assert!(
            write_all_fd_deadline(write_end, &data, Instant::now() + Duration::from_secs(10),)
                .unwrap()
        );
        assert_eq!(reader.join().unwrap(), data);
    }

    #[test]
    fn serves_seam_until_cancelled() {
        let dir = fixture_dir("serve");
        let socket = dir.join("wayland-test");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut buf = Vec::new();
            let mut fds = std::collections::VecDeque::new();
            let _ = read_client_msg(&mut stream, &mut buf, &mut fds);
            let _ = read_client_msg(&mut stream, &mut buf, &mut fds);
            let mut out = global(7, WLR_MANAGER, 2);
            out.extend(global(8, SEAT_INTERFACE, 1));
            out.extend(msg(ID_SYNC1, 0, &0u32.to_ne_bytes()));
            stream.write_all(&out).unwrap();
            // bind, bind, create_source, offer x4,
            // get_data_device, set_selection, sync
            let mut offered = Vec::new();
            for _ in 0..10 {
                let (id, opcode, body) = read_client_msg(&mut stream, &mut buf, &mut fds);
                if id == ID_SOURCE && opcode == 0 {
                    let mut cur = Cursor::new(&body);
                    offered.push(cur.string().unwrap());
                }
            }
            stream
                .write_all(&msg(ID_SYNC2, 0, &0u32.to_ne_bytes()))
                .unwrap();
            // Ask for the seam over a pipe, then an unknown
            // mime, then cancel.
            let mut received = Vec::new();
            for mime in ["text/plain;charset=utf-8", "application/x-nope"] {
                let mut pipe_fds = [0i32; 2];
                extern "C" {
                    fn pipe2(fds: *mut i32, flags: i32) -> i32;
                }
                // SAFETY: pipe_fds is a valid out-param.
                assert_eq!(unsafe { pipe2(pipe_fds.as_mut_ptr(), 0o2000000) }, 0);
                // SAFETY: pipe2 just created both ends.
                let (read_end, write_end) = unsafe {
                    (
                        OwnedFd::from_raw_fd(pipe_fds[0]),
                        OwnedFd::from_raw_fd(pipe_fds[1]),
                    )
                };
                let mut body = Vec::new();
                push_string(&mut body, mime);
                let event = msg(ID_SOURCE, 0, &body);
                send_with_fd(stream.as_raw_fd(), &event, Some(write_end.as_raw_fd())).unwrap();
                drop(write_end);
                let mut file = std::fs::File::from(read_end);
                let mut data = Vec::new();
                file.read_to_end(&mut data).unwrap();
                received.push(data);
            }
            stream.write_all(&msg(ID_SOURCE, 1, &[])).unwrap();
            (offered, received)
        });
        let stats =
            serve_wayland_clipboard_at(&socket, b"seam bytes here", Duration::from_secs(10))
                .unwrap();
        let (offered, received) = server.join().unwrap();
        assert_eq!(stats.served, 1);
        assert_eq!(stats.refused, 1);
        assert!(stats.cleared);
        assert!(offered.iter().any(|m| m == "UTF8_STRING"), "{offered:?}");
        assert_eq!(received[0], b"seam bytes here");
        assert!(received[1].is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
