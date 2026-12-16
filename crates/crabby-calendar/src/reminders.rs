//! Reminder delivery state machine: the layer between
//! [`CalendarStore::reminders_between`] (which computes *when*
//! reminders trigger) and actually showing them exactly once.
//!
//! The engine is deterministic — every call takes `now` — and
//! keyed by `(event_id, occurrence_start, minutes_before)` so a
//! recurring series' instances snooze/dismiss independently and a
//! re-scan of the same window never re-fires a reminder the user
//! already saw, snoozed or dismissed. State serialises to a small
//! line format so snoozes survive an app restart; entries for
//! occurrences long past are pruned.
//!
//! Honest scope: this decides *what is due*; posting the OS
//! notification / playing a sound is the host's job (the GUI polls
//! [`ReminderEngine::poll`] and renders what it returns).
//!
//! [`CalendarStore::reminders_between`]: crate::model::CalendarStore::reminders_between

use crate::datetime::DateTime;
use crate::model::{ReminderAction, ReminderDue};
use std::collections::BTreeMap;

/// Identity of one reminder firing: one reminder rule on one
/// occurrence of one event.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReminderKey {
    pub event_id: String,
    pub occurrence_start: DateTime,
    pub minutes_before: i64,
}

impl ReminderKey {
    pub fn of(due: &ReminderDue) -> ReminderKey {
        ReminderKey {
            event_id: due.event_id.clone(),
            occurrence_start: due.occurrence_start,
            minutes_before: due.minutes_before,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReminderState {
    /// Shown to the user (returned by `poll`) and not yet acted on.
    Fired { at: DateTime },
    /// User asked to be reminded again at this time.
    Snoozed { until: DateTime },
    /// User dismissed it; never fire again for this occurrence.
    Dismissed,
    /// Trigger passed while the app was not polling and the
    /// occurrence already started: recorded so it is not
    /// resurrected, but never shown.
    Missed,
}

/// Snooze durations offered by the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnoozePreset {
    FiveMinutes,
    TenMinutes,
    FifteenMinutes,
    ThirtyMinutes,
    OneHour,
    /// 09:00 on the day after `now` (wall time).
    TomorrowMorning,
}

impl SnoozePreset {
    pub const ALL: [SnoozePreset; 6] = [
        SnoozePreset::FiveMinutes,
        SnoozePreset::TenMinutes,
        SnoozePreset::FifteenMinutes,
        SnoozePreset::ThirtyMinutes,
        SnoozePreset::OneHour,
        SnoozePreset::TomorrowMorning,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SnoozePreset::FiveMinutes => "5 minutes",
            SnoozePreset::TenMinutes => "10 minutes",
            SnoozePreset::FifteenMinutes => "15 minutes",
            SnoozePreset::ThirtyMinutes => "30 minutes",
            SnoozePreset::OneHour => "1 hour",
            SnoozePreset::TomorrowMorning => "Tomorrow 9 AM",
        }
    }

    pub fn until(self, now: DateTime) -> DateTime {
        match self {
            SnoozePreset::FiveMinutes => now.add_minutes(5),
            SnoozePreset::TenMinutes => now.add_minutes(10),
            SnoozePreset::FifteenMinutes => now.add_minutes(15),
            SnoozePreset::ThirtyMinutes => now.add_minutes(30),
            SnoozePreset::OneHour => now.add_minutes(60),
            SnoozePreset::TomorrowMorning => DateTime::at(now.date.add_days(1), 9, 0),
        }
    }
}

/// How late a reminder may fire after its trigger before it counts
/// as missed instead of shown. A reminder for an event that
/// already started is still useful briefly ("started 5 min ago"),
/// not hours later.
pub const LATE_FIRE_GRACE_MINUTES: i64 = 30;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReminderEngine {
    states: BTreeMap<ReminderKey, ReminderState>,
}

impl ReminderEngine {
    pub fn new() -> ReminderEngine {
        ReminderEngine::default()
    }

    pub fn state(&self, key: &ReminderKey) -> Option<ReminderState> {
        self.states.get(key).copied()
    }

    pub fn tracked(&self) -> usize {
        self.states.len()
    }

    /// Feed the reminders whose triggers fall in the poll window
    /// (from `reminders_between`) plus `now`; returns those that
    /// should be shown *now*: newly triggered, or snoozed ones
    /// whose snooze expired (the caller re-supplies them because
    /// their original trigger is in the past — pass a window that
    /// starts before the oldest snooze; [`ReminderEngine::poll_window_start`]
    /// computes it). Returned reminders are marked `Fired`, so a
    /// second poll with the same input returns nothing new.
    ///
    /// Reminders first seen more than [`LATE_FIRE_GRACE_MINUTES`]
    /// after their trigger *and* after the occurrence started are
    /// marked `Missed` and not returned.
    pub fn poll(&mut self, due: &[ReminderDue], now: DateTime) -> Vec<ReminderDue> {
        let mut show = Vec::new();
        for d in due {
            let key = ReminderKey::of(d);
            match self.states.get(&key) {
                Some(ReminderState::Dismissed)
                | Some(ReminderState::Missed)
                | Some(ReminderState::Fired { .. }) => {}
                Some(ReminderState::Snoozed { until }) => {
                    if now >= *until {
                        self.states.insert(key, ReminderState::Fired { at: now });
                        show.push(d.clone());
                    }
                }
                None => {
                    if d.trigger > now {
                        continue; // not yet; leave untracked
                    }
                    let very_late = d.trigger.add_minutes(LATE_FIRE_GRACE_MINUTES) < now
                        && d.occurrence_start <= now;
                    if very_late {
                        self.states.insert(key, ReminderState::Missed);
                    } else {
                        self.states.insert(key, ReminderState::Fired { at: now });
                        show.push(d.clone());
                    }
                }
            }
        }
        show.sort_by(|a, b| {
            a.trigger
                .cmp(&b.trigger)
                .then_with(|| a.title.cmp(&b.title))
        });
        show
    }

    /// Earliest trigger the caller must include in the next
    /// `reminders_between` window so snoozed reminders are
    /// re-supplied when their snooze expires. `None` = just poll
    /// from `now`.
    pub fn poll_window_start(&self, now: DateTime) -> DateTime {
        let mut start = now.add_minutes(-LATE_FIRE_GRACE_MINUTES);
        for (key, state) in &self.states {
            if let ReminderState::Snoozed { .. } = state {
                let trigger = key.occurrence_start.add_minutes(-key.minutes_before);
                if trigger < start {
                    start = trigger;
                }
            }
        }
        start
    }

    /// Snooze a fired (or not-yet-fired) reminder. Returns the
    /// time it will fire again. Dismissed reminders stay dismissed.
    pub fn snooze(
        &mut self,
        key: &ReminderKey,
        preset: SnoozePreset,
        now: DateTime,
    ) -> Option<DateTime> {
        if matches!(self.states.get(key), Some(ReminderState::Dismissed)) {
            return None;
        }
        let until = preset.until(now);
        self.states
            .insert(key.clone(), ReminderState::Snoozed { until });
        Some(until)
    }

    pub fn snooze_until(&mut self, key: &ReminderKey, until: DateTime) -> bool {
        if matches!(self.states.get(key), Some(ReminderState::Dismissed)) {
            return false;
        }
        self.states
            .insert(key.clone(), ReminderState::Snoozed { until });
        true
    }

    pub fn dismiss(&mut self, key: &ReminderKey) {
        self.states.insert(key.clone(), ReminderState::Dismissed);
    }

    /// Dismiss every tracked reminder for one event (e.g. the
    /// event was deleted or the user muted the series).
    pub fn dismiss_event(&mut self, event_id: &str) -> usize {
        let mut n = 0;
        for (key, state) in self.states.iter_mut() {
            if key.event_id == event_id && *state != ReminderState::Dismissed {
                *state = ReminderState::Dismissed;
                n += 1;
            }
        }
        n
    }

    /// Forget state for occurrences that ended before `cutoff`
    /// (keeps the persisted file bounded). Snoozed entries are
    /// kept regardless — the user explicitly asked for them.
    pub fn prune(&mut self, cutoff: DateTime) -> usize {
        let before = self.states.len();
        self.states.retain(|key, state| {
            matches!(state, ReminderState::Snoozed { .. }) || key.occurrence_start >= cutoff
        });
        before - self.states.len()
    }

    /// Next time the host should wake up to poll: the earliest
    /// snooze expiry, or `None` if only future triggers matter
    /// (the host computes those from the store).
    pub fn next_snooze_wakeup(&self) -> Option<DateTime> {
        self.states
            .values()
            .filter_map(|s| match s {
                ReminderState::Snoozed { until } => Some(*until),
                _ => None,
            })
            .min()
    }

    // ---- persistence: one line per entry, tab-separated ----
    // key fields are escaped like the store file (\t \n \\).
    pub fn serialize(&self) -> String {
        let mut out = String::from("crabby-reminders\tv1\n");
        for (key, state) in &self.states {
            let (kind, at) = match state {
                ReminderState::Fired { at } => ("fired", at.epoch_seconds_as_utc()),
                ReminderState::Snoozed { until } => ("snoozed", until.epoch_seconds_as_utc()),
                ReminderState::Dismissed => ("dismissed", 0),
                ReminderState::Missed => ("missed", 0),
            };
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\n",
                escape(&key.event_id),
                key.occurrence_start.epoch_seconds_as_utc(),
                key.minutes_before,
                kind,
                at
            ));
        }
        out
    }

    pub fn deserialize(text: &str) -> Result<ReminderEngine, String> {
        let mut lines = text.lines();
        match lines.next() {
            Some("crabby-reminders\tv1") => {}
            other => return Err(format!("bad reminders header {other:?}")),
        }
        let mut engine = ReminderEngine::new();
        for (i, line) in lines.enumerate() {
            if line.is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() != 5 {
                return Err(format!("reminders line {}: expected 5 fields", i + 2));
            }
            let parse = |s: &str| {
                s.parse::<i64>()
                    .map_err(|_| format!("reminders line {}: bad number {s:?}", i + 2))
            };
            let key = ReminderKey {
                event_id: unescape(f[0])?,
                occurrence_start: DateTime::from_epoch_seconds_utc(parse(f[1])?),
                minutes_before: parse(f[2])?,
            };
            let at = DateTime::from_epoch_seconds_utc(parse(f[4])?);
            let state = match f[3] {
                "fired" => ReminderState::Fired { at },
                "snoozed" => ReminderState::Snoozed { until: at },
                "dismissed" => ReminderState::Dismissed,
                "missed" => ReminderState::Missed,
                other => return Err(format!("reminders line {}: bad state {other:?}", i + 2)),
            };
            engine.states.insert(key, state);
        }
        Ok(engine)
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
}

fn unescape(s: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                other => return Err(format!("bad escape \\{other:?}")),
            }
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

/// Convenience for the host: reminders due to show at `now`,
/// pulling the right window from the store in one call.
pub fn poll_store(
    engine: &mut ReminderEngine,
    store: &crate::model::CalendarStore,
    now: DateTime,
) -> Vec<ReminderDue> {
    let from = engine.poll_window_start(now);
    let due = store.reminders_between(from, now.add_minutes(1));
    engine.poll(&due, now)
}

/// Only display reminders pop UI; email/audio are host concerns.
/// Filter helper for the GUI poll loop.
pub fn display_only(due: &[ReminderDue]) -> Vec<ReminderDue> {
    due.iter()
        .filter(|d| d.action == ReminderAction::Display)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datetime::Date;

    fn dt(h: u32, mi: u32) -> DateTime {
        DateTime::at(Date::new(2026, 12, 15).unwrap(), h, mi)
    }

    fn due(id: &str, start: DateTime, before: i64) -> ReminderDue {
        ReminderDue {
            event_id: id.into(),
            title: format!("Event {id}"),
            occurrence_start: start,
            trigger: start.add_minutes(-before),
            minutes_before: before,
            action: ReminderAction::Display,
        }
    }

    #[test]
    fn fires_once_then_snooze_refires() {
        let mut e = ReminderEngine::new();
        let d = due("a", dt(10, 0), 15); // trigger 09:45
        assert!(e.poll(&[d.clone()], dt(9, 44)).is_empty(), "not yet");
        assert_eq!(e.poll(&[d.clone()], dt(9, 45)).len(), 1);
        assert!(e.poll(&[d.clone()], dt(9, 46)).is_empty(), "no re-fire");
        let key = ReminderKey::of(&d);
        let until = e.snooze(&key, SnoozePreset::TenMinutes, dt(9, 46)).unwrap();
        assert_eq!(until, dt(9, 56));
        assert_eq!(e.next_snooze_wakeup(), Some(dt(9, 56)));
        assert!(e.poll(&[d.clone()], dt(9, 55)).is_empty());
        assert_eq!(e.poll(&[d.clone()], dt(9, 56)).len(), 1, "snooze expiry");
        e.dismiss(&key);
        assert!(e
            .snooze(&key, SnoozePreset::FiveMinutes, dt(10, 0))
            .is_none());
        assert!(e.poll(&[d], dt(10, 5)).is_empty());
    }

    #[test]
    fn missed_when_very_late_but_grace_fires() {
        let mut e = ReminderEngine::new();
        // Trigger 09:45, event 10:00, first poll 10:10: within grace.
        let d = due("a", dt(10, 0), 15);
        assert_eq!(e.poll(&[d], dt(10, 10)).len(), 1);
        // First poll at 12:00: missed, never shown.
        let d2 = due("b", dt(10, 0), 15);
        assert!(e.poll(&[d2.clone()], dt(12, 0)).is_empty());
        assert_eq!(e.state(&ReminderKey::of(&d2)), Some(ReminderState::Missed));
        // A day-before reminder for a future event still fires late.
        let d3 = due("c", dt(23, 0), 1440);
        assert_eq!(e.poll(&[d3], dt(12, 0)).len(), 1);
    }

    #[test]
    fn recurring_instances_are_independent() {
        let mut e = ReminderEngine::new();
        let day1 = due("standup", dt(9, 0), 10);
        let mut day2 = day1.clone();
        day2.occurrence_start = day2.occurrence_start.add_days(1);
        day2.trigger = day2.trigger.add_days(1);
        assert_eq!(e.poll(&[day1.clone()], dt(8, 50)).len(), 1);
        e.dismiss(&ReminderKey::of(&day1));
        assert_eq!(
            e.poll(&[day2], dt(8, 50).add_days(1)).len(),
            1,
            "tomorrow's instance unaffected by today's dismiss"
        );
    }

    #[test]
    fn tomorrow_morning_and_persistence() {
        assert_eq!(
            SnoozePreset::TomorrowMorning.until(dt(23, 30)).iso(),
            "2026-12-16 09:00"
        );
        let mut e = ReminderEngine::new();
        let d = due("ev\t1", dt(10, 0), 15);
        e.poll(&[d.clone()], dt(9, 45));
        e.snooze(&ReminderKey::of(&d), SnoozePreset::OneHour, dt(9, 45));
        let back = ReminderEngine::deserialize(&e.serialize()).unwrap();
        assert_eq!(back, e);
        assert!(ReminderEngine::deserialize("nope").is_err());
        // Prune keeps snoozed, drops old fired/dismissed.
        let mut e2 = ReminderEngine::new();
        let old = due("old", dt(8, 0), 15);
        e2.poll(&[old], dt(7, 45));
        assert_eq!(e2.prune(dt(9, 0)), 1);
        assert_eq!(e.prune(dt(23, 0)), 0, "snoozed survives prune");
    }
}
