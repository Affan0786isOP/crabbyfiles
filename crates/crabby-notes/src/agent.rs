//! Semantic agent API: a UI-free facade over notebooks and
//! notes for agents and automation, following the suite
//! pattern (crabby-clock / crabby-clipboard): explicit
//! permissions, confirmation for state-changing control
//! actions, and an audit entry for every control attempt and
//! every sensitive read, allowed or refused.
//!
//! Privacy: note bodies are the sensitive surface. Listing
//! and title/tag search need only `can_read`, but excerpts and
//! snippets are withheld and body text is not searched or
//! returned unless the caller holds the separate
//! `can_read_sensitive` permission; reading a body is always
//! audited. Audit details carry ids, titles and word counts,
//! never body text.
//!
//! There is deliberately no purge or empty-trash verb (trash
//! and restore only, like the file agent API), no notebook
//! deletion, and no attachment or import verbs: those touch
//! the filesystem and stay user-only. `export_notes` returns
//! a bounded in-band export (bodies included, so it needs
//! `can_read_sensitive` and is audited); it writes no files. Updating a trashed
//! note is refused so an agent cannot quietly rewrite what the
//! user threw away. Library facade only, not a network service
//! or MCP endpoint; see README.

use crate::model::{Id, Note, Notebook, Store, View};
use crate::search::SearchIndex;

/// Cap on rows returned by one read, so a single call cannot
/// dump the whole library.
pub const MAX_RESULTS: usize = 200;
/// Caps on one `export_notes` call: notes returned and total
/// body characters, so one call cannot dump the whole library.
pub const MAX_EXPORT_NOTES: usize = 200;
pub const MAX_EXPORT_CHARS: usize = 512 * 1024;

/// Shared suite types (crabby-agent-types), re-exported under the
/// historical names. The body grant is the shared
/// `can_read_sensitive` field (formerly `can_read_sensitive`).
pub use crabby_agent_types::{ActionInfo, AgentPermissions, AuditEntry};

/// Note metadata. `excerpt` is empty unless the caller may
/// read bodies: an excerpt is body text and is gated like one.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteSummary {
    pub id: Id,
    pub title: String,
    pub notebook_id: Option<Id>,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub archived: bool,
    pub trashed: bool,
    pub updated_at: i64,
    pub word_count: usize,
    pub excerpt: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchHit {
    pub summary: NoteSummary,
    /// Body snippet centred on the match; empty without the
    /// body grant (title/tag matches only then).
    pub snippet: String,
}

pub struct AgentApi {
    pub store: Store,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(store: Store, permissions: AgentPermissions) -> Self {
        Self {
            store,
            permissions,
            audit: Vec::new(),
        }
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool, undo: &str) {
        self.audit
            .push(AuditEntry::new(now, action, detail, ok, undo));
    }

    fn read_gate(&self) -> Result<(), String> {
        if self.permissions.can_read {
            Ok(())
        } else {
            Err("permission denied: agent may not read notes".into())
        }
    }

    fn summary(&self, n: &Note) -> NoteSummary {
        NoteSummary {
            id: n.id,
            title: n.display_title().to_string(),
            notebook_id: n.notebook_id,
            tags: n.tags.clone(),
            pinned: n.pinned,
            archived: n.archived,
            trashed: n.trashed,
            updated_at: n.updated_at,
            word_count: n.word_count(),
            excerpt: if self.permissions.can_read_sensitive {
                n.excerpt(120)
            } else {
                String::new()
            },
        }
    }

    pub fn list_notebooks(&self) -> Result<Vec<Notebook>, String> {
        self.read_gate()?;
        Ok(self.store.notebooks.clone())
    }

    /// Notes in a view (`"all"`, `"pinned"`, `"unfiled"`,
    /// `"archived"`, `"trash"`, `"notebook:<id>"`, `"tag:<tag>"`).
    pub fn list_notes(&self, view: &str) -> Result<Vec<NoteSummary>, String> {
        self.read_gate()?;
        let view = parse_view(view)?;
        Ok(self
            .store
            .list(&view)
            .into_iter()
            .take(MAX_RESULTS)
            .map(|n| self.summary(n))
            .collect())
    }

    /// Search notes. Without `can_read_sensitive` only titles and
    /// tags are matched, so search cannot be used as an oracle
    /// for body contents; with it, the full-text index runs and
    /// the search is audited.
    pub fn search_notes(&mut self, query: &str, now: i64) -> Result<Vec<SearchHit>, String> {
        if !self.permissions.can_read {
            self.log(
                now,
                "search_notes",
                "refused: no read permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read notes".into());
        }
        if self.permissions.can_read_sensitive {
            let index = SearchIndex::build(&self.store);
            let hits: Vec<SearchHit> = index
                .search(query)
                .into_iter()
                .take(MAX_RESULTS)
                .filter_map(|hit| {
                    self.store.note(hit.note_id).map(|n| SearchHit {
                        summary: self.summary(n),
                        snippet: hit.snippet,
                    })
                })
                .collect();
            self.log(
                now,
                "search_notes",
                format!("full-text search {query:?}: {} notes returned", hits.len()),
                true,
                "read-only",
            );
            return Ok(hits);
        }
        let mut tag_filters: Vec<String> = Vec::new();
        let mut terms: Vec<String> = Vec::new();
        for raw in query.split_whitespace() {
            if let Some(tag) = raw.strip_prefix('#') {
                let tag = crate::model::normalize_tag(tag);
                if !tag.is_empty() {
                    tag_filters.push(tag);
                }
            } else {
                terms.push(raw.to_lowercase());
            }
        }
        if terms.is_empty() && tag_filters.is_empty() {
            return Ok(Vec::new());
        }
        let hits: Vec<SearchHit> = self
            .store
            .list(&View::All)
            .into_iter()
            .chain(self.store.list(&View::Archived))
            .filter(|n| tag_filters.iter().all(|t| n.tags.contains(t)))
            .filter(|n| {
                let title = n.display_title().to_lowercase();
                terms.iter().all(|t| {
                    title.contains(t.as_str())
                        || n.tags.iter().any(|tag| tag.starts_with(t.as_str()))
                })
            })
            .take(MAX_RESULTS)
            .map(|n| SearchHit {
                summary: self.summary(n),
                snippet: String::new(),
            })
            .collect();
        Ok(hits)
    }

    /// Read one note in full. Sensitive: needs `can_read_sensitive`
    /// and is audited either way.
    pub fn read_note(&mut self, id: Id, now: i64) -> Result<Note, String> {
        if !self.permissions.can_read_sensitive {
            self.log(
                now,
                "read_note",
                format!("refused body read of note {id}: no body permission"),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read note bodies".into());
        }
        match self.store.note(id) {
            Some(n) => {
                let note = n.clone();
                self.log(
                    now,
                    "read_note",
                    format!(
                        "read body of note {id} {:?} ({} words)",
                        note.display_title(),
                        note.word_count()
                    ),
                    true,
                    "read-only",
                );
                Ok(note)
            }
            None => {
                self.log(
                    now,
                    "read_note",
                    format!("no note {id}"),
                    false,
                    "no state changed",
                );
                Err(format!("no note with id {id}"))
            }
        }
    }

    /// Bounded in-band export: full notes (bodies included)
    /// plus the notebook list, returned as data — no files are
    /// written. Sensitive: needs `can_read_sensitive`, audited
    /// with counts only. Trashed notes are excluded unless
    /// `include_trashed`; `notebook_id` restricts to one
    /// notebook. Returns `(notebooks, notes, truncated)` where
    /// `truncated` says the caps cut the export short.
    pub fn export_notes(
        &mut self,
        notebook_id: Option<Id>,
        include_trashed: bool,
        now: i64,
    ) -> Result<(Vec<Notebook>, Vec<Note>, bool), String> {
        if !self.permissions.can_read_sensitive {
            self.log(
                now,
                "export_notes",
                "refused export: no body permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read note bodies".into());
        }
        let mut notes: Vec<Note> = Vec::new();
        let mut chars = 0usize;
        let mut truncated = false;
        for note in &self.store.notes {
            if note.trashed && !include_trashed {
                continue;
            }
            if notebook_id.is_some_and(|id| note.notebook_id != Some(id)) {
                continue;
            }
            if notes.len() >= MAX_EXPORT_NOTES
                || chars + note.body.chars().count() > MAX_EXPORT_CHARS
            {
                truncated = true;
                break;
            }
            chars += note.body.chars().count();
            notes.push(note.clone());
        }
        self.log(
            now,
            "export_notes",
            format!(
                "exported {} notes ({chars} body chars, truncated={truncated})",
                notes.len()
            ),
            true,
            "read-only",
        );
        Ok((self.store.notebooks.clone(), notes, truncated))
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let p = self.permissions;
        let read_reason = if p.can_read {
            "allowed".to_string()
        } else {
            "permission denied: agent may not read".to_string()
        };
        let body_reason = if p.can_read_sensitive {
            "allowed; every body read is audited".to_string()
        } else {
            "permission denied: bodies need their own grant".to_string()
        };
        let control_reason = if !p.can_control {
            "permission denied: agent has read-only access".to_string()
        } else if p.require_confirmation {
            "allowed with explicit confirmation".to_string()
        } else {
            "allowed".to_string()
        };
        let info = |name, description, allowed, requires_confirmation, reason: String| {
            ActionInfo::new(name, description, allowed, requires_confirmation, reason)
        };
        vec![
            info(
                "list_notebooks",
                "List notebooks",
                p.can_read,
                false,
                read_reason.clone(),
            ),
            info(
                "list_notes",
                "List note metadata in a view",
                p.can_read,
                false,
                read_reason.clone(),
            ),
            info(
                "search_notes",
                "Search titles/tags (full text, audited, with body grant)",
                p.can_read,
                false,
                read_reason,
            ),
            info(
                "read_note",
                "Read one note body (audited)",
                p.can_read_sensitive,
                false,
                body_reason.clone(),
            ),
            info(
                "create_note",
                "Create a note",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "update_note",
                "Change a note's title and/or body",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "add_tag",
                "Add a tag to a note",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "remove_tag",
                "Remove a tag from a note",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "set_pinned",
                "Pin or unpin a note",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "set_archived",
                "Archive or unarchive a note",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "trash_note",
                "Move a note to Trash",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "restore_note",
                "Restore a note from Trash/Archived",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "create_notebook",
                "Create a notebook",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "rename_notebook",
                "Rename a notebook",
                p.can_control,
                p.require_confirmation,
                control_reason,
            ),
            info(
                "purge_note",
                "Permanently delete a trashed note",
                false,
                false,
                "not available to agents: trash only, permanent deletion is user-only".into(),
            ),
            info(
                "export_notes",
                "Export notes in-band as structured data (bounded, audited; writes no files)",
                p.can_read_sensitive,
                false,
                body_reason,
            ),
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

    fn title_of(&self, id: Id) -> String {
        self.store
            .note(id)
            .map(|n| n.display_title().to_string())
            .unwrap_or_default()
    }

    pub fn create_note(
        &mut self,
        title: &str,
        body: &str,
        notebook_id: Option<Id>,
        confirmed: bool,
        now: i64,
    ) -> Result<Id, String> {
        self.gate("create_note", confirmed, now)?;
        if let Some(nb) = notebook_id {
            if self.store.notebook(nb).is_none() {
                self.log(
                    now,
                    "create_note",
                    format!("no notebook {nb}"),
                    false,
                    "no state changed",
                );
                return Err(format!("no notebook with id {nb}"));
            }
        }
        let id = self.store.create_note(title, body, notebook_id, now);
        self.log(
            now,
            "create_note",
            format!("note {id} {title:?} created"),
            true,
            "trash the note to undo",
        );
        Ok(id)
    }

    pub fn update_note(
        &mut self,
        id: Id,
        title: Option<&str>,
        body: Option<&str>,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("update_note", confirmed, now)?;
        let Some(before) = self.store.note(id).cloned() else {
            self.log(
                now,
                "update_note",
                format!("no note {id}"),
                false,
                "no state changed",
            );
            return Err(format!("no note with id {id}"));
        };
        if before.trashed {
            self.log(
                now,
                "update_note",
                format!("refused update of trashed note {id}"),
                false,
                "no state changed",
            );
            return Err("note is in Trash; restore it before editing".into());
        }
        // A title change is a rename: inbound [[wiki links]] are
        // rewritten to the new title (or the skip is reported),
        // exactly as in the GUI.
        let rename = title.and_then(|t| crate::links::rename_note(&mut self.store, id, t, now));
        if let Some(b) = body {
            self.store.set_body(id, b, now);
        }
        let link_note = match &rename {
            Some(report) if report.links_rewritten > 0 => format!(
                "; {} inbound link(s) in {} note(s) rewritten",
                report.links_rewritten,
                report.notes_touched.len()
            ),
            Some(report) => match report.skipped {
                Some(skip) => format!("; inbound links not rewritten ({})", skip.describe()),
                None => String::new(),
            },
            None => String::new(),
        };
        self.log(
            now,
            "update_note",
            format!(
                "note {id} {:?} ({} words) -> {:?} ({} words){link_note}",
                before.display_title(),
                before.word_count(),
                title.unwrap_or_else(|| before.display_title()),
                body.map(|b| crate::markdown::word_count(b))
                    .unwrap_or_else(|| before.word_count())
            ),
            true,
            "rename back to undo the title and link rewrite; the previous body is in revision history",
        );
        Ok(())
    }

    pub fn add_tag(&mut self, id: Id, tag: &str, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("add_tag", confirmed, now)?;
        let title = self.title_of(id);
        if self.store.add_tag(id, tag, now) {
            self.log(
                now,
                "add_tag",
                format!("note {id} {title:?} tagged {tag:?}"),
                true,
                "remove the tag to undo",
            );
            Ok(())
        } else {
            self.log(
                now,
                "add_tag",
                format!("cannot tag note {id} with {tag:?}"),
                false,
                "no state changed",
            );
            Err(format!("cannot tag note {id} with {tag:?}"))
        }
    }

    pub fn remove_tag(
        &mut self,
        id: Id,
        tag: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("remove_tag", confirmed, now)?;
        let title = self.title_of(id);
        if self.store.remove_tag(id, tag, now) {
            self.log(
                now,
                "remove_tag",
                format!("note {id} {title:?} untagged {tag:?}"),
                true,
                "add the tag back to undo",
            );
            Ok(())
        } else {
            self.log(
                now,
                "remove_tag",
                format!("note {id} has no tag {tag:?}"),
                false,
                "no state changed",
            );
            Err(format!("note {id} has no tag {tag:?}"))
        }
    }

    pub fn set_pinned(
        &mut self,
        id: Id,
        pinned: bool,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("set_pinned", confirmed, now)?;
        let title = self.title_of(id);
        if self.store.set_pinned(id, pinned) {
            self.log(
                now,
                "set_pinned",
                format!("note {id} {title:?} pinned={pinned}"),
                true,
                "set pinned back to undo",
            );
            Ok(())
        } else {
            self.log(
                now,
                "set_pinned",
                format!("no note {id}"),
                false,
                "no state changed",
            );
            Err(format!("no note with id {id}"))
        }
    }

    pub fn set_archived(
        &mut self,
        id: Id,
        archived: bool,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("set_archived", confirmed, now)?;
        let title = self.title_of(id);
        if self.store.set_archived(id, archived, now) {
            self.log(
                now,
                "set_archived",
                format!("note {id} {title:?} archived={archived}"),
                true,
                "set archived back to undo",
            );
            Ok(())
        } else {
            self.log(
                now,
                "set_archived",
                format!("no note {id}"),
                false,
                "no state changed",
            );
            Err(format!("no note with id {id}"))
        }
    }

    pub fn trash_note(&mut self, id: Id, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("trash_note", confirmed, now)?;
        let title = self.title_of(id);
        if self.store.note(id).is_none() {
            self.log(
                now,
                "trash_note",
                format!("no note {id}"),
                false,
                "no state changed",
            );
            return Err(format!("no note with id {id}"));
        }
        self.store.trash(id, now);
        self.log(
            now,
            "trash_note",
            format!("note {id} {title:?} moved to Trash"),
            true,
            "restore the note to undo",
        );
        Ok(())
    }

    pub fn restore_note(&mut self, id: Id, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("restore_note", confirmed, now)?;
        let title = self.title_of(id);
        if self.store.restore(id, now) {
            self.log(
                now,
                "restore_note",
                format!("note {id} {title:?} restored"),
                true,
                "trash or archive it again to undo",
            );
            Ok(())
        } else {
            self.log(
                now,
                "restore_note",
                format!("no note {id}"),
                false,
                "no state changed",
            );
            Err(format!("no note with id {id}"))
        }
    }

    pub fn create_notebook(&mut self, name: &str, confirmed: bool, now: i64) -> Result<Id, String> {
        self.gate("create_notebook", confirmed, now)?;
        if name.trim().is_empty() {
            self.log(
                now,
                "create_notebook",
                "empty notebook name".into(),
                false,
                "no state changed",
            );
            return Err("notebook name is empty".into());
        }
        let id = self.store.create_notebook(name, 0x2563eb);
        self.log(
            now,
            "create_notebook",
            format!("notebook {id} {name:?} created"),
            true,
            "notebook deletion is user-only in the GUI",
        );
        Ok(id)
    }

    pub fn rename_notebook(
        &mut self,
        id: Id,
        name: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("rename_notebook", confirmed, now)?;
        let before = self
            .store
            .notebook(id)
            .map(|n| n.name.clone())
            .unwrap_or_default();
        if self.store.rename_notebook(id, name) {
            self.log(
                now,
                "rename_notebook",
                format!("notebook {id} {before:?} -> {name:?}"),
                true,
                "rename it back to undo",
            );
            Ok(())
        } else {
            self.log(
                now,
                "rename_notebook",
                format!("cannot rename notebook {id} to {name:?}"),
                false,
                "no state changed",
            );
            Err(format!("cannot rename notebook {id} to {name:?}"))
        }
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

fn parse_view(view: &str) -> Result<View, String> {
    Ok(match view {
        "all" => View::All,
        "pinned" => View::Pinned,
        "unfiled" => View::Unfiled,
        "archived" => View::Archived,
        "trash" => View::Trash,
        other => {
            if let Some(id) = other.strip_prefix("notebook:") {
                View::Notebook(
                    id.parse()
                        .map_err(|_| format!("bad notebook id in view {view:?}"))?,
                )
            } else if let Some(tag) = other.strip_prefix("tag:") {
                View::Tag(crate::model::normalize_tag(tag))
            } else {
                return Err(format!(
                    "unknown view {view:?}; use all|pinned|unfiled|archived|trash|notebook:<id>|tag:<tag>"
                ));
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::demo_store;

    fn demo_api(perms: AgentPermissions) -> AgentApi {
        AgentApi::new(demo_store(1_700_000_000), perms)
    }

    #[test]
    fn default_grant_reads_metadata_only() {
        let mut api = demo_api(AgentPermissions::default());
        let now = 1_700_000_100;
        assert!(!api.list_notebooks().unwrap().is_empty());
        let notes = api.list_notes("all").unwrap();
        assert!(!notes.is_empty());
        assert!(notes.iter().all(|n| n.excerpt.is_empty()));
        assert!(api.list_notes("bogus").is_err());
        let id = notes[0].id;
        assert!(api.read_note(id, now).is_err());
        assert!(api.create_note("Nope", "body", None, true, now).is_err());
        assert!(api.trash_note(id, true, now).is_err());
        assert_eq!(api.audit().len(), 3);
        assert!(api.audit().iter().all(|e| !e.ok));
    }

    #[test]
    fn metadata_search_cannot_probe_bodies() {
        let mut store = Store::new();
        store.create_note(
            "Shopping",
            "the zebraunicorn is hidden",
            None,
            1_700_000_000,
        );
        let mut api = AgentApi::new(store, AgentPermissions::default());
        let now = 1_700_000_100;
        assert!(api.search_notes("zebraunicorn", now).unwrap().is_empty());
        assert_eq!(api.search_notes("shopping", now).unwrap().len(), 1);
        api.permissions.can_read_sensitive = true;
        let hits = api.search_notes("zebraunicorn", now).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].snippet.contains("zebraunicorn"));
        assert!(api
            .audit()
            .iter()
            .any(|e| e.action == "search_notes" && e.ok));
    }

    #[test]
    fn body_read_audited_without_body_in_detail() {
        let perms = AgentPermissions {
            can_read_sensitive: true,
            ..AgentPermissions::default()
        };
        let mut api = demo_api(perms);
        let now = 1_700_000_100;
        let id = api.list_notes("all").unwrap()[0].id;
        let note = api.read_note(id, now).unwrap();
        assert_eq!(api.audit().len(), 1);
        assert!(api.audit()[0].ok);
        let probe: String = note.body.chars().take(24).collect();
        if probe.len() > 8 {
            assert!(!api.audit()[0].detail.contains(&probe));
        }
    }

    #[test]
    fn control_flow_trash_restore_and_trashed_edit_refusal() {
        let perms = AgentPermissions {
            can_read: true,
            can_read_sensitive: false,
            can_control: true,
            require_confirmation: true,
        };
        let mut api = demo_api(perms);
        let now = 1_700_000_100;
        assert!(api
            .create_note("Agent note", "hello", None, false, now)
            .is_err());
        let id = api
            .create_note("Agent note", "hello", None, true, now)
            .unwrap();
        api.add_tag(id, "Agent", true, now).unwrap();
        assert_eq!(api.store.note(id).unwrap().tags, vec!["agent".to_string()]);
        api.update_note(id, None, Some("hello world"), true, now)
            .unwrap();
        api.set_pinned(id, true, true, now).unwrap();
        api.trash_note(id, true, now).unwrap();
        assert!(api
            .update_note(id, None, Some("sneaky"), true, now)
            .is_err());
        assert_eq!(api.store.note(id).unwrap().body, "hello world");
        api.restore_note(id, true, now).unwrap();
        assert!(!api.store.note(id).unwrap().trashed);
        let nb = api.create_notebook("Agent NB", true, now).unwrap();
        api.rename_notebook(nb, "Agent Notebook", true, now)
            .unwrap();
        assert!(api.create_note("X", "y", Some(999_999), true, now).is_err());
        assert!(api.audit().len() >= 10);
    }

    #[test]
    fn update_note_rename_rewrites_inbound_links_and_audits_it() {
        let perms = AgentPermissions {
            can_read: true,
            can_read_sensitive: false,
            can_control: true,
            require_confirmation: true,
        };
        let mut api = demo_api(perms);
        let now = 1_700_000_100;
        // Demo seed: Welcome links to [[Weekend groceries (demo)]].
        let groceries = api
            .store
            .notes
            .iter()
            .find(|n| n.title == "Weekend groceries (demo)")
            .map(|n| n.id)
            .unwrap();
        api.update_note(
            groceries,
            Some("Weekend market list (demo)"),
            None,
            true,
            now,
        )
        .unwrap();
        assert!(api
            .store
            .notes
            .iter()
            .any(|n| n.body.contains("[[Weekend market list (demo)]]")));
        assert!(!api
            .store
            .notes
            .iter()
            .any(|n| n.body.contains("[[Weekend groceries (demo)]]")));
        let entry = api
            .audit()
            .iter()
            .rev()
            .find(|e| e.action == "update_note")
            .unwrap();
        assert!(entry.ok);
        assert!(
            entry
                .detail
                .contains("1 inbound link(s) in 1 note(s) rewritten"),
            "audit detail: {}",
            entry.detail
        );
    }

    #[test]
    fn actions_catalog_marks_unavailable_verbs() {
        let api = demo_api(AgentPermissions::default());
        let actions = api.actions();
        let find = |name: &str| actions.iter().find(|a| a.name == name).unwrap();
        assert!(!find("read_note").allowed);
        assert!(!find("purge_note").allowed);
        assert!(!find("export_notes").allowed);
    }

    #[test]
    fn export_notes_is_sensitive_bounded_and_in_band() {
        let now = 1_700_000_100;
        let mut denied = demo_api(AgentPermissions::default());
        assert!(denied.export_notes(None, false, now).is_err());
        let perms = AgentPermissions {
            can_read_sensitive: true,
            ..AgentPermissions::default()
        };
        let mut api = demo_api(perms);
        let (notebooks, notes, truncated) = api.export_notes(None, false, now).unwrap();
        assert!(!notebooks.is_empty());
        assert!(!notes.is_empty());
        assert!(notes.iter().all(|n| !n.trashed));
        assert!(!truncated);
        // Audit carries counts, never bodies.
        let probe: String = notes[0].body.chars().take(24).collect();
        if probe.len() > 8 {
            assert!(api.audit().iter().all(|e| !e.detail.contains(&probe)));
        }
        // Notebook filter restricts the export.
        let nb = notebooks[0].id;
        let (_, filtered, _) = api.export_notes(Some(nb), false, now).unwrap();
        assert!(filtered.iter().all(|n| n.notebook_id == Some(nb)));
    }
}
