//! Native Wayland client backend (Linux), std-only.
//!
//! Speaks the wire protocol directly over the compositor's Unix socket
//! using the codec in [`crate::wayland`]: registry handshake, binding
//! `wl_compositor` / `wl_shm` / `wl_seat` / `xdg_wm_base`, an
//! `xdg_toplevel` window, `wl_shm` buffers backed by `memfd_create` +
//! `mmap` (fd passed with `SCM_RIGHTS`), and pointer/keyboard events
//! translated into the unified [`Event`] model.
//!
//! Known limitations, honestly: no clipboard/data-device, no cursor
//! theming (`set_cursor` is a no-op), no touch, no fractional scaling
//! (buffer scale is fixed at 1), and key translation uses a small xkb
//! keymap parser with a US-evdev fallback rather than full libxkbcommon
//! (no compose/dead-key handling). X11 remains the default backend;
//! select this one with `UNIFY_BACKEND=wayland`.

#![allow(non_camel_case_types, dead_code)]

use crate::wayland::{
    decode_handshake_event, decode_message, encode_bind, encode_get_registry, encode_sync,
    ArgReader, ArgWriter, Global, HandshakeEvent, IdAllocator, Message, WL_DISPLAY_ID,
};
use crate::{Event, Key, Modifiers, MouseButton, PlatformError, Window, WindowConfig};
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void, CString};
use std::io;
use std::os::unix::io::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::ptr;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// libc FFI (memfd/mmap/poll/sendmsg/recvmsg)
// ---------------------------------------------------------------------------

const POLLIN: c_int = 1;
const MSG_DONTWAIT: c_int = 0x40;
const SOL_SOCKET: c_int = 1;
const SCM_RIGHTS: c_int = 1;
const MFD_CLOEXEC: c_uint = 0x0001;
const PROT_READ: c_int = 1;
const PROT_WRITE: c_int = 2;
const MAP_SHARED: c_int = 1;
const MAP_PRIVATE: c_int = 2;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

#[repr(C)]
struct Iovec {
    iov_base: *mut c_void,
    iov_len: usize,
}

#[repr(C)]
struct Msghdr {
    msg_name: *mut c_void,
    msg_namelen: u32,
    msg_iov: *mut Iovec,
    msg_iovlen: usize,
    msg_control: *mut c_void,
    msg_controllen: usize,
    msg_flags: c_int,
}

#[repr(C)]
struct Cmsghdr {
    cmsg_len: usize,
    cmsg_level: c_int,
    cmsg_type: c_int,
}

extern "C" {
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout_ms: c_int) -> c_int;
    fn sendmsg(fd: c_int, msg: *const Msghdr, flags: c_int) -> isize;
    fn recvmsg(fd: c_int, msg: *mut Msghdr, flags: c_int) -> isize;
    fn memfd_create(name: *const c_char, flags: c_uint) -> c_int;
    fn ftruncate(fd: c_int, length: i64) -> c_int;
    fn mmap(
        addr: *mut c_void,
        length: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: i64,
    ) -> *mut c_void;
    fn munmap(addr: *mut c_void, length: usize) -> c_int;
    fn close(fd: c_int) -> c_int;
}

fn cmsg_align(len: usize) -> usize {
    let align = std::mem::align_of::<usize>();
    (len + align - 1) & !(align - 1)
}

/// Send all of `bytes`, attaching `fd` (SCM_RIGHTS) to the first chunk.
fn send_with_fd(stream: &UnixStream, bytes: &[u8], fd: Option<RawFd>) -> io::Result<()> {
    let sock = stream.as_raw_fd();
    let mut sent = 0usize;
    let mut attach = fd;
    while sent < bytes.len() {
        let chunk = &bytes[sent..];
        let mut iov = Iovec {
            iov_base: chunk.as_ptr() as *mut c_void,
            iov_len: chunk.len(),
        };
        // Control buffer: cmsghdr + one fd, aligned.
        let control_len = cmsg_align(std::mem::size_of::<Cmsghdr>() + std::mem::size_of::<RawFd>());
        let mut control = vec![0u8; control_len];
        let mut msg = Msghdr {
            msg_name: ptr::null_mut(),
            msg_namelen: 0,
            msg_iov: &mut iov,
            msg_iovlen: 1,
            msg_control: ptr::null_mut(),
            msg_controllen: 0,
            msg_flags: 0,
        };
        if let Some(raw) = attach {
            let cmsg = control.as_mut_ptr() as *mut Cmsghdr;
            unsafe {
                (*cmsg).cmsg_len = std::mem::size_of::<Cmsghdr>() + std::mem::size_of::<RawFd>();
                (*cmsg).cmsg_level = SOL_SOCKET;
                (*cmsg).cmsg_type = SCM_RIGHTS;
                let data = control
                    .as_mut_ptr()
                    .add(cmsg_align(std::mem::size_of::<Cmsghdr>()))
                    as *mut RawFd;
                *data = raw;
            }
            msg.msg_control = control.as_mut_ptr() as *mut c_void;
            msg.msg_controllen = control_len;
        }
        let n = unsafe { sendmsg(sock, &msg, 0) };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "sendmsg wrote 0"));
        }
        sent += n as usize;
        attach = None; // fd rides only the first chunk
    }
    Ok(())
}

/// Receive one chunk; returns (bytes, fds received via SCM_RIGHTS).
fn recv_chunk(stream: &UnixStream, buf: &mut [u8]) -> io::Result<(usize, Vec<RawFd>)> {
    let mut iov = Iovec {
        iov_base: buf.as_mut_ptr() as *mut c_void,
        iov_len: buf.len(),
    };
    // Room for up to 8 fds in one message.
    let control_len = cmsg_align(std::mem::size_of::<Cmsghdr>() + 8 * std::mem::size_of::<RawFd>());
    let mut control = vec![0u8; control_len];
    let mut msg = Msghdr {
        msg_name: ptr::null_mut(),
        msg_namelen: 0,
        msg_iov: &mut iov,
        msg_iovlen: 1,
        msg_control: control.as_mut_ptr() as *mut c_void,
        msg_controllen: control_len,
        msg_flags: 0,
    };
    let n = unsafe { recvmsg(stream.as_raw_fd(), &mut msg, MSG_DONTWAIT) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut fds = Vec::new();
    if msg.msg_controllen >= std::mem::size_of::<Cmsghdr>() {
        let cmsg = control.as_ptr() as *const Cmsghdr;
        let (len, level, kind) =
            unsafe { ((*cmsg).cmsg_len, (*cmsg).cmsg_level, (*cmsg).cmsg_type) };
        if level == SOL_SOCKET && kind == SCM_RIGHTS && len > std::mem::size_of::<Cmsghdr>() {
            let data_off = cmsg_align(std::mem::size_of::<Cmsghdr>());
            let count = (len - data_off.min(len)) / std::mem::size_of::<RawFd>();
            for i in 0..count.min(8) {
                let p = unsafe {
                    control
                        .as_ptr()
                        .add(data_off + i * std::mem::size_of::<RawFd>())
                        as *const RawFd
                };
                fds.push(unsafe { *p });
            }
        }
    }
    Ok((n as usize, fds))
}

fn poll_readable(stream: &UnixStream, timeout: Duration) -> bool {
    let mut pfd = PollFd {
        fd: stream.as_raw_fd(),
        events: POLLIN as i16,
        revents: 0,
    };
    let ms = timeout.as_millis().min(i32::MAX as u128) as c_int;
    unsafe { poll(&mut pfd, 1, ms) > 0 && pfd.revents != 0 }
}

// ---------------------------------------------------------------------------
// Socket path
// ---------------------------------------------------------------------------

/// Resolve the compositor socket path from the environment values.
/// `$WAYLAND_DISPLAY` may be absolute or relative to `$XDG_RUNTIME_DIR`;
/// it defaults to `wayland-0`.
pub fn socket_path_from(
    display: Option<&str>,
    runtime_dir: Option<&str>,
) -> Result<PathBuf, PlatformError> {
    let display = display.filter(|d| !d.is_empty()).unwrap_or("wayland-0");
    let path = PathBuf::from(display);
    if path.is_absolute() {
        return Ok(path);
    }
    match runtime_dir.filter(|d| !d.is_empty()) {
        Some(dir) => Ok(PathBuf::from(dir).join(path)),
        None => Err(PlatformError::NoDisplay(
            "XDG_RUNTIME_DIR is not set and WAYLAND_DISPLAY is not absolute".into(),
        )),
    }
}

fn socket_path() -> Result<PathBuf, PlatformError> {
    socket_path_from(
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
        std::env::var("XDG_RUNTIME_DIR").ok().as_deref(),
    )
}

// ---------------------------------------------------------------------------
// Opcodes
// ---------------------------------------------------------------------------

mod op {
    pub const COMPOSITOR_CREATE_SURFACE: u16 = 0;
    pub const SHM_CREATE_POOL: u16 = 0;
    pub const SHM_EVENT_FORMAT: u16 = 0;
    pub const SHM_POOL_CREATE_BUFFER: u16 = 0;
    pub const SHM_POOL_DESTROY: u16 = 1;
    pub const BUFFER_DESTROY: u16 = 0;
    pub const BUFFER_EVENT_RELEASE: u16 = 0;
    pub const SURFACE_DESTROY: u16 = 0;
    pub const SURFACE_ATTACH: u16 = 1;
    pub const SURFACE_DAMAGE: u16 = 2;
    pub const SURFACE_COMMIT: u16 = 6;
    pub const SURFACE_DAMAGE_BUFFER: u16 = 9;
    pub const SEAT_GET_POINTER: u16 = 0;
    pub const SEAT_GET_KEYBOARD: u16 = 1;
    pub const SEAT_RELEASE: u16 = 3;
    pub const SEAT_EVENT_CAPABILITIES: u16 = 0;
    pub const POINTER_RELEASE: u16 = 1;
    pub const KEYBOARD_RELEASE: u16 = 0;
    pub const WM_BASE_DESTROY: u16 = 0;
    pub const WM_BASE_GET_XDG_SURFACE: u16 = 2;
    pub const WM_BASE_PONG: u16 = 3;
    pub const WM_BASE_EVENT_PING: u16 = 0;
    pub const XDG_SURFACE_DESTROY: u16 = 0;
    pub const XDG_SURFACE_GET_TOPLEVEL: u16 = 1;
    pub const XDG_SURFACE_ACK_CONFIGURE: u16 = 3;
    pub const XDG_SURFACE_EVENT_CONFIGURE: u16 = 0;
    pub const TOPLEVEL_DESTROY: u16 = 0;
    pub const TOPLEVEL_SET_TITLE: u16 = 2;
    pub const TOPLEVEL_SET_APP_ID: u16 = 3;
    pub const TOPLEVEL_EVENT_CONFIGURE: u16 = 0;
    pub const TOPLEVEL_EVENT_CLOSE: u16 = 1;
    pub const POINTER_EVENT_ENTER: u16 = 0;
    pub const POINTER_EVENT_LEAVE: u16 = 1;
    pub const POINTER_EVENT_MOTION: u16 = 2;
    pub const POINTER_EVENT_BUTTON: u16 = 3;
    pub const POINTER_EVENT_AXIS: u16 = 4;
    pub const KEYBOARD_EVENT_KEYMAP: u16 = 0;
    pub const KEYBOARD_EVENT_ENTER: u16 = 1;
    pub const KEYBOARD_EVENT_LEAVE: u16 = 2;
    pub const KEYBOARD_EVENT_KEY: u16 = 3;
    pub const KEYBOARD_EVENT_MODIFIERS: u16 = 4;
    pub const KEYBOARD_EVENT_REPEAT_INFO: u16 = 5;
}

pub const SHM_FORMAT_ARGB8888: u32 = 0;
pub const SHM_FORMAT_XRGB8888: u32 = 1;
const SEAT_CAP_POINTER: u32 = 1;
const SEAT_CAP_KEYBOARD: u32 = 2;

// ---------------------------------------------------------------------------
// Keyboard translation
// ---------------------------------------------------------------------------

/// Parsed xkb keymap: xkb keycode (evdev + 8) -> keysym names by level.
#[derive(Clone, Debug, Default)]
pub struct Keymap {
    symbols: HashMap<u32, Vec<String>>,
}

impl Keymap {
    /// Parse the text keymap a compositor sends with `wl_keyboard.keymap`
    /// (format 1). Best-effort: understands `xkb_keycodes` `<NAME> = code;`
    /// and `xkb_symbols` `key <NAME> { [ sym, sym ] };` entries.
    pub fn parse(text: &str) -> Keymap {
        let mut codes: HashMap<String, u32> = HashMap::new();
        let mut symbols: HashMap<u32, Vec<String>> = HashMap::new();
        for raw_line in text.lines() {
            let line = raw_line.trim();
            // Keycode definitions: <AE01> = 10;
            if line.starts_with('<') {
                if let Some((name, rest)) = line.split_once('>') {
                    let rest = rest.trim();
                    if let Some(num) = rest.strip_prefix('=') {
                        let num = num.trim().trim_end_matches(';').trim();
                        if let Ok(code) = num.parse::<u32>() {
                            codes.insert(name[1..].to_string(), code);
                            continue;
                        }
                    }
                }
            }
            // Symbol definitions may span the `key <NAME> { ... }` form on
            // one line in compositor-generated keymaps.
            if let Some(rest) = line.strip_prefix("key ") {
                if let Some((name, body)) = rest.split_once('>') {
                    let name = name.trim().trim_start_matches('<');
                    if let Some(open) = body.find('[') {
                        if let Some(close) = body[open..].find(']') {
                            let inner = &body[open + 1..open + close];
                            let syms: Vec<String> = inner
                                .split(',')
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                            if let Some(&code) = codes.get(name) {
                                if !syms.is_empty() {
                                    symbols.insert(code, syms);
                                }
                            }
                        }
                    }
                }
            }
        }
        Keymap { symbols }
    }

    pub fn is_empty(&self) -> bool {
        self.symbols.is_empty()
    }

    fn symbol(&self, evdev_code: u32, level: usize) -> Option<&str> {
        let syms = self.symbols.get(&(evdev_code + 8))?;
        syms.get(level)
            .or_else(|| syms.first())
            .map(|s| s.as_str())
            .filter(|s| *s != "NoSymbol" && *s != "VoidSymbol")
    }
}

/// Map an xkb keysym name to a character, if it produces text.
fn keysym_char(name: &str) -> Option<char> {
    if name.chars().count() == 1 {
        return name.chars().next();
    }
    Some(match name {
        "space" => ' ',
        "exclam" => '!',
        "quotedbl" => '"',
        "numbersign" => '#',
        "dollar" => '$',
        "percent" => '%',
        "ampersand" => '&',
        "apostrophe" => '\'',
        "parenleft" => '(',
        "parenright" => ')',
        "asterisk" => '*',
        "plus" => '+',
        "comma" => ',',
        "minus" => '-',
        "period" => '.',
        "slash" => '/',
        "colon" => ':',
        "semicolon" => ';',
        "less" => '<',
        "equal" => '=',
        "greater" => '>',
        "question" => '?',
        "at" => '@',
        "bracketleft" => '[',
        "backslash" => '\\',
        "bracketright" => ']',
        "asciicircum" => '^',
        "underscore" => '_',
        "grave" => '`',
        "braceleft" => '{',
        "bar" => '|',
        "braceright" => '}',
        "asciitilde" => '~',
        "KP_0" => '0',
        "KP_1" => '1',
        "KP_2" => '2',
        "KP_3" => '3',
        "KP_4" => '4',
        "KP_5" => '5',
        "KP_6" => '6',
        "KP_7" => '7',
        "KP_8" => '8',
        "KP_9" => '9',
        "KP_Decimal" => '.',
        "KP_Add" => '+',
        "KP_Subtract" => '-',
        "KP_Multiply" => '*',
        "KP_Divide" => '/',
        "KP_Equal" => '=',
        _ => return None,
    })
}

fn keysym_special(name: &str) -> Option<Key> {
    Some(match name {
        "Return" | "KP_Enter" => Key::Enter,
        "Escape" => Key::Escape,
        "BackSpace" => Key::Backspace,
        "Delete" | "KP_Delete" => Key::Delete,
        "Tab" | "ISO_Left_Tab" => Key::Tab,
        "space" => Key::Space,
        "Left" | "KP_Left" => Key::Left,
        "Right" | "KP_Right" => Key::Right,
        "Up" | "KP_Up" => Key::Up,
        "Down" | "KP_Down" => Key::Down,
        "Home" | "KP_Home" => Key::Home,
        "End" | "KP_End" => Key::End,
        "Prior" | "KP_Prior" => Key::PageUp,
        "Next" | "KP_Next" => Key::PageDown,
        _ => {
            if let Some(n) = name.strip_prefix('F').and_then(|s| s.parse::<u8>().ok()) {
                if (1..=24).contains(&n) {
                    return Some(Key::F(n));
                }
            }
            return None;
        }
    })
}

/// US evdev fallback: (unshifted, shifted) characters for printable keys.
fn evdev_char(code: u32, shift: bool) -> Option<char> {
    let pair: (char, char) = match code {
        2 => ('1', '!'),
        3 => ('2', '@'),
        4 => ('3', '#'),
        5 => ('4', '$'),
        6 => ('5', '%'),
        7 => ('6', '^'),
        8 => ('7', '&'),
        9 => ('8', '*'),
        10 => ('9', '('),
        11 => ('0', ')'),
        12 => ('-', '_'),
        13 => ('=', '+'),
        16 => ('q', 'Q'),
        17 => ('w', 'W'),
        18 => ('e', 'E'),
        19 => ('r', 'R'),
        20 => ('t', 'T'),
        21 => ('y', 'Y'),
        22 => ('u', 'U'),
        23 => ('i', 'I'),
        24 => ('o', 'O'),
        25 => ('p', 'P'),
        26 => ('[', '{'),
        27 => (']', '}'),
        30 => ('a', 'A'),
        31 => ('s', 'S'),
        32 => ('d', 'D'),
        33 => ('f', 'F'),
        34 => ('g', 'G'),
        35 => ('h', 'H'),
        36 => ('j', 'J'),
        37 => ('k', 'K'),
        38 => ('l', 'L'),
        39 => (';', ':'),
        40 => ('\'', '"'),
        41 => ('`', '~'),
        43 => ('\\', '|'),
        44 => ('z', 'Z'),
        45 => ('x', 'X'),
        46 => ('c', 'C'),
        47 => ('v', 'V'),
        48 => ('b', 'B'),
        49 => ('n', 'N'),
        50 => ('m', 'M'),
        51 => (',', '<'),
        52 => ('.', '>'),
        53 => ('/', '?'),
        57 => (' ', ' '),
        71 => ('7', '7'),
        72 => ('8', '8'),
        73 => ('9', '9'),
        74 => ('-', '-'),
        75 => ('4', '4'),
        76 => ('5', '5'),
        77 => ('6', '6'),
        78 => ('+', '+'),
        79 => ('1', '1'),
        80 => ('2', '2'),
        81 => ('3', '3'),
        82 => ('0', '0'),
        83 => ('.', '.'),
        55 => ('*', '*'),
        98 => ('/', '/'),
        _ => return None,
    };
    Some(if shift { pair.1 } else { pair.0 })
}

fn evdev_special(code: u32) -> Option<Key> {
    Some(match code {
        1 => Key::Escape,
        14 => Key::Backspace,
        15 => Key::Tab,
        28 | 96 => Key::Enter,
        57 => Key::Space,
        59..=68 => Key::F((code - 58) as u8),
        87 => Key::F(11),
        88 => Key::F(12),
        102 => Key::Home,
        103 => Key::Up,
        104 => Key::PageUp,
        105 => Key::Left,
        106 => Key::Right,
        107 => Key::End,
        108 => Key::Down,
        109 => Key::PageDown,
        111 => Key::Delete,
        _ => return None,
    })
}

/// Translate an evdev key code to a unified key, preferring the compositor
/// keymap and falling back to US evdev.
pub fn translate_key(keymap: &Keymap, evdev_code: u32, shift: bool, caps_lock: bool) -> Key {
    if let Some(sym) = keymap.symbol(evdev_code, usize::from(shift)) {
        if let Some(k) = keysym_special(sym) {
            return k;
        }
        if let Some(c) = keysym_char(sym) {
            let c = if c.is_alphabetic() && caps_lock && !shift {
                c.to_uppercase().next().unwrap_or(c)
            } else if c.is_alphabetic() && caps_lock && shift {
                c.to_lowercase().next().unwrap_or(c)
            } else {
                c
            };
            return if c == ' ' { Key::Space } else { Key::Char(c) };
        }
    }
    if let Some(k) = evdev_special(evdev_code) {
        return k;
    }
    match evdev_char(evdev_code, shift ^ caps_lock) {
        Some(' ') => Key::Space,
        Some(c) => {
            // Caps lock only affects letters, not digits/punctuation.
            let c = if caps_lock && !c.is_alphabetic() {
                evdev_char(evdev_code, shift).unwrap_or(c)
            } else {
                c
            };
            Key::Char(c)
        }
        None => Key::Unknown(evdev_code),
    }
}

/// xkb modifier mask (depressed) to unified modifiers, standard modmap:
/// Shift=1, Lock=2, Control=4, Mod1(Alt)=8, Mod4(Super)=64.
pub fn modifiers_from_xkb_mask(mask: u32) -> Modifiers {
    Modifiers {
        shift: mask & 1 != 0,
        ctrl: mask & 4 != 0,
        alt: mask & 8 != 0,
        meta: mask & 64 != 0,
    }
}

pub fn button_from_linux(code: u32) -> MouseButton {
    match code {
        0x110 => MouseButton::Left,
        0x111 => MouseButton::Right,
        0x112 => MouseButton::Middle,
        other => MouseButton::Other((other & 0xff) as u8),
    }
}

// ---------------------------------------------------------------------------
// Window
// ---------------------------------------------------------------------------

struct ShmBuffer {
    id: u32,
    ptr: *mut u8,
    len: usize,
    width: u32,
    height: u32,
    busy: bool,
}

pub struct WaylandWindow {
    stream: UnixStream,
    inbuf: Vec<u8>,
    fds: VecDeque<RawFd>,
    ids: IdAllocator,
    registry: u32,
    compositor: u32,
    compositor_version: u32,
    shm: u32,
    seat: Option<u32>,
    pointer: Option<u32>,
    keyboard: Option<u32>,
    wm_base: u32,
    surface: u32,
    xdg_surface: u32,
    toplevel: u32,
    width: u32,
    height: u32,
    pending_size: Option<(u32, u32)>,
    configured: bool,
    shm_format: u32,
    buffers: Vec<ShmBuffer>,
    pending_frame: Option<(Vec<u32>, u32, u32)>,
    queue: VecDeque<Event>,
    modifiers: Modifiers,
    caps_lock: bool,
    keymap: Keymap,
    pointer_pos: (i32, i32),
    repeat_rate: i32,
    repeat_delay: i32,
    repeat_key: Option<(Key, Instant)>,
    closed: bool,
    close_queued: bool,
}

impl WaylandWindow {
    pub fn new(config: &WindowConfig) -> Result<Self, PlatformError> {
        let path = socket_path()?;
        let stream = UnixStream::connect(&path).map_err(|e| {
            PlatformError::NoDisplay(format!(
                "cannot connect to Wayland compositor at {}: {e}",
                path.display()
            ))
        })?;
        Self::from_stream(stream, config)
    }

    /// Handshake + window creation over an already-connected socket.
    /// Split from [`Self::new`] so tests can drive a mock compositor
    /// over a socketpair.
    pub fn from_stream(stream: UnixStream, config: &WindowConfig) -> Result<Self, PlatformError> {
        let mut ids = IdAllocator::new();
        let registry = ids.alloc();
        let callback = ids.alloc();

        let mut win = WaylandWindow {
            stream,
            inbuf: Vec::new(),
            fds: VecDeque::new(),
            ids,
            registry,
            compositor: 0,
            compositor_version: 0,
            shm: 0,
            seat: None,
            pointer: None,
            keyboard: None,
            wm_base: 0,
            surface: 0,
            xdg_surface: 0,
            toplevel: 0,
            width: config.width.max(1),
            height: config.height.max(1),
            pending_size: None,
            configured: false,
            shm_format: SHM_FORMAT_ARGB8888,
            buffers: Vec::new(),
            pending_frame: None,
            queue: VecDeque::new(),
            modifiers: Modifiers::NONE,
            caps_lock: false,
            keymap: Keymap::default(),
            pointer_pos: (0, 0),
            repeat_rate: 0,
            repeat_delay: 0,
            repeat_key: None,
            closed: false,
            close_queued: false,
        };

        // Registry handshake: get_registry + sync, collect globals until
        // the callback fires.
        win.send(&encode_get_registry(registry))?;
        win.send(&encode_sync(callback))?;
        let globals = win.collect_globals(callback)?;
        win.ids.release(callback);

        let find = |iface: &str| globals.iter().find(|g| g.interface == iface);
        let compositor = find("wl_compositor").ok_or_else(|| {
            PlatformError::NoDisplay("compositor does not advertise wl_compositor".into())
        })?;
        let shm = find("wl_shm").ok_or_else(|| {
            PlatformError::NoDisplay("compositor does not advertise wl_shm".into())
        })?;
        let wm_base = find("xdg_wm_base").ok_or_else(|| {
            PlatformError::NoDisplay("compositor does not advertise xdg_wm_base".into())
        })?;

        win.compositor_version = compositor.version.min(4);
        win.compositor = win.bind(compositor, win.compositor_version)?;
        win.shm = win.bind(shm, 1)?;
        let wm_version = wm_base.version.min(5);
        win.wm_base = win.bind(wm_base, wm_version)?;
        if let Some(seat) = find("wl_seat") {
            let version = seat.version.min(5);
            win.seat = Some(win.bind(seat, version)?);
        }

        // Surface + xdg toplevel.
        win.surface = win.ids.alloc();
        let mut w = ArgWriter::new();
        w.new_id(win.surface);
        win.send(&Message::new(
            win.compositor,
            op::COMPOSITOR_CREATE_SURFACE,
            w.finish(),
        ))?;

        win.xdg_surface = win.ids.alloc();
        let mut w = ArgWriter::new();
        w.new_id(win.xdg_surface);
        w.object(win.surface);
        win.send(&Message::new(
            win.wm_base,
            op::WM_BASE_GET_XDG_SURFACE,
            w.finish(),
        ))?;

        win.toplevel = win.ids.alloc();
        let mut w = ArgWriter::new();
        w.new_id(win.toplevel);
        win.send(&Message::new(
            win.xdg_surface,
            op::XDG_SURFACE_GET_TOPLEVEL,
            w.finish(),
        ))?;

        win.set_title(&config.title);
        let mut w = ArgWriter::new();
        w.string(Some("unify-explorer"));
        win.send(&Message::new(
            win.toplevel,
            op::TOPLEVEL_SET_APP_ID,
            w.finish(),
        ))
        .ok();
        // Initial commit with no buffer: compositor replies with configure.
        win.send(&Message::new(win.surface, op::SURFACE_COMMIT, Vec::new()))?;

        // Wait for the first configure so size() is meaningful and the
        // first present() can attach immediately. Input/seat events that
        // arrive meanwhile are queued, not dropped.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !win.configured {
            if win.closed {
                return Err(PlatformError::NoDisplay(
                    "compositor closed the connection during setup".into(),
                ));
            }
            if Instant::now() >= deadline {
                return Err(PlatformError::NoDisplay(
                    "timed out waiting for xdg_surface.configure".into(),
                ));
            }
            win.pump(Duration::from_millis(100))?;
        }
        Ok(win)
    }

    fn bind(&mut self, global: &Global, version: u32) -> Result<u32, PlatformError> {
        let id = self.ids.alloc();
        self.send(&encode_bind(
            self.registry,
            global.name,
            &global.interface,
            version,
            id,
        ))?;
        Ok(id)
    }

    fn collect_globals(&mut self, callback: u32) -> Result<Vec<Global>, PlatformError> {
        let mut globals = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            for msg in self.read_messages(Duration::from_millis(100))? {
                match decode_handshake_event(msg, self.registry, callback) {
                    HandshakeEvent::Global(g) => globals.push(g),
                    HandshakeEvent::CallbackDone { .. } => return Ok(globals),
                    HandshakeEvent::DisplayError { message, .. } => {
                        return Err(PlatformError::NoDisplay(format!(
                            "compositor protocol error: {message}"
                        )))
                    }
                    HandshakeEvent::DeleteId(id) => self.ids.release(id),
                    HandshakeEvent::GlobalRemove(_) => {}
                    HandshakeEvent::Other(_) => {}
                }
            }
            if self.closed {
                return Err(PlatformError::NoDisplay(
                    "compositor closed the connection during handshake".into(),
                ));
            }
            if Instant::now() >= deadline {
                return Err(PlatformError::NoDisplay(
                    "timed out waiting for wl_registry globals".into(),
                ));
            }
        }
    }

    fn send(&mut self, msg: &Message) -> Result<(), PlatformError> {
        send_with_fd(&self.stream, &msg.to_bytes(), None)
            .map_err(|e| PlatformError::NoDisplay(format!("wayland write failed: {e}")))
    }

    fn send_best_effort(&mut self, msg: &Message) {
        if self.send(msg).is_err() {
            self.mark_closed();
        }
    }

    fn mark_closed(&mut self) {
        self.closed = true;
        if !self.close_queued {
            self.close_queued = true;
            self.queue.push_back(Event::Close);
        }
    }

    /// Read whatever is available (waiting up to `timeout` for the first
    /// chunk) and return complete messages.
    fn read_messages(&mut self, timeout: Duration) -> Result<Vec<Message>, PlatformError> {
        if !self.closed && poll_readable(&self.stream, timeout) {
            let mut buf = [0u8; 8192];
            loop {
                match recv_chunk(&self.stream, &mut buf) {
                    Ok((0, _)) => {
                        self.mark_closed();
                        break;
                    }
                    Ok((n, fds)) => {
                        self.inbuf.extend_from_slice(&buf[..n]);
                        self.fds.extend(fds);
                        if n < buf.len() {
                            break;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        return Err(PlatformError::NoDisplay(format!(
                            "wayland read failed: {e}"
                        )))
                    }
                }
            }
        }
        let mut out = Vec::new();
        while let Some((msg, consumed)) = decode_message(&self.inbuf) {
            self.inbuf.drain(..consumed);
            out.push(msg);
        }
        Ok(out)
    }

    /// Read and dispatch events, waiting up to `timeout`.
    fn pump(&mut self, timeout: Duration) -> Result<(), PlatformError> {
        for msg in self.read_messages(timeout)? {
            self.dispatch(msg);
        }
        Ok(())
    }

    fn dispatch(&mut self, msg: Message) {
        // Handshake-phase objects can still report errors/delete_id.
        if msg.object_id == WL_DISPLAY_ID {
            match decode_handshake_event(msg, self.registry, 0) {
                HandshakeEvent::DeleteId(id) => self.ids.release(id),
                HandshakeEvent::DisplayError { .. } => self.mark_closed(),
                _ => {}
            }
            return;
        }
        let mut r = ArgReader::new(&msg.payload);
        match (msg.object_id, msg.opcode) {
            (id, op::WM_BASE_EVENT_PING) if id == self.wm_base => {
                if let Some(serial) = r.uint() {
                    let mut w = ArgWriter::new();
                    w.uint(serial);
                    self.send_best_effort(&Message::new(
                        self.wm_base,
                        op::WM_BASE_PONG,
                        w.finish(),
                    ));
                }
            }
            (id, op::SHM_EVENT_FORMAT) if id == self.shm => {
                if let Some(format) = r.uint() {
                    if format == SHM_FORMAT_ARGB8888 {
                        self.shm_format = SHM_FORMAT_ARGB8888;
                    }
                }
            }
            (id, op::SEAT_EVENT_CAPABILITIES) if Some(id) == self.seat => {
                if let Some(caps) = r.uint() {
                    self.update_seat_capabilities(caps);
                }
            }
            (id, op::TOPLEVEL_EVENT_CONFIGURE) if id == self.toplevel => {
                if let (Some(w), Some(h)) = (r.int(), r.int()) {
                    if w > 0 && h > 0 {
                        self.pending_size = Some((w as u32, h as u32));
                    }
                }
            }
            (id, op::TOPLEVEL_EVENT_CLOSE) if id == self.toplevel => {
                self.mark_closed();
            }
            (id, op::XDG_SURFACE_EVENT_CONFIGURE) if id == self.xdg_surface => {
                if let Some(serial) = r.uint() {
                    let mut w = ArgWriter::new();
                    w.uint(serial);
                    self.send_best_effort(&Message::new(
                        self.xdg_surface,
                        op::XDG_SURFACE_ACK_CONFIGURE,
                        w.finish(),
                    ));
                    if let Some((w, h)) = self.pending_size.take() {
                        if (w, h) != (self.width, self.height) {
                            self.width = w;
                            self.height = h;
                            self.queue.push_back(Event::Resize {
                                width: w,
                                height: h,
                            });
                        }
                    }
                    self.configured = true;
                    if let Some((frame, fw, fh)) = self.pending_frame.take() {
                        self.present(&frame, fw, fh);
                    }
                }
            }
            (id, _) if Some(id) == self.pointer => self.dispatch_pointer(msg.opcode, &mut r),
            (id, _) if Some(id) == self.keyboard => self.dispatch_keyboard(msg.opcode, &mut r),
            (id, op::BUFFER_EVENT_RELEASE) if self.buffers.iter().any(|b| b.id == id) => {
                if let Some(buf) = self.buffers.iter_mut().find(|b| b.id == id) {
                    buf.busy = false;
                }
                if self.configured {
                    if let Some((frame, fw, fh)) = self.pending_frame.take() {
                        self.present(&frame, fw, fh);
                    }
                }
            }
            _ => {}
        }
    }

    fn update_seat_capabilities(&mut self, caps: u32) {
        let seat = match self.seat {
            Some(s) => s,
            None => return,
        };
        if caps & SEAT_CAP_POINTER != 0 && self.pointer.is_none() {
            let id = self.ids.alloc();
            let mut w = ArgWriter::new();
            w.new_id(id);
            self.send_best_effort(&Message::new(seat, op::SEAT_GET_POINTER, w.finish()));
            self.pointer = Some(id);
        } else if caps & SEAT_CAP_POINTER == 0 {
            if let Some(id) = self.pointer.take() {
                self.send_best_effort(&Message::new(id, op::POINTER_RELEASE, Vec::new()));
            }
        }
        if caps & SEAT_CAP_KEYBOARD != 0 && self.keyboard.is_none() {
            let id = self.ids.alloc();
            let mut w = ArgWriter::new();
            w.new_id(id);
            self.send_best_effort(&Message::new(seat, op::SEAT_GET_KEYBOARD, w.finish()));
            self.keyboard = Some(id);
        } else if caps & SEAT_CAP_KEYBOARD == 0 {
            if let Some(id) = self.keyboard.take() {
                self.send_best_effort(&Message::new(id, op::KEYBOARD_RELEASE, Vec::new()));
            }
        }
    }

    fn dispatch_pointer(&mut self, opcode: u16, r: &mut ArgReader) {
        match opcode {
            op::POINTER_EVENT_ENTER => {
                let _serial = r.uint();
                let _surface = r.object();
                if let (Some(x), Some(y)) = (r.fixed(), r.fixed()) {
                    self.pointer_pos = (x.to_f64().round() as i32, y.to_f64().round() as i32);
                }
            }
            op::POINTER_EVENT_MOTION => {
                let _time = r.uint();
                if let (Some(x), Some(y)) = (r.fixed(), r.fixed()) {
                    self.pointer_pos = (x.to_f64().round() as i32, y.to_f64().round() as i32);
                    self.queue.push_back(Event::MouseMove {
                        x: self.pointer_pos.0,
                        y: self.pointer_pos.1,
                        modifiers: self.modifiers,
                    });
                }
            }
            op::POINTER_EVENT_BUTTON => {
                let _serial = r.uint();
                let _time = r.uint();
                if let (Some(button), Some(state)) = (r.uint(), r.uint()) {
                    let button = button_from_linux(button);
                    let (x, y) = self.pointer_pos;
                    let modifiers = self.modifiers;
                    self.queue.push_back(if state != 0 {
                        Event::MouseDown {
                            x,
                            y,
                            button,
                            modifiers,
                        }
                    } else {
                        Event::MouseUp {
                            x,
                            y,
                            button,
                            modifiers,
                        }
                    });
                }
            }
            op::POINTER_EVENT_AXIS => {
                let _time = r.uint();
                if let (Some(axis), Some(value)) = (r.uint(), r.fixed()) {
                    // Axis values are in surface-coordinate units; libinput
                    // reports ~15 per wheel notch. Convert to lines.
                    let lines = (value.to_f64() / 15.0) as f32;
                    let (dx, dy) = if axis == 0 {
                        (0.0, lines)
                    } else {
                        (lines, 0.0)
                    };
                    self.queue.push_back(Event::Wheel {
                        x: self.pointer_pos.0,
                        y: self.pointer_pos.1,
                        delta_x: dx,
                        delta_y: dy,
                        modifiers: self.modifiers,
                    });
                }
            }
            _ => {}
        }
    }

    fn dispatch_keyboard(&mut self, opcode: u16, r: &mut ArgReader) {
        match opcode {
            op::KEYBOARD_EVENT_KEYMAP => {
                let format = r.uint().unwrap_or(0);
                let size = r.uint().unwrap_or(0) as usize;
                if let Some(fd) = self.fds.pop_front() {
                    if format == 1 && size > 0 {
                        if let Some(text) = read_fd_text(fd, size) {
                            let keymap = Keymap::parse(&text);
                            if !keymap.is_empty() {
                                self.keymap = keymap;
                            }
                        }
                    }
                    unsafe { close(fd) };
                }
            }
            op::KEYBOARD_EVENT_ENTER => {
                self.queue.push_back(Event::Focus(true));
            }
            op::KEYBOARD_EVENT_LEAVE => {
                self.repeat_key = None;
                self.queue.push_back(Event::Focus(false));
            }
            op::KEYBOARD_EVENT_MODIFIERS => {
                let _serial = r.uint();
                if let Some(depressed) = r.uint() {
                    self.modifiers = modifiers_from_xkb_mask(depressed);
                    self.caps_lock = depressed & 2 != 0;
                }
            }
            op::KEYBOARD_EVENT_REPEAT_INFO => {
                if let (Some(rate), Some(delay)) = (r.int(), r.int()) {
                    self.repeat_rate = rate;
                    self.repeat_delay = delay;
                }
            }
            op::KEYBOARD_EVENT_KEY => {
                let _serial = r.uint();
                let _time = r.uint();
                if let (Some(code), Some(state)) = (r.uint(), r.uint()) {
                    let pressed = state != 0;
                    let key =
                        translate_key(&self.keymap, code, self.modifiers.shift, self.caps_lock);
                    let modifiers = self.modifiers;
                    self.queue.push_back(Event::Key {
                        key,
                        pressed,
                        modifiers,
                    });
                    if pressed {
                        self.maybe_text(key, modifiers);
                        if self.repeat_rate > 0 && self.repeat_delay >= 0 {
                            self.repeat_key = Some((
                                key,
                                Instant::now() + Duration::from_millis(self.repeat_delay as u64),
                            ));
                        }
                    } else if matches!(self.repeat_key, Some((k, _)) if k == key) {
                        self.repeat_key = None;
                    }
                }
            }
            _ => {}
        }
    }

    fn maybe_text(&mut self, key: Key, modifiers: Modifiers) {
        if modifiers.ctrl || modifiers.alt || modifiers.meta {
            return;
        }
        let text = match key {
            Key::Char(c) if !c.is_control() => Some(c.to_string()),
            Key::Space => Some(" ".to_string()),
            _ => None,
        };
        if let Some(text) = text {
            self.queue.push_back(Event::Text(text));
        }
    }

    fn create_buffer(&mut self, width: u32, height: u32) -> Option<usize> {
        let stride = width.checked_mul(4)?;
        let len = (stride as usize).checked_mul(height as usize)?;
        let name = CString::new("unify-explorer-shm").ok()?;
        let fd = unsafe { memfd_create(name.as_ptr(), MFD_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        let ok = unsafe { ftruncate(fd, len as i64) } == 0;
        let ptr = if ok {
            unsafe {
                mmap(
                    ptr::null_mut(),
                    len,
                    PROT_READ | PROT_WRITE,
                    MAP_SHARED,
                    fd,
                    0,
                )
            }
        } else {
            ptr::null_mut()
        };
        if ptr.is_null() || ptr as isize == -1 {
            unsafe { close(fd) };
            return None;
        }
        let pool = self.ids.alloc();
        let mut w = ArgWriter::new();
        w.new_id(pool);
        // fd argument: travels via SCM_RIGHTS, not in the byte stream.
        w.int(len as i32);
        let msg = Message::new(self.shm, op::SHM_CREATE_POOL, w.finish());
        if send_with_fd(&self.stream, &msg.to_bytes(), Some(fd)).is_err() {
            unsafe {
                munmap(ptr, len);
                close(fd);
            }
            self.mark_closed();
            return None;
        }
        unsafe { close(fd) };

        let buffer = self.ids.alloc();
        let mut w = ArgWriter::new();
        w.new_id(buffer);
        w.int(0); // offset
        w.int(width as i32);
        w.int(height as i32);
        w.int(stride as i32);
        w.uint(self.shm_format);
        self.send_best_effort(&Message::new(pool, op::SHM_POOL_CREATE_BUFFER, w.finish()));
        // The pool is no longer needed once the buffer exists.
        self.send_best_effort(&Message::new(pool, op::SHM_POOL_DESTROY, Vec::new()));

        self.buffers.push(ShmBuffer {
            id: buffer,
            ptr: ptr as *mut u8,
            len,
            width,
            height,
            busy: false,
        });
        Some(self.buffers.len() - 1)
    }

    fn destroy_buffer(&mut self, index: usize) {
        let buf = self.buffers.remove(index);
        self.send_best_effort(&Message::new(buf.id, op::BUFFER_DESTROY, Vec::new()));
        unsafe { munmap(buf.ptr as *mut c_void, buf.len) };
    }
}

/// mmap an fd read-only and decode as UTF-8 (keymap text).
fn read_fd_text(fd: RawFd, size: usize) -> Option<String> {
    let ptr = unsafe { mmap(ptr::null_mut(), size, PROT_READ, MAP_PRIVATE, fd, 0) };
    if ptr.is_null() || ptr as isize == -1 {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, size) }.to_vec();
    unsafe { munmap(ptr, size) };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Some(text.trim_end_matches('\0').to_string())
}

impl Window for WaylandWindow {
    fn next_event(&mut self, timeout: Duration) -> Option<Event> {
        if !self.closed {
            // One pump may yield no unified event at all (buffer release,
            // pointer enter, keymap, modifiers, a partial chunk), so keep
            // pumping until an event is queued or the deadline passes
            // instead of returning a spurious None mid-burst.
            let deadline = Instant::now() + timeout;
            let mut first = true;
            loop {
                // Already-queued events return promptly: first pump is
                // non-blocking, later pumps wait out the deadline.
                let remaining = if first && !self.queue.is_empty() {
                    Duration::ZERO
                } else {
                    deadline.saturating_duration_since(Instant::now())
                };
                first = false;
                // Wake in time for key repeat if one is pending.
                let wait = match self.repeat_key {
                    Some((_, at)) if self.repeat_rate > 0 => {
                        remaining.min(at.saturating_duration_since(Instant::now()))
                    }
                    _ => remaining,
                };
                let _ = self.pump(wait);
                if !self.queue.is_empty() || self.closed {
                    break;
                }
                if Instant::now() >= deadline {
                    break;
                }
                // Avoid a busy spin if poll returns instantly with no
                // data (EINTR / spurious wakeup).
                if wait.is_zero() {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        // Key repeat synthesis.
        if let Some((key, at)) = self.repeat_key {
            if self.repeat_rate > 0 && Instant::now() >= at {
                let modifiers = self.modifiers;
                self.queue.push_back(Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                });
                self.maybe_text(key, modifiers);
                let interval = Duration::from_millis((1000 / self.repeat_rate.max(1)) as u64);
                self.repeat_key = Some((key, Instant::now() + interval));
            }
        }
        self.queue.pop_front()
    }

    fn present(&mut self, framebuffer: &[u32], width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let pixels = match (width as usize).checked_mul(height as usize) {
            Some(n) if framebuffer.len() >= n => n,
            _ => return,
        };
        if !self.configured || self.closed {
            if !self.closed {
                self.pending_frame = Some((framebuffer[..pixels].to_vec(), width, height));
            }
            return;
        }
        // Pick a free buffer of the right size, else create one (up to 4),
        // else defer until the compositor releases one.
        let index = match self
            .buffers
            .iter()
            .position(|b| !b.busy && b.width == width && b.height == height)
        {
            Some(i) => i,
            None => {
                // Drop free buffers of the wrong size first.
                let mut i = 0;
                while i < self.buffers.len() {
                    if !self.buffers[i].busy
                        && (self.buffers[i].width != width || self.buffers[i].height != height)
                    {
                        self.destroy_buffer(i);
                    } else {
                        i += 1;
                    }
                }
                if self.buffers.len() >= 4 {
                    self.pending_frame = Some((framebuffer[..pixels].to_vec(), width, height));
                    return;
                }
                match self.create_buffer(width, height) {
                    Some(i) => i,
                    None => return,
                }
            }
        };
        let buf = &mut self.buffers[index];
        unsafe {
            ptr::copy_nonoverlapping(framebuffer.as_ptr() as *const u8, buf.ptr, pixels * 4);
        }
        buf.busy = true;
        let buffer_id = buf.id;

        let mut w = ArgWriter::new();
        w.object(buffer_id);
        w.int(0);
        w.int(0);
        self.send_best_effort(&Message::new(self.surface, op::SURFACE_ATTACH, w.finish()));
        let mut w = ArgWriter::new();
        w.int(0);
        w.int(0);
        w.int(width as i32);
        w.int(height as i32);
        let damage_op = if self.compositor_version >= 4 {
            op::SURFACE_DAMAGE_BUFFER
        } else {
            op::SURFACE_DAMAGE
        };
        self.send_best_effort(&Message::new(self.surface, damage_op, w.finish()));
        self.send_best_effort(&Message::new(self.surface, op::SURFACE_COMMIT, Vec::new()));
    }

    fn set_title(&mut self, title: &str) {
        if self.toplevel == 0 {
            return;
        }
        let mut w = ArgWriter::new();
        w.string(Some(title));
        self.send_best_effort(&Message::new(
            self.toplevel,
            op::TOPLEVEL_SET_TITLE,
            w.finish(),
        ));
        if self.configured {
            self.send_best_effort(&Message::new(self.surface, op::SURFACE_COMMIT, Vec::new()));
        }
    }

    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    // set_cursor / clipboard: not implemented on Wayland yet (no cursor
    // theme / data-device); trait defaults are no-ops.
}

impl Drop for WaylandWindow {
    fn drop(&mut self) {
        for fd in self.fds.drain(..) {
            unsafe { close(fd) };
        }
        if !self.closed {
            if self.toplevel != 0 {
                self.send_best_effort(&Message::new(
                    self.toplevel,
                    op::TOPLEVEL_DESTROY,
                    Vec::new(),
                ));
            }
            if self.xdg_surface != 0 {
                self.send_best_effort(&Message::new(
                    self.xdg_surface,
                    op::XDG_SURFACE_DESTROY,
                    Vec::new(),
                ));
            }
            if self.surface != 0 {
                self.send_best_effort(&Message::new(self.surface, op::SURFACE_DESTROY, Vec::new()));
            }
            if let Some(id) = self.pointer.take() {
                self.send_best_effort(&Message::new(id, op::POINTER_RELEASE, Vec::new()));
            }
            if let Some(id) = self.keyboard.take() {
                self.send_best_effort(&Message::new(id, op::KEYBOARD_RELEASE, Vec::new()));
            }
            if let Some(id) = self.seat.take() {
                self.send_best_effort(&Message::new(id, op::SEAT_RELEASE, Vec::new()));
            }
            if self.wm_base != 0 {
                self.send_best_effort(&Message::new(self.wm_base, op::WM_BASE_DESTROY, Vec::new()));
            }
        }
        while !self.buffers.is_empty() {
            let buf = self.buffers.remove(0);
            if !self.closed {
                self.send_best_effort(&Message::new(buf.id, op::BUFFER_DESTROY, Vec::new()));
            }
            unsafe { munmap(buf.ptr as *mut c_void, buf.len) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wayland::Fixed;
    use std::collections::HashMap;
    use std::io::Write;
    use std::os::unix::fs::FileExt;
    use std::sync::{Arc, Mutex};

    #[test]
    fn socket_path_resolution() {
        assert_eq!(
            socket_path_from(None, Some("/run/user/1000")).unwrap(),
            PathBuf::from("/run/user/1000/wayland-0")
        );
        assert_eq!(
            socket_path_from(Some("wayland-1"), Some("/run/user/1000")).unwrap(),
            PathBuf::from("/run/user/1000/wayland-1")
        );
        assert_eq!(
            socket_path_from(Some("/tmp/custom.sock"), None).unwrap(),
            PathBuf::from("/tmp/custom.sock")
        );
        assert!(socket_path_from(Some("wayland-0"), None).is_err());
        assert!(socket_path_from(Some(""), Some("")).is_err());
    }

    #[test]
    fn key_translation_fallback_and_keymap() {
        let empty = Keymap::default();
        assert_eq!(translate_key(&empty, 30, false, false), Key::Char('a'));
        assert_eq!(translate_key(&empty, 30, true, false), Key::Char('A'));
        assert_eq!(translate_key(&empty, 2, false, true), Key::Char('1')); // caps ≠ shift
        assert_eq!(translate_key(&empty, 28, false, false), Key::Enter);
        assert_eq!(translate_key(&empty, 57, false, false), Key::Space);
        assert_eq!(translate_key(&empty, 59, false, false), Key::F(1));
        assert_eq!(translate_key(&empty, 999, false, false), Key::Unknown(999));

        // A layout where the physical A key produces 'q' (AZERTY-like).
        let keymap = Keymap::parse(
            "xkb_keycodes {\n <AC01> = 38;\n <RTRN> = 36;\n};\n\
             xkb_symbols {\n key <AC01> { [ q, Q ] };\n key <RTRN> { [ Return ] };\n};",
        );
        assert!(!keymap.is_empty());
        assert_eq!(translate_key(&keymap, 30, false, false), Key::Char('q'));
        assert_eq!(translate_key(&keymap, 30, true, false), Key::Char('Q'));
        assert_eq!(translate_key(&keymap, 28, false, false), Key::Enter);
    }

    #[test]
    fn modifiers_and_buttons() {
        let m = modifiers_from_xkb_mask(1 | 4 | 64);
        assert!(m.shift && m.ctrl && m.meta && !m.alt);
        assert_eq!(button_from_linux(0x110), MouseButton::Left);
        assert_eq!(button_from_linux(0x111), MouseButton::Right);
        assert_eq!(button_from_linux(0x112), MouseButton::Middle);
    }

    #[derive(Default)]
    struct FakeState {
        binds: HashMap<String, (u32, u32)>, // interface -> (id, version)
        title: String,
        app_id: String,
        acked_serial: u32,
        ponged_serial: u32,
        attached_buffer: u32,
        damage: Option<(i32, i32, i32, i32)>,
        pool_pixels: Vec<u8>,
        got_pointer: bool,
        got_keyboard: bool,
    }

    struct Fake {
        stream: UnixStream,
        inbuf: Vec<u8>,
        fds: VecDeque<RawFd>,
        state: Arc<Mutex<FakeState>>,
        registry: u32,
        surface: u32,
        xdg_surface: u32,
        toplevel: u32,
        seat: u32,
        pointer: u32,
        keyboard: u32,
        pool_fd: Option<RawFd>,
        configured_sent: bool,
        attached: bool,
        events_sent: bool,
    }

    impl Fake {
        fn send(&self, msg: &Message) {
            send_with_fd(&self.stream, &msg.to_bytes(), None).unwrap();
        }
        fn send_fd(&self, msg: &Message, fd: RawFd) {
            send_with_fd(&self.stream, &msg.to_bytes(), Some(fd)).unwrap();
        }
        fn read_one(&mut self) -> Option<Message> {
            loop {
                if let Some((msg, n)) = decode_message(&self.inbuf) {
                    self.inbuf.drain(..n);
                    return Some(msg);
                }
                if !poll_readable(&self.stream, Duration::from_secs(5)) {
                    return None;
                }
                let mut buf = [0u8; 8192];
                match recv_chunk(&self.stream, &mut buf) {
                    Ok((0, _)) => return None,
                    Ok((n, fds)) => {
                        self.inbuf.extend_from_slice(&buf[..n]);
                        self.fds.extend(fds);
                    }
                    Err(_) => return None,
                }
            }
        }
        fn global(&self, name: u32, interface: &str, version: u32) {
            let mut w = ArgWriter::new();
            w.uint(name);
            w.string(Some(interface));
            w.uint(version);
            self.send(&Message::new(self.registry, 0, w.finish()));
        }
        fn run(mut self) {
            while let Some(msg) = self.read_one() {
                self.handle(msg);
            }
            if let Some(fd) = self.pool_fd.take() {
                unsafe { close(fd) };
            }
        }
        fn handle(&mut self, msg: Message) {
            let mut r = ArgReader::new(&msg.payload);
            let binds = self.state.lock().unwrap().binds.clone();
            let id_of = |iface: &str| binds.get(iface).map(|b| b.0).unwrap_or(0);
            match (msg.object_id, msg.opcode) {
                (WL_DISPLAY_ID, 1) => {
                    self.registry = r.new_id().unwrap();
                    self.global(1, "wl_compositor", 6);
                    self.global(2, "wl_shm", 1);
                    self.global(3, "wl_seat", 9);
                    self.global(4, "xdg_wm_base", 6);
                }
                (WL_DISPLAY_ID, 0) => {
                    let callback = r.new_id().unwrap();
                    let mut w = ArgWriter::new();
                    w.uint(0);
                    self.send(&Message::new(callback, 0, w.finish()));
                }
                (id, 0) if id == self.registry && self.registry != 0 => {
                    // wl_registry.bind
                    let _name = r.uint().unwrap();
                    let interface = r.string().unwrap().unwrap();
                    let version = r.uint().unwrap();
                    let new_id = r.new_id().unwrap();
                    self.state
                        .lock()
                        .unwrap()
                        .binds
                        .insert(interface.clone(), (new_id, version));
                    match interface.as_str() {
                        "wl_seat" => {
                            self.seat = new_id;
                            let mut w = ArgWriter::new();
                            w.uint(SEAT_CAP_POINTER | SEAT_CAP_KEYBOARD);
                            self.send(&Message::new(
                                new_id,
                                op::SEAT_EVENT_CAPABILITIES,
                                w.finish(),
                            ));
                        }
                        "wl_shm" => {
                            for format in [SHM_FORMAT_ARGB8888, SHM_FORMAT_XRGB8888] {
                                let mut w = ArgWriter::new();
                                w.uint(format);
                                self.send(&Message::new(new_id, op::SHM_EVENT_FORMAT, w.finish()));
                            }
                        }
                        _ => {}
                    }
                }
                (id, op::SEAT_GET_POINTER) if id == self.seat && id != 0 => {
                    self.pointer = r.new_id().unwrap();
                    self.state.lock().unwrap().got_pointer = true;
                }
                (id, op::SEAT_GET_KEYBOARD) if id == self.seat && id != 0 => {
                    self.keyboard = r.new_id().unwrap();
                    self.state.lock().unwrap().got_keyboard = true;
                }
                (id, op::COMPOSITOR_CREATE_SURFACE) if id == id_of("wl_compositor") => {
                    self.surface = r.new_id().unwrap();
                }
                (id, op::WM_BASE_GET_XDG_SURFACE) if id == id_of("xdg_wm_base") => {
                    self.xdg_surface = r.new_id().unwrap();
                    let _surface = r.object().unwrap();
                }
                (id, op::WM_BASE_PONG) if id == id_of("xdg_wm_base") => {
                    self.state.lock().unwrap().ponged_serial = r.uint().unwrap();
                }
                (id, op::XDG_SURFACE_GET_TOPLEVEL) if id == self.xdg_surface && id != 0 => {
                    self.toplevel = r.new_id().unwrap();
                }
                (id, op::XDG_SURFACE_ACK_CONFIGURE) if id == self.xdg_surface && id != 0 => {
                    self.state.lock().unwrap().acked_serial = r.uint().unwrap();
                }
                (id, op::TOPLEVEL_SET_TITLE) if id == self.toplevel && id != 0 => {
                    self.state.lock().unwrap().title = r.string().unwrap().unwrap();
                }
                (id, op::TOPLEVEL_SET_APP_ID) if id == self.toplevel && id != 0 => {
                    self.state.lock().unwrap().app_id = r.string().unwrap().unwrap();
                }
                (id, op::SHM_CREATE_POOL) if id == id_of("wl_shm") => {
                    let _pool = r.new_id().unwrap();
                    let _size = r.int().unwrap();
                    self.pool_fd = self.fds.pop_front();
                }
                (id, op::SURFACE_ATTACH) if id == self.surface && id != 0 => {
                    let buffer = r.object().unwrap();
                    self.attached = true;
                    self.state.lock().unwrap().attached_buffer = buffer;
                    if let Some(fd) = self.pool_fd {
                        let file = unsafe { std::fs::File::from_raw_fd(fd) };
                        let mut pixels = vec![0u8; 16];
                        file.read_exact_at(&mut pixels, 0).unwrap();
                        self.state.lock().unwrap().pool_pixels = pixels;
                        self.pool_fd = None; // File owns and closes it
                    }
                }
                (id, op::SURFACE_DAMAGE_BUFFER) if id == self.surface && id != 0 => {
                    let d = (
                        r.int().unwrap(),
                        r.int().unwrap(),
                        r.int().unwrap(),
                        r.int().unwrap(),
                    );
                    self.state.lock().unwrap().damage = Some(d);
                }
                (id, op::SURFACE_COMMIT) if id == self.surface && id != 0 => {
                    if !self.configured_sent {
                        self.configured_sent = true;
                        // xdg_toplevel.configure(800, 600, [activated])
                        let mut w = ArgWriter::new();
                        w.int(800);
                        w.int(600);
                        w.array(&4u32.to_le_bytes());
                        self.send(&Message::new(
                            self.toplevel,
                            op::TOPLEVEL_EVENT_CONFIGURE,
                            w.finish(),
                        ));
                        // xdg_surface.configure(42)
                        let mut w = ArgWriter::new();
                        w.uint(42);
                        self.send(&Message::new(
                            self.xdg_surface,
                            op::XDG_SURFACE_EVENT_CONFIGURE,
                            w.finish(),
                        ));
                        // xdg_wm_base.ping(7)
                        let mut w = ArgWriter::new();
                        w.uint(7);
                        self.send(&Message::new(
                            id_of("xdg_wm_base"),
                            op::WM_BASE_EVENT_PING,
                            w.finish(),
                        ));
                    } else if self.attached && !self.events_sent {
                        self.events_sent = true;
                        self.send_input_events();
                    }
                }
                _ => {}
            }
        }
        fn send_input_events(&mut self) {
            // Buffer release.
            let buffer = self.state.lock().unwrap().attached_buffer;
            self.send(&Message::new(buffer, op::BUFFER_EVENT_RELEASE, Vec::new()));
            // Pointer enter/motion/button/axis.
            let mut w = ArgWriter::new();
            w.uint(1);
            w.object(self.surface);
            w.fixed(Fixed::from_int(10));
            w.fixed(Fixed::from_int(20));
            self.send(&Message::new(
                self.pointer,
                op::POINTER_EVENT_ENTER,
                w.finish(),
            ));
            let mut w = ArgWriter::new();
            w.uint(100);
            w.fixed(Fixed::from_f64(12.5));
            w.fixed(Fixed::from_int(20));
            self.send(&Message::new(
                self.pointer,
                op::POINTER_EVENT_MOTION,
                w.finish(),
            ));
            let mut w = ArgWriter::new();
            w.uint(2);
            w.uint(101);
            w.uint(0x110);
            w.uint(1);
            self.send(&Message::new(
                self.pointer,
                op::POINTER_EVENT_BUTTON,
                w.finish(),
            ));
            let mut w = ArgWriter::new();
            w.uint(102);
            w.uint(0); // vertical
            w.fixed(Fixed::from_int(15));
            self.send(&Message::new(
                self.pointer,
                op::POINTER_EVENT_AXIS,
                w.finish(),
            ));
            // Keyboard enter + keymap (fd) + shift modifier + 'a' key.
            let mut w = ArgWriter::new();
            w.uint(3);
            w.object(self.surface);
            w.array(&[]);
            self.send(&Message::new(
                self.keyboard,
                op::KEYBOARD_EVENT_ENTER,
                w.finish(),
            ));
            let keymap = "xkb_keycodes { <AC01> = 38; };\n\
                          xkb_symbols { key <AC01> { [ a, A ] }; };\n";
            let name = CString::new("fake-keymap").unwrap();
            let fd = unsafe { memfd_create(name.as_ptr(), MFD_CLOEXEC) };
            assert!(fd >= 0);
            {
                let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
                file.write_all(keymap.as_bytes()).unwrap();
                // Keep the fd: leak the File without closing.
                std::mem::forget(file);
            }
            let mut w = ArgWriter::new();
            w.uint(1); // format xkb v1
            w.uint(keymap.len() as u32);
            self.send_fd(
                &Message::new(self.keyboard, op::KEYBOARD_EVENT_KEYMAP, w.finish()),
                fd,
            );
            unsafe { close(fd) };
            let mut w = ArgWriter::new();
            w.uint(4);
            w.uint(1); // depressed: Shift
            w.uint(0);
            w.uint(0);
            w.uint(0);
            self.send(&Message::new(
                self.keyboard,
                op::KEYBOARD_EVENT_MODIFIERS,
                w.finish(),
            ));
            for state in [1u32, 0] {
                let mut w = ArgWriter::new();
                w.uint(5);
                w.uint(103);
                w.uint(30); // evdev KEY_A
                w.uint(state);
                self.send(&Message::new(
                    self.keyboard,
                    op::KEYBOARD_EVENT_KEY,
                    w.finish(),
                ));
            }
            // Close.
            self.send(&Message::new(
                self.toplevel,
                op::TOPLEVEL_EVENT_CLOSE,
                Vec::new(),
            ));
        }
    }

    use std::os::unix::io::FromRawFd;

    #[test]
    fn mock_compositor_end_to_end() {
        let (client, server) = UnixStream::pair().unwrap();
        let state = Arc::new(Mutex::new(FakeState::default()));
        let fake = Fake {
            stream: server,
            inbuf: Vec::new(),
            fds: VecDeque::new(),
            state: state.clone(),
            registry: 0,
            surface: 0,
            xdg_surface: 0,
            toplevel: 0,
            seat: 0,
            pointer: 0,
            keyboard: 0,
            pool_fd: None,
            configured_sent: false,
            attached: false,
            events_sent: false,
        };
        let server_thread = std::thread::spawn(move || fake.run());

        let config = WindowConfig {
            title: "Mock Window".into(),
            width: 1180,
            height: 760,
        };
        let mut win = WaylandWindow::from_stream(client, &config).unwrap();
        // Configure size wins over the requested size.
        assert_eq!(win.size(), (800, 600));

        let frame = [0xFF112233u32, 0xFF445566, 0xFF778899, 0xFFAABBCC];
        win.present(&frame, 2, 2);

        let mut events = Vec::new();
        for _ in 0..24 {
            match win.next_event(Duration::from_secs(2)) {
                Some(Event::Close) => {
                    events.push(Event::Close);
                    break;
                }
                Some(e) => events.push(e),
                None => break,
            }
        }
        drop(win);
        server_thread.join().unwrap();

        assert!(
            events.contains(&Event::Resize {
                width: 800,
                height: 600
            }),
            "events: {events:?}"
        );
        assert!(events
            .iter()
            .any(|e| matches!(e, Event::MouseMove { x: 13, y: 20, .. })));
        assert!(events.iter().any(|e| matches!(
            e,
            Event::MouseDown {
                button: MouseButton::Left,
                ..
            }
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            Event::Wheel { delta_y, .. } if (*delta_y - 1.0).abs() < 0.01
        )));
        assert!(events.contains(&Event::Focus(true)));
        assert!(events.iter().any(|e| matches!(
            e,
            Event::Key {
                key: Key::Char('A'),
                pressed: true,
                ..
            }
        )));
        assert!(events.contains(&Event::Text("A".to_string())));
        assert_eq!(events.last(), Some(&Event::Close));

        let state = state.lock().unwrap();
        assert_eq!(state.binds["wl_compositor"].1, 4); // capped version
        assert_eq!(state.binds["wl_shm"].1, 1);
        assert_eq!(state.binds["xdg_wm_base"].1, 5);
        assert_eq!(state.binds["wl_seat"].1, 5);
        assert_eq!(state.title, "Mock Window");
        assert_eq!(state.app_id, "unify-explorer");
        assert_eq!(state.acked_serial, 42);
        assert_eq!(state.ponged_serial, 7);
        assert!(state.got_pointer && state.got_keyboard);
        assert_ne!(state.attached_buffer, 0);
        assert_eq!(state.damage, Some((0, 0, 2, 2)));
        let expected: Vec<u8> = frame.iter().flat_map(|p| p.to_le_bytes()).collect();
        assert_eq!(state.pool_pixels, expected);
    }

    #[test]
    fn missing_globals_error() {
        let (client, server) = UnixStream::pair().unwrap();
        let server_thread = std::thread::spawn(move || {
            // Advertise nothing, then answer sync.
            let mut inbuf = Vec::new();
            let mut registry = 0;
            loop {
                if let Some((msg, n)) = decode_message(&inbuf) {
                    inbuf.drain(..n);
                    let mut r = ArgReader::new(&msg.payload);
                    match (msg.object_id, msg.opcode) {
                        (WL_DISPLAY_ID, 1) => registry = r.new_id().unwrap(),
                        (WL_DISPLAY_ID, 0) => {
                            let callback = r.new_id().unwrap();
                            let _ = registry;
                            let mut w = ArgWriter::new();
                            w.uint(0);
                            send_with_fd(
                                &server,
                                &Message::new(callback, 0, w.finish()).to_bytes(),
                                None,
                            )
                            .unwrap();
                            return;
                        }
                        _ => {}
                    }
                    continue;
                }
                let mut buf = [0u8; 4096];
                match recv_chunk(&server, &mut buf) {
                    Ok((0, _)) => return,
                    Ok((n, _)) => inbuf.extend_from_slice(&buf[..n]),
                    Err(_) => return,
                }
            }
        });
        let result = WaylandWindow::from_stream(client, &WindowConfig::default());
        assert!(result.is_err());
        server_thread.join().unwrap();
    }
}
