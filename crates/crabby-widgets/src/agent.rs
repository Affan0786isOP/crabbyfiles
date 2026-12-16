//! Semantic agent API: a UI-free facade over the widget board
//! for agents and automation, following the suite pattern
//! (crabby-clock / crabby-services): deny-by-default
//! permissions, explicit confirmation for state-changing
//! actions, and an audit entry for every attempt, allowed or
//! refused — reads included, since the default here is no
//! access at all.
//!
//! Library facade only, not a network service; see README.
//! A future suite agent bus must authenticate callers before
//! granting any permission bit.

use crate::model::{Board, TodoItem, WidgetConfig, WidgetInstance, WidgetKind, WidgetSize};

/// Deny-by-default: a fresh `AgentPermissions::default()`
/// grants nothing. The host application opts a caller in
/// explicitly, bit by bit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    pub can_read: bool,
    pub can_control: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: false,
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

/// A partial configuration update for `configure_widget`:
/// `None` fields are left unchanged.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConfigPatch {
    pub title: Option<String>,
    pub hour12: Option<bool>,
    pub show_seconds: Option<bool>,
    pub location: Option<String>,
    pub units_celsius: Option<bool>,
    pub note: Option<String>,
    /// Replace the whole to-do list when present.
    pub todos: Option<Vec<TodoItem>>,
}

impl ConfigPatch {
    fn apply(&self, cfg: &mut WidgetConfig) {
        if let Some(v) = &self.title {
            cfg.title = v.clone();
        }
        if let Some(v) = self.hour12 {
            cfg.hour12 = v;
        }
        if let Some(v) = self.show_seconds {
            cfg.show_seconds = v;
        }
        if let Some(v) = &self.location {
            cfg.location = v.clone();
        }
        if let Some(v) = self.units_celsius {
            cfg.units_celsius = v;
        }
        if let Some(v) = &self.note {
            cfg.note = v.clone();
        }
        if let Some(v) = &self.todos {
            cfg.todos = v.clone();
        }
    }

    fn describe(&self) -> String {
        let mut fields = Vec::new();
        if self.title.is_some() {
            fields.push("title");
        }
        if self.hour12.is_some() {
            fields.push("hour12");
        }
        if self.show_seconds.is_some() {
            fields.push("show_seconds");
        }
        if self.location.is_some() {
            fields.push("location");
        }
        if self.units_celsius.is_some() {
            fields.push("units_celsius");
        }
        if self.note.is_some() {
            fields.push("note");
        }
        if self.todos.is_some() {
            fields.push("todos");
        }
        if fields.is_empty() {
            "no fields".into()
        } else {
            fields.join(", ")
        }
    }
}

pub struct AgentApi {
    pub board: Board,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(board: Board, permissions: AgentPermissions) -> Self {
        Self {
            board,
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

    /// Discoverability: what this caller may do, and why not.
    /// Listing actions itself needs no permission (it reveals
    /// only the caller's own grants).
    pub fn actions(&self) -> Vec<ActionInfo> {
        let read_reason = if self.permissions.can_read {
            "allowed".to_string()
        } else {
            "permission denied: agent may not read (deny by default)".to_string()
        };
        let control_reason = if !self.permissions.can_control {
            "permission denied: agent may not control (deny by default)".to_string()
        } else if self.permissions.require_confirmation {
            "allowed with explicit confirmation".to_string()
        } else {
            "allowed".to_string()
        };
        let read = |name, description| ActionInfo {
            name,
            description,
            allowed: self.permissions.can_read,
            requires_confirmation: false,
            reason: read_reason.clone(),
        };
        let control = |name, description| ActionInfo {
            name,
            description,
            allowed: self.permissions.can_control,
            requires_confirmation: self.permissions.require_confirmation,
            reason: control_reason.clone(),
        };
        vec![
            read(
                "list_widgets",
                "List board widgets in order with kind, size and title",
            ),
            read("get_widget", "Read one widget's full configuration by id"),
            read(
                "list_catalog",
                "List widget kinds that can be added, with data sources",
            ),
            control("add_widget", "Add a widget of a catalog kind to the board"),
            control("remove_widget", "Remove a widget from the board by id"),
            control("move_widget", "Move a widget to a new board-order index"),
            control("resize_widget", "Resize a widget (small/medium/large/wide)"),
            control("configure_widget", "Patch a widget's configuration fields"),
        ]
    }

    fn gate_read(&mut self, action: &str, now: i64) -> Result<(), String> {
        if !self.permissions.can_read {
            self.log(
                now,
                action,
                "refused: no read permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read the board".into());
        }
        Ok(())
    }

    fn gate_control(&mut self, action: &str, confirmed: bool, now: i64) -> Result<(), String> {
        if !self.permissions.can_control {
            self.log(
                now,
                action,
                "refused: no control permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not control the board".into());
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

    pub fn list_widgets(&mut self, now: i64) -> Result<&[WidgetInstance], String> {
        self.gate_read("list_widgets", now)?;
        self.log(
            now,
            "list_widgets",
            format!("{} widgets listed", self.board.widgets.len()),
            true,
            "read only",
        );
        Ok(&self.board.widgets)
    }

    pub fn get_widget(&mut self, id: u64, now: i64) -> Result<WidgetInstance, String> {
        self.gate_read("get_widget", now)?;
        match self.board.get(id) {
            Some(w) => {
                let w = w.clone();
                self.log(
                    now,
                    "get_widget",
                    format!("widget {id} read"),
                    true,
                    "read only",
                );
                Ok(w)
            }
            None => {
                self.log(
                    now,
                    "get_widget",
                    format!("no widget {id}"),
                    false,
                    "no state changed",
                );
                Err(format!("no widget with id {id}"))
            }
        }
    }

    /// Catalog kinds with their honest data-source labels.
    pub fn list_catalog(
        &mut self,
        now: i64,
    ) -> Result<Vec<(WidgetKind, &'static str, &'static str)>, String> {
        self.gate_read("list_catalog", now)?;
        self.log(
            now,
            "list_catalog",
            "catalog listed".into(),
            true,
            "read only",
        );
        Ok(WidgetKind::ALL
            .iter()
            .map(|k| (*k, k.description(), k.data_source()))
            .collect())
    }

    pub fn add_widget(
        &mut self,
        kind: WidgetKind,
        confirmed: bool,
        now: i64,
    ) -> Result<u64, String> {
        self.gate_control("add_widget", confirmed, now)?;
        match self.board.add(kind) {
            Ok(id) => {
                self.log(
                    now,
                    "add_widget",
                    format!("added {} widget {id}", kind.id()),
                    true,
                    &format!("remove widget {id} to undo"),
                );
                Ok(id)
            }
            Err(e) => {
                self.log(now, "add_widget", e.clone(), false, "no state changed");
                Err(e)
            }
        }
    }

    pub fn remove_widget(&mut self, id: u64, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate_control("remove_widget", confirmed, now)?;
        match self.board.remove(id) {
            Ok(removed) => {
                self.log(
                    now,
                    "remove_widget",
                    format!(
                        "removed {} widget {id} {:?}",
                        removed.kind.id(),
                        removed.display_title()
                    ),
                    true,
                    &format!(
                        "add a {} widget and reconfigure it to undo",
                        removed.kind.id()
                    ),
                );
                Ok(())
            }
            Err(e) => {
                self.log(now, "remove_widget", e.clone(), false, "no state changed");
                Err(e)
            }
        }
    }

    pub fn move_widget(
        &mut self,
        id: u64,
        index: usize,
        confirmed: bool,
        now: i64,
    ) -> Result<usize, String> {
        self.gate_control("move_widget", confirmed, now)?;
        let before = self.board.index_of(id);
        match self.board.move_to(id, index) {
            Ok(to) => {
                self.log(
                    now,
                    "move_widget",
                    format!("widget {id} moved {:?} -> {to}", before),
                    true,
                    &format!("move widget {id} back to index {:?} to undo", before),
                );
                Ok(to)
            }
            Err(e) => {
                self.log(now, "move_widget", e.clone(), false, "no state changed");
                Err(e)
            }
        }
    }

    pub fn resize_widget(
        &mut self,
        id: u64,
        size: WidgetSize,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate_control("resize_widget", confirmed, now)?;
        match self.board.resize(id, size) {
            Ok(before) => {
                self.log(
                    now,
                    "resize_widget",
                    format!("widget {id} resized {} -> {}", before.id(), size.id()),
                    true,
                    &format!("resize widget {id} to {} to undo", before.id()),
                );
                Ok(())
            }
            Err(e) => {
                self.log(now, "resize_widget", e.clone(), false, "no state changed");
                Err(e)
            }
        }
    }

    pub fn configure_widget(
        &mut self,
        id: u64,
        patch: ConfigPatch,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate_control("configure_widget", confirmed, now)?;
        let Some(current) = self.board.get(id).map(|w| w.config.clone()) else {
            let e = format!("no widget with id {id}");
            self.log(
                now,
                "configure_widget",
                e.clone(),
                false,
                "no state changed",
            );
            return Err(e);
        };
        let mut next = current;
        patch.apply(&mut next);
        let fields = patch.describe();
        match self.board.configure(id, next) {
            Ok(_) => {
                self.log(
                    now,
                    "configure_widget",
                    format!("widget {id} configured: {fields}"),
                    true,
                    "re-apply the previous configuration to undo",
                );
                Ok(())
            }
            Err(e) => {
                self.log(
                    now,
                    "configure_widget",
                    e.clone(),
                    false,
                    "no state changed",
                );
                Err(e)
            }
        }
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_797_372_330;

    #[test]
    fn deny_by_default_grants_nothing() {
        let mut api = AgentApi::new(Board::starter(), AgentPermissions::default());
        assert!(api.list_widgets(NOW).is_err());
        assert!(api.get_widget(1, NOW).is_err());
        assert!(api.list_catalog(NOW).is_err());
        assert!(api.add_widget(WidgetKind::Clock, true, NOW).is_err());
        assert!(api.remove_widget(1, true, NOW).is_err());
        assert!(api.move_widget(1, 0, true, NOW).is_err());
        assert!(api.resize_widget(1, WidgetSize::Small, true, NOW).is_err());
        assert!(api
            .configure_widget(1, ConfigPatch::default(), true, NOW)
            .is_err());
        // Board untouched, every refusal audited.
        assert_eq!(api.board.widgets.len(), 8);
        assert_eq!(api.audit().len(), 8);
        assert!(api.audit().iter().all(|e| !e.ok));
        // Discoverability still works and explains the denial.
        let actions = api.actions();
        assert_eq!(actions.len(), 8);
        assert!(actions.iter().all(|a| !a.allowed));
        assert!(actions[0].reason.contains("deny by default"));
    }

    #[test]
    fn read_only_can_list_but_not_control() {
        let perms = AgentPermissions {
            can_read: true,
            ..AgentPermissions::default()
        };
        let mut api = AgentApi::new(Board::starter(), perms);
        assert_eq!(api.list_widgets(NOW).unwrap().len(), 8);
        assert_eq!(api.get_widget(1, NOW).unwrap().kind, WidgetKind::Clock);
        assert_eq!(api.list_catalog(NOW).unwrap().len(), 8);
        assert!(api.get_widget(999, NOW).is_err());
        assert!(api.add_widget(WidgetKind::Notes, true, NOW).is_err());
        assert_eq!(api.board.widgets.len(), 8);
    }

    #[test]
    fn control_flow_with_confirmation_and_audit() {
        let perms = AgentPermissions {
            can_read: true,
            can_control: true,
            require_confirmation: true,
        };
        let mut api = AgentApi::new(Board::starter(), perms);
        // Unconfirmed control is refused and changes nothing.
        assert!(api.add_widget(WidgetKind::Notes, false, NOW).is_err());
        assert_eq!(api.board.widgets.len(), 8);
        let id = api.add_widget(WidgetKind::Notes, true, NOW).unwrap();
        assert_eq!(api.board.widgets.len(), 9);
        api.configure_widget(
            id,
            ConfigPatch {
                title: Some("Shopping".into()),
                todos: Some(vec![TodoItem {
                    text: "Coffee".into(),
                    done: false,
                }]),
                ..ConfigPatch::default()
            },
            true,
            NOW,
        )
        .unwrap();
        let w = api.get_widget(id, NOW).unwrap();
        assert_eq!(w.display_title(), "Shopping");
        assert_eq!(w.config.todos.len(), 1);
        // Patch leaves other fields alone.
        api.configure_widget(
            id,
            ConfigPatch {
                note: Some("Weekly".into()),
                ..ConfigPatch::default()
            },
            true,
            NOW,
        )
        .unwrap();
        let w = api.get_widget(id, NOW).unwrap();
        assert_eq!(w.display_title(), "Shopping");
        assert_eq!(w.config.note, "Weekly");
        api.resize_widget(id, WidgetSize::Wide, true, NOW).unwrap();
        assert_eq!(api.board.get(id).unwrap().size, WidgetSize::Wide);
        assert_eq!(api.move_widget(id, 0, true, NOW).unwrap(), 0);
        assert_eq!(api.board.widgets[0].id, id);
        api.remove_widget(id, true, NOW).unwrap();
        assert_eq!(api.board.widgets.len(), 8);
        assert!(api.remove_widget(id, true, NOW).is_err());
        assert!(api
            .configure_widget(999, ConfigPatch::default(), true, NOW)
            .is_err());
        // Every attempt audited with an undo note.
        assert!(api.audit().iter().all(|e| !e.undo_note.is_empty()));
        assert!(api.audit().iter().filter(|e| e.ok).count() >= 7);
        assert!(api.audit().iter().any(|e| !e.ok));
    }
}
