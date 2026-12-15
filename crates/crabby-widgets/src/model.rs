//! Desktop widget models: board placement, clock, calendar,
//! weather (labelled sample stub — no weather service is wired),
//! system stats (Linux `/proc` memory/uptime where available,
//! labelled sample data otherwise) and a notes widget.
//!
//! Everything here is UI-free and deterministic: state machines
//! take `now` explicitly so tests never depend on the wall clock.

use crate::time::{civil_from_unix, days_from_civil, format_time, weekday_from_days, Civil};

// ---------- widget kinds, sizes, catalog ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WidgetKind {
    Clock,
    Calendar,
    Weather,
    SystemStats,
    Notes,
}

impl WidgetKind {
    pub const ALL: [WidgetKind; 5] = [
        WidgetKind::Clock,
        WidgetKind::Calendar,
        WidgetKind::Weather,
        WidgetKind::SystemStats,
        WidgetKind::Notes,
    ];
    pub fn label(self) -> &'static str {
        match self {
            WidgetKind::Clock => "Clock",
            WidgetKind::Calendar => "Calendar",
            WidgetKind::Weather => "Weather",
            WidgetKind::SystemStats => "System stats",
            WidgetKind::Notes => "Notes",
        }
    }
    pub fn slug(self) -> &'static str {
        match self {
            WidgetKind::Clock => "clock",
            WidgetKind::Calendar => "calendar",
            WidgetKind::Weather => "weather",
            WidgetKind::SystemStats => "stats",
            WidgetKind::Notes => "notes",
        }
    }
    pub fn from_slug(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.slug() == s)
    }
    pub fn description(self) -> &'static str {
        match self {
            WidgetKind::Clock => "Analog face and digital time with date",
            WidgetKind::Calendar => "Month grid with today highlighted",
            WidgetKind::Weather => "Conditions and forecast (sample stub)",
            WidgetKind::SystemStats => "CPU, memory, disk and battery meters",
            WidgetKind::Notes => "A sticky note kept on the desktop",
        }
    }
    pub fn default_size(self) -> WidgetSize {
        match self {
            WidgetKind::Calendar => WidgetSize::Large,
            _ => WidgetSize::Wide,
        }
    }
    /// Suggested refresh cadence; the GUI ticks at 250 ms and each
    /// widget decides whether its data is due.
    pub fn refresh_secs(self) -> i64 {
        match self {
            WidgetKind::Clock => 1,
            WidgetKind::Calendar => 60,
            WidgetKind::Weather => 1800,
            WidgetKind::SystemStats => 2,
            WidgetKind::Notes => i64::MAX,
        }
    }
    /// Honest data-source label shown on the widget face.
    pub fn source_label(self) -> &'static str {
        match self {
            WidgetKind::Clock | WidgetKind::Calendar => "System clock",
            WidgetKind::Weather => "Sample data - no weather service wired",
            WidgetKind::SystemStats => "Sample data unless /proc is readable",
            WidgetKind::Notes => "Local note, not synced",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WidgetSize {
    Small, // 1x1
    Wide,  // 2x1
    Large, // 2x2
}

impl WidgetSize {
    pub fn cells(self) -> (u32, u32) {
        match self {
            WidgetSize::Small => (1, 1),
            WidgetSize::Wide => (2, 1),
            WidgetSize::Large => (2, 2),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            WidgetSize::Small => "Small",
            WidgetSize::Wide => "Wide",
            WidgetSize::Large => "Large",
        }
    }
    pub fn slug(self) -> &'static str {
        match self {
            WidgetSize::Small => "small",
            WidgetSize::Wide => "wide",
            WidgetSize::Large => "large",
        }
    }
    pub fn from_slug(s: &str) -> Option<Self> {
        match s {
            "small" => Some(WidgetSize::Small),
            "wide" => Some(WidgetSize::Wide),
            "large" => Some(WidgetSize::Large),
            _ => None,
        }
    }
    pub fn next(self) -> Self {
        match self {
            WidgetSize::Small => WidgetSize::Wide,
            WidgetSize::Wide => WidgetSize::Large,
            WidgetSize::Large => WidgetSize::Small,
        }
    }
}

// ---------- board ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WidgetInstance {
    pub id: u32,
    pub kind: WidgetKind,
    pub size: WidgetSize,
    pub col: u32,
    pub row: u32,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Board {
    pub cols: u32,
    pub rows: u32,
    pub widgets: Vec<WidgetInstance>,
    next_id: u32,
}

impl Board {
    pub fn new(cols: u32, rows: u32) -> Self {
        Self {
            cols: cols.max(1),
            rows: rows.max(1),
            widgets: Vec::new(),
            next_id: 1,
        }
    }

    fn fits(&self, size: WidgetSize, col: u32, row: u32, ignore: Option<u32>) -> bool {
        let (w, h) = size.cells();
        if col + w > self.cols || row + h > self.rows {
            return false;
        }
        self.widgets.iter().all(|o| {
            if Some(o.id) == ignore {
                return true;
            }
            let (ow, oh) = o.size.cells();
            col + w <= o.col || o.col + ow <= col || row + h <= o.row || o.row + oh <= row
        })
    }

    /// First-fit placement (row-major). Fails when the board has no
    /// free rectangle of the requested size — never overlaps.
    pub fn add(&mut self, kind: WidgetKind, size: WidgetSize) -> Result<u32, String> {
        let (w, h) = size.cells();
        for row in 0..=self.rows.saturating_sub(h) {
            for col in 0..=self.cols.saturating_sub(w) {
                if self.fits(size, col, row, None) {
                    let id = self.next_id;
                    self.next_id += 1;
                    self.widgets.push(WidgetInstance {
                        id,
                        kind,
                        size,
                        col,
                        row,
                        pinned: false,
                    });
                    return Ok(id);
                }
            }
        }
        Err(format!(
            "no room for a {} {} widget on this board",
            size.label().to_ascii_lowercase(),
            kind.label()
        ))
    }

    pub fn get(&self, id: u32) -> Option<&WidgetInstance> {
        self.widgets.iter().find(|w| w.id == id)
    }
    pub fn get_mut(&mut self, id: u32) -> Option<&mut WidgetInstance> {
        self.widgets.iter_mut().find(|w| w.id == id)
    }

    pub fn remove(&mut self, id: u32) -> Result<WidgetInstance, String> {
        let pos = self
            .widgets
            .iter()
            .position(|w| w.id == id)
            .ok_or_else(|| format!("no widget {id}"))?;
        if self.widgets[pos].pinned {
            return Err("widget is pinned; unpin it before removing".into());
        }
        Ok(self.widgets.remove(pos))
    }

    pub fn move_to(&mut self, id: u32, col: u32, row: u32) -> Result<(), String> {
        let size = self.get(id).ok_or_else(|| format!("no widget {id}"))?.size;
        if !self.fits(size, col, row, Some(id)) {
            return Err("that spot is occupied or off the board".into());
        }
        let w = self.get_mut(id).unwrap();
        w.col = col;
        w.row = row;
        Ok(())
    }

    pub fn resize(&mut self, id: u32, size: WidgetSize) -> Result<(), String> {
        let (col, row) = {
            let w = self.get(id).ok_or_else(|| format!("no widget {id}"))?;
            (w.col, w.row)
        };
        if self.fits(size, col, row, Some(id)) {
            self.get_mut(id).unwrap().size = size;
            return Ok(());
        }
        // Try to re-place at the new size elsewhere on the board.
        let (w, h) = size.cells();
        for r in 0..=self.rows.saturating_sub(h) {
            for c in 0..=self.cols.saturating_sub(w) {
                if self.fits(size, c, r, Some(id)) {
                    let inst = self.get_mut(id).unwrap();
                    inst.size = size;
                    inst.col = c;
                    inst.row = r;
                    return Ok(());
                }
            }
        }
        Err("no room on the board at that size".into())
    }

    pub fn free_cells(&self) -> u32 {
        let used: u32 = self
            .widgets
            .iter()
            .map(|w| {
                let (a, b) = w.size.cells();
                a * b
            })
            .sum();
        self.cols * self.rows - used.min(self.cols * self.rows)
    }

    /// Line format, one widget per line:
    /// `widget <kind> <size> <col> <row> <pinned 0|1>`.
    pub fn serialize(&self) -> String {
        let mut out = format!("board {} {}\n", self.cols, self.rows);
        for w in &self.widgets {
            out.push_str(&format!(
                "widget {} {} {} {} {}\n",
                w.kind.slug(),
                w.size.slug(),
                w.col,
                w.row,
                u8::from(w.pinned)
            ));
        }
        out
    }

    pub fn deserialize(text: &str) -> Result<Board, String> {
        let mut board: Option<Board> = None;
        for (n, line) in text.lines().enumerate() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.is_empty() || parts[0].starts_with('#') {
                continue;
            }
            match parts[0] {
                "board" if parts.len() == 3 => {
                    let cols: u32 = parts[1].parse().map_err(|_| format!("line {}", n + 1))?;
                    let rows: u32 = parts[2].parse().map_err(|_| format!("line {}", n + 1))?;
                    board = Some(Board::new(cols, rows));
                }
                "widget" if parts.len() == 6 => {
                    let b = board.as_mut().ok_or("widget line before board line")?;
                    let kind = WidgetKind::from_slug(parts[1])
                        .ok_or_else(|| format!("unknown widget kind {:?}", parts[1]))?;
                    let size = WidgetSize::from_slug(parts[2])
                        .ok_or_else(|| format!("unknown widget size {:?}", parts[2]))?;
                    let col: u32 = parts[3].parse().map_err(|_| format!("line {}", n + 1))?;
                    let row: u32 = parts[4].parse().map_err(|_| format!("line {}", n + 1))?;
                    if !b.fits(size, col, row, None) {
                        return Err(format!(
                            "line {}: widget overlaps or is off the board",
                            n + 1
                        ));
                    }
                    let id = b.next_id;
                    b.next_id += 1;
                    b.widgets.push(WidgetInstance {
                        id,
                        kind,
                        size,
                        col,
                        row,
                        pinned: parts[5] == "1",
                    });
                }
                other => return Err(format!("line {}: unknown record {other:?}", n + 1)),
            }
        }
        board.ok_or_else(|| "missing board line".into())
    }
}

// ---------- clock ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockWidget {
    pub hour12: bool,
    pub show_seconds: bool,
}

impl Default for ClockWidget {
    fn default() -> Self {
        Self {
            hour12: true,
            show_seconds: false,
        }
    }
}

impl ClockWidget {
    pub fn digital(&self, unix_secs: i64, offset_min: i32) -> String {
        format_time(
            &civil_from_unix(unix_secs, offset_min),
            self.hour12,
            self.show_seconds,
        )
    }
    /// Hand angles in radians, 0 = pointing up, clockwise.
    pub fn hand_angles(c: &Civil) -> (f32, f32, f32) {
        let tau = std::f32::consts::TAU;
        let sec = c.second as f32 / 60.0;
        let min = (c.minute as f32 + sec) / 60.0;
        let hour = ((c.hour % 12) as f32 + min) / 12.0;
        (hour * tau, min * tau, sec * tau)
    }
}

// ---------- calendar ----------

pub fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// 42 cells (6 weeks, Sunday first); `None` pads the month edges.
pub fn month_grid(year: i64, month: u32) -> Vec<Option<u32>> {
    let first = days_from_civil(year, month, 1);
    let lead = weekday_from_days(first) as usize;
    let dim = days_in_month(year, month);
    let mut cells = vec![None; 42];
    for d in 1..=dim {
        if lead + (d as usize) - 1 < 42 {
            cells[lead + d as usize - 1] = Some(d);
        }
    }
    cells
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalendarWidget {
    pub year: i64,
    pub month: u32,
    pub selected_day: Option<u32>,
}

impl CalendarWidget {
    pub fn showing(year: i64, month: u32) -> Self {
        Self {
            year,
            month: month.clamp(1, 12),
            selected_day: None,
        }
    }
    pub fn shift_month(&mut self, delta: i32) {
        let total = self.year * 12 + (self.month as i64 - 1) + delta as i64;
        self.year = total.div_euclid(12);
        self.month = total.rem_euclid(12) as u32 + 1;
        if let Some(d) = self.selected_day {
            self.selected_day = Some(d.min(days_in_month(self.year, self.month)));
        }
    }
    pub fn is_today(&self, day: u32, today: &Civil) -> bool {
        self.year == today.year && self.month == today.month && day == today.day
    }
}

// ---------- weather (labelled stub) ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Condition {
    Sunny,
    PartlyCloudy,
    Cloudy,
    Rain,
    Snow,
    Storm,
}

impl Condition {
    pub fn label(self) -> &'static str {
        match self {
            Condition::Sunny => "Sunny",
            Condition::PartlyCloudy => "Partly cloudy",
            Condition::Cloudy => "Cloudy",
            Condition::Rain => "Rain",
            Condition::Snow => "Snow",
            Condition::Storm => "Thunderstorms",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DayForecast {
    pub weekday: &'static str,
    pub condition: Condition,
    pub hi_c: i32,
    pub lo_c: i32,
}

/// Sample weather. There is no weather service behind this: the
/// values are fixed demo data, `is_sample` is always true for the
/// stub constructor, and the GUI labels it on the widget face.
#[derive(Clone, Debug, PartialEq)]
pub struct WeatherWidget {
    pub location: String,
    pub condition: Condition,
    pub temp_c: i32,
    pub hi_c: i32,
    pub lo_c: i32,
    pub humidity_pct: u8,
    pub wind_kph: u8,
    pub forecast: Vec<DayForecast>,
    pub updated_unix: i64,
    pub is_sample: bool,
    pub fahrenheit: bool,
}

impl WeatherWidget {
    pub fn sample_stub(now_unix: i64) -> Self {
        Self {
            location: "Bethlehem, PA".into(),
            condition: Condition::PartlyCloudy,
            temp_c: 4,
            hi_c: 7,
            lo_c: -2,
            humidity_pct: 58,
            wind_kph: 14,
            forecast: vec![
                DayForecast {
                    weekday: "Wed",
                    condition: Condition::Sunny,
                    hi_c: 8,
                    lo_c: -1,
                },
                DayForecast {
                    weekday: "Thu",
                    condition: Condition::Rain,
                    hi_c: 6,
                    lo_c: 1,
                },
                DayForecast {
                    weekday: "Fri",
                    condition: Condition::Cloudy,
                    hi_c: 5,
                    lo_c: 0,
                },
                DayForecast {
                    weekday: "Sat",
                    condition: Condition::Snow,
                    hi_c: 1,
                    lo_c: -4,
                },
            ],
            updated_unix: now_unix,
            is_sample: true,
            fahrenheit: false,
        }
    }
    pub fn temp(&self, celsius: i32) -> String {
        if self.fahrenheit {
            format!("{}°F", celsius * 9 / 5 + 32)
        } else {
            format!("{celsius}°C")
        }
    }
    pub fn is_stale(&self, now_unix: i64) -> bool {
        now_unix - self.updated_unix > WidgetKind::Weather.refresh_secs()
    }
    pub fn source_label(&self) -> &'static str {
        if self.is_sample {
            "Sample data - no weather service wired"
        } else {
            "Weather service"
        }
    }
}

// ---------- system stats ----------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatsSample {
    pub cpu_pct: Option<f32>,
    pub mem_used_mb: u64,
    pub mem_total_mb: u64,
    pub disk_used_pct: Option<f32>,
    pub battery_pct: Option<u8>,
    pub uptime_secs: u64,
    /// True when any field is invented demo data.
    pub is_sample: bool,
}

impl StatsSample {
    pub fn mem_pct(&self) -> f32 {
        if self.mem_total_mb == 0 {
            0.0
        } else {
            (self.mem_used_mb as f32 / self.mem_total_mb as f32 * 100.0).clamp(0.0, 100.0)
        }
    }
    /// Deterministic demo sample so screenshots are reproducible.
    pub fn demo(tick: u64) -> Self {
        let wave = ((tick % 24) as f32 - 12.0).abs() / 12.0; // 1..0..1
        Self {
            cpu_pct: Some(18.0 + wave * 34.0),
            mem_used_mb: 6_144 + (tick % 8) * 128,
            mem_total_mb: 16_384,
            disk_used_pct: Some(63.0),
            battery_pct: Some(82),
            uptime_secs: 3 * 3600 + 24 * 60 + tick * 2,
            is_sample: true,
        }
    }
    /// Best-effort real reading on Linux: memory and uptime from
    /// `/proc`. CPU/disk/battery stay `None` (not invented) and
    /// `is_sample` is false only when both files parsed.
    pub fn read_linux_proc() -> Option<Self> {
        let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
        let (total_kb, avail_kb) = parse_meminfo(&meminfo)?;
        let uptime = std::fs::read_to_string("/proc/uptime").ok()?;
        let uptime_secs = parse_uptime(&uptime)?;
        Some(Self {
            cpu_pct: None,
            mem_used_mb: total_kb.saturating_sub(avail_kb) / 1024,
            mem_total_mb: total_kb / 1024,
            disk_used_pct: None,
            battery_pct: None,
            uptime_secs,
            is_sample: false,
        })
    }
}

pub fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let mut total = None;
    let mut avail = None;
    for line in text.lines() {
        let mut it = line.split_whitespace();
        match (it.next(), it.next()) {
            (Some("MemTotal:"), Some(v)) => total = v.parse().ok(),
            (Some("MemAvailable:"), Some(v)) => avail = v.parse().ok(),
            _ => {}
        }
    }
    Some((total?, avail?))
}

pub fn parse_uptime(text: &str) -> Option<u64> {
    text.split_whitespace()
        .next()?
        .parse::<f64>()
        .ok()
        .map(|s| s as u64)
}

pub fn format_uptime(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}

/// Bounded history for the CPU sparkline; missing samples are
/// recorded as gaps (`None`), never interpolated silently.
#[derive(Clone, Debug, Default)]
pub struct StatsHistory {
    pub cpu: Vec<Option<f32>>,
    pub cap: usize,
}

impl StatsHistory {
    pub fn new(cap: usize) -> Self {
        Self {
            cpu: Vec::new(),
            cap: cap.max(2),
        }
    }
    pub fn push(&mut self, sample: &StatsSample) {
        self.cpu.push(sample.cpu_pct.map(|v| v.clamp(0.0, 100.0)));
        if self.cpu.len() > self.cap {
            let drop = self.cpu.len() - self.cap;
            self.cpu.drain(..drop);
        }
    }
    /// Normalized (x, y) points in 0..=1 for present samples.
    pub fn sparkline(&self) -> Vec<(f32, f32)> {
        let n = self.cpu.len().max(2) as f32 - 1.0;
        self.cpu
            .iter()
            .enumerate()
            .filter_map(|(i, v)| v.map(|v| (i as f32 / n, 1.0 - v / 100.0)))
            .collect()
    }
}

// ---------- notes ----------

pub const NOTE_MAX_CHARS: usize = 2_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotesWidget {
    pub title: String,
    pub body: String,
    pub updated_unix: i64,
}

impl NotesWidget {
    pub fn new(title: &str, body: &str, now_unix: i64) -> Self {
        Self {
            title: title.chars().take(60).collect(),
            body: body.chars().take(NOTE_MAX_CHARS).collect(),
            updated_unix: now_unix,
        }
    }
    pub fn append_text(&mut self, text: &str, now_unix: i64) {
        for c in text.chars() {
            if self.body.chars().count() >= NOTE_MAX_CHARS {
                break;
            }
            if c == '\n' || !c.is_control() {
                self.body.push(c);
            }
        }
        self.updated_unix = now_unix;
    }
    pub fn backspace(&mut self, now_unix: i64) {
        self.body.pop();
        self.updated_unix = now_unix;
    }
    pub fn word_count(&self) -> usize {
        self.body.split_whitespace().count()
    }
    pub fn preview_lines(&self, max: usize) -> Vec<&str> {
        self.body.lines().take(max).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_first_fit_never_overlaps_and_reports_full() {
        let mut b = Board::new(4, 3);
        let clock = b.add(WidgetKind::Clock, WidgetSize::Wide).unwrap();
        b.add(WidgetKind::Weather, WidgetSize::Wide).unwrap();
        b.add(WidgetKind::Calendar, WidgetSize::Large).unwrap();
        b.add(WidgetKind::SystemStats, WidgetSize::Wide).unwrap();
        b.add(WidgetKind::Notes, WidgetSize::Wide).unwrap();
        assert_eq!(b.free_cells(), 0);
        assert!(b.add(WidgetKind::Clock, WidgetSize::Small).is_err());
        // Occupied cells are exactly the board, no overlap.
        let mut seen = std::collections::HashSet::new();
        for w in &b.widgets {
            let (cw, ch) = w.size.cells();
            for r in w.row..w.row + ch {
                for c in w.col..w.col + cw {
                    assert!(seen.insert((c, r)), "overlap at {c},{r}");
                }
            }
        }
        assert_eq!(b.get(clock).unwrap().kind, WidgetKind::Clock);
    }

    #[test]
    fn board_move_resize_pin_and_persist_roundtrip() {
        let mut b = Board::new(4, 3);
        let a = b.add(WidgetKind::Clock, WidgetSize::Wide).unwrap();
        let n = b.add(WidgetKind::Notes, WidgetSize::Wide).unwrap();
        assert!(b.move_to(n, 0, 0).is_err(), "occupied");
        b.move_to(n, 0, 2).unwrap();
        b.resize(a, WidgetSize::Large).unwrap();
        b.get_mut(a).unwrap().pinned = true;
        assert!(b.remove(a).is_err(), "pinned widgets refuse removal");
        let text = b.serialize();
        let back = Board::deserialize(&text).unwrap();
        assert_eq!(back.widgets.len(), 2);
        assert_eq!(back.widgets[0].kind, WidgetKind::Clock);
        assert!(back.widgets[0].pinned);
        assert!(Board::deserialize("board 2 2\nwidget clock large 1 1 0\n").is_err());
        assert!(Board::deserialize("widget clock wide 0 0 0\n").is_err());
        assert!(Board::deserialize("board 4 3\nwidget bogus wide 0 0 0\n").is_err());
    }

    #[test]
    fn calendar_grid_and_month_shift() {
        // Dec 2026: Dec 1 2026 is a Tuesday, 31 days.
        let grid = month_grid(2026, 12);
        assert_eq!(grid.len(), 42);
        assert_eq!(grid[2], Some(1));
        assert_eq!(grid[32], Some(31));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
        let mut cal = CalendarWidget::showing(2026, 12);
        cal.selected_day = Some(31);
        cal.shift_month(1);
        assert_eq!((cal.year, cal.month, cal.selected_day), (2027, 1, Some(31)));
        cal.shift_month(-2);
        assert_eq!((cal.year, cal.month), (2026, 11));
        assert_eq!(cal.selected_day, Some(30), "clamped to November");
    }

    #[test]
    fn weather_stub_is_labelled_and_converts_units() {
        let w = WeatherWidget::sample_stub(1_000);
        assert!(w.is_sample);
        assert!(w.source_label().contains("Sample"));
        assert!(!w.is_stale(1_000 + 60));
        assert!(w.is_stale(1_000 + 3601));
        let mut f = w.clone();
        f.fahrenheit = true;
        assert_eq!(f.temp(0), "32°F");
        assert_eq!(w.temp(4), "4°C");
    }

    #[test]
    fn stats_parsing_history_and_demo_bounds() {
        let mem = "MemTotal:       16384000 kB\nMemFree: 1000 kB\nMemAvailable:    8192000 kB\n";
        assert_eq!(parse_meminfo(mem), Some((16_384_000, 8_192_000)));
        assert_eq!(parse_meminfo("nothing"), None);
        assert_eq!(parse_uptime("12345.67 890.1"), Some(12_345));
        let mut hist = StatsHistory::new(4);
        for tick in 0..10 {
            hist.push(&StatsSample::demo(tick));
        }
        assert_eq!(hist.cpu.len(), 4);
        assert!(hist
            .sparkline()
            .iter()
            .all(|(x, y)| (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y)));
        let s = StatsSample::demo(0);
        assert!(s.is_sample && s.mem_pct() > 0.0 && s.mem_pct() <= 100.0);
        assert_eq!(format_uptime(90_061), "1d 1h");
    }

    #[test]
    fn notes_cap_words_and_editing() {
        let mut note = NotesWidget::new("Groceries", "milk eggs", 10);
        note.append_text(" bread", 11);
        assert_eq!(note.word_count(), 3);
        note.backspace(12);
        assert!(note.body.ends_with("brea"));
        let long = "x".repeat(NOTE_MAX_CHARS + 50);
        let capped = NotesWidget::new("t", &long, 0);
        assert_eq!(capped.body.chars().count(), NOTE_MAX_CHARS);
    }

    #[test]
    fn clock_hands_and_digital() {
        let c = Civil {
            year: 2026,
            month: 12,
            day: 15,
            hour: 18,
            minute: 0,
            second: 0,
            weekday: 2,
        };
        let (h, m, s) = ClockWidget::hand_angles(&c);
        assert!(
            (h - std::f32::consts::PI).abs() < 0.001,
            "6pm hour hand points down"
        );
        assert_eq!((m, s), (0.0, 0.0));
        let clock = ClockWidget::default();
        // 2026-12-15 17:05:30 at UTC-5.
        assert_eq!(clock.digital(1_797_372_330, -300), "5:05 PM");
    }
}
