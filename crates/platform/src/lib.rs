//! Platform layer: unified windowing/input events over the OS.
//!
//! No external crates. Linux uses direct libX11 FFI; Windows is a
//! `cfg(windows)` stub structured for a Win32 implementation.

use std::fmt;
use std::time::Duration;

#[cfg(target_os = "linux")]
pub mod x11;
#[cfg(windows)]
pub mod windows;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
}

impl Modifiers {
    pub const NONE: Self = Self { shift: false, ctrl: false, alt: false, meta: false };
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

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Resize { width: u32, height: u32 },
    MouseMove { x: i32, y: i32, modifiers: Modifiers },
    MouseDown { x: i32, y: i32, button: MouseButton, modifiers: Modifiers },
    MouseUp { x: i32, y: i32, button: MouseButton, modifiers: Modifiers },
    /// Positive dy = scroll down (content moves up), in lines.
    Wheel { x: i32, y: i32, delta_x: f32, delta_y: f32, modifiers: Modifiers },
    Key { key: Key, pressed: bool, modifiers: Modifiers },
    /// Committed text input (after IME/keymap translation).
    Text(String),
    Focus(bool),
    Close,
}

#[derive(Clone, Debug)]
pub struct WindowConfig {
    pub title: String,
    pub width: u32,
    pub height: u32,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self { title: "Unify Explorer".into(), width: 1180, height: 760 }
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

pub trait Window {
    /// Wait up to `timeout` for the next event; `None` on timeout.
    fn next_event(&mut self, timeout: Duration) -> Option<Event>;
    /// Present a `width*height` ARGB8888 framebuffer.
    fn present(&mut self, framebuffer: &[u32], width: u32, height: u32);
    fn set_title(&mut self, title: &str);
    fn size(&self) -> (u32, u32);
}

pub fn create_window(config: &WindowConfig) -> Result<Box<dyn Window>, PlatformError> {
    #[cfg(target_os = "linux")]
    {
        Ok(Box::new(x11::X11Window::new(config)?))
    }
    #[cfg(windows)]
    {
        Ok(Box::new(windows::WinWindow::new(config)?))
    }
    #[cfg(not(any(target_os = "linux", windows)))]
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
        assert!(Modifiers { ctrl: true, ..Default::default() }.primary());
        assert!(!Modifiers::NONE.primary());
    }

    #[test]
    fn default_config() {
        let c = WindowConfig::default();
        assert_eq!((c.width, c.height), (1180, 760));
    }
}
