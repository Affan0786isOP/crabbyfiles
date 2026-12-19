//! This PC / volumes dialog (Explorer surface over core `volumes`):
//! every mounted drive with kind, filesystem, and an Explorer-style
//! capacity bar (red under 10% free), grouped devices-first then
//! network locations. Enter opens the volume; E ejects removable /
//! optical media or unmounts other non-system volumes, behind a
//! second confirming press, by running the core plan's argv
//! directly (never through a shell). System volume refuses.

use crate::*;

const VOL_VISIBLE: usize = 7;
const VOL_ROW_H: f32 = 52.0;

pub(crate) struct VolumesDlg {
    pub volumes: Vec<crabby_core::Volume>,
    pub selected: usize,
    pub scroll: usize,
    /// Eject/unmount armed for the selected row, awaiting confirm.
    pub confirm_eject: bool,
    pub note: String,
}

impl VolumesDlg {
    fn clamp(&mut self) {
        if self.volumes.is_empty() {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        self.selected = self.selected.min(self.volumes.len() - 1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + VOL_VISIBLE {
            self.scroll = self.selected + 1 - VOL_VISIBLE;
        }
    }
}

impl App {
    /// Open the This PC volumes dialog (command palette).
    pub(crate) fn open_volumes(&mut self) {
        self.volumes_dlg = Some(VolumesDlg {
            volumes: crabby_core::enumerate_volumes(),
            selected: 0,
            scroll: 0,
            confirm_eject: false,
            note: String::new(),
        });
        self.focus = Focus::None;
    }

    fn volumes_open_selected(&mut self) {
        let Some(dlg) = &self.volumes_dlg else { return };
        let Some(volume) = dlg.volumes.get(dlg.selected) else {
            return;
        };
        let path = volume.mount_point.clone();
        self.volumes_dlg = None;
        self.navigate(path);
    }

    fn volumes_eject_selected(&mut self) {
        let Some(dlg) = &self.volumes_dlg else { return };
        let Some(volume) = dlg.volumes.get(dlg.selected) else {
            return;
        };
        // Ejectable media ejects; other non-system volumes unmount.
        let plan = if volume.kind.ejectable() {
            crabby_core::eject_plan(volume)
        } else {
            crabby_core::unmount_plan(volume)
        };
        let plan = match plan {
            Ok(plan) => plan,
            Err(refusal) => {
                if let Some(dlg) = &mut self.volumes_dlg {
                    dlg.note = refusal.to_string();
                    dlg.confirm_eject = false;
                }
                return;
            }
        };
        if !dlg.confirm_eject {
            if let Some(dlg) = &mut self.volumes_dlg {
                dlg.confirm_eject = true;
            }
            return;
        }
        let name = volume.display_name();
        let result = std::process::Command::new(&plan.argv[0])
            .args(&plan.argv[1..])
            .output();
        let note = match result {
            Ok(output) if output.status.success() => i18n::tf("volui.ejected", &[("name", &name)]),
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let first = stderr.lines().next().unwrap_or("").trim().to_string();
                i18n::tf("volui.failed", &[("name", &name), ("error", &first)])
            }
            Err(error) => i18n::tf(
                "volui.failed",
                &[("name", &name), ("error", &error.to_string())],
            ),
        };
        if let Some(dlg) = &mut self.volumes_dlg {
            dlg.volumes = crabby_core::enumerate_volumes();
            dlg.confirm_eject = false;
            dlg.note = note;
            dlg.clamp();
        }
        self.reload();
    }

    fn volumes_rect(dlg: &VolumesDlg, w: f32, h: f32) -> Rect {
        let bw = 680.0f32.min(w - 40.0);
        let rows = dlg.volumes.len().clamp(1, VOL_VISIBLE) as f32;
        let bh = 96.0 + rows * VOL_ROW_H + 96.0;
        Rect::new((w - bw) / 2.0, ((h - bh) / 2.0).max(16.0), bw, bh)
    }

    fn volumes_row_rect(r: Rect, visible_row: usize) -> Rect {
        Rect::new(
            r.left() + 16.0,
            r.top() + 96.0 + visible_row as f32 * VOL_ROW_H,
            r.width() - 32.0,
            VOL_ROW_H - 4.0,
        )
    }

    fn volumes_button_rect(r: Rect, index: usize) -> Rect {
        let bw = (r.width() - 48.0 - 16.0) / 3.0;
        Rect::new(
            r.left() + 24.0 + index as f32 * (bw + 8.0),
            r.bottom() - 84.0,
            bw,
            34.0,
        )
    }

    pub(crate) fn draw_volumes(&self, p: &mut Painter, text: &TextRenderer, w: f32, h: f32) {
        let Some(dlg) = &self.volumes_dlg else { return };
        let t = &self.theme;
        p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::from_argb_u32(0x6600_0000));
        let r = Self::volumes_rect(dlg, w, h);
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
            &i18n::t("volui.title"),
            r.left() + 24.0,
            r.top() + 40.0,
            18.0,
            t.text,
        );
        let summary = i18n::tf(
            "volui.summary",
            &[("count", &i18n::fmt_int(dlg.volumes.len() as i64))],
        );
        text.draw(
            p,
            &text.fit(&summary, 12.5, r.width() - 48.0),
            r.left() + 24.0,
            r.top() + 64.0,
            12.5,
            t.text_muted,
        );
        if dlg.volumes.is_empty() {
            text.draw(
                p,
                &text.fit(&i18n::t("volui.empty"), 13.0, r.width() - 48.0),
                r.left() + 24.0,
                r.top() + 124.0,
                13.0,
                t.text_muted,
            );
        }
        for visible_row in 0..VOL_VISIBLE {
            let row = dlg.scroll + visible_row;
            let Some(volume) = dlg.volumes.get(row) else {
                break;
            };
            let rect = Self::volumes_row_rect(r, visible_row);
            if row == dlg.selected {
                p.rounded_rect(rect, 6.0, t.surface_selected);
                p.border(rect, 6.0, 1.0, t.accent);
            }
            let label = volume.display_name();
            let capacity = volume.capacity_line();
            let cap_w = text.width(&capacity, 12.0);
            text.draw(
                p,
                &text.fit(&label, 14.0, rect.width() - 32.0 - cap_w),
                rect.left() + 16.0,
                rect.top() + 20.0,
                14.0,
                t.text,
            );
            text.draw(
                p,
                &capacity,
                rect.right() - 16.0 - cap_w,
                rect.top() + 20.0,
                12.0,
                t.text_muted,
            );
            // Capacity bar: track + filled portion, red when low.
            let bar = Rect::new(
                rect.left() + 16.0,
                rect.top() + 27.0,
                rect.width() - 32.0,
                6.0,
            );
            p.rounded_rect(bar, 3.0, t.control);
            if let Some(pct) = volume.used_percent() {
                let filled_w = bar.width() * (pct as f32 / 100.0);
                if filled_w > 0.0 {
                    let color = match volume.space_state() {
                        crabby_core::SpaceState::Low | crabby_core::SpaceState::Critical => {
                            t.danger
                        }
                        _ => t.accent,
                    };
                    p.rounded_rect(
                        Rect::new(bar.left(), bar.top(), filled_w, bar.height()),
                        3.0,
                        color,
                    );
                }
            }
            let mut sub = format!(
                "{} · {} · {}",
                volume.mount_point.display(),
                volume.fs_type,
                volume.kind.describe()
            );
            if volume.is_system {
                sub.push_str(" · ");
                sub.push_str(&i18n::t("volui.system"));
            }
            if volume.flags.read_only {
                sub.push_str(" · ");
                sub.push_str(&i18n::t("volui.read_only"));
            }
            text.draw(
                p,
                &text.fit(&sub, 11.5, rect.width() - 32.0),
                rect.left() + 16.0,
                rect.top() + 45.0,
                11.5,
                t.text_muted,
            );
        }
        let note = if dlg.confirm_eject {
            i18n::t("volui.confirm_eject")
        } else {
            dlg.note.clone()
        };
        if !note.is_empty() {
            let color = if dlg.confirm_eject {
                t.danger
            } else {
                t.text_muted
            };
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
            i18n::t("volui.open"),
            i18n::t("volui.eject"),
            i18n::t("volui.close"),
        ];
        for (index, label) in labels.iter().enumerate() {
            let rect = Self::volumes_button_rect(r, index);
            let armed = index == 1 && dlg.confirm_eject;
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
            &i18n::t("volui.hint"),
            r.left() + 24.0,
            r.bottom() - 20.0,
            11.5,
            t.text_faint,
        );
    }

    pub(crate) fn volumes_click(&mut self, x: f32, y: f32, w: f32, h: f32) -> bool {
        let Some(dlg) = &self.volumes_dlg else {
            return false;
        };
        let r = Self::volumes_rect(dlg, w, h);
        let pt = Point::new(x, y);
        if !r.contains(pt) {
            self.volumes_dlg = None;
            return true;
        }
        for index in 0..3 {
            if Self::volumes_button_rect(r, index).contains(pt) {
                match index {
                    0 => self.volumes_open_selected(),
                    1 => self.volumes_eject_selected(),
                    _ => self.volumes_dlg = None,
                }
                return true;
            }
        }
        for visible_row in 0..VOL_VISIBLE {
            if Self::volumes_row_rect(r, visible_row).contains(pt) {
                let row = dlg.scroll + visible_row;
                if row < dlg.volumes.len() {
                    if row == dlg.selected {
                        self.volumes_open_selected();
                    } else if let Some(dlg) = &mut self.volumes_dlg {
                        dlg.selected = row;
                        dlg.confirm_eject = false;
                    }
                }
                return true;
            }
        }
        true
    }

    pub(crate) fn volumes_key(&mut self, key: Key, _mods: Modifiers) -> bool {
        if self.volumes_dlg.is_none() {
            return false;
        }
        match key {
            Key::Escape => self.volumes_dlg = None,
            Key::Enter => self.volumes_open_selected(),
            Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End => {
                if let Some(dlg) = &mut self.volumes_dlg {
                    let count = dlg.volumes.len();
                    if count > 0 {
                        dlg.selected = match key {
                            Key::Up => dlg.selected.saturating_sub(1),
                            Key::Down => (dlg.selected + 1).min(count - 1),
                            Key::PageUp => dlg.selected.saturating_sub(VOL_VISIBLE),
                            Key::PageDown => (dlg.selected + VOL_VISIBLE).min(count - 1),
                            Key::Home => 0,
                            _ => count - 1,
                        };
                        dlg.confirm_eject = false;
                        dlg.clamp();
                    }
                }
            }
            Key::Char('e' | 'E') => self.volumes_eject_selected(),
            _ => {}
        }
        true
    }
}
