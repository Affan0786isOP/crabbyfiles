//! Agent semantic API facade for Crabby Text Editor.
//!
//! Suite pattern (see `docs/AGENT_API_TTEV.md`): default read-only
//! (document metadata only), honest [`AgentTextEditor::actions`]
//! catalog, confirmation on save-overwrite, audit ring for every
//! attempt with no document content in it (byte counts and hashes
//! only).
//!
//! - Reading content is default-off (`can_read_content`) and capped:
//!   open documents are exactly where secrets-in-progress live.
//! - Editing is default-off (`can_write`). In-memory edits go
//!   through the document's own undoable insert path, so the user
//!   can undo an agent edit; they need no confirmation.
//! - Saving overwrites the file on disk, so it always requires
//!   confirmation on top of `can_write`. Untitled documents cannot
//!   be saved through the facade (no save-as verb: choosing a new
//!   path is a user decision), and there is no delete/close verb —
//!   closing a dirty tab discards work.
//! - There is no open-file verb: that would let an agent read
//!   arbitrary paths, bypassing `can_read_content`'s intent.
//!
//! Confirmation is caller-asserted (`confirmed: bool`), a placeholder
//! for a host-issued token; before any MCP/external transport, the
//! host must mint/verify confirmation itself.

use crate::Editor;
use std::path::PathBuf;

pub const MAX_READ_BYTES: usize = 64 * 1024;
pub const MAX_EDIT_BYTES: usize = 64 * 1024;
const AUDIT_CAP: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentError {
    PermissionDenied(&'static str),
    ConfirmationRequired(&'static str),
    Unavailable(&'static str),
    NotFound(&'static str),
    Invalid(String),
    Io(String),
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AgentError::PermissionDenied(w) => write!(f, "permission denied: {w}"),
            AgentError::ConfirmationRequired(w) => write!(f, "confirmation required: {w}"),
            AgentError::Unavailable(w) => write!(f, "unavailable: {w}"),
            AgentError::NotFound(w) => write!(f, "not found: {w}"),
            AgentError::Invalid(m) | AgentError::Io(m) => write!(f, "{m}"),
        }
    }
}
impl std::error::Error for AgentError {}
pub type AgentResult<T> = Result<T, AgentError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk {
    Read,
    SensitiveRead,
    Control,
    Destructive,
    Execute,
}

#[derive(Clone, Copy, Debug)]
pub struct AgentAction {
    pub name: &'static str,
    pub description: &'static str,
    pub risk: Risk,
    pub available: bool,
    pub requires_permission: Option<&'static str>,
    pub requires_confirmation: bool,
}

/// Private fields, explicit grants; only metadata read defaults on.
#[derive(Clone, Debug)]
pub struct AgentPermissions {
    can_read_metadata: bool,
    can_read_content: bool,
    can_write: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read_metadata: true,
            can_read_content: false,
            can_write: false,
        }
    }
}

impl AgentPermissions {
    pub fn read_only() -> Self {
        Self::default()
    }
    pub fn grant_read_content(mut self) -> Self {
        self.can_read_content = true;
        self
    }
    pub fn grant_write(mut self) -> Self {
        self.can_write = true;
        self
    }
    pub fn can_read_content(&self) -> bool {
        self.can_read_content
    }
    pub fn can_write(&self) -> bool {
        self.can_write
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    pub seq: u64,
    pub action: &'static str,
    pub outcome: &'static str,
    /// Indices, byte counts, hashes — never document text.
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentInfo {
    pub index: usize,
    pub title: String,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    pub active: bool,
    pub language: &'static str,
    pub line_count: usize,
    pub byte_len: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentChunk {
    pub text: String,
    pub total_bytes: usize,
    pub truncated: bool,
}

pub struct AgentTextEditor {
    perms: AgentPermissions,
    audit: Vec<AuditEntry>,
    seq: u64,
}

impl Default for AgentTextEditor {
    fn default() -> Self {
        Self::new(AgentPermissions::default())
    }
}

impl AgentTextEditor {
    pub fn new(perms: AgentPermissions) -> Self {
        Self {
            perms,
            audit: Vec::new(),
            seq: 0,
        }
    }

    pub fn permissions(&self) -> &AgentPermissions {
        &self.perms
    }

    pub fn audit_log(&self) -> &[AuditEntry] {
        &self.audit
    }

    fn record(&mut self, action: &'static str, outcome: &'static str, detail: String) {
        self.seq += 1;
        if self.audit.len() >= AUDIT_CAP {
            self.audit.remove(0);
        }
        self.audit.push(AuditEntry {
            seq: self.seq,
            action,
            outcome,
            detail,
        });
    }

    pub fn actions(&self) -> Vec<AgentAction> {
        use Risk::*;
        vec![
            AgentAction {
                name: "editor.list_documents",
                description: "List open documents (title, path, dirty, language, size)",
                risk: Read,
                available: true,
                requires_permission: Some("can_read_metadata"),
                requires_confirmation: false,
            },
            AgentAction {
                name: "editor.read_content",
                description: "Read document text from a byte offset, capped",
                risk: SensitiveRead,
                available: true,
                requires_permission: Some("can_read_content"),
                requires_confirmation: false,
            },
            AgentAction {
                name: "editor.replace_range",
                description: "Replace a byte range in memory (undoable by the user)",
                risk: Control,
                available: true,
                requires_permission: Some("can_write"),
                requires_confirmation: false,
            },
            AgentAction {
                name: "editor.save_document",
                description: "Overwrite the document's file on disk",
                risk: Destructive,
                available: true,
                requires_permission: Some("can_write"),
                requires_confirmation: true,
            },
            AgentAction {
                name: "editor.open_file",
                description: "Open an arbitrary path — not exposed (would bypass content gating)",
                risk: SensitiveRead,
                available: false,
                requires_permission: None,
                requires_confirmation: false,
            },
            AgentAction {
                name: "editor.save_as",
                description: "Save to a new path — not exposed; path choice is the user's",
                risk: Destructive,
                available: false,
                requires_permission: None,
                requires_confirmation: true,
            },
            AgentAction {
                name: "editor.close_document",
                description: "Close a tab — not exposed (discards unsaved work)",
                risk: Destructive,
                available: false,
                requires_permission: None,
                requires_confirmation: true,
            },
            AgentAction {
                name: "editor.delete_file",
                description: "Delete a file — no such verb exists in this facade",
                risk: Destructive,
                available: false,
                requires_permission: None,
                requires_confirmation: true,
            },
        ]
    }

    fn require_metadata(&mut self, action: &'static str) -> AgentResult<()> {
        if self.perms.can_read_metadata {
            Ok(())
        } else {
            self.record(action, "denied", "can_read_metadata not granted".into());
            Err(AgentError::PermissionDenied("can_read_metadata"))
        }
    }

    pub fn list_documents(&mut self, editor: &Editor) -> AgentResult<Vec<DocumentInfo>> {
        self.require_metadata("editor.list_documents")?;
        let out: Vec<DocumentInfo> = editor
            .tabs
            .iter()
            .enumerate()
            .map(|(index, doc)| DocumentInfo {
                index,
                title: doc.title(),
                path: doc.path.clone(),
                dirty: doc.dirty,
                active: index == editor.active,
                language: doc.language().name(),
                line_count: doc.line_count(),
                byte_len: doc.text.len(),
            })
            .collect();
        self.record(
            "editor.list_documents",
            "ok",
            format!("documents={}", out.len()),
        );
        Ok(out)
    }

    /// Text from byte `offset` (snapped back to a char boundary),
    /// at most [`MAX_READ_BYTES`]. Audit records counts only.
    pub fn read_content(
        &mut self,
        editor: &Editor,
        index: usize,
        offset: usize,
        max_bytes: usize,
    ) -> AgentResult<ContentChunk> {
        const ACTION: &str = "editor.read_content";
        if !self.perms.can_read_content {
            self.record(ACTION, "denied", format!("index={index}"));
            return Err(AgentError::PermissionDenied("can_read_content"));
        }
        let Some(doc) = editor.tabs.get(index) else {
            self.record(ACTION, "error", format!("index={index} not found"));
            return Err(AgentError::NotFound("document index"));
        };
        let total = doc.text.len();
        let mut start = offset.min(total);
        while start > 0 && !doc.text.is_char_boundary(start) {
            start -= 1;
        }
        let cap = max_bytes.clamp(1, MAX_READ_BYTES);
        let mut end = (start + cap).min(total);
        while end > start && !doc.text.is_char_boundary(end) {
            end -= 1;
        }
        let chunk = ContentChunk {
            text: doc.text[start..end].to_string(),
            total_bytes: total,
            truncated: end < total,
        };
        self.record(
            ACTION,
            "ok",
            format!("index={index} offset={start} bytes={}", end - start),
        );
        Ok(chunk)
    }

    /// Replace byte range `start..end` with `text` in memory, via
    /// the document's undoable insert (the user can undo it). Moves
    /// that document's caret to the edit point. Does not save.
    pub fn replace_range(
        &mut self,
        editor: &mut Editor,
        index: usize,
        start: usize,
        end: usize,
        text: &str,
    ) -> AgentResult<()> {
        const ACTION: &str = "editor.replace_range";
        let detail = format!(
            "index={index} range={start}..{end} insert_bytes={} insert_hash={:016x}",
            text.len(),
            fnv1a(text.as_bytes())
        );
        if !self.perms.can_write {
            self.record(ACTION, "denied", detail);
            return Err(AgentError::PermissionDenied("can_write"));
        }
        if text.len() > MAX_EDIT_BYTES {
            self.record(ACTION, "denied", detail);
            return Err(AgentError::Invalid(format!(
                "edit exceeds {MAX_EDIT_BYTES} bytes; split it"
            )));
        }
        let Some(doc) = editor.tabs.get_mut(index) else {
            self.record(ACTION, "error", detail);
            return Err(AgentError::NotFound("document index"));
        };
        if start > end
            || end > doc.text.len()
            || !doc.text.is_char_boundary(start)
            || !doc.text.is_char_boundary(end)
        {
            self.record(ACTION, "denied", detail);
            return Err(AgentError::Invalid(
                "range out of bounds or not on char boundaries".into(),
            ));
        }
        // Select the range, then insert replaces the selection and
        // snapshots for undo (Document::insert semantics).
        doc.move_to(start, false);
        doc.move_to(end, true);
        doc.insert(text);
        self.record(ACTION, "ok", detail);
        Ok(())
    }

    /// Overwrite the document's existing file. Always confirmed;
    /// untitled documents are refused (no save-as verb).
    pub fn save_document(
        &mut self,
        editor: &mut Editor,
        index: usize,
        confirmed: bool,
    ) -> AgentResult<PathBuf> {
        const ACTION: &str = "editor.save_document";
        if !self.perms.can_write {
            self.record(ACTION, "denied", format!("index={index}"));
            return Err(AgentError::PermissionDenied("can_write"));
        }
        if !confirmed {
            self.record(ACTION, "denied", format!("index={index} unconfirmed"));
            return Err(AgentError::ConfirmationRequired("editor.save_document"));
        }
        let Some(doc) = editor.tabs.get(index) else {
            self.record(ACTION, "error", format!("index={index} not found"));
            return Err(AgentError::NotFound("document index"));
        };
        let Some(path) = doc.path.clone() else {
            self.record(ACTION, "denied", format!("index={index} untitled"));
            return Err(AgentError::Unavailable(
                "untitled document: save-as is not exposed to agents",
            ));
        };
        let bytes = doc.text.len();
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match std::fs::write(&path, &doc.text) {
            Ok(()) => {
                editor.tabs[index].mark_saved(path.clone());
                self.record(
                    ACTION,
                    "ok",
                    format!("index={index} file={file_name} bytes={bytes}"),
                );
                Ok(path)
            }
            Err(e) => {
                self.record(ACTION, "error", format!("index={index} file={file_name}"));
                Err(AgentError::Io(format!("save failed: {e}")))
            }
        }
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;

    fn editor_with(text: &str) -> Editor {
        let mut editor = Editor::new();
        editor.tabs[0] = Document::from_path(PathBuf::from("/tmp/notes.txt"), text.into());
        editor
    }

    #[test]
    fn default_metadata_only() {
        let mut agent = AgentTextEditor::default();
        let editor = editor_with("secret draft");
        let docs = agent.list_documents(&editor).unwrap();
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].title, "notes.txt");
        assert!(!docs[0].dirty);
        assert_eq!(
            agent.read_content(&editor, 0, 0, 100),
            Err(AgentError::PermissionDenied("can_read_content"))
        );
        let delete = agent
            .actions()
            .into_iter()
            .find(|a| a.name == "editor.delete_file")
            .unwrap();
        assert!(!delete.available);
    }

    #[test]
    fn read_content_capped_and_audited_without_text() {
        let mut agent = AgentTextEditor::new(AgentPermissions::default().grant_read_content());
        let editor = editor_with(&"x".repeat(MAX_READ_BYTES + 10));
        let chunk = agent.read_content(&editor, 0, 0, usize::MAX).unwrap();
        assert_eq!(chunk.text.len(), MAX_READ_BYTES);
        assert!(chunk.truncated);
        assert!(agent
            .audit_log()
            .iter()
            .all(|e| e.detail.len() < 80 && !e.detail.contains("xxxx")));
    }

    #[test]
    fn edit_needs_write_and_is_undoable() {
        let mut editor = editor_with("hello world");
        let mut agent = AgentTextEditor::default();
        assert!(matches!(
            agent.replace_range(&mut editor, 0, 6, 11, "crab"),
            Err(AgentError::PermissionDenied("can_write"))
        ));
        let mut agent = AgentTextEditor::new(AgentPermissions::default().grant_write());
        assert!(matches!(
            agent.replace_range(&mut editor, 0, 6, 99, "crab"),
            Err(AgentError::Invalid(_))
        ));
        agent.replace_range(&mut editor, 0, 6, 11, "crab").unwrap();
        assert_eq!(editor.tabs[0].text, "hello crab");
        assert!(editor.tabs[0].dirty);
        assert!(editor.tabs[0].undo());
        assert_eq!(editor.tabs[0].text, "hello world");
    }

    #[test]
    fn save_needs_confirmation_and_path() {
        let dir = std::env::temp_dir().join(format!("crabby-agent-editor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("doc.txt");
        std::fs::write(&file, "old").unwrap();
        let mut editor = Editor::new();
        editor.tabs[0] = Document::from_path(file.clone(), "new text".into());
        editor.tabs[0].dirty = true;

        let mut agent = AgentTextEditor::new(AgentPermissions::default().grant_write());
        assert!(matches!(
            agent.save_document(&mut editor, 0, false),
            Err(AgentError::ConfirmationRequired(_))
        ));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "old");
        agent.save_document(&mut editor, 0, true).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new text");
        assert!(!editor.tabs[0].dirty);

        // Untitled: honestly unavailable, never a guessed path.
        let mut editor = Editor::new();
        assert!(matches!(
            agent.save_document(&mut editor, 0, true),
            Err(AgentError::Unavailable(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
