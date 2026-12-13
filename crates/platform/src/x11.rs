//! Linux X11 backend via direct libX11 FFI (no crates).
//!
//! Clipboard/primary selections with ICCCM INCR incremental transfers in
//! both directions, XDND drop target *and* drag source (dragging files
//! out to other apps runs a modal pointer-grab loop), and the usual
//! window/input/present plumbing behind the `Window` trait.

#![allow(non_camel_case_types, dead_code)]

use crate::clipboard::{IncrReceiver, IncrSender, OwnedClipboard, INCR_THRESHOLD};
use crate::dnd;
use crate::{CursorShape, Event, Key, Modifiers, MouseButton, PlatformError, Window, WindowConfig};
use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CString};
use std::path::PathBuf;
use std::ptr;
use std::time::{Duration, Instant};

type Display = c_void;
type Visual = c_void;
type XID = c_ulong;
type Atom = c_ulong;
type GC = *mut c_void;

const KEY_PRESS: c_int = 2;
const KEY_RELEASE: c_int = 3;
const BUTTON_PRESS: c_int = 4;
const BUTTON_RELEASE: c_int = 5;
const MOTION_NOTIFY: c_int = 6;
const EXPOSE: c_int = 12;
const CONFIGURE_NOTIFY: c_int = 22;
const CLIENT_MESSAGE: c_int = 33;
const FOCUS_IN: c_int = 9;
const FOCUS_OUT: c_int = 10;
const PROPERTY_NOTIFY: c_int = 28;
const SELECTION_CLEAR: c_int = 29;
const SELECTION_REQUEST: c_int = 30;
const SELECTION_NOTIFY: c_int = 31;
const LEAVE_NOTIFY: c_int = 8;
const PROP_MODE_REPLACE: c_int = 0;
const XA_PRIMARY: Atom = 1;
const XA_ATOM: Atom = 4;
const XA_STRING: Atom = 31;
const CURRENT_TIME: c_ulong = 0;
const GRAB_SUCCESS: c_int = 0;
const GRAB_MODE_ASYNC: c_int = 1;
/// PropertyNotify states.
const PROP_NEW_VALUE: c_int = 0;
const PROP_DELETE: c_int = 1;

const EVENT_MASK: c_long = (1 << 0)   // KeyPress
    | (1 << 1)                        // KeyRelease
    | (1 << 2)                        // ButtonPress
    | (1 << 3)                        // ButtonRelease
    | (1 << 5)                        // LeaveWindow
    | (1 << 6)                        // PointerMotion
    | (1 << 15)                       // Exposure
    | (1 << 17)                       // StructureNotify
    | (1 << 21)                       // FocusChange
    | (1 << 22); // PropertyChange (INCR receive)

#[repr(C)]
#[derive(Clone, Copy)]
struct XKeyEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: XID,
    root: XID,
    subwindow: XID,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    keycode: c_uint,
    same_screen: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XButtonEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: XID,
    root: XID,
    subwindow: XID,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    button: c_uint,
    same_screen: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XMotionEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: XID,
    root: XID,
    subwindow: XID,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    is_hint: c_char,
    same_screen: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XConfigureEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    event: XID,
    window: XID,
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    border_width: c_int,
    above: XID,
    override_redirect: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XClientMessageEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: XID,
    message_type: Atom,
    format: c_int,
    data: [c_long; 5],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XSelectionClearEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: XID,
    selection: Atom,
    time: c_ulong,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct XSelectionRequestEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    owner: XID,
    requestor: XID,
    selection: Atom,
    target: Atom,
    property: Atom,
    time: c_ulong,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct XSelectionEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    requestor: XID,
    selection: Atom,
    target: Atom,
    property: Atom,
    time: c_ulong,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XPropertyEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: XID,
    atom: Atom,
    time: c_ulong,
    state: c_int,
}

#[repr(C)]
union XEvent {
    kind: c_int,
    key: XKeyEvent,
    button: XButtonEvent,
    motion: XMotionEvent,
    configure: XConfigureEvent,
    client: XClientMessageEvent,
    selection_clear: XSelectionClearEvent,
    selection_request: XSelectionRequestEvent,
    selection: XSelectionEvent,
    property: XPropertyEvent,
    pad: [c_long; 24],
}

#[repr(C)]
struct XImage {
    width: c_int,
    height: c_int,
    xoffset: c_int,
    format: c_int,
    data: *mut c_char,
    byte_order: c_int,
    bitmap_unit: c_int,
    bitmap_bit_order: c_int,
    bitmap_pad: c_int,
    depth: c_int,
    bytes_per_line: c_int,
    bits_per_pixel: c_int,
    red_mask: c_ulong,
    green_mask: c_ulong,
    blue_mask: c_ulong,
    obdata: *mut c_void,
    // function pointers follow; opaque tail
    funcs: [usize; 6],
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

#[link(name = "X11")]
extern "C" {
    fn XOpenDisplay(name: *const c_char) -> *mut Display;
    fn XCloseDisplay(dpy: *mut Display) -> c_int;
    fn XDefaultScreen(dpy: *mut Display) -> c_int;
    fn XRootWindow(dpy: *mut Display, screen: c_int) -> XID;
    fn XDefaultVisual(dpy: *mut Display, screen: c_int) -> *mut Visual;
    fn XDefaultDepth(dpy: *mut Display, screen: c_int) -> c_int;
    fn XCreateSimpleWindow(
        dpy: *mut Display,
        parent: XID,
        x: c_int,
        y: c_int,
        w: c_uint,
        h: c_uint,
        border_width: c_uint,
        border: c_ulong,
        background: c_ulong,
    ) -> XID;
    fn XSelectInput(dpy: *mut Display, w: XID, mask: c_long) -> c_int;
    fn XMapWindow(dpy: *mut Display, w: XID) -> c_int;
    fn XStoreName(dpy: *mut Display, w: XID, name: *const c_char) -> c_int;
    fn XInternAtom(dpy: *mut Display, name: *const c_char, only_if_exists: c_int) -> Atom;
    fn XSetWMProtocols(dpy: *mut Display, w: XID, protocols: *mut Atom, count: c_int) -> c_int;
    fn XCreateGC(dpy: *mut Display, drawable: XID, mask: c_ulong, values: *mut c_void) -> GC;
    fn XFreeGC(dpy: *mut Display, gc: GC) -> c_int;
    fn XCreateImage(
        dpy: *mut Display,
        visual: *mut Visual,
        depth: c_uint,
        format: c_int,
        offset: c_int,
        data: *mut c_char,
        w: c_uint,
        h: c_uint,
        bitmap_pad: c_int,
        bytes_per_line: c_int,
    ) -> *mut XImage;
    fn XDestroyImage(image: *mut XImage) -> c_int;
    fn XPutImage(
        dpy: *mut Display,
        drawable: XID,
        gc: GC,
        image: *mut XImage,
        src_x: c_int,
        src_y: c_int,
        dst_x: c_int,
        dst_y: c_int,
        w: c_uint,
        h: c_uint,
    ) -> c_int;
    fn XPending(dpy: *mut Display) -> c_int;
    fn XNextEvent(dpy: *mut Display, event: *mut XEvent) -> c_int;
    fn XLookupString(
        event: *mut XKeyEvent,
        buffer: *mut c_char,
        len: c_int,
        keysym: *mut c_ulong,
        status: *mut c_void,
    ) -> c_int;
    fn XFlush(dpy: *mut Display) -> c_int;
    fn XDestroyWindow(dpy: *mut Display, w: XID) -> c_int;
    fn XConnectionNumber(dpy: *mut Display) -> c_int;
    fn XSetSelectionOwner(dpy: *mut Display, selection: Atom, owner: XID, time: c_ulong) -> c_int;
    fn XGetSelectionOwner(dpy: *mut Display, selection: Atom) -> XID;
    fn XConvertSelection(
        dpy: *mut Display,
        selection: Atom,
        target: Atom,
        property: Atom,
        requestor: XID,
        time: c_ulong,
    ) -> c_int;
    fn XChangeProperty(
        dpy: *mut Display,
        w: XID,
        property: Atom,
        ty: Atom,
        format: c_int,
        mode: c_int,
        data: *const u8,
        nelements: c_int,
    ) -> c_int;
    fn XGetWindowProperty(
        dpy: *mut Display,
        w: XID,
        property: Atom,
        offset: c_long,
        length: c_long,
        delete: c_int,
        req_type: Atom,
        actual_type: *mut Atom,
        actual_format: *mut c_int,
        nitems: *mut c_ulong,
        bytes_after: *mut c_ulong,
        prop: *mut *mut u8,
    ) -> c_int;
    fn XSendEvent(
        dpy: *mut Display,
        w: XID,
        propagate: c_int,
        mask: c_long,
        event: *mut XEvent,
    ) -> c_int;
    fn XFree(data: *mut c_void) -> c_int;
    fn XCreateFontCursor(dpy: *mut Display, shape: c_uint) -> XID;
    fn XDefineCursor(dpy: *mut Display, w: XID, cursor: XID) -> c_int;
    fn XFreeCursor(dpy: *mut Display, cursor: XID) -> c_int;
    fn XDeleteProperty(dpy: *mut Display, w: XID, property: Atom) -> c_int;
    fn XGrabPointer(
        dpy: *mut Display,
        grab_window: XID,
        owner_events: c_int,
        event_mask: c_uint,
        pointer_mode: c_int,
        keyboard_mode: c_int,
        confine_to: XID,
        cursor: XID,
        time: c_ulong,
    ) -> c_int;
    fn XUngrabPointer(dpy: *mut Display, time: c_ulong) -> c_int;
    fn XChangeActivePointerGrab(
        dpy: *mut Display,
        event_mask: c_uint,
        cursor: XID,
        time: c_ulong,
    ) -> c_int;
    fn XQueryPointer(
        dpy: *mut Display,
        w: XID,
        root_return: *mut XID,
        child_return: *mut XID,
        root_x: *mut c_int,
        root_y: *mut c_int,
        win_x: *mut c_int,
        win_y: *mut c_int,
        mask_return: *mut c_uint,
    ) -> c_int;
    fn XMoveWindow(dpy: *mut Display, w: XID, x: c_int, y: c_int) -> c_int;
    fn XGetAtomName(dpy: *mut Display, atom: Atom) -> *mut c_char;
    fn XTranslateCoordinates(
        dpy: *mut Display,
        src: XID,
        dest: XID,
        src_x: c_int,
        src_y: c_int,
        dest_x: *mut c_int,
        dest_y: *mut c_int,
        child_return: *mut XID,
    ) -> c_int;
}

extern "C" {
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout_ms: c_int) -> c_int;
}

pub(crate) fn modifiers_from_state(state: c_uint) -> Modifiers {
    Modifiers {
        shift: state & 1 != 0,
        ctrl: state & 4 != 0,
        alt: state & 8 != 0,
        meta: state & 64 != 0,
    }
}

pub(crate) fn key_from_keysym(sym: c_ulong) -> Key {
    match sym {
        0xff0d | 0xff8d => Key::Enter,
        0xff1b => Key::Escape,
        0xff08 => Key::Backspace,
        0xffff => Key::Delete,
        0xff09 | 0xfe20 => Key::Tab,
        0x20 => Key::Space,
        0xff51 => Key::Left,
        0xff53 => Key::Right,
        0xff52 => Key::Up,
        0xff54 => Key::Down,
        0xff50 => Key::Home,
        0xff57 => Key::End,
        0xff55 => Key::PageUp,
        0xff56 => Key::PageDown,
        0xffbe..=0xffc9 => Key::F((sym - 0xffbe + 1) as u8),
        0x20..=0x7e => Key::Char(sym as u8 as char),
        _ => match char::from_u32(sym as u32) {
            Some(c) if !c.is_control() => Key::Char(c),
            _ => Key::Unknown(sym as u32),
        },
    }
}

#[derive(Clone, Copy, Default)]
struct Atoms {
    clipboard: Atom,
    utf8_string: Atom,
    targets: Atom,
    text: Atom,
    crabby_clipboard: Atom,
    crabby_primary: Atom,
    crabby_drop: Atom,
    xdnd_aware: Atom,
    xdnd_enter: Atom,
    xdnd_position: Atom,
    xdnd_status: Atom,
    xdnd_leave: Atom,
    xdnd_drop: Atom,
    xdnd_finished: Atom,
    xdnd_selection: Atom,
    xdnd_action_copy: Atom,
    xdnd_action_move: Atom,
    xdnd_type_list: Atom,
    xdnd_action_list: Atom,
    uri_list: Atom,
    text_plain: Atom,
    text_plain_utf8: Atom,
    incr: Atom,
    image_png: Atom,
}

/// What a pending selection conversion should deliver when it completes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingKind {
    Text,
    Image,
    Drop,
}

struct PendingRequest {
    selection: Atom,
    property: Atom,
    kind: PendingKind,
    /// Set once the owner replies with type INCR.
    incr: Option<IncrReceiver>,
    /// For text: already fell back from UTF8_STRING to STRING.
    fell_back: bool,
}

struct IncrSend {
    requestor: XID,
    property: Atom,
    target: Atom,
    sender: IncrSender,
    started: Instant,
}

pub struct X11Window {
    display: *mut Display,
    window: XID,
    gc: GC,
    screen: c_int,
    wm_delete: Atom,
    width: u32,
    height: u32,
    image: *mut XImage,
    image_w: u32,
    image_h: u32,
    buffer: Vec<u32>,
    queue: VecDeque<Event>,
    atoms: Atoms,
    root: XID,
    clipboard: OwnedClipboard,
    primary: OwnedClipboard,
    pending: Vec<PendingRequest>,
    incr_sends: Vec<IncrSend>,
    /// Incoming XDND drag (we are the target).
    xdnd_source: XID,
    xdnd_accept: bool,
    xdnd_drop_pos: (i32, i32),
    /// Outgoing drag payload served on XdndSelection while dragging out.
    drag_paths: Vec<PathBuf>,
    cursor: XID,
}

// The window is used from a single thread (the UI thread).
unsafe impl Send for X11Window {}

impl X11Window {
    pub fn new(config: &WindowConfig) -> Result<Self, PlatformError> {
        unsafe {
            let display = XOpenDisplay(ptr::null());
            if display.is_null() {
                return Err(PlatformError::NoDisplay(
                    "XOpenDisplay failed (DISPLAY unset?)".into(),
                ));
            }
            let screen = XDefaultScreen(display);
            let root = XRootWindow(display, screen);
            let window = XCreateSimpleWindow(
                display,
                root,
                0,
                0,
                config.width,
                config.height,
                0,
                0,
                0xff_1e1e2e,
            );
            XSelectInput(display, window, EVENT_MASK);
            let mut win = Self {
                display,
                window,
                gc: XCreateGC(display, window, 0, ptr::null_mut()),
                screen,
                wm_delete: 0,
                width: config.width,
                height: config.height,
                image: ptr::null_mut(),
                image_w: 0,
                image_h: 0,
                buffer: Vec::new(),
                queue: VecDeque::new(),
                atoms: Atoms::default(),
                root,
                clipboard: OwnedClipboard::new(),
                primary: OwnedClipboard::new(),
                pending: Vec::new(),
                incr_sends: Vec::new(),
                xdnd_source: 0,
                xdnd_accept: false,
                xdnd_drop_pos: (0, 0),
                drag_paths: Vec::new(),
                cursor: 0,
            };
            win.init_atoms();
            let protocols = CString::new("WM_PROTOCOLS").unwrap();
            let delete = CString::new("WM_DELETE_WINDOW").unwrap();
            win.wm_delete = XInternAtom(display, delete.as_ptr(), 0);
            let _ = XInternAtom(display, protocols.as_ptr(), 0);
            XSetWMProtocols(display, window, &mut win.wm_delete, 1);
            win.set_title(&config.title);
            XMapWindow(display, window);
            XFlush(display);
            Ok(win)
        }
    }

    fn atom(&self, name: &str) -> Atom {
        let c = CString::new(name).unwrap();
        unsafe { XInternAtom(self.display, c.as_ptr(), 0) }
    }

    fn init_atoms(&mut self) {
        self.atoms = Atoms {
            clipboard: self.atom("CLIPBOARD"),
            utf8_string: self.atom("UTF8_STRING"),
            targets: self.atom("TARGETS"),
            text: self.atom("TEXT"),
            crabby_clipboard: self.atom("CRABBY_CLIPBOARD"),
            crabby_primary: self.atom("CRABBY_PRIMARY"),
            crabby_drop: self.atom("CRABBY_DROP"),
            xdnd_aware: self.atom("XdndAware"),
            xdnd_enter: self.atom("XdndEnter"),
            xdnd_position: self.atom("XdndPosition"),
            xdnd_status: self.atom("XdndStatus"),
            xdnd_leave: self.atom("XdndLeave"),
            xdnd_drop: self.atom("XdndDrop"),
            xdnd_finished: self.atom("XdndFinished"),
            xdnd_selection: self.atom("XdndSelection"),
            xdnd_action_copy: self.atom("XdndActionCopy"),
            xdnd_action_move: self.atom("XdndActionMove"),
            xdnd_type_list: self.atom("XdndTypeList"),
            xdnd_action_list: self.atom("XdndActionList"),
            uri_list: self.atom("text/uri-list"),
            text_plain: self.atom("text/plain"),
            text_plain_utf8: self.atom("text/plain;charset=utf-8"),
            incr: self.atom("INCR"),
            image_png: self.atom("image/png"),
        };
        // Advertise XDND support (version in property).
        let version = dnd::XDND_VERSION;
        unsafe {
            XChangeProperty(
                self.display,
                self.window,
                self.atoms.xdnd_aware,
                XA_ATOM,
                32,
                PROP_MODE_REPLACE,
                &version as *const u32 as *const u8,
                1,
            );
        }
    }

    fn target_name(&self, target: Atom) -> Option<&'static str> {
        let a = &self.atoms;
        if target == a.targets {
            Some("TARGETS")
        } else if target == a.utf8_string {
            Some("UTF8_STRING")
        } else if target == a.text {
            Some("TEXT")
        } else if target == a.text_plain_utf8 {
            Some("text/plain;charset=utf-8")
        } else if target == a.text_plain {
            Some("text/plain")
        } else if target == XA_STRING {
            Some("STRING")
        } else {
            None
        }
    }

    /// TARGETS list for a selection we own, if we own it.
    fn offered_targets(&self, selection: Atom) -> Option<Vec<Atom>> {
        let a = &self.atoms;
        if selection == a.clipboard && self.clipboard.owns() {
            Some(vec![
                a.targets,
                a.utf8_string,
                a.text_plain_utf8,
                a.text,
                XA_STRING,
            ])
        } else if selection == XA_PRIMARY && self.primary.owns() {
            Some(vec![
                a.targets,
                a.utf8_string,
                a.text_plain_utf8,
                a.text,
                XA_STRING,
            ])
        } else if selection == a.xdnd_selection && !self.drag_paths.is_empty() {
            Some(vec![a.targets, a.uri_list, a.text_plain_utf8, a.text_plain])
        } else {
            None
        }
    }

    /// Bytes to serve for (selection, target), if we own the selection
    /// and support the target.
    fn serve_bytes(&self, selection: Atom, target: Atom) -> Option<Vec<u8>> {
        let a = &self.atoms;
        if selection == a.xdnd_selection && !self.drag_paths.is_empty() {
            if target == a.uri_list {
                return Some(dnd::encode_uri_list(&self.drag_paths).into_bytes());
            }
            if target == a.text_plain || target == a.text_plain_utf8 {
                let text = self
                    .drag_paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n");
                return Some(text.into_bytes());
            }
            return None;
        }
        let owned = if selection == a.clipboard {
            &self.clipboard
        } else if selection == XA_PRIMARY {
            &self.primary
        } else {
            return None;
        };
        owned.serve(self.target_name(target)?)
    }

    fn serve_selection_request(&mut self, req: XSelectionRequestEvent) {
        unsafe {
            let property = if req.property == 0 {
                req.target
            } else {
                req.property
            };
            let mut ok = false;
            if req.target == self.atoms.targets {
                if let Some(offered) = self.offered_targets(req.selection) {
                    XChangeProperty(
                        self.display,
                        req.requestor,
                        property,
                        XA_ATOM,
                        32,
                        PROP_MODE_REPLACE,
                        offered.as_ptr() as *const u8,
                        offered.len() as c_int,
                    );
                    ok = true;
                }
            } else if let Some(bytes) = self.serve_bytes(req.selection, req.target) {
                if bytes.len() > INCR_THRESHOLD {
                    // INCR: announce type INCR + total size, then feed
                    // chunks as the requestor deletes the property.
                    let total = bytes.len() as u32;
                    XChangeProperty(
                        self.display,
                        req.requestor,
                        property,
                        self.atoms.incr,
                        32,
                        PROP_MODE_REPLACE,
                        &total as *const u32 as *const u8,
                        1,
                    );
                    // Watch for the requestor deleting the property.
                    // (Per-client mask: this doesn't disturb theirs. For
                    // our own window keep the full event mask.)
                    let mask = if req.requestor == self.window {
                        EVENT_MASK
                    } else {
                        1 << 22 // PropertyChangeMask
                    };
                    XSelectInput(self.display, req.requestor, mask);
                    self.incr_sends.push(IncrSend {
                        requestor: req.requestor,
                        property,
                        target: req.target,
                        sender: IncrSender::new(bytes),
                        started: Instant::now(),
                    });
                    ok = true;
                } else {
                    XChangeProperty(
                        self.display,
                        req.requestor,
                        property,
                        req.target,
                        8,
                        PROP_MODE_REPLACE,
                        bytes.as_ptr(),
                        bytes.len() as c_int,
                    );
                    ok = true;
                }
            }
            let mut notify = XEvent { pad: [0; 24] };
            notify.selection = XSelectionEvent {
                kind: SELECTION_NOTIFY,
                serial: 0,
                send_event: 1,
                display: self.display,
                requestor: req.requestor,
                selection: req.selection,
                target: req.target,
                property: if ok { property } else { 0 },
                time: req.time,
            };
            XSendEvent(self.display, req.requestor, 0, 0, &mut notify);
            XFlush(self.display);
        }
    }

    /// A requestor deleted an INCR property: feed the next chunk.
    fn incr_send_step(&mut self, requestor: XID, property: Atom) {
        let Some(index) = self
            .incr_sends
            .iter()
            .position(|s| s.requestor == requestor && s.property == property)
        else {
            return;
        };
        let send = &mut self.incr_sends[index];
        // Copy the chunk out so the borrow ends before the FFI call.
        let chunk = send.sender.next_chunk().map(|c| c.to_vec());
        let done = send.sender.is_done();
        if let Some(chunk) = &chunk {
            unsafe {
                XChangeProperty(
                    self.display,
                    requestor,
                    property,
                    send.target,
                    8,
                    PROP_MODE_REPLACE,
                    chunk.as_ptr(),
                    chunk.len() as c_int,
                );
                XFlush(self.display);
            }
        }
        if done || chunk.is_none() {
            self.incr_sends.remove(index);
        }
    }

    /// Read (and delete) a property on our window: (type, bytes).
    fn read_property(&self, property: Atom) -> Option<(Atom, Vec<u8>)> {
        unsafe {
            let mut actual_type: Atom = 0;
            let mut actual_format: c_int = 0;
            let mut nitems: c_ulong = 0;
            let mut bytes_after: c_ulong = 0;
            let mut prop: *mut u8 = ptr::null_mut();
            let rc = XGetWindowProperty(
                self.display,
                self.window,
                property,
                0,
                1 << 22, // 16 MiB in 32-bit units; bigger must come via INCR
                1,
                0,
                &mut actual_type,
                &mut actual_format,
                &mut nitems,
                &mut bytes_after,
                &mut prop,
            );
            if rc != 0 || actual_type == 0 {
                if !prop.is_null() {
                    XFree(prop as *mut c_void);
                }
                return None;
            }
            // Xlib returns format-32 data as an array of long.
            let unit = match actual_format {
                32 => std::mem::size_of::<c_long>(),
                16 => 2,
                _ => 1,
            };
            let len = nitems as usize * unit;
            let data = if prop.is_null() || len == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(prop, len).to_vec()
            };
            if !prop.is_null() {
                XFree(prop as *mut c_void);
            }
            Some((actual_type, data))
        }
    }

    /// Read a property on another window without deleting it (XdndAware,
    /// XdndTypeList). Returns (type, format, raw bytes).
    fn read_foreign_property(
        &self,
        window: XID,
        property: Atom,
        req_type: Atom,
    ) -> Option<(Atom, c_int, Vec<u8>)> {
        unsafe {
            let mut actual_type: Atom = 0;
            let mut actual_format: c_int = 0;
            let mut nitems: c_ulong = 0;
            let mut bytes_after: c_ulong = 0;
            let mut prop: *mut u8 = ptr::null_mut();
            let rc = XGetWindowProperty(
                self.display,
                window,
                property,
                0,
                1024,
                0,
                req_type,
                &mut actual_type,
                &mut actual_format,
                &mut nitems,
                &mut bytes_after,
                &mut prop,
            );
            if rc != 0 || actual_type == 0 {
                if !prop.is_null() {
                    XFree(prop as *mut c_void);
                }
                return None;
            }
            // Xlib returns format-32 data as an array of long.
            let unit = match actual_format {
                32 => std::mem::size_of::<c_long>(),
                16 => 2,
                _ => 1,
            };
            let len = nitems as usize * unit;
            let data = if prop.is_null() || len == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(prop, len).to_vec()
            };
            if !prop.is_null() {
                XFree(prop as *mut c_void);
            }
            Some((actual_type, actual_format, data))
        }
    }

    /// Ask the owner of `selection` to convert to `target`, delivering
    /// the result according to `kind` (INCR handled transparently).
    fn convert_selection(
        &mut self,
        selection: Atom,
        target: Atom,
        kind: PendingKind,
        time: c_ulong,
    ) {
        let property = match kind {
            PendingKind::Text if selection == XA_PRIMARY => self.atoms.crabby_primary,
            PendingKind::Drop => self.atoms.crabby_drop,
            _ => self.atoms.crabby_clipboard,
        };
        self.pending.retain(|p| p.selection != selection);
        self.pending.push(PendingRequest {
            selection,
            property,
            kind,
            incr: None,
            fell_back: false,
        });
        unsafe {
            XConvertSelection(self.display, selection, target, property, self.window, time);
            XFlush(self.display);
        }
    }

    /// A selection conversion finished (or failed with empty bytes).
    fn deliver_selection(&mut self, kind: PendingKind, bytes: Vec<u8>) {
        match kind {
            PendingKind::Text => {
                self.queue.push_back(Event::PasteText(
                    String::from_utf8_lossy(&bytes).into_owned(),
                ));
            }
            PendingKind::Image => {
                self.queue.push_back(Event::PasteImage {
                    mime: "image/png".into(),
                    bytes,
                });
            }
            PendingKind::Drop => {
                let text = String::from_utf8_lossy(&bytes);
                let paths = dnd::parse_uri_list(&text);
                let (x, y) = self.xdnd_drop_pos;
                let success = !paths.is_empty();
                self.queue.push_back(Event::DropFiles { paths, x, y });
                if self.xdnd_source != 0 {
                    self.send_client(
                        self.xdnd_source,
                        self.atoms.xdnd_finished,
                        dnd::xdnd_finished_data(self.window, success, self.atoms.xdnd_action_copy)
                            .map(|v| v as c_long),
                    );
                    self.xdnd_source = 0;
                }
            }
        }
    }

    fn on_selection_notify(&mut self, sel: XSelectionEvent) {
        let Some(index) = self
            .pending
            .iter()
            .position(|p| p.selection == sel.selection)
        else {
            return;
        };
        if sel.property == 0 {
            // Conversion refused. Text: retry once with STRING (some
            // owners only offer that); image/drop: deliver empty.
            let pending = &mut self.pending[index];
            if pending.kind == PendingKind::Text && !pending.fell_back {
                pending.fell_back = true;
                let (selection, property) = (pending.selection, pending.property);
                unsafe {
                    XConvertSelection(
                        self.display,
                        selection,
                        XA_STRING,
                        property,
                        self.window,
                        CURRENT_TIME,
                    );
                    XFlush(self.display);
                }
            } else {
                let pending = self.pending.remove(index);
                self.deliver_selection(pending.kind, Vec::new());
            }
            return;
        }
        let property = sel.property;
        match self.read_property(property) {
            Some((ty, _bytes)) if ty == self.atoms.incr => {
                // INCR announced; deleting the property (read_property
                // already did) tells the owner to start sending chunks.
                self.pending[index].incr = Some(IncrReceiver::new());
                self.pending[index].property = property;
            }
            Some((_ty, bytes)) => {
                let pending = self.pending.remove(index);
                self.deliver_selection(pending.kind, bytes);
            }
            None => {
                let pending = self.pending.remove(index);
                self.deliver_selection(pending.kind, Vec::new());
            }
        }
    }

    fn on_property_notify(&mut self, ev: XPropertyEvent) {
        if ev.state == PROP_DELETE {
            self.incr_send_step(ev.window, ev.atom);
            return;
        }
        if ev.state != PROP_NEW_VALUE || ev.window != self.window {
            return;
        }
        // INCR chunk arriving on our property.
        let Some(index) = self
            .pending
            .iter()
            .position(|p| p.incr.is_some() && p.property == ev.atom)
        else {
            return;
        };
        let Some((_ty, chunk)) = self.read_property(ev.atom) else {
            return;
        };
        let done = self.pending[index]
            .incr
            .as_mut()
            .map(|r| r.push(&chunk))
            .unwrap_or(true);
        if done {
            let pending = self.pending.remove(index);
            let bytes = pending.incr.map(|r| r.into_data()).unwrap_or_default();
            self.deliver_selection(pending.kind, bytes);
        }
    }

    fn root_to_window(&self, root_x: i32, root_y: i32) -> (i32, i32) {
        unsafe {
            let (mut wx, mut wy, mut child): (c_int, c_int, XID) = (root_x, root_y, 0);
            XTranslateCoordinates(
                self.display,
                self.root,
                self.window,
                root_x,
                root_y,
                &mut wx,
                &mut wy,
                &mut child,
            );
            (wx, wy)
        }
    }

    fn send_client(&self, dest: XID, message_type: Atom, data: [c_long; 5]) {
        unsafe {
            let mut ev = XEvent { pad: [0; 24] };
            ev.client = XClientMessageEvent {
                kind: CLIENT_MESSAGE,
                serial: 0,
                send_event: 1,
                display: self.display,
                window: dest,
                message_type,
                format: 32,
                data,
            };
            XSendEvent(self.display, dest, 0, 0, &mut ev);
            XFlush(self.display);
        }
    }

    fn drain(&mut self) {
        unsafe {
            while XPending(self.display) > 0 {
                let mut ev = XEvent { pad: [0; 24] };
                XNextEvent(self.display, &mut ev);
                self.translate(&mut ev);
            }
        }
    }

    fn translate(&mut self, ev: &mut XEvent) {
        unsafe {
            match ev.kind {
                KEY_PRESS | KEY_RELEASE => {
                    let pressed = ev.kind == KEY_PRESS;
                    let mut buf = [0 as c_char; 32];
                    let mut keysym: c_ulong = 0;
                    let n = XLookupString(
                        &mut ev.key,
                        buf.as_mut_ptr(),
                        32,
                        &mut keysym,
                        ptr::null_mut(),
                    );
                    let modifiers = modifiers_from_state(ev.key.state);
                    self.queue.push_back(Event::Key {
                        key: key_from_keysym(keysym),
                        pressed,
                        modifiers,
                    });
                    if pressed && n > 0 && !modifiers.ctrl && !modifiers.alt {
                        let bytes: Vec<u8> = buf[..n as usize].iter().map(|&b| b as u8).collect();
                        if let Ok(s) = String::from_utf8(bytes) {
                            if s.chars().all(|c| !c.is_control()) && !s.is_empty() {
                                self.queue.push_back(Event::Text(s));
                            }
                        }
                    }
                }
                BUTTON_PRESS | BUTTON_RELEASE => {
                    let b = ev.button;
                    let modifiers = modifiers_from_state(b.state);
                    match b.button {
                        4..=7 => {
                            if ev.kind == BUTTON_PRESS {
                                let (dx, dy) = match b.button {
                                    4 => (0.0, -1.0),
                                    5 => (0.0, 1.0),
                                    6 => (-1.0, 0.0),
                                    _ => (1.0, 0.0),
                                };
                                self.queue.push_back(Event::Wheel {
                                    x: b.x,
                                    y: b.y,
                                    delta_x: dx,
                                    delta_y: dy,
                                    modifiers,
                                });
                            }
                        }
                        _ => {
                            let button = match b.button {
                                1 => MouseButton::Left,
                                2 => MouseButton::Middle,
                                3 => MouseButton::Right,
                                other => MouseButton::Other(other as u8),
                            };
                            let e = if ev.kind == BUTTON_PRESS {
                                Event::MouseDown {
                                    x: b.x,
                                    y: b.y,
                                    button,
                                    modifiers,
                                }
                            } else {
                                Event::MouseUp {
                                    x: b.x,
                                    y: b.y,
                                    button,
                                    modifiers,
                                }
                            };
                            self.queue.push_back(e);
                        }
                    }
                }
                MOTION_NOTIFY => {
                    let m = ev.motion;
                    self.queue.push_back(Event::MouseMove {
                        x: m.x,
                        y: m.y,
                        modifiers: modifiers_from_state(m.state),
                    });
                }
                CONFIGURE_NOTIFY => {
                    let c = ev.configure;
                    let (w, h) = (c.width.max(1) as u32, c.height.max(1) as u32);
                    if (w, h) != (self.width, self.height) {
                        self.width = w;
                        self.height = h;
                        self.queue.push_back(Event::Resize {
                            width: w,
                            height: h,
                        });
                    }
                }
                EXPOSE => {
                    self.queue.push_back(Event::Resize {
                        width: self.width,
                        height: self.height,
                    });
                }
                FOCUS_IN => self.queue.push_back(Event::Focus(true)),
                FOCUS_OUT => self.queue.push_back(Event::Focus(false)),
                SELECTION_CLEAR => {
                    let selection = ev.selection_clear.selection;
                    if selection == self.atoms.clipboard {
                        self.clipboard.clear();
                    } else if selection == XA_PRIMARY {
                        self.primary.clear();
                    }
                }
                SELECTION_REQUEST => {
                    let req = ev.selection_request;
                    self.serve_selection_request(req);
                }
                SELECTION_NOTIFY => {
                    let sel = ev.selection;
                    self.on_selection_notify(sel);
                }
                PROPERTY_NOTIFY => {
                    let prop = ev.property;
                    self.on_property_notify(prop);
                }
                LEAVE_NOTIFY => {
                    self.queue.push_back(Event::PointerLeave);
                }
                CLIENT_MESSAGE => {
                    let msg = ev.client;
                    if msg.message_type == self.atoms.xdnd_enter {
                        let (source, _version, mut types, has_list) =
                            dnd::parse_xdnd_enter(&msg.data);
                        self.xdnd_source = source;
                        if has_list {
                            // Full type list lives on the source window.
                            if let Some((_ty, _fmt, bytes)) = self.read_foreign_property(
                                source,
                                self.atoms.xdnd_type_list,
                                XA_ATOM,
                            ) {
                                types = bytes
                                    .chunks_exact(8)
                                    .map(|c| u64::from_ne_bytes(c.try_into().unwrap()))
                                    .collect();
                            }
                        }
                        self.xdnd_accept = types.contains(&self.atoms.uri_list);
                    } else if msg.message_type == self.atoms.xdnd_position {
                        let (root_x, root_y) = dnd::unpack_position(msg.data[2]);
                        let (x, y) = self.root_to_window(root_x, root_y);
                        self.xdnd_drop_pos = (x, y);
                        if self.xdnd_source != 0 {
                            self.send_client(
                                self.xdnd_source,
                                self.atoms.xdnd_status,
                                dnd::xdnd_status_data(
                                    self.window,
                                    self.xdnd_accept,
                                    if self.xdnd_accept {
                                        self.atoms.xdnd_action_copy
                                    } else {
                                        0
                                    },
                                )
                                .map(|v| v as c_long),
                            );
                        }
                        self.queue.push_back(Event::DragOver { x, y });
                    } else if msg.message_type == self.atoms.xdnd_leave {
                        self.xdnd_source = 0;
                        self.queue.push_back(Event::DragLeave);
                    } else if msg.message_type == self.atoms.xdnd_drop {
                        if self.xdnd_accept {
                            self.convert_selection(
                                self.atoms.xdnd_selection,
                                self.atoms.uri_list,
                                PendingKind::Drop,
                                msg.data[2] as c_ulong,
                            );
                        } else if self.xdnd_source != 0 {
                            self.send_client(
                                self.xdnd_source,
                                self.atoms.xdnd_finished,
                                dnd::xdnd_finished_data(self.window, false, 0).map(|v| v as c_long),
                            );
                            self.xdnd_source = 0;
                        }
                    } else if msg.data[0] as Atom == self.wm_delete {
                        self.queue.push_back(Event::Close);
                    }
                }
                _ => {}
            }
        }
    }
}

impl X11Window {
    /// Deepest XDND-aware window under the pointer (not our own window),
    /// with the protocol version to speak to it.
    fn xdnd_target_at(&self) -> Option<(XID, u32)> {
        unsafe {
            let mut chain: Vec<XID> = Vec::new();
            let mut win = self.root;
            loop {
                let (mut root_ret, mut child): (XID, XID) = (0, 0);
                let (mut rx, mut ry, mut wx, mut wy): (c_int, c_int, c_int, c_int) = (0, 0, 0, 0);
                let mut mask: c_uint = 0;
                let ok = XQueryPointer(
                    self.display,
                    win,
                    &mut root_ret,
                    &mut child,
                    &mut rx,
                    &mut ry,
                    &mut wx,
                    &mut wy,
                    &mut mask,
                );
                if ok == 0 || child == 0 {
                    break;
                }
                chain.push(child);
                win = child;
                if chain.len() > 64 {
                    break;
                }
            }
            if chain.contains(&self.window) {
                return None; // over ourselves: internal drag territory
            }
            for &candidate in chain.iter().rev() {
                if let Some((_ty, _fmt, bytes)) =
                    self.read_foreign_property(candidate, self.atoms.xdnd_aware, XA_ATOM)
                {
                    if bytes.len() >= 8 {
                        let version = u64::from_ne_bytes(bytes[..8].try_into().unwrap()) as u32;
                        if version >= 1 {
                            return Some((candidate, version.min(dnd::XDND_VERSION)));
                        }
                    }
                }
            }
            None
        }
    }

    /// Modal XDND drag source: grab the pointer, track the target window
    /// under it (XdndEnter/Position/Leave), drop on button release, and
    /// serve XdndSelection until XdndFinished. The button is already
    /// held when this is called (pointer just left our window).
    fn run_file_drag(&mut self, paths: &[PathBuf]) -> bool {
        if paths.is_empty() {
            return false;
        }
        // Flush stale input (e.g. the motion that preceded the button
        // press) into the app queue, then confirm the button is still
        // held; otherwise there is no drag to take over.
        self.drain();
        let button_held = unsafe {
            let (mut root_ret, mut child): (XID, XID) = (0, 0);
            let (mut rx, mut ry, mut wx, mut wy): (c_int, c_int, c_int, c_int) = (0, 0, 0, 0);
            let mut mask: c_uint = 0;
            XQueryPointer(
                self.display,
                self.root,
                &mut root_ret,
                &mut child,
                &mut rx,
                &mut ry,
                &mut wx,
                &mut wy,
                &mut mask,
            ) != 0
                && mask & (1 << 8) != 0 // Button1Mask
        };
        if !button_held {
            return false;
        }
        self.drag_paths = paths.to_vec();
        let type_atoms = [
            self.atoms.uri_list,
            self.atoms.text_plain_utf8,
            self.atoms.text_plain,
        ];
        let action_atoms = [self.atoms.xdnd_action_copy];
        unsafe {
            XChangeProperty(
                self.display,
                self.window,
                self.atoms.xdnd_type_list,
                XA_ATOM,
                32,
                PROP_MODE_REPLACE,
                type_atoms.as_ptr() as *const u8,
                type_atoms.len() as c_int,
            );
            XChangeProperty(
                self.display,
                self.window,
                self.atoms.xdnd_action_list,
                XA_ATOM,
                32,
                PROP_MODE_REPLACE,
                action_atoms.as_ptr() as *const u8,
                action_atoms.len() as c_int,
            );
            XSetSelectionOwner(
                self.display,
                self.atoms.xdnd_selection,
                self.window,
                CURRENT_TIME,
            );
            XFlush(self.display);
            if XGetSelectionOwner(self.display, self.atoms.xdnd_selection) != self.window {
                self.drag_paths.clear();
                return false;
            }
        }
        const GRAB_MASK: c_uint = (1 << 3) | (1 << 6); // ButtonRelease | PointerMotion
        let cursor_accept = unsafe { XCreateFontCursor(self.display, 60) }; // hand2
        let cursor_reject = unsafe { XCreateFontCursor(self.display, 0) }; // X_cursor
        let grabbed = unsafe {
            XGrabPointer(
                self.display,
                self.window,
                0,
                GRAB_MASK,
                GRAB_MODE_ASYNC,
                GRAB_MODE_ASYNC,
                0,
                cursor_reject,
                CURRENT_TIME,
            )
        };
        if grabbed != GRAB_SUCCESS {
            unsafe {
                XFreeCursor(self.display, cursor_accept);
                XFreeCursor(self.display, cursor_reject);
            }
            self.drag_paths.clear();
            return false;
        }

        let mut target: Option<(XID, u32)> = None;
        let mut accepted = false;
        let mut action_atom = self.atoms.xdnd_action_copy;
        let mut awaiting_status = false;
        let mut status_rect: Option<(i32, i32, u32, u32)> = None;
        let mut pointer_root = (0i32, 0i32);
        let mut sent_pos: Option<(i32, i32)> = None;
        let mut last_time: c_ulong = CURRENT_TIME;
        let mut dropped = false;
        let mut finished: Option<bool> = None;
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut drop_deadline: Option<Instant> = None;

        // Initial target/position from the current pointer location.
        unsafe {
            let (mut root_ret, mut child): (XID, XID) = (0, 0);
            let (mut rx, mut ry, mut wx, mut wy): (c_int, c_int, c_int, c_int) = (0, 0, 0, 0);
            let mut mask: c_uint = 0;
            if XQueryPointer(
                self.display,
                self.root,
                &mut root_ret,
                &mut child,
                &mut rx,
                &mut ry,
                &mut wx,
                &mut wy,
                &mut mask,
            ) != 0
            {
                pointer_root = (rx, ry);
            }
        }

        'drag: loop {
            // Target tracking + Position sending.
            if !dropped {
                let new_target = self.xdnd_target_at();
                if new_target.map(|t| t.0) != target.map(|t| t.0) {
                    if let Some((old, _)) = target {
                        self.send_client(
                            old,
                            self.atoms.xdnd_leave,
                            [self.window as c_long, 0, 0, 0, 0],
                        );
                    }
                    target = new_target;
                    accepted = false;
                    awaiting_status = false;
                    status_rect = None;
                    sent_pos = None;
                    if let Some((win, version)) = target {
                        self.send_client(
                            win,
                            self.atoms.xdnd_enter,
                            dnd::xdnd_enter_data(self.window, version, &type_atoms)
                                .map(|v| v as c_long),
                        );
                    }
                    self.update_drag_cursor(GRAB_MASK, accepted, cursor_accept, cursor_reject);
                }
                if let Some((win, _)) = target {
                    let inside_rect = status_rect
                        .map(|(x, y, w, h)| {
                            pointer_root.0 >= x
                                && pointer_root.1 >= y
                                && pointer_root.0 < x + w as i32
                                && pointer_root.1 < y + h as i32
                        })
                        .unwrap_or(false);
                    if sent_pos != Some(pointer_root) && !awaiting_status && !inside_rect {
                        self.send_client(
                            win,
                            self.atoms.xdnd_position,
                            dnd::xdnd_position_data(
                                self.window,
                                pointer_root.0,
                                pointer_root.1,
                                last_time,
                                action_atom,
                            )
                            .map(|v| v as c_long),
                        );
                        sent_pos = Some(pointer_root);
                        awaiting_status = true;
                    }
                }
            }

            if finished.is_some() {
                break;
            }
            if Instant::now() > deadline {
                break;
            }
            if let Some(limit) = drop_deadline {
                if Instant::now() > limit {
                    break;
                }
            }

            // Wait briefly for the next event.
            let mut pfd = PollFd {
                fd: unsafe { XConnectionNumber(self.display) },
                events: 1,
                revents: 0,
            };
            unsafe { poll(&mut pfd, 1, 50) };
            // Prune abandoned INCR sends.
            self.incr_sends
                .retain(|s| s.started.elapsed() < Duration::from_secs(60));

            while unsafe { XPending(self.display) } > 0 {
                let mut ev = XEvent { pad: [0; 24] };
                unsafe { XNextEvent(self.display, &mut ev) };
                match unsafe { ev.kind } {
                    MOTION_NOTIFY => {
                        let m = unsafe { ev.motion };
                        pointer_root = (m.x_root, m.y_root);
                        last_time = m.time;
                        if m.state & (1 << 8) == 0 && !dropped {
                            // Button1 no longer held (release missed): drop.
                            if self.finish_drag_drop(
                                target,
                                accepted,
                                last_time,
                                &mut drop_deadline,
                            ) {
                                dropped = true;
                            } else {
                                break 'drag;
                            }
                        }
                    }
                    BUTTON_RELEASE => {
                        let b = unsafe { ev.button };
                        last_time = b.time;
                        pointer_root = (b.x_root, b.y_root);
                        if b.button == 1 && !dropped {
                            if self.finish_drag_drop(
                                target,
                                accepted,
                                last_time,
                                &mut drop_deadline,
                            ) {
                                dropped = true;
                            } else {
                                break 'drag;
                            }
                        }
                    }
                    KEY_PRESS => {
                        let mut buf = [0 as c_char; 8];
                        let mut keysym: c_ulong = 0;
                        unsafe {
                            XLookupString(
                                &mut ev.key,
                                buf.as_mut_ptr(),
                                8,
                                &mut keysym,
                                ptr::null_mut(),
                            );
                        }
                        if keysym == 0xff1b && !dropped {
                            // Escape cancels.
                            if let Some((win, _)) = target {
                                self.send_client(
                                    win,
                                    self.atoms.xdnd_leave,
                                    [self.window as c_long, 0, 0, 0, 0],
                                );
                            }
                            break 'drag;
                        }
                    }
                    CLIENT_MESSAGE => {
                        let msg = unsafe { ev.client };
                        if msg.message_type == self.atoms.xdnd_status {
                            let status = dnd::parse_xdnd_status(&msg.data);
                            if Some(status.target) == target.map(|t| t.0) {
                                awaiting_status = false;
                                accepted = status.accept;
                                if status.action_atom != 0 {
                                    action_atom = status.action_atom;
                                }
                                status_rect = if status.want_position {
                                    None
                                } else {
                                    Some(status.rect)
                                };
                                self.update_drag_cursor(
                                    GRAB_MASK,
                                    accepted,
                                    cursor_accept,
                                    cursor_reject,
                                );
                            }
                        } else if msg.message_type == self.atoms.xdnd_finished {
                            let (_target, success, _action) = dnd::parse_xdnd_finished(&msg.data);
                            finished = Some(success);
                        } else {
                            self.translate(&mut ev);
                        }
                    }
                    _ => self.translate(&mut ev),
                }
            }
        }

        unsafe {
            XUngrabPointer(self.display, CURRENT_TIME);
            XFreeCursor(self.display, cursor_accept);
            XFreeCursor(self.display, cursor_reject);
            if XGetSelectionOwner(self.display, self.atoms.xdnd_selection) == self.window {
                XSetSelectionOwner(self.display, self.atoms.xdnd_selection, 0, CURRENT_TIME);
            }
            XFlush(self.display);
        }
        self.drag_paths.clear();
        self.queue.push_back(Event::DragFinished {
            accepted: finished.unwrap_or(false),
        });
        true
    }

    fn update_drag_cursor(
        &self,
        grab_mask: c_uint,
        accepted: bool,
        cursor_accept: XID,
        cursor_reject: XID,
    ) {
        unsafe {
            XChangeActivePointerGrab(
                self.display,
                grab_mask,
                if accepted {
                    cursor_accept
                } else {
                    cursor_reject
                },
                CURRENT_TIME,
            );
            XFlush(self.display);
        }
    }

    /// Button released: send XdndDrop if a target accepted, else
    /// XdndLeave. Returns true when a drop is in flight (keep serving
    /// the selection until XdndFinished).
    fn finish_drag_drop(
        &mut self,
        target: Option<(XID, u32)>,
        accepted: bool,
        time: c_ulong,
        drop_deadline: &mut Option<Instant>,
    ) -> bool {
        match target {
            Some((win, _)) if accepted => {
                self.send_client(
                    win,
                    self.atoms.xdnd_drop,
                    dnd::xdnd_drop_data(self.window, time).map(|v| v as c_long),
                );
                *drop_deadline = Some(Instant::now() + Duration::from_secs(5));
                true
            }
            Some((win, _)) => {
                self.send_client(
                    win,
                    self.atoms.xdnd_leave,
                    [self.window as c_long, 0, 0, 0, 0],
                );
                false
            }
            None => false,
        }
    }
}

impl Window for X11Window {
    fn native_handle(&self) -> Option<crate::NativeHandle> {
        Some(crate::NativeHandle::Xlib {
            display: self.display as *mut std::ffi::c_void,
            window: self.window,
        })
    }

    fn next_event(&mut self, timeout: Duration) -> Option<Event> {
        // Abandon INCR sends whose requestor went away.
        self.incr_sends
            .retain(|s| s.started.elapsed() < Duration::from_secs(60));
        self.drain();
        if self.queue.is_empty() {
            let mut pfd = PollFd {
                fd: unsafe { XConnectionNumber(self.display) },
                events: 1, // POLLIN
                revents: 0,
            };
            let ms = timeout.as_millis().min(i32::MAX as u128) as c_int;
            unsafe { poll(&mut pfd, 1, ms) };
            self.drain();
        }
        self.queue.pop_front()
    }

    fn present(&mut self, framebuffer: &[u32], width: u32, height: u32) {
        self.present_region(framebuffer, width, height, (0, 0, width, height));
    }

    fn present_region(
        &mut self,
        framebuffer: &[u32],
        width: u32,
        height: u32,
        region: (u32, u32, u32, u32),
    ) {
        if width == 0 || height == 0 || framebuffer.len() < (width * height) as usize {
            return;
        }
        // Clamp the damage region to the frame.
        let rx = region.0.min(width);
        let ry = region.1.min(height);
        let rw = region.2.min(width - rx);
        let rh = region.3.min(height - ry);
        if rw == 0 || rh == 0 {
            return;
        }
        unsafe {
            if self.image.is_null() || (self.image_w, self.image_h) != (width, height) {
                if !self.image.is_null() {
                    (*self.image).data = ptr::null_mut(); // buffer owned by us
                    XDestroyImage(self.image);
                }
                self.buffer = vec![0; (width * height) as usize];
                self.image = XCreateImage(
                    self.display,
                    XDefaultVisual(self.display, self.screen),
                    XDefaultDepth(self.display, self.screen) as c_uint,
                    2, // ZPixmap
                    0,
                    self.buffer.as_mut_ptr() as *mut c_char,
                    width,
                    height,
                    32,
                    (width * 4) as c_int,
                );
                self.image_w = width;
                self.image_h = height;
                if self.image.is_null() {
                    return;
                }
            }
            // Copy only the damaged rows into the XImage buffer;
            // XPutImage then sends just that sub-rectangle.
            for row in ry..ry + rh {
                let src = (row * width + rx) as usize;
                self.buffer[src..src + rw as usize]
                    .copy_from_slice(&framebuffer[src..src + rw as usize]);
            }
            (*self.image).data = self.buffer.as_mut_ptr() as *mut c_char;
            XPutImage(
                self.display,
                self.window,
                self.gc,
                self.image,
                rx as c_int,
                ry as c_int,
                rx as c_int,
                ry as c_int,
                rw,
                rh,
            );
            XFlush(self.display);
        }
    }

    fn set_title(&mut self, title: &str) {
        if let Ok(c) = CString::new(title) {
            unsafe {
                XStoreName(self.display, self.window, c.as_ptr());
                XFlush(self.display);
            }
        }
    }

    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn set_cursor(&mut self, shape: CursorShape) {
        unsafe {
            let cursor = XCreateFontCursor(self.display, shape.x11_font_cursor());
            if cursor != 0 {
                XDefineCursor(self.display, self.window, cursor);
                if self.cursor != 0 {
                    XFreeCursor(self.display, self.cursor);
                }
                self.cursor = cursor;
                XFlush(self.display);
            }
        }
    }

    fn set_clipboard_text(&mut self, text: String) {
        self.clipboard.set(text);
        unsafe {
            XSetSelectionOwner(
                self.display,
                self.atoms.clipboard,
                self.window,
                CURRENT_TIME,
            );
            XFlush(self.display);
            if XGetSelectionOwner(self.display, self.atoms.clipboard) != self.window {
                self.clipboard.clear();
            }
        }
    }

    fn request_clipboard_text(&mut self) {
        self.convert_selection(
            self.atoms.clipboard,
            self.atoms.utf8_string,
            PendingKind::Text,
            CURRENT_TIME,
        );
    }

    fn request_clipboard_image(&mut self) {
        self.convert_selection(
            self.atoms.clipboard,
            self.atoms.image_png,
            PendingKind::Image,
            CURRENT_TIME,
        );
    }

    fn set_primary_text(&mut self, text: String) {
        self.primary.set(text);
        unsafe {
            XSetSelectionOwner(self.display, XA_PRIMARY, self.window, CURRENT_TIME);
            XFlush(self.display);
            if XGetSelectionOwner(self.display, XA_PRIMARY) != self.window {
                self.primary.clear();
            }
        }
    }

    fn request_primary_text(&mut self) {
        self.convert_selection(
            XA_PRIMARY,
            self.atoms.utf8_string,
            PendingKind::Text,
            CURRENT_TIME,
        );
    }

    fn start_file_drag(&mut self, paths: &[PathBuf]) -> bool {
        self.run_file_drag(paths)
    }
}

impl Drop for X11Window {
    fn drop(&mut self) {
        unsafe {
            if !self.image.is_null() {
                (*self.image).data = ptr::null_mut();
                XDestroyImage(self.image);
            }
            if self.cursor != 0 {
                XFreeCursor(self.display, self.cursor);
            }
            XFreeGC(self.display, self.gc);
            XDestroyWindow(self.display, self.window);
            XCloseDisplay(self.display);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keysym_mapping() {
        assert_eq!(key_from_keysym(0xff0d), Key::Enter);
        assert_eq!(key_from_keysym(0xff1b), Key::Escape);
        assert_eq!(key_from_keysym(b'a' as c_ulong), Key::Char('a'));
        assert_eq!(key_from_keysym(0xffbe), Key::F(1));
        assert_eq!(key_from_keysym(0xff51), Key::Left);
    }

    #[test]
    fn state_modifiers() {
        let m = modifiers_from_state(1 | 4 | 64);
        assert!(m.shift && m.ctrl && m.meta && !m.alt);
    }

    // ---- Xvfb integration tests (skipped without Xvfb/xdotool) ----------

    static XVFB_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct XvfbGuard {
        child: std::process::Child,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for XvfbGuard {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            std::env::remove_var("DISPLAY");
        }
    }

    fn start_xvfb(display: u32) -> Option<XvfbGuard> {
        let lock = XVFB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Clear stale socket/lock from a previously killed server.
        let _ = std::fs::remove_file(format!("/tmp/.X11-unix/X{display}"));
        let _ = std::fs::remove_file(format!("/tmp/.X{display}-lock"));
        let child = std::process::Command::new("Xvfb")
            .args([
                format!(":{display}"),
                "-screen".into(),
                "0".into(),
                "1024x768x24".into(),
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        let socket = format!("/tmp/.X11-unix/X{display}");
        for _ in 0..100 {
            if std::path::Path::new(&socket).exists() {
                std::env::set_var("DISPLAY", format!(":{display}"));
                return Some(XvfbGuard { child, _lock: lock });
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }

    fn small_window(title: &str) -> X11Window {
        X11Window::new(&WindowConfig {
            title: title.into(),
            width: 200,
            height: 200,
        })
        .expect("window on Xvfb")
    }

    #[test]
    fn xvfb_incr_clipboard_and_primary() {
        let Some(_xvfb) = start_xvfb(187) else { return };
        let mut owner = small_window("owner");
        let mut requester = small_window("requester");
        // 1 MiB > INCR_THRESHOLD: forces INCR in both directions.
        let big: String = (0..1_000_000)
            .map(|i| (b'a' + (i % 26) as u8) as char)
            .collect();
        owner.set_clipboard_text(big.clone());
        owner.set_primary_text("primary-hello".into());

        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop2 = stop.clone();
        let owner_thread = std::thread::spawn(move || {
            while !stop2.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = owner.next_event(Duration::from_millis(50));
            }
        });

        requester.request_clipboard_text();
        let mut got = None;
        for _ in 0..40 {
            if let Some(Event::PasteText(text)) = requester.next_event(Duration::from_millis(250)) {
                got = Some(text);
                break;
            }
        }
        assert_eq!(got.as_deref(), Some(big.as_str()));

        requester.request_primary_text();
        let mut got = None;
        for _ in 0..40 {
            if let Some(Event::PasteText(text)) = requester.next_event(Duration::from_millis(250)) {
                got = Some(text);
                break;
            }
        }
        assert_eq!(got.as_deref(), Some("primary-hello"));

        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        owner_thread.join().unwrap();
    }

    #[test]
    fn xvfb_xdnd_drag_out_two_windows() {
        if std::process::Command::new("xdotool")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_err()
        {
            return;
        }
        let Some(_xvfb) = start_xvfb(188) else { return };
        let display = std::env::var("DISPLAY").unwrap();
        let mut source = small_window("source");
        let mut target = small_window("target");
        unsafe {
            XMoveWindow(target.display, target.window, 400, 0);
            XFlush(target.display);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let target_thread = std::thread::spawn(move || {
            for _ in 0..200 {
                match target.next_event(Duration::from_millis(100)) {
                    Some(Event::DropFiles { paths, x, y }) => {
                        let _ = tx.send((paths, x, y));
                        return;
                    }
                    _ => {}
                }
            }
        });
        std::thread::sleep(Duration::from_millis(300));

        let xdotool = |args: &[&str]| {
            std::process::Command::new("xdotool")
                .args(args)
                .env("DISPLAY", &display)
                .status()
                .expect("xdotool runs");
        };
        xdotool(&["mousemove", "100", "100", "mousedown", "1"]);
        std::thread::sleep(Duration::from_millis(200));
        let mover = {
            let display = display.clone();
            std::thread::spawn(move || {
                let run = |args: &[&str]| {
                    std::process::Command::new("xdotool")
                        .args(args)
                        .env("DISPLAY", &display)
                        .status()
                        .expect("xdotool runs");
                };
                std::thread::sleep(Duration::from_millis(400));
                run(&["mousemove", "500", "100"]);
                std::thread::sleep(Duration::from_millis(800));
                run(&["mouseup", "1"]);
            })
        };

        let started = source.start_file_drag(&[PathBuf::from("/tmp/dragged file.txt")]);
        assert!(started, "drag source should take over");
        let mut finished = None;
        for _ in 0..20 {
            if let Some(Event::DragFinished { accepted }) =
                source.next_event(Duration::from_millis(250))
            {
                finished = Some(accepted);
                break;
            }
        }
        assert_eq!(finished, Some(true));
        let (paths, x, y) = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("target receives drop");
        assert_eq!(paths, vec![PathBuf::from("/tmp/dragged file.txt")]);
        assert!(
            (0..200).contains(&x) && (0..200).contains(&y),
            "drop at {x},{y}"
        );
        mover.join().unwrap();
        target_thread.join().unwrap();
    }
}
