//! Semantic agent API: a UI-free facade over the calculator for
//! agents and automation, following the suite pattern (see
//! crabby-services): explicit permissions, confirmation for
//! state-changing control actions, and an audit entry for every
//! evaluation and control attempt, allowed or refused.
//!
//! This is a library facade, not a network service: nothing here
//! opens a socket. A future suite agent bus can expose it once
//! transport + caller authentication exist; until then the GUI
//! and tests are the only callers, which the README labels.

use crate::calc::{Calculator, HistoryEntry};
use crate::convert::convert_named;
use crate::engine::{evaluate, AngleMode};

/// Shared suite types (crabby-agent-types), re-exported under the
/// historical names. `can_read_sensitive` is unused by the
/// calculator (nothing here is sensitive) and stays false.
pub use crabby_agent_types::{ActionInfo, AgentPermissions, AuditEntry};

/// Audit trail bound: refusal spam must not grow memory
/// without limit. Oldest entries drop, counted by
/// `audit_dropped()` so hosts can tell the head is incomplete.
pub const MAX_AUDIT_ENTRIES: usize = 1024;
/// Agent expression size cap, in bytes.
pub const MAX_EXPRESSION_BYTES: usize = 4096;
/// Agent expression recursion cap: parenthesis nesting plus
/// unary/power/bare-function chains (see `recursion_depth`).
pub const MAX_EXPRESSION_DEPTH: usize = 64;
/// Category/unit name cap for `convert`, in bytes. Real names
/// are far shorter; this bounds audit/error echo of caller text.
pub const MAX_CONVERT_NAME_BYTES: usize = 128;

pub struct AgentApi {
    pub calc: Calculator,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
    audit_dropped: u64,
}

impl AgentApi {
    pub fn new(calc: Calculator, permissions: AgentPermissions) -> Self {
        Self {
            calc,
            permissions,
            audit: Vec::new(),
            audit_dropped: 0,
        }
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool, undo: &str) {
        // Caller text (expressions, unit names) lands in audit
        // details: strip control characters so an escape/newline
        // cannot inject into host logs, and cap the length.
        let detail = sanitize(&detail, 512);
        let undo = sanitize(undo, 256);
        if self.audit.len() >= MAX_AUDIT_ENTRIES {
            self.audit.remove(0);
            self.audit_dropped = self.audit_dropped.saturating_add(1);
        }
        self.audit
            .push(AuditEntry::new(now, action, detail, ok, &undo));
    }

    /// Entries dropped from the head of the bounded audit trail.
    pub fn audit_dropped(&self) -> u64 {
        self.audit_dropped
    }

    /// Evaluate an expression without touching the visible
    /// calculator state; the attempt is audited either way.
    pub fn evaluate(&mut self, expr: &str, mode: AngleMode, now: i64) -> Result<f64, String> {
        if !self.permissions.can_read {
            self.log(now, "evaluate", expr.into(), false, "no state changed");
            return Err("permission denied: agent may not read the calculator".into());
        }
        // Bound agent input before the recursive-descent engine:
        // unbounded length / recursion is a stack and CPU vector
        // once a bus exposes this facade. Parenthesis depth alone
        // is not the recursion: unary chains (`----1`), power
        // chains (`2^2^2^...`) and bare-function chains
        // (`sqrt sqrt sqrt 16`) recurse without any parenthesis.
        if expr.len() > MAX_EXPRESSION_BYTES || recursion_depth(expr) > MAX_EXPRESSION_DEPTH {
            self.log(
                now,
                "evaluate",
                "expression too large/deep".into(),
                false,
                "no state changed",
            );
            return Err("expression too large or too deeply nested".into());
        }
        match evaluate(expr, mode) {
            Ok(v) => {
                self.log(
                    now,
                    "evaluate",
                    format!("{expr} = {v}"),
                    true,
                    "no state changed",
                );
                Ok(v)
            }
            Err(e) => {
                self.log(
                    now,
                    "evaluate",
                    format!("{expr}: {e}"),
                    false,
                    "no state changed",
                );
                Err(e.to_string())
            }
        }
    }

    pub fn convert(
        &mut self,
        category: &str,
        value: f64,
        from: &str,
        to: &str,
        now: i64,
    ) -> Result<f64, String> {
        if !self.permissions.can_read {
            self.log(now, "convert", category.into(), false, "no state changed");
            return Err("permission denied: agent may not read the calculator".into());
        }
        if [category, from, to]
            .iter()
            .any(|name| name.is_empty() || name.len() > MAX_CONVERT_NAME_BYTES)
        {
            self.log(
                now,
                "convert",
                "refused: category/unit name empty or too long".into(),
                false,
                "no state changed",
            );
            return Err("category/unit name empty or too long".into());
        }
        if !value.is_finite() {
            self.log(
                now,
                "convert",
                format!("refused: non-finite value {value} {from} -> {to} ({category})"),
                false,
                "no state changed",
            );
            return Err("conversion value is not finite".into());
        }
        let result = convert_named(category, value, from, to).and_then(|v| {
            // Linear/affine conversion of a finite value can still
            // overflow to infinity (or NaN via 0 * inf factors in
            // reciprocal categories); never hand that back as a
            // successful number.
            if v.is_finite() {
                Ok(v)
            } else {
                Err("conversion result is not finite".into())
            }
        });
        self.log(
            now,
            "convert",
            format!(
                "{value} {from} -> {to} ({category}): {:?}",
                result
                    .as_ref()
                    .map(|v| v.to_string())
                    .unwrap_or_else(|e| e.clone())
            ),
            result.is_ok(),
            "no state changed",
        );
        result
    }

    pub fn history(&self) -> Result<&[HistoryEntry], String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the calculator".into());
        }
        Ok(&self.calc.history)
    }

    pub fn memory(&self) -> Result<Option<f64>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the calculator".into());
        }
        Ok(self.calc.memory())
    }

    /// What this caller may do, so an agent can plan without
    /// guessing or probing with refused calls.
    pub fn actions(&self) -> Vec<ActionInfo> {
        let control_reason = if !self.permissions.can_control {
            "permission denied: agent has read-only access".to_string()
        } else if self.permissions.require_confirmation {
            "allowed with explicit confirmation".to_string()
        } else {
            "allowed".to_string()
        };
        vec![
            ActionInfo::new(
                "evaluate",
                "Evaluate an expression (angle mode explicit)",
                self.permissions.can_read,
                false,
                if self.permissions.can_read {
                    "allowed".into()
                } else {
                    "permission denied: agent may not read".into()
                },
            ),
            ActionInfo::new(
                "convert",
                "Convert between units in a category",
                self.permissions.can_read,
                false,
                if self.permissions.can_read {
                    "allowed".into()
                } else {
                    "permission denied: agent may not read".into()
                },
            ),
            ActionInfo::new(
                "history",
                "Calculation history tape",
                self.permissions.can_read,
                false,
                if self.permissions.can_read {
                    "allowed".into()
                } else {
                    "permission denied: agent may not read".into()
                },
            ),
            ActionInfo::new(
                "memory",
                "Memory register value",
                self.permissions.can_read,
                false,
                if self.permissions.can_read {
                    "allowed".into()
                } else {
                    "permission denied: agent may not read".into()
                },
            ),
            ActionInfo::new(
                "clear_history",
                "Clear the calculation history tape",
                self.permissions.can_control,
                self.permissions.can_control && self.permissions.require_confirmation,
                control_reason.clone(),
            )
            .mutating(crabby_agent_types::PermissionLevel::ReadWrite),
            ActionInfo::new(
                "set_memory",
                "Set or clear the memory register",
                self.permissions.can_control,
                self.permissions.can_control && self.permissions.require_confirmation,
                control_reason,
            )
            .mutating(crabby_agent_types::PermissionLevel::ReadWrite),
        ]
    }

    fn gate(&mut self, action: &str, confirmed: bool, now: i64) -> Result<(), String> {
        if !self.permissions.can_control {
            self.log(
                now,
                action,
                "refused: read-only".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent has read-only access".into());
        }
        if self.permissions.require_confirmation && !confirmed {
            self.log(
                now,
                action,
                "refused: confirmation required".into(),
                false,
                "no state changed",
            );
            return Err("confirmation required for this action".into());
        }
        Ok(())
    }

    pub fn clear_history(&mut self, confirmed: bool, now: i64) -> Result<usize, String> {
        self.gate("clear_history", confirmed, now)?;
        let n = self.calc.history.len();
        self.calc.clear_history();
        self.log(
            now,
            "clear_history",
            format!("cleared {n} entries"),
            true,
            "history cannot be restored through this facade",
        );
        Ok(n)
    }

    pub fn set_memory(
        &mut self,
        value: Option<f64>,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("set_memory", confirmed, now)?;
        if let Some(v) = value {
            if !v.is_finite() {
                self.log(
                    now,
                    "set_memory",
                    format!("refused: non-finite memory value {v}"),
                    false,
                    "no state changed",
                );
                return Err("memory value is not finite".into());
            }
        }
        let before = self.calc.memory();
        self.calc.set_memory(value);
        self.log(
            now,
            "set_memory",
            format!("memory {before:?} -> {value:?}"),
            true,
            &format!("set memory back to {before:?} to undo"),
        );
        Ok(())
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

/// Replace control characters with spaces and truncate to
/// `max_chars` characters (with an ellipsis marker), so caller
/// text in audit entries is bounded and cannot inject escape
/// sequences or fake log lines into host rendering.
fn sanitize(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i >= max_chars {
            out.push_str("...");
            break;
        }
        out.push(if c.is_control() { ' ' } else { c });
    }
    out
}

/// Estimate the recursive-descent parser's recursion depth for
/// an expression: parenthesis nesting plus, per nesting level,
/// the longest run of recursive constructs (unary signs in
/// operand position, `^` power chains, bare function calls like
/// `sqrt sqrt 16`). Binary operators and commas unwind the
/// current level's run, so long flat expressions (`1+1+...`,
/// `sqrt(1)+sqrt(2)+...`) stay shallow. This is a conservative
/// bound for the facade cap, not a parse: malformed input may
/// over-estimate, never under-estimate a real chain.
fn recursion_depth(expr: &str) -> usize {
    // Extra (non-parenthesis) recursion per parenthesis level.
    let mut levels: Vec<usize> = vec![0];
    let mut max_depth = 0usize;
    let mut expect_operand = true;
    let chars: Vec<char> = expr.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            c if c.is_whitespace() => {}
            '(' => {
                levels.push(0);
                expect_operand = true;
            }
            ')' => {
                if levels.len() > 1 {
                    levels.pop();
                }
                expect_operand = false;
            }
            '+' | '-' if expect_operand => {
                *levels.last_mut().unwrap() += 1;
            }
            '+' | '-' | '*' | '/' | '%' | ',' => {
                *levels.last_mut().unwrap() = 0;
                expect_operand = true;
            }
            '^' => {
                *levels.last_mut().unwrap() += 1;
                expect_operand = true;
            }
            '!' => expect_operand = false,
            c if c.is_alphabetic() || c == '_' => {
                let start = i - 1;
                while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let name: String = chars[start..i]
                    .iter()
                    .collect::<String>()
                    .to_ascii_lowercase();
                if name == "mod" {
                    *levels.last_mut().unwrap() = 0;
                    expect_operand = true;
                } else if matches!(name.as_str(), "pi" | "e" | "tau" | "phi" | "x") {
                    if !expect_operand {
                        // Implicit multiplication factor: the term
                        // loop unwinds between factors.
                        *levels.last_mut().unwrap() = 0;
                    }
                    expect_operand = false;
                } else {
                    // Function name. A following '(' recurses via
                    // the parenthesis level; a bare argument
                    // (`sqrt 16`) recurses with no parenthesis.
                    let next = chars[i..].iter().find(|c| !c.is_whitespace());
                    if next == Some(&'(') {
                        if !expect_operand {
                            *levels.last_mut().unwrap() = 0;
                        }
                    } else if expect_operand {
                        *levels.last_mut().unwrap() += 1;
                    } else {
                        *levels.last_mut().unwrap() = 1;
                    }
                    expect_operand = true;
                }
            }
            c if c.is_ascii_digit() || c == '.' => {
                if !expect_operand {
                    *levels.last_mut().unwrap() = 0;
                }
                // Consume the number, including a thousands comma
                // run and an exponent sign, so neither is mistaken
                // for a binary operator that unwinds the run.
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                    i += 1;
                }
                if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                    i += 1;
                    if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
                        i += 1;
                    }
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                expect_operand = false;
            }
            _ => expect_operand = false,
        }
        let depth = (levels.len() - 1) + levels.iter().sum::<usize>();
        max_depth = max_depth.max(depth);
    }
    max_depth
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_default_and_audit() {
        let mut api = AgentApi::new(Calculator::demo(), AgentPermissions::default());
        assert_eq!(api.evaluate("2+3*4", AngleMode::Deg, 100).unwrap(), 14.0);
        assert!(api.evaluate("1/0", AngleMode::Deg, 101).is_err());
        assert_eq!(api.history().unwrap().len(), 4);
        // Control refused, and the refusal is audited.
        assert!(api.clear_history(true, 102).is_err());
        assert_eq!(api.calc.history.len(), 4);
        assert_eq!(api.audit().len(), 3);
        assert!(!api.audit()[2].ok);
        let actions = api.actions();
        assert!(
            actions
                .iter()
                .find(|a| a.name == "evaluate")
                .unwrap()
                .allowed
        );
        assert!(
            !actions
                .iter()
                .find(|a| a.name == "clear_history")
                .unwrap()
                .allowed
        );
    }

    #[test]
    fn control_needs_confirmation_then_works() {
        let perms = AgentPermissions {
            can_control: true,
            ..AgentPermissions::default()
        };
        let mut api = AgentApi::new(Calculator::demo(), perms);
        assert!(api.set_memory(Some(7.0), false, 200).is_err());
        assert_eq!(api.memory().unwrap(), Some(42.0));
        api.set_memory(Some(7.0), true, 201).unwrap();
        assert_eq!(api.memory().unwrap(), Some(7.0));
        assert!(api.audit().last().unwrap().undo_note.contains("42"));
        assert_eq!(api.clear_history(true, 202).unwrap(), 4);
        assert!(api.history().unwrap().is_empty());
    }

    #[test]
    fn no_read_permission_blocks_everything() {
        let perms = AgentPermissions::denied();
        let mut api = AgentApi::new(Calculator::new(), perms);
        assert!(api.evaluate("1+1", AngleMode::Deg, 1).is_err());
        assert!(api.history().is_err());
        assert!(api.convert("Length", 1.0, "m", "cm", 2).is_err());
    }
    #[test]
    fn recursion_chains_capped_flat_expressions_allowed() {
        let mut api = AgentApi::new(Calculator::new(), AgentPermissions::default());
        // No parentheses, but each recurses in the parser.
        for expr in [
            "-".repeat(200) + "1",
            "2^".repeat(200) + "2",
            "sqrt ".repeat(200) + "16",
            "(".repeat(200) + "1" + &")".repeat(200),
            // Mixed: unary chain inside nesting adds up.
            "-".repeat(40) + &"(".repeat(40) + "1" + &")".repeat(40),
        ] {
            let err = api.evaluate(&expr, AngleMode::Deg, 1).unwrap_err();
            assert!(err.contains("too large or too deeply nested"), "{err}");
        }
        // Long but flat: binary operators and parenthesised calls
        // unwind between factors, so these stay shallow.
        assert_eq!(
            api.evaluate(&("1+".repeat(500) + "1"), AngleMode::Deg, 2)
                .unwrap(),
            501.0
        );
        assert_eq!(
            api.evaluate(&("sqrt(4)+".repeat(100) + "0"), AngleMode::Deg, 3)
                .unwrap(),
            200.0
        );
        assert_eq!(api.evaluate("2^-3", AngleMode::Deg, 4).unwrap(), 0.125);
        assert_eq!(
            api.evaluate("sqrt sqrt 16", AngleMode::Deg, 5).unwrap(),
            2.0
        );
    }

    #[test]
    fn audit_bounded_and_sanitized() {
        let mut api = AgentApi::new(Calculator::new(), AgentPermissions::denied());
        // Denied evaluate logs caller text: it must be capped and
        // control-stripped even before the length check runs.
        let hostile = format!("1\u{1b}[31m\n{}", "9".repeat(5000));
        assert!(api.evaluate(&hostile, AngleMode::Deg, 1).is_err());
        let detail = &api.audit()[0].detail;
        assert!(detail.chars().count() <= 515, "{}", detail.len());
        assert!(!detail.chars().any(|c| c.is_control()));
        for i in 0..(MAX_AUDIT_ENTRIES + 5) {
            let _ = api.evaluate("1+1", AngleMode::Deg, i as i64);
        }
        assert_eq!(api.audit().len(), MAX_AUDIT_ENTRIES);
        assert_eq!(api.audit_dropped(), 6);
    }

    #[test]
    fn convert_and_memory_refuse_non_finite() {
        let perms = AgentPermissions {
            can_control: true,
            require_confirmation: false,
            ..AgentPermissions::default()
        };
        let mut api = AgentApi::new(Calculator::demo(), perms);
        assert!(api.convert("Length", f64::INFINITY, "m", "cm", 1).is_err());
        assert!(api.convert("Length", f64::NAN, "m", "cm", 2).is_err());
        // Finite input, overflowing result.
        assert!(api.convert("Length", 1e308, "km", "mm", 3).is_err());
        // Oversized names refused before echoing them in errors.
        let long = "x".repeat(MAX_CONVERT_NAME_BYTES + 1);
        assert!(api.convert(&long, 1.0, "m", "cm", 4).is_err());
        assert!(api.convert("Length", 1.0, "", "cm", 5).is_err());
        assert_eq!(api.convert("Length", 1.0, "m", "cm", 6).unwrap(), 100.0);
        assert!(api.set_memory(Some(f64::INFINITY), true, 7).is_err());
        assert!(api.set_memory(Some(f64::NAN), true, 8).is_err());
        assert_eq!(api.memory().unwrap(), Some(42.0));
        assert!(!api.audit().last().unwrap().ok);
    }

    #[test]
    fn actions_catalog_complete_and_accurate() {
        // Read-only: history/memory listed, control denied and not
        // reported as merely needing confirmation.
        let api = AgentApi::new(Calculator::new(), AgentPermissions::default());
        let actions = api.actions();
        for name in ["evaluate", "convert", "history", "memory"] {
            assert!(
                actions.iter().find(|a| a.name == name).unwrap().allowed,
                "{name}"
            );
        }
        for name in ["clear_history", "set_memory"] {
            let a = actions.iter().find(|a| a.name == name).unwrap();
            assert!(!a.allowed && !a.requires_confirmation, "{name}");
        }
        // Control with confirmation: flag set. Without: clear.
        let perms = AgentPermissions {
            can_control: true,
            ..AgentPermissions::default()
        };
        let api = AgentApi::new(Calculator::new(), perms);
        assert!(
            api.actions()
                .iter()
                .find(|a| a.name == "set_memory")
                .unwrap()
                .requires_confirmation
        );
        let perms = AgentPermissions {
            can_control: true,
            require_confirmation: false,
            ..AgentPermissions::default()
        };
        let api = AgentApi::new(Calculator::new(), perms);
        let a = api
            .actions()
            .into_iter()
            .find(|a| a.name == "set_memory")
            .unwrap();
        assert!(a.allowed && !a.requires_confirmation);
        // Denied: nothing allowed.
        let api = AgentApi::new(Calculator::new(), AgentPermissions::denied());
        assert!(api.actions().iter().all(|a| !a.allowed));
    }
}
