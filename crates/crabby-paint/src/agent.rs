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
}

impl AgentApi {
    pub fn new(canvas: Canvas, permissions: AgentPermissions) -> Self {
        Self {
            canvas,
            history: History::default(),
            permissions,
            audit: Vec::new(),
        }
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool, undo: &str) {
        self.audit.push(AuditEntry {
            at_unix: now,
            action: action.to_string(),
            detail,
            ok,
            undo_note: undo.to_string(),
        });
    }

    pub fn info(&self) -> Result<CanvasInfo, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the canvas".into());
        }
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
                requires_confirmation: self.permissions.require_confirmation,
                reason: control_reason.clone(),
            },
            ActionInfo {
                name: "clear",
                description: "Clear the canvas to a colour (undoable)",
                allowed: self.permissions.can_control,
                requires_confirmation: self.permissions.require_confirmation,
                reason: control_reason.clone(),
            },
            ActionInfo {
                name: "apply_filter",
                description: "invert / grayscale / blur / flip / rotate (undoable)",
                allowed: self.permissions.can_control,
                requires_confirmation: self.permissions.require_confirmation,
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
        Ok(())
    }

    /// Export by file extension (.png or .bmp). Writing a file
    /// is a control action: permission + confirmation + audit.
    /// The target must not already exist (`create_new`): an
    /// agent export never overwrites a user's file and never
    /// follows a pre-planted symlink at the target path. Pick
    /// a fresh name to re-export.
    pub fn export(&mut self, path: &Path, confirmed: bool, now: i64) -> Result<usize, String> {
        self.gate("export", confirmed, now)?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let bytes = match ext.as_str() {
            "png" => encode_png_rgba(&self.canvas.pixels, self.canvas.width, self.canvas.height),
            "bmp" => encode_bmp(&self.canvas),
            _ => {
                self.log(
                    now,
                    "export",
                    format!("bad extension {ext:?}"),
                    false,
                    "no file written",
                );
                return Err("export path must end in .png or .bmp".into());
            }
        };
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .and_then(|mut f| {
                use std::io::Write;
                f.write_all(&bytes)
            });
        match written {
            Ok(()) => {
                self.log(
                    now,
                    "export",
                    format!("wrote {} ({} bytes)", path.display(), bytes.len()),
                    true,
                    "delete the exported file to undo",
                );
                Ok(bytes.len())
            }
            Err(e) => {
                self.log(
                    now,
                    "export",
                    format!("{}: {e}", path.display()),
                    false,
                    "no file written",
                );
                Err(format!("cannot write {}: {e}", path.display()))
            }
        }
    }

    pub fn clear(&mut self, color: u32, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("clear", confirmed, now)?;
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

    pub fn apply_filter(&mut self, name: &str, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("apply_filter", confirmed, now)?;
        if !matches!(
            name,
            "invert" | "grayscale" | "blur" | "flip-horizontal" | "flip-vertical" | "rotate-90"
        ) {
            self.log(
                now,
                "apply_filter",
                format!("unknown filter {name:?}"),
                false,
                "no state changed",
            );
            return Err(format!("unknown filter {name:?}"));
        }
        self.history.push(&self.canvas);
        match name {
            "invert" => self.canvas.invert(),
            "grayscale" => self.canvas.grayscale(),
            "blur" => self.canvas.blur(),
            "flip-horizontal" => self.canvas.flip_horizontal(),
            "flip-vertical" => self.canvas.flip_vertical(),
            _ => self.canvas.rotate_90_cw(),
        }
        self.log(
            now,
            "apply_filter",
            name.to_string(),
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
        assert!(api.apply_filter("sepia", true, 201).is_err());
        api.apply_filter("invert", true, 202).unwrap();
        assert!(api.info().unwrap().can_undo);
        // Under the target dir, not the system temp dir: the
        // stored-deflate PNG is megabytes and temp may be small.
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
}
