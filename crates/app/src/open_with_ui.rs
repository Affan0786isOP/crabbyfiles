//! Open-with chooser + open-decision wiring (Explorer surface
//! over core `open_with`): double-click consults the user's
//! association store and the identification warnings before
//! anything launches; the context menu's *Open with…* shows
//! ranked handler candidates (discovered `.desktop` handlers +
//! `mimeapps.list` on freedesktop systems, user overrides
//! everywhere) with an always-use toggle that records the
//! choice as the type's default. Masquerading executables,
//! dangerous types, unknown types, and always-ask types land
//! in this dialog instead of launching silently; the system
//! default is always one row away, so nothing becomes
//! unopenable. Launching executes the core argv plan directly
//! (never through a shell).

use crate::*;

/// Rows visible at once in the chooser list.
const OPEN_WITH_VISIBLE: usize = 7;
const OPEN_WITH_ROW_H: f32 = 46.0;

pub(crate) struct OpenWithDlg {
    pub path: PathBuf,
    pub name: String,
    pub ident: crabby_core::FileIdentification,
    /// Ranked candidates; the system-default row is implicit
    /// after them (index == candidates.len()).
    pub candidates: Vec<crabby_core::RankedHandler>,
    pub selected: usize,
    pub scroll: usize,
    pub always: bool,
}

impl OpenWithDlg {
    fn row_count(&self) -> usize {
        self.candidates.len() + 1
    }

    fn warning_line(&self) -> Option<String> {
        use crabby_core::OpenWarning;
        // Most severe first: masquerade, dangerous, double
        // extension, macro, mismatch, unknown.
        for warning in &self.ident.warnings {
            if let OpenWarning::Masquerade { claimed, actual } = warning {
                return Some(i18n::tf(
                    "openwith.warning_masquerade",
                    &[("claimed", claimed), ("actual", actual)],
                ));
            }
        }
        for warning in &self.ident.warnings {
            match warning {
                OpenWarning::DangerousExtension { .. } | OpenWarning::ExecutableContent { .. } => {
                    return Some(i18n::t("openwith.warning_dangerous"));
                }
                _ => {}
            }
        }
        for warning in &self.ident.warnings {
            match warning {
                OpenWarning::DoubleExtension { inner, outer } => {
                    return Some(i18n::tf(
                        "openwith.warning_double",
                        &[("inner", inner), ("outer", outer)],
                    ));
                }
                OpenWarning::MacroEnabled { .. } => {
                    return Some(i18n::t("openwith.warning_macro"));
                }
                OpenWarning::ExtensionMismatch { claimed, actual } => {
                    return Some(i18n::tf(
                        "openwith.warning_mismatch",
                        &[("claimed", claimed), ("actual", actual)],
                    ));
                }
                OpenWarning::UnknownType => {
                    return Some(i18n::t("openwith.warning_unknown"));
                }
                _ => {}
            }
        }
        None
    }
}

fn reason_key(reason: crabby_core::HandlerRankReason) -> &'static str {
    use crabby_core::HandlerRankReason as R;
    match reason {
        R::UserOverride => "openwith.reason_default",
        R::MimeAppsDefault => "openwith.reason_system",
        R::RecentUse => "openwith.reason_recent",
        R::MimeAppsAdded => "openwith.reason_associated",
        R::DeclaredMimeType => "openwith.reason_supports",
        R::WildcardMimeType => "openwith.reason_kind",
    }
}

impl App {
    /// Plain open for a file: identification + association
    /// policy first. Returns true when handled here (launched
    /// with a chosen handler, or the chooser is showing);
    /// false means "use the system default as before".
    pub(crate) fn open_file_with_policy(&mut self, entry: &Entry) -> bool {
        let ident = crabby_core::identify_path(&entry.path);
        let paths = vec![entry.path.clone()];
        match crabby_core::plan_open(&ident, &paths, &[], None, &self.associations) {
            crabby_core::OpenDecision::Launch { plan, .. } => {
                self.launch_open_plan(&plan, &entry.name);
                if let Some(mime) = &ident.mime {
                    self.associations.record_use(mime, &plan.handler_id);
                    self.save_associations();
                }
                true
            }
            crabby_core::OpenDecision::Ask { reason, .. } => {
                let _ = reason; // warning banner carries the explanation
                self.show_open_with(entry.path.clone(), entry.name.clone(), ident);
                true
            }
            crabby_core::OpenDecision::SystemDefault { .. } => false,
        }
    }

    /// Context-menu *Open with…* for the single selected file.
    pub(crate) fn open_with_selected(&mut self) {
        let Some(entry) = self.selected_entries().into_iter().next() else {
            return;
        };
        if entry.is_dir {
            self.open_entry(&entry);
            return;
        }
        let ident = crabby_core::identify_path(&entry.path);
        self.show_open_with(entry.path.clone(), entry.name.clone(), ident);
    }

    fn show_open_with(
        &mut self,
        path: PathBuf,
        name: String,
        ident: crabby_core::FileIdentification,
    ) {
        // Handler discovery is freedesktop-only; elsewhere the
        // list is user overrides + the system-default row,
        // which the empty-list copy states honestly.
        let handlers = crabby_core::discover_handlers();
        let mimeapps = crabby_core::load_mimeapps(&crabby_core::mimeapps_dirs());
        let candidates =
            crabby_core::rank_handlers(&ident, &handlers, Some(&mimeapps), &self.associations);
        self.open_with_dlg = Some(OpenWithDlg {
            path,
            name,
            ident,
            candidates,
            selected: 0,
            scroll: 0,
            always: false,
        });
        self.focus = Focus::None;
    }

    pub(crate) fn save_associations(&self) {
        let _ = self.associations.save_to(&self.associations_path);
    }

    /// Execute an argv launch plan. Terminal handlers go
    /// through `$TERMINAL -e` when set; without it they spawn
    /// directly (their output has nowhere to go, which the
    /// status line does not hide).
    fn launch_open_plan(&mut self, plan: &crabby_core::LaunchPlan, file_name: &str) {
        for command in &plan.commands {
            let Some((program, args)) = command.split_first() else {
                continue;
            };
            let result = if plan.terminal {
                match std::env::var("TERMINAL") {
                    Ok(terminal) if !terminal.is_empty() => std::process::Command::new(&terminal)
                        .arg("-e")
                        .arg(program)
                        .args(args)
                        .spawn(),
                    _ => std::process::Command::new(program).args(args).spawn(),
                }
            } else {
                std::process::Command::new(program).args(args).spawn()
            };
            match result {
                Ok(_) => {
                    self.tab().status = i18n::tf(
                        "openwith.opening_with",
                        &[("name", file_name), ("app", &plan.handler_name)],
                    );
                }
                Err(error) => {
                    self.tab().status = i18n::tf(
                        "openwith.launch_failed",
                        &[("app", &plan.handler_name), ("error", &error.to_string())],
                    );
                    return;
                }
            }
        }
    }

    fn choose_open_with(&mut self, row: usize) {
        let Some(dlg) = self.open_with_dlg.take() else {
            return;
        };
        if row >= dlg.candidates.len() {
            // System-default row.
            let _ = platform::shell::open_path(&dlg.path);
            self.tab().status = i18n::tf("main.opening", &[("name", &dlg.name)]);
            return;
        }
        let ranked = &dlg.candidates[row];
        let handler = ranked.handler.clone();
        match crabby_core::build_launch_plan(&handler, std::slice::from_ref(&dlg.path)) {
            Ok(plan) => {
                let mut default_status = None;
                // Associate with the claimed type when there is
                // one: picking a PDF viewer for a masquerading
                // invoice.pdf means "PDF files", not "Windows
                // executables". Masquerades still always ask
                // (plan_open checks before overrides).
                let assoc_mime = dlg
                    .ident
                    .name
                    .mime
                    .clone()
                    .or_else(|| dlg.ident.mime.clone());
                if dlg.always {
                    if let Some(mime) = &assoc_mime {
                        self.associations.set_override_for_mime(mime, &handler);
                        default_status = Some(i18n::tf(
                            "openwith.default_set",
                            &[("app", &handler.name), ("type", mime)],
                        ));
                    } else if let Some(ext) = &dlg.ident.name.extension {
                        self.associations.set_override_for_extension(ext, &handler);
                    }
                }
                if let Some(mime) = &assoc_mime {
                    self.associations.record_use(mime, &handler.id);
                }
                self.save_associations();
                self.launch_open_plan(&plan, &dlg.name);
                if let Some(status) = default_status {
                    // Keep the default-set confirmation visible
                    // over the opening message.
                    self.tab().status = status;
                }
            }
            Err(error) => {
                self.tab().status = i18n::tf(
                    "openwith.launch_failed",
                    &[("app", &handler.name), ("error", &error.to_string())],
                );
            }
        }
    }

    /// Height reserved between the type line and the rows:
    /// two-line warning banner, one-line empty-list note, or
    /// plain breathing room.
    fn open_with_notice_h(dlg: &OpenWithDlg) -> f32 {
        if dlg.warning_line().is_some() {
            60.0
        } else if dlg.candidates.is_empty() {
            28.0
        } else {
            12.0
        }
    }

    fn open_with_rect(dlg: &OpenWithDlg, w: f32, h: f32) -> Rect {
        let bw = 560.0f32.min(w - 40.0);
        let rows = dlg.row_count().min(OPEN_WITH_VISIBLE) as f32;
        let bh = 84.0 + Self::open_with_notice_h(dlg) + rows * OPEN_WITH_ROW_H + 84.0;
        Rect::new((w - bw) / 2.0, ((h - bh) / 2.0).max(16.0), bw, bh)
    }

    fn open_with_rows_top(dlg: &OpenWithDlg, r: Rect) -> f32 {
        r.top() + 84.0 + Self::open_with_notice_h(dlg)
    }

    fn open_with_row_rect(dlg: &OpenWithDlg, r: Rect, visible_row: usize) -> Rect {
        Rect::new(
            r.left() + 16.0,
            Self::open_with_rows_top(dlg, r) + visible_row as f32 * OPEN_WITH_ROW_H,
            r.width() - 32.0,
            OPEN_WITH_ROW_H - 4.0,
        )
    }

    fn open_with_always_rect(r: Rect) -> Rect {
        Rect::new(r.left() + 24.0, r.bottom() - 78.0, r.width() - 48.0, 30.0)
    }

    pub(crate) fn draw_open_with(&self, p: &mut Painter, text: &TextRenderer, w: f32, h: f32) {
        let Some(dlg) = &self.open_with_dlg else {
            return;
        };
        let t = &self.theme;
        p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::from_argb_u32(0x6600_0000));
        let r = Self::open_with_rect(dlg, w, h);
        p.shadow(
            r,
            8.0,
            Point::new(0.0, 8.0),
            24.0,
            Color::from_argb_u32(0x3800_0000),
        );
        p.rounded_rect(r, 8.0, t.dialog_surface());
        p.border(r, 8.0, 1.0, t.border);
        let title = i18n::tf("openwith.title", &[("name", &dlg.name)]);
        text.draw(
            p,
            &text.fit(&title, 18.0, r.width() - 48.0),
            r.left() + 24.0,
            r.top() + 40.0,
            18.0,
            t.text,
        );
        let description = if dlg.ident.verdict == crabby_core::IdentificationVerdict::Mismatch {
            dlg.ident
                .sniffed
                .map(|sniffed| sniffed.description.to_string())
                .or_else(|| dlg.ident.name.description.clone())
        } else {
            dlg.ident.name.description.clone()
        };
        let type_line = match (&description, &dlg.ident.mime) {
            (Some(description), Some(mime)) => format!("{description} · {mime}"),
            (None, Some(mime)) => mime.clone(),
            (Some(description), None) => description.clone(),
            (None, None) => i18n::t("common.unknown"),
        };
        text.draw(
            p,
            &text.fit(&type_line, 12.5, r.width() - 48.0),
            r.left() + 24.0,
            r.top() + 64.0,
            12.5,
            t.text_muted,
        );
        if let Some(warning) = dlg.warning_line() {
            let banner = Rect::new(r.left() + 16.0, r.top() + 76.0, r.width() - 32.0, 52.0);
            p.rounded_rect(banner, 6.0, t.surface_hover);
            p.border(banner, 6.0, 1.0, t.danger);
            // Word-wrap to two lines so the warning is never
            // truncated mid-sentence.
            let max_w = banner.width() - 24.0;
            let mut lines: Vec<String> = vec![String::new()];
            for word in warning.split_whitespace() {
                let current = lines.last_mut().expect("one line");
                let candidate = if current.is_empty() {
                    word.to_string()
                } else {
                    format!("{current} {word}")
                };
                if text.width(&candidate, 12.5) <= max_w || current.is_empty() {
                    *current = candidate;
                } else if lines.len() < 2 {
                    lines.push(word.to_string());
                } else {
                    let last = lines.last_mut().expect("two lines");
                    *last = format!("{last} {word}");
                }
            }
            for (index, line) in lines.iter().enumerate() {
                text.draw(
                    p,
                    &text.fit(line, 12.5, max_w),
                    banner.left() + 12.0,
                    banner.top() + 22.0 + index as f32 * 17.0,
                    12.5,
                    t.danger,
                );
            }
        } else if dlg.candidates.is_empty() {
            text.draw(
                p,
                &text.fit(&i18n::t("openwith.no_handlers"), 12.5, r.width() - 48.0),
                r.left() + 24.0,
                r.top() + 88.0,
                12.5,
                t.text_muted,
            );
        }
        let visible = dlg.row_count().min(OPEN_WITH_VISIBLE);
        for visible_row in 0..visible {
            let row = dlg.scroll + visible_row;
            if row >= dlg.row_count() {
                break;
            }
            let rect = Self::open_with_row_rect(dlg, r, visible_row);
            let selected = row == dlg.selected;
            if selected {
                p.rounded_rect(rect, 6.0, t.surface_selected);
                p.border(rect, 6.0, 1.0, t.accent);
            }
            let (label, sub) = if row < dlg.candidates.len() {
                let ranked = &dlg.candidates[row];
                (
                    ranked.handler.name.clone(),
                    i18n::t(reason_key(ranked.reason)),
                )
            } else {
                (
                    i18n::t("openwith.system_default"),
                    i18n::t("openwith.system_default_sub"),
                )
            };
            text.draw(
                p,
                &text.fit(&label, 14.0, rect.width() - 32.0),
                rect.left() + 16.0,
                rect.top() + 20.0,
                14.0,
                t.text,
            );
            text.draw(
                p,
                &text.fit(&sub, 11.5, rect.width() - 32.0),
                rect.left() + 16.0,
                rect.top() + 37.0,
                11.5,
                t.text_muted,
            );
        }
        // Always-use toggle.
        let always_rect = Self::open_with_always_rect(r);
        let box_rect = Rect::new(always_rect.left(), always_rect.center().y - 9.0, 18.0, 18.0);
        p.rounded_rect(box_rect, 4.0, if dlg.always { t.accent } else { t.control });
        p.border(box_rect, 4.0, 1.0, t.border);
        if dlg.always {
            text.draw(
                p,
                "✓",
                box_rect.center().x - text.width("✓", 12.0) / 2.0,
                box_rect.center().y + 4.5,
                12.0,
                t.accent_text,
            );
        }
        let type_name = dlg
            .ident
            .name
            .mime
            .clone()
            .or_else(|| dlg.ident.mime.clone())
            .or_else(|| {
                dlg.ident
                    .name
                    .extension
                    .as_ref()
                    .map(|ext| format!(".{ext}"))
            })
            .unwrap_or_default();
        let always_label = i18n::tf("openwith.always", &[("type", &type_name)]);
        text.draw(
            p,
            &text.fit(&always_label, 12.5, always_rect.width() - 32.0),
            always_rect.left() + 28.0,
            always_rect.center().y + 4.5,
            12.5,
            t.text,
        );
        text.draw(
            p,
            &i18n::t("openwith.hint"),
            r.left() + 24.0,
            r.bottom() - 20.0,
            11.5,
            t.text_faint,
        );
    }

    pub(crate) fn open_with_click(&mut self, x: f32, y: f32, w: f32, h: f32) -> bool {
        let Some(dlg) = &self.open_with_dlg else {
            return false;
        };
        let r = Self::open_with_rect(dlg, w, h);
        let pt = Point::new(x, y);
        if !r.contains(pt) {
            self.open_with_dlg = None;
            return true;
        }
        if Self::open_with_always_rect(r).contains(pt) {
            if let Some(dlg) = &mut self.open_with_dlg {
                dlg.always = !dlg.always;
            }
            return true;
        }
        let visible = dlg.row_count().min(OPEN_WITH_VISIBLE);
        for visible_row in 0..visible {
            if Self::open_with_row_rect(dlg, r, visible_row).contains(pt) {
                let row = dlg.scroll + visible_row;
                self.choose_open_with(row);
                return true;
            }
        }
        true
    }

    pub(crate) fn open_with_key(&mut self, key: Key, _mods: Modifiers) -> bool {
        if self.open_with_dlg.is_none() {
            return false;
        }
        match key {
            Key::Escape => self.open_with_dlg = None,
            Key::Enter => {
                let row = self.open_with_dlg.as_ref().map(|d| d.selected).unwrap_or(0);
                self.choose_open_with(row);
            }
            Key::Up | Key::Down => {
                if let Some(dlg) = &mut self.open_with_dlg {
                    let count = dlg.row_count();
                    dlg.selected = if key == Key::Up {
                        dlg.selected.saturating_sub(1)
                    } else {
                        (dlg.selected + 1).min(count - 1)
                    };
                    if dlg.selected < dlg.scroll {
                        dlg.scroll = dlg.selected;
                    } else if dlg.selected >= dlg.scroll + OPEN_WITH_VISIBLE {
                        dlg.scroll = dlg.selected + 1 - OPEN_WITH_VISIBLE;
                    }
                }
            }
            Key::Tab | Key::Space => {
                if let Some(dlg) = &mut self.open_with_dlg {
                    dlg.always = !dlg.always;
                }
            }
            _ => {}
        }
        true
    }
}
