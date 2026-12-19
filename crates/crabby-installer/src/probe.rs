//! Real disk probing for the distro installer (Leap 6).
//!
//! Until now the installer only had [`crate::model::demo_disks`]:
//! labelled demo data, and the preflight gate refused real
//! execution partly because "target disk identity is unprobed
//! demo data". This module is the read-only probing half of
//! gate 2 in `docs/DISTRO_INSTALLER.md` (real disk probing
//! replacing demo disks):
//!
//! * Pure parsers for `/proc/mounts` and `/proc/partitions`
//!   (fixture-tested, hostile-input tolerant: octal escapes,
//!   duplicate mounts, malformed lines are skipped, never
//!   panic).
//! * A pure classifier that turns sysfs-style facts
//!   (name, size in 512-byte sectors, removable, model,
//!   partition children) plus the mount table into
//!   [`ProbedDisk`]s with explicit safety verdicts: live boot
//!   medium, disk hosting the running root filesystem,
//!   mounted partitions, virtual devices (loop/ram/dm/md)
//!   that must never be install targets.
//! * [`probe_live_system`]: the only impure function. It
//!   *reads* `/proc` and `/sys/block` on Linux and nothing
//!   else. It never opens a block device, never writes, and
//!   on non-Linux it returns an honest empty result.
//!
//! Safety contract unchanged: probing does not make real
//! installation possible. `execute_real` still refuses; the
//! privileged helper, QEMU install and real-hardware gates
//! remain. What probing buys is truthful target identity:
//! the wizard and the preflight gate can distinguish "this
//! is the USB stick we booted from" from demo fiction, and
//! refuse ambiguous targets (e.g. the root filesystem's
//! source cannot be mapped to exactly one disk).

use crate::model::{Disk, ExistingPartition};

/// One line of `/proc/mounts`, unescaped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub source: String,
    pub target: String,
    pub fstype: String,
}

/// `/proc/mounts` escapes space/tab/newline/backslash in the
/// source and target fields as octal (`\040` etc.).
fn unescape_mount_field(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1..i + 4]
                .iter()
                .all(|b| (b'0'..=b'7').contains(b))
        {
            let v = (bytes[i + 1] - b'0') as u32 * 64
                + (bytes[i + 2] - b'0') as u32 * 8
                + (bytes[i + 3] - b'0') as u32;
            if v < 256 {
                out.push(v as u8);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse `/proc/mounts` text. Malformed lines are skipped;
/// duplicate (source, target) pairs collapse to the first.
pub fn parse_mounts(text: &str) -> Vec<Mount> {
    let mut mounts: Vec<Mount> = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(source), Some(target), Some(fstype)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let m = Mount {
            source: unescape_mount_field(source),
            target: unescape_mount_field(target),
            fstype: fstype.to_string(),
        };
        if !mounts.contains(&m) {
            mounts.push(m);
        }
    }
    mounts
}

/// One row of `/proc/partitions` (sizes in 1 KiB blocks).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartitionRow {
    pub name: String,
    pub size_kib: u64,
}

/// Parse `/proc/partitions` text. Header and malformed rows
/// are skipped; a truncated final line never panics.
pub fn parse_partitions(text: &str) -> Vec<PartitionRow> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() != 4 {
            continue;
        }
        let (Ok(_major), Ok(_minor), Ok(blocks)) = (
            fields[0].parse::<u32>(),
            fields[1].parse::<u32>(),
            fields[2].parse::<u64>(),
        ) else {
            continue;
        };
        rows.push(PartitionRow {
            name: fields[3].to_string(),
            size_kib: blocks,
        });
    }
    rows
}

/// Sysfs-style facts about one block device, gathered by
/// [`probe_live_system`] or supplied by tests/fixtures.
/// `size_sectors` is in 512-byte units, as in
/// `/sys/block/<dev>/size`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockFacts {
    pub name: String,
    pub size_sectors: u64,
    pub removable: bool,
    pub model: String,
    /// Hardware serial / WWN from `device/serial` (else
    /// `device/wwid`), already passed through
    /// [`normalize_serial`]. `None` when the device exposes
    /// neither or neither value is usable; never invented.
    pub serial: Option<String>,
    /// Partition child names (`sda1`, `nvme0n1p2`, ...).
    pub partitions: Vec<String>,
    /// Per-partition size in 512-byte sectors from
    /// `/sys/block/<disk>/<part>/size`, when readable.
    pub partition_sizes: Vec<(String, u64)>,
}

/// Normalise a raw sysfs serial/WWN value into the form the
/// sealed manifest carries and the helper parser accepts
/// (`valid_disk_serial`): ASCII whitespace trimmed from the
/// ends, internal whitespace runs collapsed to one space,
/// 1-64 printable ASCII characters. Anything else — empty,
/// over-long, control characters, non-ASCII — is `None`:
/// an unusable identity is reported as absent, never
/// repaired into an invented one. Real shapes this must
/// accept: `naa.5000c500a1b2c3d4` (NVMe/SCSI wwid) and
/// `t10.ATA     MODEL    SERIAL` (ATA wwid, space-padded).
pub fn normalize_serial(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len().min(64));
    let mut pending_space = false;
    for c in raw.chars() {
        if c.is_ascii_whitespace() {
            // Collapse a run to a single space, and only
            // between real characters (trims both ends).
            pending_space = !out.is_empty();
            continue;
        }
        if !('\u{20}'..='\u{7e}').contains(&c) {
            return None;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(c);
        if out.len() > 64 {
            return None;
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Read a disk's serial identity from its sysfs block
/// directory (`/sys/block/<name>` live, a fixture tree in
/// tests): `device/serial` first, else `device/wwid`. A
/// source that is absent, empty, oversize, non-regular or
/// unnormalisable falls through to the next; both unusable
/// is `None`. Bounded like the other sysfs attribute reads
/// (regular file only, symlinks to one followed — `device`
/// itself is a symlink in sysfs — fifo/device refused),
/// with a tighter 256-byte cap: a real serial/WWN is tens
/// of bytes, anything larger is not an identity.
pub fn read_disk_serial(block_dir: &std::path::Path) -> Option<String> {
    for attr in ["device/serial", "device/wwid"] {
        if let Ok(raw) = crate::read_bounded_text_capped(&block_dir.join(attr), 256) {
            if let Some(serial) = normalize_serial(&raw) {
                return Some(serial);
            }
        }
    }
    None
}

/// Why a probed disk must not be offered as an install
/// target. Every variant is a refusal, not a warning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetRefusal {
    /// The live system booted from this disk (ISO medium or
    /// its persistence partition).
    BootMedium,
    /// The running root filesystem lives on this disk.
    HostsRunningRoot,
    /// At least one partition is currently mounted.
    HasMountedPartitions(Vec<String>),
    /// loop/ram/device-mapper/md/zram etc.: never a target.
    VirtualDevice,
    /// Zero or unreadable size: identity is ambiguous.
    UnknownSize,
}

impl TargetRefusal {
    pub fn describe(&self) -> String {
        match self {
            TargetRefusal::BootMedium => {
                "live boot medium: installing onto the device we booted from is refused".into()
            }
            TargetRefusal::HostsRunningRoot => "hosts the running root filesystem".into(),
            TargetRefusal::HasMountedPartitions(parts) => {
                format!("partitions currently mounted: {}", parts.join(", "))
            }
            TargetRefusal::VirtualDevice => {
                "virtual device (loop/ram/dm/md/zram), never an install target".into()
            }
            TargetRefusal::UnknownSize => {
                "size unreadable or zero; target identity is ambiguous".into()
            }
        }
    }
}

/// A probed disk plus its safety verdict.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbedDisk {
    pub disk: Disk,
    pub refusals: Vec<TargetRefusal>,
}

impl ProbedDisk {
    /// Offerable as an install target only with zero
    /// refusals. (Offerable still does not mean installable:
    /// execution gates remain in `manifest::evaluate_preflight`.)
    pub fn offerable(&self) -> bool {
        self.refusals.is_empty()
    }
}

fn is_virtual(name: &str) -> bool {
    ["loop", "ram", "dm-", "md", "zram", "nbd", "sr"]
        .iter()
        .any(|p| name.starts_with(p))
}

/// Mount targets that identify the live boot medium
/// (Debian live-boot layouts).
const LIVE_MEDIUM_TARGETS: [&str; 4] = [
    "/run/live/medium",
    "/lib/live/mount/medium",
    "/run/live/rootfs/filesystem.squashfs",
    "/lib/live/mount/rootfs/filesystem.squashfs",
];

/// Parent disk name for a partition node, or `None` when the
/// name is not a recognisable partition of a known disk.
/// Handles `sda1`/`vda2`/`mmcblk0p1`/`nvme0n1p2` shapes by
/// matching against the probed disk set instead of guessing
/// from suffixes alone: ambiguous matches return `None`.
pub fn parent_disk<'a>(partition: &str, disks: &[&'a str]) -> Option<&'a str> {
    let mut found: Option<&str> = None;
    for disk in disks {
        let Some(rest) = partition.strip_prefix(disk) else {
            continue;
        };
        // Partition suffix: digits, or 'p' + digits (nvme/mmc).
        let suffix = rest.strip_prefix('p').unwrap_or(rest);
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if found.is_some() {
            return None; // ambiguous: refuse to guess
        }
        found = Some(disk);
    }
    found
}

/// Device-node basename of a mount source (`/dev/sda1` ->
/// `sda1`); `None` for non-device sources (`proc`, `tmpfs`,
/// `overlay`, UUID= forms we cannot resolve read-only).
fn source_basename(source: &str) -> Option<&str> {
    source.strip_prefix("/dev/").filter(|s| !s.contains('/'))
}

/// Classify probed block facts against the mount table.
/// Pure: same inputs, same verdicts, no I/O.
pub fn classify(facts: &[BlockFacts], mounts: &[Mount]) -> Vec<ProbedDisk> {
    let disk_names: Vec<&str> = facts.iter().map(|f| f.name.as_str()).collect();

    // Which disks host the live medium / running root?
    let mut boot_disks: Vec<String> = Vec::new();
    let mut root_disks: Vec<String> = Vec::new();
    let mut mounted_parts: Vec<(String, String)> = Vec::new(); // (disk, partition)
    for m in mounts {
        let Some(base) = source_basename(&m.source) else {
            continue;
        };
        let owner = if disk_names.contains(&base) {
            Some(base.to_string())
        } else {
            parent_disk(base, &disk_names).map(|d| d.to_string())
        };
        let Some(owner) = owner else { continue };
        if LIVE_MEDIUM_TARGETS.contains(&m.target.as_str()) || m.fstype == "iso9660" {
            if !boot_disks.contains(&owner) {
                boot_disks.push(owner.clone());
            }
        }
        if m.target == "/" && !root_disks.contains(&owner) {
            root_disks.push(owner.clone());
        }
        mounted_parts.push((owner, base.to_string()));
    }

    facts
        .iter()
        .map(|f| {
            let mut refusals = Vec::new();
            if is_virtual(&f.name) {
                refusals.push(TargetRefusal::VirtualDevice);
            }
            // Zero, or too large for the u32 GiB identity the
            // manifest seals: wrapping modulo 2^32 GiB would
            // seal a different disk size than probed.
            if f.size_sectors == 0 || f.size_sectors / 2 / 1024 / 1024 > u64::from(u32::MAX) {
                refusals.push(TargetRefusal::UnknownSize);
            }
            if boot_disks.contains(&f.name) {
                refusals.push(TargetRefusal::BootMedium);
            }
            if root_disks.contains(&f.name) {
                refusals.push(TargetRefusal::HostsRunningRoot);
            }
            let mut mounted: Vec<String> = mounted_parts
                .iter()
                .filter(|(d, _)| d == &f.name)
                .map(|(_, p)| format!("/dev/{p}"))
                .collect();
            mounted.sort();
            mounted.dedup();
            if !mounted.is_empty() {
                refusals.push(TargetRefusal::HasMountedPartitions(mounted));
            }
            let size_gib = u32::try_from(f.size_sectors / 2 / 1024 / 1024).unwrap_or(u32::MAX);
            ProbedDisk {
                disk: Disk {
                    device: format!("/dev/{}", f.name),
                    model: if f.model.trim().is_empty() {
                        "Unknown model (probed)".into()
                    } else {
                        f.model.trim().to_string()
                    },
                    // Re-normalise defensively: Disk.serial
                    // must always be the probe-normalised
                    // form the manifest seals, whoever
                    // supplied the facts.
                    serial: f.serial.as_deref().and_then(normalize_serial),
                    size_gib,
                    removable: f.removable,
                    is_boot_medium: boot_disks.contains(&f.name),
                    refusal: if refusals.is_empty() {
                        None
                    } else {
                        Some(
                            refusals
                                .iter()
                                .map(|r| r.describe())
                                .collect::<Vec<_>>()
                                .join("; "),
                        )
                    },
                    partitions: f
                        .partitions
                        .iter()
                        .map(|p| ExistingPartition {
                            name: format!("/dev/{p}"),
                            // MiB precision: sectors are
                            // 512-byte units, so MiB =
                            // sectors / 2048. A 512 MiB ESP
                            // must not floor to 0 and block
                            // manual UEFI installs.
                            size_mib: f
                                .partition_sizes
                                .iter()
                                .find(|(n, _)| n == p)
                                .map(|(_, sectors)| sectors / 2048)
                                .unwrap_or(0),
                            size_gib: f
                                .partition_sizes
                                .iter()
                                .find(|(n, _)| n == p)
                                .map(|(_, sectors)| {
                                    u32::try_from(sectors / 2 / 1024 / 1024).unwrap_or(u32::MAX)
                                })
                                .unwrap_or(0),
                            // Mounted partitions report their
                            // fs from /proc/mounts; unmounted
                            // ones stay honestly unknown until
                            // identity/magic probing enriches.
                            fs: mounts
                                .iter()
                                .find(|m| source_basename(&m.source) == Some(p.as_str()))
                                .map(|m| m.fstype.clone())
                                .unwrap_or_else(|| "unknown".into()),
                            label: String::new(),
                            uuid: String::new(),
                        })
                        .collect(),
                },
                refusals,
            }
        })
        .collect()
}

/// Read-only live probe (Linux): `/proc/mounts` +
/// `/sys/block`. Returns an empty vec with the reason in
/// `note` when probing is unavailable — callers must keep
/// using labelled demo data then, never silent fiction.
pub struct ProbeResult {
    pub disks: Vec<ProbedDisk>,
    pub note: String,
}

pub fn probe_live_system() -> ProbeResult {
    #[cfg(target_os = "linux")]
    {
        // Fail closed: without a complete mount table the
        // boot-medium / running-root / mounted-partition
        // refusals cannot be proven, so no disk is offerable
        // (callers keep labelled demo data, never a guess).
        let mounts = match crate::read_kernel_text(
            std::path::Path::new("/proc/mounts"),
            4 * 1024 * 1024,
        ) {
            Ok(t) => parse_mounts(&t),
            Err(e) => {
                return ProbeResult {
                    disks: Vec::new(),
                    note: format!(
                        "mount table unreadable ({e}); disk probing unavailable, no target offerable"
                    ),
                };
            }
        };
        let mut facts = Vec::new();
        {
            for entry in crate::capped_dir_entries(std::path::Path::new("/sys/block"), 4096) {
                let name = entry.file_name().to_string_lossy().into_owned();
                let base = format!("/sys/block/{name}");
                let read = |p: &str| {
                    crate::read_bounded_text_capped(
                        std::path::Path::new(&format!("{base}/{p}")),
                        4096,
                    )
                    .unwrap_or_default()
                    .trim()
                    .to_string()
                };
                let size_sectors: u64 = read("size").parse().unwrap_or(0);
                let mut partitions: Vec<String> =
                    crate::capped_dir_entries(std::path::Path::new(&base), 4096)
                        .into_iter()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .filter(|n| {
                            n.starts_with(&name)
                                && std::path::Path::new(&format!("{base}/{n}/partition")).exists()
                        })
                        .collect();
                partitions.sort();
                let partition_sizes = partitions
                    .iter()
                    .filter_map(|part| {
                        crate::read_bounded_text_capped(
                            std::path::Path::new(&format!("{base}/{part}/size")),
                            4096,
                        )
                        .ok()
                        .and_then(|t| t.trim().parse::<u64>().ok())
                        .map(|sectors| (part.clone(), sectors))
                    })
                    .collect();
                facts.push(BlockFacts {
                    partition_sizes,
                    removable: read("removable") == "1",
                    model: read("device/model"),
                    serial: read_disk_serial(std::path::Path::new(&base)),
                    name,
                    size_sectors,
                    partitions,
                });
            }
        }
        facts.sort_by(|a, b| a.name.cmp(&b.name));
        if facts.is_empty() {
            return ProbeResult {
                disks: Vec::new(),
                note: "no block devices readable under /sys/block; probing unavailable".into(),
            };
        }
        let mut disks = classify(&facts, &mounts);
        enrich_partition_identities(&mut disks);
        let offerable = disks.iter().filter(|d| d.offerable()).count();
        ProbeResult {
            note: format!(
                "probed {} block device(s) read-only from /sys/block + /proc/mounts; {} offerable as install target(s); execution still gated (helper/QEMU/hardware)",
                disks.len(),
                offerable
            ),
            disks,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        ProbeResult {
            disks: Vec::new(),
            note: "disk probing is Linux-only in this prototype; no disks probed".into(),
        }
    }
}

/// Human-readable probe report for `--probe-disks`.
pub fn render_report(result: &ProbeResult) -> String {
    let mut out = format!("{}\n", result.note);
    for d in &result.disks {
        out.push_str(&format!(
            "{}  {}  {} GiB{}{}  partitions: {}\n",
            d.disk.device,
            d.disk.model,
            d.disk.size_gib,
            if d.disk.removable { "  removable" } else { "" },
            match &d.disk.serial {
                Some(serial) => format!("  serial {serial}"),
                None => String::new(),
            },
            if d.disk.partitions.is_empty() {
                "none".to_string()
            } else {
                d.disk
                    .partitions
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ));
        if d.offerable() {
            out.push_str("  verdict: offerable target (execution still gated)\n");
        } else {
            for r in &d.refusals {
                out.push_str(&format!("  refused: {}\n", r.describe()));
            }
        }
    }
    out
}

/// JSON probe report for `--probe-disks --json`. Hand-built
/// with the model module's string escaper; no new deps.
pub fn render_json(result: &ProbeResult) -> String {
    let esc = crate::model::json_str;
    let mut out = format!("{{\"note\":{},\"disks\":[", esc(&result.note));
    for (i, d) in result.disks.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let refusals: Vec<String> = d.refusals.iter().map(|r| esc(&r.describe())).collect();
        out.push_str(&format!(
            "{{\"device\":{},\"model\":{},\"serial\":{},\"size_gib\":{},\"removable\":{},\"boot_medium\":{},\"offerable\":{},\"refusals\":[{}]}}",
            esc(&d.disk.device),
            esc(&d.disk.model),
            esc(d.disk.serial.as_deref().unwrap_or("")),
            d.disk.size_gib,
            d.disk.removable,
            d.disk.is_boot_medium,
            d.offerable(),
            refusals.join(","),
        ));
    }
    out.push_str("]}\n");
    out
}

/// One `/dev/disk/by-*` identity link: kind is "label",
/// "uuid", or "partlabel"; name is the link name (label or
/// UUID, `\xNN` escapes decoded); device is the basename it
/// points at (`sda1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityLink {
    pub kind: String,
    pub name: String,
    pub device: String,
}

/// Decode udev `\xNN` escapes in by-label names. Malformed
/// escapes stay literal; never panics on hostile names.
pub fn decode_udev_name(name: &str) -> String {
    let bytes = name.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1] == b'x'
            && (bytes[i + 2] as char).is_ascii_hexdigit()
            && (bytes[i + 3] as char).is_ascii_hexdigit()
        {
            let hex = &name[i + 2..i + 4];
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Apply by-* identity links to probed partitions. Pure.
/// First link of a kind wins; labels prefer by-label over
/// by-partlabel; unknown devices are ignored.
pub fn apply_identity_links(disks: &mut [ProbedDisk], links: &[IdentityLink]) {
    for link in links {
        for disk in disks.iter_mut() {
            for part in disk.disk.partitions.iter_mut() {
                if part.name != format!("/dev/{}", link.device) {
                    continue;
                }
                match link.kind.as_str() {
                    "uuid" if part.uuid.is_empty() => part.uuid = link.name.clone(),
                    "label" => part.label = decode_udev_name(&link.name),
                    "partlabel" if part.label.is_empty() => {
                        part.label = decode_udev_name(&link.name)
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Filesystem magic detection over a read-only header
/// buffer (blkid-style signatures). Returns `None` for
/// truncated/unknown buffers — never guesses. Offsets:
/// ext2/3/4 magic 0xEF53 at 1080, btrfs at 65600, XFS at 0,
/// NTFS OEM at 3, FAT32 at 82, FAT12/16 at 54, LUKS at 0,
/// swap signature at 4086, ISO9660 CD001 at 32769.
pub fn detect_fs_magic(buf: &[u8]) -> Option<&'static str> {
    let has = |off: usize, magic: &[u8]| {
        buf.len() >= off + magic.len() && &buf[off..off + magic.len()] == magic
    };
    if has(0, b"LUKS\xba\xbe") {
        return Some("crypto_LUKS");
    }
    if has(0, b"XFSB") {
        return Some("xfs");
    }
    if has(3, b"NTFS    ") {
        return Some("ntfs");
    }
    if has(65600, b"_BHRfS_M") {
        return Some("btrfs");
    }
    if has(1080, &[0x53, 0xef]) {
        // ext4 vs ext2/3 needs feature flags; report ext4
        // only with the extents incompat feature (0x40 at
        // superblock+96), else honest ext2/3 family name.
        if buf.len() >= 1080 + 100 && buf[1080 + 96] & 0x40 != 0 {
            return Some("ext4");
        }
        return Some("ext2/3");
    }
    if has(82, b"FAT32   ") {
        return Some("vfat");
    }
    if has(54, b"FAT12   ") || has(54, b"FAT16   ") {
        return Some("vfat");
    }
    if has(4086, b"SWAPSPACE2") || has(4086, b"SWAP-SPACE") {
        return Some("swap");
    }
    if has(32769, b"CD001") {
        return Some("iso9660");
    }
    None
}

/// Live enrichment (Linux): by-label/by-uuid/by-partlabel
/// links plus read-only header magic for partitions whose
/// fs is still unknown. Opening a device node read-only
/// can fail without privileges — that stays "unknown",
/// never an error and never a write.
fn enrich_partition_identities(disks: &mut [ProbedDisk]) {
    #[cfg(target_os = "linux")]
    {
        let mut links = Vec::new();
        for kind in ["label", "uuid", "partlabel"] {
            {
                for e in crate::capped_dir_entries(
                    std::path::Path::new(&format!("/dev/disk/by-{kind}")),
                    4096,
                ) {
                    if let Ok(target) = std::fs::read_link(e.path()) {
                        if let Some(device) =
                            target.file_name().map(|n| n.to_string_lossy().into_owned())
                        {
                            links.push(IdentityLink {
                                kind: kind.into(),
                                name: e.file_name().to_string_lossy().into_owned(),
                                device,
                            });
                        }
                    }
                }
            }
        }
        apply_identity_links(disks, &links);
        use std::io::Read;
        for disk in disks.iter_mut() {
            for part in disk.disk.partitions.iter_mut() {
                if part.fs != "unknown" {
                    continue;
                }
                let mut buf = vec![0u8; 70 * 1024];
                // O_NONBLOCK: a fifo planted at the device
                // path must not hang the probe (a real block
                // device ignores the flag for this read).
                let mut opts = std::fs::OpenOptions::new();
                opts.read(true);
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    opts.custom_flags(0o4000); // O_NONBLOCK (Linux)
                }
                if let Ok(mut f) = opts.open(&part.name) {
                    if let Ok(n) = f.read(&mut buf) {
                        if let Some(fs) = detect_fs_magic(&buf[..n]) {
                            part.fs = fs.into();
                        }
                    }
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = disks;
    }
}

/// Wire probe verdicts into wizard state. Pure given inputs:
/// probed disks replace demo disks only when the probe found
/// at least one disk; otherwise labelled demo data stays and
/// the reason is surfaced, never silent fiction. Selected
/// disk defaults to the first offerable disk. Requirements
/// and hardware notes replace demo verdicts when supplied.
pub fn apply_probe_to_state(
    state: &mut crate::model::InstallerState,
    mut result: ProbeResult,
    requirements: Option<(crate::model::Requirements, Vec<String>)>,
    hardware_note: Option<String>,
) {
    let mut notes = Vec::new();
    if result.disks.is_empty() {
        state.data_source = format!("demo data (probe unavailable: {})", result.note);
    } else {
        let offerable = result.disks.iter().filter(|d| d.offerable()).count();
        // Offerable targets first (largest first), refused
        // after: a live system can expose a dozen loop/dm
        // devices that must not bury the real targets.
        let mut disks = result.disks;
        disks.sort_by(|a, b| {
            b.offerable()
                .cmp(&a.offerable())
                .then(b.disk.size_gib.cmp(&a.disk.size_gib))
        });
        state.disk = disks.iter().position(|d| d.offerable()).unwrap_or(0);
        result.disks = disks;
        state.disks = result.disks.into_iter().map(|d| d.disk).collect();
        state.manual_root = None;
        state.manual_esp = None;
        state.data_source =
            format!("probed from this machine (read-only; {offerable} offerable target(s))");
        if offerable == 0 {
            notes.push(
                "no offerable install target found; every probed disk is refused (see Partitions)"
                    .into(),
            );
        }
    }
    if !result.note.is_empty() {
        notes.push(result.note);
    }
    if let Some((req, req_notes)) = requirements {
        state.requirements = req;
        notes.extend(req_notes);
    }
    if let Some(hw) = hardware_note {
        notes.push(hw);
    }
    state.probe_notes = notes;
}

/// Live wizard state: demo-shaped defaults (user fields are
/// still the labelled demo seed; execution is dry-run only)
/// with disks/requirements/hardware replaced by read-only
/// probes where available.
pub fn probed_state() -> crate::model::InstallerState {
    let mut state = crate::model::InstallerState::demo();
    let hw = crate::hardware::probe_hardware();
    let hw_note = format!(
        "hardware: {}; firmware: {}",
        hw.note,
        crate::hardware::firmware_verdict(&hw.firmware)
    );
    apply_probe_to_state(
        &mut state,
        probe_live_system(),
        Some(probe_requirements()),
        Some(hw_note),
    );
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(name: &str, gib: u64, removable: bool, parts: &[&str]) -> BlockFacts {
        BlockFacts {
            name: name.into(),
            size_sectors: gib * 1024 * 1024 * 2,
            removable,
            model: format!("Model {name}"),
            serial: None,
            partitions: parts.iter().map(|s| s.to_string()).collect(),
            partition_sizes: parts
                .iter()
                .map(|s| (s.to_string(), gib * 1024 * 1024))
                .collect(),
        }
    }

    #[test]
    fn mounts_unescape_octal_and_skip_garbage() {
        let mounts = parse_mounts(
            "/dev/sda1 / ext4 rw 0 0\n\
             /dev/sdb1 /media/My\\040USB vfat rw 0 0\n\
             garbage line\n\
             proc /proc proc rw 0 0\n\
             /dev/sda1 / ext4 rw 0 0\n",
        );
        assert_eq!(mounts.len(), 3);
        assert_eq!(mounts[1].target, "/media/My USB");
    }

    #[test]
    fn partitions_parse_skips_header_and_truncation() {
        let rows = parse_partitions(
            "major minor  #blocks  name\n\n   8        0  500107608 sda\n   8        1    1048576 sda1\n   8        2  truncated",
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "sda");
    }

    #[test]
    fn boot_medium_and_root_disk_are_refused() {
        let f = vec![
            facts("sda", 256, false, &["sda1", "sda2"]),
            facts("sdb", 32, true, &["sdb1"]),
            facts("nvme0n1", 512, false, &["nvme0n1p1"]),
        ];
        let mounts = parse_mounts(
            "/dev/sda2 / ext4 rw 0 0\n\
             /dev/sdb1 /run/live/medium iso9660 ro 0 0\n",
        );
        let disks = classify(&f, &mounts);
        assert!(disks[0].refusals.contains(&TargetRefusal::HostsRunningRoot));
        assert!(disks[1].refusals.contains(&TargetRefusal::BootMedium));
        assert!(disks[1].disk.is_boot_medium);
        assert!(disks[2].offerable(), "unmounted nvme is offerable");
        assert_eq!(disks[2].disk.size_gib, 512);
    }

    #[test]
    fn virtual_and_unknown_size_refused() {
        let mut loop0 = facts("loop0", 4, false, &[]);
        loop0.size_sectors = 0;
        let disks = classify(&[loop0, facts("dm-0", 100, false, &[])], &[]);
        assert!(disks[0].refusals.contains(&TargetRefusal::VirtualDevice));
        assert!(disks[0].refusals.contains(&TargetRefusal::UnknownSize));
        assert!(!disks[1].offerable());
    }

    #[test]
    fn oversized_disk_size_refuses_instead_of_wrapping() {
        // 2^32 GiB + 512 GiB must not wrap to a 512 GiB
        // offerable disk sealing the wrong identity.
        let mut huge = facts("sda", 512, false, &["sda1"]);
        huge.size_sectors = (u64::from(u32::MAX) + 1 + 512) * 1024 * 1024 * 2;
        huge.partition_sizes = vec![("sda1".into(), huge.size_sectors)];
        let disks = classify(&[huge], &[]);
        assert!(!disks[0].offerable());
        assert!(disks[0].refusals.contains(&TargetRefusal::UnknownSize));
        assert_eq!(disks[0].disk.size_gib, u32::MAX);
        assert_eq!(disks[0].disk.partitions[0].size_gib, u32::MAX);
    }

    #[test]
    fn mounted_partition_refuses_whole_disk() {
        let f = vec![facts("vda", 64, false, &["vda1", "vda2"])];
        let mounts = parse_mounts("/dev/vda2 /mnt/data ext4 rw 0 0\n");
        let disks = classify(&f, &mounts);
        assert!(!disks[0].offerable());
        assert!(matches!(
            disks[0].refusals[0],
            TargetRefusal::HasMountedPartitions(_)
        ));
    }

    #[test]
    fn parent_disk_ambiguous_returns_none() {
        // "sda1" could belong to disk "sda" (suffix 1) — and a
        // hypothetical disk literally named "sda1" is itself a
        // disk, not a partition; parent lookup must not guess
        // when two disks both match by suffix rules.
        assert_eq!(
            parent_disk("nvme0n1p2", &["nvme0n1", "sda"]),
            Some("nvme0n1")
        );
        assert_eq!(parent_disk("sda1", &["sda", "sdb"]), Some("sda"));
        assert_eq!(parent_disk("mmcblk0p1", &["mmcblk0"]), Some("mmcblk0"));
        assert_eq!(parent_disk("sda", &["sda"]), None);
        assert_eq!(parent_disk("weird", &["sda"]), None);
    }

    #[test]
    fn non_device_mount_sources_are_ignored() {
        let f = vec![facts("sda", 128, false, &["sda1"])];
        let mounts = parse_mounts(
            "overlay / overlay rw 0 0\ntmpfs /run tmpfs rw 0 0\nUUID=abc / ext4 rw 0 0\n",
        );
        let disks = classify(&f, &mounts);
        assert!(disks[0].offerable());
    }

    #[test]
    fn report_and_json_render_refusals() {
        let f = vec![facts("sdb", 32, true, &["sdb1"])];
        let mounts = parse_mounts("/dev/sdb1 /run/live/medium iso9660 ro 0 0\n");
        let result = ProbeResult {
            disks: classify(&f, &mounts),
            note: "test".into(),
        };
        assert!(render_report(&result).contains("live boot medium"));
        let json = render_json(&result);
        assert!(json.contains("\"boot_medium\":true"));
        assert!(json.contains("\"offerable\":false"));
    }
    #[test]
    fn apply_probe_wires_disks_refusals_and_selection() {
        let mounts = parse_mounts("/dev/sdb1 /run/live/medium iso9660 ro 0 0\n");
        let disks = classify(
            &[
                facts("sdb", 32, true, &["sdb1"]),
                facts("nvme0n1", 512, false, &["nvme0n1p1"]),
                facts("loop0", 4, false, &[]),
            ],
            &mounts,
        );
        let mut state = crate::model::InstallerState::demo();
        apply_probe_to_state(
            &mut state,
            ProbeResult {
                disks,
                note: "fixture".into(),
            },
            None,
            Some("hardware: fixture".into()),
        );
        assert!(state.data_source.contains("probed from this machine"));
        assert_eq!(state.selected_disk().unwrap().device, "/dev/nvme0n1");
        assert_eq!(state.disks[0].device, "/dev/nvme0n1");
        let boot = state
            .disks
            .iter()
            .position(|d| d.device == "/dev/sdb")
            .unwrap();
        assert!(state.disks[boot]
            .refusal
            .as_deref()
            .unwrap()
            .contains("boot medium"));
        let virt = state
            .disks
            .iter()
            .position(|d| d.device == "/dev/loop0")
            .unwrap();
        assert!(state.disks[virt].refusal.is_some());
        // Refused selection blocks the Partitions step.
        state.disk = boot;
        let errs = state.step_errors(crate::model::Step::Partitions);
        assert!(
            errs.iter().any(|e| e.contains("live boot medium")),
            "{errs:?}"
        );
        state.disk = virt;
        let errs = state.step_errors(crate::model::Step::Partitions);
        assert!(
            errs.iter().any(|e| e.contains("refused as target")),
            "{errs:?}"
        );
        assert!(state.probe_notes.iter().any(|n| n.contains("hardware")));
    }

    #[test]
    fn apply_probe_empty_keeps_labelled_demo() {
        let mut state = crate::model::InstallerState::demo();
        apply_probe_to_state(
            &mut state,
            ProbeResult {
                disks: Vec::new(),
                note: "no /sys/block".into(),
            },
            None,
            None,
        );
        assert!(state.data_source.contains("demo data"));
        assert!(state.data_source.contains("no /sys/block"));
        assert_eq!(state.disks.len(), 3);
    }

    #[test]
    fn partition_size_and_mounted_fs_come_from_probe() {
        let mounts = parse_mounts("/dev/sda1 / ext4 rw 0 0\n");
        let disks = classify(&[facts("sda", 256, false, &["sda1", "sda2"])], &mounts);
        let parts = &disks[0].disk.partitions;
        assert_eq!(parts[0].fs, "ext4");
        assert!(parts[0].size_gib > 0);
        assert_eq!(parts[1].fs, "unknown");
        assert!(parts[1].uuid.is_empty());
    }

    #[test]
    fn esp_512mib_keeps_mib_precision() {
        let mut f = facts("nvme0n1", 512, false, &["nvme0n1p1", "nvme0n1p2"]);
        // 512 MiB ESP = 512 * 2048 sectors; 100 GiB root.
        f.partition_sizes = vec![
            ("nvme0n1p1".into(), 512 * 2048),
            ("nvme0n1p2".into(), 100 * 1024 * 2048),
        ];
        let disks = classify(&[f], &[]);
        let esp = &disks[0].disk.partitions[0];
        assert_eq!(esp.size_mib, 512);
        assert_eq!(esp.size_gib, 0, "GiB floor is display-only");
        assert_eq!(esp.effective_size_mib(), 512);
    }

    #[test]
    fn identity_links_fill_label_uuid_and_decode_escapes() {
        let mut disks = classify(&[facts("sda", 256, false, &["sda1"])], &[]);
        apply_identity_links(
            &mut disks,
            &[
                IdentityLink {
                    kind: "partlabel".into(),
                    name: "EFI\\x20System".into(),
                    device: "sda1".into(),
                },
                IdentityLink {
                    kind: "label".into(),
                    name: "CRABBY\\x20ROOT".into(),
                    device: "sda1".into(),
                },
                IdentityLink {
                    kind: "uuid".into(),
                    name: "1234-ABCD".into(),
                    device: "sda1".into(),
                },
                IdentityLink {
                    kind: "uuid".into(),
                    name: "second-ignored".into(),
                    device: "sda1".into(),
                },
                IdentityLink {
                    kind: "label".into(),
                    name: "ghost".into(),
                    device: "sdz9".into(),
                },
            ],
        );
        let part = &disks[0].disk.partitions[0];
        assert_eq!(part.label, "CRABBY ROOT");
        assert_eq!(part.uuid, "1234-ABCD");
        assert_eq!(decode_udev_name("bad\\xZZ\\"), "bad\\xZZ\\");
    }

    #[test]
    fn fs_magic_fixtures_and_truncation() {
        let mut ext4 = vec![0u8; 2048];
        ext4[1080] = 0x53;
        ext4[1081] = 0xef;
        ext4[1080 + 96] = 0x40;
        assert_eq!(detect_fs_magic(&ext4), Some("ext4"));
        let mut ext2 = vec![0u8; 2048];
        ext2[1080] = 0x53;
        ext2[1081] = 0xef;
        assert_eq!(detect_fs_magic(&ext2), Some("ext2/3"));
        let mut fat = vec![0u8; 512];
        fat[82..90].copy_from_slice(b"FAT32   ");
        assert_eq!(detect_fs_magic(&fat), Some("vfat"));
        let mut ntfs = vec![0u8; 512];
        ntfs[3..11].copy_from_slice(b"NTFS    ");
        assert_eq!(detect_fs_magic(&ntfs), Some("ntfs"));
        let mut luks = vec![0u8; 512];
        luks[0..6].copy_from_slice(b"LUKS\xba\xbe");
        assert_eq!(detect_fs_magic(&luks), Some("crypto_LUKS"));
        let mut swap = vec![0u8; 8192];
        swap[4086..4096].copy_from_slice(b"SWAPSPACE2");
        assert_eq!(detect_fs_magic(&swap), Some("swap"));
        let mut iso = vec![0u8; 40000];
        iso[32769..32774].copy_from_slice(b"CD001");
        assert_eq!(detect_fs_magic(&iso), Some("iso9660"));
        assert_eq!(detect_fs_magic(&[]), None);
        assert_eq!(detect_fs_magic(&[0u8; 100]), None);
        assert_eq!(detect_fs_magic(&ext4[..1081]), None);
    }

    /// Fixture sysfs block dir: `<root>/device/{serial,wwid}`
    /// written only when the corresponding value is `Some`.
    fn serial_fixture(tag: &str, serial: Option<&[u8]>, wwid: Option<&[u8]>) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("crabby-serial-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let device = root.join("device");
        std::fs::create_dir_all(&device).unwrap();
        if let Some(bytes) = serial {
            std::fs::write(device.join("serial"), bytes).unwrap();
        }
        if let Some(bytes) = wwid {
            std::fs::write(device.join("wwid"), bytes).unwrap();
        }
        root
    }

    #[test]
    fn normalize_serial_collapses_and_rejects() {
        assert_eq!(
            normalize_serial("  WD-WCC4N1234567 \n").as_deref(),
            Some("WD-WCC4N1234567")
        );
        assert_eq!(
            normalize_serial("t10.ATA     MODEL    SERIAL\n").as_deref(),
            Some("t10.ATA MODEL SERIAL")
        );
        assert_eq!(
            normalize_serial("\tnaa.5000c500a1b2c3d4\r\n").as_deref(),
            Some("naa.5000c500a1b2c3d4")
        );
        assert_eq!(normalize_serial("a\t\tb  c").as_deref(), Some("a b c"));
        // Exactly 64 printable chars is the sealed maximum.
        assert_eq!(normalize_serial(&"A".repeat(64)).unwrap().len(), 64);
        assert_eq!(normalize_serial(&"A".repeat(65)), None);
        assert_eq!(normalize_serial(""), None);
        assert_eq!(normalize_serial("  \t\n "), None);
        assert_eq!(normalize_serial("ABC\u{1}DEF"), None, "control char");
        assert_eq!(normalize_serial("ABC\u{7f}DEF"), None, "DEL");
        assert_eq!(normalize_serial("ABCéDEF"), None, "non-ASCII");
    }

    #[test]
    fn serial_read_prefers_serial_then_wwid() {
        // Both present: serial wins, padding normalised.
        let root = serial_fixture(
            "both",
            Some(b"  S3Z9NB0K123456 \n"),
            Some(b"naa.5000c500a1b2c3d4\n"),
        );
        assert_eq!(read_disk_serial(&root).as_deref(), Some("S3Z9NB0K123456"));
        let _ = std::fs::remove_dir_all(&root);

        // Serial absent: wwid fallback (NVMe/SCSI shape).
        let root = serial_fixture("wwid", None, Some(b"naa.5000c500a1b2c3d4\n"));
        assert_eq!(
            read_disk_serial(&root).as_deref(),
            Some("naa.5000c500a1b2c3d4")
        );
        let _ = std::fs::remove_dir_all(&root);

        // Whitespace-padded ATA wwid collapses cleanly.
        let root = serial_fixture("ata", None, Some(b"t10.ATA     MODEL    SERIAL\n"));
        assert_eq!(
            read_disk_serial(&root).as_deref(),
            Some("t10.ATA MODEL SERIAL")
        );
        let _ = std::fs::remove_dir_all(&root);

        // Neither present: honestly None, never invented.
        let root = serial_fixture("absent", None, None);
        assert_eq!(read_disk_serial(&root), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn serial_read_rejects_unusable_values() {
        // Empty serial file falls through to a usable wwid;
        // empty both is None.
        let root = serial_fixture("empty-serial", Some(b""), Some(b"naa.5000c500a1b2c3d4\n"));
        assert_eq!(
            read_disk_serial(&root).as_deref(),
            Some("naa.5000c500a1b2c3d4")
        );
        let _ = std::fs::remove_dir_all(&root);
        let root = serial_fixture("empty-both", Some(b"\n"), Some(b"  \n"));
        assert_eq!(read_disk_serial(&root), None);
        let _ = std::fs::remove_dir_all(&root);

        // Oversize (>256-byte cap) is refused whole, not
        // truncated into a plausible identity; a usable
        // wwid still rescues the identity.
        let big = vec![b'A'; 257];
        let root = serial_fixture("oversize", Some(&big), None);
        assert_eq!(read_disk_serial(&root), None);
        let _ = std::fs::remove_dir_all(&root);
        let root = serial_fixture("oversize-wwid", Some(&big), Some(b"naa.5000c500a1b2c3d4\n"));
        assert_eq!(
            read_disk_serial(&root).as_deref(),
            Some("naa.5000c500a1b2c3d4")
        );
        let _ = std::fs::remove_dir_all(&root);

        // Control characters, non-ASCII and non-UTF-8 bytes
        // are all unusable identities.
        for (tag, bytes) in [
            ("ctrl", &b"ABC\x01DEF\n"[..]),
            ("nonascii", "ABCéDEF\n".as_bytes()),
            ("nonutf8", &b"ABC\xffDEF\n"[..]),
            (
                "toolong",
                &b"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n"[..],
            ),
        ] {
            let root = serial_fixture(tag, Some(bytes), None);
            assert_eq!(read_disk_serial(&root), None, "{tag}");
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[cfg(unix)]
    #[test]
    fn serial_read_fifo_refused_symlink_followed() {
        // A fifo planted at device/serial must refuse (never
        // block) and fall through to wwid, matching the
        // other bounded sysfs attribute reads.
        let root = serial_fixture("fifo", None, Some(b"naa.5000c500a1b2c3d4\n"));
        assert!(std::process::Command::new("mkfifo")
            .arg(root.join("device/serial"))
            .status()
            .unwrap()
            .success());
        assert_eq!(
            read_disk_serial(&root).as_deref(),
            Some("naa.5000c500a1b2c3d4")
        );
        let _ = std::fs::remove_dir_all(&root);

        // A symlink to a regular file is followed, as with
        // the existing probe reads (sysfs `device` is itself
        // a symlink).
        let root = serial_fixture("symlink", None, None);
        let target = root.join("real-serial");
        std::fs::write(&target, "SYMLINKED123\n").unwrap();
        std::os::unix::fs::symlink(&target, root.join("device/serial")).unwrap();
        assert_eq!(read_disk_serial(&root).as_deref(), Some("SYMLINKED123"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn classify_carries_serial_into_disk() {
        let mut with = facts("nvme0n1", 512, false, &["nvme0n1p1"]);
        with.serial = Some("  S3Z9NB0K123456 \n".into());
        let mut invalid = facts("sda", 256, false, &["sda1"]);
        invalid.serial = Some("bad\u{1}serial".into());
        let disks = classify(&[with, invalid, facts("sdb", 32, true, &[])], &[]);
        assert_eq!(disks[0].disk.serial.as_deref(), Some("S3Z9NB0K123456"));
        assert_eq!(disks[1].disk.serial, None, "unnormalisable is dropped");
        assert_eq!(disks[2].disk.serial, None, "absent stays absent");
    }
}

/// Parse `MemTotal` from `/proc/meminfo` text into whole GiB
/// (rounded down: a 3.9 GiB machine must not pass a 4 GiB
/// gate by rounding). `None` when absent/unparseable.
pub fn parse_memtotal_gib(meminfo: &str) -> Option<u32> {
    for line in meminfo.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kib: u64 = rest.split_whitespace().next()?.parse().ok()?;
            // Saturate, never wrap: a wrapped small value
            // could pass (or fail) the RAM gate on fiction.
            return Some(u32::try_from(kib / 1024 / 1024).unwrap_or(u32::MAX));
        }
    }
    None
}

/// Facts for real requirement checks, gathered read-only.
/// Every field is optional/honest: unknown stays unknown and
/// the corresponding check reports it instead of guessing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RequirementFacts {
    pub ram_gib: Option<u32>,
    /// `Some(true)` UEFI, `Some(false)` BIOS, `None` unknown.
    pub uefi: Option<bool>,
    /// (name, operstate) for non-loopback interfaces.
    pub interfaces: Vec<(String, String)>,
    /// (type, online) power supplies; type e.g. "Mains"/"Battery".
    pub power_supplies: Vec<(String, Option<bool>)>,
    /// Largest offerable probed disk, GiB.
    pub largest_offerable_disk_gib: Option<u32>,
}

/// Build model [`crate::model::Requirements`] from probed
/// facts plus a note per unknown. Unknown RAM/disk fail the
/// hard gates (0), unknown network/power report as warnings,
/// matching the model's gate semantics.
pub fn requirements_from_facts(
    facts: &RequirementFacts,
) -> (crate::model::Requirements, Vec<String>) {
    let mut notes = Vec::new();
    if facts.ram_gib.is_none() {
        notes.push("RAM unknown: /proc/meminfo unreadable".into());
    }
    if facts.largest_offerable_disk_gib.is_none() {
        notes.push("no offerable probed disk; disk-space gate cannot pass on demo data".into());
    }
    if facts.uefi.is_none() {
        notes.push("firmware type unknown; assuming BIOS layout".into());
    }
    let network = facts.interfaces.iter().any(|(_, state)| state == "up");
    let mains: Vec<Option<bool>> = facts
        .power_supplies
        .iter()
        .filter(|(t, _)| t == "Mains")
        .map(|(_, online)| *online)
        .collect();
    let on_ac_power = if mains.iter().any(|o| *o == Some(true)) {
        true
    } else {
        if mains.is_empty() {
            notes.push(
                "no mains power supply visible (desktop/VM?); power check is a warning".into(),
            );
        }
        // A machine with no battery and no visible mains is
        // almost certainly on AC (desktop/VM); a battery-only
        // view means discharging. Keep it a warning either way.
        !facts.power_supplies.iter().any(|(t, _)| t == "Battery")
    };
    (
        crate::model::Requirements {
            ram_gib: facts.ram_gib.unwrap_or(0),
            free_disk_gib: facts.largest_offerable_disk_gib.unwrap_or(0),
            uefi: facts.uefi.unwrap_or(false),
            network,
            on_ac_power,
        },
        notes,
    )
}

/// Read-only requirement probe (Linux): meminfo, EFI dir,
/// net operstate, power supplies, plus disk probe verdicts.
pub fn probe_requirements() -> (crate::model::Requirements, Vec<String>) {
    #[cfg(target_os = "linux")]
    {
        let mut facts = RequirementFacts {
            ram_gib: crate::read_bounded_text_capped(
                std::path::Path::new("/proc/meminfo"),
                262_144,
            )
            .ok()
            .and_then(|t| parse_memtotal_gib(&t)),
            uefi: Some(std::path::Path::new("/sys/firmware/efi").is_dir()),
            ..Default::default()
        };
        {
            for e in crate::capped_dir_entries(std::path::Path::new("/sys/class/net"), 4096) {
                let name = e.file_name().to_string_lossy().into_owned();
                if name == "lo" {
                    continue;
                }
                let state = crate::read_bounded_text_capped(
                    std::path::Path::new(&format!("/sys/class/net/{name}/operstate")),
                    4096,
                )
                .unwrap_or_default()
                .trim()
                .to_string();
                facts.interfaces.push((name, state));
            }
        }
        {
            for e in
                crate::capped_dir_entries(std::path::Path::new("/sys/class/power_supply"), 4096)
            {
                let name = e.file_name().to_string_lossy().into_owned();
                let base = format!("/sys/class/power_supply/{name}");
                let kind = crate::read_bounded_text_capped(
                    std::path::Path::new(&format!("{base}/type")),
                    4096,
                )
                .unwrap_or_default()
                .trim()
                .to_string();
                let online = crate::read_bounded_text_capped(
                    std::path::Path::new(&format!("{base}/online")),
                    4096,
                )
                .ok()
                .and_then(|s| match s.trim() {
                    "1" => Some(true),
                    "0" => Some(false),
                    _ => None,
                });
                if !kind.is_empty() {
                    facts.power_supplies.push((kind, online));
                }
            }
        }
        facts.largest_offerable_disk_gib = probe_live_system()
            .disks
            .iter()
            .filter(|d| d.offerable())
            .map(|d| d.disk.size_gib)
            .max();
        requirements_from_facts(&facts)
    }
    #[cfg(not(target_os = "linux"))]
    {
        requirements_from_facts(&RequirementFacts::default())
    }
}

#[cfg(test)]
mod requirement_tests {
    use super::*;

    #[test]
    fn memtotal_rounds_down() {
        assert_eq!(
            parse_memtotal_gib("MemTotal:       16384000 kB\nMemFree: 1 kB\n"),
            Some(15)
        );
        assert_eq!(parse_memtotal_gib("nothing here"), None);
        assert_eq!(parse_memtotal_gib("MemTotal: junk kB"), None);
        // Huge values saturate instead of wrapping modulo
        // 2^32 GiB into a plausible-looking RAM size.
        assert_eq!(
            parse_memtotal_gib("MemTotal: 18446744073709551615 kB\n"),
            Some(u32::MAX)
        );
    }

    #[test]
    fn unknown_facts_fail_hard_gates_honestly() {
        let (req, notes) = requirements_from_facts(&RequirementFacts::default());
        assert!(!req.hard_gates_ok());
        assert_eq!(notes.len(), 4); // RAM, disk, firmware, power
    }

    #[test]
    fn probed_facts_pass_and_battery_warns() {
        let facts = RequirementFacts {
            ram_gib: Some(16),
            uefi: Some(true),
            interfaces: vec![("wlan0".into(), "up".into())],
            power_supplies: vec![("Battery".into(), None)],
            largest_offerable_disk_gib: Some(512),
        };
        let (req, _) = requirements_from_facts(&facts);
        assert!(req.hard_gates_ok());
        assert!(req.network);
        assert!(!req.on_ac_power, "battery-only view = on battery");
    }
}
