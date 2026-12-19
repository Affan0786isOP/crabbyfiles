//! Auto-organize dialog on the core library plan
//! (`plan_organize`). Dry-run first: nothing is moved until the
//! user reviews the plan and confirms. Folder compare/sync
//! lives in `compare_depth` on the core `folder_compare` model.
//!
//! Debug hook: `CRABBY_ORGANIZE=1` opens auto-organize for the
//! current folder (add `CRABBY_ORGANIZE_RUN=1` to preview the
//! default rules).

use crate::migration::{draw_button, draw_checkbox, draw_modal_frame, modal_rect};
use crate::*;
use crabby_core::library::{plan_organize, OrganizePlan, OrganizeRule};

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
