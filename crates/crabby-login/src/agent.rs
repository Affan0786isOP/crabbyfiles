//! Semantic agent API: read-only, UI-free facade over greeter
//! state, following the suite pattern (explicit permissions,
//! action catalogue, audit trail) with a hard rule on top:
//! **there is no login or unlock action**. An agent may observe
//! that the greeter is up; it may never sign anyone in, submit a
//! credential, switch user/session, change language/keyboard or
//! accessibility settings, or trigger a power action. Attempts
//! are refused and audited.
//!
//! The snapshot is privacy-filtered by construction: user and
//! session *counts*, the selected display name and session name
//! (already visible on the greeter itself), locale/keyboard
//! codes, lockout state, accessibility active-count and whether
//! a power confirmation is pending. No usernames list, uids,
//! shells, home paths or credential data of any kind.
//!
//! Library facade only, not a network service; see README.

use crate::model::{
    AccessibilitySettings, GreeterController, GreeterPhase, LocalePicker, PowerMenu, PowerPhase,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentPermissions {
    pub can_read: bool,
    // Deliberately no can_control / can_login field: signing in is
    // not a permission this API can grant.
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self { can_read: true }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    pub at_unix: i64,
    pub action: String,
    pub detail: String,
    pub ok: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub allowed: bool,
    pub reason: String,
}

/// Privacy-filtered greeter snapshot for agents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginSnapshot {
    /// True while waiting for a credential (always true outside
    /// the labelled demo flow).
    pub awaiting_sign_in: bool,
    pub user_count: usize,
    pub session_count: usize,
    /// Display name already shown on the greeter; no username/uid.
    pub selected_user: Option<String>,
    pub selected_session: Option<String>,
    pub selected_session_kind: Option<&'static str>,
    pub locale_code: &'static str,
    pub keyboard_code: &'static str,
    pub lockout_remaining_secs: i64,
    pub failed_attempts: u32,
    pub accessibility_active: u32,
    pub power_confirmation_pending: bool,
    /// Always true in this crate; kept explicit so no consumer
    /// can mistake the snapshot for a real login state.
    pub preview_only: bool,
}

pub struct AgentApi {
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(permissions: AgentPermissions) -> Self {
        Self {
            permissions,
            audit: Vec::new(),
        }
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool) {
        self.audit.push(AuditEntry {
            at_unix: now,
            action: action.to_string(),
            detail,
            ok,
        });
    }

    pub fn snapshot(
        &self,
        controller: &GreeterController,
        locale: &LocalePicker,
        a11y: &AccessibilitySettings,
        power: &PowerMenu,
        now_unix: i64,
    ) -> Result<LoginSnapshot, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read greeter state".into());
        }
        let lockout = controller.current_lockout();
        Ok(LoginSnapshot {
            awaiting_sign_in: controller.phase == GreeterPhase::Greeter,
            user_count: controller.users.len(),
            session_count: controller.sessions.len(),
            selected_user: controller.current_user().map(|u| u.display_name.clone()),
            selected_session: controller.current_session().map(|s| s.name.clone()),
            selected_session_kind: controller.current_session().map(|s| s.kind.label()),
            locale_code: locale.locale().code,
            keyboard_code: locale.keyboard().code,
            lockout_remaining_secs: lockout.remaining_secs(now_unix),
            failed_attempts: lockout.consecutive_failures,
            accessibility_active: a11y.active_count(),
            power_confirmation_pending: matches!(power.phase, PowerPhase::Confirming(_)),
            preview_only: true,
        })
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let read_reason = if self.permissions.can_read {
            "allowed: read-only greeter snapshot".to_string()
        } else {
            "permission denied: agent may not read".to_string()
        };
        let never = |what: &str| {
            format!(
                "never allowed: {what} requires the person at the keyboard and the OS authentication stack"
            )
        };
        vec![
            ActionInfo {
                name: "login_snapshot",
                description: "Read greeter state, counts and selection (privacy-filtered)",
                allowed: self.permissions.can_read,
                reason: read_reason,
            },
            ActionInfo {
                name: "login",
                description: "Sign a user in",
                allowed: false,
                reason: never("signing in"),
            },
            ActionInfo {
                name: "unlock",
                description: "Unlock a session",
                allowed: false,
                reason: never("unlocking"),
            },
            ActionInfo {
                name: "submit_credential",
                description: "Submit a password or PIN",
                allowed: false,
                reason: never("credential submission"),
            },
            ActionInfo {
                name: "switch_user",
                description: "Change the selected user",
                allowed: false,
                reason: never("user switching"),
            },
            ActionInfo {
                name: "change_session",
                description: "Change the selected desktop session",
                allowed: false,
                reason: never("session selection"),
            },
            ActionInfo {
                name: "power_action",
                description: "Sleep, restart or shut down",
                allowed: false,
                reason: never("power actions"),
            },
            ActionInfo {
                name: "change_locale_or_accessibility",
                description: "Change language, keyboard or accessibility settings",
                allowed: false,
                reason: never("greeter settings changes"),
            },
        ]
    }

    /// There is no login path. Exists so callers get a clear,
    /// audited refusal instead of a missing method to work around.
    pub fn attempt_login(&mut self, now_unix: i64) -> Result<(), String> {
        self.log(
            now_unix,
            "login",
            "refused: agent API has no login action".into(),
            false,
        );
        Err("refused: the agent API cannot sign anyone in".into())
    }

    pub fn attempt_power(&mut self, now_unix: i64) -> Result<(), String> {
        self.log(
            now_unix,
            "power_action",
            "refused: agent API has no power action".into(),
            false,
        );
        Err("refused: the agent API cannot trigger power actions".into())
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{sample_sessions, sample_users, PowerAction};

    #[test]
    fn snapshot_is_privacy_filtered_and_preview_labelled() {
        let controller = GreeterController::new(
            sample_users(),
            sample_sessions(),
            "sample".into(),
            "sample".into(),
        );
        let api = AgentApi::new(AgentPermissions::default());
        let snap = api
            .snapshot(
                &controller,
                &LocalePicker::default(),
                &AccessibilitySettings::default(),
                &PowerMenu::default(),
                1_000,
            )
            .unwrap();
        assert!(snap.awaiting_sign_in && snap.preview_only);
        assert_eq!(snap.user_count, 3);
        assert_eq!(snap.session_count, 3);
        assert_eq!(snap.selected_session.as_deref(), Some("Crabby Shell"));
        // No username, uid, shell or exec leaks through Debug.
        let dbg = format!("{snap:?}");
        for secret in ["roshan", "1000", "/bin/bash", "crabby-shell"] {
            assert!(!dbg.contains(secret), "snapshot leaked {secret}");
        }
    }

    #[test]
    fn no_login_or_power_action_and_attempts_are_audited() {
        let mut api = AgentApi::new(AgentPermissions::default());
        let actions = api.actions();
        assert!(actions
            .iter()
            .filter(|a| a.name != "login_snapshot")
            .all(|a| !a.allowed));
        assert!(api.attempt_login(1_000).is_err());
        assert!(api.attempt_power(1_001).is_err());
        assert_eq!(api.audit().len(), 2);
        assert!(api.audit().iter().all(|e| !e.ok));
        // Power-pending is visible as a boolean only.
        let controller =
            GreeterController::new(sample_users(), sample_sessions(), "s".into(), "s".into());
        let mut power = PowerMenu::default();
        power.request(PowerAction::Restart);
        let snap = api
            .snapshot(
                &controller,
                &LocalePicker::default(),
                &AccessibilitySettings::default(),
                &power,
                1_000,
            )
            .unwrap();
        assert!(snap.power_confirmation_pending);
        // Read permission can be revoked entirely.
        let api = AgentApi::new(AgentPermissions { can_read: false });
        assert!(!api.actions()[0].allowed);
        assert!(api
            .snapshot(
                &controller,
                &LocalePicker::default(),
                &AccessibilitySettings::default(),
                &power,
                1_000,
            )
            .is_err());
    }
}
