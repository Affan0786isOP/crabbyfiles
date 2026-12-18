//! Semantic agent API for Crabby Shell: a UI-free facade over
//! the taskbar/launcher, notification center, clipboard
//! history, calculator and screenshot, following the suite
//! pattern (crabby-calculator / crabby-clipboard): explicit
//! permissions, confirmation for state-changing control
//! actions, and an audit entry for every control attempt and
//! sensitive read, allowed or refused.
//!
//! The shell previously had NO agent facade at all: its
//! clipboard rendered raw entry text, notifications had no
//! actions, and screenshot had no permission concept. This
//! module is that missing layer. Library facade only, not a
//! network service and not MCP: nothing here opens a socket.
//! A future suite agent bus / MCP server can expose it once
//! transport + caller authentication exist; `confirmed` is
//! caller-asserted until then, so the bus must obtain real
//! human confirmation before passing `true`.
//!
//! Trust boundary, as in the other suite facades: the fields
//! are public so the host GUI can share state, which means a
//! holder of `AgentApi` in-process can bypass the gates. The
//! permissions bind the *agent caller* the host constructs
//! this for, not arbitrary in-process code.
//!
//! Screenshot honesty: today's capture renders only the
//! shell's own framebuffer (desktop view), not other windows.
//! `can_screenshot` is nevertheless a separate permission,
//! default off, so the gate already exists when real screen
//! capture lands; the host must treat a grant as single-use.

use std::path::PathBuf;

use crate::{
    clipboard_preview, eval_expr, exec_argv, looks_sensitive_clipboard, screenshot_dir, Calculator,
    ClipboardHistory, DesktopApp, NotificationAction, NotificationCenter, Urgency,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    /// List notifications/apps, masked clipboard, evaluate.
    pub can_read: bool,
    /// Reveal a sensitive clipboard entry via `get_clipboard`.
    /// Separate from `can_read`; every such read is audited.
    pub can_read_sensitive: bool,
    /// Launch apps, dismiss/clear, post notifications, clear
    /// clipboard, activate notification actions.
    pub can_control: bool,
    /// Request a screenshot. Separate from `can_control`:
    /// screen content is more sensitive than shell state.
    pub can_screenshot: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    /// Read-only, masked, no screenshot; grant explicitly.
    fn default() -> Self {
        Self {
            can_read: true,
            can_read_sensitive: false,
            can_control: false,
            can_screenshot: false,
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

#[derive(Clone, Debug, PartialEq)]
pub struct NotificationView {
    pub id: u64,
    pub app: String,
    pub title: String,
    pub body: String,
    pub urgency: &'static str,
    pub read: bool,
    pub actions: Vec<NotificationAction>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClipboardView {
    pub index: usize,
    /// Masked for sensitive entries, always (see module docs
    /// in crabby-clipboard for the same rule).
    pub preview: String,
    pub sensitive: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AppView {
    pub name: String,
    pub comment: String,
    pub categories: String,
    // Deliberately no `exec`: argv can carry private paths and
    // arguments, and the agent launches by name only.
}

/// Single-use authorisation for the host to capture + save a
/// screenshot into `dir`. The facade never captures itself.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenshotGrant {
    pub dir: PathBuf,
}

/// Audit ring cap: a long-lived shell must not grow the log
/// without bound. Dropped entries are counted, not silent.
pub const MAX_AUDIT_ENTRIES: usize = 1000;

pub struct AgentApi {
    pub notifications: NotificationCenter,
    pub clipboard: ClipboardHistory,
    pub calc: Calculator,
    pub apps: Vec<DesktopApp>,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
    audit_dropped: usize,
}

impl AgentApi {
    pub fn new(
        notifications: NotificationCenter,
        clipboard: ClipboardHistory,
        apps: Vec<DesktopApp>,
        permissions: AgentPermissions,
    ) -> Self {
        Self {
            notifications,
            clipboard,
            calc: Calculator::default(),
            apps,
            permissions,
            audit: Vec::new(),
            audit_dropped: 0,
        }
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool, undo: &str) {
        if self.audit.len() >= MAX_AUDIT_ENTRIES {
            self.audit.remove(0);
            self.audit_dropped += 1;
        }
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
    pub fn audit_dropped(&self) -> usize {
        self.audit_dropped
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

    fn read_gate(&self, what: &str) -> Result<(), String> {
        if self.permissions.can_read {
            Ok(())
        } else {
            Err(format!("permission denied: agent may not read {what}"))
        }
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let p = &self.permissions;
        let read = |desc: &'static str| ActionInfo {
            name: "",
            description: desc,
            allowed: p.can_read,
            requires_confirmation: false,
            reason: if p.can_read {
                "allowed".into()
            } else {
                "permission denied: agent may not read".into()
            },
        };
        let control = |desc: &'static str| ActionInfo {
            name: "",
            description: desc,
            allowed: p.can_control,
            requires_confirmation: p.require_confirmation,
            reason: if !p.can_control {
                "permission denied: agent has read-only access".into()
            } else if p.require_confirmation {
                "allowed with explicit confirmation".into()
            } else {
                "allowed".into()
            },
        };
        let mut v = vec![
            read("List notifications with their action buttons"),
            read("List clipboard history (sensitive masked)"),
            read("List launchable apps by name (no exec strings)"),
            read("Evaluate an arithmetic expression"),
            read("Unified shell search: grouped apps/settings/actions (labels and links only, no values or recents)"),
            control("Post a notification (app label forced to Agent)"),
            control("Dismiss or clear notifications"),
            control("Activate a notification action (host dispatches the id)"),
            control("Clear clipboard history"),
            control("Launch an app by name (host spawns the returned argv)"),
        ];
        let names = [
            "list_notifications",
            "list_clipboard",
            "list_apps",
            "evaluate",
            "search_overlay",
            "push_notification",
            "dismiss_notification",
            "activate_notification_action",
            "clear_clipboard",
            "launch_app",
        ];
        for (a, n) in v.iter_mut().zip(names) {
            a.name = n;
        }
        // Posting needs control but not confirmation (visible,
        // dismissible); say so honestly.
        v[5].requires_confirmation = false;
        v.push(ActionInfo {
            name: "get_clipboard",
            description: "Read one clipboard entry; sensitive needs extra permission",
            allowed: p.can_read,
            requires_confirmation: false,
            reason: if p.can_read_sensitive {
                "allowed, sensitive reads audited".into()
            } else {
                "allowed for non-sensitive; sensitive refused".into()
            },
        });
        v.push(ActionInfo {
            name: "request_screenshot",
            description: "Authorise one screenshot capture by the host",
            allowed: p.can_screenshot,
            requires_confirmation: p.require_confirmation,
            reason: if !p.can_screenshot {
                "permission denied: agent may not take screenshots".into()
            } else if p.require_confirmation {
                "allowed with explicit confirmation".into()
            } else {
                "allowed".into()
            },
        });
        v
    }

    // ----- notifications -----

    pub fn list_notifications(&self) -> Result<Vec<NotificationView>, String> {
        self.read_gate("notifications")?;
        Ok(self
            .notifications
            .items()
            .iter()
            .map(|n| NotificationView {
                id: n.id,
                app: n.app.clone(),
                title: n.title.clone(),
                // Bodies can carry paths; truncate for agents.
                body: n.body.chars().take(200).collect(),
                urgency: match n.urgency {
                    Urgency::Low => "low",
                    Urgency::Normal => "normal",
                    Urgency::Critical => "critical",
                },
                read: n.read,
                actions: n.actions.clone(),
            })
            .collect())
    }

    /// Post a notification. Control permission, audited, no
    /// confirmation (it is visible and dismissible). The app
    /// label is forced to "Agent": a caller must not spoof
    /// another app's identity in the notification center.
    pub fn push_notification(
        &mut self,
        title: &str,
        body: &str,
        urgency: Urgency,
        actions: Vec<NotificationAction>,
        now: i64,
    ) -> Result<u64, String> {
        if !self.permissions.can_control {
            self.log(
                now,
                "push_notification",
                "refused: read-only".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent has read-only access".into());
        }
        let id = self
            .notifications
            .push_with_actions("Agent", title, body, urgency, now, actions);
        self.log(
            now,
            "push_notification",
            format!("notification {id} posted"),
            true,
            "dismiss the notification to undo",
        );
        Ok(id)
    }

    pub fn dismiss_notification(
        &mut self,
        id: u64,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("dismiss_notification", confirmed, now)?;
        if self.notifications.dismiss(id) {
            self.log(
                now,
                "dismiss_notification",
                format!("dismissed {id}"),
                true,
                "notification cannot be restored",
            );
            Ok(())
        } else {
            self.log(
                now,
                "dismiss_notification",
                format!("no notification {id}"),
                false,
                "no state changed",
            );
            Err(format!("no notification with id {id}"))
        }
    }

    pub fn clear_notifications(&mut self, confirmed: bool, now: i64) -> Result<usize, String> {
        self.gate("clear_notifications", confirmed, now)?;
        let n = self.notifications.items().len();
        self.notifications.clear();
        self.log(
            now,
            "clear_notifications",
            format!("cleared {n}"),
            true,
            "notifications cannot be restored",
        );
        Ok(n)
    }

    /// Activate a notification action. Returns the validated
    /// action id for the HOST to dispatch; the facade executes
    /// nothing, and action ids are never commands (see
    /// `NotificationAction`). Control + confirmation, because
    /// the host-side effect is unknown to the facade.
    pub fn activate_notification_action(
        &mut self,
        id: u64,
        action_id: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<String, String> {
        self.gate("activate_notification_action", confirmed, now)?;
        match self.notifications.activate_action(id, action_id) {
            Some(action) => {
                self.log(
                    now,
                    "activate_notification_action",
                    format!("notification {id} action {action} handed to host"),
                    true,
                    "host-defined; check the app that owns the action",
                );
                Ok(action)
            }
            None => {
                self.log(
                    now,
                    "activate_notification_action",
                    format!("no action {action_id:?} on notification {id}"),
                    false,
                    "no state changed",
                );
                Err(format!("no action {action_id:?} on notification {id}"))
            }
        }
    }

    // ----- clipboard -----

    /// Masked list. `query` matches non-sensitive previews
    /// only, so search cannot probe secret contents.
    pub fn list_clipboard(&self, query: &str) -> Result<Vec<ClipboardView>, String> {
        self.read_gate("clipboard history")?;
        let q = query.trim().to_ascii_lowercase();
        Ok(self
            .clipboard
            .entries()
            .iter()
            .enumerate()
            .map(|(index, e)| ClipboardView {
                index,
                preview: clipboard_preview(e),
                sensitive: looks_sensitive_clipboard(e),
            })
            .filter(|v| {
                q.is_empty() || (!v.sensitive && v.preview.to_ascii_lowercase().contains(&q))
            })
            .collect())
    }

    /// Full text of one entry. Sensitive entries need
    /// `can_read_sensitive` and are always audited.
    pub fn get_clipboard(&mut self, index: usize, now: i64) -> Result<String, String> {
        if !self.permissions.can_read {
            self.log(
                now,
                "get_clipboard",
                "refused: no read permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read clipboard history".into());
        }
        let Some(entry) = self.clipboard.entries().get(index).cloned() else {
            self.log(
                now,
                "get_clipboard",
                format!("no entry {index}"),
                false,
                "no state changed",
            );
            return Err(format!("no clipboard entry at index {index}"));
        };
        if looks_sensitive_clipboard(&entry) {
            if !self.permissions.can_read_sensitive {
                self.log(
                    now,
                    "get_clipboard",
                    format!("entry {index}: sensitive, permission refused"),
                    false,
                    "no state changed",
                );
                return Err("permission denied: sensitive entry needs can_read_sensitive".into());
            }
            self.log(
                now,
                "get_clipboard",
                format!("entry {index}: sensitive content revealed to agent"),
                true,
                "content was disclosed; rotate the secret if this was unexpected",
            );
        }
        Ok(entry)
    }

    pub fn clear_clipboard(&mut self, confirmed: bool, now: i64) -> Result<usize, String> {
        self.gate("clear_clipboard", confirmed, now)?;
        let n = self.clipboard.entries().len();
        self.clipboard.clear();
        self.log(
            now,
            "clear_clipboard",
            format!("cleared {n} entries"),
            true,
            "entries cannot be restored",
        );
        Ok(n)
    }

    // ----- launcher / calculator / screenshot -----

    pub fn list_apps(&self) -> Result<Vec<AppView>, String> {
        self.read_gate("the launcher")?;
        Ok(self
            .apps
            .iter()
            .map(|a| AppView {
                name: a.name.clone(),
                comment: a.comment.clone(),
                categories: a.categories.clone(),
            })
            .collect())
    }

    /// Launch by exact app name. Returns argv for the host to
    /// spawn (the facade spawns nothing); internal `@view`
    /// targets come back as a single-element argv. The
    /// `@screenshot` target additionally requires
    /// `can_screenshot`, so the launcher is not a bypass.
    /// Audit records the app name only, never argv.
    pub fn launch_app(
        &mut self,
        name: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<Vec<String>, String> {
        self.gate("launch_app", confirmed, now)?;
        let Some(app) = self.apps.iter().find(|a| a.name == name).cloned() else {
            self.log(
                now,
                "launch_app",
                format!("no app {name:?}"),
                false,
                "no state changed",
            );
            return Err(format!("no app named {name:?}"));
        };
        if app.exec.trim() == "@screenshot" && !self.permissions.can_screenshot {
            self.log(
                now,
                "launch_app",
                "refused: screenshot target needs can_screenshot".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not take screenshots".into());
        }
        let argv = exec_argv(&app.exec);
        if argv.is_empty() {
            self.log(
                now,
                "launch_app",
                format!("app {name:?} has empty exec"),
                false,
                "no state changed",
            );
            return Err(format!("app {name:?} has no executable"));
        }
        self.log(
            now,
            "launch_app",
            format!("launch {name:?} handed to host"),
            true,
            "close the launched app to undo",
        );
        Ok(argv)
    }

    /// Unified shell search (Leap-8 overlay model): grouped
    /// suite/installed apps, registry settings rows, and shell
    /// actions. Labels, ids and `settings://` links only: no
    /// setting values, no recents, no file names, no exec
    /// strings, so this cannot launder `settings.search` or
    /// `search.query`. The bus still classifies it sensitive.
    pub fn search_overlay(
        &self,
        query: &str,
        filter: crate::search_overlay_model::SearchFilter,
        now: i64,
    ) -> Result<Vec<crate::search_overlay_model::ResultGroup>, String> {
        self.read_gate("shell search")?;
        let mut corpus = crate::search_overlay_model::SearchCorpus::builtin();
        corpus.installed_apps = self
            .apps
            .iter()
            .map(|a| crate::search_overlay_model::InstalledApp {
                id: if a.id.is_empty() {
                    a.name.clone()
                } else {
                    a.id.clone()
                },
                name: a.name.clone(),
                keywords: a.categories.clone(),
            })
            .collect();
        Ok(crate::search_overlay_model::search(
            &corpus, query, filter, now,
        ))
    }

    pub fn evaluate(&mut self, expr: &str, now: i64) -> Result<f64, String> {
        if !self.permissions.can_read {
            self.log(
                now,
                "evaluate",
                "refused: no read permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read the calculator".into());
        }
        if expr.len() > 4096 {
            self.log(
                now,
                "evaluate",
                "expression too large".into(),
                false,
                "no state changed",
            );
            return Err("expression too large".into());
        }
        let result = eval_expr(expr);
        self.log(
            now,
            "evaluate",
            match &result {
                Ok(v) => format!("{expr} = {v}"),
                Err(e) => format!("{expr}: {e}"),
            },
            result.is_ok(),
            "no state changed",
        );
        result
    }

    /// Authorise one screenshot. Requires the separate
    /// `can_screenshot` permission (control alone is not
    /// enough) plus confirmation when configured. Every
    /// attempt is audited.
    pub fn request_screenshot(
        &mut self,
        confirmed: bool,
        now: i64,
    ) -> Result<ScreenshotGrant, String> {
        if !self.permissions.can_screenshot {
            self.log(
                now,
                "request_screenshot",
                "refused: no screenshot permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not take screenshots".into());
        }
        if self.permissions.require_confirmation && !confirmed {
            self.log(
                now,
                "request_screenshot",
                "refused: confirmation required".into(),
                false,
                "no state changed",
            );
            return Err("confirmation required for this action".into());
        }
        let dir = screenshot_dir();
        self.log(
            now,
            "request_screenshot",
            format!("screenshot authorised into {}", dir.display()),
            true,
            "delete the saved PNG to undo",
        );
        Ok(ScreenshotGrant { dir })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo(perms: AgentPermissions) -> AgentApi {
        let mut clipboard = ClipboardHistory::new(30);
        clipboard.push("https://crabbyfiles.com");
        clipboard.push(&format!(
            "token is {} ok",
            ["ghp", "_1234567890abcdef"].concat()
        ));
        let apps = vec![
            DesktopApp {
                id: String::new(),
                mime_types: String::new(),
                name: "Files".into(),
                exec: "crabbyfiles".into(),
                icon: String::new(),
                comment: "Browse".into(),
                categories: "Utility".into(),
                terminal: false,
            },
            DesktopApp {
                id: String::new(),
                mime_types: String::new(),
                name: "Screenshot".into(),
                exec: "@screenshot".into(),
                icon: String::new(),
                comment: String::new(),
                categories: String::new(),
                terminal: false,
            },
        ];
        AgentApi::new(NotificationCenter::default(), clipboard, apps, perms)
    }

    #[test]
    fn read_only_default_masks_and_refuses() {
        let mut api = demo(AgentPermissions::default());
        let list = api.list_clipboard("").unwrap();
        assert_eq!(list.len(), 2);
        let sensitive = list.iter().find(|v| v.sensitive).unwrap();
        assert!(sensitive.preview.contains("hidden"));
        assert!(!sensitive.preview.contains("ghp_"));
        // Search cannot probe the secret.
        assert!(api.list_clipboard("ghp_").unwrap().is_empty());
        // Sensitive reveal, control and screenshot all refused.
        assert!(api.get_clipboard(sensitive.index, 100).is_err());
        assert!(api.clear_clipboard(true, 101).is_err());
        assert!(api.launch_app("Files", true, 102).is_err());
        assert!(api.request_screenshot(true, 103).is_err());
        assert_eq!(api.evaluate("2+3*4", 104).unwrap(), 14.0);
        assert!(api.audit().iter().filter(|e| !e.ok).count() >= 4);
        // Launcher view carries no exec strings.
        assert_eq!(api.list_apps().unwrap()[0].name, "Files");
    }

    #[test]
    fn control_flow_notifications_actions_and_screenshot_gate() {
        let perms = AgentPermissions {
            can_read: true,
            can_read_sensitive: true,
            can_control: true,
            can_screenshot: false,
            require_confirmation: true,
        };
        let mut api = demo(perms);
        // Post with actions; app label cannot be spoofed.
        let id = api
            .push_notification(
                "Build done",
                "CI green",
                Urgency::Normal,
                vec![
                    NotificationAction::new("open", "Open").unwrap(),
                    NotificationAction::new("rm -rf", "Bad").unwrap_or(NotificationAction {
                        id: "rm -rf".into(),
                        label: "Bad".into(),
                    }),
                ],
                200,
            )
            .unwrap();
        let view = &api.list_notifications().unwrap()[0];
        assert_eq!(view.app, "Agent");
        // Invalid action id dropped at push time.
        assert_eq!(view.actions.len(), 1);
        // Activation needs confirmation, returns id for host.
        assert!(api
            .activate_notification_action(id, "open", false, 201)
            .is_err());
        assert_eq!(
            api.activate_notification_action(id, "open", true, 202)
                .unwrap(),
            "open"
        );
        assert!(api.list_notifications().unwrap()[0].read);
        // Sensitive clipboard reveal is audited.
        let idx = api
            .list_clipboard("")
            .unwrap()
            .iter()
            .find(|v| v.sensitive)
            .unwrap()
            .index;
        assert!(api.get_clipboard(idx, 203).unwrap().contains("ghp_"));
        assert!(api.audit().last().unwrap().detail.contains("revealed"));
        // Launch by name; screenshot target is not a bypass.
        assert_eq!(
            api.launch_app("Files", true, 204).unwrap(),
            vec!["crabbyfiles"]
        );
        assert!(api.launch_app("Screenshot", true, 205).is_err());
        assert!(api.request_screenshot(true, 206).is_err());
        // Grant screenshot explicitly: confirmation still needed.
        api.permissions.can_screenshot = true;
        assert!(api.request_screenshot(false, 207).is_err());
        assert!(api.request_screenshot(true, 208).is_ok());
        assert_eq!(
            api.launch_app("Screenshot", true, 209).unwrap(),
            vec!["@screenshot"]
        );
    }

    #[test]
    fn no_read_permission_blocks_reads() {
        let perms = AgentPermissions {
            can_read: false,
            ..AgentPermissions::default()
        };
        let mut api = demo(perms);
        assert!(api.list_notifications().is_err());
        assert!(api.list_clipboard("").is_err());
        assert!(api.list_apps().is_err());
        assert!(api.evaluate("1+1", 1).is_err());
        assert!(api.get_clipboard(0, 2).is_err());
    }
}
