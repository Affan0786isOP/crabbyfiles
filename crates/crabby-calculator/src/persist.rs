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
//!
//! Hardening invariants:
//! - Loads are size-capped ([`MAX_STORE_BYTES`]) before and
//!   during the file read, so a huge or growing file cannot
//!   exhaust memory; only the newest [`HISTORY_CAP`] history
//!   entries are retained while parsing.
//! - Singleton records (`angle`, `memory`, `graph-selected`,
//!   `graph-range`) may appear at most once and carry no
//!   trailing tokens: duplicates or junk are corruption, not
//!   last-one-wins.
//! - Serializing never writes a store the loader would refuse:
//!   history expressions are sanitized (a newline can never
//!   inject a record), non-finite results/memory and empty or
//!   overlong history expressions are skipped, history is
//!   capped to the newest entries, graph expressions are
//!   truncated to the loader cap, the graph selection is
//!   clamped to an existing slot, the graph range is clamped
//!   to the loader's range, and an empty graph writes no
//!   graph records at all.
//! - Compatibility is kept where it is unambiguous: a UTF-8
//!   BOM, CRLF line endings, blank lines, records in any
//!   order, and pre-graph stores all load. A future header
//!   version is refused with an explicit unsupported-version
//!   error instead of a generic bad-header one.

use std::io::Read;
use std::path::Path;

use crate::calc::{Calculator, HistoryEntry, HISTORY_CAP};
use crate::engine::AngleMode;
use crate::graph::{GraphFunction, GraphState, MAX_GRAPH_FUNCTIONS};

pub const HEADER: &str = "crabby-calculator 1";

/// Largest store accepted on load. A maximal legitimate store
/// (200 history entries with 500-byte expressions, memory,
/// angle, four graph functions) is about 108 KiB; the cap
/// leaves headroom for older stores carrying more than
/// [`HISTORY_CAP`] history lines (only the newest are kept)
/// while still bounding memory use on a corrupt file.
pub const MAX_STORE_BYTES: usize = 256 * 1024;

/// Longest history expression the store carries. Longer
/// expressions can be typed/pasted and evaluated, but are
/// skipped on save rather than written into a store the
/// loader would then refuse wholesale.
pub const MAX_HISTORY_EXPRESSION: usize = 500;

/// Longest graph expression the store carries (the Graphing
/// tab caps typing at the same length).
pub const MAX_GRAPH_EXPRESSION: usize = 120;

/// Graph range bounds the loader accepts; serializing clamps
/// into them (the Graphing tab's zoom does the same).
pub const MIN_GRAPH_RANGE: f64 = 1.0;
pub const MAX_GRAPH_RANGE: f64 = 1000.0;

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
    // Only entries the loader accepts, newest HISTORY_CAP of
    // them. Sanitizing here (not just on load) means a
    // programmatically-built history entry containing a
    // newline cannot inject extra records into the store.
    let mut entries: Vec<(f64, String)> = calc
        .history
        .iter()
        .filter(|entry| entry.result.is_finite())
        .map(|entry| (entry.result, crate::calc::sanitize(&entry.expression)))
        .filter(|(_, expr)| !expr.is_empty() && expr.len() <= MAX_HISTORY_EXPRESSION)
        .collect();
    if entries.len() > HISTORY_CAP {
        entries.drain(..entries.len() - HISTORY_CAP);
    }
    for (result, expression) in entries {
        out.push_str(&format!("history {result:?} {expression}\n"));
    }
    if let Some(graph) = graph {
        let functions: Vec<&GraphFunction> =
            graph.functions.iter().take(MAX_GRAPH_FUNCTIONS).collect();
        // An empty graph writes no graph records: a bare
        // graph-selected/graph-range is (rightly) refused by
        // the loader as orphaned.
        if !functions.is_empty() {
            for f in &functions {
                let expr: String = crate::calc::sanitize(&f.expr)
                    .chars()
                    .take(MAX_GRAPH_EXPRESSION)
                    .collect();
                out.push_str(&format!(
                    "graph {} {}\n",
                    if f.visible { 1 } else { 0 },
                    expr
                ));
            }
            let selected = graph.selected.min(functions.len() - 1);
            out.push_str(&format!("graph-selected {selected}\n"));
            if graph.range.is_finite() {
                let range = graph.range.clamp(MIN_GRAPH_RANGE, MAX_GRAPH_RANGE);
                out.push_str(&format!("graph-range {range:?}\n"));
            }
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
/// A store without an `angle` record keeps the calculator's
/// current angle; a store without `memory` clears it (unset
/// is how an absent memory register is represented).
/// On any error, `calc` and `graph` are left untouched.
pub fn deserialize_with_graph_into(
    calc: &mut Calculator,
    graph: &mut GraphState,
    text: &str,
) -> Result<(), String> {
    if text.len() > MAX_STORE_BYTES {
        return Err(format!(
            "crabby-calculator store too large ({} bytes, limit {MAX_STORE_BYTES})",
            text.len()
        ));
    }
    // A store re-saved by a text editor may carry a BOM.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    match lines.next() {
        Some(h) if h.trim() == HEADER => {}
        Some(h) if h.trim().starts_with("crabby-calculator ") => {
            return Err(format!(
                "unsupported crabby-calculator store version {:?} (expected {HEADER:?})",
                h.trim()
            ));
        }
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
                if angle.is_some() {
                    return Err(bad("duplicate angle record"));
                }
                angle = Some(match parts.next() {
                    Some("deg") => AngleMode::Deg,
                    Some("rad") => AngleMode::Rad,
                    _ => return Err(bad("angle mode")),
                });
                if parts.next().is_some() {
                    return Err(bad("angle record (trailing data)"));
                }
            }
            Some("memory") => {
                if memory.is_some() {
                    return Err(bad("duplicate memory record"));
                }
                let value: f64 = parts
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|v: &f64| v.is_finite())
                    .ok_or_else(|| bad("memory value"))?;
                if parts.next().is_some() {
                    return Err(bad("memory record (trailing data)"));
                }
                memory = Some(value);
            }
            Some("history") => {
                let result: f64 = parts
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|v: &f64| v.is_finite())
                    .ok_or_else(|| bad("history result"))?;
                let expression = parts.next().ok_or_else(|| bad("history expression"))?;
                if expression.is_empty() || expression.len() > MAX_HISTORY_EXPRESSION {
                    return Err(bad("history expression"));
                }
                let expression = crate::calc::sanitize(expression);
                if expression.is_empty() {
                    // Nothing the engine understands survived
                    // sanitizing; keeping it would write back
                    // as an unloadable empty-expression record.
                    return Err(bad("history expression"));
                }
                history.push(HistoryEntry { expression, result });
                // Bound retained entries while parsing: an old
                // store may carry more than the cap, but only
                // the newest HISTORY_CAP survive the load.
                if history.len() > 2 * HISTORY_CAP {
                    history.drain(..HISTORY_CAP);
                }
            }
            Some("graph") => {
                let visible = match parts.next() {
                    Some("1") => true,
                    Some("0") => false,
                    _ => return Err(bad("graph visibility")),
                };
                let expression = parts.next().unwrap_or("");
                if expression.len() > MAX_GRAPH_EXPRESSION || functions.len() >= MAX_GRAPH_FUNCTIONS
                {
                    return Err(bad("graph function"));
                }
                functions.push(GraphFunction {
                    expr: crate::calc::sanitize(expression),
                    visible,
                });
            }
            Some("graph-selected") => {
                if graph_selected.is_some() {
                    return Err(bad("duplicate graph-selected record"));
                }
                graph_selected = Some(
                    parts
                        .next()
                        .and_then(|v| v.parse().ok())
                        .ok_or_else(|| bad("graph selection"))?,
                );
                if parts.next().is_some() {
                    return Err(bad("graph-selected record (trailing data)"));
                }
            }
            Some("graph-range") => {
                if graph_range.is_some() {
                    return Err(bad("duplicate graph-range record"));
                }
                graph_range = Some(
                    parts
                        .next()
                        .and_then(|v| v.parse::<f64>().ok())
                        .filter(|v| v.is_finite() && *v >= MIN_GRAPH_RANGE && *v <= MAX_GRAPH_RANGE)
                        .ok_or_else(|| bad("graph range"))?,
                );
                if parts.next().is_some() {
                    return Err(bad("graph-range record (trailing data)"));
                }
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
    let write_tmp = |tmp: &Path| -> Result<(), String> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // Private from creation, not just after the write:
            // history/memory are the user's own numbers.
            options.mode(0o600);
        }
        let mut file = options
            .open(tmp)
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        use std::io::Write;
        file.write_all(serialize_with_graph(calc, graph).as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // A pre-existing temp file keeps its old mode on
            // open; tighten it before the rename either way.
            let _ = std::fs::set_permissions(tmp, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    };
    if let Err(e) = write_tmp(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot rename to {}: {e}", path.display())
    })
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
    let file =
        std::fs::File::open(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    // Read at most one byte past the cap: an oversized (or
    // still-growing) file is refused without ever being held
    // in memory whole.
    let mut bytes = Vec::new();
    file.take(MAX_STORE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if bytes.len() > MAX_STORE_BYTES {
        return Err(format!(
            "crabby-calculator store {} too large (limit {MAX_STORE_BYTES} bytes)",
            path.display()
        ));
    }
    let text = String::from_utf8(bytes).map_err(|_| {
        format!(
            "crabby-calculator store {} is not valid UTF-8",
            path.display()
        )
    })?;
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
        // Far past the cap (bounded retention while parsing):
        // still exactly the newest entries, in order.
        let mut text = String::from("crabby-calculator 1\n");
        for i in 0..1000 {
            text.push_str(&format!("history {i}.0 {i}+0\n"));
        }
        deserialize_into(&mut calc, &text).unwrap();
        assert_eq!(calc.history.len(), HISTORY_CAP);
        assert_eq!(calc.history[0].result, 800.0);
        assert_eq!(calc.history[HISTORY_CAP - 1].result, 999.0);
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

    #[test]
    fn serialize_never_writes_an_unloadable_store() {
        let mut calc = Calculator::new();
        calc.set_memory(Some(f64::INFINITY));
        // Entries the loader would refuse, plus an injection
        // attempt, plus more than the cap of valid entries.
        calc.history.push(HistoryEntry {
            expression: "1+1".into(),
            result: f64::NAN,
        });
        calc.history.push(HistoryEntry {
            expression: String::new(),
            result: 1.0,
        });
        calc.history.push(HistoryEntry {
            expression: "1+1\nmemory 999".into(),
            result: 2.0,
        });
        calc.history.push(HistoryEntry {
            expression: "1+".repeat(300),
            result: 3.0,
        });
        for i in 0..(HISTORY_CAP + 10) {
            calc.history.push(HistoryEntry {
                expression: format!("{i}+0"),
                result: i as f64,
            });
        }
        let mut graph = GraphState {
            functions: (0..6)
                .map(|i| GraphFunction::new(format!("x+{i}")))
                .collect(),
            selected: 99,
            range: 0.25,
        };
        graph.functions[0].expr = "x+".repeat(100);
        let text = serialize_with_graph(&calc, Some(&graph));
        assert!(
            !text.lines().any(|l| l == "memory 999"),
            "newline injection must not become a record:\n{text}"
        );
        let mut back_calc = Calculator::new();
        back_calc.set_memory(Some(1.0));
        let mut back = GraphState::new();
        deserialize_with_graph_into(&mut back_calc, &mut back, &text).unwrap();
        // Non-finite memory was omitted, so the register clears.
        assert_eq!(back_calc.memory(), None);
        assert_eq!(back_calc.history.len(), HISTORY_CAP);
        assert_eq!(back_calc.history[HISTORY_CAP - 1].result, 209.0);
        assert_eq!(back.functions.len(), MAX_GRAPH_FUNCTIONS);
        assert_eq!(back.selected, MAX_GRAPH_FUNCTIONS - 1);
        assert_eq!(back.functions[0].expr.len(), MAX_GRAPH_EXPRESSION);
        assert_eq!(back.range, MIN_GRAPH_RANGE);
        // Range above the cap clamps down; non-finite omits.
        for (range, expected) in [(5000.0, Some(MAX_GRAPH_RANGE)), (f64::NAN, None)] {
            graph.range = range;
            let text = serialize_with_graph(&calc, Some(&graph));
            let mut back = GraphState::new();
            back.range = 7.0;
            deserialize_with_graph_into(&mut back_calc, &mut back, &text).unwrap();
            assert_eq!(back.range, expected.unwrap_or(7.0), "range {range}");
        }
        // An empty graph writes no orphaned graph records and
        // leaves the loaded graph untouched.
        let empty = GraphState {
            functions: Vec::new(),
            selected: 0,
            range: 10.0,
        };
        let text = serialize_with_graph(&calc, Some(&empty));
        assert!(!text.contains("graph"), "{text}");
        let mut untouched = GraphState::demo();
        deserialize_with_graph_into(&mut back_calc, &mut untouched, &text).unwrap();
        assert_eq!(untouched, GraphState::demo());
    }

    #[test]
    fn duplicate_and_trailing_records_are_refused_wholesale() {
        let mut calc = Calculator::demo();
        calc.set_memory(Some(42.0));
        let mut graph = GraphState::demo();
        let before_history = calc.history.len();
        let before_graph = graph.clone();
        for bad in [
            "crabby-calculator 1\nangle deg\nangle rad\n",
            "crabby-calculator 1\nmemory 1\nmemory 2\n",
            "crabby-calculator 1\ngraph 1 x\ngraph-selected 0\ngraph-selected 0\n",
            "crabby-calculator 1\ngraph 1 x\ngraph-range 10\ngraph-range 20\n",
            "crabby-calculator 1\nangle deg extra\n",
            "crabby-calculator 1\nmemory 1 2\n",
            "crabby-calculator 1\ngraph 1 x\ngraph-selected 0 junk\n",
            "crabby-calculator 1\ngraph 1 x\ngraph-range 10 junk\n",
        ] {
            assert!(
                deserialize_with_graph_into(&mut calc, &mut graph, bad).is_err(),
                "{bad}"
            );
            assert_eq!(calc.history.len(), before_history, "{bad}");
            assert_eq!(calc.memory(), Some(42.0), "{bad}");
            assert_eq!(graph, before_graph, "{bad}");
        }
    }

    #[test]
    fn numeric_and_length_strictness() {
        let mut calc = Calculator::new();
        let mut graph = GraphState::new();
        let long_history = format!("crabby-calculator 1\nhistory 1 {}\n", "1+".repeat(251));
        let long_graph = format!("crabby-calculator 1\ngraph 1 {}\n", "x+".repeat(61));
        for bad in [
            "crabby-calculator 1\nmemory NaN\n",
            "crabby-calculator 1\nhistory 1e999 1+1\n",
            "crabby-calculator 1\nhistory NaN 1+1\n",
            // Expression with nothing the engine understands.
            "crabby-calculator 1\nhistory 1 \u{3c0}\u{3c0}\n",
            "crabby-calculator 1\ngraph 1 x\ngraph-range 0\n",
            "crabby-calculator 1\ngraph 1 x\ngraph-range 0.5\n",
            "crabby-calculator 1\ngraph 1 x\ngraph-range 1000.1\n",
            "crabby-calculator 1\ngraph 1 x\ngraph-range -5\n",
            "crabby-calculator 1\ngraph 1 x\ngraph-range NaN\n",
            "crabby-calculator 1\ngraph 1 x\ngraph-selected -1\n",
            "crabby-calculator 1\ngraph 1 x\ngraph-selected 1.5\n",
            "crabby-calculator 1\ngraph 1 x\ngraph-selected 99999999999999999999\n",
            long_history.as_str(),
            long_graph.as_str(),
        ] {
            assert!(
                deserialize_with_graph_into(&mut calc, &mut graph, bad).is_err(),
                "{bad}"
            );
        }
        // Boundary values load.
        let ok = "crabby-calculator 1\ngraph 1 x\ngraph-range 1000\n";
        deserialize_with_graph_into(&mut calc, &mut graph, ok).unwrap();
        assert_eq!(graph.range, MAX_GRAPH_RANGE);
        // A future version is named, not lumped in as corrupt.
        let err = deserialize_into(&mut calc, "crabby-calculator 2\nangle deg\n").unwrap_err();
        assert!(err.contains("unsupported"), "{err}");
    }

    #[test]
    fn store_size_cap_boundary_and_oversized_file() {
        let mut calc = Calculator::new();
        // Blank lines pad a valid store to exactly the cap.
        let mut text = String::from("crabby-calculator 1\nangle rad\n");
        text.push_str(&"\n".repeat(MAX_STORE_BYTES - text.len()));
        assert_eq!(text.len(), MAX_STORE_BYTES);
        deserialize_into(&mut calc, &text).unwrap();
        assert_eq!(calc.angle, AngleMode::Rad);
        text.push('\n');
        let err = deserialize_into(&mut calc, &text).unwrap_err();
        assert!(err.contains("too large"), "{err}");
        // The file path refuses oversized input the same way,
        // without reading it whole.
        let dir = std::env::temp_dir().join(format!("crabby-calc-persist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.store");
        std::fs::write(&path, &text).unwrap();
        let err = load_into(&mut calc, &path).unwrap_err();
        assert!(err.contains("too large"), "{err}");
        // Invalid UTF-8 is its own error, state untouched.
        std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        let err = load_into(&mut calc, &path).unwrap_err();
        assert!(err.contains("UTF-8"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compat_bom_crlf_blank_lines_and_record_order() {
        let text = "\u{feff}crabby-calculator 1\r\n\r\ngraph-selected 1\r\n\
                    graph-range 6.5\r\ngraph 1 sin(x)\r\ngraph 0 \r\n\
                    history 2 1+1\r\nmemory 42.5\r\n";
        let mut calc = Calculator::new();
        calc.angle = AngleMode::Rad;
        let mut graph = GraphState::new();
        deserialize_with_graph_into(&mut calc, &mut graph, text).unwrap();
        assert_eq!(calc.history.len(), 1);
        assert_eq!(calc.memory(), Some(42.5));
        // No angle record: current angle is kept.
        assert_eq!(calc.angle, AngleMode::Rad);
        assert_eq!(graph.functions.len(), 2);
        assert_eq!(graph.selected, 1);
        assert_eq!(graph.range, 6.5);
        // A cleared (empty) graph slot is legitimate state.
        assert_eq!(graph.functions[1].expr, "");
        assert!(!graph.functions[1].visible);
    }

    #[test]
    fn save_load_file_roundtrip_leaves_no_temp() {
        let dir =
            std::env::temp_dir().join(format!("crabby-calc-persist-save-{}", std::process::id()));
        let path = dir.join("nested").join("calc.store");
        let mut calc = Calculator::demo();
        calc.angle = AngleMode::Rad;
        let graph = GraphState::demo();
        save_with_graph(&calc, Some(&graph), &path).unwrap();
        assert!(!path.with_extension("tmp").exists(), "temp renamed away");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let mut back_calc = Calculator::new();
        let mut back = GraphState::new();
        load_with_graph_into(&mut back_calc, &mut back, &path).unwrap();
        assert_eq!(back_calc.history.len(), calc.history.len());
        assert_eq!(back_calc.memory(), calc.memory());
        assert_eq!(back_calc.angle, AngleMode::Rad);
        assert_eq!(back, graph);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
