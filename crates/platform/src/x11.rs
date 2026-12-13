//! Linux X11 backend via direct libX11 FFI (no crates).
//! Wayland backend is planned behind the same `Window` trait.

#![allow(non_camel_case_types, dead_code)]

use crate::clipboard::OwnedClipboard;
use crate::dnd;
use crate::{CursorShape, Event, Key, Modifiers, MouseButton, PlatformError, Window, WindowConfig};
use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CString};
use std::ptr;
use std::time::Duration;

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
const SELECTION_CLEAR: c_int = 29;
const SELECTION_REQUEST: c_int = 30;
const SELECTION_NOTIFY: c_int = 31;
const PROP_MODE_REPLACE: c_int = 0;
const XA_ATOM: Atom = 4;
const XA_STRING: Atom = 31;
const CURRENT_TIME: c_ulong = 0;

const EVENT_MASK: c_long = (1 << 0)   // KeyPress
    | (1 << 1)                        // KeyRelease
    | (1 << 2)                        // ButtonPress
    | (1 << 3)                        // ButtonRelease
    | (1 << 6)                        // PointerMotion
    | (1 << 15)                       // Exposure
    | (1 << 17)                       // StructureNotify
    | (1 << 21); // FocusChange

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
    unify_clipboard: Atom,
    xdnd_aware: Atom,
    xdnd_enter: Atom,
    xdnd_position: Atom,
    xdnd_status: Atom,
    xdnd_leave: Atom,
    xdnd_drop: Atom,
    xdnd_finished: Atom,
    xdnd_selection: Atom,
    xdnd_action_copy: Atom,
    uri_list: Atom,
    image_png: Atom,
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
    clipboard: OwnedClipboard,
    xdnd_source: XID,
    xdnd_accept: bool,
    clipboard_wants_image: bool,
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
                clipboard: OwnedClipboard::new(),
                xdnd_source: 0,
                xdnd_accept: false,
                clipboard_wants_image: false,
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
            unify_clipboard: self.atom("UNIFY_CLIPBOARD"),
            xdnd_aware: self.atom("XdndAware"),
            xdnd_enter: self.atom("XdndEnter"),
            xdnd_position: self.atom("XdndPosition"),
            xdnd_status: self.atom("XdndStatus"),
            xdnd_leave: self.atom("XdndLeave"),
            xdnd_drop: self.atom("XdndDrop"),
            xdnd_finished: self.atom("XdndFinished"),
            xdnd_selection: self.atom("XdndSelection"),
            xdnd_action_copy: self.atom("XdndActionCopy"),
            uri_list: self.atom("text/uri-list"),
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
        } else if target == XA_STRING {
            Some("STRING")
        } else {
            None
        }
    }

    fn serve_selection_request(&mut self, req: XSelectionRequestEvent) {
        unsafe {
            let mut property = req.property;
            if property == 0 {
                property = req.target;
            }
            let mut ok = false;
            if req.selection == self.atoms.clipboard && self.clipboard.owns() {
                if req.target == self.atoms.targets {
                    let offered = [
                        self.atoms.targets,
                        self.atoms.utf8_string,
                        self.atoms.text,
                        XA_STRING,
                    ];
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
                } else if let Some(name) = self.target_name(req.target) {
                    if let Some(bytes) = self.clipboard.serve(name) {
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

    fn read_property(&self, property: Atom) -> Option<Vec<u8>> {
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
                1 << 20,
                1,
                0,
                &mut actual_type,
                &mut actual_format,
                &mut nitems,
                &mut bytes_after,
                &mut prop,
            );
            if rc != 0 || prop.is_null() {
                return None;
            }
            let len = nitems as usize * (actual_format.max(8) as usize / 8);
            let data = std::slice::from_raw_parts(prop, len).to_vec();
            XFree(prop as *mut c_void);
            Some(data)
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
                    if ev.selection_clear.selection == self.atoms.clipboard {
                        self.clipboard.clear();
                    }
                }
                SELECTION_REQUEST => {
                    let req = ev.selection_request;
                    self.serve_selection_request(req);
                }
                SELECTION_NOTIFY => {
                    let sel = ev.selection;
                    if sel.property == 0
                        && sel.selection == self.atoms.clipboard
                        && self.clipboard_wants_image
                    {
                        self.clipboard_wants_image = false;
                        self.queue.push_back(Event::PasteImage {
                            mime: "image/png".into(),
                            bytes: Vec::new(),
                        });
                    } else if sel.property != 0 {
                        if let Some(bytes) = self.read_property(sel.property) {
                            let text = String::from_utf8_lossy(&bytes).into_owned();
                            if sel.selection == self.atoms.xdnd_selection {
                                let paths = dnd::parse_uri_list(&text);
                                self.queue.push_back(Event::DropFiles { paths, x: 0, y: 0 });
                                if self.xdnd_source != 0 {
                                    self.send_client(
                                        self.xdnd_source,
                                        self.atoms.xdnd_finished,
                                        [
                                            self.window as c_long,
                                            1,
                                            self.atoms.xdnd_action_copy as c_long,
                                            0,
                                            0,
                                        ],
                                    );
                                    self.xdnd_source = 0;
                                }
                            } else if sel.selection == self.atoms.clipboard {
                                if self.clipboard_wants_image {
                                    self.clipboard_wants_image = false;
                                    self.queue.push_back(Event::PasteImage {
                                        mime: "image/png".into(),
                                        bytes,
                                    });
                                } else {
                                    self.queue.push_back(Event::PasteText(text));
                                }
                            }
                        }
                    }
                }
                CLIENT_MESSAGE => {
                    let msg = ev.client;
                    if msg.data[0] as Atom == self.wm_delete
                        && msg.message_type != self.atoms.xdnd_enter
                    {
                        self.queue.push_back(Event::Close);
                    } else if msg.message_type == self.atoms.xdnd_enter {
                        self.xdnd_source = msg.data[0] as XID;
                        // Types are in data[2..5] (or a property if >3); accept uri-list.
                        self.xdnd_accept = msg.data[2..5]
                            .iter()
                            .any(|&t| t as Atom == self.atoms.uri_list);
                    } else if msg.message_type == self.atoms.xdnd_position {
                        let (x, y) = (
                            ((msg.data[2] >> 16) & 0xffff) as i32,
                            (msg.data[2] & 0xffff) as i32,
                        );
                        if self.xdnd_source != 0 {
                            self.send_client(
                                self.xdnd_source,
                                self.atoms.xdnd_status,
                                [
                                    self.window as c_long,
                                    if self.xdnd_accept { 1 } else { 0 },
                                    0,
                                    0,
                                    self.atoms.xdnd_action_copy as c_long,
                                ],
                            );
                        }
                        self.queue.push_back(Event::DragOver { x, y });
                    } else if msg.message_type == self.atoms.xdnd_leave {
                        self.xdnd_source = 0;
                        self.queue.push_back(Event::DragLeave);
                    } else if msg.message_type == self.atoms.xdnd_drop {
                        {
                            XConvertSelection(
                                self.display,
                                self.atoms.xdnd_selection,
                                self.atoms.uri_list,
                                self.atoms.unify_clipboard,
                                self.window,
                                msg.data[2] as c_ulong,
                            );
                            XFlush(self.display);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

impl Window for X11Window {
    fn next_event(&mut self, timeout: Duration) -> Option<Event> {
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
        if width == 0 || height == 0 || framebuffer.len() < (width * height) as usize {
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
            self.buffer
                .copy_from_slice(&framebuffer[..(width * height) as usize]);
            (*self.image).data = self.buffer.as_mut_ptr() as *mut c_char;
            XPutImage(
                self.display,
                self.window,
                self.gc,
                self.image,
                0,
                0,
                0,
                0,
                width,
                height,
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
        self.clipboard_wants_image = false;
        unsafe {
            XConvertSelection(
                self.display,
                self.atoms.clipboard,
                self.atoms.utf8_string,
                self.atoms.unify_clipboard,
                self.window,
                CURRENT_TIME,
            );
            XFlush(self.display);
        }
    }

    fn request_clipboard_image(&mut self) {
        self.clipboard_wants_image = true;
        unsafe {
            XConvertSelection(
                self.display,
                self.atoms.clipboard,
                self.atoms.image_png,
                self.atoms.unify_clipboard,
                self.window,
                CURRENT_TIME,
            );
            XFlush(self.display);
        }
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
}
