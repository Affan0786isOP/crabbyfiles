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
//! ```
//! Unknown lines are ignored on load (forward compatibility); a
//! bad header is an error. Battery is deliberately NOT persisted:
//! it is a live readout, and restoring a stale percentage would be
//! fake data. Values are clamped to slider floors on load, and the
//! airplane invariant (airplane on => radios off) is repaired
//! rather than trusting a hand-edited or torn file.

use std::path::Path;

use crate::model::{PowerProfile, QuickState, Slider, Toggle};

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

/// Parse a store file into a state (battery left `None` — callers
/// seed it from a live probe). Returns the state plus human-readable
/// repair notes for anything that had to be fixed up, so the UI can
/// say what happened instead of silently changing settings.
pub fn deserialize(text: &str) -> Result<(QuickState, Vec<String>), String> {
    let mut state = QuickState::default();
    let mut repairs = Vec::new();
    let mut saw_header = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        match parts.next() {
            Some("crabby-quicksettings") => {
                let version = parts.next().unwrap_or("");
                if version != "1" {
                    return Err(format!(
                        "unsupported quick-settings store version {version:?}"
                    ));
                }
                saw_header = true;
            }
            Some("toggle") => {
                if let (Some(t), Some(on)) = (
                    parts.next().and_then(Toggle::from_id),
                    parse_on_off(parts.next()),
                ) {
                    state.set_persisted_toggle(t, on);
                }
            }
            Some("slider") => {
                if let (Some(s), Some(v)) = (
                    parts.next().and_then(Slider::from_id),
                    parts.next().and_then(|v| v.parse::<i32>().ok()),
                ) {
                    let clamped = s.clamp(v);
                    if clamped as i32 != v {
                        repairs.push(format!(
                            "{} {}% clamped to {}% (allowed range)",
                            s.label(),
                            v,
                            clamped
                        ));
                    }
                    state.set_persisted_slider(s, clamped);
                }
            }
            Some("muted") => {
                if let Some(m) = parse_on_off(parts.next()) {
                    state.muted = m;
                }
            }
            Some("profile") => {
                if let Some(p) = parts.next().and_then(PowerProfile::from_id) {
                    state.power_profile = p;
                }
            }
            Some("saved-radios") => {
                if let (Some(w), Some(b)) = (parse_on_off(parts.next()), parse_on_off(parts.next()))
                {
                    state.set_saved_radios(Some((w, b)));
                }
            }
            // Unknown record: ignore for forward compatibility.
            _ => {}
        }
    }
    if !saw_header {
        return Err("not a crabby-quicksettings store (missing header)".into());
    }
    repairs.extend(state.repair_invariants());
    Ok((state, repairs))
}

/// Load state from `path`. A missing file is an error the caller
/// treats as "fresh profile".
pub fn load_state(path: &Path) -> Result<(QuickState, Vec<String>), String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("could not read {}: {e}", path.display()))?;
    deserialize(&text)
}

/// Save state atomically: write a sibling temp file, then rename.
pub fn save_state(state: &QuickState, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
        }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serialize(state))
        .map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("could not save {}: {e}", path.display()))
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
}
