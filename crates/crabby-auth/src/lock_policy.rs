//! Enforcement side of the shell lock policy file
//! (`lock-policy.txt`, written by crabby-shell's LockSurface
//! through Settings / confirmed CLI / tighten-only agent verbs).
//!
//! crabby-lock and crabby-login read the same file through
//! here so the policy the user set is the policy the lock and
//! greeter surfaces actually apply: idle timeout, lock on
//! sleep, sign-in after sleep, notification preview redaction,
//! media/widget visibility, configured methods and lockout
//! backoff. Fail-closed throughout:
//! - A missing file yields the restrictive defaults (15 min
//!   idle, lock on sleep, sign-in always, previews hidden).
//! - A file without the exact `crabby-lock-policy\t1` header
//!   is ignored whole (defaults), never partially trusted.
//! - Corrupt fields fall back per-field to the restrictive
//!   default; explicit user choices (including idle off) are
//!   honoured because only the user/CLI could write them —
//!   agent writes are tighten-only at the shell surface.
//! - No credential material is read, stored or verified here,
//!   and nothing in this module can unlock or sign anyone in:
//!   it only decides when to lock and what may be shown.

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::{LockoutPolicy, NotificationPrivacy};

pub const MAX_IDLE_TIMEOUT_SECS: i64 = 24 * 3600;
pub const MAX_LOCKOUT_SECS: i64 = 3600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequireSignIn {
    Always,
    IfAway,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewMode {
    HideAll,
    ShowSenderOnly,
    ShowAll,
}

impl PreviewMode {
    /// Map onto the lock screen's notification privacy. Note
    /// the shell policy is stricter than the preview default:
    /// HideAll hides even the sender.
    pub fn notification_privacy(self) -> NotificationPrivacy {
        match self {
            PreviewMode::HideAll => NotificationPrivacy::HideAll,
            // Sender-only still hides title/body on the card.
            PreviewMode::ShowSenderOnly => NotificationPrivacy::HideBody,
            PreviewMode::ShowAll => NotificationPrivacy::ShowAll,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnforcedLockPolicy {
    /// 0 = user explicitly disabled idle auto-lock.
    pub idle_timeout_secs: i64,
    pub lock_on_sleep: bool,
    pub require_sign_in_after_sleep: RequireSignIn,
    pub dynamic_lock: bool,
    pub max_attempts: u32,
    pub base_lockout_secs: i64,
    /// Configured method tokens (password/pin/biometric/
    /// security-key/picture-password), never credentials.
    pub configured_methods: BTreeSet<String>,
    pub preview_mode: PreviewMode,
    pub media_controls_on_lock: bool,
    pub widgets_on_lock: bool,
    /// True when a well-formed policy file was actually read.
    pub from_file: bool,
}

impl Default for EnforcedLockPolicy {
    fn default() -> Self {
        EnforcedLockPolicy {
            idle_timeout_secs: 900,
            lock_on_sleep: true,
            require_sign_in_after_sleep: RequireSignIn::Always,
            dynamic_lock: false,
            max_attempts: 5,
            base_lockout_secs: 30,
            configured_methods: ["password".to_string()].into_iter().collect(),
            preview_mode: PreviewMode::HideAll,
            media_controls_on_lock: true,
            widgets_on_lock: false,
            from_file: false,
        }
    }
}

impl EnforcedLockPolicy {
    pub fn from_text(text: &str) -> EnforcedLockPolicy {
        let mut lines = text.lines();
        // Header must match exactly; anything else is not a
        // policy file we trust (fail closed to defaults).
        if lines.next() != Some("crabby-lock-policy\t1") {
            return EnforcedLockPolicy::default();
        }
        let mut p = EnforcedLockPolicy {
            from_file: true,
            ..EnforcedLockPolicy::default()
        };
        for line in lines.take(256) {
            let parts: Vec<&str> = line.split('\t').collect();
            match parts.as_slice() {
                ["idle", v] => {
                    if let Ok(n) = v.parse::<i64>() {
                        p.idle_timeout_secs = n.clamp(0, MAX_IDLE_TIMEOUT_SECS);
                    }
                }
                ["lock_on_sleep", v] => p.lock_on_sleep = *v != "0",
                ["require", v] => {
                    p.require_sign_in_after_sleep = match *v {
                        "always" => RequireSignIn::Always,
                        "if-away" => RequireSignIn::IfAway,
                        "never" => RequireSignIn::Never,
                        _ => RequireSignIn::Always,
                    };
                }
                ["dynamic", on, _rssi, _grace] => p.dynamic_lock = *on == "1",
                ["attempts", max, base] => {
                    if let Ok(n) = max.parse::<u32>() {
                        p.max_attempts = n.clamp(1, 20);
                    }
                    if let Ok(n) = base.parse::<i64>() {
                        p.base_lockout_secs = n.clamp(1, MAX_LOCKOUT_SECS);
                    }
                }
                ["methods", v] => {
                    let set: BTreeSet<String> = v
                        .split(',')
                        .filter(|m| {
                            matches!(
                                *m,
                                "password"
                                    | "pin"
                                    | "biometric"
                                    | "security-key"
                                    | "picture-password"
                            )
                        })
                        .map(str::to_string)
                        .collect();
                    if !set.is_empty() {
                        p.configured_methods = set;
                    }
                }
                ["preview", v] => {
                    p.preview_mode = match *v {
                        "hide" => PreviewMode::HideAll,
                        "sender" => PreviewMode::ShowSenderOnly,
                        "show" => PreviewMode::ShowAll,
                        _ => PreviewMode::HideAll,
                    };
                }
                ["media", v] => p.media_controls_on_lock = *v == "1",
                ["widgets", v] => p.widgets_on_lock = *v == "1",
                _ => {}
            }
        }
        p
    }

    pub fn load_from(path: &std::path::Path) -> EnforcedLockPolicy {
        // Bounded read: a policy file is a few hundred bytes; a
        // huge file is not one and must not be slurped whole.
        let Ok(meta) = std::fs::metadata(path) else {
            return EnforcedLockPolicy::default();
        };
        if meta.len() > 64 * 1024 {
            return EnforcedLockPolicy::default();
        }
        std::fs::read_to_string(path)
            .map(|t| EnforcedLockPolicy::from_text(&t))
            .unwrap_or_default()
    }

    /// Idle auto-lock decision (seconds since last input).
    pub fn should_lock_idle(&self, idle_secs: i64) -> bool {
        self.idle_timeout_secs > 0 && idle_secs >= self.idle_timeout_secs
    }

    /// Wake-from-sleep decision: must the session be (or stay)
    /// locked, requiring sign-in per policy?
    pub fn must_lock_on_wake(&self, away_secs: i64) -> bool {
        self.lock_on_sleep
            && match self.require_sign_in_after_sleep {
                RequireSignIn::Always => true,
                RequireSignIn::IfAway => {
                    self.idle_timeout_secs > 0 && away_secs >= self.idle_timeout_secs
                }
                RequireSignIn::Never => false,
            }
    }

    /// Is this method token configured? Unknown/unconfigured
    /// methods are refused before any authenticator is asked.
    pub fn method_allowed(&self, method: &str) -> bool {
        self.configured_methods.contains(method)
    }

    /// Lockout backoff for the lock/login controllers: the
    /// policy's max attempts become the free allowance minus
    /// one (the attempt that reaches the cap locks out), base
    /// delay and cap from the same file. Never weaker than a
    /// 1s delay once the cap is hit.
    pub fn lockout_policy(&self) -> LockoutPolicy {
        LockoutPolicy {
            free_attempts: self.max_attempts.saturating_sub(1),
            base_secs: self.base_lockout_secs.clamp(1, MAX_LOCKOUT_SECS),
            max_secs: MAX_LOCKOUT_SECS,
        }
    }

    /// What a notification may show: (title, body) redacted
    /// per preview mode.
    pub fn redact(&self, sender: &str, title: &str, body: &str) -> (String, String) {
        match self.preview_mode {
            PreviewMode::HideAll => ("Notification".into(), String::new()),
            PreviewMode::ShowSenderOnly => (sender.to_string(), String::new()),
            PreviewMode::ShowAll => (title.to_string(), body.to_string()),
        }
    }

    /// One-line honest summary for status lines.
    pub fn summary(&self) -> String {
        format!(
            "lock policy {}: idle {}, lock on sleep {}, previews {}, media {}, widgets {}",
            if self.from_file {
                "from Settings"
            } else {
                "defaults (no policy file)"
            },
            if self.idle_timeout_secs == 0 {
                "off".to_string()
            } else {
                format!("{}s", self.idle_timeout_secs)
            },
            if self.lock_on_sleep { "on" } else { "off" },
            match self.preview_mode {
                PreviewMode::HideAll => "hidden",
                PreviewMode::ShowSenderOnly => "sender only",
                PreviewMode::ShowAll => "shown",
            },
            if self.media_controls_on_lock {
                "shown"
            } else {
                "hidden"
            },
            if self.widgets_on_lock {
                "shown"
            } else {
                "hidden"
            },
        )
    }
}

/// Where crabby-lock/login find the shell's policy file:
/// `CRABBY_LOCK_POLICY_FILE`, else
/// `$CRABBY_SHELL_DATA_DIR/lock-policy.txt`, else the shell
/// data dir under XDG/HOME (mirrors crabby-shell::data_dir).
pub fn lock_policy_path() -> PathBuf {
    if let Ok(p) = std::env::var("CRABBY_LOCK_POLICY_FILE") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    if let Ok(p) = std::env::var("CRABBY_SHELL_DATA_DIR") {
        if !p.is_empty() {
            return PathBuf::from(p).join("lock-policy.txt");
        }
    }
    std::env::var("XDG_DATA_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".local/share"))
        })
        .unwrap_or_else(|| PathBuf::from(".local/share"))
        .join("crabby-shell")
        .join("lock-policy.txt")
}

pub fn load_enforced() -> EnforcedLockPolicy {
    EnforcedLockPolicy::load_from(&lock_policy_path())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "crabby-lock-policy\t1\nidle\t300\nlock_on_sleep\t1\nrequire\tif-away\ndynamic\t1\t-80\t30\nattempts\t3\t10\nmethods\tpassword,pin\npreview\tsender\nmedia\t0\nwidgets\t1\n";

    #[test]
    fn parses_shell_policy_and_enforces() {
        let p = EnforcedLockPolicy::from_text(SAMPLE);
        assert!(p.from_file);
        assert!(p.should_lock_idle(300));
        assert!(!p.should_lock_idle(299));
        assert!(p.must_lock_on_wake(600));
        assert!(!p.must_lock_on_wake(60));
        assert!(p.method_allowed("pin"));
        assert!(!p.method_allowed("biometric"));
        assert_eq!(
            p.redact("Mail", "Secret", "body"),
            ("Mail".into(), String::new())
        );
        assert!(!p.media_controls_on_lock && p.widgets_on_lock);
        let lockout = p.lockout_policy();
        assert_eq!(lockout.free_attempts, 2);
        assert_eq!(lockout.delay_after(3), 10);
        assert_eq!(lockout.delay_after(4), 20);
    }

    #[test]
    fn missing_or_forged_file_fails_closed() {
        for text in [
            "",
            "idle\t0\npreview\tshow\n",
            "crabby-lock-policy\t2\nidle\t0\n",
        ] {
            let p = EnforcedLockPolicy::from_text(text);
            assert!(!p.from_file);
            assert_eq!(p.idle_timeout_secs, 900);
            assert!(p.lock_on_sleep);
            assert_eq!(p.preview_mode, PreviewMode::HideAll);
            assert!(p.must_lock_on_wake(0));
        }
        // Corrupt fields keep restrictive defaults per-field.
        let p = EnforcedLockPolicy::from_text(
            "crabby-lock-policy\t1\nidle\tbanana\npreview\tbanana\nattempts\t0\t0\nmethods\tbogus\n",
        );
        assert_eq!(p.idle_timeout_secs, 900);
        assert_eq!(p.preview_mode, PreviewMode::HideAll);
        assert_eq!(p.max_attempts, 1);
        assert!(p.method_allowed("password"));
    }
}
