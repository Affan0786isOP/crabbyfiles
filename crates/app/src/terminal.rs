//! Embedded terminal: a real PTY running the user's shell (Linux
//! `forkpty`), an ANSI/VT parser (SGR colors incl. 256/RGB, cursor
//! movement, erase, scroll regions, alternate screen, OSC title), and
//! scrollback. Rendering lives in `views.rs`; this module is the model
//! plus the PTY session. Std-only; FFI straight to libc/libutil symbols
//! already in the process. Non-Linux builds get an honest stub pane.

use foundation::Color;
use platform::{Key, Modifiers};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

pub(crate) const TERM_H: f32 = 264.0;
pub(crate) const TERM_HEADER_H: f32 = 30.0;
pub(crate) const CELL_H: f32 = 17.0;
pub(crate) const FONT_SIZE: f32 = 13.0;

pub(crate) const DEFAULT_FG: Color = Color::rgb(214, 222, 235);
pub(crate) const DEFAULT_BG: Color = Color::rgba(0, 0, 0, 0); // pane bg

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Cell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: DEFAULT_FG,
            bg: DEFAULT_BG,
            bold: false,
        }
    }
}

const PALETTE: [Color; 16] = [
    Color::rgb(40, 44, 52),
    Color::rgb(224, 108, 117),
    Color::rgb(152, 195, 121),
    Color::rgb(229, 192, 123),
    Color::rgb(97, 175, 239),
    Color::rgb(198, 120, 221),
    Color::rgb(86, 182, 194),
    Color::rgb(171, 178, 191),
    Color::rgb(92, 99, 112),
    Color::rgb(255, 120, 130),
    Color::rgb(170, 220, 140),
    Color::rgb(255, 215, 140),
    Color::rgb(120, 195, 255),
    Color::rgb(220, 150, 255),
    Color::rgb(110, 220, 230),
    Color::rgb(240, 244, 250),
];

fn color_256(n: u32) -> Color {
    match n {
        0..=15 => PALETTE[n as usize],
        16..=231 => {
            let n = n - 16;
            let conv = |v: u32| if v == 0 { 0 } else { 55 + v * 40 } as u8;
            Color::rgb(conv(n / 36), conv((n / 6) % 6), conv(n % 6))
        }
        _ => {
            let v = (8 + (n - 232) * 10) as u8;
            Color::rgb(v, v, v)
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ParseState {
    Ground,
    Esc,
    Csi,
    Osc,
    OscEsc,
    Charset,
}

/// Terminal screen model: grid + cursor + scrollback + ANSI parser.
pub(crate) struct TermGrid {
    pub cols: usize,
    pub rows: usize,
    cells: Vec<Cell>,
    pub cursor_x: usize,
    pub cursor_y: usize,
    pub cursor_visible: bool,
    fg: Color,
    bg: Color,
    bold: bool,
    reverse: bool,
    scrollback: VecDeque<Vec<Cell>>,
    scroll_top: usize,
    scroll_bottom: usize, // inclusive
    saved_cursor: (usize, usize),
    alt: Option<(Vec<Cell>, usize, usize)>,
    pub title: String,
    state: ParseState,
    csi: Vec<u8>,
    osc: Vec<u8>,
    utf8: Vec<u8>,
    wrap_pending: bool,
}

const MAX_SCROLLBACK: usize = 2000;

impl TermGrid {
    pub fn new(cols: usize, rows: usize) -> Self {
        let (cols, rows) = (cols.max(1), rows.max(1));
        Self {
            cols,
            rows,
            cells: vec![Cell::default(); cols * rows],
            cursor_x: 0,
            cursor_y: 0,
            cursor_visible: true,
            fg: DEFAULT_FG,
            bg: DEFAULT_BG,
            bold: false,
            reverse: false,
            scrollback: VecDeque::new(),
            scroll_top: 0,
            scroll_bottom: rows - 1,
            saved_cursor: (0, 0),
            alt: None,
            title: String::new(),
            state: ParseState::Ground,
            csi: Vec::new(),
            osc: Vec::new(),
            utf8: Vec::new(),
            wrap_pending: false,
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let (cols, rows) = (cols.max(1), rows.max(1));
        if cols == self.cols && rows == self.rows {
            return;
        }
        let mut cells = vec![Cell::default(); cols * rows];
        for y in 0..rows.min(self.rows) {
            for x in 0..cols.min(self.cols) {
                cells[y * cols + x] = self.cells[y * self.cols + x];
            }
        }
        self.cells = cells;
        self.cols = cols;
        self.rows = rows;
        self.cursor_x = self.cursor_x.min(cols - 1);
        self.cursor_y = self.cursor_y.min(rows - 1);
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.wrap_pending = false;
    }

    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    /// Line `i` of the visible window when scrolled back `offset` lines
    /// from the live screen. Returns None for blank padding.
    pub fn visible_line(&self, offset: usize, i: usize) -> Option<&[Cell]> {
        let total = self.scrollback.len() + self.rows;
        let idx = total.saturating_sub(self.rows + offset) + i;
        if idx < self.scrollback.len() {
            self.scrollback.get(idx).map(|v| v.as_slice())
        } else {
            let y = idx - self.scrollback.len();
            if y < self.rows {
                Some(&self.cells[y * self.cols..(y + 1) * self.cols])
            } else {
                None
            }
        }
    }

    fn blank(&self) -> Cell {
        Cell {
            ch: ' ',
            fg: self.fg,
            bg: self.bg,
            bold: false,
        }
    }

    fn scroll_up(&mut self, n: usize) {
        let (top, bottom) = (self.scroll_top, self.scroll_bottom.min(self.rows - 1));
        for _ in 0..n.min(bottom - top + 1) {
            if top == 0 && self.alt.is_none() {
                let line: Vec<Cell> = self.cells[0..self.cols].to_vec();
                if self.scrollback.len() >= MAX_SCROLLBACK {
                    self.scrollback.pop_front();
                }
                self.scrollback.push_back(line);
            }
            for y in top..bottom {
                self.cells
                    .copy_within((y + 1) * self.cols..(y + 2) * self.cols, y * self.cols);
            }
            let blank = self.blank();
            for x in 0..self.cols {
                self.cells[bottom * self.cols + x] = blank;
            }
        }
    }

    fn scroll_down(&mut self, n: usize) {
        let (top, bottom) = (self.scroll_top, self.scroll_bottom.min(self.rows - 1));
        for _ in 0..n.min(bottom - top + 1) {
            for y in (top + 1..=bottom).rev() {
                self.cells
                    .copy_within((y - 1) * self.cols..y * self.cols, y * self.cols);
            }
            let blank = self.blank();
            for x in 0..self.cols {
                self.cells[top * self.cols + x] = blank;
            }
        }
    }

    fn newline(&mut self) {
        self.wrap_pending = false;
        if self.cursor_y == self.scroll_bottom.min(self.rows - 1) {
            self.scroll_up(1);
        } else if self.cursor_y + 1 < self.rows {
            self.cursor_y += 1;
        }
    }

    fn put_char(&mut self, ch: char) {
        if self.wrap_pending {
            self.cursor_x = 0;
            self.newline();
        }
        let (fg, bg) = if self.reverse {
            (
                if self.bg.a == 0 {
                    Color::rgb(13, 17, 23)
                } else {
                    self.bg
                },
                self.fg,
            )
        } else {
            (self.fg, self.bg)
        };
        let idx = self.cursor_y * self.cols + self.cursor_x;
        self.cells[idx] = Cell {
            ch,
            fg,
            bg,
            bold: self.bold,
        };
        if self.cursor_x + 1 >= self.cols {
            self.wrap_pending = true;
        } else {
            self.cursor_x += 1;
        }
    }

    fn erase_cells(&mut self, from: usize, to: usize) {
        let blank = self.blank();
        for i in from..to.min(self.cells.len()) {
            self.cells[i] = blank;
        }
    }

    fn sgr(&mut self, params: &[i64]) {
        let mut i = 0;
        if params.is_empty() {
            self.reset_attrs();
            return;
        }
        while i < params.len() {
            match params[i] {
                0 => self.reset_attrs(),
                1 => self.bold = true,
                2 => self.fg = Color::rgb(140, 150, 165),
                7 => self.reverse = true,
                22 => self.bold = false,
                27 => self.reverse = false,
                30..=37 => self.fg = PALETTE[(params[i] - 30) as usize],
                38 => {
                    if let Some((c, used)) = extended_color(&params[i + 1..]) {
                        self.fg = c;
                        i += used;
                    }
                }
                39 => self.fg = DEFAULT_FG,
                40..=47 => self.bg = PALETTE[(params[i] - 40) as usize],
                48 => {
                    if let Some((c, used)) = extended_color(&params[i + 1..]) {
                        self.bg = c;
                        i += used;
                    }
                }
                49 => self.bg = DEFAULT_BG,
                90..=97 => self.fg = PALETTE[(params[i] - 90 + 8) as usize],
                100..=107 => self.bg = PALETTE[(params[i] - 100 + 8) as usize],
                _ => {}
            }
            i += 1;
        }
    }

    fn reset_attrs(&mut self) {
        self.fg = DEFAULT_FG;
        self.bg = DEFAULT_BG;
        self.bold = false;
        self.reverse = false;
    }

    fn csi_dispatch(&mut self, final_byte: u8) {
        let raw = String::from_utf8_lossy(&self.csi).into_owned();
        let private = raw.starts_with('?');
        let params: Vec<i64> = raw
            .trim_start_matches('?')
            .split(';')
            .map(|s| s.parse().unwrap_or(0))
            .collect();
        let p = |i: usize, default: i64| -> i64 {
            params
                .get(i)
                .copied()
                .filter(|v| *v != 0)
                .unwrap_or(default)
        };
        match final_byte {
            b'm' => self.sgr(if raw.is_empty() { &[] } else { &params }),
            b'A' => self.cursor_y = self.cursor_y.saturating_sub(p(0, 1) as usize),
            b'B' => self.cursor_y = (self.cursor_y + p(0, 1) as usize).min(self.rows - 1),
            b'C' => self.cursor_x = (self.cursor_x + p(0, 1) as usize).min(self.cols - 1),
            b'D' => self.cursor_x = self.cursor_x.saturating_sub(p(0, 1) as usize),
            b'E' => {
                self.cursor_y = (self.cursor_y + p(0, 1) as usize).min(self.rows - 1);
                self.cursor_x = 0;
            }
            b'F' => {
                self.cursor_y = self.cursor_y.saturating_sub(p(0, 1) as usize);
                self.cursor_x = 0;
            }
            b'G' => self.cursor_x = ((p(0, 1) as usize).saturating_sub(1)).min(self.cols - 1),
            b'd' => self.cursor_y = ((p(0, 1) as usize).saturating_sub(1)).min(self.rows - 1),
            b'H' | b'f' => {
                self.cursor_y = ((p(0, 1) as usize).saturating_sub(1)).min(self.rows - 1);
                self.cursor_x = ((p(1, 1) as usize).saturating_sub(1)).min(self.cols - 1);
            }
            b'J' => match params.first().copied().unwrap_or(0) {
                0 => {
                    let from = self.cursor_y * self.cols + self.cursor_x;
                    self.erase_cells(from, self.cells.len());
                }
                1 => {
                    let to = self.cursor_y * self.cols + self.cursor_x + 1;
                    self.erase_cells(0, to);
                }
                _ => {
                    let n = self.cells.len();
                    self.erase_cells(0, n);
                }
            },
            b'K' => {
                let row = self.cursor_y * self.cols;
                match params.first().copied().unwrap_or(0) {
                    0 => self.erase_cells(row + self.cursor_x, row + self.cols),
                    1 => self.erase_cells(row, row + self.cursor_x + 1),
                    _ => self.erase_cells(row, row + self.cols),
                }
            }
            b'L' => {
                // Insert lines at cursor (within scroll region).
                let saved = (self.scroll_top, self.scroll_bottom);
                self.scroll_top = self.cursor_y;
                self.scroll_down(p(0, 1) as usize);
                (self.scroll_top, self.scroll_bottom) = saved;
            }
            b'M' => {
                let saved = (self.scroll_top, self.scroll_bottom);
                self.scroll_top = self.cursor_y;
                self.scroll_up(p(0, 1) as usize);
                (self.scroll_top, self.scroll_bottom) = saved;
            }
            b'P' => {
                let n = (p(0, 1) as usize).min(self.cols - self.cursor_x);
                let row = self.cursor_y * self.cols;
                self.cells.copy_within(
                    row + self.cursor_x + n..row + self.cols,
                    row + self.cursor_x,
                );
                self.erase_cells(row + self.cols - n, row + self.cols);
            }
            b'@' => {
                let n = (p(0, 1) as usize).min(self.cols - self.cursor_x);
                let row = self.cursor_y * self.cols;
                self.cells.copy_within(
                    row + self.cursor_x..row + self.cols - n,
                    row + self.cursor_x + n,
                );
                self.erase_cells(row + self.cursor_x, row + self.cursor_x + n);
            }
            b'X' => {
                let n = (p(0, 1) as usize).min(self.cols - self.cursor_x);
                let from = self.cursor_y * self.cols + self.cursor_x;
                self.erase_cells(from, from + n);
            }
            b'S' => self.scroll_up(p(0, 1) as usize),
            b'T' => self.scroll_down(p(0, 1) as usize),
            b'r' => {
                self.scroll_top = ((p(0, 1) as usize).saturating_sub(1)).min(self.rows - 1);
                self.scroll_bottom =
                    ((p(1, self.rows as i64) as usize).saturating_sub(1)).min(self.rows - 1);
                if self.scroll_bottom < self.scroll_top {
                    self.scroll_bottom = self.scroll_top;
                }
                self.cursor_x = 0;
                self.cursor_y = 0;
            }
            b's' => self.saved_cursor = (self.cursor_x, self.cursor_y),
            b'u' => {
                self.cursor_x = self.saved_cursor.0.min(self.cols - 1);
                self.cursor_y = self.saved_cursor.1.min(self.rows - 1);
            }
            b'h' | b'l' if private => {
                let set = final_byte == b'h';
                for mode in &params {
                    match mode {
                        25 => self.cursor_visible = set,
                        47 | 1047 | 1049 => {
                            if set && self.alt.is_none() {
                                let blank = vec![Cell::default(); self.cells.len()];
                                let old = std::mem::replace(&mut self.cells, blank);
                                self.alt = Some((old, self.cursor_x, self.cursor_y));
                                self.cursor_x = 0;
                                self.cursor_y = 0;
                            } else if !set {
                                if let Some((old, cx, cy)) = self.alt.take() {
                                    if old.len() == self.cells.len() {
                                        self.cells = old;
                                    }
                                    self.cursor_x = cx.min(self.cols - 1);
                                    self.cursor_y = cy.min(self.rows - 1);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        if !matches!(final_byte, b'm') {
            self.wrap_pending = false;
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            match self.state {
                ParseState::Ground => match b {
                    0x1b => self.state = ParseState::Esc,
                    b'\n' | 0x0b | 0x0c => self.newline(),
                    b'\r' => {
                        self.cursor_x = 0;
                        self.wrap_pending = false;
                    }
                    0x08 => {
                        self.cursor_x = self.cursor_x.saturating_sub(1);
                        self.wrap_pending = false;
                    }
                    b'\t' => {
                        self.cursor_x = ((self.cursor_x / 8 + 1) * 8).min(self.cols - 1);
                        self.wrap_pending = false;
                    }
                    0x07 => {}
                    0x00..=0x1f => {}
                    0x20..=0x7e => self.put_char(b as char),
                    _ => {
                        self.utf8.push(b);
                        match std::str::from_utf8(&self.utf8) {
                            Ok(s) => {
                                let ch = s.chars().next().unwrap_or('�');
                                self.utf8.clear();
                                self.put_char(ch);
                            }
                            Err(e) if e.error_len().is_some() => {
                                self.utf8.clear();
                                self.put_char('�');
                            }
                            Err(_) => {} // incomplete sequence, wait
                        }
                    }
                },
                ParseState::Esc => match b {
                    b'[' => {
                        self.csi.clear();
                        self.state = ParseState::Csi;
                    }
                    b']' => {
                        self.osc.clear();
                        self.state = ParseState::Osc;
                    }
                    b'(' | b')' | b'*' | b'+' | b'#' => self.state = ParseState::Charset,
                    b'7' => {
                        self.saved_cursor = (self.cursor_x, self.cursor_y);
                        self.state = ParseState::Ground;
                    }
                    b'8' => {
                        self.cursor_x = self.saved_cursor.0.min(self.cols - 1);
                        self.cursor_y = self.saved_cursor.1.min(self.rows - 1);
                        self.state = ParseState::Ground;
                    }
                    b'D' => {
                        self.newline();
                        self.state = ParseState::Ground;
                    }
                    b'E' => {
                        self.cursor_x = 0;
                        self.newline();
                        self.state = ParseState::Ground;
                    }
                    b'M' => {
                        if self.cursor_y == self.scroll_top {
                            self.scroll_down(1);
                        } else {
                            self.cursor_y = self.cursor_y.saturating_sub(1);
                        }
                        self.state = ParseState::Ground;
                    }
                    b'c' => {
                        let (cols, rows) = (self.cols, self.rows);
                        *self = TermGrid::new(cols, rows);
                    }
                    _ => self.state = ParseState::Ground,
                },
                ParseState::Charset => self.state = ParseState::Ground,
                ParseState::Csi => {
                    if (0x40..=0x7e).contains(&b) {
                        self.csi_dispatch(b);
                        self.state = ParseState::Ground;
                    } else if self.csi.len() < 64 {
                        self.csi.push(b);
                    }
                }
                ParseState::Osc => match b {
                    0x07 => {
                        self.osc_dispatch();
                        self.state = ParseState::Ground;
                    }
                    0x1b => self.state = ParseState::OscEsc,
                    _ => {
                        if self.osc.len() < 512 {
                            self.osc.push(b);
                        }
                    }
                },
                ParseState::OscEsc => {
                    if b == b'\\' {
                        self.osc_dispatch();
                    }
                    self.state = ParseState::Ground;
                }
            }
        }
    }

    fn osc_dispatch(&mut self) {
        let s = String::from_utf8_lossy(&self.osc);
        if let Some((kind, rest)) = s.split_once(';') {
            if matches!(kind, "0" | "1" | "2") {
                self.title = rest.to_string();
            }
        }
    }

    /// Plain-text dump of the live screen (tests / debugging).
    #[cfg(test)]
    pub fn screen_text(&self) -> Vec<String> {
        (0..self.rows)
            .map(|y| {
                self.cells[y * self.cols..(y + 1) * self.cols]
                    .iter()
                    .map(|c| c.ch)
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }
}

fn extended_color(params: &[i64]) -> Option<(Color, usize)> {
    match params {
        [5, n, ..] => Some((color_256((*n).clamp(0, 255) as u32), 2)),
        [2, r, g, b, ..] => Some((
            Color::rgb(
                (*r).clamp(0, 255) as u8,
                (*g).clamp(0, 255) as u8,
                (*b).clamp(0, 255) as u8,
            ),
            4,
        )),
        _ => None,
    }
}

// ---- PTY session ---------------------------------------------------------

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod pty {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::mpsc::{channel, Receiver};

    #[repr(C)]
    struct Winsize {
        ws_row: u16,
        ws_col: u16,
        ws_xpixel: u16,
        ws_ypixel: u16,
    }

    // forkpty is in libutil on both Linux and macOS.
    #[link(name = "util")]
    extern "C" {
        fn forkpty(amaster: *mut i32, name: *mut u8, termp: *const u8, winp: *const Winsize)
            -> i32;
        fn execvp(file: *const u8, argv: *const *const u8) -> i32;
        fn chdir(path: *const u8) -> i32;
        fn _exit(code: i32) -> !;
        fn read(fd: i32, buf: *mut std::ffi::c_void, count: usize) -> isize;
        fn write(fd: i32, buf: *const std::ffi::c_void, count: usize) -> isize;
        fn ioctl(fd: i32, request: u64, ...) -> i32;
        fn kill(pid: i32, sig: i32) -> i32;
        fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
        fn close(fd: i32) -> i32;
    }

    #[cfg(target_os = "linux")]
    const TIOCSWINSZ: u64 = 0x5414;
    #[cfg(target_os = "macos")]
    const TIOCSWINSZ: u64 = 0x8008_7467; // _IOW('t', 103, struct winsize)
    const SIGHUP: i32 = 1;
    const WNOHANG: i32 = 1;

    pub struct PtySession {
        master: i32,
        child: i32,
        pub rx: Receiver<Vec<u8>>,
        pub exited: bool,
    }

    impl PtySession {
        pub fn spawn(cwd: &Path, cols: usize, rows: usize) -> std::io::Result<Self> {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
            // Prebuild everything the child needs before fork: after fork
            // in a multithreaded process only async-signal-safe calls
            // (chdir/execvp/_exit) are safe.
            let shell_c =
                CString::new(shell.as_str()).unwrap_or_else(|_| CString::new("/bin/sh").unwrap());
            let dash_i = CString::new("-i").unwrap();
            let cwd_c = CString::new(cwd.as_os_str().as_bytes())
                .unwrap_or_else(|_| CString::new("/").unwrap());
            std::env::set_var("TERM", "xterm-256color");
            std::env::set_var("COLORTERM", "truecolor");
            let winsize = Winsize {
                ws_row: rows.clamp(1, u16::MAX as usize) as u16,
                ws_col: cols.clamp(1, u16::MAX as usize) as u16,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            let mut master: i32 = -1;
            // SAFETY: forkpty with valid out-pointer and winsize; the
            // child branch only calls chdir/execvp/_exit on prebuilt
            // CStrings.
            let pid = unsafe {
                forkpty(
                    &mut master,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    &winsize,
                )
            };
            if pid < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if pid == 0 {
                // Child: session leader with the slave as controlling tty
                // (forkpty/login_tty did that). Exec the shell.
                unsafe {
                    chdir(cwd_c.as_ptr() as *const u8);
                    let argv: [*const u8; 3] = [
                        shell_c.as_ptr() as *const u8,
                        dash_i.as_ptr() as *const u8,
                        std::ptr::null(),
                    ];
                    execvp(shell_c.as_ptr() as *const u8, argv.as_ptr());
                    _exit(127);
                }
            }
            let (tx, rx) = channel::<Vec<u8>>();
            let read_fd = master;
            std::thread::spawn(move || loop {
                let mut buf = vec![0u8; 8192];
                // SAFETY: read into a live buffer on our master fd.
                let n = unsafe {
                    read(
                        read_fd,
                        buf.as_mut_ptr() as *mut std::ffi::c_void,
                        buf.len(),
                    )
                };
                if n <= 0 {
                    let _ = tx.send(Vec::new()); // EOF marker
                    break;
                }
                buf.truncate(n as usize);
                if tx.send(buf).is_err() {
                    break;
                }
            });
            Ok(Self {
                master,
                child: pid,
                rx,
                exited: false,
            })
        }

        pub fn write(&self, bytes: &[u8]) {
            let mut off = 0;
            while off < bytes.len() {
                // SAFETY: write from a live slice to our master fd.
                let n = unsafe {
                    write(
                        self.master,
                        bytes[off..].as_ptr() as *const std::ffi::c_void,
                        bytes.len() - off,
                    )
                };
                if n <= 0 {
                    break;
                }
                off += n as usize;
            }
        }

        pub fn resize(&self, cols: usize, rows: usize) {
            let winsize = Winsize {
                ws_row: rows.clamp(1, u16::MAX as usize) as u16,
                ws_col: cols.clamp(1, u16::MAX as usize) as u16,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            // SAFETY: TIOCSWINSZ with a valid winsize pointer.
            unsafe {
                ioctl(self.master, TIOCSWINSZ, &winsize as *const Winsize);
            }
        }

        pub fn poll_exited(&mut self) -> bool {
            if self.exited {
                return true;
            }
            let mut status = 0i32;
            // SAFETY: waitpid on our child with WNOHANG.
            let r = unsafe { waitpid(self.child, &mut status, WNOHANG) };
            if r == self.child {
                self.exited = true;
            }
            self.exited
        }
    }

    impl Drop for PtySession {
        fn drop(&mut self) {
            // SAFETY: SIGHUP to our shell, close master, reap.
            unsafe {
                kill(self.child, SIGHUP);
                close(self.master);
                let mut status = 0i32;
                waitpid(self.child, &mut status, WNOHANG);
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod pty {
    use std::path::Path;
    use std::sync::mpsc::Receiver;

    pub struct PtySession {
        pub rx: Receiver<Vec<u8>>,
        pub exited: bool,
    }

    impl PtySession {
        pub fn spawn(_cwd: &Path, _cols: usize, _rows: usize) -> std::io::Result<Self> {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "embedded terminal needs a Unix PTY (Linux/macOS build)",
            ))
        }
        pub fn write(&self, _bytes: &[u8]) {}
        pub fn resize(&self, _cols: usize, _rows: usize) {}
        pub fn poll_exited(&mut self) -> bool {
            true
        }
    }
}

use pty::PtySession;

/// The bottom terminal pane: open/focused state, grid, session.
pub(crate) struct TerminalPane {
    pub open: bool,
    pub focused: bool,
    pub grid: TermGrid,
    session: Option<PtySession>,
    pub scroll_offset: usize,
    pub cwd: PathBuf,
    pub status: String,
    last_size: (usize, usize),
}

impl TerminalPane {
    pub fn new() -> Self {
        Self {
            open: false,
            focused: false,
            grid: TermGrid::new(100, 12),
            session: None,
            scroll_offset: 0,
            cwd: PathBuf::from("/"),
            status: String::new(),
            last_size: (0, 0),
        }
    }

    pub fn height(&self) -> f32 {
        if self.open {
            TERM_H
        } else {
            0.0
        }
    }

    pub fn toggle(&mut self, cwd: &Path) {
        if self.open {
            self.open = false;
            self.focused = false;
        } else {
            self.open = true;
            self.focused = true;
            self.scroll_offset = 0;
            if self.session.is_none()
                || self
                    .session
                    .as_mut()
                    .map(|s| s.poll_exited())
                    .unwrap_or(true)
            {
                self.spawn(cwd);
            }
        }
    }

    fn spawn(&mut self, cwd: &Path) {
        self.cwd = cwd.to_path_buf();
        self.grid = TermGrid::new(self.grid.cols, self.grid.rows);
        self.scroll_offset = 0;
        match PtySession::spawn(cwd, self.grid.cols, self.grid.rows) {
            Ok(session) => {
                self.session = Some(session);
                self.status = format!(
                    "{} · {}",
                    std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()),
                    cwd.display()
                );
            }
            Err(e) => {
                self.session = None;
                self.status = format!("Terminal unavailable: {e}");
            }
        }
    }

    pub fn restart(&mut self, cwd: &Path) {
        self.session = None;
        self.spawn(cwd);
        self.focused = true;
    }

    /// Drain PTY output into the grid; sync size with the pane geometry.
    /// Returns true when the screen changed.
    pub fn poll(&mut self, cols: usize, rows: usize) -> bool {
        if !self.open {
            return false;
        }
        let mut dirty = false;
        if (cols, rows) != self.last_size && cols > 0 && rows > 0 {
            self.last_size = (cols, rows);
            self.grid.resize(cols, rows);
            if let Some(session) = &self.session {
                session.resize(cols, rows);
            }
            dirty = true;
        }
        if let Some(session) = &mut self.session {
            loop {
                match session.rx.try_recv() {
                    Ok(bytes) if bytes.is_empty() => {
                        if !session.exited {
                            session.exited = true;
                            self.status =
                                "Shell exited — Ctrl+` to close, reopen to restart".into();
                            dirty = true;
                        }
                        break;
                    }
                    Ok(bytes) => {
                        self.grid.feed(&bytes);
                        dirty = true;
                    }
                    Err(_) => break,
                }
            }
            if session.poll_exited() && !self.status.starts_with("Shell exited") {
                // Output may still be draining; only mark once EOF seen
                // above, but record exit so reopen respawns.
                dirty = true;
            }
        }
        dirty
    }

    pub fn send_text(&mut self, text: &str) {
        self.scroll_offset = 0;
        if let Some(session) = &self.session {
            session.write(text.as_bytes());
        }
    }

    /// Translate a key event to PTY bytes. Returns true when consumed.
    /// Printable text arrives separately via `send_text` (the platform
    /// emits both Key and Text), so plain Char keys are ignored here.
    pub fn send_key(&mut self, key: Key, mods: Modifiers) -> bool {
        let bytes: &[u8] = match key {
            Key::Enter => b"\r",
            Key::Backspace => b"\x7f",
            Key::Tab => {
                if mods.shift {
                    b"\x1b[Z"
                } else {
                    b"\t"
                }
            }
            Key::Escape => b"\x1b",
            Key::Up => b"\x1b[A",
            Key::Down => b"\x1b[B",
            Key::Right => b"\x1b[C",
            Key::Left => b"\x1b[D",
            Key::Home => b"\x1b[H",
            Key::End => b"\x1b[F",
            Key::Delete => b"\x1b[3~",
            Key::PageUp => {
                if mods.shift {
                    self.scroll_offset =
                        (self.scroll_offset + self.grid.rows).min(self.grid.scrollback_len());
                    return true;
                }
                b"\x1b[5~"
            }
            Key::PageDown => {
                if mods.shift {
                    self.scroll_offset = self.scroll_offset.saturating_sub(self.grid.rows);
                    return true;
                }
                b"\x1b[6~"
            }
            Key::F(n) => match n {
                1 => b"\x1bOP",
                2 => b"\x1bOQ",
                3 => b"\x1bOR",
                4 => b"\x1bOS",
                5 => b"\x1b[15~",
                6 => b"\x1b[17~",
                7 => b"\x1b[18~",
                8 => b"\x1b[19~",
                9 => b"\x1b[20~",
                10 => b"\x1b[21~",
                11 => b"\x1b[23~",
                12 => b"\x1b[24~",
                _ => return false,
            },
            Key::Char(c) if mods.ctrl => {
                let lower = c.to_ascii_lowercase();
                let byte = match lower {
                    'a'..='z' => lower as u8 - b'a' + 1,
                    '[' => 0x1b,
                    '\\' => 0x1c,
                    ']' => 0x1d,
                    '^' => 0x1e,
                    '_' => 0x1f,
                    ' ' => 0,
                    _ => return false,
                };
                self.scroll_offset = 0;
                if let Some(session) = &self.session {
                    session.write(&[byte]);
                }
                return true;
            }
            Key::Char(_) | Key::Space => return false, // via send_text
            _ => return false,
        };
        self.scroll_offset = 0;
        if let Some(session) = &self.session {
            session.write(bytes);
        }
        true
    }

    pub fn scroll_by(&mut self, lines: isize) {
        let max = self.grid.scrollback_len() as isize;
        self.scroll_offset = (self.scroll_offset as isize + lines).clamp(0, max) as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_and_newlines() {
        let mut g = TermGrid::new(20, 4);
        g.feed(b"hello\r\nworld");
        assert_eq!(g.screen_text()[0], "hello");
        assert_eq!(g.screen_text()[1], "world");
        assert_eq!((g.cursor_x, g.cursor_y), (5, 1));
    }

    #[test]
    fn sgr_colors_and_reset() {
        let mut g = TermGrid::new(20, 2);
        g.feed(b"\x1b[1;31mred\x1b[0m plain \x1b[38;5;196mhot\x1b[48;2;1;2;3mbg");
        let line = g.visible_line(0, 0).unwrap();
        assert_eq!(line[0].fg, PALETTE[1]);
        assert!(line[0].bold);
        assert_eq!(line[4].fg, DEFAULT_FG);
        assert!(!line[4].bold);
        assert_eq!(line[10].fg, color_256(196));
        assert_eq!(line[13].bg, Color::rgb(1, 2, 3));
    }

    #[test]
    fn cursor_movement_and_erase() {
        let mut g = TermGrid::new(10, 3);
        g.feed(b"abcdefghij\r\nsecond\x1b[1;3HXY\x1b[K");
        assert_eq!(g.screen_text()[0], "abXY");
        g.feed(b"\x1b[2J\x1b[Hfresh");
        assert_eq!(g.screen_text()[0], "fresh");
        assert_eq!(g.screen_text()[1], "");
    }

    #[test]
    fn scrollback_and_visible_window() {
        let mut g = TermGrid::new(10, 3);
        for i in 0..6 {
            g.feed(format!("line{i}\r\n").as_bytes());
        }
        assert!(g.scrollback_len() >= 3);
        let top: String = g
            .visible_line(g.scrollback_len(), 0)
            .unwrap()
            .iter()
            .map(|c| c.ch)
            .collect();
        assert!(top.starts_with("line0"), "{top}");
        let live: String = g.visible_line(0, 0).unwrap().iter().map(|c| c.ch).collect();
        assert!(live.starts_with("line"), "{live}");
    }

    #[test]
    fn alt_screen_and_osc_title() {
        let mut g = TermGrid::new(10, 2);
        g.feed(b"main\x1b]0;my title\x07\x1b[?1049halt\x1b[?1049l");
        assert_eq!(g.title, "my title");
        assert_eq!(g.screen_text()[0], "main");
    }

    #[test]
    fn wrap_and_utf8() {
        let mut g = TermGrid::new(5, 3);
        g.feed("héllo→world".as_bytes());
        assert_eq!(g.screen_text()[0], "héllo");
        assert_eq!(g.screen_text()[1], "→worl");
    }

    #[test]
    fn scroll_region_insert_delete() {
        let mut g = TermGrid::new(8, 4);
        g.feed(b"a\r\nb\r\nc\r\nd\x1b[2;1H\x1b[L");
        assert_eq!(g.screen_text(), vec!["a", "", "b", "c"]);
        g.feed(b"\x1b[M");
        assert_eq!(g.screen_text(), vec!["a", "b", "c", ""]);
    }
}
