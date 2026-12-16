//! Persistence: a strict line-oriented store format with atomic
//! save (write temp, then rename), following the suite pattern.
//! The v2 store holds alarms, timers and focus-session state;
//! legacy v1 alarm files still load. The stopwatch is session
//! state by design.
//!
//! Format (v1):
//! ```text
//! crabby-clock-alarms 1
//! alarm <id> <HH:MM> <days-bits Sun..Sat> <enabled 0|1> <label...>
//! ```
//! Labels may contain spaces but not newlines (sanitised on save).

use std::path::Path;

use crate::model::Alarm;
use crate::time::parse_hhmm;

pub const HEADER: &str = "crabby-clock-alarms 1";

pub fn serialize_alarms(alarms: &[Alarm]) -> String {
    let mut out = String::from(HEADER);
    out.push('\n');
    for a in alarms {
        let days: String = a.days.iter().map(|d| if *d { '1' } else { '0' }).collect();
        let label: String = a
            .label
            .chars()
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .collect();
        out.push_str(&format!(
            "alarm {} {:02}:{:02} {} {} {}\n",
            a.id,
            a.hour,
            a.minute,
            days,
            if a.enabled { 1 } else { 0 },
            label.trim()
        ));
    }
    out
}

pub fn deserialize_alarms(text: &str) -> Result<Vec<Alarm>, String> {
    let mut lines = text.lines();
    match lines.next() {
        Some(h) if h.trim() == HEADER => {}
        _ => return Err("not a crabby-clock alarms file (bad header)".into()),
    }
    let mut alarms = Vec::new();
    for (n, line) in lines.enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(6, ' ');
        let parse = |what: &str| format!("line {}: bad {what}", n + 2);
        if parts.next() != Some("alarm") {
            return Err(parse("record"));
        }
        let id: u64 = parts
            .next()
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| parse("id"))?;
        let (hour, minute) = parts
            .next()
            .and_then(parse_hhmm)
            .ok_or_else(|| parse("time"))?;
        let days_str = parts.next().ok_or_else(|| parse("days"))?;
        if days_str.len() != 7 || !days_str.bytes().all(|b| b == b'0' || b == b'1') {
            return Err(parse("days"));
        }
        let mut days = [false; 7];
        for (i, b) in days_str.bytes().enumerate() {
            days[i] = b == b'1';
        }
        let enabled = match parts.next() {
            Some("1") => true,
            Some("0") => false,
            _ => return Err(parse("enabled flag")),
        };
        let label = parts.next().unwrap_or("Alarm").to_string();
        alarms.push(Alarm {
            id,
            label,
            hour,
            minute,
            days,
            enabled,
            snooze_until_unix: None,
        });
    }
    Ok(alarms)
}

pub fn save_alarms(alarms: &[Alarm], path: &Path) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serialize_alarms(alarms))
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot rename to {}: {e}", path.display()))
}

pub fn load_alarms(path: &Path) -> Result<Vec<Alarm>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    deserialize_alarms(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut a = Alarm::new(1, "Wake up", 7, 30);
        a.days = [false, true, true, true, true, true, false];
        let mut b = Alarm::new(2, "Gym", 18, 15);
        b.enabled = false;
        let text = serialize_alarms(&[a.clone(), b.clone()]);
        let back = deserialize_alarms(&text).unwrap();
        assert_eq!(back, vec![a, b]);
        assert!(deserialize_alarms("nope").is_err());
        assert!(deserialize_alarms("crabby-clock-alarms 1\nalarm x 07:30 0000000 1 L").is_err());
        assert!(deserialize_alarms("crabby-clock-alarms 1\nalarm 1 25:30 0000000 1 L").is_err());
    }
}

// ---------- v2 store: alarms + timers + focus ----------

use crate::model::{CountdownTimer, FocusPhase, FocusSession, TimerState};

pub const STORE_HEADER: &str = "crabby-clock-store 2";

#[derive(Clone, Debug, Default)]
pub struct Store {
    pub alarms: Vec<Alarm>,
    pub timers: Vec<CountdownTimer>,
    pub focus: Option<FocusSession>,
    /// Last time the app was known running (Unix seconds),
    /// for missed-alarm detection. 0 in legacy files.
    pub last_seen_unix: i64,
}

fn clean_label(label: &str) -> String {
    label
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

fn state_key(state: TimerState) -> &'static str {
    match state {
        TimerState::Idle => "idle",
        TimerState::Running => "running",
        TimerState::Paused => "paused",
        TimerState::Finished => "finished",
    }
}

fn state_from_key(s: &str) -> Option<TimerState> {
    match s {
        "idle" => Some(TimerState::Idle),
        "running" => Some(TimerState::Running),
        "paused" => Some(TimerState::Paused),
        "finished" => Some(TimerState::Finished),
        _ => None,
    }
}

/// Serialise the full store. Running timers record their absolute
/// end instant (Unix ms) so remaining time survives a restart;
/// `now_ms` is only used to snapshot paused remaining time.
pub fn serialize_store(
    alarms: &[Alarm],
    timers: &[CountdownTimer],
    focus: Option<&FocusSession>,
    now_ms: i64,
) -> String {
    let mut out = String::from(STORE_HEADER);
    out.push('\n');
    out.push_str(&format!("seen {}\n", now_ms / 1000));
    // Alarm lines reuse the v1 record format.
    let v1 = serialize_alarms(alarms);
    for line in v1.lines().skip(1) {
        out.push_str(line);
        out.push('\n');
    }
    for t in timers {
        out.push_str(&format!(
            "timer {} {} {} {} {} {}\n",
            t.id,
            t.duration_ms,
            state_key(t.state),
            t.remaining_ms(now_ms),
            t.ends_at_ms().unwrap_or(-1),
            clean_label(&t.label)
        ));
    }
    if let Some(f) = focus {
        out.push_str(&format!(
            "focus {} {} {} {} {} {} {} {} {}\n",
            f.focus_minutes,
            f.short_break_minutes,
            f.long_break_minutes,
            f.cycles_before_long,
            f.phase.key(),
            f.completed_in_set,
            f.completed_total,
            f.focused_ms_total,
            state_key(f.state)
        ));
    }
    out
}

/// Parse a v2 store, or a legacy v1 alarms file (timers/focus
/// come back empty). `now_ms` decides whether a running timer
/// already expired while the app was closed.
pub fn deserialize_store(text: &str, now_ms: i64) -> Result<Store, String> {
    let mut lines = text.lines();
    let header = lines.next().map(str::trim).unwrap_or("");
    if header == HEADER {
        return Ok(Store {
            alarms: deserialize_alarms(text)?,
            timers: Vec::new(),
            focus: None,
            last_seen_unix: 0,
        });
    }
    if header != STORE_HEADER {
        return Err("not a crabby-clock store file (bad header)".into());
    }
    let mut store = Store::default();
    // Reuse the strict v1 alarm parser over alarm lines only.
    let alarm_text = format!(
        "{HEADER}\n{}",
        text.lines()
            .filter(|l| l.trim_start().starts_with("alarm "))
            .collect::<Vec<_>>()
            .join("\n")
    );
    store.alarms = deserialize_alarms(&alarm_text)?;
    for (n, line) in text.lines().enumerate().skip(1) {
        let line = line.trim();
        if line.is_empty() || line.starts_with("alarm ") {
            continue;
        }
        let parse = |what: &str| format!("line {}: bad {what}", n + 1);
        if let Some(rest) = line.strip_prefix("timer ") {
            let mut parts = rest.splitn(6, ' ');
            let mut next = |what: &str| parts.next().ok_or_else(|| parse(what));
            let id: u64 = next("timer id")?.parse().map_err(|_| parse("timer id"))?;
            let duration: i64 = next("timer duration")?
                .parse()
                .map_err(|_| parse("timer duration"))?;
            let state = state_from_key(next("timer state")?).ok_or_else(|| parse("timer state"))?;
            let remaining: i64 = next("timer remaining")?
                .parse()
                .map_err(|_| parse("timer remaining"))?;
            let ends: i64 = next("timer end")?.parse().map_err(|_| parse("timer end"))?;
            let label = parts.next().unwrap_or("Timer").to_string();
            store.timers.push(CountdownTimer::restore(
                id,
                label,
                duration,
                state,
                remaining,
                (ends >= 0).then_some(ends),
                now_ms,
            ));
        } else if let Some(rest) = line.strip_prefix("seen ") {
            store.last_seen_unix = rest.trim().parse().map_err(|_| parse("seen timestamp"))?;
        } else if let Some(rest) = line.strip_prefix("focus ") {
            let parts: Vec<&str> = rest.split_whitespace().collect();
            if parts.len() != 9 {
                return Err(parse("focus record"));
            }
            let num = |i: usize, what: &str| -> Result<i64, String> {
                parts[i].parse().map_err(|_| parse(what))
            };
            let mut f = FocusSession::new(
                num(0, "focus minutes")?,
                num(1, "short break")?,
                num(2, "long break")?,
                num(3, "cycles")? as u32,
            );
            f.phase = FocusPhase::from_key(parts[4]).ok_or_else(|| parse("focus phase"))?;
            f.completed_in_set = num(5, "completed in set")? as u32;
            f.completed_total = num(6, "completed total")? as u32;
            f.focused_ms_total = num(7, "focused total")?;
            // A focus phase never resumes running after a restart:
            // it restores paused-at-full-phase (Idle) so elapsed
            // focus time is never fabricated.
            f.state = TimerState::Idle;
            store.focus = Some(f);
        } else {
            return Err(parse("record"));
        }
    }
    Ok(store)
}

pub fn save_store(
    alarms: &[Alarm],
    timers: &[CountdownTimer],
    focus: Option<&FocusSession>,
    now_ms: i64,
    path: &Path,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serialize_store(alarms, timers, focus, now_ms))
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot rename to {}: {e}", path.display()))
}

pub fn load_store(path: &Path, now_ms: i64) -> Result<Store, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    deserialize_store(&text, now_ms)
}

#[cfg(test)]
mod store_tests {
    use super::*;

    #[test]
    fn store_roundtrip_and_legacy() {
        let mut alarm = Alarm::new(1, "Wake up", 7, 30);
        alarm.days = [false, true, true, true, true, true, false];
        let mut running = CountdownTimer::new(2, "Tea", 180_000);
        running.start(100_000); // ends 280_000
        let mut paused = CountdownTimer::new(3, "Egg timer", 60_000);
        paused.start(0);
        paused.pause(20_000);
        let mut focus = FocusSession::default();
        focus.completed_total = 3;
        focus.focused_ms_total = 75 * 60_000;
        let text = serialize_store(&[alarm.clone()], &[running, paused], Some(&focus), 100_000);
        let back = deserialize_store(&text, 160_000).unwrap();
        assert_eq!(back.alarms, vec![alarm]);
        assert_eq!(back.last_seen_unix, 100);
        assert_eq!(back.timers.len(), 2);
        assert_eq!(back.timers[0].state, TimerState::Running);
        assert_eq!(back.timers[0].remaining_ms(160_000), 120_000);
        assert_eq!(back.timers[1].state, TimerState::Paused);
        assert_eq!(back.timers[1].remaining_ms(0), 40_000);
        assert_eq!(back.timers[1].label, "Egg timer");
        let f = back.focus.unwrap();
        assert_eq!(f.completed_total, 3);
        assert_eq!(f.state, TimerState::Idle);
        // Expired while closed -> Finished, not restarted.
        let back = deserialize_store(&text, 999_000).unwrap();
        assert_eq!(back.timers[0].state, TimerState::Finished);
        // Legacy v1 file still loads.
        let legacy = serialize_alarms(&[Alarm::new(9, "Old", 6, 0)]);
        let back = deserialize_store(&legacy, 0).unwrap();
        assert_eq!(back.alarms.len(), 1);
        assert!(back.timers.is_empty() && back.focus.is_none());
        assert!(deserialize_store("crabby-clock-store 2\ntimer x 1 idle 1 -1 T", 0).is_err());
    }
}
