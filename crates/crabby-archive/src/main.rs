//! Crabby Archive — standalone archive manager on the Crabby UI
//! engine (own platform/render/text/theme crates, no frameworks).
//!
//! Open/list/extract/test ZIP, TAR, TAR.GZ, gzip/xz/bzip2/zstd, 7z
//! and RAR5 (stored) via crabby-core; create ZIP/TAR/TAR.GZ/7Z from
//! a drag-and-drop queue (the Format button cycles all four).
//! Password-protected entries are detected and flagged; ZIP
//! password decryption (traditional ZipCrypto and WinZip AES)
//! and 7z AES-256 decryption are supported in the model, and
//! this window prompts for the password (masked input, wrong-
//! password retry, cancel) when opening a header-encrypted
//! archive or previewing / extracting / testing encrypted
//! entries. The password is used for that one operation only:
//! never retained, logged, or persisted, so the next encrypted
//! operation prompts again. ZIP strong/RAR encryption is
//! refused with the reason and never prompts or fakes success.
//!
//! Usage: crabby-archive [--theme light|dark|glass] [ARCHIVE]
//! Drop an archive on the window to open it; drop other files to
//! queue them for a new archive. Filter box + Sort cycle the
//! listing, Preview shows a bounded text/hex preview of the
//! selected entry, the overwrite mode (skip/replace/fail) is
//! explicit, Ctrl+click multi-selects, queue rows have a remove
//! control. Keys: E extract all, T test, I inspect, P preview,
//! arrows move selection, Ctrl+F focuses the filter.
//! QA hooks: CRABBY_ARCHIVE_RENDER=/path/out.ppm renders headless
//! and exits; CRABBY_ARCHIVE_DEMO=1 loads the labeled sample,
//! queues two sample files, and runs the integrity test;
//! CRABBY_ARCHIVE_DIALOG=preview|inspect|password|password-error|none
//! (password states preview the first entry, prompting if it is
//! encrypted; a dummy masked value / rejected attempt is shown
//! for screenshot QA only), CRABBY_ARCHIVE_FILTER=text,
//! CRABBY_ARCHIVE_SORT=name|size|modified,
//! CRABBY_ARCHIVE_FORMAT=zip|tar|tar.gz|7z preselects the create format,
//! CRABBY_ARCHIVE_RENDER_STATE=filtered|multi-select|no-matches
//! drives the sample into those listing states for screenshot QA.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use crabby_archive::analysis::preflight_create;
use crabby_archive::password_prompt::{
    password_required, scrub_password, wrong_password, PasswordPrompt,
};
use crabby_archive::{
    analyze_listing, format_label, format_size, looks_like_archive, sample_archive, ArchiveDoc,
    CreateFormat, CreateSpec, DropQueue, EntryPreview, EntryStatus, EntryView, Overwrite,
    QueueState, Result as ArchiveResult, SortKey,
};
use crabby_suite_ui::chrome as suite;
use crabby_text::{AlphaBitmap, Font};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::{Theme, ThemeKind};

const CRAB: Color = Color::rgb(0xf0, 0x64, 0x23);
/// Density-scaled (was const 52.0 at 100%).
fn title_h() -> f32 {
    52.0 / 56.0 * crabby_suite_ui::density_metrics().title_h
}
/// Density-scaled (was const 48.0 at 100%).
fn cmd_h() -> f32 {
    48.0 * crabby_suite_ui::current_density()
        .ui()
        .max(crabby_suite_ui::current_density().text())
}
/// Density-scaled (was const 30.0 at 100%).
fn status_h() -> f32 {
    30.0 / 32.0 * crabby_suite_ui::density_metrics().status_h
}
const SIDE_W: f32 = 272.0;
/// Density-scaled (was const 34.0 at 100%).
fn row_h() -> f32 {
    34.0 / 40.0 * crabby_suite_ui::density_metrics().row_h
}

// ---------- text (same pattern as crabby-terminal) ----------
struct Text {
    font: Option<Font>,
    cache: RefCell<HashMap<(char, u32), AlphaBitmap>>,
}
impl Text {
    fn load() -> Self {
        // Shared density/scale/text settings (Shell/Explorer
        // Settings) drive this app's text, buttons and rows.
        static DENSITY_ONCE: std::sync::Once = std::sync::Once::new();
        DENSITY_ONCE.call_once(|| {
            crabby_suite_ui::load_and_publish_density();
        });
        Self {
            font: crabby_text::load_ui_font(),
            cache: RefCell::new(HashMap::new()),
        }
    }
    fn width(&self, s: &str, size: f32) -> f32 {
        let size = size * crabby_suite_ui::current_density().text();
        self.font
            .as_ref()
            .map(|f| f.measure(s, size))
            .unwrap_or(s.len() as f32 * size * 0.55)
    }
    fn fit(&self, s: &str, size: f32, max: f32) -> String {
        if self.width(s, size) <= max {
            return s.into();
        }
        let mut out = String::new();
        for ch in s.chars() {
            if self.width(&out, size) + self.width("…", size) > max {
                break;
            }
            out.push(ch);
        }
        out.push('…');
        out
    }
    fn draw(&self, p: &mut Painter, s: &str, x: f32, baseline: f32, size: f32, color: Color) {
        let size = size * crabby_suite_ui::current_density().text();
        let Some(font) = &self.font else { return };
        let k = p.scale();
        let mut pen = x;
        for ch in s.chars() {
            let adv = font.advance(font.glyph_id(ch)) * size / font.units_per_em() as f32;
            let ds = size * k;
            let key = (ch, (ds * 16.0).round() as u32);
            let mut cache = self.cache.borrow_mut();
            if !cache.contains_key(&key) {
                cache.insert(key, font.rasterize(font.glyph_id(ch), ds));
            }
            let bmp = &cache[&key];
            p.glyph_at(
                bmp,
                pen + bmp.left as f32 / k,
                baseline - bmp.top as f32 / k,
                color,
            );
            drop(cache);
            pen += adv;
        }
    }
    fn draw_right(
        &self,
        p: &mut Painter,
        s: &str,
        right: f32,
        baseline: f32,
        size: f32,
        color: Color,
    ) {
        let w = self.width(s, size);
        self.draw(p, s, right - w, baseline, size, color);
    }
}

// ---------- app ----------
/// Operation waiting on the password prompt. Carries everything
/// needed to retry after a wrong password and to report a
/// cancel honestly; never carries the password itself.
#[derive(Clone)]
enum Pending {
    Open(PathBuf),
    Preview { index: usize, name: String },
    Extract { indices: Vec<usize>, label: String },
    Test,
}

struct App {
    theme: Theme,
    doc: ArchiveDoc,
    is_sample: bool,
    /// Selected entry indices (into `doc.entries`); Ctrl+click
    /// toggles membership for multi-extract.
    selected: Vec<usize>,
    scroll: usize,
    hover: Point,
    drag_over: bool,
    queue: DropQueue,
    spec: CreateSpec,
    status: String,
    inspect: bool,
    filter: String,
    filter_focused: bool,
    sort: SortKey,
    overwrite: Overwrite,
    preview: Option<(String, Vec<String>)>,
    /// Modal password prompt, when an encrypted operation is
    /// waiting on one. While set, it owns keyboard/clicks.
    prompt: Option<PasswordPrompt<Pending>>,
}

impl App {
    fn new(theme: Theme) -> Self {
        Self {
            theme,
            doc: sample_archive(),
            is_sample: true,
            selected: vec![1],
            scroll: 0,
            hover: Point::new(-100.0, -100.0),
            drag_over: false,
            queue: DropQueue::new(),
            spec: CreateSpec::default(),
            status: "Sample archive shown. Drop a real archive to open it, or drop files to queue a new one.".into(),
            inspect: false,
            filter: String::new(),
            filter_focused: false,
            sort: SortKey::ArchiveOrder,
            overwrite: Overwrite::Skip,
            preview: None,
            prompt: None,
        }
    }
    fn open(&mut self, path: PathBuf) {
        match self.try_open(&path, None) {
            Ok(()) => {}
            Err(e) if password_required(&e) => {
                // Header-encrypted archive (7z): even the
                // listing needs the password.
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                self.show_prompt(
                    Pending::Open(path),
                    format!(
                        "{name} is encrypted, including its file listing. Enter its password to open it."
                    ),
                );
            }
            Err(e) => self.status = format!("Could not open {}: {e}", path.display()),
        }
    }
    fn try_open(&mut self, path: &PathBuf, password: Option<&[u8]>) -> ArchiveResult<()> {
        let doc = ArchiveDoc::open_path_with_password(path, password)?;
        self.status = format!("Opened {} — {}", doc.display_name, doc.listing_summary());
        self.doc = doc;
        self.is_sample = false;
        self.selected.clear();
        self.scroll = 0;
        self.preview = None;
        Ok(())
    }

    /// Show the modal password prompt for `pending`. The
    /// password is used for that one operation only and is
    /// never retained, logged, or persisted.
    fn show_prompt(&mut self, pending: Pending, detail: String) {
        self.inspect = false;
        self.preview = None;
        self.filter_focused = false;
        self.prompt = Some(PasswordPrompt::new(pending, "Password required", detail));
        self.status =
            "Password required. It is used once and never stored. Enter to unlock, Esc to cancel."
                .into();
    }

    /// Enter / Unlock button: run the pending operation with
    /// the typed password exactly once, scrub our copy, then
    /// close on success, keep the prompt (error state, empty
    /// field) on a wrong password, or close and report any
    /// other failure honestly.
    fn submit_prompt(&mut self) {
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        let pending = prompt.action().clone();
        let mut password = prompt.take_password();
        let result: ArchiveResult<()> = match &pending {
            Pending::Open(path) => self.try_open(path, Some(&password)),
            Pending::Preview { index, .. } => self.try_preview(*index, Some(&password)),
            Pending::Extract { indices, .. } => self.try_extract(indices, Some(&password)),
            Pending::Test => {
                let report = self.doc.test_integrity_with_password(Some(&password));
                let wrong = report.results.iter().any(
                    |(_, st)| matches!(st, EntryStatus::Failed(m) if m.contains("wrong password")),
                );
                if wrong {
                    // Synthesized so the shared reject path
                    // below handles it like the other actions.
                    Err(crabby_archive::password_prompt::wrong_password_error())
                } else {
                    self.status = report.summary();
                    Ok(())
                }
            }
        };
        scrub_password(&mut password);
        match result {
            Ok(()) => self.prompt = None,
            Err(e) if wrong_password(&e) => {
                if let Some(prompt) = &mut self.prompt {
                    let attempts = prompt.reject(format!(
                        "That password was rejected ({e}). Check it and try again, or Cancel."
                    ));
                    self.status = format!(
                        "Password rejected (attempt {attempts}). Nothing was decrypted; prompt kept open for retry."
                    );
                }
            }
            Err(e) => {
                self.prompt = None;
                self.status = match &pending {
                    Pending::Open(path) => {
                        format!("Could not open {}: {e}", path.display())
                    }
                    Pending::Preview { name, .. } => {
                        format!("Preview unavailable for {name}: {e}")
                    }
                    Pending::Extract { .. } => format!("Extract failed: {e}"),
                    Pending::Test => format!("Test failed: {e}"),
                };
            }
        }
    }

    /// Esc / Cancel button: discard the typed password and
    /// say plainly what did not happen.
    fn cancel_prompt(&mut self) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        self.status = match prompt.cancel() {
            Pending::Open(path) => format!(
                "Open cancelled — {} was not opened; current archive unchanged.",
                path.display()
            ),
            Pending::Preview { name, .. } => {
                format!("Preview cancelled — {name} was not decrypted.")
            }
            Pending::Extract { label, .. } => {
                format!("Extract cancelled — {label} was not extracted; nothing written.")
            }
            Pending::Test => "Test cancelled — password-protected entries were not tested.".into(),
        };
    }
    fn extract_dest(&self) -> PathBuf {
        let base = self
            .doc
            .path
            .as_ref()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let stem = self
            .doc
            .display_name
            .trim_end_matches(" (sample)")
            .rsplit('.')
            .last()
            .unwrap_or("archive")
            .to_string();
        let stem = if stem.is_empty() || stem == self.doc.display_name {
            "archive".to_string()
        } else {
            self.doc
                .display_name
                .trim_end_matches(" (sample)")
                .strip_suffix(&format!(".{stem}"))
                .unwrap_or("archive")
                .to_string()
        };
        base.join(format!("{stem}-extracted"))
    }
    fn extract(&mut self, only_selected: bool) {
        let indices: Vec<usize> = if only_selected {
            if self.selected.is_empty() {
                self.status = "Select an entry first, or use Extract All.".into();
                return;
            }
            self.selected.clone()
        } else {
            (0..self.doc.entries.len()).collect()
        };
        match self.try_extract(&indices, None) {
            Ok(()) => {}
            Err(e) if password_required(&e) => {
                let encrypted = indices
                    .iter()
                    .filter(|&&i| self.doc.entries[i].encryption.is_encrypted())
                    .count();
                let label = if indices.len() == 1 {
                    self.doc.entries[indices[0]].name.clone()
                } else {
                    format!("{} entries", indices.len())
                };
                let detail = format!(
                    "{label} in {} {} password-protected ({encrypted} encrypted). Enter the archive password to extract.",
                    self.doc.display_name,
                    if indices.len() == 1 { "is" } else { "include" }
                );
                self.show_prompt(Pending::Extract { indices, label }, detail);
            }
            Err(e) => self.status = format!("Extract failed: {e}"),
        }
    }
    fn try_extract(&mut self, indices: &[usize], password: Option<&[u8]>) -> ArchiveResult<()> {
        let dest = self.extract_dest();
        let r = self
            .doc
            .extract_with_password(indices, &dest, self.overwrite, password)?;
        self.status = format!(
            "Extracted {} file{} ({}) to {}{}{}",
            r.written.len(),
            if r.written.len() == 1 { "" } else { "s" },
            format_size(r.bytes_written),
            dest.display(),
            if r.skipped.is_empty() {
                String::new()
            } else {
                format!(" — {} already existed, skipped", r.skipped.len())
            },
            // Inexact modification-time stamps are named, never
            // silently claimed as restored.
            r.mtime_warning_summary()
                .map(|w| format!(" — {w}"))
                .unwrap_or_default()
        );
        Ok(())
    }
    fn test(&mut self) {
        // Encrypted entries the model can decrypt get a prompt
        // so they are verified, not skipped. Undecryptable
        // encryption (ZIP strong/RAR) never prompts.
        if self.doc.has_decryptable_encrypted() {
            let detail = format!(
                "{} password-protected {} in {} will be decrypted and verified. Enter the archive password to test them.",
                self.doc.encrypted_count(),
                if self.doc.encrypted_count() == 1 {
                    "entry"
                } else {
                    "entries"
                },
                self.doc.display_name
            );
            self.show_prompt(Pending::Test, detail);
        } else {
            self.status = self.doc.test_integrity().summary();
        }
    }
    fn create(&mut self) {
        if self.queue.ready_count() == 0 {
            self.status = "Queue is empty — drop files on the window first.".into();
            return;
        }
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut out = cwd.join(format!("crabby-archive.{}", self.spec.format.extension()));
        let mut n = 1;
        while out.exists() {
            out = cwd.join(format!(
                "crabby-archive-{n}.{}",
                self.spec.format.extension()
            ));
            n += 1;
        }
        match self.queue.create_file(self.spec, &out) {
            Ok((bytes, warnings)) => {
                self.status = format!(
                    "Created {} ({}, {}){}",
                    out.display(),
                    self.spec.format.label(),
                    format_size(bytes),
                    if warnings.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", warnings.join("; "))
                    }
                );
                self.queue.clear();
                self.open(out);
            }
            Err(e) => self.status = format!("Create failed: {e}"),
        }
    }
    fn drop_files(&mut self, paths: Vec<PathBuf>) {
        self.drag_over = false;
        if paths.len() == 1 && looks_like_archive(&paths[0]) {
            self.open(paths.into_iter().next().unwrap());
            return;
        }
        let added = self.queue.add_paths(&paths);
        self.status = format!(
            "Queued {added} item{} for a new {} archive ({} ready). Pick format/level, then Create.",
            if added == 1 { "" } else { "s" },
            self.spec.format.label(),
            self.queue.ready_count()
        );
    }
    fn visible(&self) -> Vec<EntryView> {
        self.doc.visible_entries(&self.filter, self.sort)
    }

    fn sort_label(&self) -> &'static str {
        match self.sort {
            SortKey::ArchiveOrder => "Archive order",
            SortKey::Name => "Name",
            SortKey::SizeDesc => "Largest first",
            SortKey::SizeAsc => "Smallest first",
            SortKey::ModifiedDesc => "Newest first",
        }
    }

    fn cycle_sort(&mut self) {
        self.sort = match self.sort {
            SortKey::ArchiveOrder => SortKey::Name,
            SortKey::Name => SortKey::SizeDesc,
            SortKey::SizeDesc => SortKey::SizeAsc,
            SortKey::SizeAsc => SortKey::ModifiedDesc,
            SortKey::ModifiedDesc => SortKey::ArchiveOrder,
        };
        self.scroll = 0;
        self.status = format!("Sorted by {}.", self.sort_label());
    }

    fn overwrite_label(&self) -> &'static str {
        match self.overwrite {
            Overwrite::Skip => "Skip existing",
            Overwrite::Replace => "Replace existing",
            Overwrite::Fail => "Fail if exists",
        }
    }

    fn cycle_overwrite(&mut self) {
        self.overwrite = match self.overwrite {
            Overwrite::Skip => Overwrite::Replace,
            Overwrite::Replace => Overwrite::Fail,
            Overwrite::Fail => Overwrite::Skip,
        };
        self.status = format!("Extract will: {}.", self.overwrite_label());
    }

    /// Bounded preview of the (first) selected entry. Text is
    /// line-wrapped by the dialog; binary shows a hex head and
    /// says so; encrypted/link entries surface the refusal.
    fn open_preview(&mut self) {
        let Some(&index) = self.selected.first() else {
            self.status = "Select an entry first, then Preview.".into();
            return;
        };
        match self.try_preview(index, None) {
            Ok(()) => {}
            Err(e) if password_required(&e) => {
                let name = self.doc.entries[index].name.clone();
                let detail = format!(
                    "{name} in {} is password-protected. Enter the archive password to preview it.",
                    self.doc.display_name
                );
                self.show_prompt(Pending::Preview { index, name }, detail);
            }
            Err(e) => {
                let name = self.doc.entries[index].name.clone();
                self.preview = Some((name, vec![format!("Preview unavailable: {e}")]));
            }
        }
    }
    fn try_preview(&mut self, index: usize, password: Option<&[u8]>) -> ArchiveResult<()> {
        let name = self.doc.entries[index].name.clone();
        let lines = match self
            .doc
            .preview_entry_with_password(index, 64 * 1024, password)?
        {
            EntryPreview::Directory => {
                vec!["Directory entry - nothing to preview.".to_string()]
            }
            EntryPreview::Text {
                text,
                truncated,
                total_bytes,
            } => {
                let mut lines: Vec<String> = text.lines().take(20).map(|l| l.to_string()).collect();
                if lines.is_empty() {
                    lines.push("(empty file)".into());
                }
                if truncated || text.lines().count() > 20 {
                    lines.push(format!(
                        "... preview truncated ({} total)",
                        format_size(total_bytes)
                    ));
                }
                lines
            }
            EntryPreview::Binary {
                hex_head,
                total_bytes,
            } => vec![
                format!("Binary entry ({}). First bytes:", format_size(total_bytes)),
                hex_head,
            ],
        };
        self.preview = Some((name, lines));
        Ok(())
    }

    /// Inspect dialog lines: structural probe + listing health
    /// + create-queue preflight, all engine-computed.
    fn inspect_lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!("Archive: {}", self.doc.display_name),
            format!(
                "Format: {} · {}",
                format_label(self.doc.format),
                format_size(self.doc.archive_size)
            ),
            format!("Entries: {}", self.doc.entries.len()),
        ];
        let probe = &self.doc.probe;
        if let Some(z) = &probe.zip {
            lines.push(format!(
                "ZIP: {} entries in central directory{}",
                z.entries_total,
                if z.zip64 { " · ZIP64" } else { "" }
            ));
            if z.multi_disk {
                lines.push("Multi-disk archive: other volumes are required.".into());
            }
            if let Some(n) = z.encrypted_entries {
                lines.push(format!("Encrypted entries: {n} (traditional ZIP password, WinZip AES and 7z AES-256 supported; ZIP strong/RAR not)"));
            }
        }
        if let Some(t) = &probe.tar {
            lines.push(format!(
                "TAR {}: {} headers, {} bad checksums{}",
                t.variant.label(),
                t.headers_scanned,
                t.bad_checksums,
                if t.truncated { " · truncated" } else { "" }
            ));
        }
        if let Some(g) = &probe.gzip {
            lines.push(format!(
                "Gzip header: {}",
                g.original_name
                    .clone()
                    .unwrap_or_else(|| "no original name".into())
            ));
        }
        if let Some(split) = &probe.split {
            lines.push(format!(
                "Split volume: {} ({})",
                split.base_name, split.scheme
            ));
        }
        if probe.needs_other_volumes() {
            lines.push("This file alone cannot be extracted.".into());
        }
        for w in &probe.warnings {
            lines.push(format!("Warning: {w}"));
        }
        let health = analyze_listing(&self.doc.entries);
        lines.push(format!("Listing health: {}", health.summary()));
        for (name, size) in health.largest.iter().take(3) {
            lines.push(format!("Largest: {name} ({})", format_size(*size)));
        }
        match self.queue.expand() {
            Ok((items, warnings)) => {
                let pf = preflight_create(&items);
                lines.push(format!("Create queue preflight: {}", pf.summary()));
                for w in warnings.iter().take(3) {
                    lines.push(format!("Queue warning: {w}"));
                }
            }
            Err(e) => lines.push(format!("Create queue preflight unavailable: {e}")),
        }
        if self.is_sample {
            lines.push("Sample archive: probe values are illustrative.".into());
        }
        lines
    }
    fn cycle_theme(&mut self) {
        self.theme = match self.theme.kind {
            ThemeKind::Light => suite::theme_for(ThemeKind::Dark),
            ThemeKind::Dark => suite::theme_for(ThemeKind::Glass),
            ThemeKind::Glass => suite::theme_for(ThemeKind::Light),
        };
    }
    fn theme_label(&self) -> &'static str {
        match self.theme.kind {
            ThemeKind::Light => "Light",
            ThemeKind::Dark => "Dark",
            ThemeKind::Glass => "Glass",
        }
    }
}

// ---------- layout ----------
#[derive(Clone, Copy, PartialEq)]
enum Btn {
    ExtractAll,
    ExtractSelected,
    Test,
    Inspect,
    Format,
    Level,
    Create,
    ClearQueue,
    Theme,
}

fn buttons(w: f32, app: &App) -> Vec<(Btn, Rect, String, bool)> {
    // (id, rect, label, primary)
    let y = title_h() + 8.0;
    let mut x = 14.0;
    let mut out = Vec::new();
    let mut push =
        |id: Btn, label: String, width: f32, primary: bool, gap: f32, out: &mut Vec<_>| {
            out.push((id, Rect::new(x, y, width, 32.0), label, primary));
            x += width + 8.0 + gap;
        };
    push(
        Btn::ExtractAll,
        "Extract All".into(),
        104.0,
        true,
        0.0,
        &mut out,
    );
    push(
        Btn::ExtractSelected,
        "Extract Selected".into(),
        138.0,
        false,
        0.0,
        &mut out,
    );
    push(Btn::Test, "Test".into(), 64.0, false, 0.0, &mut out);
    push(Btn::Inspect, "Inspect".into(), 84.0, false, 14.0, &mut out);
    push(
        Btn::Format,
        format!("Format: {}", app.spec.format.label()),
        118.0,
        false,
        0.0,
        &mut out,
    );
    push(
        Btn::Level,
        format!("Level: {}", app.spec.level.label()),
        168.0,
        false,
        0.0,
        &mut out,
    );
    push(
        Btn::Create,
        format!("Create Archive ({})", app.queue.ready_count()),
        168.0,
        app.queue.ready_count() > 0,
        0.0,
        &mut out,
    );
    push(
        Btn::ClearQueue,
        "Clear Queue".into(),
        104.0,
        false,
        0.0,
        &mut out,
    );
    out.push((
        Btn::Theme,
        Rect::new(w - 132.0, 10.0, 118.0, 32.0),
        format!("Theme: {}", app.theme_label()),
        false,
    ));
    out
}

fn table_rect(w: f32, h: f32) -> Rect {
    Rect::new(
        SIDE_W + 14.0,
        title_h() + cmd_h() + 58.0,
        (w - SIDE_W - 28.0).max(200.0),
        (h - title_h() - cmd_h() - status_h() - 70.0).max(120.0),
    )
}

/// Listing controls row above the table: filter field, Sort,
/// Preview, overwrite mode. (filter, sort, preview, overwrite)
fn listing_controls(w: f32) -> (Rect, Rect, Rect, Rect) {
    let x = SIDE_W + 14.0;
    let y = title_h() + cmd_h() + 12.0;
    let table_w = (w - SIDE_W - 28.0).max(200.0);
    let filter = Rect::new(x, y, (table_w - 560.0).max(160.0), 34.0);
    let sort = Rect::new(filter.right() + 8.0, y, 196.0, 34.0);
    let preview = Rect::new(sort.right() + 8.0, y, 104.0, 34.0);
    let overwrite = Rect::new(preview.right() + 8.0, y, 220.0, 34.0);
    (filter, sort, preview, overwrite)
}

/// Sidebar geometry shared by draw + click (queue row remove).
fn sidebar_rect(h: f32) -> Rect {
    Rect::new(
        14.0,
        title_h() + cmd_h() + 12.0,
        SIDE_W - 14.0,
        h - title_h() - cmd_h() - status_h() - 24.0,
    )
}

/// Baseline y of the first create-queue row in the sidebar.
fn queue_first_baseline(h: f32) -> f32 {
    sidebar_rect(h).y() + 216.0
}

// ---------- drawing ----------
fn draw_folder(p: &mut Painter, x: f32, y: f32) {
    let c = Color::rgb(0xf2, 0xc1, 0x4c);
    p.rounded_rect(Rect::new(x, y + 3.0, 20.0, 14.0), 3.0, c);
    p.rounded_rect(Rect::new(x, y, 10.0, 6.0), 2.0, c);
}
fn draw_file(p: &mut Painter, x: f32, y: f32, t: &Theme) {
    p.rounded_rect(Rect::new(x + 3.0, y, 14.0, 18.0), 2.0, t.control);
    p.border(Rect::new(x + 3.0, y, 14.0, 18.0), 2.0, 1.0, t.border);
    p.fill_rect(Rect::new(x + 6.0, y + 5.0, 8.0, 2.0), CRAB);
    p.fill_rect(Rect::new(x + 6.0, y + 9.0, 8.0, 2.0), t.text_faint);
    p.fill_rect(Rect::new(x + 6.0, y + 13.0, 5.0, 2.0), t.text_faint);
}

/// Word-wrap to at most two lines, ellipsizing overflow, so
/// dialog text never overlaps or runs past its panel.
fn wrap_two(text: &Text, s: &str, size: f32, max_w: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let cand = if cur.is_empty() {
            word.to_string()
        } else {
            format!("{cur} {word}")
        };
        if text.width(&cand, size) <= max_w {
            cur = cand;
        } else {
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            cur = word.to_string();
            if lines.len() == 2 {
                break;
            }
        }
    }
    if lines.len() < 2 && !cur.is_empty() {
        lines.push(cur);
    }
    // Ellipsize the second line if words were dropped.
    let dropped = lines.join(" ").split_whitespace().count() < s.split_whitespace().count();
    if let Some(last) = lines.last_mut() {
        if dropped {
            *last = text.fit(&format!("{last} …"), size, max_w);
        } else {
            *last = text.fit(last, size, max_w);
        }
    }
    lines
}

/// Password dialog geometry shared by draw + click:
/// (dialog, password field, Unlock button, Cancel button).
fn prompt_rects(w: f32, h: f32, has_error: bool) -> (Rect, Rect, Rect, Rect) {
    let dw = (w - 80.0).clamp(360.0, 540.0);
    let dh = if has_error { 344.0 } else { 292.0 };
    let d = Rect::new((w - dw) / 2.0, ((h - dh) / 2.0).max(16.0), dw, dh);
    let field = Rect::new(d.x() + 24.0, d.y() + 154.0, dw - 48.0, 40.0);
    let unlock = Rect::new(d.right() - 24.0 - 130.0, d.bottom() - 58.0, 130.0, 38.0);
    let cancel = Rect::new(unlock.x() - 10.0 - 110.0, d.bottom() - 58.0, 110.0, 38.0);
    (d, field, unlock, cancel)
}

fn draw_lock(p: &mut Painter, cx: f32, cy: f32, color: Color) {
    // Shackle: rounded border whose lower half the body covers.
    p.border(Rect::new(cx - 7.0, cy - 13.0, 14.0, 16.0), 7.0, 3.0, color);
    // Body + keyhole.
    p.rounded_rect(Rect::new(cx - 11.0, cy - 2.0, 22.0, 16.0), 3.5, color);
    p.circle(Point::new(cx, cy + 4.0), 3.0, Color::WHITE);
    p.fill_rect(Rect::new(cx - 1.2, cy + 5.0, 2.4, 5.0), Color::WHITE);
}

fn draw(app: &App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let t = &app.theme;
    let mut p = Painter::new(fb);
    p.set_scale(scale);
    suite::draw_background(&mut p, w, h, t.kind, &suite::palette(t.kind));

    // Title bar: navy chrome in every theme (suite identity).
    let pal = suite::palette(t.kind);
    suite::panel_gradient(
        &mut p,
        Rect::new(0.0, 0.0, w, title_h()),
        pal.chrome_top,
        pal.chrome_bottom,
        t.is_glass(),
    );
    p.fill_rect(Rect::new(0.0, title_h() - 1.0, w, 1.0), pal.accent);
    suite::button_surface(
        &mut p,
        Rect::new(14.0, 10.0, 32.0, 32.0),
        suite::Btn::Accent,
        &pal,
        suite::BtnState::default(),
    );
    suite::crab_mark(&mut p, Point::new(30.0, 27.0), 9.0, Color::WHITE);
    text.draw(&mut p, "Crabby Archive", 56.0, 25.0, 16.0, Color::WHITE);
    let sub = format!(
        "{}  ·  {}  ·  {} files  ·  {}{}",
        app.doc.display_name,
        format_label(app.doc.format),
        app.doc.file_count(),
        format_size(app.doc.archive_size),
        if app.is_sample { "  ·  SAMPLE" } else { "" }
    );
    text.draw(
        &mut p,
        &text.fit(&sub, 12.0, w - 430.0),
        56.0,
        43.0,
        12.0,
        Color::rgb(0xb4, 0xc4, 0xd8),
    );

    // Command bar buttons.
    for (_, r, label, primary) in buttons(w, app) {
        let hov = r.contains(app.hover);
        let pal = suite::palette(t.kind);
        let style = if primary {
            suite::Btn::Accent
        } else {
            suite::Btn::Normal
        };
        let (fg, _) = suite::button_surface(
            &mut p,
            r,
            style,
            &pal,
            suite::BtnState {
                hover: hov,
                ..Default::default()
            },
        );
        let label = text.fit(&label, 13.0, r.width() - 14.0);
        let lw = text.width(&label, 13.0);
        text.draw(
            &mut p,
            &label,
            r.center().x - lw / 2.0,
            r.center().y + 4.5,
            13.0,
            fg,
        );
    }

    // Sidebar: archive info + create queue.
    let side = sidebar_rect(h);
    if t.is_glass() {
        p.glass_panel(side, 12.0, t.surface, 18.0);
    } else {
        p.rounded_rect(side, 10.0, t.surface);
        p.border(side, 10.0, 1.0, t.border);
    }
    let sx = side.x() + 16.0;
    let mut sy = side.y() + 30.0;
    text.draw(&mut p, "Archive", sx, sy, 14.0, t.text);
    sy += 12.0;
    let info: Vec<(String, String)> = vec![
        ("Format".into(), format_label(app.doc.format).into()),
        ("Archive size".into(), format_size(app.doc.archive_size)),
        ("Files".into(), app.doc.file_count().to_string()),
        ("Unpacked".into(), format_size(app.doc.total_unpacked())),
        (
            "Password-protected".into(),
            if app.doc.has_encrypted() {
                format!("{} entries", app.doc.encrypted_count())
            } else {
                "None detected".into()
            },
        ),
    ];
    for (k, v) in info {
        sy += 22.0;
        text.draw(&mut p, &k, sx, sy, 12.5, t.text_muted);
        text.draw_right(&mut p, &v, side.right() - 16.0, sy, 12.5, t.text);
    }
    sy += 34.0;
    p.fill_rect(Rect::new(sx, sy - 14.0, side.width() - 32.0, 1.0), t.border);
    text.draw(&mut p, "Create queue", sx, sy + 8.0, 14.0, t.text);
    sy += 30.0;
    if app.queue.items.is_empty() {
        let hint = Rect::new(sx, sy, side.width() - 32.0, 86.0);
        p.rounded_rect(hint, 8.0, t.control);
        p.border(hint, 8.0, 1.0, if app.drag_over { CRAB } else { t.border });
        text.draw(
            &mut p,
            "Drop files here to queue",
            sx + 14.0,
            sy + 30.0,
            12.5,
            t.text_muted,
        );
        text.draw(
            &mut p,
            "them for a new archive.",
            sx + 14.0,
            sy + 50.0,
            12.5,
            t.text_muted,
        );
        text.draw(
            &mut p,
            "Drop an archive to open it.",
            sx + 14.0,
            sy + 70.0,
            12.5,
            t.text_faint,
        );
    } else {
        for item in app.queue.items.iter().take(9) {
            let (mark, color) = match item.state {
                QueueState::Ready => ("Ready", t.text_muted),
                QueueState::Missing => ("Missing", t.danger),
                QueueState::Duplicate => ("Duplicate name", t.danger),
                QueueState::Symlink => ("Symlink skipped", t.danger),
            };
            if item.is_dir {
                draw_folder(&mut p, sx, sy - 13.0);
            } else {
                draw_file(&mut p, sx, sy - 14.0, t);
            }
            let name = text.fit(&item.archive_name, 12.5, side.width() - 150.0);
            text.draw(&mut p, &name, sx + 28.0, sy, 12.5, t.text);
            text.draw_right(&mut p, mark, side.right() - 38.0, sy, 11.5, color);
            // Remove control for this queue row.
            let remove = Rect::new(side.right() - 32.0, sy - 16.0, 20.0, 20.0);
            if remove.contains(app.hover) {
                p.rounded_rect(remove, 5.0, t.surface_hover);
            }
            text.draw(
                &mut p,
                "x",
                remove.x() + 6.0,
                remove.center().y + 4.0,
                12.0,
                t.text_muted,
            );
            sy += 24.0;
        }
        if app.queue.items.len() > 9 {
            text.draw(
                &mut p,
                &format!("+ {} more", app.queue.items.len() - 9),
                sx + 28.0,
                sy,
                12.0,
                t.text_faint,
            );
        }
    }

    // Listing-health panel pinned to the sidebar bottom:
    // duplicates / case collisions / unsafe names / savings.
    {
        let health = analyze_listing(&app.doc.entries);
        let card = Rect::new(sx, side.bottom() - 108.0, side.width() - 32.0, 92.0);
        p.rounded_rect(card, 10.0, t.control);
        p.border(card, 10.0, 1.0, t.border);
        p.fill_rect(
            Rect::new(card.x(), card.y() + 10.0, 3.0, card.height() - 20.0),
            if health.is_clean() {
                Color::rgb(0x1e, 0x9e, 0x63)
            } else {
                t.danger
            },
        );
        text.draw(
            &mut p,
            "LISTING HEALTH",
            card.x() + 14.0,
            card.y() + 24.0,
            11.0,
            t.text_faint,
        );
        let verdict = text.fit(&health.summary(), 12.5, card.width() - 28.0);
        text.draw(
            &mut p,
            &verdict,
            card.x() + 14.0,
            card.y() + 46.0,
            12.5,
            t.text,
        );
        let detail = match health.largest.first() {
            Some((name, size)) => format!(
                "Largest: {} ({})",
                name.rsplit('/').next().unwrap_or(name),
                format_size(*size)
            ),
            None => "No files in this archive".to_string(),
        };
        let detail = text.fit(&detail, 11.5, card.width() - 28.0);
        text.draw(
            &mut p,
            &detail,
            card.x() + 14.0,
            card.y() + 68.0,
            11.5,
            t.text_muted,
        );
        let queue_line = if app.queue.items.is_empty() {
            "Create preflight runs before writing".to_string()
        } else {
            format!("{} queued for create preflight", app.queue.ready_count())
        };
        let queue_line = text.fit(&queue_line, 11.5, card.width() - 28.0);
        text.draw(
            &mut p,
            &queue_line,
            card.x() + 14.0,
            card.y() + 84.0,
            11.5,
            t.text_faint,
        );
    }

    // Listing controls: filter / sort / preview / overwrite.
    {
        let (filter, sort_b, preview_b, overwrite_b) = listing_controls(w);
        p.rounded_rect(filter, 8.0, t.content);
        p.border(
            filter,
            8.0,
            if app.filter_focused { 1.5 } else { 1.0 },
            if app.filter_focused { CRAB } else { t.border },
        );
        let shown = if app.filter.is_empty() {
            "Filter entries (Ctrl+F)".to_string()
        } else {
            format!("{}|", app.filter)
        };
        let color = if app.filter.is_empty() {
            t.text_faint
        } else {
            t.text
        };
        text.draw(
            &mut p,
            &text.fit(&shown, 13.0, filter.width() - 20.0),
            filter.x() + 12.0,
            filter.center().y + 5.0,
            13.0,
            color,
        );
        let controls: [(Rect, String, bool); 3] = [
            (sort_b, format!("Sort: {}", app.sort_label()), false),
            (preview_b, "Preview".into(), !app.selected.is_empty()),
            (
                overwrite_b,
                format!("Extract: {}", app.overwrite_label()),
                false,
            ),
        ];
        for (r, label, active) in controls {
            let style = if active {
                suite::Btn::Accent
            } else {
                suite::Btn::Normal
            };
            let (fg, _) = suite::button_surface(
                &mut p,
                r,
                style,
                &pal,
                suite::BtnState {
                    hover: r.contains(app.hover),
                    ..Default::default()
                },
            );
            let label = text.fit(&label, 12.5, r.width() - 14.0);
            let lw = text.width(&label, 12.5);
            text.draw(
                &mut p,
                &label,
                r.center().x - lw / 2.0,
                r.center().y + 4.5,
                12.5,
                fg,
            );
        }
    }

    // Contents table.
    let table = table_rect(w, h);
    if t.is_glass() {
        p.glass_panel(table, 12.0, t.content, 18.0);
    } else {
        p.rounded_rect(table, 10.0, t.content);
        p.border(table, 10.0, 1.0, t.border);
    }
    let cols: [(&str, f32, bool); 6] = [
        ("Name", 0.0, false),
        ("Size", 380.0, true),
        ("Packed", 470.0, true),
        ("Ratio", 530.0, true),
        ("Method", 625.0, false),
        ("Protection", 740.0, false),
    ];
    let tx = table.x() + 16.0;
    let tw = table.width() - 32.0;
    let col_x = |off: f32| tx + off.min(tw - 60.0) * (tw / 860.0).min(1.0);
    let header_y = table.y() + 26.0;
    for (label, off, right) in cols {
        if right {
            text.draw_right(
                &mut p,
                label,
                col_x(off) + 70.0,
                header_y,
                12.0,
                t.text_muted,
            );
        } else {
            text.draw(&mut p, label, col_x(off), header_y, 12.0, t.text_muted);
        }
    }
    p.fill_rect(
        Rect::new(
            table.x() + 12.0,
            table.y() + 36.0,
            table.width() - 24.0,
            1.0,
        ),
        t.border,
    );

    let entries = app.visible();
    if entries.is_empty() {
        text.draw(
            &mut p,
            &format!("No entries match filter {:?}.", app.filter),
            tx,
            table.y() + 72.0,
            13.0,
            t.text_muted,
        );
    }
    let visible = ((table.height() - 48.0) / row_h()).floor().max(1.0) as usize;
    let start = app.scroll.min(entries.len().saturating_sub(1));
    for (vi, entry) in entries.iter().skip(start).take(visible).enumerate() {
        let ry = table.y() + 42.0 + vi as f32 * row_h();
        let row = Rect::new(table.x() + 8.0, ry, table.width() - 16.0, row_h() - 2.0);
        suite::list_row(
            &mut p,
            row,
            &suite::palette(t.kind),
            row.contains(app.hover),
            app.selected.contains(&entry.index),
        );
        let base = ry + 21.0;
        if entry.is_dir {
            draw_folder(&mut p, tx, ry + 7.0);
        } else {
            draw_file(&mut p, tx, ry + 6.0, t);
        }
        let name = text.fit(&entry.name, 13.0, col_x(380.0) - tx - 40.0);
        text.draw(&mut p, &name, tx + 30.0, base, 13.0, t.text);
        if !entry.is_dir {
            text.draw_right(
                &mut p,
                &format_size(entry.size),
                col_x(380.0) + 70.0,
                base,
                12.5,
                t.text_muted,
            );
            let packed = entry
                .packed_size
                .map(format_size)
                .unwrap_or_else(|| "-".into());
            text.draw_right(
                &mut p,
                &packed,
                col_x(470.0) + 70.0,
                base,
                12.5,
                t.text_muted,
            );
            let ratio = entry
                .ratio_percent()
                .map(|r| format!("{r:.0}%"))
                .unwrap_or_else(|| "-".into());
            text.draw_right(
                &mut p,
                &ratio,
                col_x(530.0) + 70.0,
                base,
                12.5,
                t.text_muted,
            );
        }
        text.draw(
            &mut p,
            &entry.method,
            col_x(625.0),
            base,
            12.5,
            t.text_muted,
        );
        let prot = entry.encryption.label();
        let prot_color = if entry.encryption.is_encrypted() {
            t.danger
        } else {
            t.text_faint
        };
        text.draw(&mut p, prot, col_x(740.0), base, 12.5, prot_color);
    }
    if entries.len() > visible {
        text.draw_right(
            &mut p,
            &format!(
                "{} of {} entries",
                visible.min(entries.len()),
                entries.len()
            ),
            table.right() - 16.0,
            table.bottom() - 10.0,
            11.5,
            t.text_faint,
        );
    }
    if app.drag_over {
        p.border(Rect::new(4.0, 4.0, w - 8.0, h - 8.0), 12.0, 2.5, CRAB);
    }

    if app.inspect {
        // Opaque dialog over a dim backdrop (Glass included).
        p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.with_alpha(120));
        let dw = (w - 160.0).min(640.0);
        let lines = app.inspect_lines();
        let dh = (92.0 + lines.len() as f32 * 24.0).min(h - 120.0);
        let d = Rect::new((w - dw) / 2.0, (h - dh) / 2.0, dw, dh);
        p.shadow(
            d,
            16.0,
            Point::new(0.0, 6.0),
            18.0,
            Color::BLACK.with_alpha(70),
        );
        p.rounded_rect(d, 16.0, pal.paper);
        p.border(d, 16.0, 1.0, pal.border);
        text.draw(
            &mut p,
            "Inspect archive",
            d.x() + 24.0,
            d.y() + 38.0,
            19.0,
            pal.ink,
        );
        text.draw_right(
            &mut p,
            "Esc to close",
            d.right() - 24.0,
            d.y() + 38.0,
            12.0,
            pal.muted,
        );
        let mut ly = d.y() + 72.0;
        for line in &lines {
            if ly > d.bottom() - 20.0 {
                break;
            }
            text.draw(
                &mut p,
                &text.fit(line, 13.0, dw - 48.0),
                d.x() + 24.0,
                ly,
                13.0,
                pal.ink,
            );
            ly += 24.0;
        }
    }

    if let Some((name, lines)) = &app.preview {
        // Opaque preview dialog (Glass included).
        p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.with_alpha(120));
        let dw = (w - 160.0).min(760.0);
        let dh = (120.0 + lines.len() as f32 * 20.0).min(h - 120.0);
        let d = Rect::new((w - dw) / 2.0, (h - dh) / 2.0, dw, dh);
        p.shadow(
            d,
            16.0,
            Point::new(0.0, 6.0),
            18.0,
            Color::BLACK.with_alpha(70),
        );
        p.rounded_rect(d, 16.0, pal.paper);
        p.border(d, 16.0, 1.0, pal.border);
        p.fill_rect(Rect::new(d.x(), d.y(), d.width(), 4.0), CRAB);
        text.draw(
            &mut p,
            &text.fit(&format!("Preview: {name}"), 17.0, dw - 160.0),
            d.x() + 24.0,
            d.y() + 38.0,
            17.0,
            pal.ink,
        );
        text.draw_right(
            &mut p,
            "Esc to close",
            d.right() - 24.0,
            d.y() + 38.0,
            12.0,
            pal.muted,
        );
        let mut ly = d.y() + 70.0;
        for line in lines {
            if ly > d.bottom() - 18.0 {
                break;
            }
            text.draw(
                &mut p,
                &text.fit(line, 12.5, dw - 48.0),
                d.x() + 24.0,
                ly,
                12.5,
                pal.ink,
            );
            ly += 20.0;
        }
    }

    if let Some(prompt) = &app.prompt {
        // Modal password prompt: opaque panel over a dim
        // backdrop in every theme (Glass included), matching
        // the inspect/preview dialogs.
        p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.with_alpha(140));
        let (d, field, unlock, cancel) = prompt_rects(w, h, prompt.error().is_some());
        p.shadow(
            d,
            16.0,
            Point::new(0.0, 8.0),
            22.0,
            Color::BLACK.with_alpha(80),
        );
        p.rounded_rect(d, 16.0, pal.paper);
        p.border(d, 16.0, 1.0, pal.border);
        p.fill_rect(Rect::new(d.x() + 16.0, d.y(), d.width() - 32.0, 4.0), CRAB);
        // Lock tile + title.
        let tile = Rect::new(d.x() + 24.0, d.y() + 24.0, 44.0, 44.0);
        p.rounded_rect(tile, 11.0, pal.accent_soft);
        draw_lock(&mut p, tile.center().x, tile.center().y + 1.0, CRAB);
        text.draw(
            &mut p,
            &text.fit(&prompt.title, 19.0, d.width() - 190.0),
            d.x() + 84.0,
            d.y() + 46.0,
            19.0,
            pal.ink,
        );
        text.draw(
            &mut p,
            "Encrypted archive",
            d.x() + 84.0,
            d.y() + 66.0,
            12.0,
            pal.muted,
        );
        if prompt.attempts() > 0 {
            let chip_label = format!("Attempt {}", prompt.attempts() + 1);
            let chip_w = text.width(&chip_label, 11.5) + 20.0;
            let chip = Rect::new(d.right() - 24.0 - chip_w, d.y() + 28.0, chip_w, 24.0);
            p.rounded_rect(chip, 12.0, pal.chip);
            p.border(chip, 12.0, 1.0, pal.border);
            text.draw(
                &mut p,
                &chip_label,
                chip.x() + 10.0,
                chip.center().y + 4.0,
                11.5,
                pal.muted,
            );
        }
        // What is protected / what will happen (never the password).
        let mut ly = d.y() + 98.0;
        for line in wrap_two(text, &prompt.detail, 13.0, d.width() - 48.0) {
            text.draw(&mut p, &line, d.x() + 24.0, ly, 13.0, pal.ink);
            ly += 20.0;
        }
        text.draw(
            &mut p,
            "Password",
            d.x() + 24.0,
            d.y() + 146.0,
            12.0,
            pal.muted,
        );
        // Masked field: bullets only, tail shown when long.
        p.rounded_rect(field, 9.0, pal.field);
        p.border(field, 9.0, 1.5, CRAB);
        if prompt.is_empty() {
            text.draw(
                &mut p,
                "Archive password",
                field.x() + 22.0,
                field.center().y + 5.0,
                13.5,
                pal.faint,
            );
            p.fill_rect(
                Rect::new(field.x() + 14.0, field.center().y - 9.0, 1.6, 18.0),
                CRAB,
            );
        } else {
            let bullet_w = text.width("\u{2022}", 15.0).max(6.0);
            let max_bullets = (((field.width() - 36.0) / bullet_w).floor() as usize).max(1);
            let shown = prompt.char_count().min(max_bullets);
            let masked = "\u{2022}".repeat(shown);
            text.draw(
                &mut p,
                &masked,
                field.x() + 14.0,
                field.center().y + 5.5,
                15.0,
                pal.ink,
            );
            let caret_x = field.x() + 16.0 + text.width(&masked, 15.0);
            p.fill_rect(Rect::new(caret_x, field.center().y - 9.0, 1.6, 18.0), CRAB);
        }
        // Wrong-password error banner with retry guidance.
        let mut note_y = d.y() + 220.0;
        if let Some(error) = prompt.error() {
            let banner = Rect::new(d.x() + 24.0, d.y() + 206.0, d.width() - 48.0, 46.0);
            p.rounded_rect(banner, 9.0, pal.danger.with_alpha(28));
            p.border(banner, 9.0, 1.0, pal.danger.with_alpha(120));
            p.circle(
                Point::new(banner.x() + 20.0, banner.center().y),
                9.0,
                pal.danger,
            );
            text.draw(
                &mut p,
                "!",
                banner.x() + 17.5,
                banner.center().y + 4.5,
                13.0,
                Color::WHITE,
            );
            let mut ey = banner.y() + 19.0;
            for line in wrap_two(text, error, 12.5, banner.width() - 52.0) {
                text.draw(&mut p, &line, banner.x() + 38.0, ey, 12.5, pal.ink);
                ey += 17.0;
            }
            note_y = d.y() + 272.0;
        }
        text.draw(
            &mut p,
            "Used for this operation only — never stored, logged, or sent anywhere.",
            d.x() + 24.0,
            note_y,
            11.5,
            pal.faint,
        );
        // Cancel / Unlock (Enter), Esc cancels.
        for (r, label, primary) in [(cancel, "Cancel", false), (unlock, "Unlock", true)] {
            let style = if primary {
                suite::Btn::Accent
            } else {
                suite::Btn::Normal
            };
            let (fg, _) = suite::button_surface(
                &mut p,
                r,
                style,
                &pal,
                suite::BtnState {
                    hover: r.contains(app.hover),
                    ..Default::default()
                },
            );
            let lw = text.width(label, 13.5);
            text.draw(
                &mut p,
                label,
                r.center().x - lw / 2.0,
                r.center().y + 5.0,
                13.5,
                fg,
            );
        }
        text.draw(
            &mut p,
            "Enter to unlock · Esc to cancel",
            d.x() + 24.0,
            d.bottom() - 34.0,
            11.5,
            pal.faint,
        );
    }

    // Status bar: navy chrome matching the title band.
    let pal = suite::palette(t.kind);
    p.rounded_rect_gradient(
        Rect::new(0.0, h - status_h(), w, status_h()),
        0.0,
        pal.chrome_top,
        pal.chrome_bottom,
    );
    p.fill_rect(
        Rect::new(0.0, h - status_h(), w, 1.0),
        pal.accent.with_alpha(160),
    );
    let status = text.fit(&app.status, 12.0, w - 470.0);
    text.draw(&mut p, &status, 14.0, h - 10.0, 12.0, pal.on_chrome);
    text.draw_right(
        &mut p,
        "E extract  ·  T test  ·  I inspect  ·  P preview  ·  Ctrl+F filter  ·  drop archive/files",
        w - 14.0,
        h - 10.0,
        12.0,
        pal.on_chrome_muted,
    );
}

fn click(app: &mut App, x: f32, y: f32, w: f32, h: f32, ctrl: bool) {
    let pt = Point::new(x, y);
    if let Some(prompt) = &app.prompt {
        // Modal: only Unlock/Cancel respond; clicks elsewhere
        // (including the backdrop) never dismiss or leak through.
        let (_, _, unlock, cancel) = prompt_rects(w, h, prompt.error().is_some());
        if unlock.contains(pt) {
            app.submit_prompt();
        } else if cancel.contains(pt) {
            app.cancel_prompt();
        }
        return;
    }
    if app.preview.is_some() {
        app.preview = None;
        return;
    }
    if app.inspect {
        app.inspect = false;
        return;
    }
    // Listing controls.
    {
        let (filter, sort_b, preview_b, overwrite_b) = listing_controls(w);
        if filter.contains(pt) {
            app.filter_focused = true;
            return;
        }
        app.filter_focused = false;
        if sort_b.contains(pt) {
            app.cycle_sort();
            return;
        }
        if preview_b.contains(pt) {
            app.open_preview();
            return;
        }
        if overwrite_b.contains(pt) {
            app.cycle_overwrite();
            return;
        }
    }
    // Queue row remove controls.
    {
        let side = sidebar_rect(h);
        let first = queue_first_baseline(h);
        for i in 0..app.queue.items.len().min(9) {
            let baseline = first + i as f32 * 24.0;
            let remove = Rect::new(side.right() - 32.0, baseline - 16.0, 20.0, 20.0);
            if remove.contains(pt) {
                let name = app.queue.items[i].archive_name.clone();
                app.queue.remove(i);
                app.status = format!("Removed {name} from the create queue.");
                return;
            }
        }
    }
    for (id, r, _, _) in buttons(w, app) {
        if r.contains(pt) {
            match id {
                Btn::ExtractAll => app.extract(false),
                Btn::ExtractSelected => app.extract(true),
                Btn::Test => app.test(),
                Btn::Inspect => {
                    app.inspect = true;
                    app.status =
                        "Inspect: probe, listing health and create preflight. Esc closes.".into();
                }
                Btn::Format => {
                    app.spec.format = app.spec.format.next();
                    app.status = format!("New archives will be {}.", app.spec.format.label());
                }
                Btn::Level => {
                    app.spec.level = app.spec.level.next();
                    app.status = format!("Compression level: {}.", app.spec.level.label());
                }
                Btn::Create => app.create(),
                Btn::ClearQueue => {
                    app.queue.clear();
                    app.status = "Create queue cleared.".into();
                }
                Btn::Theme => app.cycle_theme(),
            }
            return;
        }
    }
    let table = table_rect(w, h);
    if table.contains(pt) && y > table.y() + 42.0 {
        let vi = ((y - table.y() - 42.0) / row_h()).floor() as usize;
        let entries = app.visible();
        if let Some(entry) = entries.get(app.scroll + vi) {
            if ctrl {
                if let Some(pos) = app.selected.iter().position(|i| *i == entry.index) {
                    app.selected.remove(pos);
                } else {
                    app.selected.push(entry.index);
                }
            } else {
                app.selected = vec![entry.index];
            }
            app.status = format!(
                "{} — {} · {}{}{}",
                entry.name,
                format_size(entry.size),
                entry.method,
                if entry.detail.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", entry.detail)
                },
                if entry.encryption.is_encrypted() {
                    " — password-protected; Preview, Extract and Test will prompt for its password"
                } else {
                    ""
                }
            );
            if app.selected.len() > 1 {
                app.status = format!("{} entries selected for extraction.", app.selected.len());
            }
        }
    }
}

fn parse_args() -> (Theme, Option<PathBuf>) {
    let mut theme = suite::theme_for(ThemeKind::Light);
    let mut path = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!(
                    "Crabby Archive — archive manager on the Crabby engine\n\
                     Usage: crabby-archive [--theme light|dark|glass] [ARCHIVE]"
                );
                std::process::exit(0);
            }
            "--theme" => match args.next().as_deref() {
                Some("dark") => theme = suite::theme_for(ThemeKind::Dark),
                Some("glass") => theme = suite::theme_for(ThemeKind::Glass),
                _ => theme = suite::theme_for(ThemeKind::Light),
            },
            other if !other.starts_with('-') => path = Some(PathBuf::from(other)),
            _ => {}
        }
    }
    if let Ok(v) = std::env::var("CRABBY_ARCHIVE_THEME") {
        theme = match v.as_str() {
            "dark" => suite::theme_for(ThemeKind::Dark),
            "glass" => suite::theme_for(ThemeKind::Glass),
            _ => suite::theme_for(ThemeKind::Light),
        };
    }
    (theme, path)
}

/// Screenshot-QA listing states (issue #11), driving the same
/// fields the filter box, Sort cycle, Ctrl+click multi-select
/// and overwrite cycle set. Unknown names change nothing.
fn apply_render_state(app: &mut App, state: Option<&str>) -> bool {
    match state {
        Some("filtered") => {
            app.inspect = false;
            app.filter = "Documents".into();
            app.filter_focused = true;
            app.sort = SortKey::SizeDesc;
            app.status = format!("Sorted by {}.", app.sort_label());
            true
        }
        Some("multi-select") => {
            app.inspect = false;
            app.selected = app
                .doc
                .entries
                .iter()
                .filter(|e| !e.is_dir)
                .take(3)
                .map(|e| e.index)
                .collect();
            app.overwrite = Overwrite::Replace;
            app.status = format!("{} entries selected for extraction.", app.selected.len());
            true
        }
        Some("no-matches") => {
            app.inspect = false;
            app.filter = "no-such-entry".into();
            app.filter_focused = true;
            true
        }
        _ => false,
    }
}

fn main() {
    let (theme, path) = parse_args();
    let text = Text::load();
    let mut app = App::new(theme);
    if let Some(path) = path {
        app.open(path);
    }
    if let Ok(filter) = std::env::var("CRABBY_ARCHIVE_FILTER") {
        app.filter = filter;
        app.filter_focused = true;
    }
    match std::env::var("CRABBY_ARCHIVE_SORT").as_deref() {
        Ok("name") => app.sort = SortKey::Name,
        Ok("size") => app.sort = SortKey::SizeDesc,
        Ok("modified") => app.sort = SortKey::ModifiedDesc,
        _ => {}
    }
    match std::env::var("CRABBY_ARCHIVE_FORMAT").as_deref() {
        Ok("zip") => app.spec.format = CreateFormat::Zip,
        Ok("tar") => app.spec.format = CreateFormat::Tar,
        Ok("tar.gz") => app.spec.format = CreateFormat::TarGz,
        Ok("7z") => app.spec.format = CreateFormat::SevenZip,
        _ => {}
    }
    if std::env::var_os("CRABBY_ARCHIVE_DEMO").is_some() {
        // Screenshot QA: labeled sample + real queued files + test.
        let demo_dir = std::env::temp_dir().join("crabby-archive-demo");
        let _ = std::fs::create_dir_all(&demo_dir);
        let a = demo_dir.join("report.txt");
        let b = demo_dir.join("photo-index.csv");
        let _ = std::fs::write(&a, "quarterly report (sample queue file)\n".repeat(20));
        let _ = std::fs::write(&b, "file,bytes\nbeach.jpg,204800\n");
        app.queue.add_paths(&[a, b]);
        app.test();
        app.inspect = true;
        app.status = format!(
            "{}  ·  Sample archive; drop a real archive to open it.",
            app.status
        );
    }
    match std::env::var("CRABBY_ARCHIVE_DIALOG").as_deref() {
        Ok("preview") => {
            app.inspect = false;
            app.open_preview();
        }
        Ok("inspect") => app.inspect = true,
        Ok("password") | Ok("password-error") => {
            // Screenshot QA: preview the first file entry so an
            // encrypted archive raises the real prompt, then show
            // a dummy masked value (or a rejected attempt) so the
            // masked/error states can be reviewed headless. The
            // dummy is not a credential and unlocks nothing.
            app.inspect = false;
            if let Some(entry) = app.doc.entries.iter().find(|e| !e.is_dir) {
                app.selected = vec![entry.index];
            }
            app.open_preview();
            if let Some(prompt) = &mut app.prompt {
                if std::env::var("CRABBY_ARCHIVE_DIALOG").as_deref() == Ok("password-error") {
                    prompt.reject(
                        "That password was rejected (invalid archive: wrong password for encrypted zip entry). Check it and try again, or Cancel.",
                    );
                } else {
                    prompt.push_str("qa-dummy-password");
                }
            }
        }
        Ok("none") => app.inspect = false,
        _ => {}
    }
    apply_render_state(
        &mut app,
        std::env::var("CRABBY_ARCHIVE_RENDER_STATE").ok().as_deref(),
    );

    if let Ok(path) = std::env::var("CRABBY_ARCHIVE_RENDER") {
        let (w, h) = (1280u32, 800u32);
        let mut fb = Framebuffer::new(w, h);
        draw(&app, &text, &mut fb, w as f32, h as f32, 1.0);
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        for px in fb.pixels() {
            ppm.extend_from_slice(&[
                ((px >> 16) & 0xff) as u8,
                ((px >> 8) & 0xff) as u8,
                (px & 0xff) as u8,
            ]);
        }
        std::fs::write(&path, ppm).expect("write render");
        println!("rendered {path}");
        return;
    }

    let config = WindowConfig {
        title: "Crabby Archive".into(),
        width: 1180,
        height: 760,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-archive: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    let mut dirty = true;
    loop {
        match window.next_event(Duration::from_millis(50)) {
            Some(Event::Close) => break,
            Some(Event::Resize { width, height }) => {
                w = width;
                h = height;
                dirty = true;
            }
            Some(Event::MouseMove { x, y, .. }) => {
                app.hover = Point::new(x as f32, y as f32);
                dirty = true;
            }
            Some(Event::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                modifiers,
            }) => {
                click(
                    &mut app,
                    x as f32,
                    y as f32,
                    w as f32,
                    h as f32,
                    modifiers.ctrl,
                );
                dirty = true;
            }
            Some(Event::Text(s)) => {
                if let Some(prompt) = &mut app.prompt {
                    prompt.push_str(&s);
                } else if app.filter_focused && app.preview.is_none() && !app.inspect {
                    app.filter.push_str(&s);
                    app.scroll = 0;
                }
                dirty = true;
            }
            Some(Event::Wheel { delta_y, .. }) => {
                if app.prompt.is_some() {
                    // Modal prompt: listing does not scroll behind it.
                } else {
                    let max = app.doc.entries.len().saturating_sub(1);
                    if delta_y > 0.0 {
                        app.scroll = (app.scroll + 3).min(max);
                    } else if delta_y < 0.0 {
                        app.scroll = app.scroll.saturating_sub(3);
                    }
                }
                dirty = true;
            }
            Some(Event::DragOver { .. }) => {
                app.drag_over = true;
                dirty = true;
            }
            Some(Event::DragLeave) => {
                app.drag_over = false;
                dirty = true;
            }
            Some(Event::DropFiles { paths, .. }) => {
                if app.prompt.is_some() {
                    app.drag_over = false;
                    app.status =
                        "Finish or cancel the password prompt before dropping files.".into();
                } else {
                    app.drop_files(paths);
                }
                dirty = true;
            }
            Some(Event::Key {
                key,
                pressed: true,
                modifiers,
            }) => {
                match key {
                    Key::Escape if app.prompt.is_some() => app.cancel_prompt(),
                    Key::Enter if app.prompt.is_some() => app.submit_prompt(),
                    Key::Backspace if app.prompt.is_some() => {
                        if let Some(prompt) = &mut app.prompt {
                            prompt.backspace();
                        }
                    }
                    Key::Escape if app.preview.is_some() => app.preview = None,
                    Key::Escape if app.inspect => app.inspect = false,
                    Key::Escape if app.filter_focused => {
                        app.filter_focused = false;
                        app.filter.clear();
                        app.scroll = 0;
                    }
                    Key::Backspace if app.filter_focused => {
                        app.filter.pop();
                        app.scroll = 0;
                    }
                    Key::Down | Key::Up
                        if !app.filter_focused
                            && app.preview.is_none()
                            && !app.inspect
                            && app.prompt.is_none() =>
                    {
                        let entries = app.visible();
                        if !entries.is_empty() {
                            let cur = app
                                .selected
                                .first()
                                .and_then(|sel| entries.iter().position(|e| e.index == *sel))
                                .unwrap_or(0);
                            let next = if key == Key::Down {
                                (cur + 1).min(entries.len() - 1)
                            } else {
                                cur.saturating_sub(1)
                            };
                            app.selected = vec![entries[next].index];
                            if next < app.scroll {
                                app.scroll = next;
                            } else if next >= app.scroll + 12 {
                                app.scroll = next - 11;
                            }
                            app.status = format!(
                                "{} — {}",
                                entries[next].name,
                                format_size(entries[next].size)
                            );
                        }
                    }
                    Key::Char(c)
                        if modifiers.ctrl
                            && c.eq_ignore_ascii_case(&'f')
                            && app.prompt.is_none() =>
                    {
                        app.filter_focused = true;
                    }
                    Key::Char(c) if !app.filter_focused && app.prompt.is_none() => {
                        match c.to_ascii_lowercase() {
                            'e' if !app.inspect && app.preview.is_none() => app.extract(false),
                            't' if !app.inspect && app.preview.is_none() => app.test(),
                            'i' if app.preview.is_none() => app.inspect = !app.inspect,
                            'p' if !app.inspect => app.open_preview(),
                            _ => {}
                        }
                    }
                    _ => {}
                }
                dirty = true;
            }
            _ => {}
        }
        if dirty {
            let scale = window.scale_factor();
            let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
            let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
            draw(&app, &text, &mut fb, w as f32, h as f32, scale);
            window.present(fb.pixels(), pw, ph);
            dirty = false;
        }
    }
}

#[cfg(test)]
mod gui_wiring_tests {
    use super::*;

    #[test]
    fn inspect_lines_cover_probe_health_and_preflight() {
        let app = App::new(suite::theme_for(ThemeKind::Light));
        let lines = app.inspect_lines();
        assert!(
            lines.iter().any(|l| l.contains("Listing health")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("Create queue preflight")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("Sample archive")),
            "{lines:?}"
        );
    }

    /// Real Info-ZIP traditional-encryption archive (same
    /// known vector as zipcrypto tests; password
    /// "crabby-test-password", entry stored.txt).
    fn encrypted_app() -> App {
        const HEX: &str = "504b03040a0009000000831822585087c1ad280000001c0000000a00000073746f7265642e747874e3e457d16fee93e68b39ed0a0abdbdc572eb1f9f70955b15cffc08d5a7a3d295649bf7fd6bb4f66d504b07085087c1ad280000001c000000504b01021e030a0009000000831822585087c1ad280000001c0000000a0000000000000000000000b0810000000073746f7265642e747874504b0506000000000100010038000000600000000000";
        let bytes: Vec<u8> = (0..HEX.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&HEX[i..i + 2], 16).unwrap())
            .collect();
        let mut app = App::new(suite::theme_for(ThemeKind::Light));
        app.doc = ArchiveDoc::open_bytes("stored.zip".into(), bytes).unwrap();
        app.is_sample = false;
        app.selected = vec![0];
        app
    }

    #[test]
    fn password_prompt_preview_wrong_retry_then_unlock() {
        let mut app = encrypted_app();
        app.open_preview();
        assert!(app.prompt.is_some(), "encrypted preview must prompt");
        assert!(app.preview.is_none());
        // Wrong password: prompt stays, error state, empty field.
        app.prompt.as_mut().unwrap().push_str("wrong-password");
        assert_eq!(app.prompt.as_ref().unwrap().masked(), "\u{2022}".repeat(14));
        app.submit_prompt();
        let prompt = app.prompt.as_ref().expect("retry prompt kept open");
        assert_eq!(prompt.attempts(), 1);
        assert!(prompt.error().unwrap().contains("wrong password"));
        assert!(prompt.is_empty());
        assert!(app.preview.is_none(), "wrong password decrypts nothing");
        assert!(
            !app.status.contains("wrong-password"),
            "status never carries the password"
        );
        // Correct password on retry: preview opens, prompt gone,
        // nothing retained (previewing again prompts again).
        app.prompt
            .as_mut()
            .unwrap()
            .push_str("crabby-test-password");
        app.submit_prompt();
        assert!(app.prompt.is_none());
        let (name, lines) = app.preview.clone().unwrap();
        assert_eq!(name, "stored.txt");
        assert!(
            lines.iter().any(|l| l.contains("stored entry contents")),
            "{lines:?}"
        );
        app.preview = None;
        app.open_preview();
        assert!(
            app.prompt.is_some(),
            "password not retained between operations"
        );
    }

    #[test]
    fn password_prompt_cancel_extract_and_test() {
        let mut app = encrypted_app();
        // Extract prompts; cancel writes nothing and says so.
        app.extract(false);
        assert!(app.prompt.is_some(), "encrypted extract must prompt");
        app.prompt
            .as_mut()
            .unwrap()
            .push_str("crabby-test-password");
        app.cancel_prompt();
        assert!(app.prompt.is_none());
        assert!(app.status.contains("Extract cancelled"), "{}", app.status);
        assert!(app.status.contains("nothing written"), "{}", app.status);
        assert!(!app.status.contains("crabby-test-password"));
        // Test prompts; wrong password rejects, correct verifies.
        app.test();
        assert!(app.prompt.is_some(), "encrypted test must prompt");
        app.prompt.as_mut().unwrap().push_str("nope");
        app.submit_prompt();
        assert!(app.prompt.is_some(), "wrong test password keeps prompt");
        assert_eq!(app.prompt.as_ref().unwrap().attempts(), 1);
        app.prompt
            .as_mut()
            .unwrap()
            .push_str("crabby-test-password");
        app.submit_prompt();
        assert!(app.prompt.is_none());
        assert!(app.status.contains("1 OK"), "{}", app.status);
        // Cancel from the test prompt is honest too.
        app.test();
        assert!(app.prompt.is_some());
        app.cancel_prompt();
        assert!(app.status.contains("not tested"), "{}", app.status);
    }

    #[test]
    fn password_prompt_open_header_encrypted_7z() {
        // Core's header-encrypted 7z fixture (password
        // "header-pw"): opening prompts before any listing.
        let hex: String = include_str!("../../core/src/sevenzip_fixture_aes_header.hex")
            .chars()
            .filter(|c| c.is_ascii_hexdigit())
            .collect();
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let dir =
            std::env::temp_dir().join(format!("crabby-archive-prompt-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("hdr.7z");
        std::fs::write(&path, bytes).unwrap();

        let mut app = App::new(suite::theme_for(ThemeKind::Light));
        app.open(path.clone());
        assert!(app.prompt.is_some(), "header-encrypted open must prompt");
        assert!(app.is_sample, "nothing opened before unlock");
        app.prompt.as_mut().unwrap().push_str("wrong");
        app.submit_prompt();
        assert!(app.prompt.is_some(), "wrong password keeps prompt");
        assert!(app.is_sample);
        app.prompt.as_mut().unwrap().push_str("header-pw");
        app.submit_prompt();
        assert!(app.prompt.is_none());
        assert!(!app.is_sample);
        assert_eq!(app.doc.entries.len(), 2);
        assert_eq!(app.doc.entries[0].name, "secret.txt");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn password_prompt_clicks_are_modal() {
        let mut app = encrypted_app();
        app.open_preview();
        assert!(app.prompt.is_some());
        // Backdrop / unrelated clicks do not dismiss.
        click(&mut app, 20.0, 20.0, 1280.0, 800.0, false);
        assert!(app.prompt.is_some());
        // Cancel button cancels.
        let (_, _, _, cancel) = prompt_rects(1280.0, 800.0, false);
        click(
            &mut app,
            cancel.center().x,
            cancel.center().y,
            1280.0,
            800.0,
            false,
        );
        assert!(app.prompt.is_none());
        assert!(app.status.contains("Preview cancelled"), "{}", app.status);
    }

    #[test]
    fn filter_sort_preview_and_overwrite_wiring() {
        let mut app = App::new(suite::theme_for(ThemeKind::Light));
        app.filter = "readme".into();
        let visible = app.visible();
        assert_eq!(visible.len(), 1);
        assert!(visible[0].name.ends_with("readme.txt"));
        app.filter.clear();
        app.cycle_sort();
        assert_eq!(app.sort, SortKey::Name);
        let names: Vec<String> = app.visible().iter().map(|e| e.name.clone()).collect();
        assert!(names[0].ends_with('/'), "dirs first: {names:?}");
        app.cycle_overwrite();
        assert_eq!(app.overwrite, Overwrite::Replace);
        app.selected = vec![visible[0].index];
        app.open_preview();
        let (name, lines) = app.preview.clone().unwrap();
        assert!(name.ends_with("readme.txt"));
        assert!(lines.iter().any(|l| l.contains("Crabby Archive sample")));
    }

    #[test]
    fn render_states_drive_real_listing_fields() {
        let mut app = App::new(suite::theme_for(ThemeKind::Light));
        assert!(apply_render_state(&mut app, Some("filtered")));
        assert_eq!(app.filter, "Documents");
        assert!(app.filter_focused);
        assert_eq!(app.sort, SortKey::SizeDesc);
        let visible = app.visible();
        assert_eq!(visible.len(), 3, "{visible:?}");
        assert!(visible.iter().all(|e| e.name.contains("Documents")));
        assert!(visible.windows(2).all(|w| w[0].size >= w[1].size));

        let mut app = App::new(suite::theme_for(ThemeKind::Light));
        assert!(apply_render_state(&mut app, Some("multi-select")));
        assert_eq!(app.selected.len(), 3);
        assert!(app.selected.iter().all(|&i| !app.doc.entries[i].is_dir));
        assert_eq!(app.overwrite, Overwrite::Replace);
        assert!(app.status.contains("3 entries selected"), "{}", app.status);

        let mut app = App::new(suite::theme_for(ThemeKind::Light));
        assert!(apply_render_state(&mut app, Some("no-matches")));
        assert!(app.visible().is_empty());

        let mut app = App::new(suite::theme_for(ThemeKind::Light));
        assert!(!apply_render_state(&mut app, Some("bogus")));
        assert!(!apply_render_state(&mut app, None));
        assert!(app.filter.is_empty());
    }
}
