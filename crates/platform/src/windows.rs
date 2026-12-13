//! Windows backend stub (compiled only on Windows).
//!
//! TODO(win32): RegisterClassExW + CreateWindowExW, message pump translating
//! WM_SIZE/WM_MOUSE*/WM_KEY*/WM_CHAR/WM_CLOSE/WM_SETFOCUS into `Event`,
//! present via a DIB section + StretchDIBits (CPU path) matching the X11
//! framebuffer contract. No external crates: direct user32/gdi32 FFI.

use crate::{Event, PlatformError, Window, WindowConfig};
use std::time::Duration;

pub struct WinWindow {
    width: u32,
    height: u32,
    title: String,
}

impl WinWindow {
    pub fn new(config: &WindowConfig) -> Result<Self, PlatformError> {
        // TODO(win32): create the actual HWND here.
        Ok(Self {
            width: config.width,
            height: config.height,
            title: config.title.clone(),
        })
    }
}

impl Window for WinWindow {
    fn next_event(&mut self, timeout: Duration) -> Option<Event> {
        // TODO(win32): MsgWaitForMultipleObjects + PeekMessageW translation.
        std::thread::sleep(timeout);
        None
    }
    fn present(&mut self, _framebuffer: &[u32], _width: u32, _height: u32) {
        // TODO(win32): StretchDIBits of the ARGB framebuffer.
    }
    fn set_title(&mut self, title: &str) {
        self.title = title.to_owned();
        // TODO(win32): SetWindowTextW.
    }
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}
