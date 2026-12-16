//! File operations: copy / move / delete with progress reporting,
//! cancellation, conflict policies, and an undo stack.
//!
//! Delete-to-trash moves items into a `.trash` directory (fallback until
//! platform trash integration lands), which makes delete undoable.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// What to do when the destination already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictPolicy {
    /// Fail with [`OpError::Conflict`].
    Fail,
    /// Replace the destination.
    Overwrite,
    /// Leave the destination alone; report as skipped.
    Skip,
    /// Pick a free name like `file (1).txt`.
    Rename,
}

/// Progress snapshot passed to the progress callback.
#[derive(Debug, Clone)]
pub struct OpProgress {
    pub current_file: PathBuf,
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

impl OpProgress {
    pub fn fraction(&self) -> f64 {
        if self.bytes_total == 0 {
            if self.files_total == 0 {
                1.0
            } else {
                self.files_done as f64 / self.files_total as f64
            }
        } else {
            self.bytes_done as f64 / self.bytes_total as f64
        }
    }
}

#[derive(Debug)]
pub enum OpError {
    Io(io::Error),
    Cancelled,
    Conflict(PathBuf),
    NotFound(PathBuf),
    InvalidInput(String),
}

impl std::fmt::Display for OpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpError::Io(e) => write!(f, "{e}"),
            OpError::Cancelled => write!(f, "operation cancelled"),
            OpError::Conflict(p) => write!(f, "destination already exists: {}", p.display()),
            OpError::NotFound(p) => write!(f, "not found: {}", p.display()),
            OpError::InvalidInput(m) => write!(f, "invalid input: {m}"),
        }
    }
}

impl std::error::Error for OpError {}

impl From<io::Error> for OpError {
    fn from(e: io::Error) -> Self {
        OpError::Io(e)
    }
}

pub type OpResult<T> = Result<T, OpError>;

/// Shared cancellation flag; clone into the UI to cancel from another thread.
pub type CancelFlag = Arc<AtomicBool>;

pub fn new_cancel_flag() -> CancelFlag {
    Arc::new(AtomicBool::new(false))
}

fn check_cancel(cancel: &AtomicBool) -> OpResult<()> {
    if cancel.load(Ordering::SeqCst) {
        Err(OpError::Cancelled)
    } else {
        Ok(())
    }
}

/// Find a free destination name: `name (1).ext`, `name (2).ext`, …
pub fn unique_destination(dest: &Path) -> PathBuf {
    if !dest.exists() {
        return dest.to_path_buf();
    }
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let stem = dest
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "item".to_string());
    let ext = dest
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for n in 1.. {
        let candidate = parent.join(format!("{stem} ({n}){ext}"));
        // symlink_metadata, not exists(): a broken symlink candidate is
        // occupied, and writing through it would follow it outside.
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    unreachable!()
}

/// Resolve a destination against the conflict policy.
/// Returns `None` when the policy says to skip.
fn resolve_conflict(dest: &Path, policy: ConflictPolicy) -> OpResult<Option<PathBuf>> {
    if !dest.exists() && fs::symlink_metadata(dest).is_err() {
        return Ok(Some(dest.to_path_buf()));
    }
    match policy {
        ConflictPolicy::Fail => Err(OpError::Conflict(dest.to_path_buf())),
        ConflictPolicy::Skip => Ok(None),
        ConflictPolicy::Rename => Ok(Some(unique_destination(dest))),
        ConflictPolicy::Overwrite => Ok(Some(dest.to_path_buf())),
    }
}

struct Totals {
    files: u64,
    bytes: u64,
}

fn measure(path: &Path) -> Totals {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(_) => return Totals { files: 0, bytes: 0 },
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Totals {
            files: 1,
            bytes: meta.len(),
        };
    }
    let (mut files, mut bytes) = (0u64, 0u64);
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(read) = fs::read_dir(&dir) {
            for item in read.flatten() {
                if let Ok(m) = item.metadata() {
                    if m.is_dir() && !m.file_type().is_symlink() {
                        stack.push(item.path());
                    } else {
                        files += 1;
                        bytes = bytes.saturating_add(m.len());
                    }
                }
            }
        }
    }
    Totals { files, bytes }
}

struct ProgressState<'a> {
    totals: Totals,
    files_done: u64,
    bytes_done: u64,
    callback: &'a mut dyn FnMut(&OpProgress),
    cancel: &'a AtomicBool,
}

impl ProgressState<'_> {
    fn report(&mut self, current: &Path) {
        (self.callback)(&OpProgress {
            current_file: current.to_path_buf(),
            files_done: self.files_done,
            files_total: self.totals.files,
            bytes_done: self.bytes_done,
            bytes_total: self.totals.bytes,
        });
    }
}

fn copy_file(src: &Path, dest: &Path, overwrite: bool, state: &mut ProgressState) -> OpResult<()> {
    check_cancel(state.cancel)?;
    if overwrite && dest.exists() {
        remove_any(dest)?;
    }
    let mut input = fs::File::open(src)?;
    let mut output = fs::File::create(dest)?;
    let mut buf = [0u8; 128 * 1024];
    loop {
        check_cancel(state.cancel)?;
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        output.write_all(&buf[..n])?;
        state.bytes_done = state.bytes_done.saturating_add(n as u64);
        state.report(src);
    }
    output.flush()?;
    // Preserve permissions best-effort.
    if let Ok(meta) = fs::metadata(src) {
        let _ = fs::set_permissions(dest, meta.permissions());
    }
    state.files_done += 1;
    state.report(src);
    Ok(())
}

fn copy_recursive(
    src: &Path,
    dest: &Path,
    policy: ConflictPolicy,
    state: &mut ProgressState,
) -> OpResult<()> {
    check_cancel(state.cancel)?;
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        // Copy the link target's contents for files; recreate dir links as
        // real copies is surprising, so follow the target metadata.
        let target_meta = fs::metadata(src)?;
        if target_meta.is_dir() {
            return copy_dir(src, dest, policy, state);
        }
        return copy_file(src, dest, policy == ConflictPolicy::Overwrite, state);
    }
    if meta.is_dir() {
        copy_dir(src, dest, policy, state)
    } else {
        copy_file(src, dest, policy == ConflictPolicy::Overwrite, state)
    }
}

fn copy_dir(
    src: &Path,
    dest: &Path,
    policy: ConflictPolicy,
    state: &mut ProgressState,
) -> OpResult<()> {
    fs::create_dir_all(dest)?;
    for item in fs::read_dir(src)? {
        check_cancel(state.cancel)?;
        let item = item?;
        let child_dest = dest.join(item.file_name());
        // Per-child conflicts follow the same policy.
        match resolve_conflict(&child_dest, policy)? {
            Some(resolved) => copy_recursive(&item.path(), &resolved, policy, state)?,
            None => {
                let skipped = measure(&item.path());
                state.files_done += skipped.files;
                state.bytes_done = state.bytes_done.saturating_add(skipped.bytes);
                state.report(&item.path());
            }
        }
    }
    Ok(())
}

/// Copy a file or folder tree to `dest` (the full destination path,
/// including the new name). Returns the actual destination used, or
/// `None` if skipped due to [`ConflictPolicy::Skip`].
pub fn copy_path(
    src: &Path,
    dest: &Path,
    policy: ConflictPolicy,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&OpProgress),
) -> OpResult<Option<PathBuf>> {
    if fs::symlink_metadata(src).is_err() {
        return Err(OpError::NotFound(src.to_path_buf()));
    }
    let resolved = match resolve_conflict(dest, policy)? {
        Some(p) => p,
        None => return Ok(None),
    };
    if let Some(parent) = resolved.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut state = ProgressState {
        totals: measure(src),
        files_done: 0,
        bytes_done: 0,
        callback: progress,
        cancel,
    };
    state.report(src);
    copy_recursive(src, &resolved, policy, &mut state)?;
    Ok(Some(resolved))
}

/// Move a file or folder. Uses rename when possible; falls back to
/// copy + delete across filesystems. Returns the actual destination,
/// or `None` if skipped.
pub fn move_path(
    src: &Path,
    dest: &Path,
    policy: ConflictPolicy,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&OpProgress),
) -> OpResult<Option<PathBuf>> {
    if fs::symlink_metadata(src).is_err() {
        return Err(OpError::NotFound(src.to_path_buf()));
    }
    check_cancel(cancel)?;
    let resolved = match resolve_conflict(dest, policy)? {
        Some(p) => p,
        None => return Ok(None),
    };
    if policy == ConflictPolicy::Overwrite && resolved.exists() && resolved != src {
        remove_any(&resolved)?;
    }
    if let Some(parent) = resolved.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    match fs::rename(src, &resolved) {
        Ok(()) => {
            let totals = measure(&resolved);
            progress(&OpProgress {
                current_file: src.to_path_buf(),
                files_done: totals.files,
                files_total: totals.files,
                bytes_done: totals.bytes,
                bytes_total: totals.bytes,
            });
            Ok(Some(resolved))
        }
        Err(_) => {
            // Cross-device or other rename failure: copy then delete.
            let copied = copy_path(src, &resolved, ConflictPolicy::Overwrite, cancel, progress)?;
            if copied.is_some() {
                remove_any(src)?;
            }
            Ok(copied)
        }
    }
}

/// Permanently delete a file or folder tree.
pub fn delete_path(path: &Path, cancel: &AtomicBool) -> OpResult<()> {
    if fs::symlink_metadata(path).is_err() {
        return Err(OpError::NotFound(path.to_path_buf()));
    }
    check_cancel(cancel)?;
    remove_any(path)
}

fn remove_any(path: &Path) -> OpResult<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Rename in place (same directory). Returns the new path.
pub fn rename_path(path: &Path, new_name: &str) -> OpResult<PathBuf> {
    if new_name.is_empty()
        || new_name.contains('/')
        || new_name.contains('\\')
        || new_name == "."
        || new_name == ".."
    {
        return Err(OpError::InvalidInput(format!("bad name: {new_name:?}")));
    }
    if fs::symlink_metadata(path).is_err() {
        return Err(OpError::NotFound(path.to_path_buf()));
    }
    let dest = path
        .parent()
        .map(|p| p.join(new_name))
        .unwrap_or_else(|| PathBuf::from(new_name));
    if dest.exists() {
        return Err(OpError::Conflict(dest));
    }
    fs::rename(path, &dest)?;
    Ok(dest)
}

// ---------------------------------------------------------------------------
// Trash + undo
// ---------------------------------------------------------------------------

/// Fallback trash directory: `$CRABBY_TRASH_DIR`, else `~/.local/share/Trash`
/// style path under home (`.crabby-trash`), else `./.trash`.
pub fn trash_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CRABBY_TRASH_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(home) = crate::entry::home_dir() {
        return home.join(".crabby-trash");
    }
    PathBuf::from(".trash")
}

/// Move an item into the trash directory. Returns where it landed.
pub fn move_to_trash(path: &Path) -> OpResult<PathBuf> {
    move_to_trash_in(path, &trash_dir())
}

pub fn move_to_trash_in(path: &Path, trash: &Path) -> OpResult<PathBuf> {
    if fs::symlink_metadata(path).is_err() {
        return Err(OpError::NotFound(path.to_path_buf()));
    }
    fs::create_dir_all(trash)?;
    let name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "item".into());
    let dest = unique_destination(&trash.join(name));
    let cancel = AtomicBool::new(false);
    move_path(path, &dest, ConflictPolicy::Fail, &cancel, &mut |_| {})?
        .ok_or_else(|| OpError::InvalidInput("trash move skipped".into()))
}

/// One undoable action.
#[derive(Debug, Clone)]
pub enum UndoAction {
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    Move {
        from: PathBuf,
        to: PathBuf,
    },
    /// A copy created `to` from `from`; undo removes the copy.
    Copy {
        from: PathBuf,
        to: PathBuf,
    },
    Trash {
        original: PathBuf,
        trashed: PathBuf,
    },
    /// A Unix mode change on `path` from `from` to `to` (the modes
    /// actually read back, so undo restores the real prior state).
    Chmod {
        path: PathBuf,
        from: u32,
        to: u32,
    },
    /// A multi-selection chmod applied as one step: per-item
    /// read-back modes, so undo restores each item's own prior
    /// mode (the selection may have been mixed) and redo reapplies
    /// each item's own resulting mode.
    ChmodBatch {
        changes: Vec<crate::permissions::ChmodChange>,
    },
}

impl UndoAction {
    pub fn describe(&self) -> String {
        match self {
            UndoAction::Rename { from, to } => format!(
                "Rename {} → {}",
                from.file_name().unwrap_or_default().to_string_lossy(),
                to.file_name().unwrap_or_default().to_string_lossy()
            ),
            UndoAction::Move { from, to } => {
                format!("Move {} → {}", from.display(), to.display())
            }
            UndoAction::Copy { from, to } => {
                format!("Copy {} → {}", from.display(), to.display())
            }
            UndoAction::Trash { original, .. } => {
                format!("Delete {}", original.display())
            }
            UndoAction::Chmod { path, from, to } => format!(
                "Permissions {}: {from:04o} \u{2192} {to:04o}",
                path.display()
            ),
            UndoAction::ChmodBatch { changes } => {
                format!("Permissions {} items", changes.len())
            }
        }
    }

    fn undo(&self) -> OpResult<()> {
        let cancel = AtomicBool::new(false);
        match self {
            UndoAction::Rename { from, to } | UndoAction::Move { from, to } => {
                move_path(to, from, ConflictPolicy::Fail, &cancel, &mut |_| {})?;
            }
            UndoAction::Copy { to, .. } => {
                // Remove the copy (to trash, so a mistaken undo is
                // itself recoverable).
                move_to_trash(to)?;
            }
            UndoAction::Chmod { path, from, .. } => {
                crate::permissions::set_unix_mode(path, *from)
                    .map_err(|e| OpError::InvalidInput(e.to_string()))?;
            }
            UndoAction::ChmodBatch { changes } => {
                // Reverse order, every item attempted: one failure
                // must not strand the rest in the applied state.
                let requests: Vec<(PathBuf, u32)> = changes
                    .iter()
                    .rev()
                    .map(|c| (c.path.clone(), c.from))
                    .collect();
                chmod_batch_or_error(&requests)?;
            }
            UndoAction::Trash { original, trashed } => {
                if let Some(parent) = original.parent() {
                    fs::create_dir_all(parent)?;
                }
                move_path(
                    trashed,
                    original,
                    ConflictPolicy::Fail,
                    &cancel,
                    &mut |_| {},
                )?;
            }
        }
        Ok(())
    }

    fn redo(&self) -> OpResult<()> {
        let cancel = AtomicBool::new(false);
        match self {
            UndoAction::Rename { from, to } | UndoAction::Move { from, to } => {
                move_path(from, to, ConflictPolicy::Fail, &cancel, &mut |_| {})?;
            }
            UndoAction::Copy { from, to } => {
                copy_path(from, to, ConflictPolicy::Fail, &cancel, &mut |_| {})?;
            }
            UndoAction::Chmod { path, to, .. } => {
                crate::permissions::set_unix_mode(path, *to)
                    .map_err(|e| OpError::InvalidInput(e.to_string()))?;
            }
            UndoAction::ChmodBatch { changes } => {
                let requests: Vec<(PathBuf, u32)> =
                    changes.iter().map(|c| (c.path.clone(), c.to)).collect();
                chmod_batch_or_error(&requests)?;
            }
            UndoAction::Trash { original, trashed } => {
                move_path(
                    original,
                    trashed,
                    ConflictPolicy::Fail,
                    &cancel,
                    &mut |_| {},
                )?;
            }
        }
        Ok(())
    }
}

/// Apply a batch chmod for undo/redo, collapsing per-item
/// failures into one error that names how many items failed and
/// the first failure. Succeeded items stay applied; the caller
/// keeps the undo record so the batch can be retried.
fn chmod_batch_or_error(requests: &[(PathBuf, u32)]) -> OpResult<()> {
    let report = crate::permissions::apply_mode_batch(requests)
        .map_err(|e| OpError::InvalidInput(e.to_string()))?;
    if report.all_succeeded() {
        return Ok(());
    }
    let first = report
        .items
        .iter()
        .find(|i| !i.succeeded())
        .map(|i| {
            format!(
                "{}: {}",
                i.path.display(),
                i.error.as_deref().unwrap_or("unknown error")
            )
        })
        .unwrap_or_default();
    Err(OpError::InvalidInput(format!(
        "permissions batch: {} of {} items failed (first: {first})",
        report.failed(),
        report.items.len()
    )))
}

/// Undo/redo stack for rename, move, and delete-to-trash.
#[derive(Debug, Default)]
pub struct UndoStack {
    undo: Vec<UndoAction>,
    redo: Vec<UndoAction>,
}

impl UndoStack {
    pub fn new() -> UndoStack {
        UndoStack::default()
    }

    pub fn push(&mut self, action: UndoAction) {
        self.undo.push(action);
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn peek_undo(&self) -> Option<&UndoAction> {
        self.undo.last()
    }

    pub fn undo(&mut self) -> OpResult<Option<UndoAction>> {
        // Peek first: a failed (possibly partial) undo keeps its
        // record so it can be retried instead of being lost.
        let Some(action) = self.undo.last().cloned() else {
            return Ok(None);
        };
        action.undo()?;
        self.undo.pop();
        self.redo.push(action.clone());
        Ok(Some(action))
    }

    pub fn redo(&mut self) -> OpResult<Option<UndoAction>> {
        let Some(action) = self.redo.last().cloned() else {
            return Ok(None);
        };
        action.redo()?;
        self.redo.pop();
        self.undo.push(action.clone());
        Ok(Some(action))
    }

    // Convenience wrappers that perform + record in one call.

    pub fn rename(&mut self, path: &Path, new_name: &str) -> OpResult<PathBuf> {
        let dest = rename_path(path, new_name)?;
        self.push(UndoAction::Rename {
            from: path.to_path_buf(),
            to: dest.clone(),
        });
        Ok(dest)
    }

    pub fn move_item(
        &mut self,
        src: &Path,
        dest: &Path,
        policy: ConflictPolicy,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(&OpProgress),
    ) -> OpResult<Option<PathBuf>> {
        let result = move_path(src, dest, policy, cancel, progress)?;
        if let Some(actual) = &result {
            self.push(UndoAction::Move {
                from: src.to_path_buf(),
                to: actual.clone(),
            });
        }
        Ok(result)
    }

    pub fn trash(&mut self, path: &Path, trash: &Path) -> OpResult<PathBuf> {
        let trashed = move_to_trash_in(path, trash)?;
        self.push(UndoAction::Trash {
            original: path.to_path_buf(),
            trashed: trashed.clone(),
        });
        Ok(trashed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::TempDir;

    fn no_cancel() -> AtomicBool {
        AtomicBool::new(false)
    }

    #[test]
    fn copy_file_with_progress() {
        let dir = TempDir::new("copy");
        let src = dir.write("a.txt", &[b'x'; 300_000]);
        let dest = dir.path().join("b.txt");
        let mut reports = Vec::new();
        let result = copy_path(&src, &dest, ConflictPolicy::Fail, &no_cancel(), &mut |p| {
            reports.push((p.bytes_done, p.bytes_total, p.fraction()))
        })
        .unwrap();
        assert_eq!(result.as_deref(), Some(dest.as_path()));
        assert_eq!(fs::read(&dest).unwrap().len(), 300_000);
        assert!(!reports.is_empty());
        let last = reports.last().unwrap();
        assert_eq!(last.0, 300_000);
        assert_eq!(last.1, 300_000);
        assert!((last.2 - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn copy_folder_tree() {
        let dir = TempDir::new("copytree");
        dir.write("src/one.txt", b"1");
        dir.write("src/sub/two.txt", b"22");
        let dest = dir.path().join("dst");
        copy_path(
            &dir.path().join("src"),
            &dest,
            ConflictPolicy::Fail,
            &no_cancel(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(fs::read(dest.join("one.txt")).unwrap(), b"1");
        assert_eq!(fs::read(dest.join("sub/two.txt")).unwrap(), b"22");
    }

    #[test]
    fn conflict_policies() {
        let dir = TempDir::new("conflict");
        let src = dir.write("a.txt", b"new");
        let dest = dir.write("b.txt", b"old");

        // Fail
        assert!(matches!(
            copy_path(&src, &dest, ConflictPolicy::Fail, &no_cancel(), &mut |_| {}),
            Err(OpError::Conflict(_))
        ));
        // Skip
        assert_eq!(
            copy_path(&src, &dest, ConflictPolicy::Skip, &no_cancel(), &mut |_| {}).unwrap(),
            None
        );
        assert_eq!(fs::read(&dest).unwrap(), b"old");
        // Rename
        let renamed = copy_path(
            &src,
            &dest,
            ConflictPolicy::Rename,
            &no_cancel(),
            &mut |_| {},
        )
        .unwrap()
        .unwrap();
        assert_eq!(renamed.file_name().unwrap(), "b (1).txt");
        assert_eq!(fs::read(&renamed).unwrap(), b"new");
        // Overwrite
        copy_path(
            &src,
            &dest,
            ConflictPolicy::Overwrite,
            &no_cancel(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"new");
    }

    #[test]
    fn cancellation_stops_copy() {
        let dir = TempDir::new("cancel");
        let src = dir.write("big.bin", &[7u8; 1_000_000]);
        let dest = dir.path().join("out.bin");
        let cancel = AtomicBool::new(true);
        assert!(matches!(
            copy_path(&src, &dest, ConflictPolicy::Fail, &cancel, &mut |_| {}),
            Err(OpError::Cancelled)
        ));
    }

    #[test]
    fn move_and_delete() {
        let dir = TempDir::new("move");
        let src = dir.write("a.txt", b"data");
        let dest = dir.path().join("sub/b.txt");
        let moved = move_path(&src, &dest, ConflictPolicy::Fail, &no_cancel(), &mut |_| {})
            .unwrap()
            .unwrap();
        assert!(!src.exists());
        assert_eq!(fs::read(&moved).unwrap(), b"data");

        delete_path(&moved, &no_cancel()).unwrap();
        assert!(!moved.exists());
        assert!(matches!(
            delete_path(&moved, &no_cancel()),
            Err(OpError::NotFound(_))
        ));
    }

    #[test]
    fn rename_validation() {
        let dir = TempDir::new("rename");
        let src = dir.write("a.txt", b"x");
        assert!(rename_path(&src, "bad/name.txt").is_err());
        assert!(rename_path(&src, "").is_err());
        let dest = rename_path(&src, "renamed.txt").unwrap();
        assert!(dest.exists() && !src.exists());
        dir.write("other.txt", b"y");
        assert!(matches!(
            rename_path(&dest, "other.txt"),
            Err(OpError::Conflict(_))
        ));
    }

    #[test]
    fn undo_redo_rename_move_trash() {
        let dir = TempDir::new("undo");
        let trash = dir.mkdir("trash");
        let mut stack = UndoStack::new();
        assert!(!stack.can_undo());

        // Rename + undo + redo
        let a = dir.write("a.txt", b"hello");
        let b = stack.rename(&a, "b.txt").unwrap();
        assert!(b.exists() && !a.exists());
        stack.undo().unwrap();
        assert!(a.exists() && !b.exists());
        stack.redo().unwrap();
        assert!(b.exists() && !a.exists());

        // Move + undo
        let dest = dir.path().join("elsewhere/b.txt");
        stack
            .move_item(&b, &dest, ConflictPolicy::Fail, &no_cancel(), &mut |_| {})
            .unwrap();
        assert!(dest.exists());
        stack.undo().unwrap();
        assert!(b.exists() && !dest.exists());

        // Trash + undo restores original location and contents
        let trashed = stack.trash(&b, &trash).unwrap();
        assert!(!b.exists() && trashed.exists());
        stack.undo().unwrap();
        assert_eq!(fs::read(&b).unwrap(), b"hello");
        assert!(stack.can_redo());
        stack.redo().unwrap();
        assert!(!b.exists());
    }

    #[test]
    fn trash_name_collisions_get_unique_names() {
        let dir = TempDir::new("trashcollide");
        let trash = dir.mkdir("trash");
        let one = dir.write("same.txt", b"1");
        let first = move_to_trash_in(&one, &trash).unwrap();
        let two = dir.write("same.txt", b"2");
        let second = move_to_trash_in(&two, &trash).unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read(&first).unwrap(), b"1");
        assert_eq!(fs::read(&second).unwrap(), b"2");
    }

    #[cfg(unix)]
    #[test]
    fn chmod_undo_redo_restores_modes() {
        use crate::permissions::{set_unix_mode, unix_mode};
        let dir = TempDir::new("chmod-undo");
        let file = dir.write("a.txt", b"x");
        set_unix_mode(&file, 0o644).unwrap();
        let mut stack = UndoStack::new();
        let actual = set_unix_mode(&file, 0o600).unwrap();
        stack.push(UndoAction::Chmod {
            path: file.clone(),
            from: 0o644,
            to: actual,
        });
        assert!(stack.peek_undo().unwrap().describe().contains("0644"));
        stack.undo().unwrap();
        assert_eq!(unix_mode(&file).unwrap(), Some(0o644));
        stack.redo().unwrap();
        assert_eq!(unix_mode(&file).unwrap(), Some(0o600));
        set_unix_mode(&file, 0o644).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn chmod_batch_undo_redo_is_one_step_restoring_mixed_modes() {
        use crate::permissions::{apply_uniform_mode, set_unix_mode, unix_mode};
        let dir = TempDir::new("chmod-batch-undo");
        let a = dir.write("a.txt", b"a");
        let b = dir.write("b.txt", b"b");
        let sub = dir.mkdir("sub");
        set_unix_mode(&a, 0o644).unwrap();
        set_unix_mode(&b, 0o600).unwrap();
        set_unix_mode(&sub, 0o755).unwrap();
        // One batch to a uniform mode, recorded as one undo step.
        let report = apply_uniform_mode(&[a.clone(), b.clone(), sub.clone()], 0o640).unwrap();
        let mut stack = UndoStack::new();
        stack.push(UndoAction::ChmodBatch {
            changes: report.undo_changes(),
        });
        assert!(stack.peek_undo().unwrap().describe().contains("3 items"));
        stack.undo().unwrap();
        assert_eq!(unix_mode(&a).unwrap(), Some(0o644), "own prior mode");
        assert_eq!(unix_mode(&b).unwrap(), Some(0o600), "own prior mode");
        assert_eq!(unix_mode(&sub).unwrap(), Some(0o755), "own prior mode");
        assert!(!stack.can_undo(), "whole batch was one step");
        stack.redo().unwrap();
        for path in [&a, &b, &sub] {
            assert_eq!(unix_mode(path).unwrap(), Some(0o640));
        }
        set_unix_mode(&sub, 0o755).unwrap();
        set_unix_mode(&a, 0o644).unwrap();
        set_unix_mode(&b, 0o644).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn chmod_batch_partial_undo_failure_keeps_record() {
        use crate::permissions::{set_unix_mode, unix_mode, ChmodChange};
        let dir = TempDir::new("chmod-batch-partial-undo");
        let a = dir.write("a.txt", b"a");
        set_unix_mode(&a, 0o600).unwrap();
        let missing = dir.path().join("gone.txt");
        let mut stack = UndoStack::new();
        stack.push(UndoAction::ChmodBatch {
            changes: vec![
                ChmodChange {
                    path: a.clone(),
                    from: 0o644,
                    to: 0o600,
                },
                ChmodChange {
                    path: missing,
                    from: 0o644,
                    to: 0o600,
                },
            ],
        });
        let err = stack.undo().unwrap_err();
        assert!(format!("{err:?}").contains("1 of 2"), "{err:?}");
        assert_eq!(unix_mode(&a).unwrap(), Some(0o644), "good item restored");
        assert!(stack.can_undo(), "record kept for retry");
        assert!(!stack.can_redo());
        set_unix_mode(&a, 0o644).unwrap();
    }
}
