//! Semantic agent API: a UI-free facade over alarms and timers
//! for agents and automation, following the suite pattern
//! (crabby-services / crabby-calculator): explicit permissions,
//! confirmation for state-changing control actions, and an
//! audit entry for every control attempt, allowed or refused.
//!
//! Library facade only, not a network service; see README.

use crate::dst::effective_offset;
use crate::model::{Alarm, CountdownTimer, FocusSession, WORLD_CITIES};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    pub can_read: bool,
    pub can_control: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: true,
            can_control: false,
            require_confirmation: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuditEntry {
    pub at_unix: i64,
    pub action: String,
    pub detail: String,
    pub ok: bool,
    pub undo_note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub allowed: bool,
    pub requires_confirmation: bool,
    pub reason: String,
}

pub struct AgentApi {
    pub alarms: Vec<Alarm>,
    pub timers: Vec<CountdownTimer>,
    pub focus: FocusSession,
    pub offset_min: i32,
    pub permissions: AgentPermissions,
    next_id: u64,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(
        alarms: Vec<Alarm>,
        timers: Vec<CountdownTimer>,
        offset_min: i32,
        permissions: AgentPermissions,
    ) -> Self {
        let next_id = alarms
            .iter()
            .map(|a| a.id)
            .chain(timers.iter().map(|t| t.id))
            .max()
            .unwrap_or(0)
            + 1;
        Self {
            alarms,
            timers,
            focus: FocusSession::default(),
            offset_min,
            permissions,
            next_id,
            audit: Vec::new(),
        }
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool, undo: &str) {
        self.audit.push(AuditEntry {
            at_unix: now,
            action: action.to_string(),
            detail,
            ok,
            undo_note: undo.to_string(),
        });
    }

    pub fn list_alarms(&self) -> Result<&[Alarm], String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the clock".into());
        }
        Ok(&self.alarms)
    }

    pub fn list_timers(&self) -> Result<&[CountdownTimer], String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the clock".into());
        }
        Ok(&self.timers)
    }

    /// Next alarm trigger (Unix seconds) across enabled alarms.
    pub fn next_alarm(&self, now_unix: i64) -> Result<Option<(u64, i64)>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the clock".into());
        }
        Ok(self
            .alarms
            .iter()
            .filter_map(|a| a.next_trigger(now_unix, self.offset_min).map(|t| (a.id, t)))
            .min_by_key(|(_, t)| *t))
    }

    /// World-clock cities with the offset/DST in force at `now_unix`
    /// (current rule families, not a full tz database).
    pub fn world_clock(&self, now_unix: i64) -> Result<Vec<(&'static str, i32, bool)>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the clock".into());
        }
        Ok(WORLD_CITIES
            .iter()
            .map(|city| {
                let (offset, dst) = effective_offset(city, now_unix);
                (city.name, offset, dst)
            })
            .collect())
    }

    pub fn focus_state(&self) -> Result<&FocusSession, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the clock".into());
        }
        Ok(&self.focus)
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let read_reason = if self.permissions.can_read {
            "allowed".to_string()
        } else {
            "permission denied: agent may not read".to_string()
        };
        let control_reason = if !self.permissions.can_control {
            "permission denied: agent has read-only access".to_string()
        } else if self.permissions.require_confirmation {
            "allowed with explicit confirmation".to_string()
        } else {
            "allowed".to_string()
        };
        vec![
            ActionInfo {
                name: "list_alarms",
                description: "List alarms with schedule and enabled state",
                allowed: self.permissions.can_read,
                requires_confirmation: false,
                reason: read_reason.clone(),
            },
            ActionInfo {
                name: "next_alarm",
                description: "Next alarm trigger time",
                allowed: self.permissions.can_read,
                requires_confirmation: false,
                reason: read_reason.clone(),
            },
            ActionInfo {
                name: "world_clock",
                description: "World-clock cities with effective offset and DST flag",
                allowed: self.permissions.can_read,
                requires_confirmation: false,
                reason: read_reason.clone(),
            },
            ActionInfo {
                name: "add_alarm",
                description: "Create an alarm (label, HH:MM, repeat days)",
                allowed: self.permissions.can_control,
                requires_confirmation: self.permissions.require_confirmation,
                reason: control_reason.clone(),
            },
            ActionInfo {
                name: "set_alarm_enabled",
                description: "Enable or disable an alarm by id",
                allowed: self.permissions.can_control,
                requires_confirmation: self.permissions.require_confirmation,
                reason: control_reason.clone(),
            },
            ActionInfo {
                name: "delete_alarm",
                description: "Delete an alarm by id",
                allowed: self.permissions.can_control,
                requires_confirmation: self.permissions.require_confirmation,
                reason: control_reason.clone(),
            },
            ActionInfo {
                name: "add_timer",
                description: "Create a countdown timer (label, duration)",
                allowed: self.permissions.can_control,
                requires_confirmation: self.permissions.require_confirmation,
                reason: control_reason,
            },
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

    pub fn add_alarm(
        &mut self,
        label: &str,
        hour: u32,
        minute: u32,
        days: [bool; 7],
        confirmed: bool,
        now: i64,
    ) -> Result<u64, String> {
        self.gate("add_alarm", confirmed, now)?;
        if hour > 23 || minute > 59 {
            self.log(
                now,
                "add_alarm",
                format!("bad time {hour}:{minute}"),
                false,
                "no state changed",
            );
            return Err(format!("invalid alarm time {hour:02}:{minute:02}"));
        }
        if label.chars().count() > 200 || self.alarms.len() >= 200 {
            self.log(
                now,
                "add_alarm",
                "label too long or alarm cap".into(),
                false,
                "no state changed",
            );
            return Err("alarm label too long or too many alarms (cap 200)".into());
        }
        let id = self.next_id;
        self.next_id += 1;
        let mut alarm = Alarm::new(id, label, hour, minute);
        alarm.days = days;
        self.alarms.push(alarm);
        self.log(
            now,
            "add_alarm",
            format!("alarm {id} {label:?} {hour:02}:{minute:02}"),
            true,
            &format!("delete alarm {id} to undo"),
        );
        Ok(id)
    }

    pub fn set_alarm_enabled(
        &mut self,
        id: u64,
        enabled: bool,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("set_alarm_enabled", confirmed, now)?;
        match self.alarms.iter_mut().find(|a| a.id == id) {
            Some(a) => {
                let before = a.enabled;
                a.enabled = enabled;
                self.log(
                    now,
                    "set_alarm_enabled",
                    format!("alarm {id} enabled {before} -> {enabled}"),
                    true,
                    &format!("set alarm {id} enabled={before} to undo"),
                );
                Ok(())
            }
            None => {
                self.log(
                    now,
                    "set_alarm_enabled",
                    format!("no alarm {id}"),
                    false,
                    "no state changed",
                );
                Err(format!("no alarm with id {id}"))
            }
        }
    }

    pub fn delete_alarm(&mut self, id: u64, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("delete_alarm", confirmed, now)?;
        match self.alarms.iter().position(|a| a.id == id) {
            Some(pos) => {
                let removed = self.alarms.remove(pos);
                self.log(
                    now,
                    "delete_alarm",
                    format!(
                        "deleted alarm {id} {:?} {}",
                        removed.label,
                        removed.time_label()
                    ),
                    true,
                    "recreate the alarm with add_alarm to undo",
                );
                Ok(())
            }
            None => {
                self.log(
                    now,
                    "delete_alarm",
                    format!("no alarm {id}"),
                    false,
                    "no state changed",
                );
                Err(format!("no alarm with id {id}"))
            }
        }
    }

    pub fn add_timer(
        &mut self,
        label: &str,
        duration_ms: i64,
        confirmed: bool,
        now: i64,
    ) -> Result<u64, String> {
        self.gate("add_timer", confirmed, now)?;
        // Cap at 7 days: an unbounded duration/label/count is a
        // memory and UI-spam vector once a bus exposes this.
        if duration_ms <= 0
            || duration_ms > 7 * 24 * 3600 * 1000
            || label.chars().count() > 200
            || self.timers.len() >= 200
        {
            self.log(
                now,
                "add_timer",
                "duration/label/count out of bounds".into(),
                false,
                "no state changed",
            );
            return Err(
                "timer duration must be 1ms..=7d, label <=200 chars, cap 200 timers".into(),
            );
        }
        let id = self.next_id;
        self.next_id += 1;
        self.timers
            .push(CountdownTimer::new(id, label, duration_ms));
        self.log(
            now,
            "add_timer",
            format!("timer {id} {label:?} {duration_ms} ms"),
            true,
            "timers are session state; remove it in the GUI to undo",
        );
        Ok(id)
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo_api(perms: AgentPermissions) -> AgentApi {
        let mut a = Alarm::new(1, "Wake", 7, 30);
        a.days = [false, true, true, true, true, true, false];
        AgentApi::new(vec![a], vec![], -300, perms)
    }

    #[test]
    fn read_only_default() {
        let mut api = demo_api(AgentPermissions::default());
        assert_eq!(api.list_alarms().unwrap().len(), 1);
        let now = 1_797_372_330;
        assert!(api.next_alarm(now).unwrap().is_some());
        assert!(api.add_alarm("Gym", 18, 0, [false; 7], true, now).is_err());
        assert_eq!(api.alarms.len(), 1);
        assert_eq!(api.audit().len(), 1);
        assert!(!api.audit()[0].ok);
    }

    #[test]
    fn control_flow_with_confirmation_and_audit() {
        let perms = AgentPermissions {
            can_read: true,
            can_control: true,
            require_confirmation: true,
        };
        let mut api = demo_api(perms);
        let now = 1_797_372_330;
        assert!(api.add_alarm("Gym", 18, 0, [false; 7], false, now).is_err());
        let id = api.add_alarm("Gym", 18, 0, [false; 7], true, now).unwrap();
        assert!(api.add_alarm("Bad", 25, 0, [false; 7], true, now).is_err());
        api.set_alarm_enabled(id, false, true, now).unwrap();
        assert!(!api.alarms.iter().find(|a| a.id == id).unwrap().enabled);
        api.delete_alarm(id, true, now).unwrap();
        assert_eq!(api.alarms.len(), 1);
        assert!(api.delete_alarm(999, true, now).is_err());
        let timer_id = api.add_timer("Tea", 180_000, true, now).unwrap();
        assert_eq!(api.timers[0].id, timer_id);
        // Every attempt audited, refusals included.
        assert_eq!(api.audit().len(), 7);
        assert!(api.audit().iter().filter(|e| e.ok).count() >= 4);
    }
}
