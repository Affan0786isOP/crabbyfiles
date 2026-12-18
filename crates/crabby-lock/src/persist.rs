//! Lock preferences persistence + idle tracking with
//! inhibitors and warn-before-lock.
//!
//! The auto-lock policy existed as a model but nothing
//! persisted it, nothing tracked idle time toward it, and
//! there was no inhibitor concept (fullscreen video, a
//! presentation, an active call, a pending agent approval
//! the person is reading) or warning countdown. This module
//! adds all three, clock-injected and pure.
//!
//! SECURITY: preferences only (policy, privacy level,
//! accessibility). No credential material, no lockout state
//! (lockout must not be resettable by editing a prefs file;
//! it lives with the auth backend). Inhibitors can only
//! delay idle locking, never manual/system/suspend locking,
//! and every inhibitor carries an expiry so a stuck holder
//! cannot disable auto-lock forever.

use std::path::Path;

use crate::model::{
    should_lock, AccessibilitySettings, AutoLockPolicy, LockTrigger, NotificationPrivacy,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LockPrefs {
    pub policy: AutoLockPolicy,
    pub accessibility: AccessibilitySettings,
}

fn flag(b: bool) -> &'static str {
    if b {
        "1"
    } else {
        "0"
    }
}

fn privacy_tag(p: NotificationPrivacy) -> &'static str {
    match p {
        NotificationPrivacy::ShowAll => "show-all",
        NotificationPrivacy::HideBody => "hide-body",
        NotificationPrivacy::HideAll => "hide-all",
    }
}

fn parse_privacy(s: &str) -> Option<NotificationPrivacy> {
    match s {
        "show-all" => Some(NotificationPrivacy::ShowAll),
        "hide-body" => Some(NotificationPrivacy::HideBody),
        "hide-all" => Some(NotificationPrivacy::HideAll),
        _ => None,
    }
}

impl LockPrefs {
    pub fn serialize(&self) -> String {
        let p = &self.policy;
        let a = &self.accessibility;
        format!(
            "crabby-lock\t1\n\
             idle\t{}\n\
             suspend\t{}\n\
             lid\t{}\n\
             grace\t{}\n\
             privacy\t{}\n\
             media\t{}\n\
             switching\t{}\n\
             a11y\t{}\t{}\t{}\t{}\t{}\n",
            p.idle_minutes.map(|m| m.to_string()).unwrap_or_else(|| "never".into()),
            flag(p.lock_on_suspend),
            flag(p.lock_on_lid_close),
            p.grace_secs,
            privacy_tag(p.privacy),
            flag(p.show_media_controls),
            flag(p.allow_user_switching),
            flag(a.large_text),
            flag(a.high_contrast),
            flag(a.reduce_motion),
            flag(a.announcements),
            flag(a.focus_credential_first)
        )
    }

    /// Tolerant parse with clamping: a hand-edited file cannot
    /// set a 0-minute idle (instant lock loop) or a huge grace
    /// (effectively no lock). Unknown privacy keeps HideBody.
    pub fn deserialize(text: &str) -> LockPrefs {
        let mut prefs = LockPrefs::default();
        let mut lines = text.lines();
        match lines.next() {
            Some("crabby-lock\t1") => {}
            _ => return prefs,
        }
        for line in lines {
            let parts: Vec<&str> = line.split('\t').collect();
            match parts.first().copied() {
                Some("idle") if parts.len() == 2 => {
                    prefs.policy.idle_minutes = if parts[1] == "never" {
                        None
                    } else {
                        parts[1].parse::<u32>().ok().map(|m| m.clamp(1, 480))
                    };
                }
                Some("suspend") if parts.len() == 2 => {
                    prefs.policy.lock_on_suspend = parts[1] == "1"
                }
                Some("lid") if parts.len() == 2 => {
                    prefs.policy.lock_on_lid_close = parts[1] == "1"
                }
                Some("grace") if parts.len() == 2 => {
                    if let Ok(g) = parts[1].parse::<i64>() {
                        prefs.policy.grace_secs = g.clamp(0, 300);
                    }
                }
                Some("privacy") if parts.len() == 2 => {
                    if let Some(p) = parse_privacy(parts[1]) {
                        prefs.policy.privacy = p;
                    }
                }
                Some("media") if parts.len() == 2 => {
                    prefs.policy.show_media_controls = parts[1] == "1"
                }
                Some("switching") if parts.len() == 2 => {
                    prefs.policy.allow_user_switching = parts[1] == "1"
                }
                Some("a11y") if parts.len() == 6 => {
                    let b = |i: usize| parts[i] == "1";
                    prefs.accessibility = AccessibilitySettings {
                        large_text: b(1),
                        high_contrast: b(2),
                        reduce_motion: b(3),
                        announcements: b(4),
                        focus_credential_first: b(5),
                    };
                }
                _ => continue,
            }
        }
        prefs
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, self.serialize())?;
        std::fs::rename(&tmp, path)
    }

    pub fn load_from(path: &Path) -> LockPrefs {
        std::fs::read_to_string(path)
            .map(|t| LockPrefs::deserialize(&t))
            .unwrap_or_default()
    }
}

// ---------- idle tracking + inhibitors ----------

/// Why idle locking is currently inhibited. Holders must
/// renew; expiry is mandatory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockInhibitor {
    pub holder: String,
    pub reason: String,
    pub expires_at: i64,
}

pub const MAX_INHIBITOR_SECS: i64 = 4 * 3600;
pub const WARN_BEFORE_LOCK_SECS: i64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleDecision {
    /// Not idle long enough (or auto-lock off / inhibited).
    KeepUnlocked,
    /// Locking in this many seconds; show the warning.
    Warn { in_secs: i64 },
    /// Lock now.
    LockNow,
}

/// Tracks last input, wake time and inhibitors; decides idle
/// locking with a warning window. Manual/system/suspend/lid
/// triggers bypass inhibitors entirely (see `should_lock`).
#[derive(Clone, Debug)]
pub struct IdleTracker {
    last_input_at: i64,
    woke_at: i64,
    inhibitors: Vec<LockInhibitor>,
}

impl IdleTracker {
    pub fn new(now: i64) -> Self {
        IdleTracker {
            last_input_at: now,
            woke_at: now,
            inhibitors: Vec::new(),
        }
    }

    pub fn note_input(&mut self, now: i64) {
        self.last_input_at = now;
    }
    pub fn note_wake(&mut self, now: i64) {
        self.woke_at = now;
        self.last_input_at = now;
    }
    pub fn idle_secs(&self, now: i64) -> i64 {
        (now - self.last_input_at).max(0)
    }

    /// Take/renew an inhibitor. Duration clamps to
    /// MAX_INHIBITOR_SECS so no holder disables auto-lock
    /// indefinitely; same holder renews in place.
    pub fn inhibit(&mut self, holder: &str, reason: &str, now: i64, secs: i64) {
        let expires_at = now + secs.clamp(1, MAX_INHIBITOR_SECS);
        if let Some(existing) = self.inhibitors.iter_mut().find(|i| i.holder == holder) {
            existing.reason = reason.to_string();
            existing.expires_at = expires_at;
        } else {
            self.inhibitors.push(LockInhibitor {
                holder: holder.to_string(),
                reason: reason.to_string(),
                expires_at,
            });
        }
    }

    pub fn release(&mut self, holder: &str) -> bool {
        let before = self.inhibitors.len();
        self.inhibitors.retain(|i| i.holder != holder);
        self.inhibitors.len() != before
    }

    /// Live inhibitors at `now` (expired ones pruned).
    pub fn active_inhibitors(&mut self, now: i64) -> &[LockInhibitor] {
        self.inhibitors.retain(|i| i.expires_at > now);
        &self.inhibitors
    }

    pub fn decide(&mut self, policy: &AutoLockPolicy, now: i64) -> IdleDecision {
        let Some(mins) = policy.idle_minutes else {
            return IdleDecision::KeepUnlocked;
        };
        if !self.active_inhibitors(now).is_empty() {
            // Inhibited time does not count as idle: pushing
            // last_input forward prevents an instant lock the
            // moment a film ends.
            self.last_input_at = now;
            return IdleDecision::KeepUnlocked;
        }
        let idle = self.idle_secs(now);
        let limit = mins as i64 * 60;
        if should_lock(
            policy,
            LockTrigger::IdleTimeout,
            idle,
            now - self.woke_at,
        ) {
            return IdleDecision::LockNow;
        }
        let remaining = limit - idle;
        if remaining <= WARN_BEFORE_LOCK_SECS && now - self.woke_at > policy.grace_secs {
            IdleDecision::Warn { in_secs: remaining.max(0) }
        } else {
            IdleDecision::KeepUnlocked
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_prefs_round_trip_and_clamp() {
        let mut prefs = LockPrefs::default();
        prefs.policy.idle_minutes = None;
        prefs.policy.privacy = NotificationPrivacy::HideAll;
        prefs.accessibility.large_text = true;
        assert_eq!(LockPrefs::deserialize(&prefs.serialize()), prefs);
        let forged = LockPrefs::deserialize(
            "crabby-lock\t1\nidle\t0\ngrace\t99999\nprivacy\tbogus\n",
        );
        assert_eq!(forged.policy.idle_minutes, Some(1));
        assert_eq!(forged.policy.grace_secs, 300);
        assert_eq!(forged.policy.privacy, NotificationPrivacy::HideBody);
        assert_eq!(LockPrefs::deserialize("junk"), LockPrefs::default());
    }

    #[test]
    fn idle_warn_then_lock() {
        let policy = AutoLockPolicy {
            idle_minutes: Some(5),
            grace_secs: 0,
            ..AutoLockPolicy::default()
        };
        let mut tracker = IdleTracker::new(1_000);
        assert_eq!(tracker.decide(&policy, 1_100), IdleDecision::KeepUnlocked);
        assert_eq!(
            tracker.decide(&policy, 1_000 + 285),
            IdleDecision::Warn { in_secs: 15 }
        );
        assert_eq!(tracker.decide(&policy, 1_000 + 300), IdleDecision::LockNow);
        tracker.note_input(1_300);
        assert_eq!(tracker.decide(&policy, 1_310), IdleDecision::KeepUnlocked);
        let never = AutoLockPolicy {
            idle_minutes: None,
            ..policy
        };
        assert_eq!(tracker.decide(&never, 999_999), IdleDecision::KeepUnlocked);
    }

    #[test]
    fn inhibitors_delay_idle_but_expire_and_never_block_manual() {
        let policy = AutoLockPolicy {
            idle_minutes: Some(1),
            grace_secs: 0,
            ..AutoLockPolicy::default()
        };
        let mut tracker = IdleTracker::new(0);
        tracker.inhibit("video-player", "fullscreen video", 0, 3600);
        assert_eq!(tracker.decide(&policy, 120), IdleDecision::KeepUnlocked);
        // Manual lock ignores inhibitors entirely.
        assert!(should_lock(&policy, LockTrigger::Manual, 0, 0));
        assert!(should_lock(&policy, LockTrigger::Suspend, 0, 0));
        // Inhibitor expiry: idle counts from last inhibited tick.
        assert_eq!(tracker.active_inhibitors(3601).len(), 0);
        tracker.inhibit("stuck", "forever", 0, i64::MAX / 2);
        assert!(tracker.active_inhibitors(MAX_INHIBITOR_SECS + 1).is_empty());
        assert!(tracker.release("stuck") == false);
    }
}
