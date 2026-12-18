//! Quick-settings persistence: toggles, sliders, mute and power
//! profile in a strict line-oriented store with atomic save
//! (write temp, then rename), following the suite pattern used by
//! crabby-launcher.
//!
//! Format (one record per line, `#` comments allowed):
//! ```text
//! crabby-quicksettings 1
//! toggle wifi on
//! slider brightness 72
//! muted off
//! profile balanced
//! saved-radios on off
//! schedule night-light 19:00 07:00
//! schedule dnd off
//! ```
//! Unknown/malformed lines become repair notes on load (forward
//! compatibility without silent data loss); only a missing or
//! unsupported header, or an oversized file, is an error. Version
//! 0 stores migrate forward; non-UTF-8 damage is recovered
//! lossily with a note. Battery is deliberately NOT persisted:
//! it is a live readout, and restoring a stale percentage would be
//! fake data. Values are clamped to slider floors on load, and the
//! airplane invariant (airplane on => radios off) is repaired
//! rather than trusting a hand-edited or torn file.

use std::path::Path;

use crate::model::{DaySchedule, PowerProfile, QuickState, Slider, Toggle};

/// Serialize the persistable part of `state`.
pub fn serialize(state: &QuickState) -> String {
    let mut out = String::from("crabby-quicksettings 1\n");
    for t in Toggle::ALL {
        out.push_str(&format!(
            "toggle {} {}\n",
            t.id(),
            if state.get(t) { "on" } else { "off" }
        ));
    }
    for s in [Slider::Brightness, Slider::Volume] {
        out.push_str(&format!("slider {} {}\n", s.id(), state.slider(s)));
    }
    out.push_str(&format!(
        "muted {}\n",
        if state.muted { "on" } else { "off" }
    ));
    out.push_str(&format!("profile {}\n", state.power_profile.id()));
    for (id, schedule) in [
        ("night-light", state.night_schedule),
        ("dnd", state.dnd_schedule),
    ] {
        match schedule {
            Some(s) if !s.is_empty() => out.push_str(&format!(
                "schedule {id} {} {}\n",
                DaySchedule::fmt_hhmm(s.start_min),
                DaySchedule::fmt_hhmm(s.end_min)
            )),
            _ => out.push_str(&format!("schedule {id} off\n")),
        }
    }
    if let Some((wifi, bluetooth)) = state.saved_radios() {
        out.push_str(&format!(
            "saved-radios {} {}\n",
            if wifi { "on" } else { "off" },
            if bluetooth { "on" } else { "off" }
        ));
    }
    out
}

fn parse_on_off(s: Option<&str>) -> Option<bool> {
    match s {
        Some("on") | Some("true") | Some("1") => Some(true),
        Some("off") | Some("false") | Some("0") => Some(false),
        _ => None,
    }
}

/// Hard caps so a corrupt/hostile store cannot exhaust memory:
/// the real file is a few hundred bytes.
pub const MAX_STORE_BYTES: usize = 256 * 1024;
pub const MAX_STORE_LINES: usize = 4096;
pub const MAX_LINE_CHARS: usize = 512;

/// Parse a store file into a state (battery left `None` — callers
/// seed it from a live probe). Returns the state plus human-readable
/// repair notes for anything that had to be fixed up, so the UI can
/// say what happened instead of silently changing settings.
///
/// Recovery contract: a recognizable header (version 0 or 1) with
/// any mixture of valid, duplicate, unknown and malformed records
/// still loads — valid records win, everything else becomes a
/// repair note. Only a missing/unsupported header or an oversized
/// file is an error. Version 0 (pre-schedule format, same record
/// shapes) migrates forward with a note; saving always writes v1.
pub fn deserialize(text: &str) -> Result<(QuickState, Vec<String>), String> {
    if text.len() > MAX_STORE_BYTES {
        return Err(format!(
            "quick-settings store too large ({} bytes, limit {MAX_STORE_BYTES})",
            text.len()
        ));
    }
    // Editors on other platforms may prepend a UTF-8 BOM.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut state = QuickState::default();
    let mut repairs = Vec::new();
    let mut saw_header = false;
    let mut seen: Vec<String> = Vec::new();
    let mut note_duplicate = |key: &str, repairs: &mut Vec<String>| {
        if seen.iter().any(|k| k == key) {
            repairs.push(format!("duplicate {key} record; last value wins"));
        } else {
            seen.push(key.to_string());
        }
    };
    for (lineno, raw) in text.lines().enumerate() {
        if lineno >= MAX_STORE_LINES {
            repairs.push(format!(
                "store truncated at {MAX_STORE_LINES} lines; rest ignored"
            ));
            break;
        }
        if raw.chars().count() > MAX_LINE_CHARS {
            repairs.push(format!("line {} too long; ignored", lineno + 1));
            continue;
        }
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.chars().any(|c| c.is_control()) {
            repairs.push(format!(
                "line {} contains control characters; ignored",
                lineno + 1
            ));
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        let trailing_note = |expected: usize, repairs: &mut Vec<String>| {
            if parts.len() > expected {
                repairs.push(format!(
                    "line {}: extra fields after {} record ignored",
                    lineno + 1,
                    parts[0]
                ));
            }
        };
        match parts[0] {
            "crabby-quicksettings" => {
                if saw_header {
                    repairs.push("duplicate store header ignored".into());
                    continue;
                }
                match parts.get(1).copied() {
                    Some("1") => {}
                    Some("0") => {
                        repairs.push("migrated version 0 store (schedules default to off)".into())
                    }
                    other => {
                        return Err(format!(
                            "unsupported quick-settings store version {:?}",
                            other.unwrap_or("")
                        ));
                    }
                }
                saw_header = true;
            }
            _ if !saw_header => {
                return Err("not a crabby-quicksettings store (header must come first)".into());
            }
            "toggle" => {
                trailing_note(3, &mut repairs);
                match (
                    parts.get(1).and_then(|id| Toggle::from_id(id)),
                    parse_on_off(parts.get(2).copied()),
                ) {
                    (Some(t), Some(on)) => {
                        note_duplicate(&format!("toggle {}", t.id()), &mut repairs);
                        state.set_persisted_toggle(t, on);
                    }
                    _ => repairs.push(format!(
                        "line {}: malformed toggle record ignored",
                        lineno + 1
                    )),
                }
            }
            "slider" => {
                trailing_note(3, &mut repairs);
                match (
                    parts.get(1).and_then(|id| Slider::from_id(id)),
                    parts.get(2).and_then(|v| v.parse::<i64>().ok()),
                ) {
                    (Some(s), Some(v)) => {
                        note_duplicate(&format!("slider {}", s.id()), &mut repairs);
                        let clamped = s.clamp(v.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
                        if clamped as i64 != v {
                            repairs.push(format!(
                                "{} {}% clamped to {}% (allowed range)",
                                s.label(),
                                v,
                                clamped
                            ));
                        }
                        state.set_persisted_slider(s, clamped);
                    }
                    _ => repairs.push(format!(
                        "line {}: malformed slider record ignored",
                        lineno + 1
                    )),
                }
            }
            "muted" => {
                trailing_note(2, &mut repairs);
                match parse_on_off(parts.get(1).copied()) {
                    Some(m) => {
                        note_duplicate("muted", &mut repairs);
                        state.muted = m;
                    }
                    None => repairs.push(format!(
                        "line {}: malformed muted record ignored",
                        lineno + 1
                    )),
                }
            }
            "profile" => {
                trailing_note(2, &mut repairs);
                match parts.get(1).and_then(|id| PowerProfile::from_id(id)) {
                    Some(p) => {
                        note_duplicate("profile", &mut repairs);
                        state.power_profile = p;
                    }
                    None => repairs.push(format!(
                        "line {}: unknown power profile ignored",
                        lineno + 1
                    )),
                }
            }
            "saved-radios" => {
                trailing_note(3, &mut repairs);
                match (
                    parse_on_off(parts.get(1).copied()),
                    parse_on_off(parts.get(2).copied()),
                ) {
                    (Some(w), Some(b)) => {
                        note_duplicate("saved-radios", &mut repairs);
                        state.set_saved_radios(Some((w, b)));
                    }
                    _ => repairs.push(format!(
                        "line {}: malformed saved-radios record ignored",
                        lineno + 1
                    )),
                }
            }
            "schedule" => {
                let target = match parts.get(1).copied() {
                    Some("night-light") => Some("night-light"),
                    Some("dnd") => Some("dnd"),
                    _ => None,
                };
                let parsed = match (parts.get(2).copied(), parts.get(3).copied()) {
                    (Some("off"), _) => Some(None),
                    (Some(start), Some(end)) => {
                        match (DaySchedule::parse_hhmm(start), DaySchedule::parse_hhmm(end)) {
                            (Some(a), Some(b)) if a != b => Some(Some(DaySchedule {
                                start_min: a,
                                end_min: b,
                            })),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                match (target, parsed) {
                    (Some(id), Some(schedule)) => {
                        trailing_note(if schedule.is_some() { 4 } else { 3 }, &mut repairs);
                        note_duplicate(&format!("schedule {id}"), &mut repairs);
                        if id == "night-light" {
                            state.night_schedule = schedule;
                        } else {
                            state.dnd_schedule = schedule;
                        }
                    }
                    _ => repairs.push(format!(
                        "line {}: malformed schedule record ignored",
                        lineno + 1
                    )),
                }
            }
            // Unknown record: ignore for forward compatibility,
            // but say so instead of dropping it silently.
            other => {
                repairs.push(format!(
                    "line {}: unknown record {other:?} ignored",
                    lineno + 1
                ));
            }
        }
    }
    if !saw_header {
        return Err("not a crabby-quicksettings store (missing header)".into());
    }
    repairs.extend(state.repair_invariants());
    Ok((state, repairs))
}

/// Parse raw store bytes, recovering from non-UTF-8 corruption
/// (torn writes, disk errors) by lossy decoding: intact ASCII
/// records survive, damaged lines become repair notes.
pub fn deserialize_bytes(bytes: &[u8]) -> Result<(QuickState, Vec<String>), String> {
    if bytes.len() > MAX_STORE_BYTES {
        return Err(format!(
            "quick-settings store too large ({} bytes, limit {MAX_STORE_BYTES})",
            bytes.len()
        ));
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => deserialize(text),
        Err(_) => {
            let text = String::from_utf8_lossy(bytes);
            let (state, mut repairs) = deserialize(&text)?;
            repairs.insert(
                0,
                "store contained invalid UTF-8; damaged bytes were replaced".into(),
            );
            Ok((state, repairs))
        }
    }
}

/// Load state from `path`. A missing file is an error the caller
/// treats as "fresh profile".
pub fn load_state(path: &Path) -> Result<(QuickState, Vec<String>), String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    deserialize_bytes(&bytes)
}

/// Save state atomically: write a unique sibling temp file,
/// fsync it, then rename over the target. The temp name carries
/// the pid and a counter so concurrent savers (GUI + agent) do
/// not clobber each other's temp file, and a failed save cleans
/// its temp up instead of littering the config directory.
pub fn save_state(state: &QuickState, path: &Path) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
        }
    }
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp-{}-{seq}", std::process::id()));
    let write_tmp = || -> Result<(), String> {
        let mut file = std::fs::File::create(&tmp)
            .map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
        file.write_all(serialize(state).as_bytes())
            .map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
        file.sync_all()
            .map_err(|e| format!("could not sync {}: {e}", tmp.display()))?;
        Ok(())
    };
    if let Err(e) = write_tmp() {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("could not save {}: {e}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Change;

    #[test]
    fn state_roundtrip_including_saved_radios() {
        let mut state = QuickState::default();
        state.apply(&Change::Toggle(Toggle::Bluetooth, true));
        state.apply(&Change::Toggle(Toggle::Airplane, true));
        state.apply(&Change::Toggle(Toggle::NightLight, true));
        state.apply(&Change::Slider(Slider::Brightness, 33));
        state.apply(&Change::Slider(Slider::Volume, 0));
        state.apply(&Change::Muted(true));
        state.apply(&Change::PowerProfile(PowerProfile::PowerSaver));
        let text = serialize(&state);
        let (back, repairs) = deserialize(&text).unwrap();
        assert!(repairs.is_empty(), "{repairs:?}");
        assert_eq!(back, state);
        // Battery is never persisted (live readout, not a setting).
        assert!(!text.contains("battery"));
    }

    #[test]
    fn load_repairs_inconsistent_and_out_of_range_values() {
        // Hand-edited file: airplane on but radios on, brightness
        // below the floor, volume above 100, unknown future record.
        let text = "\
crabby-quicksettings 1
toggle airplane on
toggle wifi on
toggle bluetooth on
slider brightness 0
slider volume 250
future-record xyz
";
        let (state, repairs) = deserialize(text).unwrap();
        assert!(state.airplane);
        assert!(
            !state.wifi && !state.bluetooth,
            "airplane invariant repaired"
        );
        assert_eq!(state.brightness, Slider::Brightness.floor());
        assert_eq!(state.volume, 100);
        assert!(repairs.len() >= 3, "{repairs:?}");
        // Turning airplane off restores the radios the file claimed.
        let mut state = state;
        state.apply(&Change::Toggle(Toggle::Airplane, false));
        assert!(state.wifi && state.bluetooth);
    }

    #[test]
    fn bad_header_and_version_refused() {
        assert!(deserialize("toggle wifi on\n").is_err());
        assert!(deserialize("crabby-quicksettings 99\n").is_err());
        assert!(deserialize("").is_err());
    }
    #[test]
    fn schedule_roundtrip_and_off_records() {
        let mut state = QuickState::default();
        state.night_schedule = Some(DaySchedule::new(19 * 60, 7 * 60));
        let text = serialize(&state);
        assert!(text.contains("schedule night-light 19:00 07:00"), "{text}");
        assert!(text.contains("schedule dnd off"), "{text}");
        let (back, repairs) = deserialize(&text).unwrap();
        assert!(repairs.is_empty(), "{repairs:?}");
        assert_eq!(back, state);
        state.night_schedule = None;
        let (back, _) = deserialize(&serialize(&state)).unwrap();
        assert_eq!(back.night_schedule, None);
    }

    #[test]
    fn duplicate_malformed_and_unknown_records_become_notes() {
        let text = "\
crabby-quicksettings 1
toggle wifi off
toggle wifi on
toggle gps on
slider volume loud
slider volume 999999999999999999
profile turbo
muted maybe
schedule night-light 25:00 07:00
schedule bogus 01:00 02:00
toggle dnd on extra fields here
future-thing xyz
";
        let (state, repairs) = deserialize(text).unwrap();
        assert!(state.wifi, "last duplicate wins");
        assert_eq!(state.volume, 100, "huge slider clamps, not wraps");
        assert!(state.dnd, "valid record with trailing junk still applies");
        assert_eq!(state.night_schedule, None);
        // duplicate + gps + loud + clamp + turbo + muted + 2 schedule + trailing
        assert!(repairs.len() >= 8, "{repairs:?}");
        assert!(repairs.iter().any(|r| r.contains("duplicate toggle wifi")));
        assert!(repairs.iter().any(|r| r.contains("unknown record")));
        assert!(repairs.iter().any(|r| r.contains("malformed toggle")));
    }

    #[test]
    fn version0_migrates_and_header_must_come_first() {
        let (state, repairs) = deserialize("crabby-quicksettings 0\ntoggle dnd on\n").unwrap();
        assert!(state.dnd);
        assert_eq!(state.night_schedule, None);
        assert!(
            repairs.iter().any(|r| r.contains("migrated")),
            "{repairs:?}"
        );
        // Records before the header are not a store we trust.
        assert!(deserialize("toggle dnd on\ncrabby-quicksettings 1\n").is_err());
        // BOM + CRLF from a foreign editor still loads.
        let (state, repairs) =
            deserialize("\u{feff}crabby-quicksettings 1\r\ntoggle dnd on\r\n").unwrap();
        assert!(state.dnd);
        assert!(repairs.is_empty(), "{repairs:?}");
        // Duplicate header is a note, not a failure.
        let (_, repairs) = deserialize("crabby-quicksettings 1\ncrabby-quicksettings 1\n").unwrap();
        assert!(repairs.iter().any(|r| r.contains("duplicate store header")));
    }

    #[test]
    fn non_utf8_and_oversized_stores() {
        let mut bytes = b"crabby-quicksettings 1\ntoggle dnd on\n".to_vec();
        bytes.extend_from_slice(b"toggle wifi \xff\xfe\n");
        let (state, repairs) = deserialize_bytes(&bytes).unwrap();
        assert!(state.dnd, "intact records survive corruption");
        assert!(repairs.iter().any(|r| r.contains("UTF-8")), "{repairs:?}");
        let huge = vec![b'x'; MAX_STORE_BYTES + 1];
        assert!(deserialize_bytes(&huge).is_err());
        let long_line = format!(
            "crabby-quicksettings 1\n{}\ntoggle dnd on\n",
            "x".repeat(MAX_LINE_CHARS + 10)
        );
        let (state, repairs) = deserialize(&long_line).unwrap();
        assert!(state.dnd);
        assert!(repairs.iter().any(|r| r.contains("too long")));
    }

    #[test]
    fn save_load_roundtrip_leaves_no_temp_files() {
        let dir =
            std::env::temp_dir().join(format!("crabby-qs-persist-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("quicksettings.txt");
        let mut state = QuickState::default();
        state.apply(&Change::Toggle(Toggle::DarkMode, true));
        save_state(&state, &path).unwrap();
        // Second save over the first (rename path) also works.
        state.apply(&Change::Slider(Slider::Volume, 12));
        save_state(&state, &path).unwrap();
        let (back, repairs) = load_state(&path).unwrap();
        assert!(repairs.is_empty(), "{repairs:?}");
        assert_eq!(back, state);
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temp files left behind: {leftovers:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
