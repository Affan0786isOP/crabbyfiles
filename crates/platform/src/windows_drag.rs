//! Windows OLE drag-out source: `IDropSource` + `IDataObject` for
//! `DoDragDrop`, offering `CF_HDROP`, `FileGroupDescriptorW` +
//! `FileContents`, and `Preferred DropEffect` (copy only, matching
//! every other backend: a move drop would oblige us to delete the
//! originals, which we do not do yet).
//!
//! Like [`super::windows_com`], the model and the COM objects are
//! compiled on every OS so the encodings, format negotiation,
//! refcounting and vtable behaviour are unit-tested on Linux; only
//! the `HGLOBAL` allocation and the `DoDragDrop` call itself are
//! `cfg(windows)` (the driver lives in `windows.rs`). Off Windows
//! an `HGLOBAL` medium is emulated with a boxed byte vector so
//! tests can exercise `GetData`/`SetData` end to end; that
//! emulation never ships in a Windows build. This code has
//! **never run on real Windows** — it is type-checked for
//! `x86_64-pc-windows-gnu` and model-tested here; a real Explorer
//! drop still needs a Windows smoke test.
//!
//! Format ids for the registered clipboard formats
//! (`FileGroupDescriptorW`, `FileContents`, `Preferred DropEffect`,
//! `Performed DropEffect`, `Logical Performed DropEffect`) are
//! injected via [`OleFormatIds`] because registering them needs
//! Win32; tests use stand-in ids.

use crate::dnd::DropAction;
use crate::windows_com::{
    Guid, HResult, IUnknownVtbl, E_NOINTERFACE, E_POINTER, IID_IUNKNOWN, S_FALSE, S_OK,
};
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

// ---- HRESULTs / constants (oleidl.h, objidl.h, shlobj.h) ---------------

pub const DV_E_FORMATETC: HResult = 0x8004_0064u32 as i32;
pub const DV_E_LINDEX: HResult = 0x8004_0068u32 as i32;
pub const DV_E_TYMED: HResult = 0x8004_0069u32 as i32;
pub const DV_E_DVASPECT: HResult = 0x8004_006Bu32 as i32;
pub const DATA_S_SAMEFORMATETC: HResult = 0x0004_0130;
pub const OLE_E_ADVISENOTSUPPORTED: HResult = 0x8004_0003u32 as i32;
pub const E_OUTOFMEMORY: HResult = 0x8007_000Eu32 as i32;
pub const STG_E_MEDIUMFULL: HResult = 0x8003_0070u32 as i32;
pub const DRAGDROP_S_DROP: HResult = 0x0004_0100;
pub const DRAGDROP_S_CANCEL: HResult = 0x0004_0101;
pub const DRAGDROP_S_USEDEFAULTCURSORS: HResult = 0x0004_0102;

pub const CF_HDROP: u16 = 15;
pub const TYMED_HGLOBAL: u32 = 1;
pub const DVASPECT_CONTENT: u32 = 1;
pub const DATADIR_GET: u32 = 1;
pub const DATADIR_SET: u32 = 2;

pub const DROPEFFECT_NONE: u32 = 0;
pub const DROPEFFECT_COPY: u32 = 1;
pub const DROPEFFECT_MOVE: u32 = 2;
pub const DROPEFFECT_LINK: u32 = 4;
pub const DROPEFFECT_SCROLL: u32 = 0x8000_0000;

pub const MK_LBUTTON: u32 = 0x0001;
pub const MK_RBUTTON: u32 = 0x0002;
pub const MK_SHIFT: u32 = 0x0004;
pub const MK_CONTROL: u32 = 0x0008;

/// IID_IDataObject (objidl.h).
pub const IID_IDATA_OBJECT: Guid = Guid::new(
    0x0000_010E,
    0x0000,
    0x0000,
    [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
/// IID_IDropSource (oleidl.h).
pub const IID_IDROP_SOURCE: Guid = Guid::new(
    0x0000_0121,
    0x0000,
    0x0000,
    [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
/// IID_IEnumFORMATETC (objidl.h).
pub const IID_IENUM_FORMATETC: Guid = Guid::new(
    0x0000_0103,
    0x0000,
    0x0000,
    [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);

/// Largest `FileContents` payload we will materialise into an
/// `HGLOBAL`. Bigger files still drag via `CF_HDROP` (the target
/// reads the path itself); only the virtual-contents path refuses,
/// honestly, instead of allocating unbounded memory in a modal
/// drag loop.
pub const MAX_FILE_CONTENTS_BYTES: u64 = 256 * 1024 * 1024;
/// Caps on drag payloads in both directions (a drop source/target
/// is another process).
pub const MAX_DRAG_ENTRIES: usize = 4096;
pub const MAX_HDROP_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_HDROP_PATH_UNITS: usize = 32768;

/// Registered-format ids, obtained with `RegisterClipboardFormatW`
/// on Windows (injected so the model is testable off Windows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OleFormatIds {
    pub file_group_descriptor_w: u16,
    pub file_contents: u16,
    pub preferred_drop_effect: u16,
    pub performed_drop_effect: u16,
    pub logical_performed_drop_effect: u16,
}

impl OleFormatIds {
    /// Clipboard-format names to register, in field order.
    pub const NAMES: [&'static str; 5] = [
        "FileGroupDescriptorW",
        "FileContents",
        "Preferred DropEffect",
        "Performed DropEffect",
        "Logical Performed DropEffect",
    ];
    pub fn from_registered(ids: [u16; 5]) -> Option<Self> {
        if ids.contains(&0) {
            return None;
        }
        // Duplicate ids would make formats indistinguishable in
        // classify(); CF_HDROP (15) collision likewise.
        let mut sorted = ids;
        sorted.sort_unstable();
        if sorted.windows(2).any(|w| w[0] == w[1]) || ids.contains(&CF_HDROP) {
            return None;
        }
        Some(Self {
            file_group_descriptor_w: ids[0],
            file_contents: ids[1],
            preferred_drop_effect: ids[2],
            performed_drop_effect: ids[3],
            logical_performed_drop_effect: ids[4],
        })
    }
}

// ---- Effect negotiation (pure) -------------------------------------------

/// `DROPEFFECT_*` mask for the actions we offer a target.
pub fn allowed_effects(actions: &[DropAction]) -> u32 {
    actions.iter().fold(DROPEFFECT_NONE, |mask, action| {
        mask | match action {
            DropAction::Copy => DROPEFFECT_COPY,
            DropAction::Move => DROPEFFECT_MOVE,
            DropAction::Link => DROPEFFECT_LINK,
            DropAction::Ask | DropAction::Private => DROPEFFECT_NONE,
        }
    })
}

/// The effect a target should pick from `allowed` given the
/// modifier keys in `key_state` (`MK_*`): Ctrl+Shift = link,
/// Ctrl = copy, Shift = move, plain = copy if offered, else move,
/// else link. Modifier requests the source did not allow fall
/// back to the plain preference instead of inventing an effect.
pub fn negotiate_effect(allowed: u32, key_state: u32) -> u32 {
    let ctrl = key_state & MK_CONTROL != 0;
    let shift = key_state & MK_SHIFT != 0;
    let wanted = match (ctrl, shift) {
        (true, true) => DROPEFFECT_LINK,
        (true, false) => DROPEFFECT_COPY,
        (false, true) => DROPEFFECT_MOVE,
        (false, false) => DROPEFFECT_NONE,
    };
    if wanted != DROPEFFECT_NONE && allowed & wanted != 0 {
        return wanted;
    }
    [DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_LINK]
        .into_iter()
        .find(|effect| allowed & effect != 0)
        .unwrap_or(DROPEFFECT_NONE)
}

/// Whether a finished `DoDragDrop` means a target took the drop:
/// `DRAGDROP_S_DROP` with a non-none effect. A drop with
/// `DROPEFFECT_NONE` (target refused at the last moment) and
/// `DRAGDROP_S_CANCEL` both count as not accepted.
pub fn drop_accepted(hr: HResult, effect: u32) -> bool {
    hr == DRAGDROP_S_DROP && effect & !DROPEFFECT_SCROLL != DROPEFFECT_NONE
}

/// `IDropSource::QueryContinueDrag` verdict: Escape cancels,
/// releasing the (left) button drops, otherwise keep dragging.
pub fn query_continue_drag(escape_pressed: bool, key_state: u32) -> HResult {
    if escape_pressed {
        DRAGDROP_S_CANCEL
    } else if key_state & MK_LBUTTON == 0 {
        DRAGDROP_S_DROP
    } else {
        S_OK
    }
}

// ---- Wire encodings (pure) -----------------------------------------------

/// `DROPFILES` header size: `DWORD pFiles; POINT pt; BOOL fNC;
/// BOOL fWide;`
pub const DROPFILES_HEADER_BYTES: usize = 20;

/// Encode a `CF_HDROP` payload: `DROPFILES` header (wide, drop
/// point at origin, client area) followed by the paths as a
/// double-NUL-terminated UTF-16 list. Paths are wide units
/// without a trailing NUL, so non-UTF-8 Windows paths survive.
pub fn encode_cf_hdrop(paths_wide: &[Vec<u16>]) -> Vec<u8> {
    // Checked sizing + entry cap: the previous sum/multiply could
    // overflow (panic/wrap) on a huge selection, and an embedded
    // NUL silently truncated a path at the receiver. Entries that
    // cannot round-trip (empty, NUL-bearing, oversize) are skipped.
    let usable: Vec<&[u16]> = paths_wide
        .iter()
        .take(MAX_DRAG_ENTRIES)
        .map(|p| p.as_slice())
        .filter(|p| !p.is_empty() && p.len() <= MAX_HDROP_PATH_UNITS && !p.contains(&0))
        .collect();
    let units: usize = usable
        .iter()
        .try_fold(1usize, |acc, p| acc.checked_add(p.len() + 1))
        .unwrap_or(usize::MAX / 4)
        .min(MAX_HDROP_BYTES / 2);
    let mut out = Vec::with_capacity(DROPFILES_HEADER_BYTES + units * 2);
    out.extend_from_slice(&(DROPFILES_HEADER_BYTES as u32).to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.x
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.y
    out.extend_from_slice(&0i32.to_le_bytes()); // fNC = FALSE (client area)
    out.extend_from_slice(&1i32.to_le_bytes()); // fWide = TRUE
    for path in usable {
        if out.len() + (path.len() + 1) * 2 > MAX_HDROP_BYTES {
            break;
        }
        for unit in path {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// Decode a `CF_HDROP` payload (wide or ANSI) back into paths.
/// `None` on a truncated header/list; used to validate our own
/// encoding and available to any future OLE drop-target work.
pub fn decode_cf_hdrop(bytes: &[u8]) -> Option<Vec<String>> {
    if bytes.len() < DROPFILES_HEADER_BYTES || bytes.len() > MAX_HDROP_BYTES {
        return None;
    }
    let offset = u32::from_le_bytes(bytes[0..4].try_into().ok()?) as usize;
    // pFiles must point past the header, inside the payload, and
    // (for wide lists) at an even boundary.
    if offset < DROPFILES_HEADER_BYTES || offset >= bytes.len() {
        return None;
    }
    let wide = i32::from_le_bytes(bytes[16..20].try_into().ok()?) != 0;
    if wide && offset % 2 != 0 {
        return None;
    }
    let list = bytes.get(offset..)?;
    let mut paths = Vec::new();
    if wide {
        let units: Vec<u16> = list
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        let mut start = 0;
        for (i, &unit) in units.iter().enumerate() {
            if unit == 0 {
                if i == start {
                    // Only zero padding may follow the terminator.
                    return units[i..].iter().all(|u| *u == 0).then_some(paths);
                }
                if i - start > MAX_HDROP_PATH_UNITS || paths.len() >= MAX_DRAG_ENTRIES {
                    return None;
                }
                paths.push(String::from_utf16_lossy(&units[start..i]).to_string());
                start = i + 1;
            }
        }
        None // no double-NUL terminator
    } else {
        let mut start = 0;
        for (i, &byte) in list.iter().enumerate() {
            if byte == 0 {
                if i == start {
                    return list[i..].iter().all(|b| *b == 0).then_some(paths);
                }
                if i - start > MAX_HDROP_PATH_UNITS || paths.len() >= MAX_DRAG_ENTRIES {
                    return None;
                }
                paths.push(String::from_utf8_lossy(&list[start..i]).into_owned());
                start = i + 1;
            }
        }
        None
    }
}

/// One `FILEDESCRIPTORW` entry (592 bytes on the wire).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDescriptorW {
    /// File name only (no directory), wide units, no trailing NUL.
    pub name_wide: Vec<u16>,
    /// `FILE_ATTRIBUTE_*` bits.
    pub attributes: u32,
    /// Byte size, when known (directories report 0).
    pub size: Option<u64>,
    /// `FILETIME` (100 ns ticks since 1601), when known.
    pub modified_filetime: Option<u64>,
}

pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
pub const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const FD_ATTRIBUTES: u32 = 0x0004;
const FD_WRITESTIME: u32 = 0x0020;
const FD_FILESIZE: u32 = 0x0040;
const FD_UNICODE: u32 = 0x8000_0000;
/// `sizeof(FILEDESCRIPTORW)`.
pub const FILEDESCRIPTORW_BYTES: usize = 592;
const MAX_PATH_UNITS: usize = 260;

/// Encode a `FileGroupDescriptorW` payload: `UINT cItems` then
/// that many `FILEDESCRIPTORW` records. Names longer than
/// `MAX_PATH - 1` units are truncated to fit `cFileName`.
/// Sanitize a virtual-file name for `cFileName`: strip directory
/// separators / drive colons / controls / NUL and neutralize
/// `.`/`..`, so a target extracting the virtual file cannot be
/// tricked into writing outside the drop folder (path traversal
/// via a crafted descriptor name).
pub fn sanitize_descriptor_name(name_wide: &[u16]) -> Vec<u16> {
    let mut out: Vec<u16> = name_wide
        .iter()
        .copied()
        .filter(|u| !matches!(u, 0 | 0x2f | 0x5c | 0x3a) && *u >= 0x20 && *u != 0x7f)
        .take(MAX_PATH_UNITS - 1)
        .collect();
    // Do not split a surrogate pair at the truncation boundary.
    if out.last().is_some_and(|u| (0xd800..0xdc00).contains(u)) {
        out.pop();
    }
    // Windows strips trailing dots/spaces, so ".. " or "..."
    // would become a parent/empty name at extraction time.
    while out
        .last()
        .is_some_and(|u| *u == b'.' as u16 || *u == b' ' as u16)
    {
        out.pop();
    }
    if out.is_empty() {
        return vec![b'_' as u16];
    }
    out
}

pub fn encode_file_group_descriptor_w(entries: &[FileDescriptorW]) -> Vec<u8> {
    let entries = &entries[..entries.len().min(MAX_DRAG_ENTRIES)];
    let mut out = Vec::with_capacity(4 + entries.len() * FILEDESCRIPTORW_BYTES);
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for entry in entries {
        let start = out.len();
        let mut flags = FD_ATTRIBUTES | FD_UNICODE;
        if entry.size.is_some() {
            flags |= FD_FILESIZE;
        }
        if entry.modified_filetime.is_some() {
            flags |= FD_WRITESTIME;
        }
        out.extend_from_slice(&flags.to_le_bytes()); // dwFlags
        out.extend_from_slice(&[0u8; 16]); // clsid
        out.extend_from_slice(&[0u8; 8]); // sizel
        out.extend_from_slice(&[0u8; 8]); // pointl
        out.extend_from_slice(&entry.attributes.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes()); // ftCreationTime
        out.extend_from_slice(&0u64.to_le_bytes()); // ftLastAccessTime
        out.extend_from_slice(&entry.modified_filetime.unwrap_or(0).to_le_bytes());
        let size = entry.size.unwrap_or(0);
        out.extend_from_slice(&((size >> 32) as u32).to_le_bytes()); // nFileSizeHigh
        out.extend_from_slice(&(size as u32).to_le_bytes()); // nFileSizeLow
        let name = sanitize_descriptor_name(&entry.name_wide);
        for unit in &name {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.resize(start + FILEDESCRIPTORW_BYTES, 0);
    }
    out
}

/// Unix time to `FILETIME` (100 ns ticks since 1601-01-01),
/// saturating at 0 for pre-1601 times.
pub fn filetime_from_unix(secs: i64, nanos: u32) -> u64 {
    const EPOCH_OFFSET_SECS: i64 = 11_644_473_600;
    // Normalize out-of-range nanos instead of overflowing into
    // the next second silently at the clamp boundary.
    let extra_secs = (nanos / 1_000_000_000) as i64;
    let nanos = nanos % 1_000_000_000;
    let ticks = (secs
        .saturating_add(EPOCH_OFFSET_SECS)
        .saturating_add(extra_secs) as i128)
        * 10_000_000
        + i128::from(nanos / 100);
    ticks.clamp(0, i128::from(u64::MAX)) as u64
}

#[cfg(any(not(windows), test))]
fn wide_of(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn path_wide(path: &std::path::Path) -> Vec<u16> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().collect()
    }
    #[cfg(not(windows))]
    {
        wide_of(&path.to_string_lossy())
    }
}

fn path_from_wide(units: &[u16]) -> PathBuf {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_wide(units))
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(String::from_utf16_lossy(units).to_string())
    }
}

/// Last path component of a wide path (`\` or `/` separated),
/// ignoring trailing separators. Empty for a bare root.
fn name_from_wide(path_wide: &[u16]) -> Vec<u16> {
    let trimmed = match path_wide
        .iter()
        .rposition(|&u| u != b'\\' as u16 && u != b'/' as u16)
    {
        Some(last) => &path_wide[..=last],
        None => return Vec::new(),
    };
    if trimmed.len() == 2 && trimmed[1] == b':' as u16 {
        return Vec::new(); // bare drive root has no file name
    }
    match trimmed
        .iter()
        .rposition(|&u| u == b'\\' as u16 || u == b'/' as u16)
    {
        Some(sep) => trimmed[sep + 1..].to_vec(),
        None => trimmed.to_vec(),
    }
}

// ---- Drag payload model ----------------------------------------------------

/// One dragged item: a real file (offered via `CF_HDROP` and as a
/// virtual file) or a virtual file with in-memory contents
/// (descriptor + contents only, no `CF_HDROP` entry).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OleDragEntry {
    RealFile {
        path_wide: Vec<u16>,
        descriptor: FileDescriptorW,
        is_dir: bool,
    },
    VirtualFile {
        descriptor: FileDescriptorW,
        contents: Vec<u8>,
    },
}

impl OleDragEntry {
    fn descriptor(&self) -> &FileDescriptorW {
        match self {
            OleDragEntry::RealFile { descriptor, .. }
            | OleDragEntry::VirtualFile { descriptor, .. } => descriptor,
        }
    }
    /// Whether `FileContents` can be served for this entry
    /// (directories have no contents stream).
    fn has_contents(&self) -> bool {
        match self {
            OleDragEntry::RealFile { is_dir, .. } => !is_dir,
            OleDragEntry::VirtualFile { .. } => true,
        }
    }
    fn contents(&self) -> Result<Vec<u8>, HResult> {
        match self {
            OleDragEntry::VirtualFile { contents, .. } => {
                if contents.len() as u64 > MAX_FILE_CONTENTS_BYTES {
                    return Err(E_OUTOFMEMORY);
                }
                Ok(contents.clone())
            }
            OleDragEntry::RealFile {
                path_wide,
                descriptor,
                is_dir,
            } => {
                if *is_dir {
                    return Err(DV_E_FORMATETC);
                }
                if descriptor.size.is_some_and(|s| s > MAX_FILE_CONTENTS_BYTES) {
                    return Err(E_OUTOFMEMORY);
                }
                use std::io::Read;
                let file =
                    std::fs::File::open(path_from_wide(path_wide)).map_err(|_| DV_E_FORMATETC)?;
                // The path may have been swapped since stat: only
                // serve a regular file (never a FIFO/device, which
                // could block the modal drag loop or stream forever).
                match file.metadata() {
                    Ok(meta) if meta.is_file() => {}
                    _ => return Err(DV_E_FORMATETC),
                }
                let mut bytes = Vec::new();
                file.take(MAX_FILE_CONTENTS_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| DV_E_FORMATETC)?;
                if bytes.len() as u64 > MAX_FILE_CONTENTS_BYTES {
                    return Err(E_OUTOFMEMORY);
                }
                Ok(bytes)
            }
        }
    }
}

/// Everything one OLE drag offers. Copy only, like the other
/// backends (`OFFERED_ACTIONS`).
#[derive(Clone, Debug)]
pub struct OleDragData {
    pub format_ids: OleFormatIds,
    pub entries: Vec<OleDragEntry>,
    /// Effect advertised via `Preferred DropEffect`.
    pub preferred_effect: u32,
}

impl OleDragData {
    /// Build from real paths, stat-ing each for its descriptor.
    /// A path that cannot be stat-ed is still offered via
    /// `CF_HDROP` (the target will fail honestly if it is gone);
    /// its descriptor simply omits size/time.
    pub fn from_paths(paths: &[PathBuf], format_ids: OleFormatIds) -> Self {
        let entries = paths
            .iter()
            .take(MAX_DRAG_ENTRIES)
            .map(|path| {
                let units = path_wide(path);
                let meta = std::fs::metadata(path).ok();
                let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
                let attributes = match &meta {
                    #[cfg(windows)]
                    Some(m) => {
                        use std::os::windows::fs::MetadataExt;
                        m.file_attributes()
                    }
                    _ if is_dir => FILE_ATTRIBUTE_DIRECTORY,
                    _ => FILE_ATTRIBUTE_NORMAL,
                };
                let modified_filetime = meta
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| filetime_from_unix(d.as_secs() as i64, d.subsec_nanos()));
                OleDragEntry::RealFile {
                    descriptor: FileDescriptorW {
                        name_wide: name_from_wide(&units),
                        attributes,
                        size: meta.as_ref().map(|m| if is_dir { 0 } else { m.len() }),
                        modified_filetime,
                    },
                    path_wide: units,
                    is_dir,
                }
            })
            .collect();
        Self {
            format_ids,
            entries,
            preferred_effect: DROPEFFECT_COPY,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn real_paths_wide(&self) -> Vec<Vec<u16>> {
        self.entries
            .iter()
            .filter_map(|e| match e {
                OleDragEntry::RealFile { path_wide, .. } => Some(path_wide.clone()),
                OleDragEntry::VirtualFile { .. } => None,
            })
            .collect()
    }

    /// Formats offered for `DATADIR_GET`, in preference order.
    pub fn offered_formats(&self) -> Vec<FormatEtc> {
        let mut formats = Vec::new();
        if self
            .entries
            .iter()
            .any(|e| matches!(e, OleDragEntry::RealFile { .. }))
        {
            formats.push(FormatEtc::hglobal(CF_HDROP, -1));
        }
        formats.push(FormatEtc::hglobal(
            self.format_ids.file_group_descriptor_w,
            -1,
        ));
        for (index, entry) in self.entries.iter().enumerate() {
            if entry.has_contents() {
                formats.push(FormatEtc::hglobal(
                    self.format_ids.file_contents,
                    index as i32,
                ));
            }
        }
        formats.push(FormatEtc::hglobal(
            self.format_ids.preferred_drop_effect,
            -1,
        ));
        formats
    }

    /// Resolve a requested `FORMATETC` to a servable format, or
    /// the honest `DV_E_*` reason it cannot be served.
    fn classify(&self, requested: &FormatEtc) -> Result<OleFormat, HResult> {
        let ids = &self.format_ids;
        let known = requested.cf_format == CF_HDROP
            || requested.cf_format == ids.file_group_descriptor_w
            || requested.cf_format == ids.file_contents
            || requested.cf_format == ids.preferred_drop_effect;
        if !known {
            return Err(DV_E_FORMATETC);
        }
        if requested.dw_aspect != DVASPECT_CONTENT {
            return Err(DV_E_DVASPECT);
        }
        if requested.tymed & TYMED_HGLOBAL == 0 {
            return Err(DV_E_TYMED);
        }
        if requested.cf_format == ids.file_contents {
            let index = usize::try_from(requested.lindex).map_err(|_| DV_E_LINDEX)?;
            let entry = self.entries.get(index).ok_or(DV_E_LINDEX)?;
            if !entry.has_contents() {
                return Err(DV_E_FORMATETC);
            }
            return Ok(OleFormat::FileContents(index));
        }
        if requested.lindex != -1 {
            return Err(DV_E_LINDEX);
        }
        if requested.cf_format == CF_HDROP {
            if self.real_paths_wide().is_empty() {
                return Err(DV_E_FORMATETC);
            }
            Ok(OleFormat::HDrop)
        } else if requested.cf_format == ids.file_group_descriptor_w {
            Ok(OleFormat::FileGroupDescriptor)
        } else {
            Ok(OleFormat::PreferredDropEffect)
        }
    }

    fn payload(&self, format: OleFormat) -> Result<Vec<u8>, HResult> {
        match format {
            OleFormat::HDrop => Ok(encode_cf_hdrop(&self.real_paths_wide())),
            OleFormat::FileGroupDescriptor => {
                let descriptors: Vec<FileDescriptorW> = self
                    .entries
                    .iter()
                    .map(|e| e.descriptor().clone())
                    .collect();
                Ok(encode_file_group_descriptor_w(&descriptors))
            }
            OleFormat::FileContents(index) => self.entries[index].contents(),
            OleFormat::PreferredDropEffect => Ok((self.preferred_effect
                & (DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK))
                .to_le_bytes()
                .to_vec()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OleFormat {
    HDrop,
    FileGroupDescriptor,
    FileContents(usize),
    PreferredDropEffect,
}

// ---- FORMATETC / STGMEDIUM -------------------------------------------------

/// `FORMATETC` (objidl.h). `ptd` is always null: we offer no
/// target-device-specific renderings.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatEtc {
    pub cf_format: u16,
    pub ptd: *mut c_void,
    pub dw_aspect: u32,
    pub lindex: i32,
    pub tymed: u32,
}

impl FormatEtc {
    pub fn hglobal(cf_format: u16, lindex: i32) -> Self {
        Self {
            cf_format,
            ptd: ptr::null_mut(),
            dw_aspect: DVASPECT_CONTENT,
            lindex,
            tymed: TYMED_HGLOBAL,
        }
    }
}

/// `STGMEDIUM` (objidl.h), `HGLOBAL` arm only.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct StgMedium {
    pub tymed: u32,
    pub h_global: *mut c_void,
    pub p_unk_for_release: *mut c_void,
}

impl StgMedium {
    pub fn null() -> Self {
        Self {
            tymed: 0,
            h_global: ptr::null_mut(),
            p_unk_for_release: ptr::null_mut(),
        }
    }
}

// HGLOBAL allocation. On Windows these are the real kernel32 /
// ole32 calls; elsewhere a boxed Vec emulates the handle so the
// COM objects can be exercised in unit tests (never shipped).

#[cfg(windows)]
mod hglobal {
    use super::*;
    const GMEM_MOVEABLE: u32 = 0x0002;
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(mem: *mut c_void) -> i32;
        fn GlobalFree(mem: *mut c_void) -> *mut c_void;
        fn GlobalSize(mem: *mut c_void) -> usize;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn ReleaseStgMedium(medium: *mut StgMedium);
    }

    pub unsafe fn alloc(bytes: &[u8]) -> Option<*mut c_void> {
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1));
        if mem.is_null() {
            return None;
        }
        let dst = GlobalLock(mem) as *mut u8;
        if dst.is_null() {
            GlobalFree(mem);
            return None;
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
        GlobalUnlock(mem);
        Some(mem)
    }
    pub unsafe fn copy(mem: *mut c_void) -> Vec<u8> {
        if mem.is_null() {
            return Vec::new();
        }
        let size = GlobalSize(mem);
        let src = GlobalLock(mem) as *const u8;
        if src.is_null() {
            return Vec::new();
        }
        let bytes = std::slice::from_raw_parts(src, size).to_vec();
        GlobalUnlock(mem);
        bytes
    }
    pub unsafe fn capacity(mem: *mut c_void) -> usize {
        if mem.is_null() {
            0
        } else {
            GlobalSize(mem)
        }
    }
    pub unsafe fn write(mem: *mut c_void, bytes: &[u8]) -> bool {
        if mem.is_null() || capacity(mem) < bytes.len() {
            return false;
        }
        let dst = GlobalLock(mem) as *mut u8;
        if dst.is_null() {
            return false;
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
        GlobalUnlock(mem);
        true
    }
    pub unsafe fn release(medium: *mut StgMedium) {
        ReleaseStgMedium(medium);
    }
}

#[cfg(not(windows))]
mod hglobal {
    use super::*;
    pub unsafe fn alloc(bytes: &[u8]) -> Option<*mut c_void> {
        Some(Box::into_raw(Box::new(bytes.to_vec())) as *mut c_void)
    }
    pub unsafe fn copy(mem: *mut c_void) -> Vec<u8> {
        if mem.is_null() {
            Vec::new()
        } else {
            (*(mem as *const Vec<u8>)).clone()
        }
    }
    pub unsafe fn capacity(mem: *mut c_void) -> usize {
        if mem.is_null() {
            0
        } else {
            (*(mem as *const Vec<u8>)).len()
        }
    }
    pub unsafe fn write(mem: *mut c_void, data: &[u8]) -> bool {
        if mem.is_null() || capacity(mem) < data.len() {
            return false;
        }
        let vec = &mut *(mem as *mut Vec<u8>);
        vec[..data.len()].copy_from_slice(data);
        vec.truncate(data.len());
        true
    }
    pub unsafe fn release(medium: *mut StgMedium) {
        if medium.is_null() {
            return;
        }
        let mem = (*medium).h_global;
        if !mem.is_null() && (*medium).tymed == TYMED_HGLOBAL {
            drop(Box::from_raw(mem as *mut Vec<u8>));
        }
        *medium = StgMedium::null();
    }
}

/// Copy of the bytes behind an `HGLOBAL` medium (empty for other
/// media).
///
/// # Safety
/// `medium` must be a valid `STGMEDIUM` whose handle, if any, came
/// from this module or from OLE for this drag.
pub unsafe fn copy_medium_bytes(medium: &StgMedium) -> Vec<u8> {
    if medium.tymed != TYMED_HGLOBAL {
        return Vec::new();
    }
    hglobal::copy(medium.h_global)
}

/// Release a medium obtained from our `IDataObject::GetData`
/// (`ReleaseStgMedium` on Windows).
///
/// # Safety
/// `medium` must point at a valid `STGMEDIUM` not yet released.
pub unsafe fn release_medium(medium: *mut StgMedium) {
    hglobal::release(medium);
}

unsafe fn alloc_medium(bytes: &[u8]) -> Option<StgMedium> {
    hglobal::alloc(bytes).map(|h_global| StgMedium {
        tymed: TYMED_HGLOBAL,
        h_global,
        p_unk_for_release: ptr::null_mut(),
    })
}

// ---- COM objects -----------------------------------------------------------
//
// One interface per object (no multi-interface offset tricks):
// each object starts with its vtable pointer, refcount is atomic,
// release-to-zero frees the box. Methods never panic across the
// COM boundary: payload work is wrapped in `catch_unwind`.

unsafe fn qi_common(
    this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
    own_iid: Guid,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
) -> HResult {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    if *iid == IID_IUNKNOWN || *iid == own_iid {
        *out = this;
        add_ref(this);
        S_OK
    } else {
        *out = ptr::null_mut();
        E_NOINTERFACE
    }
}

// -- IDataObject --

#[repr(C)]
pub struct IDataObjectVtbl {
    pub base: IUnknownVtbl,
    pub get_data:
        unsafe extern "system" fn(*mut c_void, *const FormatEtc, *mut StgMedium) -> HResult,
    pub get_data_here:
        unsafe extern "system" fn(*mut c_void, *const FormatEtc, *mut StgMedium) -> HResult,
    pub query_get_data: unsafe extern "system" fn(*mut c_void, *const FormatEtc) -> HResult,
    pub get_canonical_format_etc:
        unsafe extern "system" fn(*mut c_void, *const FormatEtc, *mut FormatEtc) -> HResult,
    pub set_data:
        unsafe extern "system" fn(*mut c_void, *const FormatEtc, *const StgMedium, i32) -> HResult,
    pub enum_format_etc: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HResult,
    pub d_advise: unsafe extern "system" fn(
        *mut c_void,
        *const FormatEtc,
        u32,
        *mut c_void,
        *mut u32,
    ) -> HResult,
    pub d_unadvise: unsafe extern "system" fn(*mut c_void, u32) -> HResult,
    pub enum_d_advise: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HResult,
}

#[repr(C)]
struct DataObject {
    vtbl: *const IDataObjectVtbl,
    refs: AtomicU32,
    data: OleDragData,
    /// Effect the target reports via `Performed DropEffect` /
    /// `Logical Performed DropEffect` `SetData`, if it does.
    performed_effect: AtomicU32,
    performed_reported: AtomicBool,
}

unsafe extern "system" fn data_object_qi(
    this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    qi_common(this, iid, out, IID_IDATA_OBJECT, data_object_add_ref)
}
unsafe extern "system" fn data_object_add_ref(this: *mut c_void) -> u32 {
    (*(this as *const DataObject))
        .refs
        .fetch_add(1, Ordering::SeqCst)
        + 1
}
unsafe extern "system" fn data_object_release(this: *mut c_void) -> u32 {
    let refs = (*(this as *const DataObject))
        .refs
        .fetch_sub(1, Ordering::SeqCst)
        - 1;
    if refs == 0 {
        drop(Box::from_raw(this as *mut DataObject));
    }
    refs
}

unsafe extern "system" fn data_object_get_data(
    this: *mut c_void,
    format: *const FormatEtc,
    medium: *mut StgMedium,
) -> HResult {
    if format.is_null() || medium.is_null() {
        return E_POINTER;
    }
    *medium = StgMedium::null();
    let object = &*(this as *const DataObject);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let format = object.data.classify(&*format)?;
        let payload = object.data.payload(format)?;
        alloc_medium(&payload).ok_or(E_OUTOFMEMORY)
    }));
    match result {
        Ok(Ok(allocated)) => {
            *medium = allocated;
            S_OK
        }
        Ok(Err(hr)) => hr,
        Err(_) => DV_E_FORMATETC,
    }
}

unsafe extern "system" fn data_object_get_data_here(
    this: *mut c_void,
    format: *const FormatEtc,
    medium: *mut StgMedium,
) -> HResult {
    if format.is_null() || medium.is_null() {
        return E_POINTER;
    }
    if (*medium).tymed != TYMED_HGLOBAL || (*medium).h_global.is_null() {
        return DV_E_TYMED;
    }
    let object = &*(this as *const DataObject);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let format = object.data.classify(&*format)?;
        object.data.payload(format)
    }));
    match result {
        Ok(Ok(payload)) => {
            if hglobal::write((*medium).h_global, &payload) {
                S_OK
            } else {
                STG_E_MEDIUMFULL
            }
        }
        Ok(Err(hr)) => hr,
        Err(_) => DV_E_FORMATETC,
    }
}

unsafe extern "system" fn data_object_query_get_data(
    this: *mut c_void,
    format: *const FormatEtc,
) -> HResult {
    if format.is_null() {
        return E_POINTER;
    }
    let object = &*(this as *const DataObject);
    match object.data.classify(&*format) {
        Ok(_) => S_OK,
        Err(hr) => hr,
    }
}

unsafe extern "system" fn data_object_canonical(
    _this: *mut c_void,
    format_in: *const FormatEtc,
    format_out: *mut FormatEtc,
) -> HResult {
    if format_in.is_null() || format_out.is_null() {
        return E_POINTER;
    }
    // No target-device renderings: the canonical form is the
    // input itself.
    *format_out = *format_in;
    (*format_out).ptd = ptr::null_mut();
    DATA_S_SAMEFORMATETC
}

unsafe extern "system" fn data_object_set_data(
    this: *mut c_void,
    format: *const FormatEtc,
    medium: *const StgMedium,
    release: i32,
) -> HResult {
    if format.is_null() || medium.is_null() {
        return E_POINTER;
    }
    let object = &*(this as *const DataObject);
    let ids = object.data.format_ids;
    let cf = (*format).cf_format;
    let is_performed = cf == ids.performed_drop_effect || cf == ids.logical_performed_drop_effect;
    let hr = if !is_performed {
        DV_E_FORMATETC
    } else if (*format).dw_aspect != DVASPECT_CONTENT {
        DV_E_DVASPECT
    } else if (*medium).tymed != TYMED_HGLOBAL {
        DV_E_TYMED
    } else {
        let bytes = copy_medium_bytes(&*medium);
        if bytes.len() < 4 {
            DV_E_FORMATETC
        } else {
            let effect = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
            object.performed_effect.store(effect, Ordering::SeqCst);
            object.performed_reported.store(true, Ordering::SeqCst);
            S_OK
        }
    };
    if release != 0 {
        // Ownership transferred to us even on failure (per spec,
        // the caller must not touch the medium after SetData
        // with fRelease TRUE).
        let mut owned = *medium;
        release_medium(&mut owned);
    }
    hr
}

unsafe extern "system" fn data_object_enum_format_etc(
    this: *mut c_void,
    direction: u32,
    out: *mut *mut c_void,
) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    *out = ptr::null_mut();
    if direction != DATADIR_GET {
        // We accept only Performed DropEffect via SetData; there
        // is no meaningful DATADIR_SET enumeration to offer.
        return crate::windows_com::E_NOTIMPL;
    }
    let object = &*(this as *const DataObject);
    *out = create_enum_format_etc(object.data.offered_formats(), 0);
    S_OK
}

unsafe extern "system" fn data_object_d_advise(
    _this: *mut c_void,
    _format: *const FormatEtc,
    _advf: u32,
    _sink: *mut c_void,
    connection: *mut u32,
) -> HResult {
    if !connection.is_null() {
        *connection = 0;
    }
    OLE_E_ADVISENOTSUPPORTED
}
unsafe extern "system" fn data_object_d_unadvise(_this: *mut c_void, _conn: u32) -> HResult {
    OLE_E_ADVISENOTSUPPORTED
}
unsafe extern "system" fn data_object_enum_d_advise(
    _this: *mut c_void,
    out: *mut *mut c_void,
) -> HResult {
    if !out.is_null() {
        *out = ptr::null_mut();
    }
    OLE_E_ADVISENOTSUPPORTED
}

static DATA_OBJECT_VTBL: IDataObjectVtbl = IDataObjectVtbl {
    base: IUnknownVtbl {
        query_interface: data_object_qi,
        add_ref: data_object_add_ref,
        release: data_object_release,
    },
    get_data: data_object_get_data,
    get_data_here: data_object_get_data_here,
    query_get_data: data_object_query_get_data,
    get_canonical_format_etc: data_object_canonical,
    set_data: data_object_set_data,
    enum_format_etc: data_object_enum_format_etc,
    d_advise: data_object_d_advise,
    d_unadvise: data_object_d_unadvise,
    enum_d_advise: data_object_enum_d_advise,
};

/// Create an `IDataObject` for one drag (refcount 1; caller
/// releases). Hand to `DoDragDrop` on Windows.
pub fn create_data_object(data: OleDragData) -> *mut c_void {
    Box::into_raw(Box::new(DataObject {
        vtbl: &DATA_OBJECT_VTBL,
        refs: AtomicU32::new(1),
        data,
        performed_effect: AtomicU32::new(DROPEFFECT_NONE),
        performed_reported: AtomicBool::new(false),
    })) as *mut c_void
}

/// Effect a target reported back via `Performed DropEffect`
/// `SetData`, if any.
///
/// # Safety
/// `object` must come from [`create_data_object`] and still be alive.
pub unsafe fn data_object_performed_effect(object: *mut c_void) -> Option<u32> {
    let object = &*(object as *const DataObject);
    object
        .performed_reported
        .load(Ordering::SeqCst)
        .then(|| object.performed_effect.load(Ordering::SeqCst))
}

// -- IDropSource --

#[repr(C)]
pub struct IDropSourceVtbl {
    pub base: IUnknownVtbl,
    pub query_continue_drag: unsafe extern "system" fn(*mut c_void, i32, u32) -> HResult,
    pub give_feedback: unsafe extern "system" fn(*mut c_void, u32) -> HResult,
}

#[repr(C)]
struct DropSource {
    vtbl: *const IDropSourceVtbl,
    refs: AtomicU32,
    last_feedback_effect: AtomicU32,
}

unsafe extern "system" fn drop_source_qi(
    this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    qi_common(this, iid, out, IID_IDROP_SOURCE, drop_source_add_ref)
}
unsafe extern "system" fn drop_source_add_ref(this: *mut c_void) -> u32 {
    (*(this as *const DropSource))
        .refs
        .fetch_add(1, Ordering::SeqCst)
        + 1
}
unsafe extern "system" fn drop_source_release(this: *mut c_void) -> u32 {
    let refs = (*(this as *const DropSource))
        .refs
        .fetch_sub(1, Ordering::SeqCst)
        - 1;
    if refs == 0 {
        drop(Box::from_raw(this as *mut DropSource));
    }
    refs
}
unsafe extern "system" fn drop_source_query_continue(
    _this: *mut c_void,
    escape_pressed: i32,
    key_state: u32,
) -> HResult {
    query_continue_drag(escape_pressed != 0, key_state)
}
unsafe extern "system" fn drop_source_give_feedback(this: *mut c_void, effect: u32) -> HResult {
    (*(this as *const DropSource))
        .last_feedback_effect
        .store(effect, Ordering::SeqCst);
    // Default cursors: no custom drag image yet (honest; Explorer
    // shows its standard copy/no-drop cursors).
    DRAGDROP_S_USEDEFAULTCURSORS
}

static DROP_SOURCE_VTBL: IDropSourceVtbl = IDropSourceVtbl {
    base: IUnknownVtbl {
        query_interface: drop_source_qi,
        add_ref: drop_source_add_ref,
        release: drop_source_release,
    },
    query_continue_drag: drop_source_query_continue,
    give_feedback: drop_source_give_feedback,
};

/// Create an `IDropSource` for one drag (refcount 1; caller
/// releases). Hand to `DoDragDrop` on Windows.
pub fn create_drop_source() -> *mut c_void {
    Box::into_raw(Box::new(DropSource {
        vtbl: &DROP_SOURCE_VTBL,
        refs: AtomicU32::new(1),
        last_feedback_effect: AtomicU32::new(DROPEFFECT_NONE),
    })) as *mut c_void
}

/// Last effect passed to `GiveFeedback` (diagnostics).
///
/// # Safety
/// `object` must come from [`create_drop_source`] and still be alive.
pub unsafe fn drop_source_last_effect(object: *mut c_void) -> u32 {
    (*(object as *const DropSource))
        .last_feedback_effect
        .load(Ordering::SeqCst)
}

// -- IEnumFORMATETC --

#[repr(C)]
pub struct IEnumFormatEtcVtbl {
    pub base: IUnknownVtbl,
    pub next: unsafe extern "system" fn(*mut c_void, u32, *mut FormatEtc, *mut u32) -> HResult,
    pub skip: unsafe extern "system" fn(*mut c_void, u32) -> HResult,
    pub reset: unsafe extern "system" fn(*mut c_void) -> HResult,
    pub clone: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HResult,
}

#[repr(C)]
struct EnumFormatEtc {
    vtbl: *const IEnumFormatEtcVtbl,
    refs: AtomicU32,
    formats: Vec<FormatEtc>,
    pos: std::sync::atomic::AtomicUsize,
}

unsafe extern "system" fn enum_qi(
    this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    qi_common(this, iid, out, IID_IENUM_FORMATETC, enum_add_ref)
}
unsafe extern "system" fn enum_add_ref(this: *mut c_void) -> u32 {
    (*(this as *const EnumFormatEtc))
        .refs
        .fetch_add(1, Ordering::SeqCst)
        + 1
}
unsafe extern "system" fn enum_release(this: *mut c_void) -> u32 {
    let refs = (*(this as *const EnumFormatEtc))
        .refs
        .fetch_sub(1, Ordering::SeqCst)
        - 1;
    if refs == 0 {
        drop(Box::from_raw(this as *mut EnumFormatEtc));
    }
    refs
}
unsafe extern "system" fn enum_next(
    this: *mut c_void,
    celt: u32,
    out: *mut FormatEtc,
    fetched: *mut u32,
) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    let object = &*(this as *const EnumFormatEtc);
    let pos = object.pos.load(Ordering::SeqCst);
    let available = object.formats.len().saturating_sub(pos);
    let take = (celt as usize).min(available);
    for i in 0..take {
        *out.add(i) = object.formats[pos + i];
    }
    object.pos.store(pos + take, Ordering::SeqCst);
    if !fetched.is_null() {
        *fetched = take as u32;
    }
    if take == celt as usize {
        S_OK
    } else {
        S_FALSE
    }
}
unsafe extern "system" fn enum_skip(this: *mut c_void, celt: u32) -> HResult {
    let object = &*(this as *const EnumFormatEtc);
    let pos = object.pos.load(Ordering::SeqCst);
    let new_pos = pos.saturating_add(celt as usize);
    if new_pos > object.formats.len() {
        object.pos.store(object.formats.len(), Ordering::SeqCst);
        S_FALSE
    } else {
        object.pos.store(new_pos, Ordering::SeqCst);
        S_OK
    }
}
unsafe extern "system" fn enum_reset(this: *mut c_void) -> HResult {
    (*(this as *const EnumFormatEtc))
        .pos
        .store(0, Ordering::SeqCst);
    S_OK
}
unsafe extern "system" fn enum_clone(this: *mut c_void, out: *mut *mut c_void) -> HResult {
    if out.is_null() {
        return E_POINTER;
    }
    let object = &*(this as *const EnumFormatEtc);
    *out = create_enum_format_etc(object.formats.clone(), object.pos.load(Ordering::SeqCst));
    S_OK
}

static ENUM_FORMATETC_VTBL: IEnumFormatEtcVtbl = IEnumFormatEtcVtbl {
    base: IUnknownVtbl {
        query_interface: enum_qi,
        add_ref: enum_add_ref,
        release: enum_release,
    },
    next: enum_next,
    skip: enum_skip,
    reset: enum_reset,
    clone: enum_clone,
};

fn create_enum_format_etc(formats: Vec<FormatEtc>, pos: usize) -> *mut c_void {
    Box::into_raw(Box::new(EnumFormatEtc {
        vtbl: &ENUM_FORMATETC_VTBL,
        refs: AtomicU32::new(1),
        formats,
        pos: std::sync::atomic::AtomicUsize::new(pos),
    })) as *mut c_void
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dnd::OFFERED_ACTIONS;

    fn test_ids() -> OleFormatIds {
        OleFormatIds::from_registered([0xC001, 0xC002, 0xC003, 0xC004, 0xC005]).unwrap()
    }

    fn sample_data() -> OleDragData {
        let mut data = OleDragData::from_paths(
            &[
                PathBuf::from(r"C:\Users\roshan\report final.xlsx"),
                PathBuf::from(r"C:\Users\roshan\photos"),
            ],
            test_ids(),
        );
        // Pin descriptor fields the stat cannot provide off Windows.
        if let OleDragEntry::RealFile { descriptor, .. } = &mut data.entries[0] {
            descriptor.size = Some(0x1_0000_0005);
            descriptor.modified_filetime = Some(133_500_000_000_000_000);
        }
        data
    }

    #[test]
    fn cf_hdrop_encoding_roundtrips() {
        let paths = vec![wide_of(r"C:\a b\file.txt"), wide_of(r"D:\ünïcode\数据.bin")];
        let bytes = encode_cf_hdrop(&paths);
        assert_eq!(
            u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize,
            DROPFILES_HEADER_BYTES
        );
        assert_eq!(i32::from_le_bytes(bytes[16..20].try_into().unwrap()), 1);
        assert_eq!(
            decode_cf_hdrop(&bytes).unwrap(),
            vec![r"C:\a b\file.txt", r"D:\ünïcode\数据.bin"]
        );
        // Empty list is just the terminating empty string.
        assert_eq!(decode_cf_hdrop(&encode_cf_hdrop(&[])).unwrap().len(), 0);
        // Truncation and a missing double-NUL are refused.
        assert!(decode_cf_hdrop(&bytes[..10]).is_none());
        assert!(decode_cf_hdrop(&bytes[..bytes.len() - 2]).is_none());
        // ANSI payloads decode too (drop-target side).
        let mut ansi = Vec::new();
        ansi.extend_from_slice(&20u32.to_le_bytes());
        ansi.extend_from_slice(&[0u8; 16]);
        ansi.extend_from_slice(b"C:\\old.txt\0\0");
        assert_eq!(decode_cf_hdrop(&ansi).unwrap(), vec![r"C:\old.txt"]);
    }

    #[test]
    fn file_group_descriptor_layout() {
        let entries = vec![
            FileDescriptorW {
                name_wide: wide_of("report final.xlsx"),
                attributes: FILE_ATTRIBUTE_NORMAL,
                size: Some(0x1_0000_0005),
                modified_filetime: Some(133_500_000_000_000_000),
            },
            FileDescriptorW {
                name_wide: wide_of("photos"),
                attributes: FILE_ATTRIBUTE_DIRECTORY,
                size: Some(0),
                modified_filetime: None,
            },
        ];
        let bytes = encode_file_group_descriptor_w(&entries);
        assert_eq!(bytes.len(), 4 + 2 * FILEDESCRIPTORW_BYTES);
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), 2);
        let first = &bytes[4..4 + FILEDESCRIPTORW_BYTES];
        let flags = u32::from_le_bytes(first[0..4].try_into().unwrap());
        assert_eq!(
            flags,
            FD_UNICODE | FD_ATTRIBUTES | FD_FILESIZE | FD_WRITESTIME
        );
        assert_eq!(
            u32::from_le_bytes(first[36..40].try_into().unwrap()),
            FILE_ATTRIBUTE_NORMAL
        );
        assert_eq!(
            u64::from_le_bytes(first[56..64].try_into().unwrap()),
            133_500_000_000_000_000
        );
        assert_eq!(u32::from_le_bytes(first[64..68].try_into().unwrap()), 1); // size high
        assert_eq!(u32::from_le_bytes(first[68..72].try_into().unwrap()), 5); // size low
        let name_units: Vec<u16> = first[72..72 + 34]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        assert_eq!(
            String::from_utf16(&name_units).unwrap(),
            "report final.xlsx"
        );
        assert_eq!(first[72 + 34], 0); // NUL after the name
        let second = &bytes[4 + FILEDESCRIPTORW_BYTES..];
        let flags2 = u32::from_le_bytes(second[0..4].try_into().unwrap());
        assert_eq!(flags2 & FD_WRITESTIME, 0);
        // Over-long names truncate to MAX_PATH - 1 units.
        let long = vec![FileDescriptorW {
            name_wide: vec![b'x' as u16; 400],
            attributes: FILE_ATTRIBUTE_NORMAL,
            size: None,
            modified_filetime: None,
        }];
        let bytes = encode_file_group_descriptor_w(&long);
        assert_eq!(bytes.len(), 4 + FILEDESCRIPTORW_BYTES);
        assert_eq!(bytes[4 + 72 + 259 * 2], 0);
    }

    #[test]
    fn effect_negotiation_is_copy_only_honest() {
        let allowed = allowed_effects(&OFFERED_ACTIONS);
        assert_eq!(allowed, DROPEFFECT_COPY);
        // Plain, Ctrl, Shift and Ctrl+Shift all land on Copy:
        // Move/Link were never offered.
        for keys in [0, MK_CONTROL, MK_SHIFT, MK_CONTROL | MK_SHIFT] {
            assert_eq!(negotiate_effect(allowed, keys), DROPEFFECT_COPY);
        }
        let all = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
        assert_eq!(negotiate_effect(all, MK_SHIFT), DROPEFFECT_MOVE);
        assert_eq!(
            negotiate_effect(all, MK_CONTROL | MK_SHIFT),
            DROPEFFECT_LINK
        );
        assert_eq!(negotiate_effect(DROPEFFECT_NONE, 0), DROPEFFECT_NONE);
        assert!(drop_accepted(DRAGDROP_S_DROP, DROPEFFECT_COPY));
        assert!(drop_accepted(
            DRAGDROP_S_DROP,
            DROPEFFECT_COPY | DROPEFFECT_SCROLL
        ));
        assert!(!drop_accepted(DRAGDROP_S_DROP, DROPEFFECT_NONE));
        assert!(!drop_accepted(DRAGDROP_S_CANCEL, DROPEFFECT_COPY));
        assert_eq!(query_continue_drag(true, MK_LBUTTON), DRAGDROP_S_CANCEL);
        assert_eq!(query_continue_drag(false, MK_LBUTTON), S_OK);
        assert_eq!(query_continue_drag(false, 0), DRAGDROP_S_DROP);
        assert_eq!(query_continue_drag(false, MK_RBUTTON), DRAGDROP_S_DROP);
    }

    #[test]
    fn filetime_and_name_helpers() {
        // 1970-01-01 UTC is 11644473600 s after 1601-01-01.
        assert_eq!(filetime_from_unix(0, 0), 116_444_736_000_000_000);
        assert_eq!(filetime_from_unix(0, 500), 116_444_736_000_000_005);
        assert_eq!(filetime_from_unix(-20_000_000_000, 0), 0);
        assert_eq!(
            String::from_utf16(&name_from_wide(&wide_of(r"C:\a\b\c.txt"))).unwrap(),
            "c.txt"
        );
        assert_eq!(
            String::from_utf16(&name_from_wide(&wide_of(r"C:\a\photos\"))).unwrap(),
            "photos"
        );
        assert!(name_from_wide(&wide_of(r"C:\")).is_empty());
    }

    #[test]
    fn format_classification_reasons() {
        let data = sample_data();
        let ids = test_ids();
        let ok = |cf, lindex| data.classify(&FormatEtc::hglobal(cf, lindex));
        assert_eq!(ok(CF_HDROP, -1), Ok(OleFormat::HDrop));
        assert_eq!(
            ok(ids.file_group_descriptor_w, -1),
            Ok(OleFormat::FileGroupDescriptor)
        );
        assert_eq!(ok(ids.file_contents, 0), Ok(OleFormat::FileContents(0)));
        assert_eq!(
            ok(ids.preferred_drop_effect, -1),
            Ok(OleFormat::PreferredDropEffect)
        );
        assert_eq!(ok(1, -1), Err(DV_E_FORMATETC)); // CF_TEXT not offered
        assert_eq!(ok(CF_HDROP, 0), Err(DV_E_LINDEX));
        assert_eq!(ok(ids.file_contents, -1), Err(DV_E_LINDEX));
        assert_eq!(ok(ids.file_contents, 9), Err(DV_E_LINDEX));
        let mut aspect = FormatEtc::hglobal(CF_HDROP, -1);
        aspect.dw_aspect = 2; // DVASPECT_THUMBNAIL
        assert_eq!(data.classify(&aspect), Err(DV_E_DVASPECT));
        let mut tymed = FormatEtc::hglobal(CF_HDROP, -1);
        tymed.tymed = 4; // TYMED_ISTREAM only: not served
        assert_eq!(data.classify(&tymed), Err(DV_E_TYMED));
        // A mask that includes HGLOBAL is fine.
        tymed.tymed = TYMED_HGLOBAL | 4;
        assert_eq!(data.classify(&tymed), Ok(OleFormat::HDrop));
        // Offered list: HDROP, descriptor, contents(0), preferred.
        // The directory (entry 1, unstat-able here so not a dir
        // off Windows) still appears only if it has contents.
        let offered = data.offered_formats();
        assert_eq!(offered[0].cf_format, CF_HDROP);
        assert_eq!(offered[1].cf_format, ids.file_group_descriptor_w);
        assert_eq!(offered.last().unwrap().cf_format, ids.preferred_drop_effect);
    }

    #[test]
    fn virtual_files_have_no_hdrop() {
        let data = OleDragData {
            format_ids: test_ids(),
            entries: vec![OleDragEntry::VirtualFile {
                descriptor: FileDescriptorW {
                    name_wide: wide_of("inner.txt"),
                    attributes: FILE_ATTRIBUTE_NORMAL,
                    size: Some(5),
                    modified_filetime: None,
                },
                contents: b"hello".to_vec(),
            }],
            preferred_effect: DROPEFFECT_COPY,
        };
        assert_eq!(
            data.classify(&FormatEtc::hglobal(CF_HDROP, -1)),
            Err(DV_E_FORMATETC)
        );
        assert_eq!(data.payload(OleFormat::FileContents(0)).unwrap(), b"hello");
        assert!(!data
            .offered_formats()
            .iter()
            .any(|f| f.cf_format == CF_HDROP));
    }

    unsafe fn vtbl<T>(object: *mut c_void) -> *const T {
        *(object as *const *const T)
    }

    #[test]
    fn data_object_com_roundtrip() {
        let ids = test_ids();
        let object = create_data_object(sample_data());
        let vt = unsafe { vtbl::<IDataObjectVtbl>(object) };
        unsafe {
            // QI: own IID + IUnknown yes, IDropSource no.
            let mut out: *mut c_void = ptr::null_mut();
            assert_eq!(
                ((*vt).base.query_interface)(object, &IID_IDATA_OBJECT, &mut out),
                S_OK
            );
            assert_eq!(out, object);
            assert_eq!(((*vt).base.release)(object), 1);
            assert_eq!(
                ((*vt).base.query_interface)(object, &IID_IDROP_SOURCE, &mut out),
                E_NOINTERFACE
            );
            assert!(out.is_null());

            // QueryGetData mirrors classify.
            assert_eq!(
                ((*vt).query_get_data)(object, &FormatEtc::hglobal(CF_HDROP, -1)),
                S_OK
            );
            assert_eq!(
                ((*vt).query_get_data)(object, &FormatEtc::hglobal(1, -1)),
                DV_E_FORMATETC
            );

            // GetData CF_HDROP decodes back to both paths.
            let mut medium = StgMedium::null();
            assert_eq!(
                ((*vt).get_data)(object, &FormatEtc::hglobal(CF_HDROP, -1), &mut medium),
                S_OK
            );
            assert_eq!(medium.tymed, TYMED_HGLOBAL);
            let paths = decode_cf_hdrop(&copy_medium_bytes(&medium)).unwrap();
            assert_eq!(paths.len(), 2);
            assert!(paths[0].ends_with("report final.xlsx"));
            release_medium(&mut medium);

            // Preferred DropEffect payload is a copy DWORD.
            let mut medium = StgMedium::null();
            assert_eq!(
                ((*vt).get_data)(
                    object,
                    &FormatEtc::hglobal(ids.preferred_drop_effect, -1),
                    &mut medium
                ),
                S_OK
            );
            assert_eq!(
                u32::from_le_bytes(copy_medium_bytes(&medium)[0..4].try_into().unwrap()),
                DROPEFFECT_COPY
            );
            release_medium(&mut medium);

            // GetDataHere into a too-small medium refuses honestly.
            let mut small = alloc_medium(&[0u8; 4]).unwrap();
            assert_eq!(
                ((*vt).get_data_here)(object, &FormatEtc::hglobal(CF_HDROP, -1), &mut small),
                STG_E_MEDIUMFULL
            );
            release_medium(&mut small);

            // Canonical format: same, ptd cleared.
            let mut canonical = FormatEtc::hglobal(CF_HDROP, -1);
            canonical.ptd = ptr::dangling_mut::<c_void>();
            let mut out_format = FormatEtc::hglobal(0, 0);
            assert_eq!(
                ((*vt).get_canonical_format_etc)(object, &canonical, &mut out_format),
                DATA_S_SAMEFORMATETC
            );
            assert!(out_format.ptd.is_null());

            // SetData Performed DropEffect is recorded; other
            // formats refused; fRelease ownership honoured.
            assert_eq!(data_object_performed_effect(object), None);
            let performed = alloc_medium(&DROPEFFECT_COPY.to_le_bytes()).unwrap();
            assert_eq!(
                ((*vt).set_data)(
                    object,
                    &FormatEtc::hglobal(ids.performed_drop_effect, -1),
                    &performed,
                    1
                ),
                S_OK
            );
            assert_eq!(data_object_performed_effect(object), Some(DROPEFFECT_COPY));
            let refused = alloc_medium(&0u32.to_le_bytes()).unwrap();
            assert_eq!(
                ((*vt).set_data)(object, &FormatEtc::hglobal(CF_HDROP, -1), &refused, 1),
                DV_E_FORMATETC
            );

            // Advise sinks are not supported, honestly.
            let mut connection = 7u32;
            assert_eq!(
                ((*vt).d_advise)(
                    object,
                    &FormatEtc::hglobal(CF_HDROP, -1),
                    0,
                    ptr::null_mut(),
                    &mut connection
                ),
                OLE_E_ADVISENOTSUPPORTED
            );
            assert_eq!(connection, 0);

            assert_eq!(((*vt).base.release)(object), 0);
        }
    }

    #[test]
    fn enum_format_etc_walks_and_clones() {
        let object = create_data_object(sample_data());
        let vt = unsafe { vtbl::<IDataObjectVtbl>(object) };
        unsafe {
            let mut enumerator: *mut c_void = ptr::null_mut();
            assert_eq!(
                ((*vt).enum_format_etc)(object, DATADIR_GET, &mut enumerator),
                S_OK
            );
            let mut refused: *mut c_void = ptr::null_mut();
            assert_ne!(
                ((*vt).enum_format_etc)(object, DATADIR_SET, &mut refused),
                S_OK
            );
            let evt = vtbl::<IEnumFormatEtcVtbl>(enumerator);
            let mut one = [FormatEtc::hglobal(0, 0); 1];
            let mut fetched = 0u32;
            assert_eq!(
                ((*evt).next)(enumerator, 1, one.as_mut_ptr(), &mut fetched),
                S_OK
            );
            assert_eq!(fetched, 1);
            assert_eq!(one[0].cf_format, CF_HDROP);
            // Clone keeps position; original can skip/reset.
            let mut clone: *mut c_void = ptr::null_mut();
            assert_eq!(((*evt).clone)(enumerator, &mut clone), S_OK);
            let cvt = vtbl::<IEnumFormatEtcVtbl>(clone);
            assert_eq!(
                ((*cvt).next)(clone, 1, one.as_mut_ptr(), &mut fetched),
                S_OK
            );
            assert_eq!(one[0].cf_format, test_ids().file_group_descriptor_w);
            assert_eq!(((*evt).skip)(enumerator, 99), S_FALSE);
            assert_eq!(
                ((*evt).next)(enumerator, 1, one.as_mut_ptr(), &mut fetched),
                S_FALSE
            );
            assert_eq!(fetched, 0);
            assert_eq!(((*evt).reset)(enumerator), S_OK);
            assert_eq!(
                ((*evt).next)(enumerator, 1, one.as_mut_ptr(), ptr::null_mut()),
                S_OK
            );
            assert_eq!(one[0].cf_format, CF_HDROP);
            assert_eq!(((*cvt).base.release)(clone), 0);
            assert_eq!(((*evt).base.release)(enumerator), 0);
            assert_eq!(((*vt).base.release)(object), 0);
        }
    }

    #[test]
    fn drop_source_verdicts() {
        let source = create_drop_source();
        let vt = unsafe { vtbl::<IDropSourceVtbl>(source) };
        unsafe {
            assert_eq!(((*vt).query_continue_drag)(source, 0, MK_LBUTTON), S_OK);
            assert_eq!(((*vt).query_continue_drag)(source, 0, 0), DRAGDROP_S_DROP);
            assert_eq!(
                ((*vt).query_continue_drag)(source, 1, MK_LBUTTON),
                DRAGDROP_S_CANCEL
            );
            assert_eq!(
                ((*vt).give_feedback)(source, DROPEFFECT_COPY),
                DRAGDROP_S_USEDEFAULTCURSORS
            );
            assert_eq!(drop_source_last_effect(source), DROPEFFECT_COPY);
            assert_eq!(((*vt).base.add_ref)(source), 2);
            assert_eq!(((*vt).base.release)(source), 1);
            assert_eq!(((*vt).base.release)(source), 0);
        }
    }

    #[test]
    fn registered_ids_must_be_nonzero() {
        assert!(OleFormatIds::from_registered([1, 2, 3, 4, 0]).is_none());
        assert!(OleFormatIds::from_registered([1, 2, 3, 4, 5]).is_some());
        assert_eq!(OleFormatIds::NAMES.len(), 5);
    }

    #[test]
    fn hostile_hdrop_and_descriptor_names() {
        // Offset into header / odd offset / trailing junk rejected.
        let good = encode_cf_hdrop(&[wide_of("C:\\tmp\\a.txt")]);
        assert_eq!(decode_cf_hdrop(&good).unwrap().len(), 1);
        let mut bad = good.clone();
        bad[0..4].copy_from_slice(&4u32.to_le_bytes());
        assert!(decode_cf_hdrop(&bad).is_none());
        let mut bad = good.clone();
        bad.push(0xff);
        bad.push(0xff);
        assert!(decode_cf_hdrop(&bad).is_none());
        for len in 0..good.len() {
            let _ = decode_cf_hdrop(&good[..len]);
        }
        // Embedded NUL / empty entries are skipped on encode.
        let encoded =
            encode_cf_hdrop(&[vec![b'a' as u16, 0, b'b' as u16], vec![], wide_of("C:\\ok")]);
        assert_eq!(
            decode_cf_hdrop(&encoded).unwrap(),
            vec!["C:\\ok".to_string()]
        );
        // Descriptor names cannot traverse.
        assert_eq!(sanitize_descriptor_name(&wide_of("..")), vec![b'_' as u16]);
        assert_eq!(sanitize_descriptor_name(&wide_of(".. ")), vec![b'_' as u16]);
        assert_eq!(sanitize_descriptor_name(&wide_of("...")), vec![b'_' as u16]);
        assert_eq!(
            String::from_utf16_lossy(&sanitize_descriptor_name(&wide_of("../../etc/passwd"))),
            "....etcpasswd"
        );
        assert_eq!(sanitize_descriptor_name(&[]), vec![b'_' as u16]);
        // Duplicate format ids refused.
        assert!(OleFormatIds::from_registered([1, 1, 2, 3, 4]).is_none());
        assert!(OleFormatIds::from_registered([CF_HDROP, 2, 3, 4, 5]).is_none());
    }
}
