//! Session persistence + workspace overview for the WM model.
//!
//! The shell could switch workspaces and Alt-Tab, but nothing
//! survived a shell restart: workspace names/layouts, window
//! placement, MRU and focus were rebuilt from scratch. This
//! module serializes the model (workspaces, monitors, windows,
//! focus/MRU/z-order, focus policy, layout config) to a
//! tolerant tab-separated text format and restores it with
//! repair: duplicate ids, dangling workspace/monitor/focus
//! references and garbled lines are dropped or re-homed and
//! reported, never panicked on and never half-applied.
//!
//! Honest limit: this restores the *model*. Real windows are
//! re-matched by the host (EWMH sync / compositor) after
//! restore; a restored window whose app is gone is a model
//! entry the next sync removes, exactly like a stale EWMH row.
//! Window titles/apps are stored because the model needs them;
//! no window contents ever are.

use std::path::Path;

use crate::model::{
    FocusPolicy, Geo, LayoutConfig, LayoutKind, Monitor, Placement, SnapZone, Window,
    WindowState, Wm, Workspace,
};

pub const WM_SESSION_HEADER: &str = "crabby-wm-session\t1";

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '%' => out.push_str("%25"),
            '\t' => out.push_str("%09"),
            '\n' => out.push_str("%0A"),
            '\r' => out.push_str("%0D"),
            _ => out.push(c),
        }
    }
    out
}

fn unesc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v as char);
                i += 3;
                continue;
            }
        }
        let len = s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&s[i..i + len]);
        i += len;
    }
    out
}

fn state_tag(s: WindowState) -> &'static str {
    match s {
        WindowState::Normal => "normal",
        WindowState::Minimized => "minimized",
        WindowState::Maximized => "maximized",
        WindowState::Fullscreen => "fullscreen",
    }
}

fn parse_state(s: &str) -> Option<WindowState> {
    match s {
        "normal" => Some(WindowState::Normal),
        "minimized" => Some(WindowState::Minimized),
        "maximized" => Some(WindowState::Maximized),
        "fullscreen" => Some(WindowState::Fullscreen),
        _ => None,
    }
}

fn zone_tag(z: SnapZone) -> &'static str {
    match z {
        SnapZone::LeftHalf => "left-half",
        SnapZone::RightHalf => "right-half",
        SnapZone::TopHalf => "top-half",
        SnapZone::BottomHalf => "bottom-half",
        SnapZone::TopLeft => "top-left",
        SnapZone::TopRight => "top-right",
        SnapZone::BottomLeft => "bottom-left",
        SnapZone::BottomRight => "bottom-right",
        SnapZone::LeftThird => "left-third",
        SnapZone::CenterThird => "center-third",
        SnapZone::RightThird => "right-third",
        SnapZone::LeftTwoThirds => "left-two-thirds",
        SnapZone::RightTwoThirds => "right-two-thirds",
        SnapZone::Center => "center",
        SnapZone::Maximize => "maximize",
    }
}

fn parse_zone(s: &str) -> Option<SnapZone> {
    Some(match s {
        "left-half" => SnapZone::LeftHalf,
        "right-half" => SnapZone::RightHalf,
        "top-half" => SnapZone::TopHalf,
        "bottom-half" => SnapZone::BottomHalf,
        "top-left" => SnapZone::TopLeft,
        "top-right" => SnapZone::TopRight,
        "bottom-left" => SnapZone::BottomLeft,
        "bottom-right" => SnapZone::BottomRight,
        "left-third" => SnapZone::LeftThird,
        "center-third" => SnapZone::CenterThird,
        "right-third" => SnapZone::RightThird,
        "left-two-thirds" => SnapZone::LeftTwoThirds,
        "right-two-thirds" => SnapZone::RightTwoThirds,
        "center" => SnapZone::Center,
        "maximize" => SnapZone::Maximize,
        _ => return None,
    })
}

fn placement_tag(p: Placement) -> String {
    match p {
        Placement::Tiled => "tiled".into(),
        Placement::Floating => "floating".into(),
        Placement::Snapped(z) => format!("snapped:{}", zone_tag(z)),
    }
}

fn parse_placement(s: &str) -> Option<Placement> {
    match s {
        "tiled" => Some(Placement::Tiled),
        "floating" => Some(Placement::Floating),
        _ => s
            .strip_prefix("snapped:")
            .and_then(parse_zone)
            .map(Placement::Snapped),
    }
}

fn policy_tag(p: FocusPolicy) -> &'static str {
    match p {
        FocusPolicy::ClickToFocus => "click",
        FocusPolicy::FollowsMouse => "follows",
        FocusPolicy::Sloppy => "sloppy",
        FocusPolicy::FollowsMouseDelayed => "delayed",
    }
}

fn parse_policy(s: &str) -> Option<FocusPolicy> {
    match s {
        "click" => Some(FocusPolicy::ClickToFocus),
        "follows" => Some(FocusPolicy::FollowsMouse),
        "sloppy" => Some(FocusPolicy::Sloppy),
        "delayed" => Some(FocusPolicy::FollowsMouseDelayed),
        _ => None,
    }
}

fn geo_fields(g: Geo) -> String {
    format!("{}\t{}\t{}\t{}", g.x, g.y, g.w, g.h)
}

fn parse_geo(parts: &[&str]) -> Option<Geo> {
    if parts.len() != 4 {
        return None;
    }
    Some(Geo::new(
        parts[0].parse().ok()?,
        parts[1].parse().ok()?,
        parts[2].parse().ok()?,
        parts[3].parse().ok()?,
    ))
}

fn bool_tag(b: bool) -> &'static str {
    if b {
        "1"
    } else {
        "0"
    }
}

/// Serialize the whole WM model. Deterministic order
/// (workspaces, monitors, windows, then focus/MRU/z) so a
/// save/load/save cycle is byte-stable.
pub fn serialize_wm(wm: &Wm) -> String {
    let mut out = String::from(WM_SESSION_HEADER);
    out.push('\n');
    out.push_str(&format!(
        "policy\t{}\nlayout\t{}\t{}\t{}\t{}\n",
        policy_tag(wm.focus_policy),
        wm.layout_cfg.gap,
        wm.layout_cfg.outer_gap,
        wm.layout_cfg.master_ratio_milli,
        wm.layout_cfg.master_count
    ));
    for ws in &wm.workspaces {
        out.push_str(&format!(
            "workspace\t{}\t{}\t{}\n",
            ws.id,
            esc(&ws.name),
            ws.layout.label()
        ));
    }
    for m in &wm.monitors {
        out.push_str(&format!(
            "monitor\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            m.id,
            esc(&m.name),
            geo_fields(m.rect),
            geo_fields(m.work_area),
            m.scale_milli,
            bool_tag(m.primary),
            m.workspace
        ));
    }
    for w in &wm.windows {
        out.push_str(&format!(
            "window\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            w.id,
            esc(&w.title),
            esc(&w.app),
            w.workspace,
            w.monitor,
            state_tag(w.state),
            state_tag(w.prev_state),
            placement_tag(w.placement),
            geo_fields(w.rect),
            geo_fields(w.restore_rect),
            w.min_w,
            w.min_h,
            bool_tag(w.always_on_top),
            bool_tag(w.sticky),
            bool_tag(w.urgent)
        ));
    }
    if let Some(f) = wm.focused {
        out.push_str(&format!("focused\t{f}\n"));
    }
    let ids = |v: &[u64]| {
        v.iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",")
    };
    out.push_str(&format!("mru\t{}\nz\t{}\n", ids(&wm.mru), ids(&wm.z_order)));
    out
}

/// What restore had to repair, for the status line / log.
/// Empty means a clean restore.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestoreReport {
    pub dropped_lines: usize,
    pub duplicate_ids: usize,
    pub rehomed_windows: usize,
    pub dropped_refs: usize,
}

impl RestoreReport {
    pub fn is_clean(&self) -> bool {
        *self == RestoreReport::default()
    }
    pub fn summary(&self) -> String {
        if self.is_clean() {
            return "session restored cleanly".into();
        }
        format!(
            "session restored with repairs: {} garbled lines dropped, {} duplicate ids, \
             {} windows re-homed, {} dangling references dropped",
            self.dropped_lines, self.duplicate_ids, self.rehomed_windows, self.dropped_refs
        )
    }
}

/// Restore a WM model from `serialize_wm` text. A missing or
/// foreign header yields a fresh default model plus a report
/// counting the input as dropped (never a half-applied file).
pub fn deserialize_wm(text: &str) -> (Wm, RestoreReport) {
    let mut report = RestoreReport::default();
    let mut lines = text.lines();
    match lines.next() {
        Some(h) if h == WM_SESSION_HEADER => {}
        _ => {
            report.dropped_lines = text.lines().count();
            return (Wm::new(), report);
        }
    }
    let mut wm = Wm::new();
    wm.windows.clear();
    wm.workspaces.clear();
    wm.monitors.clear();
    wm.focused = None;
    wm.mru.clear();
    wm.z_order.clear();

    let mut focused: Option<u64> = None;
    let mut mru: Vec<u64> = Vec::new();
    let mut z: Vec<u64> = Vec::new();

    for line in lines {
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        match parts.first().copied() {
            Some("policy") if parts.len() == 2 => match parse_policy(parts[1]) {
                Some(p) => wm.focus_policy = p,
                None => report.dropped_lines += 1,
            },
            Some("layout") if parts.len() == 5 => {
                let parsed = (
                    parts[1].parse::<i32>(),
                    parts[2].parse::<i32>(),
                    parts[3].parse::<u32>(),
                    parts[4].parse::<usize>(),
                );
                if let (Ok(gap), Ok(outer), Ok(ratio), Ok(count)) = parsed {
                    wm.layout_cfg = LayoutConfig {
                        gap: gap.clamp(0, 64),
                        outer_gap: outer.clamp(0, 64),
                        master_ratio_milli: ratio.clamp(100, 900),
                        master_count: count.clamp(1, 8),
                    };
                } else {
                    report.dropped_lines += 1;
                }
            }
            Some("workspace") if parts.len() == 4 => {
                let (Ok(id), Some(layout)) =
                    (parts[1].parse::<u64>(), LayoutKind::from_label(parts[3]))
                else {
                    report.dropped_lines += 1;
                    continue;
                };
                if wm.workspaces.iter().any(|w| w.id == id) {
                    report.duplicate_ids += 1;
                    continue;
                }
                wm.workspaces.push(Workspace {
                    id,
                    name: unesc(parts[2]),
                    layout,
                });
            }
            Some("monitor") if parts.len() == 14 => {
                let parsed = (
                    parts[1].parse::<u64>(),
                    parse_geo(&parts[3..7]),
                    parse_geo(&parts[7..11]),
                    parts[11].parse::<u32>(),
                    parts[13].parse::<u64>(),
                );
                let (Ok(id), Some(rect), Some(work), Ok(scale), Ok(ws)) = parsed else {
                    report.dropped_lines += 1;
                    continue;
                };
                if wm.monitors.iter().any(|m| m.id == id) {
                    report.duplicate_ids += 1;
                    continue;
                }
                wm.monitors.push(Monitor {
                    id,
                    name: unesc(parts[2]),
                    rect,
                    work_area: work,
                    scale_milli: scale.clamp(250, 4000),
                    primary: parts[12] == "1",
                    workspace: ws,
                });
            }
            Some("window") if parts.len() == 22 => {
                let parsed = (
                    parts[1].parse::<u64>(),
                    parts[4].parse::<u64>(),
                    parts[5].parse::<u64>(),
                    parse_state(parts[6]),
                    parse_state(parts[7]),
                    parse_placement(parts[8]),
                    parse_geo(&parts[9..13]),
                    parse_geo(&parts[13..17]),
                    parts[17].parse::<i32>(),
                    parts[18].parse::<i32>(),
                );
                let (
                    Ok(id),
                    Ok(ws),
                    Ok(mon),
                    Some(state),
                    Some(prev),
                    Some(placement),
                    Some(rect),
                    Some(restore),
                    Ok(min_w),
                    Ok(min_h),
                ) = parsed
                else {
                    report.dropped_lines += 1;
                    continue;
                };
                if wm.windows.iter().any(|w| w.id == id) {
                    report.duplicate_ids += 1;
                    continue;
                }
                wm.windows.push(Window {
                    id,
                    title: unesc(parts[2]),
                    app: unesc(parts[3]),
                    workspace: ws,
                    monitor: mon,
                    state,
                    prev_state: prev,
                    placement,
                    rect,
                    restore_rect: restore,
                    min_w: min_w.max(0),
                    min_h: min_h.max(0),
                    always_on_top: parts[19] == "1",
                    sticky: parts[20] == "1",
                    urgent: parts[21] == "1",
                });
            }
            Some("focused") if parts.len() == 2 => {
                focused = parts[1].parse::<u64>().ok();
                if focused.is_none() {
                    report.dropped_lines += 1;
                }
            }
            Some("mru") if parts.len() == 2 => {
                mru = parse_ids(parts[1]);
            }
            Some("z") if parts.len() == 2 => {
                z = parse_ids(parts[1]);
            }
            _ => report.dropped_lines += 1,
        }
    }

    // Repair: guarantee at least one workspace and monitor.
    if wm.workspaces.is_empty() {
        wm.workspaces.push(Workspace {
            id: 1,
            name: "1".into(),
            layout: LayoutKind::Floating,
        });
        report.rehomed_windows += 1;
    }
    if wm.monitors.is_empty() {
        let ws = wm.workspaces[0].id;
        wm.monitors.push(Monitor {
            id: 2,
            name: "Primary display (model)".into(),
            rect: Geo::new(0, 0, 1920, 1080),
            work_area: Geo::new(0, 0, 1920, 1040),
            scale_milli: 1000,
            primary: true,
            workspace: ws,
        });
        report.rehomed_windows += 1;
    }
    // Exactly one primary monitor.
    let primaries = wm.monitors.iter().filter(|m| m.primary).count();
    if primaries != 1 {
        let mut first = true;
        for m in &mut wm.monitors {
            m.primary = first;
            first = false;
        }
        report.dropped_refs += 1;
    }
    let ws_ids: Vec<u64> = wm.workspaces.iter().map(|w| w.id).collect();
    let mon_ids: Vec<u64> = wm.monitors.iter().map(|m| m.id).collect();
    for m in &mut wm.monitors {
        if !ws_ids.contains(&m.workspace) {
            m.workspace = ws_ids[0];
            report.dropped_refs += 1;
        }
    }
    for w in &mut wm.windows {
        if !ws_ids.contains(&w.workspace) {
            w.workspace = ws_ids[0];
            report.rehomed_windows += 1;
        }
        if !mon_ids.contains(&w.monitor) {
            w.monitor = mon_ids[0];
            report.rehomed_windows += 1;
        }
    }
    let win_ids: Vec<u64> = wm.windows.iter().map(|w| w.id).collect();
    let clean_ids = |ids: Vec<u64>, report: &mut RestoreReport| -> Vec<u64> {
        let mut out: Vec<u64> = Vec::new();
        for id in ids {
            if win_ids.contains(&id) && !out.contains(&id) {
                out.push(id);
            } else {
                report.dropped_refs += 1;
            }
        }
        out
    };
    wm.mru = clean_ids(mru, &mut report);
    wm.z_order = clean_ids(z, &mut report);
    // Every window appears in z-order (append missing on top).
    for id in &win_ids {
        if !wm.z_order.contains(id) {
            wm.z_order.push(*id);
        }
        if !wm.mru.contains(id) {
            wm.mru.push(*id);
        }
    }
    wm.focused = match focused {
        Some(id) if win_ids.contains(&id) => Some(id),
        Some(_) => {
            report.dropped_refs += 1;
            wm.mru.first().copied()
        }
        None => None,
    };
    let max_id = wm
        .windows
        .iter()
        .map(|w| w.id)
        .chain(wm.workspaces.iter().map(|w| w.id))
        .chain(wm.monitors.iter().map(|m| m.id))
        .max()
        .unwrap_or(0);
    wm.ensure_next_id_above(max_id);
    (wm, report)
}

fn parse_ids(s: &str) -> Vec<u64> {
    if s.is_empty() {
        return Vec::new();
    }
    s.split(',').filter_map(|p| p.parse::<u64>().ok()).collect()
}

pub fn save_wm(wm: &Wm, path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serialize_wm(wm))?;
    std::fs::rename(&tmp, path)
}

pub fn load_wm(path: &Path) -> (Wm, RestoreReport) {
    match std::fs::read_to_string(path) {
        Ok(text) => deserialize_wm(&text),
        Err(_) => (Wm::new(), RestoreReport::default()),
    }
}

// ---------- workspace overview + Alt-Tab filtering ----------

/// One workspace card in the Task View / overview surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceCard {
    pub workspace: u64,
    pub name: String,
    pub layout: LayoutKind,
    pub window_count: usize,
    pub urgent_count: usize,
    pub focused_title: Option<String>,
    /// True when a monitor currently shows this workspace.
    pub active: bool,
}

pub fn workspace_overview(wm: &Wm) -> Vec<WorkspaceCard> {
    wm.workspaces
        .iter()
        .map(|ws| {
            let wins = wm.windows_on(ws.id);
            WorkspaceCard {
                workspace: ws.id,
                name: ws.name.clone(),
                layout: ws.layout,
                window_count: wins.len(),
                urgent_count: wins.iter().filter(|w| w.urgent).count(),
                focused_title: wm
                    .focused
                    .and_then(|id| wm.window(id))
                    .filter(|w| w.workspace == ws.id)
                    .map(|w| w.title.clone()),
                active: wm.monitors.iter().any(|m| m.workspace == ws.id),
            }
        })
        .collect()
}

/// Alt-Tab typeahead: filter MRU window ids by title/app
/// substring (case-insensitive), preserving MRU order. An
/// empty query returns the full MRU list.
pub fn alt_tab_filter(wm: &Wm, query: &str) -> Vec<u64> {
    let q = query.trim().to_lowercase();
    wm.mru
        .iter()
        .copied()
        .filter(|id| {
            if q.is_empty() {
                return true;
            }
            match wm.window(*id) {
                Some(w) => {
                    w.title.to_lowercase().contains(&q) || w.app.to_lowercase().contains(&q)
                }
                None => false,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::demo_wm;

    #[test]
    fn session_round_trip_is_byte_stable() {
        let wm = demo_wm();
        let text = serialize_wm(&wm);
        let (back, report) = deserialize_wm(&text);
        assert!(report.is_clean(), "{}", report.summary());
        assert_eq!(serialize_wm(&back), text);
        assert_eq!(back.windows.len(), wm.windows.len());
        assert_eq!(back.focused, wm.focused);
        assert_eq!(back.mru, wm.mru);
    }

    #[test]
    fn restore_repairs_dangling_refs_and_duplicates() {
        let text = format!(
            "{WM_SESSION_HEADER}\n\
             workspace\t10\tCode\tGrid\n\
             workspace\t10\tDupe\tGrid\n\
             monitor\t20\tMain\t0\t0\t1920\t1080\t0\t0\t1920\t1040\t1000\t1\t99\n\
             window\t30\tTerm\txterm\t77\t88\tnormal\tnormal\tfloating\t0\t0\t800\t600\t0\t0\t800\t600\t0\t0\t0\t0\t0\n\
             focused\t12345\n\
             mru\t30,999\n\
             z\t30\n\
             garbled line\n"
        );
        let (wm, report) = deserialize_wm(&text);
        assert_eq!(wm.workspaces.len(), 1);
        assert_eq!(wm.windows.len(), 1);
        assert_eq!(wm.windows[0].workspace, 10);
        assert_eq!(wm.windows[0].monitor, 20);
        assert_eq!(wm.monitors[0].workspace, 10);
        assert_eq!(wm.focused, Some(30));
        assert_eq!(wm.mru, vec![30]);
        assert!(report.duplicate_ids >= 1);
        assert!(report.dropped_lines >= 1);
        assert!(report.rehomed_windows >= 1);
    }

    #[test]
    fn foreign_file_yields_fresh_model() {
        let (wm, report) = deserialize_wm("hello\nworld\n");
        assert_eq!(wm.workspaces.len(), 1);
        assert_eq!(report.dropped_lines, 2);
        let (wm2, _) = deserialize_wm("");
        assert_eq!(wm2.monitors.len(), 1);
    }

    #[test]
    fn restored_ids_do_not_collide_with_new_allocations() {
        let wm = demo_wm();
        let max_before = wm.windows.iter().map(|w| w.id).max().unwrap_or(0);
        let (mut back, _) = deserialize_wm(&serialize_wm(&wm));
        let ws = back.workspaces[0].id;
        let mon = back.monitors[0].id;
        let new_id = back.add_window("New", "app", ws, mon).unwrap();
        assert!(new_id > max_before);
        assert_eq!(back.windows.iter().filter(|w| w.id == new_id).count(), 1);
    }

    #[test]
    fn overview_and_alt_tab_filter() {
        let wm = demo_wm();
        let cards = workspace_overview(&wm);
        assert_eq!(cards.len(), wm.workspaces.len());
        assert!(cards.iter().any(|c| c.active));
        assert_eq!(
            cards.iter().map(|c| c.window_count).sum::<usize>(),
            wm.windows.len()
        );
        let all = alt_tab_filter(&wm, "");
        assert_eq!(all, wm.mru);
        let none = alt_tab_filter(&wm, "zzz-no-such-window");
        assert!(none.is_empty());
        if let Some(first) = wm.mru.first().and_then(|id| wm.window(*id)) {
            let q = first.app.chars().take(2).collect::<String>();
            assert!(alt_tab_filter(&wm, &q).contains(&first.id));
        }
    }
}
