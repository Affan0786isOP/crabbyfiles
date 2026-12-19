//! Host-facing OSC protocols: desktop notifications,
//! progress, and dynamic colours (Leap-6).
//!
//! `vt.rs` classifies OSC 9/99/777 as notifications and
//! OSC 4/10/11/12 as colours, and `shell_integration.rs`
//! consumes OSC 7/9;9/133 — but the payloads themselves had
//! no parser, no policy and no reply path. A program asking
//! "what is your background colour?" (`OSC 11 ; ?`) — the
//! standard light/dark detection every modern TUI does — got
//! silence, and a notification request had nowhere to go.
//!
//! This module is the bounded, hostile-input-safe data layer:
//!
//! - [`parse_notification`]: OSC 9 (iTerm2), OSC 777
//!   (rxvt/urxvt `notify`), OSC 99 (kitty, with metadata and
//!   chunked title/body assembly via
//!   [`NotificationAssembler`]). Titles/bodies are sanitised
//!   (controls, bidi overrides and zero-width marks stripped,
//!   length-capped) at parse time so no consumer can forget.
//! - [`NotificationGate`]: policy + rate limiting + duplicate
//!   coalescing. Program output must not be able to spam the
//!   desktop or impersonate the terminal itself.
//! - [`parse_progress`]: ConEmu/Windows-Terminal OSC 9;4
//!   taskbar progress (normal/error/indeterminate/paused).
//! - [`parse_color_osc`] / [`HostColors`]: OSC 4 palette and
//!   OSC 10/11/12/17/19 dynamic colours, X11 colour specs
//!   (`rgb:r/g/b`, `rgbi:…`, `#rgb`…`#rrrrggggbbbb`, named),
//!   query responses, and the OSC 104/110/111/112 resets.
//!
//! Nothing here touches the desktop or the renderer; the
//! session layer queues parsed notifications for the window
//! and answers colour queries from [`HostColors`].

use crate::color_scheme::Rgb;
use std::collections::VecDeque;

/// Title cap (chars) after sanitising.
pub const MAX_TITLE_CHARS: usize = 128;
/// Body cap (chars) after sanitising.
pub const MAX_BODY_CHARS: usize = 512;
/// Chunked OSC 99 assemblies retained at once.
pub const MAX_ASSEMBLIES: usize = 8;
/// Bytes retained per chunked assembly field.
pub const MAX_ASSEMBLY_CHARS: usize = 4096;
/// Notifications the gate lets through per window by default.
pub const DEFAULT_MAX_PER_WINDOW: usize = 5;
/// Rate-limit window for [`NotificationGate`].
pub const RATE_WINDOW_MS: u64 = 60_000;
/// Identical notifications inside this window coalesce.
pub const COALESCE_WINDOW_MS: u64 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotificationSource {
    /// OSC 9 ; text
    Osc9,
    /// OSC 777 ; notify ; title ; body
    Osc777,
    /// OSC 99 ; metadata ; payload (kitty)
    Osc99,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    Critical,
}

/// One desktop-notification request, already sanitised.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub body: String,
    pub source: NotificationSource,
    pub urgency: Urgency,
    /// Program-supplied id (OSC 99 `i=`), sanitised; lets a
    /// program replace/close its own notification.
    pub id: Option<String>,
}

impl Notification {
    /// One-line status-bar form: `title — body` (either part
    /// may be empty, never both: parse refuses empty).
    pub fn summary(&self) -> String {
        match (self.title.is_empty(), self.body.is_empty()) {
            (false, false) => format!("{} \u{2014} {}", self.title, self.body),
            (false, true) => self.title.clone(),
            (true, false) => self.body.clone(),
            (true, true) => String::new(),
        }
    }
}

/// Strip controls, bidi overrides/isolates and zero-width
/// marks, collapse whitespace, cap length. Notification text
/// is program output rendered by the *desktop*; it must not
/// carry spoofing characters into a system surface.
pub fn sanitize_host_text(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut last_space = true; // also trims leading space
    for ch in text.chars() {
        if out.chars().count() >= max_chars {
            break;
        }
        let spoofing = matches!(
            ch,
            '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{feff}'
        );
        if ch.is_control() || spoofing {
            continue;
        }
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
            continue;
        }
        out.push(ch);
        last_space = false;
    }
    out.trim_end().to_string()
}

/// Parse an OSC payload (the part after `ESC ]`) as a
/// notification. `None` for non-notification OSCs — including
/// OSC 9;9 (cwd) and OSC 9;4 (progress), which are *not*
/// notifications despite sharing the OSC 9 prefix — and for
/// requests that sanitise to nothing.
pub fn parse_notification(payload: &str) -> Option<Notification> {
    if payload.len() > 16 * 1024 {
        return None;
    }
    if let Some(rest) = payload.strip_prefix("777;notify;") {
        let (title, body) = match rest.split_once(';') {
            Some((title, body)) => (title, body),
            None => (rest, ""),
        };
        return make_notification(
            title,
            body,
            NotificationSource::Osc777,
            Urgency::Normal,
            None,
        );
    }
    if let Some(rest) = payload.strip_prefix("99;") {
        // Single-shot form; chunked assembly is the
        // assembler's job, but a complete one-shot parses here.
        let mut assembler = NotificationAssembler::new();
        return assembler.feed_osc99(rest);
    }
    if let Some(rest) = payload.strip_prefix("9;") {
        if rest.starts_with("9;") || rest.starts_with("4;") || rest == "4" {
            return None; // cwd / progress, not a notification
        }
        return make_notification("", rest, NotificationSource::Osc9, Urgency::Normal, None);
    }
    None
}

fn make_notification(
    title: &str,
    body: &str,
    source: NotificationSource,
    urgency: Urgency,
    id: Option<String>,
) -> Option<Notification> {
    let title = sanitize_host_text(title, MAX_TITLE_CHARS);
    let body = sanitize_host_text(body, MAX_BODY_CHARS);
    if title.is_empty() && body.is_empty() {
        return None;
    }
    Some(Notification {
        title,
        body,
        source,
        urgency,
        id,
    })
}

/// Kitty OSC 99 chunked-notification assembly.
///
/// Wire form: `OSC 99 ; metadata ; payload`, metadata is
/// colon-separated `key=value`: `i` id, `d` done (0 = more
/// chunks follow), `p` payload kind (`title` default, `body`,
/// `icon`, `buttons`, `close`, `alive`, `?` query), `u`
/// urgency 0..=2, `e` base64-encoded payload flag. Title and
/// body may each arrive in several chunks under one id; the
/// notification completes when a chunk with `d=1` (or no `d`)
/// arrives. Assemblies are capped in count and size; an
/// abandoned assembly is evicted oldest-first.
#[derive(Clone, Debug, Default)]
pub struct NotificationAssembler {
    pending: VecDeque<PartialNotification>,
}

#[derive(Clone, Debug)]
struct PartialNotification {
    id: String,
    title: String,
    body: String,
    urgency: Urgency,
}

impl NotificationAssembler {
    pub fn new() -> NotificationAssembler {
        NotificationAssembler {
            pending: VecDeque::new(),
        }
    }
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Feed the part after `99;`. Returns the completed
    /// notification, or `None` while chunks are still coming
    /// (or the request was a query/close/empty).
    pub fn feed_osc99(&mut self, rest: &str) -> Option<Notification> {
        if rest.len() > 16 * 1024 {
            return None;
        }
        let (metadata, payload) = rest.split_once(';').unwrap_or((rest, ""));
        let mut id = String::new();
        let mut done = true;
        let mut kind = "title";
        let mut urgency = Urgency::Normal;
        let mut encoded = false;
        for pair in metadata.split(':') {
            if pair.is_empty() {
                continue;
            }
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            match key {
                "i" => id = sanitize_host_text(value, 64),
                "d" => done = value != "0",
                "p" => kind = value,
                "u" => {
                    urgency = match value {
                        "0" => Urgency::Low,
                        "2" => Urgency::Critical,
                        _ => Urgency::Normal,
                    }
                }
                "e" => encoded = value == "1",
                _ => {} // unknown metadata is ignored, per spec
            }
        }
        match kind {
            "close" => {
                self.pending.retain(|p| p.id != id);
                return None;
            }
            "title" | "body" => {}
            // icon/buttons/alive/query payloads are not text
            // notifications; consuming them silently is the
            // honest behaviour (we claim no icon support).
            _ => return None,
        }
        let text = if encoded {
            let decoded = crate::osc52::decode_base64(payload)?;
            String::from_utf8(decoded).ok()?
        } else {
            payload.to_string()
        };
        if id.is_empty() {
            // No id: cannot chunk; treat as one-shot.
            return if kind == "body" {
                make_notification("", &text, NotificationSource::Osc99, urgency, None)
            } else {
                make_notification(&text, "", NotificationSource::Osc99, urgency, None)
            };
        }
        let idx = match self.pending.iter().position(|p| p.id == id) {
            Some(idx) => idx,
            None => {
                if self.pending.len() >= MAX_ASSEMBLIES {
                    self.pending.pop_front();
                }
                self.pending.push_back(PartialNotification {
                    id: id.clone(),
                    title: String::new(),
                    body: String::new(),
                    urgency,
                });
                self.pending.len() - 1
            }
        };
        {
            let partial = &mut self.pending[idx];
            partial.urgency = urgency;
            let field = if kind == "body" {
                &mut partial.body
            } else {
                &mut partial.title
            };
            let room = MAX_ASSEMBLY_CHARS.saturating_sub(field.chars().count());
            field.extend(text.chars().take(room));
        }
        if !done {
            return None;
        }
        let partial = self.pending.remove(idx)?;
        make_notification(
            &partial.title,
            &partial.body,
            NotificationSource::Osc99,
            partial.urgency,
            Some(partial.id),
        )
    }
}

/// Why the gate refused a notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationRefusal {
    /// Notifications disabled by policy.
    Disabled,
    /// Pane is focused and policy is unfocused-only (the user
    /// is already looking at the output).
    Focused,
    /// Rate limit for the current window reached.
    RateLimited,
    /// Identical notification inside the coalesce window.
    Duplicate,
}

/// Notification policy + rate limiting + coalescing.
///
/// Defaults are conservative in the OSC 52 style: allowed,
/// but only while unfocused, at most
/// [`DEFAULT_MAX_PER_WINDOW`] per minute, identical repeats
/// coalesced. Critical urgency bypasses the rate limit (a
/// program that can already print to the pane gains little
/// by lying about urgency, and a real critical alert must
/// not be eaten by an earlier chatty one) but not the
/// disabled/focused policy.
#[derive(Clone, Debug)]
pub struct NotificationGate {
    pub enabled: bool,
    pub unfocused_only: bool,
    pub max_per_window: usize,
    sent_ms: VecDeque<u64>,
    last: Option<(String, u64)>,
    refused: u64,
}

impl Default for NotificationGate {
    fn default() -> Self {
        NotificationGate {
            enabled: true,
            unfocused_only: true,
            max_per_window: DEFAULT_MAX_PER_WINDOW,
            sent_ms: VecDeque::new(),
            last: None,
            refused: 0,
        }
    }
}

impl NotificationGate {
    pub fn new() -> NotificationGate {
        NotificationGate::default()
    }
    pub fn refused_count(&self) -> u64 {
        self.refused
    }

    /// Decide whether `notification` may reach the desktop at
    /// `now_ms`. Allowed notifications are recorded for rate
    /// limiting; refused ones only bump the counter.
    pub fn evaluate(
        &mut self,
        notification: &Notification,
        focused: bool,
        now_ms: u64,
    ) -> Result<(), NotificationRefusal> {
        let refusal = if !self.enabled {
            Some(NotificationRefusal::Disabled)
        } else if self.unfocused_only && focused {
            Some(NotificationRefusal::Focused)
        } else if self.is_duplicate(notification, now_ms) {
            Some(NotificationRefusal::Duplicate)
        } else if notification.urgency != Urgency::Critical
            && self.sent_in_window(now_ms) >= self.max_per_window
        {
            Some(NotificationRefusal::RateLimited)
        } else {
            None
        };
        match refusal {
            Some(reason) => {
                self.refused += 1;
                Err(reason)
            }
            None => {
                self.sent_ms.push_back(now_ms);
                self.last = Some((notification.summary(), now_ms));
                Ok(())
            }
        }
    }

    fn is_duplicate(&self, notification: &Notification, now_ms: u64) -> bool {
        match &self.last {
            Some((summary, at)) => {
                *summary == notification.summary()
                    && now_ms.saturating_sub(*at) < COALESCE_WINDOW_MS
            }
            None => false,
        }
    }

    fn sent_in_window(&mut self, now_ms: u64) -> usize {
        while let Some(front) = self.sent_ms.front() {
            if now_ms.saturating_sub(*front) >= RATE_WINDOW_MS {
                self.sent_ms.pop_front();
            } else {
                break;
            }
        }
        self.sent_ms.len()
    }
}

/// OSC 9;4 progress state (ConEmu / Windows Terminal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressState {
    /// 0: remove the progress indicator.
    Remove,
    /// 1: normal progress, percent meaningful.
    Normal,
    /// 2: error state.
    Error,
    /// 3: indeterminate (working, no percent).
    Indeterminate,
    /// 4: paused / warning.
    Paused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub state: ProgressState,
    /// 0..=100, clamped; meaningless for Remove/Indeterminate.
    pub percent: u8,
}

impl Progress {
    pub fn is_active(self) -> bool {
        self.state != ProgressState::Remove
    }
    pub fn label(self) -> String {
        match self.state {
            ProgressState::Remove => "progress cleared".to_string(),
            ProgressState::Normal => format!("{}%", self.percent),
            ProgressState::Error => format!("error at {}%", self.percent),
            ProgressState::Indeterminate => "working\u{2026}".to_string(),
            ProgressState::Paused => format!("paused at {}%", self.percent),
        }
    }
}

/// Parse `9;4;<state>[;<percent>]`. Unknown states and
/// non-numeric fields are refused; percent clamps to 100
/// (programs routinely report 101 during rounding).
pub fn parse_progress(payload: &str) -> Option<Progress> {
    let rest = payload.strip_prefix("9;4;")?;
    let mut parts = rest.split(';');
    let state = match parts.next()? {
        "0" => ProgressState::Remove,
        "1" => ProgressState::Normal,
        "2" => ProgressState::Error,
        "3" => ProgressState::Indeterminate,
        "4" => ProgressState::Paused,
        _ => return None,
    };
    let percent = match parts.next() {
        None => 0,
        Some(raw) => {
            if raw.is_empty() || raw.len() > 4 || !raw.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            raw.parse::<u32>().ok()?.min(100) as u8
        }
    };
    if parts.next().is_some() {
        return None;
    }
    Some(Progress { state, percent })
}

/// Which dynamic colour an OSC addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorSlot {
    /// OSC 4 ; index
    Palette(u8),
    /// OSC 10
    Foreground,
    /// OSC 11
    Background,
    /// OSC 12
    Cursor,
    /// OSC 17 (selection background)
    SelectionBackground,
    /// OSC 19 (selection foreground)
    SelectionForeground,
}

impl ColorSlot {
    pub fn osc_number(self) -> u32 {
        match self {
            ColorSlot::Palette(_) => 4,
            ColorSlot::Foreground => 10,
            ColorSlot::Background => 11,
            ColorSlot::Cursor => 12,
            ColorSlot::SelectionBackground => 17,
            ColorSlot::SelectionForeground => 19,
        }
    }
}

/// One parsed colour OSC: set, query, or reset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColorOsc {
    Set {
        slot: ColorSlot,
        color: Rgb,
    },
    Query {
        slot: ColorSlot,
    },
    /// OSC 104 (palette; `None` index = all), 110/111/112/117/119.
    Reset {
        slot: Option<ColorSlot>,
    },
}

/// Parse a colour OSC payload (`4;…`, `10;…`, `104…`, …).
/// OSC 4 may carry several `index;spec` pairs; this returns
/// the first and [`parse_color_osc_all`] returns them all.
pub fn parse_color_osc(payload: &str) -> Option<ColorOsc> {
    parse_color_osc_all(payload).into_iter().next()
}

pub fn parse_color_osc_all(payload: &str) -> Vec<ColorOsc> {
    if payload.len() > 4096 {
        return Vec::new();
    }
    let (number, rest) = match payload.split_once(';') {
        Some((n, rest)) => (n, Some(rest)),
        None => (payload, None),
    };
    let mut out = Vec::new();
    match number {
        "4" => {
            let Some(rest) = rest else { return out };
            let fields: Vec<&str> = rest.split(';').collect();
            // Pairs of index;spec, bounded.
            for pair in fields.chunks(2).take(32) {
                if pair.len() < 2 {
                    break;
                }
                let Ok(index) = pair[0].parse::<u32>() else {
                    continue;
                };
                if index > 255 {
                    continue;
                }
                let slot = ColorSlot::Palette(index as u8);
                if pair[1] == "?" {
                    out.push(ColorOsc::Query { slot });
                } else if let Some(color) = parse_x_color(pair[1]) {
                    out.push(ColorOsc::Set { slot, color });
                }
            }
        }
        "10" | "11" | "12" | "17" | "19" => {
            let slot = match number {
                "10" => ColorSlot::Foreground,
                "11" => ColorSlot::Background,
                "12" => ColorSlot::Cursor,
                "17" => ColorSlot::SelectionBackground,
                _ => ColorSlot::SelectionForeground,
            };
            match rest {
                Some("?") => out.push(ColorOsc::Query { slot }),
                Some(spec) => {
                    if let Some(color) = parse_x_color(spec) {
                        out.push(ColorOsc::Set { slot, color });
                    }
                }
                None => {}
            }
        }
        "104" => match rest {
            None | Some("") => out.push(ColorOsc::Reset { slot: None }),
            Some(index) => {
                if let Ok(index) = index.parse::<u32>() {
                    if index <= 255 {
                        out.push(ColorOsc::Reset {
                            slot: Some(ColorSlot::Palette(index as u8)),
                        });
                    }
                }
            }
        },
        "110" => out.push(ColorOsc::Reset {
            slot: Some(ColorSlot::Foreground),
        }),
        "111" => out.push(ColorOsc::Reset {
            slot: Some(ColorSlot::Background),
        }),
        "112" => out.push(ColorOsc::Reset {
            slot: Some(ColorSlot::Cursor),
        }),
        "117" => out.push(ColorOsc::Reset {
            slot: Some(ColorSlot::SelectionBackground),
        }),
        "119" => out.push(ColorOsc::Reset {
            slot: Some(ColorSlot::SelectionForeground),
        }),
        _ => {}
    }
    out
}

/// Parse an X11 colour specification:
/// `rgb:r/g/b` (1–4 hex digits per component, scaled),
/// `rgbi:r/g/b` (floats 0..=1), `#rgb` / `#rrggbb` /
/// `#rrrgggbbb` / `#rrrrggggbbbb`, or a basic colour name.
/// Anything else (including out-of-range floats and NaN
/// spellings) is `None`.
pub fn parse_x_color(spec: &str) -> Option<Rgb> {
    let spec = spec.trim();
    if spec.len() > 64 || spec.is_empty() {
        return None;
    }
    if let Some(rest) = spec.strip_prefix("rgb:") {
        let mut parts = rest.split('/');
        let r = parse_hex_component(parts.next()?)?;
        let g = parse_hex_component(parts.next()?)?;
        let b = parse_hex_component(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        return Some(Rgb::new(r, g, b));
    }
    if let Some(rest) = spec.strip_prefix("rgbi:") {
        let mut parts = rest.split('/');
        let mut component = || {
            let value: f32 = parts.next()?.parse().ok()?;
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                return None;
            }
            Some((value * 255.0).round() as u8)
        };
        let color = Rgb::new(component()?, component()?, component()?);
        if parts.next().is_some() {
            return None;
        }
        return Some(color);
    }
    if let Some(hex) = spec.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let per = match hex.len() {
            3 => 1,
            6 => 2,
            9 => 3,
            12 => 4,
            _ => return None,
        };
        let component = |idx: usize| parse_hex_component(&hex[idx * per..(idx + 1) * per]);
        return Some(Rgb::new(component(0)?, component(1)?, component(2)?));
    }
    named_color(&spec.to_ascii_lowercase())
}

/// One hex component of 1–4 digits, scaled to 0..=255 the
/// X11 way (value repeated to fill 16 bits, then high byte):
/// `f` → 255, `8` → 0x88, `8080` → 0x80.
fn parse_hex_component(raw: &str) -> Option<u8> {
    if raw.is_empty() || raw.len() > 4 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(raw, 16).ok()?;
    let max = (1u32 << (4 * raw.len())) - 1;
    Some(((value * 255 + max / 2) / max) as u8)
}

fn named_color(name: &str) -> Option<Rgb> {
    Some(match name {
        "black" => Rgb::new(0, 0, 0),
        "red" => Rgb::new(255, 0, 0),
        "green" => Rgb::new(0, 128, 0),
        "lime" => Rgb::new(0, 255, 0),
        "blue" => Rgb::new(0, 0, 255),
        "yellow" => Rgb::new(255, 255, 0),
        "cyan" | "aqua" => Rgb::new(0, 255, 255),
        "magenta" | "fuchsia" => Rgb::new(255, 0, 255),
        "white" => Rgb::new(255, 255, 255),
        "gray" | "grey" => Rgb::new(128, 128, 128),
        "silver" => Rgb::new(192, 192, 192),
        "maroon" => Rgb::new(128, 0, 0),
        "olive" => Rgb::new(128, 128, 0),
        "purple" => Rgb::new(128, 0, 128),
        "teal" => Rgb::new(0, 128, 128),
        "navy" => Rgb::new(0, 0, 128),
        "orange" => Rgb::new(255, 165, 0),
        _ => return None,
    })
}

/// The pane's dynamic colours: defaults from the theme,
/// overrides set by program output, resets back to defaults.
/// Query responses are built from the *effective* colour, so
/// a program that set the background then queries it reads
/// back what it set (the behaviour TUIs test for).
#[derive(Clone, Debug)]
pub struct HostColors {
    defaults: [Rgb; 5],
    overrides: [Option<Rgb>; 5],
    palette: Vec<Option<Rgb>>,
}

impl HostColors {
    /// Defaults in slot order: foreground, background, cursor,
    /// selection background, selection foreground.
    pub fn new(foreground: Rgb, background: Rgb) -> HostColors {
        HostColors {
            defaults: [foreground, background, foreground, background, foreground],
            overrides: [None; 5],
            palette: vec![None; 256],
        }
    }

    /// Correct the default foreground/background (window
    /// scheme) without dropping program-set dynamic colours
    /// or palette overrides.
    pub fn set_defaults(&mut self, foreground: Rgb, background: Rgb) {
        self.defaults[0] = foreground;
        self.defaults[1] = background;
        self.defaults[2] = foreground;
        self.defaults[3] = background;
        self.defaults[4] = foreground;
    }

    fn slot_index(slot: ColorSlot) -> Option<usize> {
        Some(match slot {
            ColorSlot::Foreground => 0,
            ColorSlot::Background => 1,
            ColorSlot::Cursor => 2,
            ColorSlot::SelectionBackground => 3,
            ColorSlot::SelectionForeground => 4,
            ColorSlot::Palette(_) => return None,
        })
    }

    pub fn effective(&self, slot: ColorSlot) -> Option<Rgb> {
        match slot {
            ColorSlot::Palette(index) => self.palette[index as usize],
            slot => {
                let idx = HostColors::slot_index(slot)?;
                Some(self.overrides[idx].unwrap_or(self.defaults[idx]))
            }
        }
    }

    pub fn is_overridden(&self, slot: ColorSlot) -> bool {
        match slot {
            ColorSlot::Palette(index) => self.palette[index as usize].is_some(),
            slot => HostColors::slot_index(slot)
                .map(|idx| self.overrides[idx].is_some())
                .unwrap_or(false),
        }
    }

    /// Apply one parsed colour OSC. Returns the response
    /// bytes for a query (when the colour is known), else
    /// `None`. Palette queries for unset indices stay silent
    /// rather than inventing a colour the theme never chose.
    pub fn apply(&mut self, osc: &ColorOsc) -> Option<Vec<u8>> {
        match *osc {
            ColorOsc::Set { slot, color } => {
                match slot {
                    ColorSlot::Palette(index) => self.palette[index as usize] = Some(color),
                    slot => {
                        if let Some(idx) = HostColors::slot_index(slot) {
                            self.overrides[idx] = Some(color);
                        }
                    }
                }
                None
            }
            ColorOsc::Query { slot } => {
                let color = self.effective(slot)?;
                Some(color_response(slot, color))
            }
            ColorOsc::Reset { slot } => {
                match slot {
                    None => {
                        self.palette.iter_mut().for_each(|c| *c = None);
                    }
                    Some(ColorSlot::Palette(index)) => self.palette[index as usize] = None,
                    Some(slot) => {
                        if let Some(idx) = HostColors::slot_index(slot) {
                            self.overrides[idx] = None;
                        }
                    }
                }
                None
            }
        }
    }

    /// Convenience: parse + apply a whole payload, collecting
    /// any query responses in order.
    pub fn apply_payload(&mut self, payload: &str) -> Vec<u8> {
        let mut responses = Vec::new();
        for osc in parse_color_osc_all(payload) {
            if let Some(response) = self.apply(&osc) {
                responses.extend_from_slice(&response);
            }
        }
        responses
    }

    pub fn reset_all(&mut self) {
        self.overrides = [None; 5];
        self.palette.iter_mut().for_each(|c| *c = None);
    }
}

/// `OSC <n> ; rgb:rrrr/gggg/bbbb BEL` (palette form carries
/// the index: `OSC 4 ; index ; rgb:…`). Components are the
/// 8-bit value repeated to 16 bits, as xterm reports.
pub fn color_response(slot: ColorSlot, color: Rgb) -> Vec<u8> {
    let component = |v: u8| format!("{:02x}{:02x}", v, v);
    let spec = format!(
        "rgb:{}/{}/{}",
        component(color.r),
        component(color.g),
        component(color.b)
    );
    match slot {
        ColorSlot::Palette(index) => format!("\x1b]4;{index};{spec}\x07").into_bytes(),
        slot => format!("\x1b]{};{spec}\x07", slot.osc_number()).into_bytes(),
    }
}

/// OSC 22 pointer-shape request: a shape name (`text`,
/// `pointer`, `wait`, …) or `?` query. Names are sanitised
/// to a conservative alphabet; anything else is refused.
pub fn parse_pointer_shape(payload: &str) -> Option<String> {
    let rest = payload.strip_prefix("22;")?;
    if rest == "?" {
        return Some("?".to_string());
    }
    if rest.is_empty()
        || rest.len() > 32
        || !rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some(rest.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc9_and_777_notifications_sanitised() {
        let n = parse_notification("9;Build finished").unwrap();
        assert_eq!(n.body, "Build finished");
        assert_eq!(n.source, NotificationSource::Osc9);
        let n = parse_notification("777;notify;Tests;42 passed").unwrap();
        assert_eq!(n.title, "Tests");
        assert_eq!(n.body, "42 passed");
        assert_eq!(n.summary(), "Tests \u{2014} 42 passed");
        // Body may contain semicolons.
        let n = parse_notification("777;notify;T;a;b;c").unwrap();
        assert_eq!(n.body, "a;b;c");
        // Not notifications: cwd, progress, title, empty.
        for payload in ["9;9;/home/user", "9;4;1;50", "0;title", "9;", "9;   "] {
            assert_eq!(parse_notification(payload), None, "{payload}");
        }
        // Spoofing characters never survive.
        let n = parse_notification("9;pay\u{202e}load\u{200b}\x1b[31m now").unwrap();
        assert!(!n.body.contains('\u{202e}'));
        assert!(!n.body.contains('\x1b'));
        // Caps hold.
        let long = format!("9;{}", "x".repeat(5000));
        let n = parse_notification(&long).unwrap();
        assert_eq!(n.body.chars().count(), MAX_BODY_CHARS);
    }

    #[test]
    fn osc99_chunked_assembly() {
        let mut assembler = NotificationAssembler::new();
        assert_eq!(assembler.feed_osc99("i=build:d=0:p=title;Build "), None);
        assert_eq!(assembler.feed_osc99("i=build:d=0:p=title;finished"), None);
        assert_eq!(assembler.feed_osc99("i=build:d=0:p=body;in "), None);
        let n = assembler.feed_osc99("i=build:d=1:u=2:p=body;12s").unwrap();
        assert_eq!(n.title, "Build finished");
        assert_eq!(n.body, "in 12s");
        assert_eq!(n.urgency, Urgency::Critical);
        assert_eq!(n.id.as_deref(), Some("build"));
        assert_eq!(assembler.pending_count(), 0);
        // One-shot via parse_notification, base64 payload.
        let encoded = crate::osc52::encode_base64(b"Hello");
        let n = parse_notification(&format!("99;e=1;{encoded}")).unwrap();
        assert_eq!(n.title, "Hello");
        // Close drops a pending assembly.
        assert_eq!(assembler.feed_osc99("i=x:d=0;partial"), None);
        assert_eq!(assembler.feed_osc99("i=x:p=close;"), None);
        assert_eq!(assembler.pending_count(), 0);
        // Assembly flood is bounded.
        for i in 0..100 {
            let _ = assembler.feed_osc99(&format!("i=id{i}:d=0;chunk"));
        }
        assert!(assembler.pending_count() <= MAX_ASSEMBLIES);
        // Icon/query payloads are consumed, not surfaced.
        assert_eq!(assembler.feed_osc99("p=icon;AAAA"), None);
        assert_eq!(assembler.feed_osc99("p=?;"), None);
    }

    #[test]
    fn notification_gate_policy_rate_coalesce() {
        let note = |body: &str, urgency: Urgency| Notification {
            title: String::new(),
            body: body.to_string(),
            source: NotificationSource::Osc9,
            urgency,
            id: None,
        };
        let mut gate = NotificationGate::new();
        // Focused: refused by default policy.
        assert_eq!(
            gate.evaluate(&note("hi", Urgency::Normal), true, 0),
            Err(NotificationRefusal::Focused)
        );
        assert!(gate
            .evaluate(&note("hi", Urgency::Normal), false, 0)
            .is_ok());
        // Identical repeat coalesces.
        assert_eq!(
            gate.evaluate(&note("hi", Urgency::Normal), false, 1000),
            Err(NotificationRefusal::Duplicate)
        );
        // Rate limit after the window allowance.
        for i in 0..DEFAULT_MAX_PER_WINDOW {
            let _ = gate.evaluate(
                &note(&format!("n{i}"), Urgency::Normal),
                false,
                20_000 + i as u64,
            );
        }
        assert_eq!(
            gate.evaluate(&note("overflow", Urgency::Normal), false, 21_000),
            Err(NotificationRefusal::RateLimited)
        );
        // Critical bypasses rate limit, not the disabled switch.
        assert!(gate
            .evaluate(&note("fire", Urgency::Critical), false, 21_001)
            .is_ok());
        gate.enabled = false;
        assert_eq!(
            gate.evaluate(&note("fire2", Urgency::Critical), false, 21_002),
            Err(NotificationRefusal::Disabled)
        );
        assert!(gate.refused_count() >= 3);
        // Window slides: a minute later normal notes pass.
        gate.enabled = true;
        assert!(gate
            .evaluate(&note("later", Urgency::Normal), false, 200_000)
            .is_ok());
    }

    #[test]
    fn progress_parsing() {
        assert_eq!(
            parse_progress("9;4;1;42"),
            Some(Progress {
                state: ProgressState::Normal,
                percent: 42
            })
        );
        assert_eq!(parse_progress("9;4;1;101").unwrap().percent, 100);
        assert_eq!(
            parse_progress("9;4;3").unwrap().state,
            ProgressState::Indeterminate
        );
        assert!(!parse_progress("9;4;0;0").unwrap().is_active());
        assert_eq!(parse_progress("9;4;2;77").unwrap().label(), "error at 77%");
        for bad in ["9;4;9;10", "9;4;1;abc", "9;4;1;10;extra", "9;5;1;10"] {
            assert_eq!(parse_progress(bad), None, "{bad}");
        }
    }

    #[test]
    fn x_color_specs() {
        assert_eq!(parse_x_color("rgb:ff/00/80"), Some(Rgb::new(255, 0, 128)));
        assert_eq!(parse_x_color("rgb:f/0/8"), Some(Rgb::new(255, 0, 136)));
        assert_eq!(
            parse_x_color("rgb:ffff/0000/8080"),
            Some(Rgb::new(255, 0, 128))
        );
        assert_eq!(parse_x_color("rgbi:1/0/0.5"), Some(Rgb::new(255, 0, 128)));
        assert_eq!(parse_x_color("#f08"), Some(Rgb::new(255, 0, 136)));
        assert_eq!(parse_x_color("#ff0080"), Some(Rgb::new(255, 0, 128)));
        assert_eq!(parse_x_color("#ffff00008080"), Some(Rgb::new(255, 0, 128)));
        assert_eq!(parse_x_color("red"), Some(Rgb::new(255, 0, 0)));
        assert_eq!(parse_x_color("GREY"), Some(Rgb::new(128, 128, 128)));
        for bad in [
            "rgb:ff/00",
            "rgb:gg/00/00",
            "rgbi:2/0/0",
            "rgbi:NaN/0/0",
            "#ff00",
            "chartreuse-ish",
            "",
        ] {
            assert_eq!(parse_x_color(bad), None, "{bad}");
        }
    }

    #[test]
    fn host_colors_set_query_reset() {
        let mut colors = HostColors::new(Rgb::new(220, 220, 220), Rgb::new(16, 16, 20));
        // Query answers with the default, xterm 16-bit form.
        let response = colors.apply_payload("11;?");
        assert_eq!(response, b"\x1b]11;rgb:1010/1010/1414\x07");
        // Set then query reads back the set value.
        assert!(colors.apply_payload("11;rgb:ff/ff/ff").is_empty());
        assert_eq!(colors.effective(ColorSlot::Background), Some(Rgb::WHITE));
        assert!(colors.is_overridden(ColorSlot::Background));
        assert_eq!(
            colors.apply_payload("11;?"),
            b"\x1b]11;rgb:ffff/ffff/ffff\x07"
        );
        // Reset restores the default.
        colors.apply_payload("111");
        assert_eq!(
            colors.effective(ColorSlot::Background),
            Some(Rgb::new(16, 16, 20))
        );
        // Palette pairs, query of unset index stays silent.
        assert!(colors.apply_payload("4;1;?").is_empty());
        colors.apply_payload("4;1;rgb:ff/00/00;2;rgb:00/ff/00");
        assert_eq!(
            colors.apply_payload("4;1;?"),
            b"\x1b]4;1;rgb:ffff/0000/0000\x07"
        );
        colors.apply_payload("104;1");
        assert_eq!(colors.effective(ColorSlot::Palette(1)), None);
        assert!(colors.effective(ColorSlot::Palette(2)).is_some());
        colors.apply_payload("104");
        assert_eq!(colors.effective(ColorSlot::Palette(2)), None);
        // Hostile payloads do nothing.
        assert!(colors.apply_payload("11;rgb:zz/zz/zz").is_empty());
        assert!(colors.apply_payload("999;?").is_empty());
        assert_eq!(
            colors.effective(ColorSlot::Background),
            Some(Rgb::new(16, 16, 20))
        );
    }

    #[test]
    fn pointer_shape_names() {
        assert_eq!(parse_pointer_shape("22;text").as_deref(), Some("text"));
        assert_eq!(parse_pointer_shape("22;?").as_deref(), Some("?"));
        assert_eq!(parse_pointer_shape("22;../etc"), None);
        assert_eq!(parse_pointer_shape("22;"), None);
        assert_eq!(parse_pointer_shape("0;title"), None);
    }
}
