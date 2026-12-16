//! Semantic agent API: a UI-free facade over an opened archive
//! for agents and automation, following the suite pattern
//! (crabby-paint / crabby-clipboard): explicit permissions,
//! confirmation for destructive control actions, and an audit
//! entry for every control attempt and content read.
//!
//! Safety shape (extraction is the destructive surface here):
//! - Default is read-only listing/integrity. Entry *contents*
//!   need the separate `can_read_content` grant, are size-capped,
//!   and every read is audited.
//! - Extract/create destinations must lie inside a host-granted
//!   root (`allowed_root`); with no root granted both are
//!   refused outright, so an agent cannot pick arbitrary paths.
//! - `Overwrite::Replace` additionally needs the separate
//!   `can_overwrite` grant. The default extract mode is `Skip`.
//! - Underneath, `ArchiveDoc::extract` preflights everything
//!   (path-slip, links, duplicates, planted symlinks, bomb
//!   budget) and writes through core's contained extraction;
//!   `DropQueue::create_file` refuses to overwrite anything.
//!
//! Library facade only, not a network service / MCP endpoint;
//! see README. A future MCP transport must authenticate the
//! caller and map tools onto these methods, not bypass them.

use std::path::{Component, Path, PathBuf};

use crate::probe::ArchiveProbe;
use crate::{
    ArchiveDoc, CreateSpec, DropQueue, EntryView, ExtractReport, IntegrityReport, Overwrite,
    SortKey,
};

/// Cap for `read_entry` through the agent facade.
pub const MAX_AGENT_ENTRY_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    pub can_read: bool,
    /// Read entry contents into memory. Separate grant; audited.
    pub can_read_content: bool,
    pub can_control: bool,
    /// Allow `Overwrite::Replace` extraction. Separate grant:
    /// replacing existing files is the destructive case.
    pub can_overwrite: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: true,
            can_read_content: false,
            can_control: false,
            can_overwrite: false,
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

pub struct AgentApi {
    pub doc: ArchiveDoc,
    pub queue: DropQueue,
    /// Host-granted root for extract/create destinations.
    allowed_root: Option<PathBuf>,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
}

/// Lexically absolutize (fold `.`/`..` without touching the
/// filesystem) for the allowed-root check. Symlink components
/// inside the destination are refused later by contained
/// extraction; a symlinked root itself is the host's choice.
fn absolute_lexical(p: &Path) -> PathBuf {
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(p)
    };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

impl AgentApi {
    pub fn new(
        doc: ArchiveDoc,
        allowed_root: Option<PathBuf>,
        permissions: AgentPermissions,
    ) -> Self {
        Self {
            doc,
            queue: DropQueue::new(),
            allowed_root,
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

    pub fn list(&self, query: &str) -> Result<Vec<EntryView>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the archive".into());
        }
        let mut entries = self.doc.visible_entries(query, SortKey::ArchiveOrder);
        entries.truncate(1000);
        Ok(entries)
    }

    /// Structural probe of the opened archive (ZIP64, split
    /// volumes, TAR variant, encryption counts). Read-only.
    pub fn probe(&self) -> Result<ArchiveProbe, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the archive".into());
        }
        Ok(self.doc.probe.clone())
    }

    pub fn test_integrity(&self) -> Result<IntegrityReport, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the archive".into());
        }
        Ok(self.doc.test_integrity())
    }

    /// Read one entry's contents (capped, audited).
    pub fn read_entry(&mut self, index: usize, now: i64) -> Result<Vec<u8>, String> {
        if !self.permissions.can_read_content {
            self.log(
                now,
                "read_entry",
                "refused: can_read_content not granted".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: entry contents need can_read_content".into());
        }
        let Some((name, size)) = self
            .doc
            .entries
            .get(index)
            .map(|e| (e.name.clone(), e.size))
        else {
            self.log(
                now,
                "read_entry",
                format!("no entry {index}"),
                false,
                "no state changed",
            );
            return Err(format!("no entry with index {index}"));
        };
        if size > MAX_AGENT_ENTRY_BYTES {
            self.log(
                now,
                "read_entry",
                format!("entry {index} is {size} bytes, over agent cap"),
                false,
                "no state changed",
            );
            return Err(format!(
                "entry is {size} bytes; agent read cap is {MAX_AGENT_ENTRY_BYTES}"
            ));
        }
        match self.doc.read_entry(index) {
            Ok(bytes) => {
                self.log(
                    now,
                    "read_entry",
                    format!("{name:?}, {} bytes", bytes.len()),
                    true,
                    "entry content was disclosed to the agent",
                );
                Ok(bytes)
            }
            Err(e) => {
                self.log(
                    now,
                    "read_entry",
                    format!("{name:?}: {e}"),
                    false,
                    "no state changed",
                );
                Err(e.to_string())
            }
        }
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let read_reason = if self.permissions.can_read {
            "allowed".to_string()
        } else {
            "permission denied: agent may not read".to_string()
        };
        let control_reason = if !self.permissions.can_control {
            "permission denied: agent has read-only access".to_string()
        } else if self.allowed_root.is_none() {
            "permission denied: no allowed_root granted by host".to_string()
        } else if self.permissions.require_confirmation {
            "allowed with explicit confirmation, inside allowed_root".to_string()
        } else {
            "allowed inside allowed_root".to_string()
        };
        let control_allowed = self.permissions.can_control && self.allowed_root.is_some();
        let mk = |name, description, allowed, confirmation, reason: String| ActionInfo {
            name,
            description,
            allowed,
            requires_confirmation: confirmation,
            reason,
        };
        vec![
            mk(
                "list",
                "List entries",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "probe",
                "Structural probe (ZIP64/split/TAR variant/encryption)",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "test_integrity",
                "Decode-check every entry",
                self.permissions.can_read,
                false,
                read_reason,
            ),
            mk(
                "read_entry",
                "Read entry contents (capped, audited)",
                self.permissions.can_read_content,
                false,
                if self.permissions.can_read_content {
                    "allowed, audited".into()
                } else {
                    "permission denied: needs can_read_content".into()
                },
            ),
            mk(
                "extract",
                "Extract entries under allowed_root (Skip/Fail)",
                control_allowed,
                self.permissions.require_confirmation,
                control_reason.clone(),
            ),
            mk(
                "extract_replace",
                "Extract replacing existing files",
                control_allowed && self.permissions.can_overwrite,
                self.permissions.require_confirmation,
                if !self.permissions.can_overwrite {
                    "permission denied: replacing needs can_overwrite".into()
                } else {
                    control_reason.clone()
                },
            ),
            mk(
                "create_archive",
                "Create a new archive file under allowed_root (never overwrites)",
                control_allowed,
                self.permissions.require_confirmation,
                control_reason,
            ),
        ]
    }

    fn gate_dest(
        &mut self,
        action: &str,
        dest: &Path,
        confirmed: bool,
        now: i64,
    ) -> Result<PathBuf, String> {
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
        let Some(root) = &self.allowed_root else {
            self.log(
                now,
                action,
                "refused: no allowed_root granted".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: no allowed_root granted by host".into());
        };
        let root_abs = absolute_lexical(root);
        let dest_abs = absolute_lexical(dest);
        if !dest_abs.starts_with(&root_abs) {
            self.log(
                now,
                action,
                format!(
                    "refused: {} is outside allowed_root {}",
                    dest.display(),
                    root.display()
                ),
                false,
                "no state changed",
            );
            return Err(format!(
                "destination {} is outside the granted root",
                dest.display()
            ));
        }
        Ok(dest_abs)
    }

    /// Extract `indices` (or all when `None`) under `dest`,
    /// which must be inside the granted root. `Replace` needs
    /// `can_overwrite` on top of control + confirmation.
    pub fn extract(
        &mut self,
        indices: Option<&[usize]>,
        dest: &Path,
        overwrite: Overwrite,
        confirmed: bool,
        now: i64,
    ) -> Result<ExtractReport, String> {
        let action = if overwrite == Overwrite::Replace {
            "extract_replace"
        } else {
            "extract"
        };
        let dest = self.gate_dest(action, dest, confirmed, now)?;
        if overwrite == Overwrite::Replace && !self.permissions.can_overwrite {
            self.log(
                now,
                action,
                "refused: can_overwrite not granted".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: replacing files needs can_overwrite".into());
        }
        let result = match indices {
            Some(idxs) => self.doc.extract(idxs, &dest, overwrite),
            None => self.doc.extract_all(&dest, overwrite),
        };
        match result {
            Ok(report) => {
                self.log(
                    now,
                    action,
                    format!(
                        "{} files ({} bytes) to {}, {} skipped",
                        report.written.len(),
                        report.bytes_written,
                        dest.display(),
                        report.skipped.len()
                    ),
                    true,
                    "delete the extracted files to undo; replaced files cannot be restored",
                );
                Ok(report)
            }
            Err(e) => {
                self.log(now, action, format!("{}: {e}", dest.display()), false, "extraction preflight writes nothing on refusal; a mid-write I/O error may leave earlier files");
                Err(e.to_string())
            }
        }
    }

    /// Queue `paths` and create a new archive at `out` (inside
    /// the granted root). Never overwrites an existing file.
    pub fn create_archive(
        &mut self,
        paths: &[PathBuf],
        out: &Path,
        spec: CreateSpec,
        confirmed: bool,
        now: i64,
    ) -> Result<u64, String> {
        let out = self.gate_dest("create_archive", out, confirmed, now)?;
        if paths.is_empty() || paths.len() > 1000 {
            self.log(
                now,
                "create_archive",
                format!("bad path count {}", paths.len()),
                false,
                "no state changed",
            );
            return Err("create_archive needs 1..=1000 paths".into());
        }
        let mut queue = DropQueue::new();
        queue.add_paths(paths);
        match queue.create_file(spec, &out) {
            Ok((bytes, warnings)) => {
                self.log(
                    now,
                    "create_archive",
                    format!(
                        "wrote {} ({bytes} bytes, {} warnings)",
                        out.display(),
                        warnings.len()
                    ),
                    true,
                    "delete the created archive to undo",
                );
                Ok(bytes)
            }
            Err(e) => {
                self.log(
                    now,
                    "create_archive",
                    format!("{}: {e}", out.display()),
                    false,
                    "no file written (existing files are never overwritten)",
                );
                Err(e.to_string())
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
    use crate::sample_archive;

    fn tempdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-archive-agent-test-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn read_only_default() {
        let mut api = AgentApi::new(sample_archive(), None, AgentPermissions::default());
        assert!(!api.list("").unwrap().is_empty());
        assert!(api.test_integrity().is_ok());
        assert!(api.read_entry(0, 100).is_err());
        assert!(api
            .extract(None, Path::new("/tmp/x"), Overwrite::Skip, true, 101)
            .is_err());
        assert_eq!(api.audit().len(), 2);
    }

    #[test]
    fn extract_confined_and_replace_gated() {
        let root = tempdir("root");
        let perms = AgentPermissions {
            can_read: true,
            can_read_content: true,
            can_control: true,
            can_overwrite: false,
            require_confirmation: true,
        };
        let mut api = AgentApi::new(sample_archive(), Some(root.clone()), perms);
        // Outside the granted root: refused even confirmed.
        assert!(api
            .extract(
                None,
                Path::new("/tmp/elsewhere"),
                Overwrite::Skip,
                true,
                200
            )
            .is_err());
        // Inside, but unconfirmed: refused.
        let dest = root.join("out");
        assert!(api
            .extract(None, &dest, Overwrite::Skip, false, 201)
            .is_err());
        let report = api
            .extract(None, &dest, Overwrite::Skip, true, 202)
            .unwrap();
        assert!(!report.written.is_empty());
        // Replace needs its own grant.
        assert!(api
            .extract(None, &dest, Overwrite::Replace, true, 203)
            .is_err());
        // Create never overwrites.
        let src = root.join("note.txt");
        std::fs::write(&src, b"hello").unwrap();
        let out = root.join("made.zip");
        api.create_archive(&[src.clone()], &out, CreateSpec::default(), true, 204)
            .unwrap();
        assert!(api
            .create_archive(&[src], &out, CreateSpec::default(), true, 205)
            .is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
