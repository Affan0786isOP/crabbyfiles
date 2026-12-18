//! Board undo/redo history, structural diffs and presets.
//!
//! The board model already validates every mutation, but a
//! user (or an agent) who removes the wrong widget had no way
//! back: persistence only ever held the latest board. This
//! module adds the missing safety net as pure data:
//!
//! - [`BoardHistory`]: bounded undo/redo stacks of whole-board
//!   snapshots with human labels, coalescing for rapid repeats
//!   of the same gesture (holding "move right", toggling
//!   several to-dos), and selection repair on restore so the
//!   UI never points at a widget that no longer exists.
//! - [`diff_boards`]: a structural summary (added / removed /
//!   moved / resized / reconfigured) used for honest status
//!   lines and audit notes. It compares by widget id, never by
//!   position alone, so a reorder is not reported as a
//!   remove-plus-add.
//! - [`BoardPreset`]: named starting layouts (starter, focus,
//!   system monitor, planning) that can replace or append to a
//!   board. Presets carry kinds/sizes only -- never invented
//!   notes, locations or to-dos presented as the user's own.
//!
//! Snapshots are whole boards because a board is capped at
//! [`MAX_WIDGETS`] small configs: copying is cheap, and a
//! snapshot cannot drift from the model the way inverse
//! operations can. History depth and label length are bounded
//! so a hostile caller cannot grow memory without limit.

use crate::model::{Board, WidgetKind, WidgetSize, MAX_WIDGETS};

/// Maximum undo (and separately redo) snapshots retained.
pub const MAX_HISTORY_DEPTH: usize = 64;
/// Maximum history label length, chars.
pub const MAX_LABEL_CHARS: usize = 80;
/// Rapid repeats of the same label inside this window (unix
/// seconds, caller-injected) coalesce into one undo step, so
/// holding a key does not flood the stack with intermediates.
pub const COALESCE_WINDOW_SECS: i64 = 2;

/// One snapshot plus the label of the change that produced
/// the *next* state (for undo) -- i.e. "Undo remove widget".
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    board: Board,
    label: String,
    at: i64,
}

fn sanitise_label(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| {
            !matches!(c,
                '\u{0000}'..='\u{001f}' | '\u{007f}'..='\u{009f}'
                | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2064}' | '\u{feff}')
        })
        .take(MAX_LABEL_CHARS)
        .collect();
    let trimmed = cleaned.trim().to_string();
    if trimmed.is_empty() {
        "Edit board".to_string()
    } else {
        trimmed
    }
}

/// Bounded undo/redo for one board surface.
///
/// Usage: before applying a mutation, call
/// [`Self::record`] with the current board and a label; or
/// wrap a mutation with [`Self::apply`], which records only
/// when the board actually changed (a no-op move at the board
/// edge must not create a phantom undo step).
#[derive(Clone, Debug, Default)]
pub struct BoardHistory {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
}

impl BoardHistory {
    pub fn new() -> Self {
        BoardHistory::default()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }
    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }
    /// Label of the change the next undo would revert.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|e| e.label.as_str())
    }
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|e| e.label.as_str())
    }

    /// Record `before` as an undo point for a change labelled
    /// `label` happening at `now`. Any redo future is
    /// discarded: once the user edits after undoing, the old
    /// future is gone (standard linear history).
    ///
    /// Coalescing: if the newest undo entry has the same label
    /// and is inside [`COALESCE_WINDOW_SECS`], it is kept as
    /// the undo point (the state before the whole burst) and
    /// only its timestamp advances.
    pub fn record(&mut self, before: &Board, label: &str, now: i64) {
        let label = sanitise_label(label);
        self.redo.clear();
        if let Some(last) = self.undo.last_mut() {
            if last.label == label && now.saturating_sub(last.at).abs() <= COALESCE_WINDOW_SECS {
                last.at = now;
                return;
            }
        }
        self.undo.push(Entry {
            board: before.clone(),
            label,
            at: now,
        });
        if self.undo.len() > MAX_HISTORY_DEPTH {
            let excess = self.undo.len() - MAX_HISTORY_DEPTH;
            self.undo.drain(..excess);
        }
    }

    /// Apply a mutation closure to `board`, recording an undo
    /// point only if the board changed. Returns whether it
    /// changed. The closure's own error handling stays with
    /// the caller: mutate a clone first if the operation can
    /// fail part-way.
    pub fn apply<F: FnOnce(&mut Board)>(
        &mut self,
        board: &mut Board,
        label: &str,
        now: i64,
        mutate: F,
    ) -> bool {
        let before = board.clone();
        mutate(board);
        if *board == before {
            return false;
        }
        self.record(&before, label, now);
        true
    }

    /// Undo one step: `board` becomes the recorded snapshot
    /// and the state it replaced moves to the redo stack.
    /// Returns the label of the reverted change.
    pub fn undo(&mut self, board: &mut Board, now: i64) -> Option<String> {
        let entry = self.undo.pop()?;
        let current = std::mem::replace(board, entry.board);
        self.redo.push(Entry {
            board: current,
            label: entry.label.clone(),
            at: now,
        });
        if self.redo.len() > MAX_HISTORY_DEPTH {
            let excess = self.redo.len() - MAX_HISTORY_DEPTH;
            self.redo.drain(..excess);
        }
        Some(entry.label)
    }

    /// Redo one previously undone step.
    pub fn redo(&mut self, board: &mut Board, now: i64) -> Option<String> {
        let entry = self.redo.pop()?;
        let current = std::mem::replace(board, entry.board);
        self.undo.push(Entry {
            board: current,
            label: entry.label.clone(),
            at: now,
        });
        if self.undo.len() > MAX_HISTORY_DEPTH {
            let excess = self.undo.len() - MAX_HISTORY_DEPTH;
            self.undo.drain(..excess);
        }
        Some(entry.label)
    }

    /// Drop all history (e.g. a different store file was
    /// loaded: undoing into another board's past would be a
    /// data-loss surprise).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

/// Repair a selection after undo/redo or any wholesale board
/// replacement: keep it when the widget still exists,
/// otherwise fall back to the first widget (or `None` on an
/// empty board).
pub fn repair_selection_after_restore(board: &Board, selected: Option<u64>) -> Option<u64> {
    match selected {
        Some(id) if board.get(id).is_some() => Some(id),
        _ => board.widgets.first().map(|w| w.id),
    }
}

/// Structural difference between two boards, by widget id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardDiff {
    pub added: Vec<u64>,
    pub removed: Vec<u64>,
    /// Same id, different board-order index.
    pub moved: Vec<u64>,
    pub resized: Vec<u64>,
    /// Same id, different configuration (title, note, to-dos,
    /// units, ...). A kind change for one id (only possible
    /// from a hand-edited store) counts here too.
    pub reconfigured: Vec<u64>,
}

impl BoardDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.moved.is_empty()
            && self.resized.is_empty()
            && self.reconfigured.is_empty()
    }

    /// One-line honest summary, e.g. "1 added, 2 moved".
    /// An empty diff says so instead of inventing a change.
    pub fn summary(&self) -> String {
        if self.is_empty() {
            return "No changes".to_string();
        }
        let mut parts: Vec<String> = Vec::new();
        let mut push = |n: usize, verb: &str| {
            if n > 0 {
                parts.push(format!("{n} {verb}"));
            }
        };
        push(self.added.len(), "added");
        push(self.removed.len(), "removed");
        push(self.moved.len(), "moved");
        push(self.resized.len(), "resized");
        push(self.reconfigured.len(), "reconfigured");
        parts.join(", ")
    }
}

/// Compare two boards. Bounded by [`MAX_WIDGETS`] on each
/// side in practice; hostile oversized boards are truncated
/// to the cap for comparison so this stays cheap.
pub fn diff_boards(before: &Board, after: &Board) -> BoardDiff {
    let mut diff = BoardDiff::default();
    for w in after.widgets.iter().take(MAX_WIDGETS) {
        match before.index_of(w.id) {
            None => diff.added.push(w.id),
            Some(old_index) => {
                let old = &before.widgets[old_index];
                if after.index_of(w.id) != Some(old_index) {
                    diff.moved.push(w.id);
                }
                if old.size != w.size {
                    diff.resized.push(w.id);
                }
                if old.kind != w.kind || old.config != w.config {
                    diff.reconfigured.push(w.id);
                }
            }
        }
    }
    for w in before.widgets.iter().take(MAX_WIDGETS) {
        if after.get(w.id).is_none() {
            diff.removed.push(w.id);
        }
    }
    diff
}

/// A named starting layout: kinds and sizes only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardPreset {
    /// One of every kind (the fresh-install board).
    Starter,
    /// Clock, notes and calendar: a calm planning board.
    Focus,
    /// System, battery, network and clock: a monitor board.
    Monitor,
    /// Calendar, notes, clock and weather place-holder.
    Planning,
    /// No widgets at all.
    Empty,
}

impl BoardPreset {
    pub const ALL: [BoardPreset; 5] = [
        BoardPreset::Starter,
        BoardPreset::Focus,
        BoardPreset::Monitor,
        BoardPreset::Planning,
        BoardPreset::Empty,
    ];

    pub fn id(self) -> &'static str {
        match self {
            BoardPreset::Starter => "starter",
            BoardPreset::Focus => "focus",
            BoardPreset::Monitor => "monitor",
            BoardPreset::Planning => "planning",
            BoardPreset::Empty => "empty",
        }
    }

    pub fn from_id(s: &str) -> Option<BoardPreset> {
        BoardPreset::ALL.iter().copied().find(|p| p.id() == s)
    }

    pub fn title(self) -> &'static str {
        match self {
            BoardPreset::Starter => "Starter",
            BoardPreset::Focus => "Focus",
            BoardPreset::Monitor => "System monitor",
            BoardPreset::Planning => "Planning",
            BoardPreset::Empty => "Empty board",
        }
    }

    /// Honest description: names the not-connected kinds a
    /// preset includes instead of implying live data.
    pub fn description(self) -> &'static str {
        match self {
            BoardPreset::Starter => "One of every widget kind",
            BoardPreset::Focus => "Clock, notes and calendar",
            BoardPreset::Monitor => "System, battery, network and clock",
            BoardPreset::Planning => {
                "Calendar, notes, clock and weather (no provider connected yet)"
            }
            BoardPreset::Empty => "Start from a blank board",
        }
    }

    /// (kind, size) pairs in board order.
    pub fn entries(self) -> &'static [(WidgetKind, WidgetSize)] {
        use WidgetKind::*;
        use WidgetSize::*;
        match self {
            BoardPreset::Starter => &[
                (Clock, Large),
                (Calendar, Medium),
                (Weather, Medium),
                (System, Medium),
                (Notes, Medium),
                (Media, Medium),
                (Battery, Small),
                (Network, Small),
            ],
            BoardPreset::Focus => &[(Clock, Large), (Notes, Large), (Calendar, Wide)],
            BoardPreset::Monitor => &[
                (System, Large),
                (Battery, Small),
                (Network, Small),
                (Clock, Medium),
                (Calendar, Medium),
            ],
            BoardPreset::Planning => &[
                (Calendar, Large),
                (Notes, Large),
                (Clock, Medium),
                (Weather, Medium),
            ],
            BoardPreset::Empty => &[],
        }
    }

    /// Build a fresh board from this preset. Configs are the
    /// per-kind defaults: no seeded notes or places.
    pub fn build(self) -> Board {
        let mut board = Board::new();
        for (kind, size) in self.entries() {
            if let Ok(id) = board.add(*kind) {
                let _ = board.resize(id, *size);
            }
        }
        board
    }

    /// Append this preset's widgets to an existing board
    /// (fresh ids, default configs). Returns how many were
    /// added; stops cleanly at the board cap instead of
    /// failing part-way through a preset the user asked for,
    /// and the caller reports the count honestly.
    pub fn append_to(self, board: &mut Board) -> usize {
        let mut added = 0;
        for (kind, size) in self.entries() {
            match board.add(*kind) {
                Ok(id) => {
                    let _ = board.resize(id, *size);
                    added += 1;
                }
                Err(_) => break,
            }
        }
        added
    }
}

/// Replace a board's contents with a preset while keeping
/// the id counter ahead of every id ever used on this board,
/// so restored/undone widgets can never collide with preset
/// widgets. Returns the replaced board (for history).
pub fn replace_with_preset(board: &mut Board, preset: BoardPreset) -> Board {
    let mut fresh = preset.build();
    // Re-key preset widgets above the old counter.
    let base = board.next_id.max(1);
    for (i, w) in fresh.widgets.iter_mut().enumerate() {
        w.id = base.saturating_add(i as u64);
    }
    fresh.next_id = base.saturating_add(fresh.widgets.len() as u64);
    std::mem::replace(board, fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_redo_roundtrip_with_labels() {
        let mut board = Board::starter();
        let original = board.clone();
        let mut history = BoardHistory::new();
        assert!(!history.can_undo());
        let clock = board.widgets[0].id;
        let changed = history.apply(&mut board, "Remove Clock", 100, |b| {
            let _ = b.remove(clock);
        });
        assert!(changed);
        assert_eq!(board.widgets.len(), 7);
        assert_eq!(history.undo_label(), Some("Remove Clock"));
        assert_eq!(
            history.undo(&mut board, 101).as_deref(),
            Some("Remove Clock")
        );
        assert_eq!(board, original);
        assert!(history.can_redo());
        assert_eq!(
            history.redo(&mut board, 102).as_deref(),
            Some("Remove Clock")
        );
        assert_eq!(board.widgets.len(), 7);
        assert!(!history.can_redo());
    }

    #[test]
    fn no_op_mutation_creates_no_undo_step() {
        let mut board = Board::starter();
        let first = board.widgets[0].id;
        let mut history = BoardHistory::new();
        // Moving the first widget earlier is clamped: no change.
        let changed = history.apply(&mut board, "Move widget", 0, |b| {
            let _ = b.move_by(first, -5);
        });
        assert!(!changed);
        assert!(!history.can_undo());
    }

    #[test]
    fn new_edit_discards_redo_future() {
        let mut board = Board::new();
        let mut history = BoardHistory::new();
        history.apply(&mut board, "Add Clock", 0, |b| {
            let _ = b.add(WidgetKind::Clock);
        });
        history.undo(&mut board, 1);
        assert!(history.can_redo());
        history.apply(&mut board, "Add Notes", 10, |b| {
            let _ = b.add(WidgetKind::Notes);
        });
        assert!(!history.can_redo());
        assert_eq!(board.widgets[0].kind, WidgetKind::Notes);
    }

    #[test]
    fn rapid_same_label_burst_coalesces() {
        let mut board = Board::starter();
        let original = board.clone();
        let id = board.widgets[0].id;
        let mut history = BoardHistory::new();
        for i in 0..5 {
            history.apply(&mut board, "Move widget", 100 + i, |b| {
                let _ = b.move_by(id, 1);
            });
        }
        // One undo returns to before the whole burst.
        assert_eq!(history.undo_depth(), 1);
        history.undo(&mut board, 200);
        assert_eq!(board, original);
        // Same label outside the window is a new step.
        let mut board = Board::starter();
        let mut history = BoardHistory::new();
        history.apply(&mut board, "Move widget", 0, |b| {
            let _ = b.move_by(id, 1);
        });
        history.apply(&mut board, "Move widget", 100, |b| {
            let _ = b.move_by(id, 1);
        });
        assert_eq!(history.undo_depth(), 2);
    }

    #[test]
    fn history_depth_is_bounded() {
        let mut board = Board::new();
        let mut history = BoardHistory::new();
        for i in 0..(MAX_HISTORY_DEPTH + 20) {
            // Alternate add/remove so every apply changes.
            if board.widgets.is_empty() {
                history.apply(&mut board, &format!("step {i}"), i as i64 * 10, |b| {
                    let _ = b.add(WidgetKind::Clock);
                });
            } else {
                let id = board.widgets[0].id;
                history.apply(&mut board, &format!("step {i}"), i as i64 * 10, |b| {
                    let _ = b.remove(id);
                });
            }
        }
        assert_eq!(history.undo_depth(), MAX_HISTORY_DEPTH);
    }

    #[test]
    fn labels_are_sanitised_and_defaulted() {
        let mut board = Board::new();
        let mut history = BoardHistory::new();
        history.record(&board, "  \u{202e}\u{7}  ", 0);
        assert_eq!(history.undo_label(), Some("Edit board"));
        board.add(WidgetKind::Clock).unwrap();
        history.record(&board, &"x".repeat(500), 100);
        assert_eq!(
            history.undo_label().unwrap().chars().count(),
            MAX_LABEL_CHARS
        );
    }

    #[test]
    fn selection_repair_after_restore() {
        let board = Board::starter();
        let some = board.widgets[2].id;
        assert_eq!(
            repair_selection_after_restore(&board, Some(some)),
            Some(some)
        );
        assert_eq!(
            repair_selection_after_restore(&board, Some(999_999)),
            Some(board.widgets[0].id)
        );
        assert_eq!(
            repair_selection_after_restore(&Board::new(), Some(some)),
            None
        );
        assert_eq!(
            repair_selection_after_restore(&board, None),
            Some(board.widgets[0].id)
        );
    }

    #[test]
    fn diff_reports_each_change_kind_by_id() {
        let before = Board::starter();
        let mut after = before.clone();
        let removed = after.widgets[7].id;
        after.remove(removed).unwrap();
        let added = after.add(WidgetKind::Clock).unwrap();
        let first = after.widgets[0].id;
        after.move_by(first, 2).unwrap();
        let second = after.widgets[0].id;
        after.resize(second, WidgetSize::Wide).unwrap();
        let third = after.widgets[1].id;
        let mut cfg = after.get(third).unwrap().config.clone();
        cfg.title = "Renamed".into();
        after.configure(third, cfg).unwrap();

        let diff = diff_boards(&before, &after);
        assert_eq!(diff.added, vec![added]);
        assert_eq!(diff.removed, vec![removed]);
        assert!(diff.moved.contains(&first));
        assert!(diff.resized.contains(&second));
        assert!(diff.reconfigured.contains(&third));
        assert!(!diff.is_empty());
        assert!(diff.summary().contains("1 added"));
        assert!(diff.summary().contains("1 removed"));
        // Identical boards: honestly empty.
        let same = diff_boards(&before, &before.clone());
        assert!(same.is_empty());
        assert_eq!(same.summary(), "No changes");
    }

    #[test]
    fn presets_build_append_and_replace() {
        for preset in BoardPreset::ALL {
            assert_eq!(BoardPreset::from_id(preset.id()), Some(preset));
            let board = preset.build();
            assert_eq!(board.widgets.len(), preset.entries().len());
            board.validate().unwrap();
            // No seeded user data in any preset config.
            for w in &board.widgets {
                assert!(w.config.note.is_empty());
                assert!(w.config.todos.is_empty());
                assert!(w.config.location.is_empty());
            }
        }
        assert_eq!(BoardPreset::from_id("nope"), None);

        // Append respects the cap and reports the real count.
        let mut board = Board::new();
        for _ in 0..MAX_WIDGETS - 2 {
            board.add(WidgetKind::Battery).unwrap();
        }
        let added = BoardPreset::Focus.append_to(&mut board);
        assert_eq!(added, 2);
        assert_eq!(board.widgets.len(), MAX_WIDGETS);

        // Replace re-keys ids above the old counter.
        let mut board = Board::starter();
        let old_max = board.widgets.iter().map(|w| w.id).max().unwrap();
        let replaced = replace_with_preset(&mut board, BoardPreset::Focus);
        assert_eq!(replaced.widgets.len(), 8);
        assert_eq!(board.widgets.len(), 3);
        assert!(board.widgets.iter().all(|w| w.id > old_max));
        board.validate().unwrap();
        // And history can bring the old board back.
        let mut history = BoardHistory::new();
        history.record(&replaced, "Apply Focus preset", 0);
        history.undo(&mut board, 1);
        assert_eq!(board.widgets.len(), 8);
    }
}
