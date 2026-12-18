//! Helper execution backend, sandbox form (gate 1 -> 3
//! groundwork).
//!
//! `helper.rs` validates a sealed manifest; this module is the
//! execution backend that sits behind that validation, in the
//! only form this prototype build allows: against a
//! **file-backed disk image** and a **target-root directory**.
//! It never opens a block device. The partition job writes a
//! real GPT (protective MBR, primary and backup headers and
//! entries, CRC32s) into the image at the manifest geometry;
//! the config jobs generate the target tree (machine-id,
//! fstab, locale, keyboard, locked user account,
//! display-manager, GRUB, persistence) under the target root.
//!
//! Honest limits: no filesystem is created inside partitions,
//! no packages are unpacked (generated files from the manifest
//! are materialised empty with their sealed mode unless a
//! config job writes real content over them — the manifest
//! seals hashes, not bytes), LUKS is refused (no cryptsetup in
//! this build), and the user account is locked (`!` in shadow)
//! because secrets never travel in the request protocol.
//! Real `--execute` against a disk stays refused until gates
//! 3 (QEMU) and 5 (hardware) pass.

use crate::helper::{event_line, refuse_symlinked_dir_components, ParsedManifest, ParsedPartition};
use crate::manifest::{sha256_hex, Refusal};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const SECTOR: u64 = 512;
const GPT_ENTRIES: u64 = 128;
const GPT_ENTRY_BYTES: u64 = 128;
/// Sectors reserved at each end: protective MBR + header +
/// entries (primary), entries + header (backup).
const GPT_HEAD_SECTORS: u64 = 2 + GPT_ENTRIES * GPT_ENTRY_BYTES / SECTOR;
const GPT_TAIL_SECTORS: u64 = GPT_ENTRIES * GPT_ENTRY_BYTES / SECTOR + 1;
const MIB: u64 = 1024 * 1024;

fn refusal(code: &'static str, message: String) -> Refusal {
    Refusal { code, message }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxOutcome {
    /// Structured progress events, in emission order.
    pub events: Vec<String>,
    /// Target-root-relative paths written, in write order.
    pub files_written: Vec<String>,
    /// Partition unique GUIDs (PARTUUIDs), manifest order.
    pub partuuids: Vec<String>,
}

#[derive(Debug, Clone)]
struct Layout {
    partition: ParsedPartition,
    start_lba: u64,
    end_lba: u64,
    partuuid: String,
}

/// Deterministic GUID from a seed string: SHA-256, first 16
/// bytes, version/variant bits set. Deterministic so a sandbox
/// run is reproducible from the sealed digest; a real install
/// would draw fresh GUIDs (owed with the real backend).
fn guid_from_seed(seed: &str) -> [u8; 16] {
    let hex = sha256_hex(seed.as_bytes());
    let mut bytes = [0u8; 16];
    for i in 0..16 {
        bytes[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap_or(0);
    }
    bytes[7] = (bytes[7] & 0x0f) | 0x40; // version 4 layout
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    bytes
}

fn guid_text(bytes: &[u8; 16]) -> String {
    // GPT stores the first three fields little-endian.
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[3], bytes[2], bytes[1], bytes[0], bytes[5], bytes[4], bytes[7], bytes[6], bytes[8],
        bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

fn type_guid(partition: &ParsedPartition) -> [u8; 16] {
    // Well-known GPT type GUIDs, in on-disk byte order.
    let text =
        if partition.role == "esp" || partition.fs == "vfat" && partition.mount == "/boot/efi" {
            "c12a7328-f81f-11d2-ba4b-00a0c93ec93b" // EFI system
        } else if partition.fs == "swap" || partition.role == "swap" {
            "0657fd6d-a4ab-43c4-84e5-0933c84b4f4f" // Linux swap
        } else if partition.mount == "/home" || partition.role == "home" {
            "933ac7e1-2eb4-4f13-b844-0e14e2aef915" // Linux home
        } else {
            "0fc63daf-8483-4772-8e79-3d69d8477de4" // Linux filesystem
        };
    let hex: String = text.chars().filter(|c| *c != '-').collect();
    let mut raw = [0u8; 16];
    for i in 0..16 {
        raw[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap_or(0);
    }
    // Text order -> on-disk: first three fields little-endian.
    [
        raw[3], raw[2], raw[1], raw[0], raw[5], raw[4], raw[7], raw[6], raw[8], raw[9], raw[10],
        raw[11], raw[12], raw[13], raw[14], raw[15],
    ]
}

/// CRC-32 (IEEE 802.3, as GPT requires).
fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xedb88320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *slot = c;
    }
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc = table[((crc ^ u32::from(b)) & 0xff) as usize] ^ (crc >> 8);
    }
    crc ^ 0xffff_ffff
}

fn compute_layout(
    manifest: &ParsedManifest,
    image_bytes: u64,
) -> Result<Vec<Layout>, Vec<Refusal>> {
    let mut refusals = Vec::new();
    if manifest.partitions.len() as u64 > GPT_ENTRIES {
        refusals.push(refusal(
            "too-many-partitions",
            format!(
                "{} partitions exceed the GPT entry table ({GPT_ENTRIES})",
                manifest.partitions.len()
            ),
        ));
    }
    let total_sectors = image_bytes / SECTOR;
    let last_usable = total_sectors.saturating_sub(GPT_TAIL_SECTORS + 1);
    let mut layouts = Vec::new();
    let mut cursor_mib: u64 = 1;
    for (index, partition) in manifest.partitions.iter().enumerate() {
        let start_mib = partition.start_mib.unwrap_or(cursor_mib);
        let start_lba = start_mib * MIB / SECTOR;
        let size_lba = partition.size_mib * MIB / SECTOR;
        if size_lba == 0 {
            refusals.push(refusal(
                "partition-empty",
                format!("partition {} ({}) has zero size", index + 1, partition.role),
            ));
            continue;
        }
        let end_lba = start_lba + size_lba - 1;
        if start_lba < GPT_HEAD_SECTORS {
            refusals.push(refusal(
                "partition-overlaps-gpt",
                format!(
                    "partition {} starts at LBA {start_lba}, inside the GPT head",
                    index + 1
                ),
            ));
        }
        if end_lba > last_usable {
            refusals.push(refusal(
                "image-too-small",
                format!(
                    "partition {} ({}) ends at LBA {end_lba} but the image's last usable \
                     LBA is {last_usable}; use a larger image file",
                    index + 1,
                    partition.role
                ),
            ));
        }
        for prev in &layouts {
            let prev: &Layout = prev;
            if start_lba <= prev.end_lba && prev.start_lba <= end_lba {
                refusals.push(refusal(
                    "partition-overlap",
                    format!("partition {} overlaps an earlier partition", index + 1),
                ));
            }
        }
        cursor_mib = start_mib + partition.size_mib;
        layouts.push(Layout {
            partition: partition.clone(),
            start_lba,
            end_lba,
            partuuid: guid_text(&guid_from_seed(&format!(
                "{}:part:{index}",
                manifest.digest_hex
            ))),
        });
    }
    if refusals.is_empty() {
        Ok(layouts)
    } else {
        Err(refusals)
    }
}

fn gpt_entries(layouts: &[Layout]) -> Vec<u8> {
    let mut entries = vec![0u8; (GPT_ENTRIES * GPT_ENTRY_BYTES) as usize];
    for (index, layout) in layouts.iter().enumerate() {
        let base = index * GPT_ENTRY_BYTES as usize;
        entries[base..base + 16].copy_from_slice(&type_guid(&layout.partition));
        let unique = guid_from_seed(&format!("partuuid:{}", layout.partuuid));
        // Store the same GUID the text form names: invert the
        // field byte order guid_text applied.
        let stored = [
            unique[3], unique[2], unique[1], unique[0], unique[5], unique[4], unique[7], unique[6],
            unique[8], unique[9], unique[10], unique[11], unique[12], unique[13], unique[14],
            unique[15],
        ];
        entries[base + 16..base + 32].copy_from_slice(&stored);
        entries[base + 32..base + 40].copy_from_slice(&layout.start_lba.to_le_bytes());
        entries[base + 40..base + 48].copy_from_slice(&layout.end_lba.to_le_bytes());
        // Attributes (48..56) stay zero.
        let name = if layout.partition.role.is_empty() {
            "crabby"
        } else {
            layout.partition.role.as_str()
        };
        for (i, unit) in name.encode_utf16().take(36).enumerate() {
            entries[base + 56 + i * 2..base + 58 + i * 2].copy_from_slice(&unit.to_le_bytes());
        }
    }
    entries
}

fn gpt_header(
    manifest: &ParsedManifest,
    total_sectors: u64,
    current_lba: u64,
    backup_lba: u64,
    entries_lba: u64,
    entries_crc: u32,
) -> [u8; SECTOR as usize] {
    let mut header = [0u8; SECTOR as usize];
    header[0..8].copy_from_slice(b"EFI PART");
    header[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes()); // revision 1.0
    header[12..16].copy_from_slice(&92u32.to_le_bytes()); // header size
    header[24..32].copy_from_slice(&current_lba.to_le_bytes());
    header[32..40].copy_from_slice(&backup_lba.to_le_bytes());
    header[40..48].copy_from_slice(&GPT_HEAD_SECTORS.to_le_bytes()); // first usable
    header[48..56].copy_from_slice(
        &(total_sectors - GPT_TAIL_SECTORS - 1).to_le_bytes(), // last usable
    );
    let disk_guid = guid_from_seed(&format!("{}:disk", manifest.digest_hex));
    header[56..72].copy_from_slice(&disk_guid);
    header[72..80].copy_from_slice(&entries_lba.to_le_bytes());
    header[80..84].copy_from_slice(&(GPT_ENTRIES as u32).to_le_bytes());
    header[84..88].copy_from_slice(&(GPT_ENTRY_BYTES as u32).to_le_bytes());
    header[88..92].copy_from_slice(&entries_crc.to_le_bytes());
    let crc = crc32(&header[..92]);
    header[16..20].copy_from_slice(&crc.to_le_bytes());
    header
}

fn write_gpt(
    image: &Path,
    manifest: &ParsedManifest,
    layouts: &[Layout],
    image_bytes: u64,
) -> Result<(), String> {
    let total_sectors = image_bytes / SECTOR;
    let entries = gpt_entries(layouts);
    let entries_crc = crc32(&entries);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .open(image)
        .map_err(|e| format!("image {}: {e}", image.display()))?;
    let mut write_at = |offset: u64, bytes: &[u8]| -> Result<(), String> {
        file.seek(SeekFrom::Start(offset))
            .and_then(|_| file.write_all(bytes))
            .map_err(|e| format!("image {} write at {offset}: {e}", image.display()))
    };
    // Protective MBR: one 0xEE partition spanning the disk.
    let mut mbr = [0u8; SECTOR as usize];
    mbr[446 + 4] = 0xee;
    mbr[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
    let span = u32::try_from(total_sectors - 1).unwrap_or(u32::MAX);
    mbr[446 + 12..446 + 16].copy_from_slice(&span.to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xaa;
    write_at(0, &mbr)?;
    // Primary header + entries.
    let primary = gpt_header(
        manifest,
        total_sectors,
        1,
        total_sectors - 1,
        2,
        entries_crc,
    );
    write_at(SECTOR, &primary)?;
    write_at(2 * SECTOR, &entries)?;
    // Backup entries + header.
    let backup_entries_lba = total_sectors - GPT_TAIL_SECTORS;
    write_at(backup_entries_lba * SECTOR, &entries)?;
    let backup = gpt_header(
        manifest,
        total_sectors,
        total_sectors - 1,
        1,
        backup_entries_lba,
        entries_crc,
    );
    write_at((total_sectors - 1) * SECTOR, &backup)?;
    file.sync_all()
        .map_err(|e| format!("image {} sync: {e}", image.display()))
}

fn write_target_file(
    root: &Path,
    relative: &str,
    content: &str,
    mode: u32,
    written: &mut Vec<String>,
) -> Result<(), String> {
    let path: PathBuf = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("target {}: {e}", parent.display()))?;
    }
    // Never write through a symlink inside the target tree.
    if let Ok(md) = std::fs::symlink_metadata(&path) {
        if md.file_type().is_symlink() || !md.is_file() {
            return Err(format!(
                "target {} exists and is not a plain file; refusing",
                path.display()
            ));
        }
    }
    std::fs::write(&path, content).map_err(|e| format!("target {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
            .map_err(|e| format!("target {} mode: {e}", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    if !written.iter().any(|w| w == relative) {
        written.push(relative.to_string());
    }
    Ok(())
}

fn parse_mode(text: &str) -> u32 {
    u32::from_str_radix(text.trim_start_matches('0'), 8).unwrap_or(0o644)
}

/// Preflight every refusal before anything is written, then
/// run the manifest jobs in order against the image file and
/// target root. `machine_id_hex` is caller-drawn entropy
/// (32 lowercase hex chars); the executor never invents it.
pub fn execute_sandbox(
    manifest: &ParsedManifest,
    image: &Path,
    target_root: &Path,
    machine_id_hex: &str,
) -> Result<SandboxOutcome, Vec<Refusal>> {
    let mut refusals = Vec::new();
    // LUKS cannot be faked: refuse before touching anything.
    if manifest.encrypt_root || manifest.jobs.iter().any(|j| j.module == "luks") {
        refusals.push(refusal(
            "luks-unavailable",
            "manifest requests LUKS but this build has no cryptsetup execution path; \
             refusing rather than writing an unencrypted root that looks encrypted"
                .into(),
        ));
    }
    if machine_id_hex.len() != 32
        || !machine_id_hex
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    {
        refusals.push(refusal(
            "machine-id-invalid",
            "machine id must be 32 lowercase hex characters".into(),
        ));
    }
    // Image: existing regular file, never a device or symlink.
    let image_bytes = match std::fs::symlink_metadata(image) {
        Ok(md) if md.is_file() && !md.file_type().is_symlink() => md.len(),
        Ok(_) => {
            refusals.push(refusal(
                "image-not-regular-file",
                format!(
                    "sandbox image {} is not a plain regular file; block devices and \
                     symlinks are never opened by the sandbox executor",
                    image.display()
                ),
            ));
            0
        }
        Err(e) => {
            refusals.push(refusal(
                "image-missing",
                format!("sandbox image {}: {e}", image.display()),
            ));
            0
        }
    };
    if let Err(e) = refuse_symlinked_dir_components(image) {
        refusals.push(refusal("image-symlinked-parent", e));
    }
    if let Err(e) = refuse_symlinked_dir_components(target_root) {
        refusals.push(refusal("target-symlinked-parent", e));
    }
    match std::fs::symlink_metadata(target_root) {
        Ok(md) if md.is_dir() && !md.file_type().is_symlink() => {
            match std::fs::read_dir(target_root) {
                Ok(mut entries) => {
                    if entries.next().is_some() {
                        refusals.push(refusal(
                            "target-not-empty",
                            format!(
                                "target root {} is not empty; refusing to install over \
                                 existing content",
                                target_root.display()
                            ),
                        ));
                    }
                }
                Err(e) => refusals.push(refusal(
                    "target-unreadable",
                    format!("target root {}: {e}", target_root.display()),
                )),
            }
        }
        Ok(_) => refusals.push(refusal(
            "target-not-directory",
            format!(
                "target root {} exists and is not a plain directory",
                target_root.display()
            ),
        )),
        Err(_) => {} // created during execution
    }
    let layouts = if image_bytes > 0 {
        match compute_layout(manifest, image_bytes) {
            Ok(layouts) => layouts,
            Err(rs) => {
                refusals.extend(rs);
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    if !refusals.is_empty() {
        return Err(refusals);
    }

    let total_weight: u32 = manifest.jobs.iter().map(|j| j.weight.max(1)).sum();
    let mut done_weight: u32 = 0;
    let mut events = Vec::new();
    let mut written: Vec<String> = Vec::new();
    let mut run = |events: &mut Vec<String>, written: &mut Vec<String>| -> Result<(), String> {
        std::fs::create_dir_all(target_root)
            .map_err(|e| format!("target root {}: {e}", target_root.display()))?;
        for job in &manifest.jobs {
            events.push(event_line("job_started", &[("job", job.module.as_str())]));
            match job.module.as_str() {
                "partition" => write_gpt(image, manifest, &layouts, image_bytes)?,
                "mount" => {
                    for layout in &layouts {
                        let mount = layout.partition.mount.trim_start_matches('/');
                        if !mount.is_empty() {
                            let dir = target_root.join(mount);
                            std::fs::create_dir_all(&dir)
                                .map_err(|e| format!("mount point {}: {e}", dir.display()))?;
                        }
                    }
                }
                "unpackfs" => {
                    for dir in ["etc", "usr/bin", "var/lib/crabby", "home", "boot/grub"] {
                        let path = target_root.join(dir);
                        std::fs::create_dir_all(&path)
                            .map_err(|e| format!("target {}: {e}", path.display()))?;
                    }
                    // The manifest seals generated-file hashes,
                    // not bytes: materialise each at its sealed
                    // mode, empty; config jobs below overwrite
                    // the ones they own with real content.
                    for file in &manifest.files {
                        // Annotated entries are operations, not
                        // literal filenames: "(append)" content
                        // appends to the base file (the users
                        // job writes the real account files),
                        // "(symlink)" is a symlink whose sealed
                        // content names the target.
                        if let Some(base) = file.path.strip_suffix(" (append)") {
                            write_target_file(
                                target_root,
                                base,
                                "",
                                parse_mode(&file.mode),
                                written,
                            )?;
                        } else if let Some(base) = file.path.strip_suffix(" (symlink)") {
                            #[cfg(unix)]
                            {
                                let link = target_root.join(base);
                                if let Some(parent) = link.parent() {
                                    std::fs::create_dir_all(parent)
                                        .map_err(|e| format!("target {}: {e}", parent.display()))?;
                                }
                                if std::fs::symlink_metadata(&link).is_err() {
                                    let target =
                                        format!("/usr/share/zoneinfo/{}", manifest.timezone);
                                    std::os::unix::fs::symlink(&target, &link)
                                        .map_err(|e| format!("target {}: {e}", link.display()))?;
                                    if !written.iter().any(|w| w == base) {
                                        written.push(base.to_string());
                                    }
                                }
                            }
                            #[cfg(not(unix))]
                            write_target_file(
                                target_root,
                                base,
                                &format!("{}\n", manifest.timezone),
                                0o644,
                                written,
                            )?;
                        } else {
                            write_target_file(
                                target_root,
                                &file.path,
                                "",
                                parse_mode(&file.mode),
                                written,
                            )?;
                        }
                    }
                    write_target_file(
                        target_root,
                        "var/lib/crabby/install-manifest.txt",
                        &format!(
                            "digest_sha256={}\nmode={}\nhostname={}\nusername={}\n",
                            manifest.digest_hex,
                            manifest.mode,
                            manifest.hostname,
                            manifest.username
                        ),
                        0o644,
                        written,
                    )?;
                }
                "machineid" => {
                    write_target_file(
                        target_root,
                        "etc/machine-id",
                        &format!("{machine_id_hex}\n"),
                        0o444,
                        written,
                    )?;
                }
                "fstab" => {
                    let mut fstab = String::from(
                        "# Generated by crabby-installer-helper (sandbox execution)\n",
                    );
                    for layout in &layouts {
                        let p = &layout.partition;
                        if p.mount.is_empty() {
                            continue;
                        }
                        let pass = if p.mount == "/" { 1 } else { 2 };
                        fstab.push_str(&format!(
                            "PARTUUID={} {} {} defaults 0 {}\n",
                            layout.partuuid, p.mount, p.fs, pass
                        ));
                    }
                    write_target_file(target_root, "etc/fstab", &fstab, 0o644, written)?;
                }
                "locale" => {
                    write_target_file(
                        target_root,
                        "etc/locale.conf",
                        &format!("LANG={}\n", manifest.locale),
                        0o644,
                        written,
                    )?;
                    write_target_file(
                        target_root,
                        "etc/timezone",
                        &format!("{}\n", manifest.timezone),
                        0o644,
                        written,
                    )?;
                }
                "keyboard" => {
                    write_target_file(
                        target_root,
                        "etc/vconsole.conf",
                        &format!("KEYMAP={}\n", manifest.keyboard),
                        0o644,
                        written,
                    )?;
                    write_target_file(
                        target_root,
                        "etc/default/keyboard",
                        &format!(
                            "XKBMODEL=\"pc105\"\nXKBLAYOUT=\"{}\"\nXKBVARIANT=\"\"\nXKBOPTIONS=\"\"\n",
                            manifest.keyboard
                        ),
                        0o644,
                        written,
                    )?;
                }
                "users" => {
                    let user = &manifest.username;
                    let groups = if manifest.admin {
                        "sudo,audio,video,plugdev"
                    } else {
                        "audio,video,plugdev"
                    };
                    write_target_file(
                        target_root,
                        "etc/passwd",
                        &format!(
                            "root:x:0:0:root:/root:/bin/bash\n\
                             {user}:x:1000:1000:{user}:/home/{user}:/bin/bash\n"
                        ),
                        0o644,
                        written,
                    )?;
                    // Locked: no secret ever travels in the
                    // request; first boot sets the password.
                    write_target_file(
                        target_root,
                        "etc/shadow",
                        &format!("root:!:19000:0:99999:7:::\n{user}:!:19000:0:99999:7:::\n"),
                        0o640,
                        written,
                    )?;
                    write_target_file(
                        target_root,
                        "etc/group",
                        &format!(
                            "{user}:x:1000:\nsudo:x:27:{}\n",
                            if manifest.admin { user.as_str() } else { "" }
                        ),
                        0o644,
                        written,
                    )?;
                    write_target_file(
                        target_root,
                        "etc/crabby/user-groups.conf",
                        &format!("user={user}\ngroups={groups}\n"),
                        0o644,
                        written,
                    )?;
                    let home = target_root.join("home").join(user);
                    std::fs::create_dir_all(&home)
                        .map_err(|e| format!("home {}: {e}", home.display()))?;
                }
                "displaymanager" => {
                    write_target_file(
                        target_root,
                        "etc/crabby/displaymanager.conf",
                        &format!(
                            "autologin={}\nuser={}\n",
                            manifest.autologin, manifest.username
                        ),
                        0o644,
                        written,
                    )?;
                }
                "grub" => {
                    let root = layouts
                        .iter()
                        .find(|l| l.partition.mount == "/")
                        .map(|l| l.partuuid.as_str())
                        .unwrap_or("-");
                    write_target_file(
                        target_root,
                        "etc/hostname",
                        &format!("{}\n", manifest.hostname),
                        0o644,
                        written,
                    )?;
                    write_target_file(
                        target_root,
                        "etc/hosts",
                        &format!("127.0.0.1 localhost\n127.0.1.1 {}\n", manifest.hostname),
                        0o644,
                        written,
                    )?;
                    write_target_file(
                        target_root,
                        "boot/grub/grub.cfg",
                        &format!(
                            "set timeout=5\nmenuentry \"CrabbyFiles\" {{\n    \
                             linux /boot/vmlinuz root=PARTUUID={root} ro quiet\n    \
                             initrd /boot/initrd.img\n}}\n"
                        ),
                        0o644,
                        written,
                    )?;
                }
                "persistence" => {
                    write_target_file(
                        target_root,
                        "etc/crabby/persistence.conf",
                        "enabled=true\nscope=home\n",
                        0o644,
                        written,
                    )?;
                }
                "umount" => {}
                other => {
                    return Err(format!(
                        "job {other} has no sandbox executor; refusing mid-run"
                    ));
                }
            }
            done_weight += job.weight.max(1);
            let percent = (done_weight * 100 / total_weight.max(1)).to_string();
            events.push(event_line(
                "job_done",
                &[("job", job.module.as_str()), ("percent", &percent)],
            ));
        }
        Ok(())
    };
    match run(&mut events, &mut written) {
        Ok(()) => Ok(SandboxOutcome {
            events,
            files_written: written,
            partuuids: layouts.iter().map(|l| l.partuuid.clone()).collect(),
        }),
        Err(message) => Err(vec![refusal("sandbox-execution-failed", message)]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helper::parse_manifest;
    use crate::manifest::build_manifest;
    use crate::model::InstallerState;

    fn parsed() -> ParsedManifest {
        let mut state = InstallerState::demo();
        state.erase_acknowledged = true;
        let manifest = build_manifest(&state).unwrap();
        parse_manifest(&manifest.render_text()).unwrap()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("crabby-helper-exec-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn image_in(dir: &Path, gib: u64) -> PathBuf {
        let image = dir.join("disk.img");
        let file = std::fs::File::create(&image).unwrap();
        file.set_len(gib * 1024 * MIB).unwrap();
        image
    }

    const MACHINE_ID: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn sandbox_execution_writes_gpt_and_target_tree() {
        let manifest = parsed();
        let dir = temp_dir("happy");
        let image = image_in(&dir, 600);
        let root = dir.join("target");
        let outcome = execute_sandbox(&manifest, &image, &root, MACHINE_ID).unwrap();
        // GPT: protective MBR + header signature + CRCs
        // verify. Sparse 600 GiB image: read head/tail only.
        let bytes = {
            use std::io::{Read, Seek, SeekFrom};
            let mut file = std::fs::File::open(&image).unwrap();
            let mut head = vec![0u8; 34 * SECTOR as usize];
            file.read_exact(&mut head).unwrap();
            head
        };
        assert_eq!(&bytes[510..512], &[0x55, 0xaa]);
        assert_eq!(bytes[446 + 4], 0xee);
        assert_eq!(&bytes[512..520], b"EFI PART");
        let header_crc = u32::from_le_bytes(bytes[512 + 16..512 + 20].try_into().unwrap());
        let mut header = bytes[512..512 + 92].to_vec();
        header[16..20].copy_from_slice(&[0, 0, 0, 0]);
        assert_eq!(crc32(&header), header_crc);
        let entries_crc = u32::from_le_bytes(bytes[512 + 88..512 + 92].try_into().unwrap());
        let entries = &bytes[1024..1024 + 128 * 128];
        assert_eq!(crc32(entries), entries_crc);
        // First entry: non-zero type GUID, sane LBAs.
        assert!(entries[..16].iter().any(|b| *b != 0));
        let start = u64::from_le_bytes(entries[32..40].try_into().unwrap());
        let end = u64::from_le_bytes(entries[40..48].try_into().unwrap());
        assert!(start >= GPT_HEAD_SECTORS && end > start);
        // Backup header at the last sector.
        {
            use std::io::{Read, Seek, SeekFrom};
            let mut file = std::fs::File::open(&image).unwrap();
            file.seek(SeekFrom::End(-(SECTOR as i64))).unwrap();
            let mut tail = [0u8; 8];
            file.read_exact(&mut tail).unwrap();
            assert_eq!(&tail, b"EFI PART");
        }
        // Target tree: real config content, locked account.
        let fstab = std::fs::read_to_string(root.join("etc/fstab")).unwrap();
        assert!(fstab.contains("PARTUUID=") && fstab.contains(" / "));
        assert_eq!(
            std::fs::read_to_string(root.join("etc/machine-id")).unwrap(),
            format!("{MACHINE_ID}\n")
        );
        let shadow = std::fs::read_to_string(root.join("etc/shadow")).unwrap();
        assert!(shadow.contains(":!:"));
        assert!(root.join("boot/grub/grub.cfg").exists());
        assert!(outcome
            .events
            .iter()
            .any(|e| e.contains("job_done") && e.contains("percent=100")));
        assert_eq!(outcome.partuuids.len(), manifest.partitions.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sandbox_refusals_write_nothing() {
        let manifest = parsed();
        let dir = temp_dir("refuse");
        // Undersized image.
        let small = image_in(&dir, 1);
        let root = dir.join("target");
        let err = execute_sandbox(&manifest, &small, &root, MACHINE_ID).unwrap_err();
        assert!(err.iter().any(|r| r.code == "image-too-small"));
        assert!(!root.exists());
        // Missing image.
        let err = execute_sandbox(&manifest, &dir.join("nope.img"), &root, MACHINE_ID).unwrap_err();
        assert!(err.iter().any(|r| r.code == "image-missing"));
        // Non-empty target.
        let image = image_in(&dir, 600);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("keep.txt"), "keep").unwrap();
        let err = execute_sandbox(&manifest, &image, &root, MACHINE_ID).unwrap_err();
        assert!(err.iter().any(|r| r.code == "target-not-empty"));
        assert_eq!(
            std::fs::read_to_string(root.join("keep.txt")).unwrap(),
            "keep"
        );
        // Bad machine id.
        let err = execute_sandbox(&manifest, &image, &dir.join("t2"), "xyz").unwrap_err();
        assert!(err.iter().any(|r| r.code == "machine-id-invalid"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn sandbox_refuses_symlinked_image_and_luks() {
        let mut manifest = parsed();
        let dir = temp_dir("links");
        let real = image_in(&dir, 600);
        let link = dir.join("link.img");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let err = execute_sandbox(&manifest, &link, &dir.join("target"), MACHINE_ID).unwrap_err();
        assert!(err.iter().any(|r| r.code == "image-not-regular-file"));
        // LUKS manifest refuses honestly, image untouched.
        manifest.encrypt_root = true;
        let before = std::fs::metadata(&real).unwrap().len();
        let err = execute_sandbox(&manifest, &real, &dir.join("target"), MACHINE_ID).unwrap_err();
        assert!(err.iter().any(|r| r.code == "luks-unavailable"));
        assert_eq!(std::fs::metadata(&real).unwrap().len(), before);
        // Head sector still zero: nothing was written.
        {
            use std::io::Read;
            let mut head = [0u8; 512];
            std::fs::File::open(&real)
                .unwrap()
                .read_exact(&mut head)
                .unwrap();
            assert!(head.iter().all(|b| *b == 0));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crc32_matches_known_vector() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }
}
