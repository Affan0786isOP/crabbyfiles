//! Windows drive-letter + macOS `diskutil` backends.
//!
//! Windows enumerates logical drives through direct FFI declarations
//! against `kernel32` (`GetLogicalDrives`, `GetDriveTypeW`,
//! `GetVolumeInformationW`, `GetDiskFreeSpaceExW`; no crates, no C
//! compiled). That is a *volume* view: physical-disk layout via
//! `IOCTL_DISK_GET_DRIVE_LAYOUT` (which needs an elevated handle to
//! `\\.\PhysicalDriveN`) is not read yet, and the snapshot note says
//! so instead of implying a partition map we did not measure.
//!
//! macOS parses `diskutil list` + `diskutil info <id>` (the supported
//! unprivileged inventory tool).
//!
//! Both are cross-checked for `x86_64-pc-windows-gnu` /
//! `aarch64-apple-darwin` and parser-tested on Linux, but **not yet
//! run on real Windows/macOS hardware**.

use crate::{Disk, DiskKind, DiskSnapshot, Health, Partition, Usage, Volume};

// ---------- Windows model (pure builder, fixture-tested) ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowsVolume {
    /// Drive letter with colon, e.g. "C:".
    pub letter: String,
    pub label: String,
    pub filesystem: String,
    /// GetDriveTypeW code: 2 removable, 3 fixed, 4 remote, 5 CD-ROM,
    /// 6 RAM disk, 0/1 unknown/no root.
    pub drive_type: u32,
    pub usage: Option<Usage>,
    pub serial: Option<u32>,
}

pub fn windows_drive_kind(drive_type: u32) -> DiskKind {
    match drive_type {
        4 => DiskKind::Virtual, // network drive
        6 => DiskKind::Loop,    // RAM disk: not physical capacity
        _ => DiskKind::Physical,
    }
}

/// Build a snapshot from enumerated Windows volumes. Each drive letter
/// becomes one Disk with a single Partition (the volume itself); the
/// note is explicit that this is not a physical partition layout.
pub fn snapshot_from_windows_volumes(volumes: Vec<WindowsVolume>) -> DiskSnapshot {
    let mut disks = Vec::new();
    let mut vols = Vec::new();
    for v in volumes {
        let mount = format!("{}\\", v.letter);
        let size = v.usage.map(|u| u.total_bytes).unwrap_or(0);
        let label = if v.label.is_empty() {
            None
        } else {
            Some(v.label.clone())
        };
        disks.push(Disk {
            name: v.letter.clone(),
            kind: windows_drive_kind(v.drive_type),
            model: label.clone(),
            vendor: None,
            mapper_name: None,
            size_bytes: size,
            removable: v.drive_type == 2,
            read_only: false,
            rotational: None,
            partitions: vec![Partition {
                name: v.letter.clone(),
                parent: v.letter.clone(),
                number: None,
                size_bytes: size,
                start_sector: None,
                filesystem: if v.filesystem.is_empty() {
                    None
                } else {
                    Some(v.filesystem.clone())
                },
                label,
                uuid: v.serial.map(|s| format!("{s:08X}")),
                mount_points: vec![mount.clone()],
                usage: v.usage,
                read_only: false,
            }],
            mount_points: vec![mount.clone()],
            filesystem: if v.filesystem.is_empty() {
                None
            } else {
                Some(v.filesystem.clone())
            },
            usage: v.usage,
            health: Health::Unknown("SMART/NVMe health logs are not read yet".into()),
        });
        vols.push(Volume {
            source: mount.clone(),
            mount_point: mount,
            filesystem: v.filesystem.clone(),
            options: String::new(),
            read_only: false,
            usage: v.usage,
        });
    }
    DiskSnapshot {
        captured_at: crate::now_unix_secs(),
        disks,
        volumes: vols,
        note: "Windows drive-letter volumes via kernel32 FFI (unverified on hardware). \
               Physical disk/partition layout (IOCTL_DISK_GET_DRIVE_LAYOUT, needs elevation) \
               is not read yet, so each letter is shown as one volume."
            .into(),
        warnings: Vec::new(),
    }
}

// ---------- macOS diskutil parsers ----------

/// Parse a diskutil size token pair like `500.3 GB` / `524.3 MB` /
/// `1024 B`. diskutil uses decimal (SI) units.
pub fn parse_diskutil_size(number: &str, unit: &str) -> Option<u64> {
    // ASCII padding only: NBSP/format padding is not diskutil.
    let number = number.trim_matches(|c| c == ' ' || c == '\t');
    let number = number.strip_prefix('*').unwrap_or(number);
    // diskutil prints plain decimal (no sign/exponent/NaN/inf);
    // anything else is a different writer, not a size.
    let (int, frac) = match number.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (number, None),
    };
    if int.is_empty()
        || int.len() > 15
        || !int.bytes().all(|b| b.is_ascii_digit())
        || (int.len() > 1 && int.starts_with('0'))
        || frac
            .is_some_and(|f| f.is_empty() || f.len() > 6 || !f.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let value: f64 = number.parse().ok()?;
    let mult: f64 = match unit.trim_matches(|c| c == ' ' || c == '\t') {
        "B" => 1.0,
        "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "PB" => 1e15,
        _ => return None,
    };
    let bytes = (value * mult).round();
    // u64::MAX as f64 is 2^64, so a >= check is required: the
    // saturating cast would otherwise mint u64::MAX for a size
    // that does not fit.
    if !bytes.is_finite() || bytes < 0.0 || bytes >= 18_446_744_073_709_551_616.0 {
        return None;
    }
    Some(bytes as u64)
}

/// Parse `diskutil list` into disks with partitions. Sizes are the
/// printed (rounded, decimal) values; `diskutil info` refines usage
/// for mounted volumes in [`snapshot_from_diskutil`].
pub fn parse_diskutil_list(text: &str) -> Vec<Disk> {
    let mut disks: Vec<Disk> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("/dev/") {
            // "/dev/disk0 (internal, physical):"
            let name = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches(':')
                .to_string();
            if name.is_empty() {
                continue;
            }
            let lower = line.to_ascii_lowercase();
            disks.push(Disk {
                name,
                kind: if lower.contains("synthesized") || lower.contains("disk image") {
                    DiskKind::Virtual
                } else {
                    DiskKind::Physical
                },
                model: None,
                vendor: None,
                mapper_name: None,
                size_bytes: 0,
                removable: lower.contains("external"),
                read_only: false,
                rotational: None,
                partitions: Vec::new(),
                mount_points: Vec::new(),
                filesystem: None,
                usage: None,
                health: Health::Unknown("SMART/NVMe health logs are not read yet".into()),
            });
            continue;
        }
        // Partition rows: "0: GUID_partition_scheme *500.3 GB disk0"
        //                 "1: Apple_APFS_ISC Container disk1 524.3 MB disk0s1"
        let Some(disk) = disks.last_mut() else {
            continue;
        };
        let Some((num, rest)) = line.split_once(':') else {
            continue;
        };
        // diskutil prints plain row numbers; "+1"/"01" are another
        // writer and must not mint rows (incl. the whole-disk row).
        let num = num.trim_matches(|c| c == ' ' || c == '\t');
        if num.is_empty()
            || !num.bytes().all(|b| b.is_ascii_digit())
            || (num.len() > 1 && num.starts_with('0'))
        {
            continue;
        }
        let Ok(number) = num.parse::<u32>() else {
            continue;
        };
        let tokens: Vec<&str> = rest.split_whitespace().collect();
        if tokens.len() < 4 {
            continue;
        }
        let identifier = tokens[tokens.len() - 1].to_string();
        let size =
            parse_diskutil_size(tokens[tokens.len() - 3], tokens[tokens.len() - 2]).unwrap_or(0);
        let type_and_name = tokens[..tokens.len() - 3].join(" ");
        let (fs_type, label) = match type_and_name.split_once(char::is_whitespace) {
            Some((t, n)) => (t.to_string(), Some(n.trim().to_string())),
            None => (type_and_name.clone(), None),
        };
        if number == 0 {
            // Whole-disk row (partition scheme): sets disk size.
            disk.size_bytes = size;
            if disk.model.is_none() {
                disk.model = label.filter(|l| !l.is_empty());
            }
            continue;
        }
        disk.partitions.push(Partition {
            name: identifier,
            parent: disk.name.clone(),
            number: Some(number),
            size_bytes: size,
            start_sector: None,
            filesystem: Some(fs_type),
            label: label.filter(|l| !l.is_empty() && l != "-"),
            uuid: None,
            mount_points: Vec::new(),
            usage: None,
            read_only: false,
        });
    }
    // Disks whose whole-disk row was absent: sum partitions.
    for disk in &mut disks {
        if disk.size_bytes == 0 {
            disk.size_bytes = disk
                .partitions
                .iter()
                .fold(0u64, |a, p| a.saturating_add(p.size_bytes));
        }
    }
    disks
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiskutilInfo {
    pub identifier: String,
    pub volume_name: Option<String>,
    pub mount_point: Option<String>,
    pub filesystem: Option<String>,
    pub total_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
    pub uuid: Option<String>,
    pub read_only: bool,
}

/// Extract the exact byte count from a diskutil size field like
/// "500.3 GB (500277792768 Bytes) (exactly 977105264 512-Byte-Units)".
fn exact_bytes(value: &str) -> Option<u64> {
    let start = value.find('(')?;
    let rest = &value[start + 1..];
    let num: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ',')
        .collect();
    if num.is_empty() || !rest[num.len()..].starts_with(" Bytes)") {
        return None;
    }
    // Grouping, when present, must be exact thousands groups;
    // `1,00,0` is not 1000.
    if num.contains(',') {
        let groups: Vec<&str> = num.split(',').collect();
        if groups[0].is_empty() || groups[0].len() > 3 || groups[1..].iter().any(|g| g.len() != 3) {
            return None;
        }
    }
    crate::canonical_u64(&num.replace(',', ""))
}

/// Parse `diskutil info disk0s2` key: value output.
pub fn parse_diskutil_info(text: &str) -> DiskutilInfo {
    let mut info = DiskutilInfo::default();
    let mut seen: Vec<String> = Vec::new();
    for line in text.lines().take(512) {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        // First wins per key (aliases share a slot below): an
        // appended duplicate cannot rewrite identity/read-only.
        let slot = match key.trim() {
            "Volume Total Space" | "Disk Size" => "total",
            "Volume Free Space" | "Container Free Space" => "free",
            "Volume UUID" | "Disk / Partition UUID" => "uuid",
            "Read-Only Media" | "Read-Only Volume" => "read_only",
            other => other,
        };
        if seen.iter().any(|s| s == slot) {
            continue;
        }
        seen.push(slot.to_string());
        match key.trim() {
            "Device Identifier" if crate::clean_device_name(value) => {
                info.identifier = value.to_string()
            }
            "Volume Name" if value != "Not applicable (no file system)" => {
                info.volume_name = Some(crate::sanitize_untrusted(value, 256))
            }
            "Mount Point"
                if value != "Not applicable (no file system)" && value.starts_with('/') =>
            {
                info.mount_point = Some(value.to_string())
            }
            "File System Personality" => {
                info.filesystem = Some(crate::sanitize_untrusted(value, 128))
            }
            "Volume Total Space" | "Disk Size" => {
                if info.total_bytes.is_none() {
                    info.total_bytes = exact_bytes(value);
                }
            }
            "Volume Free Space" | "Container Free Space" => {
                if info.free_bytes.is_none() {
                    info.free_bytes = exact_bytes(value);
                }
            }
            "Volume UUID" | "Disk / Partition UUID" => {
                if info.uuid.is_none()
                    && crate::sanitize_untrusted(value, 129) == value
                    && value.len() <= 128
                {
                    info.uuid = Some(value.to_string());
                }
            }
            "Read-Only Media" | "Read-Only Volume" => {
                if value.eq_ignore_ascii_case("Yes") {
                    info.read_only = true;
                }
            }
            _ => {}
        }
    }
    info
}

/// Assemble a macOS snapshot from `diskutil list` text plus per-device
/// `diskutil info` texts. Pure.
pub fn snapshot_from_diskutil(list_text: &str, infos: &[DiskutilInfo]) -> DiskSnapshot {
    let mut disks = parse_diskutil_list(list_text);
    let mut volumes = Vec::new();
    for disk in &mut disks {
        for part in &mut disk.partitions {
            let Some(info) = infos.iter().find(|i| i.identifier == part.name) else {
                continue;
            };
            if let Some(total) = info.total_bytes {
                part.size_bytes = total;
            }
            if info.filesystem.is_some() {
                part.filesystem = info.filesystem.clone();
            }
            if info.volume_name.is_some() {
                part.label = info.volume_name.clone();
            }
            part.uuid = info.uuid.clone();
            part.read_only = info.read_only;
            if let (Some(total), Some(free)) = (info.total_bytes, info.free_bytes) {
                part.usage = Some(Usage {
                    total_bytes: total,
                    free_bytes: free,
                    available_bytes: free,
                });
            }
            if let Some(mount) = &info.mount_point {
                if !mount.is_empty() {
                    part.mount_points = vec![mount.clone()];
                    volumes.push(Volume {
                        source: format!("/dev/{}", part.name),
                        mount_point: mount.clone(),
                        filesystem: info.filesystem.clone().unwrap_or_default(),
                        options: String::new(),
                        read_only: info.read_only,
                        usage: part.usage,
                    });
                }
            }
        }
        if let Some(info) = infos.iter().find(|i| i.identifier == disk.name) {
            if let Some(total) = info.total_bytes {
                disk.size_bytes = total;
            }
            disk.read_only = info.read_only;
        }
    }
    volumes.sort_by(|a, b| a.mount_point.cmp(&b.mount_point));
    DiskSnapshot {
        captured_at: crate::now_unix_secs(),
        disks,
        volumes,
        note: "macOS disks via diskutil list/info (unverified on hardware).".into(),
        warnings: Vec::new(),
    }
}

// ---------- execution ----------

#[cfg(target_os = "macos")]
pub(crate) fn sample_macos() -> DiskSnapshot {
    let run = |args: &[&str]| -> Option<String> {
        let out = crate::run_bounded_cmd(
            "diskutil",
            args,
            std::time::Duration::from_secs(15),
            4 * 1024 * 1024,
        )
        .ok()?;
        out.success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let Some(list) = run(&["list"]) else {
        return DiskSnapshot {
            captured_at: crate::now_unix_secs(),
            note: "macOS disk enumeration failed: `diskutil list` could not be run. \
                   No disks are shown rather than guessed."
                .into(),
            ..Default::default()
        };
    };
    // Refine with per-partition info (bounded: real Macs have a
    // handful of partitions; cap defensively).
    let disks = parse_diskutil_list(&list);
    let mut infos = Vec::new();
    for disk in &disks {
        if infos.len() >= 64 {
            break;
        }
        if let Some(text) = run(&["info", &disk.name]) {
            infos.push(parse_diskutil_info(&text));
        }
        for part in &disk.partitions {
            if infos.len() >= 64 {
                break;
            }
            if let Some(text) = run(&["info", &part.name]) {
                infos.push(parse_diskutil_info(&text));
            }
        }
    }
    snapshot_from_diskutil(&list, &infos)
}

#[cfg(windows)]
mod ffi {
    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetLogicalDrives() -> u32;
        pub fn GetDriveTypeW(root_path: *const u16) -> u32;
        pub fn GetVolumeInformationW(
            root_path: *const u16,
            volume_name: *mut u16,
            volume_name_size: u32,
            serial: *mut u32,
            max_component_len: *mut u32,
            fs_flags: *mut u32,
            fs_name: *mut u16,
            fs_name_size: u32,
        ) -> i32;
        pub fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_available: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[cfg(windows)]
fn wide_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

#[cfg(windows)]
pub(crate) fn sample_windows() -> DiskSnapshot {
    let mask = unsafe { ffi::GetLogicalDrives() };
    let mut volumes = Vec::new();
    for i in 0..26u32 {
        if mask & (1u32 << i) == 0 {
            continue;
        }
        let letter = format!("{}:", (b'A' + i as u8) as char);
        let root = wide(&format!("{letter}\\"));
        let drive_type = unsafe { ffi::GetDriveTypeW(root.as_ptr()) };
        let mut name_buf = [0u16; 261];
        let mut fs_buf = [0u16; 261];
        let mut serial: u32 = 0;
        let ok = unsafe {
            ffi::GetVolumeInformationW(
                root.as_ptr(),
                name_buf.as_mut_ptr(),
                name_buf.len() as u32,
                &mut serial,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs_buf.as_mut_ptr(),
                fs_buf.len() as u32,
            )
        };
        // An empty optical/removable drive fails volume info; still
        // list the letter with unknown label/filesystem.
        let (label, filesystem, serial) = if ok != 0 {
            (
                wide_to_string(&name_buf),
                wide_to_string(&fs_buf),
                Some(serial),
            )
        } else {
            (String::new(), String::new(), None)
        };
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        let usage = if unsafe {
            ffi::GetDiskFreeSpaceExW(root.as_ptr(), &mut avail, &mut total, &mut free)
        } != 0
            && total > 0
        {
            Some(Usage {
                total_bytes: total,
                free_bytes: free,
                available_bytes: avail,
            })
        } else {
            None
        };
        volumes.push(WindowsVolume {
            letter,
            label,
            filesystem,
            drive_type,
            usage,
            serial,
        });
    }
    if volumes.is_empty() {
        return DiskSnapshot {
            captured_at: crate::now_unix_secs(),
            note:
                "Windows disk enumeration found no logical drives (GetLogicalDrives returned 0). \
                   No disks are shown rather than guessed."
                    .into(),
            ..Default::default()
        };
    }
    snapshot_from_windows_volumes(volumes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_snapshot_fixture() {
        let snap = snapshot_from_windows_volumes(vec![
            WindowsVolume {
                letter: "C:".into(),
                label: "Windows".into(),
                filesystem: "NTFS".into(),
                drive_type: 3,
                usage: Some(Usage {
                    total_bytes: 500_000_000_000,
                    free_bytes: 200_000_000_000,
                    available_bytes: 200_000_000_000,
                }),
                serial: Some(0x1A2B_3C4D),
            },
            WindowsVolume {
                letter: "D:".into(),
                label: String::new(),
                filesystem: "exFAT".into(),
                drive_type: 2,
                usage: None,
                serial: None,
            },
            WindowsVolume {
                letter: "Z:".into(),
                label: "share".into(),
                filesystem: "NTFS".into(),
                drive_type: 4,
                usage: None,
                serial: None,
            },
        ]);
        assert_eq!(snap.disks.len(), 3);
        assert_eq!(snap.disks[0].kind, DiskKind::Physical);
        assert_eq!(
            snap.disks[0].partitions[0].label.as_deref(),
            Some("Windows")
        );
        assert_eq!(
            snap.disks[0].partitions[0].uuid.as_deref(),
            Some("1A2B3C4D")
        );
        assert!(snap.disks[1].removable);
        assert_eq!(snap.disks[2].kind, DiskKind::Virtual);
        assert_eq!(snap.volumes.len(), 3);
        assert_eq!(snap.volumes[0].mount_point, r"C:\");
        assert!(snap.note.contains("not read yet"));
    }

    const DISKUTIL_LIST: &str = "\
/dev/disk0 (internal, physical):
   #:                       TYPE NAME                    SIZE       IDENTIFIER
   0:      GUID_partition_scheme                        *500.3 GB   disk0
   1:             Apple_APFS_ISC Container disk1         524.3 MB   disk0s1
   2:                 Apple_APFS Container disk3         494.4 GB   disk0s2
   3:        Apple_APFS_Recovery Container disk2         5.4 GB     disk0s3

/dev/disk3 (synthesized):
   #:                       TYPE NAME                    SIZE       IDENTIFIER
   0:      APFS Container Scheme -                      +494.4 GB   disk3
   1:                APFS Volume Macintosh HD            15.1 GB    disk3s1
   2:                APFS Volume Macintosh HD - Data     400.0 GB   disk3s5
";

    #[test]
    fn diskutil_list_fixture() {
        let disks = parse_diskutil_list(DISKUTIL_LIST);
        assert_eq!(disks.len(), 2);
        assert_eq!(disks[0].name, "disk0");
        assert_eq!(disks[0].kind, DiskKind::Physical);
        assert_eq!(disks[0].size_bytes, 500_300_000_000);
        assert_eq!(disks[0].partitions.len(), 3);
        assert_eq!(disks[0].partitions[1].name, "disk0s2");
        assert_eq!(
            disks[0].partitions[1].filesystem.as_deref(),
            Some("Apple_APFS")
        );
        assert_eq!(disks[1].kind, DiskKind::Virtual);
        assert_eq!(
            disks[1].partitions[1].label.as_deref(),
            Some("Volume Macintosh HD - Data")
        );
        assert_eq!(parse_diskutil_size("524.3", "MB"), Some(524_300_000));
        assert_eq!(parse_diskutil_size("*500.3", "GB"), Some(500_300_000_000));
    }

    #[test]
    fn proof116_diskutil_row_number_canonical() {
        // diskutil prints plain row numbers; +1/01 are another writer
        // and must not mint partition rows (or the whole-disk row).
        for bad in ["+1", "01", "+0", "00"] {
            let text = format!(
                "/dev/disk0 (internal, physical):\n   0:      GUID_partition_scheme                        *500.3 GB   disk0\n   {bad}:             Apple_APFS Container disk3         494.4 GB   disk0s2\n"
            );
            let disks = parse_diskutil_list(&text);
            assert_eq!(disks.len(), 1, "{bad}");
            assert!(
                disks[0].partitions.is_empty(),
                "{bad}: {:?}",
                disks[0].partitions
            );
            assert_eq!(disks[0].size_bytes, 500_300_000_000, "{bad}");
        }
    }

    #[test]
    fn diskutil_info_and_snapshot_fixture() {
        let info_text = "\
   Device Identifier:         disk3s5
   Device Node:               /dev/disk3s5
   Volume Name:               Macintosh HD - Data
   Mount Point:               /System/Volumes/Data
   File System Personality:   APFS
   Volume Total Space:        494.4 GB (494384795648 Bytes) (exactly 965595304 512-Byte-Units)
   Volume Free Space:         100.0 GB (100000000000 Bytes) (exactly 195312500 512-Byte-Units)
   Volume UUID:               12345678-1234-1234-1234-1234567890AB
   Read-Only Volume:          No
";
        let info = parse_diskutil_info(info_text);
        assert_eq!(info.identifier, "disk3s5");
        assert_eq!(info.mount_point.as_deref(), Some("/System/Volumes/Data"));
        assert_eq!(info.total_bytes, Some(494_384_795_648));
        assert_eq!(info.free_bytes, Some(100_000_000_000));

        let snap = snapshot_from_diskutil(DISKUTIL_LIST, &[info]);
        assert_eq!(snap.volumes.len(), 1);
        assert_eq!(snap.volumes[0].mount_point, "/System/Volumes/Data");
        assert_eq!(snap.volumes[0].filesystem, "APFS");
        let (_, part) = snap.find_partition("disk3s5").unwrap();
        assert_eq!(part.label.as_deref(), Some("Macintosh HD - Data"));
        assert!(part.is_mounted());
        assert_eq!(part.usage.unwrap().used_bytes(), 394_384_795_648);
    }
}

#[cfg(test)]
mod proof39_tests {
    use super::*;
    #[test]
    fn proof39_diskutil_strict() {
        assert_eq!(parse_diskutil_size("NaN", "GB"), None);
        assert_eq!(parse_diskutil_size("inf", "GB"), None);
        assert_eq!(parse_diskutil_size("-5", "GB"), None);
        assert_eq!(parse_diskutil_size("1e3", "GB"), None);
        assert_eq!(parse_diskutil_size("999999999999999999", "PB"), None);
        assert_eq!(parse_diskutil_size("500.3", "GB"), Some(500_300_000_000));
        // Duplicate identity keys: first wins, appended cannot rewrite.
        let info = parse_diskutil_info("Device Identifier: disk0s1\nDevice Identifier: disk9s9\nVolume Name: Data\nVolume Name: Evil\nRead-Only Volume: No\nRead-Only Volume: Yes\nVolume Total Space: 1 GB (1000 Bytes)\nVolume Total Space: 9 GB (9000 Bytes)\n");
        assert_eq!(info.identifier, "disk0s1");
        assert_eq!(info.volume_name.as_deref(), Some("Data"));
        assert!(!info.read_only);
        assert_eq!(info.total_bytes, Some(1000));
        // Exact bytes: malformed grouping refused, not reinterpreted.
        assert_eq!(
            parse_diskutil_info("Disk Size: 1 GB (1,00,0 Bytes)\n").total_bytes,
            None
        );
        assert_eq!(
            parse_diskutil_info("Disk Size: 1 GB (1,000 Bytes)\n").total_bytes,
            Some(1000)
        );
    }
}
