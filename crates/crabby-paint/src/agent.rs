//! Semantic agent API: a UI-free facade over the canvas for
//! agents and automation, following the suite pattern
//! (crabby-services / crabby-calculator): explicit permissions,
//! confirmation for state-changing control actions (including
//! file export), and an audit entry for every control attempt.
//!
//! Library facade only, not a network service; see README.

use std::path::Path;

use crate::canvas::{encode_bmp, Canvas, History};
use crate::png::encode_png_rgba;

/// Audit trail bound: refusal spam must not grow memory
/// without limit. Oldest entries drop first; see
/// [`AgentApi::audit_dropped`].
pub const MAX_AUDIT_ENTRIES: usize = 1024;
/// Per-axis canvas cap the facade enforces (matches
/// `Canvas::new`); a hand-built canvas past it is refused
/// rather than encoded/cloned at hostile geometry.
pub const MAX_AGENT_CANVAS_DIM: u32 = 8192;
const MAX_AUDIT_DETAIL_CHARS: usize = 256;
const MAX_PATH_DISPLAY_CHARS: usize = 128;

/// Strip control characters (ESC above all: export paths and
/// filter names are caller-supplied and land in host logs)
/// and cap length, for audit details and error messages.
fn sanitize(text: &str, max_chars: usize) -> String {
    let mut out: String = text
        .chars()
        .take(max_chars)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if text.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

fn display_path(path: &Path) -> String {
    sanitize(&path.display().to_string(), MAX_PATH_DISPLAY_CHARS)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    pub can_read: bool,
    pub can_control: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: true,
            can_control: false,
            require_confirmation: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuditEntry {
    pub at_unix: i64,
    pub action: String,
    pub detail: String,
    pub ok: bool,
    pub undo_note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub allowed: bool,
    pub requires_confirmation: bool,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasInfo {
    pub width: u32,
    pub height: u32,
    pub undo_depth: usize,
    pub can_undo: bool,
    pub can_redo: bool,
}

pub struct AgentApi {
    pub canvas: Canvas,
    pub history: History,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
    audit_dropped: usize,
}

/// The canvas invariant every facade verb relies on. `Canvas`
/// fields are public, so a host (or a hand-built canvas) can
/// present dimensions that disagree with the pixel buffer;
/// encoders and filters index by dimension and would panic
/// or overflow on such a canvas.
fn canvas_consistent(canvas: &Canvas) -> bool {
    canvas.width >= 1
        && canvas.height >= 1
        && canvas.width <= MAX_AGENT_CANVAS_DIM
        && canvas.height <= MAX_AGENT_CANVAS_DIM
        && canvas.pixels.len() as u64 == canvas.width as u64 * canvas.height as u64
}

/// Repair a canvas to the invariant: clamp dimensions and
/// resize the pixel buffer (truncate / pad transparent).
fn sanitize_canvas(canvas: &mut Canvas) {
    canvas.width = canvas.width.clamp(1, MAX_AGENT_CANVAS_DIM);
    canvas.height = canvas.height.clamp(1, MAX_AGENT_CANVAS_DIM);
    let want = canvas.width as usize * canvas.height as usize;
    canvas.pixels.resize(want, 0);
}

impl AgentApi {
    pub fn new(mut canvas: Canvas, permissions: AgentPermissions) -> Self {
        sanitize_canvas(&mut canvas);
        Self {
            canvas,
            history: History::default(),
            permissions,
            audit: Vec::new(),
            audit_dropped: 0,
        }
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool, undo: &str) {
        if self.audit.len() >= MAX_AUDIT_ENTRIES {
            self.audit.remove(0);
            self.audit_dropped = self.audit_dropped.saturating_add(1);
        }
        self.audit.push(AuditEntry {
            at_unix: now,
            action: action.to_string(),
            detail: sanitize(&detail, MAX_AUDIT_DETAIL_CHARS),
            ok,
            undo_note: undo.to_string(),
        });
    }

    /// Entries dropped from the head of the bounded audit
    /// trail, so hosts can tell the trail is incomplete.
    pub fn audit_dropped(&self) -> usize {
        self.audit_dropped
    }

    fn require_consistent(&self) -> Result<(), String> {
        if canvas_consistent(&self.canvas) {
            Ok(())
        } else {
            Err("canvas dimensions do not match its pixel buffer".into())
        }
    }

    pub fn info(&self) -> Result<CanvasInfo, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the canvas".into());
        }
        self.require_consistent()?;
        Ok(CanvasInfo {
            width: self.canvas.width,
            height: self.canvas.height,
            undo_depth: self.history.undo_depth(),
            can_undo: self.history.can_undo(),
            can_redo: self.history.can_redo(),
        })
    }

    pub fn pick(&self, x: i32, y: i32) -> Result<u32, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the canvas".into());
        }
        // Gate before the bounds answer, and never index a
        // canvas whose buffer disagrees with its dimensions.
        self.require_consistent()?;
        self.canvas
            .get(x, y)
            .ok_or_else(|| format!("({x}, {y}) is outside the canvas"))
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let read_reason = if self.permissions.can_read {
            "allowed".to_string()
        } else {
            "permission denied: agent may not read".to_string()
        };
        // Confirmation is only the barrier when control is
        // granted at all; a denied verb must not report it.
        let control_confirmation =
            self.permissions.can_control && self.permissions.require_confirmation;
        let control_reason = if !self.permissions.can_control {
            "permission denied: agent has read-only access".to_string()
        } else if self.permissions.require_confirmation {
            "allowed with explicit confirmation".to_string()
        } else {
            "allowed".to_string()
        };
        vec![
            ActionInfo {
                name: "info",
                description: "Canvas size and undo state",
                allowed: self.permissions.can_read,
                requires_confirmation: false,
                reason: read_reason.clone(),
            },
            ActionInfo {
                name: "pick",
                description: "Read one pixel colour (ARGB)",
                allowed: self.permissions.can_read,
                requires_confirmation: false,
                reason: read_reason,
            },
            ActionInfo {
                name: "export",
                description: "Write the canvas to a PNG or BMP file",
                allowed: self.permissions.can_control,
                requires_confirmation: control_confirmation,
                reason: control_reason.clone(),
            },
            ActionInfo {
                name: "clear",
                description: "Clear the canvas to a colour (undoable)",
                allowed: self.permissions.can_control,
                requires_confirmation: control_confirmation,
                reason: control_reason.clone(),
            },
            ActionInfo {
                name: "undo",
                description: "Undo the last agent canvas change",
                allowed: self.permissions.can_control,
                requires_confirmation: control_confirmation,
                reason: control_reason.clone(),
            },
            ActionInfo {
                name: "redo",
                description: "Redo the last undone agent canvas change",
                allowed: self.permissions.can_control,
                requires_confirmation: control_confirmation,
                reason: control_reason.clone(),
            },
            ActionInfo {
                name: "apply_filter",
                description:
                    "invert / grayscale / sepia / blur / sharpen / flip / rotate (undoable)",
                allowed: self.permissions.can_control,
                requires_confirmation: control_confirmation,
                reason: control_reason,
            },
        ]
    }

    fn gate(&mut self, action: &str, confirmed: bool, now: i64) -> Result<(), String> {
        if !self.permissions.can_control {
            self.log(
                now,
                action,
                "refused: read-only".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent has read-only access".into());
        }
        if self.permissions.require_confirmation && !confirmed {
            self.log(
                now,
                action,
                "refused: confirmation required".into(),
                false,
                "no state changed",
            );
            return Err("confirmation required for this action".into());
        }
        // After the permission gate (no probing by refused
        // callers), before any indexing/encoding/cloning.
        if let Err(e) = self.require_consistent() {
            self.log(
                now,
                action,
                format!("refused: {e}"),
                false,
                "no state changed",
            );
            return Err(e);
        }
        Ok(())
    }

    /// Export by file extension (.png or .bmp). Writing a file
    /// is a control action: permission + confirmation + audit.
    /// The target must not already exist (`create_new`): an
    /// agent export never overwrites a user's file and never
    /// follows a pre-planted symlink at the target path. Pick
    /// a fresh name to re-export. The file is created
    /// owner-only on Unix (the canvas may be private), the
    /// target is claimed before encoding (an existing target
    /// refuses without encoding a huge canvas first), and a
    /// failed write removes the partial file instead of
    /// leaving it behind while claiming nothing was written.
    pub fn export(&mut self, path: &Path, confirmed: bool, now: i64) -> Result<usize, String> {
        self.gate("export", confirmed, now)?;
        if path.to_string_lossy().chars().any(|c| c.is_control()) {
            self.log(
                now,
                "export",
                "refused: control character in path".into(),
                false,
                "no file written",
            );
            return Err("export path must not contain control characters".into());
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !matches!(ext.as_str(), "png" | "bmp") {
            self.log(
                now,
                "export",
                format!("bad extension {}", sanitize(&ext, 32)),
                false,
                "no file written",
            );
            return Err("export path must end in .png or .bmp".into());
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = match options.open(path) {
            Ok(f) => f,
            Err(e) => {
                self.log(
                    now,
                    "export",
                    format!("{}: {e}", display_path(path)),
                    false,
                    "no file written",
                );
                return Err(format!("cannot write {}: {e}", display_path(path)));
            }
        };
        let bytes = match ext.as_str() {
            "png" => encode_png_rgba(&self.canvas.pixels, self.canvas.width, self.canvas.height),
            _ => encode_bmp(&self.canvas),
        };
        let written = {
            use std::io::Write;
            file.write_all(&bytes).and_then(|()| file.sync_all())
        };
        drop(file);
        match written {
            Ok(()) => {
                self.log(
                    now,
                    "export",
                    format!("wrote {} ({} bytes)", display_path(path), bytes.len()),
                    true,
                    "delete the exported file to undo",
                );
                Ok(bytes.len())
            }
            Err(e) => {
                let _ = std::fs::remove_file(path);
                self.log(
                    now,
                    "export",
                    format!("{}: {e}", display_path(path)),
                    false,
                    "partial file removed",
                );
                Err(format!("cannot write {}: {e}", display_path(path)))
            }
        }
    }

    pub fn clear(&mut self, color: u32, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("clear", confirmed, now)?;
        if self.canvas.pixels.iter().all(|&px| px == color) {
            self.log(
                now,
                "clear",
                format!("already #{:08x}", color),
                true,
                "no state changed",
            );
            return Ok(());
        }
        self.history.push(&self.canvas);
        self.canvas.clear(color);
        self.log(
            now,
            "clear",
            format!("cleared to #{:08x}", color),
            true,
            "undo restores the previous canvas",
        );
        Ok(())
    }

    /// Undo the last agent canvas change. A control action
    /// like the change it reverses: permission + confirmation
    /// + audit, so hosts need not (and should not) drive
    /// `history`/`canvas` directly around the facade.
    pub fn undo(&mut self, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("undo", confirmed, now)?;
        if !self.history.undo(&mut self.canvas) {
            self.log(
                now,
                "undo",
                "nothing to undo".into(),
                false,
                "no state changed",
            );
            return Err("nothing to undo".into());
        }
        // A host-pushed history entry may be inconsistent.
        sanitize_canvas(&mut self.canvas);
        self.log(
            now,
            "undo",
            format!("canvas {}x{}", self.canvas.width, self.canvas.height),
            true,
            "redo reapplies the change",
        );
        Ok(())
    }

    pub fn redo(&mut self, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("redo", confirmed, now)?;
        if !self.history.redo(&mut self.canvas) {
            self.log(
                now,
                "redo",
                "nothing to redo".into(),
                false,
                "no state changed",
            );
            return Err("nothing to redo".into());
        }
        sanitize_canvas(&mut self.canvas);
        self.log(
            now,
            "redo",
            format!("canvas {}x{}", self.canvas.width, self.canvas.height),
            true,
            "undo reverses the change",
        );
        Ok(())
    }

    pub fn apply_filter(&mut self, name: &str, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("apply_filter", confirmed, now)?;
        // Normalise spelling only; the canonical name is what
        // is audited. Unknown names are refused with a capped,
        // sanitised echo (a hostile name must not bloat or
        // inject into the audit trail / host logs).
        let canonical = name.trim().to_ascii_lowercase().replace('_', "-");
        if !matches!(
            canonical.as_str(),
            "invert"
                | "grayscale"
                | "sepia"
                | "blur"
                | "sharpen"
                | "flip-horizontal"
                | "flip-vertical"
                | "rotate-90"
                | "rotate-90-ccw"
        ) {
            let shown = sanitize(name, 64);
            self.log(
                now,
                "apply_filter",
                format!("unknown filter {shown}"),
                false,
                "no state changed",
            );
            return Err(format!("unknown filter {shown}"));
        }
        self.history.push(&self.canvas);
        match canonical.as_str() {
            "invert" => self.canvas.invert(),
            "grayscale" => self.canvas.grayscale(),
            "sepia" => self.canvas.sepia(),
            "blur" => self.canvas.blur(),
            "sharpen" => self.canvas.sharpen(),
            "flip-horizontal" => self.canvas.flip_horizontal(),
            "flip-vertical" => self.canvas.flip_vertical(),
            "rotate-90-ccw" => self.canvas.rotate_90_ccw(),
            _ => self.canvas.rotate_90_cw(),
        }
        self.log(
            now,
            "apply_filter",
            canonical,
            true,
            "undo restores the previous canvas",
        );
        Ok(())
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::demo_artwork;

    #[test]
    fn read_only_default() {
        let mut api = AgentApi::new(demo_artwork(), AgentPermissions::default());
        let info = api.info().unwrap();
        assert_eq!((info.width, info.height), (960, 640));
        assert!(api.pick(0, 0).is_ok());
        assert!(api.pick(-1, 0).is_err());
        assert!(api.clear(0xffffffff, true, 100).is_err());
        assert_eq!(api.audit().len(), 1);
        assert!(!api.audit()[0].ok);
    }

    #[test]
    fn control_flow_and_export() {
        let perms = AgentPermissions {
            can_read: true,
            can_control: true,
            require_confirmation: true,
        };
        let mut api = AgentApi::new(demo_artwork(), perms);
        assert!(api.apply_filter("invert", false, 200).is_err());
        assert!(api.apply_filter("posterize", true, 201).is_err());
        api.apply_filter("invert", true, 202).unwrap();
        assert!(api.info().unwrap().can_undo);
        // Under the target dir, not the system temp dir: the
        // exported PNG may be large and temp may be small.
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap());
        let dir = base.join("crabby-paint-agent-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("out.png");
        let n = api.export(&path, true, 203).unwrap();
        assert!(n > 1000);
        assert_eq!(&std::fs::read(&path).unwrap()[..4], &[137, 80, 78, 71]);
        assert!(api.export(&dir.join("out.gif"), true, 204).is_err());
        // Re-export over the existing file is refused, not an
        // overwrite; the original bytes survive.
        let before = std::fs::read(&path).unwrap();
        assert!(api.export(&path, true, 205).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(api.audit().len(), 6);
    }

    fn control_api() -> AgentApi {
        AgentApi::new(
            Canvas::new(4, 3, 0xff10_2030),
            AgentPermissions {
                can_read: true,
                can_control: true,
                require_confirmation: true,
            },
        )
    }

    #[test]
    fn actions_matrix_and_undo_redo_verbs() {
        let denied = AgentApi::new(demo_artwork(), AgentPermissions::default());
        for a in denied.actions() {
            if !a.allowed {
                assert!(!a.requires_confirmation, "{}", a.name);
            }
        }
        assert!(denied.actions().iter().any(|a| a.name == "undo"));
        let mut api = control_api();
        assert!(api.undo(true, 1).is_err());
        assert!(api.undo(false, 2).is_err());
        let before = api.pick(0, 0).unwrap();
        api.clear(0xffff_ffff, true, 3).unwrap();
        assert_ne!(api.pick(0, 0).unwrap(), before);
        api.undo(true, 4).unwrap();
        assert_eq!(api.pick(0, 0).unwrap(), before);
        api.redo(true, 5).unwrap();
        assert_eq!(api.pick(0, 0).unwrap(), 0xffff_ffff);
        // Clear to the current colour is a no-op: no new undo step.
        let depth = api.info().unwrap().undo_depth;
        api.clear(0xffff_ffff, true, 6).unwrap();
        assert_eq!(api.info().unwrap().undo_depth, depth);
    }

    #[test]
    fn inconsistent_canvas_never_panics() {
        // Hand-built hostile geometry is repaired on entry...
        let hostile = Canvas {
            width: 65_536,
            height: 65_536,
            pixels: Vec::new(),
        };
        let api = AgentApi::new(hostile, AgentPermissions::default());
        assert_eq!(api.info().unwrap().width, MAX_AGENT_CANVAS_DIM);
        // ...and post-construction mutation via public fields
        // is refused on every verb instead of indexing panics.
        let mut api = control_api();
        api.canvas.width = 65_536;
        api.canvas.height = 65_536;
        assert!(api.info().is_err());
        assert!(api.pick(0, 0).is_err());
        assert!(api.clear(0, true, 1).is_err());
        assert!(api.apply_filter("flip-horizontal", true, 2).is_err());
        assert!(api.export(Path::new("x.png"), true, 3).is_err());
        assert_eq!(api.audit().len(), 3);
        assert!(api.audit().iter().all(|e| !e.ok));
    }

    #[test]
    fn audit_bounded_and_sanitized() {
        let mut api = control_api();
        let hostile = format!("bad\u{1b}[31m{}", "x".repeat(5000));
        for i in 0..(MAX_AUDIT_ENTRIES + 5) {
            assert!(api.apply_filter(&hostile, true, i as i64).is_err());
        }
        assert_eq!(api.audit().len(), MAX_AUDIT_ENTRIES);
        assert_eq!(api.audit_dropped(), 5);
        assert!(api
            .audit()
            .iter()
            .all(|e| !e.detail.contains('\u{1b}') && e.detail.chars().count() <= 259));
        // Normalised spellings and the newly exposed filters work.
        api.apply_filter(" Sepia ", true, 9_999).unwrap();
        api.apply_filter("rotate_90_ccw", true, 10_000).unwrap();
        assert_eq!(api.audit().last().unwrap().detail, "rotate-90-ccw");
    }

    #[test]
    fn export_refuses_control_path_and_is_owner_only() {
        let mut api = control_api();
        assert!(api.export(Path::new("bad\nname.png"), true, 1).is_err());
        let dir = std::env::temp_dir().join(format!("crabby-paint-agent-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("small.bmp");
        let _ = std::fs::remove_file(&path);
        api.export(&path, true, 2).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
