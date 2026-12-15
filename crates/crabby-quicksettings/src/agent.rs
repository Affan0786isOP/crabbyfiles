//! Semantic agent API: get/set over quick-settings state and
//! the tray registry, following the suite pattern (explicit
//! permissions, confirmation for system changes, an audit entry
//! for every attempt allowed or refused, and undo).
//!
//! Library facade only, not a network endpoint. System changes
//! go through the same plan+confirm path as the GUI and land in
//! the same labelled stub executor: state updates, hardware is
//! not touched, the would-be command is in the plan/audit.

use crate::model::{Change, MutationPlan, PowerProfile, QuickState, Slider, Toggle};
use crate::tray::{TrayItem, TrayRegistry};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    pub can_read: bool,
    pub can_control: bool,
    /// System changes need `confirmed: true` on the call.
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

/// Flat, serialisable-by-hand snapshot for `get_state`.
#[derive(Clone, Debug, PartialEq)]
pub struct StateSnapshot {
    pub wifi: bool,
    pub bluetooth: bool,
    pub airplane: bool,
    pub dnd: bool,
    pub night_light: bool,
    pub dark_mode: bool,
    pub brightness: u8,
    pub volume: u8,
    pub muted: bool,
    pub power_profile: &'static str,
    pub battery_percent: Option<u8>,
    pub battery_label: Option<String>,
    pub tray_items: usize,
    pub tray_attention: usize,
}

pub struct AgentApi {
    pub state: QuickState,
    pub tray: TrayRegistry,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
    undo_stack: Vec<Change>,
}

impl AgentApi {
    pub fn new(state: QuickState, tray: TrayRegistry, permissions: AgentPermissions) -> Self {
        Self {
            state,
            tray,
            permissions,
            audit: Vec::new(),
            undo_stack: Vec::new(),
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

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
    pub fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn get_state(&self) -> Result<StateSnapshot, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read quick settings".into());
        }
        Ok(StateSnapshot {
            wifi: self.state.wifi,
            bluetooth: self.state.bluetooth,
            airplane: self.state.airplane,
            dnd: self.state.dnd,
            night_light: self.state.night_light,
            dark_mode: self.state.dark_mode,
            brightness: self.state.brightness,
            volume: self.state.volume,
            muted: self.state.muted,
            power_profile: self.state.power_profile.id(),
            battery_percent: self.state.battery.as_ref().map(|b| b.percent),
            battery_label: self.state.battery.as_ref().map(|b| b.label()),
            tray_items: self.tray.len(),
            tray_attention: self.tray.attention_count(),
        })
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let read = self.permissions.can_read;
        let control = self.permissions.can_control;
        let confirm = self.permissions.require_confirmation;
        let mk = |name, description, allowed, requires_confirmation| ActionInfo {
            name,
            description,
            allowed,
            requires_confirmation,
            reason: if allowed {
                "allowed".into()
            } else {
                "permission denied".into()
            },
        };
        vec![
            mk(
                "get_state",
                "Read toggles, sliders, battery, power profile and tray counts",
                read,
                false,
            ),
            mk(
                "plan_change",
                "Preview the plan (steps + command) for a change without applying it",
                read,
                false,
            ),
            mk(
                "set_toggle",
                "Set wifi/bluetooth/airplane/dnd/night-light/dark-mode",
                control,
                confirm,
            ),
            mk(
                "set_slider",
                "Set brightness/volume percent (brightness floors at 5)",
                control,
                confirm,
            ),
            mk("set_muted", "Mute or unmute output", control, confirm),
            mk(
                "set_power_profile",
                "Set power-saver/balanced/performance",
                control,
                confirm,
            ),
            mk("tray_list", "List tray items in display order", read, false),
            mk("undo", "Undo the last applied change", control, false),
        ]
    }

    /// Preview only; never mutates, never needs control permission.
    pub fn plan_change(&self, change: Change) -> Result<Option<MutationPlan>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read quick settings".into());
        }
        Ok(self.state.plan(change))
    }

    fn apply_change(
        &mut self,
        now: i64,
        action: &str,
        change: Change,
        confirmed: bool,
    ) -> Result<String, String> {
        if !self.permissions.can_control {
            let msg = "permission denied: agent may not control quick settings".to_string();
            self.log(now, action, change.describe(), false, "");
            return Err(msg);
        }
        let is_system = match &change {
            Change::Toggle(t, _) => t.is_system(),
            _ => true,
        };
        if is_system && self.permissions.require_confirmation && !confirmed {
            let plan = self.state.plan(change.clone());
            let detail = match &plan {
                Some(p) => format!(
                    "{} - confirmation required; would run: {}",
                    p.title, p.command
                ),
                None => format!("{} - no-op", change.describe()),
            };
            self.log(now, action, detail.clone(), false, "");
            return Err(detail);
        }
        let desc = change.describe();
        let inverse = self.state.apply(&change);
        self.undo_stack.push(inverse);
        let note = format!("{desc} (stub executor: model updated, hardware untouched)");
        self.log(
            now,
            action,
            note.clone(),
            true,
            "undo() restores the previous value",
        );
        Ok(note)
    }

    pub fn set_toggle(
        &mut self,
        now: i64,
        id: &str,
        on: bool,
        confirmed: bool,
    ) -> Result<String, String> {
        let t = Toggle::from_id(id).ok_or_else(|| format!("unknown toggle {id:?}"))?;
        self.apply_change(now, "set_toggle", Change::Toggle(t, on), confirmed)
    }
    pub fn set_slider(
        &mut self,
        now: i64,
        id: &str,
        value: i32,
        confirmed: bool,
    ) -> Result<String, String> {
        let s = Slider::from_id(id).ok_or_else(|| format!("unknown slider {id:?}"))?;
        self.apply_change(
            now,
            "set_slider",
            Change::Slider(s, s.clamp(value)),
            confirmed,
        )
    }
    pub fn set_muted(&mut self, now: i64, muted: bool, confirmed: bool) -> Result<String, String> {
        self.apply_change(now, "set_muted", Change::Muted(muted), confirmed)
    }
    pub fn set_power_profile(
        &mut self,
        now: i64,
        id: &str,
        confirmed: bool,
    ) -> Result<String, String> {
        let p = PowerProfile::from_id(id).ok_or_else(|| format!("unknown power profile {id:?}"))?;
        self.apply_change(now, "set_power_profile", Change::PowerProfile(p), confirmed)
    }

    pub fn tray_list(&self) -> Result<Vec<TrayItem>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read quick settings".into());
        }
        Ok(self.tray.ordered().into_iter().cloned().collect())
    }

    pub fn undo(&mut self, now: i64) -> Result<String, String> {
        if !self.permissions.can_control {
            let msg = "permission denied: agent may not control quick settings".to_string();
            self.log(now, "undo", String::new(), false, "");
            return Err(msg);
        }
        match self.undo_stack.pop() {
            Some(inverse) => {
                let desc = inverse.describe();
                self.state.apply(&inverse);
                self.log(now, "undo", format!("Restored: {desc}"), true, "");
                Ok(format!("Undone: {desc}"))
            }
            None => {
                self.log(now, "undo", "nothing to undo".into(), false, "");
                Err("nothing to undo".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray::demo_registry;

    fn api(perms: AgentPermissions) -> AgentApi {
        AgentApi::new(QuickState::default(), demo_registry(), perms)
    }
    fn control() -> AgentPermissions {
        AgentPermissions {
            can_read: true,
            can_control: true,
            require_confirmation: true,
        }
    }

    #[test]
    fn read_only_by_default() {
        let mut a = api(AgentPermissions::default());
        assert!(a.get_state().is_ok());
        assert!(a.set_toggle(0, "dnd", true, true).is_err());
        assert_eq!(a.audit().len(), 1);
        assert!(!a.audit()[0].ok);
    }

    #[test]
    fn system_change_needs_confirmation_local_does_not() {
        let mut a = api(control());
        // Wi-Fi is system: refused unconfirmed, plan in the error.
        let err = a.set_toggle(0, "wifi", false, false).unwrap_err();
        assert!(err.contains("nmcli"), "{err}");
        assert!(a.state.wifi);
        assert!(a.set_toggle(0, "wifi", false, true).is_ok());
        assert!(!a.state.wifi);
        // DND is Crabby-local: no confirmation needed.
        assert!(a.set_toggle(0, "dnd", true, false).is_ok());
        assert!(a.state.dnd);
    }

    #[test]
    fn undo_and_audit_trail() {
        let mut a = api(control());
        a.set_slider(10, "brightness", 30, true).unwrap();
        assert_eq!(a.state.brightness, 30);
        a.set_power_profile(11, "performance", true).unwrap();
        assert_eq!(a.undo_depth(), 2);
        a.undo(12).unwrap();
        assert_eq!(a.state.power_profile, PowerProfile::Balanced);
        a.undo(13).unwrap();
        assert_eq!(a.state.brightness, 70);
        assert!(a.undo(14).is_err());
        assert_eq!(a.audit().len(), 5);
        assert!(a.audit().iter().all(|e| !e.action.is_empty()));
    }

    #[test]
    fn unknown_ids_and_snapshot() {
        let mut a = api(control());
        assert!(a.set_toggle(0, "gps", true, true).is_err());
        assert!(a.set_slider(0, "contrast", 10, true).is_err());
        let snap = a.get_state().unwrap();
        assert_eq!(snap.power_profile, "balanced");
        assert_eq!(snap.tray_attention, 2);
        let actions = a.actions();
        assert!(actions
            .iter()
            .any(|x| x.name == "set_toggle" && x.requires_confirmation));
    }
}
