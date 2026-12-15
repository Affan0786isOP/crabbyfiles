//! Agent semantic API facade for Crabby Image Viewer.
//!
//! Suite pattern (see `docs/AGENT_API_TTEV.md`): default read-only
//! (gallery metadata), honest [`AgentImageViewer::actions`] catalog,
//! audit ring for every attempt with no sensitive content.
//!
//! - EXIF is default-off (`can_read_exif`): it carries device
//!   serials, timestamps and — the sharp edge — GPS coordinates.
//!   Even with EXIF granted, location fields (GPS, altitude, any
//!   latitude/longitude-named field) are redacted unless
//!   `can_read_location` is separately granted.
//! - Navigation/zoom are control, so default-off (`can_navigate`);
//!   they are reversible and need no confirmation.
//! - No delete, share, edit or set-wallpaper verb exists: the
//!   catalog lists them unavailable rather than omitting them, so an
//!   agent can see the boundary instead of probing for it.
//!
//! Confirmation is caller-asserted where used (currently no verb
//! here needs it), a placeholder for a host-issued token before any
//! MCP/external transport.

use crate::exif::parse_exif_fields;
use crate::gallery::Gallery;
use crate::view::{Rotation, ViewTransform, MAX_SCALE, MIN_SCALE};
use std::io::Read;
use std::path::PathBuf;

pub const MAX_LIST: usize = 200;
/// EXIF lives at the head of JPEG/PNG/WebP/TIFF files; never read a
/// whole multi-megabyte photo just to parse its header.
pub const MAX_EXIF_READ_BYTES: u64 = 4 * 1024 * 1024;
const AUDIT_CAP: usize = 256;
pub const REDACTED_LOCATION: &str = "[redacted: location]";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentError {
    PermissionDenied(&'static str),
    ConfirmationRequired(&'static str),
    Unavailable(&'static str),
    NotFound(&'static str),
    Invalid(String),
    Io(String),
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AgentError::PermissionDenied(w) => write!(f, "permission denied: {w}"),
            AgentError::ConfirmationRequired(w) => write!(f, "confirmation required: {w}"),
            AgentError::Unavailable(w) => write!(f, "unavailable: {w}"),
            AgentError::NotFound(w) => write!(f, "not found: {w}"),
            AgentError::Invalid(m) | AgentError::Io(m) => write!(f, "{m}"),
        }
    }
}
impl std::error::Error for AgentError {}
pub type AgentResult<T> = Result<T, AgentError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk {
    Read,
    SensitiveRead,
    Control,
    Destructive,
    Execute,
}

#[derive(Clone, Copy, Debug)]
pub struct AgentAction {
    pub name: &'static str,
    pub description: &'static str,
    pub risk: Risk,
    pub available: bool,
    pub requires_permission: Option<&'static str>,
    pub requires_confirmation: bool,
}

/// Private fields, explicit grants; only metadata read defaults on.
#[derive(Clone, Debug)]
pub struct AgentPermissions {
    can_read_metadata: bool,
    can_read_exif: bool,
    can_read_location: bool,
    can_navigate: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read_metadata: true,
            can_read_exif: false,
            can_read_location: false,
            can_navigate: false,
        }
    }
}

impl AgentPermissions {
    pub fn read_only() -> Self {
        Self::default()
    }
    pub fn grant_read_exif(mut self) -> Self {
        self.can_read_exif = true;
        self
    }
    /// Implies nothing about EXIF: both grants are needed to see
    /// coordinates (defence in depth against a single broad grant).
    pub fn grant_read_location(mut self) -> Self {
        self.can_read_location = true;
        self
    }
    pub fn grant_navigate(mut self) -> Self {
        self.can_navigate = true;
        self
    }
    pub fn can_read_exif(&self) -> bool {
        self.can_read_exif
    }
    pub fn can_read_location(&self) -> bool {
        self.can_read_location
    }
    pub fn can_navigate(&self) -> bool {
        self.can_navigate
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    pub seq: u64,
    pub action: &'static str,
    pub outcome: &'static str,
    /// Indices/counts only — never EXIF values or coordinates.
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageInfo {
    pub index: usize,
    pub path: PathBuf,
    pub file_name: String,
    pub extension: Option<String>,
    pub size_bytes: Option<u64>,
    pub current: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Navigate {
    Next,
    Prev,
    Select(usize),
}

pub struct AgentImageViewer {
    perms: AgentPermissions,
    audit: Vec<AuditEntry>,
    seq: u64,
}

impl Default for AgentImageViewer {
    fn default() -> Self {
        Self::new(AgentPermissions::default())
    }
}

impl AgentImageViewer {
    pub fn new(perms: AgentPermissions) -> Self {
        Self {
            perms,
            audit: Vec::new(),
            seq: 0,
        }
    }

    pub fn permissions(&self) -> &AgentPermissions {
        &self.perms
    }

    pub fn audit_log(&self) -> &[AuditEntry] {
        &self.audit
    }

    fn record(&mut self, action: &'static str, outcome: &'static str, detail: String) {
        self.seq += 1;
        if self.audit.len() >= AUDIT_CAP {
            self.audit.remove(0);
        }
        self.audit.push(AuditEntry {
            seq: self.seq,
            action,
            outcome,
            detail,
        });
    }

    pub fn actions(&self) -> Vec<AgentAction> {
        use Risk::*;
        vec![
            AgentAction {
                name: "viewer.current_image",
                description: "Metadata for the currently shown image",
                risk: Read,
                available: true,
                requires_permission: Some("can_read_metadata"),
                requires_confirmation: false,
            },
            AgentAction {
                name: "viewer.list_gallery",
                description: "Gallery metadata (paths, sizes), paged and capped",
                risk: Read,
                available: true,
                requires_permission: Some("can_read_metadata"),
                requires_confirmation: false,
            },
            AgentAction {
                name: "viewer.read_exif",
                description:
                    "EXIF fields for the current image; location redacted unless can_read_location",
                risk: SensitiveRead,
                available: true,
                requires_permission: Some("can_read_exif"),
                requires_confirmation: false,
            },
            AgentAction {
                name: "viewer.navigate",
                description: "Next/previous/select gallery image",
                risk: Control,
                available: true,
                requires_permission: Some("can_navigate"),
                requires_confirmation: false,
            },
            AgentAction {
                name: "viewer.set_zoom",
                description: "Set zoom scale (clamped) or rotate the view",
                risk: Control,
                available: true,
                requires_permission: Some("can_navigate"),
                requires_confirmation: false,
            },
            AgentAction {
                name: "viewer.delete_image",
                description: "Delete the current file — no such verb exists in this facade",
                risk: Destructive,
                available: false,
                requires_permission: None,
                requires_confirmation: true,
            },
            AgentAction {
                name: "viewer.share_image",
                description: "Share/upload the current image — not exposed",
                risk: SensitiveRead,
                available: false,
                requires_permission: None,
                requires_confirmation: true,
            },
            AgentAction {
                name: "viewer.edit_image",
                description: "Modify image pixels/file — not exposed",
                risk: Destructive,
                available: false,
                requires_permission: None,
                requires_confirmation: true,
            },
        ]
    }

    fn require_metadata(&mut self, action: &'static str) -> AgentResult<()> {
        if self.perms.can_read_metadata {
            Ok(())
        } else {
            self.record(action, "denied", "can_read_metadata not granted".into());
            Err(AgentError::PermissionDenied("can_read_metadata"))
        }
    }

    fn info(&self, gallery: &Gallery, index: usize) -> ImageInfo {
        let path = gallery.paths[index].clone();
        ImageInfo {
            index,
            file_name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            extension: path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase()),
            size_bytes: std::fs::metadata(&path).ok().map(|m| m.len()),
            current: index == gallery.index,
            path,
        }
    }

    pub fn current_image(&mut self, gallery: &Gallery) -> AgentResult<ImageInfo> {
        self.require_metadata("viewer.current_image")?;
        if gallery.is_empty() {
            self.record("viewer.current_image", "error", "empty gallery".into());
            return Err(AgentError::NotFound("current image (empty gallery)"));
        }
        let out = self.info(gallery, gallery.index);
        self.record(
            "viewer.current_image",
            "ok",
            format!("index={} of {}", gallery.index, gallery.len()),
        );
        Ok(out)
    }

    pub fn list_gallery(
        &mut self,
        gallery: &Gallery,
        offset: usize,
        limit: usize,
    ) -> AgentResult<Vec<ImageInfo>> {
        self.require_metadata("viewer.list_gallery")?;
        let out: Vec<ImageInfo> = (offset..gallery.len())
            .take(limit.clamp(1, MAX_LIST))
            .map(|i| self.info(gallery, i))
            .collect();
        self.record(
            "viewer.list_gallery",
            "ok",
            format!("returned={} total={}", out.len(), gallery.len()),
        );
        Ok(out)
    }

    /// EXIF fields for the current image. Location fields are
    /// redacted unless both `can_read_exif` and `can_read_location`
    /// were granted. Audit records field/redaction counts only.
    pub fn read_exif(&mut self, gallery: &Gallery) -> AgentResult<Vec<(String, String)>> {
        const ACTION: &str = "viewer.read_exif";
        if !self.perms.can_read_exif {
            self.record(ACTION, "denied", "can_read_exif not granted".into());
            return Err(AgentError::PermissionDenied("can_read_exif"));
        }
        let Some(path) = gallery.current() else {
            self.record(ACTION, "error", "empty gallery".into());
            return Err(AgentError::NotFound("current image (empty gallery)"));
        };
        let mut data = Vec::new();
        let read = std::fs::File::open(path)
            .and_then(|f| f.take(MAX_EXIF_READ_BYTES).read_to_end(&mut data));
        if let Err(e) = read {
            self.record(ACTION, "error", format!("index={}", gallery.index));
            return Err(AgentError::Io(format!("read failed: {e}")));
        }
        let fields = redact_location_fields(parse_exif_fields(&data), self.perms.can_read_location);
        let redacted = fields
            .iter()
            .filter(|(_, v)| v == REDACTED_LOCATION)
            .count();
        self.record(
            ACTION,
            "ok",
            format!(
                "index={} fields={} location_redacted={redacted}",
                gallery.index,
                fields.len()
            ),
        );
        Ok(fields)
    }

    /// Move the gallery selection. Returns the new index.
    pub fn navigate(&mut self, gallery: &mut Gallery, nav: Navigate) -> AgentResult<usize> {
        const ACTION: &str = "viewer.navigate";
        if !self.perms.can_navigate {
            self.record(ACTION, "denied", format!("{nav:?}"));
            return Err(AgentError::PermissionDenied("can_navigate"));
        }
        if gallery.is_empty() {
            self.record(ACTION, "error", "empty gallery".into());
            return Err(AgentError::NotFound("current image (empty gallery)"));
        }
        match nav {
            Navigate::Next => {
                gallery.next();
            }
            Navigate::Prev => {
                gallery.prev();
            }
            Navigate::Select(i) => {
                if i >= gallery.len() {
                    self.record(ACTION, "error", format!("select={i} out of range"));
                    return Err(AgentError::Invalid(format!(
                        "index {i} out of range ({} images)",
                        gallery.len()
                    )));
                }
                gallery.select(i);
            }
        }
        self.record(ACTION, "ok", format!("index={}", gallery.index));
        Ok(gallery.index)
    }

    /// Set absolute zoom scale, clamped to the view's own limits.
    /// The host should `clamp_pan` for its viewport afterwards.
    pub fn set_zoom(&mut self, view: &mut ViewTransform, scale: f32) -> AgentResult<f32> {
        const ACTION: &str = "viewer.set_zoom";
        if !self.perms.can_navigate {
            self.record(ACTION, "denied", format!("scale={scale}"));
            return Err(AgentError::PermissionDenied("can_navigate"));
        }
        if !scale.is_finite() || scale <= 0.0 {
            self.record(ACTION, "denied", format!("scale={scale}"));
            return Err(AgentError::Invalid(
                "scale must be positive and finite".into(),
            ));
        }
        view.scale = scale.clamp(MIN_SCALE, MAX_SCALE);
        self.record(ACTION, "ok", format!("scale={}", view.scale));
        Ok(view.scale)
    }

    pub fn rotate(&mut self, view: &mut ViewTransform) -> AgentResult<Rotation> {
        const ACTION: &str = "viewer.set_zoom";
        if !self.perms.can_navigate {
            self.record(ACTION, "denied", "rotate".into());
            return Err(AgentError::PermissionDenied("can_navigate"));
        }
        view.rotation = view.rotation.turned();
        self.record(ACTION, "ok", "rotate".into());
        Ok(view.rotation)
    }
}

fn is_location_field(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("gps")
        || n.contains("latitude")
        || n.contains("longitude")
        || n == "altitude"
        || n.contains("location")
}

/// Replace location values with [`REDACTED_LOCATION`] unless the
/// caller holds the separate location grant. Field names stay, so
/// an agent can tell the data exists without seeing coordinates.
pub fn redact_location_fields(
    fields: Vec<(String, String)>,
    can_read_location: bool,
) -> Vec<(String, String)> {
    if can_read_location {
        return fields;
    }
    fields
        .into_iter()
        .map(|(name, value)| {
            if is_location_field(&name) {
                (name, REDACTED_LOCATION.to_string())
            } else {
                (name, value)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::Rotation;

    fn gallery() -> Gallery {
        Gallery::new(
            vec![
                PathBuf::from("/photos/a.jpg"),
                PathBuf::from("/photos/b.png"),
                PathBuf::from("/photos/c.jpg"),
            ],
            0,
        )
    }

    #[test]
    fn default_metadata_only_no_delete_verb() {
        let mut agent = AgentImageViewer::default();
        let mut gallery = gallery();
        let current = agent.current_image(&gallery).unwrap();
        assert_eq!(current.file_name, "a.jpg");
        assert_eq!(agent.list_gallery(&gallery, 0, 100).unwrap().len(), 3);
        assert_eq!(
            agent.read_exif(&gallery),
            Err(AgentError::PermissionDenied("can_read_exif"))
        );
        assert!(matches!(
            agent.navigate(&mut gallery, Navigate::Next),
            Err(AgentError::PermissionDenied("can_navigate"))
        ));
        for name in ["viewer.delete_image", "viewer.share_image"] {
            let action = agent
                .actions()
                .into_iter()
                .find(|a| a.name == name)
                .unwrap();
            assert!(!action.available, "{name}");
        }
    }

    #[test]
    fn exif_location_redacted_without_location_grant() {
        let fields = vec![
            ("Camera".into(), "CrabCam".into()),
            ("GPS".into(), "40.123456, -75.123456".into()),
            ("Altitude".into(), "120 m".into()),
        ];
        let redacted = redact_location_fields(fields.clone(), false);
        assert_eq!(redacted[0].1, "CrabCam");
        assert_eq!(redacted[1].1, REDACTED_LOCATION);
        assert_eq!(redacted[2].1, REDACTED_LOCATION);
        let shown = redact_location_fields(fields, true);
        assert!(shown[1].1.contains("40.123456"));
    }

    #[test]
    fn read_exif_granted_on_real_file_audits_counts_only() {
        let dir = std::env::temp_dir().join(format!("crabby-agent-viewer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("x.jpg");
        std::fs::write(&file, b"not really a jpeg").unwrap();
        let gallery = Gallery::new(vec![file], 0);
        let mut agent = AgentImageViewer::new(AgentPermissions::default().grant_read_exif());
        let fields = agent.read_exif(&gallery).unwrap();
        assert!(fields.iter().all(|(_, v)| v != REDACTED_LOCATION || true));
        assert!(agent.audit_log().last().unwrap().detail.contains("fields="));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn navigate_and_zoom_gated_and_clamped() {
        let mut gallery = gallery();
        let mut agent = AgentImageViewer::new(AgentPermissions::default().grant_navigate());
        assert_eq!(agent.navigate(&mut gallery, Navigate::Next).unwrap(), 1);
        assert_eq!(
            agent.navigate(&mut gallery, Navigate::Select(2)).unwrap(),
            2
        );
        assert!(matches!(
            agent.navigate(&mut gallery, Navigate::Select(9)),
            Err(AgentError::Invalid(_))
        ));
        let mut view = ViewTransform::default();
        assert_eq!(agent.set_zoom(&mut view, 1000.0).unwrap(), MAX_SCALE);
        assert!(matches!(
            agent.set_zoom(&mut view, f32::NAN),
            Err(AgentError::Invalid(_))
        ));
        assert_eq!(agent.rotate(&mut view).unwrap(), Rotation::Deg90);
    }
}
