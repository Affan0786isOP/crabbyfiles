//! Semantic agent API for the window-manager model:
//! deny-by-default permissions, action catalogue, audit trail.
//! Reading layout state is allowed by default; switching
//! workspaces or focusing windows needs an explicit
//! `can_control` grant. Closing windows is never offered —
//! destroying the user's work is not an agent action here.
//! Window titles are withheld; agents see app names and counts.

use crate::model::WindowManager;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentPermissions {
    pub can_read: bool,
    pub can_control: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: true,
            can_control: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    pub at_unix: i64,
    pub action: String,
    pub detail: String,
    pub ok: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub allowed: bool,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WmSnapshot {
    pub active_workspace: String,
    /// (name, window count) per workspace.
    pub workspaces: Vec<(String, usize)>,
    pub total_windows: usize,
    pub visible_windows: usize,
    pub minimized_windows: usize,
    /// App name of the focused window (title withheld).
    pub focused_app: Option<String>,
    pub focus_policy: &'static str,
}

pub struct AgentApi {
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(permissions: AgentPermissions) -> Self {
        Self {
            permissions,
            audit: Vec::new(),
        }
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool) {
        self.audit.push(AuditEntry {
            at_unix: now,
            action: action.to_string(),
            detail,
            ok,
        });
    }

    pub fn snapshot(&self, wm: &WindowManager) -> Result<WmSnapshot, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read window state".into());
        }
        Ok(WmSnapshot {
            active_workspace: wm
                .workspaces
                .get(wm.active_workspace)
                .map(|w| w.name.clone())
                .unwrap_or_default(),
            workspaces: wm
                .workspaces
                .iter()
                .enumerate()
                .map(|(i, w)| (w.name.clone(), wm.window_count_on(i)))
                .collect(),
            total_windows: wm.windows.len(),
            visible_windows: wm.visible_windows().len(),
            minimized_windows: wm
                .windows
                .iter()
                .filter(|w| w.state == crate::model::WindowState::Minimized)
                .count(),
            focused_app: wm.focus.and_then(|id| wm.get(id)).map(|w| w.app.clone()),
            focus_policy: wm.focus_policy.label(),
        })
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let control = |what: &str| {
            if self.permissions.can_control {
                (true, format!("allowed: can_control granted for {what}"))
            } else {
                (
                    false,
                    format!("permission denied: {what} needs an explicit can_control grant"),
                )
            }
        };
        let (ws_ok, ws_reason) = control("switching workspaces");
        let (focus_ok, focus_reason) = control("focusing windows");
        let (tile_ok, tile_reason) = control("tiling windows");
        vec![
            ActionInfo {
                name: "wm_snapshot",
                description: "Read workspaces, counts, focused app and focus policy",
                allowed: self.permissions.can_read,
                reason: if self.permissions.can_read {
                    "allowed: read-only snapshot, window titles withheld".into()
                } else {
                    "permission denied: agent may not read".into()
                },
            },
            ActionInfo {
                name: "switch_workspace",
                description: "Switch the active workspace",
                allowed: ws_ok,
                reason: ws_reason,
            },
            ActionInfo {
                name: "focus_window",
                description: "Focus a window by id (un-minimizes it)",
                allowed: focus_ok,
                reason: focus_reason,
            },
            ActionInfo {
                name: "tile_active",
                description: "Tile the active workspace (master-stack)",
                allowed: tile_ok,
                reason: tile_reason,
            },
            ActionInfo {
                name: "close_window",
                description: "Close a window",
                allowed: false,
                reason: "never allowed through this facade: closing destroys user work".into(),
            },
            ActionInfo {
                name: "read_window_titles",
                description: "Read window titles",
                allowed: false,
                reason: "never allowed through this facade: titles can carry document names".into(),
            },
        ]
    }

    pub fn switch_workspace(
        &mut self,
        wm: &mut WindowManager,
        index: usize,
        now_unix: i64,
    ) -> Result<(), String> {
        if !self.permissions.can_control {
            self.log(
                now_unix,
                "switch_workspace",
                "refused: no can_control grant".into(),
                false,
            );
            return Err("permission denied: switching workspaces needs can_control".into());
        }
        let ok = wm.switch_workspace(index);
        self.log(
            now_unix,
            "switch_workspace",
            format!("workspace {index}"),
            ok,
        );
        if ok {
            Ok(())
        } else {
            Err(format!("no workspace {index}"))
        }
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RectI;

    #[test]
    fn default_read_only_and_titles_withheld() {
        let mut wm = WindowManager::new(RectI::new(0, 0, 1600, 900), &["One", "Two"]);
        wm.add_window(
            "tax-return-2026.pdf",
            "CrabbyFiles",
            RectI::new(0, 0, 800, 600),
        );
        let mut api = AgentApi::new(AgentPermissions::default());
        let snap = api.snapshot(&wm).unwrap();
        assert_eq!(snap.focused_app.as_deref(), Some("CrabbyFiles"));
        assert!(!format!("{snap:?}").contains("tax-return"), "title leaked");
        assert!(api.switch_workspace(&mut wm, 1, 1_000).is_err());
        assert_eq!(wm.active_workspace, 0);
        assert_eq!(api.audit().len(), 1);
        assert!(!api.audit()[0].ok);
        assert!(api
            .actions()
            .iter()
            .filter(|a| a.name != "wm_snapshot")
            .all(|a| !a.allowed));
    }

    #[test]
    fn control_grant_switches_and_audits() {
        let mut wm = WindowManager::new(RectI::new(0, 0, 1600, 900), &["One", "Two"]);
        let mut api = AgentApi::new(AgentPermissions {
            can_read: true,
            can_control: true,
        });
        api.switch_workspace(&mut wm, 1, 2_000).unwrap();
        assert_eq!(wm.active_workspace, 1);
        assert!(api.switch_workspace(&mut wm, 9, 2_001).is_err());
        assert_eq!(api.audit().len(), 2);
        assert!(api.audit()[0].ok && !api.audit()[1].ok);
        // Close stays refused even with can_control.
        let close = api
            .actions()
            .into_iter()
            .find(|a| a.name == "close_window")
            .unwrap();
        assert!(!close.allowed);
    }
}
