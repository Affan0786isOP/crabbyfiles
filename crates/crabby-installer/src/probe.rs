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
    /// Partition child names (`sda1`, `nvme0n1p2`, ...).
    pub partitions: Vec<String>,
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
            if f.size_sectors == 0 {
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
            let size_gib = (f.size_sectors / 2 / 1024 / 1024) as u32;
            ProbedDisk {
                disk: Disk {
                    device: format!("/dev/{}", f.name),
                    model: if f.model.trim().is_empty() {
                        "Unknown model (probed)".into()
                    } else {
                        f.model.trim().to_string()
                    },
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
                            // Per-partition size/fs/label need
                            // blkid-style probing; honestly
                            // unknown here, never invented.
                            size_gib: 0,
                            fs: "unknown".into(),
                            label: String::new(),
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
        let mounts = std::fs::read_to_string("/proc/mounts")
            .map(|t| parse_mounts(&t))
            .unwrap_or_default();
        let mut facts = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/sys/block") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let base = format!("/sys/block/{name}");
                let read = |p: &str| {
                    std::fs::read_to_string(format!("{base}/{p}"))
                        .unwrap_or_default()
                        .trim()
                        .to_string()
                };
                let size_sectors: u64 = read("size").parse().unwrap_or(0);
                let mut partitions: Vec<String> = std::fs::read_dir(&base)
                    .map(|rd| {
                        rd.flatten()
                            .map(|e| e.file_name().to_string_lossy().into_owned())
                            .filter(|n| {
                                n.starts_with(&name)
                                    && std::path::Path::new(&format!("{base}/{n}/partition"))
                                        .exists()
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                partitions.sort();
                facts.push(BlockFacts {
                    removable: read("removable") == "1",
                    model: read("device/model"),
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
        let disks = classify(&facts, &mounts);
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
            "{}  {}  {} GiB{}  partitions: {}\n",
            d.disk.device,
            d.disk.model,
            d.disk.size_gib,
            if d.disk.removable { "  removable" } else { "" },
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
            "{{\"device\":{},\"model\":{},\"size_gib\":{},\"removable\":{},\"boot_medium\":{},\"offerable\":{},\"refusals\":[{}]}}",
            esc(&d.disk.device),
            esc(&d.disk.model),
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
            partitions: parts.iter().map(|s| s.to_string()).collect(),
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
}

/// Parse `MemTotal` from `/proc/meminfo` text into whole GiB
/// (rounded down: a 3.9 GiB machine must not pass a 4 GiB
/// gate by rounding). `None` when absent/unparseable.
pub fn parse_memtotal_gib(meminfo: &str) -> Option<u32> {
    for line in meminfo.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kib: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some((kib / 1024 / 1024) as u32);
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
            ram_gib: std::fs::read_to_string("/proc/meminfo")
                .ok()
                .and_then(|t| parse_memtotal_gib(&t)),
            uefi: Some(std::path::Path::new("/sys/firmware/efi").is_dir()),
            ..Default::default()
        };
        if let Ok(rd) = std::fs::read_dir("/sys/class/net") {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name == "lo" {
                    continue;
                }
                let state = std::fs::read_to_string(format!("/sys/class/net/{name}/operstate"))
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                facts.interfaces.push((name, state));
            }
        }
        if let Ok(rd) = std::fs::read_dir("/sys/class/power_supply") {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let base = format!("/sys/class/power_supply/{name}");
                let kind = std::fs::read_to_string(format!("{base}/type"))
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let online = std::fs::read_to_string(format!("{base}/online"))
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
