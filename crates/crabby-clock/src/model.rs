//! Stopwatch, countdown timers, alarms and the world-clock
//! city list. All state machines take `now` as a parameter
//! (milliseconds for stopwatch/timers, Unix seconds for
//! alarms) so behaviour is deterministic under test; the GUI
//! supplies wall/monotonic time.
//!
//! Honest limits, labelled in the UI: world-clock offsets are
//! fixed standard-time offsets (no DST database), and alarms
//! only ring while Crabby Clock is running (there is no system
//! alarm service wired up yet).

use crate::time::{civil_from_unix, days_from_civil, weekday_from_days};

// ---------- stopwatch ----------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lap {
    pub index: usize,
    pub lap_ms: i64,
    pub total_ms: i64,
}

#[derive(Clone, Debug, Default)]
pub struct Stopwatch {
    accumulated_ms: i64,
    started_at_ms: Option<i64>,
    pub laps: Vec<Lap>,
}

impl Stopwatch {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn is_running(&self) -> bool {
        self.started_at_ms.is_some()
    }
    pub fn elapsed_ms(&self, now_ms: i64) -> i64 {
        self.accumulated_ms + self.started_at_ms.map(|s| (now_ms - s).max(0)).unwrap_or(0)
    }
    pub fn start(&mut self, now_ms: i64) {
        if self.started_at_ms.is_none() {
            self.started_at_ms = Some(now_ms);
        }
    }
    pub fn pause(&mut self, now_ms: i64) {
        if self.started_at_ms.is_some() {
            self.accumulated_ms = self.elapsed_ms(now_ms);
            self.started_at_ms = None;
        }
    }
    pub fn reset(&mut self) {
        self.accumulated_ms = 0;
        self.started_at_ms = None;
        self.laps.clear();
    }
    /// Record a lap; only meaningful while running (or paused
    /// with elapsed time). Returns the lap.
    pub fn lap(&mut self, now_ms: i64) -> Option<Lap> {
        let total = self.elapsed_ms(now_ms);
        if total == 0 {
            return None;
        }
        let prev_total = self.laps.last().map(|l| l.total_ms).unwrap_or(0);
        let lap = Lap {
            index: self.laps.len() + 1,
            lap_ms: total - prev_total,
            total_ms: total,
        };
        self.laps.push(lap);
        Some(lap)
    }
    pub fn fastest_lap(&self) -> Option<Lap> {
        self.laps.iter().min_by_key(|l| l.lap_ms).copied()
    }
    pub fn slowest_lap(&self) -> Option<Lap> {
        self.laps.iter().max_by_key(|l| l.lap_ms).copied()
    }
    pub fn average_lap_ms(&self) -> Option<i64> {
        if self.laps.is_empty() {
            None
        } else {
            Some(self.laps.iter().map(|l| l.lap_ms).sum::<i64>() / self.laps.len() as i64)
        }
    }
}

// ---------- countdown timers ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerState {
    Idle,
    Running,
    Paused,
    Finished,
}

#[derive(Clone, Debug)]
pub struct CountdownTimer {
    pub id: u64,
    pub label: String,
    pub duration_ms: i64,
    pub state: TimerState,
    ends_at_ms: Option<i64>,
    remaining_when_paused_ms: i64,
}

impl CountdownTimer {
    pub fn new(id: u64, label: impl Into<String>, duration_ms: i64) -> Self {
        Self {
            id,
            label: label.into(),
            duration_ms: duration_ms.max(0),
            state: TimerState::Idle,
            ends_at_ms: None,
            remaining_when_paused_ms: duration_ms.max(0),
        }
    }
    pub fn remaining_ms(&self, now_ms: i64) -> i64 {
        match self.state {
            TimerState::Idle => self.duration_ms,
            TimerState::Running => self.ends_at_ms.map(|e| (e - now_ms).max(0)).unwrap_or(0),
            TimerState::Paused => self.remaining_when_paused_ms,
            TimerState::Finished => 0,
        }
    }
    /// 0.0 (full) .. 1.0 (done).
    pub fn progress(&self, now_ms: i64) -> f32 {
        if self.duration_ms <= 0 {
            return 1.0;
        }
        1.0 - (self.remaining_ms(now_ms) as f32 / self.duration_ms as f32).clamp(0.0, 1.0)
    }
    pub fn start(&mut self, now_ms: i64) {
        let remaining = match self.state {
            TimerState::Paused => self.remaining_when_paused_ms,
            _ => self.duration_ms,
        };
        self.ends_at_ms = Some(now_ms + remaining);
        self.state = TimerState::Running;
    }
    pub fn pause(&mut self, now_ms: i64) {
        if self.state == TimerState::Running {
            self.remaining_when_paused_ms = self.remaining_ms(now_ms);
            self.ends_at_ms = None;
            self.state = TimerState::Paused;
        }
    }
    pub fn reset(&mut self) {
        self.state = TimerState::Idle;
        self.ends_at_ms = None;
        self.remaining_when_paused_ms = self.duration_ms;
    }
    /// Advance; returns true exactly once, on the finishing tick.
    pub fn poll(&mut self, now_ms: i64) -> bool {
        if self.state == TimerState::Running && self.remaining_ms(now_ms) <= 0 {
            self.state = TimerState::Finished;
            self.ends_at_ms = None;
            return true;
        }
        false
    }
}

pub const TIMER_PRESETS: &[(&str, i64)] = &[
    ("1 min", 60_000),
    ("5 min", 300_000),
    ("10 min", 600_000),
    ("15 min", 900_000),
    ("25 min focus", 1_500_000),
    ("45 min", 2_700_000),
    ("1 hour", 3_600_000),
];

// ---------- alarms ----------

#[derive(Clone, Debug, PartialEq)]
pub struct Alarm {
    pub id: u64,
    pub label: String,
    pub hour: u32,
    pub minute: u32,
    /// Repeat days, index 0 = Sunday. All false = one-shot
    /// (next occurrence of the time, then it disables itself
    /// after ringing; the GUI handles that transition).
    pub days: [bool; 7],
    pub enabled: bool,
    /// Unix seconds; while set and in the future it overrides
    /// the schedule (snooze).
    pub snooze_until_unix: Option<i64>,
}

impl Alarm {
    pub fn new(id: u64, label: impl Into<String>, hour: u32, minute: u32) -> Self {
        Self {
            id,
            label: label.into(),
            hour: hour.min(23),
            minute: minute.min(59),
            days: [false; 7],
            enabled: true,
            snooze_until_unix: None,
        }
    }
    pub fn repeats(&self) -> bool {
        self.days.iter().any(|d| *d)
    }
    pub fn repeat_label(&self) -> String {
        if !self.repeats() {
            return "Once".into();
        }
        if self.days == [false, true, true, true, true, true, false] {
            return "Weekdays".into();
        }
        if self.days == [true, false, false, false, false, false, true] {
            return "Weekends".into();
        }
        if self.days.iter().all(|d| *d) {
            return "Every day".into();
        }
        crate::time::WEEKDAYS_SHORT
            .iter()
            .zip(self.days.iter())
            .filter(|(_, on)| **on)
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Next trigger strictly after `now_unix`, at the given
    /// fixed offset. `None` when disabled.
    pub fn next_trigger(&self, now_unix: i64, offset_min: i32) -> Option<i64> {
        if !self.enabled {
            return None;
        }
        if let Some(snooze) = self.snooze_until_unix {
            if snooze > now_unix {
                return Some(snooze);
            }
        }
        let local_now = now_unix + offset_min as i64 * 60;
        let today = local_now.div_euclid(86_400);
        for ahead in 0..8 {
            let day = today + ahead;
            if self.repeats() && !self.days[weekday_from_days(day) as usize] {
                continue;
            }
            let trigger_local = day * 86_400 + self.hour as i64 * 3600 + self.minute as i64 * 60;
            let trigger = trigger_local - offset_min as i64 * 60;
            if trigger > now_unix {
                return Some(trigger);
            }
            if !self.repeats() && ahead > 0 {
                // One-shot already covered today+tomorrow.
                return Some(trigger);
            }
        }
        None
    }

    /// Whether the alarm should ring in (from, to]: its trigger
    /// fell inside the window. Used by the GUI tick so a ring
    /// is never missed between frames.
    pub fn triggered_between(&self, from_unix: i64, to_unix: i64, offset_min: i32) -> bool {
        if !self.enabled || to_unix <= from_unix {
            return false;
        }
        if let Some(snooze) = self.snooze_until_unix {
            if snooze > from_unix && snooze <= to_unix {
                return true;
            }
        }
        // Walk candidate days covering the window.
        let local_from = from_unix + offset_min as i64 * 60;
        let first_day = local_from.div_euclid(86_400) - 1;
        for ahead in 0..4 {
            let day = first_day + ahead;
            if self.repeats() && !self.days[weekday_from_days(day) as usize] {
                continue;
            }
            let trigger = day * 86_400 + self.hour as i64 * 3600 + self.minute as i64 * 60
                - offset_min as i64 * 60;
            if trigger > from_unix && trigger <= to_unix {
                return true;
            }
        }
        false
    }

    pub fn snooze(&mut self, now_unix: i64, minutes: i64) {
        self.snooze_until_unix = Some(now_unix + minutes.max(1) * 60);
    }

    /// Acknowledge a ring: clears snooze; one-shot alarms
    /// disable themselves.
    pub fn acknowledge(&mut self) {
        self.snooze_until_unix = None;
        if !self.repeats() {
            self.enabled = false;
        }
    }

    /// `07:30` 24-hour label.
    pub fn time_label(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }
}

// ---------- world clock ----------

#[derive(Clone, Copy, Debug)]
pub struct WorldCity {
    pub name: &'static str,
    pub country: &'static str,
    /// Fixed standard-time offset, minutes east of UTC.
    /// Daylight saving is not applied (labelled in the UI).
    pub offset_min: i32,
}

pub const WORLD_CITIES: &[WorldCity] = &[
    WorldCity {
        name: "Honolulu",
        country: "USA",
        offset_min: -600,
    },
    WorldCity {
        name: "Anchorage",
        country: "USA",
        offset_min: -540,
    },
    WorldCity {
        name: "Los Angeles",
        country: "USA",
        offset_min: -480,
    },
    WorldCity {
        name: "Denver",
        country: "USA",
        offset_min: -420,
    },
    WorldCity {
        name: "Chicago",
        country: "USA",
        offset_min: -360,
    },
    WorldCity {
        name: "New York",
        country: "USA",
        offset_min: -300,
    },
    WorldCity {
        name: "Sao Paulo",
        country: "Brazil",
        offset_min: -180,
    },
    WorldCity {
        name: "London",
        country: "United Kingdom",
        offset_min: 0,
    },
    WorldCity {
        name: "Berlin",
        country: "Germany",
        offset_min: 60,
    },
    WorldCity {
        name: "Cairo",
        country: "Egypt",
        offset_min: 120,
    },
    WorldCity {
        name: "Dubai",
        country: "UAE",
        offset_min: 240,
    },
    WorldCity {
        name: "Mumbai",
        country: "India",
        offset_min: 330,
    },
    WorldCity {
        name: "Singapore",
        country: "Singapore",
        offset_min: 480,
    },
    WorldCity {
        name: "Tokyo",
        country: "Japan",
        offset_min: 540,
    },
    WorldCity {
        name: "Sydney",
        country: "Australia",
        offset_min: 600,
    },
    WorldCity {
        name: "Auckland",
        country: "New Zealand",
        offset_min: 720,
    },
];

/// Day/night bucket for a local hour, for the world list icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DayPart {
    Night,
    Morning,
    Afternoon,
    Evening,
}

pub fn day_part(hour: u32) -> DayPart {
    match hour {
        5..=11 => DayPart::Morning,
        12..=16 => DayPart::Afternoon,
        17..=21 => DayPart::Evening,
        _ => DayPart::Night,
    }
}

/// Relative day label vs the viewer's local date: `Today`,
/// `Tomorrow`, `Yesterday`, or the weekday name.
pub fn relative_day_label(now_unix: i64, viewer_offset_min: i32, city_offset_min: i32) -> String {
    let viewer = civil_from_unix(now_unix, viewer_offset_min);
    let city = civil_from_unix(now_unix, city_offset_min);
    let viewer_days = days_from_civil(viewer.year, viewer.month, viewer.day);
    let city_days = days_from_civil(city.year, city.month, city.day);
    match city_days - viewer_days {
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        -1 => "Yesterday".into(),
        _ => crate::time::WEEKDAYS_SHORT[city.weekday as usize].into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopwatch_laps_and_pause() {
        let mut sw = Stopwatch::new();
        assert_eq!(sw.elapsed_ms(1000), 0);
        assert!(sw.lap(1000).is_none());
        sw.start(1000);
        assert_eq!(sw.elapsed_ms(2500), 1500);
        let lap1 = sw.lap(2500).unwrap();
        assert_eq!((lap1.index, lap1.lap_ms, lap1.total_ms), (1, 1500, 1500));
        sw.pause(3000);
        assert_eq!(sw.elapsed_ms(9999), 2000); // frozen while paused
        sw.start(10_000);
        let lap2 = sw.lap(11_000).unwrap();
        assert_eq!(lap2.lap_ms, 1500);
        assert_eq!(sw.fastest_lap().unwrap().index, 1);
        assert_eq!(sw.average_lap_ms(), Some(1500));
        sw.reset();
        assert_eq!(sw.elapsed_ms(20_000), 0);
        assert!(sw.laps.is_empty());
    }

    #[test]
    fn timer_lifecycle() {
        let mut t = CountdownTimer::new(1, "Tea", 180_000);
        assert_eq!(t.remaining_ms(0), 180_000);
        t.start(1000);
        assert_eq!(t.remaining_ms(61_000), 120_000);
        assert!((t.progress(61_000) - 1.0 / 3.0).abs() < 0.01);
        t.pause(61_000);
        assert_eq!(t.remaining_ms(999_000), 120_000);
        t.start(1_000_000); // resume
        assert!(!t.poll(1_119_999));
        assert!(t.poll(1_120_000)); // finishes exactly once
        assert!(!t.poll(1_121_000));
        assert_eq!(t.state, TimerState::Finished);
        t.reset();
        assert_eq!(t.state, TimerState::Idle);
        assert_eq!(t.remaining_ms(0), 180_000);
    }

    #[test]
    fn alarm_next_trigger_and_repeat() {
        // Tue 2026-12-15 17:05:30 at UTC-5.
        let now = 1_797_372_330;
        let mut a = Alarm::new(1, "Wake", 7, 30);
        // One-shot 07:30 already passed today -> tomorrow.
        let next = a.next_trigger(now, -300).unwrap();
        let c = civil_from_unix(next, -300);
        assert_eq!((c.day, c.hour, c.minute), (16, 7, 30));
        // Later today.
        a.hour = 18;
        a.minute = 0;
        let next = a.next_trigger(now, -300).unwrap();
        assert_eq!(civil_from_unix(next, -300).day, 15);
        // Weekdays only: from Friday evening, next is Monday.
        a.hour = 7;
        a.minute = 30;
        a.days = [false, true, true, true, true, true, false];
        assert_eq!(a.repeat_label(), "Weekdays");
        // Fri 2026-12-18 18:00 local = 23:00 UTC.
        let fri = crate::time::unix_from_civil(
            &crate::time::Civil {
                year: 2026,
                month: 12,
                day: 18,
                hour: 18,
                minute: 0,
                second: 0,
                weekday: 5,
            },
            -300,
        );
        let next = a.next_trigger(fri, -300).unwrap();
        let c = civil_from_unix(next, -300);
        assert_eq!((c.day, c.weekday), (21, 1)); // Monday 21 Dec
                                                 // Disabled -> none. Snooze overrides.
        a.enabled = false;
        assert_eq!(a.next_trigger(now, -300), None);
        a.enabled = true;
        a.snooze(now, 10);
        assert_eq!(a.next_trigger(now, -300), Some(now + 600));
        a.acknowledge();
        assert_eq!(a.snooze_until_unix, None);
        assert!(a.enabled); // repeating alarm stays enabled
                            // One-shot disables after acknowledge.
        let mut once = Alarm::new(2, "Once", 9, 0);
        once.acknowledge();
        assert!(!once.enabled);
    }

    #[test]
    fn alarm_triggered_between() {
        let mut a = Alarm::new(1, "Wake", 7, 30);
        a.days = [true; 7];
        // Window covering 07:30 local (12:30 UTC) on 15 Dec.
        let from = crate::time::unix_from_civil(
            &crate::time::Civil {
                year: 2026,
                month: 12,
                day: 15,
                hour: 7,
                minute: 29,
                second: 0,
                weekday: 2,
            },
            -300,
        );
        assert!(a.triggered_between(from, from + 120, -300));
        assert!(!a.triggered_between(from + 3600, from + 3720, -300));
        a.enabled = false;
        assert!(!a.triggered_between(from, from + 120, -300));
    }

    #[test]
    fn world_clock_helpers() {
        let now = 1_797_372_330; // Tue 17:05 at UTC-5, Wed 03:35 in Tokyo
        assert_eq!(relative_day_label(now, -300, 540), "Tomorrow");
        assert_eq!(relative_day_label(now, -300, -300), "Today");
        assert_eq!(relative_day_label(now, 540, -300), "Yesterday");
        assert_eq!(day_part(3), DayPart::Night);
        assert_eq!(day_part(9), DayPart::Morning);
        assert_eq!(day_part(19), DayPart::Evening);
        assert_eq!(WORLD_CITIES.len(), 16);
    }
}
