//! Semantic agent API for the widget board: deny-by-default
//! permissions, an action catalogue and an audit trail (suite
//! pattern). Reading is allowed by default; rearranging the
//! desktop or editing the note requires an explicit
//! `can_control` grant. The snapshot never carries note body
//! text — only its word count.

use crate::model::{Board, NotesWidget, StatsSample, WeatherWidget, WidgetKind, WidgetSize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentPermissions {
    pub can_read: bool,
    pub can_control: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        // Deny by default: observe, never rearrange uninvited.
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

#[derive(Clone, Debug, PartialEq)]
pub struct WidgetsSnapshot {
    pub board_cols: u32,
    pub board_rows: u32,
    pub free_cells: u32,
    /// (kind slug, size slug, col, row, pinned) per widget.
    pub widgets: Vec<(&'static str, &'static str, u32, u32, bool)>,
    pub weather_is_sample: bool,
    pub weather_stale: bool,
    pub stats_is_sample: bool,
    pub note_word_count: usize,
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

    pub fn snapshot(
        &self,
        board: &Board,
        weather: &WeatherWidget,
        stats: &StatsSample,
        note: &NotesWidget,
        now_unix: i64,
    ) -> Result<WidgetsSnapshot, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the widget board".into());
        }
        Ok(WidgetsSnapshot {
            board_cols: board.cols,
            board_rows: board.rows,
            free_cells: board.free_cells(),
            widgets: board
                .widgets
                .iter()
                .map(|w| (w.kind.slug(), w.size.slug(), w.col, w.row, w.pinned))
                .collect(),
            weather_is_sample: weather.is_sample,
            weather_stale: weather.is_stale(now_unix),
            stats_is_sample: stats.is_sample,
            note_word_count: note.word_count(),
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
        let (add_ok, add_reason) = control("adding widgets");
        let (remove_ok, remove_reason) = control("removing widgets");
        let (note_ok, note_reason) = control("editing the note");
        vec![
            ActionInfo {
                name: "widgets_snapshot",
                description: "Read board layout, data-source labels and note word count",
                allowed: self.permissions.can_read,
                reason: if self.permissions.can_read {
                    "allowed: read-only snapshot, note body withheld".into()
                } else {
                    "permission denied: agent may not read".into()
                },
            },
            ActionInfo {
                name: "add_widget",
                description: "Add a widget to the board (first-fit)",
                allowed: add_ok,
                reason: add_reason,
            },
            ActionInfo {
                name: "remove_widget",
                description: "Remove an unpinned widget from the board",
                allowed: remove_ok,
                reason: remove_reason,
            },
            ActionInfo {
                name: "edit_note",
                description: "Append text to the notes widget",
                allowed: note_ok,
                reason: note_reason,
            },
            ActionInfo {
                name: "read_note_body",
                description: "Read the notes widget body text",
                allowed: false,
                reason: "never allowed through this facade: agents get a word count only".into(),
            },
        ]
    }

    pub fn add_widget(
        &mut self,
        board: &mut Board,
        kind: WidgetKind,
        size: WidgetSize,
        now_unix: i64,
    ) -> Result<u32, String> {
        if !self.permissions.can_control {
            self.log(
                now_unix,
                "add_widget",
                "refused: no can_control grant".into(),
                false,
            );
            return Err("permission denied: adding widgets needs can_control".into());
        }
        let result = board.add(kind, size);
        self.log(
            now_unix,
            "add_widget",
            format!("{} {}", size.slug(), kind.slug()),
            result.is_ok(),
        );
        result
    }

    pub fn remove_widget(
        &mut self,
        board: &mut Board,
        id: u32,
        now_unix: i64,
    ) -> Result<(), String> {
        if !self.permissions.can_control {
            self.log(
                now_unix,
                "remove_widget",
                "refused: no can_control grant".into(),
                false,
            );
            return Err("permission denied: removing widgets needs can_control".into());
        }
        let result = board.remove(id).map(|_| ());
        self.log(
            now_unix,
            "remove_widget",
            format!("widget {id}"),
            result.is_ok(),
        );
        result
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Board, WeatherWidget, StatsSample, NotesWidget) {
        let mut board = Board::new(4, 3);
        board.add(WidgetKind::Clock, WidgetSize::Wide).unwrap();
        (
            board,
            WeatherWidget::sample_stub(1_000),
            StatsSample::demo(0),
            NotesWidget::new("Secret", "the launch code is words", 1_000),
        )
    }

    #[test]
    fn default_permissions_read_but_never_control() {
        let (mut board, weather, stats, note) = fixture();
        let mut api = AgentApi::new(AgentPermissions::default());
        let snap = api
            .snapshot(&board, &weather, &stats, &note, 1_060)
            .unwrap();
        assert_eq!(snap.widgets.len(), 1);
        assert!(snap.weather_is_sample && snap.stats_is_sample);
        assert_eq!(snap.note_word_count, 5);
        assert!(
            !format!("{snap:?}").contains("launch code"),
            "note body leaked"
        );
        assert!(api
            .add_widget(&mut board, WidgetKind::Notes, WidgetSize::Wide, 1_061)
            .is_err());
        assert!(api.remove_widget(&mut board, 1, 1_062).is_err());
        assert_eq!(api.audit().len(), 2);
        assert!(api.audit().iter().all(|e| !e.ok));
        assert!(api
            .actions()
            .iter()
            .filter(|a| a.name != "widgets_snapshot")
            .all(|a| !a.allowed));
    }

    #[test]
    fn control_grant_allows_audited_changes() {
        let (mut board, ..) = fixture();
        let mut api = AgentApi::new(AgentPermissions {
            can_read: true,
            can_control: true,
        });
        let id = api
            .add_widget(&mut board, WidgetKind::Notes, WidgetSize::Wide, 2_000)
            .unwrap();
        api.remove_widget(&mut board, id, 2_001).unwrap();
        assert_eq!(api.audit().len(), 2);
        assert!(api.audit().iter().all(|e| e.ok));
    }
}
