//! Explorer Properties service: file/folder property snapshots,
//! multi-selection aggregates, an attributes editor (read-only,
//! timestamps, Unix mode) with undo, and embedded-metadata editors
//! for the formats Explorer's Details pane can edit.
//!
//! Read-only metadata extraction lives in [`crate::preview`]; this
//! module is the writable half:
//!
//! - [`properties_for`] / [`selection_properties`]: the General tab
//!   (kind, location, size incl. bounded recursive folder totals,
//!   on-disk usage, timestamps, attributes, link target, Unix
//!   mode/owner/inode where the platform exposes them) plus a plain
//!   text rendering for the details pane / "copy properties".
//! - [`apply_attribute_edits`] / [`undo_attribute_edits`]: batch
//!   read-only / modified+accessed time / Unix mode changes with a
//!   per-item report and captured before-values for undo. Nothing
//!   is silently chmodded to force a write: a read-only file whose
//!   edit does not clear read-only fails per-item, honestly.
//! - [`read_tags`] / [`edit_tags`] / [`batch_edit_tags`] /
//!   [`strip_metadata`]: embedded tag editing written from spec —
//!   ID3v2.3/v2.4 text + comment frames (unknown frames preserved
//!   byte-exact, tag created for bare MP3 frame streams), FLAC
//!   Vorbis comments (unknown keys and every other metadata block
//!   preserved, audio frames untouched), PNG `tEXt`/`iTXt`/`zTXt`
//!   text chunks (CRC-validated walk, writes as uncompressed
//!   `iTXt`), and JPEG `COM` comment editing plus privacy
//!   stripping of EXIF/XMP (`APP1`), Photoshop (`APP13`) and ICC
//!   (`APP2`) segments. Rewrites are atomic (temp file in the same
//!   folder + rename), preserve permissions, and can preserve the
//!   modification time. Unsupported shapes (ID3v2.2, ID3 extended
//!   header/footer/unsynchronisation, corrupt PNG CRCs, PDF info
//!   dictionaries) are refused with a typed error, never guessed.
//!
//! Pure `std`, no new dependencies, no telemetry.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::entry::{format_date_utc, format_size, Kind};
use crate::permissions::{self, ModeAggregate};

/// Largest file the tag editors will load for a rewrite. Tag edits
/// are whole-file rewrites; past this the honest answer is refusal
/// rather than an unbounded allocation.
pub const MAX_TAG_EDIT_BYTES: u64 = 1024 * 1024 * 1024;
/// Default cap on entries scanned for a recursive folder total.
pub const DEFAULT_FOLDER_SCAN_LIMIT: usize = 200_000;
/// Longest accepted tag value, in chars.
pub const MAX_TAG_VALUE_CHARS: usize = 4096;

#[derive(Debug)]
pub enum PropertiesError {
    Io(io::Error),
    NotFound(PathBuf),
    Invalid(String),
    Unsupported(String),
    TooLarge { size: u64, limit: u64 },
    ReadOnly(PathBuf),
}

impl fmt::Display for PropertiesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PropertiesError::Io(e) => write!(f, "{e}"),
            PropertiesError::NotFound(p) => write!(f, "not found: {}", p.display()),
            PropertiesError::Invalid(m) => write!(f, "invalid: {m}"),
            PropertiesError::Unsupported(m) => write!(f, "unsupported: {m}"),
            PropertiesError::TooLarge { size, limit } => {
                write!(f, "file is {size} bytes, tag-edit limit is {limit}")
            }
            PropertiesError::ReadOnly(p) => {
                write!(f, "file is read-only: {}", p.display())
            }
        }
    }
}

impl std::error::Error for PropertiesError {}

impl From<io::Error> for PropertiesError {
    fn from(e: io::Error) -> Self {
        PropertiesError::Io(e)
    }
}

pub type PropertiesResult<T> = Result<T, PropertiesError>;

fn system_time_to_unix(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

fn unix_to_system_time(unix: i64) -> SystemTime {
    if unix >= 0 {
        UNIX_EPOCH + Duration::from_secs(unix as u64)
    } else {
        UNIX_EPOCH - Duration::from_secs(unix.unsigned_abs())
    }
}

// ---------------------------------------------------------------------------
// Property snapshots (General tab)
// ---------------------------------------------------------------------------

/// Recursive folder totals, bounded so Properties on a huge tree
/// stays responsive; `truncated` says the cap was hit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderTotals {
    pub files: u64,
    pub folders: u64,
    pub symlinks: u64,
    pub bytes: u64,
    pub entries_scanned: usize,
    pub truncated: bool,
    pub unreadable: u64,
}

/// One item's property snapshot. Platform-specific fields are
/// `None` where the OS does not expose them (never fabricated).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileProperties {
    pub path: PathBuf,
    pub name: String,
    pub parent: Option<PathBuf>,
    pub extension: String,
    pub kind: Kind,
    pub kind_label: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    /// Target of a symlink, as stored (may be relative/broken).
    pub link_target: Option<PathBuf>,
    pub link_broken: bool,
    /// File size; for folders the recursive total when scanned.
    pub size: u64,
    /// Allocated bytes on disk where the platform reports blocks.
    pub size_on_disk: Option<u64>,
    pub folder_totals: Option<FolderTotals>,
    pub created_unix: Option<i64>,
    pub modified_unix: Option<i64>,
    pub accessed_unix: Option<i64>,
    pub readonly: bool,
    pub hidden: bool,
    /// Unix permission bits (low 12) on Unix, else `None`.
    pub unix_mode: Option<u32>,
    pub unix_mode_symbolic: Option<String>,
    pub owner_uid: Option<u32>,
    pub owner_gid: Option<u32>,
    pub hard_links: Option<u64>,
    pub inode: Option<u64>,
    pub device: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
pub struct PropertiesOptions {
    /// Recursively total folders (bounded by `folder_scan_limit`).
    pub scan_folder: bool,
    pub folder_scan_limit: usize,
}

impl Default for PropertiesOptions {
    fn default() -> Self {
        PropertiesOptions {
            scan_folder: true,
            folder_scan_limit: DEFAULT_FOLDER_SCAN_LIMIT,
        }
    }
}

fn is_hidden_name(name: &str) -> bool {
    name.starts_with('.') && name.len() > 1
}

#[cfg(windows)]
fn windows_hidden(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x2 != 0 // FILE_ATTRIBUTE_HIDDEN
}
#[cfg(not(windows))]
fn windows_hidden(_meta: &fs::Metadata) -> bool {
    false
}

fn scan_folder(root: &Path, limit: usize) -> FolderTotals {
    let mut totals = FolderTotals::default();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => {
                totals.unreadable += 1;
                continue;
            }
        };
        for entry in entries {
            if totals.entries_scanned >= limit {
                totals.truncated = true;
                return totals;
            }
            let entry = match entry {
                Ok(e) => e,
                Err(_) => {
                    totals.unreadable += 1;
                    continue;
                }
            };
            totals.entries_scanned += 1;
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => {
                    totals.unreadable += 1;
                    continue;
                }
            };
            if ft.is_symlink() {
                totals.symlinks += 1;
            } else if ft.is_dir() {
                totals.folders += 1;
                stack.push(entry.path());
            } else {
                totals.files += 1;
                if let Ok(meta) = entry.metadata() {
                    totals.bytes = totals.bytes.saturating_add(meta.len());
                } else {
                    totals.unreadable += 1;
                }
            }
        }
    }
    totals
}

/// Property snapshot for one path (symlinks are described, not
/// followed, except that `link_broken` reports target existence).
pub fn properties_for(path: &Path) -> PropertiesResult<FileProperties> {
    properties_for_with_options(path, PropertiesOptions::default())
}

pub fn properties_for_with_options(
    path: &Path,
    options: PropertiesOptions,
) -> PropertiesResult<FileProperties> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(PropertiesError::NotFound(path.to_path_buf()));
        }
        Err(e) => return Err(e.into()),
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let extension = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    };
    let is_symlink = meta.file_type().is_symlink();
    let link_target = if is_symlink {
        fs::read_link(path).ok()
    } else {
        None
    };
    let link_broken = is_symlink && fs::metadata(path).is_err();
    let is_dir = if is_symlink {
        fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false)
    } else {
        meta.is_dir()
    };
    let kind = if is_dir {
        Kind::Folder
    } else if is_symlink && extension.is_empty() {
        Kind::Link
    } else {
        Kind::from_extension(&extension)
    };
    let folder_totals = if is_dir && !is_symlink && options.scan_folder {
        Some(scan_folder(path, options.folder_scan_limit))
    } else {
        None
    };
    let size = if let Some(t) = &folder_totals {
        t.bytes
    } else if meta.is_dir() {
        0
    } else {
        meta.len()
    };

    #[cfg(unix)]
    let (unix_mode, owner_uid, owner_gid, hard_links, inode, device, size_on_disk) = {
        use std::os::unix::fs::MetadataExt;
        (
            Some(meta.mode() & 0o7777),
            Some(meta.uid()),
            Some(meta.gid()),
            Some(meta.nlink()),
            Some(meta.ino()),
            Some(meta.dev()),
            Some(meta.blocks().saturating_mul(512)),
        )
    };
    #[cfg(not(unix))]
    let (unix_mode, owner_uid, owner_gid, hard_links, inode, device, size_on_disk) =
        (None, None, None, None, None, None, None);

    Ok(FileProperties {
        parent: path.parent().map(|p| p.to_path_buf()),
        kind_label: kind.label().to_string(),
        hidden: is_hidden_name(&name) || windows_hidden(&meta),
        readonly: meta.permissions().readonly(),
        created_unix: meta.created().ok().map(system_time_to_unix),
        modified_unix: meta.modified().ok().map(system_time_to_unix),
        accessed_unix: meta.accessed().ok().map(system_time_to_unix),
        unix_mode_symbolic: unix_mode.map(|m| permissions::symbolic_mode(m, meta.is_dir())),
        path: path.to_path_buf(),
        name,
        extension,
        kind,
        is_dir,
        is_symlink,
        link_target,
        link_broken,
        size,
        size_on_disk,
        folder_totals,
        unix_mode,
        owner_uid,
        owner_gid,
        hard_links,
        inode,
        device,
    })
}

/// Aggregate properties for a multi-selection (Explorer shows one
/// Properties sheet for the whole selection).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionProperties {
    pub items: usize,
    pub files: usize,
    pub folders: usize,
    pub symlinks: usize,
    pub missing: usize,
    /// Sum of file sizes plus recursive folder totals.
    pub total_bytes: u64,
    pub total_on_disk: Option<u64>,
    /// Deepest common parent directory of all existing items.
    pub common_parent: Option<PathBuf>,
    pub readonly_count: usize,
    pub hidden_count: usize,
    pub mode_aggregate: ModeAggregate,
    pub oldest_modified_unix: Option<i64>,
    pub newest_modified_unix: Option<i64>,
    /// Extension -> count, most common first (ties alphabetical).
    pub extensions: Vec<(String, usize)>,
    pub folder_scan_truncated: bool,
}

pub fn selection_properties(paths: &[PathBuf]) -> SelectionProperties {
    let mut out = SelectionProperties {
        items: paths.len(),
        files: 0,
        folders: 0,
        symlinks: 0,
        missing: 0,
        total_bytes: 0,
        total_on_disk: None,
        common_parent: None,
        readonly_count: 0,
        hidden_count: 0,
        mode_aggregate: permissions::aggregate_modes(&[]),
        oldest_modified_unix: None,
        newest_modified_unix: None,
        extensions: Vec::new(),
        folder_scan_truncated: false,
    };
    let mut modes: Vec<Option<u32>> = Vec::new();
    let mut ext_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut parents: Vec<PathBuf> = Vec::new();
    let mut on_disk_sum: u64 = 0;
    let mut on_disk_any = false;
    for path in paths {
        let props = match properties_for(path) {
            Ok(p) => p,
            Err(_) => {
                out.missing += 1;
                continue;
            }
        };
        if props.is_symlink {
            out.symlinks += 1;
        } else if props.is_dir {
            out.folders += 1;
        } else {
            out.files += 1;
        }
        out.total_bytes = out.total_bytes.saturating_add(props.size);
        if let Some(d) = props.size_on_disk {
            on_disk_sum = on_disk_sum.saturating_add(d);
            on_disk_any = true;
        }
        if props.readonly {
            out.readonly_count += 1;
        }
        if props.hidden {
            out.hidden_count += 1;
        }
        if let Some(t) = &props.folder_totals {
            out.folder_scan_truncated |= t.truncated;
        }
        if let Some(m) = props.modified_unix {
            out.oldest_modified_unix = Some(out.oldest_modified_unix.map_or(m, |o: i64| o.min(m)));
            out.newest_modified_unix = Some(out.newest_modified_unix.map_or(m, |n: i64| n.max(m)));
        }
        if !props.extension.is_empty() && !props.is_dir {
            *ext_counts.entry(props.extension.clone()).or_default() += 1;
        }
        modes.push(props.unix_mode);
        if let Some(parent) = props.parent {
            parents.push(parent);
        }
    }
    out.mode_aggregate = permissions::aggregate_modes(&modes);
    if on_disk_any {
        out.total_on_disk = Some(on_disk_sum);
    }
    out.common_parent = common_parent(&parents);
    let mut exts: Vec<(String, usize)> = ext_counts.into_iter().collect();
    exts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out.extensions = exts;
    out
}

fn common_parent(parents: &[PathBuf]) -> Option<PathBuf> {
    let first = parents.first()?;
    let mut common: Vec<std::ffi::OsString> = first
        .components()
        .map(|c| c.as_os_str().to_os_string())
        .collect();
    for parent in &parents[1..] {
        let comps: Vec<std::ffi::OsString> = parent
            .components()
            .map(|c| c.as_os_str().to_os_string())
            .collect();
        let mut keep = 0;
        while keep < common.len() && keep < comps.len() && common[keep] == comps[keep] {
            keep += 1;
        }
        common.truncate(keep);
        if common.is_empty() {
            return None;
        }
    }
    let mut out = PathBuf::new();
    for comp in common {
        out.push(comp);
    }
    Some(out)
}

/// Plain-text General-tab rendering (details pane / copy text).
pub fn format_properties_text(props: &FileProperties) -> String {
    let mut s = String::new();
    s.push_str(&format!("Name: {}\n", props.name));
    s.push_str(&format!("Type: {}\n", props.kind_label));
    if let Some(parent) = &props.parent {
        s.push_str(&format!("Location: {}\n", parent.display()));
    }
    s.push_str(&format!(
        "Size: {} ({} bytes)\n",
        format_size(props.size),
        props.size
    ));
    if let Some(disk) = props.size_on_disk {
        s.push_str(&format!(
            "Size on disk: {} ({} bytes)\n",
            format_size(disk),
            disk
        ));
    }
    if let Some(t) = &props.folder_totals {
        s.push_str(&format!(
            "Contains: {} files, {} folders, {} links{}\n",
            t.files,
            t.folders,
            t.symlinks,
            if t.truncated { " (scan truncated)" } else { "" }
        ));
    }
    if let Some(target) = &props.link_target {
        s.push_str(&format!(
            "Link target: {}{}\n",
            target.display(),
            if props.link_broken { " (broken)" } else { "" }
        ));
    }
    for (label, when) in [
        ("Created", props.created_unix),
        ("Modified", props.modified_unix),
        ("Accessed", props.accessed_unix),
    ] {
        if let Some(unix) = when {
            s.push_str(&format!("{label}: {}\n", format_date_utc(unix)));
        }
    }
    let mut attrs = Vec::new();
    if props.readonly {
        attrs.push("read-only");
    }
    if props.hidden {
        attrs.push("hidden");
    }
    if !attrs.is_empty() {
        s.push_str(&format!("Attributes: {}\n", attrs.join(", ")));
    }
    if let (Some(mode), Some(sym)) = (props.unix_mode, &props.unix_mode_symbolic) {
        s.push_str(&format!("Permissions: {sym} ({mode:o})\n"));
    }
    if let (Some(uid), Some(gid)) = (props.owner_uid, props.owner_gid) {
        s.push_str(&format!("Owner: uid {uid}, gid {gid}\n"));
    }
    if let Some(links) = props.hard_links {
        if links > 1 {
            s.push_str(&format!("Hard links: {links}\n"));
        }
    }
    s
}

/// Plain-text rendering of a selection aggregate.
pub fn format_selection_text(sel: &SelectionProperties) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "{} items: {} files, {} folders, {} links{}\n",
        sel.items,
        sel.files,
        sel.folders,
        sel.symlinks,
        if sel.missing > 0 {
            format!(", {} missing", sel.missing)
        } else {
            String::new()
        }
    ));
    if let Some(parent) = &sel.common_parent {
        s.push_str(&format!("Location: {}\n", parent.display()));
    }
    s.push_str(&format!(
        "Total size: {} ({} bytes){}\n",
        format_size(sel.total_bytes),
        sel.total_bytes,
        if sel.folder_scan_truncated {
            " (folder scan truncated)"
        } else {
            ""
        }
    ));
    if let Some(disk) = sel.total_on_disk {
        s.push_str(&format!(
            "Size on disk: {} ({} bytes)\n",
            format_size(disk),
            disk
        ));
    }
    if sel.readonly_count > 0 {
        s.push_str(&format!(
            "Read-only: {} of {}\n",
            sel.readonly_count, sel.items
        ));
    }
    if let (Some(old), Some(new)) = (sel.oldest_modified_unix, sel.newest_modified_unix) {
        s.push_str(&format!(
            "Modified: {} to {}\n",
            format_date_utc(old),
            format_date_utc(new)
        ));
    }
    if !sel.extensions.is_empty() {
        let list: Vec<String> = sel
            .extensions
            .iter()
            .take(8)
            .map(|(e, n)| format!(".{e} x{n}"))
            .collect();
        s.push_str(&format!("Types: {}\n", list.join(", ")));
    }
    s
}

// ---------------------------------------------------------------------------
// Attributes editor (read-only / timestamps / Unix mode) with undo
// ---------------------------------------------------------------------------

/// One batch attribute change; `None` fields are left alone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AttributeEdit {
    pub readonly: Option<bool>,
    pub modified_unix: Option<i64>,
    pub accessed_unix: Option<i64>,
    /// Unix permission bits (low 12). Unix only; elsewhere the
    /// item fails honestly instead of pretending.
    pub unix_mode: Option<u32>,
}

impl AttributeEdit {
    pub fn is_empty(&self) -> bool {
        self.readonly.is_none()
            && self.modified_unix.is_none()
            && self.accessed_unix.is_none()
            && self.unix_mode.is_none()
    }
}

/// Before-values captured for one item, enough to undo the edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeUndo {
    pub path: PathBuf,
    pub readonly: bool,
    pub modified_unix: Option<i64>,
    pub accessed_unix: Option<i64>,
    pub unix_mode: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeItemReport {
    pub path: PathBuf,
    pub applied: Vec<&'static str>,
    pub error: Option<String>,
}

impl AttributeItemReport {
    pub fn succeeded(&self) -> bool {
        self.error.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttributeReport {
    pub items: Vec<AttributeItemReport>,
    pub undo: Vec<AttributeUndo>,
}

impl AttributeReport {
    pub fn succeeded(&self) -> usize {
        self.items.iter().filter(|i| i.succeeded()).count()
    }
    pub fn failed(&self) -> usize {
        self.items.len() - self.succeeded()
    }
}

fn set_times(path: &Path, modified: Option<i64>, accessed: Option<i64>) -> io::Result<()> {
    // Read current values first so an untouched field is rewritten
    // with its existing value (set_times has no "leave alone" for
    // a field we pass; FileTimes::set_* only marks passed fields,
    // so build it field by field).
    let mut times = fs::FileTimes::new();
    if let Some(m) = modified {
        times = times.set_modified(unix_to_system_time(m));
    }
    if let Some(a) = accessed {
        times = times.set_accessed(unix_to_system_time(a));
    }
    // Write access is required on Windows; on Unix opening a
    // directory read-only still allows futimens. Try write first,
    // fall back to read so directories work on Unix.
    let file = match fs::OpenOptions::new().write(true).open(path) {
        Ok(f) => f,
        Err(_) => fs::File::open(path)?,
    };
    file.set_times(times)
}

fn apply_one_attribute_edit(
    path: &Path,
    edit: &AttributeEdit,
) -> Result<(Vec<&'static str>, AttributeUndo), PropertiesError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(PropertiesError::NotFound(path.to_path_buf()));
        }
        Err(e) => return Err(e.into()),
    };
    if meta.file_type().is_symlink() {
        return Err(PropertiesError::Unsupported(format!(
            "refusing to edit attributes through a symlink: {}",
            path.display()
        )));
    }
    if let Some(mode) = edit.unix_mode {
        permissions::validate_mode(mode).map_err(|e| PropertiesError::Invalid(e.to_string()))?;
    }
    let undo = AttributeUndo {
        path: path.to_path_buf(),
        readonly: meta.permissions().readonly(),
        modified_unix: meta.modified().ok().map(system_time_to_unix),
        accessed_unix: meta.accessed().ok().map(system_time_to_unix),
        unix_mode: permissions::unix_mode(path).ok().flatten(),
    };
    let mut applied: Vec<&'static str> = Vec::new();

    // Clear read-only first when the edit asks for it, so the time
    // edit below can open the file for writing.
    if edit.readonly == Some(false) && undo.readonly {
        let mut perms = meta.permissions();
        perms.set_readonly(false);
        fs::set_permissions(path, perms)?;
        applied.push("readonly");
    }
    if edit.modified_unix.is_some() || edit.accessed_unix.is_some() {
        set_times(path, edit.modified_unix, edit.accessed_unix).map_err(|e| {
            if undo.readonly && edit.readonly != Some(false) {
                PropertiesError::ReadOnly(path.to_path_buf())
            } else {
                PropertiesError::Io(e)
            }
        })?;
        if edit.modified_unix.is_some() {
            applied.push("modified");
        }
        if edit.accessed_unix.is_some() {
            applied.push("accessed");
        }
    }
    if let Some(mode) = edit.unix_mode {
        #[cfg(unix)]
        {
            permissions::set_unix_mode(path, mode)
                .map_err(|e| PropertiesError::Invalid(e.to_string()))?;
            applied.push("unix_mode");
        }
        #[cfg(not(unix))]
        {
            let _ = mode;
            return Err(PropertiesError::Unsupported(
                "Unix mode editing is not available on this platform".to_string(),
            ));
        }
    }
    // Set read-only last so it cannot block the edits above.
    if edit.readonly == Some(true) && !undo.readonly {
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_readonly(true);
        fs::set_permissions(path, perms)?;
        applied.push("readonly");
    } else if edit.readonly == Some(false) && !undo.readonly {
        // Already writable: record as applied (idempotent edit).
        if !applied.contains(&"readonly") {
            applied.push("readonly");
        }
    } else if edit.readonly == Some(true) && undo.readonly {
        applied.push("readonly");
    }
    Ok((applied, undo))
}

/// Apply one attribute edit to many paths. Per-item failures are
/// reported, never abort the batch; before-values for every
/// succeeded item are returned for [`undo_attribute_edits`].
pub fn apply_attribute_edits(paths: &[PathBuf], edit: &AttributeEdit) -> AttributeReport {
    let mut report = AttributeReport::default();
    if edit.is_empty() {
        for path in paths {
            report.items.push(AttributeItemReport {
                path: path.clone(),
                applied: Vec::new(),
                error: Some("empty attribute edit".to_string()),
            });
        }
        return report;
    }
    for path in paths {
        match apply_one_attribute_edit(path, edit) {
            Ok((applied, undo)) => {
                report.items.push(AttributeItemReport {
                    path: path.clone(),
                    applied,
                    error: None,
                });
                report.undo.push(undo);
            }
            Err(e) => report.items.push(AttributeItemReport {
                path: path.clone(),
                applied: Vec::new(),
                error: Some(e.to_string()),
            }),
        }
    }
    report
}

/// Restore before-values captured by [`apply_attribute_edits`].
pub fn undo_attribute_edits(undo: &[AttributeUndo]) -> AttributeReport {
    let mut report = AttributeReport::default();
    for item in undo {
        let edit = AttributeEdit {
            readonly: Some(item.readonly),
            modified_unix: item.modified_unix,
            accessed_unix: item.accessed_unix,
            unix_mode: item.unix_mode,
        };
        match apply_one_attribute_edit(&item.path, &edit) {
            Ok((applied, _)) => report.items.push(AttributeItemReport {
                path: item.path.clone(),
                applied,
                error: None,
            }),
            Err(e) => report.items.push(AttributeItemReport {
                path: item.path.clone(),
                applied: Vec::new(),
                error: Some(e.to_string()),
            }),
        }
    }
    report
}

// ---------------------------------------------------------------------------
// Embedded metadata (Details tab) editing
// ---------------------------------------------------------------------------

/// A Details-tab field editable across formats. Each format maps
/// it to its native key (ID3 frame / Vorbis key / PNG keyword);
/// JPEG supports only `Comment` (its `COM` segment) — other fields
/// are refused per-file rather than silently dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TagField {
    Title,
    Artist,
    Album,
    Year,
    Track,
    Genre,
    Composer,
    Comment,
}

impl TagField {
    pub fn label(self) -> &'static str {
        match self {
            TagField::Title => "Title",
            TagField::Artist => "Artist",
            TagField::Album => "Album",
            TagField::Year => "Year",
            TagField::Track => "Track",
            TagField::Genre => "Genre",
            TagField::Composer => "Composer",
            TagField::Comment => "Comment",
        }
    }
    fn id3_frame(self, major: u8) -> &'static [u8; 4] {
        match self {
            TagField::Title => b"TIT2",
            TagField::Artist => b"TPE1",
            TagField::Album => b"TALB",
            // v2.4 renamed TYER to TDRC.
            TagField::Year => {
                if major == 4 {
                    b"TDRC"
                } else {
                    b"TYER"
                }
            }
            TagField::Track => b"TRCK",
            TagField::Genre => b"TCON",
            TagField::Composer => b"TCOM",
            TagField::Comment => b"COMM",
        }
    }
    fn vorbis_key(self) -> &'static str {
        match self {
            TagField::Title => "TITLE",
            TagField::Artist => "ARTIST",
            TagField::Album => "ALBUM",
            TagField::Year => "DATE",
            TagField::Track => "TRACKNUMBER",
            TagField::Genre => "GENRE",
            TagField::Composer => "COMPOSER",
            TagField::Comment => "COMMENT",
        }
    }
    fn png_keyword(self) -> &'static str {
        match self {
            TagField::Title => "Title",
            TagField::Artist => "Author",
            TagField::Album => "Album",
            TagField::Year => "Creation Time",
            TagField::Track => "Track",
            TagField::Genre => "Genre",
            TagField::Composer => "Composer",
            TagField::Comment => "Comment",
        }
    }
    fn from_vorbis_key(key: &str) -> Option<TagField> {
        match key.to_ascii_uppercase().as_str() {
            "TITLE" => Some(TagField::Title),
            "ARTIST" => Some(TagField::Artist),
            "ALBUM" => Some(TagField::Album),
            "DATE" | "YEAR" => Some(TagField::Year),
            "TRACKNUMBER" => Some(TagField::Track),
            "GENRE" => Some(TagField::Genre),
            "COMPOSER" => Some(TagField::Composer),
            "COMMENT" | "DESCRIPTION" => Some(TagField::Comment),
            _ => None,
        }
    }
    fn from_png_keyword(keyword: &str) -> Option<TagField> {
        match keyword {
            "Title" => Some(TagField::Title),
            "Author" => Some(TagField::Artist),
            "Album" => Some(TagField::Album),
            "Creation Time" => Some(TagField::Year),
            "Track" => Some(TagField::Track),
            "Genre" => Some(TagField::Genre),
            "Composer" => Some(TagField::Composer),
            "Comment" | "Description" => Some(TagField::Comment),
            _ => None,
        }
    }
}

/// Which embedded format a file carries (by magic bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagFormat {
    Id3v2,
    Flac,
    Png,
    Jpeg,
    /// Bare MP3 frame stream with no tag yet (a tag can be created).
    Mp3NoTag,
}

impl TagFormat {
    pub fn label(self) -> &'static str {
        match self {
            TagFormat::Id3v2 => "ID3v2",
            TagFormat::Flac => "FLAC Vorbis comment",
            TagFormat::Png => "PNG text chunks",
            TagFormat::Jpeg => "JPEG segments",
            TagFormat::Mp3NoTag => "MP3 (no tag yet)",
        }
    }
}

/// Current tag values, in field order, duplicates collapsed to the
/// first value (multi-value frames stay untouched on edit unless
/// their field is edited).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagSet {
    pub format: TagFormat,
    pub fields: Vec<(TagField, String)>,
}

impl TagSet {
    pub fn get(&self, field: TagField) -> Option<&str> {
        self.fields
            .iter()
            .find(|(f, _)| *f == field)
            .map(|(_, v)| v.as_str())
    }
}

/// One field change: `Some(value)` sets, `None` removes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagEdit {
    pub field: TagField,
    pub value: Option<String>,
}

impl TagEdit {
    pub fn set(field: TagField, value: impl Into<String>) -> TagEdit {
        TagEdit {
            field,
            value: Some(value.into()),
        }
    }
    pub fn remove(field: TagField) -> TagEdit {
        TagEdit { field, value: None }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TagEditOptions {
    /// Restore the original modification time after the rewrite
    /// (Explorer's tag edit normally bumps it; batch retagging of
    /// an archive often must not).
    pub preserve_modified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagEditReport {
    pub path: PathBuf,
    pub format: TagFormat,
    pub fields_changed: Vec<TagField>,
    pub bytes_before: u64,
    pub bytes_after: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchTagReport {
    pub edited: Vec<TagEditReport>,
    pub failures: Vec<(PathBuf, String)>,
}

impl BatchTagReport {
    pub fn succeeded(&self) -> usize {
        self.edited.len()
    }
    pub fn failed(&self) -> usize {
        self.failures.len()
    }
}

/// Validate one tag value: non-empty after trim, bounded, no
/// control characters except none at all (tags are single-line in
/// every Details pane), year/track shapes checked loosely.
pub fn validate_tag_value(field: TagField, value: &str) -> PropertiesResult<String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(PropertiesError::Invalid(format!(
            "{} must not be empty (remove the field instead)",
            field.label()
        )));
    }
    if value.chars().count() > MAX_TAG_VALUE_CHARS {
        return Err(PropertiesError::Invalid(format!(
            "{} exceeds {MAX_TAG_VALUE_CHARS} characters",
            field.label()
        )));
    }
    if value.chars().any(|c| c.is_control()) {
        return Err(PropertiesError::Invalid(format!(
            "{} contains control characters",
            field.label()
        )));
    }
    match field {
        TagField::Year => {
            // Accept YYYY, YYYY-MM, YYYY-MM-DD (ID3 TDRC / Vorbis DATE).
            let ok = value.len() >= 4
                && value[..4].bytes().all(|b| b.is_ascii_digit())
                && (value.len() == 4
                    || (value.as_bytes().get(4) == Some(&b'-')
                        && value[5..].bytes().all(|b| b.is_ascii_digit() || b == b'-')));
            if !ok {
                return Err(PropertiesError::Invalid(format!(
                    "Year must start with a 4-digit year, got {value:?}"
                )));
            }
        }
        TagField::Track => {
            // Accept N or N/M.
            let ok = value
                .split('/')
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                && value.matches('/').count() <= 1;
            if !ok {
                return Err(PropertiesError::Invalid(format!(
                    "Track must be a number or N/M, got {value:?}"
                )));
            }
        }
        _ => {}
    }
    Ok(value.to_string())
}

fn validated_edits(edits: &[TagEdit]) -> PropertiesResult<Vec<TagEdit>> {
    let mut out: Vec<TagEdit> = Vec::new();
    for edit in edits {
        // Last edit for a field wins.
        out.retain(|e: &TagEdit| e.field != edit.field);
        let value = match &edit.value {
            Some(v) => Some(validate_tag_value(edit.field, v)?),
            None => None,
        };
        out.push(TagEdit {
            field: edit.field,
            value,
        });
    }
    if out.is_empty() {
        return Err(PropertiesError::Invalid("no tag edits given".to_string()));
    }
    Ok(out)
}

fn detect_tag_format(data: &[u8]) -> Option<TagFormat> {
    if data.starts_with(b"ID3") {
        Some(TagFormat::Id3v2)
    } else if data.starts_with(b"fLaC") {
        Some(TagFormat::Flac)
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(TagFormat::Png)
    } else if data.starts_with(&[0xFF, 0xD8]) {
        Some(TagFormat::Jpeg)
    } else if data.len() >= 2 && data[0] == 0xFF && data[1] & 0xE0 == 0xE0 {
        // MPEG audio frame sync.
        Some(TagFormat::Mp3NoTag)
    } else {
        None
    }
}

fn read_for_tag_edit(path: &Path) -> PropertiesResult<(Vec<u8>, fs::Metadata)> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(PropertiesError::NotFound(path.to_path_buf()));
        }
        Err(e) => return Err(e.into()),
    };
    if meta.is_dir() {
        return Err(PropertiesError::Invalid(format!(
            "not a file: {}",
            path.display()
        )));
    }
    if meta.permissions().readonly() {
        return Err(PropertiesError::ReadOnly(path.to_path_buf()));
    }
    if meta.len() > MAX_TAG_EDIT_BYTES {
        return Err(PropertiesError::TooLarge {
            size: meta.len(),
            limit: MAX_TAG_EDIT_BYTES,
        });
    }
    Ok((fs::read(path)?, meta))
}

/// Atomic whole-file rewrite: temp file beside the target, same
/// permissions, fsync, rename over. The original survives any
/// failure before the rename.
fn atomic_rewrite(
    path: &Path,
    data: &[u8],
    meta: &fs::Metadata,
    preserve_modified: bool,
) -> PropertiesResult<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let tmp = parent.join(format!(".crabby-props-{}-{n}.tmp", std::process::id()));
    let result = (|| -> io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.set_permissions(meta.permissions())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        if preserve_modified {
            if let Ok(modified) = meta.modified() {
                let _ = set_times(path, Some(system_time_to_unix(modified)), None);
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(PropertiesError::from)
}

// --- ID3v2 -----------------------------------------------------------------

fn synchsafe(size: usize) -> [u8; 4] {
    [
        ((size >> 21) & 0x7F) as u8,
        ((size >> 14) & 0x7F) as u8,
        ((size >> 7) & 0x7F) as u8,
        (size & 0x7F) as u8,
    ]
}

fn read_synchsafe(b: &[u8]) -> usize {
    ((b[0] as usize & 0x7F) << 21)
        | ((b[1] as usize & 0x7F) << 14)
        | ((b[2] as usize & 0x7F) << 7)
        | (b[3] as usize & 0x7F)
}

fn decode_id3_text(body: &[u8]) -> String {
    if body.is_empty() {
        return String::new();
    }
    let (encoding, rest) = (body[0], &body[1..]);
    let text = match encoding {
        0 => rest.iter().map(|&b| b as char).collect::<String>(),
        3 => String::from_utf8_lossy(rest).into_owned(),
        1 | 2 => {
            let (big_endian, bytes) = if encoding == 1 {
                if rest.starts_with(&[0xFF, 0xFE]) {
                    (false, &rest[2..])
                } else if rest.starts_with(&[0xFE, 0xFF]) {
                    (true, &rest[2..])
                } else {
                    (true, rest)
                }
            } else {
                (true, rest)
            };
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| {
                    if big_endian {
                        u16::from_be_bytes([c[0], c[1]])
                    } else {
                        u16::from_le_bytes([c[0], c[1]])
                    }
                })
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::from_utf8_lossy(rest).into_owned(),
    };
    text.trim_end_matches('\0').trim().to_string()
}

fn encode_id3_text(major: u8, value: &str) -> Vec<u8> {
    if major == 4 {
        let mut out = vec![3u8]; // UTF-8
        out.extend_from_slice(value.as_bytes());
        out
    } else {
        // v2.3 has no UTF-8 encoding byte; UTF-16LE with BOM.
        let mut out = vec![1u8, 0xFF, 0xFE];
        for unit in value.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }
}

struct Id3Tag {
    major: u8,
    /// (frame id, raw body) in original order, padding dropped.
    frames: Vec<([u8; 4], Vec<u8>)>,
    /// Offset where audio data begins.
    audio_start: usize,
}

fn parse_id3(data: &[u8]) -> PropertiesResult<Id3Tag> {
    if !data.starts_with(b"ID3") || data.len() < 10 {
        return Err(PropertiesError::Invalid("not an ID3v2 tag".to_string()));
    }
    let major = data[3];
    if major != 3 && major != 4 {
        return Err(PropertiesError::Unsupported(format!(
            "ID3v2.{major} editing (only v2.3/v2.4 are written)"
        )));
    }
    let flags = data[5];
    if flags & 0x80 != 0 || flags & 0x40 != 0 || flags & 0x10 != 0 {
        return Err(PropertiesError::Unsupported(
            "ID3 tag uses unsynchronisation/extended header/footer; refusing to rewrite"
                .to_string(),
        ));
    }
    let tag_size = read_synchsafe(&data[6..10]);
    let end = (10 + tag_size).min(data.len());
    let mut frames = Vec::new();
    let mut pos = 10usize;
    while pos + 10 <= end {
        let id: [u8; 4] = data[pos..pos + 4].try_into().unwrap();
        if id[0] == 0 {
            break; // padding
        }
        if !id
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            break; // corrupt tail: treat rest as padding
        }
        let size = if major == 4 {
            read_synchsafe(&data[pos + 4..pos + 8])
        } else {
            u32::from_be_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize
        };
        let body = match data.get(pos + 10..pos + 10 + size) {
            Some(b) if pos + 10 + size <= end => b.to_vec(),
            _ => break,
        };
        frames.push((id, body));
        pos += 10 + size;
    }
    Ok(Id3Tag {
        major,
        frames,
        audio_start: 10 + tag_size,
    })
}

fn id3_field_of(id: &[u8; 4]) -> Option<TagField> {
    match id {
        b"TIT2" => Some(TagField::Title),
        b"TPE1" => Some(TagField::Artist),
        b"TALB" => Some(TagField::Album),
        b"TYER" | b"TDRC" => Some(TagField::Year),
        b"TRCK" => Some(TagField::Track),
        b"TCON" => Some(TagField::Genre),
        b"TCOM" => Some(TagField::Composer),
        b"COMM" => Some(TagField::Comment),
        _ => None,
    }
}

fn decode_comm(body: &[u8]) -> String {
    // encoding(1) + language(3) + descriptor(null-terminated) + text
    if body.len() < 5 {
        return String::new();
    }
    let encoding = body[0];
    let rest = &body[4..];
    let text_start = if encoding == 1 || encoding == 2 {
        let mut i = 0;
        while i + 1 < rest.len() && !(rest[i] == 0 && rest[i + 1] == 0) {
            i += 2;
        }
        (i + 2).min(rest.len())
    } else {
        match rest.iter().position(|&b| b == 0) {
            Some(i) => i + 1,
            None => return String::new(),
        }
    };
    let mut synthetic = vec![encoding];
    synthetic.extend_from_slice(&rest[text_start..]);
    decode_id3_text(&synthetic)
}

fn encode_comm(major: u8, value: &str) -> Vec<u8> {
    let text = encode_id3_text(major, value);
    let mut out = vec![text[0]];
    out.extend_from_slice(b"eng");
    // Empty descriptor, terminated per encoding width.
    if text[0] == 1 {
        out.extend_from_slice(&[0, 0]);
    } else {
        out.push(0);
    }
    out.extend_from_slice(&text[1..]);
    out
}

fn edit_id3(data: &[u8], edits: &[TagEdit]) -> PropertiesResult<Vec<u8>> {
    let (major, mut frames, audio): (u8, Vec<([u8; 4], Vec<u8>)>, &[u8]) =
        if data.starts_with(b"ID3") {
            let tag = parse_id3(data)?;
            let audio = data.get(tag.audio_start..).unwrap_or(&[]);
            (tag.major, tag.frames, audio)
        } else {
            (4, Vec::new(), data)
        };
    for edit in edits {
        let frame_id = *edit.field.id3_frame(major);
        // Drop every existing frame for the field (incl. the other
        // year's spelling) so no stale duplicate survives.
        frames.retain(|(id, _)| id3_field_of(id) != Some(edit.field));
        if let Some(value) = &edit.value {
            let body = if edit.field == TagField::Comment {
                encode_comm(major, value)
            } else {
                encode_id3_text(major, value)
            };
            frames.push((frame_id, body));
        }
    }
    let mut body = Vec::new();
    for (id, frame_body) in &frames {
        body.extend_from_slice(id);
        if major == 4 {
            body.extend_from_slice(&synchsafe(frame_body.len()));
        } else {
            body.extend_from_slice(&(frame_body.len() as u32).to_be_bytes());
        }
        body.extend_from_slice(&[0, 0]); // frame flags
        body.extend_from_slice(frame_body);
    }
    body.resize(body.len() + 1024, 0); // padding for future edits
    let mut out = Vec::with_capacity(10 + body.len() + audio.len());
    out.extend_from_slice(b"ID3");
    out.extend_from_slice(&[major, 0, 0]);
    out.extend_from_slice(&synchsafe(body.len()));
    out.extend_from_slice(&body);
    out.extend_from_slice(audio);
    Ok(out)
}

fn read_id3_tags(data: &[u8]) -> PropertiesResult<TagSet> {
    if !data.starts_with(b"ID3") {
        return Ok(TagSet {
            format: TagFormat::Mp3NoTag,
            fields: Vec::new(),
        });
    }
    let tag = parse_id3(data)?;
    let mut fields: Vec<(TagField, String)> = Vec::new();
    for (id, body) in &tag.frames {
        if let Some(field) = id3_field_of(id) {
            if fields.iter().any(|(f, _)| *f == field) {
                continue;
            }
            let value = if field == TagField::Comment {
                decode_comm(body)
            } else {
                decode_id3_text(body)
            };
            if !value.is_empty() {
                fields.push((field, value));
            }
        }
    }
    Ok(TagSet {
        format: TagFormat::Id3v2,
        fields,
    })
}

// --- FLAC ------------------------------------------------------------------

struct FlacBlock {
    block_type: u8,
    body: Vec<u8>,
}

fn parse_flac_blocks(data: &[u8]) -> PropertiesResult<(Vec<FlacBlock>, usize)> {
    if !data.starts_with(b"fLaC") {
        return Err(PropertiesError::Invalid("not a FLAC stream".to_string()));
    }
    let mut blocks = Vec::new();
    let mut pos = 4usize;
    loop {
        let header = *data
            .get(pos)
            .ok_or_else(|| PropertiesError::Invalid("truncated FLAC metadata".to_string()))?;
        let last = header & 0x80 != 0;
        let block_type = header & 0x7F;
        if block_type == 127 {
            return Err(PropertiesError::Invalid(
                "FLAC metadata block type 127 is invalid".to_string(),
            ));
        }
        let len = ((data.get(pos + 1).copied().unwrap_or(0) as usize) << 16)
            | ((data.get(pos + 2).copied().unwrap_or(0) as usize) << 8)
            | (data.get(pos + 3).copied().unwrap_or(0) as usize);
        let body = data
            .get(pos + 4..pos + 4 + len)
            .ok_or_else(|| PropertiesError::Invalid("truncated FLAC metadata block".to_string()))?
            .to_vec();
        blocks.push(FlacBlock { block_type, body });
        pos += 4 + len;
        if last {
            break;
        }
        if blocks.len() > 128 {
            return Err(PropertiesError::Invalid(
                "implausible FLAC metadata block count".to_string(),
            ));
        }
    }
    if blocks.first().map(|b| b.block_type) != Some(0) {
        return Err(PropertiesError::Invalid(
            "FLAC stream does not start with STREAMINFO".to_string(),
        ));
    }
    Ok((blocks, pos))
}

fn parse_vorbis_entries(body: &[u8]) -> PropertiesResult<(String, Vec<(String, String)>)> {
    let le32 = |off: usize| -> PropertiesResult<usize> {
        let s = body
            .get(off..off + 4)
            .ok_or_else(|| PropertiesError::Invalid("truncated Vorbis comment".to_string()))?;
        Ok(u32::from_le_bytes(s.try_into().unwrap()) as usize)
    };
    let vendor_len = le32(0)?;
    let vendor = body
        .get(4..4 + vendor_len)
        .ok_or_else(|| PropertiesError::Invalid("truncated Vorbis vendor".to_string()))?;
    let vendor = String::from_utf8_lossy(vendor).into_owned();
    let mut pos = 4 + vendor_len;
    let count = le32(pos)?;
    pos += 4;
    if count > 100_000 {
        return Err(PropertiesError::Invalid(
            "implausible Vorbis comment count".to_string(),
        ));
    }
    let mut entries = Vec::new();
    for _ in 0..count {
        let len = le32(pos)?;
        pos += 4;
        let raw = body
            .get(pos..pos + len)
            .ok_or_else(|| PropertiesError::Invalid("truncated Vorbis entry".to_string()))?;
        pos += len;
        let text = String::from_utf8_lossy(raw);
        if let Some((key, value)) = text.split_once('=') {
            entries.push((key.to_string(), value.to_string()));
        }
    }
    Ok((vendor, entries))
}

fn build_vorbis_body(vendor: &str, entries: &[(String, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    out.extend_from_slice(vendor.as_bytes());
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for (key, value) in entries {
        let entry = format!("{key}={value}");
        out.extend_from_slice(&(entry.len() as u32).to_le_bytes());
        out.extend_from_slice(entry.as_bytes());
    }
    out
}

fn edit_flac(data: &[u8], edits: &[TagEdit]) -> PropertiesResult<Vec<u8>> {
    let (mut blocks, audio_start) = parse_flac_blocks(data)?;
    let original_meta_len = audio_start;
    let comment_idx = blocks.iter().position(|b| b.block_type == 4);
    let (vendor, mut entries) = match comment_idx {
        Some(i) => parse_vorbis_entries(&blocks[i].body)?,
        None => ("CrabbyFiles".to_string(), Vec::new()),
    };
    for edit in edits {
        let key = edit.field.vorbis_key();
        entries.retain(|(k, _)| TagField::from_vorbis_key(k) != Some(edit.field));
        if let Some(value) = &edit.value {
            entries.push((key.to_string(), value.clone()));
        }
    }
    let comment = FlacBlock {
        block_type: 4,
        body: build_vorbis_body(&vendor, &entries),
    };
    // Drop old comment + padding; padding is rebuilt below to keep
    // the total metadata size (and thus audio offset) stable when
    // the new comment fits in the old footprint.
    blocks.retain(|b| b.block_type != 4 && b.block_type != 1);
    blocks.insert(1.min(blocks.len()), comment);
    let new_meta_len: usize = 4 + blocks.iter().map(|b| 4 + b.body.len()).sum::<usize>();
    if new_meta_len + 4 <= original_meta_len {
        let pad = original_meta_len - new_meta_len - 4;
        blocks.push(FlacBlock {
            block_type: 1,
            body: vec![0u8; pad],
        });
    }
    let mut out = Vec::with_capacity(data.len());
    out.extend_from_slice(b"fLaC");
    let last = blocks.len() - 1;
    for (i, block) in blocks.iter().enumerate() {
        out.push(block.block_type | if i == last { 0x80 } else { 0 });
        let len = block.body.len();
        out.extend_from_slice(&[(len >> 16) as u8, (len >> 8) as u8, len as u8]);
        out.extend_from_slice(&block.body);
    }
    out.extend_from_slice(&data[audio_start..]);
    Ok(out)
}

fn read_flac_tags(data: &[u8]) -> PropertiesResult<TagSet> {
    let (blocks, _) = parse_flac_blocks(data)?;
    let mut fields: Vec<(TagField, String)> = Vec::new();
    if let Some(block) = blocks.iter().find(|b| b.block_type == 4) {
        let (_, entries) = parse_vorbis_entries(&block.body)?;
        for (key, value) in entries {
            if let Some(field) = TagField::from_vorbis_key(&key) {
                if !value.trim().is_empty() && !fields.iter().any(|(f, _)| *f == field) {
                    fields.push((field, value));
                }
            }
        }
    }
    Ok(TagSet {
        format: TagFormat::Flac,
        fields,
    })
}

// --- PNG -------------------------------------------------------------------

struct PngChunk {
    chunk_type: [u8; 4],
    body: Vec<u8>,
}

fn parse_png_chunks(data: &[u8]) -> PropertiesResult<Vec<PngChunk>> {
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(PropertiesError::Invalid("not a PNG image".to_string()));
    }
    let mut chunks = Vec::new();
    let mut pos = 8usize;
    loop {
        let header = data
            .get(pos..pos + 8)
            .ok_or_else(|| PropertiesError::Invalid("truncated PNG chunk".to_string()))?;
        let len = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let chunk_type: [u8; 4] = header[4..8].try_into().unwrap();
        let body = data
            .get(pos + 8..pos + 8 + len)
            .ok_or_else(|| PropertiesError::Invalid("truncated PNG chunk body".to_string()))?;
        let crc_bytes = data
            .get(pos + 8 + len..pos + 12 + len)
            .ok_or_else(|| PropertiesError::Invalid("truncated PNG CRC".to_string()))?;
        let stored_crc = u32::from_be_bytes(crc_bytes.try_into().unwrap());
        let mut crc_input = Vec::with_capacity(4 + len);
        crc_input.extend_from_slice(&chunk_type);
        crc_input.extend_from_slice(body);
        if crate::archive::crc32(&crc_input) != stored_crc {
            return Err(PropertiesError::Invalid(format!(
                "PNG chunk {} has a bad CRC; refusing to rewrite",
                String::from_utf8_lossy(&chunk_type)
            )));
        }
        let is_iend = &chunk_type == b"IEND";
        chunks.push(PngChunk {
            chunk_type,
            body: body.to_vec(),
        });
        pos += 12 + len;
        if is_iend {
            break;
        }
        if chunks.len() > 100_000 {
            return Err(PropertiesError::Invalid(
                "implausible PNG chunk count".to_string(),
            ));
        }
    }
    if chunks.first().map(|c| &c.chunk_type) != Some(b"IHDR") {
        return Err(PropertiesError::Invalid(
            "PNG does not start with IHDR".to_string(),
        ));
    }
    Ok(chunks)
}

fn write_png(chunks: &[PngChunk]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    for chunk in chunks {
        out.extend_from_slice(&(chunk.body.len() as u32).to_be_bytes());
        out.extend_from_slice(&chunk.chunk_type);
        out.extend_from_slice(&chunk.body);
        let mut crc_input = Vec::with_capacity(4 + chunk.body.len());
        crc_input.extend_from_slice(&chunk.chunk_type);
        crc_input.extend_from_slice(&chunk.body);
        out.extend_from_slice(&crate::archive::crc32(&crc_input).to_be_bytes());
    }
    out
}

/// (keyword, value) of a text chunk, if it is one and decodes.
fn png_text_entry(chunk: &PngChunk) -> Option<(String, String)> {
    if !matches!(&chunk.chunk_type, b"tEXt" | b"iTXt" | b"zTXt") {
        return None;
    }
    let body = &chunk.body;
    let nul = body.iter().position(|&b| b == 0)?;
    let keyword = String::from_utf8_lossy(&body[..nul]).into_owned();
    let value = match &chunk.chunk_type {
        b"tEXt" => body[nul + 1..].iter().map(|&b| b as char).collect(),
        b"zTXt" => {
            // keyword\0 compression-method(0=deflate) compressed text
            let compressed = body.get(nul + 2..)?;
            let raw = crate::archive::inflate(compressed).ok()?;
            raw.iter().map(|&b| b as char).collect()
        }
        b"iTXt" => {
            // keyword\0 compflag compmethod language\0 translated\0 text
            let mut rest = body.get(nul + 1..)?;
            let comp_flag = *rest.first()?;
            rest = rest.get(2..)?; // flag + method
            let lang_end = rest.iter().position(|&b| b == 0)?;
            rest = rest.get(lang_end + 1..)?;
            let trans_end = rest.iter().position(|&b| b == 0)?;
            let text = rest.get(trans_end + 1..)?;
            if comp_flag == 1 {
                let raw = crate::archive::inflate(text).ok()?;
                String::from_utf8_lossy(&raw).into_owned()
            } else {
                String::from_utf8_lossy(text).into_owned()
            }
        }
        _ => return None,
    };
    Some((keyword, value.trim().to_string()))
}

fn build_itxt(keyword: &str, value: &str) -> PngChunk {
    let mut body = Vec::new();
    body.extend_from_slice(keyword.as_bytes());
    body.push(0);
    body.push(0); // not compressed
    body.push(0); // compression method
    body.push(0); // empty language tag
    body.push(0); // empty translated keyword
    body.extend_from_slice(value.as_bytes());
    PngChunk {
        chunk_type: *b"iTXt",
        body,
    }
}

fn edit_png(data: &[u8], edits: &[TagEdit]) -> PropertiesResult<Vec<u8>> {
    let mut chunks = parse_png_chunks(data)?;
    for edit in edits {
        let keyword = edit.field.png_keyword();
        chunks.retain(|chunk| match png_text_entry(chunk) {
            Some((k, _)) => TagField::from_png_keyword(&k) != Some(edit.field),
            None => true,
        });
        if let Some(value) = &edit.value {
            let insert_at = chunks
                .iter()
                .position(|c| &c.chunk_type == b"IDAT")
                .unwrap_or(chunks.len().saturating_sub(1));
            chunks.insert(insert_at, build_itxt(keyword, value));
        }
    }
    Ok(write_png(&chunks))
}

fn read_png_tags(data: &[u8]) -> PropertiesResult<TagSet> {
    let chunks = parse_png_chunks(data)?;
    let mut fields: Vec<(TagField, String)> = Vec::new();
    for chunk in &chunks {
        if let Some((keyword, value)) = png_text_entry(chunk) {
            if let Some(field) = TagField::from_png_keyword(&keyword) {
                if !value.is_empty() && !fields.iter().any(|(f, _)| *f == field) {
                    fields.push((field, value));
                }
            }
        }
    }
    Ok(TagSet {
        format: TagFormat::Png,
        fields,
    })
}

// --- JPEG ------------------------------------------------------------------

struct JpegSegment {
    marker: u8,
    /// Segment payload (without marker/length); empty for
    /// standalone markers. `None` marks the SOS tail (scan data
    /// through EOF, kept verbatim).
    body: Option<Vec<u8>>,
}

fn parse_jpeg_segments(data: &[u8]) -> PropertiesResult<Vec<JpegSegment>> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return Err(PropertiesError::Invalid("not a JPEG image".to_string()));
    }
    let mut segments = Vec::new();
    let mut pos = 2usize;
    loop {
        // Find marker prefix, skipping fill 0xFF bytes.
        if data.get(pos) != Some(&0xFF) {
            return Err(PropertiesError::Invalid(format!(
                "corrupt JPEG: expected marker at offset {pos}"
            )));
        }
        while data.get(pos) == Some(&0xFF) && data.get(pos + 1) == Some(&0xFF) {
            pos += 1;
        }
        let marker = *data
            .get(pos + 1)
            .ok_or_else(|| PropertiesError::Invalid("truncated JPEG marker".to_string()))?;
        if marker == 0xDA {
            // SOS: header + entropy-coded data + EOI, verbatim tail.
            segments.push(JpegSegment { marker, body: None });
            // Stash the tail offset in a trailing pseudo-segment is
            // unnecessary: caller keeps `data[pos..]` via tail fn.
            segments.push(JpegSegment {
                marker: 0,
                body: Some(data[pos..].to_vec()),
            });
            return Ok(segments);
        }
        if marker == 0xD9 {
            segments.push(JpegSegment {
                marker,
                body: Some(Vec::new()),
            });
            return Ok(segments);
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            segments.push(JpegSegment {
                marker,
                body: Some(Vec::new()),
            });
            pos += 2;
            continue;
        }
        let len_bytes = data
            .get(pos + 2..pos + 4)
            .ok_or_else(|| PropertiesError::Invalid("truncated JPEG segment".to_string()))?;
        let len = u16::from_be_bytes(len_bytes.try_into().unwrap()) as usize;
        if len < 2 {
            return Err(PropertiesError::Invalid(
                "corrupt JPEG segment length".to_string(),
            ));
        }
        let body = data
            .get(pos + 4..pos + 2 + len)
            .ok_or_else(|| PropertiesError::Invalid("truncated JPEG segment body".to_string()))?
            .to_vec();
        segments.push(JpegSegment {
            marker,
            body: Some(body),
        });
        pos += 2 + len;
        if segments.len() > 4096 {
            return Err(PropertiesError::Invalid(
                "implausible JPEG segment count".to_string(),
            ));
        }
    }
}

fn write_jpeg(segments: &[JpegSegment]) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8];
    for seg in segments {
        match (&seg.body, seg.marker) {
            (None, _) => {} // SOS marker itself is in the tail
            (Some(tail), 0) => out.extend_from_slice(tail),
            (Some(body), marker) => {
                out.push(0xFF);
                out.push(marker);
                if !body.is_empty() || !(0xD0..=0xD9).contains(&marker) && marker != 0x01 {
                    out.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
                    out.extend_from_slice(body);
                }
            }
        }
    }
    out
}

fn edit_jpeg(data: &[u8], edits: &[TagEdit]) -> PropertiesResult<Vec<u8>> {
    for edit in edits {
        if edit.field != TagField::Comment {
            return Err(PropertiesError::Unsupported(format!(
                "JPEG {} editing (only Comment/COM is writable; use strip_metadata for EXIF)",
                edit.field.label()
            )));
        }
    }
    let mut segments = parse_jpeg_segments(data)?;
    segments.retain(|s| s.marker != 0xFE); // drop existing COM
    for edit in edits {
        if let Some(value) = &edit.value {
            if value.len() + 2 > u16::MAX as usize {
                return Err(PropertiesError::Invalid(
                    "JPEG comment exceeds segment size".to_string(),
                ));
            }
            // Insert after APP0/JFIF if present, else first.
            let insert_at = segments
                .iter()
                .position(|s| s.marker != 0xE0)
                .unwrap_or(segments.len());
            segments.insert(
                insert_at,
                JpegSegment {
                    marker: 0xFE,
                    body: Some(value.as_bytes().to_vec()),
                },
            );
        }
    }
    Ok(write_jpeg(&segments))
}

fn read_jpeg_tags(data: &[u8]) -> PropertiesResult<TagSet> {
    let segments = parse_jpeg_segments(data)?;
    let mut fields = Vec::new();
    for seg in &segments {
        if seg.marker == 0xFE {
            if let Some(body) = &seg.body {
                let value = String::from_utf8_lossy(body).trim().to_string();
                if !value.is_empty() {
                    fields.push((TagField::Comment, value));
                    break;
                }
            }
        }
    }
    Ok(TagSet {
        format: TagFormat::Jpeg,
        fields,
    })
}

// --- Dispatch --------------------------------------------------------------

/// Read embedded tags (Details tab values) by magic bytes.
pub fn read_tags(path: &Path) -> PropertiesResult<TagSet> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(PropertiesError::NotFound(path.to_path_buf()));
        }
        Err(e) => return Err(e.into()),
    };
    if meta.len() > MAX_TAG_EDIT_BYTES {
        return Err(PropertiesError::TooLarge {
            size: meta.len(),
            limit: MAX_TAG_EDIT_BYTES,
        });
    }
    let data = fs::read(path)?;
    read_tags_from_bytes(&data)
}

pub fn read_tags_from_bytes(data: &[u8]) -> PropertiesResult<TagSet> {
    match detect_tag_format(data) {
        Some(TagFormat::Id3v2) | Some(TagFormat::Mp3NoTag) => read_id3_tags(data),
        Some(TagFormat::Flac) => read_flac_tags(data),
        Some(TagFormat::Png) => read_png_tags(data),
        Some(TagFormat::Jpeg) => read_jpeg_tags(data),
        None => Err(PropertiesError::Unsupported(
            "no editable embedded metadata (ID3v2/FLAC/PNG/JPEG only)".to_string(),
        )),
    }
}

/// Edit embedded tags in one file, atomically. Unknown frames /
/// keys / chunks / segments and the media payload are preserved.
pub fn edit_tags(
    path: &Path,
    edits: &[TagEdit],
    options: TagEditOptions,
) -> PropertiesResult<TagEditReport> {
    let edits = validated_edits(edits)?;
    let (data, meta) = read_for_tag_edit(path)?;
    let format = detect_tag_format(&data).ok_or_else(|| {
        PropertiesError::Unsupported(
            "no editable embedded metadata (ID3v2/FLAC/PNG/JPEG only)".to_string(),
        )
    })?;
    let new_data = match format {
        TagFormat::Id3v2 | TagFormat::Mp3NoTag => edit_id3(&data, &edits)?,
        TagFormat::Flac => edit_flac(&data, &edits)?,
        TagFormat::Png => edit_png(&data, &edits)?,
        TagFormat::Jpeg => edit_jpeg(&data, &edits)?,
    };
    let bytes_before = data.len() as u64;
    let bytes_after = new_data.len() as u64;
    atomic_rewrite(path, &new_data, &meta, options.preserve_modified)?;
    Ok(TagEditReport {
        path: path.to_path_buf(),
        format,
        fields_changed: edits.iter().map(|e| e.field).collect(),
        bytes_before,
        bytes_after,
    })
}

/// Apply the same tag edits to a selection; failures are per-file.
pub fn batch_edit_tags(
    paths: &[PathBuf],
    edits: &[TagEdit],
    options: TagEditOptions,
) -> BatchTagReport {
    let mut report = BatchTagReport::default();
    for path in paths {
        match edit_tags(path, edits, options) {
            Ok(r) => report.edited.push(r),
            Err(e) => report.failures.push((path.clone(), e.to_string())),
        }
    }
    report
}

// --- Privacy strip ---------------------------------------------------------

#[derive(Debug, Clone, Copy, Default)]
pub struct StripOptions {
    /// JPEG APP1 (EXIF incl. GPS, XMP), PNG eXIf.
    pub exif: bool,
    /// JPEG COM, PNG text chunks, ID3 COMM, Vorbis COMMENT.
    pub comments: bool,
    /// All embedded tags: ID3 tag, Vorbis comment block, PNG text
    /// chunks, JPEG APP1/APP2/APP13/COM.
    pub all_tags: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StripReport {
    pub path: PathBuf,
    pub format: TagFormat,
    /// Human-readable names of what was removed.
    pub removed: Vec<String>,
    pub bytes_before: u64,
    pub bytes_after: u64,
}

/// Remove embedded metadata (the "remove properties and personal
/// information" action). Media payload bytes are preserved.
pub fn strip_metadata(
    path: &Path,
    options: StripOptions,
    edit_options: TagEditOptions,
) -> PropertiesResult<StripReport> {
    if !options.exif && !options.comments && !options.all_tags {
        return Err(PropertiesError::Invalid(
            "nothing selected to strip".to_string(),
        ));
    }
    let (data, meta) = read_for_tag_edit(path)?;
    let format = detect_tag_format(&data).ok_or_else(|| {
        PropertiesError::Unsupported(
            "no strippable embedded metadata (ID3v2/FLAC/PNG/JPEG only)".to_string(),
        )
    })?;
    let mut removed: Vec<String> = Vec::new();
    let new_data = match format {
        TagFormat::Id3v2 => {
            let tag = parse_id3(&data)?;
            if options.all_tags {
                removed.push(format!(
                    "ID3v2.{} tag ({} frames)",
                    tag.major,
                    tag.frames.len()
                ));
                data[tag.audio_start..].to_vec()
            } else if options.comments {
                let before = tag.frames.len();
                let out = edit_id3(&data, &[TagEdit::remove(TagField::Comment)])?;
                if before != parse_id3(&out).map(|t| t.frames.len()).unwrap_or(before) {
                    removed.push("ID3 comment frame".to_string());
                }
                out
            } else {
                // EXIF does not live in ID3; honest no-op.
                data.clone()
            }
        }
        TagFormat::Mp3NoTag => data.clone(),
        TagFormat::Flac => {
            if options.all_tags {
                // Drop the whole Vorbis comment block, unknown keys
                // included; other blocks + audio preserved.
                let (mut blocks, audio_start) = parse_flac_blocks(&data)?;
                let had_comment = blocks.iter().any(|b| b.block_type == 4);
                blocks.retain(|b| b.block_type != 4);
                if had_comment {
                    removed.push("FLAC Vorbis comment block".to_string());
                }
                let mut out = Vec::with_capacity(data.len());
                out.extend_from_slice(b"fLaC");
                let last = blocks.len() - 1;
                for (i, block) in blocks.iter().enumerate() {
                    out.push(block.block_type | if i == last { 0x80 } else { 0 });
                    let len = block.body.len();
                    out.extend_from_slice(&[(len >> 16) as u8, (len >> 8) as u8, len as u8]);
                    out.extend_from_slice(&block.body);
                }
                out.extend_from_slice(&data[audio_start..]);
                out
            } else if options.comments {
                let edits: Vec<TagEdit> = if options.all_tags {
                    [
                        TagField::Title,
                        TagField::Artist,
                        TagField::Album,
                        TagField::Year,
                        TagField::Track,
                        TagField::Genre,
                        TagField::Composer,
                        TagField::Comment,
                    ]
                    .iter()
                    .map(|f| TagEdit::remove(*f))
                    .collect()
                } else {
                    vec![TagEdit::remove(TagField::Comment)]
                };
                let before = read_flac_tags(&data)?;
                let out = edit_flac(&data, &edits)?;
                for (field, _) in &before.fields {
                    if options.all_tags || *field == TagField::Comment {
                        removed.push(format!("Vorbis {}", field.vorbis_key()));
                    }
                }
                out
            } else {
                data.clone()
            }
        }
        TagFormat::Png => {
            let mut chunks = parse_png_chunks(&data)?;
            chunks.retain(|chunk| {
                let drop = match &chunk.chunk_type {
                    b"eXIf" => options.exif || options.all_tags,
                    b"tEXt" | b"iTXt" | b"zTXt" => options.comments || options.all_tags,
                    b"tIME" => options.all_tags,
                    _ => false,
                };
                if drop {
                    removed.push(format!(
                        "PNG {} chunk",
                        String::from_utf8_lossy(&chunk.chunk_type)
                    ));
                }
                !drop
            });
            write_png(&chunks)
        }
        TagFormat::Jpeg => {
            let mut segments = parse_jpeg_segments(&data)?;
            segments.retain(|seg| {
                let (drop, name) = match seg.marker {
                    0xE1 => (options.exif || options.all_tags, "JPEG APP1 (EXIF/XMP)"),
                    0xE2 => (options.all_tags, "JPEG APP2 (ICC profile)"),
                    0xED => (options.all_tags, "JPEG APP13 (Photoshop/IPTC)"),
                    0xFE => (options.comments || options.all_tags, "JPEG COM comment"),
                    _ => (false, ""),
                };
                if drop {
                    removed.push(name.to_string());
                }
                !drop
            });
            write_jpeg(&segments)
        }
    };
    let bytes_before = data.len() as u64;
    let bytes_after = new_data.len() as u64;
    if new_data != data {
        atomic_rewrite(path, &new_data, &meta, edit_options.preserve_modified)?;
    }
    Ok(StripReport {
        path: path.to_path_buf(),
        format,
        removed,
        bytes_before,
        bytes_after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::TempDir;

    fn bare_mp3() -> Vec<u8> {
        // Two fake MPEG frame headers + payload; tag code only
        // needs the sync and must preserve these bytes verbatim.
        let mut v = vec![0xFF, 0xFB, 0x90, 0x00];
        v.extend_from_slice(&[0x11; 200]);
        v
    }

    fn id3_v23_fixture() -> Vec<u8> {
        // TIT2 (UTF-16) + unknown PRIV frame + audio.
        let mut body = Vec::new();
        let title = encode_id3_text(3, "Old Title");
        body.extend_from_slice(b"TIT2");
        body.extend_from_slice(&(title.len() as u32).to_be_bytes());
        body.extend_from_slice(&[0, 0]);
        body.extend_from_slice(&title);
        body.extend_from_slice(b"PRIV");
        body.extend_from_slice(&5u32.to_be_bytes());
        body.extend_from_slice(&[0, 0]);
        body.extend_from_slice(b"owner");
        let mut out = Vec::new();
        out.extend_from_slice(b"ID3");
        out.extend_from_slice(&[3, 0, 0]);
        out.extend_from_slice(&synchsafe(body.len()));
        out.extend_from_slice(&body);
        out.extend_from_slice(&bare_mp3());
        out
    }

    fn flac_fixture(with_comment: bool) -> Vec<u8> {
        let mut streaminfo = vec![0u8; 34];
        streaminfo[0..2].copy_from_slice(&4096u16.to_be_bytes());
        let mut blocks: Vec<(u8, Vec<u8>)> = vec![(0, streaminfo)];
        if with_comment {
            let entries = vec![
                ("TITLE".to_string(), "Old".to_string()),
                ("CUSTOMKEY".to_string(), "keepme".to_string()),
            ];
            blocks.push((4, build_vorbis_body("test-vendor", &entries)));
        }
        blocks.push((1, vec![0u8; 64])); // padding
        let mut out = b"fLaC".to_vec();
        let last = blocks.len() - 1;
        for (i, (t, body)) in blocks.iter().enumerate() {
            out.push(t | if i == last { 0x80 } else { 0 });
            out.extend_from_slice(&[
                (body.len() >> 16) as u8,
                (body.len() >> 8) as u8,
                body.len() as u8,
            ]);
            out.extend_from_slice(body);
        }
        out.extend_from_slice(b"\xFF\xF8audio-frames");
        out
    }

    fn png_fixture() -> Vec<u8> {
        let ihdr = vec![0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0];
        let mut text = b"Title\0Old PNG".to_vec();
        text.extend_from_slice(b"");
        let chunks = vec![
            PngChunk {
                chunk_type: *b"IHDR",
                body: ihdr,
            },
            PngChunk {
                chunk_type: *b"tEXt",
                body: text,
            },
            PngChunk {
                chunk_type: *b"IDAT",
                body: vec![0x78, 0x9C, 1, 2, 3],
            },
            PngChunk {
                chunk_type: *b"IEND",
                body: Vec::new(),
            },
        ];
        write_png(&chunks)
    }

    fn jpeg_fixture() -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8];
        // APP0 JFIF
        out.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
        out.extend_from_slice(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        // APP1 EXIF with fake GPS payload
        let exif = b"Exif\0\0GPSDATA";
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(exif);
        // COM
        let com = b"old comment";
        out.extend_from_slice(&[0xFF, 0xFE]);
        out.extend_from_slice(&((com.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(com);
        // SOS + scan data + EOI
        out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 1, 1, 0, 0, 0x3F, 0]);
        out.extend_from_slice(&[0x12, 0x34, 0xFF, 0x00, 0x56]);
        out.extend_from_slice(&[0xFF, 0xD9]);
        out
    }

    #[test]
    fn properties_file_and_folder() {
        let dir = TempDir::new("props-basic");
        let file = dir.write("sub/report.pdf", b"hello world");
        dir.write("sub/.hidden", b"x");
        dir.write("sub/nested/a.txt", b"abc");
        let props = properties_for(&file).unwrap();
        assert_eq!(props.name, "report.pdf");
        assert_eq!(props.extension, "pdf");
        assert_eq!(props.size, 11);
        assert!(!props.is_dir);
        assert!(props.modified_unix.is_some());
        let text = format_properties_text(&props);
        assert!(text.contains("Name: report.pdf"));
        assert!(text.contains("11 bytes"));

        let folder = properties_for(&dir.path().join("sub")).unwrap();
        assert!(folder.is_dir);
        let totals = folder.folder_totals.unwrap();
        assert_eq!(totals.files, 3);
        assert_eq!(totals.folders, 1);
        assert_eq!(totals.bytes, 11 + 1 + 3);
        assert_eq!(folder.size, totals.bytes);

        let missing = properties_for(&dir.path().join("nope.txt"));
        assert!(matches!(missing, Err(PropertiesError::NotFound(_))));
    }

    #[test]
    fn selection_aggregate() {
        let dir = TempDir::new("props-selection");
        let a = dir.write("x/one.txt", b"12345");
        let b = dir.write("x/two.txt", b"123");
        let c = dir.write("x/y/three.md", b"1");
        let missing = dir.path().join("x/gone.txt");
        let sel = selection_properties(&[a, b, c, missing]);
        assert_eq!(sel.items, 4);
        assert_eq!(sel.files, 3);
        assert_eq!(sel.missing, 1);
        assert_eq!(sel.total_bytes, 9);
        assert_eq!(sel.common_parent, Some(dir.path().join("x")));
        assert_eq!(sel.extensions[0], ("txt".to_string(), 2));
        assert!(sel.oldest_modified_unix.is_some());
        assert!(format_selection_text(&sel).contains("Total size"));
    }

    #[test]
    fn attribute_edit_batch_and_undo() {
        let dir = TempDir::new("props-attrs");
        let a = dir.write("a.txt", b"a");
        let b = dir.write("b.txt", b"b");
        let missing = dir.path().join("gone.txt");
        let edit = AttributeEdit {
            readonly: Some(true),
            modified_unix: Some(1_000_000),
            accessed_unix: Some(1_100_000),
            unix_mode: None,
        };
        let report = apply_attribute_edits(&[a.clone(), b.clone(), missing], &edit);
        assert_eq!(report.succeeded(), 2);
        assert_eq!(report.failed(), 1);
        for p in [&a, &b] {
            let props = properties_for(p).unwrap();
            assert!(props.readonly);
            assert_eq!(props.modified_unix, Some(1_000_000));
        }
        let undo = undo_attribute_edits(&report.undo);
        assert_eq!(undo.failed(), 0);
        for p in [&a, &b] {
            assert!(!properties_for(p).unwrap().readonly);
        }
        // Empty edit fails per-item, not silently.
        let empty = apply_attribute_edits(&[a], &AttributeEdit::default());
        assert_eq!(empty.failed(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn attribute_unix_mode_and_symlink_refusal() {
        let dir = TempDir::new("props-mode");
        let a = dir.write("run.sh", b"#!/bin/sh\n");
        let edit = AttributeEdit {
            unix_mode: Some(0o755),
            ..Default::default()
        };
        let report = apply_attribute_edits(std::slice::from_ref(&a), &edit);
        assert_eq!(report.succeeded(), 1);
        assert_eq!(properties_for(&a).unwrap().unix_mode, Some(0o755));
        // Invalid mode bits rejected.
        let bad = AttributeEdit {
            unix_mode: Some(0o10000),
            ..Default::default()
        };
        assert_eq!(apply_attribute_edits(&[a.clone()], &bad).failed(), 1);
        // Symlink attribute edits refused (would hit the target).
        let link = dir.path().join("link.sh");
        std::os::unix::fs::symlink(&a, &link).unwrap();
        let props = properties_for(&link).unwrap();
        assert!(props.is_symlink);
        assert_eq!(props.link_target.as_deref(), Some(a.as_path()));
        assert!(!props.link_broken);
        assert_eq!(apply_attribute_edits(&[link], &edit).failed(), 1);
    }

    #[test]
    fn tag_value_validation() {
        assert!(validate_tag_value(TagField::Title, "  Song  ").unwrap() == "Song");
        assert!(validate_tag_value(TagField::Title, "   ").is_err());
        assert!(validate_tag_value(TagField::Title, "a\nb").is_err());
        assert!(validate_tag_value(TagField::Year, "1999").is_ok());
        assert!(validate_tag_value(TagField::Year, "1999-05-01").is_ok());
        assert!(validate_tag_value(TagField::Year, "99").is_err());
        assert!(validate_tag_value(TagField::Track, "3").is_ok());
        assert!(validate_tag_value(TagField::Track, "3/12").is_ok());
        assert!(validate_tag_value(TagField::Track, "three").is_err());
    }

    #[test]
    fn id3_create_edit_remove_and_unknown_frame_preserved() {
        let dir = TempDir::new("props-id3");
        // Bare MP3: tag created.
        let bare = dir.write("bare.mp3", &bare_mp3());
        assert_eq!(read_tags(&bare).unwrap().format, TagFormat::Mp3NoTag);
        let report = edit_tags(
            &bare,
            &[
                TagEdit::set(TagField::Title, "New Song"),
                TagEdit::set(TagField::Artist, "The Band"),
                TagEdit::set(TagField::Year, "2024"),
                TagEdit::set(TagField::Comment, "a note"),
            ],
            TagEditOptions::default(),
        )
        .unwrap();
        assert_eq!(report.format, TagFormat::Mp3NoTag);
        let tags = read_tags(&bare).unwrap();
        assert_eq!(tags.get(TagField::Title), Some("New Song"));
        assert_eq!(tags.get(TagField::Comment), Some("a note"));
        // preview's independent parser agrees.
        let meta = crate::preview::parse_id3v2(&fs::read(&bare).unwrap()).unwrap();
        assert_eq!(meta.get("Title"), Some("New Song"));
        // Audio payload preserved at the tail.
        assert!(fs::read(&bare).unwrap().ends_with(&bare_mp3()));

        // v2.3: edit title, unknown PRIV frame survives, UTF-16 path.
        let v23 = dir.write("old.mp3", &id3_v23_fixture());
        assert_eq!(
            read_tags(&v23).unwrap().get(TagField::Title),
            Some("Old Title")
        );
        edit_tags(
            &v23,
            &[
                TagEdit::set(TagField::Title, "Renamed"),
                TagEdit::set(TagField::Genre, "Jazz"),
            ],
            TagEditOptions::default(),
        )
        .unwrap();
        let data = fs::read(&v23).unwrap();
        assert_eq!(data[3], 3, "stays v2.3");
        assert!(
            data.windows(5).any(|w| w == b"owner"),
            "PRIV frame preserved"
        );
        let tags = read_tags(&v23).unwrap();
        assert_eq!(tags.get(TagField::Title), Some("Renamed"));
        assert_eq!(tags.get(TagField::Genre), Some("Jazz"));
        // Remove.
        edit_tags(
            &v23,
            &[TagEdit::remove(TagField::Title)],
            TagEditOptions::default(),
        )
        .unwrap();
        assert_eq!(read_tags(&v23).unwrap().get(TagField::Title), None);
        // Strip all tags -> bare audio.
        let strip = strip_metadata(
            &v23,
            StripOptions {
                all_tags: true,
                ..Default::default()
            },
            TagEditOptions::default(),
        )
        .unwrap();
        assert_eq!(strip.removed.len(), 1);
        assert_eq!(fs::read(&v23).unwrap(), bare_mp3());
    }

    #[test]
    fn flac_edit_preserves_unknown_keys_and_audio() {
        let dir = TempDir::new("props-flac");
        let file = dir.write("song.flac", &flac_fixture(true));
        let before_len = fs::metadata(&file).unwrap().len();
        edit_tags(
            &file,
            &[
                TagEdit::set(TagField::Title, "New"),
                TagEdit::set(TagField::Artist, "Singer"),
            ],
            TagEditOptions::default(),
        )
        .unwrap();
        let tags = read_tags(&file).unwrap();
        assert_eq!(tags.get(TagField::Title), Some("New"));
        assert_eq!(tags.get(TagField::Artist), Some("Singer"));
        let data = fs::read(&file).unwrap();
        assert!(
            data.windows(6).any(|w| w == b"keepme"),
            "unknown key preserved"
        );
        assert!(data.ends_with(b"\xFF\xF8audio-frames"), "audio preserved");
        assert_eq!(data.len() as u64, before_len, "padding keeps size stable");
        // preview parser agrees.
        let meta = crate::preview::parse_flac(&data).unwrap();
        assert_eq!(meta.get("Title"), Some("New"));

        // No comment block: one is inserted after STREAMINFO.
        let bare = dir.write("bare.flac", &flac_fixture(false));
        edit_tags(
            &bare,
            &[TagEdit::set(TagField::Album, "Record")],
            TagEditOptions::default(),
        )
        .unwrap();
        assert_eq!(
            read_tags(&bare).unwrap().get(TagField::Album),
            Some("Record")
        );

        // Strip all removes the whole comment block incl. unknown keys.
        let strip = strip_metadata(
            &file,
            StripOptions {
                all_tags: true,
                ..Default::default()
            },
            TagEditOptions::default(),
        )
        .unwrap();
        assert_eq!(strip.removed.len(), 1);
        let data = fs::read(&file).unwrap();
        assert!(!data.windows(6).any(|w| w == b"keepme"));
        assert!(data.ends_with(b"\xFF\xF8audio-frames"));
        assert!(read_tags(&file).unwrap().fields.is_empty());
    }

    #[test]
    fn png_edit_strip_and_crc_refusal() {
        let dir = TempDir::new("props-png");
        let file = dir.write("pic.png", &png_fixture());
        assert_eq!(
            read_tags(&file).unwrap().get(TagField::Title),
            Some("Old PNG")
        );
        edit_tags(
            &file,
            &[
                TagEdit::set(TagField::Title, "New PNG"),
                TagEdit::set(TagField::Artist, "Painter"),
            ],
            TagEditOptions::default(),
        )
        .unwrap();
        let tags = read_tags(&file).unwrap();
        assert_eq!(tags.get(TagField::Title), Some("New PNG"));
        assert_eq!(tags.get(TagField::Artist), Some("Painter"));
        // IDAT payload untouched.
        let chunks = parse_png_chunks(&fs::read(&file).unwrap()).unwrap();
        let idat = chunks.iter().find(|c| &c.chunk_type == b"IDAT").unwrap();
        assert_eq!(idat.body, vec![0x78, 0x9C, 1, 2, 3]);
        // Strip comments removes text chunks.
        let strip = strip_metadata(
            &file,
            StripOptions {
                comments: true,
                ..Default::default()
            },
            TagEditOptions::default(),
        )
        .unwrap();
        assert_eq!(strip.removed.len(), 2);
        assert!(read_tags(&file).unwrap().fields.is_empty());
        // Corrupt CRC: refuse rather than rewrite.
        let mut bad = png_fixture();
        let last = bad.len() - 1;
        bad[last] ^= 0xFF;
        let bad_file = dir.write("bad.png", &bad);
        assert!(edit_tags(
            &bad_file,
            &[TagEdit::set(TagField::Title, "X")],
            TagEditOptions::default()
        )
        .is_err());
    }

    #[test]
    fn jpeg_comment_edit_and_exif_strip() {
        let dir = TempDir::new("props-jpeg");
        let file = dir.write("photo.jpg", &jpeg_fixture());
        assert_eq!(
            read_tags(&file).unwrap().get(TagField::Comment),
            Some("old comment")
        );
        edit_tags(
            &file,
            &[TagEdit::set(TagField::Comment, "new comment")],
            TagEditOptions::default(),
        )
        .unwrap();
        assert_eq!(
            read_tags(&file).unwrap().get(TagField::Comment),
            Some("new comment")
        );
        // Non-comment fields refused honestly.
        assert!(matches!(
            edit_tags(
                &file,
                &[TagEdit::set(TagField::Title, "X")],
                TagEditOptions::default()
            ),
            Err(PropertiesError::Unsupported(_))
        ));
        let strip = strip_metadata(
            &file,
            StripOptions {
                exif: true,
                ..Default::default()
            },
            TagEditOptions::default(),
        )
        .unwrap();
        assert_eq!(strip.removed.len(), 1);
        let data = fs::read(&file).unwrap();
        assert!(!data.windows(7).any(|w| w == b"GPSDATA"), "EXIF gone");
        assert!(data.windows(4).any(|w| w == b"JFIF"), "JFIF kept");
        assert!(data.ends_with(&[0xFF, 0xD9]), "scan tail + EOI kept");
        assert_eq!(
            read_tags(&file).unwrap().get(TagField::Comment),
            Some("new comment")
        );
    }

    #[test]
    fn batch_edit_preserve_mtime_and_readonly_refusal() {
        let dir = TempDir::new("props-batch");
        let a = dir.write("a.mp3", &bare_mp3());
        let b = dir.write("b.flac", &flac_fixture(true));
        let c = dir.write("c.bin", b"not media at all");
        // Pin a's mtime, then preserve it through the tag rewrite.
        apply_attribute_edits(
            std::slice::from_ref(&a),
            &AttributeEdit {
                modified_unix: Some(1_234_567),
                ..Default::default()
            },
        );
        let report = batch_edit_tags(
            &[a.clone(), b.clone(), c],
            &[TagEdit::set(TagField::Album, "Batch Album")],
            TagEditOptions {
                preserve_modified: true,
            },
        );
        assert_eq!(report.succeeded(), 2);
        assert_eq!(report.failed(), 1);
        assert_eq!(
            read_tags(&a).unwrap().get(TagField::Album),
            Some("Batch Album")
        );
        assert_eq!(
            read_tags(&b).unwrap().get(TagField::Album),
            Some("Batch Album")
        );
        assert_eq!(properties_for(&a).unwrap().modified_unix, Some(1_234_567));
        // Read-only file: refused, not silently chmodded.
        apply_attribute_edits(
            std::slice::from_ref(&b),
            &AttributeEdit {
                readonly: Some(true),
                ..Default::default()
            },
        );
        assert!(matches!(
            edit_tags(
                &b,
                &[TagEdit::set(TagField::Title, "X")],
                TagEditOptions::default()
            ),
            Err(PropertiesError::ReadOnly(_))
        ));
        // Unsupported content and empty strip are typed errors.
        let d = dir.write("d.txt", b"plain text");
        assert!(matches!(
            read_tags(&d),
            Err(PropertiesError::Unsupported(_))
        ));
        assert!(strip_metadata(&a, StripOptions::default(), TagEditOptions::default()).is_err());
    }
}
