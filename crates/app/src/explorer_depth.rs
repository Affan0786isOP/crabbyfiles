//! Explorer depth surfaces: breadcrumb overflow dropdown, the
//! advanced-search filter bar, and the dual-pane splitter.
//!
//! The models live in crabby-core (`SearchFilters`, session
//! history/closed tabs, rename preview analysis); this module is
//! the polished Explorer-like chrome over them: padded chips with
//! real glyphs, an ellipsis that actually lists the elided parent
//! folders, and a draggable pane splitter. No emoji, no blank
//! glyphs, no telemetry.

use crate::*;
use crabby_core::{KindFilter, ModifiedBucket, SearchFilters, SizeBucket, TypeFilter};

/// Result of fitting breadcrumb segments into the address bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreadcrumbLayout {
    /// Segment indices shown, in order.
    pub visible: Vec<usize>,
    /// Segment indices hidden behind the ellipsis, in order.
    pub elided: Vec<usize>,
}

/// Fit breadcrumb segments (`widths` includes each segment's
/// padding; `sep` is the chevron gap) into `avail`.
///
/// Explorer behavior: keep the root and as many trailing segments
/// as fit, eliding the middle behind one ellipsis. The current
/// (last) segment is never elided; if even root + ellipsis +
/// current cannot fit, root is elided too and only the current
/// folder (plus ellipsis) shows.
pub fn breadcrumb_layout(widths: &[f32], sep: f32, avail: f32) -> BreadcrumbLayout {
    let n = widths.len();
    if n == 0 {
        return BreadcrumbLayout {
            visible: Vec::new(),
            elided: Vec::new(),
        };
    }
    let total: f32 = widths.iter().sum::<f32>() + sep * (n - 1) as f32;
    if total <= avail {
        return BreadcrumbLayout {
            visible: (0..n).collect(),
            elided: Vec::new(),
        };
    }
    const ELLIPSIS_W: f32 = 34.0;
    // Grow the trailing run backwards while root+ellipsis+run fits.
    let mut start = n - 1;
    let mut used = widths[0] + ELLIPSIS_W + widths[n - 1] + sep * 2.0;
    if n > 2 {
        while start > 1 && used + widths[start - 1] + sep <= avail {
            start -= 1;
            used += widths[start] + sep;
        }
    }
    if n == 1 || used > avail {
        // Only the current folder fits (with ellipsis if it has
        // ancestors at all).
        return BreadcrumbLayout {
            visible: vec![n - 1],
            elided: (0..n - 1).collect(),
        };
    }
    let mut visible = vec![0];
    visible.extend(start..n);
    BreadcrumbLayout {
        elided: (1..start).collect(),
        visible,
    }
}

/// Open breadcrumb-overflow dropdown: the elided ancestors.
pub(crate) struct CrumbOverflow {
    pub items: Vec<PathBuf>,
    /// Ellipsis rect the dropdown hangs from.
    pub anchor: Rect,
}

impl CrumbOverflow {
    pub(crate) fn rect(&self, w: f32) -> Rect {
        let bw = 420.0f32.min(w - 24.0);
        let bh = 44.0 + self.items.len() as f32 * 40.0 + 10.0;
        let x = self.anchor.left().min((w - bw - 12.0).max(12.0)).max(12.0);
        Rect::new(x, self.anchor.bottom() + 8.0, bw, bh)
    }
    pub(crate) fn row_at(&self, p: Point, w: f32) -> Option<usize> {
        let r = self.rect(w);
        if !r.contains(p) || p.y < r.top() + 44.0 {
            return None;
        }
        let idx = ((p.y - r.top() - 44.0) / 40.0).floor() as usize;
        (idx < self.items.len()).then_some(idx)
    }
}

/// One clickable chip in the search filter bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterAction {
    Kind(KindFilter),
    Type(TypeFilter),
    Size(SizeBucket),
    Modified(ModifiedBucket),
    Clear,
}

#[derive(Debug, Clone)]
pub struct FilterChip {
    pub rect: Rect,
    pub label: &'static str,
    pub action: FilterAction,
    pub active: bool,
}

/// Filter-bar geometry inside the global-search dialog `r`.
/// Two rows under the query field; fixed chip widths (generous
/// padding, 12.5px labels) so draw and hit-test agree without a
/// text measurer. Returns chips plus group-label positions.
pub fn filter_bar_layout(
    r: Rect,
    filters: &SearchFilters,
) -> (Vec<FilterChip>, Vec<(&'static str, f32, f32)>) {
    let mut chips = Vec::new();
    let mut labels = Vec::new();
    let row = |chips: &mut Vec<FilterChip>,
               labels: &mut Vec<(&'static str, f32, f32)>,
               y: f32,
               groups: &[(
        &'static str,
        f32,
        &[(&'static str, f32, FilterAction, bool)],
    )]| {
        let mut x = r.left() + 20.0;
        for (group, group_w, items) in groups {
            labels.push((*group, x, y + 20.0));
            x += group_w;
            for (label, w, action, active) in *items {
                chips.push(FilterChip {
                    rect: Rect::new(x, y, *w, 30.0),
                    label,
                    action: *action,
                    active: *active,
                });
                x += w + 6.0;
            }
            x += 14.0;
        }
    };
    let f = filters;
    row(
        &mut chips,
        &mut labels,
        r.top() + 104.0,
        &[
            (
                "Kind",
                40.0,
                &[
                    (
                        "All",
                        48.0,
                        FilterAction::Kind(KindFilter::Any),
                        f.kind == KindFilter::Any,
                    ),
                    (
                        "Files",
                        58.0,
                        FilterAction::Kind(KindFilter::Files),
                        f.kind == KindFilter::Files,
                    ),
                    (
                        "Folders",
                        72.0,
                        FilterAction::Kind(KindFilter::Folders),
                        f.kind == KindFilter::Folders,
                    ),
                ],
            ),
            (
                "Type",
                40.0,
                &[
                    (
                        "Any",
                        48.0,
                        FilterAction::Type(TypeFilter::Any),
                        f.file_type == TypeFilter::Any,
                    ),
                    (
                        "Documents",
                        92.0,
                        FilterAction::Type(TypeFilter::Documents),
                        f.file_type == TypeFilter::Documents,
                    ),
                    (
                        "Images",
                        68.0,
                        FilterAction::Type(TypeFilter::Images),
                        f.file_type == TypeFilter::Images,
                    ),
                    (
                        "Media",
                        60.0,
                        FilterAction::Type(TypeFilter::Media),
                        f.file_type == TypeFilter::Media,
                    ),
                    (
                        "Code",
                        54.0,
                        FilterAction::Type(TypeFilter::Code),
                        f.file_type == TypeFilter::Code,
                    ),
                    (
                        "Archives",
                        80.0,
                        FilterAction::Type(TypeFilter::Archives),
                        f.file_type == TypeFilter::Archives,
                    ),
                ],
            ),
        ],
    );
    row(
        &mut chips,
        &mut labels,
        r.top() + 140.0,
        &[
            (
                "Size",
                40.0,
                &[
                    (
                        "Any",
                        48.0,
                        FilterAction::Size(SizeBucket::Any),
                        f.size == SizeBucket::Any,
                    ),
                    (
                        "< 1 MB",
                        64.0,
                        FilterAction::Size(SizeBucket::Small),
                        f.size == SizeBucket::Small,
                    ),
                    (
                        "1–100 MB",
                        84.0,
                        FilterAction::Size(SizeBucket::Medium),
                        f.size == SizeBucket::Medium,
                    ),
                    (
                        "> 100 MB",
                        80.0,
                        FilterAction::Size(SizeBucket::Large),
                        f.size == SizeBucket::Large,
                    ),
                ],
            ),
            (
                "Modified",
                66.0,
                &[
                    (
                        "Any",
                        48.0,
                        FilterAction::Modified(ModifiedBucket::Any),
                        f.modified == ModifiedBucket::Any,
                    ),
                    (
                        "Today",
                        62.0,
                        FilterAction::Modified(ModifiedBucket::Today),
                        f.modified == ModifiedBucket::Today,
                    ),
                    (
                        "7 days",
                        66.0,
                        FilterAction::Modified(ModifiedBucket::Week),
                        f.modified == ModifiedBucket::Week,
                    ),
                    (
                        "30 days",
                        72.0,
                        FilterAction::Modified(ModifiedBucket::Month),
                        f.modified == ModifiedBucket::Month,
                    ),
                    (
                        "Year",
                        54.0,
                        FilterAction::Modified(ModifiedBucket::Year),
                        f.modified == ModifiedBucket::Year,
                    ),
                ],
            ),
        ],
    );
    if filters.is_active() {
        chips.push(FilterChip {
            rect: Rect::new(r.right() - 96.0, r.top() + 140.0, 76.0, 30.0),
            label: "Clear all",
            action: FilterAction::Clear,
            active: false,
        });
    }
    (chips, labels)
}

/// Apply a chip click to a filter set: clicking the active facet
/// again toggles it back to Any (Explorer filter-chip behavior).
pub fn apply_filter_action(filters: &mut SearchFilters, action: FilterAction) {
    match action {
        FilterAction::Kind(v) => {
            filters.kind = if filters.kind == v && v != KindFilter::Any {
                KindFilter::Any
            } else {
                v
            }
        }
        FilterAction::Type(v) => {
            filters.file_type = if filters.file_type == v && v != TypeFilter::Any {
                TypeFilter::Any
            } else {
                v
            }
        }
        FilterAction::Size(v) => {
            filters.size = if filters.size == v && v != SizeBucket::Any {
                SizeBucket::Any
            } else {
                v
            }
        }
        FilterAction::Modified(v) => {
            filters.modified = if filters.modified == v && v != ModifiedBucket::Any {
                ModifiedBucket::Any
            } else {
                v
            }
        }
        FilterAction::Clear => filters.clear(),
    }
}

/// Dual-pane splitter: clamp a drag position to a sane ratio.
pub fn dual_split_from_x(x: f32, left: f32, right: f32) -> f32 {
    if right <= left {
        return 0.5;
    }
    ((x - left) / (right - left)).clamp(0.25, 0.75)
}

impl App {
    /// Draw one padded filter chip (shared by search bar and the
    /// batch-rename case selector).
    pub(crate) fn draw_chip(
        &self,
        p: &mut Painter,
        text: &TextRenderer,
        rect: Rect,
        label: &str,
        active: bool,
        hover_key: String,
    ) {
        let t = &self.theme;
        if active {
            p.rounded_rect(rect, 8.0, t.accent);
        } else {
            p.rounded_rect(rect, 8.0, t.control);
            p.border(rect, 8.0, 1.0, t.border);
            self.draw_hover(p, rect, 8.0, hover_key, rect.contains(self.hover));
        }
        let tw = text.width(label, 12.5);
        text.draw(
            p,
            label,
            rect.center().x - tw / 2.0,
            rect.center().y + 4.5,
            12.5,
            if active { t.accent_text } else { t.text },
        );
    }

    /// Advanced-search filter bar inside the global-search dialog.
    pub(crate) fn draw_filter_bar(&self, p: &mut Painter, text: &TextRenderer, r: Rect) {
        let Some(global) = &self.global else { return };
        let filters = SearchFilters::from_query(global.field.text());
        let (chips, labels) = filter_bar_layout(r, &filters);
        for (label, x, baseline) in labels {
            text.draw(p, label, x, baseline, 11.5, self.theme.text_muted);
        }
        for chip in chips {
            self.draw_chip(
                p,
                text,
                chip.rect,
                chip.label,
                chip.active,
                format!("filter:{}", chip.label),
            );
        }
    }

    /// Click in the filter bar; returns true when a chip was hit.
    pub(crate) fn filter_bar_click(&mut self, x: f32, y: f32, w: f32, h: f32) -> bool {
        let Some(global) = &self.global else {
            return false;
        };
        let r = Self::global_rect(w, h);
        let mut filters = SearchFilters::from_query(global.field.text());
        let (chips, _) = filter_bar_layout(r, &filters);
        let pt = Point::new(x, y);
        let Some(chip) = chips.into_iter().find(|c| c.rect.contains(pt)) else {
            return false;
        };
        apply_filter_action(&mut filters, chip.action);
        if let Some(global) = &mut self.global {
            let query = filters.apply_to_query(global.field.text());
            global.field.set_text(query);
            global.sel = 0;
        }
        self.run_global_query();
        true
    }

    /// Breadcrumb-overflow dropdown (elided parent folders).
    pub(crate) fn draw_crumb_overflow(&self, p: &mut Painter, text: &TextRenderer, w: f32) {
        let Some(overflow) = &self.crumb_overflow else {
            return;
        };
        let t = &self.theme;
        let r = overflow.rect(w);
        p.shadow(
            r,
            14.0,
            Point::new(0.0, 8.0),
            28.0,
            Color::from_argb_u32(0x4400_0000),
        );
        p.rounded_rect(r, 14.0, t.dialog_surface());
        p.border(r, 14.0, 1.0, t.border);
        crate::icons::glyph(
            p,
            Rect::new(r.left() + 16.0, r.top() + 12.0, 18.0, 18.0),
            crate::icons::Glyph::Up,
            t.accent,
        );
        text.draw(
            p,
            "Parent folders",
            r.left() + 42.0,
            r.top() + 27.0,
            13.5,
            t.text,
        );
        let hint = "Click to jump";
        let hw = text.width(hint, 11.5);
        text.draw(
            p,
            hint,
            r.right() - 16.0 - hw,
            r.top() + 27.0,
            11.5,
            t.text_muted,
        );
        p.fill_rect(
            Rect::new(r.left() + 14.0, r.top() + 42.0, r.width() - 28.0, 1.0),
            t.border,
        );
        for (i, path) in overflow.items.iter().enumerate() {
            let row = Rect::new(
                r.left() + 8.0,
                r.top() + 46.0 + i as f32 * 40.0,
                r.width() - 16.0,
                38.0,
            );
            self.draw_hover(
                p,
                row,
                9.0,
                format!("crumb-overflow:{i}"),
                row.contains(self.hover),
            );
            crate::icons::entry(
                p,
                Rect::new(row.left() + 10.0, row.top() + 6.0, 26.0, 26.0),
                crabby_core::Kind::Folder,
                true,
                t,
            );
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            text.draw(
                p,
                &text.fit(&name, 13.5, row.width() - 150.0),
                row.left() + 46.0,
                row.top() + 18.0,
                13.5,
                t.text,
            );
            text.draw(
                p,
                &text.fit(&path.display().to_string(), 11.5, row.width() - 150.0),
                row.left() + 46.0,
                row.top() + 33.0,
                11.5,
                t.text_muted,
            );
            crate::icons::glyph(
                p,
                Rect::new(row.right() - 26.0, row.center().y - 7.0, 14.0, 14.0),
                crate::icons::Glyph::ChevronRight,
                t.text_faint,
            );
        }
    }

    /// Click handling for the overflow dropdown; true = consumed.
    pub(crate) fn crumb_overflow_click(&mut self, x: f32, y: f32, w: f32) -> bool {
        let Some(overflow) = &self.crumb_overflow else {
            return false;
        };
        let row = overflow.row_at(Point::new(x, y), w);
        let target = row.and_then(|i| overflow.items.get(i).cloned());
        self.crumb_overflow = None;
        if let Some(path) = target {
            self.navigate(path);
        }
        true
    }

    /// Reopen the most recently closed tab (Ctrl+Shift+T),
    /// restoring its folder, history, pin, and title.
    pub(crate) fn reopen_closed_tab(&mut self) {
        let Some(mut closed) = self.closed_tabs.pop() else {
            self.tab().status = "No closed tabs to reopen".into();
            return;
        };
        closed.normalize();
        let title = closed
            .title
            .clone()
            .unwrap_or_else(|| closed.path.display().to_string());
        let id = self.tabs.open(&title);
        self.tabs.set_pinned(id, closed.pinned);
        let mut state = TabState::new(closed.path.clone());
        state.history = closed.history;
        state.hist_idx = closed.hist_idx;
        self.states.insert(id, state);
        self.search.set_text("");
        self.reload();
        self.sync_address();
        self.focus = Focus::None;
        self.tab().status = format!("Reopened {}", closed.path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breadcrumb_layout_keeps_root_and_trailing() {
        // All fit.
        let l = breadcrumb_layout(&[60.0, 80.0, 90.0], 10.0, 300.0);
        assert_eq!(l.visible, [0, 1, 2]);
        assert!(l.elided.is_empty());
        // Middle elided: root + last two.
        let l = breadcrumb_layout(&[50.0, 90.0, 90.0, 90.0, 90.0], 10.0, 320.0);
        assert_eq!(l.visible, [0, 3, 4]);
        assert_eq!(l.elided, [1, 2]);
        // Very narrow: only current, everything else elided.
        let l = breadcrumb_layout(&[80.0, 90.0, 90.0], 10.0, 120.0);
        assert_eq!(l.visible, [2]);
        assert_eq!(l.elided, [0, 1]);
        // Single segment wider than the bar still shows (truncated
        // by the caller), nothing elided.
        let l = breadcrumb_layout(&[400.0], 10.0, 200.0);
        assert_eq!(l.visible, [0]);
        assert!(l.elided.is_empty());
        assert!(breadcrumb_layout(&[], 10.0, 200.0).visible.is_empty());
    }

    #[test]
    fn filter_bar_layout_fits_dialog_and_toggles() {
        let r = Rect::new(100.0, 50.0, 880.0, 600.0);
        let mut filters = SearchFilters {
            kind: KindFilter::Files,
            file_type: TypeFilter::Documents,
            ..Default::default()
        };
        let (chips, labels) = filter_bar_layout(r, &filters);
        assert_eq!(labels.len(), 4);
        // Every chip inside the dialog with padding to spare.
        for chip in &chips {
            assert!(chip.rect.left() >= r.left() + 16.0, "{chip:?}");
            assert!(chip.rect.right() <= r.right() - 16.0, "{chip:?}");
            assert!(chip.rect.height() >= 28.0);
        }
        assert!(chips.iter().any(|c| c.action == FilterAction::Clear));
        // Clicking the active facet toggles it off; Clear resets.
        apply_filter_action(&mut filters, FilterAction::Kind(KindFilter::Files));
        assert_eq!(filters.kind, KindFilter::Any);
        apply_filter_action(&mut filters, FilterAction::Clear);
        assert!(!filters.is_active());
        let (chips, _) = filter_bar_layout(r, &filters);
        assert!(!chips.iter().any(|c| c.action == FilterAction::Clear));
    }

    #[test]
    fn dual_split_clamps() {
        assert_eq!(dual_split_from_x(500.0, 0.0, 1000.0), 0.5);
        assert_eq!(dual_split_from_x(0.0, 0.0, 1000.0), 0.25);
        assert_eq!(dual_split_from_x(1000.0, 0.0, 1000.0), 0.75);
        assert_eq!(dual_split_from_x(10.0, 100.0, 100.0), 0.5);
    }
}

/// Headless screenshot render (`CRABBY_RENDER=<path.ppm>
/// CRABBY_RENDER_SCENE=<scene> CRABBY_THEME=light|dark|glass`),
/// following the other Crabby apps' `--render` convention. Seeds a
/// deterministic explorer state over `EXPLORER_START_DIR` (a demo
/// tree) and paints one real frame through the CPU rasterizer.
/// Returns false when the scene name is unknown.
pub(crate) fn render_scene(out: &Path, scene: &str, theme_name: &str) -> bool {
    let mut app = App::new();
    app.wizard = None;
    app.preview_open = false;
    // Deterministic start regardless of persisted settings: the
    // dual-pane scene opts back in explicitly.
    app.dual = false;
    app.pane_b = None;
    app.active_pane = 0;
    app.settings.dual = false;
    app.view = ViewMode::List;
    app.settings.theme_pref = match theme_name {
        "dark" | "high-contrast" => crate::settings::ThemePref::Dark,
        "glass" => crate::settings::ThemePref::Glass,
        _ => crate::settings::ThemePref::Light,
    };
    // Accessibility screenshot variants: deterministic settings
    // regardless of the persisted record.
    app.settings.high_contrast = theme_name == "high-contrast";
    app.settings.focus_highlight = theme_name == "high-contrast";
    app.settings.reduce_motion = true;
    if theme_name == "large-text" {
        app.settings.text_scale_pct = 150;
    }
    app.theme = app.settings.theme();
    app.sync_a11y_surface();
    app.apply_reduce_motion();
    // Reload the main pane after the dual reset above (a persisted
    // dual setting may have loaded pane B instead) and clear the
    // stale "dual pane on" status.
    app.reload();
    app.wait_for_load(Duration::from_secs(5));
    app.tab().status.clear();
    // Let the background index settle so status text is stable.
    let started = Instant::now();
    while app.index.is_none() && started.elapsed() < Duration::from_secs(10) {
        app.poll_index();
        std::thread::sleep(Duration::from_millis(10));
    }
    let root = app.tab_ref().current.clone();
    let text = TextRenderer {
        font: load_font(),
        mono: load_mono_font(),
        cache: RefCell::new(HashMap::new()),
        mono_cache: RefCell::new(HashMap::new()),
        width_cache: RefCell::new(HashMap::new()),
        ascii_ok: RefCell::new(None),
        fallback: RefCell::new(None),
        glyph_cache: RefCell::new(HashMap::new()),
    };
    let (w, h) = (1280.0f32, 820.0f32);
    app.win_w = w;
    match scene {
        "explorer-home" => {
            // The everyday list view: preview pane open, one file
            // selected so the selected row + preview card show.
            // Prefer an image entry (richer preview) when present.
            app.preview_open = true;
            let pick = (0..app.tab_ref().visible.len())
                .filter_map(|vi| app.visible_entry(vi).cloned())
                .filter(|e| !e.is_dir)
                .max_by_key(|e| e.name.to_lowercase().contains("mockup"));
            if let Some(entry) = pick {
                app.tab().selected = HashSet::from([entry.path]);
                app.ensure_preview();
                let started = Instant::now();
                while app.preview_cache.borrow().is_none()
                    && started.elapsed() < Duration::from_secs(5)
                {
                    app.poll_thumbs();
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        "search-filters" => {
            // Wait for the background index (CRABBY_INDEX_ROOT).
            let started = Instant::now();
            while app.index.is_none() && started.elapsed() < Duration::from_secs(10) {
                app.poll_index();
                std::thread::sleep(Duration::from_millis(10));
            }
            let filters = SearchFilters {
                kind: KindFilter::Files,
                file_type: TypeFilter::Documents,
                size: SizeBucket::Any,
                modified: ModifiedBucket::Week,
            };
            app.open_global_search(Some(filters.apply_to_query("report")));
        }
        "batch-rename" => {
            app.navigate(root.join("batch-demo"));
            app.wait_for_load(Duration::from_secs(5));
            let paths: Vec<PathBuf> = app
                .tab_ref()
                .visible
                .iter()
                .filter_map(|&i| app.tab_ref().entries.get(i))
                .map(|e| e.path.clone())
                .collect();
            app.tab().selected = paths.into_iter().collect();
            app.open_batch();
            if let Some(batch) = &mut app.batch {
                batch.field.set_text("{name}.{ext}");
                batch.find.set_text("draft");
                batch.replace.set_text("final");
                batch.case = crabby_core::RenameCase::Title;
            }
        }
        "breadcrumb-overflow" => {
            app.navigate(
                root.join("Projects")
                    .join("CrabbyFiles")
                    .join("Design")
                    .join("Explorer")
                    .join("Screenshots")
                    .join("2026")
                    .join("December"),
            );
            app.wait_for_load(Duration::from_secs(5));
            let items = app.breadcrumb_elided(&text, w);
            if let Some((anchor, _, _)) = app
                .breadcrumb_rects(&text, w)
                .into_iter()
                .find(|(_, _, label)| label == "…")
            {
                app.crumb_overflow = Some(CrumbOverflow { items, anchor });
            }
        }
        "dual-pane" => {
            if !app.dual {
                app.toggle_dual();
            }
            app.dual_split = 0.58;
            app.pane_b = Some(TabState::new(root.join("Archive")));
            app.active_pane = 1;
            app.reload();
            app.wait_for_load(Duration::from_secs(5));
            app.active_pane = 0;
            app.reload();
            app.wait_for_load(Duration::from_secs(5));
            if let Some(first) = app.visible_entry(0).cloned() {
                app.tab().selected = HashSet::from([first.path]);
            }
        }
        "columns" => {
            app.navigate(root.join("Projects").join("CrabbyFiles").join("Design"));
            app.wait_for_load(Duration::from_secs(5));
            app.apply_view(ViewMode::Columns, false);
            app.sync_columns();
        }
        "session-restore" => {
            let mut session = crabby_core::Session::default();
            for (name, pinned) in [
                ("Projects", true),
                ("Documents", false),
                ("Downloads", false),
                ("Pictures", false),
            ] {
                let mut tab = crabby_core::TabState::new(root.join(name));
                tab.title = Some(name.into());
                tab.pinned = pinned;
                session.tabs.push(tab);
            }
            session.closed_tabs = vec![
                crabby_core::TabState::new(root.join("Archive")),
                crabby_core::TabState::new(root.join("Music")),
            ];
            app.crash_prompt = Some(crate::crash::CrashPrompt {
                session,
                crash_log: None,
            });
        }
        "a11y-focus" => {
            // Keyboard focus on the search field via its Alt+E
            // access key, first row selected: the focus ring,
            // selection and status bar are the shot.
            if let Some(first) = app.visible_entry(0).cloned() {
                app.tab().selected = HashSet::from([first.path]);
            }
            app.handle_access_key('e', w, h);
            app.tab().status = "Keyboard focus: Search (Alt+E)".to_string();
        }
        _ => return false,
    }
    let mut fb = Framebuffer::new(w as u32, h as u32);
    {
        let mut painter = Painter::new(&mut fb);
        app.draw(&mut painter, w, h, &text);
    }
    let mut ppm = format!("P6\n{} {}\n255\n", w as u32, h as u32).into_bytes();
    for px in fb.pixels() {
        ppm.push((px >> 16) as u8);
        ppm.push((px >> 8) as u8);
        ppm.push(*px as u8);
    }
    std::fs::write(out, ppm).is_ok()
}
