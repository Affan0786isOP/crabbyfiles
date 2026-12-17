//! Windows process sampler for Task Manager: one
//! `NtQuerySystemInformation(SystemProcessInformation)` call
//! enumerates every process with pid/ppid, image name, CPU times,
//! working set / private bytes, thread and handle counts, session
//! and cumulative I/O counters — the rows the suspend/resume and
//! priority machinery in [`crate::process_control`] acts on.
//! Per-core CPU times come from the same API
//! (`SystemProcessorPerformanceInformation`), physical/pagefile
//! totals from `GlobalMemoryStatusEx`, uptime from
//! `GetTickCount64`.
//!
//! Why NT rather than Toolhelp32: `PROCESSENTRY32W` carries only
//! pid/ppid/threads/base-priority/image name, so CPU, memory and
//! handle counts would need a per-process `OpenProcess` +
//! `GetProcessTimes`/`GetProcessMemoryInfo`/
//! `GetProcessHandleCount` round-trip that fails outright for
//! protected/other-session processes. The NT snapshot needs no
//! per-process handle and lists protected processes too. The
//! price is an undocumented (but decades-stable) record layout,
//! so the parser below is pure, bounds-checked field-by-field,
//! compiled and unit-tested on every OS with synthetic buffers,
//! and refuses malformed input with an error instead of
//! inventing rows. Only the FFI that fills the buffer is
//! `cfg(windows)`; off Windows sampling refuses honestly.
//!
//! Nothing here has run on real Windows yet: evidence is the
//! synthetic-buffer tests plus a windows-gnu compile check.

use crate::process_control::ProcessIoCounters;

/// `SYSTEM_INFORMATION_CLASS::SystemProcessInformation`.
pub const SYSTEM_PROCESS_INFORMATION: u32 = 5;
/// `SYSTEM_INFORMATION_CLASS::SystemProcessorPerformanceInformation`.
pub const SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION: u32 = 8;
/// NTSTATUS returned when the output buffer is too small; the
/// caller grows it (the API reports the needed length) and retries.
pub const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;
/// Hard cap on the snapshot buffer, so a corrupt length report
/// cannot make us allocate unboundedly. Real snapshots are a few
/// MiB even with thousands of processes.
pub const MAX_SNAPSHOT_BYTES: usize = 256 * 1024 * 1024;

/// One process from a `SystemProcessInformation` snapshot.
/// Times are cumulative 100 ns units since process start, as the
/// kernel reports them; byte counts are bytes (not KiB).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowsProcessSample {
    pub pid: u32,
    pub ppid: u32,
    /// Image name only (`explorer.exe`), never a path or command
    /// line — that is all this API reports. Empty for the System
    /// Idle Process (pid 0).
    pub name: String,
    pub user_time_100ns: u64,
    pub kernel_time_100ns: u64,
    /// Resident working set.
    pub working_set_bytes: u64,
    /// Private committed bytes (`PrivatePageCount`).
    pub private_bytes: u64,
    pub virtual_bytes: u64,
    pub threads: u32,
    pub handles: u32,
    pub session_id: u32,
    /// `KPRIORITY` base priority (not the priority *class*;
    /// `GetPriorityClass` in `process_control` owns that).
    pub base_priority: i32,
    /// Threads in `Waiting` with a suspended wait reason, when
    /// the thread records fit inside the entry. `None` when the
    /// entry is too short to hold them — unknown, never guessed.
    /// `suspended_threads == Some(threads)` (and threads > 0) is
    /// what "this process is suspended" means on Windows.
    pub suspended_threads: Option<u32>,
    /// Threads in the `Running` state, same availability rule.
    pub running_threads: Option<u32>,
    /// Cumulative I/O counters (all I/O, not disk alone — see
    /// [`ProcessIoCounters`]).
    pub io: ProcessIoCounters,
}

impl WindowsProcessSample {
    pub fn cpu_time_100ns(&self) -> u64 {
        self.user_time_100ns.saturating_add(self.kernel_time_100ns)
    }

    /// CPU time in 100 Hz ticks, the unit Task Manager's
    /// cross-platform model uses (`CLK_TCK` on Linux), so CPU%
    /// deltas work identically on both samplers.
    pub fn cpu_ticks_100hz(&self) -> u64 {
        self.cpu_time_100ns() / 100_000
    }

    /// Every thread suspended (see `suspended_threads`).
    pub fn is_suspended(&self) -> bool {
        self.threads > 0 && self.suspended_threads == Some(self.threads)
    }
}

/// One core from `SystemProcessorPerformanceInformation`.
/// `kernel_time_100ns` *includes* idle time (documented NT
/// behaviour), so total = kernel + user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowsCpuSample {
    pub idle_time_100ns: u64,
    pub kernel_time_100ns: u64,
    pub user_time_100ns: u64,
}

impl WindowsCpuSample {
    pub fn total_100ns(&self) -> u64 {
        self.kernel_time_100ns.saturating_add(self.user_time_100ns)
    }
}

/// Physical/pagefile totals from `GlobalMemoryStatusEx`.
/// "Pagefile" is the commit limit backing store, not swap in the
/// Unix sense; callers label it as what it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowsMemoryStatus {
    pub total_phys_bytes: u64,
    pub avail_phys_bytes: u64,
    pub total_pagefile_bytes: u64,
    pub avail_pagefile_bytes: u64,
}

/// A whole Windows sample. `processes` is the point; the rest is
/// best-effort context and stays `None`/empty when its query
/// fails, rather than failing the process list with it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowsSystemSample {
    pub processes: Vec<WindowsProcessSample>,
    pub cores: Vec<WindowsCpuSample>,
    pub memory: Option<WindowsMemoryStatus>,
    pub uptime_secs: Option<u64>,
}

// ---- record layout ----
//
// SYSTEM_PROCESS_INFORMATION field offsets. The prefix through
// KernelTime is identical; everything after the UNICODE_STRING
// ImageName shifts with pointer size. These are the long-stable
// ntddk/phnt layouts; the parser validates every read against
// the buffer, so a layout surprise degrades to an error, not UB.

struct Layout {
    header_len: usize,
    thread_len: usize,
    image_name: usize, // UNICODE_STRING: u16 len, u16 max, ptr buffer
    base_priority: usize,
    pid: usize,
    ppid: usize,
    handle_count: usize,
    session_id: usize,
    virtual_size: usize,
    working_set: usize,
    private_bytes: usize,
    io_counters: usize, // six i64 in IO_COUNTERS order
    thread_state: usize,
    thread_wait_reason: usize,
}

fn layout(ptr_size: usize) -> Option<Layout> {
    match ptr_size {
        8 => Some(Layout {
            header_len: 256,
            thread_len: 80,
            image_name: 56,
            base_priority: 72,
            pid: 80,
            ppid: 88,
            handle_count: 96,
            session_id: 100,
            virtual_size: 120,
            working_set: 144,
            private_bytes: 200,
            io_counters: 208,
            thread_state: 68,
            thread_wait_reason: 72,
        }),
        4 => Some(Layout {
            header_len: 184,
            thread_len: 60,
            image_name: 56,
            base_priority: 64,
            pid: 68,
            ppid: 72,
            handle_count: 76,
            session_id: 80,
            virtual_size: 92,
            working_set: 104,
            private_bytes: 132,
            io_counters: 136,
            thread_state: 52,
            thread_wait_reason: 56,
        }),
        _ => None,
    }
}

// Fixed offsets shared by both layouts.
const OFF_NEXT_ENTRY: usize = 0;
const OFF_THREAD_COUNT: usize = 4;
const OFF_USER_TIME: usize = 40;
const OFF_KERNEL_TIME: usize = 48;

fn read_u16(buf: &[u8], off: usize) -> Option<u16> {
    buf.get(off..off + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}
fn read_u32(buf: &[u8], off: usize) -> Option<u32> {
    buf.get(off..off + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}
fn read_i32(buf: &[u8], off: usize) -> Option<i32> {
    read_u32(buf, off).map(|v| v as i32)
}
fn read_u64(buf: &[u8], off: usize) -> Option<u64> {
    buf.get(off..off + 8)
        .map(|b| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
}
/// Pointer-sized field (HANDLE / SIZE_T), widened to u64.
fn read_ptr(buf: &[u8], off: usize, ptr_size: usize) -> Option<u64> {
    match ptr_size {
        8 => read_u64(buf, off),
        4 => read_u32(buf, off).map(u64::from),
        _ => None,
    }
}
/// LARGE_INTEGER time/counter: negative values are corrupt (or
/// the idle process's accounting quirks); clamp to 0 rather than
/// wrapping into a huge cumulative total.
fn read_time(buf: &[u8], off: usize) -> Option<u64> {
    read_u64(buf, off).map(|v| (v as i64).max(0) as u64)
}

/// Parse a `SystemProcessInformation` buffer.
///
/// `base_addr` is the address the buffer occupied when the kernel
/// filled it: `ImageName.Buffer` is an absolute pointer into the
/// buffer, so it is rebased against `base_addr` and must land
/// inside `buf`. `ptr_size` is the pointer size of the process
/// that produced the buffer (8 on 64-bit Windows, 4 on 32-bit);
/// anything else is refused.
///
/// Structural corruption (truncated header, a `NextEntryOffset`
/// that does not strictly advance inside the buffer, a name
/// pointer outside it, a pid that does not fit u32) is an `Err`
/// for the whole parse: a half-trusted process list with wrong
/// pids is worse than an honest "sampler failed" in a tool whose
/// next step is suspend/kill.
pub fn parse_system_process_information(
    buf: &[u8],
    base_addr: u64,
    ptr_size: usize,
) -> Result<Vec<WindowsProcessSample>, String> {
    let lay = layout(ptr_size)
        .ok_or_else(|| format!("unsupported pointer size {ptr_size} for process snapshot"))?;
    if buf.is_empty() {
        return Err("empty process snapshot buffer".into());
    }
    let mut out = Vec::new();
    let mut off = 0usize;
    loop {
        let entry = buf
            .get(off..)
            .ok_or_else(|| format!("process entry at offset {off} outside snapshot"))?;
        if entry.len() < lay.header_len {
            return Err(format!(
                "process entry at offset {off} truncated: {} bytes, need {}",
                entry.len(),
                lay.header_len
            ));
        }
        let bad = |what: &str| format!("process entry at offset {off}: unreadable {what}");
        let next = read_u32(entry, OFF_NEXT_ENTRY).ok_or_else(|| bad("NextEntryOffset"))?;
        let threads = read_u32(entry, OFF_THREAD_COUNT).ok_or_else(|| bad("NumberOfThreads"))?;
        let pid64 = read_ptr(entry, lay.pid, ptr_size).ok_or_else(|| bad("UniqueProcessId"))?;
        let ppid64 = read_ptr(entry, lay.ppid, ptr_size)
            .ok_or_else(|| bad("InheritedFromUniqueProcessId"))?;
        let pid = u32::try_from(pid64)
            .map_err(|_| format!("process entry at offset {off}: pid {pid64} does not fit u32"))?;
        let ppid = u32::try_from(ppid64).map_err(|_| {
            format!("process entry at offset {off}: parent pid {ppid64} does not fit u32")
        })?;

        // ImageName: UNICODE_STRING { u16 Length (bytes), u16
        // MaximumLength, [pad], PWSTR Buffer }.
        let name_len = read_u16(entry, lay.image_name).ok_or_else(|| bad("ImageName.Length"))?;
        let name_ptr_off = lay.image_name + if ptr_size == 8 { 8 } else { 4 };
        let name_ptr =
            read_ptr(entry, name_ptr_off, ptr_size).ok_or_else(|| bad("ImageName.Buffer"))?;
        let name = if name_len == 0 {
            String::new()
        } else {
            if !name_len.is_multiple_of(2) {
                return Err(format!(
                    "process entry at offset {off}: odd ImageName length {name_len}"
                ));
            }
            let start = name_ptr.checked_sub(base_addr).ok_or_else(|| {
                format!("process entry at offset {off}: ImageName pointer below snapshot base")
            })?;
            let start = usize::try_from(start).map_err(|_| {
                format!("process entry at offset {off}: ImageName pointer outside snapshot")
            })?;
            let bytes = buf.get(start..start + name_len as usize).ok_or_else(|| {
                format!("process entry at offset {off}: ImageName outside snapshot buffer")
            })?;
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            // Lossy: a lone surrogate in an image name should not
            // sink the whole snapshot; the pid is what actions use.
            String::from_utf16_lossy(&units)
        };

        // Thread records follow the header inside this entry.
        // Only trust them when they all fit before the next entry
        // (or the end of the buffer for the last one).
        let entry_len = if next == 0 {
            entry.len()
        } else {
            next as usize
        };
        let threads_bytes = (threads as usize).saturating_mul(lay.thread_len);
        let (suspended_threads, running_threads) =
            if lay.header_len + threads_bytes <= entry_len.min(entry.len()) {
                let (mut suspended, mut running) = (0u32, 0u32);
                for i in 0..threads as usize {
                    let t = lay.header_len + i * lay.thread_len;
                    let state = read_u32(entry, t + lay.thread_state).unwrap_or(u32::MAX);
                    let reason = read_u32(entry, t + lay.thread_wait_reason).unwrap_or(u32::MAX);
                    // KTHREAD_STATE: Running=2, Waiting=5.
                    // KWAIT_REASON: Suspended=5, WrSuspended=12.
                    if state == 2 {
                        running += 1;
                    } else if state == 5 && matches!(reason, 5 | 12) {
                        suspended += 1;
                    }
                }
                (Some(suspended), Some(running))
            } else {
                (None, None)
            };

        let mut io_raw = [0u64; 6];
        for (i, slot) in io_raw.iter_mut().enumerate() {
            *slot = read_time(entry, lay.io_counters + i * 8).ok_or_else(|| bad("I/O counters"))?;
        }

        out.push(WindowsProcessSample {
            pid,
            ppid,
            name,
            user_time_100ns: read_time(entry, OFF_USER_TIME).ok_or_else(|| bad("UserTime"))?,
            kernel_time_100ns: read_time(entry, OFF_KERNEL_TIME)
                .ok_or_else(|| bad("KernelTime"))?,
            working_set_bytes: read_ptr(entry, lay.working_set, ptr_size)
                .ok_or_else(|| bad("WorkingSetSize"))?,
            private_bytes: read_ptr(entry, lay.private_bytes, ptr_size)
                .ok_or_else(|| bad("PrivatePageCount"))?,
            virtual_bytes: read_ptr(entry, lay.virtual_size, ptr_size)
                .ok_or_else(|| bad("VirtualSize"))?,
            threads,
            handles: read_u32(entry, lay.handle_count).ok_or_else(|| bad("HandleCount"))?,
            session_id: read_u32(entry, lay.session_id).ok_or_else(|| bad("SessionId"))?,
            base_priority: read_i32(entry, lay.base_priority).ok_or_else(|| bad("BasePriority"))?,
            suspended_threads,
            running_threads,
            io: ProcessIoCounters::from_raw(io_raw),
        });

        if next == 0 {
            break;
        }
        let next = next as usize;
        // Must strictly advance past at least the header, stay
        // aligned, and land inside the buffer: anything else is
        // corruption that would loop or read garbage pids.
        if next < lay.header_len || !next.is_multiple_of(ptr_size) || off + next >= buf.len() {
            return Err(format!(
                "process entry at offset {off}: invalid NextEntryOffset {next} \
                 (snapshot {} bytes)",
                buf.len()
            ));
        }
        off += next;
        if out.len() > 1_000_000 {
            return Err("process snapshot claims over a million processes".into());
        }
    }
    Ok(out)
}

/// Parse a `SystemProcessorPerformanceInformation` buffer: an
/// array of 48-byte records (five i64 times + u32 interrupt
/// count + padding), one per logical processor. A trailing
/// partial record is corruption, not a core.
pub fn parse_processor_performance_information(
    buf: &[u8],
) -> Result<Vec<WindowsCpuSample>, String> {
    const RECORD: usize = 48;
    if buf.is_empty() || !buf.len().is_multiple_of(RECORD) {
        return Err(format!(
            "processor performance buffer is {} bytes, not a multiple of {RECORD}",
            buf.len()
        ));
    }
    let mut out = Vec::with_capacity(buf.len() / RECORD);
    for rec in buf.as_chunks::<RECORD>().0 {
        out.push(WindowsCpuSample {
            idle_time_100ns: read_time(rec, 0).unwrap_or(0),
            kernel_time_100ns: read_time(rec, 8).unwrap_or(0),
            user_time_100ns: read_time(rec, 16).unwrap_or(0),
        });
    }
    Ok(out)
}

/// Decode a `MEMORYSTATUSEX` (64 bytes: two u32 then seven u64).
pub fn parse_memory_status_ex(buf: &[u8]) -> Option<WindowsMemoryStatus> {
    if buf.len() < 64 {
        return None;
    }
    Some(WindowsMemoryStatus {
        total_phys_bytes: read_u64(buf, 8)?,
        avail_phys_bytes: read_u64(buf, 16)?,
        total_pagefile_bytes: read_u64(buf, 24)?,
        avail_pagefile_bytes: read_u64(buf, 32)?,
    })
}

/// Next buffer size for a length-mismatch retry: the API's
/// reported need when sane, else double; `None` past the cap.
pub fn next_snapshot_capacity(current: usize, reported_needed: u32) -> Option<usize> {
    let wanted = if reported_needed as usize > current {
        reported_needed as usize
    } else {
        current.saturating_mul(2)
    };
    // Slack: the process list can grow between the two calls.
    let wanted = wanted.saturating_add(64 * 1024);
    (wanted <= MAX_SNAPSHOT_BYTES).then_some(wanted)
}

/// Sample every process. Windows only; elsewhere an honest
/// refusal (Linux uses `/proc`, macOS has no sampler yet).
pub fn sample_windows_processes() -> Result<Vec<WindowsProcessSample>, String> {
    #[cfg(windows)]
    {
        win::processes()
    }
    #[cfg(not(windows))]
    {
        Err("Windows process sampler (NtQuerySystemInformation) is not \
             available on this platform"
            .into())
    }
}

/// Sample processes plus best-effort cores/memory/uptime.
/// Windows only; elsewhere an honest refusal.
pub fn sample_windows_system() -> Result<WindowsSystemSample, String> {
    #[cfg(windows)]
    {
        win::system()
    }
    #[cfg(not(windows))]
    {
        Err("Windows process sampler (NtQuerySystemInformation) is not \
             available on this platform"
            .into())
    }
}

#[cfg(windows)]
mod win {
    use super::{
        next_snapshot_capacity, parse_memory_status_ex, parse_processor_performance_information,
        parse_system_process_information, WindowsCpuSample, WindowsMemoryStatus,
        WindowsProcessSample, WindowsSystemSample, STATUS_INFO_LENGTH_MISMATCH,
        SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION, SYSTEM_PROCESS_INFORMATION,
    };
    use std::ffi::c_void;

    type Handle = *mut c_void;
    type Dword = u32;
    type Bool = i32;
    type NtStatus = i32;
    type NtQueryFn = unsafe extern "system" fn(u32, *mut c_void, u32, *mut u32) -> NtStatus;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(name: *const u16) -> Handle;
        fn GetProcAddress(module: Handle, name: *const u8) -> *mut c_void;
        fn GetLastError() -> Dword;
        fn GlobalMemoryStatusEx(status: *mut u8) -> Bool;
        fn GetTickCount64() -> u64;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Resolve `NtQuerySystemInformation` from ntdll.dll at call
    /// time (same pattern as `process_control`): a missing export
    /// is an honest error, never a load-time failure. The library
    /// handle is deliberately not freed; ntdll lives as long as
    /// the process.
    fn nt_query_fn() -> Result<NtQueryFn, String> {
        // SAFETY: NUL-terminated strings; a non-null result is
        // the NT export with the documented signature.
        unsafe {
            let ntdll = LoadLibraryW(wide("ntdll.dll").as_ptr());
            if ntdll.is_null() {
                return Err(format!(
                    "could not load ntdll.dll to resolve NtQuerySystemInformation: \
                     Windows error {}",
                    GetLastError()
                ));
            }
            let addr = GetProcAddress(ntdll, b"NtQuerySystemInformation\0".as_ptr());
            if addr.is_null() {
                return Err("NtQuerySystemInformation is not exported by ntdll.dll \
                     on this Windows version"
                    .into());
            }
            Ok(std::mem::transmute::<*mut c_void, NtQueryFn>(addr))
        }
    }

    /// Query one information class, growing the buffer while the
    /// kernel reports `STATUS_INFO_LENGTH_MISMATCH`. Returns the
    /// buffer and its base address (name pointers inside a
    /// process snapshot are absolute; the Vec must not move
    /// between the call and parsing, and it does not).
    fn query(class: u32, initial: usize) -> Result<Vec<u8>, String> {
        let f = nt_query_fn()?;
        let mut capacity = initial;
        loop {
            let mut buf = vec![0u8; capacity];
            let mut returned: u32 = 0;
            // SAFETY: buf is `capacity` writable bytes; returned
            // is a live u32. The kernel writes at most `capacity`.
            let status = unsafe {
                f(
                    class,
                    buf.as_mut_ptr() as *mut c_void,
                    capacity as u32,
                    &mut returned,
                )
            };
            if status >= 0 {
                buf.truncate((returned as usize).min(capacity));
                return Ok(buf);
            }
            if status == STATUS_INFO_LENGTH_MISMATCH {
                capacity = next_snapshot_capacity(capacity, returned).ok_or_else(|| {
                    format!(
                        "system information class {class} needs over {} MiB; refusing",
                        super::MAX_SNAPSHOT_BYTES / (1024 * 1024)
                    )
                })?;
                continue;
            }
            return Err(format!(
                "NtQuerySystemInformation(class {class}) failed: NTSTATUS 0x{:08X}",
                status as u32
            ));
        }
    }

    pub fn processes() -> Result<Vec<WindowsProcessSample>, String> {
        let buf = query(SYSTEM_PROCESS_INFORMATION, 1024 * 1024)?;
        parse_system_process_information(&buf, buf.as_ptr() as u64, std::mem::size_of::<usize>())
    }

    fn cores() -> Vec<WindowsCpuSample> {
        // 256 cores * 48 bytes fits the first try on any real
        // machine; query() grows if the kernel disagrees.
        query(SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION, 256 * 48)
            .and_then(|buf| parse_processor_performance_information(&buf))
            .unwrap_or_default()
    }

    fn memory() -> Option<WindowsMemoryStatus> {
        let mut buf = [0u8; 64];
        buf[0..4].copy_from_slice(&64u32.to_le_bytes()); // dwLength
                                                         // SAFETY: buf is exactly MEMORYSTATUSEX-sized and
                                                         // dwLength is set as the API requires.
        if unsafe { GlobalMemoryStatusEx(buf.as_mut_ptr()) } == 0 {
            return None;
        }
        parse_memory_status_ex(&buf)
    }

    pub fn system() -> Result<WindowsSystemSample, String> {
        Ok(WindowsSystemSample {
            processes: processes()?,
            cores: cores(),
            memory: memory(),
            // SAFETY: GetTickCount64 has no preconditions.
            uptime_secs: Some(unsafe { GetTickCount64() } / 1000),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x0000_7FF6_0000_0000;

    fn put_u16(buf: &mut [u8], off: usize, v: u16) {
        buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
    }
    fn put_u32(buf: &mut [u8], off: usize, v: u32) {
        buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn put_i32(buf: &mut [u8], off: usize, v: i32) {
        put_u32(buf, off, v as u32);
    }
    fn put_u64(buf: &mut [u8], off: usize, v: u64) {
        buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
    }
    fn put_ptr(buf: &mut [u8], off: usize, ptr_size: usize, v: u64) {
        if ptr_size == 8 {
            put_u64(buf, off, v);
        } else {
            put_u32(buf, off, v as u32);
        }
    }

    /// Build one synthetic entry at `off` in `buf`, name stored
    /// right after the thread records; returns entry length.
    #[allow(clippy::too_many_arguments)]
    fn entry(
        buf: &mut [u8],
        off: usize,
        ptr_size: usize,
        pid: u32,
        ppid: u32,
        name: &str,
        threads: &[(u32, u32)], // (state, wait_reason)
        next: bool,
    ) -> usize {
        let lay = layout(ptr_size).unwrap();
        let name_units: Vec<u16> = name.encode_utf16().collect();
        let name_off = off + lay.header_len + threads.len() * lay.thread_len;
        let total = lay.header_len + threads.len() * lay.thread_len + name_units.len() * 2;
        // Entries are pointer-aligned in the real buffer.
        let total = total.div_ceil(ptr_size) * ptr_size;
        let e = &mut buf[off..off + total];
        put_u32(e, OFF_NEXT_ENTRY, if next { total as u32 } else { 0 });
        put_u32(e, OFF_THREAD_COUNT, threads.len() as u32);
        put_u64(e, OFF_USER_TIME, 3_000_000); // 0.3 s
        put_u64(e, OFF_KERNEL_TIME, 2_000_000); // 0.2 s
        put_u16(e, lay.image_name, (name_units.len() * 2) as u16);
        put_u16(e, lay.image_name + 2, (name_units.len() * 2) as u16);
        let name_ptr_off = lay.image_name + if ptr_size == 8 { 8 } else { 4 };
        let base = if ptr_size == 8 { BASE } else { 0x1000_0000 };
        put_ptr(e, name_ptr_off, ptr_size, base + name_off as u64);
        put_i32(e, lay.base_priority, 8);
        put_ptr(e, lay.pid, ptr_size, pid as u64);
        put_ptr(e, lay.ppid, ptr_size, ppid as u64);
        put_u32(e, lay.handle_count, 321);
        put_u32(e, lay.session_id, 1);
        put_ptr(e, lay.virtual_size, ptr_size, 512 * 1024 * 1024);
        put_ptr(e, lay.working_set, ptr_size, 64 * 1024 * 1024);
        put_ptr(e, lay.private_bytes, ptr_size, 48 * 1024 * 1024);
        for i in 0..6 {
            put_u64(e, lay.io_counters + i * 8, (i as u64 + 1) * 1000);
        }
        for (i, (state, reason)) in threads.iter().enumerate() {
            let t = lay.header_len + i * lay.thread_len;
            put_u32(e, t + lay.thread_state, *state);
            put_u32(e, t + lay.thread_wait_reason, *reason);
        }
        for (i, u) in name_units.iter().enumerate() {
            put_u16(buf, name_off + i * 2, *u);
        }
        total
    }

    fn synthetic(ptr_size: usize) -> Vec<u8> {
        let mut buf = vec![0u8; 8192];
        // Idle (pid 0, no name), a running app, a fully suspended
        // app (both threads Waiting/Suspended + WrSuspended).
        let a = entry(&mut buf, 0, ptr_size, 0, 0, "", &[(5, 0)], true);
        let b = entry(
            &mut buf,
            a,
            ptr_size,
            4242,
            1000,
            "crabbyfiles.exe",
            &[(2, 0), (5, 6), (5, 5)],
            true,
        );
        let c = entry(
            &mut buf,
            a + b,
            ptr_size,
            777,
            4242,
            "suspended.exe",
            &[(5, 5), (5, 12)],
            false,
        );
        buf.truncate(a + b + c);
        buf
    }

    #[test]
    fn parses_64bit_snapshot() {
        let buf = synthetic(8);
        let rows = parse_system_process_information(&buf, BASE, 8).unwrap();
        assert_eq!(rows.len(), 3);

        assert_eq!(rows[0].pid, 0);
        assert_eq!(rows[0].name, "");

        let app = &rows[1];
        assert_eq!((app.pid, app.ppid), (4242, 1000));
        assert_eq!(app.name, "crabbyfiles.exe");
        assert_eq!(app.threads, 3);
        assert_eq!(app.handles, 321);
        assert_eq!(app.session_id, 1);
        assert_eq!(app.base_priority, 8);
        assert_eq!(app.working_set_bytes, 64 * 1024 * 1024);
        assert_eq!(app.private_bytes, 48 * 1024 * 1024);
        assert_eq!(app.virtual_bytes, 512 * 1024 * 1024);
        assert_eq!(app.cpu_time_100ns(), 5_000_000);
        assert_eq!(app.cpu_ticks_100hz(), 50);
        assert_eq!(app.running_threads, Some(1));
        assert_eq!(app.suspended_threads, Some(1));
        assert!(!app.is_suspended());
        assert_eq!(app.io.read_operations, 1000);
        assert_eq!(app.io.other_transfer_bytes, 6000);

        let frozen = &rows[2];
        assert_eq!(frozen.name, "suspended.exe");
        assert_eq!(frozen.suspended_threads, Some(2));
        assert!(frozen.is_suspended());
    }

    #[test]
    fn parses_32bit_snapshot() {
        let buf = synthetic(4);
        let rows = parse_system_process_information(&buf, 0x1000_0000, 4).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].pid, 4242);
        assert_eq!(rows[1].name, "crabbyfiles.exe");
        assert_eq!(rows[1].handles, 321);
        assert!(rows[2].is_suspended());
    }

    #[test]
    fn rejects_corrupt_snapshots() {
        // Empty / bad pointer size / truncated header.
        assert!(parse_system_process_information(&[], BASE, 8).is_err());
        assert!(parse_system_process_information(&[0u8; 512], BASE, 2).is_err());
        assert!(parse_system_process_information(&[0u8; 100], BASE, 8).is_err());

        // NextEntryOffset that does not advance past the header.
        let mut buf = synthetic(8);
        put_u32(&mut buf, OFF_NEXT_ENTRY, 8);
        let e = parse_system_process_information(&buf, BASE, 8).unwrap_err();
        assert!(e.contains("NextEntryOffset"), "{e}");

        // NextEntryOffset past the end of the buffer.
        let mut buf = synthetic(8);
        put_u32(&mut buf, OFF_NEXT_ENTRY, 1_000_000);
        assert!(parse_system_process_information(&buf, BASE, 8).is_err());

        // Name pointer outside the buffer (wrong base).
        let buf = synthetic(8);
        let e = parse_system_process_information(&buf, BASE + 0x10_0000, 8).unwrap_err();
        assert!(e.contains("ImageName"), "{e}");
    }

    #[test]
    fn thread_records_that_do_not_fit_are_unknown_not_guessed() {
        // Claim far more threads than the entry holds.
        let mut buf = synthetic(8);
        put_u32(&mut buf, OFF_THREAD_COUNT, 10_000);
        let rows = parse_system_process_information(&buf, BASE, 8).unwrap();
        assert_eq!(rows[0].suspended_threads, None);
        assert_eq!(rows[0].running_threads, None);
        assert!(!rows[0].is_suspended());
    }

    #[test]
    fn processor_and_memory_models() {
        let mut buf = vec![0u8; 96];
        // Core 0: idle 8s, kernel 10s (incl. idle), user 2s.
        put_u64(&mut buf, 0, 80_000_000);
        put_u64(&mut buf, 8, 100_000_000);
        put_u64(&mut buf, 16, 20_000_000);
        let cores = parse_processor_performance_information(&buf).unwrap();
        assert_eq!(cores.len(), 2);
        assert_eq!(cores[0].total_100ns(), 120_000_000);
        assert!(parse_processor_performance_information(&buf[..50]).is_err());
        assert!(parse_processor_performance_information(&[]).is_err());

        let mut mem = [0u8; 64];
        put_u32(&mut mem, 0, 64);
        put_u64(&mut mem, 8, 16 << 30);
        put_u64(&mut mem, 16, 8 << 30);
        put_u64(&mut mem, 24, 20 << 30);
        put_u64(&mut mem, 32, 12 << 30);
        let m = parse_memory_status_ex(&mem).unwrap();
        assert_eq!(m.total_phys_bytes, 16 << 30);
        assert_eq!(m.avail_pagefile_bytes, 12 << 30);
        assert_eq!(parse_memory_status_ex(&mem[..32]), None);
    }

    #[test]
    fn capacity_growth_is_bounded() {
        assert_eq!(next_snapshot_capacity(1024, 4096), Some(4096 + 64 * 1024));
        // Reported need not larger: double instead.
        assert_eq!(next_snapshot_capacity(1024, 512), Some(2048 + 64 * 1024));
        assert_eq!(next_snapshot_capacity(MAX_SNAPSHOT_BYTES, u32::MAX), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn off_windows_refuses_honestly() {
        let e = sample_windows_processes().unwrap_err();
        assert!(e.contains("not available on this platform"), "{e}");
        assert!(sample_windows_system().is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_snapshot_lists_own_process() {
        // Read-only: enumerate and find ourselves.
        let rows = sample_windows_processes().expect("process snapshot");
        let me = rows
            .iter()
            .find(|r| r.pid == std::process::id())
            .expect("own process in snapshot");
        assert!(me.threads >= 1);
        assert!(me.handles >= 1);
        assert!(!me.name.is_empty());
    }
}
