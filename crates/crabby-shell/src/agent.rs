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

use crate::notification_digest::{
    plan_notification_digest, validate_digest_policy, DigestClock, DigestPlan, DigestPolicy,
};
use crate::session_restore::{
    assess_session_health, plan_session_restore, RestoreEnvironment, SavedSession, SessionHealth,
    SessionRestorePlan, SessionRestorePolicy,
};
use crate::workspace_layouts::{
    plan_restore, CurrentWindow, Hotkey, ImportOptions, LayoutStore, MonitorProfile, Placement,
    RestoreOptions, RestorePlan,
};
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

/// One standing app-permission grant, as agents may see it.
/// Scope is a folder-area key, never a path.
#[derive(Clone, Debug, PartialEq)]
pub struct AppPermissionView {
    pub app_id: String,
    pub kind: &'static str,
    pub decision: &'static str,
    pub scope: Option<&'static str>,
}

/// One recent permission-access entry (app, kind, outcome,
/// time; area is a scope key, never a path or coordinate).
#[derive(Clone, Debug, PartialEq)]
pub struct AccessView {
    pub at_unix: i64,
    pub app_id: String,
    pub kind: &'static str,
    pub outcome: &'static str,
    pub area: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayoutView {
    pub id: u64,
    pub name: String,
    pub description: String,
    pub placements: usize,
    pub hotkey: Option<String>,
    pub restore_count: u64,
    pub active: bool,
}

/// Leap-12 Start/search federation plan as an agent may see
/// it: ranked rows the planner returned, suppression counts
/// only for private/opted-out candidates, and the local-only
/// history recording decision. No recents, file names, setting
/// values, or exec strings are ever included.
#[derive(Clone, Debug, PartialEq)]
pub struct StartFederationResultView {
    pub source: String,
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub score: i32,
    pub tier: String,
    pub pinned: bool,
    pub merged_sources: Vec<String>,
    pub accessibility_label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StartFederationView {
    pub query: String,
    pub query_truncated: bool,
    pub query_stripped: usize,
    pub results: Vec<StartFederationResultView>,
    pub duplicates_removed: usize,
    pub suppressed_private: usize,
    pub suppressed_by_policy: usize,
    pub record_query: bool,
    pub record_selection: bool,
}

/// Clear/forget plan view: step labels only; history
/// contents are never exposed and nothing is deleted.
#[derive(Clone, Debug, PartialEq)]
pub struct StartForgetPlanView {
    pub steps: Vec<String>,
    pub requires_confirmation: bool,
    pub local_only: bool,
    pub reason: String,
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

/// Outcome of the settings import/rollback apply
/// follow-through (applet resync + core system batch):
/// `suffix` extends the caller-visible summary, `audit` is
/// the counts-only audit detail, `fully_applied` is false
/// when anything stayed stored but not applied (refused
/// resync, non-applied/refused system step, host-disabled
/// resync), and `batch` carries the system report for the
/// apply journal when one ran.
struct ImportFollowThrough {
    suffix: String,
    audit: String,
    fully_applied: bool,
    batch: Option<crate::settings_apply_engine::BatchReport>,
}

/// Dry-run naming of the apply follow-through a confirmed
/// `apply_settings_import` would run for a plan, mirroring
/// what `settings.plan_import` already names: applet modules
/// whose backends would resync (set keys), applet modules
/// whose deleted keys would clear, and the core system-batch
/// steps (with gated/unplannable flags). Module and step ids
/// only — never values. Empty step lists with
/// `resync_enabled: false` mean the host disabled the
/// follow-through and an apply would store only; a blocked
/// plan names nothing, because apply refuses it outright.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettingsImportFollowThroughPlan {
    pub resync_enabled: bool,
    pub applet_resync_modules: Vec<String>,
    pub applet_clear_modules: Vec<String>,
    pub system_batch_plan: Vec<crate::settings_bundle::ImportSystemStep>,
}

pub struct AgentApi {
    pub notifications: NotificationCenter,
    pub clipboard: ClipboardHistory,
    pub calc: Calculator,
    pub apps: Vec<DesktopApp>,
    /// Privacy & app-permission state the host shares with
    /// Settings. Defaults to the private defaults; the host
    /// replaces it with the loaded settings. Agent verbs over
    /// it can only read or tighten, never grant.
    pub privacy: crate::settings_privacy_security::PrivacySecuritySettings,
    /// Named workspace layouts (Leap-10). Host owns
    /// persistence (save/load via `LayoutStore`); the facade
    /// only gates + audits agent access to it.
    pub layouts: LayoutStore,
    /// Settings document + named profiles the host shares with
    /// Settings (Leap-11). Bundle export/plan are reads; import
    /// and rollback are confirmed control actions and keep a
    /// rollback snapshot of the last applied import.
    pub settings_config: foundation::Config,
    pub settings_profiles: crate::settings_profiles::ProfileStore,
    pub settings_rollback: Option<crate::settings_migration::RollbackSnapshot>,
    /// Policy backend roots for the `agent.access` policy gate
    /// on settings-bundle verbs. `None` (default) reads the
    /// live roots; hosts/tests may pin explicit roots. An
    /// explicitly Disabled policy refuses bundle verbs even
    /// when Privacy > Agent access is on. The same roots are
    /// where a settings import/rollback resyncs applet
    /// backends, so pinning them pins both.
    pub policy_roots: Option<crate::settings_applet_backends::BackendRoots>,
    /// Whether a settings import/rollback runs the apply
    /// follow-through after storing the merged document:
    /// applet-backend resync (incl. host executors) plus the
    /// core system batch, mirroring the CLI import and the
    /// agent `settings.import` path. Default on: without it
    /// imported values sit in the document while backends and
    /// the host keep serving pre-import values until restart,
    /// and a plain summary would claim success dishonestly.
    /// Hosts whose settings state is in-process only (never
    /// persisted) must turn this off — resyncing real backends
    /// for a document nobody saved would desync them — and
    /// the summary then says stored-only explicitly.
    pub settings_import_resync: bool,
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
            layouts: LayoutStore::new(),
            settings_config: foundation::Config::new(),
            settings_profiles: crate::settings_profiles::ProfileStore::new(),
            settings_rollback: None,
            policy_roots: None,
            settings_import_resync: true,
            privacy: crate::settings_privacy_security::PrivacySecuritySettings::default(),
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

    /// Settings-bundle gate: bundle verbs carry/apply whole
    /// settings values, so beyond read/control they require
    /// Privacy > Agent access on in the shared settings
    /// document and no Disabled `agent.access` policy. The
    /// policy refusal wins even with the privacy switch on.
    fn bundle_gate(&self) -> Result<(), String> {
        if !self
            .settings_config
            .get_bool("privacy.agent_access")
            .unwrap_or(false)
        {
            return Err(
                "agent access is off: enable Privacy > Agent access in Settings first".into(),
            );
        }
        let roots = match &self.policy_roots {
            Some(roots) => roots.clone(),
            None => crate::settings_applet_backends::default_roots(),
        };
        if !crate::settings_applet_consumers::agent_access_allowed(&roots) {
            return Err(
                "agent access is disabled by policy (agent.access): \
                 an administrator policy overrides Privacy > Agent access"
                    .into(),
            );
        }
        Ok(())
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
            read("Privacy overview: global switches, default policies, grant counts"),
            read("List standing app-permission grants (scope keys, no paths)"),
            read("Recent permission access (app/kind/outcome/time; audited)"),
            control("Revoke one app-permission grant (tightening only)"),
            control("Set default policy for new apps to ask or deny (never allow)"),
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
            "privacy_overview",
            "list_app_permissions",
            "recent_permission_access",
            "revoke_app_permission",
            "set_default_permission_policy",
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
        v.push(read("List named workspace layouts"));
        v.last_mut().unwrap().name = "list_workspace_layouts";
        v.push(read("Diff two workspace layouts"));
        v.last_mut().unwrap().name = "diff_workspace_layouts";
        v.push(read("Export workspace layouts as text"));
        v.last_mut().unwrap().name = "export_workspace_layouts";
        for (name, desc) in [
            ("save_workspace_layout", "Save a named workspace layout"),
            ("rename_workspace_layout", "Rename a workspace layout"),
            ("duplicate_workspace_layout", "Duplicate a workspace layout"),
            ("delete_workspace_layout", "Delete a workspace layout"),
            (
                "set_workspace_layout_hotkey",
                "Bind or clear a layout hotkey",
            ),
            (
                "import_workspace_layouts",
                "Import workspace layouts from text",
            ),
            (
                "plan_workspace_layout_restore",
                "Plan restoring a layout (host executes the steps)",
            ),
        ] {
            v.push(control(desc));
            v.last_mut().unwrap().name = name;
        }
        v.push(read(
            "Export a versioned settings bundle (sensitive keys excluded); refuses while Privacy > Agent access is off or agent.access policy is disabled",
        ));
        v.last_mut().unwrap().name = "export_settings_bundle";
        v.push(read(
            "Dry-run plan for importing a settings bundle (no changes), naming the applet resync/clear modules and core system-batch steps a confirmed apply would run (or that resync is disabled by the host and an apply would store only); refuses while Privacy > Agent access is off or agent.access policy is disabled",
        ));
        v.last_mut().unwrap().name = "plan_settings_import";
        v.push(read(
            "Dry-run plan for migrating bundle profiles; refuses while Privacy > Agent access is off or agent.access policy is disabled",
        ));
        v.last_mut().unwrap().name = "plan_profile_migration";
        for (name, desc) in [
            (
                "apply_settings_import",
                "Apply a settings bundle import (rollback snapshot kept), resync touched applet backends, and run the core system batch for core/host-surface keys (refused resyncs and non-applied system steps reported as stored but not applied); host confirmation only, refuses while Privacy > Agent access is off or agent.access policy is disabled",
            ),
            (
                "rollback_settings_import",
                "Roll back the last applied settings import and resync applet backends/host surfaces to the restored values (non-applied steps reported as stored but not applied); host confirmation only, refuses while Privacy > Agent access is off or agent.access policy is disabled",
            ),
            (
                "apply_profile_migration",
                "Apply bundle profile migration; host confirmation only, refuses while Privacy > Agent access is off or agent.access policy is disabled",
            ),
        ] {
            v.push(control(desc));
            v.last_mut().unwrap().name = name;
        }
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
        v.push(read(
            "Start/search federation plan: tiered ranking over apps/settings/commands with privacy gates (no recents, files, values, or exec strings)",
        ));
        v.last_mut().unwrap().name = "start_search_federation";
        v.push(read(
            "Plan clearing/forgetting local Start search history (steps only, deletes nothing, exposes no history contents)",
        ));
        v.last_mut().unwrap().name = "plan_start_history_forget";
        v.push(read(
            "Assess a saved login session snapshot (age, crash-loop apps, duplicates; counts only)",
        ));
        v.last_mut().unwrap().name = "assess_session_health";
        v.push(control(
            "Plan restoring the previous login session in paced waves (host executes; crash-loop apps quarantined)",
        ));
        v.last_mut().unwrap().name = "plan_session_restore";
        v.push(read(
            "Leap-14 notification digest plan over the center: due sections, held items with release time, critical/app-rule bypass, exclusion counts (plans only, marks nothing read, bodies never included)",
        ));
        v.last_mut().unwrap().name = "plan_notification_digest";
        v.push(read(
            "Validate a notification digest policy/clock (all problems at once, changes nothing)",
        ));
        v.last_mut().unwrap().name = "validate_digest_policy";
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

    /// Leap-12 Start/search federation plan over the builtin
    /// corpus + installed apps. Read-only; recents and files
    /// are deliberately not supplied, so private history can
    /// never leak through this verb. `private_mode` suppresses
    /// history signals and recording in the returned plan.
    pub fn start_search_federation(
        &self,
        query: &str,
        limit: usize,
        private_mode: bool,
        now: i64,
    ) -> Result<StartFederationView, String> {
        use crate::start_search_federation as fed;
        self.read_gate("start search federation")?;
        if query.chars().count() > 512 {
            return Err("invalid input: query exceeds 512 characters".into());
        }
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
        let candidates = fed::candidates_from_corpus(&corpus, &[], &[]);
        let policy = fed::PrivacyPolicy {
            private_mode,
            ..fed::PrivacyPolicy::default()
        };
        let caps = fed::Caps {
            total: limit.clamp(1, 100),
            ..fed::Caps::default()
        };
        let plan = fed::plan_federation(query, &candidates, &policy, caps, now);
        Ok(StartFederationView {
            query: plan.query.text.clone(),
            query_truncated: plan.query.truncated,
            query_stripped: plan.query.stripped,
            results: plan
                .flat
                .iter()
                .map(|r| StartFederationResultView {
                    source: r.source.id().to_string(),
                    id: r.id.clone(),
                    title: r.title.clone(),
                    subtitle: r.subtitle.clone(),
                    score: r.score,
                    tier: r.tier.label().to_string(),
                    pinned: r.pinned,
                    merged_sources: r
                        .merged_sources
                        .iter()
                        .map(|s| s.id().to_string())
                        .collect(),
                    accessibility_label: r.accessibility_label.clone(),
                })
                .collect(),
            duplicates_removed: plan.duplicates_removed,
            suppressed_private: plan.suppressed_private,
            suppressed_by_policy: plan.suppressed_by_policy,
            record_query: plan.history.record_query,
            record_selection: plan.history.record_selection,
        })
    }

    /// Plan (never execute) clearing/forgetting local Start
    /// search history. `scope` is `all`, `query`, `result`, or
    /// `source` (value = source id).
    pub fn plan_start_history_forget(
        &self,
        scope: &str,
        value: &str,
    ) -> Result<StartForgetPlanView, String> {
        use crate::start_search_federation as fed;
        self.read_gate("start search history planning")?;
        if value.chars().count() > 1_024 {
            return Err("invalid input: forget value too long".into());
        }
        let scope = match scope {
            "all" => fed::ForgetScope::All,
            "query" => fed::ForgetScope::Query(value.to_string()),
            "result" => fed::ForgetScope::Result(value.to_string()),
            "source" => fed::ForgetScope::Source(
                fed::Source::from_id(value)
                    .ok_or_else(|| format!("invalid input: unknown source {value:?}"))?,
            ),
            other => return Err(format!("invalid input: unknown forget scope {other:?}")),
        };
        let plan = fed::plan_forget(&scope);
        Ok(StartForgetPlanView {
            steps: plan.steps.iter().map(|s| s.label().to_string()).collect(),
            requires_confirmation: plan.requires_confirmation,
            local_only: plan.local_only,
            reason: plan.reason.to_string(),
        })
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

    // ----- workspace layouts (Leap-10) -----

    fn layout_view(&self, layout: &crate::workspace_layouts::WorkspaceLayout) -> LayoutView {
        LayoutView {
            id: layout.id,
            name: layout.name.clone(),
            description: layout.description.clone(),
            placements: layout.placements.len(),
            hotkey: layout.hotkey.as_ref().map(|h| h.canonical()),
            restore_count: layout.restore_count,
            active: self.layouts.active().map(|l| l.id) == Some(layout.id),
        }
    }

    pub fn list_workspace_layouts(&self) -> Result<Vec<LayoutView>, String> {
        self.read_gate("workspace layouts")?;
        Ok(self
            .layouts
            .list()
            .into_iter()
            .map(|l| self.layout_view(l))
            .collect())
    }

    pub fn export_workspace_layouts(&self) -> Result<String, String> {
        self.read_gate("workspace layouts")?;
        Ok(self.layouts.export_text())
    }

    pub fn diff_workspace_layouts(
        &self,
        a_name: &str,
        b_name: &str,
    ) -> Result<crate::workspace_layouts::LayoutDiff, String> {
        self.read_gate("workspace layouts")?;
        let a = self
            .layouts
            .get_by_name(a_name)
            .ok_or_else(|| format!("no layout named {a_name:?}"))?;
        let b = self
            .layouts
            .get_by_name(b_name)
            .ok_or_else(|| format!("no layout named {b_name:?}"))?;
        Ok(crate::workspace_layouts::diff_layouts(a, b))
    }

    pub fn save_workspace_layout(
        &mut self,
        name: &str,
        description: &str,
        placements: Vec<Placement>,
        confirmed: bool,
        now: i64,
    ) -> Result<u64, String> {
        self.gate("save_workspace_layout", confirmed, now)?;
        match self.layouts.create(name, description, placements, now) {
            Ok(id) => {
                self.log(
                    now,
                    "save_workspace_layout",
                    format!("saved layout {name:?} as {id}"),
                    true,
                    "delete the layout to undo",
                );
                Ok(id)
            }
            Err(e) => {
                self.log(
                    now,
                    "save_workspace_layout",
                    e.clone(),
                    false,
                    "no state changed",
                );
                Err(e)
            }
        }
    }

    pub fn rename_workspace_layout(
        &mut self,
        name: &str,
        new_name: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("rename_workspace_layout", confirmed, now)?;
        let id = self.layout_id(name, "rename_workspace_layout", now)?;
        self.layouts.rename(id, new_name, now).inspect(|_| {
            self.log(
                now,
                "rename_workspace_layout",
                format!("renamed {name:?} to {new_name:?}"),
                true,
                "rename it back to undo",
            );
        })
    }

    pub fn duplicate_workspace_layout(
        &mut self,
        name: &str,
        new_name: Option<&str>,
        confirmed: bool,
        now: i64,
    ) -> Result<u64, String> {
        self.gate("duplicate_workspace_layout", confirmed, now)?;
        let id = self.layout_id(name, "duplicate_workspace_layout", now)?;
        match self.layouts.duplicate(id, new_name, now) {
            Ok(new_id) => {
                self.log(
                    now,
                    "duplicate_workspace_layout",
                    format!("duplicated {name:?} as {new_id}"),
                    true,
                    "delete the copy to undo",
                );
                Ok(new_id)
            }
            Err(e) => {
                self.log(
                    now,
                    "duplicate_workspace_layout",
                    e.clone(),
                    false,
                    "no state changed",
                );
                Err(e)
            }
        }
    }

    pub fn delete_workspace_layout(
        &mut self,
        name: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("delete_workspace_layout", confirmed, now)?;
        let id = self.layout_id(name, "delete_workspace_layout", now)?;
        match self.layouts.delete(id) {
            Ok(_) => {
                self.log(
                    now,
                    "delete_workspace_layout",
                    format!("deleted layout {name:?}"),
                    true,
                    "layout cannot be restored unless exported earlier",
                );
                Ok(())
            }
            Err(e) => {
                self.log(
                    now,
                    "delete_workspace_layout",
                    e.clone(),
                    false,
                    "no state changed",
                );
                Err(e)
            }
        }
    }

    /// Bind (`Some("Ctrl+Alt+1")`) or clear (`None`) a hotkey.
    pub fn set_workspace_layout_hotkey(
        &mut self,
        name: &str,
        hotkey: Option<&str>,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("set_workspace_layout_hotkey", confirmed, now)?;
        let id = self.layout_id(name, "set_workspace_layout_hotkey", now)?;
        let parsed = match hotkey {
            Some(h) => match Hotkey::parse(h) {
                Ok(h) => Some(h),
                Err(e) => {
                    self.log(
                        now,
                        "set_workspace_layout_hotkey",
                        e.clone(),
                        false,
                        "no state changed",
                    );
                    return Err(e);
                }
            },
            None => None,
        };
        match self.layouts.set_hotkey(id, parsed, now) {
            Ok(()) => {
                self.log(
                    now,
                    "set_workspace_layout_hotkey",
                    format!("layout {name:?} hotkey set to {hotkey:?}"),
                    true,
                    "clear or rebind the hotkey to undo",
                );
                Ok(())
            }
            Err(e) => {
                self.log(
                    now,
                    "set_workspace_layout_hotkey",
                    e.clone(),
                    false,
                    "no state changed",
                );
                Err(e)
            }
        }
    }

    pub fn import_workspace_layouts(
        &mut self,
        text: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<String, String> {
        self.gate("import_workspace_layouts", confirmed, now)?;
        match self.layouts.import_text(text, ImportOptions::default()) {
            Ok(report) => {
                let summary = report.summary();
                self.log(
                    now,
                    "import_workspace_layouts",
                    summary.clone(),
                    true,
                    "delete the imported layouts to undo",
                );
                Ok(summary)
            }
            Err(e) => {
                self.log(
                    now,
                    "import_workspace_layouts",
                    e.clone(),
                    false,
                    "no state changed",
                );
                Err(e)
            }
        }
    }

    /// Plan a restore; the HOST executes the steps (moves,
    /// launches) and calls `mark_restored` on success. The
    /// facade itself moves/launches nothing. Control +
    /// confirmation because the plan is one step from
    /// rearranging the user's desktop.
    pub fn plan_workspace_layout_restore(
        &mut self,
        name: &str,
        current: &[CurrentWindow],
        monitors: &[MonitorProfile],
        installed_apps: &std::collections::BTreeSet<String>,
        options: RestoreOptions,
        confirmed: bool,
        now: i64,
    ) -> Result<RestorePlan, String> {
        self.gate("plan_workspace_layout_restore", confirmed, now)?;
        let layout = match self.layouts.get_by_name(name) {
            Some(l) => l.clone(),
            None => {
                let e = format!("no layout named {name:?}");
                self.log(
                    now,
                    "plan_workspace_layout_restore",
                    e.clone(),
                    false,
                    "no state changed",
                );
                return Err(e);
            }
        };
        let plan = plan_restore(&layout, current, monitors, installed_apps, options);
        self.log(
            now,
            "plan_workspace_layout_restore",
            plan.summary(),
            true,
            "host has not executed the plan yet",
        );
        Ok(plan)
    }

    // ----- session restore (Leap-13) -----

    /// Health of a caller-supplied saved-session snapshot.
    /// Read-only; returns counts/notes, never window titles.
    pub fn assess_session_health(
        &self,
        session: &SavedSession,
        policy: &SessionRestorePolicy,
        now: i64,
    ) -> Result<SessionHealth, String> {
        self.read_gate("session health")?;
        Ok(assess_session_health(session, policy, now))
    }

    /// Plan restoring the previous login session; the HOST
    /// executes the waves (launches/placements) and reports
    /// outcomes. The facade launches/moves nothing. Control
    /// + confirmation because the plan is one step from
    /// relaunching the user's whole desktop. Audit detail is
    /// the plan summary only (no titles).
    pub fn plan_session_restore(
        &mut self,
        session: &SavedSession,
        env: &RestoreEnvironment,
        policy: &SessionRestorePolicy,
        confirmed: bool,
        now: i64,
    ) -> Result<SessionRestorePlan, String> {
        self.gate("plan_session_restore", confirmed, now)?;
        let plan = plan_session_restore(session, env, policy);
        self.log(
            now,
            "plan_session_restore",
            plan.summary(),
            true,
            "host has not executed the plan yet",
        );
        Ok(plan)
    }

    // ----- notification digest (Leap-14) -----

    /// Digest plan over the center's current items. Read-only:
    /// composes/holds nothing in the store, marks nothing
    /// read, arms no timer; the host presents a due digest
    /// and arms one timer for `next_release_in_secs`. The
    /// plan carries ids/apps/truncated titles only, never
    /// bodies.
    pub fn plan_notification_digest(
        &self,
        policy: &DigestPolicy,
        clock: &DigestClock,
    ) -> Result<DigestPlan, String> {
        self.read_gate("notification digest")?;
        Ok(plan_notification_digest(
            self.notifications.items(),
            policy,
            clock,
        ))
    }

    /// Validate a digest policy/clock pair. Read-only.
    pub fn validate_digest_policy(
        &self,
        policy: &DigestPolicy,
        clock: &DigestClock,
    ) -> Result<Vec<String>, String> {
        self.read_gate("notification digest")?;
        Ok(validate_digest_policy(policy, clock))
    }

    // ----- settings bundle migration (Leap-11) -----

    /// Export a v2 bundle. `pages` empty = all pages. Sensitive
    /// keys are excluded by the exporter and never returned.
    pub fn export_settings_bundle(
        &self,
        pages: &[&str],
        include_profiles: bool,
        now: i64,
    ) -> Result<String, String> {
        self.read_gate("settings bundle")?;
        self.bundle_gate()?;
        let selected = if pages.is_empty() {
            None
        } else {
            let mut set = std::collections::BTreeSet::new();
            for id in pages {
                set.insert(
                    crate::settings_migration::SettingsPage::from_id(id)
                        .ok_or_else(|| format!("unknown settings page {id:?}"))?,
                );
            }
            Some(set)
        };
        let options = crate::settings_migration::ExportOptions {
            pages: selected,
            include_profiles,
            created_unix: now,
            source: "agent".into(),
            ..crate::settings_migration::ExportOptions::default()
        };
        Ok(crate::settings_migration::export_bundle(
            &self.settings_config,
            Some(&self.settings_profiles),
            &options,
        )?
        .text)
    }

    /// Dry-run import plan; mutates nothing. The plan carries
    /// old/new values for non-sensitive keys only (sensitive
    /// entries are refused at parse time).
    pub fn plan_settings_import(
        &self,
        text: &str,
        policy: &str,
        allow_deletions: bool,
    ) -> Result<crate::settings_migration::MigrationPlan, String> {
        self.read_gate("settings bundle")?;
        self.bundle_gate()?;
        let policy = crate::settings_migration::MergePolicy::from_id(policy)
            .ok_or_else(|| format!("unknown merge policy {policy:?}"))?;
        let parsed = crate::settings_migration::parse_bundle(text)?;
        let mut options = crate::settings_migration::PlanOptions::new(policy);
        options.allow_deletions = allow_deletions;
        Ok(crate::settings_migration::plan_import(
            &self.settings_config,
            &parsed,
            &options,
        ))
    }

    /// Name the follow-through a confirmed apply of `plan`
    /// (from [`Self::plan_settings_import`] against the current
    /// document) would run, without mutating anything: applet
    /// resync modules for set keys, applet clear modules for
    /// deletions, and core system-batch steps, computed with
    /// the same planners the apply itself uses so the preview
    /// cannot drift from the run. A blocked plan (apply
    /// refuses) and a host-disabled resync (apply stores only)
    /// name no steps; `resync_enabled` distinguishes the two
    /// from a plan that genuinely needs no follow-through.
    /// Planning the system batch reads the live settings
    /// snapshot (like `settings.plan_import`); it executes
    /// nothing and writes nothing.
    pub fn plan_settings_import_follow_through(
        &self,
        plan: &crate::settings_migration::MigrationPlan,
    ) -> SettingsImportFollowThroughPlan {
        let mut out = SettingsImportFollowThroughPlan {
            resync_enabled: self.settings_import_resync,
            ..SettingsImportFollowThroughPlan::default()
        };
        if !self.settings_import_resync || plan.blocked {
            return out;
        }
        use crate::settings_migration::ActionKind;
        let set_keys: Vec<String> = plan
            .actions
            .iter()
            .filter(|a| a.kind == ActionKind::Set)
            .map(|a| a.key.clone())
            .collect();
        let deleted_keys: Vec<String> = plan
            .actions
            .iter()
            .filter(|a| a.kind == ActionKind::Delete)
            .map(|a| a.key.clone())
            .collect();
        if set_keys.is_empty() && deleted_keys.is_empty() {
            return out;
        }
        // The merged document the apply would store; a plan
        // that no longer applies cleanly (stale against the
        // current document) names nothing rather than steps
        // computed from a document nobody will store.
        let Ok((merged, _)) =
            crate::settings_migration::apply_plan(&self.settings_config, plan, 0, "plan")
        else {
            return out;
        };
        out.applet_resync_modules =
            crate::settings_bundle::import_applet_resync_plan(&merged, &set_keys)
                .into_iter()
                .map(|p| p.module)
                .collect();
        out.applet_clear_modules = Self::deleted_applet_modules(&deleted_keys)
            .into_keys()
            .collect();
        let changed: Vec<String> = set_keys
            .iter()
            .chain(deleted_keys.iter())
            .cloned()
            .collect();
        let batch_needed = changed.iter().any(|key| {
            crate::settings_apply_engine::row_id_for_config_key(key).is_some()
                || crate::settings_apply_engine::host_module_for_config_key(key).is_some()
        });
        if batch_needed {
            let snap = crate::settings::snapshot();
            out.system_batch_plan = crate::settings_bundle::import_system_batch_plan(
                &snap,
                &self.settings_config,
                &merged,
                &changed,
            );
        }
        out
    }

    /// Apply a bundle import. Control + confirmation; the
    /// rollback snapshot is kept for `rollback_settings_import`.
    /// After the merged document is stored, the same apply
    /// follow-through as the CLI import and agent
    /// `settings.import` runs (unless the host disabled
    /// `settings_import_resync`): deleted applet keys are
    /// cleared from their backends, set applet keys resync
    /// backend state + host executors, and the core system
    /// batch runs for core/host-surface keys. A refused
    /// resync (corrupt backend state, preserved fail-closed)
    /// or a non-applied system step does not undo the stored
    /// import; the returned summary names it stored but not
    /// applied instead of claiming plain success, and the
    /// audit entry is marked not-ok. Audit records counts
    /// only, never values. This entry point does not persist:
    /// hosts with a settings file must use
    /// [`Self::apply_settings_import_persisting`] so the
    /// document is saved BEFORE any backend/host follow-through
    /// runs. Persisting afterwards would leave a failed save
    /// with applied-but-unstored values and no undo handle.
    pub fn apply_settings_import(
        &mut self,
        text: &str,
        policy: &str,
        allow_deletions: bool,
        confirmed: bool,
        now: i64,
    ) -> Result<String, String> {
        self.apply_settings_import_persisting(
            text,
            policy,
            allow_deletions,
            confirmed,
            now,
            &mut |_| Ok(()),
        )
    }

    /// [`Self::apply_settings_import`] with host persistence
    /// ordered before the follow-through, mirroring the CLI
    /// import and agent `settings.import` (write the merged
    /// document, then resync). `persist` receives the merged
    /// document; if it fails, nothing is stored in memory, no
    /// rollback snapshot is installed, and no applet/host
    /// follow-through runs — the error says so and the audit
    /// entry is not-ok. Only after `persist` succeeds is the
    /// document stored, the snapshot kept, and the resync /
    /// system batch run (whose own refusals are then honestly
    /// stored-but-not-applied, recoverable by rollback).
    pub fn apply_settings_import_persisting(
        &mut self,
        text: &str,
        policy: &str,
        allow_deletions: bool,
        confirmed: bool,
        now: i64,
        persist: &mut dyn FnMut(&foundation::Config) -> Result<(), String>,
    ) -> Result<String, String> {
        let roots = self
            .policy_roots
            .clone()
            .unwrap_or_else(crate::settings_applet_backends::default_roots);
        let runner = crate::settings_backends::SystemRunner {
            timeout: std::time::Duration::from_secs(20),
        };
        let (summary, batch) = self.apply_settings_import_with(
            text,
            policy,
            allow_deletions,
            confirmed,
            now,
            &roots,
            &runner,
            None,
            crate::settings_personalization::OsKind::current(),
            persist,
        )?;
        Self::journal_import_batch(batch.as_ref(), now);
        Ok(summary)
    }

    /// [`Self::apply_settings_import`] against explicit
    /// backend roots, host runner, snapshot and OS (tests
    /// inject all four so no real state or host tool is
    /// touched). `snap: None` reads the live snapshot, and
    /// only when a changed key actually plans a system step.
    /// Returns the summary plus the system batch report, if
    /// one ran, for the caller's apply journal.
    #[allow(clippy::too_many_arguments)]
    fn apply_settings_import_with(
        &mut self,
        text: &str,
        policy: &str,
        allow_deletions: bool,
        confirmed: bool,
        now: i64,
        roots: &crate::settings_applet_backends::BackendRoots,
        runner: &dyn crate::settings_backends::CommandRunner,
        snap: Option<&crate::settings::Snapshot>,
        os: crate::settings_personalization::OsKind,
        persist: &mut dyn FnMut(&foundation::Config) -> Result<(), String>,
    ) -> Result<(String, Option<crate::settings_apply_engine::BatchReport>), String> {
        self.gate("apply_settings_import", confirmed, now)?;
        if let Err(e) = self.bundle_gate() {
            self.log(
                now,
                "apply_settings_import",
                e.clone(),
                false,
                "no state changed",
            );
            return Err(e);
        }
        let plan = match self.plan_settings_import(text, policy, allow_deletions) {
            Ok(plan) => plan,
            Err(e) => {
                self.log(
                    now,
                    "apply_settings_import",
                    e.clone(),
                    false,
                    "no state changed",
                );
                return Err(e);
            }
        };
        let current = self.settings_config.clone();
        match crate::settings_migration::apply_plan(&current, &plan, now, "agent import") {
            Ok((config, snapshot)) => {
                use crate::settings_migration::ActionKind;
                let set_keys: Vec<String> = plan
                    .actions
                    .iter()
                    .filter(|a| a.kind == ActionKind::Set)
                    .map(|a| a.key.clone())
                    .collect();
                let deleted_keys: Vec<String> = plan
                    .actions
                    .iter()
                    .filter(|a| a.kind == ActionKind::Delete)
                    .map(|a| a.key.clone())
                    .collect();
                // Persist BEFORE storing/resyncing: a failed
                // save must leave document, backends and host
                // exactly as they were, never applied-but-
                // unstored. Audit detail stays generic (the
                // host error may carry a path); the returned
                // error carries it for the caller.
                if let Err(e) = persist(&config) {
                    self.log(
                        now,
                        "apply_settings_import",
                        "persist failed; no state changed, no follow-through ran".into(),
                        false,
                        "no state changed",
                    );
                    return Err(format!(
                        "settings import not persisted: {e}; no state changed                          and no applet/host follow-through ran"
                    ));
                }
                self.settings_config = config;
                self.settings_rollback = Some(snapshot);
                let follow = self.import_follow_through(
                    roots,
                    runner,
                    snap,
                    os,
                    &current,
                    &set_keys,
                    &deleted_keys,
                );
                let summary = format!("{}{}", plan.summary(), follow.suffix);
                self.log(
                    now,
                    "apply_settings_import",
                    format!("{}; {}", plan.summary(), follow.audit),
                    follow.fully_applied,
                    "rollback_settings_import restores the prior values",
                );
                Ok((summary, follow.batch))
            }
            Err(e) => {
                self.log(
                    now,
                    "apply_settings_import",
                    e.clone(),
                    false,
                    "no state changed",
                );
                Err(e)
            }
        }
    }

    /// Roll back the last applied import, with the same
    /// applet/host follow-through as the import itself:
    /// restored values resync, keys the import added are
    /// cleared from their backends, and non-applied steps
    /// are reported stored but not applied, never as a
    /// plain successful rollback. Does not persist; hosts
    /// with a settings file must use
    /// [`Self::rollback_settings_import_persisting`].
    pub fn rollback_settings_import(
        &mut self,
        confirmed: bool,
        now: i64,
    ) -> Result<String, String> {
        self.rollback_settings_import_persisting(confirmed, now, &mut |_| Ok(()))
    }

    /// [`Self::rollback_settings_import`] with host
    /// persistence ordered before the follow-through, as in
    /// [`Self::apply_settings_import_persisting`]: `persist`
    /// receives the restored document first. If it fails, the
    /// rollback snapshot is kept for retry, the document stays
    /// imported, and no backend/host resync runs — never
    /// restored-but-unstored values with the snapshot consumed.
    /// Hosts with a settings file must use this entry point.
    pub fn rollback_settings_import_persisting(
        &mut self,
        confirmed: bool,
        now: i64,
        persist: &mut dyn FnMut(&foundation::Config) -> Result<(), String>,
    ) -> Result<String, String> {
        let roots = self
            .policy_roots
            .clone()
            .unwrap_or_else(crate::settings_applet_backends::default_roots);
        let runner = crate::settings_backends::SystemRunner {
            timeout: std::time::Duration::from_secs(20),
        };
        let (summary, batch) = self.rollback_settings_import_with(
            confirmed,
            now,
            &roots,
            &runner,
            None,
            crate::settings_personalization::OsKind::current(),
            persist,
        )?;
        Self::journal_import_batch(batch.as_ref(), now);
        Ok(summary)
    }

    /// [`Self::rollback_settings_import`] with injected
    /// roots/runner/snapshot/OS, as in
    /// [`Self::apply_settings_import_with`].
    fn rollback_settings_import_with(
        &mut self,
        confirmed: bool,
        now: i64,
        roots: &crate::settings_applet_backends::BackendRoots,
        runner: &dyn crate::settings_backends::CommandRunner,
        snap: Option<&crate::settings::Snapshot>,
        os: crate::settings_personalization::OsKind,
        persist: &mut dyn FnMut(&foundation::Config) -> Result<(), String>,
    ) -> Result<(String, Option<crate::settings_apply_engine::BatchReport>), String> {
        self.gate("rollback_settings_import", confirmed, now)?;
        if let Err(e) = self.bundle_gate() {
            self.log(
                now,
                "rollback_settings_import",
                e.clone(),
                false,
                "no state changed",
            );
            return Err(e);
        }
        let Some(snapshot) = self.settings_rollback.take() else {
            let e = "no settings import to roll back".to_string();
            self.log(
                now,
                "rollback_settings_import",
                e.clone(),
                false,
                "no state changed",
            );
            return Err(e);
        };
        let current = self.settings_config.clone();
        match crate::settings_migration::rollback(&current, &snapshot) {
            Ok(config) => {
                // Keys restored to a prior value are sets;
                // keys the import added (prior absent) are
                // deletions the backends must clear.
                let set_keys: Vec<String> = snapshot
                    .prior
                    .iter()
                    .filter(|(_, prior)| prior.is_some())
                    .map(|(key, _)| key.clone())
                    .collect();
                let deleted_keys: Vec<String> = snapshot
                    .prior
                    .iter()
                    .filter(|(_, prior)| prior.is_none())
                    .map(|(key, _)| key.clone())
                    .collect();
                // Persist the restored document BEFORE
                // storing/resyncing; on failure keep the
                // snapshot so the rollback can be retried and
                // leave document/backends/host imported.
                if let Err(e) = persist(&config) {
                    self.settings_rollback = Some(snapshot);
                    self.log(
                        now,
                        "rollback_settings_import",
                        "persist failed; no state changed, no follow-through ran".into(),
                        false,
                        "retry rollback_settings_import",
                    );
                    return Err(format!(
                        "settings rollback not persisted: {e}; no state changed,                          no applet/host follow-through ran, and the rollback                          snapshot is kept for retry"
                    ));
                }
                self.settings_config = config;
                let follow = self.import_follow_through(
                    roots,
                    runner,
                    snap,
                    os,
                    &current,
                    &set_keys,
                    &deleted_keys,
                );
                let summary = format!("{}{}", snapshot.summary(), follow.suffix);
                self.log(
                    now,
                    "rollback_settings_import",
                    format!("{}; {}", snapshot.summary(), follow.audit),
                    follow.fully_applied,
                    "import again to redo",
                );
                Ok((summary, follow.batch))
            }
            Err(e) => {
                self.settings_rollback = Some(snapshot);
                self.log(
                    now,
                    "rollback_settings_import",
                    e.clone(),
                    false,
                    "no state changed",
                );
                Err(e)
            }
        }
    }

    /// Record a system batch that actually ran in the apply
    /// journal, like the CLI import and agent
    /// `settings.import`. Best-effort: the summary already
    /// reported the outcome either way.
    fn journal_import_batch(batch: Option<&crate::settings_apply_engine::BatchReport>, now: i64) {
        if let Some(report) = batch {
            if !report.steps.is_empty() {
                let _ = crate::settings_apply_engine::ApplyJournal::record_and_save(
                    &crate::settings_apply_engine::journal_path(&crate::data_dir()),
                    report,
                    now,
                );
            }
        }
    }

    /// The apply follow-through shared by import and
    /// rollback, against the just-stored `self.settings_config`
    /// (the merged/restored document) and the pre-change
    /// `current`. Mirrors the CLI/agent import order: clear
    /// deleted applet keys, resync set applet keys (backend
    /// state, external consumers, host executors; corrupt
    /// state refused fail-closed inside the sync), then the
    /// core system batch best-effort. Nothing here rolls the
    /// stored document back — a failure is reported in the
    /// suffix/audit as stored but not applied.
    #[allow(clippy::too_many_arguments)]
    fn import_follow_through(
        &self,
        roots: &crate::settings_applet_backends::BackendRoots,
        runner: &dyn crate::settings_backends::CommandRunner,
        snap: Option<&crate::settings::Snapshot>,
        os: crate::settings_personalization::OsKind,
        current: &foundation::Config,
        set_keys: &[String],
        deleted_keys: &[String],
    ) -> ImportFollowThrough {
        if set_keys.is_empty() && deleted_keys.is_empty() {
            return ImportFollowThrough {
                suffix: String::new(),
                audit: "no keys changed; nothing to resync".into(),
                fully_applied: true,
                batch: None,
            };
        }
        if !self.settings_import_resync {
            return ImportFollowThrough {
                suffix: "; stored in the settings document only — applet backends \
                         and host surfaces not resynced (disabled by host); values \
                         apply on restart or when the host applies them"
                    .into(),
                audit: "resync disabled by host (stored only)".into(),
                fully_applied: false,
                batch: None,
            };
        }
        let merged = &self.settings_config;
        let mut outcomes = Self::clear_deleted_applets(roots, deleted_keys, runner, os);
        outcomes.extend(crate::settings_bundle::resync_imported_applets_with(
            roots, merged, set_keys, runner, os,
        ));
        let mut parts: Vec<String> = Vec::new();
        let mut audit_parts: Vec<String> = Vec::new();
        let mut fully_applied = outcomes.iter().all(|o| o.ok);
        if !outcomes.is_empty() {
            let failed = outcomes.iter().filter(|o| !o.ok).count();
            parts.push(format!(
                "applet resync: {}",
                outcomes
                    .iter()
                    .map(|o| o.note.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            ));
            audit_parts.push(format!(
                "applet resync {} module(s), {failed} failed",
                outcomes.len()
            ));
        }
        // Core system batch: only when a changed key can plan
        // a step (core backend-plan row or host surface), so
        // stored-preference imports neither probe the live
        // snapshot nor claim a batch that never ran.
        let changed: Vec<String> = set_keys
            .iter()
            .chain(deleted_keys.iter())
            .cloned()
            .collect();
        let batch_needed = changed.iter().any(|key| {
            crate::settings_apply_engine::row_id_for_config_key(key).is_some()
                || crate::settings_apply_engine::host_module_for_config_key(key).is_some()
        });
        let mut batch = None;
        if batch_needed {
            let live_snap;
            let snap = match snap {
                Some(snap) => snap,
                None => {
                    live_snap = crate::settings::snapshot();
                    &live_snap
                }
            };
            let plan =
                crate::settings_bundle::import_system_batch_plan(snap, current, merged, &changed);
            match crate::settings_bundle::run_import_system_batch_with(
                runner, snap, current, merged, &changed,
            ) {
                Ok(report) if !report.steps.is_empty() => {
                    let not_applied = report.steps.iter().filter(|s| !s.outcome.applied()).count();
                    fully_applied &= report.all_applied();
                    parts.push(format!(
                        "system batch: {} ({})",
                        report.summary(),
                        report
                            .steps
                            .iter()
                            .map(|s| format!("{}: {}", s.id, s.outcome.label()))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                    audit_parts.push(format!(
                        "system batch {} step(s), {not_applied} not applied",
                        report.steps.len()
                    ));
                    batch = Some(report);
                }
                Ok(_) => {}
                Err(e) => {
                    fully_applied = false;
                    parts.push(format!(
                        "system batch refused: {e}; planned step(s) stored but \
                         not applied: {}",
                        plan.iter().map(|s| s.id).collect::<Vec<_>>().join(", ")
                    ));
                    audit_parts.push(format!(
                        "system batch refused; {} planned step(s) not applied",
                        plan.len()
                    ));
                }
            }
        }
        ImportFollowThrough {
            suffix: parts
                .iter()
                .map(|part| format!("; {part}"))
                .collect::<String>(),
            audit: if audit_parts.is_empty() {
                "no applet or system follow-through needed".into()
            } else {
                audit_parts.join("; ")
            },
            fully_applied,
            batch,
        }
    }

    /// Clear deleted `ext.*` applet keys from their backends
    /// (revert to model defaults + host executor), mirroring
    /// reset/clear resync: the set-key resync overlays on
    /// existing state and would leave a deleted key's line
    /// serving the old value. Corrupt state refuses
    /// fail-closed and is reported, never overwritten.
    /// Non-backend modules plan nothing here — host pages are
    /// the system batch's surface, the rest serve no backend.
    /// Deleted `ext.*` keys grouped by applet backend module
    /// (native key names), the one grouping both the clear
    /// follow-through and the dry-run plan naming use, so the
    /// preview cannot name modules the run would not clear
    /// (or miss ones it would). Sensitive keys and modules
    /// without a backend plan nothing.
    fn deleted_applet_modules(
        deleted_keys: &[String],
    ) -> std::collections::BTreeMap<String, Vec<String>> {
        let mut by_module: std::collections::BTreeMap<String, Vec<String>> =
            std::collections::BTreeMap::new();
        for key in deleted_keys {
            let Some(rest) = key.strip_prefix("ext.") else {
                continue;
            };
            let Some((module, native)) = rest.split_once('.') else {
                continue;
            };
            if native.is_empty()
                || !crate::settings_applet_backends::has_backend(module)
                || crate::settings_bundle::is_sensitive_key(key)
            {
                continue;
            }
            by_module
                .entry(module.to_string())
                .or_default()
                .push(native.to_string());
        }
        by_module
    }

    fn clear_deleted_applets(
        roots: &crate::settings_applet_backends::BackendRoots,
        deleted_keys: &[String],
        runner: &dyn crate::settings_backends::CommandRunner,
        os: crate::settings_personalization::OsKind,
    ) -> Vec<crate::settings_bundle::ImportResyncOutcome> {
        Self::deleted_applet_modules(deleted_keys)
            .into_iter()
            .map(|(module, keys)| {
                match crate::settings_applet_backends::clear_module_keys(roots, &module, &keys) {
                    Ok(report) => {
                        let mut note = format!("{module}: {}", report.suffix());
                        if let Some(out) = crate::settings_applet_backends::applet_host_outcome(
                            roots, &module, runner, os,
                        ) {
                            note.push_str(&format!("; host: {}", out.message));
                        }
                        crate::settings_bundle::ImportResyncOutcome {
                            module,
                            ok: true,
                            note,
                        }
                    }
                    Err(e) => crate::settings_bundle::ImportResyncOutcome {
                        module: module.clone(),
                        ok: false,
                        note: format!(
                            "{module}: backend resync failed: {e}; deleted values are \
                             removed from settings but the applet backend still \
                             serves them"
                        ),
                    },
                }
            })
            .collect()
    }

    pub fn plan_profile_migration(
        &self,
        text: &str,
        policy: &str,
    ) -> Result<crate::settings_migration::ProfileMigrationPlan, String> {
        self.read_gate("settings profiles")?;
        self.bundle_gate()?;
        let policy = crate::settings_migration::ProfileConflictPolicy::from_id(policy)
            .ok_or_else(|| format!("unknown profile conflict policy {policy:?}"))?;
        let parsed = crate::settings_migration::parse_bundle(text)?;
        Ok(crate::settings_migration::plan_profile_migration(
            &self.settings_profiles,
            &parsed,
            policy,
        ))
    }

    pub fn apply_profile_migration(
        &mut self,
        text: &str,
        policy: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<String, String> {
        self.gate("apply_profile_migration", confirmed, now)?;
        if let Err(e) = self.bundle_gate() {
            self.log(
                now,
                "apply_profile_migration",
                e.clone(),
                false,
                "no state changed",
            );
            return Err(e);
        }
        let parsed = match crate::settings_migration::parse_bundle(text) {
            Ok(parsed) => parsed,
            Err(e) => {
                self.log(
                    now,
                    "apply_profile_migration",
                    e.clone(),
                    false,
                    "no state changed",
                );
                return Err(e);
            }
        };
        let plan = match self.plan_profile_migration(text, policy) {
            Ok(plan) => plan,
            Err(e) => {
                self.log(
                    now,
                    "apply_profile_migration",
                    e.clone(),
                    false,
                    "no state changed",
                );
                return Err(e);
            }
        };
        match crate::settings_migration::apply_profile_migration(
            &mut self.settings_profiles,
            &parsed,
            &plan,
            now,
        ) {
            Ok(outcomes) => {
                let summary = outcomes.join("; ");
                self.log(
                    now,
                    "apply_profile_migration",
                    summary.clone(),
                    true,
                    "delete imported profiles to undo",
                );
                Ok(summary)
            }
            Err(e) => {
                self.log(
                    now,
                    "apply_profile_migration",
                    e.clone(),
                    false,
                    "no state changed",
                );
                Err(e)
            }
        }
    }

    fn layout_id(&mut self, name: &str, action: &str, now: i64) -> Result<u64, String> {
        match self.layouts.get_by_name(name) {
            Some(l) => Ok(l.id),
            None => {
                let e = format!("no layout named {name:?}");
                self.log(now, action, e.clone(), false, "no state changed");
                Err(e)
            }
        }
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

    // ----- privacy & app permissions (Leap-9) -----
    //
    // Reads expose grant state and recent-access summaries
    // (app ids, kinds, outcomes, times — never paths or
    // content). Recent-access reads are audited: usage history
    // is sensitive even without content. Control verbs can
    // only tighten: revoke a grant, or set a default policy
    // to ask/deny. There is deliberately no verb to grant an
    // app permission or turn a global switch on — granting is
    // a human action in Settings, never an agent action.

    /// Per-kind permission overview (global switch, default
    /// policy, grant counts, last access).
    pub fn privacy_overview(
        &self,
        now: i64,
    ) -> Result<Vec<crate::settings_privacy_security::KindOverview>, String> {
        self.read_gate("privacy settings")?;
        Ok(self.privacy.permission_overview(now))
    }

    /// Standing per-app grants. Scope is a folder-area key,
    /// never a path.
    pub fn list_app_permissions(&self) -> Result<Vec<AppPermissionView>, String> {
        self.read_gate("app permissions")?;
        Ok(self
            .privacy
            .app_grants()
            .iter()
            .map(|g| AppPermissionView {
                app_id: g.app_id.clone(),
                kind: g.kind.key(),
                decision: g.decision.key(),
                scope: g.scope.map(|s| s.key()),
            })
            .collect())
    }

    /// Recent permission-access entries, newest first, capped
    /// at 100. Audited on every call.
    pub fn recent_permission_access(
        &mut self,
        kind_key: Option<&str>,
        limit: usize,
        now: i64,
    ) -> Result<Vec<AccessView>, String> {
        if !self.permissions.can_read {
            self.log(
                now,
                "recent_permission_access",
                "refused: no read permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read recent permission access".into());
        }
        let kind = match kind_key {
            Some(k) => Some(
                crate::settings_privacy_security::PermissionKind::from_key(k)
                    .ok_or_else(|| format!("unknown permission kind {k:?}"))?,
            ),
            None => None,
        };
        let views: Vec<AccessView> = self
            .privacy
            .recent_access(kind, None, limit.clamp(1, 100))
            .iter()
            .map(|e| AccessView {
                at_unix: e.at_unix,
                app_id: e.app_id.clone(),
                kind: e.kind.key(),
                outcome: e.outcome.key(),
                area: e.area.clone(),
            })
            .collect();
        self.log(
            now,
            "recent_permission_access",
            format!("{} recent-access entries read", views.len()),
            true,
            "usage history was disclosed to the agent",
        );
        Ok(views)
    }

    /// Revoke one standing grant (tightening only). Control +
    /// confirmation, audited either way.
    pub fn revoke_app_permission(
        &mut self,
        app_id: &str,
        kind_key: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<bool, String> {
        self.gate("revoke_app_permission", confirmed, now)?;
        let kind = crate::settings_privacy_security::PermissionKind::from_key(kind_key)
            .ok_or_else(|| format!("unknown permission kind {kind_key:?}"))?;
        let removed = self.privacy.revoke_app_permission(app_id, kind);
        let temp_removed = self.privacy.revoke_temporary(app_id, kind);
        self.log(
            now,
            "revoke_app_permission",
            format!(
                "{} {} grant {}",
                app_id,
                kind.key(),
                if removed || temp_removed {
                    "revoked"
                } else {
                    "not present"
                }
            ),
            true,
            "re-grant in Settings > Privacy & security to undo",
        );
        Ok(removed || temp_removed)
    }

    /// Set the default policy for new apps to `ask` or `deny`.
    /// `allow` is refused by the model. Control +
    /// confirmation, audited either way.
    pub fn set_default_permission_policy(
        &mut self,
        kind_key: &str,
        policy_key: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("set_default_permission_policy", confirmed, now)?;
        let kind = crate::settings_privacy_security::PermissionKind::from_key(kind_key)
            .ok_or_else(|| format!("unknown permission kind {kind_key:?}"))?;
        match self.privacy.set_default_policy_key(kind, policy_key) {
            Ok(()) => {
                self.log(
                    now,
                    "set_default_permission_policy",
                    format!("{} default policy set to {}", kind.key(), policy_key),
                    true,
                    "change it back in Settings > Privacy & security",
                );
                Ok(())
            }
            Err(issue) => {
                self.log(
                    now,
                    "set_default_permission_policy",
                    format!("refused: {}", issue.message),
                    false,
                    "no state changed",
                );
                Err(issue.message)
            }
        }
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
    fn session_restore_verbs_are_gated() {
        use crate::session_restore::{MonitorInfo, SavedWindow};
        use crate::workspace_layouts::RelativeGeo;
        let now = 1_700_000_000;
        let mut session = SavedSession::new(now - 60, true);
        session.windows.push(SavedWindow::new(
            "editor",
            0,
            RelativeGeo::new(0, 0, 500, 500),
        ));
        let env = RestoreEnvironment {
            monitors: vec![MonitorInfo::new(
                "DP-1",
                crabby_wm::model::Geo::new(0, 0, 1920, 1080),
                true,
                1000,
            )],
            workspace_count: 4,
            installed_apps: ["editor".to_string()].into_iter().collect(),
            running_apps: Default::default(),
            now,
        };
        let policy = SessionRestorePolicy::default();
        // Read-only default: health readable, plan refused.
        let mut api = demo(AgentPermissions::default());
        assert!(api.assess_session_health(&session, &policy, now).is_ok());
        assert!(api
            .plan_session_restore(&session, &env, &policy, true, now)
            .is_err());
        assert!(api
            .actions()
            .iter()
            .any(|a| a.name == "plan_session_restore" && !a.allowed));
        // Control + confirmation: plan succeeds and audits.
        let mut api = demo(AgentPermissions {
            can_control: true,
            ..AgentPermissions::default()
        });
        assert!(api
            .plan_session_restore(&session, &env, &policy, false, now)
            .is_err());
        let plan = api
            .plan_session_restore(&session, &env, &policy, true, now)
            .unwrap();
        assert_eq!(plan.launches(), 1);
        assert!(api
            .audit()
            .iter()
            .any(|e| e.action == "plan_session_restore" && e.ok));
    }

    #[test]
    fn notification_digest_verbs_are_read_gated_plans() {
        use crate::notification_digest::DigestSchedule;
        use crate::settings_notifications::{Weekday, WEEKDAYS_MASK};
        let now = 1_700_000_000;
        let mut api = demo(AgentPermissions::default());
        api.notifications
            .push("Mail", "Hello", "secret body", Urgency::Normal, now - 60);
        api.notifications
            .push("Bank", "Alert", "secret body", Urgency::Critical, now - 30);
        let policy = DigestPolicy {
            schedules: vec![DigestSchedule::new("morning", 8, 0, WEEKDAYS_MASK)],
            ..DigestPolicy::default()
        };
        let clock = DigestClock {
            now_unix: now,
            weekday: Weekday::Monday,
            minute_of_day: 8 * 60 + 5,
        };
        assert!(api
            .validate_digest_policy(&policy, &clock)
            .unwrap()
            .is_empty());
        let plan = api.plan_notification_digest(&policy, &clock).unwrap();
        assert!(plan.due_now);
        assert_eq!(plan.digest_item_count(), 1);
        assert_eq!(plan.deliver_now.len(), 1, "critical bypasses");
        assert!(!format!("{plan:?}").contains("secret body"));
        assert!(api
            .actions()
            .iter()
            .any(|a| a.name == "plan_notification_digest" && a.allowed));
        // No read permission: refused.
        let denied = demo(AgentPermissions {
            can_read: false,
            ..AgentPermissions::default()
        });
        assert!(denied.plan_notification_digest(&policy, &clock).is_err());
        assert!(denied.validate_digest_policy(&policy, &clock).is_err());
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
    fn privacy_verbs_read_tighten_never_grant() {
        use crate::settings_privacy_security::{Decision, PermissionKind};
        let perms = AgentPermissions {
            can_control: true,
            ..AgentPermissions::default()
        };
        let mut api = demo(perms);
        api.privacy.set_global(PermissionKind::Camera, true);
        api.privacy
            .set_app_permission(
                "org.example.App",
                PermissionKind::Camera,
                Decision::Allow,
                None,
            )
            .unwrap();
        api.privacy
            .request_access("org.example.App", PermissionKind::Camera, None, 300);
        let overview = api.privacy_overview(301).unwrap();
        assert_eq!(overview.len(), 4);
        assert!(overview[0].global_on);
        assert_eq!(overview[0].allowed_apps, 1);
        let grants = api.list_app_permissions().unwrap();
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0].decision, "allow");
        let recent = api
            .recent_permission_access(Some("camera"), 10, 302)
            .unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].outcome, "allowed");
        assert!(api
            .audit()
            .iter()
            .any(|e| e.action == "recent_permission_access" && e.ok));
        assert!(api
            .recent_permission_access(Some("bogus"), 10, 303)
            .is_err());
        // Revoke needs confirmation, then tightens.
        assert!(api
            .revoke_app_permission("org.example.App", "camera", false, 304)
            .is_err());
        assert!(api
            .revoke_app_permission("org.example.App", "camera", true, 305)
            .unwrap());
        assert!(api.list_app_permissions().unwrap().is_empty());
        // Default policy: deny ok, allow refused and audited.
        api.set_default_permission_policy("camera", "deny", true, 306)
            .unwrap();
        assert!(api
            .set_default_permission_policy("camera", "allow", true, 307)
            .is_err());
        assert!(api
            .audit()
            .iter()
            .any(|e| { e.action == "set_default_permission_policy" && !e.ok }));
        // Action catalogue advertises the verbs.
        let names: Vec<&str> = api.actions().iter().map(|a| a.name).collect();
        for name in [
            "privacy_overview",
            "list_app_permissions",
            "recent_permission_access",
            "revoke_app_permission",
            "set_default_permission_policy",
        ] {
            assert!(names.contains(&name), "missing action {name}");
        }
    }

    #[test]
    fn privacy_reads_blocked_without_read_permission() {
        let perms = AgentPermissions {
            can_read: false,
            ..AgentPermissions::default()
        };
        let mut api = demo(perms);
        assert!(api.privacy_overview(1).is_err());
        assert!(api.list_app_permissions().is_err());
        assert!(api.recent_permission_access(None, 5, 2).is_err());
        assert!(api.audit().iter().any(|e| !e.ok));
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
    #[test]
    fn workspace_layout_verbs_gate_and_audit() {
        use crate::workspace_layouts::{Placement, PlacementGeometry, RelativeGeo};
        let placements = vec![Placement::new(
            "code",
            0,
            PlacementGeometry::Relative(RelativeGeo::new(0, 0, 500, 1000)),
        )];
        // Read-only default: list allowed, save refused + audited.
        let mut api = demo(AgentPermissions::default());
        assert!(api.list_workspace_layouts().unwrap().is_empty());
        assert!(api
            .save_workspace_layout("Work", "", placements.clone(), true, 300)
            .is_err());
        assert!(api
            .audit()
            .iter()
            .any(|e| !e.ok && e.action == "save_workspace_layout"));
        // Control without confirmation refused; with it, works.
        let perms = AgentPermissions {
            can_control: true,
            ..AgentPermissions::default()
        };
        let mut api = demo(perms);
        assert!(api
            .save_workspace_layout("Work", "", placements, false, 301)
            .is_err());
        api.save_workspace_layout(
            "Work",
            "",
            vec![Placement::new(
                "code",
                0,
                PlacementGeometry::Relative(RelativeGeo::new(0, 0, 500, 1000)),
            )],
            true,
            302,
        )
        .unwrap();
        api.set_workspace_layout_hotkey("Work", Some("Ctrl+Alt+1"), true, 303)
            .unwrap();
        assert!(api
            .set_workspace_layout_hotkey("Work", Some("Alt+Tab"), true, 304)
            .is_err());
        api.duplicate_workspace_layout("Work", None, true, 305)
            .unwrap();
        let list = api.list_workspace_layouts().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].hotkey.as_deref(), Some("Ctrl+Alt+1"));
        assert!(api
            .diff_workspace_layouts("Work", "Work copy")
            .unwrap()
            .is_empty());
        let exported = api.export_workspace_layouts().unwrap();
        assert!(exported.contains("crabby-workspace-layouts"));
        api.rename_workspace_layout("Work copy", "Focus", true, 306)
            .unwrap();
        api.delete_workspace_layout("Focus", true, 307).unwrap();
        assert_eq!(api.list_workspace_layouts().unwrap().len(), 1);
        // Plan verb needs confirmation, returns host steps.
        assert!(api
            .plan_workspace_layout_restore(
                "Work",
                &[],
                &[],
                &std::collections::BTreeSet::new(),
                crate::workspace_layouts::RestoreOptions::default(),
                false,
                308,
            )
            .is_err());
        let names: Vec<&str> = api.actions().iter().map(|a| a.name).collect();
        for verb in [
            "list_workspace_layouts",
            "save_workspace_layout",
            "plan_workspace_layout_restore",
            "import_workspace_layouts",
        ] {
            assert!(names.contains(&verb), "missing action {verb}");
        }
    }

    fn bundle_ready(api: &mut AgentApi) {
        // Bundle verbs require Privacy > Agent access on in
        // the shared document and no Disabled policy; pin
        // empty policy roots so the test is hermetic.
        api.settings_config
            .set("privacy.agent_access", foundation::ConfigValue::Bool(true));
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!(
            "crabby-agent-bundle-{}-{nanos}",
            std::process::id()
        ));
        api.policy_roots = Some(crate::settings_applet_backends::BackendRoots {
            state_dir: base.join("applets"),
            config_home: base.join("config"),
        });
    }

    #[test]
    fn settings_bundle_verbs_gate_audit_and_rollback() {
        // Agent access off: every bundle verb refuses.
        let mut api = demo(AgentPermissions {
            can_control: true,
            ..AgentPermissions::default()
        });
        bundle_ready(&mut api);
        api.settings_config
            .set("privacy.agent_access", foundation::ConfigValue::Bool(false));
        assert!(api
            .export_settings_bundle(&[], false, 399)
            .unwrap_err()
            .contains("agent access is off"));
        assert!(api
            .apply_settings_import("x", "prefer-incoming", false, true, 399)
            .unwrap_err()
            .contains("agent access is off"));
        assert!(api
            .rollback_settings_import(true, 399)
            .unwrap_err()
            .contains("agent access is off"));
        assert!(api
            .apply_profile_migration("x", "skip-existing", true, 399)
            .unwrap_err()
            .contains("agent access is off"));

        // Read-only: export/plan allowed, apply refused + audited.
        let mut api = demo(AgentPermissions::default());
        bundle_ready(&mut api);
        api.settings_config.set(
            "display.brightness_pct",
            foundation::ConfigValue::Integer(70),
        );
        api.settings_config
            .set("privacy.location", foundation::ConfigValue::Bool(true));
        let exported = api.export_settings_bundle(&[], false, 400).unwrap();
        assert!(!exported.contains("privacy.location"));
        let plan = api
            .plan_settings_import(&exported, "prefer-incoming", false)
            .unwrap();
        assert!(plan.is_noop());
        assert!(api
            .apply_settings_import(&exported, "prefer-incoming", false, true, 401)
            .is_err());
        assert!(api
            .audit()
            .iter()
            .any(|e| !e.ok && e.action == "apply_settings_import"));

        // Control + confirmation: apply changes, rollback restores.
        let perms = AgentPermissions {
            can_control: true,
            ..AgentPermissions::default()
        };
        let mut api = demo(perms);
        bundle_ready(&mut api);
        api.settings_config.set(
            "display.brightness_pct",
            foundation::ConfigValue::Integer(70),
        );
        let mut incoming = foundation::Config::new();
        incoming.set(
            "display.brightness_pct",
            foundation::ConfigValue::Integer(20),
        );
        let bundle = crate::settings_migration::export_bundle(
            &incoming,
            None,
            &crate::settings_migration::ExportOptions::default(),
        )
        .unwrap()
        .text;
        assert!(api
            .apply_settings_import(&bundle, "prefer-incoming", false, false, 402)
            .is_err());
        api.apply_settings_import(&bundle, "prefer-incoming", false, true, 403)
            .unwrap();
        assert_eq!(
            api.settings_config.get("display.brightness_pct"),
            Some(&foundation::ConfigValue::Integer(20))
        );
        api.rollback_settings_import(true, 404).unwrap();
        assert_eq!(
            api.settings_config.get("display.brightness_pct"),
            Some(&foundation::ConfigValue::Integer(70))
        );
        assert!(api.rollback_settings_import(true, 405).is_err());
        let names: Vec<&str> = api.actions().iter().map(|a| a.name).collect();
        for verb in [
            "export_settings_bundle",
            "plan_settings_import",
            "apply_settings_import",
            "rollback_settings_import",
            "plan_profile_migration",
            "apply_profile_migration",
        ] {
            assert!(names.contains(&verb), "missing action {verb}");
        }

        // Disabled agent.access policy refuses even with
        // Privacy > Agent access on.
        let roots = api.policy_roots.clone().unwrap();
        std::fs::create_dir_all(&roots.state_dir).unwrap();
        let mut policy = crate::settings_policy::PolicySettings::default();
        policy
            .set
            .set(
                crate::settings_policy::PolicyScope::Computer,
                "agent.access",
                crate::settings_policy::PolicyState::Disabled,
            )
            .unwrap();
        std::fs::write(
            crate::settings_applet_backends::state_file(&roots, "policy"),
            policy.to_text(),
        )
        .unwrap();
        assert!(api
            .export_settings_bundle(&[], false, 406)
            .unwrap_err()
            .contains("disabled by policy"));
        assert!(api
            .apply_settings_import(&bundle, "prefer-incoming", false, true, 406)
            .unwrap_err()
            .contains("disabled by policy"));
        let _ = std::fs::remove_dir_all(roots.state_dir.parent().unwrap());
    }
    #[test]
    fn settings_import_resyncs_applet_backend_state() {
        // Regression: the facade stored imported ext.* values
        // in the document and reported plain success while the
        // applet backend kept serving pre-import values until
        // restart (the CLI/agent settings.import paths resync;
        // this facade path did not).
        let perms = AgentPermissions {
            can_control: true,
            ..AgentPermissions::default()
        };
        let mut api = demo(perms);
        bundle_ready(&mut api);
        let roots = api.policy_roots.clone().unwrap();
        let mut incoming = foundation::Config::new();
        incoming.set(
            "ext.fonts.fonts.show_hidden",
            foundation::ConfigValue::String("on".into()),
        );
        let bundle = crate::settings_migration::export_bundle(
            &incoming,
            None,
            &crate::settings_migration::ExportOptions::default(),
        )
        .unwrap()
        .text;
        let summary = api
            .apply_settings_import(&bundle, "prefer-incoming", false, true, 500)
            .unwrap();
        let state = std::fs::read_to_string(roots.state_dir.join("fonts.txt"))
            .expect("applet backend state resynced on facade import");
        assert!(state.contains("fonts.show_hidden=true"), "{state}");
        assert!(summary.contains("applet resync"), "{summary}");
        let _ = std::fs::remove_dir_all(roots.state_dir.parent().unwrap());
    }

    fn bundle_of(pairs: &[(&str, foundation::ConfigValue)], tombstones: &[&str]) -> String {
        let mut incoming = foundation::Config::new();
        for (key, value) in pairs {
            incoming.set(key, value.clone());
        }
        let options = crate::settings_migration::ExportOptions {
            tombstones: tombstones.iter().map(|s| s.to_string()).collect(),
            ..crate::settings_migration::ExportOptions::default()
        };
        crate::settings_migration::export_bundle(&incoming, None, &options)
            .unwrap()
            .text
    }

    fn control_api() -> AgentApi {
        let mut api = demo(AgentPermissions {
            can_control: true,
            ..AgentPermissions::default()
        });
        bundle_ready(&mut api);
        api
    }

    #[test]
    fn settings_import_corrupt_backend_refuses_and_runs_no_host_commands() {
        // advanced has a host executor; corrupt backend state
        // must refuse the resync fail-closed (state preserved,
        // zero host commands) and the summary/audit must say
        // stored but not applied, never plain success.
        let mut api = control_api();
        let roots = api.policy_roots.clone().unwrap();
        std::fs::create_dir_all(&roots.state_dir).unwrap();
        let state_file = roots.state_dir.join("advanced.txt");
        std::fs::write(&state_file, "env.show_system=banana\n").unwrap();
        let bundle = bundle_of(
            &[(
                "ext.advanced.env.show_system",
                foundation::ConfigValue::String("on".into()),
            )],
            &[],
        );
        let runner = crate::settings_backends::MockRunner::new();
        let snap = crate::settings::Snapshot::default();
        let (summary, batch) = api
            .apply_settings_import_with(
                &bundle,
                "prefer-incoming",
                false,
                true,
                501,
                &roots,
                &runner,
                Some(&snap),
                crate::settings_personalization::OsKind::Other,
                &mut |_| Ok(()),
            )
            .unwrap();
        assert!(batch.is_none(), "{summary}");
        assert!(summary.contains("resync failed"), "{summary}");
        assert!(
            summary.contains("stored in settings but not applied"),
            "{summary}"
        );
        assert_eq!(
            std::fs::read_to_string(&state_file).unwrap(),
            "env.show_system=banana\n"
        );
        assert!(runner.calls().is_empty(), "{:?}", runner.calls());
        // The value is stored in the document; only the
        // backend application refused.
        assert_eq!(
            api.settings_config.get("ext.advanced.env.show_system"),
            Some(&foundation::ConfigValue::String("on".into()))
        );
        let audit = api.audit().last().unwrap();
        assert_eq!(audit.action, "apply_settings_import");
        assert!(!audit.ok, "{audit:?}");
        let _ = std::fs::remove_dir_all(roots.state_dir.parent().unwrap());
    }

    #[test]
    fn settings_import_runs_host_executor_and_system_batch() {
        // Host-executor applet module: backend state written
        // and the executor leg reported. Core/host-surface
        // key with a corrupt override: system batch reports
        // the step stored-only and runs zero commands.
        let mut api = control_api();
        let roots = api.policy_roots.clone().unwrap();
        let bundle = bundle_of(
            &[(
                "ext.advanced.env.show_system",
                foundation::ConfigValue::String("on".into()),
            )],
            &[],
        );
        let runner = crate::settings_backends::MockRunner::new();
        let snap = crate::settings::Snapshot::default();
        let (summary, _) = api
            .apply_settings_import_with(
                &bundle,
                "prefer-incoming",
                false,
                true,
                502,
                &roots,
                &runner,
                Some(&snap),
                crate::settings_personalization::OsKind::Other,
                &mut |_| Ok(()),
            )
            .unwrap();
        assert!(summary.contains("applet resync: advanced:"), "{summary}");
        assert!(summary.contains("host:"), "{summary}");
        let state = std::fs::read_to_string(roots.state_dir.join("advanced.txt")).unwrap();
        assert!(state.contains("env.show_system=true"), "{state}");

        let bundle = bundle_of(
            &[(
                "ext.gaming.gaming.game_mode.enabled",
                foundation::ConfigValue::String("banana".into()),
            )],
            &[],
        );
        let runner = crate::settings_backends::MockRunner::new();
        let (summary, batch) = api
            .apply_settings_import_with(
                &bundle,
                "prefer-incoming",
                false,
                true,
                503,
                &roots,
                &runner,
                Some(&snap),
                crate::settings_personalization::OsKind::Other,
                &mut |_| Ok(()),
            )
            .unwrap();
        assert!(summary.contains("system batch:"), "{summary}");
        assert!(summary.contains("host.gaming: stored only"), "{summary}");
        assert_eq!(batch.unwrap().steps.len(), 1);
        assert!(runner.calls().is_empty(), "{:?}", runner.calls());
        assert!(!api.audit().last().unwrap().ok);
        let _ = std::fs::remove_dir_all(roots.state_dir.parent().unwrap());
    }

    #[test]
    fn settings_import_deletion_and_rollback_resync_backends() {
        // A tombstone deletion clears the backend line back to
        // its default; rollback of a set import does the same
        // for the added key instead of leaving the backend
        // serving the imported value.
        let mut api = control_api();
        let roots = api.policy_roots.clone().unwrap();
        api.settings_config.set(
            "ext.fonts.fonts.show_hidden",
            foundation::ConfigValue::String("on".into()),
        );
        let bundle = bundle_of(&[], &["ext.fonts.fonts.show_hidden"]);
        let runner = crate::settings_backends::MockRunner::new();
        let snap = crate::settings::Snapshot::default();
        let os = crate::settings_personalization::OsKind::Other;
        let (summary, _) = api
            .apply_settings_import_with(
                &bundle,
                "prefer-incoming",
                true,
                true,
                504,
                &roots,
                &runner,
                Some(&snap),
                os,
                &mut |_| Ok(()),
            )
            .unwrap();
        assert!(summary.contains("applet resync: fonts:"), "{summary}");
        assert!(api
            .settings_config
            .get("ext.fonts.fonts.show_hidden")
            .is_none());
        let state = std::fs::read_to_string(roots.state_dir.join("fonts.txt")).unwrap();
        assert!(!state.contains("fonts.show_hidden=true"), "{state}");

        let bundle = bundle_of(
            &[(
                "ext.fonts.fonts.show_hidden",
                foundation::ConfigValue::String("on".into()),
            )],
            &[],
        );
        api.apply_settings_import_with(
            &bundle,
            "prefer-incoming",
            false,
            true,
            505,
            &roots,
            &runner,
            Some(&snap),
            os,
            &mut |_| Ok(()),
        )
        .unwrap();
        let state = std::fs::read_to_string(roots.state_dir.join("fonts.txt")).unwrap();
        assert!(state.contains("fonts.show_hidden=true"), "{state}");
        let (summary, _) = api
            .rollback_settings_import_with(true, 506, &roots, &runner, Some(&snap), os, &mut |_| {
                Ok(())
            })
            .unwrap();
        assert!(summary.contains("applet resync: fonts:"), "{summary}");
        assert!(api
            .settings_config
            .get("ext.fonts.fonts.show_hidden")
            .is_none());
        let state = std::fs::read_to_string(roots.state_dir.join("fonts.txt")).unwrap();
        assert!(!state.contains("fonts.show_hidden=true"), "{state}");
        let _ = std::fs::remove_dir_all(roots.state_dir.parent().unwrap());
    }

    #[test]
    fn settings_import_resync_disabled_reports_stored_only() {
        // In-process hosts opt out: no backend state is
        // touched and the summary says stored-only instead of
        // claiming the import applied.
        let mut api = control_api();
        api.settings_import_resync = false;
        let roots = api.policy_roots.clone().unwrap();
        let bundle = bundle_of(
            &[(
                "ext.fonts.fonts.show_hidden",
                foundation::ConfigValue::String("on".into()),
            )],
            &[],
        );
        let summary = api
            .apply_settings_import(&bundle, "prefer-incoming", false, true, 507)
            .unwrap();
        assert!(
            summary.contains("stored in the settings document only"),
            "{summary}"
        );
        assert!(!roots.state_dir.join("fonts.txt").exists());
        assert!(!api.audit().last().unwrap().ok);
        let _ = std::fs::remove_dir_all(roots.state_dir.parent().unwrap());
    }

    #[test]
    fn settings_import_persist_failure_applies_nothing() {
        // Regression (persist ordering): the live host used to
        // persist AFTER the facade resynced backends/host, so a
        // persist failure left applied-but-unstored values and
        // no undo token. Persist must run first; on failure
        // nothing is stored in memory, no backend is touched,
        // and no rollback snapshot is installed.
        let mut api = control_api();
        let roots = api.policy_roots.clone().unwrap();
        let bundle = bundle_of(
            &[(
                "ext.fonts.fonts.show_hidden",
                foundation::ConfigValue::String("on".into()),
            )],
            &[],
        );
        let err = api
            .apply_settings_import_persisting(
                &bundle,
                "prefer-incoming",
                false,
                true,
                508,
                &mut |_| Err("disk full".to_string()),
            )
            .unwrap_err();
        assert!(err.contains("not persisted"), "{err}");
        assert!(err.contains("disk full"), "{err}");
        assert!(api
            .settings_config
            .get("ext.fonts.fonts.show_hidden")
            .is_none());
        assert!(api.settings_rollback.is_none());
        assert!(!roots.state_dir.join("fonts.txt").exists());
        let audit = api.audit().last().unwrap();
        assert_eq!(audit.action, "apply_settings_import");
        assert!(!audit.ok, "{audit:?}");

        // Success ordering: the persist callback sees the merged
        // document before the backend state exists; the resync
        // runs only after persist returns Ok.
        let state_file = roots.state_dir.join("fonts.txt");
        let mut backend_at_persist = Some(true);
        let mut persisted_value = None;
        api.apply_settings_import_persisting(
            &bundle,
            "prefer-incoming",
            false,
            true,
            509,
            &mut |config| {
                backend_at_persist = Some(state_file.exists());
                persisted_value = config.get("ext.fonts.fonts.show_hidden").cloned();
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(backend_at_persist, Some(false));
        assert_eq!(
            persisted_value,
            Some(foundation::ConfigValue::String("on".into()))
        );
        let state = std::fs::read_to_string(&state_file).unwrap();
        assert!(state.contains("fonts.show_hidden=true"), "{state}");
        let _ = std::fs::remove_dir_all(roots.state_dir.parent().unwrap());
    }

    #[test]
    fn settings_rollback_persist_failure_keeps_snapshot_for_retry() {
        // Regression: rollback consumed its snapshot and
        // resynced backends before the host persisted, so a
        // persist failure stranded restored-but-unstored values
        // with no way to retry. Persist first; on failure the
        // snapshot, document and backend all stay imported.
        let mut api = control_api();
        let roots = api.policy_roots.clone().unwrap();
        let bundle = bundle_of(
            &[(
                "ext.fonts.fonts.show_hidden",
                foundation::ConfigValue::String("on".into()),
            )],
            &[],
        );
        api.apply_settings_import(&bundle, "prefer-incoming", false, true, 510)
            .unwrap();
        let state_file = roots.state_dir.join("fonts.txt");
        assert!(std::fs::read_to_string(&state_file)
            .unwrap()
            .contains("fonts.show_hidden=true"));

        let err = api
            .rollback_settings_import_persisting(true, 511, &mut |_| {
                Err("read-only filesystem".to_string())
            })
            .unwrap_err();
        assert!(err.contains("not persisted"), "{err}");
        assert_eq!(
            api.settings_config.get("ext.fonts.fonts.show_hidden"),
            Some(&foundation::ConfigValue::String("on".into()))
        );
        assert!(api.settings_rollback.is_some(), "snapshot kept for retry");
        assert!(std::fs::read_to_string(&state_file)
            .unwrap()
            .contains("fonts.show_hidden=true"));
        assert!(!api.audit().last().unwrap().ok);

        // Retry with a working persist: restored document is
        // persisted before the backend is cleared.
        let mut backend_at_persist = String::new();
        let mut persisted_has_key = Some(true);
        api.rollback_settings_import_persisting(true, 512, &mut |config| {
            backend_at_persist = std::fs::read_to_string(&state_file).unwrap_or_default();
            persisted_has_key = Some(config.get("ext.fonts.fonts.show_hidden").is_some());
            Ok(())
        })
        .unwrap();
        assert!(backend_at_persist.contains("fonts.show_hidden=true"));
        assert_eq!(persisted_has_key, Some(false));
        assert!(api
            .settings_config
            .get("ext.fonts.fonts.show_hidden")
            .is_none());
        assert!(api.settings_rollback.is_none());
        let state = std::fs::read_to_string(&state_file).unwrap();
        assert!(!state.contains("fonts.show_hidden=true"), "{state}");
        let _ = std::fs::remove_dir_all(roots.state_dir.parent().unwrap());
    }

    #[test]
    fn plan_settings_import_names_follow_through_steps() {
        // Regression: plan output named only document actions,
        // never the applet resync/clear modules or system-batch
        // steps a confirmed apply would run (settings.plan_import
        // already names both). The dry run must name them and
        // mutate nothing.
        let mut api = control_api();
        let roots = api.policy_roots.clone().unwrap();
        api.settings_config.set(
            "ext.advanced.env.show_system",
            foundation::ConfigValue::String("on".into()),
        );
        let bundle = bundle_of(
            &[
                (
                    "ext.fonts.fonts.show_hidden",
                    foundation::ConfigValue::String("on".into()),
                ),
                (
                    "ext.gaming.gaming.game_mode.enabled",
                    foundation::ConfigValue::String("banana".into()),
                ),
            ],
            &["ext.advanced.env.show_system"],
        );
        let plan = api
            .plan_settings_import(&bundle, "prefer-incoming", true)
            .unwrap();
        let follow = api.plan_settings_import_follow_through(&plan);
        assert!(follow.resync_enabled);
        assert_eq!(follow.applet_resync_modules, vec!["fonts".to_string()]);
        assert_eq!(follow.applet_clear_modules, vec!["advanced".to_string()]);
        assert!(
            follow
                .system_batch_plan
                .iter()
                .any(|s| s.id == "host.gaming"),
            "{:?}",
            follow.system_batch_plan
        );
        // Dry run mutated nothing.
        assert!(api
            .settings_config
            .get("ext.fonts.fonts.show_hidden")
            .is_none());
        assert!(!roots.state_dir.join("fonts.txt").exists());

        // Resync disabled by host: the plan says so and names
        // no steps the apply would not run.
        api.settings_import_resync = false;
        let follow = api.plan_settings_import_follow_through(&plan);
        assert!(!follow.resync_enabled);
        assert!(follow.applet_resync_modules.is_empty());
        assert!(follow.applet_clear_modules.is_empty());
        assert!(follow.system_batch_plan.is_empty());

        // Blocked plan: apply refuses, so no follow-through is
        // named as if it would run.
        api.settings_import_resync = true;
        api.settings_config.set(
            "display.brightness_pct",
            foundation::ConfigValue::Integer(70),
        );
        let bundle = bundle_of(
            &[(
                "display.brightness_pct",
                foundation::ConfigValue::Integer(20),
            )],
            &[],
        );
        let plan = api
            .plan_settings_import(&bundle, "fail-on-conflict", false)
            .unwrap();
        assert!(plan.blocked);
        let follow = api.plan_settings_import_follow_through(&plan);
        assert!(follow.applet_resync_modules.is_empty());
        assert!(follow.system_batch_plan.is_empty());
        let _ = std::fs::remove_dir_all(roots.state_dir.parent().unwrap());
    }
    #[test]
    fn start_federation_verb_read_gated_and_private_safe() {
        let api = demo(AgentPermissions::default());
        let view = api
            .start_search_federation("terminal", 10, false, 1_797_372_330)
            .unwrap();
        assert!(view.results.iter().any(|r| r.title == "Terminal"));
        assert!(view
            .results
            .iter()
            .all(|r| r.source != "recent" && r.source != "files"));
        assert!(view.record_query);
        let private = api
            .start_search_federation("ter\u{202e}minal\u{200b}", 10, true, 1_797_372_330)
            .unwrap();
        assert_eq!(private.query, "terminal");
        assert!(private.query_stripped >= 2);
        assert!(!private.record_query && !private.record_selection);
        let forget = api.plan_start_history_forget("all", "").unwrap();
        assert!(forget.local_only && forget.requires_confirmation);
        assert_eq!(forget.steps.len(), 4);
        assert!(api.plan_start_history_forget("bogus", "").is_err());
        assert!(api.plan_start_history_forget("source", "recent").is_ok());
        let denied = demo(AgentPermissions {
            can_read: false,
            ..AgentPermissions::default()
        });
        assert!(denied
            .start_search_federation("terminal", 10, false, 0)
            .is_err());
        assert!(denied.plan_start_history_forget("all", "").is_err());
        let names: Vec<&str> = api.actions().iter().map(|a| a.name).collect();
        assert!(names.contains(&"start_search_federation"));
        assert!(names.contains(&"plan_start_history_forget"));
    }
}
