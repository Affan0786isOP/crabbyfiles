//! Example Unify Explorer plugin, compiled to WebAssembly.
//!
//! Build (no dependencies, plain rustc):
//!   rustc --target wasm32-unknown-unknown -O --crate-type cdylib \
//!       -C panic=abort src/lib.rs -o plugin.wasm
//!
//! Install: copy this folder (plugin.toml + plugin.wasm) into
//! ~/.config/unify-explorer/plugins/, then run "Reload Plugins"
//! from the command palette (Ctrl+Shift+P).

#![allow(static_mut_refs)]

#[link(wasm_import_module = "unify")]
extern "C" {
    fn log(ptr: *const u8, len: usize);
    fn notify(title_ptr: *const u8, title_len: usize, body_ptr: *const u8, body_len: usize)
        -> i32;
    fn selected_count() -> i32;
    fn selected_path(index: i32, ptr: *mut u8, cap: usize) -> i32;
    fn current_dir(ptr: *mut u8, cap: usize) -> i32;
    fn read_dir(ptr: *const u8, len: usize) -> i32;
    fn set_clipboard(ptr: *const u8, len: usize) -> i32;
}

static mut BUFFER: [u8; 4096] = [0; 4096];

fn notify_str(title: &str, body: &str) {
    unsafe {
        notify(title.as_ptr(), title.len(), body.as_ptr(), body.len());
    }
}

/// `command_<id>` export for the `copy-selected-path` command
/// (`-` becomes `_`).
#[no_mangle]
pub extern "C" fn command_copy_selected_path() -> i32 {
    unsafe {
        let msg = b"hello from the example plugin";
        log(msg.as_ptr(), msg.len());
        if selected_count() == 0 {
            notify_str("Hello Plugin", "Nothing selected");
            return 0;
        }
        let len = selected_path(0, BUFFER.as_mut_ptr(), BUFFER.len());
        if len < 0 || len as usize > BUFFER.len() {
            return -2;
        }
        let status = set_clipboard(BUFFER.as_ptr(), len as usize);
        if status != 0 {
            return status;
        }
        notify_str("Hello Plugin", "Selected path copied");
        0
    }
}

/// `count-folder`: read the current folder through the host and
/// report how many entries it has.
#[no_mangle]
pub extern "C" fn command_count_folder() -> i32 {
    unsafe {
        let dir_len = current_dir(BUFFER.as_mut_ptr(), BUFFER.len());
        if dir_len < 0 || dir_len as usize > BUFFER.len() {
            return -2;
        }
        let count = read_dir(BUFFER.as_ptr(), dir_len as usize);
        if count < 0 {
            return count;
        }
        // Format "N entries" into the buffer by hand.
        let mut digits = [0u8; 16];
        let mut n = count;
        let mut i = digits.len();
        loop {
            i -= 1;
            digits[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        let suffix = b" entries in this folder";
        let mut body = [0u8; 64];
        let num_len = digits.len() - i;
        body[..num_len].copy_from_slice(&digits[i..]);
        body[num_len..num_len + suffix.len()].copy_from_slice(suffix);
        let body_len = num_len + suffix.len();
        let title = b"Hello Plugin";
        notify(title.as_ptr(), title.len(), body.as_ptr(), body_len);
        0
    }
}
