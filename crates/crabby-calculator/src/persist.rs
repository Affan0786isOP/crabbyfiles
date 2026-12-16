//! History-tape / memory / angle-mode persistence: strict
//! line-oriented store with atomic save (write temp, then
//! rename), following the suite pattern. Pure std, no new
//! dependencies.
//!
//! Format (v1):
//! ```text
//! crabby-calculator 1
//! angle deg|rad
//! memory <f64>            (omitted when unset)
//! history <result f64> <expression...>
//! ```
//! Expressions are the calculator's ASCII form (no newlines:
//! `sanitize` strips them), so they ride verbatim after the
//! result. Results are re-validated finite on load; a corrupt
//! line fails the whole load rather than silently dropping
//! entries, so the GUI can say the store is unreadable.

use std::path::Path;

use crate::calc::{Calculator, HistoryEntry, HISTORY_CAP};
use crate::engine::AngleMode;

pub const HEADER: &str = "crabby-calculator 1";

fn angle_key(mode: AngleMode) -> &'static str {
    match mode {
        AngleMode::Deg => "deg",
        AngleMode::Rad => "rad",
    }
}

pub fn serialize(calc: &Calculator) -> String {
    let mut out = String::from(HEADER);
    out.push('\n');
    out.push_str(&format!("angle {}\n", angle_key(calc.angle)));
    if let Some(memory) = calc.memory() {
        if memory.is_finite() {
            out.push_str(&format!("memory {memory:?}\n"));
        }
    }
    for entry in &calc.history {
        if entry.result.is_finite() {
            out.push_str(&format!(
                "history {:?} {}\n",
                entry.result, entry.expression
            ));
        }
    }
    out
}

/// Apply a store file to `calc` (history, memory, angle).
/// The current expression is session state and untouched.
pub fn deserialize_into(calc: &mut Calculator, text: &str) -> Result<(), String> {
    let mut lines = text.lines();
    match lines.next() {
        Some(h) if h.trim() == HEADER => {}
        _ => return Err("not a crabby-calculator store file (bad header)".into()),
    }
    let mut history: Vec<HistoryEntry> = Vec::new();
    let mut memory: Option<f64> = None;
    let mut angle: Option<AngleMode> = None;
    for (n, line) in lines.enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let bad = |what: &str| format!("line {}: bad {what}", n + 2);
        let mut parts = line.splitn(3, ' ');
        match parts.next() {
            Some("angle") => {
                angle = Some(match parts.next() {
                    Some("deg") => AngleMode::Deg,
                    Some("rad") => AngleMode::Rad,
                    _ => return Err(bad("angle mode")),
                });
            }
            Some("memory") => {
                let value: f64 = parts
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|v: &f64| v.is_finite())
                    .ok_or_else(|| bad("memory value"))?;
                memory = Some(value);
            }
            Some("history") => {
                let result: f64 = parts
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|v: &f64| v.is_finite())
                    .ok_or_else(|| bad("history result"))?;
                let expression = parts.next().ok_or_else(|| bad("history expression"))?;
                if expression.is_empty() || expression.len() > 500 {
                    return Err(bad("history expression"));
                }
                history.push(HistoryEntry {
                    expression: crate::calc::sanitize(expression),
                    result,
                });
            }
            _ => return Err(bad("record")),
        }
    }
    if history.len() > HISTORY_CAP {
        history.drain(..history.len() - HISTORY_CAP);
    }
    calc.history = history;
    calc.set_memory(memory);
    if let Some(angle) = angle {
        calc.angle = angle;
    }
    Ok(())
}

pub fn save(calc: &Calculator, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serialize(calc))
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot rename to {}: {e}", path.display()))
}

pub fn load_into(calc: &mut Calculator, path: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    deserialize_into(calc, &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calc::Key;

    #[test]
    fn roundtrip_history_memory_angle() {
        let mut calc = Calculator::new();
        calc.set_expression("48*15+120");
        calc.press(Key::Equals);
        calc.set_expression("sqrt(2)*1000");
        calc.press(Key::Equals);
        calc.set_memory(Some(42.5));
        calc.angle = AngleMode::Rad;
        let text = serialize(&calc);
        let mut back = Calculator::new();
        deserialize_into(&mut back, &text).unwrap();
        assert_eq!(back.history.len(), 2);
        assert_eq!(back.history[0].expression, "48*15+120");
        assert_eq!(back.history[0].result, 840.0);
        assert_eq!(back.memory(), Some(42.5));
        assert_eq!(back.angle, AngleMode::Rad);
    }

    #[test]
    fn corrupt_store_is_refused_wholesale() {
        let mut calc = Calculator::demo();
        let before = calc.history.len();
        assert!(deserialize_into(&mut calc, "nope").is_err());
        assert!(
            deserialize_into(&mut calc, "crabby-calculator 1\nhistory notanumber 1+1\n").is_err()
        );
        assert!(deserialize_into(&mut calc, "crabby-calculator 1\nmemory inf\n").is_err());
        // Failed loads leave the calculator untouched.
        assert_eq!(calc.history.len(), before);
    }

    #[test]
    fn history_is_capped_on_load() {
        let mut text = String::from("crabby-calculator 1\n");
        for i in 0..(HISTORY_CAP + 25) {
            text.push_str(&format!("history {i}.0 {i}+0\n"));
        }
        let mut calc = Calculator::new();
        deserialize_into(&mut calc, &text).unwrap();
        assert_eq!(calc.history.len(), HISTORY_CAP);
        assert_eq!(calc.history[0].result, 25.0);
    }
}
