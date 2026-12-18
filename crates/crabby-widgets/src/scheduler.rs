//! Widget refresh scheduling: per-widget intervals with
//! error backoff, visibility pausing and stale labelling.
//!
//! Widgets each knew their refresh interval and last refresh,
//! but nothing scheduled across the board: a failing provider
//! would be retried every tick, a hidden board kept reading
//! /proc, and stale data looked identical to fresh. This
//! module is the board-level scheduler, clock-injected:
//!
//! - Due widgets refresh in board order, at most
//!   `max_per_tick` per tick (no thundering herd on wake).
//! - Failures back off exponentially (interval x2 per
//!   consecutive failure, capped), success resets.
//! - Hidden board (widgets panel closed / locked) pauses
//!   everything except clock-class widgets the caller marks
//!   always-on; on becoming visible, overdue widgets are due
//!   immediately but still rate-limited per tick.
//! - Staleness is explicit: fresh / stale (missed one
//!   interval) / error (last attempt failed), for honest
//!   card labelling instead of silently old numbers.

use crate::model::{Board, WidgetKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freshness {
    Fresh,
    Stale,
    Error,
    /// Provider-less widget (stub weather/media): nothing to
    /// refresh, never stale, labelled by its own card.
    Static,
}

impl Freshness {
    pub fn label(self) -> &'static str {
        match self {
            Freshness::Fresh => "Up to date",
            Freshness::Stale => "Stale",
            Freshness::Error => "Update failed",
            Freshness::Static => "No live source",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    widget_id: u64,
    kind: WidgetKind,
    interval_secs: Option<u64>,
    last_success: Option<i64>,
    last_attempt: Option<i64>,
    consecutive_failures: u32,
    last_error: Option<String>,
}

impl Entry {
    fn effective_interval(&self) -> Option<u64> {
        let base = self.interval_secs?;
        let shift = self.consecutive_failures.min(5);
        Some(base.saturating_mul(1u64 << shift).min(3600))
    }
    fn due_at(&self) -> Option<i64> {
        let interval = self.effective_interval()? as i64;
        match self.last_attempt {
            None => Some(i64::MIN),
            Some(at) => Some(at + interval),
        }
    }
}

#[derive(Clone, Debug)]
pub struct RefreshScheduler {
    entries: Vec<Entry>,
    pub max_per_tick: usize,
    visible: bool,
}

impl Default for RefreshScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl RefreshScheduler {
    pub fn new() -> Self {
        RefreshScheduler {
            entries: Vec::new(),
            max_per_tick: 4,
            visible: true,
        }
    }

    /// Sync with the board: new widgets enter due immediately,
    /// removed widgets drop out, kind changes reset state.
    pub fn sync_board(&mut self, board: &Board) {
        self.entries.retain(|e| {
            board
                .widgets
                .iter()
                .any(|w| w.id == e.widget_id && w.kind == e.kind)
        });
        for w in &board.widgets {
            if !self.entries.iter().any(|e| e.widget_id == w.id) {
                self.entries.push(Entry {
                    widget_id: w.id,
                    kind: w.kind,
                    interval_secs: w.kind.refresh_interval_secs(),
                    last_success: None,
                    last_attempt: None,
                    consecutive_failures: 0,
                    last_error: None,
                });
            }
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    fn always_on(kind: WidgetKind) -> bool {
        matches!(kind, WidgetKind::Clock | WidgetKind::Calendar)
    }

    /// Widget ids due for refresh at `now`, board order,
    /// capped per tick. Hidden board: only always-on kinds.
    pub fn due(&self, now: i64) -> Vec<u64> {
        let mut out = Vec::new();
        for entry in &self.entries {
            if out.len() >= self.max_per_tick.max(1) {
                break;
            }
            if !self.visible && !Self::always_on(entry.kind) {
                continue;
            }
            if let Some(due_at) = entry.due_at() {
                if now >= due_at {
                    out.push(entry.widget_id);
                }
            }
        }
        out
    }

    pub fn record_success(&mut self, widget_id: u64, now: i64) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.widget_id == widget_id) {
            e.last_success = Some(now);
            e.last_attempt = Some(now);
            e.consecutive_failures = 0;
            e.last_error = None;
        }
    }

    pub fn record_failure(&mut self, widget_id: u64, now: i64, error: &str) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.widget_id == widget_id) {
            e.last_attempt = Some(now);
            e.consecutive_failures = e.consecutive_failures.saturating_add(1);
            e.last_error = Some(error.to_string());
        }
    }

    pub fn freshness(&self, widget_id: u64, now: i64) -> Freshness {
        let Some(e) = self.entries.iter().find(|e| e.widget_id == widget_id) else {
            return Freshness::Static;
        };
        if e.interval_secs.is_none() {
            return Freshness::Static;
        }
        if e.consecutive_failures > 0 {
            return Freshness::Error;
        }
        match (e.last_success, e.interval_secs) {
            (Some(at), Some(interval)) if now - at <= interval as i64 * 2 => Freshness::Fresh,
            (Some(_), _) => Freshness::Stale,
            _ => Freshness::Stale,
        }
    }

    pub fn last_error(&self, widget_id: u64) -> Option<&str> {
        self.entries
            .iter()
            .find(|e| e.widget_id == widget_id)
            .and_then(|e| e.last_error.as_deref())
    }

    /// Seconds until the next widget is due (for the shell's
    /// timer), None when nothing is scheduled.
    pub fn next_due_in(&self, now: i64) -> Option<i64> {
        self.entries
            .iter()
            .filter(|e| self.visible || Self::always_on(e.kind))
            .filter_map(|e| e.due_at())
            .map(|due_at| (due_at - now).max(0))
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Board;

    fn scheduler() -> (Board, RefreshScheduler) {
        let board = Board::starter();
        let mut sched = RefreshScheduler::new();
        sched.sync_board(&board);
        (board, sched)
    }

    #[test]
    fn due_caps_per_tick_and_success_reschedules() {
        let (board, mut sched) = scheduler();
        let due = sched.due(1_000);
        assert!(!due.is_empty());
        assert!(due.len() <= sched.max_per_tick);
        for id in &due {
            sched.record_success(*id, 1_000);
            assert_eq!(sched.freshness(*id, 1_001), Freshness::Fresh);
        }
        // Just-refreshed widgets are not immediately due again.
        let due2 = sched.due(1_000);
        assert!(due2.iter().all(|id| !due.contains(id)));
        let _ = board;
    }

    #[test]
    fn failure_backs_off_and_labels_error() {
        let (board, mut sched) = scheduler();
        let id = sched.due(0)[0];
        sched.record_failure(id, 0, "provider exploded");
        assert_eq!(sched.freshness(id, 1), Freshness::Error);
        assert_eq!(sched.last_error(id), Some("provider exploded"));
        assert!(!sched.due(1).contains(&id), "backoff holds it back");
        sched.record_success(id, 10_000);
        assert_eq!(sched.freshness(id, 10_001), Freshness::Fresh);
        assert_eq!(sched.last_error(id), None);
        let _ = board;
    }

    #[test]
    fn hidden_board_pauses_except_clock_class() {
        let (board, mut sched) = scheduler();
        sched.max_per_tick = 64;
        sched.set_visible(false);
        let due = sched.due(0);
        for id in &due {
            let kind = board.get(*id).unwrap().kind;
            assert!(
                matches!(kind, WidgetKind::Clock | WidgetKind::Calendar),
                "{kind:?} refreshed while hidden"
            );
        }
        sched.set_visible(true);
        assert!(sched.due(0).len() > due.len());
    }

    #[test]
    fn sync_board_drops_removed_and_stale_labelling() {
        let (mut board, mut sched) = scheduler();
        let id = sched.due(0)[0];
        sched.record_success(id, 0);
        assert_eq!(sched.freshness(id, 100_000), Freshness::Stale);
        board.widgets.retain(|w| w.id != id);
        sched.sync_board(&board);
        assert_eq!(sched.freshness(id, 0), Freshness::Static);
        assert!(!sched.due(100_000).contains(&id));
    }
}
