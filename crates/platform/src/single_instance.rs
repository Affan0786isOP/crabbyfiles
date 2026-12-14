//! Single-instance guard: a second launch forwards its request
//! (an opaque payload string chosen by the app, e.g. folders to
//! open as tabs) to the already-running instance and exits,
//! instead of spawning a second full process (second indexer,
//! second ~1 GB working set on a large profile).
//!
//! Std-only, direct OS FFI, no external crates:
//!
//! - **Windows**: a named mutex (`Local\CrabbyFiles-<key>`,
//!   per logon session) decides primary vs secondary via
//!   `ERROR_ALREADY_EXISTS`. Payloads travel over a named pipe
//!   (`\\.\pipe\CrabbyFiles-<key>`, remote clients rejected).
//!   A pipe is used instead of `WM_COPYDATA` because it works
//!   before the primary's window exists and cannot be delivered
//!   to a different profile's window by mistake. The secondary
//!   calls `AllowSetForegroundWindow(ASFW_ANY)` so the primary
//!   may raise itself when the payload arrives; if delivery
//!   ultimately fails it falls back to finding the window by
//!   class name and focusing it directly.
//! - **Linux / macOS**: an advisory `flock(LOCK_EX|LOCK_NB)` on
//!   a lockfile in the runtime dir (`$XDG_RUNTIME_DIR`, else
//!   `$TMPDIR`, else `/tmp`) decides primary vs secondary. The
//!   lock is held by keeping the file open and is released by
//!   the OS on process death, so there is no stale-lock state
//!   to recover from. Payloads travel over a Unix socket next
//!   to the lockfile; a stale socket file left by a crashed
//!   primary is unlinked by the next primary *after* it holds
//!   the lock, which makes the unlink race-free.
//!
//! The `key` scopes the instance: the app derives it from its
//! settings path, so portable installs (and `CRABBY_SETTINGS_FILE`
//! profiles) each get their own instance while repeat launches
//! of the same install coalesce.
//!
//! Failure policy is fail-open: if the guard itself cannot be
//! set up (runtime dir unwritable, mutex creation failed, ...)
//! [`acquire`] returns [`Acquire::Unavailable`] and the caller
//! runs normally without a guard. A broken guard must never
//! block launching the app. Conversely, once a primary is known
//! to exist, a secondary whose payload cannot be delivered
//! (primary wedged before its pipe/socket came up) still exits
//! after focusing the existing window where possible — spawning
//! a second full instance is the outcome this exists to avoid.
//!
//! The primary's accept loop runs on a background thread for
//! the life of the process; received payloads are drained with
//! [`Instance::poll`] from the UI loop. Connections are read
//! on per-connection threads so a stalled client cannot block
//! later launches, which means near-simultaneous launches may
//! be delivered out of order.

use std::sync::mpsc::Receiver;
use std::time::Duration;

/// Largest forwarded payload accepted. Launch requests are a
/// handful of paths; anything bigger is a buggy/hostile client.
pub const MAX_PAYLOAD: usize = 64 * 1024;

/// How long a secondary retries delivery while the primary is
/// still starting (mutex/lock taken, pipe/socket not yet up).
const FORWARD_RETRY: Duration = Duration::from_secs(2);
const FORWARD_INTERVAL: Duration = Duration::from_millis(50);

/// Outcome of [`acquire`].
pub enum Acquire {
    /// This process is the (only) instance; keep the guard
    /// alive for the process lifetime and poll it for forwarded
    /// payloads.
    Primary(Instance),
    /// Another instance already holds the guard. Forward the
    /// launch request with [`forward`], then exit.
    Secondary,
    /// The guard could not be set up; run without one
    /// (fail-open, see module docs).
    Unavailable,
}

/// The primary instance's guard + inbox of forwarded payloads.
pub struct Instance {
    rx: Receiver<String>,
    _guard: Guard,
}

impl Instance {
    /// Drain payloads forwarded by secondary launches since the
    /// last call. Non-blocking.
    pub fn poll(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(payload) = self.rx.try_recv() {
            out.push(payload);
        }
        out
    }
}

/// Held only for its `Drop` (releases the lock/mutex).
#[allow(dead_code)]
enum Guard {
    #[cfg(unix)]
    Unix(unix_impl::UnixGuard),
    #[cfg(windows)]
    Windows(win_impl::WinGuard),
    #[cfg(not(any(unix, windows)))]
    None,
}

/// Try to become the primary instance for `key`.
pub fn acquire(key: &str) -> Acquire {
    let key = sanitize_key(key);
    #[cfg(unix)]
    {
        unix_impl::acquire(&key)
    }
    #[cfg(windows)]
    {
        win_impl::acquire(&key)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = key;
        Acquire::Unavailable
    }
}

/// Deliver `payload` to the primary instance for `key`,
/// retrying briefly while it starts up. Returns whether the
/// payload was delivered. On Windows a failed delivery still
/// tries to focus the existing window directly.
pub fn forward(key: &str, payload: &str) -> bool {
    if payload.len() > MAX_PAYLOAD {
        return false;
    }
    let key = sanitize_key(key);
    #[cfg(unix)]
    {
        unix_impl::forward(&key, payload)
    }
    #[cfg(windows)]
    {
        win_impl::forward(&key, payload)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (key, payload);
        false
    }
}

/// Keys end up in mutex/pipe names and file names; keep only
/// characters that are safe in all of them.
fn sanitize_key(key: &str) -> String {
    let mut out: String = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(64)
        .collect();
    if out.is_empty() {
        out.push_str("default");
    }
    out
}

// ---------------------------------------------------------------------------
// Unix: flock lockfile + Unix socket
// ---------------------------------------------------------------------------

#[cfg(unix)]
mod unix_impl {
    use super::*;
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Write};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::os::unix::io::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{channel, Sender};

    // Direct libc FFI (the platform crate links libc anyway via
    // std; no `libc` crate). flock is the BSD advisory lock,
    // available on Linux and macOS with identical semantics.
    extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
        fn getuid() -> u32;
    }
    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;
    #[cfg(target_os = "macos")]
    const EWOULDBLOCK: i32 = 35;
    #[cfg(not(target_os = "macos"))]
    const EWOULDBLOCK: i32 = 11; // == EAGAIN on Linux

    pub struct UnixGuard {
        /// Held open for the process lifetime; closing it (drop
        /// or process death) releases the flock.
        _lock: File,
        socket_path: PathBuf,
    }

    impl Drop for UnixGuard {
        fn drop(&mut self) {
            // Best effort: a leftover socket file is unlinked by
            // the next primary once it holds the lock.
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }

    /// Runtime dir for the lockfile/socket: per-user, per-login
    /// session, tmpfs-backed where the OS provides one.
    fn runtime_dir() -> PathBuf {
        runtime_dir_from(
            std::env::var("XDG_RUNTIME_DIR").ok().as_deref(),
            std::env::var("TMPDIR").ok().as_deref(),
        )
    }

    fn runtime_dir_from(xdg_runtime: Option<&str>, tmpdir: Option<&str>) -> PathBuf {
        // XDG_RUNTIME_DIR is Linux; TMPDIR is the per-user dir
        // on macOS. Both must be absolute to be trusted (a
        // relative value would make the guard cwd-dependent).
        for candidate in [xdg_runtime, tmpdir].into_iter().flatten() {
            let path = Path::new(candidate);
            if path.is_absolute() {
                return path.to_path_buf();
            }
        }
        PathBuf::from("/tmp")
    }

    /// Lockfile + socket paths for `key` under `dir`. The uid is
    /// part of the name so the shared-`/tmp` fallback cannot
    /// collide between users.
    fn paths(dir: &Path, key: &str) -> (PathBuf, PathBuf) {
        let uid = unsafe { getuid() };
        let lock = dir.join(format!("crabbyfiles-{uid}-{key}.lock"));
        let mut socket = dir.join(format!("crabbyfiles-{uid}-{key}.sock"));
        // sockaddr_un.sun_path is 108 bytes on Linux, 104 on
        // macOS, including the NUL. A deep runtime dir (long
        // username, nested TMPDIR) can exceed it; fall back to a
        // short /tmp path. Deterministic in (key, uid), so the
        // secondary computes the same socket path.
        if socket.as_os_str().len() >= 100 {
            socket = PathBuf::from(format!("/tmp/crabbyfiles-{uid}-{key}.sock"));
        }
        (lock, socket)
    }

    pub fn acquire(key: &str) -> Acquire {
        acquire_in(&runtime_dir(), key)
    }

    fn acquire_in(dir: &Path, key: &str) -> Acquire {
        let (lock_path, socket_path) = paths(dir, key);
        let mut lock = match OpenOptions::new()
            .create(true)
            .write(true)
            .mode(0o600)
            .open(&lock_path)
        {
            Ok(file) => file,
            Err(err) => {
                eprintln!(
                    "crabbyfiles: single-instance lockfile {}: {err}; continuing without guard",
                    lock_path.display()
                );
                return Acquire::Unavailable;
            }
        };
        if unsafe { flock(lock.as_raw_fd(), LOCK_EX | LOCK_NB) } != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(EWOULDBLOCK) {
                return Acquire::Secondary;
            }
            eprintln!(
                "crabbyfiles: flock {}: {err}; continuing without guard",
                lock_path.display()
            );
            return Acquire::Unavailable;
        }
        // Primary. Record our pid for debugging (not used for
        // liveness — the flock is the truth).
        let _ = lock.set_len(0);
        let _ = writeln!(lock, "{}", std::process::id());
        // Any socket file here is stale: a live primary would
        // still hold the lock we just took.
        let _ = std::fs::remove_file(&socket_path);
        let listener = match UnixListener::bind(&socket_path) {
            Ok(listener) => listener,
            Err(err) => {
                eprintln!(
                    "crabbyfiles: single-instance socket {}: {err}; continuing without guard",
                    socket_path.display()
                );
                // Dropping `lock` releases the flock, so later
                // launches fail open the same way instead of
                // forwarding into the void and exiting.
                return Acquire::Unavailable;
            }
        };
        let _ = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600));
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("crabby-single-instance".into())
            .spawn(move || accept_loop(listener, tx))
            .ok();
        Acquire::Primary(Instance {
            rx,
            _guard: Guard::Unix(UnixGuard {
                _lock: lock,
                socket_path,
            }),
        })
    }

    fn accept_loop(listener: UnixListener, tx: Sender<String>) {
        for stream in listener.incoming() {
            match stream {
                Ok(stream) => {
                    let tx = tx.clone();
                    // One thread per connection so a client that
                    // connects and stalls cannot block later
                    // launches (bounded by the read timeout).
                    std::thread::spawn(move || handle(stream, tx));
                }
                // Transient accept errors (EMFILE etc.) should not
                // kill the guard for the process lifetime.
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    fn handle(mut stream: UnixStream, tx: Sender<String>) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut buf = Vec::new();
        if Read::by_ref(&mut stream)
            .take((MAX_PAYLOAD + 1) as u64)
            .read_to_end(&mut buf)
            .is_err()
        {
            return;
        }
        if buf.len() > MAX_PAYLOAD {
            return;
        }
        if let Ok(payload) = String::from_utf8(buf) {
            let _ = tx.send(payload);
        }
    }

    pub fn forward(key: &str, payload: &str) -> bool {
        forward_in(&runtime_dir(), key, payload)
    }

    fn forward_in(dir: &Path, key: &str, payload: &str) -> bool {
        let (_, socket_path) = paths(dir, key);
        let deadline = std::time::Instant::now() + FORWARD_RETRY;
        loop {
            match UnixStream::connect(&socket_path) {
                Ok(mut stream) => {
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    return stream.write_all(payload.as_bytes()).is_ok()
                        && stream.shutdown(std::net::Shutdown::Write).is_ok();
                }
                Err(_) => {
                    // Primary holds the lock but may not have
                    // bound the socket yet (still starting), or
                    // the socket file is momentarily stale during
                    // a primary restart. Retry briefly.
                    if std::time::Instant::now() >= deadline {
                        return false;
                    }
                    std::thread::sleep(FORWARD_INTERVAL);
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::{AtomicUsize, Ordering};

        fn temp_dir(tag: &str) -> PathBuf {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "crabby-si-test-{}-{tag}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn poll_until(instance: &mut Instance, want: usize) -> Vec<String> {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut got = Vec::new();
            while got.len() < want && std::time::Instant::now() < deadline {
                got.extend(instance.poll());
                if got.len() < want {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            got
        }

        #[test]
        fn runtime_dir_precedence() {
            assert_eq!(
                runtime_dir_from(Some("/run/user/1000"), Some("/tmp/x")),
                PathBuf::from("/run/user/1000")
            );
            assert_eq!(
                runtime_dir_from(None, Some("/var/folders/xx/T/")),
                PathBuf::from("/var/folders/xx/T/")
            );
            // Relative values are not trusted.
            assert_eq!(
                runtime_dir_from(Some("relative"), None),
                PathBuf::from("/tmp")
            );
            assert_eq!(runtime_dir_from(None, None), PathBuf::from("/tmp"));
        }

        #[test]
        fn socket_path_falls_back_when_too_long() {
            let deep = PathBuf::from(format!("/tmp/{}", "a".repeat(120)));
            let (lock, socket) = paths(&deep, "abc123");
            assert!(lock.starts_with(&deep));
            assert_eq!(socket.parent(), Some(Path::new("/tmp")), "{socket:?}");
            assert!(socket.as_os_str().len() < 100);
            // Short dirs keep both files together.
            let (lock, socket) = paths(Path::new("/run/user/1000"), "abc123");
            assert_eq!(lock.parent(), socket.parent());
        }

        #[test]
        fn second_acquire_is_secondary_until_primary_drops() {
            let dir = temp_dir("lock");
            let primary = match acquire_in(&dir, "k-lock") {
                Acquire::Primary(instance) => instance,
                _ => panic!("first acquire must be primary"),
            };
            // flock conflicts across open file descriptions even
            // within one process, mirroring a second launch.
            assert!(matches!(acquire_in(&dir, "k-lock"), Acquire::Secondary));
            // A different key (portable install / other profile)
            // is an independent instance.
            let other = acquire_in(&dir, "k-lock2");
            assert!(matches!(other, Acquire::Primary(_)));
            drop(other);
            // Releasing the primary frees the lock: the next
            // launch becomes primary again (no stale state).
            drop(primary);
            assert!(matches!(acquire_in(&dir, "k-lock"), Acquire::Primary(_)));
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn stale_socket_file_does_not_block_primary() {
            let dir = temp_dir("stale");
            // Simulate a crashed primary: socket file left behind,
            // lock free.
            let (_, socket) = paths(&dir, "k-stale");
            std::fs::write(&socket, b"stale").unwrap();
            let mut primary = match acquire_in(&dir, "k-stale") {
                Acquire::Primary(instance) => instance,
                _ => panic!("stale socket must not block becoming primary"),
            };
            assert!(forward_in(&dir, "k-stale", "hello"));
            assert_eq!(poll_until(&mut primary, 1), vec!["hello".to_string()]);
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn forward_roundtrip_and_bad_payloads_dropped() {
            let dir = temp_dir("roundtrip");
            let mut primary = match acquire_in(&dir, "k-round") {
                Acquire::Primary(instance) => instance,
                _ => panic!("first acquire must be primary"),
            };
            assert!(forward_in(&dir, "k-round", "open\t/some/folder"));
            assert!(forward_in(&dir, "k-round", ""));
            // Per-connection reader threads may deliver out of
            // order; tab order for near-simultaneous launches is
            // not guaranteed.
            let mut got = poll_until(&mut primary, 2);
            got.sort();
            assert_eq!(got, vec![String::new(), "open\t/some/folder".to_string()]);
            // Oversize and non-UTF8 payloads from a raw client are
            // dropped, and the server keeps serving afterwards.
            let (_, socket) = paths(&dir, "k-round");
            for junk in [vec![b'x'; MAX_PAYLOAD + 1], vec![0xff, 0xfe]] {
                let mut stream = UnixStream::connect(&socket).unwrap();
                // Server stops reading at the cap and closes, so
                // the oversize write may legitimately EPIPE.
                let _ = stream.write_all(&junk);
                let _ = stream.shutdown(std::net::Shutdown::Write);
            }
            assert!(forward_in(&dir, "k-round", "after-junk"));
            assert_eq!(poll_until(&mut primary, 1), vec!["after-junk".to_string()]);
            // Nothing left over.
            std::thread::sleep(Duration::from_millis(50));
            assert!(primary.poll().is_empty());
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn forward_without_primary_fails() {
            let dir = temp_dir("nobody");
            // Shorten the retry for the test by pointing at a dir
            // with no socket: delivery must report failure, not
            // hang or panic. (Takes FORWARD_RETRY.)
            assert!(!forward_in(&dir, "k-nobody", "hello"));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

// ---------------------------------------------------------------------------
// Windows: named mutex + named pipe
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::mpsc::{channel, Sender};

    type Handle = *mut c_void;

    const ERROR_ALREADY_EXISTS: u32 = 183;
    const ERROR_PIPE_BUSY: u32 = 231;
    const ERROR_PIPE_CONNECTED: u32 = 535;
    const PIPE_ACCESS_INBOUND: u32 = 0x0000_0001;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
    const PIPE_UNLIMITED_INSTANCES: u32 = 255;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const SW_RESTORE: i32 = 9;
    /// `AllowSetForegroundWindow` sentinel: any process may set
    /// the foreground window (the primary, when our payload lands).
    const ASFW_ANY: u32 = u32::MAX;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attrs: *mut c_void, initial_owner: i32, name: *const u16) -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
        fn GetLastError() -> u32;
        fn CreateNamedPipeW(
            name: *const u16,
            open_mode: u32,
            pipe_mode: u32,
            max_instances: u32,
            out_buffer: u32,
            in_buffer: u32,
            default_timeout: u32,
            attrs: *mut c_void,
        ) -> Handle;
        fn ConnectNamedPipe(pipe: Handle, overlapped: *mut c_void) -> i32;
        fn ReadFile(
            file: Handle,
            buffer: *mut c_void,
            bytes_to_read: u32,
            bytes_read: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn WriteFile(
            file: Handle,
            buffer: *const c_void,
            bytes_to_write: u32,
            bytes_written: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn FlushFileBuffers(file: Handle) -> i32;
        fn CreateFileW(
            file_name: *const u16,
            desired_access: u32,
            share_mode: u32,
            attrs: *mut c_void,
            creation_disposition: u32,
            flags: u32,
            template: Handle,
        ) -> Handle;
        fn WaitNamedPipeW(name: *const u16, timeout: u32) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn AllowSetForegroundWindow(process_id: u32) -> i32;
        fn FindWindowW(class_name: *const u16, window_name: *const u16) -> Handle;
        fn IsIconic(hwnd: Handle) -> i32;
        fn ShowWindow(hwnd: Handle, cmd_show: i32) -> i32;
        fn BringWindowToTop(hwnd: Handle) -> i32;
        fn SetForegroundWindow(hwnd: Handle) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn invalid(handle: Handle) -> bool {
        handle.is_null() || handle == usize::MAX as Handle
    }

    /// `Local\` scopes the mutex to the logon session (an RDP
    /// session gets its own instance, as it should).
    fn mutex_name(key: &str) -> String {
        format!(r"Local\CrabbyFiles-{key}")
    }

    fn pipe_name(key: &str) -> String {
        format!(r"\\.\pipe\CrabbyFiles-{key}")
    }

    pub struct WinGuard {
        /// Mutex handle held open for the process lifetime;
        /// closing it (drop or process death) frees the name.
        mutex: usize,
    }

    impl Drop for WinGuard {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.mutex as Handle);
            }
        }
    }

    fn create_pipe(key: &str) -> Handle {
        let name = wide(&pipe_name(key));
        unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_INBOUND,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                0,
                (MAX_PAYLOAD + 1) as u32,
                0,
                ptr::null_mut(),
            )
        }
    }

    pub fn acquire(key: &str) -> Acquire {
        let name = wide(&mutex_name(key));
        let mutex = unsafe { CreateMutexW(ptr::null_mut(), 0, name.as_ptr()) };
        if invalid(mutex) {
            eprintln!(
                "crabbyfiles: single-instance mutex failed (error {}); continuing without guard",
                unsafe { GetLastError() }
            );
            return Acquire::Unavailable;
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                CloseHandle(mutex);
            }
            return Acquire::Secondary;
        }
        // Primary. Create the first pipe instance synchronously
        // so a pipe failure fails open here (releasing the
        // mutex) instead of leaving secondaries forwarding into
        // the void and exiting.
        let pipe = create_pipe(key);
        if invalid(pipe) {
            eprintln!(
                "crabbyfiles: single-instance pipe failed (error {}); continuing without guard",
                unsafe { GetLastError() }
            );
            unsafe {
                CloseHandle(mutex);
            }
            return Acquire::Unavailable;
        }
        let (tx, rx) = channel();
        let key = key.to_string();
        let pipe = pipe as usize; // handles travel as usize (Send)
        let spawned = std::thread::Builder::new()
            .name("crabby-single-instance".into())
            .spawn(move || server_loop(pipe, key, tx));
        if spawned.is_err() {
            unsafe {
                CloseHandle(pipe as Handle);
                CloseHandle(mutex);
            }
            return Acquire::Unavailable;
        }
        Acquire::Primary(Instance {
            rx,
            _guard: Guard::Windows(WinGuard {
                mutex: mutex as usize,
            }),
        })
    }

    fn server_loop(first_pipe: usize, key: String, tx: Sender<String>) {
        let mut pipe = first_pipe as Handle;
        loop {
            // Blocks until a secondary connects. A client that
            // connected between CreateNamedPipe and here reports
            // ERROR_PIPE_CONNECTED, which is also success.
            let connected = unsafe { ConnectNamedPipe(pipe, ptr::null_mut()) } != 0
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            if connected {
                let tx = tx.clone();
                let connected_pipe = pipe as usize;
                // Reader thread per connection: a stalled client
                // cannot block the next launch.
                std::thread::spawn(move || read_payload(connected_pipe, tx));
            } else {
                unsafe {
                    CloseHandle(pipe);
                }
            }
            pipe = create_pipe(&key);
            if invalid(pipe) {
                // Guard degraded: mutex still held, secondaries
                // will fail delivery and focus us instead.
                return;
            }
        }
    }

    fn read_payload(pipe: usize, tx: Sender<String>) {
        let pipe = pipe as Handle;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let mut read = 0u32;
            let ok = unsafe {
                ReadFile(
                    pipe,
                    chunk.as_mut_ptr() as *mut c_void,
                    chunk.len() as u32,
                    &mut read,
                    ptr::null_mut(),
                )
            };
            if ok == 0 || read == 0 {
                break; // EOF (ERROR_BROKEN_PIPE) or error
            }
            buf.extend_from_slice(&chunk[..read as usize]);
            if buf.len() > MAX_PAYLOAD {
                break;
            }
        }
        unsafe {
            CloseHandle(pipe);
        }
        if buf.len() <= MAX_PAYLOAD {
            if let Ok(payload) = String::from_utf8(buf) {
                let _ = tx.send(payload);
            }
        }
    }

    pub fn forward(key: &str, payload: &str) -> bool {
        unsafe {
            // Let the primary raise itself when the payload
            // arrives; a background process normally may not.
            AllowSetForegroundWindow(ASFW_ANY);
        }
        let name = wide(&pipe_name(key));
        let deadline = std::time::Instant::now() + FORWARD_RETRY;
        loop {
            let pipe = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    GENERIC_WRITE,
                    0,
                    ptr::null_mut(),
                    OPEN_EXISTING,
                    0,
                    ptr::null_mut(),
                )
            };
            if !invalid(pipe) {
                let mut written_total = 0usize;
                let mut ok = true;
                while written_total < payload.len() {
                    let mut written = 0u32;
                    let result = unsafe {
                        WriteFile(
                            pipe,
                            payload.as_ptr().add(written_total) as *const c_void,
                            (payload.len() - written_total) as u32,
                            &mut written,
                            ptr::null_mut(),
                        )
                    };
                    if result == 0 || written == 0 {
                        ok = false;
                        break;
                    }
                    written_total += written as usize;
                }
                unsafe {
                    FlushFileBuffers(pipe);
                    CloseHandle(pipe);
                }
                return ok;
            }
            // ERROR_FILE_NOT_FOUND: primary still starting (mutex
            // taken, pipe not created yet) or between pipe
            // instances. ERROR_PIPE_BUSY: instance exists but a
            // client is already connected; wait for the next.
            if unsafe { GetLastError() } == ERROR_PIPE_BUSY {
                unsafe {
                    WaitNamedPipeW(name.as_ptr(), 500);
                }
            }
            if std::time::Instant::now() >= deadline {
                focus_existing_window();
                return false;
            }
            std::thread::sleep(FORWARD_INTERVAL);
        }
    }

    /// Delivery failed but a primary exists (mutex said so):
    /// at least raise its window. Class name matches
    /// `windows::WinWindow`; with several profiles running this
    /// may raise another profile's window, which is why it is
    /// only a fallback — the normal path lets the correct
    /// primary focus itself.
    fn focus_existing_window() {
        let class = wide("CrabbyFilesWindow");
        unsafe {
            let hwnd = FindWindowW(class.as_ptr(), ptr::null());
            if !hwnd.is_null() {
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                BringWindowToTop(hwnd);
                SetForegroundWindow(hwnd);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_key_keeps_names_safe() {
        assert_eq!(sanitize_key("abc123-_XYZ"), "abc123-_XYZ");
        assert_eq!(sanitize_key(r"C:\Users\a b\crabby"), "C--Users-a-b-crabby");
        assert_eq!(sanitize_key(""), "default");
        assert_eq!(sanitize_key(&"x".repeat(100)).len(), 64);
    }
}
