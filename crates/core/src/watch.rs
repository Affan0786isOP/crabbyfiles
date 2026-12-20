//! Filesystem watching, native per platform, direct OS FFI only
//! (no crates, no C dependencies beyond the OS libraries every
//! process already links):
//!
//! - Linux: inotify. Non-recursive per open folder; recursive
//!   index-root watching adds one watch per subdirectory
//!   (bounded, symlink-safe) and auto-watches subdirectories
//!   created or moved in later.
//! - Windows: `ReadDirectoryChangesW` with overlapped I/O, one
//!   handle per watched root, `bWatchSubtree` for recursive
//!   index roots. Rename old/new name records are cookie-paired
//!   for the coalescer; a zero-byte completion (kernel buffer
//!   overflow) escalates to [`WatchKind::Overflow`], never to
//!   silently dropped changes.
//! - macOS: FSEvents file-level streams, one stream per watched
//!   root, delivered on a dedicated CFRunLoop thread into a
//!   bounded queue the UI tick drains. FSEvents is inherently
//!   recursive; non-recursive folder watches filter to direct
//!   children. `MustScanSubDirs`/dropped-event flags escalate
//!   to [`WatchKind::Overflow`].
//! - Anything else: [`WatchError::Unsupported`], and
//!   `watch_session` falls back to bounded polling snapshots
//!   there (and whenever a native backend fails at runtime,
//!   e.g. inotify descriptor limits).
//!
//! Honest verification state: the Linux backend is exercised
//! end-to-end by tests on Linux. The Windows and macOS backends
//! are compile-checked for `x86_64-pc-windows-gnu` and
//! `aarch64-apple-darwin` and their record/flag decoding is
//! unit-tested on Linux (the parsers are platform-independent),
//! but they have not yet been verified on real Windows/macOS
//! hardware; [`WatchBackend::describe`] says so, and the
//! session layer degrades to polling on any runtime failure
//! instead of trusting a broken native stream.
//!
//! [`native_backend`] names the mechanism a build actually
//! uses; callers must not treat `Unsupported` as "no changes
//! ever".

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchKind {
    Created,
    Modified,
    Metadata,
    Deleted,
    MovedFrom,
    MovedTo,
    ClosedWrite,
    Opened,
    SelfDeleted,
    SelfMoved,
    Overflow,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchEvent {
    pub kind: WatchKind,
    /// Full path of the affected entry (watched root joined with
    /// the relative name the OS reported).
    pub path: PathBuf,
    pub is_dir: bool,
    /// Rename cookie pairing MovedFrom/MovedTo (0 when not a
    /// move, or when the platform cannot pair the halves:
    /// FSEvents renames arrive unpaired and degrade honestly to
    /// create/delete in the coalescer).
    pub cookie: u32,
}

impl From<&WatchEvent> for crate::watch_coalesce::RawEvent {
    fn from(ev: &WatchEvent) -> Self {
        use crate::watch_coalesce::RawKind as R;
        let kind = match ev.kind {
            WatchKind::Created => R::Created,
            WatchKind::Modified => R::Modified,
            WatchKind::Metadata => R::Metadata,
            WatchKind::Deleted => R::Deleted,
            WatchKind::MovedFrom => R::MovedFrom,
            WatchKind::MovedTo => R::MovedTo,
            WatchKind::ClosedWrite => R::ClosedWrite,
            WatchKind::Opened => R::Opened,
            WatchKind::SelfDeleted => R::SelfDeleted,
            WatchKind::SelfMoved => R::SelfMoved,
            WatchKind::Overflow => R::Overflow,
            WatchKind::Other => R::Other,
        };
        crate::watch_coalesce::RawEvent {
            kind,
            path: ev.path.clone(),
            is_dir: ev.is_dir,
            cookie: ev.cookie,
        }
    }
}

#[derive(Debug)]
pub enum WatchError {
    Unsupported,
    Io(std::io::Error),
}

impl fmt::Display for WatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WatchError::Unsupported => write!(
                f,
                "filesystem watching is not supported on this platform yet"
            ),
            WatchError::Io(e) => write!(f, "watch error: {e}"),
        }
    }
}
impl std::error::Error for WatchError {}
impl From<std::io::Error> for WatchError {
    fn from(e: std::io::Error) -> Self {
        WatchError::Io(e)
    }
}

pub type WatchResult<T> = Result<T, WatchError>;

/// Which change-notification mechanism this platform build can
/// actually use today. This is the honest gate the app surfaces
/// in its status/diagnostics instead of implying native watching
/// everywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchBackend {
    /// Linux inotify (implemented and test-verified on Linux).
    NativeInotify,
    /// Windows ReadDirectoryChangesW (implemented,
    /// compile-checked, not yet hardware-verified).
    NativeReadDirectoryChanges,
    /// macOS FSEvents (implemented, compile-checked, not yet
    /// hardware-verified).
    NativeFsEvents,
    /// No native backend for this platform; bounded polling
    /// snapshots are the supported path. `native_name` is the
    /// owed backend.
    PollingFallback { native_name: &'static str },
}

impl WatchBackend {
    pub fn is_native(self) -> bool {
        !matches!(self, WatchBackend::PollingFallback { .. })
    }

    /// Short honest label for status lines and diagnostics.
    pub fn label(self) -> &'static str {
        match self {
            WatchBackend::NativeInotify => "inotify",
            WatchBackend::NativeReadDirectoryChanges => "ReadDirectoryChangesW",
            WatchBackend::NativeFsEvents => "FSEvents",
            WatchBackend::PollingFallback { .. } => "polling",
        }
    }

    /// Why this backend, in one sentence, for diagnostics.
    pub fn describe(self) -> &'static str {
        match self {
            WatchBackend::NativeInotify => {
                "native inotify watching (per open folder; recursive for index roots)"
            }
            WatchBackend::NativeReadDirectoryChanges => {
                "native ReadDirectoryChangesW watching (implemented and compile-checked; \
                 not yet verified on real Windows hardware, polling fallback on failure)"
            }
            WatchBackend::NativeFsEvents => {
                "native FSEvents watching (implemented and compile-checked; \
                 not yet verified on real macOS hardware, polling fallback on failure)"
            }
            WatchBackend::PollingFallback { native_name } => match native_name {
                "ReadDirectoryChangesW" => {
                    "polling snapshots; native ReadDirectoryChangesW watching is not implemented yet"
                }
                "FSEvents" => {
                    "polling snapshots; native FSEvents watching is not implemented yet"
                }
                _ => "polling snapshots; no native watcher for this platform yet",
            },
        }
    }
}

/// The native-watch state of the platform this binary was built
/// for. Compile-time truth, not a runtime probe: even with a
/// native backend, [`Watcher::new`] and individual watches can
/// still fail at runtime (descriptor limits, missing folders),
/// and the session layer degrades honestly then.
pub fn native_backend() -> WatchBackend {
    #[cfg(target_os = "linux")]
    {
        WatchBackend::NativeInotify
    }
    #[cfg(target_os = "windows")]
    {
        WatchBackend::NativeReadDirectoryChanges
    }
    #[cfg(target_os = "macos")]
    {
        WatchBackend::NativeFsEvents
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        WatchBackend::PollingFallback {
            native_name: "native watcher",
        }
    }
}

/// Cap on subdirectories one recursive Linux watch will cover.
/// inotify has no subtree mode, so a recursive root costs one
/// descriptor per directory; past this cap the watch is partial
/// and [`RecursiveWatch::truncated`] says so, so the caller can
/// schedule periodic rescans instead of believing the tree is
/// fully covered. Windows/macOS recursive watches are a single
/// kernel handle/stream and do not hit this cap.
pub const MAX_RECURSIVE_WATCH_DIRS: usize = 16_384;

/// Outcome of [`Watcher::watch_recursive`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecursiveWatch {
    /// Opaque token for [`Watcher::unwatch`].
    pub token: u32,
    /// Directories covered. On Linux this is the number of
    /// inotify watches in the tree; on Windows/macOS it is 1
    /// (one recursive kernel handle/stream covers the subtree).
    pub dirs_watched: usize,
    /// True when coverage is partial (Linux directory cap hit):
    /// changes in unwatched subtrees will not be reported, so
    /// the caller must rescan periodically.
    pub truncated: bool,
    /// Subdirectories that could not be watched/read (Linux;
    /// permissions, vanished mid-walk). Their contents are not
    /// covered, like truncation but localized.
    pub skipped_dirs: usize,
}

// ---------------------------------------------------------------------
// Windows FILE_NOTIFY_INFORMATION decoding (platform-independent,
// unit-tested on Linux; only the overlapped I/O is Windows-only).
// ---------------------------------------------------------------------

/// FILE_ACTION_* values from WinNT.h.
#[allow(dead_code)] // cross-platform decoding, unit-tested on Linux
pub(crate) mod win_action {
    pub const ADDED: u32 = 1;
    pub const REMOVED: u32 = 2;
    pub const MODIFIED: u32 = 3;
    pub const RENAMED_OLD_NAME: u32 = 4;
    pub const RENAMED_NEW_NAME: u32 = 5;
}

/// Result of decoding one ReadDirectoryChangesW buffer.
#[derive(Debug, Default)]
#[allow(dead_code)] // cross-platform decoding, unit-tested on Linux
pub(crate) struct ParsedWindowsNotifications {
    pub events: Vec<WatchEvent>,
    /// A record was malformed (bad offsets/lengths, escaping
    /// name). Events before it are kept; the caller escalates
    /// the root to Overflow because the rest of the buffer
    /// cannot be trusted.
    pub malformed: bool,
}

/// Stateful decoder for `FILE_NOTIFY_INFORMATION` chains.
/// State is the rename pairing: an OLD_NAME record immediately
/// followed by a NEW_NAME record (possibly in the next buffer)
/// shares a synthesized cookie so the coalescer can pair them;
/// any other record in between breaks the pair and both halves
/// degrade honestly to delete/create.
#[derive(Debug)]
#[allow(dead_code)] // cross-platform decoding, unit-tested on Linux
pub(crate) struct WindowsNotifyParser {
    next_cookie: u32,
    pending_cookie: Option<u32>,
}

impl Default for WindowsNotifyParser {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(dead_code)] // Windows poll path + Linux unit tests
impl WindowsNotifyParser {
    pub fn new() -> Self {
        Self {
            next_cookie: 1,
            pending_cookie: None,
        }
    }

    fn alloc_cookie(&mut self) -> u32 {
        let cookie = self.next_cookie;
        self.next_cookie = self.next_cookie.wrapping_add(1);
        if self.next_cookie == 0 {
            self.next_cookie = 1; // 0 means unpaired
        }
        cookie
    }

    /// Decode `buf` (exactly the bytes the kernel reported) for
    /// watched `root`. `is_dir` is left false; the Windows poll
    /// path stats surviving paths to fill it in, because the
    /// notification record does not carry it.
    pub fn parse(&mut self, buf: &[u8], root: &Path) -> ParsedWindowsNotifications {
        let mut out = ParsedWindowsNotifications::default();
        let mut offset = 0usize;
        loop {
            // FILE_NOTIFY_INFORMATION header: NextEntryOffset,
            // Action, FileNameLength (bytes), then UTF-16 name.
            let Some(header) = buf.get(offset..offset + 12) else {
                if offset != 0 && offset < buf.len() {
                    out.malformed = true;
                }
                break;
            };
            let next = u32::from_le_bytes(header[0..4].try_into().unwrap()) as usize;
            let action = u32::from_le_bytes(header[4..8].try_into().unwrap());
            let name_len = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
            let Some(name_bytes) = buf.get(offset + 12..offset + 12 + name_len) else {
                out.malformed = true;
                break;
            };
            if next != 0 && next < 12 + name_len {
                out.malformed = true;
                break;
            }
            let units: Vec<u16> = name_bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let name = String::from_utf16_lossy(&units);
            // Recursive notifications carry backslash-separated
            // relative paths. Join component-wise so decoding is
            // identical on every platform, and refuse names that
            // would escape the watched root.
            let mut path = root.to_path_buf();
            let mut escapes = false;
            for component in name.split('\\') {
                match component {
                    "" | "." => {}
                    ".." => escapes = true,
                    part => path.push(part),
                }
            }
            if escapes || path == root {
                out.malformed = true;
            } else {
                let (kind, cookie) = match action {
                    win_action::ADDED => {
                        self.pending_cookie = None;
                        (WatchKind::Created, 0)
                    }
                    win_action::REMOVED => {
                        self.pending_cookie = None;
                        (WatchKind::Deleted, 0)
                    }
                    win_action::MODIFIED => {
                        self.pending_cookie = None;
                        (WatchKind::Modified, 0)
                    }
                    win_action::RENAMED_OLD_NAME => {
                        let cookie = self.alloc_cookie();
                        self.pending_cookie = Some(cookie);
                        (WatchKind::MovedFrom, cookie)
                    }
                    win_action::RENAMED_NEW_NAME => {
                        (WatchKind::MovedTo, self.pending_cookie.take().unwrap_or(0))
                    }
                    _ => {
                        self.pending_cookie = None;
                        (WatchKind::Other, 0)
                    }
                };
                out.events.push(WatchEvent {
                    kind,
                    path,
                    is_dir: false,
                    cookie,
                });
            }
            if next == 0 {
                break;
            }
            offset += next;
            if offset >= buf.len() {
                out.malformed = true;
                break;
            }
        }
        out
    }
}

// ---------------------------------------------------------------------
// macOS FSEvents flag decoding (platform-independent, unit-tested
// on Linux; only the stream/runloop FFI is macOS-only).
// ---------------------------------------------------------------------

/// FSEventStreamEventFlags values from FSEvents.h.
#[allow(dead_code)] // cross-platform decoding, unit-tested on Linux
pub(crate) mod fs_flag {
    pub const MUST_SCAN_SUBDIRS: u32 = 0x0000_0001;
    pub const USER_DROPPED: u32 = 0x0000_0002;
    pub const KERNEL_DROPPED: u32 = 0x0000_0004;
    pub const EVENT_IDS_WRAPPED: u32 = 0x0000_0008;
    pub const HISTORY_DONE: u32 = 0x0000_0010;
    pub const ROOT_CHANGED: u32 = 0x0000_0020;
    pub const MOUNT: u32 = 0x0000_0040;
    pub const UNMOUNT: u32 = 0x0000_0080;
    pub const ITEM_CREATED: u32 = 0x0000_0100;
    pub const ITEM_REMOVED: u32 = 0x0000_0200;
    pub const ITEM_INODE_META_MOD: u32 = 0x0000_0400;
    pub const ITEM_RENAMED: u32 = 0x0000_0800;
    pub const ITEM_MODIFIED: u32 = 0x0000_1000;
    pub const ITEM_FINDER_INFO_MOD: u32 = 0x0000_2000;
    pub const ITEM_CHANGE_OWNER: u32 = 0x0000_4000;
    pub const ITEM_XATTR_MOD: u32 = 0x0000_8000;
    pub const ITEM_IS_FILE: u32 = 0x0001_0000;
    pub const ITEM_IS_DIR: u32 = 0x0002_0000;
    pub const ITEM_IS_SYMLINK: u32 = 0x0004_0000;
    pub const ITEM_CLONED: u32 = 0x0040_0000;
}

/// Map one FSEvents flag word to a [`WatchKind`], or `None` for
/// bookkeeping events (HistoryDone, id wrap) that carry no
/// change. `exists` is whether the path existed when the
/// callback statted it; FSEvents rename flags do not say which
/// direction, so existence decides MovedTo vs MovedFrom (both
/// unpaired, cookie 0). Combined flags are resolved toward the
/// strongest honest statement: dropped/must-scan beats detail,
/// create+remove in one coalesced event is a replacement
/// (Modified) when the path is still there.
#[allow(dead_code)] // cross-platform decoding, unit-tested on Linux
pub(crate) fn fsevents_kind(flags: u32, exists: Option<bool>) -> Option<WatchKind> {
    use fs_flag::*;
    if flags & (MUST_SCAN_SUBDIRS | USER_DROPPED | KERNEL_DROPPED) != 0 {
        return Some(WatchKind::Overflow);
    }
    if flags & ROOT_CHANGED != 0 {
        // The watched root itself moved/was replaced: the
        // session drops the watch and retries, the coalescer
        // rescans. Same contract as inotify MOVE_SELF.
        return Some(WatchKind::SelfMoved);
    }
    if flags & (MOUNT | UNMOUNT) != 0 {
        // A volume appeared/vanished at this path; contents
        // changed wholesale, detail would be a lie.
        return Some(WatchKind::Overflow);
    }
    let created = flags & (ITEM_CREATED | ITEM_CLONED) != 0;
    let removed = flags & ITEM_REMOVED != 0;
    if created && removed {
        return Some(if exists == Some(true) {
            WatchKind::Modified
        } else {
            WatchKind::Deleted
        });
    }
    if removed {
        return Some(WatchKind::Deleted);
    }
    if flags & ITEM_RENAMED != 0 {
        return Some(match exists {
            Some(true) => WatchKind::MovedTo,
            Some(false) => WatchKind::MovedFrom,
            // Direction unknown: metadata is the weakest true
            // statement (something about the name changed).
            None => WatchKind::Metadata,
        });
    }
    if created {
        return Some(WatchKind::Created);
    }
    if flags & ITEM_MODIFIED != 0 {
        return Some(WatchKind::Modified);
    }
    if flags & (ITEM_INODE_META_MOD | ITEM_FINDER_INFO_MOD | ITEM_CHANGE_OWNER | ITEM_XATTR_MOD)
        != 0
    {
        return Some(WatchKind::Metadata);
    }
    None
}

/// Directory-ness from FSEvents flags; `None` when the flags do
/// not say (caller stats if it cares).
#[allow(dead_code)] // cross-platform decoding, unit-tested on Linux
pub(crate) fn fsevents_is_dir(flags: u32) -> Option<bool> {
    if flags & fs_flag::ITEM_IS_DIR != 0 {
        Some(true)
    } else if flags & (fs_flag::ITEM_IS_FILE | fs_flag::ITEM_IS_SYMLINK) != 0 {
        Some(false)
    } else {
        None
    }
}

// inotify mask bits (linux/inotify.h)
#[cfg(target_os = "linux")]
mod mask {
    pub const ACCESS: u32 = 0x0000_0001;
    pub const MODIFY: u32 = 0x0000_0002;
    pub const ATTRIB: u32 = 0x0000_0004;
    pub const CLOSE_WRITE: u32 = 0x0000_0008;
    pub const OPEN: u32 = 0x0000_0020;
    pub const MOVED_FROM: u32 = 0x0000_0040;
    pub const MOVED_TO: u32 = 0x0000_0080;
    pub const CREATE: u32 = 0x0000_0100;
    pub const DELETE: u32 = 0x0000_0200;
    pub const DELETE_SELF: u32 = 0x0000_0400;
    pub const MOVE_SELF: u32 = 0x0000_0800;
    pub const Q_OVERFLOW: u32 = 0x0000_4000;
    pub const IGNORED: u32 = 0x0000_8000;
    pub const ISDIR: u32 = 0x4000_0000;
    // ACCESS is deliberately not requested: reading a directory
    // (the recursive walk itself, every listing load) would
    // generate an event per read, pure noise for refresh
    // purposes. The bit is still recognized when decoding.
    pub const ALL: u32 = MODIFY
        | ATTRIB
        | CLOSE_WRITE
        | OPEN
        | MOVED_FROM
        | MOVED_TO
        | CREATE
        | DELETE
        | DELETE_SELF
        | MOVE_SELF;
}

#[cfg(target_os = "linux")]
fn kind_from_mask(m: u32) -> WatchKind {
    use mask::*;
    if m & Q_OVERFLOW != 0 {
        WatchKind::Overflow
    } else if m & CREATE != 0 {
        WatchKind::Created
    } else if m & DELETE != 0 {
        WatchKind::Deleted
    } else if m & MOVED_FROM != 0 {
        WatchKind::MovedFrom
    } else if m & MOVED_TO != 0 {
        WatchKind::MovedTo
    } else if m & MODIFY != 0 {
        WatchKind::Modified
    } else if m & CLOSE_WRITE != 0 {
        WatchKind::ClosedWrite
    } else if m & ATTRIB != 0 {
        WatchKind::Metadata
    } else if m & DELETE_SELF != 0 {
        WatchKind::SelfDeleted
    } else if m & MOVE_SELF != 0 {
        WatchKind::SelfMoved
    } else if m & OPEN != 0 {
        WatchKind::Opened
    } else {
        WatchKind::Other
    }
}

/// One watched directory on Linux. A directory can be covered
/// by several owners at once (an open folder inside a recursive
/// index root is the common case) and inotify returns the same
/// descriptor for the same path, so ownership is refcounted
/// here instead of pretending each token owns a descriptor.
#[cfg(target_os = "linux")]
#[derive(Debug)]
struct LinuxEntry {
    path: PathBuf,
    /// Non-recursive watch tokens covering exactly this dir.
    plain_refs: usize,
    /// Recursive roots whose tree includes this dir.
    recursive_roots: BTreeSet<PathBuf>,
}

#[cfg(target_os = "linux")]
impl LinuxEntry {
    fn is_covered(&self) -> bool {
        self.plain_refs > 0 || !self.recursive_roots.is_empty()
    }
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone)]
enum LinuxToken {
    Plain { wd: i32, path: PathBuf },
    Recursive { root: PathBuf },
}

/// Cookie sentinel marking an IN_IGNORED bookkeeping record in
/// [`parse_events`] output. Internal only: such records are
/// consumed by `linux_poll` and never returned from
/// [`Watcher::poll`].
#[cfg(target_os = "linux")]
const IGNORED_COOKIE: u32 = u32::MAX;

/// Parse a raw inotify read buffer into (descriptor, event)
/// pairs. Pure; unit-tested. Queue-overflow records carry
/// descriptor -1 and no path; the caller expands them to every
/// watched root. ACCESS records are dropped: they are read
/// noise (the recursive walk and listing loads generate them),
/// and mapping them to `Other` once made the poll loop mistake
/// them for IN_IGNORED and tear down live watches.
#[cfg(target_os = "linux")]
fn parse_events(buf: &[u8], entries: &HashMap<i32, LinuxEntry>) -> Vec<(i32, WatchEvent)> {
    let mut events = Vec::new();
    let mut pos = 0usize;
    while pos + 16 <= buf.len() {
        let wd = i32::from_ne_bytes(buf[pos..pos + 4].try_into().unwrap());
        let m = u32::from_ne_bytes(buf[pos + 4..pos + 8].try_into().unwrap());
        let cookie = u32::from_ne_bytes(buf[pos + 8..pos + 12].try_into().unwrap());
        let len = u32::from_ne_bytes(buf[pos + 12..pos + 16].try_into().unwrap()) as usize;
        let name_bytes = buf.get(pos + 16..pos + 16 + len).unwrap_or(&[]);
        let name_end = name_bytes
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(name_bytes.len());
        let name = String::from_utf8_lossy(&name_bytes[..name_end]).into_owned();
        if m & mask::IGNORED != 0 {
            // Kernel removed the watch (dir deleted/unmounted).
            // Bookkeeping only; the DELETE_SELF / parent DELETE
            // records already told the story.
            events.push((
                wd,
                WatchEvent {
                    kind: WatchKind::Other,
                    path: entries.get(&wd).map(|e| e.path.clone()).unwrap_or_default(),
                    is_dir: true,
                    cookie: IGNORED_COOKIE,
                },
            ));
        } else if m & mask::ACCESS != 0 && kind_from_mask(m) == WatchKind::Other {
            // Read noise; not requested in the mask, dropped if
            // a kernel/filesystem reports it anyway.
        } else if let Some(entry) = entries.get(&wd) {
            let path = if name.is_empty() {
                entry.path.clone()
            } else {
                entry.path.join(&name)
            };
            events.push((
                wd,
                WatchEvent {
                    kind: kind_from_mask(m),
                    path,
                    is_dir: m & mask::ISDIR != 0,
                    cookie,
                },
            ));
        } else if m & mask::Q_OVERFLOW != 0 {
            events.push((
                wd,
                WatchEvent {
                    kind: WatchKind::Overflow,
                    path: PathBuf::new(),
                    is_dir: true,
                    cookie: 0,
                },
            ));
        }
        pos += 16 + len;
    }
    events
}

#[cfg(target_os = "linux")]
mod ffi {
    use std::os::raw::{c_char, c_int, c_void};
    extern "C" {
        pub fn inotify_init1(flags: c_int) -> c_int;
        pub fn inotify_add_watch(fd: c_int, pathname: *const c_char, mask: u32) -> c_int;
        pub fn inotify_rm_watch(fd: c_int, wd: c_int) -> c_int;
        pub fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
        pub fn close(fd: c_int) -> c_int;
        pub fn poll(fds: *mut PollFd, nfds: u64, timeout: c_int) -> c_int;
    }
    #[repr(C)]
    pub struct PollFd {
        pub fd: c_int,
        pub events: i16,
        pub revents: i16,
    }
    pub const IN_NONBLOCK: c_int = 0o4000;
    pub const IN_CLOEXEC: c_int = 0o2000000;
    pub const POLLIN: i16 = 0x1;
}

// ---------------------------------------------------------------------
// Windows overlapped ReadDirectoryChangesW state.
// ---------------------------------------------------------------------

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::path::PathBuf;

    /// OVERLAPPED (WinBase.h). The offset union is unused for
    /// directory notifications; zeroed, with `h_event` set.
    #[repr(C)]
    #[derive(Default)]
    pub struct Overlapped {
        pub internal: usize,
        pub internal_high: usize,
        pub offset: u32,
        pub offset_high: u32,
        pub h_event: *mut c_void,
    }

    /// One watched root: directory handle + event + the buffer
    /// and OVERLAPPED the kernel writes into asynchronously.
    /// Buffer/overlapped are boxed so their addresses stay put
    /// when the watch moves inside the map.
    pub struct WinWatch {
        pub root: PathBuf,
        pub recursive: bool,
        pub handle: *mut c_void,
        pub event: *mut c_void,
        pub buffer: Box<[u8]>,
        pub overlapped: Box<Overlapped>,
        /// A ReadDirectoryChangesW is outstanding.
        pub pending: bool,
    }

    pub const FILE_LIST_DIRECTORY: u32 = 0x0000_0001;
    pub const FILE_SHARE_ALL: u32 = 0x1 | 0x2 | 0x4; // READ|WRITE|DELETE
    pub const OPEN_EXISTING: u32 = 3;
    pub const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    pub const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    /// FILE_NOTIFY_CHANGE_* filter: names, attributes, size,
    /// last-write, creation, security. Last-access is excluded
    /// (noise, and merely listing a folder would generate it).
    pub const NOTIFY_FILTER: u32 = 0x0000_0001 // FILE_NAME
        | 0x0000_0002 // DIR_NAME
        | 0x0000_0004 // ATTRIBUTES
        | 0x0000_0008 // SIZE
        | 0x0000_0010 // LAST_WRITE
        | 0x0000_0040 // CREATION
        | 0x0000_0100; // SECURITY
    pub const ERROR_IO_PENDING: u32 = 997;
    pub const ERROR_IO_INCOMPLETE: u32 = 996;
    pub const WAIT_TIMEOUT: u32 = 0x0000_0102;
    pub const WAIT_FAILED: u32 = 0xFFFF_FFFF;
    /// Notification buffer. 64 KiB is the largest size that is
    /// safe on every filesystem (network redirectors cap there);
    /// overflow still escalates honestly via zero-byte
    /// completions.
    pub const BUFFER_BYTES: usize = 64 * 1024;

    #[link(name = "kernel32")]
    extern "system" {
        pub fn CreateFileW(
            file_name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security_attributes: *mut c_void,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template_file: *mut c_void,
        ) -> *mut c_void;
        pub fn CreateEventW(
            event_attributes: *mut c_void,
            manual_reset: i32,
            initial_state: i32,
            name: *const u16,
        ) -> *mut c_void;
        pub fn ResetEvent(event: *mut c_void) -> i32;
        pub fn ReadDirectoryChangesW(
            directory: *mut c_void,
            buffer: *mut c_void,
            buffer_length: u32,
            watch_subtree: i32,
            notify_filter: u32,
            bytes_returned: *mut u32,
            overlapped: *mut Overlapped,
            completion_routine: *mut c_void,
        ) -> i32;
        pub fn GetOverlappedResult(
            file: *mut c_void,
            overlapped: *mut Overlapped,
            bytes_transferred: *mut u32,
            wait: i32,
        ) -> i32;
        pub fn CancelIoEx(file: *mut c_void, overlapped: *mut Overlapped) -> i32;
        pub fn WaitForMultipleObjects(
            count: u32,
            handles: *const *mut c_void,
            wait_all: i32,
            milliseconds: u32,
        ) -> u32;
        pub fn CloseHandle(object: *mut c_void) -> i32;
        pub fn GetLastError() -> u32;
    }
}

// ---------------------------------------------------------------------
// macOS FSEvents stream state.
// ---------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod mac {
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::sync::{Arc, Condvar, Mutex};

    use super::WatchEvent;

    /// Bounded event queue between the FSEvents callback thread
    /// and the UI tick. Overflow drops detail and flags it; the
    /// drain escalates every watched root to a rescan.
    pub const MAX_QUEUED_EVENTS: usize = 100_000;

    #[derive(Default)]
    pub struct QueueInner {
        pub events: VecDeque<WatchEvent>,
        pub overflowed: bool,
    }

    pub struct EventQueue {
        pub inner: Mutex<QueueInner>,
        pub ready: Condvar,
    }

    impl EventQueue {
        pub fn new() -> Self {
            Self {
                inner: Mutex::new(QueueInner::default()),
                ready: Condvar::new(),
            }
        }
        pub fn push(&self, event: WatchEvent) {
            if let Ok(mut inner) = self.inner.lock() {
                if inner.events.len() >= MAX_QUEUED_EVENTS {
                    inner.overflowed = true;
                } else {
                    inner.events.push_back(event);
                }
                self.ready.notify_all();
            }
        }
    }

    /// Per-stream callback context. Held by Arc on both sides:
    /// the FSEventStreamContext retain/release callbacks below
    /// keep it alive exactly as long as the stream can call
    /// back, so unwatch can never free it under an in-flight
    /// callback.
    pub struct StreamContext {
        pub root: PathBuf,
        pub recursive: bool,
        pub queue: Arc<EventQueue>,
    }

    // `context` is held to keep the callback context alive;
    // `recursive` mirrors the stream's filter for diagnostics.
    #[allow(dead_code)]
    pub struct MacWatch {
        pub root: PathBuf,
        pub recursive: bool,
        pub stream: *mut c_void,
        pub context: Arc<StreamContext>,
    }

    #[repr(C)]
    pub struct FSEventStreamContext {
        pub version: isize,
        pub info: *mut c_void,
        pub retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
        pub release: Option<extern "C" fn(*const c_void)>,
        pub copy_description: Option<extern "C" fn(*const c_void) -> *const c_void>,
    }

    pub type FSEventStreamCallback = extern "C" fn(
        stream: *mut c_void,
        info: *mut c_void,
        num_events: usize,
        event_paths: *mut c_void,
        event_flags: *const u32,
        event_ids: *const u64,
    );

    // FSEventStreamCreateFlags.
    pub const CREATE_USE_CF_TYPES: u32 = 0x0000_0001;
    pub const CREATE_WATCH_ROOT: u32 = 0x0000_0002;
    pub const CREATE_NO_DEFER: u32 = 0x0000_0020;
    pub const CREATE_FILE_EVENTS: u32 = 0x0000_0010;
    /// kFSEventStreamEventIdSinceNow.
    pub const EVENT_ID_SINCE_NOW: u64 = u64::MAX;
    /// Callback coalescing latency; the session coalescer adds
    /// its own debounce on top.
    pub const LATENCY_SECS: f64 = 0.1;
    pub const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        pub static kCFRunLoopDefaultMode: *const c_void;
        pub fn CFRetain(cf: *const c_void) -> *const c_void;
        pub fn CFRelease(cf: *const c_void);
        pub fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const std::os::raw::c_char,
            encoding: u32,
        ) -> *const c_void;
        pub fn CFArrayCreate(
            alloc: *const c_void,
            values: *const *const c_void,
            num_values: isize,
            callbacks: *const c_void,
        ) -> *const c_void;
        pub fn CFArrayGetCount(array: *const c_void) -> isize;
        pub fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
        pub fn CFStringGetLength(string: *const c_void) -> isize;
        pub fn CFStringGetCharacters(string: *const c_void, range: CFRange, buffer: *mut u16);
        pub fn CFRunLoopGetCurrent() -> *mut c_void;
        pub fn CFRunLoopRun();
        pub fn CFRunLoopStop(run_loop: *mut c_void);
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct CFRange {
        pub location: isize,
        pub length: isize,
    }

    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        pub fn FSEventStreamCreate(
            allocator: *const c_void,
            callback: FSEventStreamCallback,
            context: *mut FSEventStreamContext,
            paths_to_watch: *const c_void,
            since_when: u64,
            latency: f64,
            flags: u32,
        ) -> *mut c_void;
        pub fn FSEventStreamScheduleWithRunLoop(
            stream: *mut c_void,
            run_loop: *mut c_void,
            run_loop_mode: *const c_void,
        );
        pub fn FSEventStreamStart(stream: *mut c_void) -> u8;
        pub fn FSEventStreamStop(stream: *mut c_void);
        pub fn FSEventStreamInvalidate(stream: *mut c_void);
        pub fn FSEventStreamRelease(stream: *mut c_void);
    }
}

/// A filesystem watcher. Add directories with [`Watcher::watch`]
/// (non-recursive, for open folders) or
/// [`Watcher::watch_recursive`] (index roots), then
/// [`Watcher::poll`] for events. Tokens are opaque; the same
/// directory may be watched by several tokens at once.
///
/// The watcher is deliberately not `Send`: native handles,
/// overlapped buffers, and the FSEvents runloop are owned by
/// the thread that created them (the UI thread in the app).
/// Background snapshot collection lives in `watch_snapshot` and
/// never touches the watcher.
pub struct Watcher {
    next_token: u32,
    #[cfg(target_os = "linux")]
    fd: i32,
    #[cfg(target_os = "linux")]
    entries: HashMap<i32, LinuxEntry>,
    #[cfg(target_os = "linux")]
    tokens: HashMap<u32, LinuxToken>,
    #[cfg(windows)]
    win_watches: HashMap<u32, win::WinWatch>,
    #[cfg(windows)]
    win_parser: WindowsNotifyParser,
    #[cfg(target_os = "macos")]
    mac_watches: HashMap<u32, mac::MacWatch>,
    #[cfg(target_os = "macos")]
    mac_queue: std::sync::Arc<mac::EventQueue>,
    #[cfg(target_os = "macos")]
    mac_runloop: Option<*mut std::ffi::c_void>,
    #[cfg(target_os = "macos")]
    mac_thread: Option<std::thread::JoinHandle<()>>,
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    _private: (),
    _not_send: std::marker::PhantomData<std::rc::Rc<()>>,
}

impl Watcher {
    pub fn new() -> WatchResult<Self> {
        #[cfg(target_os = "linux")]
        {
            let fd = unsafe { ffi::inotify_init1(ffi::IN_NONBLOCK | ffi::IN_CLOEXEC) };
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(Self {
                next_token: 1,
                fd,
                entries: HashMap::new(),
                tokens: HashMap::new(),
                _not_send: std::marker::PhantomData,
            })
        }
        #[cfg(windows)]
        {
            Ok(Self {
                next_token: 1,
                win_watches: HashMap::new(),
                win_parser: WindowsNotifyParser::new(),
                _not_send: std::marker::PhantomData,
            })
        }
        #[cfg(target_os = "macos")]
        {
            Ok(Self {
                next_token: 1,
                mac_watches: HashMap::new(),
                mac_queue: std::sync::Arc::new(mac::EventQueue::new()),
                mac_runloop: None,
                mac_thread: None,
                _not_send: std::marker::PhantomData,
            })
        }
        #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
        {
            Err(WatchError::Unsupported)
        }
    }

    fn alloc_token(&mut self) -> u32 {
        let token = self.next_token;
        self.next_token = self.next_token.wrapping_add(1);
        if self.next_token == 0 {
            self.next_token = 1;
        }
        token
    }

    /// Number of live watch tokens (plain + recursive).
    pub fn watch_count(&self) -> usize {
        #[cfg(target_os = "linux")]
        {
            self.tokens.len()
        }
        #[cfg(windows)]
        {
            self.win_watches.len()
        }
        #[cfg(target_os = "macos")]
        {
            self.mac_watches.len()
        }
        #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
        {
            0
        }
    }

    /// Roots currently watched (plain folders and recursive
    /// roots, deduplicated, sorted) for diagnostics.
    pub fn watched_roots(&self) -> Vec<PathBuf> {
        let mut roots = BTreeSet::new();
        #[cfg(target_os = "linux")]
        for token in self.tokens.values() {
            match token {
                LinuxToken::Plain { path, .. } => {
                    roots.insert(path.clone());
                }
                LinuxToken::Recursive { root } => {
                    roots.insert(root.clone());
                }
            }
        }
        #[cfg(windows)]
        for watch in self.win_watches.values() {
            roots.insert(watch.root.clone());
        }
        #[cfg(target_os = "macos")]
        for watch in self.mac_watches.values() {
            roots.insert(watch.root.clone());
        }
        roots.into_iter().collect()
    }

    /// Watch a directory (non-recursive: direct children only,
    /// matching what a listing shows). Returns an opaque token.
    pub fn watch(&mut self, dir: impl Into<PathBuf>) -> WatchResult<u32> {
        let dir = dir.into();
        #[cfg(target_os = "linux")]
        {
            let wd = self.linux_add_watch(&dir)?;
            self.entries
                .entry(wd)
                .or_insert_with(|| LinuxEntry {
                    path: dir.clone(),
                    plain_refs: 0,
                    recursive_roots: BTreeSet::new(),
                })
                .plain_refs += 1;
            let token = self.alloc_token();
            self.tokens
                .insert(token, LinuxToken::Plain { wd, path: dir });
            Ok(token)
        }
        #[cfg(windows)]
        {
            let watch = self.win_open_watch(dir, false)?;
            let token = self.alloc_token();
            self.win_watches.insert(token, watch);
            Ok(token)
        }
        #[cfg(target_os = "macos")]
        {
            let watch = self.mac_open_watch(dir, false)?;
            let token = self.alloc_token();
            self.mac_watches.insert(token, watch);
            Ok(token)
        }
        #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
        {
            let _ = dir;
            Err(WatchError::Unsupported)
        }
    }

    /// Watch a directory tree recursively (index roots).
    /// Subdirectories created or moved in later are picked up:
    /// natively on Windows/macOS, by auto-adding inotify watches
    /// on Linux. Symlinked directories are never followed on
    /// Linux; on Windows/macOS the kernel reports through them
    /// only as the OS itself resolves the root path.
    pub fn watch_recursive(&mut self, dir: impl Into<PathBuf>) -> WatchResult<RecursiveWatch> {
        let dir = dir.into();
        #[cfg(target_os = "linux")]
        {
            // Root first: if the root itself cannot be watched
            // the whole request fails and no partial state is
            // left behind for the caller to clean up.
            let root_wd = self.linux_add_watch(&dir)?;
            self.entries
                .entry(root_wd)
                .or_insert_with(|| LinuxEntry {
                    path: dir.clone(),
                    plain_refs: 0,
                    recursive_roots: BTreeSet::new(),
                })
                .recursive_roots
                .insert(dir.clone());
            let mut report = RecursiveWatch {
                token: 0,
                dirs_watched: 1,
                truncated: false,
                skipped_dirs: 0,
            };
            self.linux_watch_subtree(&dir, &dir, &mut report);
            report.dirs_watched = self
                .entries
                .values()
                .filter(|e| e.recursive_roots.contains(&dir))
                .count();
            let token = self.alloc_token();
            report.token = token;
            self.tokens
                .insert(token, LinuxToken::Recursive { root: dir });
            Ok(report)
        }
        #[cfg(windows)]
        {
            let watch = self.win_open_watch(dir, true)?;
            let token = self.alloc_token();
            self.win_watches.insert(token, watch);
            Ok(RecursiveWatch {
                token,
                dirs_watched: 1,
                truncated: false,
                skipped_dirs: 0,
            })
        }
        #[cfg(target_os = "macos")]
        {
            let watch = self.mac_open_watch(dir, true)?;
            let token = self.alloc_token();
            self.mac_watches.insert(token, watch);
            Ok(RecursiveWatch {
                token,
                dirs_watched: 1,
                truncated: false,
                skipped_dirs: 0,
            })
        }
        #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
        {
            let _ = dir;
            Err(WatchError::Unsupported)
        }
    }

    /// Stop watching one token. Unknown tokens are a no-op, so
    /// cleanup after a self-delete race cannot fail.
    pub fn unwatch(&mut self, token: u32) {
        #[cfg(target_os = "linux")]
        {
            match self.tokens.remove(&token) {
                Some(LinuxToken::Plain { wd, .. }) => {
                    if let Some(entry) = self.entries.get_mut(&wd) {
                        entry.plain_refs = entry.plain_refs.saturating_sub(1);
                        if !entry.is_covered() {
                            self.entries.remove(&wd);
                            unsafe { ffi::inotify_rm_watch(self.fd, wd) };
                        }
                    }
                }
                Some(LinuxToken::Recursive { root }) => {
                    let mut dead = Vec::new();
                    for (wd, entry) in self.entries.iter_mut() {
                        entry.recursive_roots.remove(&root);
                        if !entry.is_covered() {
                            dead.push(*wd);
                        }
                    }
                    for wd in dead {
                        self.entries.remove(&wd);
                        unsafe { ffi::inotify_rm_watch(self.fd, wd) };
                    }
                }
                None => {}
            }
        }
        #[cfg(windows)]
        {
            if let Some(watch) = self.win_watches.remove(&token) {
                self.win_close_watch(watch);
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Some(watch) = self.mac_watches.remove(&token) {
                self.mac_close_watch(watch);
            }
        }
        #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
        {
            let _ = token;
        }
    }

    /// Wait up to `timeout` for events; returns whatever arrived
    /// (maybe empty). The session calls this with a zero timeout
    /// on the UI tick; a non-zero timeout blocks the caller.
    pub fn poll(&mut self, timeout: Duration) -> WatchResult<Vec<WatchEvent>> {
        #[cfg(target_os = "linux")]
        {
            self.linux_poll(timeout)
        }
        #[cfg(windows)]
        {
            self.win_poll(timeout)
        }
        #[cfg(target_os = "macos")]
        {
            Ok(self.mac_poll(timeout))
        }
        #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
        {
            let _ = timeout;
            Err(WatchError::Unsupported)
        }
    }

    // -- Linux ---------------------------------------------------

    #[cfg(target_os = "linux")]
    fn linux_add_watch(&self, dir: &Path) -> WatchResult<i32> {
        use std::os::unix::ffi::OsStrExt;
        let mut c_path = dir.as_os_str().as_bytes().to_vec();
        c_path.push(0);
        let wd = unsafe {
            ffi::inotify_add_watch(
                self.fd,
                c_path.as_ptr() as *const std::os::raw::c_char,
                mask::ALL,
            )
        };
        if wd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(wd)
    }

    /// Add inotify watches for every real subdirectory under
    /// `start` (already watched) on behalf of recursive `root`,
    /// bounded by [`MAX_RECURSIVE_WATCH_DIRS`] total coverage
    /// for that root. Deterministic order; symlinks recorded by
    /// the parent watch but never descended into.
    #[cfg(target_os = "linux")]
    fn linux_watch_subtree(&mut self, root: &Path, start: &Path, report: &mut RecursiveWatch) {
        // Coverage counted once, then tracked incrementally:
        // recounting per subdirectory is O(dirs^2) on a big tree.
        let mut covered = self
            .entries
            .values()
            .filter(|e| e.recursive_roots.contains(root))
            .count();
        let mut stack: Vec<PathBuf> = vec![start.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let read = match std::fs::read_dir(&dir) {
                Ok(read) => read,
                Err(_) => {
                    if dir != root {
                        report.skipped_dirs += 1;
                    }
                    continue;
                }
            };
            let mut subdirs: Vec<PathBuf> = Vec::new();
            for item in read.flatten() {
                let path = item.path();
                let is_real_dir = std::fs::symlink_metadata(&path)
                    .map(|m| m.is_dir())
                    .unwrap_or(false);
                if is_real_dir {
                    subdirs.push(path);
                }
            }
            subdirs.sort();
            for sub in subdirs {
                if covered >= MAX_RECURSIVE_WATCH_DIRS {
                    report.truncated = true;
                    return;
                }
                match self.linux_add_watch(&sub) {
                    Ok(wd) => {
                        let entry = self.entries.entry(wd).or_insert_with(|| LinuxEntry {
                            path: sub.clone(),
                            plain_refs: 0,
                            recursive_roots: BTreeSet::new(),
                        });
                        if entry.recursive_roots.insert(root.to_path_buf()) {
                            covered += 1;
                        }
                        stack.push(sub);
                    }
                    Err(_) => {
                        report.skipped_dirs += 1;
                    }
                }
            }
        }
    }

    /// Drop recursive membership for `root` at/under `path`
    /// (a directory was deleted or moved out of the tree; its
    /// inotify watch would otherwise follow the inode and
    /// report events under a stale path).
    #[cfg(target_os = "linux")]
    fn linux_drop_subtree(&mut self, root: &Path, path: &Path) {
        let mut dead = Vec::new();
        for (wd, entry) in self.entries.iter_mut() {
            if entry.path.starts_with(path) {
                entry.recursive_roots.remove(root);
                if !entry.is_covered() {
                    dead.push(*wd);
                }
            }
        }
        for wd in dead {
            self.entries.remove(&wd);
            unsafe { ffi::inotify_rm_watch(self.fd, wd) };
        }
    }

    #[cfg(target_os = "linux")]
    fn linux_poll(&mut self, timeout: Duration) -> WatchResult<Vec<WatchEvent>> {
        let mut pfd = ffi::PollFd {
            fd: self.fd,
            events: ffi::POLLIN,
            revents: 0,
        };
        let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        let ready = unsafe { ffi::poll(&mut pfd, 1, ms) };
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                return Ok(Vec::new());
            }
            return Err(err.into());
        }
        if ready == 0 || pfd.revents & ffi::POLLIN == 0 {
            return Ok(Vec::new());
        }
        let mut raw: Vec<(i32, WatchEvent)> = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = unsafe {
                ffi::read(
                    self.fd,
                    buf.as_mut_ptr() as *mut std::ffi::c_void,
                    buf.len(),
                )
            };
            if n < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::WouldBlock {
                    break;
                }
                return Err(err.into());
            }
            if n == 0 {
                break;
            }
            raw.extend(parse_events(&buf[..n as usize], &self.entries));
            if (n as usize) < buf.len() {
                break;
            }
        }

        let mut events: Vec<WatchEvent> = Vec::new();
        // Subtree maintenance is applied after collecting the
        // batch so one poll cannot mutate the entry map while
        // later records in the same buffer still reference it.
        let mut auto_watch: Vec<(PathBuf, PathBuf)> = Vec::new(); // (root, new dir)
        let mut drop_subtree: Vec<(PathBuf, PathBuf)> = Vec::new(); // (root, gone dir)
        let mut dead_entries: Vec<i32> = Vec::new();
        for (wd, event) in raw {
            match event.kind {
                WatchKind::Other if event.cookie == IGNORED_COOKIE => {
                    // IN_IGNORED bookkeeping: kernel dropped the
                    // watch. Forget the entry; owners keep their
                    // tokens and unwatch() tolerates the gap.
                    // (Plain Other events are not bookkeeping and
                    // must never tear a watch down.)
                    if wd >= 0 {
                        dead_entries.push(wd);
                    }
                }
                WatchKind::Overflow => {
                    // Queue overflow (wd -1): events were lost
                    // somewhere; every root rescans.
                    for root in self.watched_roots() {
                        events.push(WatchEvent {
                            kind: WatchKind::Overflow,
                            path: root,
                            is_dir: true,
                            cookie: 0,
                        });
                    }
                }
                WatchKind::SelfDeleted | WatchKind::SelfMoved => {
                    let is_root = self.entries.get(&wd).is_some_and(|entry| {
                        entry.plain_refs > 0 || entry.recursive_roots.contains(&event.path)
                    });
                    if is_root {
                        events.push(event);
                    }
                    // The descriptor is dead (deleted) or follows
                    // the inode to its new home (moved); either
                    // way this path is no longer watched through
                    // it. Session retry re-watches the path.
                    if wd >= 0 {
                        dead_entries.push(wd);
                    }
                }
                WatchKind::Created | WatchKind::MovedTo if event.is_dir => {
                    if let Some(entry) = self.entries.get(&wd) {
                        for root in &entry.recursive_roots {
                            auto_watch.push((root.clone(), event.path.clone()));
                        }
                    }
                    events.push(event);
                }
                WatchKind::Deleted | WatchKind::MovedFrom if event.is_dir => {
                    if let Some(entry) = self.entries.get(&wd) {
                        for root in &entry.recursive_roots {
                            drop_subtree.push((root.clone(), event.path.clone()));
                        }
                    }
                    events.push(event);
                }
                _ => events.push(event),
            }
        }
        for wd in dead_entries {
            if let Some(entry) = self.entries.remove(&wd) {
                // A recursive root died: its whole tree's
                // membership under that root is stale.
                let roots: Vec<PathBuf> = entry
                    .recursive_roots
                    .iter()
                    .filter(|root| *root == &entry.path)
                    .cloned()
                    .collect();
                for root in roots {
                    self.linux_drop_subtree(&root, &root.clone());
                }
            }
        }
        for (root, gone) in drop_subtree {
            self.linux_drop_subtree(&root, &gone);
        }
        for (root, new_dir) in auto_watch {
            // A directory arrived inside a recursive tree (mkdir
            // -p, move-in of a whole subtree): watch it and
            // everything already inside it, or changes below it
            // would be invisible until the next rescan.
            let mut report = RecursiveWatch {
                token: 0,
                dirs_watched: 0,
                truncated: false,
                skipped_dirs: 0,
            };
            match self.linux_add_watch(&new_dir) {
                Ok(wd) => {
                    self.entries
                        .entry(wd)
                        .or_insert_with(|| LinuxEntry {
                            path: new_dir.clone(),
                            plain_refs: 0,
                            recursive_roots: BTreeSet::new(),
                        })
                        .recursive_roots
                        .insert(root.clone());
                    self.linux_watch_subtree(&root, &new_dir, &mut report);
                    if report.truncated || report.skipped_dirs > 0 {
                        events.push(WatchEvent {
                            kind: WatchKind::Overflow,
                            path: new_dir,
                            is_dir: true,
                            cookie: 0,
                        });
                    }
                }
                Err(_) => {
                    // Vanished again already, or unwatcheable:
                    // rescan the subtree root rather than guess.
                    events.push(WatchEvent {
                        kind: WatchKind::Overflow,
                        path: new_dir,
                        is_dir: true,
                        cookie: 0,
                    });
                }
            }
        }
        Ok(events)
    }

    // -- Windows -------------------------------------------------

    #[cfg(windows)]
    fn win_open_watch(&mut self, root: PathBuf, recursive: bool) -> WatchResult<win::WinWatch> {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = root
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let handle = win::CreateFileW(
                wide.as_ptr(),
                win::FILE_LIST_DIRECTORY,
                win::FILE_SHARE_ALL,
                std::ptr::null_mut(),
                win::OPEN_EXISTING,
                win::FILE_FLAG_BACKUP_SEMANTICS | win::FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            );
            if handle.is_null() || handle as isize == -1 {
                return Err(std::io::Error::last_os_error().into());
            }
            let event = win::CreateEventW(
                std::ptr::null_mut(),
                1, // manual reset: stays signaled until reissued
                0,
                std::ptr::null(),
            );
            if event.is_null() {
                let err = std::io::Error::last_os_error();
                win::CloseHandle(handle);
                return Err(err.into());
            }
            let mut watch = win::WinWatch {
                root,
                recursive,
                handle,
                event,
                buffer: vec![0u8; win::BUFFER_BYTES].into_boxed_slice(),
                overlapped: Box::new(win::Overlapped {
                    h_event: event,
                    ..Default::default()
                }),
                pending: false,
            };
            if let Err(e) = Self::win_issue(&mut watch) {
                win::CloseHandle(watch.event);
                win::CloseHandle(watch.handle);
                return Err(e);
            }
            Ok(watch)
        }
    }

    /// Issue (or reissue) the overlapped ReadDirectoryChangesW
    /// for one watch. Synchronous completion is fine: the
    /// result is collected through GetOverlappedResult either
    /// way.
    #[cfg(windows)]
    fn win_issue(watch: &mut win::WinWatch) -> WatchResult<()> {
        unsafe {
            win::ResetEvent(watch.event);
            watch.overlapped.internal = 0;
            watch.overlapped.internal_high = 0;
            watch.overlapped.offset = 0;
            watch.overlapped.offset_high = 0;
            watch.overlapped.h_event = watch.event;
            let mut bytes_returned: u32 = 0;
            let ok = win::ReadDirectoryChangesW(
                watch.handle,
                watch.buffer.as_mut_ptr() as *mut std::ffi::c_void,
                watch.buffer.len() as u32,
                i32::from(watch.recursive),
                win::NOTIFY_FILTER,
                &mut bytes_returned,
                &mut *watch.overlapped,
                std::ptr::null_mut(),
            );
            if ok == 0 {
                let code = win::GetLastError();
                if code != win::ERROR_IO_PENDING {
                    watch.pending = false;
                    return Err(std::io::Error::from_raw_os_error(code as i32).into());
                }
            }
            watch.pending = true;
            Ok(())
        }
    }

    #[cfg(windows)]
    fn win_close_watch(&self, mut watch: win::WinWatch) {
        unsafe {
            if watch.pending {
                // Cancel and wait for the cancellation to land
                // before the buffer/overlapped are freed: the
                // kernel must not write into dropped memory.
                win::CancelIoEx(watch.handle, &mut *watch.overlapped);
                let mut bytes: u32 = 0;
                win::GetOverlappedResult(watch.handle, &mut *watch.overlapped, &mut bytes, 1);
                watch.pending = false;
            }
            win::CloseHandle(watch.event);
            win::CloseHandle(watch.handle);
        }
    }

    #[cfg(windows)]
    fn win_poll(&mut self, timeout: Duration) -> WatchResult<Vec<WatchEvent>> {
        if !timeout.is_zero() && !self.win_watches.is_empty() {
            // Block until at least one watch signals (or the
            // timeout elapses), in WaitForMultipleObjects-sized
            // chunks. The session's zero-timeout tick skips this.
            let deadline = std::time::Instant::now() + timeout;
            let handles: Vec<*mut std::ffi::c_void> =
                self.win_watches.values().map(|w| w.event).collect();
            for chunk in handles.chunks(64) {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let ms = remaining.as_millis().min(u32::MAX as u128) as u32;
                let result = unsafe {
                    win::WaitForMultipleObjects(chunk.len() as u32, chunk.as_ptr(), 0, ms)
                };
                if result == win::WAIT_FAILED {
                    return Err(std::io::Error::last_os_error().into());
                }
                if result != win::WAIT_TIMEOUT {
                    break; // something signaled; drain below
                }
            }
        }

        let mut events: Vec<WatchEvent> = Vec::new();
        let mut dead: Vec<u32> = Vec::new();
        for (token, watch) in self.win_watches.iter_mut() {
            if !watch.pending {
                continue;
            }
            let mut bytes: u32 = 0;
            let ok = unsafe {
                win::GetOverlappedResult(
                    watch.handle,
                    &mut *watch.overlapped,
                    &mut bytes,
                    0, // do not wait: UI tick
                )
            };
            if ok == 0 {
                let code = unsafe { win::GetLastError() };
                if code == win::ERROR_IO_INCOMPLETE {
                    continue; // still outstanding
                }
                // The directory handle failed (root deleted,
                // volume gone, ...). Report the root as gone
                // and drop the watch; the session rescans and
                // its retry re-watches if the path reappears,
                // or degrades to polling if it exists but
                // cannot be watched. Never silently stale.
                watch.pending = false;
                events.push(WatchEvent {
                    kind: WatchKind::SelfDeleted,
                    path: watch.root.clone(),
                    is_dir: true,
                    cookie: 0,
                });
                dead.push(*token);
                continue;
            }
            watch.pending = false;
            if bytes == 0 {
                // Kernel buffer overflowed: changes were lost
                // somewhere under the root.
                events.push(WatchEvent {
                    kind: WatchKind::Overflow,
                    path: watch.root.clone(),
                    is_dir: true,
                    cookie: 0,
                });
            } else {
                let end = (bytes as usize).min(watch.buffer.len());
                let parsed = self.win_parser.parse(&watch.buffer[..end], &watch.root);
                if parsed.malformed {
                    events.push(WatchEvent {
                        kind: WatchKind::Overflow,
                        path: watch.root.clone(),
                        is_dir: true,
                        cookie: 0,
                    });
                }
                for mut event in parsed.events {
                    // Notification records carry no dir flag;
                    // stat survivors (deleted/moved-from paths
                    // honestly report false).
                    if matches!(
                        event.kind,
                        WatchKind::Created | WatchKind::Modified | WatchKind::MovedTo
                    ) {
                        event.is_dir = std::fs::symlink_metadata(&event.path)
                            .map(|m| m.is_dir())
                            .unwrap_or(false);
                    }
                    events.push(event);
                }
            }
            if Self::win_issue(watch).is_err() {
                events.push(WatchEvent {
                    kind: WatchKind::SelfDeleted,
                    path: watch.root.clone(),
                    is_dir: true,
                    cookie: 0,
                });
                dead.push(*token);
            }
        }
        for token in dead {
            if let Some(watch) = self.win_watches.remove(&token) {
                self.win_close_watch(watch);
            }
        }
        Ok(events)
    }

    // -- macOS ---------------------------------------------------

    /// Spawn the CFRunLoop thread FSEvents callbacks land on
    /// (once, lazily). The runloop reference is retained for
    /// scheduling streams from this thread.
    #[cfg(target_os = "macos")]
    fn mac_ensure_runloop(&mut self) -> WatchResult<*mut std::ffi::c_void> {
        if let Some(runloop) = self.mac_runloop {
            return Ok(runloop);
        }
        let (tx, rx) = std::sync::mpsc::channel::<usize>();
        let handle = std::thread::Builder::new()
            .name("crabby-watch-fsevents".to_string())
            .spawn(move || unsafe {
                let runloop = mac::CFRunLoopGetCurrent();
                mac::CFRetain(runloop);
                let _ = tx.send(runloop as usize);
                mac::CFRunLoopRun();
                mac::CFRelease(runloop);
            })
            .map_err(WatchError::Io)?;
        let runloop = rx
            .recv()
            .map_err(|_| WatchError::Io(std::io::Error::other("FSEvents runloop died")))?
            as *mut std::ffi::c_void;
        self.mac_runloop = Some(runloop);
        self.mac_thread = Some(handle);
        Ok(runloop)
    }

    #[cfg(target_os = "macos")]
    fn mac_open_watch(&mut self, root: PathBuf, recursive: bool) -> WatchResult<mac::MacWatch> {
        use std::os::unix::ffi::OsStrExt;
        let runloop = self.mac_ensure_runloop()?;
        let context = std::sync::Arc::new(mac::StreamContext {
            root: root.clone(),
            recursive,
            queue: self.mac_queue.clone(),
        });
        unsafe {
            let mut c_path = root.as_os_str().as_bytes().to_vec();
            c_path.push(0);
            let cf_path = mac::CFStringCreateWithCString(
                std::ptr::null(),
                c_path.as_ptr() as *const std::os::raw::c_char,
                mac::CF_STRING_ENCODING_UTF8,
            );
            if cf_path.is_null() {
                return Err(std::io::Error::other("CFStringCreateWithCString failed").into());
            }
            // kCFTypeArrayCallBacks would retain/release the
            // string; with NULL callbacks the array borrows it,
            // and FSEventStreamCreate copies the paths it needs
            // before returning, so releasing both after creation
            // is correct.
            let values = [cf_path];
            let cf_paths =
                mac::CFArrayCreate(std::ptr::null(), values.as_ptr(), 1, std::ptr::null());
            if cf_paths.is_null() {
                mac::CFRelease(cf_path);
                return Err(std::io::Error::other("CFArrayCreate failed").into());
            }
            let mut stream_context = mac::FSEventStreamContext {
                version: 0,
                info: std::sync::Arc::as_ptr(&context) as *mut std::ffi::c_void,
                retain: Some(mac_context_retain),
                release: Some(mac_context_release),
                copy_description: None,
            };
            let stream = mac::FSEventStreamCreate(
                std::ptr::null(),
                mac_stream_callback,
                &mut stream_context,
                cf_paths,
                mac::EVENT_ID_SINCE_NOW,
                mac::LATENCY_SECS,
                mac::CREATE_USE_CF_TYPES
                    | mac::CREATE_WATCH_ROOT
                    | mac::CREATE_NO_DEFER
                    | mac::CREATE_FILE_EVENTS,
            );
            mac::CFRelease(cf_paths);
            mac::CFRelease(cf_path);
            if stream.is_null() {
                return Err(std::io::Error::other("FSEventStreamCreate failed").into());
            }
            mac::FSEventStreamScheduleWithRunLoop(stream, runloop, mac::kCFRunLoopDefaultMode);
            if mac::FSEventStreamStart(stream) == 0 {
                mac::FSEventStreamInvalidate(stream);
                mac::FSEventStreamRelease(stream);
                return Err(std::io::Error::other("FSEventStreamStart failed").into());
            }
            Ok(mac::MacWatch {
                root,
                recursive,
                stream,
                context,
            })
        }
    }

    #[cfg(target_os = "macos")]
    fn mac_close_watch(&self, watch: mac::MacWatch) {
        unsafe {
            mac::FSEventStreamStop(watch.stream);
            mac::FSEventStreamInvalidate(watch.stream);
            mac::FSEventStreamRelease(watch.stream);
        }
        // `watch.context` drops here; the stream's retain (via
        // the context callbacks) is released by Invalidate/
        // Release, so the context outlives any in-flight
        // callback and no longer.
    }

    #[cfg(target_os = "macos")]
    fn mac_poll(&mut self, timeout: Duration) -> Vec<WatchEvent> {
        let mut events: Vec<WatchEvent> = Vec::new();
        let mut overflowed = false;
        if let Ok(mut inner) = self.mac_queue.inner.lock() {
            if inner.events.is_empty() && !timeout.is_zero() {
                inner = match self.mac_queue.ready.wait_timeout(inner, timeout) {
                    Ok(guard) => guard.0,
                    Err(poisoned) => poisoned.into_inner().0,
                };
            }
            events.extend(inner.events.drain(..));
            overflowed = inner.overflowed;
            inner.overflowed = false;
        }
        if overflowed {
            for root in self.watched_roots() {
                events.push(WatchEvent {
                    kind: WatchKind::Overflow,
                    path: root,
                    is_dir: true,
                    cookie: 0,
                });
            }
        }
        events
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        unsafe {
            ffi::close(self.fd);
        }
        #[cfg(windows)]
        {
            let tokens: Vec<u32> = self.win_watches.keys().copied().collect();
            for token in tokens {
                self.unwatch(token);
            }
        }
        #[cfg(target_os = "macos")]
        {
            let tokens: Vec<u32> = self.mac_watches.keys().copied().collect();
            for token in tokens {
                self.unwatch(token);
            }
            if let Some(runloop) = self.mac_runloop.take() {
                unsafe { mac::CFRunLoopStop(runloop) };
            }
            if let Some(handle) = self.mac_thread.take() {
                let _ = handle.join();
            }
        }
    }
}

/// FSEventStreamContext retain: one more Arc owner (the stream).
#[cfg(target_os = "macos")]
extern "C" fn mac_context_retain(info: *const std::ffi::c_void) -> *const std::ffi::c_void {
    unsafe {
        std::sync::Arc::increment_strong_count(info as *const mac::StreamContext);
    }
    info
}

/// FSEventStreamContext release: drop the stream's Arc owner.
#[cfg(target_os = "macos")]
extern "C" fn mac_context_release(info: *const std::ffi::c_void) {
    unsafe {
        drop(std::sync::Arc::from_raw(info as *const mac::StreamContext));
    }
}

/// FSEvents callback, on the runloop thread. Decodes paths and
/// flags, filters non-recursive watches to direct children, and
/// queues events for the UI tick. Must never panic across the
/// FFI boundary: every step is fallible-checked, and a poisoned
/// queue lock simply drops the batch (the next rescan-triggering
/// event or poll cycle covers correctness; in practice the lock
/// is only ever held for a push/drain).
#[cfg(target_os = "macos")]
extern "C" fn mac_stream_callback(
    _stream: *mut std::ffi::c_void,
    info: *mut std::ffi::c_void,
    num_events: usize,
    event_paths: *mut std::ffi::c_void,
    event_flags: *const u32,
    _event_ids: *const u64,
) {
    if info.is_null() || event_paths.is_null() || event_flags.is_null() {
        return;
    }
    let context = unsafe { &*(info as *const mac::StreamContext) };
    let count = unsafe { mac::CFArrayGetCount(event_paths) };
    let n = (num_events as isize).min(count).max(0);
    for i in 0..n {
        let cf_string = unsafe { mac::CFArrayGetValueAtIndex(event_paths, i) };
        if cf_string.is_null() {
            continue;
        }
        let Some(path) = (unsafe { mac_cf_string_to_path(cf_string) }) else {
            continue;
        };
        let flags = unsafe { *event_flags.add(i as usize) };
        // FSEvents is recursive; a plain folder watch only
        // reports the root itself and its direct children.
        if !context.recursive && path != context.root && path.parent() != Some(&context.root) {
            continue;
        }
        let exists = if flags & fs_flag::ITEM_RENAMED != 0
            || flags & (fs_flag::ITEM_CREATED | fs_flag::ITEM_REMOVED)
                == (fs_flag::ITEM_CREATED | fs_flag::ITEM_REMOVED)
        {
            Some(path.symlink_metadata().is_ok())
        } else {
            None
        };
        let Some(kind) = fsevents_kind(flags, exists) else {
            continue;
        };
        let is_dir = fsevents_is_dir(flags)
            .unwrap_or_else(|| path.symlink_metadata().map(|m| m.is_dir()).unwrap_or(false));
        context.queue.push(WatchEvent {
            kind,
            path,
            is_dir,
            cookie: 0,
        });
    }
}

/// CFString -> PathBuf via UTF-16 characters (paths are not
/// guaranteed valid UTF-8, but FSEvents reports them as
/// CFStrings; lossy conversion matches the inotify name
/// handling and keeps the session's path comparisons stable).
#[cfg(target_os = "macos")]
unsafe fn mac_cf_string_to_path(cf_string: *const std::ffi::c_void) -> Option<PathBuf> {
    let length = mac::CFStringGetLength(cf_string);
    if length < 0 {
        return None;
    }
    let mut units = vec![0u16; length as usize];
    if length > 0 {
        mac::CFStringGetCharacters(
            cf_string,
            mac::CFRange {
                location: 0,
                length,
            },
            units.as_mut_ptr(),
        );
    }
    Some(PathBuf::from(String::from_utf16_lossy(&units)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_gate_is_honest_per_platform() {
        let backend = native_backend();
        #[cfg(target_os = "linux")]
        {
            assert_eq!(backend, WatchBackend::NativeInotify);
            assert!(backend.is_native());
            assert_eq!(backend.label(), "inotify");
        }
        #[cfg(target_os = "windows")]
        {
            assert_eq!(backend, WatchBackend::NativeReadDirectoryChanges);
            assert!(backend.is_native());
            assert_eq!(backend.label(), "ReadDirectoryChangesW");
            // Implemented but not hardware-verified: the gate
            // must keep saying so until real-Windows proof.
            assert!(backend.describe().contains("not yet verified"));
        }
        #[cfg(target_os = "macos")]
        {
            assert_eq!(backend, WatchBackend::NativeFsEvents);
            assert!(backend.is_native());
            assert_eq!(backend.label(), "FSEvents");
            assert!(backend.describe().contains("not yet verified"));
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        assert!(!backend.is_native());
    }

    fn win_record(action: u32, name: &str, next: u32) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut buf = Vec::new();
        buf.extend_from_slice(&next.to_le_bytes());
        buf.extend_from_slice(&action.to_le_bytes());
        buf.extend_from_slice(&((units.len() * 2) as u32).to_le_bytes());
        for unit in units {
            buf.extend_from_slice(&unit.to_le_bytes());
        }
        buf
    }

    #[test]
    fn windows_notifications_decode_and_pair_renames() {
        let root = PathBuf::from("/watched");
        let mut parser = WindowsNotifyParser::new();
        // create, rename pair (recursive subpath), modify, delete
        let mut buf = Vec::new();
        let records = [
            (win_action::ADDED, "new.txt"),
            (win_action::RENAMED_OLD_NAME, "sub\\old.txt"),
            (win_action::RENAMED_NEW_NAME, "sub\\renamed.txt"),
            (win_action::MODIFIED, "edit.txt"),
            (win_action::REMOVED, "gone.txt"),
        ];
        for (i, (action, name)) in records.iter().enumerate() {
            let record = win_record(*action, name, 0);
            let next = if i + 1 < records.len() {
                record.len() as u32
            } else {
                0
            };
            buf.extend_from_slice(&win_record(*action, name, next));
        }
        let parsed = parser.parse(&buf, &root);
        assert!(!parsed.malformed);
        let kinds: Vec<WatchKind> = parsed.events.iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            vec![
                WatchKind::Created,
                WatchKind::MovedFrom,
                WatchKind::MovedTo,
                WatchKind::Modified,
                WatchKind::Deleted,
            ]
        );
        assert_eq!(parsed.events[1].path, root.join("sub").join("old.txt"));
        assert_eq!(parsed.events[2].path, root.join("sub").join("renamed.txt"));
        assert_ne!(parsed.events[1].cookie, 0);
        assert_eq!(parsed.events[1].cookie, parsed.events[2].cookie);
    }

    #[test]
    fn windows_rename_pair_survives_buffer_split_but_not_interleave() {
        let root = PathBuf::from("/watched");
        let mut parser = WindowsNotifyParser::new();
        let first = parser.parse(&win_record(win_action::RENAMED_OLD_NAME, "a.txt", 0), &root);
        let second = parser.parse(&win_record(win_action::RENAMED_NEW_NAME, "b.txt", 0), &root);
        assert_eq!(first.events[0].cookie, second.events[0].cookie);
        assert_ne!(second.events[0].cookie, 0);

        // An unrelated record between the halves breaks pairing:
        // both degrade to unpaired (delete/create downstream).
        let mut parser = WindowsNotifyParser::new();
        let mut buf = Vec::new();
        let old = win_record(win_action::RENAMED_OLD_NAME, "a.txt", 0);
        buf.extend_from_slice(&win_record(
            win_action::RENAMED_OLD_NAME,
            "a.txt",
            old.len() as u32,
        ));
        let mid = win_record(win_action::MODIFIED, "x.txt", 0);
        buf.extend_from_slice(&win_record(win_action::MODIFIED, "x.txt", mid.len() as u32));
        buf.extend_from_slice(&win_record(win_action::RENAMED_NEW_NAME, "b.txt", 0));
        let parsed = parser.parse(&buf, &root);
        assert_eq!(parsed.events[2].kind, WatchKind::MovedTo);
        assert_eq!(parsed.events[2].cookie, 0, "interleaved pair must not pair");
    }

    #[test]
    fn windows_malformed_records_are_flagged_not_trusted() {
        let root = PathBuf::from("/watched");
        let mut parser = WindowsNotifyParser::new();
        // Escaping name: refused, flagged.
        let parsed = parser.parse(&win_record(win_action::ADDED, "..\\evil.txt", 0), &root);
        assert!(parsed.malformed);
        assert!(parsed.events.is_empty());
        // Truncated name: flagged, no panic.
        let mut buf = win_record(win_action::ADDED, "long-name.txt", 0);
        buf.truncate(buf.len() - 4);
        let parsed = parser.parse(&buf, &root);
        assert!(parsed.malformed);
        // Empty buffer: no events, not malformed (the caller
        // treats zero bytes as kernel overflow separately).
        let parsed = parser.parse(&[], &root);
        assert!(!parsed.malformed);
        assert!(parsed.events.is_empty());
        // Garbage offsets: flagged, terminates.
        let parsed = parser.parse(&[0xFF; 32], &root);
        assert!(parsed.malformed);
    }

    #[test]
    fn fsevents_flags_map_to_kinds() {
        use fs_flag::*;
        assert_eq!(
            fsevents_kind(ITEM_CREATED | ITEM_IS_FILE, None),
            Some(WatchKind::Created)
        );
        assert_eq!(
            fsevents_kind(ITEM_REMOVED | ITEM_IS_DIR, None),
            Some(WatchKind::Deleted)
        );
        assert_eq!(
            fsevents_kind(ITEM_MODIFIED | ITEM_IS_FILE, None),
            Some(WatchKind::Modified)
        );
        assert_eq!(
            fsevents_kind(ITEM_XATTR_MOD, None),
            Some(WatchKind::Metadata)
        );
        // Rename direction comes from existence.
        assert_eq!(
            fsevents_kind(ITEM_RENAMED, Some(true)),
            Some(WatchKind::MovedTo)
        );
        assert_eq!(
            fsevents_kind(ITEM_RENAMED, Some(false)),
            Some(WatchKind::MovedFrom)
        );
        // Create+remove coalesced: replacement if still there.
        assert_eq!(
            fsevents_kind(ITEM_CREATED | ITEM_REMOVED, Some(true)),
            Some(WatchKind::Modified)
        );
        assert_eq!(
            fsevents_kind(ITEM_CREATED | ITEM_REMOVED, Some(false)),
            Some(WatchKind::Deleted)
        );
        // Lossy-stream flags beat detail.
        assert_eq!(
            fsevents_kind(MUST_SCAN_SUBDIRS | ITEM_CREATED, None),
            Some(WatchKind::Overflow)
        );
        assert_eq!(
            fsevents_kind(KERNEL_DROPPED, None),
            Some(WatchKind::Overflow)
        );
        assert_eq!(
            fsevents_kind(ROOT_CHANGED, None),
            Some(WatchKind::SelfMoved)
        );
        assert_eq!(fsevents_kind(MOUNT, None), Some(WatchKind::Overflow));
        // Bookkeeping only: no change.
        assert_eq!(fsevents_kind(HISTORY_DONE, None), None);
        assert_eq!(fsevents_kind(EVENT_IDS_WRAPPED, None), None);
        assert_eq!(fsevents_is_dir(ITEM_IS_DIR), Some(true));
        assert_eq!(fsevents_is_dir(ITEM_IS_SYMLINK), Some(false));
        assert_eq!(fsevents_is_dir(ITEM_CREATED), None);
    }

    #[cfg(target_os = "linux")]
    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-watch-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parse_raw_events() {
        let mut entries = HashMap::new();
        entries.insert(
            1,
            LinuxEntry {
                path: PathBuf::from("/tmp/watched"),
                plain_refs: 1,
                recursive_roots: BTreeSet::new(),
            },
        );
        let mut buf = Vec::new();
        let name = b"new.txt\0\0\0";
        buf.extend_from_slice(&1i32.to_ne_bytes());
        buf.extend_from_slice(&(mask::CREATE | mask::ISDIR).to_ne_bytes());
        buf.extend_from_slice(&0u32.to_ne_bytes());
        buf.extend_from_slice(&(name.len() as u32).to_ne_bytes());
        buf.extend_from_slice(name);
        let events = parse_events(&buf, &entries);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1.kind, WatchKind::Created);
        assert_eq!(events[0].1.path, PathBuf::from("/tmp/watched/new.txt"));
        assert!(events[0].1.is_dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn inotify_end_to_end() {
        let dir = temp_dir("e2e");
        let mut watcher = Watcher::new().expect("inotify");
        let token = watcher.watch(dir.clone()).expect("add_watch");
        assert_eq!(watcher.watch_count(), 1);
        assert_eq!(watcher.watched_roots(), vec![dir.clone()]);

        std::fs::write(dir.join("hello.txt"), b"hi").unwrap();
        std::fs::rename(dir.join("hello.txt"), dir.join("bye.txt")).unwrap();
        std::fs::remove_file(dir.join("bye.txt")).unwrap();

        let mut seen = Vec::new();
        for _ in 0..20 {
            seen.extend(watcher.poll(Duration::from_millis(200)).unwrap());
            let kinds: Vec<WatchKind> = seen.iter().map(|e| e.kind).collect();
            if kinds.contains(&WatchKind::Created)
                && kinds.contains(&WatchKind::MovedFrom)
                && kinds.contains(&WatchKind::MovedTo)
                && kinds.contains(&WatchKind::Deleted)
            {
                break;
            }
        }
        let kinds: Vec<WatchKind> = seen.iter().map(|e| e.kind).collect();
        assert!(kinds.contains(&WatchKind::Created), "events: {seen:?}");
        assert!(kinds.contains(&WatchKind::MovedFrom), "events: {seen:?}");
        assert!(kinds.contains(&WatchKind::MovedTo), "events: {seen:?}");
        assert!(kinds.contains(&WatchKind::Deleted), "events: {seen:?}");
        // Move pair shares a cookie.
        let from = seen
            .iter()
            .find(|e| e.kind == WatchKind::MovedFrom)
            .unwrap();
        let to = seen.iter().find(|e| e.kind == WatchKind::MovedTo).unwrap();
        assert_ne!(from.cookie, 0);
        assert_eq!(from.cookie, to.cookie);
        assert!(seen.iter().any(|e| e.path.ends_with("hello.txt")));

        watcher.unwatch(token);
        assert_eq!(watcher.watch_count(), 0);
        watcher.unwatch(token); // unknown token: no-op
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn recursive_watch_covers_subtree_and_new_subdirs() {
        let dir = temp_dir("recursive");
        std::fs::create_dir_all(dir.join("a").join("b")).unwrap();
        std::fs::create_dir(dir.join("a").join("c")).unwrap();
        // Symlinked dir must not be followed into the tree.
        std::os::unix::fs::symlink(dir.join("a"), dir.join("link")).unwrap();

        let mut watcher = Watcher::new().expect("inotify");
        let report = watcher.watch_recursive(dir.clone()).expect("recursive");
        assert!(!report.truncated);
        assert_eq!(report.skipped_dirs, 0);
        // root + a + a/b + a/c (not link, not through link).
        assert_eq!(report.dirs_watched, 4);

        // Regression: polling immediately after the recursive
        // walk (whose read_dir calls generate access/open noise
        // on the watched dirs) must not tear the watches down.
        let _ = watcher.poll(Duration::from_millis(50)).unwrap();

        // Deep change is reported with its full path.
        std::fs::write(dir.join("a").join("b").join("deep.txt"), b"x").unwrap();
        // Brand-new nested subtree, then a file inside it: the
        // auto-watch on creation must cover the inner dir too.
        std::fs::create_dir_all(dir.join("new").join("inner")).unwrap();
        // Drain once so the auto-watch lands before writing
        // inside (the race a real consumer also faces; the
        // Created events for new/inner are the rescan hint).
        let mut seen = Vec::new();
        for _ in 0..20 {
            seen.extend(watcher.poll(Duration::from_millis(100)).unwrap());
            if seen
                .iter()
                .any(|e| e.path == dir.join("new") && e.kind == WatchKind::Created)
            {
                break;
            }
        }
        std::fs::write(dir.join("new").join("inner").join("leaf.txt"), b"y").unwrap();
        for _ in 0..20 {
            seen.extend(watcher.poll(Duration::from_millis(100)).unwrap());
            if seen
                .iter()
                .any(|e| e.path.ends_with("leaf.txt") && e.kind == WatchKind::Created)
            {
                break;
            }
        }
        assert!(
            seen.iter()
                .any(|e| e.path.ends_with("deep.txt") && e.kind == WatchKind::Created),
            "deep create reported: {seen:?}"
        );
        assert!(
            seen.iter()
                .any(|e| e.path.ends_with("leaf.txt") && e.kind == WatchKind::Created),
            "new-subdir create reported: {seen:?}"
        );

        // Moving a subtree out drops its watches: later changes
        // at the new home are not reported under the old root.
        let outside = temp_dir("recursive-outside");
        std::fs::rename(dir.join("a"), outside.join("a")).unwrap();
        let _ = watcher.poll(Duration::from_millis(200)).unwrap();
        std::fs::write(outside.join("a").join("b").join("after.txt"), b"z").unwrap();
        let seen = watcher.poll(Duration::from_millis(300)).unwrap();
        assert!(
            !seen.iter().any(|e| e.path.ends_with("after.txt")),
            "moved-out subtree must go quiet: {seen:?}"
        );

        watcher.unwatch(report.token);
        assert_eq!(watcher.watch_count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn plain_and_recursive_owners_share_a_directory() {
        let dir = temp_dir("shared");
        std::fs::create_dir(dir.join("sub")).unwrap();
        let mut watcher = Watcher::new().expect("inotify");
        let recursive = watcher.watch_recursive(dir.clone()).unwrap();
        let plain = watcher.watch(dir.join("sub")).unwrap();
        assert_eq!(watcher.watch_count(), 2);
        // Dropping the plain owner must not kill recursive
        // coverage of the same directory, and vice versa.
        watcher.unwatch(plain);
        std::fs::write(dir.join("sub").join("still.txt"), b"x").unwrap();
        let mut seen = Vec::new();
        for _ in 0..20 {
            seen.extend(watcher.poll(Duration::from_millis(100)).unwrap());
            if seen.iter().any(|e| e.path.ends_with("still.txt")) {
                break;
            }
        }
        assert!(
            seen.iter().any(|e| e.path.ends_with("still.txt")),
            "recursive coverage survives plain unwatch: {seen:?}"
        );
        watcher.unwatch(recursive.token);
        assert_eq!(watcher.watch_count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
