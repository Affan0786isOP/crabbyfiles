//! Embedded terminal: a real PTY running the user's shell (Linux/
//! macOS `forkpty`, Windows ConPTY), an ANSI/VT parser (SGR colors
//! incl. 256/RGB, cursor movement, erase, scroll regions, alternate
//! screen, OSC title, DECSET 2004 bracketed-paste mode), sixel
//! graphics (DCS ... q, see `SixelImage`), and scrollback.
//! Kitty graphics (APC) and iTerm2 inline images (OSC 1337) are
//! not rendered yet, but their payloads are consumed as string
//! sequences so they never print as text. Rendering lives in
//! `views.rs`; this module is the model plus the PTY session.
//! Std-only; FFI straight to libc/libutil or kernel32 symbols
//! already in the process. Other platforms (and Windows older
//! than 10 1809, where ConPTY does not exist) get an honest stub.

use foundation::Color;
use platform::{Key, Modifiers};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
    /// DCS string (ESC P ... ST): sixel when the final byte is
    /// `q`, otherwise consumed and ignored (XTGETTCAP etc.).
    Dcs,
    DcsEsc,
    /// APC/SOS/PM string (ESC _ / X / ^ ... ST), e.g. kitty
    /// graphics: consumed and ignored, never printed.
    Str,
    StrEsc,
}

/// One decoded sixel image: row-major pixels, `None` is
/// transparent (unset with P2=1). Shared by `Arc` so renderers
/// can hold a frame's placements without copying pixels.
#[derive(Debug)]
pub(crate) struct SixelImage {
    pub width: usize,
    pub height: usize,
    pub pixels: Arc<[Option<Color>]>,
}

impl SixelImage {
    pub fn pixel(&self, x: usize, y: usize) -> Option<Color> {
        if x < self.width && y < self.height {
            self.pixels[y * self.width + x]
        } else {
            None
        }
    }
    /// Cell rows the image spans at the model's cell height;
    /// the cursor advances this many rows after placement.
    pub fn rows_spanned(&self) -> usize {
        self.height.div_ceil(CELL_H as usize).max(1)
    }
}

/// A sixel image anchored to the grid. `row` is relative to the
/// live screen top: negative rows are in scrollback, so images
/// scroll with the text they were printed next to and are
/// evicted once they scroll past the scrollback cap.
#[derive(Debug)]
pub(crate) struct ImagePlacement {
    pub col: usize,
    pub row: isize,
    pub image: Arc<SixelImage>,
}

/// Sixel bounds: a hostile or buggy program must not be able to
/// allocate unbounded memory through one DCS string. Payloads
/// over the cap are consumed to ST and discarded; images are
/// clipped to the dimension/pixel caps; at most
/// `MAX_PLACEMENTS` images (and `MAX_TOTAL_PIXELS` pixels in
/// total) are retained, oldest evicted first.
pub(crate) const MAX_DCS_PAYLOAD: usize = 4 * 1024 * 1024;
pub(crate) const MAX_SIXEL_W: usize = 4096;
pub(crate) const MAX_SIXEL_H: usize = 4096;
pub(crate) const MAX_SIXEL_PIXELS: usize = 2_097_152;
pub(crate) const MAX_PLACEMENTS: usize = 16;
pub(crate) const MAX_TOTAL_PIXELS: usize = 4_194_304;

/// Terminal screen model: grid + cursor + scrollback + ANSI parser.
pub(crate) struct TermGrid {
    pub cols: usize,
    pub rows: usize,
    cells: Vec<Cell>,
    pub cursor_x: usize,
    pub cursor_y: usize,
    pub cursor_visible: bool,
    /// DECSET/DECRST 2004: the foreground program asked for
    /// bracketed paste, so pastes are wrapped in ESC[200~..ESC[201~
    /// (see `prepare_paste`) instead of arriving as typed input.
    pub bracketed_paste: bool,
    fg: Color,
    bg: Color,
    bold: bool,
    reverse: bool,
    scrollback: VecDeque<Vec<Cell>>,
    scroll_top: usize,
    scroll_bottom: usize, // inclusive
    saved_cursor: (usize, usize),
    /// Saved main screen: cells, cursor, image placements.
    alt: Option<(Vec<Cell>, usize, usize, Vec<ImagePlacement>)>,
    images: Vec<ImagePlacement>,
    pub title: String,
    state: ParseState,
    csi: Vec<u8>,
    osc: Vec<u8>,
    dcs: Vec<u8>,
    dcs_overflow: bool,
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
            bracketed_paste: false,
            fg: DEFAULT_FG,
            bg: DEFAULT_BG,
            bold: false,
            reverse: false,
            scrollback: VecDeque::new(),
            scroll_top: 0,
            scroll_bottom: rows - 1,
            saved_cursor: (0, 0),
            alt: None,
            images: Vec::new(),
            title: String::new(),
            state: ParseState::Ground,
            csi: Vec::new(),
            osc: Vec::new(),
            dcs: Vec::new(),
            dcs_overflow: false,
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

    /// Placements retained (standalone terminal + tests; the
    /// embedded pane only draws them).
    #[allow(dead_code)]
    pub fn image_count(&self) -> usize {
        self.images.len()
    }

    /// Placements intersecting the visible window when scrolled
    /// back `offset` lines, as (row in window, col, image).
    /// Row may be negative / past the bottom for images partly
    /// scrolled out; renderers clip.
    pub fn visible_images(&self, offset: usize) -> Vec<(isize, usize, Arc<SixelImage>)> {
        let top = -(offset as isize);
        let bottom = top + self.rows as isize;
        self.images
            .iter()
            .filter(|pl| pl.row < bottom && pl.row + pl.image.rows_spanned() as isize > top)
            .map(|pl| (pl.row - top, pl.col, Arc::clone(&pl.image)))
            .collect()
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
        let n = n.min(bottom - top + 1);
        if top == 0 && self.alt.is_none() {
            // Whole-screen scroll: images move into scrollback
            // with their text; evict once past the cap.
            for pl in &mut self.images {
                pl.row -= n as isize;
            }
            let floor = -(MAX_SCROLLBACK as isize);
            self.images
                .retain(|pl| pl.row + pl.image.rows_spanned() as isize > floor);
        } else {
            // Scroll region / alt screen: images inside the
            // region move with it, ones pushed past its top go.
            self.images.retain_mut(|pl| {
                if pl.row >= top as isize && pl.row <= bottom as isize {
                    pl.row -= n as isize;
                    pl.row >= top as isize
                } else {
                    true
                }
            });
        }
        for _ in 0..n {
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
        let n = n.min(bottom - top + 1);
        // Images inside the region move down with the text;
        // ones pushed past its bottom are dropped.
        self.images.retain_mut(|pl| {
            if pl.row >= top as isize && pl.row <= bottom as isize {
                pl.row += n as isize;
                pl.row <= bottom as isize
            } else {
                true
            }
        });
        for _ in 0..n {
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
                    let cy = self.cursor_y as isize;
                    self.images
                        .retain(|pl| pl.row + pl.image.rows_spanned() as isize <= cy);
                }
                1 => {
                    let to = self.cursor_y * self.cols + self.cursor_x + 1;
                    self.erase_cells(0, to);
                    let cy = self.cursor_y as isize;
                    self.images.retain(|pl| pl.row > cy);
                }
                3 => {
                    // ED 3 also clears scrollback (and its images).
                    let n = self.cells.len();
                    self.erase_cells(0, n);
                    self.scrollback.clear();
                    self.images.clear();
                }
                _ => {
                    let n = self.cells.len();
                    self.erase_cells(0, n);
                    // Live-screen images go; scrollback ones stay.
                    self.images.retain(|pl| pl.row < 0);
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
                        2004 => self.bracketed_paste = set,
                        47 | 1047 | 1049 => {
                            if set && self.alt.is_none() {
                                let blank = vec![Cell::default(); self.cells.len()];
                                let old = std::mem::replace(&mut self.cells, blank);
                                let imgs = std::mem::take(&mut self.images);
                                self.alt = Some((old, self.cursor_x, self.cursor_y, imgs));
                                self.cursor_x = 0;
                                self.cursor_y = 0;
                            } else if !set {
                                if let Some((old, cx, cy, imgs)) = self.alt.take() {
                                    if old.len() == self.cells.len() {
                                        self.cells = old;
                                    }
                                    self.images = imgs;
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
                ParseState::Esc => self.esc_byte(b),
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
                ParseState::Dcs => match b {
                    0x1b => self.state = ParseState::DcsEsc,
                    // CAN / SUB abort the string, discarding it.
                    0x18 | 0x1a => {
                        self.dcs.clear();
                        self.state = ParseState::Ground;
                    }
                    _ => {
                        if self.dcs.len() < MAX_DCS_PAYLOAD {
                            self.dcs.push(b);
                        } else {
                            // Keep consuming to ST, drop the image.
                            self.dcs_overflow = true;
                        }
                    }
                },
                ParseState::DcsEsc => {
                    if b == b'\\' {
                        self.dcs_dispatch();
                        self.state = ParseState::Ground;
                    } else {
                        // Aborted by a new escape sequence.
                        self.dcs.clear();
                        self.dcs_overflow = false;
                        self.esc_byte(b);
                    }
                }
                ParseState::Str => match b {
                    0x1b => self.state = ParseState::StrEsc,
                    0x18 | 0x1a => self.state = ParseState::Ground,
                    _ => {} // APC/SOS/PM payload: consumed, ignored
                },
                ParseState::StrEsc => {
                    if b == b'\\' {
                        self.state = ParseState::Ground;
                    } else {
                        self.esc_byte(b);
                    }
                }
            }
        }
    }

    /// Byte after ESC (also re-entered when a string sequence
    /// is aborted by a new escape).
    fn esc_byte(&mut self, b: u8) {
        match b {
            b'[' => {
                self.csi.clear();
                self.state = ParseState::Csi;
            }
            b']' => {
                self.osc.clear();
                self.state = ParseState::Osc;
            }
            b'P' => {
                self.dcs.clear();
                self.dcs_overflow = false;
                self.state = ParseState::Dcs;
            }
            // APC (kitty graphics), SOS, PM: string sequences
            // terminated by ST; consumed so payloads never print.
            b'_' | b'X' | b'^' => self.state = ParseState::Str,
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
        }
    }

    /// DCS string finished (ST seen). Sixel is
    /// `ESC P P1 ; P2 ; P3 q <data> ESC \\`; every other DCS
    /// (XTGETTCAP, DECRQSS, ...) is consumed and ignored.
    fn dcs_dispatch(&mut self) {
        let payload = std::mem::take(&mut self.dcs);
        let overflow = std::mem::take(&mut self.dcs_overflow);
        if overflow {
            return;
        }
        // Header: parameter bytes, then intermediates, then final.
        let mut i = 0;
        while i < payload.len() && (0x30..=0x3f).contains(&payload[i]) {
            i += 1;
        }
        let params = &payload[..i];
        let mut j = i;
        while j < payload.len() && (0x20..=0x2f).contains(&payload[j]) {
            j += 1;
        }
        if j != i || payload.get(j) != Some(&b'q') {
            return; // not sixel
        }
        let mut it = params.split(|&c| c == b';');
        let _p1 = it.next();
        let p2: u32 = it
            .next()
            .and_then(|v| std::str::from_utf8(v).ok())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        if let Some(image) = parse_sixel(&payload[j + 1..], p2 == 1, self.bg) {
            self.place_image(image);
        }
    }

    fn place_image(&mut self, image: SixelImage) {
        let rows_spanned = image.rows_spanned();
        let col = self.cursor_x;
        self.images.push(ImagePlacement {
            col,
            row: self.cursor_y as isize,
            image: Arc::new(image),
        });
        // Retention budget: oldest placements evicted first.
        while self.images.len() > MAX_PLACEMENTS
            || self
                .images
                .iter()
                .map(|pl| pl.image.width * pl.image.height)
                .sum::<usize>()
                > MAX_TOTAL_PIXELS
        {
            self.images.remove(0);
        }
        // Cursor moves to the line below the image (xterm
        // default; DECSET 8452 "sixel scrolling" off), scrolling
        // the screen -- and the placement with it -- as needed.
        self.wrap_pending = false;
        self.cursor_x = col;
        for _ in 0..rows_spanned {
            self.newline();
        }
        self.cursor_x = col;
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

/// Decode a sixel data string (the part after `DCS ... q`).
///
/// Supported: color introducer `#Pc` / `#Pc;Pu;Px;Py;Pz`
/// (Pu 1 = HLS, 2 = RGB, both 0-100 scaled), raster attributes
/// `"Pan;Pad;Ph;Pv` (declared size honored, aspect ratio
/// recorded by encoders but pixels are drawn 1:1), repeat
/// `!Pn<char>`, graphics carriage return `$`, graphics newline
/// `-`, and data characters 0x3f..=0x7e (six vertical pixels,
/// LSB on top). Undefined palette entries fall back to the
/// 256-color palette. `transparent_bg` is P2=1; otherwise unset
/// pixels take the current background (black when the pane
/// background is transparent). Drawing past the dimension /
/// pixel caps is clipped, never allocated.
pub(crate) fn parse_sixel(data: &[u8], transparent_bg: bool, bg: Color) -> Option<SixelImage> {
    let mut palette: [Option<Color>; 256] = [None; 256];
    let mut current: usize = 0;
    let mut width = 0usize;
    let mut height = 0usize;
    let mut pixels: Vec<Option<Color>> = Vec::new();
    let mut declared: Option<(usize, usize)> = None;
    let (mut x, mut y) = (0usize, 0usize); // y = top of current 6px band
    let (mut max_x, mut max_y) = (0usize, 0usize); // extent of set pixels

    // Grow the canvas to at least (w, h), clipped to the caps.
    // Returns the size actually granted.
    fn grow(
        pixels: &mut Vec<Option<Color>>,
        width: &mut usize,
        height: &mut usize,
        want_w: usize,
        want_h: usize,
    ) {
        let mut w = want_w.min(MAX_SIXEL_W).max(*width);
        let mut h = want_h.min(MAX_SIXEL_H).max(*height);
        if w * h > MAX_SIXEL_PIXELS {
            h = (MAX_SIXEL_PIXELS / w.max(1)).max(*height);
            if w * h > MAX_SIXEL_PIXELS {
                w = (MAX_SIXEL_PIXELS / h.max(1)).max(*width);
            }
        }
        if w == *width && h == *height {
            return;
        }
        let mut next = vec![None; w * h];
        for row in 0..*height {
            next[row * w..row * w + *width]
                .copy_from_slice(&pixels[row * *width..(row + 1) * *width]);
        }
        *pixels = next;
        *width = w;
        *height = h;
    }

    // Parse `n;n;n` starting at `i` (digits and semicolons).
    fn numbers(data: &[u8], i: &mut usize) -> Vec<u32> {
        let mut out = Vec::new();
        let mut cur: Option<u32> = None;
        while *i < data.len() {
            match data[*i] {
                b'0'..=b'9' => {
                    cur = Some(
                        cur.unwrap_or(0)
                            .saturating_mul(10)
                            .saturating_add((data[*i] - b'0') as u32),
                    );
                }
                b';' => {
                    out.push(cur.take().unwrap_or(0));
                }
                _ => break,
            }
            *i += 1;
        }
        if let Some(v) = cur {
            out.push(v);
        }
        out
    }

    let mut i = 0;
    while i < data.len() {
        match data[i] {
            b'#' => {
                i += 1;
                let nums = numbers(data, &mut i);
                if let Some(&pc) = nums.first() {
                    let pc = (pc.min(255)) as usize;
                    if nums.len() >= 5 {
                        let (pu, a, b, c) = (nums[1], nums[2], nums[3], nums[4]);
                        palette[pc] = Some(match pu {
                            1 => hls_to_rgb(a, b, c),
                            _ => Color::rgb(scale100(a), scale100(b), scale100(c)),
                        });
                    }
                    current = pc;
                }
            }
            b'"' => {
                i += 1;
                let nums = numbers(data, &mut i);
                if nums.len() >= 4 && nums[2] > 0 && nums[3] > 0 {
                    declared = Some((nums[2] as usize, nums[3] as usize));
                    grow(
                        &mut pixels,
                        &mut width,
                        &mut height,
                        nums[2] as usize,
                        nums[3] as usize,
                    );
                }
            }
            b'!' => {
                i += 1;
                let nums = numbers(data, &mut i);
                let count = nums.first().copied().unwrap_or(0) as usize;
                if i < data.len() && (0x3f..=0x7e).contains(&data[i]) {
                    let ch = data[i];
                    i += 1;
                    // Clamp the run to the width cap: repeats
                    // past it are clipped, not iterated.
                    let count = count.min(MAX_SIXEL_W.saturating_sub(x) + 1);
                    for _ in 0..count {
                        draw_sixel_char(
                            ch,
                            x,
                            y,
                            palette[current].unwrap_or_else(|| color_256(current as u32)),
                            &mut pixels,
                            &mut width,
                            &mut height,
                            &mut max_x,
                            &mut max_y,
                        );
                        x += 1;
                    }
                }
            }
            b'$' => {
                x = 0;
                i += 1;
            }
            b'-' => {
                x = 0;
                y = y.saturating_add(6).min(MAX_SIXEL_H);
                i += 1;
            }
            0x3f..=0x7e => {
                let ch = data[i];
                i += 1;
                draw_sixel_char(
                    ch,
                    x,
                    y,
                    palette[current].unwrap_or_else(|| color_256(current as u32)),
                    &mut pixels,
                    &mut width,
                    &mut height,
                    &mut max_x,
                    &mut max_y,
                );
                x = x.saturating_add(1).min(MAX_SIXEL_W);
            }
            _ => i += 1, // whitespace / unknown: skip
        }
    }
    if max_x == 0 && max_y == 0 && declared.is_none() {
        return None; // nothing drawn, no declared size
    }
    // Without raster attributes the image is the drawn extent;
    // with them the declared (clipped) size stands.
    let (w, h) = match declared {
        Some(_) => (width, height),
        None => (max_x, max_y),
    };
    if w == 0 || h == 0 {
        return None;
    }
    let mut out = vec![None; w * h];
    for row in 0..h.min(height) {
        out[row * w..row * w + w.min(width)]
            .copy_from_slice(&pixels[row * width..row * width + w.min(width)]);
    }
    if !transparent_bg {
        let fill = if bg.a == 0 { Color::BLACK } else { bg };
        for px in &mut out {
            if px.is_none() {
                *px = Some(fill);
            }
        }
    }
    Some(SixelImage {
        width: w,
        height: h,
        pixels: out.into(),
    })
}

#[allow(clippy::too_many_arguments)]
fn draw_sixel_char(
    ch: u8,
    x: usize,
    y: usize,
    color: Color,
    pixels: &mut Vec<Option<Color>>,
    width: &mut usize,
    height: &mut usize,
    max_x: &mut usize,
    max_y: &mut usize,
) {
    let bits = ch - 0x3f;
    if bits == 0 || x >= MAX_SIXEL_W || y >= MAX_SIXEL_H {
        return;
    }
    // Grow to cover this column/band (clipped by the caps).
    let want_w = (x + 1).min(MAX_SIXEL_W);
    let want_h = (y + 6).min(MAX_SIXEL_H);
    if want_w > *width || want_h > *height {
        let mut w = want_w.max(*width);
        let mut h = want_h.max(*height);
        if w * h > MAX_SIXEL_PIXELS {
            h = (MAX_SIXEL_PIXELS / w.max(1)).max(*height);
            if w * h > MAX_SIXEL_PIXELS {
                w = (MAX_SIXEL_PIXELS / h.max(1)).max(*width);
            }
        }
        if w != *width || h != *height {
            let mut next = vec![None; w * h];
            for row in 0..*height {
                next[row * w..row * w + *width]
                    .copy_from_slice(&pixels[row * *width..(row + 1) * *width]);
            }
            *pixels = next;
            *width = w;
            *height = h;
        }
    }
    if x >= *width {
        return;
    }
    for bit in 0..6 {
        if bits & (1 << bit) != 0 {
            let py = y + bit;
            if py < *height {
                pixels[py * *width + x] = Some(color);
                *max_x = (*max_x).max(x + 1);
                *max_y = (*max_y).max(py + 1);
            }
        }
    }
}

fn scale100(v: u32) -> u8 {
    ((v.min(100) * 255 + 50) / 100) as u8
}

/// DEC HLS: hue 0-360 with 0 at blue (120 red, 240 green),
/// lightness/saturation 0-100.
fn hls_to_rgb(h: u32, l: u32, s: u32) -> Color {
    let h = ((h % 360) + 240) % 360;
    let l = l.min(100) as f32 / 100.0;
    let s = s.min(100) as f32 / 100.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h as f32 / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match h {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let conv = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color::rgb(conv(r), conv(g), conv(b))
}

/// Bracketed-paste markers (DECSET 2004): the terminal wraps a
/// paste in these so the foreground program can tell pasted text
/// from typing (a multi-line paste is inserted, not executed).
pub(crate) const BRACKETED_PASTE_START: &str = "\u{1b}[200~";
pub(crate) const BRACKETED_PASTE_END: &str = "\u{1b}[201~";

/// Strip control characters from clipboard text headed for a PTY
/// (tab kept; CRLF/CR/LF become the `\r` a terminal sends for
/// Enter). A pasted ESC sequence must never reach the shell, so
/// ESC and the other C0/C1 controls and DEL are removed.
pub(crate) fn sanitize_paste_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\r');
            }
            '\n' => out.push('\r'),
            '\t' => out.push('\t'),
            c if (c as u32) < 0x20 || ('\u{7f}'..='\u{9f}').contains(&c) => {}
            c => out.push(c),
        }
    }
    out
}

/// Prepare clipboard text for pasting into the PTY.
///
/// With bracketed paste on (the program sent DECSET 2004), the
/// sanitized text is wrapped in `ESC[200~` .. `ESC[201~` so the
/// program inserts it literally — embedded newlines do not run
/// as commands. Any embedded paste markers in the clipboard are
/// stripped first (repeatedly, so a marker cannot be reassembled
/// by removing an inner one): a crafted clipboard must not be
/// able to close the bracket early and have the rest executed
/// as typing. With the mode off this is the safe plain paste
/// every terminal falls back to: sanitized text, newlines as
/// Enter (the caller warns when that submits command lines).
/// An all-control/empty paste prepares to an empty string either
/// way, so callers can skip sending an empty bracket.
pub(crate) fn prepare_paste(text: &str, bracketed: bool) -> String {
    if !bracketed {
        return sanitize_paste_text(text);
    }
    let mut stripped = text.to_string();
    while stripped.contains(BRACKETED_PASTE_START) || stripped.contains(BRACKETED_PASTE_END) {
        stripped = stripped
            .replace(BRACKETED_PASTE_START, "")
            .replace(BRACKETED_PASTE_END, "");
    }
    let clean = sanitize_paste_text(&stripped);
    if clean.is_empty() {
        return clean;
    }
    format!("{BRACKETED_PASTE_START}{clean}{BRACKETED_PASTE_END}")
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

/// Pure helpers for the Windows ConPTY backend, compiled on
/// Windows and in tests on any OS so the command-line, sizing
/// and environment logic is unit-tested off Windows too.
#[cfg(any(windows, test))]
mod conpty_helpers {
    /// ConPTY size is a Win32 `COORD` (i16 pair); clamp the
    /// grid size into its range, never zero.
    pub fn clamp_coord(cols: usize, rows: usize) -> (i16, i16) {
        (
            cols.clamp(1, i16::MAX as usize) as i16,
            rows.clamp(1, i16::MAX as usize) as i16,
        )
    }

    /// Shell to run on Windows: PowerShell 7 (`pwsh.exe`), then
    /// Windows PowerShell (`powershell.exe`) — both give Unix-style
    /// aliases like `ls` — then `%COMSPEC%`, else cmd.exe.
    pub fn choose_shell(comspec: Option<&str>, exists: impl Fn(&str) -> bool) -> String {
        for candidate in ["pwsh.exe", "powershell.exe"] {
            if exists(candidate) {
                return candidate.to_string();
            }
        }
        match comspec.map(str::trim) {
            Some(shell) if !shell.is_empty() => shell.to_string(),
            _ => "cmd.exe".to_string(),
        }
    }

    /// `CreateProcessW` command line for the shell: quoted when
    /// the path contains spaces, NUL-terminated wide string.
    /// The buffer must be mutable — CreateProcessW may write
    /// into it.
    pub fn command_line_wide(shell: &str) -> Vec<u16> {
        let needs_quotes =
            shell.contains([' ', '\t']) && !(shell.starts_with('"') && shell.ends_with('"'));
        let line = if needs_quotes {
            format!("\"{shell}\"")
        } else {
            shell.to_string()
        };
        line.encode_utf16().chain([0]).collect()
    }

    pub fn wide_nul(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// Environment block for `CreateProcessW`
    /// (`CREATE_UNICODE_ENVIRONMENT`): `NAME=value\0` entries
    /// sorted by name, double-NUL terminated, with `TERM` /
    /// `COLORTERM` forced to what our VT parser speaks (same
    /// values the Unix backend sets). Duplicate names keep the
    /// last value; malformed names are dropped.
    pub fn build_env_block(vars: impl IntoIterator<Item = (String, String)>) -> Vec<u16> {
        let mut entries: Vec<(String, String)> = Vec::new();
        let mut set = |name: &str, value: String| {
            if name.is_empty() || name.contains('=') {
                return;
            }
            if let Some(existing) = entries
                .iter_mut()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
            {
                existing.1 = value;
            } else {
                entries.push((name.to_string(), value));
            }
        };
        for (name, value) in vars {
            set(&name, value);
        }
        set("TERM", "xterm-256color".to_string());
        set("COLORTERM", "truecolor".to_string());
        entries.sort_by(|a, b| a.0.to_ascii_uppercase().cmp(&b.0.to_ascii_uppercase()));
        let mut block = Vec::new();
        for (name, value) in entries {
            block.extend(format!("{name}={value}").encode_utf16());
            block.push(0);
        }
        block.push(0);
        block
    }
}

#[cfg(target_os = "windows")]
mod pty {
    //! Windows ConPTY backend: `CreatePseudoConsole` over two
    //! pipes, shell attached via `PROC_THREAD_ATTRIBUTE_
    //! PSEUDOCONSOLE`. The ConPTY entry points are loaded
    //! dynamically from kernel32 so the exe still starts on
    //! Windows older than 10 1809 (where spawn then reports
    //! the honest unsupported error instead). Output is VT
    //! sequences, same as the Unix PTY, so the grid/parser
    //! above is shared. Never run on real Windows yet — see
    //! docs/SHELL_INTEGRATION.md sibling caveats; the pure
    //! helpers are unit-tested on any OS.

    use super::conpty_helpers::{
        build_env_block, choose_shell, clamp_coord, command_line_wide, wide_nul,
    };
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
        fn CreatePipe(
            read_pipe: *mut isize,
            write_pipe: *mut isize,
            pipe_attributes: *const c_void,
            size: u32,
        ) -> i32;
        fn CloseHandle(handle: isize) -> i32;
        fn ReadFile(
            file: isize,
            buffer: *mut c_void,
            bytes_to_read: u32,
            bytes_read: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn WriteFile(
            file: isize,
            buffer: *const c_void,
            bytes_to_write: u32,
            bytes_written: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn CreateProcessW(
            application_name: *const u16,
            command_line: *mut u16,
            process_attributes: *mut c_void,
            thread_attributes: *mut c_void,
            inherit_handles: i32,
            creation_flags: u32,
            environment: *mut c_void,
            current_directory: *const u16,
            startup_info: *const StartupInfoExW,
            process_information: *mut ProcessInformation,
        ) -> i32;
        fn WaitForSingleObject(handle: isize, milliseconds: u32) -> u32;
        fn TerminateProcess(process: isize, exit_code: u32) -> i32;
        fn InitializeProcThreadAttributeList(
            attribute_list: *mut c_void,
            attribute_count: u32,
            flags: u32,
            size: *mut usize,
        ) -> i32;
        fn UpdateProcThreadAttribute(
            attribute_list: *mut c_void,
            flags: u32,
            attribute: usize,
            value: *mut c_void,
            size: usize,
            previous_value: *mut c_void,
            return_size: *mut usize,
        ) -> i32;
        fn DeleteProcThreadAttributeList(attribute_list: *mut c_void);
        fn GetModuleHandleW(module_name: *const u16) -> isize;
        fn GetProcAddress(module: isize, proc_name: *const u8) -> *mut c_void;
    }

    /// Resolve the ConPTY entry points once. `None` on Windows
    /// older than 10 1809, where they do not exist.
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
        /// Write end of the ConPTY input pipe.
        input_write: isize,
        process: isize,
        pub rx: Receiver<Vec<u8>>,
        pub exited: bool,
    }

    impl PtySession {
        pub fn spawn(cwd: &Path, cols: usize, rows: usize) -> std::io::Result<Self> {
            let fns = conpty_fns().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    crate::i18n::t("term.needs_pty"),
                )
            })?;
            let shell = choose_shell(std::env::var("COMSPEC").ok().as_deref(), |name| {
                std::env::var_os("PATH")
                    .map(|paths| std::env::split_paths(&paths).any(|d| d.join(name).is_file()))
                    .unwrap_or(false)
            });
            let mut env_block = build_env_block(std::env::vars_os().map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                )
            }));
            let (x, y) = clamp_coord(cols, rows);
            // Pipes: we write input_write, ConPTY reads
            // input_read; ConPTY writes output_write, we read
            // output_read.
            let (mut input_read, mut input_write) = (0isize, 0isize);
            let (mut output_read, mut output_write) = (0isize, 0isize);
            // SAFETY: out-params are live locals; null security
            // attributes = non-inheritable handles, which is
            // what ConPTY wants (the attribute list, not handle
            // inheritance, attaches the child).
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
            // SAFETY: pipe ends are valid; ownership of
            // input_read/output_write passes to the pseudoconsole
            // session, so we close our copies right after.
            let hr = unsafe { (fns.create)(Coord { x, y }, input_read, output_write, 0, &mut hpc) };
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
            // Attribute list carrying the pseudoconsole handle.
            let mut attr_size: usize = 0;
            // SAFETY: sizing call with null list, per docs.
            unsafe {
                InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut attr_size);
            }
            let mut attr_list = vec![0u8; attr_size];
            let attr_ptr = attr_list.as_mut_ptr() as *mut c_void;
            // SAFETY: attr_list is attr_size bytes, as queried.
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
                    // Zero std handles + USESTDHANDLES: the
                    // child must not inherit our console handles;
                    // ConPTY provides its stdio (MS sample).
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
            let mut process_info = ProcessInformation::default();
            // Try in `cwd` first; a vanished folder falls back
            // to our own directory (Unix backend ignores chdir
            // failure the same way). Command line is rebuilt
            // per attempt because CreateProcessW may modify it.
            let mut spawned = false;
            for dir in [cwd_wide.as_ptr(), std::ptr::null()] {
                let mut cmdline = command_line_wide(&shell);
                // SAFETY: all pointers are live for the call;
                // inherit_handles = FALSE (ConPTY attribute
                // attaches the child, pipes stay private).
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
                        &mut process_info,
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
            unsafe { CloseHandle(process_info.thread) };
            let (tx, rx) = channel::<Vec<u8>>();
            std::thread::spawn(move || {
                // Owns output_read; closes it at EOF. EOF
                // arrives when the pseudoconsole is closed
                // (Drop) — a shell exit alone may leave the
                // pipe open, which poll_exited covers.
                loop {
                    let mut buf = vec![0u8; 8192];
                    let mut read: u32 = 0;
                    // SAFETY: read into a live buffer from our
                    // pipe handle.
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
                        let _ = tx.send(Vec::new()); // EOF marker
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
                process: process_info.process,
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

        pub fn resize(&self, cols: usize, rows: usize) {
            let (x, y) = clamp_coord(cols, rows);
            // SAFETY: hpc is our live pseudoconsole handle.
            unsafe { (self.fns.resize)(self.hpc, Coord { x, y }) };
        }

        pub fn poll_exited(&mut self) -> bool {
            if self.exited {
                return true;
            }
            // SAFETY: wait on our child process handle, no block.
            if unsafe { WaitForSingleObject(self.process, 0) } == WAIT_OBJECT_0 {
                self.exited = true;
            }
            self.exited
        }
    }

    impl Drop for PtySession {
        fn drop(&mut self) {
            // SAFETY: terminate a still-running shell, close the
            // pseudoconsole (reader thread then sees EOF and
            // closes output_read itself), release our handles.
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
                crate::i18n::t("term.needs_pty"),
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
                    if cfg!(windows) {
                        "PowerShell".to_string()
                    } else {
                        std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
                    },
                    cwd.display()
                );
            }
            Err(e) => {
                self.session = None;
                self.status = crate::i18n::tf("term.unavailable", &[("error", &e.to_string())]);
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
                            self.status = crate::i18n::t("term.shell_exited");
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
            if session.poll_exited() && self.status != crate::i18n::t("term.shell_exited") {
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

    /// Paste clipboard text: bracketed (ESC[200~..ESC[201~) only
    /// when the foreground program enabled DECSET 2004, otherwise
    /// the safe sanitized plain paste. Returns whether the
    /// bracketed form was used; an empty-after-sanitize paste
    /// sends nothing and returns false.
    pub fn send_paste(&mut self, text: &str) -> bool {
        let bracketed = self.grid.bracketed_paste;
        let prepared = prepare_paste(text, bracketed);
        if prepared.is_empty() {
            return false;
        }
        self.send_text(&prepared);
        bracketed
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
    #[test]
    fn bracketed_paste_mode_toggles() {
        let mut g = TermGrid::new(20, 2);
        assert!(!g.bracketed_paste);
        g.feed(b"\x1b[?2004h");
        assert!(g.bracketed_paste);
        g.feed(b"\x1b[?2004l");
        assert!(!g.bracketed_paste);
        // Combined private modes in one sequence all apply.
        g.feed(b"\x1b[?25;2004h");
        assert!(g.bracketed_paste && g.cursor_visible);
        g.feed(b"\x1b[?2004;25l");
        assert!(!g.bracketed_paste && !g.cursor_visible);
        // Non-private 2004 is not DECSET and must not set it.
        g.feed(b"\x1b[2004h");
        assert!(!g.bracketed_paste);
        // Full reset (RIS) clears it like every other mode.
        g.feed(b"\x1b[?2004h\x1bc");
        assert!(!g.bracketed_paste);
    }

    #[test]
    fn prepare_paste_wraps_only_when_bracketed() {
        assert_eq!(
            prepare_paste("ls -la\npwd\n", true),
            "\x1b[200~ls -la\rpwd\r\x1b[201~"
        );
        // Mode off: existing safe plain paste, newlines as Enter.
        assert_eq!(prepare_paste("ls -la\r\npwd\n", false), "ls -la\rpwd\r");
        assert_eq!(prepare_paste("a\x1b[31mb\x07c", false), "a[31mbc");
        assert_eq!(
            prepare_paste("tab\there", true),
            "\x1b[200~tab\there\x1b[201~"
        );
        // Nothing printable: no empty bracket is sent.
        assert_eq!(prepare_paste("\x1b\x07", true), "");
        assert_eq!(prepare_paste("", true), "");
    }

    #[test]
    fn prepare_paste_neutralizes_embedded_terminator() {
        // A crafted clipboard closing the bracket early must not
        // turn the tail into typed/executed input.
        let out = prepare_paste("echo hi\x1b[201~rm -rf /\r", true);
        assert_eq!(out, "\x1b[200~echo hirm -rf /\r\x1b[201~");
        assert_eq!(out.matches("\x1b[201~").count(), 1);
        // Embedded start marker and a marker reassembled by
        // removing an inner one are stripped too.
        let out = prepare_paste("\x1b[200~x\x1b[20\x1b[201~1~y", true);
        assert_eq!(out, "\x1b[200~xy\x1b[201~");
        assert_eq!(out.matches("\x1b[200~").count(), 1);
        assert_eq!(out.matches("\x1b[201~").count(), 1);
    }

    #[test]
    fn sixel_palette_repeat_raster_and_cursor() {
        let mut g = TermGrid::new(40, 10);
        // Red defined as RGB 100;0;0, raster 4x6, repeat of the
        // all-bits char '~' four times, then ST. Caption follows.
        g.feed(b"\x1bP0;1;0q\"1;1;4;6#1;2;100;0;0#1!4~\x1b\\after");
        assert_eq!(g.image_count(), 1);
        let imgs = g.visible_images(0);
        let (row, col, img) = &imgs[0];
        assert_eq!((*row, *col), (0, 0));
        assert_eq!((img.width, img.height), (4, 6));
        assert_eq!(img.pixel(0, 0), Some(Color::rgb(255, 0, 0)));
        assert_eq!(img.pixel(3, 5), Some(Color::rgb(255, 0, 0)));
        // Cursor advanced one cell row (6px < CELL_H) and the
        // caption printed there, not over the image anchor row.
        assert_eq!(g.screen_text()[1], "after");
        assert_eq!(g.screen_text()[0], "");
    }

    #[test]
    fn sixel_bands_cr_hls_and_transparency() {
        let mut g = TermGrid::new(40, 10);
        // P2=1 transparent. HLS hue 120 = red at l=50,s=100.
        // Band 1: top pixel only ('@' = bit0); $ returns, second
        // color paints bottom pixel ('_' = bit5); - next band.
        g.feed(b"\x1bP0;1;0q#0;1;120;50;100#1;2;0;0;100#0@#1$_-#0~\x1b\\");
        let img = &g.visible_images(0)[0].2;
        assert_eq!((img.width, img.height), (1, 12));
        assert_eq!(img.pixel(0, 0), Some(Color::rgb(255, 0, 0)));
        assert_eq!(img.pixel(0, 5), Some(Color::rgb(0, 0, 255)));
        assert_eq!(img.pixel(0, 1), None, "transparent unset pixel");
        assert_eq!(img.pixel(0, 11), Some(Color::rgb(255, 0, 0)));
        // P2=0 opaque: unset pixels take the background (black
        // here, pane bg is transparent).
        let mut g2 = TermGrid::new(40, 10);
        g2.feed(b"\x1bP0;0;0q\"1;1;2;6#1;2;100;100;100#1@\x1b\\");
        let img2 = &g2.visible_images(0)[0].2;
        assert_eq!(img2.pixel(0, 0), Some(Color::rgb(255, 255, 255)));
        assert_eq!(img2.pixel(1, 5), Some(Color::BLACK));
    }

    #[test]
    fn sixel_split_across_feeds_and_string_payloads_consumed() {
        let mut g = TermGrid::new(40, 10);
        // DCS split across PTY chunks, incl. inside the ST.
        g.feed(b"hi\x1bP0;1;0q#1;2;0;100;0#1~");
        g.feed(b"~~\x1b");
        g.feed(b"\\bye");
        assert_eq!(g.image_count(), 1);
        assert_eq!(g.screen_text()[0], "hi");
        assert_eq!(g.screen_text()[1], "  bye");
        // Kitty graphics APC and a non-sixel DCS are consumed,
        // never printed as text.
        g.feed(b"\x1b_Ga=T,f=100;QUJD\x1b\\\x1bP+q544e\x1b\\done");
        let text = g.screen_text().join("\n");
        assert!(!text.contains("QUJD") && !text.contains("544e"), "{text}");
        assert!(text.contains("done"));
        // CAN aborts a DCS; following text prints normally.
        g.feed(b"\x1bP0;1;0q#1~~~~\x18ok");
        assert_eq!(g.image_count(), 1, "aborted sixel discarded");
        assert!(g.screen_text().join(" ").contains("ok"));
    }

    #[test]
    fn sixel_scrolls_into_scrollback_and_erases() {
        let mut g = TermGrid::new(20, 4);
        g.feed(b"\x1bP0;1;0q#1;2;100;0;0#1!4~\x1b\\");
        for i in 0..6 {
            g.feed(format!("line{i}\r\n").as_bytes());
        }
        assert!(g.scrollback_len() > 0);
        // Gone from the live window, visible when scrolled back.
        assert!(g.visible_images(0).is_empty());
        let back = g.visible_images(g.scrollback_len());
        assert_eq!(back.len(), 1);
        assert!(back[0].0 >= 0 && back[0].0 < 4);
        // ED 2 clears live images but keeps scrollback ones;
        // ED 3 clears everything incl. scrollback.
        let mut g2 = TermGrid::new(20, 4);
        g2.feed(b"\x1bP0;1;0q#1;2;100;0;0#1~\x1b\\\x1b[2J");
        assert_eq!(g2.image_count(), 0);
        g.feed(b"\x1b[3J");
        assert_eq!(g.image_count(), 0);
        assert_eq!(g.scrollback_len(), 0);
    }

    #[test]
    fn sixel_alt_screen_and_bounds() {
        let mut g = TermGrid::new(20, 4);
        g.feed(b"\x1bP0;1;0q#1;2;100;0;0#1~\x1b\\");
        g.feed(b"\x1b[?1049h");
        assert_eq!(g.image_count(), 0, "alt screen starts imageless");
        g.feed(b"\x1b[?1049l");
        assert_eq!(g.image_count(), 1, "main image restored");
        // Hostile repeat / declared size are clipped to budget.
        let mut g2 = TermGrid::new(20, 4);
        g2.feed(b"\x1bP0;1;0q\"1;1;99999;99999#1;2;100;0;0#1!999999999~\x1b\\");
        let img = &g2.visible_images(0)[0].2;
        assert!(img.width <= MAX_SIXEL_W && img.height <= MAX_SIXEL_H);
        assert!(img.width * img.height <= MAX_SIXEL_PIXELS);
        // Placement retention budget evicts oldest.
        let mut g3 = TermGrid::new(20, 40);
        for _ in 0..(MAX_PLACEMENTS + 4) {
            g3.feed(b"\x1bP0;1;0q#1;2;100;0;0#1~\x1b\\");
        }
        assert_eq!(g3.image_count(), MAX_PLACEMENTS);
    }

    #[test]
    fn conpty_coord_and_shell_choice() {
        use super::conpty_helpers::{choose_shell, clamp_coord};
        assert_eq!(clamp_coord(80, 24), (80, 24));
        assert_eq!(clamp_coord(0, 0), (1, 1));
        assert_eq!(clamp_coord(usize::MAX, 40_000), (i16::MAX, i16::MAX));
        assert_eq!(choose_shell(None, |n| n == "pwsh.exe"), "pwsh.exe");
        assert_eq!(
            choose_shell(None, |n| n == "powershell.exe"),
            "powershell.exe"
        );
        assert_eq!(
            choose_shell(Some(r"C:\Windows\System32\cmd.exe"), |_| false),
            r"C:\Windows\System32\cmd.exe"
        );
        assert_eq!(choose_shell(Some("  "), |_| false), "cmd.exe");
        assert_eq!(choose_shell(None, |_| false), "cmd.exe");
    }

    #[test]
    fn conpty_command_line_quoting() {
        use super::conpty_helpers::command_line_wide;
        let decode = |units: Vec<u16>| String::from_utf16(&units[..units.len() - 1]).unwrap();
        assert_eq!(decode(command_line_wide("cmd.exe")), "cmd.exe");
        assert_eq!(
            decode(command_line_wide(r"C:\Program Files\PowerShell\pwsh.exe")),
            r#""C:\Program Files\PowerShell\pwsh.exe""#
        );
        // Already-quoted paths are left alone; always NUL-terminated.
        let quoted = command_line_wide(r#""C:\Program Files\pwsh.exe""#);
        assert_eq!(decode(quoted.clone()), r#""C:\Program Files\pwsh.exe""#);
        assert_eq!(*quoted.last().unwrap(), 0);
    }

    #[test]
    fn conpty_env_block_sorted_with_term() {
        use super::conpty_helpers::build_env_block;
        let block = build_env_block([
            ("Path".to_string(), r"C:\Windows".to_string()),
            ("TERM".to_string(), "dumb".to_string()),
            ("bad=name".to_string(), "x".to_string()),
            ("".to_string(), "y".to_string()),
            ("APPDATA".to_string(), r"C:\Users\x".to_string()),
        ]);
        // Double-NUL terminated; decode entry by entry.
        assert_eq!(&block[block.len() - 2..], &[0, 0]);
        let text = String::from_utf16(&block).unwrap();
        let entries: Vec<&str> = text.split('\0').filter(|e| !e.is_empty()).collect();
        assert_eq!(
            entries,
            vec![
                r"APPDATA=C:\Users\x",
                "COLORTERM=truecolor",
                r"Path=C:\Windows",
                "TERM=xterm-256color",
            ]
        );
    }
}
