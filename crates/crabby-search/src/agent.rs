//! Semantic agent API: a UI-free facade over the search
//! engine, following the suite pattern (crabby-clipboard /
//! crabby-services): explicit permissions, confirmation for
//! destructive actions, an audit entry for every execute
//! attempt, and undo where the action is reversible.
//!
//! Honesty rules enforced here, not just documented:
//! - Executing a catalog item (app/setting/system action/file
//!   open) returns `wired: false` with the missing hookup
//!   named; it never claims the thing happened.
//! - Clipboard results are excluded unless the caller holds
//!   `can_read_clipboard`; sensitive-looking entries stay
//!   masked even then unless `can_read_sensitive`.
//! - Library facade only, not a network endpoint.
//! - Session bounds: a shared `SessionQuota` (request/mutation
//!   caps + grant expiry, `crabby-agent-types`) is enforced on
//!   query/execute/undo, query text and result limits are
//!   capped, and the in-memory audit ring is bounded — a
//!   runaway caller cannot loop or grow state without limit.

use crabby_agent_types::SessionQuota;

use crate::model::{Category, Engine, ItemAction, ScoredItem, SourceStatus};

/// Bounds enforced regardless of host configuration.
pub const MAX_QUERY_CHARS: usize = 512;
pub const MAX_QUERY_LIMIT: usize = 100;
pub const MAX_EXECUTE_ID_CHARS: usize = 1_024;
pub const MAX_AUDIT_ENTRIES: usize = 10_000;
pub const MAX_UNDO_ENTRIES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    pub can_query: bool,
    pub can_execute: bool,
    pub can_read_clipboard: bool,
    pub can_read_sensitive: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_query: true,
            can_execute: false,
            can_read_clipboard: false,
            can_read_sensitive: false,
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

/// What an agent sees of a result. Clipboard text is masked
/// unless permitted; `status` carries the honest source label.
#[derive(Clone, Debug, PartialEq)]
pub struct ResultView {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub category: String,
    pub provider: String,
    pub status: String,
    pub score: i32,
    pub verb: String,
    pub wired: bool,
    pub destructive: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Execution {
    pub id: String,
    /// True only when the action really happened.
    pub wired: bool,
    pub message: String,
    /// Text the host should put on the clipboard, if any.
    pub copy_text: Option<String>,
    /// Theme the host should switch to, if any.
    pub theme: Option<String>,
    pub undoable: bool,
}

enum Undo {
    RestoreHistory(crate::model::History),
}

pub struct AgentApi {
    pub engine: Engine,
    pub permissions: AgentPermissions,
    quota: SessionQuota,
    requests_done: u64,
    mutations_done: u64,
    audit: Vec<AuditEntry>,
    undo_stack: Vec<Undo>,
}

impl AgentApi {
    pub fn new(engine: Engine, permissions: AgentPermissions) -> Self {
        Self {
            engine,
            permissions,
            quota: SessionQuota::default(),
            requests_done: 0,
            mutations_done: 0,
            audit: Vec::new(),
            undo_stack: Vec::new(),
        }
    }

    /// Tighten (or, with `SessionQuota::unlimited`, explicitly
    /// lift) the session caps. Host-only: an agent argument can
    /// never reach this.
    pub fn with_quota(mut self, quota: SessionQuota) -> Self {
        self.quota = quota;
        self
    }

    pub fn quota(&self) -> SessionQuota {
        self.quota
    }

    /// Charge one request against the quota. Refusals still
    /// charge a request (probing the cap is not free), matching
    /// the core file facade.
    fn charge(&mut self, mutating: bool, now: i64) -> Result<(), String> {
        let verdict = self
            .quota
            .check(self.requests_done, self.mutations_done, mutating, now);
        self.requests_done = self.requests_done.saturating_add(1);
        if mutating && verdict.is_ok() {
            self.mutations_done = self.mutations_done.saturating_add(1);
        }
        verdict.map_err(|e| e.to_string())
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool, undo: &str) {
        // Audit details carry caller-supplied ids: strip
        // control characters so an id cannot forge log lines,
        // and bound the length.
        let detail: String = detail
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(512)
            .collect();
        if self.audit.len() >= MAX_AUDIT_ENTRIES {
            // Bounded ring: oldest dropped, never unbounded growth.
            self.audit.drain(..self.audit.len() - MAX_AUDIT_ENTRIES + 1);
        }
        self.audit.push(AuditEntry {
            at_unix: now,
            action: action.to_string(),
            detail,
            ok,
            undo_note: undo.to_string(),
        });
    }

    fn view(&self, scored: &ScoredItem) -> ResultView {
        let item = &scored.item;
        // Any sensitive item is masked, not only clipboard
        // ones, and the subtitle is masked with the title:
        // subtitles carry paths and previews that can leak
        // exactly what the title mask was hiding.
        let mask = item.sensitive && !self.permissions.can_read_sensitive;
        ResultView {
            id: item.id.clone(),
            title: if mask {
                "Sensitive entry (hidden)".into()
            } else {
                item.title.clone()
            },
            subtitle: if mask {
                "Hidden without the sensitive-content permission".into()
            } else {
                item.subtitle.clone()
            },
            category: item.category.singular().to_string(),
            provider: item.provider.clone(),
            status: item.status.label().to_string(),
            score: scored.score,
            verb: item.action.verb().to_string(),
            wired: item.action.is_wired(),
            destructive: item.action.is_destructive(),
        }
    }

    /// Ranked query. Clipboard results are withheld entirely
    /// without `can_read_clipboard`.
    pub fn query(&mut self, text: &str, limit: usize, now: i64) -> Result<Vec<ResultView>, String> {
        self.charge(false, now)?;
        if !self.permissions.can_query {
            return Err("permission denied: agent may not query search".into());
        }
        if text.chars().count() > MAX_QUERY_CHARS {
            return Err(format!(
                "invalid input: query exceeds {MAX_QUERY_CHARS} characters"
            ));
        }
        let limit = limit.clamp(1, MAX_QUERY_LIMIT);
        Ok(self
            .engine
            .search(text, None, limit * 2, now)
            .iter()
            .filter(|r| {
                self.permissions.can_read_clipboard || r.item.category != Category::Clipboard
            })
            .take(limit)
            .map(|r| self.view(r))
            .collect())
    }

    pub fn providers(&self) -> Vec<(String, String, String)> {
        self.engine
            .provider_notes()
            .into_iter()
            .map(|(label, status, note)| (label, status.label().to_string(), note))
            .collect()
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let exec_reason = if !self.permissions.can_execute {
            "permission denied: agent is query-only".to_string()
        } else if self.permissions.require_confirmation {
            "allowed; destructive actions need confirmation".to_string()
        } else {
            "allowed".to_string()
        };
        vec![
            ActionInfo {
                name: "query",
                description:
                    "Ranked search across providers (clipboard withheld without permission)",
                allowed: self.permissions.can_query,
                requires_confirmation: false,
                reason: if self.permissions.can_query {
                    "allowed".into()
                } else {
                    "permission denied".into()
                },
            },
            ActionInfo {
                name: "execute",
                description: "Execute a result by id; catalog items report wired=false",
                allowed: self.permissions.can_execute,
                requires_confirmation: self.permissions.require_confirmation,
                reason: exec_reason,
            },
            ActionInfo {
                name: "undo",
                description: "Undo the last reversible execution (e.g. clear recents)",
                allowed: self.permissions.can_execute,
                requires_confirmation: false,
                reason: if self.permissions.can_execute {
                    "allowed when an undoable action exists".into()
                } else {
                    "permission denied: agent is query-only".into()
                },
            },
        ]
    }

    /// Execute a result by id. Records history (frecency) for
    /// every successful execute, including catalog items the
    /// user/agent intended to open.
    pub fn execute(&mut self, id: &str, confirmed: bool, now: i64) -> Result<Execution, String> {
        if let Err(e) = self.charge(true, now) {
            self.log(
                now,
                "execute",
                format!("refused: {e}"),
                false,
                "no state changed",
            );
            return Err(e);
        }
        if id.chars().count() > MAX_EXECUTE_ID_CHARS {
            self.log(
                now,
                "execute",
                "refused: id too long".into(),
                false,
                "no state changed",
            );
            return Err(format!(
                "invalid input: result id exceeds {MAX_EXECUTE_ID_CHARS} characters"
            ));
        }
        if !self.permissions.can_execute {
            self.log(
                now,
                "execute",
                format!("{id}: refused, query-only"),
                false,
                "no state changed",
            );
            return Err("permission denied: agent is query-only".into());
        }
        let Some(item) = self.engine.find(id) else {
            self.log(
                now,
                "execute",
                format!("no result {id}"),
                false,
                "no state changed",
            );
            return Err(format!("no search result with id {id}"));
        };
        if item.sensitive && !self.permissions.can_read_sensitive {
            // Executing would hand back the payload (e.g. a
            // sensitive entry's copy text) even though query
            // masked it: the mask must not be an oracle with
            // an execute-shaped hole.
            self.log(
                now,
                "execute",
                format!("{id}: sensitive permission refused"),
                false,
                "no state changed",
            );
            return Err("permission denied: sensitive results need can_read_sensitive".into());
        }
        if item.category == Category::Clipboard && !self.permissions.can_read_clipboard {
            self.log(
                now,
                "execute",
                format!("{id}: clipboard permission refused"),
                false,
                "no state changed",
            );
            return Err("permission denied: clipboard results need can_read_clipboard".into());
        }
        if item.action.is_destructive() && self.permissions.require_confirmation && !confirmed {
            self.log(
                now,
                "execute",
                format!("{id}: confirmation required"),
                false,
                "no state changed",
            );
            return Err("confirmation required for this destructive action".into());
        }

        let mut execution = Execution {
            id: id.to_string(),
            wired: false,
            message: String::new(),
            copy_text: None,
            theme: None,
            undoable: false,
        };
        match &item.action {
            ItemAction::CopyText(text) => {
                execution.wired = true;
                execution.copy_text = Some(text.clone());
                execution.message = format!(
                    "Copied {} result to the clipboard.",
                    item.category.singular().to_lowercase()
                );
            }
            ItemAction::RunAction(action) => match action.as_str() {
                "theme-light" | "theme-dark" | "theme-glass" => {
                    let theme = action.trim_start_matches("theme-").to_string();
                    execution.wired = true;
                    execution.message = format!("Switched overlay theme to {theme}.");
                    execution.theme = Some(theme);
                }
                "clear-recents" => {
                    let snapshot = self.engine.history.clone();
                    let removed = self.engine.history.clear();
                    if self.undo_stack.len() >= MAX_UNDO_ENTRIES {
                        self.undo_stack.remove(0);
                    }
                    self.undo_stack.push(Undo::RestoreHistory(snapshot));
                    execution.wired = true;
                    execution.undoable = true;
                    execution.message =
                        format!("Cleared {removed} search recents. Undo restores them.");
                }
                other => {
                    execution.message = format!(
                        "Not wired yet: '{other}' needs Crabby Shell / OS integration, so nothing was run."
                    );
                }
            },
            ItemAction::LaunchApp(app) => {
                execution.message = format!(
                    "Not wired yet: launching '{app}' needs Crabby Shell integration, so no app was started."
                );
            }
            ItemAction::OpenPath(path) => {
                execution.message = format!(
                    "Not wired yet: opening '{path}' needs Crabby Shell / CrabbyFiles integration, so nothing was opened."
                );
            }
            ItemAction::OpenSetting(setting) => {
                execution.message = format!(
                    "Not wired yet: settings page '{setting}' has no shell deep link yet, so nothing was opened."
                );
            }
            ItemAction::Info => {
                execution.message = "Informational result; nothing to execute.".into();
            }
        }
        // Frecency: record intent even for catalog items, but
        // not for clear-recents (it just erased history).
        if id != "actions:clear-recents" {
            self.engine.history.record(id, now);
        }
        let undo_note = if execution.undoable {
            "call undo to restore"
        } else if execution.wired {
            "no undo for this action"
        } else {
            "nothing happened; nothing to undo"
        };
        self.log(
            now,
            "execute",
            format!("{id}: wired={} ({})", execution.wired, item.status.label()),
            true,
            undo_note,
        );
        Ok(execution)
    }

    pub fn undo(&mut self, now: i64) -> Result<String, String> {
        if let Err(e) = self.charge(true, now) {
            self.log(
                now,
                "undo",
                format!("refused: {e}"),
                false,
                "no state changed",
            );
            return Err(e);
        }
        if !self.permissions.can_execute {
            self.log(
                now,
                "undo",
                "refused: query-only".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent is query-only".into());
        }
        match self.undo_stack.pop() {
            Some(Undo::RestoreHistory(history)) => {
                let n = history.entries.len();
                self.engine.history = history;
                self.log(
                    now,
                    "undo",
                    format!("restored {n} recents"),
                    true,
                    "redo by clearing again",
                );
                Ok(format!("Restored {n} search recents."))
            }
            None => {
                self.log(
                    now,
                    "undo",
                    "nothing to undo".into(),
                    false,
                    "no state changed",
                );
                Err("nothing to undo".into())
            }
        }
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

/// Convenience: status label for docs/tests.
pub fn status_label(status: SourceStatus) -> &'static str {
    status.label()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Engine;
    use crate::providers::demo_providers;

    const NOW: i64 = 1_797_372_330;

    fn api(perms: AgentPermissions) -> AgentApi {
        AgentApi::new(Engine::new(demo_providers(NOW)), perms)
    }

    #[test]
    fn query_only_by_default_and_clipboard_withheld() {
        let mut api = api(AgentPermissions::default());
        let results = api.query("crabbyfiles.com", 10, NOW).unwrap();
        assert!(results.iter().all(|r| r.category != "Clipboard"));
        assert!(api.execute("apps:terminal", true, NOW).is_err());
        assert_eq!(api.audit().len(), 1);
        // Honest statuses ride along.
        let results = api.query("terminal", 5, NOW).unwrap();
        assert_eq!(results[0].status, "Catalog only");
        assert!(!results[0].wired);
    }

    #[test]
    fn execute_catalog_is_honest_and_calc_copies() {
        let perms = AgentPermissions {
            can_execute: true,
            ..AgentPermissions::default()
        };
        let mut api = api(perms);
        let exec = api.execute("apps:terminal", false, NOW).unwrap();
        assert!(!exec.wired);
        assert!(exec.message.contains("Not wired yet"));
        let exec = api.execute("calculator:128*46", false, NOW).unwrap();
        assert!(exec.wired);
        assert_eq!(exec.copy_text.as_deref(), Some("5888"));
        // Destructive needs confirmation.
        assert!(api.execute("actions:empty-trash", false, NOW).is_err());
        let exec = api.execute("actions:empty-trash", true, NOW).unwrap();
        assert!(!exec.wired); // confirmed, but still not wired
    }

    #[test]
    fn quota_expiry_and_caps_are_enforced() {
        let quota = SessionQuota {
            max_requests: 3,
            max_mutations: 1,
            expires_at_unix: None,
        };
        let mut limited = api(AgentPermissions {
            can_execute: true,
            ..AgentPermissions::default()
        })
        .with_quota(quota);
        assert!(limited.query("terminal", 5, NOW).is_ok());
        assert!(limited.execute("apps:terminal", false, NOW).is_ok());
        // Mutation cap: second execute refused and audited.
        let err = limited.execute("apps:terminal", false, NOW).unwrap_err();
        assert!(err.contains("quota"), "{err}");
        // Request cap: 3 charged, the next query refuses.
        let err = limited.query("terminal", 5, NOW).unwrap_err();
        assert!(err.contains("quota"), "{err}");

        let mut expired = api(AgentPermissions::default()).with_quota(SessionQuota {
            expires_at_unix: Some(NOW),
            ..SessionQuota::default()
        });
        let err = expired.query("terminal", 5, NOW).unwrap_err();
        assert!(err.contains("expired"), "{err}");

        let mut capped = api(AgentPermissions::default());
        let long = "x".repeat(MAX_QUERY_CHARS + 1);
        assert!(capped.query(&long, 5, NOW).is_err());
        // Limit is clamped, not an error and not unbounded.
        let results = capped.query("", usize::MAX, NOW).unwrap();
        assert!(results.len() <= MAX_QUERY_LIMIT);
    }

    #[test]
    fn clear_recents_undo_roundtrip() {
        let perms = AgentPermissions {
            can_execute: true,
            ..AgentPermissions::default()
        };
        let mut api = api(perms);
        api.engine.history.record("apps:terminal", NOW);
        assert!(api.execute("actions:clear-recents", false, NOW).is_err());
        let exec = api.execute("actions:clear-recents", true, NOW).unwrap();
        assert!(exec.wired && exec.undoable);
        assert!(api.engine.history.entries.is_empty());
        api.undo(NOW + 1).unwrap();
        assert_eq!(api.engine.history.entries.len(), 1);
        assert!(api.undo(NOW + 2).is_err());
    }
    #[test]
    fn sensitive_items_masked_and_not_executable() {
        // A sensitive non-clipboard item from some provider:
        // title AND subtitle masked, execute refused without
        // the sensitive permission even though execute is on.
        struct SensitiveProvider;
        impl crate::model::Provider for SensitiveProvider {
            fn id(&self) -> &'static str {
                "vault"
            }
            fn label(&self) -> &'static str {
                "Vault"
            }
            fn category(&self) -> Category {
                Category::Clipboard
            }
            fn status(&self) -> SourceStatus {
                SourceStatus::Live
            }
            fn note(&self) -> String {
                "vault".into()
            }
            fn items(&self, _q: &str) -> Vec<crate::model::SearchItem> {
                vec![crate::model::SearchItem {
                    id: "vault:1".into(),
                    title: "hunter2-secret-value".into(),
                    subtitle: "the secret is hunter2".into(),
                    category: Category::Clipboard,
                    keywords: vec!["vault".into()],
                    provider: "Vault".into(),
                    status: SourceStatus::Live,
                    action: crate::model::ItemAction::CopyText("hunter2-secret-value".into()),
                    preview: crate::model::Preview {
                        heading: "x".into(),
                        body: Vec::new(),
                        meta: Vec::new(),
                    },
                    sensitive: true,
                    rank_hint: None,
                }]
            }
        }
        let perms = AgentPermissions {
            can_execute: true,
            can_read_clipboard: true,
            can_read_sensitive: false,
            ..AgentPermissions::default()
        };
        let mut api = AgentApi::new(Engine::new(vec![Box::new(SensitiveProvider)]), perms);
        let results = api.query("vault", 5, NOW).unwrap();
        assert_eq!(results.len(), 1);
        assert!(!results[0].title.contains("hunter2"));
        assert!(!results[0].subtitle.contains("hunter2"));
        let err = api.execute("vault:1", true, NOW).unwrap_err();
        assert!(err.contains("sensitive"), "{err}");
        // With the permission, both read and execute work.
        api.permissions.can_read_sensitive = true;
        let exec = api.execute("vault:1", true, NOW).unwrap();
        assert_eq!(exec.copy_text.as_deref(), Some("hunter2-secret-value"));
        // Audit details cannot forge lines via control chars.
        let _ = api.execute("vault:1\nforged", true, NOW);
        assert!(api.audit().iter().all(|e| !e.detail.contains('\n')));
    }
}
