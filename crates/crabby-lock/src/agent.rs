//! Semantic agent API: a read-only, UI-free facade over lock
//! state, following the suite pattern (explicit permissions,
//! action catalogue, audit trail) with one hard rule on top:
//! **there is no unlock action**. An agent may observe that the
//! session is locked; it may never unlock it, switch users,
//! submit a credential, or read notification content. Attempts
//! to do so are refused and audited.
//!
//! The snapshot is privacy-filtered by construction: notification
//! count only (no app/title/body), network kind only (no SSID),
//! media playing flag only (no track metadata), battery percent.
//!
//! Library facade only, not a network service; see README.

use crate::model::{
    AutoLockPolicy, BatteryState, BatteryStatus, LockController, LockPhase, MediaSession,
    NetworkKind, NetworkStatus, PlaybackState,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentPermissions {
    pub can_read: bool,
    // Deliberately no can_control / can_unlock field: control of a
    // lock screen is not a permission this API can grant.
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

/// Privacy-filtered locked-state snapshot for agents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockSnapshot {
    pub locked: bool,
    /// Display name of the selected user (already visible on the
    /// lock screen itself); no account id or credential data.
    pub selected_user: Option<String>,
    pub notification_count: usize,
    pub media_playing: bool,
    pub battery_percent: Option<u8>,
    pub battery_charging: bool,
    pub network: &'static str,
    pub vpn_active: bool,
    pub lockout_remaining_secs: i64,
    pub failed_attempts: u32,
    pub auto_lock_idle_minutes: Option<u32>,
    pub lock_on_suspend: bool,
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

    #[allow(clippy::too_many_arguments)]
    pub fn snapshot(
        &self,
        controller: &LockController,
        notification_count: usize,
        media: Option<&MediaSession>,
        battery: &BatteryStatus,
        network: &NetworkStatus,
        policy: &AutoLockPolicy,
        now_unix: i64,
    ) -> Result<LockSnapshot, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read lock state".into());
        }
        let lockout = controller.current_lockout();
        Ok(LockSnapshot {
            locked: controller.phase == LockPhase::Locked,
            selected_user: controller.current_user().map(|u| u.display_name.clone()),
            notification_count,
            media_playing: media
                .map(|m| m.state == PlaybackState::Playing)
                .unwrap_or(false),
            battery_percent: match battery.state {
                BatteryState::NoBattery => None,
                _ => Some(battery.percent),
            },
            battery_charging: battery.state == BatteryState::Charging,
            network: match network.kind {
                NetworkKind::Wifi => "wifi",
                NetworkKind::Ethernet => "ethernet",
                NetworkKind::Offline => "offline",
                NetworkKind::AirplaneMode => "airplane",
            },
            vpn_active: network.vpn_active,
            lockout_remaining_secs: lockout.remaining_secs(now_unix),
            failed_attempts: lockout.consecutive_failures,
            auto_lock_idle_minutes: policy.idle_minutes,
            lock_on_suspend: policy.lock_on_suspend,
        })
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let read_reason = if self.permissions.can_read {
            "allowed: read-only locked-state snapshot".to_string()
        } else {
            "permission denied: agent may not read".to_string()
        };
        let never = |what: &str| {
            format!("never allowed: {what} requires the person at the keyboard and the OS authentication stack")
        };
        vec![
            ActionInfo {
                name: "lock_snapshot",
                description: "Read locked state, counts and status (privacy-filtered)",
                allowed: self.permissions.can_read,
                reason: read_reason,
            },
            ActionInfo {
                name: "unlock",
                description: "Unlock the session",
                allowed: false,
                reason: never("unlocking"),
            },
            ActionInfo {
                name: "submit_credential",
                description: "Submit a PIN or password",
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
                name: "read_notifications",
                description: "Read notification app/title/body",
                allowed: false,
                reason: "never allowed: notification content stays on the lock screen; agents get a count only".into(),
            },
            ActionInfo {
                name: "change_policy",
                description: "Change auto-lock or privacy policy",
                allowed: false,
                reason: never("policy changes"),
            },
        ]
    }

    /// There is no unlock path. This exists so callers get a
    /// clear, audited refusal instead of a missing method they
    /// might work around.
    pub fn attempt_unlock(&mut self, now_unix: i64) -> Result<(), String> {
        self.log(
            now_unix,
            "unlock",
            "refused: agent API has no unlock action".into(),
            false,
        );
        Err("refused: the agent API cannot unlock the session".into())
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CredentialKind, LockNotification, UserAccount};

    #[test]
    fn snapshot_is_privacy_filtered_and_read_only() {
        let controller = LockController::new(
            vec![UserAccount::new(
                "roshan",
                "Roshan Kumar Singh",
                "Signed in",
                true,
            )],
            CredentialKind::Pin,
        );
        let media = MediaSession {
            title: "Secret Track".into(),
            artist: "Someone".into(),
            album: "Album".into(),
            state: PlaybackState::Playing,
            position_secs: 10,
            duration_secs: 200,
            volume: 50,
            can_next: true,
            can_previous: true,
        };
        let battery = BatteryStatus::new(82, BatteryState::Discharging, Some(215));
        let network = NetworkStatus {
            kind: NetworkKind::Wifi,
            ssid: Some("HomeNet".into()),
            signal_bars: 3,
            vpn_active: false,
        };
        let notifications = vec![LockNotification {
            id: 1,
            app: "Mail".into(),
            title: "Invoice".into(),
            body: "balance due".into(),
            at_unix: 0,
            sensitive: false,
        }];
        let api = AgentApi::new(AgentPermissions::default());
        let snap = api
            .snapshot(
                &controller,
                notifications.len(),
                Some(&media),
                &battery,
                &network,
                &AutoLockPolicy::default(),
                1_000,
            )
            .unwrap();
        assert!(snap.locked);
        assert_eq!(snap.notification_count, 1);
        assert!(snap.media_playing);
        assert_eq!(snap.battery_percent, Some(82));
        assert_eq!(snap.network, "wifi");
        // No content-bearing fields exist to leak: the debug form
        // must not contain SSID, track or notification text.
        let dbg = format!("{snap:?}");
        for secret in ["HomeNet", "Secret Track", "Invoice", "balance due"] {
            assert!(!dbg.contains(secret), "snapshot leaked {secret}");
        }
    }

    #[test]
    fn no_unlock_action_and_attempts_are_audited() {
        let mut api = AgentApi::new(AgentPermissions::default());
        let actions = api.actions();
        let unlock = actions.iter().find(|a| a.name == "unlock").unwrap();
        assert!(!unlock.allowed);
        assert!(actions
            .iter()
            .filter(|a| a.name != "lock_snapshot")
            .all(|a| !a.allowed));
        assert!(api.attempt_unlock(1_000).is_err());
        assert_eq!(api.audit().len(), 1);
        assert!(!api.audit()[0].ok);
        // Read permission can be revoked entirely.
        let api = AgentApi::new(AgentPermissions { can_read: false });
        assert!(!api.actions()[0].allowed);
    }
}
