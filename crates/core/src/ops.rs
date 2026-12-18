//! File operations: copy / move / delete with progress reporting,
//! cancellation, conflict policies, and an undo stack.
//!
//! Delete-to-trash moves items into a `.trash` directory (fallback until
//! platform trash integration lands), which makes delete undoable.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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

/// Lexically normalized absolute form of `path`, resolving the
/// longest existing prefix through the filesystem (so symlinked
/// parents compare equal) and `.`/`..` in the not-yet-existing
/// tail lexically. Used only for safety comparisons, never as a
/// destination to write to.
fn normalized_absolute(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    // Canonicalize the longest existing ancestor, keep the tail.
    let mut ancestor = abs.as_path();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let base = loop {
        if let Ok(canon) = fs::canonicalize(ancestor) {
            break canon;
        }
        match ancestor.file_name() {
            Some(name) => {
                tail.push(name.to_os_string());
                match ancestor.parent() {
                    Some(parent) => ancestor = parent,
                    None => break PathBuf::from(std::path::MAIN_SEPARATOR.to_string()),
                }
            }
            None => break ancestor.to_path_buf(),
        }
    };
    let mut out = base;
    for part in tail.iter().rev() {
        if part == ".." {
            out.pop();
        } else if part != "." {
            out.push(part);
        }
    }
    out
}

/// Refuse copy/move of an item onto itself or into its own
/// subtree. Without this, copy recurses into the folder it is
/// creating until the path is too long, and the move fallback
/// (copy + delete) can then delete the source. Comparison uses
/// normalized absolute paths so `a/../a`, symlinked parents, and
/// relative spellings cannot slip past.
fn guard_not_self_or_descendant(src: &Path, dest: &Path, verb: &str) -> OpResult<()> {
    let src_norm = normalized_absolute(src);
    let dest_norm = normalized_absolute(dest);
    if dest_norm == src_norm {
        return Err(OpError::InvalidInput(format!(
            "cannot {verb} {} onto itself",
            src.display()
        )));
    }
    if dest_norm.starts_with(&src_norm) {
        return Err(OpError::InvalidInput(format!(
            "cannot {verb} {} into its own subfolder {}",
            src.display(),
            dest.display()
        )));
    }
    Ok(())
}

static PARTIAL_SEQ: AtomicU64 = AtomicU64::new(0);

/// Sibling temp path for an in-progress file copy. The partial
/// file never carries the destination name, so a cancelled or
/// failed copy cannot be mistaken for a complete one, and an
/// overwrite keeps the old destination until the new bytes are
/// fully written.
fn partial_path(dest: &Path) -> PathBuf {
    let seq = PARTIAL_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let name = format!(".crabby-partial-{}-{seq}-{nanos}", std::process::id());
    match dest.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
        _ => PathBuf::from(name),
    }
}

/// Create the partial-copy temp exclusively (a pre-planted file
/// or symlink at a guessed name must never be written through)
/// and owner-only on Unix until the source permissions are
/// applied, so copied bytes are never briefly world-readable.
fn create_partial(dest: &Path) -> OpResult<(PathBuf, fs::File)> {
    for _ in 0..16 {
        let partial = partial_path(dest);
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&partial) {
            Ok(file) => return Ok((partial, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(OpError::InvalidInput(
        "could not create a unique partial-copy temp file".into(),
    ))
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
    if let Ok(meta) = fs::symlink_metadata(dest) {
        if meta.is_dir() && !meta.file_type().is_symlink() {
            return Err(OpError::InvalidInput(format!(
                "destination is a folder: {}",
                dest.display()
            )));
        }
        if !overwrite {
            return Err(OpError::Conflict(dest.to_path_buf()));
        }
    }
    let mut input = fs::File::open(src)?;
    let src_meta = fs::metadata(src).ok();
    let (partial, mut output) = create_partial(dest)?;
    let result = (|| -> OpResult<()> {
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
        // Preserve permissions and modification time best-effort
        // (a filesystem that cannot store them still gets the
        // bytes; the copy is not failed for metadata alone).
        if let Some(meta) = &src_meta {
            let _ = output.set_permissions(meta.permissions());
            if let Ok(modified) = meta.modified() {
                let _ = output.set_modified(modified);
            }
        }
        drop(output);
        // Replace only now that the new file is complete. Rename
        // over a symlink replaces the link itself, never writes
        // through it to a target outside the destination folder.
        fs::rename(&partial, dest)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result?;
    state.files_done += 1;
    state.report(src);
    Ok(())
}

fn copy_recursive(
    src: &Path,
    dest: &Path,
    policy: ConflictPolicy,
    state: &mut ProgressState,
    ancestors: &mut Vec<PathBuf>,
) -> OpResult<()> {
    check_cancel(state.cancel)?;
    if ancestors.len() > 256 {
        return Err(OpError::InvalidInput(format!(
            "folder nesting too deep to copy safely: {}",
            src.display()
        )));
    }
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        // Copy the link target's contents for files; a directory
        // link is copied as a real tree, but a link back to an
        // ancestor folder would recurse forever, so the canonical
        // ancestor chain is checked in copy_dir.
        let target_meta = fs::metadata(src)?;
        if target_meta.is_dir() {
            return copy_dir(src, dest, policy, state, ancestors);
        }
        return copy_file(src, dest, policy == ConflictPolicy::Overwrite, state);
    }
    if meta.is_dir() {
        copy_dir(src, dest, policy, state, ancestors)
    } else {
        copy_file(src, dest, policy == ConflictPolicy::Overwrite, state)
    }
}

fn copy_dir(
    src: &Path,
    dest: &Path,
    policy: ConflictPolicy,
    state: &mut ProgressState,
    ancestors: &mut Vec<PathBuf>,
) -> OpResult<()> {
    let canon = fs::canonicalize(src).unwrap_or_else(|_| normalized_absolute(src));
    if ancestors.contains(&canon) {
        return Err(OpError::InvalidInput(format!(
            "cannot copy {}: it links back to an ancestor folder",
            src.display()
        )));
    }
    fs::create_dir_all(dest)?;
    ancestors.push(canon);
    let mut result = Ok(());
    match fs::read_dir(src) {
        Ok(read) => {
            for item in read {
                let step = (|| -> OpResult<()> {
                    check_cancel(state.cancel)?;
                    let item = item?;
                    let child_dest = dest.join(item.file_name());
                    // Per-child conflicts follow the same policy.
                    match resolve_conflict(&child_dest, policy)? {
                        Some(resolved) => {
                            copy_recursive(&item.path(), &resolved, policy, state, ancestors)
                        }
                        None => {
                            let skipped = measure(&item.path());
                            state.files_done += skipped.files;
                            state.bytes_done = state.bytes_done.saturating_add(skipped.bytes);
                            state.report(&item.path());
                            Ok(())
                        }
                    }
                })();
                if let Err(e) = step {
                    result = Err(e);
                    break;
                }
            }
        }
        Err(e) => result = Err(e.into()),
    }
    ancestors.pop();
    result?;
    // Folder mtime/permissions after children (writing children
    // bumps the folder time, so stamp last), best-effort.
    if let Ok(meta) = fs::metadata(src) {
        let _ = fs::set_permissions(dest, meta.permissions());
        if let Ok(modified) = meta.modified() {
            // Windows needs a write handle for set_modified;
            // Unix cannot open a directory for writing, so fall
            // back to a read handle there.
            let dir = fs::OpenOptions::new()
                .write(true)
                .open(dest)
                .or_else(|_| fs::File::open(dest));
            if let Ok(dir) = dir {
                let _ = dir.set_modified(modified);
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
    guard_not_self_or_descendant(src, &resolved, "copy")?;
    copy_recursive(src, &resolved, policy, &mut state, &mut Vec::new())?;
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
    // Moving onto itself is a no-op success (Explorer keeps the
    // item); into its own subtree is refused before rename can
    // fail and the copy+delete fallback can do damage.
    if normalized_absolute(src) == normalized_absolute(dest) {
        return Ok(Some(dest.to_path_buf()));
    }
    guard_not_self_or_descendant(src, dest, "move")?;
    let resolved = match resolve_conflict(dest, policy)? {
        Some(p) => p,
        None => return Ok(None),
    };
    guard_not_self_or_descendant(src, &resolved, "move")?;
    if let Some(parent) = resolved.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    // Overwrite must never destroy the old destination before the
    // replacement is known-good: a cancelled or failed cross-device
    // copy previously left neither old nor new item. Stage the old
    // item aside under a unique sibling name, land the move, and
    // only then delete the staged copy; on any failure remove the
    // partial replacement and put the old item back.
    let mut staged: Option<PathBuf> = None;
    if policy == ConflictPolicy::Overwrite
        && fs::symlink_metadata(&resolved).is_ok()
        && normalized_absolute(&resolved) != normalized_absolute(src)
    {
        let backup = loop {
            let candidate = partial_path(&resolved);
            if fs::symlink_metadata(&candidate).is_err() {
                break candidate;
            }
        };
        fs::rename(&resolved, &backup)?;
        staged = Some(backup);
    }
    let landed = (|| -> OpResult<PathBuf> {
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
                Ok(resolved.clone())
            }
            Err(_) => {
                // Cross-device or other rename failure: copy then
                // delete. Fail (not Overwrite) so an item that raced
                // into the destination is never clobbered.
                let copied = copy_path(src, &resolved, ConflictPolicy::Fail, cancel, progress)?
                    .ok_or_else(|| OpError::InvalidInput("move copy was skipped".into()))?;
                remove_any(src)?;
                Ok(copied)
            }
        }
    })();
    match landed {
        Ok(actual) => {
            if let Some(backup) = staged {
                // The replacement is in place; deleting the staged
                // old item is the point of no return. If that
                // deletion fails the move itself still succeeded,
                // so name the leftover instead of pretending the
                // whole move failed (a retry would then be wrong).
                if let Err(e) = remove_any(&backup) {
                    return Err(OpError::InvalidInput(format!(
                        "moved to {}, but the replaced item could not be removed and remains at {}: {e}",
                        actual.display(),
                        backup.display()
                    )));
                }
            }
            Ok(Some(actual))
        }
        Err(e) => {
            if let Some(backup) = staged {
                // Drop any partial replacement, restore the old item.
                if fs::symlink_metadata(&resolved).is_ok() {
                    let _ = remove_any(&resolved);
                }
                if let Err(restore) = fs::rename(&backup, &resolved) {
                    return Err(OpError::InvalidInput(format!(
                        "{e}; restoring the replaced item also failed ({restore}); it remains at {}",
                        backup.display()
                    )));
                }
            }
            Err(e)
        }
    }
}

/// Permanently delete a file or folder tree.
pub fn delete_path(path: &Path, cancel: &AtomicBool) -> OpResult<()> {
    guard_not_root(path, "delete")?;
    if fs::symlink_metadata(path).is_err() {
        return Err(OpError::NotFound(path.to_path_buf()));
    }
    check_cancel(cancel)?;
    remove_any(path)
}

/// Refuse whole-filesystem targets: a path with no file name and
/// no parent (`/`, a Windows drive root) is never a legitimate
/// delete/trash operand, and `remove_dir_all` on it would be
/// catastrophic if a caller ever passed one through.
fn guard_not_root(path: &Path, verb: &str) -> OpResult<()> {
    let has_dotdot = path.components().any(|c| {
        matches!(
            c,
            std::path::Component::ParentDir | std::path::Component::CurDir
        )
    });
    if path.parent().is_none()
        || has_dotdot
        || path.file_name().is_none() && path.parent() == Some(Path::new(""))
    {
        return Err(OpError::InvalidInput(format!(
            "refusing to {verb} a filesystem root: {}",
            path.display()
        )));
    }
    Ok(())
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

/// Whether two paths name the same filesystem object (the
/// case-only-rename occupant check). Identity is (device,
/// inode) on Unix; elsewhere canonical paths compared
/// case-insensitively, matching default Windows/macOS volumes.
fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::metadata(a), fs::metadata(b)) {
            (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        match (fs::canonicalize(a), fs::canonicalize(b)) {
            (Ok(ca), Ok(cb)) => {
                ca.to_string_lossy().to_lowercase() == cb.to_string_lossy().to_lowercase()
            }
            _ => false,
        }
    }
}

/// Rename in place (same directory). Returns the new path.
pub fn rename_path(path: &Path, new_name: &str) -> OpResult<PathBuf> {
    // Same union of POSIX + Windows/Explorer name rules as batch
    // rename, so a name accepted here is legal on every platform
    // (reserved device names, trailing dot/space, forbidden
    // characters, 255-byte cap included).
    crate::rename::validate_new_name(new_name)
        .map_err(|why| OpError::InvalidInput(format!("bad name {new_name:?}: {why}")))?;
    if fs::symlink_metadata(path).is_err() {
        return Err(OpError::NotFound(path.to_path_buf()));
    }
    let dest = path
        .parent()
        .map(|p| p.join(new_name))
        .unwrap_or_else(|| PathBuf::from(new_name));
    if dest == path {
        return Ok(dest);
    }
    // symlink_metadata, not exists(): a broken symlink at the
    // destination is occupied. A case-only rename (a.txt -> A.txt)
    // is allowed even where the filesystem folds case: the only
    // occupant is the item itself.
    let case_only = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase() == new_name.to_lowercase())
        .unwrap_or(false);
    if fs::symlink_metadata(&dest).is_ok() && !(case_only && same_file(path, &dest)) {
        // On a case-sensitive filesystem a distinct file that
        // differs only by case is a real occupant: renaming
        // onto it would silently destroy it.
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
    guard_not_root(path, "trash")?;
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

/// Cap on retained undo actions (see [`UndoStack::push`]).
pub const MAX_UNDO_ACTIONS: usize = 200;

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
        // Bounded history: a long session must not retain an
        // unbounded record list (paths only, but still). Oldest
        // actions fall off; they simply stop being undoable.
        if self.undo.len() > MAX_UNDO_ACTIONS {
            let excess = self.undo.len() - MAX_UNDO_ACTIONS;
            self.undo.drain(..excess);
        }
        self.redo.clear();
    }

    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    pub fn peek_redo(&self) -> Option<&UndoAction> {
        self.redo.last()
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

    #[test]
    fn copy_move_into_own_subtree_refused() {
        let dir = TempDir::new("selfcopy");
        dir.write("src/one.txt", b"1");
        let src = dir.path().join("src");
        for dest in [src.clone(), src.join("nested"), src.join("a/../nested")] {
            assert!(
                matches!(
                    copy_path(
                        &src,
                        &dest,
                        ConflictPolicy::Overwrite,
                        &no_cancel(),
                        &mut |_| {}
                    ),
                    Err(OpError::InvalidInput(_))
                ),
                "copy to {dest:?}"
            );
            assert!(
                matches!(
                    move_path(
                        &src,
                        &dest,
                        ConflictPolicy::Overwrite,
                        &no_cancel(),
                        &mut |_| {}
                    ),
                    Err(OpError::InvalidInput(_)) | Ok(Some(_))
                ),
                "move to {dest:?}"
            );
        }
        // Source intact, no nested copy created.
        assert_eq!(fs::read(src.join("one.txt")).unwrap(), b"1");
        assert!(!src.join("nested").exists());
        // File onto itself with Overwrite must not delete it.
        let file = dir.write("f.txt", b"keep");
        assert!(copy_path(
            &file,
            &file,
            ConflictPolicy::Overwrite,
            &no_cancel(),
            &mut |_| {}
        )
        .is_err());
        assert_eq!(fs::read(&file).unwrap(), b"keep");
        // Move onto itself is a no-op success.
        assert_eq!(
            move_path(
                &file,
                &file,
                ConflictPolicy::Fail,
                &no_cancel(),
                &mut |_| {}
            )
            .unwrap(),
            Some(file.clone())
        );
        assert_eq!(fs::read(&file).unwrap(), b"keep");
    }

    #[test]
    fn cancelled_overwrite_keeps_old_destination_and_no_partial() {
        let dir = TempDir::new("canceloverwrite");
        let src = dir.write("a.bin", &[7u8; 300_000]);
        let dest = dir.write("b.bin", b"old");
        let cancel = AtomicBool::new(true);
        assert!(matches!(
            copy_path(&src, &dest, ConflictPolicy::Overwrite, &cancel, &mut |_| {}),
            Err(OpError::Cancelled)
        ));
        assert_eq!(fs::read(&dest).unwrap(), b"old");
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("crabby-partial"))
            .collect();
        assert!(leftovers.is_empty(), "partial temp left behind");
    }

    #[test]
    fn copy_preserves_mtime() {
        let dir = TempDir::new("copymtime");
        let src = dir.write("a.txt", b"x");
        let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_234_567_890);
        // Write access: Windows refuses set_modified on a
        // read-only handle (PermissionDenied).
        fs::OpenOptions::new()
            .write(true)
            .open(&src)
            .unwrap()
            .set_modified(when)
            .unwrap();
        let dest = dir.path().join("b.txt");
        copy_path(&src, &dest, ConflictPolicy::Fail, &no_cancel(), &mut |_| {}).unwrap();
        let got = fs::metadata(&dest).unwrap().modified().unwrap();
        assert_eq!(
            got.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),
            1_234_567_890
        );
    }

    #[test]
    fn rename_rejects_windows_names_and_broken_symlink_dest() {
        let dir = TempDir::new("renamewin");
        let src = dir.write("a.txt", b"x");
        for bad in ["CON.txt", "nul", "name.", "name ", "a:b", "a?b"] {
            assert!(rename_path(&src, bad).is_err(), "{bad:?}");
        }
        assert!(src.exists());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("gone"), dir.path().join("link.txt"))
                .unwrap();
            assert!(matches!(
                rename_path(&src, "link.txt"),
                Err(OpError::Conflict(_))
            ));
        }
        // Case-only rename succeeds.
        let dest = rename_path(&src, "A.txt").unwrap();
        assert!(dest.exists());
    }

    #[cfg(unix)]
    #[test]
    fn case_only_rename_onto_distinct_file_conflicts() {
        use std::os::unix::fs::MetadataExt;
        // On a case-sensitive filesystem a.txt and A.txt are two
        // files; renaming one onto the other must not destroy it.
        let dir = TempDir::new("renamecaseclobber");
        let src = dir.write("a.txt", b"lower");
        let other = dir.write("A.txt", b"upper");
        if fs::metadata(&src).unwrap().ino() == fs::metadata(&other).unwrap().ino() {
            return; // case-insensitive filesystem: same file
        }
        assert!(matches!(
            rename_path(&src, "A.txt"),
            Err(OpError::Conflict(_))
        ));
        assert_eq!(fs::read(&other).unwrap(), b"upper");
        assert_eq!(fs::read(&src).unwrap(), b"lower");
    }

    #[cfg(unix)]
    #[test]
    fn copy_dir_symlink_cycle_refused() {
        let dir = TempDir::new("copycycle");
        dir.write("src/one.txt", b"1");
        std::os::unix::fs::symlink(dir.path().join("src"), dir.path().join("src/loop")).unwrap();
        let dest = dir.path().join("dst");
        let err = copy_path(
            &dir.path().join("src"),
            &dest,
            ConflictPolicy::Fail,
            &no_cancel(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(format!("{err}").contains("ancestor"), "{err}");
    }

    #[test]
    fn move_overwrite_replaces_and_leaves_no_staging() {
        let dir = TempDir::new("moveoverwrite");
        let src = dir.write("src.txt", b"new");
        let dest = dir.write("dest.txt", b"old contents here");
        let moved = move_path(
            &src,
            &dest,
            ConflictPolicy::Overwrite,
            &no_cancel(),
            &mut |_| {},
        )
        .unwrap()
        .unwrap();
        assert_eq!(moved, dest);
        assert_eq!(fs::read(&dest).unwrap(), b"new");
        assert!(!src.exists());
        // No .crabby-partial staging sibling remains.
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".crabby-partial")
            })
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn move_overwrite_cancelled_keeps_old_destination() {
        // Cancellation is checked before staging, so the old item
        // must be untouched and the source still present.
        let dir = TempDir::new("moveovercancel");
        let src = dir.write("src.txt", b"new");
        let dest = dir.write("dest.txt", b"old");
        let cancel = AtomicBool::new(true);
        assert!(matches!(
            move_path(&src, &dest, ConflictPolicy::Overwrite, &cancel, &mut |_| {}),
            Err(OpError::Cancelled)
        ));
        assert_eq!(fs::read(&dest).unwrap(), b"old");
        assert_eq!(fs::read(&src).unwrap(), b"new");
    }

    #[test]
    fn move_overwrite_dir_replaces_tree() {
        let dir = TempDir::new("moveoverdir");
        dir.write("src/keep.txt", b"k");
        dir.write("dest/stale.txt", b"s");
        let moved = move_path(
            &dir.path().join("src"),
            &dir.path().join("dest"),
            ConflictPolicy::Overwrite,
            &no_cancel(),
            &mut |_| {},
        )
        .unwrap()
        .unwrap();
        assert_eq!(fs::read(moved.join("keep.txt")).unwrap(), b"k");
        assert!(!moved.join("stale.txt").exists());
    }

    #[test]
    fn delete_and_trash_refuse_root_and_dotdot() {
        assert!(delete_path(Path::new("/"), &no_cancel()).is_err());
        assert!(delete_path(Path::new(".."), &no_cancel()).is_err());
        assert!(delete_path(Path::new("."), &no_cancel()).is_err());
        let dir = TempDir::new("trashroot");
        assert!(move_to_trash_in(Path::new("/"), &dir.path().join("trash")).is_err());
    }

    #[test]
    fn undo_stack_is_bounded() {
        let mut stack = UndoStack::new();
        for n in 0..(MAX_UNDO_ACTIONS + 25) {
            stack.push(UndoAction::Rename {
                from: PathBuf::from(format!("a{n}")),
                to: PathBuf::from(format!("b{n}")),
            });
        }
        assert_eq!(stack.undo_depth(), MAX_UNDO_ACTIONS);
        assert!(stack
            .peek_undo()
            .unwrap()
            .describe()
            .contains(&format!("b{}", MAX_UNDO_ACTIONS + 24)));
        assert_eq!(stack.redo_depth(), 0);
        assert!(stack.peek_redo().is_none());
    }
}
