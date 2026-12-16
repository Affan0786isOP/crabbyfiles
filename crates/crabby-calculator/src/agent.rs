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

pub struct AgentApi {
    pub calc: Calculator,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(calc: Calculator, permissions: AgentPermissions) -> Self {
        Self {
            calc,
            permissions,
            audit: Vec::new(),
        }
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool, undo: &str) {
        self.audit
            .push(AuditEntry::new(now, action, detail, ok, undo));
    }

    /// Evaluate an expression without touching the visible
    /// calculator state; the attempt is audited either way.
    pub fn evaluate(&mut self, expr: &str, mode: AngleMode, now: i64) -> Result<f64, String> {
        if !self.permissions.can_read {
            self.log(now, "evaluate", expr.into(), false, "no state changed");
            return Err("permission denied: agent may not read the calculator".into());
        }
        // Bound agent input before the recursive-descent engine:
        // unbounded length / parenthesis nesting is a stack and
        // CPU vector once a bus exposes this facade.
        let depth = expr
            .chars()
            .fold((0i32, 0i32), |(d, m), c| {
                let d = d + i32::from(c == '(') - i32::from(c == ')');
                (d, m.max(d))
            })
            .1;
        if expr.len() > 4096 || depth > 64 {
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
        let result = convert_named(category, value, from, to);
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
                "clear_history",
                "Clear the calculation history tape",
                self.permissions.can_control,
                self.permissions.require_confirmation,
                control_reason.clone(),
            )
            .mutating(crabby_agent_types::PermissionLevel::ReadWrite),
            ActionInfo::new(
                "set_memory",
                "Set or clear the memory register",
                self.permissions.can_control,
                self.permissions.require_confirmation,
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
            "history cannot be restored; entries were listed before clearing",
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
}
