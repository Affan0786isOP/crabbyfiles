//! Semantic agent API: a UI-free facade over the window model
//! for agents and automation, following the suite pattern with
//! one tightening — **deny by default**. Every permission
//! starts false; a caller must be explicitly granted read,
//! control, and (separately) close.
//!
//! Close is the only destructive action and it is triple-gated:
//! `can_close` permission, an explicit `confirmed = true` on
//! the call, and an audit entry either way. There is no kill /
//! force-close action at all, mirroring EWMH `_NET_CLOSE_WINDOW`
//! being a polite request to the window manager. Every control
//! attempt — allowed or denied — is audited. Library facade
//! only, not a network service.

use crate::model::{Geo, LayoutKind, SnapZone, WindowState, Wm};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    pub can_read: bool,
    pub can_control: bool,
    /// Close windows. Separate from can_control on purpose, and
    /// still requires per-call confirmation.
    pub can_close: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        // Deny by default.
        Self {
            can_read: false,
            can_control: false,
            can_close: false,
        }
    }
}

impl AgentPermissions {
    pub fn read_only() -> Self {
        Self {
            can_read: true,
            ..Self::default()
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

#[derive(Clone, Debug, PartialEq)]
pub struct WindowView {
    pub id: u64,
    pub title: String,
    pub app: String,
    pub workspace: u64,
    pub workspace_name: String,
    pub monitor: u64,
    pub state: String,
    pub placement: String,
    pub rect: Geo,
    pub focused: bool,
    pub visible: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceView {
    pub id: u64,
    pub name: String,
    pub layout: String,
    pub window_count: usize,
    pub shown_on_monitor: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorView {
    pub id: u64,
    pub name: String,
    pub rect: Geo,
    pub work_area: Geo,
    pub scale_milli: u32,
    pub primary: bool,
    pub workspace: u64,
}

pub struct AgentApi {
    pub wm: Wm,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(wm: Wm, permissions: AgentPermissions) -> Self {
        Self {
            wm,
            permissions,
            audit: Vec::new(),
        }
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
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

    fn require_read(&self) -> Result<(), String> {
        if self.permissions.can_read {
            Ok(())
        } else {
            Err("permission denied: agent may not read window state (deny by default)".into())
        }
    }

    fn require_control(&mut self, now: i64, action: &str, detail: &str) -> Result<(), String> {
        if self.permissions.can_control {
            Ok(())
        } else {
            self.log(
                now,
                action,
                format!("{detail}: no control permission"),
                false,
                "no state changed",
            );
            Err("permission denied: agent has no control permission (deny by default)".into())
        }
    }

    // ----- reads -----
    pub fn list_windows(&self) -> Result<Vec<WindowView>, String> {
        self.require_read()?;
        Ok(self
            .wm
            .windows
            .iter()
            .map(|w| WindowView {
                id: w.id,
                title: w.title.clone(),
                app: w.app.clone(),
                workspace: w.workspace,
                workspace_name: self
                    .wm
                    .workspace(w.workspace)
                    .map(|s| s.name.clone())
                    .unwrap_or_default(),
                monitor: w.monitor,
                state: w.state.label().to_string(),
                placement: w.placement.label(),
                rect: w.rect,
                focused: self.wm.focused == Some(w.id),
                visible: self.wm.is_visible(w),
            })
            .collect())
    }

    pub fn list_workspaces(&self) -> Result<Vec<WorkspaceView>, String> {
        self.require_read()?;
        Ok(self
            .wm
            .workspaces
            .iter()
            .map(|ws| WorkspaceView {
                id: ws.id,
                name: ws.name.clone(),
                layout: ws.layout.label().to_string(),
                window_count: self.wm.windows_on(ws.id).len(),
                shown_on_monitor: self
                    .wm
                    .monitors
                    .iter()
                    .find(|m| m.workspace == ws.id)
                    .map(|m| m.id),
            })
            .collect())
    }

    pub fn list_monitors(&self) -> Result<Vec<MonitorView>, String> {
        self.require_read()?;
        Ok(self
            .wm
            .monitors
            .iter()
            .map(|m| MonitorView {
                id: m.id,
                name: m.name.clone(),
                rect: m.rect,
                work_area: m.work_area,
                scale_milli: m.scale_milli,
                primary: m.primary,
                workspace: m.workspace,
            })
            .collect())
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let read = self.permissions.can_read;
        let control = self.permissions.can_control;
        let close = self.permissions.can_close;
        let mk = |name, description, allowed, requires_confirmation, reason: &str| ActionInfo {
            name,
            description,
            allowed,
            requires_confirmation,
            reason: reason.to_string(),
        };
        vec![
            mk(
                "list_windows",
                "List windows with workspace/monitor/state",
                read,
                false,
                if read {
                    "allowed"
                } else {
                    "denied by default: needs can_read"
                },
            ),
            mk(
                "list_workspaces",
                "List workspaces and layouts",
                read,
                false,
                if read {
                    "allowed"
                } else {
                    "denied by default: needs can_read"
                },
            ),
            mk(
                "list_monitors",
                "List monitors and work areas",
                read,
                false,
                if read {
                    "allowed"
                } else {
                    "denied by default: needs can_read"
                },
            ),
            mk(
                "focus",
                "Focus a window (restores if minimized)",
                control,
                false,
                if control {
                    "allowed"
                } else {
                    "denied by default: needs can_control"
                },
            ),
            mk(
                "switch_workspace",
                "Show a workspace on a monitor",
                control,
                false,
                if control {
                    "allowed"
                } else {
                    "denied by default: needs can_control"
                },
            ),
            mk(
                "move_to_workspace",
                "Move a window to a workspace",
                control,
                false,
                if control {
                    "allowed"
                } else {
                    "denied by default: needs can_control"
                },
            ),
            mk(
                "move_to_monitor",
                "Move a window to a monitor",
                control,
                false,
                if control {
                    "allowed"
                } else {
                    "denied by default: needs can_control"
                },
            ),
            mk(
                "tile",
                "Set a workspace layout (BSP/grid/master-stack/floating)",
                control,
                false,
                if control {
                    "allowed"
                } else {
                    "denied by default: needs can_control"
                },
            ),
            mk(
                "snap",
                "Snap a window to a zone",
                control,
                false,
                if control {
                    "allowed"
                } else {
                    "denied by default: needs can_control"
                },
            ),
            mk(
                "set_state",
                "Minimize/maximize/fullscreen/restore",
                control,
                false,
                if control {
                    "allowed"
                } else {
                    "denied by default: needs can_control"
                },
            ),
            mk(
                "close",
                "Close a window (polite request; no kill exists)",
                close,
                true,
                if close {
                    "allowed only with explicit per-call confirmation"
                } else {
                    "denied by default: needs can_close plus confirmation"
                },
            ),
        ]
    }

    // ----- control (audited) -----
    pub fn focus(&mut self, id: u64, now: i64) -> Result<(), String> {
        self.require_control(now, "focus", &format!("window {id}"))?;
        if self.wm.focus(id) {
            self.log(
                now,
                "focus",
                format!("focused window {id}"),
                true,
                "focus another window",
            );
            Ok(())
        } else {
            self.log(
                now,
                "focus",
                format!("no window {id}"),
                false,
                "no state changed",
            );
            Err(format!("no window {id}"))
        }
    }

    pub fn switch_workspace(
        &mut self,
        monitor: u64,
        workspace: u64,
        now: i64,
    ) -> Result<(), String> {
        self.require_control(
            now,
            "switch_workspace",
            &format!("monitor {monitor} -> workspace {workspace}"),
        )?;
        match self.wm.switch_workspace(monitor, workspace) {
            Ok(()) => {
                self.log(
                    now,
                    "switch_workspace",
                    format!("monitor {monitor} shows workspace {workspace}"),
                    true,
                    "switch back",
                );
                Ok(())
            }
            Err(e) => {
                self.log(
                    now,
                    "switch_workspace",
                    e.clone(),
                    false,
                    "no state changed",
                );
                Err(e)
            }
        }
    }

    pub fn move_to_workspace(&mut self, id: u64, workspace: u64, now: i64) -> Result<(), String> {
        self.require_control(
            now,
            "move_to_workspace",
            &format!("window {id} -> workspace {workspace}"),
        )?;
        match self.wm.move_window_to_workspace(id, workspace) {
            Ok(()) => {
                self.log(
                    now,
                    "move_to_workspace",
                    format!("window {id} moved to workspace {workspace}"),
                    true,
                    "move it back",
                );
                Ok(())
            }
            Err(e) => {
                self.log(
                    now,
                    "move_to_workspace",
                    e.clone(),
                    false,
                    "no state changed",
                );
                Err(e)
            }
        }
    }

    pub fn move_to_monitor(&mut self, id: u64, monitor: u64, now: i64) -> Result<(), String> {
        self.require_control(
            now,
            "move_to_monitor",
            &format!("window {id} -> monitor {monitor}"),
        )?;
        match self.wm.move_window_to_monitor(id, monitor) {
            Ok(()) => {
                self.log(
                    now,
                    "move_to_monitor",
                    format!("window {id} moved to monitor {monitor}"),
                    true,
                    "move it back",
                );
                Ok(())
            }
            Err(e) => {
                self.log(now, "move_to_monitor", e.clone(), false, "no state changed");
                Err(e)
            }
        }
    }

    pub fn tile(&mut self, workspace: u64, layout: LayoutKind, now: i64) -> Result<(), String> {
        self.require_control(
            now,
            "tile",
            &format!("workspace {workspace} layout {}", layout.label()),
        )?;
        match self.wm.set_layout(workspace, layout) {
            Ok(()) => {
                self.log(
                    now,
                    "tile",
                    format!("workspace {workspace} layout {}", layout.label()),
                    true,
                    "set the previous layout",
                );
                Ok(())
            }
            Err(e) => {
                self.log(now, "tile", e.clone(), false, "no state changed");
                Err(e)
            }
        }
    }

    pub fn snap(&mut self, id: u64, zone: SnapZone, now: i64) -> Result<(), String> {
        self.require_control(now, "snap", &format!("window {id} -> {}", zone.label()))?;
        match self.wm.snap(id, zone) {
            Ok(()) => {
                self.log(
                    now,
                    "snap",
                    format!("window {id} snapped {}", zone.label()),
                    true,
                    "restore the window",
                );
                Ok(())
            }
            Err(e) => {
                self.log(now, "snap", e.clone(), false, "no state changed");
                Err(e)
            }
        }
    }

    pub fn set_state(&mut self, id: u64, state: WindowState, now: i64) -> Result<(), String> {
        self.require_control(
            now,
            "set_state",
            &format!("window {id} -> {}", state.label()),
        )?;
        match self.wm.set_state(id, state) {
            Ok(()) => {
                self.log(
                    now,
                    "set_state",
                    format!("window {id} {}", state.label()),
                    true,
                    "restore the window",
                );
                Ok(())
            }
            Err(e) => {
                self.log(now, "set_state", e.clone(), false, "no state changed");
                Err(e)
            }
        }
    }

    /// Close a window. Triple-gated: `can_close`, explicit
    /// `confirmed`, audit either way. No kill/force variant
    /// exists in this API.
    pub fn close(&mut self, id: u64, confirmed: bool, now: i64) -> Result<(), String> {
        if !self.permissions.can_close {
            self.log(
                now,
                "close",
                format!("window {id}: no close permission"),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not close windows (deny by default)".into());
        }
        if !confirmed {
            self.log(
                now,
                "close",
                format!("window {id}: confirmation not given"),
                false,
                "no state changed",
            );
            return Err(
                "confirmation required: closing a window needs explicit confirmation".into(),
            );
        }
        match self.wm.close_window(id) {
            Ok(gone) => {
                self.log(
                    now,
                    "close",
                    format!("closed window {id} ({:?}) with confirmation", gone.title),
                    true,
                    "reopen the app; unsaved state is the app's responsibility",
                );
                Ok(())
            }
            Err(e) => {
                self.log(now, "close", e.clone(), false, "no state changed");
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::demo_wm;

    #[test]
    fn deny_by_default_everything() {
        let mut api = AgentApi::new(demo_wm(), AgentPermissions::default());
        assert!(api.list_windows().is_err());
        assert!(api.list_workspaces().is_err());
        assert!(api.list_monitors().is_err());
        let id = api.wm.windows[0].id;
        assert!(api.focus(id, 1).is_err());
        assert!(api.close(id, true, 1).is_err());
        // Denied control attempts are audited.
        assert_eq!(api.audit().len(), 2);
        assert!(api.audit().iter().all(|a| !a.ok));
        assert!(api.actions().iter().all(|a| !a.allowed));
    }

    #[test]
    fn read_only_can_list_but_not_control() {
        let mut api = AgentApi::new(demo_wm(), AgentPermissions::read_only());
        let windows = api.list_windows().unwrap();
        assert!(windows.len() >= 10);
        assert_eq!(windows.iter().filter(|w| w.focused).count(), 1);
        assert_eq!(api.list_workspaces().unwrap().len(), 4);
        assert_eq!(api.list_monitors().unwrap().len(), 2);
        let id = windows[0].id;
        assert!(api.focus(id, 1).is_err());
        assert!(api.snap(id, SnapZone::LeftHalf, 1).is_err());
    }

    #[test]
    fn close_needs_permission_and_confirmation() {
        let perms = AgentPermissions {
            can_read: true,
            can_control: true,
            can_close: true,
        };
        let mut api = AgentApi::new(demo_wm(), perms);
        let id = api.wm.windows[0].id;
        let count = api.wm.windows.len();
        // Permission alone is not enough.
        assert!(api.close(id, false, 10).is_err());
        assert_eq!(api.wm.windows.len(), count);
        // Confirmed close works and is audited.
        api.close(id, true, 11).unwrap();
        assert_eq!(api.wm.windows.len(), count - 1);
        let last = api.audit().last().unwrap();
        assert!(last.ok && last.action == "close");
        // Control actions work and audit.
        let ws = api.wm.workspaces[0].id;
        api.tile(ws, LayoutKind::Grid, 12).unwrap();
        assert_eq!(api.wm.workspace(ws).unwrap().layout, LayoutKind::Grid);
        // No kill action is advertised.
        assert!(!api.actions().iter().any(|a| a.name.contains("kill")));
        let close_info = api
            .actions()
            .into_iter()
            .find(|a| a.name == "close")
            .unwrap();
        assert!(close_info.requires_confirmation);
    }
}
