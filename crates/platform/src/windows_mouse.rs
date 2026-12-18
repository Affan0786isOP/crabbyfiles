//! Pure Win32 mouse-button message decoding.
//!
//! Compiled on every OS (like [`crate::windows_com`]) so the
//! mapping is unit-tested on Linux/macOS dev machines too; only
//! the `windows` backend's window procedure consumes it.
//!
//! Why this exists: the window class is registered with
//! `CS_DBLCLKS`, so for the second press of a double-click Windows
//! sends `WM_*BUTTONDBLCLK` *instead of* `WM_*BUTTONDOWN`. A
//! window procedure that only handles the `DOWN` messages sees
//! press 1, then press 3 as the second down — folders took three
//! clicks to open. Every other backend delivers every press
//! (X11 `ButtonPress`, Wayland `wl_pointer.button` pressed,
//! macOS `mouseDown:` per click), and the app's double-click
//! detection (`register_click`) is built on that contract, so the
//! `DBLCLK` messages must decode to ordinary button-downs here.

use crate::MouseButton;

pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_LBUTTONDBLCLK: u32 = 0x0203;
pub const WM_RBUTTONDOWN: u32 = 0x0204;
pub const WM_RBUTTONUP: u32 = 0x0205;
pub const WM_RBUTTONDBLCLK: u32 = 0x0206;
pub const WM_MBUTTONDOWN: u32 = 0x0207;
pub const WM_MBUTTONUP: u32 = 0x0208;
pub const WM_MBUTTONDBLCLK: u32 = 0x0209;
pub const WM_XBUTTONDOWN: u32 = 0x020B;
pub const WM_XBUTTONUP: u32 = 0x020C;
pub const WM_XBUTTONDBLCLK: u32 = 0x020D;

/// Decode a Win32 mouse-button message into `(button, pressed)`,
/// or `None` for any other message. `w_param` is only consulted
/// for the X buttons, whose identity (1 or 2) rides in its high
/// word. The `DBLCLK` variants are presses: with `CS_DBLCLKS`
/// they replace the second `DOWN` of a double-click, so treating
/// them as anything else (or dropping them) loses a click.
pub fn mouse_button_message(msg: u32, w_param: usize) -> Option<(MouseButton, bool)> {
    let decoded = match msg {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => (MouseButton::Left, true),
        WM_LBUTTONUP => (MouseButton::Left, false),
        WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => (MouseButton::Right, true),
        WM_RBUTTONUP => (MouseButton::Right, false),
        WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => (MouseButton::Middle, true),
        WM_MBUTTONUP => (MouseButton::Middle, false),
        WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => {
            // Identity is XBUTTON1/XBUTTON2 (1/2) in the high word;
            // anything else is not a real X button and must not be
            // truncated into a plausible-looking Other(n).
            match (w_param >> 16) & 0xFFFF {
                id @ (1 | 2) => (MouseButton::Other(id as u8), true),
                _ => return None,
            }
        }
        WM_XBUTTONUP => match (w_param >> 16) & 0xFFFF {
            id @ (1 | 2) => (MouseButton::Other(id as u8), false),
            _ => return None,
        },
        _ => return None,
    };
    Some(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn down_up_and_dblclk_all_decode() {
        for (msg, button, pressed) in [
            (WM_LBUTTONDOWN, MouseButton::Left, true),
            (WM_LBUTTONDBLCLK, MouseButton::Left, true),
            (WM_LBUTTONUP, MouseButton::Left, false),
            (WM_RBUTTONDOWN, MouseButton::Right, true),
            (WM_RBUTTONDBLCLK, MouseButton::Right, true),
            (WM_RBUTTONUP, MouseButton::Right, false),
            (WM_MBUTTONDOWN, MouseButton::Middle, true),
            (WM_MBUTTONDBLCLK, MouseButton::Middle, true),
            (WM_MBUTTONUP, MouseButton::Middle, false),
        ] {
            assert_eq!(
                mouse_button_message(msg, 0),
                Some((button, pressed)),
                "msg {msg:#06x}"
            );
        }
        // X buttons carry their identity in wParam's high word.
        assert_eq!(
            mouse_button_message(WM_XBUTTONDOWN, 1 << 16),
            Some((MouseButton::Other(1), true))
        );
        assert_eq!(
            mouse_button_message(WM_XBUTTONDBLCLK, 2 << 16),
            Some((MouseButton::Other(2), true))
        );
        assert_eq!(
            mouse_button_message(WM_XBUTTONUP, 2 << 16),
            Some((MouseButton::Other(2), false))
        );
        // Non-button messages are not ours.
        for msg in [0x0200, 0x020A, 0x020E, 0x0100, 0x0010] {
            assert_eq!(mouse_button_message(msg, 0), None, "msg {msg:#06x}");
        }
    }

    #[test]
    fn cs_dblclks_double_click_yields_two_downs() {
        // The exact sequence Windows posts for a double-click on a
        // CS_DBLCLKS window: the second press is DBLCLK, not DOWN.
        // Dropping it (the old bug) left one down per double-click,
        // so the app needed a third physical click to open.
        let double_click = [WM_LBUTTONDOWN, WM_LBUTTONUP, WM_LBUTTONDBLCLK, WM_LBUTTONUP];
        let decoded: Vec<_> = double_click
            .iter()
            .map(|&msg| mouse_button_message(msg, 0).expect("button message"))
            .collect();
        assert_eq!(
            decoded,
            [
                (MouseButton::Left, true),
                (MouseButton::Left, false),
                (MouseButton::Left, true),
                (MouseButton::Left, false),
            ]
        );
        // A third click starts over with DOWN (a fourth would be
        // DBLCLK again); every press must surface exactly once.
        let triple_click = [
            WM_LBUTTONDOWN,
            WM_LBUTTONUP,
            WM_LBUTTONDBLCLK,
            WM_LBUTTONUP,
            WM_LBUTTONDOWN,
            WM_LBUTTONUP,
        ];
        let downs = triple_click
            .iter()
            .filter(|&&msg| mouse_button_message(msg, 0) == Some((MouseButton::Left, true)))
            .count();
        assert_eq!(downs, 3);
    }

    #[test]
    fn xbutton_identity_validated() {
        for bad in [0usize, 3 << 16, 0x101 << 16, usize::MAX] {
            assert_eq!(mouse_button_message(WM_XBUTTONDOWN, bad), None);
            assert_eq!(mouse_button_message(WM_XBUTTONUP, bad), None);
        }
    }
}
