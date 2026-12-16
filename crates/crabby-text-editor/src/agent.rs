//! Semantic agent API: a UI-free facade over editor tabs and
//! documents for agents and automation, following the suite
//! pattern (crabby-clock / crabby-clipboard / crabby-notes):
//! explicit permissions, confirmation for state-changing
//! control actions, and an audit entry for every control
//! attempt and every sensitive read, allowed or refused.
//!
//! Privacy: document bodies are the sensitive surface. Tab
//! metadata (title, language, dirty state, line/word counts,
//! caret position) needs only `can_read`; reading text, reading
//! lines and searching inside documents need the separate
//! default-off `can_read_body` grant, so search cannot be used
//! as an oracle for contents. Every body read/search is
//! audited with counts only — audit details never carry
//! document text, search queries or replacement text, which may
//! themselves be secrets.
//!
//! Editing (`can_control`) changes the in-memory document and
//! is undoable through the editor's own undo; it does not
//! touch the filesystem. Writing to disk needs the separate
//! default-off `can_save` grant plus explicit confirmation on
//! every call, and save-as refuses to overwrite an existing
//! file other than the document's own path. Opening a file
//! reads the filesystem, so it needs `can_control` +
//! `can_read_body` and always confirms. Closing a dirty tab
//! always confirms and needs an explicit discard flag.
//! There is no delete/rename/run/format verb.
//!
//! Library facade only, not a network service or MCP endpoint.

use crate::{Document, Editor};
use std::path::{Path, PathBuf};

/// Cap on matches returned by one search.
pub const MAX_MATCHES: usize = 200;
/// Cap on lines returned by one body read.
pub const MAX_LINES: usize = 500;
/// Cap on bytes inserted by one edit.
pub const MAX_INSERT_BYTES: usize = 100 * 1024;
/// Cap on file size `open_path` will load.
pub const MAX_OPEN_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    /// Tab metadata: titles, language, dirty, counts, caret.
    pub can_read: bool,
    /// Document text, lines and in-document search. Separate
    /// from `can_read` on purpose; every body read is audited.
    pub can_read_body: bool,
    /// Edit in memory, tab management, undo/redo.
    pub can_control: bool,
    /// Write documents to disk. Separate from `can_control`;
    /// always requires explicit confirmation.
    pub can_save: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: true,
            can_read_body: false,
            can_control: false,
            can_save: false,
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

/// Tab metadata. No body text, no excerpt.
#[derive(Clone, Debug, PartialEq)]
pub struct TabSummary {
    pub index: usize,
    pub active: bool,
    pub title: String,
    /// Full path for file-backed tabs, `None` for untitled.
    pub path: Option<String>,
    pub language: &'static str,
    pub dirty: bool,
    pub line_count: usize,
    pub word_count: usize,
    pub char_count: usize,
    /// 0-based caret line/column (chars).
    pub caret_line: usize,
    pub caret_col: usize,
    pub has_selection: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchMatch {
    pub tab: usize,
    /// 0-based line/column (chars) of the match start.
    pub line: usize,
    pub col: usize,
    /// The matched line, truncated; body text, only returned
    /// under `can_read_body`.
    pub line_text: String,
}

pub struct AgentApi {
    pub editor: Editor,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(editor: Editor, permissions: AgentPermissions) -> Self {
        Self {
            editor,
            permissions,
            audit: Vec::new(),
        }
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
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

    fn read_gate(&self) -> Result<(), String> {
        if self.permissions.can_read {
            Ok(())
        } else {
            Err("permission denied: agent may not read editor state".into())
        }
    }

    fn summary(&self, index: usize, doc: &Document) -> TabSummary {
        let (caret_line, caret_col) = doc.line_col(doc.cursor);
        TabSummary {
            index,
            active: index == self.editor.active,
            title: doc.title(),
            path: doc.path.as_ref().map(|p| p.display().to_string()),
            language: doc.language().name(),
            dirty: doc.dirty,
            line_count: doc.line_count(),
            word_count: doc.word_count(),
            char_count: doc.text.chars().count(),
            caret_line,
            caret_col,
            has_selection: doc.has_selection(),
        }
    }

    pub fn list_tabs(&self) -> Result<Vec<TabSummary>, String> {
        self.read_gate()?;
        Ok(self
            .editor
            .tabs
            .iter()
            .enumerate()
            .map(|(i, d)| self.summary(i, d))
            .collect())
    }

    fn body_gate(&mut self, action: &str, tab: usize, now: i64) -> Result<(), String> {
        if self.permissions.can_read_body {
            Ok(())
        } else {
            self.log(
                now,
                action,
                format!("refused body access on tab {tab}: no body permission"),
                false,
                "no state changed",
            );
            Err("permission denied: agent may not read document bodies".into())
        }
    }

    fn doc_or_err(&mut self, action: &str, tab: usize, now: i64) -> Result<(), String> {
        if tab < self.editor.tabs.len() {
            Ok(())
        } else {
            self.log(
                now,
                action,
                format!("no tab {tab}"),
                false,
                "no state changed",
            );
            Err(format!("no tab with index {tab}"))
        }
    }

    /// Read a whole document body. Sensitive: audited, counts
    /// only in the audit detail.
    pub fn read_document(&mut self, tab: usize, now: i64) -> Result<String, String> {
        self.body_gate("read_document", tab, now)?;
        self.doc_or_err("read_document", tab, now)?;
        let doc = &self.editor.tabs[tab];
        let (title, words, chars) = (doc.title(), doc.word_count(), doc.text.chars().count());
        let text = doc.text.clone();
        self.log(
            now,
            "read_document",
            format!("read body of tab {tab} {title:?} ({words} words, {chars} chars)"),
            true,
            "read-only",
        );
        Ok(text)
    }

    /// Read up to `count` lines starting at 0-based `start`.
    pub fn read_lines(
        &mut self,
        tab: usize,
        start: usize,
        count: usize,
        now: i64,
    ) -> Result<Vec<String>, String> {
        self.body_gate("read_lines", tab, now)?;
        self.doc_or_err("read_lines", tab, now)?;
        let doc = &self.editor.tabs[tab];
        let title = doc.title();
        let lines: Vec<String> = (start..start.saturating_add(count.clamp(1, MAX_LINES)))
            .take_while(|&i| i < doc.line_count())
            .map(|i| doc.line_text(i).to_string())
            .collect();
        self.log(
            now,
            "read_lines",
            format!(
                "read {} lines from tab {tab} {title:?} at line {start}",
                lines.len()
            ),
            true,
            "read-only",
        );
        Ok(lines)
    }

    /// Search one tab (`Some`) or all tabs (`None`). Needs the
    /// body grant; the query is never written to the audit.
    pub fn search(
        &mut self,
        tab: Option<usize>,
        query: &str,
        case_sensitive: bool,
        whole_word: bool,
        now: i64,
    ) -> Result<Vec<SearchMatch>, String> {
        self.body_gate("search", tab.unwrap_or(usize::MAX), now)?;
        if query.is_empty() {
            self.log(
                now,
                "search",
                "refused empty search query".into(),
                false,
                "no state changed",
            );
            return Err("search query is empty".into());
        }
        if let Some(t) = tab {
            self.doc_or_err("search", t, now)?;
        }
        let tabs: Vec<usize> = match tab {
            Some(t) => vec![t],
            None => (0..self.editor.tabs.len()).collect(),
        };
        let mut out: Vec<SearchMatch> = Vec::new();
        for t in tabs {
            let doc = &self.editor.tabs[t];
            for (start, _end) in doc.find_all(query, case_sensitive, whole_word) {
                if out.len() >= MAX_MATCHES {
                    break;
                }
                let (line, col) = doc.line_col(start);
                let line_text: String = doc.line_text(line).chars().take(200).collect();
                out.push(SearchMatch {
                    tab: t,
                    line,
                    col,
                    line_text,
                });
            }
        }
        self.log(
            now,
            "search",
            format!(
                "searched ({} chars): {} matches returned",
                query.chars().count(),
                out.len()
            ),
            true,
            "read-only",
        );
        Ok(out)
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let p = self.permissions;
        let read_reason = if p.can_read {
            "allowed".to_string()
        } else {
            "permission denied: agent may not read".to_string()
        };
        let body_reason = if p.can_read_body {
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
        let save_reason = if p.can_save {
            "allowed with explicit confirmation on every call".to_string()
        } else {
            "permission denied: saving needs its own grant".to_string()
        };
        let open_allowed = p.can_control && p.can_read_body;
        let info = |name, description, allowed, requires_confirmation, reason: String| ActionInfo {
            name,
            description,
            allowed,
            requires_confirmation,
            reason,
        };
        vec![
            info(
                "list_tabs",
                "List tab metadata (no body text)",
                p.can_read,
                false,
                read_reason,
            ),
            info(
                "read_document",
                "Read one document body (audited)",
                p.can_read_body,
                false,
                body_reason.clone(),
            ),
            info(
                "read_lines",
                "Read a line range (audited)",
                p.can_read_body,
                false,
                body_reason.clone(),
            ),
            info(
                "search",
                "Search document bodies (audited)",
                p.can_read_body,
                false,
                body_reason,
            ),
            info(
                "new_tab",
                "Open a new untitled tab",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "activate_tab",
                "Make a tab active",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "insert_text",
                "Insert text at an offset (in memory, undoable)",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "replace_all",
                "Replace all matches in a tab (in memory, undoable)",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "undo",
                "Undo the last edit in a tab",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "redo",
                "Redo an undone edit in a tab",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "close_tab",
                "Close a tab (dirty tabs need discard + confirmation)",
                p.can_control,
                true,
                if p.can_control {
                    "allowed; dirty tabs always confirm".into()
                } else {
                    control_reason.clone()
                },
            ),
            info(
                "open_path",
                "Open a file into a tab (reads the filesystem)",
                open_allowed,
                true,
                if open_allowed {
                    "allowed with explicit confirmation on every call".into()
                } else {
                    "permission denied: opening files needs control + body grants".into()
                },
            ),
            info(
                "save",
                "Save a tab to its own path",
                p.can_save,
                true,
                save_reason.clone(),
            ),
            info(
                "save_as",
                "Save a tab to a new path (never overwrites another file)",
                p.can_save,
                true,
                save_reason,
            ),
            info(
                "delete_file",
                "Delete a document's file",
                false,
                false,
                "not available to agents: file deletion is user-only".into(),
            ),
            info(
                "rename_file",
                "Rename/move a document's file",
                false,
                false,
                "not available to agents: file moves are user-only".into(),
            ),
            info(
                "run_document",
                "Run/build the open document",
                false,
                false,
                "not available to agents: execution belongs to the terminal facade".into(),
            ),
            info(
                "format_document",
                "Format the document",
                false,
                false,
                "not available to agents: no formatter machinery in this app".into(),
            ),
            info(
                "change_settings",
                "Change editor settings/keybindings",
                false,
                false,
                "not available to agents: settings are user-only".into(),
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

    fn save_gate(&mut self, action: &str, confirmed: bool, now: i64) -> Result<(), String> {
        if !self.permissions.can_save {
            self.log(
                now,
                action,
                "refused: no save permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not save to disk".into());
        }
        if !confirmed {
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

    pub fn new_tab(&mut self, confirmed: bool, now: i64) -> Result<usize, String> {
        self.gate("new_tab", confirmed, now)?;
        let index = self.editor.new_tab();
        self.log(
            now,
            "new_tab",
            format!("opened untitled tab {index}"),
            true,
            "close the tab to undo",
        );
        Ok(index)
    }

    pub fn activate_tab(&mut self, tab: usize, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("activate_tab", confirmed, now)?;
        self.doc_or_err("activate_tab", tab, now)?;
        self.editor.active = tab;
        self.log(
            now,
            "activate_tab",
            format!("tab {tab} active"),
            true,
            "activate another tab to undo",
        );
        Ok(())
    }

    /// Insert `text` at byte `offset` (`None` = caret, replacing
    /// any selection). In memory only; undoable. The inserted
    /// text is never written to the audit.
    pub fn insert_text(
        &mut self,
        tab: usize,
        offset: Option<usize>,
        text: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("insert_text", confirmed, now)?;
        self.doc_or_err("insert_text", tab, now)?;
        if text.len() > MAX_INSERT_BYTES {
            self.log(
                now,
                "insert_text",
                format!("refused insert into tab {tab}: too large"),
                false,
                "no state changed",
            );
            return Err(format!("insert too large (max {MAX_INSERT_BYTES} bytes)"));
        }
        let title = self.editor.tabs[tab].title();
        let doc = &mut self.editor.tabs[tab];
        if let Some(off) = offset {
            doc.move_to(off, false);
        }
        doc.insert(text);
        self.log(
            now,
            "insert_text",
            format!(
                "inserted {} chars into tab {tab} {title:?}",
                text.chars().count()
            ),
            true,
            "undo in the editor to revert",
        );
        Ok(())
    }

    /// Replace every match in a tab as one undo step. Query and
    /// replacement are never written to the audit.
    pub fn replace_all(
        &mut self,
        tab: usize,
        query: &str,
        replacement: &str,
        case_sensitive: bool,
        whole_word: bool,
        confirmed: bool,
        now: i64,
    ) -> Result<usize, String> {
        self.gate("replace_all", confirmed, now)?;
        self.doc_or_err("replace_all", tab, now)?;
        if query.is_empty() {
            self.log(
                now,
                "replace_all",
                format!("refused empty query on tab {tab}"),
                false,
                "no state changed",
            );
            return Err("search query is empty".into());
        }
        let title = self.editor.tabs[tab].title();
        let count =
            self.editor.tabs[tab].replace_all(query, replacement, case_sensitive, whole_word);
        self.log(
            now,
            "replace_all",
            format!("replaced {count} matches in tab {tab} {title:?}"),
            true,
            "undo in the editor to revert",
        );
        Ok(count)
    }

    pub fn undo(&mut self, tab: usize, confirmed: bool, now: i64) -> Result<bool, String> {
        self.gate("undo", confirmed, now)?;
        self.doc_or_err("undo", tab, now)?;
        let done = self.editor.tabs[tab].undo();
        self.log(
            now,
            "undo",
            format!("undo on tab {tab}: {done}"),
            true,
            "redo to reapply",
        );
        Ok(done)
    }

    pub fn redo(&mut self, tab: usize, confirmed: bool, now: i64) -> Result<bool, String> {
        self.gate("redo", confirmed, now)?;
        self.doc_or_err("redo", tab, now)?;
        let done = self.editor.tabs[tab].redo();
        self.log(
            now,
            "redo",
            format!("redo on tab {tab}: {done}"),
            true,
            "undo to revert",
        );
        Ok(done)
    }

    /// Close a tab. A dirty tab needs `discard_dirty` and
    /// explicit confirmation regardless of host settings.
    pub fn close_tab(
        &mut self,
        tab: usize,
        discard_dirty: bool,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        if !self.permissions.can_control {
            self.log(
                now,
                "close_tab",
                "refused: read-only".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent has read-only access".into());
        }
        self.doc_or_err("close_tab", tab, now)?;
        let (title, dirty) = {
            let d = &self.editor.tabs[tab];
            (d.title(), d.dirty)
        };
        if dirty && (!discard_dirty || !confirmed) {
            self.log(
                now,
                "close_tab",
                format!("refused close of dirty tab {tab} {title:?} without discard+confirmation"),
                false,
                "no state changed",
            );
            return Err("tab has unsaved changes; discard and confirmation required".into());
        }
        if self.permissions.require_confirmation && !confirmed {
            self.log(
                now,
                "close_tab",
                "refused: confirmation required".into(),
                false,
                "no state changed",
            );
            return Err("confirmation required for this action".into());
        }
        self.editor.close_tab(tab);
        self.log(
            now,
            "close_tab",
            format!("closed tab {tab} {title:?} (dirty={dirty})"),
            true,
            if dirty {
                "discarded changes cannot be recovered"
            } else {
                "reopen the file to undo"
            },
        );
        Ok(())
    }

    /// Open a file into a tab. Reads the filesystem: needs
    /// `can_control` + `can_read_body` and always confirms.
    pub fn open_path(&mut self, path: &Path, confirmed: bool, now: i64) -> Result<usize, String> {
        if !(self.permissions.can_control && self.permissions.can_read_body) {
            self.log(
                now,
                "open_path",
                "refused: opening files needs control + body grants".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: opening files needs control and body grants".into());
        }
        if !confirmed {
            self.log(
                now,
                "open_path",
                "refused: confirmation required".into(),
                false,
                "no state changed",
            );
            return Err("confirmation required for this action".into());
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match std::fs::metadata(path) {
            Ok(m) if m.is_file() && m.len() <= MAX_OPEN_BYTES => {}
            Ok(m) if m.is_file() => {
                self.log(
                    now,
                    "open_path",
                    format!("refused open of {name:?}: too large"),
                    false,
                    "no state changed",
                );
                return Err(format!(
                    "file too large to open (max {MAX_OPEN_BYTES} bytes)"
                ));
            }
            _ => {
                self.log(
                    now,
                    "open_path",
                    format!("refused open of {name:?}: not a readable file"),
                    false,
                    "no state changed",
                );
                return Err(format!("cannot open {}", path.display()));
            }
        }
        match self.editor.open_path(path.to_path_buf()) {
            Ok(index) => {
                self.log(
                    now,
                    "open_path",
                    format!("opened {name:?} as tab {index}"),
                    true,
                    "close the tab to undo",
                );
                Ok(index)
            }
            Err(e) => {
                self.log(
                    now,
                    "open_path",
                    format!("open of {name:?} failed"),
                    false,
                    "no state changed",
                );
                Err(e)
            }
        }
    }

    /// Save a tab to its own path. Needs `can_save` and
    /// confirmation on every call.
    pub fn save(&mut self, tab: usize, confirmed: bool, now: i64) -> Result<PathBuf, String> {
        self.save_gate("save", confirmed, now)?;
        self.doc_or_err("save", tab, now)?;
        let Some(path) = self.editor.tabs[tab].path.clone() else {
            self.log(
                now,
                "save",
                format!("refused save of untitled tab {tab}: use save_as"),
                false,
                "no state changed",
            );
            return Err("tab has no path yet; use save_as".into());
        };
        self.write_tab(tab, path, "save", now)
    }

    /// Save a tab to `path`. Needs `can_save` and confirmation;
    /// refuses to overwrite an existing file that is not the
    /// tab's own path, and the parent directory must exist.
    pub fn save_as(
        &mut self,
        tab: usize,
        path: &Path,
        confirmed: bool,
        now: i64,
    ) -> Result<PathBuf, String> {
        self.save_gate("save_as", confirmed, now)?;
        self.doc_or_err("save_as", tab, now)?;
        let own = self.editor.tabs[tab].path.clone();
        let same = own.as_deref().is_some_and(|p| {
            std::fs::canonicalize(p).ok() == std::fs::canonicalize(path).ok()
                && std::fs::canonicalize(path).is_ok()
        });
        if path.exists() && !same {
            self.log(
                now,
                "save_as",
                format!("refused save_as from tab {tab}: target exists"),
                false,
                "no state changed",
            );
            return Err("target file already exists; save_as never overwrites another file".into());
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() && !parent.is_dir() {
                self.log(
                    now,
                    "save_as",
                    format!("refused save_as from tab {tab}: parent missing"),
                    false,
                    "no state changed",
                );
                return Err("parent directory does not exist".into());
            }
        }
        self.write_tab(tab, path.to_path_buf(), "save_as", now)
    }

    fn write_tab(
        &mut self,
        tab: usize,
        path: PathBuf,
        action: &str,
        now: i64,
    ) -> Result<PathBuf, String> {
        // Preserve the document's detected encoding + line
        // ending, exactly like the UI save path.
        let (title, (bytes_out, _lossy)) = {
            let d = &self.editor.tabs[tab];
            (d.title(), d.to_bytes())
        };
        match std::fs::write(&path, &bytes_out) {
            Ok(()) => {
                let bytes = bytes_out.len();
                self.editor.tabs[tab].mark_saved(path.clone());
                self.log(
                    now,
                    action,
                    format!("saved tab {tab} {title:?} ({bytes} bytes)"),
                    true,
                    "the previous file contents are not kept by this facade",
                );
                Ok(path)
            }
            Err(e) => {
                self.log(
                    now,
                    action,
                    format!("save of tab {tab} {title:?} failed"),
                    false,
                    "no state changed",
                );
                Err(format!("save failed: {e}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor_with(text: &str) -> Editor {
        let mut e = Editor::new();
        e.tabs[0] = Document::from_path(PathBuf::from("/tmp/notes.txt"), text.to_string());
        e
    }

    #[test]
    fn default_grant_reads_metadata_only() {
        let mut api = AgentApi::new(
            editor_with("the zebraunicorn hides\nsecond line\n"),
            AgentPermissions::default(),
        );
        let now = 1_700_000_100;
        let tabs = api.list_tabs().unwrap();
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].title, "notes.txt");
        assert_eq!(tabs[0].line_count, 3);
        assert!(api.read_document(0, now).is_err());
        assert!(api.read_lines(0, 0, 2, now).is_err());
        assert!(api.search(None, "zebraunicorn", false, false, now).is_err());
        assert!(api.insert_text(0, None, "x", true, now).is_err());
        assert!(api.save(0, true, now).is_err());
        assert!(api.audit().iter().all(|e| !e.ok));
        assert!(api
            .audit()
            .iter()
            .all(|e| !e.detail.contains("zebraunicorn")));
    }

    #[test]
    fn body_grant_reads_and_searches_audited_without_text() {
        let perms = AgentPermissions {
            can_read_body: true,
            ..Default::default()
        };
        let mut api = AgentApi::new(editor_with("alpha zebraunicorn\nbeta\n"), perms);
        let now = 1_700_000_100;
        assert!(api.read_document(0, now).unwrap().contains("zebraunicorn"));
        assert_eq!(
            api.read_lines(0, 1, 1, now).unwrap(),
            vec!["beta".to_string()]
        );
        let hits = api.search(None, "zebraunicorn", false, false, now).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].line, hits[0].col), (0, 6));
        assert!(api.audit().iter().all(|e| e.ok));
        assert!(api
            .audit()
            .iter()
            .all(|e| !e.detail.contains("zebraunicorn")));
    }

    #[test]
    fn edit_flow_is_undoable_and_dirty_close_is_gated() {
        let perms = AgentPermissions {
            can_control: true,
            ..Default::default()
        };
        let mut api = AgentApi::new(editor_with("hello world\n"), perms);
        let now = 1_700_000_100;
        assert!(api.insert_text(0, Some(5), " brave", false, now).is_err());
        api.insert_text(0, Some(5), " brave", true, now).unwrap();
        assert_eq!(api.editor.tabs[0].text, "hello brave world\n");
        assert_eq!(
            api.replace_all(0, "world", "crab", false, false, true, now)
                .unwrap(),
            1
        );
        assert!(api.undo(0, true, now).unwrap());
        assert_eq!(api.editor.tabs[0].text, "hello brave world\n");
        // Dirty tab: no discard / no confirmation both refuse.
        assert!(api.close_tab(0, false, true, now).is_err());
        assert!(api.close_tab(0, true, false, now).is_err());
        api.close_tab(0, true, true, now).unwrap();
        assert_eq!(api.list_tabs().unwrap().len(), 1); // fresh untitled
        assert!(api.audit().iter().all(|e| !e.detail.contains("brave")));
    }

    #[test]
    fn save_needs_its_grant_confirmation_and_never_overwrites_other() {
        let dir = std::env::temp_dir().join(format!("crabby-editor-agent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("out.txt");
        let other = dir.join("other.txt");
        std::fs::write(&other, "keep me").unwrap();
        let perms = AgentPermissions {
            can_save: true,
            require_confirmation: false,
            ..Default::default()
        };
        let mut api = AgentApi::new(editor_with("saved body\n"), perms);
        let now = 1_700_000_100;
        // Confirmation still required even though host disabled it.
        assert!(api.save_as(0, &target, false, now).is_err());
        // Never overwrite another existing file.
        assert!(api.save_as(0, &other, true, now).is_err());
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "keep me");
        api.save_as(0, &target, true, now).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "saved body\n");
        assert!(!api.editor.tabs[0].dirty);
        api.save(0, true, now).unwrap();
        assert!(api.audit().iter().all(|e| !e.detail.contains("saved body")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn actions_catalog_marks_unavailable_verbs() {
        let api = AgentApi::new(editor_with("x"), AgentPermissions::default());
        let actions = api.actions();
        let find = |name: &str| actions.iter().find(|a| a.name == name).unwrap();
        assert!(find("list_tabs").allowed);
        assert!(!find("read_document").allowed);
        assert!(!find("save").allowed && find("save").requires_confirmation);
        assert!(!find("delete_file").allowed);
        assert!(!find("run_document").allowed);
    }
}
