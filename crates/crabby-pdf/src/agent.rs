//! Semantic agent API: a UI-free facade over an open document
//! for agents and automation, following the suite pattern
//! (crabby-paint / crabby-clipboard): explicit permissions,
//! confirmation for destructive/file-writing control actions,
//! and an audit entry for every control attempt and text read.
//!
//! Privacy/safety shape:
//! - Default is read-only metadata (title/pages/outline).
//!   Extracted page text and search snippets are document
//!   content, so they need the separate `can_read_text` grant
//!   and every such read is audited (query length only, never
//!   the query or the text itself).
//! - The PDF file itself is never written. The only file write
//!   is the annotation sidecar, only to the path the host
//!   configured at construction (the agent cannot choose an
//!   arbitrary output path), behind control + confirmation.
//! - Annotation note text never appears in audit details.
//!
//! Library facade only, not a network service / MCP endpoint;
//! see README. A future MCP transport must authenticate the
//! caller and map tools onto these methods, not bypass them.

use std::path::PathBuf;

use crate::annotations::{backup_corrupt_sidecar, AnnotationStore, HighlightColor, PageRect};
use crate::document::Document;
use crate::scan::{DocumentProperties, LinkTarget};
use crate::search::{find_all_capped, SearchHit, SearchOptions};
use crate::view::ViewState;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    pub can_read: bool,
    /// Read extracted page text / search snippets. Separate
    /// from can_read; every such read is audited.
    pub can_read_text: bool,
    pub can_control: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: true,
            can_read_text: false,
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

#[derive(Clone, Debug, PartialEq)]
pub struct DocumentInfo {
    pub title: String,
    pub author: Option<String>,
    pub page_count: usize,
    pub current_page: usize,
    pub summary: String,
    pub searchable_pages: usize,
    pub annotation_count: usize,
    /// Display label of the current page (`/PageLabels`).
    pub current_page_label: String,
    pub link_count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AttachmentInfo {
    pub name: String,
    pub description: Option<String>,
    pub mime: Option<String>,
    pub size: usize,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinkInfo {
    pub index: usize,
    pub page: usize,
    pub page_label: String,
    pub label: String,
    pub target: LinkTarget,
    /// True only for internal page destinations the agent
    /// may follow; external/action targets are report-only.
    pub followable: bool,
}

pub struct AgentApi {
    pub document: Document,
    pub view: ViewState,
    pub annotations: AnnotationStore,
    /// Host-configured sidecar path; `None` = annotations stay
    /// in memory and `save_annotations` is refused.
    sidecar: Option<PathBuf>,
    /// Host reports the sidecar failed to load: saving must
    /// back the unreadable file up first, never clobber it
    /// (same protection as the GUI Ctrl+S path).
    sidecar_load_failed: bool,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(
        document: Document,
        annotations: AnnotationStore,
        sidecar: Option<PathBuf>,
        permissions: AgentPermissions,
    ) -> Self {
        let view = ViewState::new(document.page_count());
        Self {
            document,
            view,
            annotations,
            sidecar,
            sidecar_load_failed: false,
            permissions,
            audit: Vec::new(),
        }
    }

    /// Host: the annotation store came from a sidecar that
    /// failed to load (store started empty). The next
    /// `save_annotations` preserves the unreadable file as
    /// `.corrupt-<unix>` before writing, or refuses.
    pub fn set_sidecar_load_failed(&mut self, failed: bool) {
        self.sidecar_load_failed = failed;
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

    pub fn info(&self) -> Result<DocumentInfo, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the document".into());
        }
        Ok(DocumentInfo {
            title: self.document.title.clone(),
            author: self.document.author.clone(),
            page_count: self.document.page_count(),
            current_page: self.view.page,
            summary: self.document.summary(),
            searchable_pages: self.document.searchable_pages(),
            annotation_count: self.annotations.items.len(),
            current_page_label: self.document.page_label(self.view.page),
            link_count: self.document.links().len(),
        })
    }

    /// Search extracted text. Needs `can_read_text`; audited
    /// with hit count and query length, never the query text.
    pub fn search(&mut self, query: &str, now: i64) -> Result<Vec<SearchHit>, String> {
        if !self.permissions.can_read_text {
            self.log(
                now,
                "search",
                "refused: can_read_text not granted".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: document text needs can_read_text".into());
        }
        if query.is_empty() || query.chars().count() > 200 {
            self.log(
                now,
                "search",
                "refused: bad query length".into(),
                false,
                "no state changed",
            );
            return Err("query must be 1..=200 chars".into());
        }
        let (mut hits, truncated) =
            find_all_capped(self.document.page_texts(), query, SearchOptions::default());
        let total = hits.len();
        hits.truncate(200);
        self.log(
            now,
            "search",
            format!(
                "query {} chars, {total}{} hits ({} returned)",
                query.chars().count(),
                if truncated { "+" } else { "" },
                hits.len()
            ),
            true,
            "document text was disclosed to the agent",
        );
        Ok(hits)
    }

    /// One page of extracted text, capped. Needs
    /// `can_read_text`; audited.
    pub fn page_text(&mut self, page: usize, now: i64) -> Result<String, String> {
        if !self.permissions.can_read_text {
            self.log(
                now,
                "page_text",
                "refused: can_read_text not granted".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: document text needs can_read_text".into());
        }
        if page >= self.document.page_count() {
            self.log(
                now,
                "page_text",
                format!("page {page} out of range"),
                false,
                "no state changed",
            );
            return Err(format!("page {page} out of range"));
        }
        let text: String = self.document.page_text(page).chars().take(20_000).collect();
        self.log(
            now,
            "page_text",
            format!("page {page}, {} chars", text.chars().count()),
            true,
            "document text was disclosed to the agent",
        );
        Ok(text)
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let read_reason = if self.permissions.can_read {
            "allowed".to_string()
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
        let mk = |name, description, allowed, confirmation, reason: String| ActionInfo {
            name,
            description,
            allowed,
            requires_confirmation: confirmation,
            reason,
        };
        vec![
            mk(
                "info",
                "Title/pages/annotation count",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "search",
                "Search extracted text (audited)",
                self.permissions.can_read_text,
                false,
                if self.permissions.can_read_text {
                    "allowed, audited".into()
                } else {
                    "permission denied: needs can_read_text".into()
                },
            ),
            mk(
                "page_text",
                "Read one page of extracted text (audited)",
                self.permissions.can_read_text,
                false,
                if self.permissions.can_read_text {
                    "allowed, audited".into()
                } else {
                    "permission denied: needs can_read_text".into()
                },
            ),
            mk(
                "goto_page",
                "Navigate the view",
                self.permissions.can_control,
                false,
                control_reason.clone(),
            ),
            mk(
                "add_note",
                "Add a sticky note annotation",
                self.permissions.can_control,
                false,
                control_reason.clone(),
            ),
            mk(
                "add_highlight",
                "Add a highlight annotation",
                self.permissions.can_control,
                false,
                control_reason.clone(),
            ),
            mk(
                "properties",
                "Document properties (Info/XMP metadata)",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "list_links",
                "Link annotations and targets (metadata)",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "follow_link",
                "Follow an internal link (external never opened)",
                self.permissions.can_control,
                false,
                control_reason.clone(),
            ),
            mk(
                "goto_label",
                "Navigate by printed page label",
                self.permissions.can_control,
                false,
                control_reason.clone(),
            ),
            mk(
                "remove_annotation",
                "Delete an annotation",
                self.permissions.can_control,
                self.permissions.require_confirmation,
                control_reason.clone(),
            ),
            mk(
                "clear_annotations",
                "Delete all annotations",
                self.permissions.can_control,
                self.permissions.require_confirmation,
                control_reason.clone(),
            ),
            mk(
                "list_attachments",
                "Embedded-file names/sizes (metadata)",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "extract_attachment",
                "Read one embedded file's bytes (audited)",
                self.permissions.can_read_text,
                false,
                if self.permissions.can_read_text {
                    "allowed, audited".into()
                } else {
                    "permission denied: needs can_read_text".into()
                },
            ),
            mk(
                "save_annotations",
                "Write the annotation sidecar file",
                self.permissions.can_control && self.sidecar.is_some(),
                self.permissions.require_confirmation,
                if self.sidecar.is_none() {
                    "no sidecar configured by host".into()
                } else {
                    control_reason
                },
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

    fn gate_control(&mut self, action: &str, now: i64) -> Result<(), String> {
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
        Ok(())
    }

    pub fn goto_page(&mut self, page: usize, now: i64) -> Result<(), String> {
        self.gate_control("goto_page", now)?;
        if page < self.document.page_count() {
            self.view.goto(page);
            self.log(
                now,
                "goto_page",
                format!("page {page}"),
                true,
                "navigate back to undo",
            );
            Ok(())
        } else {
            self.log(
                now,
                "goto_page",
                format!("page {page} out of range"),
                false,
                "no state changed",
            );
            Err(format!("page {page} out of range"))
        }
    }

    /// Add a note. Audit records page + length, never the text.
    pub fn add_note(&mut self, page: usize, text: &str, now: i64) -> Result<u64, String> {
        self.gate_control("add_note", now)?;
        if page >= self.document.page_count() {
            self.log(
                now,
                "add_note",
                format!("page {page} out of range"),
                false,
                "no state changed",
            );
            return Err(format!("page {page} out of range"));
        }
        if text.is_empty() || text.chars().count() > 4_000 {
            self.log(
                now,
                "add_note",
                "refused: bad note length".into(),
                false,
                "no state changed",
            );
            return Err("note must be 1..=4000 chars".into());
        }
        let id = self
            .annotations
            .add_note(page, (36.0, 36.0), text.to_string(), now.max(0) as u64);
        self.log(
            now,
            "add_note",
            format!(
                "annotation {id} on page {page}, {} chars",
                text.chars().count()
            ),
            true,
            "remove_annotation to undo",
        );
        Ok(id)
    }

    pub fn add_highlight(&mut self, page: usize, rect: PageRect, now: i64) -> Result<u64, String> {
        self.gate_control("add_highlight", now)?;
        if page >= self.document.page_count() {
            self.log(
                now,
                "add_highlight",
                format!("page {page} out of range"),
                false,
                "no state changed",
            );
            return Err(format!("page {page} out of range"));
        }
        let id = self.annotations.add_highlight(
            page,
            vec![rect],
            HighlightColor::Yellow,
            None,
            now.max(0) as u64,
        );
        self.log(
            now,
            "add_highlight",
            format!("annotation {id} on page {page}"),
            true,
            "remove_annotation to undo",
        );
        Ok(id)
    }

    pub fn remove_annotation(&mut self, id: u64, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("remove_annotation", confirmed, now)?;
        if self.annotations.remove(id) {
            self.log(
                now,
                "remove_annotation",
                format!("annotation {id}"),
                true,
                "annotation cannot be restored unless the sidecar was saved earlier",
            );
            Ok(())
        } else {
            self.log(
                now,
                "remove_annotation",
                format!("no annotation {id}"),
                false,
                "no state changed",
            );
            Err(format!("no annotation with id {id}"))
        }
    }

    pub fn clear_annotations(&mut self, confirmed: bool, now: i64) -> Result<usize, String> {
        self.gate("clear_annotations", confirmed, now)?;
        let n = self.annotations.items.len();
        self.annotations.items.clear();
        self.log(
            now,
            "clear_annotations",
            format!("removed {n}"),
            true,
            "annotations cannot be restored unless the sidecar was saved earlier",
        );
        Ok(n)
    }

    /// Write the sidecar to the host-configured path only.
    /// The PDF itself is never modified.
    pub fn save_annotations(&mut self, confirmed: bool, now: i64) -> Result<PathBuf, String> {
        self.gate("save_annotations", confirmed, now)?;
        let Some(sidecar) = self.sidecar.clone() else {
            self.log(
                now,
                "save_annotations",
                "refused: no sidecar configured".into(),
                false,
                "no file written",
            );
            return Err("no annotation sidecar configured by host".into());
        };
        let mut backup_note = String::new();
        if self.sidecar_load_failed {
            match backup_corrupt_sidecar(&sidecar, now.max(0) as u64) {
                Ok(Some(backup)) => {
                    backup_note = format!("; unreadable sidecar preserved as {}", backup.display());
                }
                Ok(None) => {
                    backup_note = "; unreadable sidecar had already been removed".into();
                }
                Err(e) => {
                    self.log(
                        now,
                        "save_annotations",
                        format!("refused: corrupt-sidecar backup failed: {e}"),
                        false,
                        "no file written; unreadable sidecar untouched",
                    );
                    return Err(format!(
                        "cannot preserve unreadable sidecar {}: {e}; nothing saved",
                        sidecar.display()
                    ));
                }
            }
        }
        match self.annotations.save(&sidecar, &self.document.title) {
            Ok(()) => {
                self.sidecar_load_failed = false;
                self.log(
                    now,
                    "save_annotations",
                    format!("wrote {}{backup_note}", sidecar.display()),
                    true,
                    "delete the sidecar to undo; PDF was not modified",
                );
                Ok(sidecar)
            }
            Err(e) => {
                self.log(
                    now,
                    "save_annotations",
                    format!("{}: {e}", sidecar.display()),
                    false,
                    "no file written",
                );
                Err(format!("cannot write {}: {e}", sidecar.display()))
            }
        }
    }

    /// Embedded-file metadata (names, sizes, types).
    /// Metadata only: no bytes leave through this call.
    pub fn list_attachments(&self) -> Result<Vec<AttachmentInfo>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the document".into());
        }
        Ok(self
            .document
            .embedded_files()
            .iter()
            .map(|f| AttachmentInfo {
                name: f.name.clone(),
                description: f.description.clone(),
                mime: f.mime.clone(),
                size: f.data.len(),
                error: f.error.clone(),
            })
            .collect())
    }

    /// One embedded file's decoded bytes. Content
    /// disclosure, so it needs `can_read_text` and is
    /// audited (index + byte count, never the name or
    /// contents). No file is written; the caller decides
    /// what to do with the bytes.
    pub fn extract_attachment(&mut self, index: usize, now: i64) -> Result<Vec<u8>, String> {
        if !self.permissions.can_read_text {
            self.log(
                now,
                "extract_attachment",
                "refused: needs can_read_text".into(),
                false,
                "no bytes disclosed",
            );
            return Err("permission denied: needs can_read_text".into());
        }
        let Some(file) = self.document.embedded_files().get(index) else {
            self.log(
                now,
                "extract_attachment",
                format!("index {index} out of range"),
                false,
                "no bytes disclosed",
            );
            return Err(format!("attachment {index} out of range"));
        };
        if let Some(error) = &file.error {
            let error = error.clone();
            self.log(
                now,
                "extract_attachment",
                format!("index {index}: {error}"),
                false,
                "no bytes disclosed",
            );
            return Err(error);
        }
        let data = file.data.clone();
        self.log(
            now,
            "extract_attachment",
            format!("index {index}, {} bytes", data.len()),
            true,
            "bytes disclosed to caller; nothing written",
        );
        Ok(data)
    }

    /// Document properties (metadata, not content).
    pub fn properties(&self) -> Result<DocumentProperties, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the document".into());
        }
        Ok(self.document.properties().clone())
    }

    /// Link annotations with targets. Metadata only; URI
    /// targets are reported, never opened.
    pub fn list_links(&self) -> Result<Vec<LinkInfo>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the document".into());
        }
        let labels = self.document.page_labels();
        Ok(self
            .document
            .links()
            .iter()
            .enumerate()
            .map(|(index, link)| LinkInfo {
                index,
                page: link.page,
                page_label: labels.get(link.page).cloned().unwrap_or_default(),
                label: link.label(&labels),
                followable: matches!(link.target, LinkTarget::Page(_)),
                target: link.target.clone(),
            })
            .collect())
    }

    /// Follow a link by index. Internal destinations move
    /// the view; URI/remote/action/unresolved targets are
    /// refused and audited — the agent facade never opens
    /// external targets or executes document actions.
    pub fn follow_link(&mut self, index: usize, now: i64) -> Result<usize, String> {
        self.gate_control("follow_link", now)?;
        let Some(link) = self.document.links().get(index) else {
            self.log(
                now,
                "follow_link",
                format!("index {index} out of range"),
                false,
                "no state changed",
            );
            return Err(format!("link {index} out of range"));
        };
        match &link.target {
            LinkTarget::Page(page) => {
                let page = *page;
                self.view.goto(page);
                self.log(
                    now,
                    "follow_link",
                    format!("link {index} to page {page}"),
                    true,
                    "navigate back to undo",
                );
                Ok(page)
            }
            other => {
                let kind = match other {
                    LinkTarget::Uri(_) => "URI",
                    LinkTarget::Remote { .. } => "remote-document",
                    LinkTarget::Action(_) => "document-action",
                    LinkTarget::NamedUnresolved(_) => "unresolved named",
                    LinkTarget::Unresolved(_) => "unresolved",
                    LinkTarget::Page(_) => unreachable!(),
                };
                self.log(
                    now,
                    "follow_link",
                    format!("refused: link {index} is a {kind} target"),
                    false,
                    "no state changed; external targets are never opened by the agent",
                );
                Err(format!("link {index} is a {kind} target; not followed"))
            }
        }
    }

    /// Navigate by printed page label ("iii", "A-3").
    pub fn goto_label(&mut self, label: &str, now: i64) -> Result<usize, String> {
        self.gate_control("goto_label", now)?;
        match self.document.page_for_label(label) {
            Some(page) => {
                self.view.goto(page);
                self.log(
                    now,
                    "goto_label",
                    format!("page {page}"),
                    true,
                    "navigate back to undo",
                );
                Ok(page)
            }
            None => {
                self.log(
                    now,
                    "goto_label",
                    "unknown label".into(),
                    false,
                    "no state changed",
                );
                Err(format!("no page labelled {label:?}"))
            }
        }
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_needs_separate_grant_and_is_audited() {
        let mut api = AgentApi::new(
            Document::sample(),
            AnnotationStore::new(),
            None,
            AgentPermissions::default(),
        );
        assert_eq!(api.info().unwrap().page_count, 3);
        assert!(api.search("crabby", 100).is_err());
        assert!(api.page_text(0, 101).is_err());
        assert!(api.add_note(0, "hi", 102).is_err());
        assert_eq!(api.audit().len(), 3);
        assert!(api.audit().iter().all(|e| !e.ok));
    }

    #[test]
    fn control_flow_and_sidecar_save() {
        let dir =
            std::env::temp_dir().join(format!("crabby-pdf-agent-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let sidecar = dir.join("doc.pdf.crabby.json");
        let perms = AgentPermissions {
            can_read: true,
            can_read_text: true,
            can_control: true,
            require_confirmation: true,
        };
        let mut api = AgentApi::new(
            Document::sample(),
            AnnotationStore::new(),
            Some(sidecar.clone()),
            perms,
        );
        let _ = api.search("the", 200).unwrap();
        assert!(api.audit().last().unwrap().detail.contains("hits"));
        let id = api.add_note(0, "secret note text", 201).unwrap();
        // Note text never lands in the audit trail.
        assert!(!api.audit().last().unwrap().detail.contains("secret"));
        assert!(api.save_annotations(false, 202).is_err());
        api.save_annotations(true, 203).unwrap();
        assert!(sidecar.exists());
        assert!(api.remove_annotation(id, false, 204).is_err());
        api.remove_annotation(id, true, 205).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attachments_metadata_free_bytes_gated() {
        let doc = Document::open_bytes(&crate::sample::attachments_sample_pdf()).unwrap();
        let mut api = AgentApi::new(
            doc,
            AnnotationStore::new(),
            None,
            AgentPermissions::default(),
        );
        let listed = api.list_attachments().unwrap();
        assert_eq!(listed.len(), 3);
        assert!(listed.iter().all(|a| a.error.is_none() && a.size > 0));
        // Bytes are content: refused without can_read_text.
        assert!(api.extract_attachment(0, 100).is_err());
        api.permissions.can_read_text = true;
        let bytes = api.extract_attachment(0, 101).unwrap();
        assert!(!bytes.is_empty());
        assert!(api.extract_attachment(99, 102).is_err());
        assert_eq!(api.audit().len(), 3);
        // Audit never carries names or contents.
        assert!(api
            .audit()
            .iter()
            .all(|e| !e.detail.contains("notes") && !e.detail.contains("crabs")));
    }
    #[test]
    fn links_properties_and_label_navigation() {
        let doc = Document::open_bytes(&crate::sample::links_sample_pdf()).unwrap();
        let mut api = AgentApi::new(
            doc,
            AnnotationStore::new(),
            None,
            AgentPermissions {
                can_read: true,
                can_read_text: false,
                can_control: true,
                require_confirmation: true,
            },
        );
        let names: Vec<&str> = api.actions().iter().map(|a| a.name).collect();
        for verb in [
            "add_highlight",
            "properties",
            "list_links",
            "follow_link",
            "goto_label",
        ] {
            assert!(names.contains(&verb), "missing {verb} in {names:?}");
        }
        assert_eq!(api.info().unwrap().current_page_label, "i");
        assert_eq!(api.info().unwrap().link_count, 5);
        assert_eq!(
            api.properties().unwrap().subject.as_deref(),
            Some("Page labels, links and properties")
        );
        let links = api.list_links().unwrap();
        assert!(links[0].followable && !links[1].followable);
        assert_eq!(api.follow_link(0, 100).unwrap(), 2);
        assert_eq!(api.view.page, 2);
        // URI / script / unresolved are refused, audited.
        assert!(api.follow_link(1, 101).is_err());
        assert!(api.follow_link(3, 102).is_err());
        assert!(api.follow_link(99, 103).is_err());
        assert_eq!(api.goto_label("ii", 104).unwrap(), 1);
        assert!(api.goto_label("zzz", 105).is_err());
    }

    #[test]
    fn save_annotations_preserves_corrupt_sidecar() {
        let dir =
            std::env::temp_dir().join(format!("crabby-pdf-agent-corrupt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sidecar = dir.join("doc.pdf.crabby.json");
        let corrupt: &[u8] = b"{corrupt sidecar, do not lose me";
        std::fs::write(&sidecar, corrupt).unwrap();
        let mut api = AgentApi::new(
            Document::sample(),
            AnnotationStore::new(),
            Some(sidecar.clone()),
            AgentPermissions {
                can_read: true,
                can_read_text: false,
                can_control: true,
                require_confirmation: false,
            },
        );
        api.set_sidecar_load_failed(true);
        api.add_note(0, "fresh note", 500).unwrap();
        api.save_annotations(true, 501).unwrap();
        let backup = dir.join("doc.pdf.crabby.json.corrupt-501");
        assert_eq!(
            std::fs::read(&backup).unwrap(),
            corrupt,
            "corrupt sidecar preserved byte-identical"
        );
        assert_ne!(std::fs::read(&sidecar).unwrap(), corrupt);
        assert!(api.audit().last().unwrap().detail.contains("preserved"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
