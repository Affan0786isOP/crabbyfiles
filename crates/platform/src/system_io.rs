//! Windows system I/O counters for Task Manager's Resource
//! Monitor: per-interface network octets and per-physical-drive
//! disk bytes, the Windows counterparts of Linux `/proc/net/dev`
//! and `/proc/diskstats`.
//!
//! Network uses IP Helper `GetIfTable2` (netioapi.h, Vista+),
//! resolved from `iphlpapi.dll` at call time with
//! `LoadLibraryW` + `GetProcAddress` — the same runtime pattern
//! as the ntdll resolution in [`crate::process_sampler`] /
//! [`crate::process_control`], so a missing export is an honest
//! error, never a load-time failure. `MIB_IF_ROW2` carries
//! 64-bit `InOctets`/`OutOctets` (the old `GetIfTable` row is
//! 32-bit and wraps), the interface `Type` (loopback is
//! `IF_TYPE_SOFTWARE_LOOPBACK` = 24) and `MediaConnectState`.
//! Disconnected interfaces are dropped: their counters are
//! frozen, so including them would report a measured-looking
//! `0 B/s` for a link that is not there. Loopback is kept as a
//! row and flagged; the caller excludes it from totals, matching
//! the Linux `lo` handling. Virtual adapters (VPN, Hyper-V,
//! WSL) are reported alongside physical ones, exactly as
//! `/proc/net/dev` reports bridges/veth pairs — totals can
//! therefore double-count traffic that crosses both a virtual
//! and a physical interface; no attempt is made to guess which
//! rows are "real".
//!
//! Disk uses the documented `IOCTL_DISK_PERFORMANCE`
//! (ntdddisk.h/winioctl.h) against `\\.\PhysicalDriveN`, opened
//! with zero desired access and read/write sharing (least
//! privilege; the query needs no read/write rights), probing
//! `PhysicalDrive0..63`. This is the PDH-free route: PDH
//! (`PdhAddEnglishCounterW` etc.) would mean counter-path
//! localization, instance-name matching and a second runtime
//! DLL for the same cumulative numbers `DISK_PERFORMANCE`
//! returns directly (`BytesRead`/`BytesWritten`/`ReadCount`/
//! `WriteCount`/`QueueDepth` plus read/write/idle service
//! times). Physical drives only, never volumes, so bytes are
//! not double-counted per partition. A drive index that does
//! not exist (`ERROR_FILE_NOT_FOUND`) is absent; a drive that
//! exists but cannot be opened or queried (access denied,
//! counters disabled on some server installs, a not-ready
//! removable device) fails the whole disk source with the
//! reason, because publishing the remaining drives would make
//! the headline total silently understate the machine.
//!
//! The parsers below are pure, bounds-checked field-by-field,
//! compiled and unit-tested on every OS with synthetic buffers;
//! only the FFI that fills the buffers is `cfg(windows)`, and
//! off Windows sampling refuses honestly. Counter wrap/reset is
//! the caller's rate model (`None` for one interval, then
//! re-prime); the 32-bit `ReadCount`/`WriteCount` wrap after
//! 4 billion operations and surface the same way. Nothing here
//! has run on real Windows yet: evidence is the synthetic-buffer
//! tests plus a windows-gnu compile check. macOS has no sampler
//! here yet (it would need `getifaddrs`/`NET_RT_IFLIST2` for
//! network and IOKit block-storage statistics for disk).

/// `sizeof(MIB_IF_ROW2)` on 64-bit Windows. The field offsets in
/// [`parse_mib_if_table2`] follow the documented member order in
/// netioapi.h with natural alignment (`IF_MAX_STRING_SIZE` = 256,
/// so `Alias`/`Description` are 257 `WCHAR`s;
/// `IF_MAX_PHYS_ADDRESS_LENGTH` = 32).
pub const MIB_IF_ROW2_SIZE: usize = 1352;
/// Bytes before the first row in `MIB_IF_TABLE2`: `NumEntries`
/// (ULONG) plus alignment padding for the 8-aligned row array.
pub const MIB_IF_TABLE2_HEADER: usize = 8;
/// Hard cap on reported interfaces, so a corrupt `NumEntries`
/// cannot make us slice unboundedly. Real machines report tens.
pub const MAX_INTERFACES: u32 = 4096;
/// `IF_TYPE_SOFTWARE_LOOPBACK` (ipifcons.h).
pub const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
/// `MediaConnectStateDisconnected` (ifdef.h
/// `NET_IF_MEDIA_CONNECT_STATE`: Unknown = 0, Connected = 1,
/// Disconnected = 2).
pub const MEDIA_CONNECT_DISCONNECTED: u32 = 2;

/// `sizeof(DISK_PERFORMANCE)` (ntdddisk.h): five `LARGE_INTEGER`
/// times/byte counts, four `ULONG` counts, `QueryTime`,
/// `StorageDeviceNumber`, `StorageManagerName[8]`, tail padding.
pub const DISK_PERFORMANCE_SIZE: usize = 88;
/// `IOCTL_DISK_PERFORMANCE` =
/// `CTL_CODE(IOCTL_DISK_BASE = 7, 0x0008, METHOD_BUFFERED = 0,
/// FILE_ANY_ACCESS = 0)`.
pub const IOCTL_DISK_PERFORMANCE: u32 = (7 << 16) | (0x0008 << 2);
/// Physical-drive indices probed per sample. There is no count
/// API short of SetupDi enumeration; 64 is far past any desktop
/// and absent indices fail fast with `ERROR_FILE_NOT_FOUND`.
pub const MAX_PHYSICAL_DRIVES: u32 = 64;

/// One network interface from a `MIB_IF_TABLE2` snapshot.
/// Counters are cumulative since the interface came up, as the
/// kernel reports them; a reset (adapter bounce, driver reload)
/// sends them backwards and the caller's rate model treats that
/// as unmeasured for one interval.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowsNetInterface {
    /// `Alias` (the friendly name, e.g. "Ethernet"), falling
    /// back to `Description`, then `Interface {index}`.
    /// Duplicate aliases are disambiguated with the interface
    /// index so rows stay individually trackable.
    pub name: String,
    pub interface_index: u32,
    /// IANA interface type (`IF_TYPE_*`).
    pub if_type: u32,
    pub loopback: bool,
    pub rx_bytes: u64,
    pub rx_packets: u64,
    pub rx_errors: u64,
    pub rx_drops: u64,
    pub tx_bytes: u64,
    pub tx_packets: u64,
    pub tx_errors: u64,
    pub tx_drops: u64,
}

/// Cumulative counters for one physical drive from
/// `DISK_PERFORMANCE`. Times are 100 ns service times as
/// reported; `read_time_100ns + write_time_100ns` is the busy
/// basis Windows' own "% Disk Time" uses (it can exceed wall
/// time under queued parallelism, so callers cap the percent).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowsDiskCounters {
    /// `PhysicalDrive{device_number}` — the path that was
    /// queried, not a volume label.
    pub name: String,
    pub device_number: u32,
    pub read_bytes: u64,
    pub write_bytes: u64,
    /// 32-bit in the kernel struct; wraps after 4 billion ops.
    pub read_count: u64,
    pub write_count: u64,
    /// Requests queued/in service at query time (a snapshot,
    /// not cumulative).
    pub queue_depth: u64,
    pub read_time_100ns: u64,
    pub write_time_100ns: u64,
    pub idle_time_100ns: u64,
}

impl WindowsDiskCounters {
    /// Cumulative busy milliseconds (read + write service time).
    pub fn busy_ms(&self) -> u64 {
        self.read_time_100ns.saturating_add(self.write_time_100ns) / 10_000
    }
    pub fn read_ms(&self) -> u64 {
        self.read_time_100ns / 10_000
    }
    pub fn write_ms(&self) -> u64 {
        self.write_time_100ns / 10_000
    }
}

fn u32_at(buf: &[u8], off: usize) -> Option<u32> {
    buf.get(off..off + 4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
}
fn u64_at(buf: &[u8], off: usize) -> Option<u64> {
    buf.get(off..off + 8)
        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
}
fn i64_at(buf: &[u8], off: usize) -> Option<i64> {
    buf.get(off..off + 8)
        .map(|b| i64::from_le_bytes(b.try_into().unwrap()))
}

/// NUL-terminated UTF-16 field of `units` code units at `off`.
/// Lossy: a lone surrogate in an alias becomes U+FFFD rather
/// than dropping the whole interface row.
fn wide_at(buf: &[u8], off: usize, units: usize) -> String {
    let mut v: Vec<u16> = Vec::new();
    for i in 0..units {
        let Some(b) = buf.get(off + i * 2..off + i * 2 + 2) else {
            break;
        };
        let u = u16::from_le_bytes(b.try_into().unwrap());
        if u == 0 {
            break;
        }
        v.push(u);
    }
    String::from_utf16_lossy(&v).trim().to_string()
}

/// Parse a `MIB_IF_TABLE2` buffer as filled by `GetIfTable2`.
/// Disconnected interfaces are omitted (frozen counters — see
/// module docs); loopback is included and flagged. A truncated
/// or implausibly large table is an error, never a partial row
/// set: a partial set would understate the network total.
pub fn parse_mib_if_table2(buf: &[u8]) -> Result<Vec<WindowsNetInterface>, String> {
    // MIB_IF_ROW2 field offsets (documented member order,
    // natural alignment; see MIB_IF_ROW2_SIZE).
    const OFF_INDEX: usize = 8;
    const OFF_ALIAS: usize = 28;
    const OFF_DESCRIPTION: usize = 542;
    const OFF_TYPE: usize = 1128;
    const OFF_MEDIA_STATE: usize = 1164;
    const OFF_IN_OCTETS: usize = 1208;
    const OFF_IN_UCAST_PKTS: usize = 1216;
    const OFF_IN_NUCAST_PKTS: usize = 1224;
    const OFF_IN_DISCARDS: usize = 1232;
    const OFF_IN_ERRORS: usize = 1240;
    const OFF_OUT_OCTETS: usize = 1280;
    const OFF_OUT_UCAST_PKTS: usize = 1288;
    const OFF_OUT_NUCAST_PKTS: usize = 1296;
    const OFF_OUT_DISCARDS: usize = 1304;
    const OFF_OUT_ERRORS: usize = 1312;

    let num = u32_at(buf, 0)
        .ok_or_else(|| format!("MIB_IF_TABLE2 buffer too short: {} bytes", buf.len()))?;
    if num > MAX_INTERFACES {
        return Err(format!(
            "MIB_IF_TABLE2 reports {num} interfaces (cap {MAX_INTERFACES}); refusing"
        ));
    }
    let need = MIB_IF_TABLE2_HEADER + num as usize * MIB_IF_ROW2_SIZE;
    if buf.len() < need {
        return Err(format!(
            "MIB_IF_TABLE2 truncated: {num} interfaces need {need} bytes, got {}",
            buf.len()
        ));
    }
    let mut out: Vec<WindowsNetInterface> = Vec::new();
    for i in 0..num as usize {
        let row = &buf[MIB_IF_TABLE2_HEADER + i * MIB_IF_ROW2_SIZE..][..MIB_IF_ROW2_SIZE];
        // Bounds are proven by the length check above; the
        // Option helpers keep every read checked regardless.
        let get32 = |off: usize| u32_at(row, off).unwrap_or(0);
        let get64 = |off: usize| u64_at(row, off).unwrap_or(0);
        if get32(OFF_MEDIA_STATE) == MEDIA_CONNECT_DISCONNECTED {
            continue;
        }
        let interface_index = get32(OFF_INDEX);
        let alias = wide_at(row, OFF_ALIAS, 257);
        let name = if !alias.is_empty() {
            alias
        } else {
            let description = wide_at(row, OFF_DESCRIPTION, 257);
            if description.is_empty() {
                format!("Interface {interface_index}")
            } else {
                description
            }
        };
        // Aliases are user-renamable and can collide; the rate
        // tracker keys rows by name, so disambiguate duplicates
        // with the (stable within a boot) interface index.
        let mut name = name;
        if out.iter().any(|r: &WindowsNetInterface| r.name == name) {
            let base = format!("{name} ({interface_index})");
            name = base.clone();
            let mut n = 2;
            while out.iter().any(|r: &WindowsNetInterface| r.name == name) {
                name = format!("{base} #{n}");
                n += 1;
            }
        }
        let if_type = get32(OFF_TYPE);
        out.push(WindowsNetInterface {
            name,
            interface_index,
            if_type,
            loopback: if_type == IF_TYPE_SOFTWARE_LOOPBACK,
            rx_bytes: get64(OFF_IN_OCTETS),
            rx_packets: get64(OFF_IN_UCAST_PKTS).saturating_add(get64(OFF_IN_NUCAST_PKTS)),
            rx_errors: get64(OFF_IN_ERRORS),
            rx_drops: get64(OFF_IN_DISCARDS),
            tx_bytes: get64(OFF_OUT_OCTETS),
            tx_packets: get64(OFF_OUT_UCAST_PKTS).saturating_add(get64(OFF_OUT_NUCAST_PKTS)),
            tx_errors: get64(OFF_OUT_ERRORS),
            tx_drops: get64(OFF_OUT_DISCARDS),
        });
    }
    Ok(out)
}

/// Parse one `DISK_PERFORMANCE` buffer as filled by
/// `IOCTL_DISK_PERFORMANCE` on `\\.\PhysicalDrive{device_number}`.
/// Negative cumulative values are corruption, not counters, and
/// are refused rather than wrapped into huge unsigned totals.
pub fn parse_disk_performance(
    buf: &[u8],
    device_number: u32,
) -> Result<WindowsDiskCounters, String> {
    if buf.len() < DISK_PERFORMANCE_SIZE {
        return Err(format!(
            "DISK_PERFORMANCE buffer too short: {} bytes (need {DISK_PERFORMANCE_SIZE})",
            buf.len()
        ));
    }
    let nonneg = |off: usize, what: &str| -> Result<u64, String> {
        let v = i64_at(buf, off).unwrap_or(-1);
        u64::try_from(v).map_err(|_| {
            format!("PhysicalDrive{device_number} reports negative {what} ({v}); refusing")
        })
    };
    let count = |off: usize| u64::from(u32_at(buf, off).unwrap_or(0));
    Ok(WindowsDiskCounters {
        name: format!("PhysicalDrive{device_number}"),
        device_number,
        read_bytes: nonneg(0, "BytesRead")?,
        write_bytes: nonneg(8, "BytesWritten")?,
        read_time_100ns: nonneg(16, "ReadTime")?,
        write_time_100ns: nonneg(24, "WriteTime")?,
        idle_time_100ns: nonneg(32, "IdleTime")?,
        read_count: count(40),
        write_count: count(44),
        queue_depth: count(48),
    })
}

/// Outcome of probing one `PhysicalDriveN` index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiskProbe {
    /// No such drive (`ERROR_FILE_NOT_FOUND` on open).
    Absent,
    Present(WindowsDiskCounters),
    /// The drive exists but its counters could not be read.
    Failed {
        device_number: u32,
        error: String,
    },
}

/// Combine per-index probes into the disk row set. Any
/// present-but-unreadable drive fails the whole source: the
/// remaining rows would sum to a total that silently omits a
/// real disk. No present drives at all is likewise an error
/// with a reason, never an empty "available" set.
pub fn combine_disk_probes(
    probes: impl IntoIterator<Item = DiskProbe>,
) -> Result<Vec<WindowsDiskCounters>, String> {
    let mut rows: Vec<WindowsDiskCounters> = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    for probe in probes {
        match probe {
            DiskProbe::Absent => {}
            DiskProbe::Present(c) => {
                if !rows.iter().any(|r| r.device_number == c.device_number) {
                    rows.push(c);
                }
            }
            DiskProbe::Failed {
                device_number,
                error,
            } => failures.push(format!("PhysicalDrive{device_number}: {error}")),
        }
    }
    if !failures.is_empty() {
        return Err(format!(
            "{} (partial disk total not shown)",
            failures.join("; ")
        ));
    }
    if rows.is_empty() {
        return Err(format!(
            "no physical drives reported counters (probed PhysicalDrive0..{})",
            MAX_PHYSICAL_DRIVES - 1
        ));
    }
    rows.sort_by_key(|r| r.device_number);
    Ok(rows)
}

/// Sample per-interface network counters. Windows only; elsewhere
/// an honest refusal (Linux reads `/proc/net/dev`, macOS has no
/// sampler yet).
pub fn sample_windows_network() -> Result<Vec<WindowsNetInterface>, String> {
    #[cfg(windows)]
    {
        win::network()
    }
    #[cfg(not(windows))]
    {
        Err("Windows network counters (GetIfTable2) are not available on this platform".into())
    }
}

/// Sample per-physical-drive disk counters. Windows only;
/// elsewhere an honest refusal (Linux reads `/proc/diskstats`,
/// macOS has no sampler yet).
pub fn sample_windows_disks() -> Result<Vec<WindowsDiskCounters>, String> {
    #[cfg(windows)]
    {
        win::disks()
    }
    #[cfg(not(windows))]
    {
        Err(
            "Windows disk counters (IOCTL_DISK_PERFORMANCE) are not available on this platform"
                .into(),
        )
    }
}

#[cfg(windows)]
mod win {
    use super::{
        combine_disk_probes, parse_disk_performance, parse_mib_if_table2, DiskProbe,
        WindowsDiskCounters, WindowsNetInterface, DISK_PERFORMANCE_SIZE, IOCTL_DISK_PERFORMANCE,
        MAX_INTERFACES, MAX_PHYSICAL_DRIVES, MIB_IF_ROW2_SIZE, MIB_IF_TABLE2_HEADER,
    };
    use std::ffi::c_void;

    type Handle = *mut c_void;
    type Dword = u32;
    type Bool = i32;
    type GetIfTable2Fn = unsafe extern "system" fn(*mut *mut u8) -> Dword;
    type FreeMibTableFn = unsafe extern "system" fn(*mut u8);

    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    const FILE_SHARE_READ: Dword = 0x0000_0001;
    const FILE_SHARE_WRITE: Dword = 0x0000_0002;
    const OPEN_EXISTING: Dword = 3;
    const ERROR_FILE_NOT_FOUND: Dword = 2;
    const ERROR_PATH_NOT_FOUND: Dword = 3;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(name: *const u16) -> Handle;
        fn GetProcAddress(module: Handle, name: *const u8) -> *mut c_void;
        fn GetLastError() -> Dword;
        fn CreateFileW(
            name: *const u16,
            access: Dword,
            share: Dword,
            security: *mut c_void,
            disposition: Dword,
            flags: Dword,
            template: Handle,
        ) -> Handle;
        fn DeviceIoControl(
            device: Handle,
            code: Dword,
            in_buf: *mut c_void,
            in_len: Dword,
            out_buf: *mut c_void,
            out_len: Dword,
            returned: *mut Dword,
            overlapped: *mut c_void,
        ) -> Bool;
        fn CloseHandle(handle: Handle) -> Bool;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The parsers' offsets are the documented 64-bit layouts;
    /// on 32-bit Windows they are unverified, so refuse rather
    /// than risk reading counters at wrong offsets.
    fn require_64bit() -> Result<(), String> {
        if cfg!(target_pointer_width = "64") {
            Ok(())
        } else {
            Err("Windows I/O counters are only implemented for 64-bit Windows".into())
        }
    }

    /// Resolve one `iphlpapi.dll` export at call time (same
    /// pattern as ntdll in `process_sampler`). The library
    /// handle is deliberately not freed; iphlpapi stays mapped
    /// for the life of the process once loaded.
    fn iphlpapi_fn(name: &[u8]) -> Result<*mut c_void, String> {
        // SAFETY: NUL-terminated strings; a non-null result is
        // the named export, whose signature the caller states.
        unsafe {
            let dll = LoadLibraryW(wide("iphlpapi.dll").as_ptr());
            if dll.is_null() {
                return Err(format!(
                    "could not load iphlpapi.dll: Windows error {}",
                    GetLastError()
                ));
            }
            let addr = GetProcAddress(dll, name.as_ptr());
            if addr.is_null() {
                return Err(format!(
                    "{} is not exported by iphlpapi.dll on this Windows version",
                    String::from_utf8_lossy(&name[..name.len() - 1])
                ));
            }
            Ok(addr)
        }
    }

    pub fn network() -> Result<Vec<WindowsNetInterface>, String> {
        require_64bit()?;
        // Resolve the free function first: if it were missing we
        // must not allocate a table we cannot release.
        // SAFETY: both names are the documented netioapi exports
        // with the signatures stated in the type aliases.
        let (get_table, free_table) = unsafe {
            (
                std::mem::transmute::<*mut c_void, GetIfTable2Fn>(iphlpapi_fn(b"GetIfTable2\0")?),
                std::mem::transmute::<*mut c_void, FreeMibTableFn>(iphlpapi_fn(b"FreeMibTable\0")?),
            )
        };
        let mut table: *mut u8 = std::ptr::null_mut();
        // SAFETY: `table` is a live out-pointer; on success the
        // API allocates the MIB_IF_TABLE2 it points to, freed
        // below on every path.
        let status = unsafe { get_table(&mut table) };
        if status != 0 {
            return Err(format!("GetIfTable2 failed: Windows error {status}"));
        }
        if table.is_null() {
            return Err("GetIfTable2 returned no table".into());
        }
        // SAFETY: the table starts with the ULONG NumEntries;
        // the row array follows at MIB_IF_TABLE2_HEADER. The
        // count is capped before slicing, and the slice is only
        // read (by the pure parser) before FreeMibTable.
        let result = unsafe {
            let num = u32::from_le_bytes(std::slice::from_raw_parts(table, 4).try_into().unwrap());
            if num > MAX_INTERFACES {
                Err(format!(
                    "GetIfTable2 reports {num} interfaces (cap {MAX_INTERFACES}); refusing"
                ))
            } else {
                let len = MIB_IF_TABLE2_HEADER + num as usize * MIB_IF_ROW2_SIZE;
                parse_mib_if_table2(std::slice::from_raw_parts(table, len))
            }
        };
        // SAFETY: `table` came from GetIfTable2 and is freed
        // exactly once, after the parse above copied what it
        // needs into owned rows.
        unsafe { free_table(table) };
        result
    }

    pub fn disks() -> Result<Vec<WindowsDiskCounters>, String> {
        require_64bit()?;
        let probes = (0..MAX_PHYSICAL_DRIVES).map(|n| {
            let path = wide(&format!(r"\\.\PhysicalDrive{n}"));
            // SAFETY: NUL-terminated path; zero desired access
            // with read/write sharing is the documented
            // least-privilege open for device queries, and
            // OPEN_EXISTING never creates anything.
            let handle = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null_mut(),
                    OPEN_EXISTING,
                    0,
                    std::ptr::null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                // SAFETY: GetLastError has no preconditions; read
                // it before any other call can overwrite it.
                let err = unsafe { GetLastError() };
                return if err == ERROR_FILE_NOT_FOUND || err == ERROR_PATH_NOT_FOUND {
                    DiskProbe::Absent
                } else {
                    DiskProbe::Failed {
                        device_number: n,
                        error: format!("open failed: Windows error {err}"),
                    }
                };
            }
            let mut buf = [0u8; DISK_PERFORMANCE_SIZE];
            let mut returned: Dword = 0;
            // SAFETY: `handle` is a live device handle; the
            // output buffer is DISK_PERFORMANCE-sized and
            // `returned` is a live DWORD. No input buffer, as
            // the IOCTL takes none.
            let ok = unsafe {
                DeviceIoControl(
                    handle,
                    IOCTL_DISK_PERFORMANCE,
                    std::ptr::null_mut(),
                    0,
                    buf.as_mut_ptr() as *mut c_void,
                    DISK_PERFORMANCE_SIZE as Dword,
                    &mut returned,
                    std::ptr::null_mut(),
                )
            };
            // SAFETY: read the error before CloseHandle; the
            // handle is closed exactly once on this path.
            let err = unsafe { GetLastError() };
            unsafe { CloseHandle(handle) };
            if ok == 0 {
                return DiskProbe::Failed {
                    device_number: n,
                    error: format!(
                        "IOCTL_DISK_PERFORMANCE failed: Windows error {err} \
                         (disk performance counters may be disabled)"
                    ),
                };
            }
            if (returned as usize) < DISK_PERFORMANCE_SIZE {
                return DiskProbe::Failed {
                    device_number: n,
                    error: format!(
                        "IOCTL_DISK_PERFORMANCE returned {returned} bytes \
                         (need {DISK_PERFORMANCE_SIZE})"
                    ),
                };
            }
            match parse_disk_performance(&buf, n) {
                Ok(c) => DiskProbe::Present(c),
                Err(error) => DiskProbe::Failed {
                    device_number: n,
                    error,
                },
            }
        });
        combine_disk_probes(probes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u32(buf: &mut [u8], off: usize, v: u32) {
        buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn put_u64(buf: &mut [u8], off: usize, v: u64) {
        buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
    }
    fn put_wide(buf: &mut [u8], off: usize, s: &str) {
        for (i, u) in s.encode_utf16().enumerate() {
            buf[off + i * 2..off + i * 2 + 2].copy_from_slice(&u.to_le_bytes());
        }
    }
    /// One MIB_IF_ROW2 at the documented offsets.
    fn if_row(index: u32, alias: &str, if_type: u32, media_state: u32) -> Vec<u8> {
        let mut row = vec![0u8; MIB_IF_ROW2_SIZE];
        put_u32(&mut row, 8, index);
        put_wide(&mut row, 28, alias);
        put_wide(&mut row, 542, "Some Adapter Description");
        put_u32(&mut row, 1128, if_type);
        put_u32(&mut row, 1164, media_state);
        put_u64(&mut row, 1208, 5_000_000); // InOctets
        put_u64(&mut row, 1216, 20_000); // InUcastPkts
        put_u64(&mut row, 1224, 300); // InNUcastPkts
        put_u64(&mut row, 1232, 1); // InDiscards
        put_u64(&mut row, 1240, 2); // InErrors
        put_u64(&mut row, 1280, 2_000_000); // OutOctets
        put_u64(&mut row, 1288, 10_000); // OutUcastPkts
        put_u64(&mut row, 1296, 40); // OutNUcastPkts
        put_u64(&mut row, 1304, 0); // OutDiscards
        put_u64(&mut row, 1312, 3); // OutErrors
        row
    }
    fn if_table(rows: &[Vec<u8>]) -> Vec<u8> {
        let mut buf = vec![0u8; MIB_IF_TABLE2_HEADER];
        put_u32(&mut buf, 0, rows.len() as u32);
        for r in rows {
            buf.extend_from_slice(r);
        }
        buf
    }

    #[test]
    fn if_table_parses_counters_and_flags_loopback() {
        let buf = if_table(&[
            if_row(7, "Ethernet", 6, 1),
            if_row(
                1,
                "Loopback Pseudo-Interface 1",
                IF_TYPE_SOFTWARE_LOOPBACK,
                1,
            ),
        ]);
        let rows = parse_mib_if_table2(&buf).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "Ethernet");
        assert!(!rows[0].loopback);
        assert_eq!(
            (
                rows[0].rx_bytes,
                rows[0].tx_bytes,
                rows[0].rx_packets,
                rows[0].tx_packets,
                rows[0].rx_errors,
                rows[0].tx_errors,
                rows[0].rx_drops
            ),
            (5_000_000, 2_000_000, 20_300, 10_040, 2, 3, 1)
        );
        assert!(rows[1].loopback);
    }

    #[test]
    fn if_table_drops_disconnected_keeps_unknown() {
        let buf = if_table(&[
            if_row(7, "Ethernet", 6, 1),     // connected
            if_row(8, "Wi-Fi", 71, 2),       // disconnected: frozen counters
            if_row(9, "VPN Tunnel", 131, 0), // unknown: may carry traffic
        ]);
        let rows = parse_mib_if_table2(&buf).unwrap();
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Ethernet", "VPN Tunnel"]);
    }

    #[test]
    fn if_table_name_fallbacks_and_duplicate_aliases() {
        let mut no_alias = if_row(11, "", 6, 1);
        no_alias[542..1056].fill(0); // clear description too
        let buf = if_table(&[
            if_row(7, "Ethernet", 6, 1),
            if_row(8, "Ethernet", 6, 1), // duplicate alias
            if_row(10, "", 6, 1),        // description fallback
            no_alias,                    // index fallback
        ]);
        let rows = parse_mib_if_table2(&buf).unwrap();
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Ethernet",
                "Ethernet (8)",
                "Some Adapter Description",
                "Interface 11"
            ]
        );
    }

    #[test]
    fn if_table_refuses_truncated_or_implausible() {
        // Header alone, claiming one row.
        let mut buf = vec![0u8; MIB_IF_TABLE2_HEADER];
        put_u32(&mut buf, 0, 1);
        assert!(parse_mib_if_table2(&buf).unwrap_err().contains("truncated"));
        // Shorter than the header.
        assert!(parse_mib_if_table2(&[0u8; 4]).is_err());
        assert!(parse_mib_if_table2(&[]).is_err());
        // Implausible count refused before slicing.
        let mut buf = vec![0u8; MIB_IF_TABLE2_HEADER];
        put_u32(&mut buf, 0, MAX_INTERFACES + 1);
        assert!(parse_mib_if_table2(&buf).unwrap_err().contains("cap"));
        // An empty table is a valid parse (caller maps it to
        // unavailable-with-reason); trailing bytes are ignored.
        let mut buf = if_table(&[]);
        buf.extend_from_slice(&[0xFF; 16]);
        assert_eq!(parse_mib_if_table2(&buf).unwrap(), []);
    }

    fn disk_buf() -> Vec<u8> {
        let mut buf = vec![0u8; DISK_PERFORMANCE_SIZE];
        put_u64(&mut buf, 0, 40_960_000); // BytesRead
        put_u64(&mut buf, 8, 81_920_000); // BytesWritten
        put_u64(&mut buf, 16, 3_000_000); // ReadTime 100ns = 300ms
        put_u64(&mut buf, 24, 7_000_000); // WriteTime = 700ms
        put_u64(&mut buf, 32, 90_000_000); // IdleTime
        put_u32(&mut buf, 40, 1000); // ReadCount
        put_u32(&mut buf, 44, 2000); // WriteCount
        put_u32(&mut buf, 48, 3); // QueueDepth
        buf
    }

    #[test]
    fn disk_performance_parses() {
        let c = parse_disk_performance(&disk_buf(), 0).unwrap();
        assert_eq!(c.name, "PhysicalDrive0");
        assert_eq!(
            (
                c.read_bytes,
                c.write_bytes,
                c.read_count,
                c.write_count,
                c.queue_depth
            ),
            (40_960_000, 81_920_000, 1000, 2000, 3)
        );
        assert_eq!((c.read_ms(), c.write_ms(), c.busy_ms()), (300, 700, 1000));
    }

    #[test]
    fn disk_performance_refuses_short_and_negative() {
        assert!(parse_disk_performance(&disk_buf()[..87], 0).is_err());
        let mut buf = disk_buf();
        put_u64(&mut buf, 0, (-1i64) as u64); // BytesRead = -1
        let err = parse_disk_performance(&buf, 2).unwrap_err();
        assert!(
            err.contains("PhysicalDrive2") && err.contains("BytesRead"),
            "{err}"
        );
    }

    #[test]
    fn combine_probes_absent_present_failed() {
        let c = |n: u32| parse_disk_performance(&disk_buf(), n).unwrap();
        // Absent indices are skipped; rows come back sorted.
        let rows = combine_disk_probes([
            DiskProbe::Present(c(2)),
            DiskProbe::Absent,
            DiskProbe::Present(c(0)),
            DiskProbe::Present(c(0)), // duplicate index: first wins
        ])
        .unwrap();
        assert_eq!(
            rows.iter().map(|r| r.device_number).collect::<Vec<_>>(),
            [0, 2]
        );
        // A present-but-unreadable drive fails the whole source
        // rather than understating the total.
        let err = combine_disk_probes([
            DiskProbe::Present(c(0)),
            DiskProbe::Failed {
                device_number: 1,
                error: "open failed: Windows error 5".into(),
            },
        ])
        .unwrap_err();
        assert!(
            err.contains("PhysicalDrive1") && err.contains("partial"),
            "{err}"
        );
        // Nothing present: unavailable with a reason, not empty-ok.
        assert!(combine_disk_probes([DiskProbe::Absent])
            .unwrap_err()
            .contains("no physical drives"));
    }

    #[test]
    fn ioctl_code_is_ctl_code_disk_performance() {
        // CTL_CODE(IOCTL_DISK_BASE=7, 0x0008, METHOD_BUFFERED=0,
        // FILE_ANY_ACCESS=0) from winioctl.h/ntdddisk.h.
        assert_eq!(IOCTL_DISK_PERFORMANCE, 0x0007_0020);
    }

    #[cfg(not(windows))]
    #[test]
    fn sampling_refuses_off_windows() {
        assert!(sample_windows_network()
            .unwrap_err()
            .contains("not available"));
        assert!(sample_windows_disks()
            .unwrap_err()
            .contains("not available"));
    }
}
