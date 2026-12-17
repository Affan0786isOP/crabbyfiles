//! Platform layer: unified windowing/input events over the OS.
//!
//! No external crates. Linux defaults to direct libX11 FFI, with a native
//! Wayland client ([`wayland_client`], selected by `CRABBY_BACKEND=wayland`)
//! speaking the wire protocol from [`wayland`]; Windows uses direct
//! Win32 FFI (`cfg(windows)`).

// Several modules declare the Win32 functions they use locally
// (windows.rs with pointer handles, windows_com.rs with isize
// handles for the COM surface); the declarations are ABI-identical.
#![allow(clashing_extern_declarations)]

use std::fmt;
use std::time::Duration;

pub use ime::{Candidates, Composition};

pub mod clipboard;
pub mod dbus;
#[cfg(unix)]
pub mod dbus_client;
pub mod dnd;
pub mod ime;
pub mod layer_shell;
// Windows process controls (suspend/resume, priority class, I/O
// counters): pure model compiled everywhere, Win32/NT FFI only
// under cfg(windows), honest refusal elsewhere.
pub mod process_control;
// Windows process sampler (NtQuerySystemInformation snapshot):
// pure bounds-checked parser compiled/tested everywhere, FFI
// only under cfg(windows), honest refusal elsewhere.
pub mod process_sampler;
// Windows system I/O counters (GetIfTable2 network octets,
// IOCTL_DISK_PERFORMANCE disk bytes): same pure-parser /
// cfg(windows)-FFI / honest-refusal split.
pub mod shell;
pub mod single_instance;
pub mod system_io;
pub mod wayland;
// COM handler logic is compiled on every OS (only the HBITMAP /
// registry FFI inside is `cfg(windows)`) so vtables, refcounting
// and stream reading are unit-tested on Linux CI-less dev too.
pub mod windows_com;
// OLE drag-out source (IDropSource/IDataObject, CF_HDROP +
// FileGroupDescriptorW): model + COM objects compiled everywhere
// and unit-tested off Windows; only HGLOBAL allocation and the
// DoDragDrop driver are cfg(windows).
pub mod windows_drag;
// Win32 mouse-message decoding is likewise pure and compiled on
// every OS, so the CS_DBLCLKS double-click sequence is
// unit-tested off Windows too.
pub mod windows_mouse;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "linux")]
pub mod wayland_client;
#[cfg(windows)]
pub mod windows;
#[cfg(target_os = "linux")]
pub mod x11;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
}

impl Modifiers {
    pub const NONE: Self = Self {
        shift: false,
        ctrl: false,
        alt: false,
        meta: false,
    };
    /// Primary shortcut modifier: Ctrl on Windows/Linux.
    pub fn primary(self) -> bool {
        self.ctrl || self.meta
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    Other(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Enter,
    Escape,
    Backspace,
    Delete,
    Tab,
    Space,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    Unknown(u32),
}

/// Unified window/input events. All coordinates and sizes are in
/// *logical* pixels; only framebuffers handed to
/// [`Window::present`] are in device pixels
/// (`logical * `[`Window::scale_factor`]`).
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Resize {
        width: u32,
        height: u32,
    },
    MouseMove {
        x: i32,
        y: i32,
        modifiers: Modifiers,
    },
    MouseDown {
        x: i32,
        y: i32,
        button: MouseButton,
        modifiers: Modifiers,
    },
    MouseUp {
        x: i32,
        y: i32,
        button: MouseButton,
        modifiers: Modifiers,
    },
    /// Positive dy = scroll down (content moves up), in lines.
    Wheel {
        x: i32,
        y: i32,
        delta_x: f32,
        delta_y: f32,
        modifiers: Modifiers,
    },
    Key {
        key: Key,
        pressed: bool,
        modifiers: Modifiers,
    },
    /// Committed text input (after IME/keymap translation).
    Text(String),
    /// IME composition (preedit/marked text) changed. `Some` is
    /// shown underlined at the focused field's cursor; `None`
    /// clears it (committed, cancelled, or focus lost). The commit
    /// itself arrives separately as [`Event::Text`].
    Preedit(Option<Composition>),
    /// IME candidate list changed (conversion choices). Backends
    /// whose IME draws its own candidate window never send this;
    /// the app draws a popup when it arrives.
    Candidates(Option<Candidates>),
    /// The IME asks to delete text around the cursor (Wayland
    /// `delete_surrounding_text`), in bytes before/after.
    DeleteSurrounding {
        before: u32,
        after: u32,
    },
    /// Display scale factor changed (moved to another monitor,
    /// fractional-scale update, DPI change). The app re-renders at
    /// the new device-pixel size; a `Resize` with the (possibly
    /// unchanged) logical size follows.
    ScaleChanged {
        scale: f32,
    },
    Focus(bool),
    Close,
    /// Clipboard text delivered after `request_clipboard_text`.
    PasteText(String),
    /// Clipboard image delivered after `request_clipboard_image`.
    /// Empty `bytes` means the clipboard holds no image.
    PasteImage {
        mime: String,
        bytes: Vec<u8>,
    },
    /// Drag entered/hovering with file payload available.
    DragOver {
        x: i32,
        y: i32,
    },
    DragLeave,
    /// Files dropped on the window.
    DropFiles {
        paths: Vec<std::path::PathBuf>,
        x: i32,
        y: i32,
    },
    /// Pointer left the window surface. During an internal drag this is
    /// the cue to hand off to an external drag (`start_file_drag`).
    PointerLeave,
    /// An external drag started with `start_file_drag` finished;
    /// `accepted` is whether a target took the drop.
    DragFinished {
        accepted: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CursorShape {
    Default,
    Pointer,
    Text,
    Move,
    ResizeHorizontal,
    ResizeVertical,
    ResizeDiagonal,
    NotAllowed,
    Wait,
    Crosshair,
}

impl CursorShape {
    /// X11 font-cursor glyph id (cursorfont.h).
    pub fn x11_font_cursor(self) -> u32 {
        match self {
            CursorShape::Default => 68,           // left_ptr
            CursorShape::Pointer => 60,           // hand2
            CursorShape::Text => 152,             // xterm
            CursorShape::Move => 52,              // fleur
            CursorShape::ResizeHorizontal => 108, // sb_h_double_arrow
            CursorShape::ResizeVertical => 116,   // sb_v_double_arrow
            CursorShape::ResizeDiagonal => 12,    // bottom_right_corner-ish (based_arrow_down alt)
            CursorShape::NotAllowed => 0,         // X_cursor fallback
            CursorShape::Wait => 150,             // watch
            CursorShape::Crosshair => 34,         // crosshair
        }
    }
}

#[derive(Clone, Debug)]
pub struct WindowConfig {
    pub title: String,
    pub width: u32,
    pub height: u32,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            title: "CrabbyFiles".into(),
            width: 1180,
            height: 760,
        }
    }
}

#[derive(Debug)]
pub enum PlatformError {
    NoDisplay(String),
    Unsupported(&'static str),
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoDisplay(m) => write!(f, "no display: {m}"),
            Self::Unsupported(m) => write!(f, "unsupported: {m}"),
        }
    }
}
impl std::error::Error for PlatformError {}

/// Native handles for GPU surface creation (Vulkan). Borrowed: the
/// window must outlive any presenter built from them.
#[derive(Clone, Copy, Debug)]
pub enum NativeHandle {
    /// X11 `Display*` + `Window` XID.
    Xlib {
        display: *mut std::ffi::c_void,
        window: u64,
    },
    /// libwayland `wl_display*` + `wl_surface*`. The raw-protocol
    /// Wayland backend cannot provide these and returns `None`.
    Wayland {
        display: *mut std::ffi::c_void,
        surface: *mut std::ffi::c_void,
    },
    /// Win32 `HWND` + `HINSTANCE`.
    Win32 {
        hwnd: *mut std::ffi::c_void,
        hinstance: *mut std::ffi::c_void,
    },
    /// Cocoa `NSWindow*` + content `NSView*` (accessibility
    /// bridge installs its element tree on the view).
    Cocoa {
        ns_window: *mut std::ffi::c_void,
        ns_view: *mut std::ffi::c_void,
    },
}

/// `WM_GETOBJECT` handler (Windows UI Automation): called with
/// `(hwnd, w_param, l_param)`; return `Some(result)` to answer
/// the message, `None` to fall through to `DefWindowProcW`
/// (e.g. MSAA object ids). The platform layer stays
/// accessibility-agnostic; the app registers the UIA bridge.
pub type GetObjectHandler =
    std::sync::Arc<dyn Fn(isize, usize, isize) -> Option<isize> + Send + Sync>;

pub trait Window {
    /// Native handles for GPU presentation, when the backend can
    /// provide them. `None` means CPU presentation only.
    fn native_handle(&self) -> Option<NativeHandle> {
        None
    }
    /// Wait up to `timeout` for the next event; `None` on timeout.
    fn next_event(&mut self, timeout: Duration) -> Option<Event>;
    /// Present a `width*height` ARGB8888 framebuffer in *device*
    /// pixels (`size() * scale_factor()`).
    fn present(&mut self, framebuffer: &[u32], width: u32, height: u32);
    /// Present only the damaged sub-rectangle `(x, y, w, h)` of the
    /// framebuffer; the rest of the window is assumed to already show
    /// the previous frame. Backends that cannot do partial presents
    /// fall back to a full present.
    fn present_region(
        &mut self,
        framebuffer: &[u32],
        width: u32,
        height: u32,
        _region: (u32, u32, u32, u32),
    ) {
        self.present(framebuffer, width, height);
    }
    fn set_title(&mut self, title: &str);
    /// Register a `WM_GETOBJECT` handler (Windows UIA provider).
    /// No-op on backends without that message.
    fn set_get_object_handler(&mut self, _handler: Option<GetObjectHandler>) {}
    /// Raise the window and give it focus (un-minimizing if
    /// needed), e.g. when a second launch forwards to this
    /// instance. Best effort: window managers may refuse or
    /// only mark the window urgent (Wayland cannot self-focus
    /// at all without an activation token, so it is a no-op
    /// there; the forwarded tab still opens).
    fn focus(&mut self) {}
    /// Logical window size (layout units).
    fn size(&self) -> (u32, u32);
    /// Device pixels per logical pixel for this window right now.
    /// Changes arrive as [`Event::ScaleChanged`].
    fn scale_factor(&self) -> f32 {
        1.0
    }
    /// Tell the IME where text is being edited: the focused field's
    /// rect in logical pixels, or `None` when no text field is
    /// focused (disables the text-input protocol / unsets XIM focus
    /// so shortcuts are not intercepted). Called every frame by the
    /// app; backends deduplicate.
    fn set_text_input_rect(&mut self, _rect: Option<(f32, f32, f32, f32)>) {}
    fn set_cursor(&mut self, _shape: CursorShape) {}
    /// Own the clipboard with `text` (served until another app takes it).
    fn set_clipboard_text(&mut self, _text: String) {}
    /// Ask for clipboard text; delivered as `Event::PasteText`.
    fn request_clipboard_text(&mut self) {}
    /// Ask for a clipboard image; delivered as `Event::PasteImage`
    /// (empty bytes when none). Backends without image support fall
    /// back to requesting text.
    fn request_clipboard_image(&mut self) {
        self.request_clipboard_text();
    }
    /// Own the primary selection with `text` (X11 PRIMARY / Wayland
    /// primary-selection protocol). No-op where unsupported.
    fn set_primary_text(&mut self, _text: String) {}
    /// Ask for primary-selection text; delivered as `Event::PasteText`.
    fn request_primary_text(&mut self) {}
    /// Whether this backend/session can drag files out at all.
    /// Default: no drag source on this backend -- reported
    /// honestly as unsupported, never as a started drag.
    fn file_drag_support(&self) -> dnd::DragOutSupport {
        dnd::DragOutSupport::Unsupported {
            reason: "no drag-out source on this platform/backend",
        }
    }
    /// Start dragging `paths` out to other applications (XDND on X11,
    /// `wl_data_device.start_drag` on Wayland, OLE `DoDragDrop` on
    /// Windows, `NSDraggingSession` on macOS). Call while the pointer
    /// button is still held, typically as the pointer leaves the window
    /// during an internal drag. The outcome distinguishes started /
    /// protocol unavailable / this attempt rejected; completion of a
    /// started drag arrives as `Event::DragFinished`. The X11 and
    /// Windows backends run the drag modally and only return after
    /// the drop/cancel (their `DragFinished` is already queued);
    /// Wayland returns immediately.
    fn start_file_drag(&mut self, _paths: &[std::path::PathBuf]) -> dnd::DragStartOutcome {
        dnd::DragStartOutcome::Unsupported {
            reason: "no drag-out source on this platform/backend",
        }
    }

    // ---- Layer-shell (shell surfaces: taskbar/panel/banners) ----
    // Default: unsupported. Only the native Wayland backend
    // overrides these, and only when the compositor advertises
    // `zwlr_layer_shell_v1`; callers (the shell binary) must
    // treat `None`/`Err` as "fall back to an ordinary window
    // and say so", never as a layer surface that silently is
    // not one. This trait surface is what lets shell code drive
    // layer surfaces without naming a concrete backend type.

    /// Bound `zwlr_layer_shell_v1` version, if this backend +
    /// compositor support layer surfaces at all.
    fn layer_shell_version(&self) -> Option<u32> {
        None
    }
    /// Create + configure a layer surface; returns its id for
    /// presentation/events. The first configured size arrives
    /// as a layer `Event::Resize`.
    fn create_layer_surface(
        &mut self,
        _config: layer_shell::LayerSurfaceConfig,
    ) -> Result<u32, String> {
        Err("layer-shell is not available on this backend/compositor".into())
    }
    /// Re-send size/anchor/exclusive-zone/margin/keyboard (and
    /// layer, when the bound version allows) for a live layer
    /// surface, e.g. after a taskbar-height change. Namespace
    /// is immutable and must match the created surface.
    fn reconfigure_layer_surface(
        &mut self,
        _layer_surface: u32,
        _config: layer_shell::LayerSurfaceConfig,
    ) -> Result<(), String> {
        Err("layer-shell is not available on this backend/compositor".into())
    }
    /// Present a device-pixel ARGB8888 framebuffer to a layer
    /// surface. Size must match the configured logical size at
    /// the surface's scale; mismatches error, never stretch.
    fn present_layer_surface(
        &mut self,
        _layer_surface: u32,
        _framebuffer: &[u32],
        _width: u32,
        _height: u32,
    ) -> Result<layer_shell::LayerPresentOutcome, String> {
        Err("layer-shell is not available on this backend/compositor".into())
    }
    /// Drain one queued layer-surface event without waiting.
    /// Layer input is never delivered through `next_event`.
    fn next_layer_event(&mut self) -> Option<layer_shell::LayerSurfaceEvent> {
        None
    }
    /// Per-surface scale factor once known (render layer frames
    /// at configured logical size x this).
    fn layer_surface_scale(&self, _layer_surface: u32) -> Option<f32> {
        None
    }
    /// Destroy a layer surface. `false` = unknown id / no-op.
    fn destroy_layer_surface(&mut self, _layer_surface: u32) -> bool {
        false
    }
}

/// Opt into Per-Monitor-V2 DPI awareness on Windows. Call as the
/// very first thing in `main`, before any window (or anything that
/// might create one) exists; the process DPI context can only be
/// set once and only before the first window. No-op on other
/// platforms, where per-window scale is reported through
/// [`Event::ScaleChanged`] / [`Window::scale_factor`] instead.
pub fn enable_dpi_awareness() {
    #[cfg(windows)]
    windows::enable_dpi_awareness();
}

pub fn create_window(config: &WindowConfig) -> Result<Box<dyn Window>, PlatformError> {
    #[cfg(target_os = "linux")]
    {
        // X11 stays the default (XWayland covers Wayland desktops); the
        // native Wayland client is opt-in while it matures.
        match std::env::var("CRABBY_BACKEND").ok().as_deref() {
            None | Some("") | Some("x11") => Ok(Box::new(x11::X11Window::new(config)?)),
            Some("wayland") => Ok(Box::new(wayland_client::WaylandWindow::new(config)?)),
            Some(other) => Err(PlatformError::NoDisplay(format!(
                "unknown CRABBY_BACKEND {other:?} (expected \"x11\" or \"wayland\")"
            ))),
        }
    }
    #[cfg(windows)]
    {
        Ok(Box::new(windows::WinWindow::new(config)?))
    }
    #[cfg(target_os = "macos")]
    {
        Ok(Box::new(macos::MacWindow::new(config)?))
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = config;
        Err(PlatformError::Unsupported("no window backend for this OS"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_primary() {
        assert!(Modifiers {
            ctrl: true,
            ..Default::default()
        }
        .primary());
        assert!(!Modifiers::NONE.primary());
    }

    #[test]
    fn default_config() {
        let c = WindowConfig::default();
        assert_eq!((c.width, c.height), (1180, 760));
    }
}
