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

use crate::*;

const TRASH_VISIBLE: usize = 8;
const TRASH_ROW_H: f32 = 46.0;

/// Pending permanent action awaiting its second confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrashConfirm {
    DeleteSelected,
    EmptyAll,
}

pub(crate) struct TrashDlg {
    pub entries: Vec<crabby_core::TrashEntry>,
    pub selected: usize,
    pub scroll: usize,
    pub confirm: Option<TrashConfirm>,
    /// Status line inside the dialog (last action result).
    pub note: String,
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
        });
        self.focus = Focus::None;
    }

    fn refresh_trash_dlg(&mut self, note: String) {
        let trash = crabby_core::Trash::home();
        if let Some(dlg) = &mut self.trash_dlg {
            dlg.entries = trash
                .entries(crabby_core::TrashSort::DeletedNewest)
                .unwrap_or_default();
            dlg.confirm = None;
            dlg.note = note;
            dlg.clamp();
        }
        self.reload();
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

    fn trash_rect(dlg: &TrashDlg, w: f32, h: f32) -> Rect {
        let bw = 640.0f32.min(w - 40.0);
        let rows = dlg.entries.len().clamp(1, TRASH_VISIBLE) as f32;
        let bh = 96.0 + rows * TRASH_ROW_H + 96.0;
        Rect::new((w - bw) / 2.0, ((h - bh) / 2.0).max(16.0), bw, bh)
    }

    fn trash_row_rect(r: Rect, visible_row: usize) -> Rect {
        Rect::new(
            r.left() + 16.0,
            r.top() + 96.0 + visible_row as f32 * TRASH_ROW_H,
            r.width() - 32.0,
            TRASH_ROW_H - 4.0,
        )
    }

    /// Footer buttons: Restore / Delete forever / Empty / Close.
    fn trash_button_rect(r: Rect, index: usize) -> Rect {
        let bw = (r.width() - 48.0 - 24.0) / 4.0;
        Rect::new(
            r.left() + 24.0 + index as f32 * (bw + 8.0),
            r.bottom() - 84.0,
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
        text.draw(
            p,
            &text.fit(&summary, 12.5, r.width() - 48.0),
            r.left() + 24.0,
            r.top() + 64.0,
            12.5,
            t.text_muted,
        );
        if dlg.entries.is_empty() {
            #[cfg(any(windows, target_os = "macos"))]
            let empty = i18n::t("trashui.empty_os");
            #[cfg(not(any(windows, target_os = "macos")))]
            let empty = i18n::t("trashui.empty");
            text.draw(
                p,
                &text.fit(&empty, 13.0, r.width() - 48.0),
                r.left() + 24.0,
                r.top() + 124.0,
                13.0,
                t.text_muted,
            );
        }
        for visible_row in 0..TRASH_VISIBLE {
            let row = dlg.scroll + visible_row;
            let Some(entry) = dlg.entries.get(row) else { break };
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
            let mut sub = format!(
                "{} · {}",
                entry.item.original_path.display(),
                date
            );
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
            None => dlg.note.clone(),
        };
        if !note.is_empty() {
            let color = if dlg.confirm.is_some() { t.danger } else { t.text_muted };
            text.draw(
                p,
                &text.fit(&note, 12.0, r.width() - 48.0),
                r.left() + 24.0,
                r.bottom() - 96.0 + 14.0,
                12.0,
                color,
            );
        }
        let labels = [
            i18n::t("trashui.restore"),
            i18n::t("trashui.delete_forever"),
            i18n::t("trashui.empty_all"),
            i18n::t("trashui.close"),
        ];
        for (index, label) in labels.iter().enumerate() {
            let rect = Self::trash_button_rect(r, index);
            let armed = (index == 1 && dlg.confirm == Some(TrashConfirm::DeleteSelected))
                || (index == 2 && dlg.confirm == Some(TrashConfirm::EmptyAll));
            p.rounded_rect(rect, 6.0, if armed { t.danger } else { t.control });
            p.border(rect, 6.0, 1.0, t.border);
            let fitted = text.fit(label, 12.5, rect.width() - 12.0);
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
            &i18n::t("trashui.hint"),
            r.left() + 24.0,
            r.bottom() - 20.0,
            11.5,
            t.text_faint,
        );
    }

    pub(crate) fn trash_click(&mut self, x: f32, y: f32, w: f32, h: f32) -> bool {
        let Some(dlg) = &self.trash_dlg else { return false };
        let r = Self::trash_rect(dlg, w, h);
        let pt = Point::new(x, y);
        if !r.contains(pt) {
            self.trash_dlg = None;
            return true;
        }
        for index in 0..4 {
            if Self::trash_button_rect(r, index).contains(pt) {
                match index {
                    0 => self.trash_restore_selected(),
                    1 => self.trash_delete_selected(),
                    2 => self.trash_empty_all(),
                    _ => self.trash_dlg = None,
                }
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

    pub(crate) fn trash_key(&mut self, key: Key, _mods: Modifiers) -> bool {
        if self.trash_dlg.is_none() {
            return false;
        }
        match key {
            Key::Escape => self.trash_dlg = None,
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
                            Key::PageDown => {
                                (dlg.selected + TRASH_VISIBLE).min(count - 1)
                            }
                            Key::Home => 0,
                            _ => count - 1,
                        };
                        dlg.confirm = None;
                        dlg.clamp();
                    }
                }
            }
            Key::Char('r' | 'R') => self.trash_restore_selected(),
            Key::Char('e' | 'E') => self.trash_empty_all(),
            _ => {}
        }
        true
    }
}
