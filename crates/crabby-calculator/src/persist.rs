//! History-tape / memory / angle-mode / graph persistence: strict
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
//! graph <visible 0|1> <expression...>   (up to 4, optional)
//! graph-selected <index>                (optional)
//! graph-range <f64>                     (optional)
//! ```
//! Graph lines are additive within v1: older stores without
//! them load with the default single function, and the plain
//! history-only entry points accept and ignore them.
//! Expressions are the calculator's ASCII form (no newlines:
//! `sanitize` strips them), so they ride verbatim after the
//! result. Results are re-validated finite on load; a corrupt
//! line fails the whole load rather than silently dropping
//! entries, so the GUI can say the store is unreadable.

use std::path::Path;

use crate::calc::{Calculator, HistoryEntry, HISTORY_CAP};
use crate::engine::AngleMode;
use crate::graph::{GraphFunction, GraphState, MAX_GRAPH_FUNCTIONS};

pub const HEADER: &str = "crabby-calculator 1";

fn angle_key(mode: AngleMode) -> &'static str {
    match mode {
        AngleMode::Deg => "deg",
        AngleMode::Rad => "rad",
    }
}

pub fn serialize(calc: &Calculator) -> String {
    serialize_with_graph(calc, None)
}

pub fn serialize_with_graph(calc: &Calculator, graph: Option<&GraphState>) -> String {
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
    if let Some(graph) = graph {
        for f in graph.functions.iter().take(MAX_GRAPH_FUNCTIONS) {
            let expr = crate::calc::sanitize(&f.expr);
            out.push_str(&format!(
                "graph {} {}\n",
                if f.visible { 1 } else { 0 },
                expr
            ));
        }
        out.push_str(&format!("graph-selected {}\n", graph.selected));
        if graph.range.is_finite() && graph.range > 0.0 {
            out.push_str(&format!("graph-range {:?}\n", graph.range));
        }
    }
    out
}

/// Apply a store file to `calc` (history, memory, angle).
/// Graph lines, if present, are validated and ignored; use
/// [`deserialize_with_graph_into`] to restore them. The
/// current expression is session state and untouched.
pub fn deserialize_into(calc: &mut Calculator, text: &str) -> Result<(), String> {
    let mut graph = GraphState::new();
    deserialize_with_graph_into(calc, &mut graph, text)
}

/// Like [`deserialize_into`], also restoring the graphing
/// functions / selection / range when the store carries them
/// (stores without graph lines leave `graph` untouched).
pub fn deserialize_with_graph_into(
    calc: &mut Calculator,
    graph: &mut GraphState,
    text: &str,
) -> Result<(), String> {
    let mut lines = text.lines();
    match lines.next() {
        Some(h) if h.trim() == HEADER => {}
        _ => return Err("not a crabby-calculator store file (bad header)".into()),
    }
    let mut history: Vec<HistoryEntry> = Vec::new();
    let mut memory: Option<f64> = None;
    let mut angle: Option<AngleMode> = None;
    let mut functions: Vec<GraphFunction> = Vec::new();
    let mut graph_selected: Option<usize> = None;
    let mut graph_range: Option<f64> = None;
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
            Some("graph") => {
                let visible = match parts.next() {
                    Some("1") => true,
                    Some("0") => false,
                    _ => return Err(bad("graph visibility")),
                };
                let expression = parts.next().unwrap_or("");
                if expression.len() > 120 || functions.len() >= MAX_GRAPH_FUNCTIONS {
                    return Err(bad("graph function"));
                }
                functions.push(GraphFunction {
                    expr: crate::calc::sanitize(expression),
                    visible,
                });
            }
            Some("graph-selected") => {
                graph_selected = Some(
                    parts
                        .next()
                        .and_then(|v| v.parse().ok())
                        .ok_or_else(|| bad("graph selection"))?,
                );
            }
            Some("graph-range") => {
                graph_range = Some(
                    parts
                        .next()
                        .and_then(|v| v.parse::<f64>().ok())
                        .filter(|v| v.is_finite() && *v >= 1.0 && *v <= 1000.0)
                        .ok_or_else(|| bad("graph range"))?,
                );
            }
            _ => return Err(bad("record")),
        }
    }
    if history.len() > HISTORY_CAP {
        history.drain(..history.len() - HISTORY_CAP);
    }
    if !functions.is_empty() {
        let selected = graph_selected.unwrap_or(0);
        if selected >= functions.len() {
            return Err("graph selection out of range".into());
        }
        graph.functions = functions;
        graph.selected = selected;
        if let Some(range) = graph_range {
            graph.range = range;
        }
    } else if graph_selected.is_some() || graph_range.is_some() {
        return Err("graph selection/range without graph functions".into());
    }
    calc.history = history;
    calc.set_memory(memory);
    if let Some(angle) = angle {
        calc.angle = angle;
    }
    Ok(())
}

pub fn save(calc: &Calculator, path: &Path) -> Result<(), String> {
    save_with_graph(calc, None, path)
}

pub fn save_with_graph(
    calc: &Calculator,
    graph: Option<&GraphState>,
    path: &Path,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serialize_with_graph(calc, graph))
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot rename to {}: {e}", path.display()))
}

pub fn load_into(calc: &mut Calculator, path: &Path) -> Result<(), String> {
    let mut graph = GraphState::new();
    load_with_graph_into(calc, &mut graph, path)
}

pub fn load_with_graph_into(
    calc: &mut Calculator,
    graph: &mut GraphState,
    path: &Path,
) -> Result<(), String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    deserialize_with_graph_into(calc, graph, &text)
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
    #[test]
    fn graph_functions_roundtrip_and_old_stores_still_load() {
        let calc = Calculator::new();
        let mut graph = GraphState::demo();
        graph.selected = 2;
        graph.range = 6.5;
        let text = serialize_with_graph(&calc, Some(&graph));
        let mut back_calc = Calculator::new();
        let mut back = GraphState::new();
        deserialize_with_graph_into(&mut back_calc, &mut back, &text).unwrap();
        assert_eq!(back, graph);
        // History-only entry point accepts graph lines.
        deserialize_into(&mut back_calc, &text).unwrap();
        // Old store without graph lines leaves graph untouched.
        let old = serialize(&calc);
        let mut untouched = GraphState::demo();
        deserialize_with_graph_into(&mut back_calc, &mut untouched, &old).unwrap();
        assert_eq!(untouched, GraphState::demo());
        // Corrupt graph records fail wholesale, state untouched.
        let before = back.clone();
        for bad in [
            "crabby-calculator 1\ngraph 2 x\n",
            "crabby-calculator 1\ngraph 1 x\ngraph-selected 4\n",
            "crabby-calculator 1\ngraph-range 10\n",
            "crabby-calculator 1\ngraph 1 x\ngraph-range inf\n",
        ] {
            assert!(
                deserialize_with_graph_into(&mut back_calc, &mut back, bad).is_err(),
                "{bad}"
            );
            assert_eq!(back, before);
        }
        // Five functions exceed the cap and are refused.
        let five = format!("crabby-calculator 1\n{}", "graph 1 x\n".repeat(5));
        assert!(deserialize_with_graph_into(&mut back_calc, &mut back, &five).is_err());
    }
}
