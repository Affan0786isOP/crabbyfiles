//! Filesystem watching. Linux: inotify via direct libc FFI (no crates).
//! Other platforms return [`WatchError::Unsupported`] until their native
//! backends (ReadDirectoryChangesW / FSEvents) land; callers must not
//! treat that as "no changes ever" — [`native_backend`] names the
//! honest state per platform and `watch_session` falls back to
//! bounded polling snapshots there (and whenever inotify itself
//! fails, e.g. watch-descriptor limits).

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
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
    /// Full path of the affected entry (watched dir joined with name).
    pub path: PathBuf,
    pub is_dir: bool,
    /// Rename cookie pairing MovedFrom/MovedTo (0 when not a move).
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
/// everywhere: only Linux has a native backend; Windows and
/// macOS are polling until ReadDirectoryChangesW / FSEvents are
/// implemented and verified on real hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchBackend {
    /// Linux inotify (implemented, non-recursive per directory).
    NativeInotify,
    /// No native backend yet; bounded polling snapshots are the
    /// supported path. `native_name` is the owed backend.
    PollingFallback { native_name: &'static str },
}

impl WatchBackend {
    pub fn is_native(self) -> bool {
        matches!(self, WatchBackend::NativeInotify)
    }

    /// Short honest label for status lines and diagnostics.
    pub fn label(self) -> &'static str {
        match self {
            WatchBackend::NativeInotify => "inotify",
            WatchBackend::PollingFallback { .. } => "polling",
        }
    }

    /// Why this backend, in one sentence, for diagnostics.
    pub fn describe(self) -> &'static str {
        match self {
            WatchBackend::NativeInotify => {
                "native inotify watching (per open folder, non-recursive)"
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
/// for. Compile-time truth, not a runtime probe: even on Linux,
/// [`Watcher::new`] can still fail at runtime (descriptor
/// limits), and the session layer degrades to polling then.
pub fn native_backend() -> WatchBackend {
    #[cfg(target_os = "linux")]
    {
        WatchBackend::NativeInotify
    }
    #[cfg(target_os = "windows")]
    {
        WatchBackend::PollingFallback {
            native_name: "ReadDirectoryChangesW",
        }
    }
    #[cfg(target_os = "macos")]
    {
        WatchBackend::PollingFallback {
            native_name: "FSEvents",
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        WatchBackend::PollingFallback {
            native_name: "native watcher",
        }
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
    pub const ISDIR: u32 = 0x4000_0000;
    pub const ALL: u32 = ACCESS
        | MODIFY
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

/// Parse a raw inotify read buffer into events. Pure; unit-tested.
#[cfg(target_os = "linux")]
fn parse_events(buf: &[u8], watches: &HashMap<i32, PathBuf>) -> Vec<WatchEvent> {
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
        if let Some(dir) = watches.get(&wd) {
            let path = if name.is_empty() {
                dir.clone()
            } else {
                dir.join(&name)
            };
            events.push(WatchEvent {
                kind: kind_from_mask(m),
                path,
                is_dir: m & mask::ISDIR != 0,
                cookie,
            });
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

/// A filesystem watcher. Add directories, then [`Watcher::poll`] for events.
pub struct Watcher {
    #[cfg(target_os = "linux")]
    fd: i32,
    watches: HashMap<i32, PathBuf>,
    #[cfg(not(target_os = "linux"))]
    _private: (),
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
                fd,
                watches: HashMap::new(),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(WatchError::Unsupported)
        }
    }

    /// Watch a directory (non-recursive). Returns the watch descriptor.
    pub fn watch(&mut self, dir: impl Into<PathBuf>) -> WatchResult<i32> {
        let dir = dir.into();
        #[cfg(target_os = "linux")]
        {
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
            self.watches.insert(wd, dir);
            Ok(wd)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = dir;
            Err(WatchError::Unsupported)
        }
    }

    pub fn unwatch(&mut self, wd: i32) {
        self.watches.remove(&wd);
        #[cfg(target_os = "linux")]
        unsafe {
            ffi::inotify_rm_watch(self.fd, wd);
        }
    }

    /// Wait up to `timeout` for events; returns whatever arrived (maybe empty).
    pub fn poll(&mut self, timeout: Duration) -> WatchResult<Vec<WatchEvent>> {
        #[cfg(target_os = "linux")]
        {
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
            let mut events = Vec::new();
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
                events.extend(parse_events(&buf[..n as usize], &self.watches));
                if (n as usize) < buf.len() {
                    break;
                }
            }
            Ok(events)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = timeout;
            Err(WatchError::Unsupported)
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        unsafe {
            ffi::close(self.fd);
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use super::*;

    #[test]
    fn backend_gate_is_honest_per_platform() {
        let backend = super::native_backend();
        #[cfg(target_os = "linux")]
        {
            assert_eq!(backend, super::WatchBackend::NativeInotify);
            assert!(backend.is_native());
            assert_eq!(backend.label(), "inotify");
        }
        #[cfg(target_os = "windows")]
        {
            assert_eq!(
                backend,
                super::WatchBackend::PollingFallback {
                    native_name: "ReadDirectoryChangesW"
                }
            );
            assert!(!backend.is_native());
            assert!(backend.describe().contains("not implemented yet"));
        }
        #[cfg(target_os = "macos")]
        {
            assert_eq!(
                backend,
                super::WatchBackend::PollingFallback {
                    native_name: "FSEvents"
                }
            );
            assert!(!backend.is_native());
            assert!(backend.describe().contains("not implemented yet"));
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        assert!(!backend.is_native());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parse_raw_events() {
        let mut watches = HashMap::new();
        watches.insert(1, PathBuf::from("/tmp/watched"));
        let mut buf = Vec::new();
        let name = b"new.txt\0\0\0";
        buf.extend_from_slice(&1i32.to_ne_bytes());
        buf.extend_from_slice(&(mask::CREATE | mask::ISDIR).to_ne_bytes());
        buf.extend_from_slice(&0u32.to_ne_bytes());
        buf.extend_from_slice(&(name.len() as u32).to_ne_bytes());
        buf.extend_from_slice(name);
        let events = parse_events(&buf, &watches);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, WatchKind::Created);
        assert_eq!(events[0].path, PathBuf::from("/tmp/watched/new.txt"));
        assert!(events[0].is_dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn inotify_end_to_end() {
        let dir = std::env::temp_dir().join(format!("crabby-watch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut watcher = Watcher::new().expect("inotify");
        watcher.watch(dir.clone()).expect("add_watch");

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
        let _ = std::fs::remove_dir_all(&dir);
    }
}
