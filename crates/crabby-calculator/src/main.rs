//! Crabby Calculator — standard / scientific / units /
//! programmer calculator on the Crabby UI engine (own
//! platform/render/text/theme crates, no frameworks, no new
//! dependencies, no emojis: icons are drawn vector shapes).
//!
//!   crabby-calculator [--theme light|dark|glass] [--demo]
//!   crabby-calculator --render out.png   (headless screenshot)
//! Env equivalents: CRABBY_CALCULATOR_THEME / _RENDER.
//!
//! Keyboard: digits and operators type into the expression,
//! Enter evaluates, Backspace deletes a token, Esc clears,
//! Ctrl+C copies the result, Ctrl+V pastes an expression.

use crabby_suite_ui::chrome;

use std::path::PathBuf;
use std::time::Duration;

use chrome::{Btn, Hits, Pal, Text, CRAB, STATUS_H, TITLE_H};
use crabby_calculator::convert::{convert, Base, BitOp, WordSize, CATEGORIES};
use crabby_calculator::engine::format_number;
use crabby_calculator::{encode_png_argb, Calculator, Key};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key as PKey, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::ThemeKind;

const TABS: [&str; 4] = ["Standard", "Scientific", "Units", "Programmer"];

struct App {
    kind: ThemeKind,
    calc: Calculator,
    tab: usize,
    hover: Point,
    hits: Hits,
    status: String,
    demo: bool,
    pending_copy: Option<String>,
    want_paste: bool,
    // Units tab
    unit_cat: usize,
    unit_from: usize,
    unit_to: usize,
    unit_value: String,
    // Programmer tab
    prog_value: u64,
    prog_base: Base,
    prog_word: WordSize,
    prog_pending: Option<(u64, BitOp)>,
    prog_entry: String,
}

impl App {
    fn new(kind: ThemeKind, demo: bool) -> Self {
        Self {
            kind,
            calc: if demo {
                Calculator::demo()
            } else {
                Calculator::new()
            },
            tab: 1, // Scientific shows the fullest first impression
            hover: Point::new(-10.0, -10.0),
            hits: Hits::default(),
            status: if demo {
                "Demo data: seeded history and memory. Type or click to calculate.".into()
            } else {
                "Type an expression or use the keypad. Enter evaluates.".into()
            },
            demo,
            pending_copy: None,
            want_paste: false,
            unit_cat: 0,
            unit_from: 7, // Mile
            unit_to: 3,   // Kilometre
            unit_value: "26.2".into(),
            prog_value: 0xC0FF_EE42,
            prog_base: Base::Hex,
            prog_word: WordSize::Bits32,
            prog_pending: None,
            prog_entry: String::new(),
        }
    }

    fn click(&mut self, pt: Point) {
        let Some(id) = self.hits.hit(pt).map(str::to_string) else {
            return;
        };
        self.activate(&id);
    }

    fn activate(&mut self, id: &str) {
        if let Some(name) = id.strip_prefix("theme:") {
            if let Some(k) = chrome::theme_from_str(name) {
                self.kind = k;
                self.status = format!("{} theme", chrome::theme_name(k));
            }
            return;
        }
        if let Some(n) = id.strip_prefix("tab:") {
            if let Ok(i) = n.parse::<usize>() {
                self.tab = i.min(TABS.len() - 1);
                self.status = match self.tab {
                    0 => "Standard calculator. History tape on the right.".into(),
                    1 => "Scientific: function keys wrap the current expression.".into(),
                    2 => "Unit converter. No currency: live rates need a network service.".into(),
                    _ => "Programmer: bitwise ops, word sizes and a clickable bit grid.".into(),
                };
            }
            return;
        }
        if let Some(name) = id.strip_prefix("key:") {
            self.press_named(name);
            return;
        }
        if id == "hist-clear" {
            self.calc.clear_history();
            self.status = "History cleared.".into();
            return;
        }
        if let Some(n) = id.strip_prefix("hist:") {
            if let Ok(i) = n.parse::<usize>() {
                if let Some(entry) = self.calc.history.get(i).cloned() {
                    self.calc
                        .set_expression(&crabby_calculator::engine::plain_number(entry.result));
                    self.status = format!("Loaded {} from history.", entry.pretty_result());
                }
            }
            return;
        }
        if id == "copy-result" {
            if let Some(v) = self.calc.current_value() {
                self.pending_copy = Some(crabby_calculator::engine::plain_number(v));
                self.status = "Result copied to the clipboard.".into();
            }
            return;
        }
        // Units
        if let Some(n) = id.strip_prefix("unit-cat:") {
            if let Ok(i) = n.parse::<usize>() {
                self.unit_cat = i.min(CATEGORIES.len() - 1);
                let units = CATEGORIES[self.unit_cat].units.len();
                self.unit_from = self.unit_from.min(units - 1);
                self.unit_to = (self.unit_from + 1) % units;
                self.status = format!("{} conversion.", CATEGORIES[self.unit_cat].name);
            }
            return;
        }
        if let Some(n) = id.strip_prefix("unit-from:") {
            if let Ok(i) = n.parse() {
                self.unit_from = i;
            }
            return;
        }
        if let Some(n) = id.strip_prefix("unit-to:") {
            if let Ok(i) = n.parse() {
                self.unit_to = i;
            }
            return;
        }
        if id == "unit-swap" {
            std::mem::swap(&mut self.unit_from, &mut self.unit_to);
            return;
        }
        if let Some(c) = id.strip_prefix("unit-digit:") {
            self.unit_type(c.chars().next().unwrap_or('0'));
            return;
        }
        if id == "unit-back" {
            self.unit_value.pop();
            if self.unit_value.is_empty() || self.unit_value == "-" {
                self.unit_value = "0".into();
            }
            return;
        }
        if id == "unit-clear" {
            self.unit_value = "0".into();
            return;
        }
        if id == "unit-neg" {
            if let Some(rest) = self.unit_value.strip_prefix('-') {
                self.unit_value = rest.to_string();
            } else {
                self.unit_value = format!("-{}", self.unit_value);
            }
            return;
        }
        // Programmer
        if let Some(name) = id.strip_prefix("prog-base:") {
            self.prog_base = match name {
                "BIN" => Base::Bin,
                "OCT" => Base::Oct,
                "DEC" => Base::Dec,
                _ => Base::Hex,
            };
            self.prog_entry.clear();
            return;
        }
        if let Some(n) = id.strip_prefix("prog-word:") {
            self.prog_word = match n {
                "8" => WordSize::Bits8,
                "16" => WordSize::Bits16,
                "64" => WordSize::Bits64,
                _ => WordSize::Bits32,
            };
            self.prog_value = self.prog_word.apply(self.prog_value);
            self.prog_entry.clear();
            self.status = format!("Word size {}.", self.prog_word.label());
            return;
        }
        if let Some(n) = id.strip_prefix("prog-digit:") {
            if let Ok(d) = u32::from_str_radix(n, 16) {
                self.prog_digit(d);
            }
            return;
        }
        if let Some(name) = id.strip_prefix("prog-op:") {
            let op = match name {
                "AND" => BitOp::And,
                "OR" => BitOp::Or,
                "XOR" => BitOp::Xor,
                "NOT" => BitOp::Not,
                "<<" => BitOp::Shl,
                _ => BitOp::Shr,
            };
            self.prog_op(op);
            return;
        }
        if id == "prog-eq" {
            self.prog_equals();
            return;
        }
        if id == "prog-clear" {
            self.prog_value = 0;
            self.prog_pending = None;
            self.prog_entry.clear();
            return;
        }
        if id == "prog-back" {
            if !self.prog_entry.is_empty() {
                self.prog_entry.pop();
                self.prog_value = self.parse_entry();
            }
            return;
        }
        if let Some(n) = id.strip_prefix("prog-bit:") {
            if let Ok(bit) = n.parse::<u32>() {
                if bit < self.prog_word.bits() {
                    self.prog_value = self.prog_word.apply(self.prog_value ^ (1u64 << bit));
                    self.prog_entry.clear();
                    self.status = format!("Toggled bit {bit}.");
                }
            }
        }
    }

    fn press_named(&mut self, name: &str) {
        let key = match name {
            "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
                Key::Digit(name.as_bytes()[0] - b'0')
            }
            "dot" => Key::Dot,
            "add" => Key::Add,
            "sub" => Key::Sub,
            "mul" => Key::Mul,
            "div" => Key::Div,
            "mod" => Key::Mod,
            "pow" => Key::Pow,
            "lp" => Key::LParen,
            "rp" => Key::RParen,
            "pct" => Key::Percent,
            "fact" => Key::Factorial,
            "neg" => Key::Negate,
            "recip" => Key::Reciprocal,
            "sq" => Key::Square,
            "eq" => Key::Equals,
            "clear" => Key::Clear,
            "ce" => Key::ClearEntry,
            "back" => Key::Backspace,
            "mc" => Key::MemoryClear,
            "mr" => Key::MemoryRecall,
            "madd" => Key::MemoryAdd,
            "msub" => Key::MemorySub,
            "ms" => Key::MemoryStore,
            "angle" => Key::ToggleAngle,
            "pi" => Key::Constant("pi"),
            "e" => Key::Constant("e"),
            "sin" => Key::Func("sin"),
            "cos" => Key::Func("cos"),
            "tan" => Key::Func("tan"),
            "asin" => Key::Func("asin"),
            "acos" => Key::Func("acos"),
            "atan" => Key::Func("atan"),
            "sinh" => Key::Func("sinh"),
            "cosh" => Key::Func("cosh"),
            "tanh" => Key::Func("tanh"),
            "ln" => Key::Func("ln"),
            "log" => Key::Func("log"),
            "log2" => Key::Func("log2"),
            "sqrt" => Key::Func("sqrt"),
            "cbrt" => Key::Func("cbrt"),
            "abs" => Key::Func("abs"),
            "exp" => Key::Func("exp"),
            "floor" => Key::Func("floor"),
            "ceil" => Key::Func("ceil"),
            "round" => Key::Func("round"),
            _ => return,
        };
        self.calc.press(key);
        if let Some(err) = self.calc.error() {
            self.status = err.to_string();
        } else if name == "angle" {
            self.status = format!("Angle mode {}.", self.calc.angle.label());
        }
    }

    fn unit_type(&mut self, c: char) {
        if self.unit_value == "0" && c.is_ascii_digit() {
            self.unit_value = c.to_string();
        } else if c == '.' {
            if !self.unit_value.contains('.') {
                self.unit_value.push('.');
            }
        } else if c.is_ascii_digit() && self.unit_value.len() < 18 {
            self.unit_value.push(c);
        }
    }

    fn unit_result(&self) -> Option<f64> {
        let value: f64 = self.unit_value.parse().ok()?;
        convert(
            &CATEGORIES[self.unit_cat],
            value,
            self.unit_from,
            self.unit_to,
        )
    }

    fn parse_entry(&self) -> u64 {
        if self.prog_entry.is_empty() {
            return self.prog_value;
        }
        crabby_calculator::parse_int(&self.prog_entry, self.prog_base, self.prog_word)
            .unwrap_or(self.prog_value)
    }

    fn prog_digit(&mut self, d: u32) {
        if !self.prog_base.digit_ok(d) {
            return;
        }
        if self.prog_entry.len() >= 64 {
            return;
        }
        self.prog_entry
            .push(char::from_digit(d, 16).unwrap().to_ascii_uppercase());
        self.prog_value = self.parse_entry();
    }

    fn prog_op(&mut self, op: BitOp) {
        if op.is_unary() {
            self.prog_value = op.apply(self.prog_value, 0, self.prog_word);
            self.prog_entry.clear();
            self.status = "NOT applied within the word size.".into();
            return;
        }
        // Chain: resolve any pending operation first.
        self.prog_equals();
        self.prog_pending = Some((self.prog_value, op));
        self.prog_entry.clear();
        self.status = format!("{} pending: enter the second operand, then =.", op.label());
    }

    fn prog_equals(&mut self) {
        if let Some((a, op)) = self.prog_pending.take() {
            self.prog_value = op.apply(a, self.prog_value, self.prog_word);
            self.prog_entry.clear();
            self.status = format!(
                "Result {} ({}).",
                crabby_calculator::format_int(self.prog_value, Base::Dec, self.prog_word),
                crabby_calculator::format_int(self.prog_value, Base::Hex, self.prog_word)
            );
        }
    }
}

// ---------- drawing ----------

fn draw(app: &mut App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let pal = chrome::palette(app.kind);
    let glass = app.kind == ThemeKind::Glass;
    app.hits.clear();
    let mut p = Painter::new(fb);
    p.set_scale(scale);
    chrome::draw_background(&mut p, w, h, app.kind, &pal);
    chrome::draw_titlebar(
        text,
        &mut p,
        w,
        "Crabby Calculator",
        "Standard, scientific, units and programmer modes",
        app.kind,
        &pal,
        &mut app.hits,
    );

    let hist_w = if w >= 980.0 { 300.0 } else { 0.0 };
    let main_x = 16.0;
    let main_w = w - hist_w - if hist_w > 0.0 { 44.0 } else { 32.0 };
    let tabs_y = TITLE_H + 12.0;
    chrome::tab_strip(
        text,
        &mut p,
        main_x,
        tabs_y,
        &TABS,
        app.tab,
        &pal,
        app.hover,
        &mut app.hits,
    );
    if app.demo {
        let label = "DEMO DATA";
        let cw = text.width(label, 11.0) + 18.0;
        let r = Rect::new(main_x + main_w - cw, tabs_y + 6.0, cw, 22.0);
        p.rounded_rect(r, 11.0, CRAB.with_alpha(36));
        p.border(r, 11.0, 1.0, CRAB.with_alpha(140));
        text.draw_center(
            &mut p,
            label,
            r.x() + cw / 2.0,
            tabs_y + 21.0,
            11.0,
            CRAB,
            true,
        );
    }

    let content_y = tabs_y + 46.0;
    let content_h = h - STATUS_H - content_y - 14.0;
    match app.tab {
        0 => draw_keypad_tab(
            app, text, &mut p, main_x, content_y, main_w, content_h, &pal, glass, false,
        ),
        1 => draw_keypad_tab(
            app, text, &mut p, main_x, content_y, main_w, content_h, &pal, glass, true,
        ),
        2 => draw_units_tab(
            app, text, &mut p, main_x, content_y, main_w, content_h, &pal, glass,
        ),
        _ => draw_prog_tab(
            app, text, &mut p, main_x, content_y, main_w, content_h, &pal, glass,
        ),
    }
    if hist_w > 0.0 {
        draw_history(
            app,
            text,
            &mut p,
            w - hist_w - 16.0,
            content_y,
            hist_w,
            content_h,
            &pal,
            glass,
        );
    }

    let right = match app.tab {
        2 => "No currency conversion (needs live rates)",
        3 => "Click bits to toggle them",
        _ => "Ctrl+C copy result  ·  Ctrl+V paste expression",
    };
    chrome::draw_statusbar(
        text,
        &mut p,
        w,
        h,
        &app.status.clone(),
        right,
        app.kind,
        &pal,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_display(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    pal: &Pal,
    glass: bool,
) -> f32 {
    let r = Rect::new(x, y, w, 108.0);
    // Display paper stays opaque in Glass.
    if glass {
        p.rounded_rect(r, 12.0, pal.paper);
        p.border(r, 12.0, 1.0, pal.border);
    } else {
        chrome::card(p, r, pal, glass);
    }
    // Expression line (right aligned, fitted).
    let expr = app.calc.pretty_expression();
    let expr = text.fit(&expr, 16.0, w - 36.0);
    text.draw_right(p, &expr, x + w - 18.0, y + 34.0, 16.0, pal.muted, false);
    // Result, sized down when long.
    let display = app.calc.display();
    let mut size = 44.0;
    while size > 20.0 && text.width(&display, size) > w - 36.0 {
        size -= 2.0;
    }
    let ink = if app.calc.error().is_some() {
        pal.danger
    } else {
        pal.ink
    };
    text.draw_right(p, &display, x + w - 18.0, y + 88.0, size, ink, true);
    // Angle + memory indicators, copy button.
    let mut cx = x + 14.0;
    cx += chrome::chip(text, p, app.calc.angle.label(), cx, y + 12.0, pal) + 8.0;
    if let Some(m) = app.calc.memory() {
        let label = format!("M = {}", format_number(m));
        cx += chrome::chip(text, p, &label, cx, y + 12.0, pal) + 8.0;
    }
    let _ = cx;
    let copy_r = Rect::new(x + 14.0, y + 72.0, 76.0, 26.0);
    chrome::button(
        text,
        p,
        copy_r,
        "Copy",
        Btn::Ghost,
        pal,
        copy_r.contains(app.hover),
        12.5,
    );
    app.hits.push(copy_r, "copy-result");
    108.0
}

type KeyDef = (&'static str, &'static str, Btn);

const STD_KEYS: [[KeyDef; 4]; 6] = [
    [
        ("%", "pct", Btn::Normal),
        ("CE", "ce", Btn::Normal),
        ("C", "clear", Btn::Danger),
        ("Del", "back", Btn::Normal),
    ],
    [
        ("1/x", "recip", Btn::Normal),
        ("x²", "sq", Btn::Normal),
        ("sqrt", "sqrt", Btn::Normal),
        ("÷", "div", Btn::Op),
    ],
    [
        ("7", "7", Btn::Normal),
        ("8", "8", Btn::Normal),
        ("9", "9", Btn::Normal),
        ("×", "mul", Btn::Op),
    ],
    [
        ("4", "4", Btn::Normal),
        ("5", "5", Btn::Normal),
        ("6", "6", Btn::Normal),
        ("-", "sub", Btn::Op),
    ],
    [
        ("1", "1", Btn::Normal),
        ("2", "2", Btn::Normal),
        ("3", "3", Btn::Normal),
        ("+", "add", Btn::Op),
    ],
    [
        ("±", "neg", Btn::Normal),
        ("0", "0", Btn::Normal),
        (".", "dot", Btn::Normal),
        ("=", "eq", Btn::Accent),
    ],
];

const SCI_KEYS: [[KeyDef; 4]; 6] = [
    [
        ("sin", "sin", Btn::Op),
        ("cos", "cos", Btn::Op),
        ("tan", "tan", Btn::Op),
        ("DEG", "angle", Btn::Selected),
    ],
    [
        ("asin", "asin", Btn::Op),
        ("acos", "acos", Btn::Op),
        ("atan", "atan", Btn::Op),
        ("π", "pi", Btn::Op),
    ],
    [
        ("ln", "ln", Btn::Op),
        ("log", "log", Btn::Op),
        ("log2", "log2", Btn::Op),
        ("e", "e", Btn::Op),
    ],
    [
        ("x^y", "pow", Btn::Op),
        ("n!", "fact", Btn::Op),
        ("|x|", "abs", Btn::Op),
        ("exp", "exp", Btn::Op),
    ],
    [
        ("(", "lp", Btn::Op),
        (")", "rp", Btn::Op),
        ("mod", "mod", Btn::Op),
        ("sqrt", "sqrt", Btn::Op),
    ],
    [
        ("sinh", "sinh", Btn::Op),
        ("cosh", "cosh", Btn::Op),
        ("tanh", "tanh", Btn::Op),
        ("floor", "floor", Btn::Op),
    ],
];

#[allow(clippy::too_many_arguments)]
fn draw_keypad_tab(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pal: &Pal,
    glass: bool,
    scientific: bool,
) {
    let mut cy = y + draw_display(app, text, p, x, y, w, pal, glass) + 10.0;
    // Memory row.
    let mem: [(&str, &str); 5] = [
        ("MC", "mc"),
        ("MR", "mr"),
        ("M+", "madd"),
        ("M-", "msub"),
        ("MS", "ms"),
    ];
    let mem_w = 64.0;
    for (i, (label, id)) in mem.iter().enumerate() {
        let r = Rect::new(x + i as f32 * (mem_w + 6.0), cy, mem_w, 30.0);
        let disabled = matches!(*id, "mc" | "mr") && app.calc.memory().is_none();
        chrome::button(
            text,
            p,
            r,
            label,
            if disabled { Btn::Disabled } else { Btn::Ghost },
            pal,
            r.contains(app.hover),
            13.0,
        );
        if !disabled {
            app.hits.push(r, format!("key:{id}"));
        }
    }
    let note = if scientific {
        "Factorial: integers only (no gamma)"
    } else {
        "Scientific tab adds trig, logs and constants"
    };
    text.draw_right(p, note, x + w, cy + 20.0, 12.0, pal.faint, false);
    cy += 40.0;

    let pad_h = (y + h - cy).max(180.0);
    let cols = if scientific { 8 } else { 4 };
    let gap = 8.0;
    let key_w = (w - gap * (cols as f32 - 1.0)) / cols as f32;
    let key_h = (pad_h - gap * 5.0) / 6.0;
    for row in 0..6 {
        for col in 0..cols {
            let (label, id, style) = if scientific && col < 4 {
                SCI_KEYS[row][col]
            } else {
                STD_KEYS[row][col - if scientific { 4 } else { 0 }]
            };
            let label = if id == "angle" {
                app.calc.angle.label()
            } else {
                label
            };
            let r = Rect::new(
                x + col as f32 * (key_w + gap),
                cy + row as f32 * (key_h + gap),
                key_w,
                key_h,
            );
            let digit = label.chars().all(|c| c.is_ascii_digit()) && label.len() == 1;
            chrome::button(
                text,
                p,
                r,
                label,
                style,
                pal,
                r.contains(app.hover),
                if digit { 20.0 } else { 15.0 },
            );
            app.hits.push(r, format!("key:{id}"));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_units_tab(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pal: &Pal,
    glass: bool,
) {
    let cat = &CATEGORIES[app.unit_cat];
    // Conversion card (opaque paper in Glass).
    let r = Rect::new(x, y, w, 144.0);
    if glass {
        p.rounded_rect(r, 12.0, pal.paper);
        p.border(r, 12.0, 1.0, pal.border);
    } else {
        chrome::card(p, r, pal, glass);
    }
    let from = &cat.units[app.unit_from];
    let to = &cat.units[app.unit_to];
    text.draw(
        p,
        &format!("{} ({})", from.name, from.symbol),
        x + 18.0,
        y + 30.0,
        13.0,
        pal.muted,
    );
    text.draw_bold(
        p,
        &app.unit_value.clone(),
        x + 18.0,
        y + 66.0,
        34.0,
        pal.ink,
    );
    text.draw(
        p,
        &format!("{} ({})", to.name, to.symbol),
        x + 18.0,
        y + 94.0,
        13.0,
        pal.muted,
    );
    let result = app
        .unit_result()
        .map(format_number)
        .unwrap_or_else(|| "—".into());
    let mut size = 34.0;
    while size > 18.0 && text.width(&result, size) > w - 160.0 {
        size -= 2.0;
    }
    text.draw_bold(p, &result, x + 18.0, y + 126.0, size, CRAB);
    let swap_r = Rect::new(x + w - 104.0, y + 48.0, 86.0, 36.0);
    chrome::button(
        text,
        p,
        swap_r,
        "Swap",
        Btn::Normal,
        pal,
        swap_r.contains(app.hover),
        14.0,
    );
    app.hits.push(swap_r, "unit-swap");

    let cy = y + 158.0;
    let list_h = y + h - cy;
    // Category column.
    let cat_w = 150.0;
    chrome::heading(text, p, "Category", x, cy + 14.0, pal);
    for (i, c) in CATEGORIES.iter().enumerate() {
        let r = Rect::new(x, cy + 24.0 + i as f32 * 36.0, cat_w, 32.0);
        if cy + 24.0 + i as f32 * 36.0 + 32.0 > y + h {
            break;
        }
        let style = if i == app.unit_cat {
            Btn::Selected
        } else {
            Btn::Ghost
        };
        chrome::button(text, p, r, c.name, style, pal, r.contains(app.hover), 13.5);
        app.hits.push(r, format!("unit-cat:{i}"));
    }
    // From / To lists.
    let pad_w = 168.0;
    let lists_x = x + cat_w + 16.0;
    let list_w = ((w - cat_w - pad_w - 48.0) / 2.0).max(120.0);
    for (which, sel, lx) in [
        ("from", app.unit_from, lists_x),
        ("to", app.unit_to, lists_x + list_w + 12.0),
    ] {
        chrome::heading(
            text,
            p,
            if which == "from" { "From" } else { "To" },
            lx,
            cy + 14.0,
            pal,
        );
        for (i, unit) in cat.units.iter().enumerate() {
            let ry = cy + 24.0 + i as f32 * 36.0;
            if ry + 32.0 > y + h {
                break;
            }
            let r = Rect::new(lx, ry, list_w, 32.0);
            let style = if i == sel { Btn::Selected } else { Btn::Ghost };
            let label = format!("{}  {}", unit.name, unit.symbol);
            chrome::button(text, p, r, &label, style, pal, r.contains(app.hover), 13.0);
            app.hits.push(r, format!("unit-{which}:{i}"));
        }
    }
    // Digit pad.
    let pad_x = x + w - pad_w;
    chrome::heading(text, p, "Value", pad_x, cy + 14.0, pal);
    let keys: [[&str; 3]; 5] = [
        ["7", "8", "9"],
        ["4", "5", "6"],
        ["1", "2", "3"],
        ["±", "0", "."],
        ["C", "Del", ""],
    ];
    let kw = (pad_w - 16.0) / 3.0;
    let kh = ((list_h - 24.0) / 5.0 - 8.0).min(56.0);
    for (row, row_keys) in keys.iter().enumerate() {
        for (col, label) in row_keys.iter().enumerate() {
            if label.is_empty() {
                continue;
            }
            let r = Rect::new(
                pad_x + col as f32 * (kw + 8.0),
                cy + 24.0 + row as f32 * (kh + 8.0),
                kw,
                kh,
            );
            chrome::button(
                text,
                p,
                r,
                label,
                Btn::Normal,
                pal,
                r.contains(app.hover),
                16.0,
            );
            let id = match *label {
                "C" => "unit-clear".to_string(),
                "Del" => "unit-back".to_string(),
                "±" => "unit-neg".to_string(),
                other => format!("unit-digit:{other}"),
            };
            app.hits.push(r, id);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_prog_tab(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pal: &Pal,
    glass: bool,
) {
    // Base rows card.
    let r = Rect::new(x, y, w, 168.0);
    if glass {
        p.rounded_rect(r, 12.0, pal.paper);
        p.border(r, 12.0, 1.0, pal.border);
    } else {
        chrome::card(p, r, pal, glass);
    }
    for (i, base) in [Base::Hex, Base::Dec, Base::Oct, Base::Bin]
        .iter()
        .enumerate()
    {
        let ry = y + 10.0 + i as f32 * 38.0;
        let row = Rect::new(x + 10.0, ry, w - 20.0, 34.0);
        let active = *base == app.prog_base;
        if active {
            p.rounded_rect(row, 8.0, pal.card_sel);
            p.border(row, 8.0, 1.4, CRAB);
        } else if row.contains(app.hover) {
            p.rounded_rect(row, 8.0, pal.chip);
        }
        text.draw_bold(
            p,
            base.label(),
            x + 24.0,
            ry + 23.0,
            13.0,
            if active { CRAB } else { pal.muted },
        );
        let value = if active && !app.prog_entry.is_empty() {
            app.prog_entry.clone()
        } else {
            crabby_calculator::format_int(app.prog_value, *base, app.prog_word)
        };
        let fitted = text.fit(&value, 17.0, w - 110.0);
        text.draw_right(p, &fitted, x + w - 24.0, ry + 24.0, 17.0, pal.ink, active);
        app.hits.push(row, format!("prog-base:{}", base.label()));
    }
    if let Some((a, op)) = app.prog_pending {
        let note = format!(
            "{} {} …",
            crabby_calculator::format_int(a, app.prog_base, app.prog_word),
            op.label()
        );
        text.draw(p, &note, x + 24.0, y + 162.0, 12.0, pal.muted);
    }

    let mut cy = y + 180.0;
    // Word size + ops row.
    let mut cx = x;
    for word in [
        WordSize::Bits8,
        WordSize::Bits16,
        WordSize::Bits32,
        WordSize::Bits64,
    ] {
        let r = Rect::new(cx, cy, 74.0, 32.0);
        let style = if word == app.prog_word {
            Btn::Selected
        } else {
            Btn::Normal
        };
        chrome::button(
            text,
            p,
            r,
            word.label(),
            style,
            pal,
            r.contains(app.hover),
            13.0,
        );
        app.hits.push(r, format!("prog-word:{}", word.bits()));
        cx += 82.0;
    }
    cx += 10.0;
    for op in [
        BitOp::And,
        BitOp::Or,
        BitOp::Xor,
        BitOp::Not,
        BitOp::Shl,
        BitOp::Shr,
    ] {
        let r = Rect::new(cx, cy, 58.0, 32.0);
        let pending = app.prog_pending.map(|(_, o)| o) == Some(op);
        chrome::button(
            text,
            p,
            r,
            op.label(),
            if pending { Btn::Accent } else { Btn::Normal },
            pal,
            r.contains(app.hover),
            13.0,
        );
        app.hits.push(r, format!("prog-op:{}", op.label()));
        cx += 66.0;
    }
    cy += 44.0;

    // Digit pad (left) + bit grid (right).
    let pad_w = (w * 0.42).min(340.0);
    let pad_h = (y + h - cy).max(160.0);
    let keys: [[&str; 4]; 5] = [
        ["7", "8", "9", "A"],
        ["4", "5", "6", "B"],
        ["1", "2", "3", "C"],
        ["0", "D", "E", "F"],
        ["C", "Del", "=", ""],
    ];
    let kw = (pad_w - 24.0) / 4.0;
    let kh = (pad_h - 32.0) / 5.0;
    for (row, row_keys) in keys.iter().enumerate() {
        for (col, label) in row_keys.iter().enumerate() {
            if label.is_empty() {
                continue;
            }
            let r = Rect::new(
                x + col as f32 * (kw + 8.0),
                cy + row as f32 * (kh + 8.0),
                kw,
                kh,
            );
            let (style, id) = match *label {
                "C" => (Btn::Danger, "prog-clear".to_string()),
                "Del" => (Btn::Normal, "prog-back".to_string()),
                "=" => (Btn::Accent, "prog-eq".to_string()),
                other => {
                    let d = u32::from_str_radix(other, 16).unwrap_or(99);
                    (
                        if app.prog_base.digit_ok(d) {
                            Btn::Normal
                        } else {
                            Btn::Disabled
                        },
                        format!("prog-digit:{other}"),
                    )
                }
            };
            chrome::button(text, p, r, label, style, pal, r.contains(app.hover), 16.0);
            app.hits.push(r, id);
        }
    }

    // Bit grid: 4 rows x 16 bits, MSB first.
    let bits_x = x + pad_w + 20.0;
    let bits_w = x + w - bits_x;
    chrome::heading(text, p, "Bits (click to toggle)", bits_x, cy + 14.0, pal);
    let cell = ((bits_w - 15.0 * 4.0) / 16.0).min(34.0);
    for row in 0..4 {
        for col in 0..16 {
            let bit = 63 - (row * 16 + col) as u32;
            let bx = bits_x + col as f32 * (cell + 4.0);
            let by = cy + 28.0 + row as f32 * (cell + 16.0);
            let r = Rect::new(bx, by, cell, cell);
            let in_word = bit < app.prog_word.bits();
            let on = in_word && (app.prog_value >> bit) & 1 == 1;
            if on {
                p.rounded_rect(r, 6.0, CRAB);
            } else {
                p.rounded_rect(
                    r,
                    6.0,
                    if in_word {
                        pal.key
                    } else {
                        pal.key.with_alpha(70)
                    },
                );
                p.border(r, 6.0, 1.0, pal.border);
            }
            text.draw_center(
                p,
                if on { "1" } else { "0" },
                bx + cell / 2.0,
                by + cell / 2.0 + 5.0,
                13.0,
                if on {
                    Color::WHITE
                } else if in_word {
                    pal.muted
                } else {
                    pal.faint
                },
                on,
            );
            if col % 4 == 0 {
                text.draw_center(
                    p,
                    &bit.to_string(),
                    bx + cell / 2.0,
                    by + cell + 13.0,
                    10.0,
                    pal.faint,
                    false,
                );
            }
            if in_word {
                app.hits.push(r, format!("prog-bit:{bit}"));
            }
        }
    }
    let signed = app.prog_word.signed(app.prog_value);
    let note = format!(
        "Signed {} value: {}",
        app.prog_word.label(),
        format_number(signed as f64)
    );
    text.draw(
        p,
        &note,
        bits_x,
        cy + 28.0 + 4.0 * (cell + 16.0) + 16.0,
        12.5,
        pal.muted,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_history(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pal: &Pal,
    glass: bool,
) {
    let r = Rect::new(x, y, w, h);
    chrome::card(p, r, pal, glass);
    chrome::heading(text, p, "History", x + 16.0, y + 28.0, pal);
    if !app.calc.history.is_empty() {
        let clear_r = Rect::new(x + w - 82.0, y + 12.0, 66.0, 26.0);
        chrome::button(
            text,
            p,
            clear_r,
            "Clear",
            Btn::Ghost,
            pal,
            clear_r.contains(app.hover),
            12.5,
        );
        app.hits.push(clear_r, "hist-clear");
    }
    if app.calc.history.is_empty() {
        let lines = text.wrap(
            "No calculations yet. Results you evaluate will appear here; click one to reuse it.",
            13.0,
            w - 32.0,
            4,
        );
        for (i, line) in lines.iter().enumerate() {
            text.draw(
                p,
                line,
                x + 16.0,
                y + 62.0 + i as f32 * 19.0,
                13.0,
                pal.muted,
            );
        }
        return;
    }
    // Newest first.
    let mut cy = y + 48.0;
    for (i, entry) in app.calc.history.iter().enumerate().rev() {
        if cy + 58.0 > y + h - 8.0 {
            break;
        }
        let row = Rect::new(x + 10.0, cy, w - 20.0, 56.0);
        if row.contains(app.hover) {
            p.rounded_rect(row, 9.0, pal.card_sel);
        }
        let expr = text.fit(&entry.pretty_expression(), 13.0, w - 48.0);
        text.draw_right(p, &expr, x + w - 24.0, cy + 22.0, 13.0, pal.muted, false);
        let result = text.fit(&format!("= {}", entry.pretty_result()), 18.0, w - 48.0);
        text.draw_right(p, &result, x + w - 24.0, cy + 47.0, 18.0, pal.ink, true);
        app.hits.push(row, format!("hist:{i}"));
        cy += 60.0;
    }
}

// ---------- args + main ----------

struct Args {
    theme: Option<ThemeKind>,
    render: Option<String>,
    demo: bool,
    help: bool,
    tab: Option<usize>,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        theme: None,
        render: None,
        demo: false,
        help: false,
        tab: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let (key, inline) = match arg.split_once('=') {
            Some((k, v)) => (k.to_string(), Some(v.to_string())),
            None => (arg.clone(), None),
        };
        let value =
            |it: &mut std::iter::Skip<std::env::Args>, name: &str| -> Result<String, String> {
                inline
                    .clone()
                    .or_else(|| it.next())
                    .ok_or_else(|| format!("{name} needs a value"))
            };
        match key.as_str() {
            "--help" | "-h" => a.help = true,
            "--demo" => a.demo = true,
            "--theme" => {
                let v = value(&mut it, "--theme")?;
                a.theme = Some(
                    chrome::theme_from_str(&v)
                        .ok_or_else(|| format!("unknown theme {v:?} (light|dark|glass)"))?,
                );
            }
            "--render" => a.render = Some(value(&mut it, "--render")?),
            "--tab" => {
                let v = value(&mut it, "--tab")?;
                a.tab = Some(match v.to_ascii_lowercase().as_str() {
                    "standard" => 0,
                    "scientific" => 1,
                    "units" => 2,
                    "programmer" => 3,
                    _ => return Err(format!("unknown tab {v:?}")),
                });
            }
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    Ok(a)
}

const HELP: &str = "\
Crabby Calculator — standard, scientific, units and programmer modes

Usage: crabby-calculator [--theme light|dark|glass] [--demo]
                         [--render out.png]

  --theme <name>   Start in Light, Dark or Glass (default: light;
                   env CRABBY_CALCULATOR_THEME works too)
  --demo           Seeded history/memory, labelled DEMO DATA
  --tab <name>     Start on standard|scientific|units|programmer
  --render <path>  Render one frame headlessly to a PNG and exit
                   (demo state; env CRABBY_CALCULATOR_RENDER too)
  --help           This text

Keyboard: digits/operators type the expression, Enter evaluates,
Backspace deletes a token, Esc clears, Ctrl+C copies the result,
Ctrl+V pastes an expression. Honest limits: factorial is
integer-only, and there is no currency conversion (live rates
need a network service).
";

fn main() {
    platform::enable_dpi_awareness();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-calculator: {e}");
            std::process::exit(2);
        }
    };
    if args.help {
        print!("{HELP}");
        return;
    }
    let kind = args
        .theme
        .or_else(|| {
            std::env::var("CRABBY_CALCULATOR_THEME")
                .ok()
                .and_then(|v| chrome::theme_from_str(&v))
        })
        .unwrap_or(ThemeKind::Light);
    let render = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_CALCULATOR_RENDER").ok());
    let demo = args.demo || render.is_some();
    let mut app = App::new(kind, demo);
    if let Some(tab) = args.tab {
        app.tab = tab;
    }
    let text = Text::load();

    if let Some(path) = render {
        let (w, h) = (1280u32, 820u32);
        let mut fb = Framebuffer::new(w, h);
        draw(&mut app, &text, &mut fb, w as f32, h as f32, 1.0);
        let png = encode_png_argb(fb.pixels(), w, h);
        if let Some(parent) = PathBuf::from(&path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        std::fs::write(&path, png).expect("write screenshot png");
        println!("rendered {path} ({w}x{h})");
        return;
    }

    let config = WindowConfig {
        title: "Crabby Calculator".into(),
        width: 1120,
        height: 760,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-calculator: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    let mut dirty = true;
    loop {
        match window.next_event(Duration::from_millis(120)) {
            Some(Event::Close) => break,
            Some(Event::Resize { width, height }) => {
                w = width;
                h = height;
                dirty = true;
            }
            Some(Event::MouseMove { x, y, .. }) => {
                app.hover = Point::new(x as f32, y as f32);
                dirty = true;
            }
            Some(Event::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                ..
            }) => {
                app.click(Point::new(x as f32, y as f32));
                dirty = true;
            }
            Some(Event::Text(s)) => {
                for c in s.chars() {
                    match app.tab {
                        2 => {
                            if c.is_ascii_digit() || c == '.' {
                                app.unit_type(c);
                            }
                        }
                        3 => {
                            if let Some(d) = c.to_digit(16) {
                                app.prog_digit(d);
                            }
                        }
                        _ => {
                            app.calc.type_char(c);
                        }
                    }
                }
                dirty = true;
            }
            Some(Event::PasteText(s)) => {
                let cleaned = crabby_calculator::calc::sanitize(&s);
                if !cleaned.is_empty() {
                    app.calc.set_expression(&cleaned);
                    app.status = "Pasted expression from the clipboard.".into();
                } else {
                    app.status = "Clipboard does not hold a usable expression.".into();
                }
                dirty = true;
            }
            Some(Event::Key {
                key,
                pressed: true,
                modifiers,
            }) => {
                let primary = modifiers.primary();
                match key {
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'c') => {
                        app.activate("copy-result")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'v') => {
                        app.want_paste = true
                    }
                    PKey::Enter => match app.tab {
                        3 => app.prog_equals(),
                        2 => {}
                        _ => app.calc.press(Key::Equals),
                    },
                    PKey::Escape => match app.tab {
                        2 => app.unit_value = "0".into(),
                        3 => app.activate("prog-clear"),
                        _ => app.calc.press(Key::Clear),
                    },
                    PKey::Backspace => match app.tab {
                        2 => app.activate("unit-back"),
                        3 => app.activate("prog-back"),
                        _ => app.calc.press(Key::Backspace),
                    },
                    PKey::Tab => {
                        app.tab = (app.tab + 1) % TABS.len();
                    }
                    _ => {}
                }
                dirty = true;
            }
            _ => {}
        }
        if let Some(copy) = app.pending_copy.take() {
            window.set_clipboard_text(copy);
        }
        if app.want_paste {
            app.want_paste = false;
            window.request_clipboard_text();
        }
        if dirty {
            let scale = window.scale_factor();
            let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
            let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
            draw(&mut app, &text, &mut fb, w as f32, h as f32, scale);
            window.present(fb.pixels(), pw, ph);
            dirty = false;
        }
    }
}
