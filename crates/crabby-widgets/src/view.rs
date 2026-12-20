//! Per-widget card rendering for the board: header with a
//! drawn vector icon, kind-specific content, and a footer
//! naming the real data source plus scheduler freshness.
//! No emojis anywhere; every icon is painter shapes.
//! Weather shows Open-Meteo current conditions (stale cache
//! labelled stale), media shows the live MPRIS session with
//! capability-gated transport controls; honest stubs /
//! absent media session / absent battery / non-Linux
//! system readout / demo mode render their
//! not-connected state plainly instead of sample data.

use crabby_widgets::media::{format_track_time, MediaState, PlaybackState};
use crabby_widgets::model::{WidgetInstance, WidgetKind};
use crabby_widgets::scheduler::Freshness;
use crabby_widgets::suite_data::{Source, SuiteData};
use crabby_widgets::system::{format_bytes, primary_interface, SystemSnapshot};
use crabby_widgets::time::{
    civil_from_unix, days_in_month, first_weekday_of_month, format_date_long, format_duration_secs,
    format_month_year, format_offset, format_time,
};
use crabby_widgets::weather::WeatherState;
use foundation::{Color, Point, Rect};
use render::Painter;
use ui::ThemeKind;

use crate::chrome::{self, Btn, Hits, Pal, Text, CRAB};

/// Everything a card needs to render one frame.
pub struct CardCtx<'a> {
    pub now_unix: i64,
    pub offset_min: i32,
    pub offset_label: String,
    pub snapshot: &'a SystemSnapshot,
    pub cpu_percent: Option<f32>,
    pub weather: &'a WeatherState,
    pub media: &'a MediaState,
    /// Demo/render: weather/media are labelled not-fetched
    /// and their controls are disabled.
    pub demo: bool,
    /// Scheduler freshness for this widget + its footer label.
    pub freshness: Freshness,
    pub freshness_label: String,
    pub calendar_month_offset: i32,
    pub suite: &'a SuiteData,
    pub edit_mode: bool,
    pub selected: bool,
    pub hover: Point,
}

pub const HEADER_H: f32 = 28.0;
pub const FOOTER_H: f32 = 18.0;

/// Draw one widget card (chrome + content) and register hits.
#[allow(clippy::too_many_arguments)]
pub fn draw_card(
    text: &Text,
    p: &mut Painter,
    rect: Rect,
    widget: &WidgetInstance,
    ctx: &CardCtx,
    kind: ThemeKind,
    pal: &Pal,
    hits: &mut Hits,
) {
    let glass = kind == ThemeKind::Glass;
    chrome::card(p, rect, pal, glass);
    // Per-kind accent: a coloured keyline under the card's top
    // edge and a tinted icon tile, so the board reads as a set
    // of distinct OS widgets rather than identical grey boxes.
    let accent = kind_color(widget.kind);
    p.push_clip(rect);
    p.fill_rect(
        Rect::new(rect.x() + 18.0, rect.y() + 1.0, rect.width() - 36.0, 2.5),
        accent.with_alpha(190),
    );
    p.circle(
        Point::new(rect.x() + rect.width() - 6.0, rect.y() - 30.0),
        64.0,
        accent.with_alpha(20),
    );
    p.pop_clip();
    if ctx.selected {
        p.border(rect, 10.0, 1.8, CRAB);
    }
    // Whole card selects (registered first; controls pushed
    // later win because Hits is topmost-last).
    hits.push(rect, format!("card:{}", widget.id));

    let (x, y, w, h) = (rect.x(), rect.y(), rect.width(), rect.height());
    // Header: icon + title, edit controls on the right.
    let tile = Rect::new(x + 10.0, y + 3.0, 24.0, 24.0);
    p.rounded_rect(tile, 7.0, accent.with_alpha(42));
    p.border(tile, 7.0, 1.0, accent.with_alpha(110));
    draw_icon(
        p,
        widget.kind,
        Point::new(x + 22.0, y + HEADER_H / 2.0 + 1.0),
        accent,
        pal,
    );
    let controls_w = if !ctx.edit_mode {
        0.0
    } else if w < 360.0 {
        204.0
    } else {
        244.0
    };
    let title = text.fit(
        widget.display_title(),
        14.0,
        (w - 48.0 - controls_w).max(30.0),
    );
    text.draw_bold(p, &title, x + 42.0, y + 20.0, 14.0, pal.ink);
    if ctx.edit_mode {
        draw_edit_controls(text, p, rect, widget, ctx, pal, hits);
    }
    p.fill_rect(
        Rect::new(x + 14.0, y + HEADER_H, w - 28.0, 1.0),
        pal.border.with_alpha(160),
    );

    let content = Rect::new(
        x + 16.0,
        y + HEADER_H + 4.0,
        w - 32.0,
        (h - HEADER_H - FOOTER_H - 8.0).max(10.0),
    );
    match widget.kind {
        WidgetKind::Clock => draw_clock(text, p, content, widget, ctx, pal),
        WidgetKind::Calendar => draw_calendar(text, p, content, widget, ctx, pal, hits),
        WidgetKind::Weather => draw_weather(text, p, content, widget, ctx, pal, hits),
        WidgetKind::System => draw_system(text, p, content, ctx, pal),
        WidgetKind::Notes => draw_notes(text, p, content, widget, ctx, pal, hits),
        WidgetKind::Media => draw_media(text, p, content, widget, ctx, pal, hits),
        WidgetKind::Battery => draw_battery(text, p, content, ctx, pal),
        WidgetKind::Network => draw_network(text, p, content, ctx, pal),
    }

    // Footer: the real data source, on every card. A
    // configured sibling suite source replaces the generic
    // label so the card never understates where its data
    // came from (or that it could not be read).
    let source_label: &str = match widget.kind {
        WidgetKind::Weather if ctx.demo => "Demo: weather not fetched",
        WidgetKind::Media if ctx.demo => "Demo: media session not read",
        WidgetKind::Clock if ctx.suite.clock.is_configured() => match &ctx.suite.clock {
            Source::Loaded(_) => "Live local time + Crabby Clock alarms (read-only)",
            _ => "Live local time; Crabby Clock alarms unreadable",
        },
        WidgetKind::Calendar if ctx.suite.calendar.is_configured() => match &ctx.suite.calendar {
            Source::Loaded(_) => "Live local date + calendar ICS (read-only)",
            _ => "Live local date; calendar ICS unreadable",
        },
        WidgetKind::Notes if ctx.suite.notes.is_configured() => match &ctx.suite.notes {
            Source::Loaded(_) => "Crabby Notes store (read-only) + board to-dos",
            _ => "Board to-dos; Crabby Notes store unreadable",
        },
        _ => widget.kind.data_source(),
    };
    // Freshness label (right) comes from the refresh
    // scheduler via the caller: up to date / stale / update
    // failed, with the reading age where one exists.
    let fresh = ctx.freshness_label.clone();
    let fresh_w = text.width(&fresh, 10.5) + 16.0;
    let source = text.fit(source_label, 10.5, (w - 32.0 - fresh_w).max(40.0));
    text.draw(p, &source, x + 16.0, y + h - 6.0, 10.5, pal.faint);
    let dot_color = match ctx.freshness {
        Freshness::Fresh => pal.good,
        Freshness::Stale => pal.warn,
        Freshness::Error => pal.danger,
        Freshness::Static => pal.warn,
    };
    let _ = accent;
    p.circle(
        Point::new(x + w - 16.0 - text.width(&fresh, 10.5) - 8.0, y + h - 10.0),
        3.0,
        dot_color,
    );
    text.draw_right(p, &fresh, x + w - 16.0, y + h - 6.0, 10.5, pal.muted, false);
}

/// Distinct, muted accent per widget kind (drawn shapes and
/// tints only; no emoji, no icon font).
fn kind_color(kind: WidgetKind) -> Color {
    match kind {
        WidgetKind::Clock => CRAB,
        WidgetKind::Calendar => chrome::hex(0xd94f6a),
        WidgetKind::Weather => chrome::hex(0xe8a33d),
        WidgetKind::System => chrome::hex(0x3a9ad9),
        WidgetKind::Notes => chrome::hex(0x2a9d8f),
        WidgetKind::Media => chrome::hex(0x9b5de5),
        WidgetKind::Battery => chrome::hex(0x43aa5b),
        WidgetKind::Network => chrome::hex(0x4cc9c0),
    }
}

fn draw_edit_controls(
    text: &Text,
    p: &mut Painter,
    rect: Rect,
    widget: &WidgetInstance,
    ctx: &CardCtx,
    pal: &Pal,
    hits: &mut Hits,
) {
    // Earlier / Later / Size / Edit / Remove, right-aligned.
    // Narrow (small) cards get compact buttons so the card
    // title is not squeezed out entirely.
    let compact = rect.width() < 360.0;
    let (arrow_w, size_w, edit_w) = if compact {
        (22.0, 44.0, 36.0)
    } else {
        (26.0, 56.0, 42.0)
    };
    let buttons: [(&str, String, f32, Btn); 6] = [
        (
            "<",
            format!("w-move-left:{}", widget.id),
            arrow_w,
            Btn::Normal,
        ),
        (
            ">",
            format!("w-move-right:{}", widget.id),
            arrow_w,
            Btn::Normal,
        ),
        (
            widget.size.label(),
            format!("w-size:{}", widget.id),
            size_w,
            Btn::Op,
        ),
        (
            "Edit",
            format!("w-config:{}", widget.id),
            edit_w,
            Btn::Normal,
        ),
        (
            "Copy",
            format!("w-duplicate:{}", widget.id),
            edit_w,
            Btn::Normal,
        ),
        ("X", format!("w-remove:{}", widget.id), arrow_w, Btn::Danger),
    ];
    let total: f32 = buttons.iter().map(|b| b.2).sum::<f32>() + 5.0 * 4.0;
    let mut bx = rect.x() + rect.width() - 10.0 - total;
    for (label, id, bw, style) in buttons {
        let r = Rect::new(bx, rect.y() + 3.0, bw, 22.0);
        let hover = r.contains(ctx.hover);
        let fill = if hover { pal.card_sel } else { pal.chip };
        p.rounded_rect(r, 6.0, fill);
        p.border(
            r,
            6.0,
            1.0,
            if style == Btn::Danger {
                pal.danger.with_alpha(160)
            } else {
                pal.border
            },
        );
        let color = if style == Btn::Danger {
            pal.danger
        } else {
            pal.ink
        };
        let fitted = text.fit(label, 11.5, bw - 6.0);
        text.draw_center(
            p,
            &fitted,
            r.x() + bw / 2.0,
            r.y() + 15.5,
            11.5,
            color,
            false,
        );
        hits.push(r, id);
        bx += bw + 4.0;
    }
}

/// Drawn vector icon per kind, centered on `c`, ~18px box.
pub fn draw_icon(p: &mut Painter, kind: WidgetKind, c: Point, color: Color, pal: &Pal) {
    match kind {
        WidgetKind::Clock => {
            p.circle_border(c, 8.5, 1.8, color);
            p.line(c, Point::new(c.x, c.y - 5.5), 1.8, color);
            p.line(c, Point::new(c.x + 4.0, c.y + 1.5), 1.8, color);
        }
        WidgetKind::Calendar => {
            let r = Rect::new(c.x - 8.0, c.y - 8.0, 16.0, 16.0);
            p.border(r, 3.0, 1.8, color);
            p.fill_rect(Rect::new(c.x - 8.0, c.y - 8.0, 16.0, 4.5), color);
            for dx in [-4.0, 0.0, 4.0] {
                for dy in [1.5, 5.5] {
                    p.circle(Point::new(c.x + dx, c.y + dy), 1.1, color);
                }
            }
        }
        WidgetKind::Weather => {
            // Sun behind a cloud.
            p.circle(Point::new(c.x - 4.5, c.y - 4.5), 3.6, chrome::hex(0xe8a33d));
            p.circle(Point::new(c.x + 1.0, c.y + 2.5), 5.2, color);
            p.circle(Point::new(c.x + 5.5, c.y + 3.5), 4.0, color);
            p.rounded_rect(Rect::new(c.x - 4.0, c.y + 2.0, 13.0, 5.5), 2.7, color);
        }
        WidgetKind::System => {
            let r = Rect::new(c.x - 6.0, c.y - 6.0, 12.0, 12.0);
            p.border(r, 2.5, 1.8, color);
            p.rounded_rect(Rect::new(c.x - 3.0, c.y - 3.0, 6.0, 6.0), 1.5, color);
            for d in [-4.0, 0.0, 4.0] {
                p.line(
                    Point::new(c.x + d, c.y - 6.0),
                    Point::new(c.x + d, c.y - 9.0),
                    1.6,
                    color,
                );
                p.line(
                    Point::new(c.x + d, c.y + 6.0),
                    Point::new(c.x + d, c.y + 9.0),
                    1.6,
                    color,
                );
                p.line(
                    Point::new(c.x - 6.0, c.y + d),
                    Point::new(c.x - 9.0, c.y + d),
                    1.6,
                    color,
                );
                p.line(
                    Point::new(c.x + 6.0, c.y + d),
                    Point::new(c.x + 9.0, c.y + d),
                    1.6,
                    color,
                );
            }
        }
        WidgetKind::Notes => {
            let r = Rect::new(c.x - 7.0, c.y - 8.5, 14.0, 17.0);
            p.border(r, 2.5, 1.8, color);
            for i in 0..3 {
                let ly = c.y - 3.5 + i as f32 * 4.5;
                p.line(
                    Point::new(c.x - 4.0, ly),
                    Point::new(c.x + if i == 2 { 1.0 } else { 4.0 }, ly),
                    1.6,
                    color,
                );
            }
        }
        WidgetKind::Media => {
            p.circle_border(c, 8.5, 1.8, color);
            p.polygon(
                &[
                    Point::new(c.x - 3.0, c.y - 4.5),
                    Point::new(c.x - 3.0, c.y + 4.5),
                    Point::new(c.x + 5.0, c.y),
                ],
                color,
            );
        }
        WidgetKind::Battery => {
            let r = Rect::new(c.x - 9.0, c.y - 5.0, 16.0, 10.0);
            p.border(r, 2.5, 1.8, color);
            p.rounded_rect(Rect::new(c.x + 7.5, c.y - 2.5, 3.0, 5.0), 1.2, color);
            p.rounded_rect(Rect::new(c.x - 7.0, c.y - 3.0, 8.0, 6.0), 1.5, pal.good);
        }
        WidgetKind::Network => {
            let top = Point::new(c.x, c.y - 7.0);
            let left = Point::new(c.x - 7.0, c.y + 6.0);
            let right = Point::new(c.x + 7.0, c.y + 6.0);
            p.line(top, left, 1.6, color);
            p.line(top, right, 1.6, color);
            p.line(left, right, 1.6, color);
            for pt in [top, left, right] {
                p.circle(pt, 3.0, color);
            }
        }
    }
}

// ---------- clock ----------

fn draw_clock(
    text: &Text,
    p: &mut Painter,
    r: Rect,
    widget: &WidgetInstance,
    ctx: &CardCtx,
    pal: &Pal,
) {
    let civil = civil_from_unix(ctx.now_unix, ctx.offset_min);
    let cfg = &widget.config;
    let time_label = format_time(&civil, cfg.hour12, cfg.show_seconds);
    let date_label = format_date_long(&civil);
    let offset_label = format!("{} · {}", format_offset(ctx.offset_min), ctx.offset_label);
    if r.width() < 240.0 {
        // Small: digital only.
        text.draw_center(
            p,
            &time_label,
            r.x() + r.width() / 2.0,
            r.y() + r.height() / 2.0 + 4.0,
            30.0,
            pal.ink,
            true,
        );
        let date = text.fit(&date_label, 12.0, r.width() - 8.0);
        text.draw_center(
            p,
            &date,
            r.x() + r.width() / 2.0,
            r.y() + r.height() / 2.0 + 28.0,
            12.0,
            pal.muted,
            false,
        );
        return;
    }
    let radius = (r.height() / 2.0 - 6.0).min(86.0);
    let center = Point::new(r.x() + radius + 8.0, r.y() + r.height() / 2.0);
    analog_face(
        text,
        p,
        center,
        radius,
        civil.hour,
        civil.minute,
        civil.second,
        pal,
    );
    let tx = center.x + radius + 26.0;
    let avail = r.x() + r.width() - tx;
    let big = if avail > 230.0 { 46.0 } else { 34.0 };
    let time_fit = text.fit(&time_label, big, avail);
    text.draw_bold(
        p,
        &time_fit,
        tx,
        r.y() + r.height() / 2.0 - 8.0,
        big,
        pal.ink,
    );
    let date = text.fit(&date_label, 14.5, avail);
    text.draw(
        p,
        &date,
        tx,
        r.y() + r.height() / 2.0 + 22.0,
        14.5,
        pal.muted,
    );
    let offset = text.fit(&offset_label, 11.5, avail);
    text.draw(
        p,
        &offset,
        tx,
        r.y() + r.height() / 2.0 + 44.0,
        11.5,
        pal.faint,
    );
    // Next Crabby Clock alarm, when its alarms file is
    // configured. Unreadable is labelled, never hidden.
    let alarm_line = match &ctx.suite.clock {
        Source::Loaded(summary) => match &summary.next {
            Some(next) => {
                let when = match next.days_until {
                    0 => "today".to_string(),
                    1 => "tomorrow".to_string(),
                    d => format!(
                        "{} (in {d} days)",
                        crabby_widgets::time::WEEKDAYS[next.weekday as usize]
                    ),
                };
                Some(format!(
                    "Next alarm: {} at {:02}:{:02} {when}",
                    next.label, next.hour, next.minute
                ))
            }
            None => Some("No enabled Crabby Clock alarms".to_string()),
        },
        Source::Unavailable(_) => Some("Crabby Clock alarms unreadable".to_string()),
        Source::NotConfigured => None,
    };
    if let Some(line) = alarm_line {
        let line = text.fit(&line, 12.5, avail);
        text.draw(
            p,
            &line,
            tx,
            r.y() + r.height() / 2.0 + 66.0,
            12.5,
            pal.muted,
        );
    }
}

fn analog_face(
    text: &Text,
    p: &mut Painter,
    center: Point,
    radius: f32,
    hour: u32,
    minute: u32,
    second: u32,
    pal: &Pal,
) {
    p.circle(center, radius, pal.paper);
    p.circle_border(center, radius, 2.0, pal.border);
    for i in 0..60 {
        let a = i as f32 / 60.0 * std::f32::consts::TAU;
        let (sin, cos) = (a.sin(), a.cos());
        let major = i % 5 == 0;
        let inner = radius - if major { 13.0 } else { 8.0 };
        p.line(
            Point::new(center.x + sin * inner, center.y - cos * inner),
            Point::new(
                center.x + sin * (radius - 5.0),
                center.y - cos * (radius - 5.0),
            ),
            if major { 2.4 } else { 1.1 },
            if major { pal.ink } else { pal.faint },
        );
    }
    if radius > 56.0 {
        for (label, dx, dy) in [
            ("12", 0.0, -1.0),
            ("3", 1.0, 0.0),
            ("6", 0.0, 1.0),
            ("9", -1.0, 0.0),
        ] {
            text.draw_center(
                p,
                label,
                center.x + dx * (radius - 26.0),
                center.y + dy * (radius - 26.0) + 6.0,
                14.0,
                pal.muted,
                true,
            );
        }
    }
    let hand = |p: &mut Painter, frac: f32, len: f32, width: f32, color: Color| {
        let a = frac * std::f32::consts::TAU;
        p.line(
            center,
            Point::new(center.x + a.sin() * len, center.y - a.cos() * len),
            width,
            color,
        );
    };
    hand(
        p,
        ((hour % 12) as f32 + minute as f32 / 60.0) / 12.0,
        radius * 0.52,
        5.5,
        pal.ink,
    );
    hand(
        p,
        (minute as f32 + second as f32 / 60.0) / 60.0,
        radius * 0.74,
        3.6,
        pal.ink,
    );
    hand(p, second as f32 / 60.0, radius * 0.82, 1.8, CRAB);
    p.circle(center, 5.5, CRAB);
    p.circle(center, 2.4, Color::WHITE);
}

// ---------- calendar ----------

fn draw_calendar(
    text: &Text,
    p: &mut Painter,
    r: Rect,
    widget: &WidgetInstance,
    ctx: &CardCtx,
    pal: &Pal,
    hits: &mut Hits,
) {
    let today = civil_from_unix(ctx.now_unix, ctx.offset_min);
    // Apply the month offset to (year, month).
    let total = today.year * 12 + (today.month as i64 - 1) + ctx.calendar_month_offset as i64;
    let year = total.div_euclid(12);
    let month = (total.rem_euclid(12) + 1) as u32;
    let is_current = year == today.year && month == today.month;

    text.draw_bold(
        p,
        &format_month_year(year, month),
        r.x(),
        r.y() + 15.0,
        14.5,
        pal.ink,
    );
    // Prev / Today / Next navigation.
    let nav: [(&str, String, f32); 3] = [
        ("<", format!("cal-prev:{}", widget.id), 26.0),
        ("Today", format!("cal-today:{}", widget.id), 68.0),
        (">", format!("cal-next:{}", widget.id), 26.0),
    ];
    let mut bx = r.x() + r.width() - 128.0;
    for (label, id, bw) in nav {
        let br = Rect::new(bx, r.y() - 2.0, bw, 22.0);
        let style = if label == "Today" && is_current {
            Btn::Selected
        } else {
            Btn::Normal
        };
        chrome::button(text, p, br, label, style, pal, br.contains(ctx.hover), 11.5);
        hits.push(br, id);
        bx += bw + 4.0;
    }

    let grid_y = r.y() + 21.0;
    let col_w = r.width() / 7.0;
    // Upcoming-events strip (calendar ICS) reserves the
    // bottom of the card; the month grid shrinks to fit
    // instead of overlapping it.
    // Medium cards only have room for a one-line strip;
    // taller cards get the second honesty line too.
    let strip_h = if !ctx.suite.calendar.is_configured() {
        0.0
    } else if r.height() > 140.0 {
        40.0
    } else {
        24.0
    };
    let row_h = ((r.y() + r.height() - strip_h - grid_y - 12.0) / 6.0).max(9.0);
    for (i, label) in ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"]
        .iter()
        .enumerate()
    {
        text.draw_center(
            p,
            label,
            r.x() + col_w * i as f32 + col_w / 2.0,
            grid_y + 10.0,
            10.5,
            pal.faint,
            true,
        );
    }
    let first = first_weekday_of_month(year, month) as usize;
    let days = days_in_month(year, month);
    for day in 1..=days {
        let idx = first + (day - 1) as usize;
        let (col, row) = (idx % 7, idx / 7);
        let cx = r.x() + col_w * col as f32 + col_w / 2.0;
        let cy = grid_y + 12.0 + row_h * row as f32 + row_h / 2.0;
        let is_today = is_current && day == today.day;
        // Day numerals shrink with the row height (the
        // upcoming-events strip compresses the grid on
        // medium cards) instead of overlapping each other.
        let day_font = row_h.min(11.5).max(8.5);
        if is_today {
            p.circle(
                Point::new(cx, cy),
                (row_h / 2.0 - 1.0).clamp(5.0, 10.0),
                CRAB,
            );
        }
        text.draw_center(
            p,
            &day.to_string(),
            cx,
            cy + day_font * 0.36,
            day_font,
            if is_today {
                Color::WHITE
            } else if col == 0 || col == 6 {
                pal.muted
            } else {
                pal.ink
            },
            is_today,
        );
    }
    if ctx.suite.calendar.is_configured() {
        let strip_y = r.y() + r.height() - strip_h + 6.0;
        p.fill_rect(
            Rect::new(r.x(), strip_y - 6.0, r.width(), 1.0),
            pal.border.with_alpha(160),
        );
        let line = match &ctx.suite.calendar {
            Source::Loaded(summary) => match summary.upcoming.first() {
                Some(ev) => {
                    let c = civil_from_unix(ev.start_unix, ctx.offset_min);
                    if ev.all_day {
                        format!(
                            "Next: {} · {} {} {} (all day)",
                            ev.title,
                            crabby_widgets::time::WEEKDAYS_SHORT[c.weekday as usize],
                            c.day,
                            &crabby_widgets::time::MONTHS[(c.month - 1) as usize][..3]
                        )
                    } else {
                        format!(
                            "Next: {} · {} {} {} {:02}:{:02}",
                            ev.title,
                            crabby_widgets::time::WEEKDAYS_SHORT[c.weekday as usize],
                            c.day,
                            &crabby_widgets::time::MONTHS[(c.month - 1) as usize][..3],
                            c.hour,
                            c.minute
                        )
                    }
                }
                None => "No upcoming events in the calendar file".to_string(),
            },
            Source::Unavailable(_) => "Calendar ICS unreadable".to_string(),
            Source::NotConfigured => String::new(),
        };
        let line = if strip_h <= 24.0 {
            match &ctx.suite.calendar {
                Source::Loaded(summary) if summary.recurring_series > 0 => {
                    format!("{line} (+{} recurring)", summary.recurring_series)
                }
                _ => line,
            }
        } else {
            line
        };
        let line = text.fit(&line, 12.0, r.width() - 4.0);
        text.draw(p, &line, r.x(), strip_y + 8.0, 12.0, pal.ink);
        if strip_h > 24.0 {
            if let Source::Loaded(summary) = &ctx.suite.calendar {
                let mut notes = Vec::new();
                if summary.recurring_series > 0 {
                    notes.push(format!(
                        "{} recurring series not expanded",
                        summary.recurring_series
                    ));
                }
                if summary.tz_unresolved > 0 {
                    notes.push(format!(
                        "{} named-timezone events skipped",
                        summary.tz_unresolved
                    ));
                }
                if !notes.is_empty() {
                    let note = text.fit(&notes.join(" · "), 10.5, r.width() - 4.0);
                    text.draw(p, &note, r.x(), strip_y + 24.0, 10.5, pal.faint);
                }
            }
        }
    }
}

// ---------- weather (Open-Meteo current conditions) ----------

fn draw_weather(
    text: &Text,
    p: &mut Painter,
    r: Rect,
    widget: &WidgetInstance,
    ctx: &CardCtx,
    pal: &Pal,
    hits: &mut Hits,
) {
    // Sun behind a cloud, drawn larger than the header icon.
    p.circle(
        Point::new(r.x() + 13.0, r.y() + 15.0),
        7.0,
        chrome::hex(0xe8a33d),
    );
    p.circle(Point::new(r.x() + 24.0, r.y() + 28.0), 10.0, pal.faint);
    p.circle(Point::new(r.x() + 35.0, r.y() + 31.0), 8.0, pal.faint);
    p.rounded_rect(
        Rect::new(r.x() + 12.0, r.y() + 27.0, 30.0, 11.0),
        5.5,
        pal.faint,
    );
    // Resolved place label from the provider when we have a
    // reading (a fuzzy geocode match stays visible); else the
    // configured place.
    let configured = widget.config.location.trim();
    let place = match ctx.weather.reading() {
        Some(reading) => reading.location.clone(),
        None if configured.is_empty() => "No place set".to_string(),
        None => configured.to_string(),
    };
    let narrow = r.width() < 400.0;
    let (units_w, place_w, refresh_w) = if narrow {
        (52.0, 64.0, 80.0)
    } else {
        (118.0, 72.0, 88.0)
    };
    let chips_w = units_w + place_w + refresh_w + 16.0;
    let place_label = text.fit(&place, 15.0, (r.width() - 46.0 - chips_w).max(40.0));
    text.draw_bold(p, &place_label, r.x() + 46.0, r.y() + 20.0, 15.0, pal.ink);
    let headline_color = if ctx.weather.reading().is_some() && !ctx.weather.is_stale() {
        pal.muted
    } else {
        pal.warn
    };
    text.draw(
        p,
        &ctx.weather.headline(),
        r.x() + 46.0,
        r.y() + 40.0,
        12.5,
        headline_color,
    );
    // Units / Place / Refresh chips.
    let units = if widget.config.units_celsius {
        if narrow {
            "°C"
        } else {
            "Celsius"
        }
    } else if narrow {
        "°F"
    } else {
        "Fahrenheit"
    };
    let mut chip_x = r.x() + r.width() - chips_w;
    for (label, id, w, style) in [
        (units, format!("w-units:{}", widget.id), units_w, Btn::Op),
        (
            "Place",
            format!("w-config:{}", widget.id),
            place_w,
            Btn::Normal,
        ),
        (
            "Refresh",
            format!("w-refresh:{}", widget.id),
            refresh_w,
            Btn::Normal,
        ),
    ] {
        let chip = Rect::new(chip_x, r.y(), w, 24.0);
        chrome::button(
            text,
            p,
            chip,
            label,
            style,
            pal,
            chip.contains(ctx.hover),
            12.0,
        );
        hits.push(chip, id);
        chip_x += w + 8.0;
    }

    match ctx.weather.reading() {
        Some(reading) => {
            // Big temperature + humidity/wind metrics.
            let temp = reading.temp_label(widget.config.units_celsius);
            text.draw_bold(p, &temp, r.x(), r.y() + 86.0, 34.0, pal.ink);
            let mx = r.x() + text.width(&temp, 34.0) + 22.0;
            let mut metrics: Vec<String> = Vec::new();
            if let Some(h) = reading.humidity_percent {
                metrics.push(format!("Humidity {h}%"));
            }
            if let Some(w) = reading.wind_kmh {
                metrics.push(format!("Wind {w:.0} km/h"));
            }
            metrics.push(reading.freshness_label(ctx.now_unix));
            for (i, line) in metrics.iter().enumerate() {
                let fitted = text.fit(line, 12.5, (r.x() + r.width() - mx).max(40.0));
                text.draw(
                    p,
                    &fitted,
                    mx,
                    r.y() + 62.0 + i as f32 * 17.0,
                    12.5,
                    pal.muted,
                );
            }
            if r.height() > 105.0 {
                // Current conditions only: say what is not
                // fetched rather than implying a forecast.
                let note = if ctx.weather.is_stale() {
                    text.fit(&ctx.weather.detail(), 11.5, r.width() - 4.0)
                } else {
                    "Hourly forecast and alerts are not fetched; current conditions only."
                        .to_string()
                };
                let note = text.fit(&note, 11.5, r.width() - 4.0);
                text.draw(p, &note, r.x(), r.y() + r.height() - 4.0, 11.5, pal.faint);
            }
        }
        None => {
            let lines = text.wrap(&ctx.weather.detail(), 12.5, r.width() - 4.0, 3);
            for (i, line) in lines.iter().enumerate() {
                text.draw(
                    p,
                    line,
                    r.x(),
                    r.y() + 66.0 + i as f32 * 17.0,
                    12.5,
                    pal.muted,
                );
            }
        }
    }
}

// ---------- system ----------

fn meter(
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    label: &str,
    value: &str,
    frac: Option<f32>,
    pal: &Pal,
) {
    text.draw_bold(p, label, x, y + 11.0, 12.0, pal.muted);
    text.draw_right(p, value, x + w, y + 11.0, 12.0, pal.ink, false);
    let bar = Rect::new(x, y + 16.0, w, 8.0);
    p.rounded_rect(bar, 4.0, pal.chip);
    if let Some(frac) = frac {
        let frac = frac.clamp(0.0, 1.0);
        if frac > 0.01 {
            let color = if frac > 0.9 {
                pal.danger
            } else if frac > 0.75 {
                pal.warn
            } else {
                CRAB
            };
            p.rounded_rect(Rect::new(x, y + 16.0, (w * frac).max(8.0), 8.0), 4.0, color);
        }
    }
}

fn draw_system(text: &Text, p: &mut Painter, r: Rect, ctx: &CardCtx, pal: &Pal) {
    let snap = ctx.snapshot;
    if snap.cpu_times.is_none() && snap.memory.is_none() {
        let lines = text.wrap(&snap.source_note, 12.5, r.width() - 4.0, 4);
        for (i, line) in lines.iter().enumerate() {
            text.draw(
                p,
                line,
                r.x(),
                r.y() + 18.0 + i as f32 * 17.0,
                12.5,
                pal.muted,
            );
        }
        return;
    }
    let cpu_value = match ctx.cpu_percent {
        Some(v) => format!("{v:.0}%"),
        None => "sampling…".into(),
    };
    meter(
        text,
        p,
        r.x(),
        r.y(),
        r.width(),
        "CPU",
        &cpu_value,
        ctx.cpu_percent.map(|v| v / 100.0),
        pal,
    );
    if let Some(mem) = snap.memory {
        let value = format!(
            "{} of {} · {:.0}%",
            format_bytes(mem.used_kb() * 1024),
            format_bytes(mem.total_kb * 1024),
            mem.used_percent()
        );
        meter(
            text,
            p,
            r.x(),
            r.y() + 34.0,
            r.width(),
            "Memory",
            &value,
            Some(mem.used_percent() / 100.0),
            pal,
        );
    }
    if let Some((load1, _, _)) = snap.load {
        let cores = snap.cpu_count.max(1) as f32;
        meter(
            text,
            p,
            r.x(),
            r.y() + 68.0,
            r.width(),
            "Load (1 min)",
            &format!("{load1:.2}"),
            Some((load1 / cores).min(1.0)),
            pal,
        );
    }
    let mut facts = Vec::new();
    if snap.cpu_count > 0 {
        facts.push(format!("{} cores", snap.cpu_count));
    }
    if let Some((a, b, c)) = snap.load {
        facts.push(format!("load {a:.2} {b:.2} {c:.2}"));
    }
    if let Some(up) = snap.uptime_secs {
        facts.push(format!("up {}", format_duration_secs(up as i64)));
    }
    let facts = text.fit(&facts.join("  ·  "), 12.0, r.width() - 4.0);
    text.draw(p, &facts, r.x(), r.y() + r.height() - 4.0, 12.0, pal.muted);
}

// ---------- notes / to-do ----------

fn draw_notes(
    text: &Text,
    p: &mut Painter,
    r: Rect,
    widget: &WidgetInstance,
    ctx: &CardCtx,
    pal: &Pal,
    hits: &mut Hits,
) {
    let cfg = &widget.config;
    let mut y = r.y() + 15.0;
    // Crabby Notes store (read-only) when configured: count
    // plus recent titles. Board note/to-dos follow below and
    // shrink to the remaining rows instead of overlapping.
    match &ctx.suite.notes {
        Source::Loaded(summary) => {
            let head = text.fit(
                &format!(
                    "Crabby Notes: {} active{}",
                    summary.active,
                    if summary.pinned > 0 {
                        format!(", {} pinned", summary.pinned)
                    } else {
                        String::new()
                    }
                ),
                12.5,
                r.width() - 4.0,
            );
            text.draw_bold(p, &head, r.x(), y, 12.5, pal.muted);
            y += 18.0;
            let title_budget = if cfg.note.trim().is_empty() && cfg.todos.is_empty() {
                2
            } else {
                1
            };
            for title in summary.recent_titles.iter().take(title_budget) {
                if y > r.y() + r.height() - 24.0 {
                    break;
                }
                let line = text.fit(&format!("- {title}"), 12.5, r.width() - 4.0);
                text.draw(p, &line, r.x(), y, 12.5, pal.ink);
                y += 17.0;
            }
            y += 4.0;
        }
        Source::Unavailable(_) => {
            text.draw(p, "Crabby Notes store unreadable", r.x(), y, 12.5, pal.warn);
            y += 22.0;
        }
        Source::NotConfigured => {}
    }
    if !cfg.note.trim().is_empty() && y < r.y() + r.height() - 10.0 {
        for line in text.wrap(cfg.note.trim(), 13.0, r.width() - 4.0, 2) {
            text.draw(p, &line, r.x(), y, 13.0, pal.ink);
            y += 18.0;
        }
        y += 2.0;
    }
    if cfg.todos.is_empty() {
        let hint = if cfg.note.trim().is_empty() && !ctx.suite.notes.is_configured() {
            "No note or to-dos yet."
        } else {
            "No board to-dos."
        };
        text.draw(p, hint, r.x(), y, 12.5, pal.muted);
        text.draw(
            p,
            "Use Edit on this card to add some.",
            r.x(),
            y + 18.0,
            12.5,
            pal.faint,
        );
        return;
    }
    let max_rows = (((r.y() + r.height() - y) / 24.0).floor() as usize).max(1);
    let shown = cfg.todos.len().min(max_rows);
    for (i, todo) in cfg.todos.iter().take(shown).enumerate() {
        let row = Rect::new(r.x(), y - 13.0, r.width(), 24.0);
        let box_r = Rect::new(r.x(), y - 12.0, 16.0, 16.0);
        if todo.done {
            p.rounded_rect(box_r, 4.0, pal.good);
            // Check mark.
            p.line(
                Point::new(box_r.x() + 3.5, box_r.y() + 8.5),
                Point::new(box_r.x() + 6.5, box_r.y() + 11.5),
                2.0,
                Color::WHITE,
            );
            p.line(
                Point::new(box_r.x() + 6.5, box_r.y() + 11.5),
                Point::new(box_r.x() + 12.5, box_r.y() + 4.0),
                2.0,
                Color::WHITE,
            );
        } else {
            p.border(box_r, 4.0, 1.6, pal.faint);
        }
        let label = text.fit(&todo.text, 13.0, r.width() - 30.0);
        text.draw(
            p,
            &label,
            r.x() + 24.0,
            y,
            13.0,
            if todo.done { pal.faint } else { pal.ink },
        );
        if todo.done {
            let w = text.width(&label, 13.0);
            p.line(
                Point::new(r.x() + 24.0, y - 4.0),
                Point::new(r.x() + 24.0 + w, y - 4.0),
                1.2,
                pal.faint,
            );
        }
        hits.push(row, format!("todo-toggle:{}:{}", widget.id, i));
        y += 24.0;
    }
    let _ = ctx;
    if cfg.todos.len() > shown {
        text.draw(
            p,
            &format!("+ {} more in Edit", cfg.todos.len() - shown),
            r.x() + 24.0,
            y,
            11.5,
            pal.faint,
        );
    }
}

// ---------- media (MPRIS now-playing) ----------

fn draw_media(
    text: &Text,
    p: &mut Painter,
    r: Rect,
    widget: &WidgetInstance,
    ctx: &CardCtx,
    pal: &Pal,
    hits: &mut Hits,
) {
    // Disc artwork placeholder: drawn rings, not a fake cover
    // (MPRIS art URLs are not fetched).
    let disc = Point::new(r.x() + 30.0, r.y() + 34.0);
    p.circle(disc, 28.0, pal.chip);
    p.circle_border(disc, 28.0, 1.5, pal.border);
    p.circle_border(disc, 18.0, 1.2, pal.border);
    p.circle(disc, 6.0, CRAB.with_alpha(160));
    p.circle(disc, 2.4, pal.paper);

    let session = ctx.media.session();
    let tx = r.x() + 70.0;
    let avail = r.x() + r.width() - tx;
    let headline = text.fit(&ctx.media.headline(), 15.5, avail);
    text.draw_bold(p, &headline, tx, r.y() + 24.0, 15.5, pal.ink);
    let lines = text.wrap(&ctx.media.detail(), 12.0, avail, 2);
    for (i, line) in lines.iter().enumerate() {
        text.draw(p, line, tx, r.y() + 44.0 + i as f32 * 16.0, 12.0, pal.muted);
    }

    // Progress bar + times when the player reported them.
    // Clicking the bar seeks (SetPosition) when the player
    // advertises CanSeek and sent a track id; the bar is
    // split into strips so the click position survives the
    // id-only hit system.
    let bar_y = r.y() + r.height() - 46.0;
    if let Some(s) = session {
        if let (Some(pos), Some(dur)) = (s.position_secs, s.duration_secs) {
            if dur > 0.0 {
                text.draw(
                    p,
                    &format_track_time(pos),
                    r.x(),
                    bar_y - 4.0,
                    11.0,
                    pal.faint,
                );
                text.draw_right(
                    p,
                    &format_track_time(dur),
                    r.x() + r.width(),
                    bar_y - 4.0,
                    11.0,
                    pal.faint,
                    false,
                );
                let bar = Rect::new(r.x(), bar_y, r.width(), 6.0);
                p.rounded_rect(bar, 3.0, pal.chip);
                if let Some(frac) = s.progress() {
                    if frac > 0.01 {
                        p.rounded_rect(
                            Rect::new(r.x(), bar_y, (r.width() * frac).max(6.0), 6.0),
                            3.0,
                            CRAB.with_alpha(200),
                        );
                    }
                }
                if s.can_seek && s.track_id.is_some() && !ctx.demo {
                    let strips = 20usize;
                    let strip_w = r.width() / strips as f32;
                    for i in 0..strips {
                        let strip =
                            Rect::new(r.x() + i as f32 * strip_w, bar_y - 6.0, strip_w, 18.0);
                        // Centre of the strip, in permille.
                        let permille = (i * 1000 / strips) + 500 / strips;
                        hits.push(strip, format!("media-seekpos:{}:{permille}", widget.id));
                    }
                }
            }
        }
    }

    // Transport controls, enabled per advertised capability.
    // Disabled controls are grey and register no hit, so a
    // click can never pretend to have worked.
    let cy = r.y() + r.height() - 16.0;
    let cx = r.x() + r.width() / 2.0;
    let enabled = |ok: bool| ok && !ctx.demo;
    let can_prev = enabled(session.is_some_and(|s| s.can_go_previous));
    let can_next = enabled(session.is_some_and(|s| s.can_go_next));
    let can_play_pause = enabled(session.is_some_and(|s| s.can_play_pause()));
    let can_seek = enabled(session.is_some_and(|s| s.can_seek));
    let can_stop = enabled(session.is_some_and(|s| s.state != PlaybackState::Stopped));
    let color = |ok: bool| {
        if ok {
            pal.ink
        } else {
            pal.faint.with_alpha(130)
        }
    };
    // Previous / next track.
    for (sign, ok, id) in [
        (-1.0f32, can_prev, format!("media-prev:{}", widget.id)),
        (1.0f32, can_next, format!("media-next:{}", widget.id)),
    ] {
        let bx = cx + sign * 112.0;
        p.polygon(
            &[
                Point::new(bx - sign * 6.0, cy - 7.0),
                Point::new(bx - sign * 6.0, cy + 7.0),
                Point::new(bx + sign * 6.0, cy),
            ],
            color(ok),
        );
        p.fill_rect(
            Rect::new(bx + sign * 7.0 - 1.5, cy - 7.0, 3.0, 14.0),
            color(ok),
        );
        if ok {
            hits.push(Rect::new(bx - 14.0, cy - 14.0, 28.0, 28.0), id);
        }
    }
    // Seek -10s / +10s.
    for (sign, label, id) in [
        (-1.0f32, "-10s", format!("media-seek-back:{}", widget.id)),
        (1.0f32, "+10s", format!("media-seek-fwd:{}", widget.id)),
    ] {
        let bx = cx + sign * 64.0;
        let chip = Rect::new(bx - 34.0, cy - 11.0, 68.0, 22.0);
        chrome::button(
            text,
            p,
            chip,
            label,
            Btn::Op,
            pal,
            can_seek && chip.contains(ctx.hover),
            11.0,
        );
        if can_seek {
            hits.push(chip, id);
        }
    }
    // Play/pause: icon reflects the reported state.
    p.circle(Point::new(cx, cy), 15.0, pal.chip);
    p.circle_border(
        Point::new(cx, cy),
        15.0,
        1.2,
        if can_play_pause { CRAB } else { pal.border },
    );
    if session.is_some_and(|s| s.state == PlaybackState::Playing) {
        p.fill_rect(
            Rect::new(cx - 6.0, cy - 7.0, 4.0, 14.0),
            color(can_play_pause),
        );
        p.fill_rect(
            Rect::new(cx + 2.0, cy - 7.0, 4.0, 14.0),
            color(can_play_pause),
        );
    } else {
        p.polygon(
            &[
                Point::new(cx - 4.0, cy - 7.0),
                Point::new(cx - 4.0, cy + 7.0),
                Point::new(cx + 7.0, cy),
            ],
            color(can_play_pause),
        );
    }
    if can_play_pause {
        hits.push(
            Rect::new(cx - 16.0, cy - 16.0, 32.0, 32.0),
            format!("media-playpause:{}", widget.id),
        );
    }
    // Stop, at the right edge.
    let stop_chip = Rect::new(r.x() + r.width() - 68.0, cy - 11.0, 68.0, 22.0);
    chrome::button(
        text,
        p,
        stop_chip,
        "Stop",
        Btn::Op,
        pal,
        can_stop && stop_chip.contains(ctx.hover),
        11.0,
    );
    if can_stop {
        hits.push(stop_chip, format!("media-stop:{}", widget.id));
    }
    if session.is_none() {
        text.draw(p, "controls disabled", r.x(), cy + 4.0, 11.0, pal.faint);
    } else if !ctx.media.controls_enabled() {
        text.draw(
            p,
            "no controls advertised",
            r.x(),
            cy + 4.0,
            11.0,
            pal.faint,
        );
    }
}

// ---------- battery ----------

fn draw_battery(text: &Text, p: &mut Painter, r: Rect, ctx: &CardCtx, pal: &Pal) {
    match ctx.snapshot.batteries.first() {
        Some(batt) => {
            text.draw_bold(
                p,
                &format!("{}%", batt.percent),
                r.x(),
                r.y() + 38.0,
                36.0,
                pal.ink,
            );
            let state = if batt.is_charging() {
                "Charging"
            } else if batt.is_full() {
                "Full"
            } else {
                batt.status.as_str()
            };
            text.draw(p, state, r.x(), r.y() + 60.0, 13.0, pal.muted);
            // Charge bar.
            let bar = Rect::new(r.x(), r.y() + 70.0, r.width(), 10.0);
            p.rounded_rect(bar, 5.0, pal.chip);
            let frac = batt.percent as f32 / 100.0;
            let color = if batt.percent <= 15 {
                pal.danger
            } else if batt.percent <= 30 {
                pal.warn
            } else {
                pal.good
            };
            if frac > 0.01 {
                p.rounded_rect(
                    Rect::new(r.x(), r.y() + 70.0, (r.width() * frac).max(10.0), 10.0),
                    5.0,
                    color,
                );
            }
            let name = text.fit(&batt.name, 11.5, r.width());
            text.draw(p, &name, r.x(), r.y() + 98.0, 11.5, pal.faint);
        }
        None => {
            draw_icon(
                p,
                WidgetKind::Battery,
                Point::new(r.x() + 16.0, r.y() + 18.0),
                pal.faint,
                pal,
            );
            text.draw_bold(
                p,
                "No battery found",
                r.x() + 38.0,
                r.y() + 24.0,
                14.5,
                pal.ink,
            );
            let detail = if cfg!(target_os = "linux") {
                "This machine reports no battery in /sys/class/power_supply \
                 (typical for a desktop or VM), so no charge level is shown."
            } else {
                "Battery readout is not wired up on this platform yet \
                 (Linux /sys backend only), so no charge level is shown."
            };
            let lines = text.wrap(detail, 12.0, r.width() - 4.0, 4);
            for (i, line) in lines.iter().enumerate() {
                text.draw(
                    p,
                    line,
                    r.x(),
                    r.y() + 50.0 + i as f32 * 16.0,
                    12.0,
                    pal.muted,
                );
            }
        }
    }
}

// ---------- network ----------

fn draw_network(text: &Text, p: &mut Painter, r: Rect, ctx: &CardCtx, pal: &Pal) {
    let ifaces = &ctx.snapshot.interfaces;
    match primary_interface(ifaces) {
        Some(iface) => {
            let name = text.fit(&iface.name, 16.0, r.width() - 70.0);
            text.draw_bold(p, &name, r.x(), r.y() + 20.0, 16.0, pal.ink);
            text.draw_right(
                p,
                &format!("{} interfaces", ifaces.len()),
                r.x() + r.width(),
                r.y() + 20.0,
                11.5,
                pal.faint,
                false,
            );
            // Received / sent totals since boot (counters, not rates).
            let rows = [
                ("Received", iface.rx_bytes, true),
                ("Sent", iface.tx_bytes, false),
            ];
            for (i, (label, bytes, down)) in rows.iter().enumerate() {
                let y = r.y() + 48.0 + i as f32 * 28.0;
                // Arrow: down for received, up for sent.
                let ax = r.x() + 8.0;
                if *down {
                    p.line(
                        Point::new(ax, y - 10.0),
                        Point::new(ax, y - 1.0),
                        2.0,
                        pal.good,
                    );
                    p.polygon(
                        &[
                            Point::new(ax - 4.5, y - 5.0),
                            Point::new(ax + 4.5, y - 5.0),
                            Point::new(ax, y + 1.0),
                        ],
                        pal.good,
                    );
                } else {
                    p.line(Point::new(ax, y - 1.0), Point::new(ax, y - 10.0), 2.0, CRAB);
                    p.polygon(
                        &[
                            Point::new(ax - 4.5, y - 6.0),
                            Point::new(ax + 4.5, y - 6.0),
                            Point::new(ax, y - 12.0),
                        ],
                        CRAB,
                    );
                }
                text.draw(p, label, r.x() + 22.0, y, 12.5, pal.muted);
                text.draw_right(
                    p,
                    &format_bytes(*bytes),
                    r.x() + r.width(),
                    y,
                    13.5,
                    pal.ink,
                    true,
                );
            }
            text.draw(
                p,
                "Totals since boot, not a live rate.",
                r.x(),
                r.y() + r.height() - 2.0,
                11.0,
                pal.faint,
            );
        }
        None => {
            text.draw_bold(p, "No interface data", r.x(), r.y() + 24.0, 14.5, pal.ink);
            let detail = if cfg!(target_os = "linux") {
                "No non-loopback interface was found in /proc/net/dev."
            } else {
                "Network readout is not wired up on this platform yet \
                 (Linux /proc backend only)."
            };
            let lines = text.wrap(detail, 12.0, r.width() - 4.0, 4);
            for (i, line) in lines.iter().enumerate() {
                text.draw(
                    p,
                    line,
                    r.x(),
                    r.y() + 50.0 + i as f32 * 16.0,
                    12.0,
                    pal.muted,
                );
            }
        }
    }
}
