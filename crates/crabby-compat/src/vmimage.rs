//! VM disk-image and snapshot model.
//!
//! Real parts: [`inspect_image`] reads the actual qcow2 header
//! (magic, version, virtual size, cluster size, backing-file
//! reference, internal snapshot count), [`validate_backing_chain`]
//! walks the real backing chain on disk with cycle/depth guards,
//! and [`parse_qemu_snapshot_list`] parses real
//! `qemu-img snapshot -l` output. The image/snapshot registry
//! persists as local text and validates its own tree (parents,
//! cycles, children) before any plan is built.
//!
//! Plans, honestly: creating/reverting/deleting snapshots,
//! cloning, resizing, and converting produce `qemu-img` argv for
//! a future confirmed backend. Nothing here runs `qemu-img` or
//! QEMU, and a snapshot of a running VM is refused in-plan
//! because `qemu-img` on a live image can corrupt it.

use crate::textfmt::{esc, unesc};
use crate::vm::{GuestOs, VmState};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Qcow2,
    Raw,
    Vdi,
    Vmdk,
    Unknown,
}

impl ImageFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Qcow2 => "qcow2",
            Self::Raw => "raw",
            Self::Vdi => "VDI",
            Self::Vmdk => "VMDK",
            Self::Unknown => "unknown",
        }
    }
    fn from_extension(path: &Path) -> Self {
        match path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .as_deref()
        {
            Some("qcow2") | Some("qcow") => Self::Qcow2,
            Some("raw") | Some("img") => Self::Raw,
            Some("vdi") => Self::Vdi,
            Some("vmdk") => Self::Vmdk,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Qcow2Header {
    pub version: u32,
    pub virtual_size_bytes: u64,
    pub cluster_bits: u32,
    /// Backing file path exactly as stored (may be relative to
    /// the image's directory).
    pub backing_file: Option<String>,
    pub internal_snapshots: u32,
    pub encrypted: bool,
}

fn be_u32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_be_bytes([
        *b.get(off)?,
        *b.get(off + 1)?,
        *b.get(off + 2)?,
        *b.get(off + 3)?,
    ]))
}
fn be_u64(b: &[u8], off: usize) -> Option<u64> {
    let mut raw = [0u8; 8];
    raw.copy_from_slice(b.get(off..off + 8)?);
    Some(u64::from_be_bytes(raw))
}

/// Parse a qcow2 header from the first bytes of a file. Layout per
/// the QEMU qcow2 spec: magic `QFI\xfb`, then big-endian fields.
/// The backing-file name lives at an offset in the header, so
/// `bytes` must cover it (callers read the first 64 KiB).
pub fn parse_qcow2_header(bytes: &[u8]) -> Option<Qcow2Header> {
    if bytes.len() < 72 || &bytes[0..4] != b"QFI\xfb" {
        return None;
    }
    let version = be_u32(bytes, 4)?;
    if version != 2 && version != 3 {
        return None;
    }
    let backing_offset = be_u64(bytes, 8)? as usize;
    let backing_size = be_u32(bytes, 16)? as usize;
    let backing_file = if backing_offset > 0 && backing_size > 0 {
        let raw = bytes.get(backing_offset..backing_offset.checked_add(backing_size)?)?;
        Some(String::from_utf8_lossy(raw).into_owned())
    } else {
        None
    };
    Some(Qcow2Header {
        version,
        virtual_size_bytes: be_u64(bytes, 24)?,
        cluster_bits: be_u32(bytes, 20)?,
        backing_file,
        internal_snapshots: be_u32(bytes, 56)?,
        encrypted: be_u32(bytes, 32)? != 0,
    })
}

#[derive(Clone, Debug)]
pub struct ImageInspection {
    pub path: PathBuf,
    pub exists: bool,
    pub format: ImageFormat,
    /// True when format came from magic bytes, false when it is
    /// only the file extension talking.
    pub format_verified: bool,
    pub size_on_disk_bytes: u64,
    pub qcow2: Option<Qcow2Header>,
    pub warnings: Vec<String>,
}

pub fn inspect_image(path: &Path) -> ImageInspection {
    let mut warnings = Vec::new();
    let ext_format = ImageFormat::from_extension(path);
    let Ok(meta) = path.metadata() else {
        return ImageInspection {
            path: path.to_path_buf(),
            exists: false,
            format: ext_format,
            format_verified: false,
            size_on_disk_bytes: 0,
            qcow2: None,
            warnings: vec![format!("image {} does not exist", path.display())],
        };
    };
    // Read enough to cover the header + backing-file name.
    let head = std::fs::File::open(path)
        .and_then(|mut f| {
            use std::io::Read;
            let mut buf = vec![0u8; 64 * 1024];
            let n = f.read(&mut buf)?;
            buf.truncate(n);
            Ok(buf)
        })
        .unwrap_or_default();
    let qcow2 = parse_qcow2_header(&head);
    let (format, format_verified) = match &qcow2 {
        Some(_) => (ImageFormat::Qcow2, true),
        None => (ext_format, false),
    };
    if ext_format == ImageFormat::Qcow2 && qcow2.is_none() {
        warnings.push(
            "named .qcow2 but the header does not parse — corrupt, \
             truncated, or not actually qcow2"
                .into(),
        );
    }
    if let Some(h) = &qcow2 {
        if h.encrypted {
            warnings.push("image is encrypted; QEMU will need the key at launch".into());
        }
        if h.backing_file.is_some() {
            warnings.push(
                "image has a backing file; moving or deleting the base \
                 breaks this image"
                    .into(),
            );
        }
    }
    ImageInspection {
        path: path.to_path_buf(),
        exists: true,
        format,
        format_verified,
        size_on_disk_bytes: meta.len(),
        qcow2,
        warnings,
    }
}

/// Walk the backing chain starting at `path`, resolving relative
/// backing paths against each image's directory. Returns the
/// chain (starting image first) or the first problem found:
/// missing file, unparseable header, cycle, or excessive depth.
pub fn validate_backing_chain(path: &Path) -> Result<Vec<PathBuf>, String> {
    const MAX_DEPTH: usize = 16;
    let mut chain: Vec<PathBuf> = Vec::new();
    let mut current = path.to_path_buf();
    loop {
        let canonical = std::fs::canonicalize(&current).unwrap_or_else(|_| current.clone());
        if chain.contains(&canonical) {
            return Err(format!(
                "backing chain cycles back to {}",
                current.display()
            ));
        }
        if chain.len() >= MAX_DEPTH {
            return Err(format!(
                "backing chain deeper than {MAX_DEPTH} images; flatten with qemu-img convert"
            ));
        }
        let inspection = inspect_image(&current);
        if !inspection.exists {
            return Err(format!("backing image {} is missing", current.display()));
        }
        chain.push(canonical);
        match inspection.qcow2.and_then(|h| h.backing_file) {
            Some(backing) => {
                let backing = PathBuf::from(backing);
                current = if backing.is_absolute() {
                    backing
                } else {
                    current
                        .parent()
                        .map(|p| p.join(&backing))
                        .unwrap_or(backing)
                };
            }
            None => return Ok(chain),
        }
    }
}

// ---------------------------------------------------------- registry

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmImage {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub guest: GuestOs,
    pub created_unix: i64,
    pub notes: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotKind {
    /// Stored inside the qcow2 file (`qemu-img snapshot -c`).
    Internal,
    /// Separate overlay file backed by the image; reverting means
    /// discarding/replacing the overlay.
    ExternalOverlay,
}

impl SnapshotKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Internal => "internal",
            Self::ExternalOverlay => "external overlay",
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::Internal => "internal",
            Self::ExternalOverlay => "overlay",
        }
    }
    fn from_str(s: &str) -> Option<Self> {
        match s {
            "internal" => Some(Self::Internal),
            "overlay" => Some(Self::ExternalOverlay),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub id: String,
    pub image_id: String,
    pub name: String,
    /// Parent snapshot id within the same image, forming the tree.
    pub parent: Option<String>,
    pub kind: SnapshotKind,
    /// Overlay file for `ExternalOverlay` snapshots.
    pub overlay_path: Option<PathBuf>,
    pub created_unix: i64,
    pub description: String,
}

/// Snapshot names become qemu-img tags: keep them conservative.
pub fn valid_snapshot_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[derive(Clone, Debug, Default)]
pub struct VmImageRegistry {
    images: Vec<VmImage>,
    snapshots: Vec<Snapshot>,
}

impl VmImageRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn images(&self) -> &[VmImage] {
        &self.images
    }
    pub fn snapshots(&self) -> &[Snapshot] {
        &self.snapshots
    }
    pub fn image(&self, id: &str) -> Option<&VmImage> {
        self.images.iter().find(|i| i.id == id)
    }
    pub fn snapshot(&self, id: &str) -> Option<&Snapshot> {
        self.snapshots.iter().find(|s| s.id == id)
    }
    pub fn snapshots_for(&self, image_id: &str) -> Vec<&Snapshot> {
        self.snapshots
            .iter()
            .filter(|s| s.image_id == image_id)
            .collect()
    }
    pub fn children_of(&self, snapshot_id: &str) -> Vec<&Snapshot> {
        self.snapshots
            .iter()
            .filter(|s| s.parent.as_deref() == Some(snapshot_id))
            .collect()
    }

    pub fn add_image(&mut self, image: VmImage) -> Result<(), String> {
        if image.id.is_empty() {
            return Err("image id is empty".into());
        }
        if self.image(&image.id).is_some() {
            return Err(format!("image id {:?} already exists", image.id));
        }
        if self.images.iter().any(|i| i.path == image.path) {
            return Err(format!(
                "path {} is already registered",
                image.path.display()
            ));
        }
        self.images.push(image);
        Ok(())
    }

    pub fn add_snapshot(&mut self, snapshot: Snapshot) -> Result<(), String> {
        if !valid_snapshot_name(&snapshot.name) {
            return Err(format!(
                "snapshot name {:?} must be [A-Za-z0-9._-], max 64 chars",
                snapshot.name
            ));
        }
        if self.snapshot(&snapshot.id).is_some() {
            return Err(format!("snapshot id {:?} already exists", snapshot.id));
        }
        if self.image(&snapshot.image_id).is_none() {
            return Err(format!("image {:?} is not registered", snapshot.image_id));
        }
        if self
            .snapshots_for(&snapshot.image_id)
            .iter()
            .any(|s| s.name == snapshot.name)
        {
            return Err(format!(
                "snapshot name {:?} already used on this image",
                snapshot.name
            ));
        }
        if let Some(parent) = &snapshot.parent {
            match self.snapshot(parent) {
                Some(p) if p.image_id == snapshot.image_id => {}
                Some(_) => return Err("parent snapshot belongs to a different image".into()),
                None => return Err(format!("parent snapshot {parent:?} not found")),
            }
        }
        if snapshot.kind == SnapshotKind::ExternalOverlay && snapshot.overlay_path.is_none() {
            return Err("external overlay snapshot needs an overlay path".into());
        }
        self.snapshots.push(snapshot);
        // Cycle guard: a fresh node cannot cycle by construction
        // (parent must already exist), but parsed data is re-checked
        // in `validate_tree`.
        Ok(())
    }

    /// Structural check over the whole registry (used after
    /// parsing text that may have been hand-edited).
    pub fn validate_tree(&self) -> Vec<String> {
        let mut errors = Vec::new();
        for snap in &self.snapshots {
            // Walk parents with a visited set.
            let mut seen: Vec<&str> = vec![snap.id.as_str()];
            let mut cur = snap;
            while let Some(parent_id) = &cur.parent {
                if seen.contains(&parent_id.as_str()) {
                    errors.push(format!("snapshot {:?} has a parent cycle", snap.id));
                    break;
                }
                seen.push(parent_id.as_str());
                match self.snapshot(parent_id) {
                    Some(p) => cur = p,
                    None => {
                        errors.push(format!(
                            "snapshot {:?} parent {parent_id:?} is missing",
                            snap.id
                        ));
                        break;
                    }
                }
            }
        }
        errors
    }

    pub fn to_text(&self) -> String {
        let mut out = String::from("# crabby-compat vm images v1\n");
        for i in &self.images {
            out.push_str(&format!(
                "I\t{}\t{}\t{}\t{}\t{}\t{}\n",
                esc(&i.id),
                esc(&i.name),
                esc(&i.path.to_string_lossy()),
                match i.guest {
                    GuestOs::Windows => "windows",
                    GuestOs::Linux => "linux",
                },
                i.created_unix,
                esc(&i.notes),
            ));
        }
        for s in &self.snapshots {
            out.push_str(&format!(
                "S\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                esc(&s.id),
                esc(&s.image_id),
                esc(&s.name),
                esc(s.parent.as_deref().unwrap_or("-")),
                s.kind.as_str(),
                esc(s
                    .overlay_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned())
                    .as_deref()
                    .unwrap_or("-")),
                s.created_unix,
                esc(&s.description),
            ));
        }
        out
    }

    pub fn parse(text: &str) -> (Self, usize) {
        let mut reg = Self::new();
        let mut skipped = 0usize;
        // Two passes so snapshot lines may precede image lines in a
        // hand-edited file; parents must still precede children.
        let lines: Vec<&str> = text.lines().collect();
        for pass in 0..2 {
            for line in &lines {
                let line = line.trim_end_matches('\r');
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let f: Vec<&str> = line.split('\t').collect();
                match (pass, f.as_slice()) {
                    (0, ["I", id, name, path, guest, created, notes]) => {
                        let guest = match *guest {
                            "windows" => Some(GuestOs::Windows),
                            "linux" => Some(GuestOs::Linux),
                            _ => None,
                        };
                        let parsed = match (guest, created.parse::<i64>()) {
                            (Some(guest), Ok(created_unix)) => Some(VmImage {
                                id: unesc(id),
                                name: unesc(name),
                                path: PathBuf::from(unesc(path)),
                                guest,
                                created_unix,
                                notes: unesc(notes),
                            }),
                            _ => None,
                        };
                        match parsed {
                            Some(img) => {
                                if reg.add_image(img).is_err() {
                                    skipped += 1;
                                }
                            }
                            _ => skipped += 1,
                        }
                    }
                    (1, ["S", id, image_id, name, parent, kind, overlay, created, desc]) => {
                        let parsed = match (SnapshotKind::from_str(kind), created.parse::<i64>()) {
                            (Some(kind), Ok(created_unix)) => Some(Snapshot {
                                id: unesc(id),
                                image_id: unesc(image_id),
                                name: unesc(name),
                                parent: match unesc(parent).as_str() {
                                    "-" => None,
                                    other => Some(other.to_string()),
                                },
                                kind,
                                overlay_path: match unesc(overlay).as_str() {
                                    "-" => None,
                                    other => Some(PathBuf::from(other)),
                                },
                                created_unix,
                                description: unesc(desc),
                            }),
                            _ => None,
                        };
                        match parsed {
                            Some(s) => {
                                if reg.add_snapshot(s).is_err() {
                                    skipped += 1;
                                }
                            }
                            _ => skipped += 1,
                        }
                    }
                    (0, ["S", ..]) | (1, ["I", ..]) => {}
                    _ => {
                        if pass == 0 {
                            skipped += 1;
                        }
                    }
                }
            }
        }
        (reg, skipped)
    }
}

// -------------------------------------------------------------- plans

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImagePlan {
    pub argv: Option<Vec<String>>,
    pub steps: Vec<String>,
    pub warnings: Vec<String>,
}

fn require_stopped(state: VmState, action: &str) -> Result<(), Vec<String>> {
    match state {
        VmState::Stopped | VmState::Failed => Ok(()),
        other => Err(vec![format!(
            "cannot {action} while the VM is {}; qemu-img on a live \
             image can corrupt it — stop the VM first",
            other.label()
        )]),
    }
}

pub fn plan_snapshot_create(
    image: &VmImage,
    snapshot: &Snapshot,
    state: VmState,
    qemu_img: &str,
) -> Result<ImagePlan, Vec<String>> {
    require_stopped(state, "create a snapshot")?;
    if !valid_snapshot_name(&snapshot.name) {
        return Err(vec![format!("invalid snapshot name {:?}", snapshot.name)]);
    }
    match snapshot.kind {
        SnapshotKind::Internal => Ok(ImagePlan {
            argv: Some(vec![
                qemu_img.into(),
                "snapshot".into(),
                "-c".into(),
                snapshot.name.clone(),
                image.path.to_string_lossy().into_owned(),
            ]),
            steps: vec![
                "Dry run: argv below is not executed by Crabby".into(),
                "Internal snapshot grows the qcow2 file; guest RAM state is not saved".into(),
            ],
            warnings: Vec::new(),
        }),
        SnapshotKind::ExternalOverlay => {
            let overlay = snapshot
                .overlay_path
                .clone()
                .ok_or_else(|| vec!["overlay snapshot has no overlay path".to_string()])?;
            if overlay.exists() {
                return Err(vec![format!(
                    "overlay {} already exists; refusing to overwrite",
                    overlay.display()
                )]);
            }
            Ok(ImagePlan {
                argv: Some(vec![
                    qemu_img.into(),
                    "create".into(),
                    "-f".into(),
                    "qcow2".into(),
                    "-b".into(),
                    image.path.to_string_lossy().into_owned(),
                    "-F".into(),
                    "qcow2".into(),
                    overlay.to_string_lossy().into_owned(),
                ]),
                steps: vec![
                    "Dry run: argv below is not executed by Crabby".into(),
                    "Future writes go to the overlay; the base image becomes read-only in practice"
                        .into(),
                ],
                warnings: vec!["never modify the base image while an overlay references it".into()],
            })
        }
    }
}

pub fn plan_snapshot_revert(
    registry: &VmImageRegistry,
    snapshot_id: &str,
    state: VmState,
    qemu_img: &str,
) -> Result<ImagePlan, Vec<String>> {
    require_stopped(state, "revert a snapshot")?;
    let snapshot = registry
        .snapshot(snapshot_id)
        .ok_or_else(|| vec![format!("snapshot {snapshot_id:?} not found")])?;
    let image = registry
        .image(&snapshot.image_id)
        .ok_or_else(|| vec!["snapshot image is not registered".to_string()])?;
    let children = registry.children_of(snapshot_id).len();
    let mut warnings = vec!["reverting discards all guest changes made after the snapshot".into()];
    if children > 0 {
        warnings.push(format!(
            "{children} later snapshot(s) branch from this one; they remain \
             in the tree but no longer describe the current disk"
        ));
    }
    match snapshot.kind {
        SnapshotKind::Internal => Ok(ImagePlan {
            argv: Some(vec![
                qemu_img.into(),
                "snapshot".into(),
                "-a".into(),
                snapshot.name.clone(),
                image.path.to_string_lossy().into_owned(),
            ]),
            steps: vec!["Dry run: argv below is not executed by Crabby".into()],
            warnings,
        }),
        SnapshotKind::ExternalOverlay => Ok(ImagePlan {
            argv: None,
            steps: vec![format!(
                "Discard the current overlay and boot from {} again \
                     (file operation, needs confirmation; not executed)",
                image.path.display()
            )],
            warnings,
        }),
    }
}

pub fn plan_snapshot_delete(
    registry: &VmImageRegistry,
    snapshot_id: &str,
    state: VmState,
    qemu_img: &str,
) -> Result<ImagePlan, Vec<String>> {
    require_stopped(state, "delete a snapshot")?;
    let snapshot = registry
        .snapshot(snapshot_id)
        .ok_or_else(|| vec![format!("snapshot {snapshot_id:?} not found")])?;
    let image = registry
        .image(&snapshot.image_id)
        .ok_or_else(|| vec!["snapshot image is not registered".to_string()])?;
    let children = registry.children_of(snapshot_id);
    if snapshot.kind == SnapshotKind::ExternalOverlay && !children.is_empty() {
        return Err(vec![format!(
            "overlay snapshot {:?} has {} child snapshot(s) backed by it; \
             delete or flatten them first",
            snapshot.name,
            children.len()
        )]);
    }
    match snapshot.kind {
        SnapshotKind::Internal => Ok(ImagePlan {
            argv: Some(vec![
                qemu_img.into(),
                "snapshot".into(),
                "-d".into(),
                snapshot.name.clone(),
                image.path.to_string_lossy().into_owned(),
            ]),
            steps: vec!["Dry run: argv below is not executed by Crabby".into()],
            warnings: vec!["deleting a snapshot does not shrink the qcow2 file".into()],
        }),
        SnapshotKind::ExternalOverlay => Ok(ImagePlan {
            argv: None,
            steps: vec![format!(
                "Delete overlay file {} after confirmation (not executed)",
                snapshot
                    .overlay_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            )],
            warnings: vec!["changes stored only in the overlay are lost; merge first \
                 with qemu-img commit if they matter"
                .into()],
        }),
    }
}

pub fn plan_clone_image(
    image: &VmImage,
    dest: &Path,
    state: VmState,
    qemu_img: &str,
) -> Result<ImagePlan, Vec<String>> {
    require_stopped(state, "clone an image")?;
    if dest.exists() {
        return Err(vec![format!(
            "destination {} already exists; refusing to overwrite",
            dest.display()
        )]);
    }
    Ok(ImagePlan {
        argv: Some(vec![
            qemu_img.into(),
            "convert".into(),
            "-O".into(),
            "qcow2".into(),
            image.path.to_string_lossy().into_owned(),
            dest.to_string_lossy().into_owned(),
        ]),
        steps: vec![
            "Dry run: argv below is not executed by Crabby".into(),
            "Convert flattens the backing chain into a standalone image".into(),
        ],
        warnings: Vec::new(),
    })
}

/// Grow-only resize. Shrinking a guest disk can destroy the
/// filesystem inside it, so it is refused rather than planned.
pub fn plan_resize_image(
    image: &VmImage,
    new_size_gib: u32,
    state: VmState,
    qemu_img: &str,
) -> Result<ImagePlan, Vec<String>> {
    require_stopped(state, "resize an image")?;
    let inspection = inspect_image(&image.path);
    let current_gib = inspection
        .qcow2
        .as_ref()
        .map(|h| (h.virtual_size_bytes / (1024 * 1024 * 1024)) as u32);
    if let Some(current) = current_gib {
        if new_size_gib <= current {
            return Err(vec![format!(
                "refusing to shrink (or keep) image at {new_size_gib} GiB \
                 from {current} GiB; shrinking can destroy the guest filesystem"
            )]);
        }
    }
    Ok(ImagePlan {
        argv: Some(vec![
            qemu_img.into(),
            "resize".into(),
            image.path.to_string_lossy().into_owned(),
            format!("{new_size_gib}G"),
        ]),
        steps: vec![
            "Dry run: argv below is not executed by Crabby".into(),
            "After resizing, extend the partition inside the guest".into(),
        ],
        warnings: if current_gib.is_none() {
            vec!["current virtual size unknown (header unreadable); grow-only check skipped".into()]
        } else {
            Vec::new()
        },
    })
}

/// Smallest image worth planning: below this no guest OS fits and
/// the request is almost certainly a unit mistake.
pub const MIN_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
/// Largest image worth planning (16 TiB): beyond this is almost
/// certainly a unit mistake, and qcow2 cluster addressing gets
/// exotic. Refused rather than planned.
pub const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024 * 1024 * 1024;

/// Parse a qemu-img-style size: plain bytes, or an integer with a
/// binary suffix `K`/`M`/`G`/`T` (optionally followed by `B` or
/// `iB`). Decimals, signs, and unknown suffixes are refused —
/// silently rounding a disk size is how guests lose filesystems.
pub fn parse_image_size(text: &str) -> Result<u64, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("empty size".into());
    }
    // Optional trailing B / iB ("20GB", "20GiB", "20G" all mean
    // 20 GiB here — binary, like qemu-img).
    let t = t.strip_suffix(['B', 'b']).unwrap_or(t);
    let t = t.strip_suffix('i').unwrap_or(t);
    let (digits, mult): (&str, u64) = match t.chars().last() {
        Some('0'..='9') => (t, 1),
        Some(c) => {
            let mult = match c.to_ascii_uppercase() {
                'K' => 1024,
                'M' => 1024 * 1024,
                'G' => 1024 * 1024 * 1024,
                'T' => 1024 * 1024 * 1024 * 1024,
                _ => return Err(format!("unknown size suffix in {text:?} (use K/M/G/T)")),
            };
            (&t[..t.len() - c.len_utf8()], mult)
        }
        None => return Err(format!("size {text:?} has no number")),
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!(
            "size {text:?} is not a non-negative integer with optional K/M/G/T suffix"
        ));
    }
    let n: u64 = digits
        .parse()
        .map_err(|_| format!("size {text:?} is too large"))?;
    n.checked_mul(mult)
        .ok_or_else(|| format!("size {text:?} overflows"))
}

/// Plan creating a fresh disk image (`qemu-img create`). Plan-only,
/// like every other image operation here: nothing is created, and
/// an existing destination (including a dangling symlink) is
/// refused so a later executor can never overwrite a disk by
/// following this plan. Only qcow2/raw creation is planned;
/// VDI/VMDK are inspect-only in this subset.
pub fn plan_create_image(
    dest: &Path,
    format: ImageFormat,
    size_bytes: u64,
    qemu_img: &str,
) -> Result<ImagePlan, Vec<String>> {
    let mut errors = Vec::new();
    if !matches!(format, ImageFormat::Qcow2 | ImageFormat::Raw) {
        errors.push(format!(
            "creating {} images is not supported in this subset (qcow2 or raw only)",
            format.label()
        ));
    }
    if !dest.is_absolute() {
        errors.push(format!(
            "image path {} is not absolute; refusing to plan a relative disk path",
            dest.display()
        ));
    }
    if dest.to_string_lossy().chars().any(|c| c.is_control()) {
        errors.push("image path contains control characters".into());
    }
    match dest.parent() {
        Some(parent) if parent.is_dir() => {}
        _ => errors.push(format!(
            "parent directory of {} does not exist; create it first (the plan never makes directories)",
            dest.display()
        )),
    }
    if std::fs::symlink_metadata(dest).is_ok() {
        errors.push(format!(
            "destination {} already exists; refusing to overwrite",
            dest.display()
        ));
    }
    let by_ext = ImageFormat::from_extension(dest);
    if by_ext != ImageFormat::Unknown && by_ext != format {
        errors.push(format!(
            "extension implies {} but format {} was requested; refusing a mislabelled disk",
            by_ext.label(),
            format.label()
        ));
    }
    if size_bytes < MIN_IMAGE_BYTES {
        errors.push(format!(
            "size {size_bytes} bytes is below the {} MiB minimum (unit mistake?)",
            MIN_IMAGE_BYTES / (1024 * 1024)
        ));
    }
    if size_bytes > MAX_IMAGE_BYTES {
        errors.push(format!(
            "size {size_bytes} bytes exceeds the {} TiB maximum (unit mistake?)",
            MAX_IMAGE_BYTES / (1024 * 1024 * 1024 * 1024)
        ));
    }
    if size_bytes % 512 != 0 {
        errors.push(format!(
            "size {size_bytes} is not a multiple of the 512-byte sector size"
        ));
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut warnings = Vec::new();
    if format == ImageFormat::Raw {
        warnings.push(
            "raw images have no internal snapshots or compression, and host \
             usage grows toward the full virtual size"
                .into(),
        );
    }
    Ok(ImagePlan {
        argv: Some(vec![
            qemu_img.into(),
            "create".into(),
            "-f".into(),
            format.label().into(),
            dest.to_string_lossy().into_owned(),
            size_bytes.to_string(),
        ]),
        steps: vec![
            "Dry run: argv below is not executed by Crabby".into(),
            format!(
                "Creates a blank {} image of {} GiB; no guest OS, ISO, or licence is included",
                format.label(),
                size_bytes / (1024 * 1024 * 1024)
            ),
            "Register the image and install a guest before first boot".into(),
        ],
        warnings,
    })
}

// ------------------------------------------- qemu-img snapshot -l parse

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedSnapshot {
    pub id: String,
    pub tag: String,
    pub vm_size: String,
    pub date: String,
    pub vm_clock: String,
}

/// Parse `qemu-img snapshot -l` output. Columns are whitespace
/// separated with a two-word date (`2026-12-16 04:00:00`); the
/// header and `Snapshot list:` lines are skipped.
pub fn parse_qemu_snapshot_list(text: &str) -> Vec<ParsedSnapshot> {
    let mut out = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 6 || fields[0] == "ID" || fields[0] == "Snapshot" {
            continue;
        }
        // ID TAG VM_SIZE DATE TIME VM_CLOCK [ICOUNT]
        // VM_SIZE itself contains a space ("1.2 GiB"), so anchor on
        // the date field instead of fixed column indexes.
        let is_date = |f: &str| {
            f.len() == 10
                && f.as_bytes()[4] == b'-'
                && f.as_bytes()[7] == b'-'
                && f.chars().filter(|c| c.is_ascii_digit()).count() == 8
        };
        let Some(date_idx) = fields.iter().position(|f| is_date(f)) else {
            continue;
        };
        if date_idx < 3 || fields.len() < date_idx + 3 {
            continue;
        }
        out.push(ParsedSnapshot {
            id: fields[0].to_string(),
            tag: fields[1].to_string(),
            vm_size: fields[2..date_idx].join(" "),
            date: format!("{} {}", fields[date_idx], fields[date_idx + 1]),
            vm_clock: fields[date_idx + 2].to_string(),
        });
    }
    out
}

/// Outcome of reconciling one image's registry snapshots against
/// a parsed `qemu-img snapshot -l` listing. Reconciliation only
/// ever adds discovered internal snapshots; it never deletes, so
/// a stale or surprising listing cannot destroy registry history.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnapshotReconcileReport {
    /// Tags newly added to the registry as internal snapshots.
    pub added: Vec<String>,
    /// Tags already registered as internal snapshots.
    pub present: Vec<String>,
    /// Registered internal snapshots the listing does not show:
    /// deleted outside Crabby, or the listing is for another
    /// image. Reported, kept — removal is a human decision.
    pub stale: Vec<String>,
    /// Registered external-overlay snapshots, which a qcow2
    /// internal listing says nothing about. Left untouched.
    pub external_untouched: Vec<String>,
    /// Listing rows not merged, with the reason (invalid tag,
    /// duplicate tag, unparseable date, id collision).
    pub skipped: Vec<String>,
}

/// Days since the Unix epoch for a civil date (Howard Hinnant's
/// algorithm), so a listing date converts without a date crate.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp as i64 + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// `2026-12-16 04:00:00` (as printed by qemu-img, local time with
/// no zone) to Unix seconds, treating the printed time as UTC —
/// an approximation the caller surfaces, not a hidden claim.
/// Out-of-range fields are rejected rather than normalized.
fn listing_date_unix(date: &str) -> Option<i64> {
    let (d, t) = date.split_once(' ')?;
    let mut dp = d.split('-');
    let (y, m, day) = (
        dp.next()?.parse::<i64>().ok()?,
        dp.next()?.parse::<u32>().ok()?,
        dp.next()?.parse::<u32>().ok()?,
    );
    if dp.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    let mut tp = t.split(':');
    let (hh, mm, ss) = (
        tp.next()?.parse::<i64>().ok()?,
        tp.next()?.parse::<i64>().ok()?,
        tp.next()?.parse::<i64>().ok()?,
    );
    if tp.next().is_some()
        || !(0..24).contains(&hh)
        || !(0..60).contains(&mm)
        || !(0..60).contains(&ss)
    {
        return None;
    }
    Some(days_from_civil(y, m, day) * 86400 + hh * 3600 + mm * 60 + ss)
}

/// Merge a parsed `qemu-img snapshot -l` listing for `image_id`
/// into the registry. Discovered snapshots get parent `None`:
/// the listing encodes no tree, and inventing one would be a
/// claim the evidence does not support. Their description keeps
/// the listing's vm_size/vm_clock so nothing parsed is dropped.
pub fn reconcile_internal_snapshots(
    registry: &mut VmImageRegistry,
    image_id: &str,
    listing: &[ParsedSnapshot],
) -> Result<SnapshotReconcileReport, String> {
    if registry.image(image_id).is_none() {
        return Err(format!("image {image_id:?} is not registered"));
    }
    let mut report = SnapshotReconcileReport::default();
    let mut seen_tags: Vec<&str> = Vec::new();
    for row in listing {
        if seen_tags.contains(&row.tag.as_str()) {
            report
                .skipped
                .push(format!("duplicate tag {:?} in listing", row.tag));
            continue;
        }
        seen_tags.push(&row.tag);
        if !valid_snapshot_name(&row.tag) {
            report
                .skipped
                .push(format!("tag {:?} is not a valid snapshot name", row.tag));
            continue;
        }
        let existing = registry
            .snapshots_for(image_id)
            .into_iter()
            .find(|s| s.name == row.tag);
        match existing {
            Some(s) if s.kind == SnapshotKind::Internal => {
                report.present.push(row.tag.clone());
            }
            Some(_) => {
                // An overlay already owns this name on the image;
                // adding an internal twin would make the name
                // ambiguous, so surface it instead.
                report.skipped.push(format!(
                    "tag {:?} already registered as an external overlay",
                    row.tag
                ));
            }
            None => {
                let Some(created_unix) = listing_date_unix(&row.date) else {
                    report.skipped.push(format!(
                        "tag {:?} has unparseable listing date {:?}",
                        row.tag, row.date
                    ));
                    continue;
                };
                let snap = Snapshot {
                    id: format!("qemu-{image_id}-{}", row.tag),
                    image_id: image_id.to_string(),
                    name: row.tag.clone(),
                    parent: None,
                    kind: SnapshotKind::Internal,
                    overlay_path: None,
                    created_unix,
                    description: format!(
                        "discovered via qemu-img snapshot -l (id {}, vm_size {}, \
                         vm_clock {}; date treated as UTC)",
                        row.id, row.vm_size, row.vm_clock
                    ),
                };
                match registry.add_snapshot(snap) {
                    Ok(()) => report.added.push(row.tag.clone()),
                    Err(e) => report.skipped.push(format!("tag {:?}: {e}", row.tag)),
                }
            }
        }
    }
    for snap in registry.snapshots_for(image_id) {
        match snap.kind {
            SnapshotKind::Internal => {
                if !seen_tags.contains(&snap.name.as_str()) {
                    report.stale.push(snap.name.clone());
                }
            }
            SnapshotKind::ExternalOverlay => {
                report.external_untouched.push(snap.name.clone());
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detection::testutil::fixture_dir;

    /// Build a minimal valid qcow2 header (version 3) with an
    /// optional backing-file name stored after the header.
    fn qcow2_bytes(virtual_gib: u64, backing: Option<&str>) -> Vec<u8> {
        let mut b = vec![0u8; 1024];
        b[0..4].copy_from_slice(b"QFI\xfb");
        b[4..8].copy_from_slice(&3u32.to_be_bytes());
        b[20..24].copy_from_slice(&16u32.to_be_bytes()); // cluster_bits
        b[24..32].copy_from_slice(&(virtual_gib * 1024 * 1024 * 1024).to_be_bytes());
        b[56..60].copy_from_slice(&2u32.to_be_bytes()); // snapshots
        if let Some(backing) = backing {
            let off = 512usize;
            b[8..16].copy_from_slice(&(off as u64).to_be_bytes());
            b[16..20].copy_from_slice(&(backing.len() as u32).to_be_bytes());
            b[off..off + backing.len()].copy_from_slice(backing.as_bytes());
        }
        b
    }

    fn registry_with_image(dir: &Path) -> VmImageRegistry {
        let mut reg = VmImageRegistry::new();
        reg.add_image(VmImage {
            id: "win".into(),
            name: "Windows apps".into(),
            path: dir.join("win.qcow2"),
            guest: GuestOs::Windows,
            created_unix: 1_700_000_000,
            notes: String::new(),
        })
        .unwrap();
        reg
    }

    #[test]
    fn qcow2_header_and_chain_are_real() {
        let dir = fixture_dir("vmimage");
        std::fs::write(dir.join("base.qcow2"), qcow2_bytes(64, None)).unwrap();
        std::fs::write(dir.join("win.qcow2"), qcow2_bytes(64, Some("base.qcow2"))).unwrap();
        let got = inspect_image(&dir.join("win.qcow2"));
        assert_eq!(got.format, ImageFormat::Qcow2);
        assert!(got.format_verified);
        let header = got.qcow2.unwrap();
        assert_eq!(header.virtual_size_bytes, 64 * 1024 * 1024 * 1024);
        assert_eq!(header.backing_file.as_deref(), Some("base.qcow2"));
        assert_eq!(header.internal_snapshots, 2);
        let chain = validate_backing_chain(&dir.join("win.qcow2")).unwrap();
        assert_eq!(chain.len(), 2);
        // Missing backing and fake qcow2 are honest errors.
        std::fs::write(dir.join("orphan.qcow2"), qcow2_bytes(8, Some("gone.qcow2"))).unwrap();
        assert!(validate_backing_chain(&dir.join("orphan.qcow2")).is_err());
        std::fs::write(dir.join("fake.qcow2"), b"not an image").unwrap();
        let fake = inspect_image(&dir.join("fake.qcow2"));
        assert!(!fake.format_verified);
        assert!(fake.warnings.iter().any(|w| w.contains("does not parse")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn registry_tree_and_plans_guard_state() {
        let dir = fixture_dir("vmimage-reg");
        std::fs::write(dir.join("win.qcow2"), qcow2_bytes(64, None)).unwrap();
        let mut reg = registry_with_image(&dir);
        let snap = |id: &str, name: &str, parent: Option<&str>| Snapshot {
            id: id.into(),
            image_id: "win".into(),
            name: name.into(),
            parent: parent.map(|p| p.to_string()),
            kind: SnapshotKind::Internal,
            overlay_path: None,
            created_unix: 1_700_000_100,
            description: String::new(),
        };
        reg.add_snapshot(snap("s1", "clean-install", None)).unwrap();
        reg.add_snapshot(snap("s2", "after-updates", Some("s1")))
            .unwrap();
        assert!(reg.add_snapshot(snap("s3", "clean-install", None)).is_err());
        assert!(reg.add_snapshot(snap("s4", "bad name!", None)).is_err());
        assert!(reg.validate_tree().is_empty());
        let (parsed, skipped) = VmImageRegistry::parse(&reg.to_text());
        assert_eq!(skipped, 0);
        assert_eq!(parsed.snapshots().len(), 2);

        let image = reg.image("win").unwrap().clone();
        // Running VM: snapshot plans refused.
        assert!(plan_snapshot_create(
            &image,
            &snap("s9", "x", None),
            VmState::SeamlessReady,
            "qemu-img"
        )
        .is_err());
        let plan =
            plan_snapshot_create(&image, &snap("s9", "x", None), VmState::Stopped, "qemu-img")
                .unwrap();
        assert_eq!(
            plan.argv.unwrap()[1..3],
            ["snapshot".to_string(), "-c".to_string()]
        );
        // Revert warns about discarded changes and children.
        let revert = plan_snapshot_revert(&reg, "s1", VmState::Stopped, "qemu-img").unwrap();
        assert!(revert.warnings.iter().any(|w| w.contains("discards")));
        assert!(revert.warnings.iter().any(|w| w.contains("branch")));
        // Resize is grow-only against the real header.
        assert!(plan_resize_image(&image, 32, VmState::Stopped, "qemu-img").is_err());
        assert!(plan_resize_image(&image, 128, VmState::Stopped, "qemu-img").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_image_plan_is_guarded() {
        let dir = fixture_dir("image-create");
        let dest = dir.join("win.qcow2");
        let plan = plan_create_image(&dest, ImageFormat::Qcow2, 20 << 30, "qemu-img").unwrap();
        assert_eq!(
            plan.argv.unwrap(),
            vec![
                "qemu-img",
                "create",
                "-f",
                "qcow2",
                dest.to_str().unwrap(),
                "21474836480"
            ]
        );
        assert!(!dest.exists(), "planning must create nothing");
        // Existing destination (even empty) refused.
        std::fs::write(&dest, b"").unwrap();
        assert!(plan_create_image(&dest, ImageFormat::Qcow2, 20 << 30, "qemu-img").is_err());
        // Mislabelled extension, unsupported format, relative path,
        // missing parent, tiny/huge/unaligned sizes all refused.
        assert!(plan_create_image(
            &dir.join("x.vmdk"),
            ImageFormat::Qcow2,
            20 << 30,
            "qemu-img"
        )
        .is_err());
        assert!(
            plan_create_image(&dir.join("x.vdi"), ImageFormat::Vdi, 20 << 30, "qemu-img").is_err()
        );
        assert!(plan_create_image(
            Path::new("rel.qcow2"),
            ImageFormat::Qcow2,
            20 << 30,
            "qemu-img"
        )
        .is_err());
        assert!(plan_create_image(
            &dir.join("nope/x.qcow2"),
            ImageFormat::Qcow2,
            20 << 30,
            "qemu-img"
        )
        .is_err());
        assert!(
            plan_create_image(&dir.join("s.qcow2"), ImageFormat::Qcow2, 1024, "qemu-img").is_err()
        );
        assert!(plan_create_image(
            &dir.join("s.qcow2"),
            ImageFormat::Qcow2,
            MAX_IMAGE_BYTES + 512,
            "qemu-img"
        )
        .is_err());
        assert!(plan_create_image(
            &dir.join("s.qcow2"),
            ImageFormat::Qcow2,
            (20 << 30) + 1,
            "qemu-img"
        )
        .is_err());
        // Raw plans carry the no-snapshots warning.
        let raw =
            plan_create_image(&dir.join("r.img"), ImageFormat::Raw, 1 << 30, "qemu-img").unwrap();
        assert!(raw
            .warnings
            .iter()
            .any(|w| w.contains("no internal snapshots")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_image_size_is_strict() {
        assert_eq!(parse_image_size("20G").unwrap(), 20 << 30);
        assert_eq!(parse_image_size("20GiB").unwrap(), 20 << 30);
        assert_eq!(parse_image_size("512M").unwrap(), 512 << 20);
        assert_eq!(parse_image_size("1073741824").unwrap(), 1 << 30);
        for bad in [
            "",
            "G",
            "1.5G",
            "-20G",
            "20X",
            "20 G",
            "99999999999999999999T",
        ] {
            assert!(parse_image_size(bad).is_err(), "{bad:?} must refuse");
        }
    }

    #[test]
    fn parses_qemu_snapshot_list() {
        let text = "Snapshot list:\nID        TAG               VM_SIZE                DATE     VM_CLOCK     ICOUNT\n1         clean-install          0 B 2026-12-16 04:00:00 00:00:00.000          --\n2         after-updates      1.2 GiB 2026-12-16 05:30:00 00:12:34.000          --\n";
        let parsed = parse_qemu_snapshot_list(text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].tag, "clean-install");
        assert_eq!(parsed[1].date, "2026-12-16 05:30:00");
        assert_eq!(parsed[1].vm_clock, "00:12:34.000");
    }

    #[test]
    fn reconcile_adds_discovered_and_never_deletes() {
        let dir = fixture_dir("vmimage-reconcile");
        let mut reg = registry_with_image(&dir);
        let snap = |id: &str, name: &str, kind: SnapshotKind| Snapshot {
            id: id.into(),
            image_id: "win".into(),
            name: name.into(),
            parent: None,
            kind,
            overlay_path: (kind == SnapshotKind::ExternalOverlay)
                .then(|| dir.join(format!("{name}.qcow2"))),
            created_unix: 1_700_000_000,
            description: String::new(),
        };
        reg.add_snapshot(snap("s1", "clean-install", SnapshotKind::Internal))
            .unwrap();
        reg.add_snapshot(snap("s2", "gone", SnapshotKind::Internal))
            .unwrap();
        reg.add_snapshot(snap("s3", "overlay1", SnapshotKind::ExternalOverlay))
            .unwrap();

        let listing = parse_qemu_snapshot_list(
            "Snapshot list:\n\
             ID TAG VM_SIZE DATE VM_CLOCK ICOUNT\n\
             1 clean-install 0 B 2026-12-16 04:00:00 00:00:00.000 --\n\
             2 after-updates 1.2 GiB 2026-12-16 05:30:00 00:12:34.000 --\n\
             3 after-updates 1.2 GiB 2026-12-16 05:30:00 00:12:34.000 --\n\
             4 overlay1 0 B 2026-12-16 06:00:00 00:00:00.000 --\n\
             5 bad/tag 0 B 2026-12-16 06:00:00 00:00:00.000 --\n",
        );
        let report = reconcile_internal_snapshots(&mut reg, "win", &listing).unwrap();
        assert_eq!(report.added, ["after-updates"]);
        assert_eq!(report.present, ["clean-install"]);
        assert_eq!(report.stale, ["gone"]);
        assert_eq!(report.external_untouched, ["overlay1"]);
        assert_eq!(report.skipped.len(), 3, "{:?}", report.skipped);
        // Nothing was deleted; the discovered snapshot round-trips
        // through the registry text format with its date converted.
        assert_eq!(reg.snapshots().len(), 4);
        let added = reg.snapshot("qemu-win-after-updates").unwrap();
        assert_eq!(added.parent, None);
        assert_eq!(
            added.created_unix,
            listing_date_unix("2026-12-16 05:30:00").unwrap()
        );
        assert!(added.description.contains("1.2 GiB"));
        let (parsed, skipped) = VmImageRegistry::parse(&reg.to_text());
        assert_eq!(skipped, 0);
        assert_eq!(parsed.snapshots().len(), 4);
        // Second reconcile is a no-op for the same listing.
        let again = reconcile_internal_snapshots(&mut reg, "win", &listing).unwrap();
        assert!(again.added.is_empty());
        assert_eq!(again.present, ["clean-install", "after-updates"]);
        // Unknown image and bad dates are errors/skips, not panics.
        assert!(reconcile_internal_snapshots(&mut reg, "nope", &listing).is_err());
        assert_eq!(listing_date_unix("2026-13-40 25:00:00"), None);
        assert_eq!(listing_date_unix("1970-01-01 00:00:00"), Some(0));
        assert_eq!(listing_date_unix("2000-02-29 12:00:00"), Some(951_825_600));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
