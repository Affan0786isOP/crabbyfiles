//! Trash browser (Explorer surface over core `trash_service`):
//! the place the delete confirmation always promised — items
//! deleted to the freedesktop Trash can be inspected (original
//! location, deletion date, size), restored (unique sibling
//! when the original spot is occupied again), permanently
//! deleted one at a time, or emptied wholesale. Permanent
//! actions need a second confirming press/click; nothing here
//! deletes on first contact. On Windows/macOS deletions go to
//! the OS Recycle Bin/Trash, so this browser states that
//! honestly instead of pretending to list them.
//!
//! Depth (Explorer next9): filter by name/original path
//! (`/` focuses the field), sort cycle (newest/oldest/name/
//! size/path), restore into the current folder, aggregate
//! stats, structural health check with orphan purge, and a
//! 30-day retention prune whose reviewed plan is bound to
//! its core fingerprint — the second press deletes exactly
//! the planned set, never whatever drifted in meanwhile.

use crate::*;

const TRASH_VISIBLE: usize = 6;
/// Button ids in draw/click order (two rows of four).
pub(crate) const TRASH_BUTTONS: [&str; 8] = [
    "restore",
    "restore-here",
    "delete",
    "empty",
    "sort",
    "prune",
    "purge",
    "close",
];
const TRASH_ROW_H: f32 = 46.0;

/// Pending permanent action awaiting its second confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrashConfirm {
    DeleteSelected,
    EmptyAll,
    PruneOld,
    PurgeOrphans,
}

pub(crate) struct TrashDlg {
    pub entries: Vec<crabby_core::TrashEntry>,
    pub selected: usize,
    pub scroll: usize,
    pub confirm: Option<TrashConfirm>,
    /// Status line inside the dialog (last action result).
    pub note: String,
    pub query: TextField,
    pub search_focus: bool,
    pub sort: crabby_core::TrashSort,
    /// Reviewed retention plan awaiting its confirming press.
    pub prune_plan: Option<crabby_core::PrunePlan>,
}

impl TrashDlg {
    fn clamp(&mut self) {
        if self.entries.is_empty() {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        self.selected = self.selected.min(self.entries.len() - 1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + TRASH_VISIBLE {
            self.scroll = self.selected + 1 - TRASH_VISIBLE;
        }
    }

    fn total_bytes(&self) -> u64 {
        self.entries.iter().map(|e| e.size.bytes).sum()
    }
}

impl App {
    /// Open the Trash browser (command palette).
    pub(crate) fn open_trash_browser(&mut self) {
        let trash = crabby_core::Trash::home();
        let entries = trash
            .entries(crabby_core::TrashSort::DeletedNewest)
            .unwrap_or_default();
        self.trash_dlg = Some(TrashDlg {
            entries,
            selected: 0,
            scroll: 0,
            confirm: None,
            note: String::new(),
            query: TextField::new(ui::WidgetId(61), &i18n::t("trashui.search_ph")),
            search_focus: false,
            sort: crabby_core::TrashSort::DeletedNewest,
            prune_plan: None,
        });
        self.focus = Focus::None;
    }

    fn refresh_trash_dlg(&mut self, note: String) {
        let trash = crabby_core::Trash::home();
        if let Some(dlg) = &mut self.trash_dlg {
            dlg.entries = trash
                .search_entries(dlg.query.text(), dlg.sort)
                .unwrap_or_default();
            dlg.confirm = None;
            dlg.prune_plan = None;
            dlg.note = note;
            dlg.clamp();
        }
        self.reload();
    }

    /// Re-list under the current filter/sort without a note.
    fn relist_trash_dlg(&mut self) {
        let trash = crabby_core::Trash::home();
        if let Some(dlg) = &mut self.trash_dlg {
            dlg.entries = trash
                .search_entries(dlg.query.text(), dlg.sort)
                .unwrap_or_default();
            dlg.confirm = None;
            dlg.prune_plan = None;
            dlg.clamp();
        }
    }

    pub(crate) fn trash_text(&mut self, s: &str) -> bool {
        let Some(dlg) = &mut self.trash_dlg else {
            return false;
        };
        if dlg.search_focus {
            dlg.query.insert(s);
            self.relist_trash_dlg();
        }
        true
    }

    pub(crate) fn trash_sort_label(sort: crabby_core::TrashSort) -> String {
        i18n::t(match sort {
            crabby_core::TrashSort::DeletedNewest => "trashui.sort_newest",
            crabby_core::TrashSort::DeletedOldest => "trashui.sort_oldest",
            crabby_core::TrashSort::NameAsc => "trashui.sort_name",
            crabby_core::TrashSort::SizeLargest => "trashui.sort_size",
            crabby_core::TrashSort::OriginalPathAsc => "trashui.sort_path",
        })
    }

    pub(crate) fn trash_button_label(&self, id: &str) -> String {
        match id {
            "restore" => i18n::t("trashui.restore"),
            "restore-here" => i18n::t("trashui.restore_here"),
            "delete" => i18n::t("trashui.delete_forever"),
            "empty" => i18n::t("trashui.empty_all"),
            "sort" => i18n::tf(
                "trashui.sort",
                &[(
                    "sort",
                    &Self::trash_sort_label(
                        self.trash_dlg.as_ref().map(|d| d.sort).unwrap_or_default(),
                    ),
                )],
            ),
            "prune" => i18n::t("trashui.prune"),
            "purge" => i18n::t("trashui.purge"),
            _ => i18n::t("common.close"),
        }
    }

    pub(crate) fn trash_action(&mut self, id: &str) {
        match id {
            "restore" => self.trash_restore_selected(),
            "restore-here" => self.trash_restore_here(),
            "delete" => self.trash_delete_selected(),
            "empty" => self.trash_empty_all(),
            "sort" => {
                if let Some(dlg) = &mut self.trash_dlg {
                    dlg.sort = match dlg.sort {
                        crabby_core::TrashSort::DeletedNewest => {
                            crabby_core::TrashSort::DeletedOldest
                        }
                        crabby_core::TrashSort::DeletedOldest => crabby_core::TrashSort::NameAsc,
                        crabby_core::TrashSort::NameAsc => crabby_core::TrashSort::SizeLargest,
                        crabby_core::TrashSort::SizeLargest => {
                            crabby_core::TrashSort::OriginalPathAsc
                        }
                        crabby_core::TrashSort::OriginalPathAsc => {
                            crabby_core::TrashSort::DeletedNewest
                        }
                    };
                }
                self.relist_trash_dlg();
            }
            "prune" => self.trash_prune_old(),
            "purge" => self.trash_purge_orphans(),
            "health" => self.trash_health_check(),
            _ => self.trash_dlg = None,
        }
    }

    fn trash_restore_here(&mut self) {
        let Some(dlg) = &self.trash_dlg else { return };
        let Some(entry) = dlg.entries.get(dlg.selected) else {
            return;
        };
        let name = entry.item.name.clone();
        let label = entry.item.original_name();
        let dest_dir = self.tab_ref().current.clone();
        let trash = crabby_core::Trash::home();
        match trash.restore_to(&name, &dest_dir) {
            Ok(dest) => {
                let note = i18n::tf(
                    "trashui.restored",
                    &[("name", &label), ("path", &dest.display().to_string())],
                );
                self.tab().status = note.clone();
                self.refresh_trash_dlg(note);
            }
            Err(error) => {
                if let Some(dlg) = &mut self.trash_dlg {
                    dlg.note = i18n::tf(
                        "trashui.failed",
                        &[("name", &label), ("error", &error.to_string())],
                    );
                }
            }
        }
    }

    fn trash_health_check(&mut self) {
        let trash = crabby_core::Trash::home();
        let note = match trash.health() {
            Ok(health) if health.is_clean() => i18n::t("trashui.health_ok"),
            Ok(health) => i18n::tf(
                "trashui.health_bad",
                &[("count", &i18n::fmt_int(health.problem_count() as i64))],
            ),
            Err(error) => error.to_string(),
        };
        if let Some(dlg) = &mut self.trash_dlg {
            dlg.note = note;
            dlg.confirm = None;
        }
    }

    fn trash_prune_old(&mut self) {
        let trash = crabby_core::Trash::home();
        let armed = self
            .trash_dlg
            .as_ref()
            .is_some_and(|d| d.confirm == Some(TrashConfirm::PruneOld));
        if armed {
            let plan = self.trash_dlg.as_mut().and_then(|d| d.prune_plan.take());
            if let Some(plan) = plan {
                let fingerprint = plan.fingerprint();
                match trash.apply_prune(&plan, &fingerprint) {
                    Ok(report) => {
                        let note = i18n::tf(
                            "trashui.pruned",
                            &[("count", &i18n::fmt_int(report.done_count() as i64))],
                        );
                        self.refresh_trash_dlg(note);
                    }
                    Err(error) => {
                        if let Some(dlg) = &mut self.trash_dlg {
                            dlg.confirm = None;
                            dlg.note = error.to_string();
                        }
                    }
                }
            }
            return;
        }
        let policy = crabby_core::RetentionPolicy {
            max_age_days: Some(30),
            ..Default::default()
        };
        match trash.plan_prune(&policy, crabby_core::entry::now_unix()) {
            Ok(plan) if plan.is_empty() => {
                if let Some(dlg) = &mut self.trash_dlg {
                    dlg.note = i18n::t("trashui.prune_none");
                    dlg.confirm = None;
                    dlg.prune_plan = None;
                }
            }
            Ok(plan) => {
                let note = i18n::tf(
                    "trashui.prune_plan",
                    &[
                        ("count", &i18n::fmt_int(plan.candidates.len() as i64)),
                        ("size", &i18n::fmt_size(plan.bytes_to_reclaim)),
                    ],
                );
                if let Some(dlg) = &mut self.trash_dlg {
                    dlg.note = note;
                    dlg.confirm = Some(TrashConfirm::PruneOld);
                    dlg.prune_plan = Some(plan);
                }
            }
            Err(error) => {
                if let Some(dlg) = &mut self.trash_dlg {
                    dlg.note = error.to_string();
                }
            }
        }
    }

    fn trash_purge_orphans(&mut self) {
        let armed = self
            .trash_dlg
            .as_ref()
            .is_some_and(|d| d.confirm == Some(TrashConfirm::PurgeOrphans));
        if !armed {
            if let Some(dlg) = &mut self.trash_dlg {
                dlg.confirm = Some(TrashConfirm::PurgeOrphans);
                dlg.note = i18n::t("trashui.purge_confirm");
            }
            return;
        }
        let trash = crabby_core::Trash::home();
        match trash.purge_orphans() {
            Ok(purge) => {
                let note = i18n::tf(
                    "trashui.purged",
                    &[
                        ("files", &i18n::fmt_int(purge.files_removed as i64)),
                        ("infos", &i18n::fmt_int(purge.infos_removed as i64)),
                    ],
                );
                self.refresh_trash_dlg(note);
            }
            Err(error) => {
                if let Some(dlg) = &mut self.trash_dlg {
                    dlg.confirm = None;
                    dlg.note = error.to_string();
                }
            }
        }
    }

    fn trash_restore_selected(&mut self) {
        let Some(dlg) = &self.trash_dlg else { return };
        let Some(entry) = dlg.entries.get(dlg.selected) else {
            return;
        };
        let name = entry.item.name.clone();
        let label = entry.item.original_name();
        let trash = crabby_core::Trash::home();
        match trash.restore_with(&name, crabby_core::RestorePolicy::UniqueSibling) {
            Ok(dest) => {
                let note = i18n::tf(
                    "trashui.restored",
                    &[("name", &label), ("path", &dest.display().to_string())],
                );
                self.tab().status = note.clone();
                self.refresh_trash_dlg(note);
            }
            Err(error) => {
                if let Some(dlg) = &mut self.trash_dlg {
                    dlg.note = i18n::tf(
                        "trashui.failed",
                        &[("name", &label), ("error", &error.to_string())],
                    );
                }
            }
        }
    }

    fn trash_delete_selected(&mut self) {
        let Some(dlg) = &self.trash_dlg else { return };
        if dlg.confirm != Some(TrashConfirm::DeleteSelected) {
            if let Some(dlg) = &mut self.trash_dlg {
                dlg.confirm = Some(TrashConfirm::DeleteSelected);
            }
            return;
        }
        let Some(entry) = dlg.entries.get(dlg.selected) else {
            return;
        };
        let (name, label) = (entry.item.name.clone(), entry.item.original_name());
        let trash = crabby_core::Trash::home();
        match trash.delete_item(&name) {
            Ok(()) => {
                let note = i18n::tf("trashui.deleted", &[("name", &label)]);
                self.refresh_trash_dlg(note);
            }
            Err(error) => {
                if let Some(dlg) = &mut self.trash_dlg {
                    dlg.confirm = None;
                    dlg.note = i18n::tf(
                        "trashui.failed",
                        &[("name", &label), ("error", &error.to_string())],
                    );
                }
            }
        }
    }

    fn trash_empty_all(&mut self) {
        let Some(dlg) = &self.trash_dlg else { return };
        if dlg.entries.is_empty() {
            return;
        }
        if dlg.confirm != Some(TrashConfirm::EmptyAll) {
            if let Some(dlg) = &mut self.trash_dlg {
                dlg.confirm = Some(TrashConfirm::EmptyAll);
            }
            return;
        }
        let trash = crabby_core::Trash::home();
        match trash.empty() {
            Ok(count) => {
                let note = i18n::tf(
                    "trashui.emptied",
                    &[("count", &i18n::fmt_int(count as i64))],
                );
                self.tab().status = note.clone();
                self.refresh_trash_dlg(note);
            }
            Err(error) => {
                if let Some(dlg) = &mut self.trash_dlg {
                    dlg.confirm = None;
                    dlg.note = error.to_string();
                }
            }
        }
    }

    pub(crate) fn trash_rect(dlg: &TrashDlg, w: f32, h: f32) -> Rect {
        let bw = 700.0f32.min(w - 40.0);
        let rows = dlg.entries.len().clamp(1, TRASH_VISIBLE) as f32;
        let bh = 150.0 + rows * TRASH_ROW_H + 150.0;
        Rect::new((w - bw) / 2.0, ((h - bh) / 2.0).max(16.0), bw, bh)
    }

    pub(crate) fn trash_search_rect(r: Rect) -> Rect {
        Rect::new(r.left() + 24.0, r.top() + 88.0, r.width() - 48.0, 36.0)
    }

    pub(crate) fn trash_row_rect(r: Rect, visible_row: usize) -> Rect {
        Rect::new(
            r.left() + 16.0,
            r.top() + 136.0 + visible_row as f32 * TRASH_ROW_H,
            r.width() - 32.0,
            TRASH_ROW_H - 4.0,
        )
    }

    /// Footer buttons, two rows of four (TRASH_BUTTONS order).
    pub(crate) fn trash_button_rect(r: Rect, index: usize) -> Rect {
        let (row, col) = (index / 4, index % 4);
        let bw = (r.width() - 48.0 - 24.0) / 4.0;
        Rect::new(
            r.left() + 24.0 + col as f32 * (bw + 8.0),
            r.bottom() - 126.0 + row as f32 * 42.0,
            bw,
            34.0,
        )
    }

    pub(crate) fn draw_trash_browser(&self, p: &mut Painter, text: &TextRenderer, w: f32, h: f32) {
        let Some(dlg) = &self.trash_dlg else { return };
        let t = &self.theme;
        p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::from_argb_u32(0x6600_0000));
        let r = Self::trash_rect(dlg, w, h);
        p.shadow(
            r,
            8.0,
            Point::new(0.0, 8.0),
            24.0,
            Color::from_argb_u32(0x3800_0000),
        );
        p.rounded_rect(r, 8.0, t.dialog_surface());
        p.border(r, 8.0, 1.0, t.border);
        text.draw(
            p,
            &i18n::t("trashui.title"),
            r.left() + 24.0,
            r.top() + 40.0,
            18.0,
            t.text,
        );
        let summary = i18n::tf(
            "trashui.summary",
            &[
                ("count", &i18n::fmt_int(dlg.entries.len() as i64)),
                ("size", &i18n::fmt_size(dlg.total_bytes())),
            ],
        );
        let stats = crabby_core::trash_service::stats_of(&dlg.entries);
        let summary = format!(
            "{} · {}",
            summary,
            i18n::tf(
                "trashui.stats",
                &[
                    ("items", &i18n::fmt_int(stats.items as i64)),
                    ("dirs", &i18n::fmt_int(stats.dirs as i64)),
                    ("files", &i18n::fmt_int(stats.total_files as i64)),
                ],
            )
        );
        text.draw(
            p,
            &text.fit(&summary, 12.5, r.width() - 48.0),
            r.left() + 24.0,
            r.top() + 64.0,
            12.5,
            t.text_muted,
        );
        self.draw_field(
            p,
            text,
            Self::trash_search_rect(r),
            &dlg.query,
            dlg.search_focus,
        );
        if dlg.entries.is_empty() {
            #[cfg(any(windows, target_os = "macos"))]
            let empty = i18n::t("trashui.empty_os");
            #[cfg(not(any(windows, target_os = "macos")))]
            let empty = if dlg.query.text().trim().is_empty() {
                i18n::t("trashui.empty")
            } else {
                i18n::t("trashui.no_match")
            };
            text.draw(
                p,
                &text.fit(&empty, 13.0, r.width() - 48.0),
                r.left() + 24.0,
                r.top() + 160.0,
                13.0,
                t.text_muted,
            );
        }
        for visible_row in 0..TRASH_VISIBLE {
            let row = dlg.scroll + visible_row;
            let Some(entry) = dlg.entries.get(row) else {
                break;
            };
            let rect = Self::trash_row_rect(r, visible_row);
            if row == dlg.selected {
                p.rounded_rect(rect, 6.0, t.surface_selected);
                p.border(rect, 6.0, 1.0, t.accent);
            }
            let label = entry.item.original_name();
            let size = i18n::fmt_size(entry.size.bytes);
            let size_w = text.width(&size, 12.0);
            text.draw(
                p,
                &text.fit(&label, 14.0, rect.width() - 32.0 - size_w),
                rect.left() + 16.0,
                rect.top() + 20.0,
                14.0,
                t.text,
            );
            text.draw(
                p,
                &size,
                rect.right() - 16.0 - size_w,
                rect.top() + 20.0,
                12.0,
                t.text_muted,
            );
            let date = entry
                .item
                .deletion_date
                .replace('T', " ")
                .chars()
                .take(16)
                .collect::<String>();
            let mut sub = format!("{} · {}", entry.item.original_path.display(), date);
            if entry.original_occupied {
                sub.push_str(" · ");
                sub.push_str(&i18n::t("trashui.occupied"));
            }
            text.draw(
                p,
                &text.fit(&sub, 11.5, rect.width() - 32.0),
                rect.left() + 16.0,
                rect.top() + 37.0,
                11.5,
                t.text_muted,
            );
        }
        // Note / confirm line.
        let note = match dlg.confirm {
            Some(TrashConfirm::DeleteSelected) => i18n::t("trashui.confirm_delete"),
            Some(TrashConfirm::EmptyAll) => i18n::t("trashui.confirm_empty"),
            Some(TrashConfirm::PruneOld) | Some(TrashConfirm::PurgeOrphans) => dlg.note.clone(),
            None => dlg.note.clone(),
        };
        if !note.is_empty() {
            let color = if dlg.confirm.is_some() {
                t.danger
            } else {
                t.text_muted
            };
            text.draw(
                p,
                &text.fit(&note, 12.0, r.width() - 48.0),
                r.left() + 24.0,
                r.bottom() - 140.0 + 14.0,
                12.0,
                color,
            );
        }
        for (index, id) in TRASH_BUTTONS.iter().enumerate() {
            let label = self.trash_button_label(id);
            let rect = Self::trash_button_rect(r, index);
            let armed = (*id == "delete" && dlg.confirm == Some(TrashConfirm::DeleteSelected))
                || (*id == "empty" && dlg.confirm == Some(TrashConfirm::EmptyAll))
                || (*id == "prune" && dlg.confirm == Some(TrashConfirm::PruneOld))
                || (*id == "purge" && dlg.confirm == Some(TrashConfirm::PurgeOrphans));
            p.rounded_rect(rect, 6.0, if armed { t.danger } else { t.control });
            p.border(rect, 6.0, 1.0, t.border);
            let fitted = text.fit(&label, 12.5, rect.width() - 12.0);
            text.draw(
                p,
                &fitted,
                rect.center().x - text.width(&fitted, 12.5) / 2.0,
                rect.center().y + 4.5,
                12.5,
                if armed { t.accent_text } else { t.text },
            );
        }
        text.draw(
            p,
            &text.fit(&i18n::t("trashui.hint2"), 11.5, r.width() - 48.0),
            r.left() + 24.0,
            r.bottom() - 20.0,
            11.5,
            t.text_faint,
        );
    }

    pub(crate) fn trash_click(&mut self, x: f32, y: f32, w: f32, h: f32) -> bool {
        let Some(dlg) = &self.trash_dlg else {
            return false;
        };
        let r = Self::trash_rect(dlg, w, h);
        let pt = Point::new(x, y);
        if !r.contains(pt) {
            self.trash_dlg = None;
            return true;
        }
        if Self::trash_search_rect(r).contains(pt) {
            if let Some(dlg) = &mut self.trash_dlg {
                dlg.search_focus = true;
            }
            return true;
        }
        for (index, id) in TRASH_BUTTONS.iter().enumerate() {
            if Self::trash_button_rect(r, index).contains(pt) {
                self.trash_action(id);
                return true;
            }
        }
        for visible_row in 0..TRASH_VISIBLE {
            if Self::trash_row_rect(r, visible_row).contains(pt) {
                let row = dlg.scroll + visible_row;
                if row < dlg.entries.len() {
                    if let Some(dlg) = &mut self.trash_dlg {
                        dlg.selected = row;
                        dlg.confirm = None;
                    }
                }
                return true;
            }
        }
        true
    }

    pub(crate) fn trash_key(&mut self, key: Key, mods: Modifiers) -> bool {
        let Some(dlg) = &self.trash_dlg else {
            return false;
        };
        if dlg.search_focus {
            match key {
                Key::Escape => {
                    if let Some(dlg) = &mut self.trash_dlg {
                        dlg.search_focus = false;
                    }
                }
                Key::Enter => {
                    if let Some(dlg) = &mut self.trash_dlg {
                        dlg.search_focus = false;
                    }
                }
                Key::Up | Key::Down => {
                    // Fall through to row selection below by
                    // clearing focus first.
                    if let Some(dlg) = &mut self.trash_dlg {
                        dlg.search_focus = false;
                    }
                    return self.trash_key(key, mods);
                }
                _ => {
                    if let Some(dlg) = &mut self.trash_dlg {
                        Self::edit_field_key(&mut dlg.query, key, mods);
                    }
                    self.relist_trash_dlg();
                }
            }
            return true;
        }
        match key {
            Key::Escape => self.trash_dlg = None,
            Key::Char('/') => {
                if let Some(dlg) = &mut self.trash_dlg {
                    dlg.search_focus = true;
                }
            }
            Key::Enter => self.trash_restore_selected(),
            Key::Delete => self.trash_delete_selected(),
            Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End => {
                if let Some(dlg) = &mut self.trash_dlg {
                    let count = dlg.entries.len();
                    if count > 0 {
                        dlg.selected = match key {
                            Key::Up => dlg.selected.saturating_sub(1),
                            Key::Down => (dlg.selected + 1).min(count - 1),
                            Key::PageUp => dlg.selected.saturating_sub(TRASH_VISIBLE),
                            Key::PageDown => (dlg.selected + TRASH_VISIBLE).min(count - 1),
                            Key::Home => 0,
                            _ => count - 1,
                        };
                        dlg.confirm = None;
                        dlg.clamp();
                    }
                }
            }
            Key::Char('r' | 'R') => self.trash_restore_selected(),
            Key::Char('t' | 'T') => self.trash_restore_here(),
            Key::Char('e' | 'E') => self.trash_empty_all(),
            Key::Char('s' | 'S') => self.trash_action("sort"),
            Key::Char('p' | 'P') => self.trash_prune_old(),
            Key::Char('h' | 'H') => self.trash_health_check(),
            Key::Char('g' | 'G') => self.trash_purge_orphans(),
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trash_dialog_sort_cycle_and_search_focus() {
        let mut app = App::new();
        app.open_trash_browser();
        let first = app.trash_dlg.as_ref().unwrap().sort;
        app.trash_action("sort");
        assert_ne!(app.trash_dlg.as_ref().unwrap().sort, first);
        // '/' focuses the filter; typed text filters, Esc unfocuses
        // before it closes.
        assert!(app.trash_key(Key::Char('/'), Modifiers::NONE));
        assert!(app.trash_dlg.as_ref().unwrap().search_focus);
        assert!(app.trash_text("zzz-no-match"));
        assert!(app.trash_dlg.as_ref().unwrap().entries.is_empty());
        assert!(app.trash_key(Key::Escape, Modifiers::NONE));
        assert!(app.trash_dlg.is_some());
        assert!(app.trash_key(Key::Escape, Modifiers::NONE));
        assert!(app.trash_dlg.is_none());
    }
}
