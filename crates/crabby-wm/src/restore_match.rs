//! Session-restore re-matching: the owed half of `persist`.
//!
//! `persist::deserialize_wm` restores the *model* (workspaces,
//! placement, MRU, focus). After a shell/compositor restart
//! the real windows have new host ids, some apps never came
//! back, and new windows appeared that the session never saw.
//! This module plans and applies the reconciliation between a
//! restored model and a live snapshot ([`EwmhSnapshot`] today;
//! any channel that fills the same shape tomorrow):
//!
//! - **matched** — a restored window is the same window as a
//!   live one. Scoring, strongest first: same host id with a
//!   compatible app (ids can be reused after restart, so an id
//!   alone never matches a different app), exact app+title,
//!   exact app with a contained title, and finally app-only
//!   when that app is unique on both sides.
//! - **ambiguous** — the best score ties between two or more
//!   live windows (two identical terminals). Ambiguous
//!   restored windows are *dropped*, not guessed: attaching a
//!   saved placement to the wrong real window is worse than
//!   losing it, and the report names the candidates.
//! - **dropped** — restored windows with no live counterpart
//!   (app did not come back).
//! - **new** — live windows the session never saw; imported
//!   as external windows so nothing real is invisible.
//!
//! Applying keeps the restored workspace/monitor/placement
//! (that is the point of a session) while adopting the live
//! id, title, app and state flags. Floating windows adopt
//! live geometry when present; tiled/snapped windows keep
//! their saved placement and reflow. Focus/MRU/z-order are
//! remapped through the id change and repaired. Planning is
//! pure and separate, so a UI/CLI can show the plan (dry run)
//! before anything is applied. No real window is moved,
//! focused or closed here — this reconciles the model only;
//! pushing placements to the host stays behind the gated
//! control channel.

use crate::ewmh::{EwmhSnapshot, EwmhWindow};
use crate::model::{ExternalWindow, Placement, Window, WindowState, Wm};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchKind {
    /// Same host id and a compatible (equal or empty) app.
    ExactId,
    AppAndTitle,
    AppAndTitleContains,
    /// App unique on both sides; title may have changed.
    AppOnlyUnique,
}

impl MatchKind {
    pub fn label(self) -> &'static str {
        match self {
            MatchKind::ExactId => "same host id",
            MatchKind::AppAndTitle => "app + title",
            MatchKind::AppAndTitleContains => "app + partial title",
            MatchKind::AppOnlyUnique => "unique app",
        }
    }
    fn score(self) -> u32 {
        match self {
            MatchKind::ExactId => 100,
            MatchKind::AppAndTitle => 90,
            MatchKind::AppAndTitleContains => 70,
            MatchKind::AppOnlyUnique => 50,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RestoreMatch {
    pub restored_id: u64,
    pub live_id: u64,
    pub kind: MatchKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AmbiguousMatch {
    pub restored_id: u64,
    pub candidates: Vec<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RestoreMatchPlan {
    pub matches: Vec<RestoreMatch>,
    pub ambiguous: Vec<AmbiguousMatch>,
    /// Restored windows with no live counterpart.
    pub dropped: Vec<u64>,
    /// Live windows the session never saw.
    pub new_live: Vec<u64>,
}

impl RestoreMatchPlan {
    pub fn summary_lines(&self) -> Vec<String> {
        let mut out = vec![format!(
            "restore match: {} matched, {} ambiguous (dropped), {} dropped, {} new live",
            self.matches.len(),
            self.ambiguous.len(),
            self.dropped.len(),
            self.new_live.len()
        )];
        for m in &self.matches {
            out.push(format!(
                "  matched restored {} -> live {} ({})",
                m.restored_id,
                m.live_id,
                m.kind.label()
            ));
        }
        for a in &self.ambiguous {
            out.push(format!(
                "  ambiguous restored {}: candidates {:?} (dropped, not guessed)",
                a.restored_id, a.candidates
            ));
        }
        for id in &self.dropped {
            out.push(format!("  dropped restored {id} (no live window)"));
        }
        for id in &self.new_live {
            out.push(format!("  new live {id} (not in session)"));
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RestoreMatchReport {
    pub matched: usize,
    pub dropped: usize,
    pub ambiguous_dropped: usize,
    pub imported_new: usize,
}

fn norm(s: &str) -> String {
    s.trim().to_lowercase()
}

fn score_pair(
    restored: &Window,
    live: &EwmhWindow,
    restored_app_count: usize,
    live_app_count: usize,
) -> Option<MatchKind> {
    let (rapp, lapp) = (norm(&restored.app), norm(&live.app));
    let app_compatible = rapp.is_empty() || lapp.is_empty() || rapp == lapp;
    if restored.id == live.id && app_compatible && !rapp.is_empty() {
        return Some(MatchKind::ExactId);
    }
    if rapp.is_empty() || rapp != lapp {
        return None;
    }
    let (rtitle, ltitle) = (norm(&restored.title), norm(&live.title));
    if !rtitle.is_empty() && rtitle == ltitle {
        return Some(MatchKind::AppAndTitle);
    }
    if !rtitle.is_empty()
        && !ltitle.is_empty()
        && (ltitle.contains(&rtitle) || rtitle.contains(&ltitle))
    {
        return Some(MatchKind::AppAndTitleContains);
    }
    if restored_app_count == 1 && live_app_count == 1 {
        return Some(MatchKind::AppOnlyUnique);
    }
    None
}

/// Plan the reconciliation. Pure: neither side is mutated.
/// Greedy by score (strongest pairs claim first); a restored
/// window whose best available score ties is ambiguous.
pub fn plan_restore_match(restored: &Wm, live: &EwmhSnapshot) -> RestoreMatchPlan {
    let app_count = |app: &str, restored_side: bool| -> usize {
        let a = norm(app);
        if restored_side {
            restored
                .windows
                .iter()
                .filter(|w| norm(&w.app) == a)
                .count()
        } else {
            live.windows.iter().filter(|w| norm(&w.app) == a).count()
        }
    };
    // All candidate pairs with scores.
    let mut pairs: Vec<(u32, u64, u64, MatchKind)> = Vec::new();
    for r in &restored.windows {
        for l in &live.windows {
            if let Some(kind) = score_pair(r, l, app_count(&r.app, true), app_count(&l.app, false))
            {
                pairs.push((kind.score(), r.id, l.id, kind));
            }
        }
    }
    pairs.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));

    let mut plan = RestoreMatchPlan::default();
    let mut claimed_live: Vec<u64> = Vec::new();
    let mut settled_restored: Vec<u64> = Vec::new();
    // Ambiguity first: for each restored window, if its top
    // score is shared by 2+ live windows, it can never match.
    for r in &restored.windows {
        let mine: Vec<&(u32, u64, u64, MatchKind)> = pairs.iter().filter(|p| p.1 == r.id).collect();
        if let Some(top) = mine.iter().map(|p| p.0).max() {
            let tied: Vec<u64> = mine.iter().filter(|p| p.0 == top).map(|p| p.2).collect();
            if tied.len() > 1 {
                plan.ambiguous.push(AmbiguousMatch {
                    restored_id: r.id,
                    candidates: tied,
                });
                settled_restored.push(r.id);
            }
        }
    }
    for (_, rid, lid, kind) in &pairs {
        if settled_restored.contains(rid) || claimed_live.contains(lid) {
            continue;
        }
        plan.matches.push(RestoreMatch {
            restored_id: *rid,
            live_id: *lid,
            kind: *kind,
        });
        settled_restored.push(*rid);
        claimed_live.push(*lid);
    }
    for r in &restored.windows {
        if !settled_restored.contains(&r.id) {
            plan.dropped.push(r.id);
        }
    }
    for l in &live.windows {
        if !claimed_live.contains(&l.id) {
            plan.new_live.push(l.id);
        }
    }
    plan
}

/// Apply a plan to the restored model in place.
pub fn apply_restore_match(
    restored: &mut Wm,
    live: &EwmhSnapshot,
    plan: &RestoreMatchPlan,
) -> RestoreMatchReport {
    // Drop unmatched/ambiguous restored windows.
    let drop_ids: Vec<u64> = plan
        .dropped
        .iter()
        .copied()
        .chain(plan.ambiguous.iter().map(|a| a.restored_id))
        .collect();
    for id in &drop_ids {
        let _ = restored.close_window(*id);
    }
    // Remap matched ids and adopt live facts. Two passes via
    // a temporary id space so a live id that equals another
    // restored id cannot collide mid-remap.
    let temp_base = restored
        .windows
        .iter()
        .map(|w| w.id)
        .chain(live.windows.iter().map(|w| w.id))
        .max()
        .unwrap_or(0)
        .saturating_add(1_000_000);
    let remap = |wm: &mut Wm, from: u64, to: u64| {
        if let Some(w) = wm.windows.iter_mut().find(|w| w.id == from) {
            w.id = to;
        }
        for list in [&mut wm.mru, &mut wm.z_order] {
            for x in list.iter_mut() {
                if *x == from {
                    *x = to;
                }
            }
        }
        if wm.focused == Some(from) {
            wm.focused = Some(to);
        }
    };
    for (i, m) in plan.matches.iter().enumerate() {
        remap(restored, m.restored_id, temp_base + i as u64);
    }
    for (i, m) in plan.matches.iter().enumerate() {
        remap(restored, temp_base + i as u64, m.live_id);
        if let Some(l) = live.windows.iter().find(|w| w.id == m.live_id) {
            let is_focused = restored.focused == Some(m.live_id);
            if let Some(w) = restored.window_mut(m.live_id) {
                w.title =
                    crate::shell::sanitize_display_text(&l.title, crate::shell::MAX_TITLE_CHARS);
                if !l.app.is_empty() {
                    w.app =
                        crate::shell::sanitize_display_text(&l.app, crate::shell::MAX_APP_CHARS);
                }
                w.sticky = l.desktop.is_none() || w.sticky;
                w.urgent = l.urgent && !is_focused;
                w.always_on_top = l.always_on_top;
                w.state = if l.minimized {
                    WindowState::Minimized
                } else if l.fullscreen {
                    WindowState::Fullscreen
                } else if l.maximized {
                    WindowState::Maximized
                } else if w.state == WindowState::Minimized {
                    WindowState::Normal
                } else {
                    w.state
                };
                if w.placement == Placement::Floating {
                    if let Some(rect) = l.rect {
                        w.rect = rect.sanitized();
                        w.restore_rect = rect.sanitized();
                    }
                }
            }
        }
    }
    // Import new live windows as external windows.
    let monitor = restored.primary_monitor().map(|m| m.id).unwrap_or(0);
    let mut imported = 0;
    for id in &plan.new_live {
        if let Some(l) = live.windows.iter().find(|w| w.id == *id) {
            let workspace = match l.desktop {
                Some(d) => restored
                    .workspaces
                    .get(d)
                    .map(|s| s.id)
                    .unwrap_or_else(|| restored.workspaces[0].id),
                None => restored
                    .primary_monitor()
                    .map(|m| m.workspace)
                    .unwrap_or(restored.workspaces[0].id),
            };
            restored.upsert_external_window(ExternalWindow {
                id: l.id,
                title: l.title.clone(),
                app: l.app.clone(),
                workspace,
                monitor,
                rect: l.rect,
                sticky: l.desktop.is_none(),
                urgent: l.urgent,
                minimized: l.minimized,
                maximized: l.maximized,
                fullscreen: l.fullscreen,
                always_on_top: l.always_on_top,
            });
            imported += 1;
        }
    }
    if let Some(max_id) = restored.windows.iter().map(|w| w.id).max() {
        restored.ensure_next_id_above(max_id);
    }
    // Focus repair: focus must rest on an existing, visible
    // window; otherwise fall to the MRU survivor.
    let focus_ok = restored
        .focused
        .and_then(|id| restored.window(id))
        .is_some_and(|w| restored.is_visible(w));
    if !focus_ok {
        restored.focused = None;
        if let Some(next) = restored
            .mru
            .iter()
            .copied()
            .find(|x| restored.window(*x).is_some_and(|w| restored.is_visible(w)))
        {
            restored.focus(next);
        }
    }
    restored.retile_all();
    RestoreMatchReport {
        matched: plan.matches.len(),
        dropped: plan.dropped.len(),
        ambiguous_dropped: plan.ambiguous.len(),
        imported_new: imported,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{demo_wm, Geo};

    fn live_window(id: u64, app: &str, title: &str) -> EwmhWindow {
        EwmhWindow {
            id,
            title: title.into(),
            app: app.into(),
            desktop: Some(0),
            pid: None,
            rect: Some(Geo::new(10, 10, 800, 600)),
            minimized: false,
            maximized: false,
            fullscreen: false,
            always_on_top: false,
            urgent: false,
            state_atoms: Vec::new(),
        }
    }

    fn snapshot(windows: Vec<EwmhWindow>) -> EwmhSnapshot {
        EwmhSnapshot {
            display: ":0".into(),
            supported: true,
            wm_name: Some("test-wm".into()),
            active_window: None,
            current_desktop: Some(0),
            desktop_count: 4,
            desktop_names: Vec::new(),
            workareas: Vec::new(),
            windows,
        }
    }

    fn restored_with(windows: &[(&str, &str)]) -> (Wm, Vec<u64>) {
        let mut wm = demo_wm();
        // Start from a clean window list on the demo topology.
        let ids: Vec<u64> = wm.windows.iter().map(|w| w.id).collect();
        for id in ids {
            let _ = wm.close_window(id);
        }
        let ws = wm.workspaces[0].id;
        let mon = wm.primary_monitor().unwrap().id;
        let mut out = Vec::new();
        for (app, title) in windows {
            out.push(wm.add_window(title, app, ws, mon).unwrap());
        }
        (wm, out)
    }

    #[test]
    fn matches_by_app_title_and_drops_missing() {
        let (mut wm, ids) = restored_with(&[("editor", "notes.md"), ("chat", "general")]);
        let snap = snapshot(vec![
            live_window(9001, "editor", "notes.md"),
            live_window(9002, "browser", "news"),
        ]);
        let plan = plan_restore_match(&wm, &snap);
        assert_eq!(plan.matches.len(), 1);
        assert_eq!(plan.matches[0].kind, MatchKind::AppAndTitle);
        assert_eq!(plan.dropped, vec![ids[1]]);
        assert_eq!(plan.new_live, vec![9002]);
        let report = apply_restore_match(&mut wm, &snap, &plan);
        assert_eq!(report.matched, 1);
        assert_eq!(report.imported_new, 1);
        assert!(wm.window(9001).is_some());
        assert!(wm.window(9002).is_some(), "new live imported");
        assert!(wm.window(ids[1]).is_none(), "dropped removed");
        assert!(plan.summary_lines()[0].contains("1 matched"));
    }

    #[test]
    fn reused_id_with_different_app_never_matches() {
        let (wm, ids) = restored_with(&[("editor", "notes.md")]);
        // Same numeric id, different app: id reuse after restart.
        let snap = snapshot(vec![live_window(ids[0], "browser", "news")]);
        let plan = plan_restore_match(&wm, &snap);
        assert!(plan.matches.is_empty(), "{plan:?}");
        assert_eq!(plan.dropped, ids);
    }

    #[test]
    fn identical_twins_are_ambiguous_not_guessed() {
        let (mut wm, ids) = restored_with(&[("term", "shell"), ("term", "shell")]);
        let snap = snapshot(vec![
            live_window(9101, "term", "shell"),
            live_window(9102, "term", "shell"),
        ]);
        let plan = plan_restore_match(&wm, &snap);
        assert_eq!(plan.ambiguous.len(), 2, "{plan:?}");
        assert!(plan.matches.is_empty());
        let report = apply_restore_match(&mut wm, &snap, &plan);
        assert_eq!(report.ambiguous_dropped, 2);
        assert_eq!(report.imported_new, 2, "live twins still imported");
        for id in ids {
            assert!(wm.window(id).is_none());
        }
    }

    #[test]
    fn unique_app_matches_despite_title_change_and_keeps_placement() {
        let (mut wm, ids) = restored_with(&[("editor", "old title")]);
        wm.snap(ids[0], crate::model::SnapZone::LeftHalf).unwrap();
        let snap = snapshot(vec![live_window(9201, "editor", "brand new title")]);
        let plan = plan_restore_match(&wm, &snap);
        assert_eq!(plan.matches[0].kind, MatchKind::AppOnlyUnique);
        apply_restore_match(&mut wm, &snap, &plan);
        let w = wm.window(9201).unwrap();
        assert_eq!(w.title, "brand new title");
        assert_eq!(
            w.placement,
            Placement::Snapped(crate::model::SnapZone::LeftHalf),
            "saved placement survives re-match"
        );
    }

    #[test]
    fn empty_live_drops_everything_cleanly() {
        let (mut wm, _ids) = restored_with(&[("editor", "a"), ("chat", "b")]);
        let snap = snapshot(Vec::new());
        let plan = plan_restore_match(&wm, &snap);
        assert_eq!(plan.dropped.len(), 2);
        let report = apply_restore_match(&mut wm, &snap, &plan);
        assert_eq!(report.dropped, 2);
        assert!(wm.windows.is_empty());
        assert_eq!(wm.focused, None);
    }
}
