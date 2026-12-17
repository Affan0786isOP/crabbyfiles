//! One tab's session: a profile shell on a real PTY feeding the
//! shared VT grid. Unix `forkpty`, Windows ConPTY (dynamically
//! loaded, so pre-1809 Windows reports honestly), stub elsewhere.
//! Adapted from the CrabbyFiles embedded terminal's PTY layer,
//! generalised from a fixed shell to program + args.

use crate::core::TermGrid;
use crate::profiles::{ProfileKind, ResolvedProfile};
use crate::shell_integration::ShellIntegration;
use platform::{Key, Modifiers};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// An image placement (sixel or kitty) intersecting the
/// visible window. `row` is the window row of the image top
/// (may be negative or past the bottom when partly scrolled
/// out; clip when drawing). Pixels are row-major, `None`
/// transparent, shared by `Arc` so a frame does not copy
/// them. Kitty placements carry a cell-box size (`disp_cols`/
/// `disp_rows`; `None` = native pixels, the sixel case), an
/// in-cell pixel offset and a z-index (negative = under text).
#[derive(Clone)]
pub struct ImageView {
    pub col: usize,
    pub row: isize,
    pub width: usize,
    pub height: usize,
    pub pixels: std::sync::Arc<[Option<foundation::Color>]>,
    pub disp_cols: Option<usize>,
    pub disp_rows: Option<usize>,
    pub offset_x: usize,
    pub offset_y: usize,
    pub z: i32,
}

#[derive(Clone, Copy)]
pub struct CellView {
    pub ch: char,
    pub fg: foundation::Color,
    pub bg: foundation::Color,
    pub bold: bool,
}

/// This machine's hostname, best-effort and cached, for
/// deciding whether a shell-reported cwd (OSC 7 names its
/// host) is local or belongs to an SSH remote. `None` when it
/// cannot be determined; the caller then cannot prove a report
/// remote and adopts it as before.
fn local_hostname() -> Option<&'static str> {
    static HOSTNAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    HOSTNAME
        .get_or_init(|| {
            for var in ["HOSTNAME", "COMPUTERNAME"] {
                if let Ok(value) = std::env::var(var) {
                    let value = value.trim();
                    if !value.is_empty() {
                        return Some(value.to_string());
                    }
                }
            }
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .as_deref()
}

pub struct TabSession {
    pub kind: ProfileKind,
    pub(crate) grid: TermGrid,
    pty: Option<pty::PtySession>,
    pub scroll_offset: usize,
    pub cwd: PathBuf,
    pub status: String,
    pub exited: bool,
    last_size: (usize, usize),
    /// OSC 133/7 shell-integration state, fed by scanning PTY
    /// output before the grid consumes it (the grid itself only
    /// handles OSC titles).
    pub shell: ShellIntegration,
    /// Partial OSC sequence carried across PTY read chunks.
    osc_carry: Vec<u8>,
    started: Instant,
}

impl TabSession {
    /// Spawn `resolved` in `cwd`. `None` (profile not installed)
    /// still yields a tab whose grid explains what is missing and
    /// how to get it — never a silent shell substitution.
    pub fn spawn(
        kind: ProfileKind,
        resolved: Option<ResolvedProfile>,
        cwd: &Path,
        cols: usize,
        rows: usize,
    ) -> Self {
        let mut grid = TermGrid::new(cols, rows);
        let (pty, status, exited) = match resolved {
            Some(profile) => match pty::PtySession::spawn(&profile, cwd, cols, rows) {
                Ok(session) => (
                    Some(session),
                    format!("{} · {}", profile.display(), cwd.display()),
                    false,
                ),
                Err(e) => {
                    grid.feed(
                        format!(
                            "\x1b[1;31mCrabby Terminal\x1b[0m\r\nCould not start {}: {e}\r\n",
                            profile.display()
                        )
                        .as_bytes(),
                    );
                    (None, format!("{} failed to start", kind.label()), true)
                }
            },
            None => {
                let hint = match kind {
                    ProfileKind::PowerShell => "Install PowerShell 7 (pwsh) and reopen this tab.",
                    ProfileKind::Bash => {
                        "Install bash (Git for Windows or WSL on Windows) and reopen this tab."
                    }
                };
                grid.feed(
                    format!(
                        "\x1b[1;33m{}\x1b[0m is not installed on this machine.\r\n{hint}\r\n",
                        kind.label()
                    )
                    .as_bytes(),
                );
                (None, format!("{} not installed", kind.label()), true)
            }
        };
        Self {
            kind,
            grid,
            pty,
            scroll_offset: 0,
            cwd: cwd.to_path_buf(),
            status,
            exited,
            last_size: (0, 0),
            shell: ShellIntegration::new(),
            osc_carry: Vec::new(),
            started: Instant::now(),
        }
    }

    /// Renderer-reported cell size in pixels (zoom-aware):
    /// stored in the grid for XTWINOPS 14/16 answers and
    /// pushed to the PTY winsize pixel fields, so a zoom
    /// change is visible to graphics clients even when the
    /// cell count happens not to change.
    pub fn set_cell_pixel_size(&mut self, w: usize, h: usize) {
        if self.grid.cell_pixel_size() == (w.clamp(1, 512), h.clamp(1, 512)) {
            return;
        }
        self.grid.set_cell_pixel_size(w, h);
        if let Some(pty) = &self.pty {
            let (cw, ch) = self.grid.cell_pixel_size();
            pty.resize(
                self.grid.cols,
                self.grid.rows,
                self.grid.cols * cw,
                self.grid.rows * ch,
            );
        }
    }
    pub fn cell_pixel_size(&self) -> (usize, usize) {
        self.grid.cell_pixel_size()
    }
    /// Feed query bytes (DA/DSR/XTWINOPS) through the grid and
    /// return the replies instead of writing them to the PTY.
    /// Screenshot QA uses this to show real replies; the live
    /// path is `feed_output`, which writes them back.
    pub fn probe_responses(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.grid.feed(bytes);
        self.grid.take_responses()
    }
    pub fn cols(&self) -> usize {
        self.grid.cols
    }
    pub fn rows(&self) -> usize {
        self.grid.rows
    }
    pub fn cursor(&self) -> (usize, usize, bool) {
        (
            self.grid.cursor_x,
            self.grid.cursor_y,
            self.grid.cursor_visible,
        )
    }
    pub fn scrollback_len(&self) -> usize {
        self.grid.scrollback_len()
    }
    /// Total scrollback lines the grid has dropped (cap
    /// eviction + ED 3 clear). Diff around `poll` to learn how
    /// far absolute line indices (selection, find) shifted.
    pub fn dropped_scrollback_lines(&self) -> usize {
        self.grid.dropped_scrollback_lines()
    }
    /// Visible row as owned cell views (the grid type itself is
    /// `pub(crate)` in the included module).
    pub fn visible_line(&self, offset: usize, row: usize) -> Option<Vec<CellView>> {
        self.grid.visible_line(offset, row).map(|line| {
            line.iter()
                .map(|c| CellView {
                    ch: c.ch,
                    fg: c.fg,
                    bg: c.bg,
                    bold: c.bold,
                })
                .collect()
        })
    }
    /// Image placements (sixel + kitty, z-sorted) visible at
    /// scroll `offset`.
    pub fn visible_images(&self, offset: usize) -> Vec<ImageView> {
        self.grid
            .visible_images(offset)
            .into_iter()
            .map(|v| ImageView {
                col: v.col,
                row: v.row,
                width: v.image.width,
                height: v.image.height,
                pixels: std::sync::Arc::clone(&v.image.pixels),
                disp_cols: v.disp_cols,
                disp_rows: v.disp_rows,
                offset_x: v.offset_x,
                offset_y: v.offset_y,
                z: v.z,
            })
            .collect()
    }
    pub fn image_count(&self) -> usize {
        self.grid.image_count()
    }
    pub fn title(&self) -> String {
        if self.grid.title.is_empty() {
            self.kind.label().to_string()
        } else {
            self.grid.title.clone()
        }
    }

    /// Drain PTY output; sync grid+PTY size. True when changed.
    pub fn poll(&mut self, cols: usize, rows: usize) -> bool {
        let mut dirty = false;
        if (cols, rows) != self.last_size && cols > 0 && rows > 0 {
            self.last_size = (cols, rows);
            self.grid.resize(cols, rows);
            if let Some(pty) = &self.pty {
                let (cw, ch) = self.grid.cell_pixel_size();
                pty.resize(cols, rows, cols * cw, rows * ch);
            }
            dirty = true;
        }
        // Drain first (borrow rules), then feed.
        let mut chunks: Vec<Vec<u8>> = Vec::new();
        let mut eof = false;
        let mut exited_poll = false;
        if let Some(pty) = &mut self.pty {
            loop {
                match pty.rx.try_recv() {
                    Ok(bytes) if bytes.is_empty() => {
                        eof = true;
                        break;
                    }
                    Ok(bytes) => chunks.push(bytes),
                    Err(_) => break,
                }
            }
            exited_poll = pty.poll_exited();
        }
        for bytes in &chunks {
            self.feed_output(bytes);
            dirty = true;
        }
        if eof && !self.exited {
            self.exited = true;
            self.status = format!("{} exited", self.kind.label());
            dirty = true;
        }
        if exited_poll && !self.exited {
            // Output may still be draining; EOF marks status.
            dirty = true;
        }
        dirty
    }

    /// Feed raw PTY output: scan for OSC 133/7/8 first (shell
    /// integration marks + cwd), then hand the bytes to the grid.
    /// Mark lines are absolute (scrollback + cursor row) at the
    /// start of the chunk, advanced by newlines preceding each
    /// sequence inside the chunk — exact for the common case of a
    /// prompt emitted at a line start, approximate mid-chunk when
    /// output scrolls (documented in shell_integration.rs).
    pub fn feed_output(&mut self, bytes: &[u8]) {
        let mut buf = std::mem::take(&mut self.osc_carry);
        buf.extend_from_slice(bytes);
        let base_line = self.grid.scrollback_len() + self.grid.cursor_y;
        let now_ms = self.started.elapsed().as_millis() as u64;
        let mut i = 0usize;
        let mut newlines = 0usize;
        let mut carry_from: Option<usize> = None;
        while i < buf.len() {
            if buf[i] == b'\n' {
                newlines += 1;
                i += 1;
                continue;
            }
            if buf[i] == 0x1b && buf.get(i + 1) == Some(&b']') {
                // Find terminator: BEL or ESC \\
                let mut j = i + 2;
                let mut term: Option<usize> = None;
                while j < buf.len() {
                    if buf[j] == 0x07 {
                        term = Some(j);
                        break;
                    }
                    if buf[j] == 0x1b && buf.get(j + 1) == Some(&b'\\') {
                        term = Some(j);
                        break;
                    }
                    if j - i > 4096 {
                        break;
                    }
                    j += 1;
                }
                match term {
                    Some(end) => {
                        let payload = String::from_utf8_lossy(&buf[i + 2..end]).into_owned();
                        self.shell.on_osc(&payload, base_line + newlines, now_ms);
                        // Skip past terminator.
                        i = if buf[end] == 0x07 { end + 1 } else { end + 2 };
                        continue;
                    }
                    None => {
                        if buf.len() - i <= 4096 {
                            carry_from = Some(i);
                        }
                        break;
                    }
                }
            }
            i += 1;
        }
        if let Some(from) = carry_from {
            self.osc_carry = buf[from..].to_vec();
        }
        self.grid.feed(bytes);
        // Kitty graphics replies / DA / DSR / XTWINOPS answers
        // go back to the program that asked.
        let responses = self.grid.take_responses();
        if !responses.is_empty() {
            if let Some(pty) = &self.pty {
                pty.write(&responses);
            }
        }
        // Adopt the shell-reported cwd only when it was reported
        // for this machine: an SSH session's OSC 7 names the
        // remote host, and adopting its path locally would send
        // session restore / new tabs to a wrong directory.
        if self.shell.cwd_is_local(local_hostname()) {
            if let Some(cwd) = &self.shell.cwd {
                let cwd = PathBuf::from(cwd);
                if cwd != self.cwd {
                    self.cwd = cwd;
                    if !self.exited {
                        self.status =
                            format!("{} \u{b7} {}", self.kind.label(), self.cwd.display());
                    }
                }
            }
        }
    }

    /// Whether the foreground program in this pane enabled
    /// bracketed paste (DECSET 2004, tracked by the VT grid).
    pub fn bracketed_paste(&self) -> bool {
        self.grid.bracketed_paste
    }

    /// Paste clipboard text into this pane: wrapped in
    /// ESC[200~..ESC[201~ only when bracketed paste is on,
    /// otherwise the safe sanitized plain paste (newlines act as
    /// Enter). Returns `Some(bracketed)` when something was
    /// sent, `None` for a paste that sanitized to nothing.
    pub fn paste_text(&mut self, text: &str) -> Option<bool> {
        let bracketed = self.grid.bracketed_paste;
        let prepared = crate::selection::prepare_paste(text, bracketed);
        if prepared.is_empty() {
            return None;
        }
        self.send_text(&prepared);
        Some(bracketed)
    }

    pub fn send_text(&mut self, text: &str) {
        self.scroll_offset = 0;
        if let Some(pty) = &self.pty {
            pty.write(text.as_bytes());
        }
    }

    /// Key event to PTY bytes (printable text arrives via
    /// `send_text`). Shift+PageUp/Down scrolls scrollback.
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
                if let Some(pty) = &self.pty {
                    pty.write(&[byte]);
                }
                return true;
            }
            Key::Char(_) | Key::Space => return false,
            _ => return false,
        };
        self.scroll_offset = 0;
        if let Some(pty) = &self.pty {
            pty.write(bytes);
        }
        true
    }

    /// Every line find can see, oldest scrollback first and the
    /// live screen last, as plain text (trailing blanks trimmed).
    /// Absolute line `i` here is what `search::SearchMatch::line`
    /// and [`Self::reveal_line`] speak in.
    pub fn search_lines(&self) -> Vec<String> {
        let total = self.grid.scrollback_len() + self.grid.rows;
        (0..total)
            .map(|idx| {
                // Pick a scroll offset whose visible window
                // contains absolute line `idx`.
                let offset = (total - self.grid.rows)
                    .saturating_sub(idx)
                    .min(self.grid.scrollback_len());
                let start = total - self.grid.rows - offset;
                self.grid
                    .visible_line(offset, idx - start)
                    .map(|line| {
                        line.iter()
                            .map(|c| c.ch)
                            .collect::<String>()
                            .trim_end()
                            .to_string()
                    })
                    .unwrap_or_default()
            })
            .collect()
    }

    /// Scroll so absolute line `idx` (see [`Self::search_lines`])
    /// is visible, a third of the way down the pane when it is
    /// in scrollback; live-screen lines snap back to the bottom.
    pub fn reveal_line(&mut self, idx: usize) {
        let total = self.grid.scrollback_len() + self.grid.rows;
        if idx + self.grid.rows >= total {
            self.scroll_offset = 0;
            return;
        }
        let desired_start = idx.saturating_sub(self.grid.rows / 3);
        self.scroll_offset = (total - self.grid.rows)
            .saturating_sub(desired_start)
            .min(self.grid.scrollback_len());
    }

    /// Absolute line index of the top visible row, for mapping
    /// find matches onto painted rows.
    pub fn top_line(&self) -> usize {
        (self.grid.scrollback_len() + self.grid.rows)
            .saturating_sub(self.grid.rows + self.scroll_offset)
    }

    pub fn scroll_by(&mut self, lines: isize) {
        let max = self.grid.scrollback_len() as isize;
        self.scroll_offset = (self.scroll_offset as isize + lines).clamp(0, max) as usize;
    }
}

// ---- Unix PTY ------------------------------------------------------------
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod pty {
    use crate::profiles::ResolvedProfile;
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
    const TIOCSWINSZ: u64 = 0x8008_7467;
    const SIGHUP: i32 = 1;
    const WNOHANG: i32 = 1;

    pub struct PtySession {
        master: i32,
        child: i32,
        pub rx: Receiver<Vec<u8>>,
        exited: bool,
    }

    impl PtySession {
        pub fn spawn(
            profile: &ResolvedProfile,
            cwd: &Path,
            cols: usize,
            rows: usize,
        ) -> std::io::Result<Self> {
            // Prebuild CStrings before fork: the child may only call
            // async-signal-safe chdir/execvp/_exit.
            let program = CString::new(profile.program.as_str())
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "program"))?;
            let arg_strings: Vec<CString> = std::iter::once(profile.program.as_str())
                .chain(profile.args.iter().map(|a| a.as_str()))
                .map(|a| CString::new(a).unwrap_or_else(|_| CString::new("").unwrap()))
                .collect();
            let mut argv: Vec<*const u8> = arg_strings
                .iter()
                .map(|a| a.as_ptr() as *const u8)
                .collect();
            argv.push(std::ptr::null());
            let cwd_c = CString::new(cwd.as_os_str().as_bytes())
                .unwrap_or_else(|_| CString::new("/").unwrap());
            std::env::set_var("TERM", "xterm-256color");
            std::env::set_var("COLORTERM", "truecolor");
            let winsize = Winsize {
                ws_row: rows.clamp(1, u16::MAX as usize) as u16,
                ws_col: cols.clamp(1, u16::MAX as usize) as u16,
                // Default 13pt cell (8x17) until the renderer's
                // zoom-aware size syncs via resize.
                ws_xpixel: (cols * 8).min(u16::MAX as usize) as u16,
                ws_ypixel: (rows * 17).min(u16::MAX as usize) as u16,
            };
            let mut master: i32 = -1;
            // SAFETY: forkpty with valid out-pointer and winsize.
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
                // SAFETY: prebuilt CStrings; async-signal-safe calls only.
                unsafe {
                    chdir(cwd_c.as_ptr() as *const u8);
                    execvp(program.as_ptr() as *const u8, argv.as_ptr());
                    _exit(127);
                }
            }
            let (tx, rx) = channel::<Vec<u8>>();
            std::thread::spawn(move || loop {
                let mut buf = vec![0u8; 8192];
                // SAFETY: read into a live buffer on our master fd.
                let n =
                    unsafe { read(master, buf.as_mut_ptr() as *mut std::ffi::c_void, buf.len()) };
                if n <= 0 {
                    let _ = tx.send(Vec::new());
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
        pub fn resize(&self, cols: usize, rows: usize, xpixel: usize, ypixel: usize) {
            let winsize = Winsize {
                ws_row: rows.clamp(1, u16::MAX as usize) as u16,
                ws_col: cols.clamp(1, u16::MAX as usize) as u16,
                ws_xpixel: xpixel.min(u16::MAX as usize) as u16,
                ws_ypixel: ypixel.min(u16::MAX as usize) as u16,
            };
            // SAFETY: TIOCSWINSZ with a valid winsize pointer.
            unsafe { ioctl(self.master, TIOCSWINSZ, &winsize as *const Winsize) };
        }
        pub fn poll_exited(&mut self) -> bool {
            if self.exited {
                return true;
            }
            let mut status = 0i32;
            // SAFETY: waitpid on our child with WNOHANG.
            if unsafe { waitpid(self.child, &mut status, WNOHANG) } == self.child {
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

// ---- Windows ConPTY ------------------------------------------------------
#[cfg(target_os = "windows")]
mod pty {
    use crate::profiles::{command_line_wide, ResolvedProfile};
    use std::ffi::c_void;
    use std::path::Path;
    use std::sync::mpsc::{channel, Receiver};
    use std::sync::OnceLock;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Coord {
        x: i16,
        y: i16,
    }
    #[repr(C)]
    struct StartupInfoW {
        cb: u32,
        reserved: *mut u16,
        desktop: *mut u16,
        title: *mut u16,
        x: u32,
        y: u32,
        x_size: u32,
        y_size: u32,
        x_count_chars: u32,
        y_count_chars: u32,
        fill_attribute: u32,
        flags: u32,
        show_window: u16,
        reserved2_count: u16,
        reserved2: *mut u8,
        std_input: isize,
        std_output: isize,
        std_error: isize,
    }
    #[repr(C)]
    struct StartupInfoExW {
        startup_info: StartupInfoW,
        attribute_list: *mut c_void,
    }
    #[repr(C)]
    #[derive(Default)]
    struct ProcessInformation {
        process: isize,
        thread: isize,
        process_id: u32,
        thread_id: u32,
    }
    type CreatePseudoConsoleFn =
        unsafe extern "system" fn(Coord, isize, isize, u32, *mut isize) -> i32;
    type ResizePseudoConsoleFn = unsafe extern "system" fn(isize, Coord) -> i32;
    type ClosePseudoConsoleFn = unsafe extern "system" fn(isize);
    #[derive(Clone, Copy)]
    struct ConPtyFns {
        create: CreatePseudoConsoleFn,
        resize: ResizePseudoConsoleFn,
        close: ClosePseudoConsoleFn,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn CreatePipe(read: *mut isize, write: *mut isize, attrs: *const c_void, size: u32) -> i32;
        fn CloseHandle(handle: isize) -> i32;
        fn ReadFile(
            h: isize,
            buf: *mut c_void,
            to_read: u32,
            read: *mut u32,
            ov: *mut c_void,
        ) -> i32;
        fn WriteFile(
            h: isize,
            buf: *const c_void,
            to_write: u32,
            written: *mut u32,
            ov: *mut c_void,
        ) -> i32;
        fn CreateProcessW(
            app: *const u16,
            cmdline: *mut u16,
            proc_attrs: *mut c_void,
            thread_attrs: *mut c_void,
            inherit: i32,
            flags: u32,
            env: *mut c_void,
            cwd: *const u16,
            startup: *const StartupInfoExW,
            info: *mut ProcessInformation,
        ) -> i32;
        fn WaitForSingleObject(handle: isize, ms: u32) -> u32;
        fn TerminateProcess(process: isize, code: u32) -> i32;
        fn InitializeProcThreadAttributeList(
            list: *mut c_void,
            count: u32,
            flags: u32,
            size: *mut usize,
        ) -> i32;
        fn UpdateProcThreadAttribute(
            list: *mut c_void,
            flags: u32,
            attr: usize,
            value: *mut c_void,
            size: usize,
            prev: *mut c_void,
            ret: *mut usize,
        ) -> i32;
        fn DeleteProcThreadAttributeList(list: *mut c_void);
        fn GetModuleHandleW(name: *const u16) -> isize;
        fn GetProcAddress(module: isize, name: *const u8) -> *mut c_void;
    }
    fn wide_nul(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }
    fn conpty_fns() -> Option<ConPtyFns> {
        static FNS: OnceLock<Option<ConPtyFns>> = OnceLock::new();
        *FNS.get_or_init(|| unsafe {
            let kernel32 = GetModuleHandleW(wide_nul("kernel32.dll").as_ptr());
            if kernel32 == 0 {
                return None;
            }
            let create = GetProcAddress(kernel32, b"CreatePseudoConsole\0".as_ptr());
            let resize = GetProcAddress(kernel32, b"ResizePseudoConsole\0".as_ptr());
            let close = GetProcAddress(kernel32, b"ClosePseudoConsole\0".as_ptr());
            if create.is_null() || resize.is_null() || close.is_null() {
                return None;
            }
            Some(ConPtyFns {
                create: std::mem::transmute::<*mut c_void, CreatePseudoConsoleFn>(create),
                resize: std::mem::transmute::<*mut c_void, ResizePseudoConsoleFn>(resize),
                close: std::mem::transmute::<*mut c_void, ClosePseudoConsoleFn>(close),
            })
        })
    }
    const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;
    const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;
    const CREATE_UNICODE_ENVIRONMENT: u32 = 0x0000_0400;
    const STARTF_USESTDHANDLES: u32 = 0x0000_0100;
    const WAIT_OBJECT_0: u32 = 0;

    pub struct PtySession {
        fns: ConPtyFns,
        hpc: isize,
        input_write: isize,
        process: isize,
        pub rx: Receiver<Vec<u8>>,
        exited: bool,
    }

    impl PtySession {
        pub fn spawn(
            profile: &ResolvedProfile,
            cwd: &Path,
            cols: usize,
            rows: usize,
        ) -> std::io::Result<Self> {
            let fns = conpty_fns().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "ConPTY needs Windows 10 1809 or newer",
                )
            })?;
            // Environment: inherit, forcing TERM/COLORTERM.
            let mut env: Vec<(String, String)> = std::env::vars_os()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.to_string_lossy().into_owned(),
                    )
                })
                .filter(|(k, _)| !k.is_empty() && !k.contains('='))
                .collect();
            env.retain(|(k, _)| {
                !k.eq_ignore_ascii_case("TERM") && !k.eq_ignore_ascii_case("COLORTERM")
            });
            env.push(("TERM".into(), "xterm-256color".into()));
            env.push(("COLORTERM".into(), "truecolor".into()));
            env.sort_by(|a, b| a.0.to_ascii_uppercase().cmp(&b.0.to_ascii_uppercase()));
            let mut env_block: Vec<u16> = Vec::new();
            for (k, v) in &env {
                env_block.extend(format!("{k}={v}").encode_utf16());
                env_block.push(0);
            }
            env_block.push(0);
            let coord = Coord {
                x: cols.clamp(1, i16::MAX as usize) as i16,
                y: rows.clamp(1, i16::MAX as usize) as i16,
            };
            let (mut input_read, mut input_write) = (0isize, 0isize);
            let (mut output_read, mut output_write) = (0isize, 0isize);
            // SAFETY: out-params are live locals; null attrs = private handles.
            unsafe {
                if CreatePipe(&mut input_read, &mut input_write, std::ptr::null(), 0) == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if CreatePipe(&mut output_read, &mut output_write, std::ptr::null(), 0) == 0 {
                    let err = std::io::Error::last_os_error();
                    CloseHandle(input_read);
                    CloseHandle(input_write);
                    return Err(err);
                }
            }
            let mut hpc: isize = 0;
            // SAFETY: pipe ends valid; pseudoconsole takes its ends.
            let hr = unsafe { (fns.create)(coord, input_read, output_write, 0, &mut hpc) };
            unsafe {
                CloseHandle(input_read);
                CloseHandle(output_write);
            }
            if hr < 0 || hpc == 0 {
                unsafe {
                    CloseHandle(input_write);
                    CloseHandle(output_read);
                }
                return Err(std::io::Error::from_raw_os_error(hr));
            }
            let mut attr_size: usize = 0;
            // SAFETY: sizing call, then init + set pseudoconsole attr.
            unsafe {
                InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut attr_size)
            };
            let mut attr_list = vec![0u8; attr_size];
            let attr_ptr = attr_list.as_mut_ptr() as *mut c_void;
            let ok = unsafe {
                InitializeProcThreadAttributeList(attr_ptr, 1, 0, &mut attr_size) != 0
                    && UpdateProcThreadAttribute(
                        attr_ptr,
                        0,
                        PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                        hpc as *mut c_void,
                        std::mem::size_of::<isize>(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    ) != 0
            };
            if !ok {
                let err = std::io::Error::last_os_error();
                unsafe {
                    DeleteProcThreadAttributeList(attr_ptr);
                    (fns.close)(hpc);
                    CloseHandle(input_write);
                    CloseHandle(output_read);
                }
                return Err(err);
            }
            let startup = StartupInfoExW {
                startup_info: StartupInfoW {
                    cb: std::mem::size_of::<StartupInfoExW>() as u32,
                    reserved: std::ptr::null_mut(),
                    desktop: std::ptr::null_mut(),
                    title: std::ptr::null_mut(),
                    x: 0,
                    y: 0,
                    x_size: 0,
                    y_size: 0,
                    x_count_chars: 0,
                    y_count_chars: 0,
                    fill_attribute: 0,
                    flags: STARTF_USESTDHANDLES,
                    show_window: 0,
                    reserved2_count: 0,
                    reserved2: std::ptr::null_mut(),
                    std_input: 0,
                    std_output: 0,
                    std_error: 0,
                },
                attribute_list: attr_ptr,
            };
            let cwd_wide = wide_nul(&cwd.to_string_lossy());
            let mut info = ProcessInformation::default();
            let mut spawned = false;
            for dir in [cwd_wide.as_ptr(), std::ptr::null()] {
                let mut cmdline = command_line_wide(&profile.program, &profile.args);
                // SAFETY: pointers live for the call; no handle inheritance.
                let ok = unsafe {
                    CreateProcessW(
                        std::ptr::null(),
                        cmdline.as_mut_ptr(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        0,
                        EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                        env_block.as_mut_ptr() as *mut c_void,
                        dir,
                        &startup,
                        &mut info,
                    )
                };
                if ok != 0 {
                    spawned = true;
                    break;
                }
            }
            // SAFETY: attribute list no longer needed either way.
            unsafe { DeleteProcThreadAttributeList(attr_ptr) };
            if !spawned {
                let err = std::io::Error::last_os_error();
                unsafe {
                    (fns.close)(hpc);
                    CloseHandle(input_write);
                    CloseHandle(output_read);
                }
                return Err(err);
            }
            unsafe { CloseHandle(info.thread) };
            let (tx, rx) = channel::<Vec<u8>>();
            std::thread::spawn(move || {
                loop {
                    let mut buf = vec![0u8; 8192];
                    let mut read: u32 = 0;
                    // SAFETY: read into a live buffer from our pipe.
                    let ok = unsafe {
                        ReadFile(
                            output_read,
                            buf.as_mut_ptr() as *mut c_void,
                            buf.len() as u32,
                            &mut read,
                            std::ptr::null_mut(),
                        )
                    };
                    if ok == 0 || read == 0 {
                        let _ = tx.send(Vec::new());
                        break;
                    }
                    buf.truncate(read as usize);
                    if tx.send(buf).is_err() {
                        break;
                    }
                }
                unsafe { CloseHandle(output_read) };
            });
            Ok(Self {
                fns,
                hpc,
                input_write,
                process: info.process,
                rx,
                exited: false,
            })
        }
        pub fn write(&self, bytes: &[u8]) {
            let mut off = 0;
            while off < bytes.len() {
                let mut written: u32 = 0;
                // SAFETY: write from a live slice to our pipe.
                let ok = unsafe {
                    WriteFile(
                        self.input_write,
                        bytes[off..].as_ptr() as *const c_void,
                        (bytes.len() - off) as u32,
                        &mut written,
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 || written == 0 {
                    break;
                }
                off += written as usize;
            }
        }
        pub fn resize(&self, cols: usize, rows: usize, _xpixel: usize, _ypixel: usize) {
            // ConPTY COORD carries cells only; pixel size is
            // still reported via XTWINOPS 14/16.
            let coord = Coord {
                x: cols.clamp(1, i16::MAX as usize) as i16,
                y: rows.clamp(1, i16::MAX as usize) as i16,
            };
            // SAFETY: hpc is our live pseudoconsole handle.
            unsafe { (self.fns.resize)(self.hpc, coord) };
        }
        pub fn poll_exited(&mut self) -> bool {
            if self.exited {
                return true;
            }
            // SAFETY: wait on our child handle, no block.
            if unsafe { WaitForSingleObject(self.process, 0) } == WAIT_OBJECT_0 {
                self.exited = true;
            }
            self.exited
        }
    }
    impl Drop for PtySession {
        fn drop(&mut self) {
            // SAFETY: terminate a running shell, close pseudoconsole
            // (reader sees EOF and closes output_read), release handles.
            unsafe {
                if WaitForSingleObject(self.process, 0) != WAIT_OBJECT_0 {
                    TerminateProcess(self.process, 1);
                }
                (self.fns.close)(self.hpc);
                CloseHandle(self.input_write);
                CloseHandle(self.process);
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod pty {
    use crate::profiles::ResolvedProfile;
    use std::path::Path;
    use std::sync::mpsc::Receiver;
    pub struct PtySession {
        pub rx: Receiver<Vec<u8>>,
    }
    impl PtySession {
        pub fn spawn(
            _profile: &ResolvedProfile,
            _cwd: &Path,
            _cols: usize,
            _rows: usize,
        ) -> std::io::Result<Self> {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                crate::i18n::t("term.needs_pty"),
            ))
        }
        pub fn write(&self, _bytes: &[u8]) {}
        pub fn resize(&self, _cols: usize, _rows: usize, _xpixel: usize, _ypixel: usize) {}
        pub fn poll_exited(&mut self) -> bool {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::resolve_current;
    use std::time::{Duration, Instant};

    #[test]
    fn missing_profile_tab_explains_itself() {
        let tab = TabSession::spawn(ProfileKind::PowerShell, None, Path::new("/"), 80, 24);
        assert!(tab.exited);
        let text = tab.grid.screen_text().join("\n");
        assert!(text.contains("not installed"), "{text}");
    }

    #[test]
    fn search_lines_cover_scrollback_and_reveal() {
        // 10x4 grid, no shell: feed numbered lines so early ones
        // land in scrollback.
        let mut tab = TabSession::spawn(ProfileKind::Bash, None, Path::new("/"), 20, 4);
        tab.grid.feed(b"\x1b[2J\x1b[H");
        for i in 0..12 {
            tab.grid.feed(format!("line-{i} crabby\r\n").as_bytes());
        }
        let lines = tab.search_lines();
        assert_eq!(lines.len(), tab.scrollback_len() + tab.rows());
        let matches = crate::search::find_matches(&lines, "crabby");
        assert!(matches.len() >= 10, "{lines:?}");
        assert_eq!(lines[matches[0].line].trim(), "line-0 crabby");
        // Revealing the oldest match scrolls it into the window.
        tab.reveal_line(matches[0].line);
        let top = tab.top_line();
        assert!(top <= matches[0].line && matches[0].line < top + tab.rows());
        assert!(tab.scroll_offset > 0);
        // Revealing a live-screen line snaps back to the bottom.
        tab.reveal_line(lines.len() - 1);
        assert_eq!(tab.scroll_offset, 0);
    }

    #[test]
    fn bracketed_paste_tracks_decset_2004() {
        let mut tab = TabSession::spawn(ProfileKind::Bash, None, Path::new("/"), 80, 24);
        assert!(!tab.bracketed_paste());
        tab.feed_output(b"\x1b[?2004h");
        assert!(tab.bracketed_paste());
        tab.feed_output(b"\x1b[?2004l");
        assert!(!tab.bracketed_paste());
        // Empty-after-sanitize paste sends nothing.
        assert_eq!(tab.paste_text("\x1b\x07"), None);
    }

    /// Real PTY round-trip on Unix CI: bash echoes a marker.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn bash_pty_round_trip() {
        let profile = resolve_current(ProfileKind::Bash).expect("bash on unix CI");
        let mut tab = TabSession::spawn(ProfileKind::Bash, Some(profile), Path::new("/"), 80, 24);
        tab.send_text("echo CRABBY_TERM_OK_$((40+2))\r");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            tab.poll(80, 24);
            if tab
                .grid
                .screen_text()
                .join("\n")
                .contains("CRABBY_TERM_OK_42")
            {
                break;
            }
            assert!(Instant::now() < deadline, "bash PTY marker never appeared");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
