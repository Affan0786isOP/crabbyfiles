//! Semantic agent API for the login preview: read-only by
//! construction. An agent may observe which user/session is
//! selected; it may never sign in, switch users, choose a
//! session, or trigger a power action. Attempts are refused and
//! audited. There is no credential field anywhere in the
//! snapshot — the entry length is not exposed either.

use crate::model::{LoginController, LoginPhase};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentPermissions {
    pub can_read: bool,
    // Deliberately no can_control: signing in is not a permission
    // this API can grant.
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginSnapshot {
    /// Always true: this is a preview, not a greeter.
    pub is_preview: bool,
    pub signed_in_demo: bool,
    pub user_count: usize,
    /// Display name already visible on the login screen itself.
    pub selected_user: Option<String>,
    pub selected_session: Option<&'static str>,
    pub available_sessions: usize,
    pub failed_attempts: u32,
    pub lockout_remaining_secs: i64,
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
        controller: &LoginController,
        now_unix: i64,
    ) -> Result<LoginSnapshot, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read login state".into());
        }
        Ok(LoginSnapshot {
            is_preview: true,
            signed_in_demo: controller.phase == LoginPhase::SignedInDemo,
            user_count: controller.users.len(),
            selected_user: controller.current_user().map(|u| u.display_name.clone()),
            selected_session: controller.current_session().map(|s| s.label),
            available_sessions: controller.sessions.iter().filter(|s| s.available).count(),
            failed_attempts: controller.failures,
            lockout_remaining_secs: controller.lockout_remaining(now_unix),
        })
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let never = |what: &str| {
            format!("never allowed: {what} requires the person at the keyboard and the OS authentication stack")
        };
        vec![
            ActionInfo {
                name: "login_snapshot",
                description: "Read selected user/session and preview state",
                allowed: self.permissions.can_read,
                reason: if self.permissions.can_read {
                    "allowed: read-only preview snapshot, no credential data".into()
                } else {
                    "permission denied: agent may not read".into()
                },
            },
            ActionInfo {
                name: "sign_in",
                description: "Sign in as the selected user",
                allowed: false,
                reason: never("signing in"),
            },
            ActionInfo {
                name: "submit_credential",
                description: "Submit a password",
                allowed: false,
                reason: never("credential submission"),
            },
            ActionInfo {
                name: "switch_user",
                description: "Switch the selected user",
                allowed: false,
                reason: never("user switching"),
            },
            ActionInfo {
                name: "power_action",
                description: "Sleep, restart or shut down",
                allowed: false,
                reason: never("power actions"),
            },
        ]
    }

    /// Exists so callers get a clear, audited refusal instead of a
    /// missing method they might work around.
    pub fn attempt_sign_in(&mut self, now_unix: i64) -> Result<(), String> {
        self.log(
            now_unix,
            "sign_in",
            "refused: agent API has no sign-in action".into(),
            false,
        );
        Err("refused: the agent API cannot sign in".into())
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{default_sessions, AccountKind, LoginUser};

    #[test]
    fn snapshot_has_no_credential_surface_and_sign_in_is_refused() {
        let controller = LoginController::new(
            vec![LoginUser::new(
                "roshan",
                "Roshan Kumar Singh",
                AccountKind::Administrator,
                "hint",
            )],
            default_sessions(),
        );
        let mut api = AgentApi::new(AgentPermissions::default());
        let snap = api.snapshot(&controller, 1_000).unwrap();
        assert!(snap.is_preview);
        assert_eq!(snap.user_count, 1);
        assert_eq!(snap.available_sessions, 2);
        assert!(api
            .actions()
            .iter()
            .filter(|a| a.name != "login_snapshot")
            .all(|a| !a.allowed));
        assert!(api.attempt_sign_in(1_000).is_err());
        assert_eq!(api.audit().len(), 1);
        assert!(!api.audit()[0].ok);
        let denied = AgentApi::new(AgentPermissions { can_read: false });
        assert!(denied.snapshot(&controller, 0).is_err());
    }
}
