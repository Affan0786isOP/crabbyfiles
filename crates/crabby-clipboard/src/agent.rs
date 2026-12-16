//! Semantic agent API: a UI-free facade over clipboard history
//! for agents and automation, following the suite pattern
//! (crabby-services / crabby-calculator): explicit permissions,
//! confirmation for destructive control actions, and an audit
//! entry for every control attempt and sensitive read.
//!
//! Privacy: sensitive entries are ALWAYS masked in list/search
//! results, even for callers holding `can_read_sensitive`;
//! the only reveal path is `get`, which requires that separate
//! permission and is always audited. (Previously `list`
//! unmasked for sensitive-permitted callers with no audit
//! entry, bypassing that guarantee.) Library facade only,
//! not a network service.

use crate::model::{masked_preview, AddOutcome, Entry, History, Source};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    pub can_read: bool,
    /// Reveal sensitive entry contents. Separate from can_read
    /// on purpose; every such read is audited.
    pub can_read_sensitive: bool,
    pub can_control: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: true,
            can_read_sensitive: false,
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

/// What an agent sees of an entry. In list/search `text` is
/// the masked preview for sensitive entries regardless of
/// permissions; only an audited `get` returns full sensitive
/// content.
#[derive(Clone, Debug, PartialEq)]
pub struct EntryView {
    pub id: u64,
    pub kind: String,
    pub pinned: bool,
    pub sensitive: bool,
    pub created_unix: i64,
    pub text: String,
}

pub struct AgentApi {
    pub history: History,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(history: History, permissions: AgentPermissions) -> Self {
        Self {
            history,
            permissions,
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

    /// List/search view: sensitive entries are masked
    /// unconditionally; see module docs.
    fn view(&self, entry: &Entry) -> EntryView {
        let text = if entry.sensitive {
            masked_preview(&entry.text)
        } else {
            entry.text.clone()
        };
        EntryView {
            id: entry.id,
            kind: entry.kind.label().to_string(),
            pinned: entry.pinned,
            sensitive: entry.sensitive,
            created_unix: entry.created_unix,
            text,
        }
    }

    pub fn list(&self, query: &str) -> Result<Vec<EntryView>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read clipboard history".into());
        }
        Ok(self
            .history
            .search(query)
            .iter()
            .map(|e| self.view(e))
            .collect())
    }

    /// Read one entry in full. Sensitive entries need the
    /// separate permission and are always audited.
    pub fn get(&mut self, id: u64, now: i64) -> Result<EntryView, String> {
        if !self.permissions.can_read {
            self.log(
                now,
                "get",
                format!("entry {id}: no read permission"),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read clipboard history".into());
        }
        let Some(entry) = self.history.get(id).cloned() else {
            self.log(
                now,
                "get",
                format!("no entry {id}"),
                false,
                "no state changed",
            );
            return Err(format!("no entry with id {id}"));
        };
        if entry.sensitive {
            if !self.permissions.can_read_sensitive {
                self.log(
                    now,
                    "get",
                    format!("entry {id}: sensitive, permission refused"),
                    false,
                    "no state changed",
                );
                return Err("permission denied: sensitive entry needs can_read_sensitive".into());
            }
            self.log(
                now,
                "get",
                format!("entry {id}: sensitive content revealed to agent"),
                true,
                "content was disclosed; rotate the secret if this was unexpected",
            );
        }
        let mut view = self.view(&entry);
        if entry.sensitive {
            // Permitted + audited above; this is the sole reveal.
            view.text = entry.text.clone();
        }
        Ok(view)
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let read_reason = if self.permissions.can_read {
            "allowed (sensitive entries masked)".to_string()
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
                name: "list",
                description: "List/search history (sensitive masked)",
                allowed: self.permissions.can_read,
                requires_confirmation: false,
                reason: read_reason,
            },
            ActionInfo {
                name: "get",
                description: "Read one entry; sensitive needs extra permission",
                allowed: self.permissions.can_read,
                requires_confirmation: false,
                reason: if self.permissions.can_read_sensitive {
                    "allowed, sensitive reads via get only and audited".into()
                } else {
                    "allowed for non-sensitive; sensitive refused".into()
                },
            },
            ActionInfo {
                name: "add",
                description: "Add an entry to history",
                allowed: self.permissions.can_control,
                requires_confirmation: false,
                reason: if self.permissions.can_control {
                    "allowed".into()
                } else {
                    "permission denied: agent has read-only access".into()
                },
            },
            ActionInfo {
                name: "delete",
                description: "Delete an entry by id",
                allowed: self.permissions.can_control,
                requires_confirmation: self.permissions.require_confirmation,
                reason: control_reason.clone(),
            },
            ActionInfo {
                name: "clear_unpinned",
                description: "Clear all unpinned entries",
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

    /// Add an entry. Control permission required; no
    /// confirmation (non-destructive), but always audited.
    /// The audit detail never contains the entry text.
    pub fn add(&mut self, text: &str, now: i64) -> Result<u64, String> {
        if !self.permissions.can_control {
            self.log(
                now,
                "add",
                "refused: read-only".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent has read-only access".into());
        }
        match self.history.add(text, Source::Agent, now) {
            AddOutcome::Added(id) | AddOutcome::Deduped(id) => {
                let kind = self
                    .history
                    .get(id)
                    .map(|e| e.kind.label())
                    .unwrap_or("Text");
                self.log(
                    now,
                    "add",
                    format!("entry {id} ({kind}, {} chars)", text.chars().count()),
                    true,
                    &format!("delete entry {id} to undo"),
                );
                Ok(id)
            }
            AddOutcome::Rejected(reason) => {
                self.log(now, "add", reason.clone(), false, "no state changed");
                Err(reason)
            }
        }
    }

    pub fn delete(&mut self, id: u64, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("delete", confirmed, now)?;
        if self.history.delete(id) {
            self.log(
                now,
                "delete",
                format!("deleted entry {id}"),
                true,
                "entry cannot be restored",
            );
            Ok(())
        } else {
            self.log(
                now,
                "delete",
                format!("no entry {id}"),
                false,
                "no state changed",
            );
            Err(format!("no entry with id {id}"))
        }
    }

    pub fn clear_unpinned(&mut self, confirmed: bool, now: i64) -> Result<usize, String> {
        self.gate("clear_unpinned", confirmed, now)?;
        let removed = self.history.clear_unpinned();
        self.log(
            now,
            "clear_unpinned",
            format!("removed {removed} entries"),
            true,
            "entries cannot be restored",
        );
        Ok(removed)
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::demo_history;

    #[test]
    fn sensitive_masked_by_default() {
        let mut api = AgentApi::new(demo_history(1_797_372_330), AgentPermissions::default());
        let list = api.list("").unwrap();
        assert_eq!(list.len(), 9);
        let sensitive = list.iter().find(|e| e.sensitive).unwrap();
        assert!(sensitive.text.contains("hidden"));
        assert!(!sensitive.text.contains("ghp_"));
        // Full read refused + audited.
        assert!(api.get(sensitive.id, 100).is_err());
        assert_eq!(api.audit().len(), 1);
        // Control refused.
        assert!(api.add("hello", 101).is_err());
        assert!(api.clear_unpinned(true, 102).is_err());
    }

    #[test]
    fn list_never_unmasks_even_with_sensitive_permission() {
        let perms = AgentPermissions {
            can_read: true,
            can_read_sensitive: true,
            can_control: false,
            require_confirmation: true,
        };
        let mut api = AgentApi::new(demo_history(1_797_372_330), perms);
        let list = api.list("").unwrap();
        let sensitive = list.iter().find(|e| e.sensitive).unwrap();
        assert!(sensitive.text.contains("hidden"));
        assert!(!sensitive.text.contains("ghp_"));
        // Listing disclosed nothing, so nothing to audit; the
        // audited get is the only reveal.
        assert!(api.audit().is_empty());
        assert!(api.get(sensitive.id, 300).unwrap().text.contains("ghp_"));
        assert_eq!(api.audit().len(), 1);
    }

    #[test]
    fn sensitive_read_with_permission_is_audited() {
        let perms = AgentPermissions {
            can_read: true,
            can_read_sensitive: true,
            can_control: true,
            require_confirmation: true,
        };
        let mut api = AgentApi::new(demo_history(1_797_372_330), perms);
        let sensitive_id = api
            .list("")
            .unwrap()
            .iter()
            .find(|e| e.sensitive)
            .unwrap()
            .id;
        let view = api.get(sensitive_id, 200).unwrap();
        assert!(view.text.contains("ghp_"));
        assert!(api.audit().last().unwrap().detail.contains("revealed"));
        // Add + destructive flow.
        let id = api.add("agent note", 201).unwrap();
        assert!(api.delete(id, false, 202).is_err());
        api.delete(id, true, 203).unwrap();
        let removed = api.clear_unpinned(true, 204).unwrap();
        assert_eq!(removed, 7);
        assert_eq!(api.history.entries.len(), 2); // pinned remain
    }
}
