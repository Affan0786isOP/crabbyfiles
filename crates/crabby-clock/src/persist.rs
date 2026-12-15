//! Alarm persistence: a strict line-oriented store format with
//! atomic save (write temp, then rename), following the suite
//! pattern. Only alarms persist; stopwatch/timers are session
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
