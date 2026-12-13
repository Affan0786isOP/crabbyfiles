//! Folder compare/sync and auto-organize dialogs, on the core
//! library plans (`compare_trees` / `plan_sync` / `plan_organize`).
//! Both are dry-run first: nothing is copied, deleted, or moved until
//! the user reviews the plan and confirms. Sync deletes require a
//! second explicit confirm click and are permanent (not trash) —
//! that is stated in the dialog. Conflicts in bidirectional mode are
//! listed and skipped, never silently resolved.
//!
//! Debug hooks: `CRABBY_COMPARE=<left>|<right>` opens compare
//! prefilled (add `CRABBY_COMPARE_RUN=1` to run it),
//! `CRABBY_ORGANIZE=1` opens auto-organize for the current folder
//! (add `CRABBY_ORGANIZE_RUN=1` to preview the default rules).

use crate::migration::{draw_button, draw_checkbox, draw_modal_frame, draw_segment, modal_rect};
use crate::*;
use crabby_core::library::{
    compare_trees, plan_organize, plan_sync, CompareOptions, DiffEntry, DiffKind, OrganizePlan,
    OrganizeRule, SyncDirection, SyncPlan,
};

// ---------------------------------------------------------------------------
// Compare / sync
// ---------------------------------------------------------------------------

pub(crate) struct CompareDlg {
    pub left: TextField,
    pub right: TextField,
    pub focus_right: bool,
    pub direction: SyncDirection,
    pub delete_extras: bool,
    pub hash: bool,
    pub show_same: bool,
    pub diff: Vec<DiffEntry>,
    pub plan: Option<SyncPlan>,
    pub scroll: f32,
    pub status: String,
    pub ran: bool,
    /// Second-click guard when the plan contains deletes.
    pub confirm_delete: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum CmpAct {
    LeftField,
    RightField,
    Swap,
    Run,
    Direction(SyncDirection),
    ToggleDelete,
    ToggleHash,
    ToggleSame,
    Execute,
    Close,
}

fn compare_layout(dlg: &CompareDlg, w: f32, h: f32) -> (Rect, Vec<(CmpAct, Rect)>) {
    let r = modal_rect(w, h);
    let cx = r.left() + 24.0;
    let cw = r.width() - 48.0;
    let mut acts = Vec::new();
    // left field | 8 | swap 40 | 8 | right field | 8 | Compare 96
    let field_w = (cw - 160.0) / 2.0;
    acts.push((
        CmpAct::LeftField,
        Rect::new(cx, r.top() + 96.0, field_w, 36.0),
    ));
    acts.push((
        CmpAct::Swap,
        Rect::new(cx + field_w + 8.0, r.top() + 96.0, 40.0, 36.0),
    ));
    acts.push((
        CmpAct::RightField,
        Rect::new(cx + field_w + 56.0, r.top() + 96.0, field_w, 36.0),
    ));
    acts.push((
        CmpAct::Run,
        Rect::new(r.right() - 24.0 - 96.0, r.top() + 96.0, 96.0, 36.0),
    ));
    let y = r.top() + 148.0;
    for (i, dir) in [
        SyncDirection::LeftToRight,
        SyncDirection::RightToLeft,
        SyncDirection::Bidirectional,
    ]
    .iter()
    .enumerate()
    {
        acts.push((
            CmpAct::Direction(*dir),
            Rect::new(cx + i as f32 * 176.0, y, 164.0, 36.0),
        ));
    }
    acts.push((CmpAct::ToggleDelete, Rect::new(cx + 540.0, y, 284.0, 36.0)));
    let y2 = y + 48.0;
    acts.push((CmpAct::ToggleHash, Rect::new(cx, y2, 300.0, 34.0)));
    acts.push((CmpAct::ToggleSame, Rect::new(cx + 320.0, y2, 260.0, 34.0)));
    let fy = r.bottom() - 60.0;
    acts.push((CmpAct::Close, Rect::new(cx, fy, 110.0, 36.0)));
    let exec_label_w = if dlg.confirm_delete { 220.0 } else { 180.0 };
    acts.push((
        CmpAct::Execute,
        Rect::new(r.right() - 24.0 - exec_label_w, fy, exec_label_w, 36.0),
    ));
    (r, acts)
}

fn diff_rows_visible(r: Rect) -> usize {
    let top = r.top() + 244.0;
    let bottom = r.bottom() - 116.0;
    (((bottom - top) / 30.0).floor() as usize).max(1)
}

impl CompareDlg {
    fn visible_diff(&self) -> Vec<&DiffEntry> {
        self.diff
            .iter()
            .filter(|d| self.show_same || d.kind != DiffKind::Same)
            .collect()
    }
    fn replan(&mut self) {
        if !self.ran {
            self.plan = None;
            return;
        }
        let left = crate::settings::expand_home(self.left.text().trim());
        let right = crate::settings::expand_home(self.right.text().trim());
        self.plan = Some(plan_sync(
            &self.diff,
            &left,
            &right,
            self.direction,
            self.delete_extras,
        ));
        self.confirm_delete = false;
    }
    fn plan_summary(&self) -> String {
        match &self.plan {
            None => crate::i18n::t("cmp.press_compare"),
            Some(plan) => crate::i18n::tf(
                "cmp.plan",
                &[
                    ("copy", &crate::i18n::fmt_int(plan.copies() as i64)),
                    ("delete", &crate::i18n::fmt_int(plan.deletes() as i64)),
                    ("conflicts", &crate::i18n::fmt_int(plan.conflicts() as i64)),
                ],
            ),
        }
    }
}

impl App {
    pub(crate) fn open_compare(&mut self) {
        // Prefill: two selected folders, else current + dual pane,
        // else current + its parent.
        let selected_dirs: Vec<PathBuf> = self
            .selected_entries()
            .into_iter()
            .filter(|e| e.is_dir)
            .map(|e| e.path)
            .collect();
        let (left, right) = if selected_dirs.len() >= 2 {
            (selected_dirs[0].clone(), selected_dirs[1].clone())
        } else if let Some(pane) = &self.pane_b {
            (self.tab_ref().current.clone(), pane.current.clone())
        } else if selected_dirs.len() == 1 {
            (self.tab_ref().current.clone(), selected_dirs[0].clone())
        } else {
            let cur = self.tab_ref().current.clone();
            let parent = cur.parent().map(|p| p.to_path_buf()).unwrap_or(cur.clone());
            (cur, parent)
        };
        let (left, right) = match std::env::var("CRABBY_COMPARE") {
            Ok(spec) => match spec.split_once('|') {
                Some((l, r)) => (PathBuf::from(l), PathBuf::from(r)),
                None => (left, right),
            },
            Err(_) => (left, right),
        };
        let field = |id: u32, placeholder: &str, value: &Path| {
            let mut f = TextField::new(ui::WidgetId(id), placeholder);
            f.set_text(value.display().to_string());
            f
        };
        self.compare = Some(CompareDlg {
            left: field(70, &crate::i18n::t("cmp.left_folder"), &left),
            right: field(71, &crate::i18n::t("cmp.right_folder"), &right),
            focus_right: false,
            direction: SyncDirection::LeftToRight,
            delete_extras: false,
            hash: false,
            show_same: false,
            diff: Vec::new(),
            plan: None,
            scroll: 0.0,
            status: String::new(),
            ran: false,
            confirm_delete: false,
        });
        self.focus = Focus::None;
        if std::env::var_os("CRABBY_COMPARE_RUN").is_some() {
            self.compare_run();
        }
    }

    fn compare_run(&mut self) {
        let Some(dlg) = &mut self.compare else { return };
        let left = crate::settings::expand_home(dlg.left.text().trim());
        let right = crate::settings::expand_home(dlg.right.text().trim());
        if !left.is_dir() || !right.is_dir() {
            dlg.status = crate::i18n::tf(
                "cmp.both_folders",
                &[
                    (
                        "left",
                        &crate::i18n::t(if left.is_dir() {
                            "cmp.ok"
                        } else {
                            "cmp.missing"
                        }),
                    ),
                    (
                        "right",
                        &crate::i18n::t(if right.is_dir() {
                            "cmp.ok"
                        } else {
                            "cmp.missing"
                        }),
                    ),
                ],
            );
            dlg.ran = false;
            dlg.diff.clear();
            dlg.plan = None;
            return;
        }
        dlg.diff = compare_trees(
            &left,
            &right,
            CompareOptions {
                hash: dlg.hash,
                mtime_tolerance_secs: 2,
            },
        );
        dlg.ran = true;
        dlg.scroll = 0.0;
        let count = |kind: DiffKind| dlg.diff.iter().filter(|d| d.kind == kind).count();
        dlg.status = crate::i18n::tf(
            "cmp.status",
            &[
                (
                    "left",
                    &crate::i18n::fmt_int(count(DiffKind::OnlyLeft) as i64),
                ),
                (
                    "right",
                    &crate::i18n::fmt_int(count(DiffKind::OnlyRight) as i64),
                ),
                (
                    "changed",
                    &crate::i18n::fmt_int(count(DiffKind::Changed) as i64),
                ),
                ("same", &crate::i18n::fmt_int(count(DiffKind::Same) as i64)),
                (
                    "hash",
                    &if dlg.hash {
                        crate::i18n::t("cmp.hash_compared")
                    } else {
                        String::new()
                    },
                ),
            ],
        );
        dlg.replan();
    }

    fn compare_execute(&mut self) {
        let Some(dlg) = &mut self.compare else { return };
        let Some(plan) = dlg.plan.clone() else {
            dlg.status = crate::i18n::t("cmp.run_first");
            return;
        };
        if plan.copies() == 0 && plan.deletes() == 0 {
            dlg.status = crate::i18n::t("cmp.nothing");
            return;
        }
        if plan.deletes() > 0 && !dlg.confirm_delete {
            dlg.confirm_delete = true;
            dlg.status = crate::i18n::tf(
                "cmp.confirm_delete",
                &[("count", &crate::i18n::fmt_int(plan.deletes() as i64))],
            );
            return;
        }
        match plan.execute() {
            Ok(done) => {
                let conflicts = plan.conflicts();
                self.compare_run();
                if let Some(dlg) = &mut self.compare {
                    dlg.status = crate::i18n::tf(
                        "cmp.sync_done",
                        &[
                            ("done", &crate::i18n::fmt_int(done as i64)),
                            (
                                "conflicts",
                                &if conflicts > 0 {
                                    crate::i18n::tf(
                                        "cmp.conflicts_left",
                                        &[("count", &crate::i18n::fmt_int(conflicts as i64))],
                                    )
                                } else {
                                    String::new()
                                },
                            ),
                        ],
                    );
                }
                self.reload();
            }
            Err(e) => {
                if let Some(dlg) = &mut self.compare {
                    dlg.status = crate::i18n::tf("cmp.sync_failed", &[("error", &e.to_string())]);
                    dlg.confirm_delete = false;
                }
                self.reload();
            }
        }
    }

    fn compare_act(&mut self, act: CmpAct) {
        match act {
            CmpAct::LeftField => {
                if let Some(d) = &mut self.compare {
                    d.focus_right = false;
                }
            }
            CmpAct::RightField => {
                if let Some(d) = &mut self.compare {
                    d.focus_right = true;
                }
            }
            CmpAct::Swap => {
                if let Some(d) = &mut self.compare {
                    let l = d.left.text().to_string();
                    let r = d.right.text().to_string();
                    d.left.set_text(r);
                    d.right.set_text(l);
                    if d.ran {
                        self.compare_run();
                    }
                }
            }
            CmpAct::Run => self.compare_run(),
            CmpAct::Direction(dir) => {
                if let Some(d) = &mut self.compare {
                    d.direction = dir;
                    d.replan();
                }
            }
            CmpAct::ToggleDelete => {
                if let Some(d) = &mut self.compare {
                    d.delete_extras = !d.delete_extras;
                    d.replan();
                }
            }
            CmpAct::ToggleHash => {
                if let Some(d) = &mut self.compare {
                    d.hash = !d.hash;
                    if d.ran {
                        self.compare_run();
                    }
                }
            }
            CmpAct::ToggleSame => {
                if let Some(d) = &mut self.compare {
                    d.show_same = !d.show_same;
                    d.scroll = 0.0;
                }
            }
            CmpAct::Execute => self.compare_execute(),
            CmpAct::Close => self.compare = None,
        }
    }

    pub(crate) fn compare_key(&mut self, key: Key, mods: Modifiers) -> bool {
        if self.compare.is_none() {
            return false;
        }
        match key {
            Key::Escape => self.compare = None,
            Key::Enter => self.compare_run(),
            Key::Tab => {
                if let Some(d) = &mut self.compare {
                    d.focus_right = !d.focus_right;
                }
            }
            Key::Down => {
                if let Some(d) = &mut self.compare {
                    d.scroll += 30.0;
                }
            }
            Key::Up => {
                if let Some(d) = &mut self.compare {
                    d.scroll = (d.scroll - 30.0).max(0.0);
                }
            }
            _ => {
                if let Some(d) = &mut self.compare {
                    let field = if d.focus_right {
                        &mut d.right
                    } else {
                        &mut d.left
                    };
                    Self::edit_field_key(field, key, mods);
                }
            }
        }
        true
    }

    pub(crate) fn compare_text(&mut self, s: &str) -> bool {
        let Some(d) = &mut self.compare else {
            return false;
        };
        if d.focus_right {
            d.right.insert(s);
        } else {
            d.left.insert(s);
        }
        true
    }

    pub(crate) fn compare_wheel(&mut self, delta_y: f32) -> bool {
        let Some(d) = &mut self.compare else {
            return false;
        };
        let max = (d.visible_diff().len() as f32 * 30.0 - 240.0).max(0.0);
        d.scroll = (d.scroll + delta_y * 30.0).clamp(0.0, max);
        true
    }

    pub(crate) fn compare_click(&mut self, x: f32, y: f32, w: f32, h: f32) -> bool {
        let Some(dlg) = &self.compare else {
            return false;
        };
        let (_, acts) = compare_layout(dlg, w, h);
        let pt = Point::new(x, y);
        for (act, rect) in acts {
            if rect.contains(pt) {
                self.compare_act(act);
                return true;
            }
        }
        true
    }

    pub(crate) fn draw_compare(&self, p: &mut Painter, text: &TextRenderer, w: f32, h: f32) {
        let Some(dlg) = &self.compare else { return };
        let t = &self.theme;
        let r = draw_modal_frame(
            self,
            p,
            text,
            w,
            h,
            &crate::i18n::t("cmp.title"),
            &crate::i18n::t("cmp.subtitle"),
        );
        let cx = r.left() + 24.0;
        let cw = r.width() - 48.0;
        let field_w = (cw - 160.0) / 2.0;
        self.draw_field(
            p,
            text,
            Rect::new(cx, r.top() + 96.0, field_w, 36.0),
            &dlg.left,
            !dlg.focus_right,
        );
        draw_button(
            self,
            p,
            text,
            Rect::new(cx + field_w + 8.0, r.top() + 96.0, 40.0, 36.0),
            "⇄",
            false,
            true,
        );
        self.draw_field(
            p,
            text,
            Rect::new(cx + field_w + 56.0, r.top() + 96.0, field_w, 36.0),
            &dlg.right,
            dlg.focus_right,
        );
        draw_button(
            self,
            p,
            text,
            Rect::new(r.right() - 24.0 - 96.0, r.top() + 96.0, 96.0, 36.0),
            &crate::i18n::t("cmp.compare"),
            true,
            true,
        );
        text.draw(
            p,
            &crate::i18n::t("cmp.left"),
            cx,
            r.top() + 88.0,
            11.0,
            t.text_muted,
        );
        text.draw(
            p,
            &crate::i18n::t("cmp.right"),
            cx + field_w + 56.0,
            r.top() + 88.0,
            11.0,
            t.text_muted,
        );
        let y = r.top() + 148.0;
        for (i, (dir, label)) in [
            (SyncDirection::LeftToRight, "cmp.left_to_right"),
            (SyncDirection::RightToLeft, "cmp.right_to_left"),
            (SyncDirection::Bidirectional, "cmp.both_ways"),
        ]
        .iter()
        .enumerate()
        {
            draw_segment(
                self,
                p,
                text,
                Rect::new(cx + i as f32 * 176.0, y, 164.0, 36.0),
                &crate::i18n::t(label),
                dlg.direction == *dir,
            );
        }
        draw_checkbox(
            self,
            p,
            text,
            cx + 540.0,
            y + 18.0,
            dlg.delete_extras,
            &crate::i18n::t("cmp.delete_extras"),
        );
        let y2 = y + 48.0;
        draw_checkbox(
            self,
            p,
            text,
            cx,
            y2 + 17.0,
            dlg.hash,
            &crate::i18n::t("cmp.compare_contents"),
        );
        draw_checkbox(
            self,
            p,
            text,
            cx + 320.0,
            y2 + 17.0,
            dlg.show_same,
            &crate::i18n::t("cmp.show_identical"),
        );
        // Diff list.
        let list_top = r.top() + 244.0;
        let rows = diff_rows_visible(r);
        let visible = dlg.visible_diff();
        let offset = ((dlg.scroll / 30.0).floor() as usize).min(visible.len().saturating_sub(1));
        if dlg.ran && visible.is_empty() {
            text.draw(
                p,
                &text.fit(&crate::i18n::t("cmp.no_differences"), 13.5, cw),
                cx,
                list_top + 22.0,
                13.5,
                t.text_muted,
            );
        }
        for (row, entry) in visible.iter().skip(offset).take(rows).enumerate() {
            let y = list_top + row as f32 * 30.0;
            if row % 2 == 0 {
                p.rounded_rect(Rect::new(cx, y, cw, 28.0), 6.0, t.background);
            }
            let (symbol, color) = match entry.kind {
                DiffKind::OnlyLeft => (crate::i18n::t("cmp.only_left"), t.accent),
                DiffKind::OnlyRight => (crate::i18n::t("cmp.only_right"), t.accent),
                DiffKind::Changed => (crate::i18n::t("cmp.changed"), t.danger),
                DiffKind::Same => (crate::i18n::t("cmp.same"), t.text_muted),
            };
            text.draw(p, &symbol, cx + 10.0, y + 19.0, 12.5, color);
            let name = format!(
                "{}{}",
                entry.rel_path.display(),
                if entry.is_dir { "/" } else { "" }
            );
            text.draw(
                p,
                &text.fit(&name, 13.0, (cw - 270.0).max(40.0)),
                cx + 130.0,
                y + 19.0,
                13.0,
                t.text,
            );
            let sizes = format!(
                "{}  |  {}",
                entry
                    .left_size
                    .map(crate::i18n::fmt_size)
                    .unwrap_or_else(|| "—".into()),
                entry
                    .right_size
                    .map(crate::i18n::fmt_size)
                    .unwrap_or_else(|| "—".into())
            );
            let sw = text.width(&sizes, 12.0);
            text.draw(
                p,
                &sizes,
                r.right() - 34.0 - sw,
                y + 19.0,
                12.0,
                t.text_muted,
            );
        }
        // Footer: status + plan + buttons.
        let fy = r.bottom() - 60.0;
        text.draw(
            p,
            &text.fit(&dlg.status, 12.5, cw),
            cx,
            fy - 16.0,
            12.5,
            if dlg.confirm_delete {
                t.danger
            } else {
                t.text_muted
            },
        );
        draw_button(
            self,
            p,
            text,
            Rect::new(cx, fy, 110.0, 36.0),
            &crate::i18n::t("common.close"),
            false,
            true,
        );
        let plan = dlg.plan_summary();
        text.draw(
            p,
            &text.fit(&plan, 13.0, (cw - 330.0).max(40.0)),
            cx + 126.0,
            fy + 23.0,
            13.0,
            t.text,
        );
        let exec_w = if dlg.confirm_delete { 220.0 } else { 180.0 };
        let exec_rect = Rect::new(r.right() - 24.0 - exec_w, fy, exec_w, 36.0);
        if dlg.confirm_delete {
            p.rounded_rect(exec_rect, 6.0, t.danger);
            let label = crate::i18n::t("cmp.yes_delete");
            let tw = text.width(&label, 13.5);
            text.draw(
                p,
                &label,
                exec_rect.left() + (exec_w - tw) / 2.0,
                fy + 23.0,
                13.5,
                Color::rgb(255, 255, 255),
            );
        } else {
            draw_button(
                self,
                p,
                text,
                exec_rect,
                &crate::i18n::t("cmp.execute"),
                true,
                dlg.ran,
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Auto-organize
// ---------------------------------------------------------------------------

/// Built-in rule presets offered as toggles. First match wins, so
/// order matters (specific before general).
pub(crate) fn organize_presets() -> Vec<(&'static str, OrganizeRule)> {
    vec![
        (
            "org.preset_images",
            OrganizeRule::new("Images", "Pictures/{year}")
                .with_extensions(&["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg", "heic"]),
        ),
        (
            "org.preset_documents",
            OrganizeRule::new("Documents", "Documents").with_extensions(&[
                "pdf", "doc", "docx", "odt", "txt", "md", "rtf", "xls", "xlsx", "ppt", "pptx",
            ]),
        ),
        (
            "org.preset_audio",
            OrganizeRule::new("Audio", "Music")
                .with_extensions(&["mp3", "flac", "ogg", "wav", "m4a", "aac"]),
        ),
        (
            "org.preset_video",
            OrganizeRule::new("Video", "Videos")
                .with_extensions(&["mp4", "mkv", "mov", "avi", "webm"]),
        ),
        (
            "org.preset_archives",
            OrganizeRule::new("Archives", "Archives")
                .with_extensions(&["zip", "tar", "gz", "xz", "bz2", "zst", "7z", "rar"]),
        ),
        (
            "org.preset_installers",
            OrganizeRule::new("Installers", "Installers")
                .with_extensions(&["deb", "rpm", "msi", "exe", "appimage", "dmg", "iso"]),
        ),
        (
            "org.preset_code",
            OrganizeRule::new("Code", "Code/{ext}").with_extensions(&[
                "rs", "py", "js", "ts", "c", "h", "cpp", "java", "go", "sh", "html", "css", "json",
                "toml",
            ]),
        ),
        (
            "org.preset_screenshots",
            OrganizeRule {
                name_contains: Some("screenshot".into()),
                ..OrganizeRule::new("Screenshots", "Pictures/Screenshots")
            },
        ),
        (
            "org.preset_old",
            OrganizeRule {
                older_than_days: Some(90),
                ..OrganizeRule::new("Old files", "Archive/{year}")
            },
        ),
        (
            "org.preset_else",
            OrganizeRule::new("By extension", "{ext}"),
        ),
    ]
}

pub(crate) struct OrganizeDlg {
    pub dir: PathBuf,
    pub enabled: Vec<bool>,
    pub recursive: bool,
    pub plan: Option<OrganizePlan>,
    pub scroll: f32,
    pub status: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum OrgAct {
    Preset(usize),
    ToggleRecursive,
    Preview,
    Execute,
    Close,
}

fn organize_layout(dlg: &OrganizeDlg, w: f32, h: f32) -> (Rect, Vec<(OrgAct, Rect)>) {
    let r = modal_rect(w, h);
    let cx = r.left() + 24.0;
    let cw = r.width() - 48.0;
    let mut acts = Vec::new();
    let presets = organize_presets();
    for i in 0..presets.len() {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        acts.push((
            OrgAct::Preset(i),
            Rect::new(
                cx + col * (cw / 2.0 + 8.0),
                r.top() + 104.0 + row * 40.0,
                cw / 2.0 - 8.0,
                36.0,
            ),
        ));
    }
    let y = r.top() + 104.0 + 5.0 * 40.0 + 8.0;
    acts.push((OrgAct::ToggleRecursive, Rect::new(cx, y, 340.0, 36.0)));
    acts.push((
        OrgAct::Preview,
        Rect::new(r.right() - 24.0 - 160.0, y, 160.0, 36.0),
    ));
    let fy = r.bottom() - 60.0;
    acts.push((OrgAct::Close, Rect::new(cx, fy, 110.0, 36.0)));
    acts.push((
        OrgAct::Execute,
        Rect::new(r.right() - 24.0 - 180.0, fy, 180.0, 36.0),
    ));
    let _ = dlg;
    (r, acts)
}

fn organize_rows_visible(r: Rect) -> usize {
    let top = r.top() + 104.0 + 5.0 * 40.0 + 56.0;
    let bottom = r.bottom() - 116.0;
    (((bottom - top) / 28.0).floor() as usize).max(1)
}

impl App {
    pub(crate) fn open_organize(&mut self) {
        let dir = self
            .selected_entries()
            .into_iter()
            .find(|e| e.is_dir)
            .map(|e| e.path)
            .unwrap_or_else(|| self.tab_ref().current.clone());
        // Sensible defaults: media/docs/archives on, catch-alls off.
        let enabled = vec![
            true, true, true, true, true, false, false, true, false, false,
        ];
        self.organize = Some(OrganizeDlg {
            dir,
            enabled,
            recursive: false,
            plan: None,
            scroll: 0.0,
            status: crate::i18n::t("org.pick_rules"),
        });
        self.focus = Focus::None;
        if std::env::var_os("CRABBY_ORGANIZE_RUN").is_some() {
            self.organize_preview();
        }
    }

    fn organize_preview(&mut self) {
        let Some(dlg) = &mut self.organize else {
            return;
        };
        let rules: Vec<OrganizeRule> = organize_presets()
            .into_iter()
            .zip(dlg.enabled.iter())
            .filter(|(_, on)| **on)
            .map(|((_, rule), _)| rule)
            .collect();
        if rules.is_empty() {
            dlg.status = crate::i18n::t("org.enable_rule");
            dlg.plan = None;
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let plan = plan_organize(&dlg.dir, &rules, dlg.recursive, now);
        dlg.status = crate::i18n::tf(
            "org.would_move",
            &[
                ("moves", &crate::i18n::fmt_int(plan.moves.len() as i64)),
                (
                    "unmatched",
                    &crate::i18n::fmt_int(plan.unmatched.len() as i64),
                ),
            ],
        );
        dlg.plan = Some(plan);
        dlg.scroll = 0.0;
    }

    fn organize_execute(&mut self) {
        let Some(dlg) = &mut self.organize else {
            return;
        };
        let Some(plan) = dlg.plan.clone() else {
            dlg.status = crate::i18n::t("org.preview_first");
            return;
        };
        if plan.moves.is_empty() {
            dlg.status = crate::i18n::t("org.nothing_move");
            return;
        }
        match plan.execute() {
            Ok(done) => {
                // Keep library metadata attached to moved files.
                for mv in &plan.moves {
                    self.library.rename_path(&mv.from, &mv.to);
                }
                self.save_library();
                if let Some(dlg) = &mut self.organize {
                    dlg.plan = None;
                    dlg.status = crate::i18n::tf(
                        "org.organized",
                        &[("done", &crate::i18n::fmt_int(done as i64))],
                    );
                }
                self.reload();
            }
            Err(e) => {
                if let Some(dlg) = &mut self.organize {
                    dlg.status =
                        crate::i18n::tf("org.organize_failed", &[("error", &e.to_string())]);
                }
                self.reload();
            }
        }
    }

    fn organize_act(&mut self, act: OrgAct) {
        match act {
            OrgAct::Preset(i) => {
                if let Some(d) = &mut self.organize {
                    if let Some(on) = d.enabled.get_mut(i) {
                        *on = !*on;
                    }
                    d.plan = None;
                    d.status = crate::i18n::t("org.rules_changed");
                }
            }
            OrgAct::ToggleRecursive => {
                if let Some(d) = &mut self.organize {
                    d.recursive = !d.recursive;
                    d.plan = None;
                }
            }
            OrgAct::Preview => self.organize_preview(),
            OrgAct::Execute => self.organize_execute(),
            OrgAct::Close => self.organize = None,
        }
    }

    pub(crate) fn organize_key(&mut self, key: Key) -> bool {
        if self.organize.is_none() {
            return false;
        }
        match key {
            Key::Escape => self.organize = None,
            Key::Enter => {
                if self.organize.as_ref().is_some_and(|d| d.plan.is_some()) {
                    self.organize_execute();
                } else {
                    self.organize_preview();
                }
            }
            Key::Down => {
                if let Some(d) = &mut self.organize {
                    d.scroll += 28.0;
                }
            }
            Key::Up => {
                if let Some(d) = &mut self.organize {
                    d.scroll = (d.scroll - 28.0).max(0.0);
                }
            }
            _ => {}
        }
        true
    }

    pub(crate) fn organize_wheel(&mut self, delta_y: f32) -> bool {
        let Some(d) = &mut self.organize else {
            return false;
        };
        let max = d
            .plan
            .as_ref()
            .map(|p| (p.moves.len() as f32 * 28.0 - 160.0).max(0.0))
            .unwrap_or(0.0);
        d.scroll = (d.scroll + delta_y * 28.0).clamp(0.0, max);
        true
    }

    pub(crate) fn organize_click(&mut self, x: f32, y: f32, w: f32, h: f32) -> bool {
        let Some(dlg) = &self.organize else {
            return false;
        };
        let (_, acts) = organize_layout(dlg, w, h);
        let pt = Point::new(x, y);
        for (act, rect) in acts {
            if rect.contains(pt) {
                self.organize_act(act);
                return true;
            }
        }
        true
    }

    pub(crate) fn draw_organize(&self, p: &mut Painter, text: &TextRenderer, w: f32, h: f32) {
        let Some(dlg) = &self.organize else { return };
        let t = &self.theme;
        let r = draw_modal_frame(
            self,
            p,
            text,
            w,
            h,
            &crate::i18n::t("org.title"),
            &crate::i18n::tf("org.subtitle", &[("path", &dlg.dir.display().to_string())]),
        );
        let cx = r.left() + 24.0;
        let cw = r.width() - 48.0;
        for (i, (label, _)) in organize_presets().iter().enumerate() {
            let col = (i % 2) as f32;
            let row = (i / 2) as f32;
            draw_checkbox(
                self,
                p,
                text,
                cx + col * (cw / 2.0 + 8.0),
                r.top() + 104.0 + row * 40.0 + 18.0,
                dlg.enabled.get(i).copied().unwrap_or(false),
                &crate::i18n::t(label),
            );
        }
        let y = r.top() + 104.0 + 5.0 * 40.0 + 8.0;
        draw_checkbox(
            self,
            p,
            text,
            cx,
            y + 18.0,
            dlg.recursive,
            &crate::i18n::t("org.include_sub"),
        );
        draw_button(
            self,
            p,
            text,
            Rect::new(r.right() - 24.0 - 160.0, y, 160.0, 36.0),
            &crate::i18n::t("org.preview_plan"),
            false,
            true,
        );
        // Plan list.
        let list_top = y + 56.0;
        let rows = organize_rows_visible(r);
        match &dlg.plan {
            None => {
                text.draw(
                    p,
                    &text.fit(&crate::i18n::t("org.no_plan"), 12.5, cw),
                    cx,
                    list_top + 22.0,
                    12.5,
                    t.text_muted,
                );
            }
            Some(plan) => {
                let offset =
                    ((dlg.scroll / 28.0).floor() as usize).min(plan.moves.len().saturating_sub(1));
                if plan.moves.is_empty() {
                    text.draw(
                        p,
                        &crate::i18n::t("org.nothing_matches"),
                        cx,
                        list_top + 22.0,
                        13.5,
                        t.text_muted,
                    );
                }
                for (row, mv) in plan.moves.iter().skip(offset).take(rows).enumerate() {
                    let y = list_top + row as f32 * 28.0;
                    if row % 2 == 0 {
                        p.rounded_rect(Rect::new(cx, y, cw, 26.0), 6.0, t.background);
                    }
                    let from = mv
                        .from
                        .strip_prefix(&dlg.dir)
                        .unwrap_or(&mv.from)
                        .display()
                        .to_string();
                    let to = mv
                        .to
                        .strip_prefix(&dlg.dir)
                        .unwrap_or(&mv.to)
                        .display()
                        .to_string();
                    text.draw(
                        p,
                        &text.fit(&format!("{from}  →  {to}"), 13.0, cw - 170.0),
                        cx + 10.0,
                        y + 18.0,
                        13.0,
                        t.text,
                    );
                    let rule = format!(
                        "[{}]",
                        match mv.rule.as_str() {
                            "Images" => crate::i18n::t("org.rule_images"),
                            "Documents" => crate::i18n::t("org.rule_documents"),
                            "Audio" => crate::i18n::t("org.rule_audio"),
                            "Video" => crate::i18n::t("org.rule_video"),
                            "Archives" => crate::i18n::t("org.rule_archives"),
                            "Installers" => crate::i18n::t("org.rule_installers"),
                            "Code" => crate::i18n::t("org.rule_code"),
                            "Screenshots" => crate::i18n::t("org.rule_screenshots"),
                            "Old files" => crate::i18n::t("org.rule_old"),
                            "By extension" => crate::i18n::t("org.rule_by_ext"),
                            other => other.to_string(),
                        }
                    );
                    let rw = text.width(&rule, 11.5);
                    text.draw(
                        p,
                        &rule,
                        r.right() - 34.0 - rw,
                        y + 18.0,
                        11.5,
                        t.text_muted,
                    );
                }
            }
        }
        let fy = r.bottom() - 60.0;
        text.draw(
            p,
            &text.fit(&dlg.status, 12.5, cw),
            cx,
            fy - 16.0,
            12.5,
            t.text_muted,
        );
        draw_button(
            self,
            p,
            text,
            Rect::new(cx, fy, 110.0, 36.0),
            &crate::i18n::t("common.close"),
            false,
            true,
        );
        let can_exec = dlg.plan.as_ref().is_some_and(|p| !p.moves.is_empty());
        draw_button(
            self,
            p,
            text,
            Rect::new(r.right() - 24.0 - 180.0, fy, 180.0, 36.0),
            &crate::i18n::t("org.execute_moves"),
            true,
            can_exec,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_well_formed() {
        let presets = organize_presets();
        assert_eq!(presets.len(), 10);
        // Every preset except the catch-all restricts what it matches,
        // so enabling defaults can't vacuum up unrelated files.
        for (label, rule) in &presets[..presets.len() - 1] {
            assert!(
                !rule.extensions.is_empty()
                    || rule.name_contains.is_some()
                    || rule.older_than_days.is_some(),
                "{label} matches everything"
            );
        }
        // Screenshots rule must precede the images rule? No — images
        // rule is first by design (year folders); screenshots preset
        // still catches non-image screenshot names. Document order:
        assert_eq!(presets[0].1.name, "Images");
        assert_eq!(presets[9].1.name, "By extension");
    }

    #[test]
    fn preset_rules_match_expected_files() {
        let presets = organize_presets();
        let rule = |name: &str| {
            presets
                .iter()
                .find(|(_, r)| r.name == name)
                .map(|(_, r)| r.clone())
                .unwrap()
        };
        let now = 1_800_000_000;
        assert!(rule("Images").matches(Path::new("/d/photo.JPG"), 10, now, now));
        assert!(!rule("Images").matches(Path::new("/d/song.mp3"), 10, now, now));
        assert!(rule("Screenshots").matches(Path::new("/d/Screenshot 2026.png"), 10, now, now));
        assert!(rule("Old files").matches(Path::new("/d/old.bin"), 10, now - 100 * 86_400, now));
        assert!(!rule("Old files").matches(Path::new("/d/new.bin"), 10, now, now));
        let dest = rule("Images").destination(
            Path::new("/home/x/Downloads"),
            Path::new("/home/x/Downloads/photo.jpg"),
            now,
        );
        assert!(dest.starts_with("/home/x/Downloads/Pictures/"));
        assert!(dest.ends_with("photo.jpg"));
    }
}
