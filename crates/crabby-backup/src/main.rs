//! Crabby Backup - standalone app on the Crabby UI engine (own
//! platform/render/text/theme crates, no frameworks, no new
//! dependencies, no emojis).
//!
//! With a jobs file (`--jobs`, `$CRABBY_BACKUP_JOBS`, or
//! `~/.config/crabby/backup-jobs.txt`; create one with
//! `--add-job`) the window shows real jobs and Back up / Verify /
//! Restore / Health act on the selected job's real snapshots and
//! history log. Without one, the job list is clearly labeled demo
//! data and "Run demo backup" performs a real incremental backup
//! of sample files under the system temp folder only.
//!
//!   crabby-backup [--theme light|dark|glass]
//!   crabby-backup --render out.png   (headless screenshot;
//!     CRABBY_BACKUP_RENDER_JOB=<index> selects that job first,
//!     for paging screenshot QA;
//!     CRABBY_BACKUP_RENDER_STATE=health|restore-plan|
//!     restore-empty|verified picks the rendered state,
//!     defaulting to the legacy health-dialog demo render)
//!   crabby-backup --once             (demo job table, then exit)
//!
//! The job list shows three jobs at a time and pages/scrolls past
//! them: Previous/Next buttons, mouse wheel over the list,
//! Up/Down, PageUp/PageDown and Home/End.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use crabby_backup::*;
use crabby_suite_ui::chrome as suite;
use crabby_text::{AlphaBitmap, Font};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::ThemeKind;

const CRAB: Color = Color::rgb(0xf0, 0x64, 0x23);
const GREEN: Color = Color::rgb(0x1e, 0x9e, 0x63);

// ---------- text (same glyph-cache approach as the explorer/shell) ----------
struct Text {
    font: Option<Font>,
    cache: RefCell<HashMap<(char, u32), (AlphaBitmap, f32)>>,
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
    fn draw(&self, p: &mut Painter, s: &str, x: f32, baseline: f32, size: f32, color: Color) {
        let size = size * crabby_suite_ui::current_density().text();
        let Some(font) = &self.font else { return };
        let k = p.scale();
        let ds = size * k;
        let mut pen = x;
        for ch in s.chars() {
            let key = (ch, (ds * 16.0).round() as u32);
            let mut cache = self.cache.borrow_mut();
            if !cache.contains_key(&key) {
                let gid = font.glyph_id(ch);
                let adv = font.advance(gid) * size / font.units_per_em() as f32;
                cache.insert(key, (font.rasterize(gid, ds), adv));
            }
            let (bmp, adv) = &cache[&key];
            let adv = *adv;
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
        self.draw(p, s, right - self.width(s, size), baseline, size, color);
    }
    fn draw_center(
        &self,
        p: &mut Painter,
        s: &str,
        cx: f32,
        baseline: f32,
        size: f32,
        color: Color,
    ) {
        self.draw(p, s, cx - self.width(s, size) / 2.0, baseline, size, color);
    }
    fn fit(&self, s: &str, size: f32, max: f32) -> String {
        if self.width(s, size) <= max {
            return s.into();
        }
        let mut out = String::new();
        for ch in s.chars() {
            if self.width(&out, size) + self.width("...", size) > max {
                break;
            }
            out.push(ch);
        }
        out.push_str("...");
        out
    }
}

// ---------- palette: navy / crab / paper ----------
#[derive(Clone, Copy)]
struct Palette {
    kind: ThemeKind,
    panel: Color,
    panel_alt: Color,
    border: Color,
    text: Color,
    muted: Color,
    faint: Color,
    chip: Color,
    dialog: Color,
}
fn palette(kind: ThemeKind) -> Palette {
    // Suite design-system tokens (harbor navy / crab / warm paper).
    let pal = suite::palette(kind);
    Palette {
        kind,
        panel: if kind == ThemeKind::Glass {
            pal.paper.with_alpha(208)
        } else {
            pal.paper
        },
        panel_alt: pal.chip,
        border: pal.border,
        text: pal.ink,
        muted: pal.muted,
        faint: pal.faint,
        chip: pal.chip,
        dialog: pal.paper, // opaque, always
    }
}

// ---------- app state ----------

/// One row/detail view, built either from a real persisted job
/// (snapshots + history on disk) or from labeled demo data.
struct JobView {
    job: BackupJob,
    status: String,
    last_run: String,
    last_snapshot: String,
    files: usize,
    size_bytes: u64,
    diff: Diff,
}

fn demo_views() -> Vec<JobView> {
    demo_jobs()
        .into_iter()
        .map(|d| JobView {
            job: d.job,
            status: d.status.to_string(),
            last_run: d.last_run.to_string(),
            last_snapshot: d.last_snapshot.to_string(),
            files: d.files,
            size_bytes: d.size_bytes,
            diff: d.diff,
        })
        .collect()
}

fn real_view(job: BackupJob) -> JobView {
    let snapshots = list_snapshots(&job);
    let history = load_history(&job.job_dir());
    let last = snapshots.last();
    let verified = last.is_some_and(|snap| {
        history
            .iter()
            .any(|e| e.event == HistoryEvent::Verified && e.snapshot_id == snap.id)
    });
    let status = if !job.enabled {
        "Disabled".to_string()
    } else if verified {
        "Verified OK".to_string()
    } else {
        let last_success = last_success_from_history(&history, &job.id);
        assess_job(&job, last_success, now_unix(), 3600).label()
    };
    let diff = match (snapshots.len(), last) {
        (n, Some(snap)) if n >= 2 => diff_against_with_empty_dirs(
            Some(&snapshots[n - 2].manifest),
            &snap.manifest.files,
            &snap.manifest.empty_dirs,
        ),
        (_, Some(snap)) => {
            diff_against_with_empty_dirs(None, &snap.manifest.files, &snap.manifest.empty_dirs)
        }
        _ => Diff::default(),
    };
    JobView {
        last_run: last
            .map(|snap| format_unix(snap.manifest.created_unix)[..16].to_string())
            .unwrap_or_else(|| "Never".into()),
        last_snapshot: last
            .map(|snap| snap.id.clone())
            .unwrap_or_else(|| "none yet".into()),
        files: last.map(|snap| snap.manifest.files.len()).unwrap_or(0),
        size_bytes: last.map(|snap| snap.manifest.total_bytes()).unwrap_or(0),
        job,
        status,
        diff,
    }
}

struct App {
    pal: Palette,
    jobs: Vec<JobView>,
    /// True when `jobs` came from a persisted jobs file.
    real: bool,
    jobs_path: Option<PathBuf>,
    selected: usize,
    /// First visible job index; the list shows JOBS_PER_PAGE rows.
    job_scroll: usize,
    hover: Point,
    status: String,
    dialog: bool,
    health_dialog: bool,
    policy: ConflictPolicy,
    /// Real demo snapshot (temp folder), once the user runs one.
    demo_snapshot: Option<PathBuf>,
    demo_summary: Option<String>,
}

impl App {
    fn with_jobs_path(kind: ThemeKind, jobs_path: Option<PathBuf>) -> Self {
        let mut real = false;
        let mut jobs = demo_views();
        let mut status =
            "Demo jobs shown. Run demo backup writes only to your temp folder.".to_string();
        if let Some(path) = &jobs_path {
            if path.is_file() {
                match load_jobs_file(path) {
                    Ok(loaded) if !loaded.is_empty() => {
                        jobs = loaded.into_iter().map(real_view).collect();
                        real = true;
                        status = format!(
                            "Real jobs from {}. Back up, Verify and Restore act on the selected job.",
                            path.display()
                        );
                    }
                    Ok(_) => {
                        status = format!(
                            "Jobs file {} is empty; demo jobs shown. Add one with --add-job.",
                            path.display()
                        );
                    }
                    Err(e) => {
                        // Fail closed and say so: never silently
                        // fall back as if the file did not exist.
                        status = format!(
                            "Jobs file {} could not be loaded ({e}); demo jobs shown, nothing real will run.",
                            path.display()
                        );
                    }
                }
            }
        }
        Self {
            pal: palette(kind),
            jobs,
            real,
            jobs_path,
            selected: 0,
            job_scroll: 0,
            hover: Point::new(-100.0, -100.0),
            status,
            dialog: false,
            health_dialog: false,
            policy: ConflictPolicy::KeepBoth,
            demo_snapshot: None,
            demo_summary: None,
        }
    }

    fn selected_job(&self) -> BackupJob {
        self.jobs[self.selected.min(self.jobs.len() - 1)]
            .job
            .clone()
    }

    /// Largest legal first-visible index (last page stays full
    /// when there are more jobs than fit).
    fn max_job_scroll(&self) -> usize {
        self.jobs.len().saturating_sub(JOBS_PER_PAGE)
    }

    fn clamp_job_scroll(&mut self) {
        self.job_scroll = self.job_scroll.min(self.max_job_scroll());
        if !self.jobs.is_empty() {
            self.selected = self.selected.min(self.jobs.len() - 1);
        }
    }

    fn ensure_selected_visible(&mut self) {
        self.clamp_job_scroll();
        if self.selected < self.job_scroll {
            self.job_scroll = self.selected;
        } else if self.selected >= self.job_scroll + JOBS_PER_PAGE {
            self.job_scroll = self.selected + 1 - JOBS_PER_PAGE;
        }
        self.clamp_job_scroll();
    }

    fn select_job(&mut self, index: usize) {
        if self.jobs.is_empty() {
            return;
        }
        self.selected = index.min(self.jobs.len() - 1);
        self.ensure_selected_visible();
    }

    fn move_selection(&mut self, delta: isize) {
        if self.jobs.is_empty() {
            return;
        }
        let next = (self.selected as isize + delta).clamp(0, self.jobs.len() as isize - 1) as usize;
        self.select_job(next);
    }

    /// PageUp/PageDown and the Previous/Next buttons: move the
    /// selection a page and align the viewport to that page, so
    /// the visible range is always a whole page where possible.
    fn page_selection(&mut self, pages: isize) {
        if self.jobs.is_empty() {
            return;
        }
        let next = (self.selected as isize + pages * JOBS_PER_PAGE as isize)
            .clamp(0, self.jobs.len() as isize - 1) as usize;
        self.selected = next;
        self.job_scroll = (next / JOBS_PER_PAGE) * JOBS_PER_PAGE;
        self.clamp_job_scroll();
        self.ensure_selected_visible();
    }

    /// Mouse wheel over the job list: scroll the viewport one job
    /// per notch without changing the selection.
    fn scroll_jobs(&mut self, delta_y: f32) {
        if delta_y > 0.0 {
            self.job_scroll = (self.job_scroll + 1).min(self.max_job_scroll());
        } else if delta_y < 0.0 {
            self.job_scroll = self.job_scroll.saturating_sub(1);
        }
    }

    fn refresh_real(&mut self) {
        if !self.real {
            return;
        }
        let selected_id = self.selected_job().id;
        let Some(path) = self.jobs_path.clone() else {
            return;
        };
        if let Ok(loaded) = load_jobs_file(&path) {
            if !loaded.is_empty() {
                self.jobs = loaded.into_iter().map(real_view).collect();
                self.selected = self
                    .jobs
                    .iter()
                    .position(|j| j.job.id == selected_id)
                    .unwrap_or(0);
                self.ensure_selected_visible();
            }
        }
    }

    /// Latest snapshot dir for the selected job (real mode) or
    /// the demo snapshot (demo mode).
    fn active_snapshot(&self) -> Option<PathBuf> {
        if self.real {
            list_snapshots(&self.selected_job())
                .last()
                .map(|s| s.dir.clone())
        } else {
            self.demo_snapshot.clone()
        }
    }

    fn restore_target(&self) -> PathBuf {
        if self.real {
            let job = self.selected_job();
            job.destination.join(format!("{}-restore", job.id))
        } else {
            Self::demo_root().join("restore")
        }
    }

    fn run_backup_action(&mut self) {
        if !self.real {
            self.run_demo_backup();
            return;
        }
        let job = self.selected_job();
        match run_backup(&job, now_unix()) {
            Ok(report) => {
                self.status = format!(
                    "Snapshot {} for {}: {} copied, {} deduplicated, {} empty dirs ({})",
                    report.snapshot_id,
                    job.name,
                    report.copied_files,
                    report.fully_deduped_files,
                    report.empty_dirs,
                    report.diff.summary()
                );
                self.refresh_real();
            }
            Err(e) => self.status = format!("Backup of {} failed: {e}", job.name),
        }
    }

    fn demo_root() -> PathBuf {
        std::env::temp_dir().join("crabby-backup-demo")
    }

    /// Real incremental backup of sample files in the temp folder.
    /// Each run edits one sample file, so run 2+ writes only that
    /// file's new chunks and deduplicates the rest - live.
    fn run_demo_backup(&mut self) {
        self.run_demo_backup_at(now_unix());
    }

    fn run_demo_backup_at(&mut self, now: u64) {
        let root = Self::demo_root();
        let src = root.join("documents");
        let setup = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(src.join("reports"))?;
            // A nested empty directory, so the demo backup records
            // and restores empty-dir structure for real.
            std::fs::create_dir_all(src.join("empty/nested"))?;
            if !src.join("notes.txt").exists() {
                std::fs::write(src.join("notes.txt"), "Crabby Backup demo notes\n")?;
                std::fs::write(src.join("reports/q1.txt"), "quarter one\n")?;
                std::fs::write(src.join("reports/q2.txt"), "quarter two\n")?;
            } else {
                let mut notes = std::fs::read_to_string(src.join("notes.txt"))?;
                notes.push_str(&format!("edited at {}\n", format_unix(now)));
                std::fs::write(src.join("notes.txt"), notes)?;
            }
            Ok(())
        })();
        if let Err(e) = setup {
            self.status = format!("Demo setup failed: {e}");
            return;
        }
        let job = BackupJob::new("Documents", vec![src], root.join("backups"));
        match run_backup(&job, now) {
            Ok(report) => {
                self.status = format!(
                    "Real demo snapshot {}: {} copied, {} deduplicated, {} empty dirs ({})",
                    report.snapshot_id,
                    report.copied_files,
                    report.fully_deduped_files,
                    report.empty_dirs,
                    report.diff.summary()
                );
                self.demo_summary = Some(format!(
                    "{} - {} files, {}",
                    report.snapshot_id,
                    report.manifest.files.len(),
                    human_bytes(report.manifest.total_bytes())
                ));
                self.demo_snapshot = Some(report.snapshot_dir);
            }
            Err(e) => self.status = format!("Demo backup failed: {e}"),
        }
    }

    fn verify_action(&mut self) {
        match self.active_snapshot() {
            None => {
                self.status = if self.real {
                    "No snapshot yet for this job. Back up now first, then Verify.".into()
                } else {
                    "Run demo backup first, then Verify checks that snapshot.".into()
                }
            }
            Some(dir) => match verify_snapshot(&dir) {
                Ok(r) => {
                    self.status = format!("Verify {}: {}", r.snapshot_id, r.summary());
                    if self.real && r.is_healthy() {
                        let job = self.selected_job();
                        let _ = append_history(
                            &job.job_dir(),
                            &HistoryEntry {
                                unix: now_unix(),
                                job_id: job.id.clone(),
                                event: HistoryEvent::Verified,
                                snapshot_id: r.snapshot_id.clone(),
                                files: r.ok,
                                bytes: 0,
                                message: r.summary(),
                            },
                        );
                        self.refresh_real();
                    }
                }
                Err(e) => self.status = format!("Verify failed: {e}"),
            },
        }
    }

    fn restore_plan_summary(&self) -> String {
        match self.active_snapshot() {
            None => {
                if self.real {
                    "No snapshot yet for this job. Back up now first; the restore plan is then computed against the restore folder shown here.".into()
                } else {
                    "No demo snapshot yet. Run demo backup first; the plan is then computed against a temp restore folder.".into()
                }
            }
            Some(dir) => {
                let target = self.restore_target();
                match plan_restore(&dir, &target, self.policy) {
                    Ok(plan) => format!(
                        "Snapshot {} -> {} : {} ({} to write)",
                        plan.snapshot_id,
                        target.display(),
                        plan.summary(),
                        human_bytes(plan.writable_bytes())
                    ),
                    Err(e) => format!("Plan failed: {e}"),
                }
            }
        }
    }

    fn demo_job() -> BackupJob {
        let root = Self::demo_root();
        BackupJob::new(
            "Documents",
            vec![root.join("documents")],
            root.join("backups"),
        )
    }

    /// Health dialog lines: chain integrity, snapshot compare,
    /// GFS retention plan and due assessment (engine modules).
    fn health_lines(&self) -> Vec<String> {
        let job = if self.real {
            self.selected_job()
        } else {
            Self::demo_job()
        };
        let snapshots = list_snapshots(&job);
        if snapshots.is_empty() {
            return if self.real {
                vec![
                    format!("No snapshots yet for {}.", job.name),
                    "Back up now (twice for a compare), then reopen Health.".into(),
                    format!("Snapshots will land in {}.", job.snapshots_dir().display()),
                ]
            } else {
                vec![
                    "No demo snapshots yet.".into(),
                    "Run demo backup (twice for a compare), then reopen Health.".into(),
                    "Nothing outside the temp folder is read.".into(),
                ]
            };
        }
        let mut lines = vec![format!(
            "{} snapshot(s) for {} in {}",
            snapshots.len(),
            job.name,
            job.snapshots_dir().display()
        )];
        let chain = integrity::verify_chain(&job);
        lines.push(format!("Chain: {}", chain.summary()));
        for issue in chain.issues.iter().take(3) {
            lines.push(format!("Issue {}: {}", issue.snapshot_id, issue.detail));
        }
        for warning in chain.warnings.iter().take(2) {
            lines.push(format!(
                "Warning {}: {}",
                warning.snapshot_id, warning.detail
            ));
        }
        if snapshots.len() >= 2 {
            let a = &snapshots[snapshots.len() - 2];
            let b = &snapshots[snapshots.len() - 1];
            match compare_snapshots(&a.dir, &b.dir) {
                Ok(diff) => lines.push(format!("Compare: {}", diff.summary())),
                Err(e) => lines.push(format!("Compare failed: {e}")),
            }
        } else {
            lines.push(
                if self.real {
                    "Compare needs two snapshots; back up again."
                } else {
                    "Compare needs two snapshots; run demo backup again."
                }
                .into(),
            );
        }
        let stamps: Vec<(String, u64)> = snapshots
            .iter()
            .map(|s| (s.id.clone(), s.manifest.created_unix))
            .collect();
        let decisions = plan_gfs_retention(&stamps, &GfsPolicy::default(), now_unix());
        let keep = decisions.iter().filter(|d| d.keep).count();
        lines.push(format!(
            "Retention (GFS default): keep {keep}, prune {} (plan only, nothing deleted)",
            decisions.len() - keep
        ));
        let last = snapshots.last().map(|s| s.manifest.created_unix);
        let due = assess_job(&job, last, now_unix(), 3600);
        lines.push(format!("Schedule: {:?}", due.state));
        lines.push("Encrypted exports (.crabenc) are inspected, never decrypted here.".into());
        lines
    }

    fn execute_restore_action(&mut self) {
        let Some(dir) = self.active_snapshot() else {
            self.status = if self.real {
                "No snapshot to restore yet.".into()
            } else {
                "Run demo backup first.".into()
            };
            return;
        };
        let target = self.restore_target();
        match plan_restore(&dir, &target, self.policy).and_then(|p| execute_restore(&p)) {
            Ok(r) => {
                self.status = format!(
                    "Restored to {}: {} copied, {} overwritten, {} renamed, {} skipped, {} empty dirs created",
                    target.display(),
                    r.copied,
                    r.overwritten,
                    r.renamed,
                    r.skipped,
                    r.empty_dirs_created
                );
                self.dialog = false;
            }
            Err(e) => self.status = format!("Restore refused: {e}"),
        }
    }
}

// ---------- layout ----------
/// Job rows visible at once; the rest are a page/scroll away.
const JOBS_PER_PAGE: usize = 3;

struct Layout {
    theme_btns: [Rect; 3],
    run_btn: Rect,
    job_rows: Vec<Rect>,
    jobs_panel: Rect,
    prev_jobs_btn: Rect,
    next_jobs_btn: Rect,
    detail: Rect,
    history: Rect,
    verify_btn: Rect,
    restore_btn: Rect,
    backup_btn: Rect,
    health_btn: Rect,
}
fn layout(w: f32, _h: f32, job_count: usize, job_scroll: usize) -> Layout {
    let margin = 24.0;
    let theme_x = w - margin - 188.0 - 12.0 - 192.0;
    let jobs_panel = Rect::new(margin, 92.0, 300.0, 452.0);
    let visible = job_count.saturating_sub(job_scroll).min(JOBS_PER_PAGE);
    let job_rows = (0..visible)
        .map(|i| Rect::new(margin + 12.0, 138.0 + i as f32 * 112.0, 276.0, 104.0))
        .collect();
    let detail = Rect::new(340.0, 92.0, w - 340.0 - margin, 300.0);
    Layout {
        theme_btns: [
            Rect::new(theme_x, 20.0, 64.0, 36.0),
            Rect::new(theme_x + 64.0, 20.0, 64.0, 36.0),
            Rect::new(theme_x + 128.0, 20.0, 64.0, 36.0),
        ],
        run_btn: Rect::new(w - margin - 188.0, 20.0, 188.0, 36.0),
        job_rows,
        jobs_panel,
        prev_jobs_btn: Rect::new(margin + 12.0, 476.0, 88.0, 30.0),
        next_jobs_btn: Rect::new(margin + 200.0, 476.0, 88.0, 30.0),
        detail,
        history: Rect::new(340.0, 452.0, w - 340.0 - margin, 244.0),
        backup_btn: Rect::new(340.0, 404.0, 200.0, 36.0),
        verify_btn: Rect::new(552.0, 404.0, 190.0, 36.0),
        restore_btn: Rect::new(754.0, 404.0, 196.0, 36.0),
        health_btn: Rect::new(962.0, 404.0, 194.0, 36.0),
    }
}
fn dialog_rect(w: f32, h: f32) -> Rect {
    Rect::new((w - 580.0) / 2.0, (h - 400.0) / 2.0, 580.0, 400.0)
}
fn policy_rows(w: f32, h: f32) -> [Rect; 4] {
    let d = dialog_rect(w, h);
    [0, 1, 2, 3].map(|i| {
        Rect::new(
            d.x() + 24.0,
            d.y() + 118.0 + i as f32 * 42.0,
            d.width() - 48.0,
            36.0,
        )
    })
}

// ---------- drawing ----------
fn panel(app: &App, p: &mut Painter, r: Rect) {
    if app.pal.kind == ThemeKind::Glass {
        p.shadow(
            r,
            14.0,
            Point::new(0.0, 6.0),
            18.0,
            Color::BLACK.with_alpha(90),
        );
        p.glass_panel(r, 14.0, app.pal.panel, 6.0);
    } else {
        p.rounded_rect(r, 14.0, app.pal.panel);
    }
    p.border(r, 14.0, 1.0, app.pal.border);
}

fn button(app: &App, text: &Text, p: &mut Painter, r: Rect, label: &str, primary: bool) {
    let hovered = r.contains(app.hover);
    let pal = suite::palette(app.pal.kind);
    let style = if primary {
        suite::Btn::Accent
    } else {
        suite::Btn::Normal
    };
    suite::button_surface(
        p,
        r,
        style,
        &pal,
        suite::BtnState {
            hover: hovered,
            ..Default::default()
        },
    );
    text.draw_center(
        p,
        label,
        r.center().x,
        r.center().y + 5.0,
        13.5,
        if primary { Color::WHITE } else { app.pal.text },
    );
}

fn button_enabled(app: &App, text: &Text, p: &mut Painter, r: Rect, label: &str, enabled: bool) {
    if enabled {
        button(app, text, p, r, label, false);
    } else {
        p.rounded_rect(r, 8.0, app.pal.chip.with_alpha(120));
        text.draw_center(
            p,
            label,
            r.center().x,
            r.center().y + 5.0,
            13.5,
            app.pal.faint,
        );
    }
}

fn pill(
    app: &App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    label: &str,
    fill: Color,
    fg: Color,
) -> f32 {
    let w = text.width(label, 11.5) + 18.0;
    let r = Rect::new(x, y, w, 22.0);
    p.rounded_rect(r, 11.0, fill);
    text.draw_center(p, label, r.center().x, r.center().y + 4.0, 11.5, fg);
    let _ = app;
    w
}

fn draw(app: &App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let pal = &app.pal;
    let l = layout(w, h, app.jobs.len(), app.job_scroll);
    let mut p = Painter::new(fb);
    p.set_scale(scale);

    suite::draw_background(&mut p, w, h, pal.kind, &suite::palette(pal.kind));

    // Navy OS header band (shared suite chrome); click rects unchanged.
    let sub = "Local snapshots - incremental, verified, restorable, encrypted exports";
    suite::draw_os_header_ex(
        &mut p,
        w,
        "Crabby Backup",
        sub,
        pal.kind,
        &suite::palette(pal.kind),
        l.theme_btns,
        l.theme_btns[0].x(),
        Some((
            if app.real {
                "Back up now"
            } else {
                "Run demo backup"
            },
            l.run_btn,
            l.run_btn.contains(app.hover),
            true,
        )),
        &|p, s, x, y, size, c| text.draw(p, s, x, y, size, c),
        &|s, size| text.width(s, size),
    );
    pill(
        app,
        text,
        &mut p,
        77.0 + text.width(sub, 12.5) + 12.0,
        42.0,
        if app.real { "REAL JOBS" } else { "DEMO DATA" },
        CRAB.with_alpha(72),
        Color::rgb(0xff, 0xb3, 0x8a),
    );

    draw_jobs(app, text, &mut p, &l);
    draw_detail(app, text, &mut p, &l);

    button(
        app,
        text,
        &mut p,
        l.backup_btn,
        if app.real {
            "Back up now"
        } else {
            "Back up now (demo)"
        },
        false,
    );
    button(app, text, &mut p, l.verify_btn, "Verify snapshot", false);
    button(app, text, &mut p, l.restore_btn, "Restore plan...", false);
    button(
        app,
        text,
        &mut p,
        l.health_btn,
        "Health / compare...",
        false,
    );

    draw_history(app, text, &mut p, &l);

    // Footer status.
    text.draw(
        &mut p,
        &text.fit(&app.status, 12.5, w - 360.0),
        24.0,
        h - 18.0,
        12.5,
        pal.muted,
    );
    text.draw_right(
        &mut p,
        "Exports seal as .crabenc (ChaCha20-Poly1305)",
        w - 24.0,
        h - 18.0,
        12.5,
        pal.faint,
    );

    if app.dialog {
        draw_dialog(app, text, &mut p, w, h);
    }
    if app.health_dialog {
        draw_health_dialog(app, text, &mut p, w, h);
    }
}

fn draw_jobs(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let pal = &app.pal;
    panel(app, p, l.jobs_panel);
    text.draw(p, "BACKUP JOBS", 40.0, 120.0, 12.0, pal.faint);
    text.draw_right(
        p,
        &format!(
            "{} job{}",
            app.jobs.len(),
            if app.jobs.len() == 1 { "" } else { "s" }
        ),
        l.jobs_panel.right() - 16.0,
        120.0,
        12.0,
        pal.faint,
    );
    for (slot, (i, demo)) in app
        .jobs
        .iter()
        .enumerate()
        .skip(app.job_scroll)
        .take(JOBS_PER_PAGE)
        .enumerate()
    {
        let r = l.job_rows[slot];
        suite::list_row(
            p,
            r,
            &suite::palette(pal.kind),
            r.contains(app.hover),
            i == app.selected,
        );
        let x = r.x() + 16.0;
        p.circle(
            Point::new(x + 5.0, r.y() + 24.0),
            5.0,
            if demo.status == "Verified OK" || demo.status == "Up to date" {
                GREEN
            } else {
                CRAB
            },
        );
        text.draw(p, &demo.job.name, x + 18.0, r.y() + 30.0, 16.0, pal.text);
        text.draw_right(
            p,
            &demo.last_run,
            r.right() - 14.0,
            r.y() + 30.0,
            11.5,
            pal.faint,
        );
        text.draw(
            p,
            &demo.job.schedule.label(),
            x + 18.0,
            r.y() + 52.0,
            12.5,
            pal.muted,
        );
        let dest = format!("to {}", demo.job.destination.display());
        text.draw(
            p,
            &text.fit(&dest, 12.0, r.width() - 32.0),
            x + 18.0,
            r.y() + 72.0,
            12.0,
            pal.faint,
        );
        text.draw(
            p,
            &format!("{} files - {}", demo.files, human_bytes(demo.size_bytes)),
            x + 18.0,
            r.y() + 94.0,
            12.0,
            pal.muted,
        );
    }
    // Paging row: Previous / range / Next, plus a thin scrollbar
    // on the panel edge when jobs overflow the three visible rows.
    let total = app.jobs.len();
    let first = if total == 0 { 0 } else { app.job_scroll + 1 };
    let last = (app.job_scroll + JOBS_PER_PAGE).min(total);
    button_enabled(
        app,
        text,
        p,
        l.prev_jobs_btn,
        "Previous",
        app.job_scroll > 0,
    );
    button_enabled(
        app,
        text,
        p,
        l.next_jobs_btn,
        "Next",
        app.job_scroll < app.max_job_scroll(),
    );
    text.draw_center(
        p,
        &format!("{first}-{last} of {total}"),
        l.jobs_panel.center().x,
        l.prev_jobs_btn.center().y + 5.0,
        12.5,
        pal.muted,
    );
    if total > JOBS_PER_PAGE {
        let track = Rect::new(l.jobs_panel.right() - 8.0, 138.0, 4.0, 328.0);
        p.rounded_rect(track, 2.0, pal.chip);
        let thumb_h = (track.height() * JOBS_PER_PAGE as f32 / total as f32).max(28.0);
        let travel = track.height() - thumb_h;
        let thumb_y =
            track.y() + travel * app.job_scroll as f32 / app.max_job_scroll().max(1) as f32;
        p.rounded_rect(
            Rect::new(track.x(), thumb_y, track.width(), thumb_h),
            2.0,
            pal.muted,
        );
    }
    let jobs_hint = match (&app.jobs_path, app.real) {
        (Some(path), true) => format!("Jobs file: {}", path.display()),
        (Some(_), false) => "Add a real job: crabby-backup --add-job <name> ...".to_string(),
        (None, _) => "Add a job: crabby-backup --add-job <name> ...".to_string(),
    };
    text.draw(
        p,
        &text.fit(&jobs_hint, 12.5, l.jobs_panel.width() - 32.0),
        40.0,
        l.jobs_panel.bottom() - 14.0,
        12.5,
        pal.faint,
    );
    // How-it-works card under the job list.
    let card = Rect::new(24.0, 558.0, 300.0, 138.0);
    panel(app, p, card);
    text.draw(p, "HOW IT WORKS", 40.0, 584.0, 12.0, pal.faint);
    for (i, line) in [
        "Each run hashes sources (SHA-256),",
        "copies only added + changed files,",
        "deduplicates the rest by chunk,",
        "manifest you can read in any editor.",
    ]
    .iter()
    .enumerate()
    {
        text.draw(p, line, 40.0, 608.0 + i as f32 * 20.0, 12.5, pal.muted);
    }
}

fn draw_detail(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let pal = &app.pal;
    let demo = &app.jobs[app.selected];
    let r = l.detail;
    panel(app, p, r);
    let x = r.x() + 20.0;
    text.draw(p, &demo.job.name, x, r.y() + 38.0, 20.0, pal.text);
    let name_w = text.width(&demo.job.name, 20.0);
    pill(
        app,
        text,
        p,
        x + name_w + 14.0,
        r.y() + 18.0,
        &demo.status,
        GREEN.with_alpha(36),
        if pal.kind == ThemeKind::Light {
            Color::rgb(0x14, 0x5e, 0x3a)
        } else {
            Color::rgb(0x7d, 0xe2, 0xae)
        },
    );
    text.draw_right(
        p,
        &format!("Snapshot {}", demo.last_snapshot),
        r.right() - 20.0,
        r.y() + 38.0,
        12.5,
        pal.faint,
    );

    let sources = demo
        .job
        .sources
        .iter()
        .map(|s| s.display().to_string())
        .collect::<Vec<_>>()
        .join("   ");
    let rows: [(&str, String); 7] = [
        ("Sources", sources),
        ("Destination", demo.job.destination.display().to_string()),
        ("Schedule", demo.job.schedule.label()),
        (
            "Retention",
            format!(
                "{}   -   excludes {}",
                demo.job.retention.label(),
                demo.job.excludes.join(", ")
            ),
        ),
        (
            "Integrity",
            "SHA-256 manifest - verify re-hashes every file".to_string(),
        ),
        (
            "Compare",
            format!(
                "vs previous snapshot: +{} added, ~{} changed, -{} deleted · selective restore estimates first",
                demo.diff.added.len(),
                demo.diff.changed.len(),
                demo.diff.deleted.len()
            ),
        ),
        (
            "Next run",
            demo.job
                .schedule
                .next_after(now_unix())
                .map(format_unix)
                .unwrap_or_else(|| "Manual only".into()),
        ),
    ];
    for (i, (label, value)) in rows.iter().enumerate() {
        let y = r.y() + 62.0 + i as f32 * 21.0;
        text.draw(p, label, x, y, 12.5, pal.faint);
        text.draw(
            p,
            &text.fit(value, 13.5, r.width() - 150.0),
            x + 118.0,
            y,
            13.5,
            pal.text,
        );
    }

    // Stat cards.
    let stats: [(&str, String); 4] = [
        ("FILES", format!("{}", demo.files)),
        ("SNAPSHOT SIZE", human_bytes(demo.size_bytes)),
        ("LAST RUN", demo.last_run.to_string()),
        (
            "LAST DIFF",
            format!(
                "+{}  ~{}  -{}",
                demo.diff.added.len(),
                demo.diff.changed.len(),
                demo.diff.deleted.len()
            ),
        ),
    ];
    let card_w = (r.width() - 40.0 - 36.0) / 4.0;
    for (i, (label, value)) in stats.iter().enumerate() {
        let card = Rect::new(
            x + i as f32 * (card_w + 12.0),
            r.bottom() - 92.0,
            card_w,
            72.0,
        );
        p.rounded_rect(card, 12.0, pal.chip);
        text.draw(p, label, card.x() + 14.0, card.y() + 24.0, 11.0, pal.faint);
        text.draw(
            p,
            &text.fit(value, 17.0, card.width() - 24.0),
            card.x() + 14.0,
            card.y() + 52.0,
            17.0,
            pal.text,
        );
    }
}

fn draw_history(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let pal = &app.pal;
    let r = l.history;
    panel(app, p, r);
    text.draw(p, "HISTORY", r.x() + 20.0, r.y() + 32.0, 12.0, pal.faint);
    text.draw_right(
        p,
        if app.real { "history.log" } else { "demo log" },
        r.right() - 20.0,
        r.y() + 32.0,
        12.0,
        pal.faint,
    );
    p.line(
        Point::new(r.x() + 20.0, r.y() + 46.0),
        Point::new(r.right() - 20.0, r.y() + 46.0),
        1.0,
        pal.border,
    );
    let history_rows: Vec<(String, String, String)> = if app.real {
        let job = app.selected_job();
        let mut entries = load_history(&job.job_dir());
        entries.reverse();
        entries
            .into_iter()
            .take(6)
            .map(|e| {
                (
                    format_unix(e.unix),
                    job.name.clone(),
                    format!("{} - {}", e.event.label(), e.message),
                )
            })
            .collect()
    } else {
        demo_history()
            .into_iter()
            .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
            .collect()
    };
    if history_rows.is_empty() {
        text.draw(
            p,
            "No history yet. Back up now writes the first entry.",
            r.x() + 20.0,
            r.y() + 72.0,
            13.0,
            pal.muted,
        );
    }
    for (i, (when, job, event)) in history_rows.iter().enumerate() {
        let y = r.y() + 72.0 + i as f32 * 31.0;
        if i % 2 == 0 {
            p.rounded_rect(
                Rect::new(r.x() + 12.0, y - 20.0, r.width() - 24.0, 30.0),
                8.0,
                pal.panel_alt.with_alpha(if pal.kind == ThemeKind::Glass {
                    60
                } else {
                    120
                }),
            );
        }
        text.draw(p, when, r.x() + 20.0, y, 12.5, pal.faint);
        text.draw(p, job, r.x() + 170.0, y, 13.0, pal.text);
        text.draw(
            p,
            &text.fit(event, 13.0, r.width() - 320.0),
            r.x() + 290.0,
            y,
            13.0,
            pal.muted,
        );
    }
}

fn draw_dialog(app: &App, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let pal = &app.pal;
    // Dim backdrop, then a fully opaque dialog (glass included).
    p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.with_alpha(110));
    let d = dialog_rect(w, h);
    p.shadow(
        d,
        16.0,
        Point::new(0.0, 10.0),
        24.0,
        Color::BLACK.with_alpha(120),
    );
    p.rounded_rect(d, 16.0, pal.dialog);
    p.border(d, 16.0, 1.0, pal.border);
    text.draw(
        p,
        "Restore plan",
        d.x() + 24.0,
        d.y() + 42.0,
        19.0,
        pal.text,
    );
    text.draw(
        p,
        "Choose what happens when a target file already exists.",
        d.x() + 24.0,
        d.y() + 68.0,
        13.0,
        pal.muted,
    );
    text.draw(
        p,
        "CONFLICT POLICY",
        d.x() + 24.0,
        d.y() + 100.0,
        11.5,
        pal.faint,
    );
    let policies = [
        ConflictPolicy::KeepBoth,
        ConflictPolicy::Overwrite,
        ConflictPolicy::SkipExisting,
        ConflictPolicy::FailOnConflict,
    ];
    for (i, policy) in policies.iter().enumerate() {
        let r = policy_rows(w, h)[i];
        suite::list_row(
            p,
            r,
            &suite::palette(pal.kind),
            r.contains(app.hover),
            *policy == app.policy,
        );
        p.circle_border(Point::new(r.x() + 20.0, r.center().y), 7.0, 1.8, pal.muted);
        if *policy == app.policy {
            p.circle(Point::new(r.x() + 20.0, r.center().y), 3.6, CRAB);
        }
        text.draw(
            p,
            policy.label(),
            r.x() + 40.0,
            r.center().y + 5.0,
            13.5,
            pal.text,
        );
    }
    let summary = app.restore_plan_summary();
    // Wrap the summary at ~72 chars.
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in summary.split_whitespace() {
        if cur.len() + word.len() > 72 && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    // Summary sits between the last policy row (~d.y+280) and
    // the buttons (top at d.y+344): three 19px lines from
    // d.y+290 end clear of both. (At d.y+308 the third line
    // ran under the buttons - caught by the restore-plan
    // screenshot state, issue #11.)
    for (i, line) in lines.iter().take(3).enumerate() {
        text.draw(
            p,
            line,
            d.x() + 24.0,
            d.y() + 290.0 + i as f32 * 19.0,
            12.5,
            pal.muted,
        );
    }
    button(
        app,
        text,
        p,
        Rect::new(d.right() - 24.0 - 110.0, d.bottom() - 56.0, 110.0, 36.0),
        "Close",
        false,
    );
    button(
        app,
        text,
        p,
        Rect::new(
            d.right() - 24.0 - 110.0 - 12.0 - 190.0,
            d.bottom() - 56.0,
            190.0,
            36.0,
        ),
        if app.real {
            "Restore to folder"
        } else {
            "Restore to temp folder"
        },
        true,
    );
}

fn draw_health_dialog(app: &App, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let pal = &app.pal;
    p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.with_alpha(110));
    let lines = app.health_lines();
    let dw = (w - 160.0).min(680.0);
    let dh = (118.0 + lines.len() as f32 * 25.0).min(h - 100.0);
    let d = Rect::new((w - dw) / 2.0, (h - dh) / 2.0, dw, dh);
    p.shadow(
        d,
        16.0,
        Point::new(0.0, 10.0),
        24.0,
        Color::BLACK.with_alpha(120),
    );
    p.rounded_rect(d, 16.0, pal.dialog);
    p.border(d, 16.0, 1.0, pal.border);
    text.draw(
        p,
        "Backup health",
        d.x() + 24.0,
        d.y() + 42.0,
        19.0,
        pal.text,
    );
    text.draw_right(
        p,
        "Esc to close",
        d.right() - 24.0,
        d.y() + 42.0,
        12.0,
        pal.muted,
    );
    let mut ly = d.y() + 78.0;
    for line in &lines {
        if ly > d.bottom() - 64.0 {
            break;
        }
        text.draw(
            p,
            &text.fit(line, 13.0, dw - 48.0),
            d.x() + 24.0,
            ly,
            13.0,
            pal.text,
        );
        ly += 25.0;
    }
    button(
        app,
        text,
        p,
        Rect::new(d.right() - 134.0, d.bottom() - 56.0, 110.0, 36.0),
        "Close",
        false,
    );
}

// ---------- input ----------
fn click(app: &mut App, x: f32, y: f32, w: f32, h: f32) {
    let pt = Point::new(x, y);
    if app.health_dialog {
        let lines = app.health_lines();
        let dw = (w - 160.0).min(680.0);
        let dh = (118.0 + lines.len() as f32 * 25.0).min(h - 100.0);
        let d = Rect::new((w - dw) / 2.0, (h - dh) / 2.0, dw, dh);
        if Rect::new(d.right() - 134.0, d.bottom() - 56.0, 110.0, 36.0).contains(pt)
            || !d.contains(pt)
        {
            app.health_dialog = false;
        }
        return;
    }
    if app.dialog {
        let d = dialog_rect(w, h);
        let policies = [
            ConflictPolicy::KeepBoth,
            ConflictPolicy::Overwrite,
            ConflictPolicy::SkipExisting,
            ConflictPolicy::FailOnConflict,
        ];
        for (i, policy) in policies.iter().enumerate() {
            if policy_rows(w, h)[i].contains(pt) {
                app.policy = *policy;
                return;
            }
        }
        if Rect::new(d.right() - 134.0, d.bottom() - 56.0, 110.0, 36.0).contains(pt) {
            app.dialog = false;
            return;
        }
        if Rect::new(d.right() - 336.0, d.bottom() - 56.0, 190.0, 36.0).contains(pt) {
            app.execute_restore_action();
            return;
        }
        if !d.contains(pt) {
            app.dialog = false;
        }
        return;
    }
    let l = layout(w, h, app.jobs.len(), app.job_scroll);
    for (i, kind) in [ThemeKind::Light, ThemeKind::Dark, ThemeKind::Glass]
        .iter()
        .enumerate()
    {
        if l.theme_btns[i].contains(pt) {
            app.pal = palette(*kind);
            return;
        }
    }
    if l.run_btn.contains(pt) || l.backup_btn.contains(pt) {
        app.run_backup_action();
        return;
    }
    if l.verify_btn.contains(pt) {
        app.verify_action();
        return;
    }
    if l.restore_btn.contains(pt) {
        app.dialog = true;
        return;
    }
    if l.health_btn.contains(pt) {
        app.health_dialog = true;
        app.status = "Health: chain, compare and retention plan. Esc closes.".into();
        return;
    }
    if l.prev_jobs_btn.contains(pt) {
        app.page_selection(-1);
        return;
    }
    if l.next_jobs_btn.contains(pt) {
        app.page_selection(1);
        return;
    }
    for (slot, row) in l.job_rows.iter().enumerate() {
        if row.contains(pt) {
            app.select_job(app.job_scroll + slot);
            return;
        }
    }
}

fn print_once(jobs_path: Option<PathBuf>) {
    let app = App::with_jobs_path(ThemeKind::Light, jobs_path);
    if app.real {
        println!(
            "Crabby Backup - real jobs from {}",
            app.jobs_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        );
    } else {
        println!("Crabby Backup - demo jobs (no jobs file; no files read or written)");
    }
    for demo in &app.jobs {
        println!(
            "{:<12} {:<28} {} files  {}  last {}  [{}]",
            demo.job.name,
            demo.job.schedule.label(),
            demo.files,
            human_bytes(demo.size_bytes),
            demo.last_snapshot,
            demo.status
        );
    }
}

/// Headless-render state for screenshot QA (issue #11):
/// `CRABBY_BACKUP_RENDER_STATE` selects which real app state
/// `--render` draws. Unset keeps the legacy behavior (demo
/// snapshots + Health dialog; real jobs main view, or Health
/// with `CRABBY_BACKUP_RENDER_HEALTH`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RenderState {
    Health,
    RestorePlan,
    RestoreEmpty,
    Verified,
}

fn parse_render_state(v: &str) -> Option<RenderState> {
    match v {
        "health" => Some(RenderState::Health),
        "restore-plan" => Some(RenderState::RestorePlan),
        "restore-empty" => Some(RenderState::RestoreEmpty),
        "verified" => Some(RenderState::Verified),
        _ => None,
    }
}

/// Put `app` into the requested render state using the same
/// actions the window buttons run. Demo states write only to
/// the temp demo folder, exactly like "Run demo backup".
fn apply_render_state(app: &mut App, state: RenderState) {
    match state {
        RenderState::Health => {
            if !app.real {
                // Two real demo snapshots (temp folder) so Health
                // shows a real compare/chain/retention plan. An
                // hour apart so the parent chain is sound (two
                // runs in one second read as parent-not-older).
                let last = list_snapshots(&App::demo_job())
                    .last()
                    .map(|s| s.manifest.created_unix)
                    .unwrap_or(0);
                let base = now_unix().max(last + 3600);
                app.run_demo_backup_at(base);
                app.run_demo_backup_at(base + 3600);
            }
            app.health_dialog = true;
        }
        RenderState::RestorePlan => {
            if !app.real {
                app.run_demo_backup();
            }
            app.dialog = true;
        }
        RenderState::RestoreEmpty => {
            // Fresh-session state: no snapshot taken yet, so the
            // dialog carries the honest "run a backup first"
            // plan instead of a computed one. (Real mode shows
            // whatever plan the selected job actually has.)
            app.dialog = true;
        }
        RenderState::Verified => {
            if !app.real {
                app.run_demo_backup();
            }
            app.verify_action();
        }
    }
}

fn main() {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-backup: {e}");
            std::process::exit(2);
        }
    };
    if args.help {
        print!("{HELP}");
        return;
    }
    let jobs_path = args
        .jobs
        .as_ref()
        .map(PathBuf::from)
        .or_else(default_jobs_path);
    if let Some(name) = &args.add_job {
        let Some(path) = &jobs_path else {
            eprintln!("crabby-backup: no jobs file location known; pass --jobs <path>");
            std::process::exit(2);
        };
        if args.sources.is_empty() || args.destination.is_none() {
            eprintln!("crabby-backup: --add-job needs at least one --source and a --destination");
            std::process::exit(2);
        }
        let mut jobs = if path.is_file() {
            match load_jobs_file(path) {
                Ok(jobs) => jobs,
                Err(e) => {
                    eprintln!(
                        "crabby-backup: cannot load jobs file {}: {e}",
                        path.display()
                    );
                    std::process::exit(2);
                }
            }
        } else {
            Vec::new()
        };
        let job = BackupJob::new(
            name.clone(),
            args.sources.iter().map(PathBuf::from).collect(),
            PathBuf::from(args.destination.as_ref().unwrap()),
        );
        if jobs.iter().any(|j| j.id == job.id) {
            eprintln!("crabby-backup: a job with id {:?} already exists", job.id);
            std::process::exit(2);
        }
        if let Err(e) = job.validate() {
            eprintln!("crabby-backup: {e}");
            std::process::exit(2);
        }
        jobs.push(job.clone());
        match save_jobs_file(path, &jobs) {
            Ok(()) => println!(
                "added job {:?} ({}) to {}",
                job.name,
                job.id,
                path.display()
            ),
            Err(e) => {
                eprintln!("crabby-backup: cannot save jobs file: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(id) = &args.run_job {
        let Some(path) = &jobs_path else {
            eprintln!("crabby-backup: no jobs file location known; pass --jobs <path>");
            std::process::exit(2);
        };
        let jobs = match load_jobs_file(path) {
            Ok(jobs) => jobs,
            Err(e) => {
                eprintln!(
                    "crabby-backup: cannot load jobs file {}: {e}",
                    path.display()
                );
                std::process::exit(2);
            }
        };
        let Some(job) = jobs.iter().find(|j| &j.id == id) else {
            eprintln!("crabby-backup: no job with id {id:?} in {}", path.display());
            std::process::exit(2);
        };
        match run_backup(job, now_unix()) {
            Ok(report) => println!(
                "{}: snapshot {} ({} copied, {} deduplicated; {})",
                job.id,
                report.snapshot_id,
                report.copied_files,
                report.fully_deduped_files,
                report.diff.summary()
            ),
            Err(e) => {
                eprintln!("crabby-backup: backup of {} failed: {e}", job.id);
                std::process::exit(1);
            }
        }
        return;
    }
    if args.lock_break_plan.is_some() || args.lock_break_execute.is_some() {
        // Plan/confirm stale-lock break: plan prints the owner
        // and a confirmation token and deletes nothing; execute
        // requires that exact token, so it can only break the
        // lock contents the human actually saw.
        let (id, confirm_token) = match &args.lock_break_execute {
            Some(spec) => match spec.rsplit_once(':') {
                Some((id, token)) if !id.is_empty() && !token.is_empty() => {
                    (id.to_string(), Some(token.to_string()))
                }
                _ => {
                    eprintln!("crabby-backup: --lock-break-execute needs <id>:<token> from --lock-break-plan");
                    std::process::exit(2);
                }
            },
            None => (args.lock_break_plan.clone().unwrap(), None),
        };
        let Some(path) = &jobs_path else {
            eprintln!("crabby-backup: no jobs file location known; pass --jobs <path>");
            std::process::exit(2);
        };
        let jobs = match load_jobs_file(path) {
            Ok(jobs) => jobs,
            Err(e) => {
                eprintln!(
                    "crabby-backup: cannot load jobs file {}: {e}",
                    path.display()
                );
                std::process::exit(2);
            }
        };
        let Some(job) = jobs.iter().find(|j| j.id == id) else {
            eprintln!("crabby-backup: no job with id {id:?} in {}", path.display());
            std::process::exit(2);
        };
        match plan_lock_break(&job.job_dir()) {
            Ok(plan) => {
                println!("{}: leftover job lock:", job.id);
                println!("{}", plan.summary());
                match confirm_token {
                    None => println!(
                        "nothing deleted; if that owner process is dead, re-run with --lock-break-execute {}:{}",
                        job.id,
                        plan.confirmation_token()
                    ),
                    Some(token) if token == plan.confirmation_token() => {
                        match execute_lock_break(&plan) {
                            Ok(removed) => println!(
                                "{}: broke {removed} lock file(s); the job can run again",
                                job.id
                            ),
                            Err(e) => {
                                eprintln!("crabby-backup: lock break failed: {e}");
                                std::process::exit(1);
                            }
                        }
                    }
                    Some(_) => {
                        eprintln!(
                            "crabby-backup: confirmation token does not match the current lock; re-run --lock-break-plan {} and confirm the owner is dead",
                            job.id
                        );
                        std::process::exit(1);
                    }
                }
            }
            Err(e) => {
                eprintln!("crabby-backup: lock break planning failed: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.gc_plan.is_some() || args.gc_execute.is_some() {
        let execute = args.gc_execute.is_some();
        let id = args.gc_execute.as_ref().or(args.gc_plan.as_ref()).unwrap();
        let Some(path) = &jobs_path else {
            eprintln!("crabby-backup: no jobs file location known; pass --jobs <path>");
            std::process::exit(2);
        };
        let jobs = match load_jobs_file(path) {
            Ok(jobs) => jobs,
            Err(e) => {
                eprintln!(
                    "crabby-backup: cannot load jobs file {}: {e}",
                    path.display()
                );
                std::process::exit(2);
            }
        };
        let Some(job) = jobs.iter().find(|j| &j.id == id) else {
            eprintln!("crabby-backup: no job with id {id:?} in {}", path.display());
            std::process::exit(2);
        };
        // Plan first, always printed; execute runs exactly the
        // plan shown (re-validated inside execute_gc).
        match plan_gc(job) {
            Ok(plan) => {
                println!("{}: chunk GC plan: {}", job.id, plan.summary());
                for chunk in &plan.unreferenced {
                    println!(
                        "  unreferenced {} ({})",
                        chunk.sha256_hex,
                        human_bytes(chunk.len)
                    );
                }
                for hash in &plan.missing_referenced {
                    println!("  MISSING referenced chunk {hash}");
                }
                for entry in &plan.invalid_entries {
                    println!("  unrecognized store entry {entry} (never deleted)");
                }
                if execute {
                    match execute_gc(job, &plan) {
                        Ok(report) => println!(
                            "{}: chunk GC deleted {} chunk(s), reclaimed {}, kept {}",
                            job.id,
                            report.deleted_chunks,
                            human_bytes(report.reclaimed_bytes),
                            report.kept_chunks
                        ),
                        Err(e) => {
                            eprintln!("crabby-backup: chunk GC failed: {e}");
                            std::process::exit(1);
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("crabby-backup: chunk GC planning failed: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.once {
        print_once(jobs_path);
        return;
    }
    if let Some(jobs_path) = &args.daemon_once {
        let jobs = match load_jobs_file(std::path::Path::new(jobs_path)) {
            Ok(jobs) => jobs,
            Err(e) => {
                eprintln!("crabby-backup: cannot load jobs file {jobs_path}: {e}");
                std::process::exit(2);
            }
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let policy = if args.skip_missed {
            CatchUpPolicy::SkipMissed
        } else {
            CatchUpPolicy::RunOnceNow
        };
        let reports = run_due_jobs(&jobs, now, policy);
        let mut failed = false;
        for report in &reports {
            println!("{}", report.label());
            failed |= matches!(report.outcome, JobOutcome::Failed { .. });
        }
        if failed {
            std::process::exit(1);
        }
        return;
    }
    let kind = match args
        .theme
        .or_else(|| {
            std::env::var("CRABBY_BACKUP_THEME")
                .ok()
                .and_then(|v| parse_theme(&v))
        })
        .unwrap_or(ThemeChoice::Light)
    {
        ThemeChoice::Light => ThemeKind::Light,
        ThemeChoice::Dark => ThemeKind::Dark,
        ThemeChoice::Glass => ThemeKind::Glass,
    };
    let mut app = App::with_jobs_path(kind, jobs_path);
    let text = Text::load();

    if let Some(path) = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_BACKUP_RENDER").ok())
    {
        // Screenshot QA: select (and page to) a job past the first
        // three, e.g. CRABBY_BACKUP_RENDER_JOB=4 with 7 jobs.
        if let Some(index) = std::env::var("CRABBY_BACKUP_RENDER_JOB")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
        {
            if !app.jobs.is_empty() {
                app.selected = index.min(app.jobs.len() - 1);
                app.job_scroll = (app.selected / JOBS_PER_PAGE) * JOBS_PER_PAGE;
                app.clamp_job_scroll();
            }
        }
        match std::env::var("CRABBY_BACKUP_RENDER_STATE")
            .ok()
            .and_then(|v| parse_render_state(&v))
        {
            Some(state) => apply_render_state(&mut app, state),
            None if app.real => {
                // Real-jobs screenshot: main view over the persisted
                // jobs/snapshots/history exactly as loaded.
                if std::env::var_os("CRABBY_BACKUP_RENDER_HEALTH").is_some() {
                    app.health_dialog = true;
                }
            }
            None => apply_render_state(&mut app, RenderState::Health),
        }
        let (w, h) = (1180u32, 760u32);
        let mut fb = Framebuffer::new(w, h);
        draw(&app, &text, &mut fb, w as f32, h as f32, 1.0);
        let png = encode_png_argb(fb.pixels(), w, h);
        std::fs::write(&path, png).expect("write screenshot png");
        println!("rendered {path} ({w}x{h})");
        return;
    }

    let config = WindowConfig {
        title: "Crabby Backup".into(),
        width: 1180,
        height: 760,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-backup: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    loop {
        let mut dirty = true;
        match window.next_event(Duration::from_millis(200)) {
            Some(Event::Close) => break,
            Some(Event::Resize { width, height }) => {
                w = width;
                h = height;
            }
            Some(Event::MouseMove { x, y, .. }) => app.hover = Point::new(x as f32, y as f32),
            Some(Event::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                ..
            }) => click(&mut app, x as f32, y as f32, w as f32, h as f32),
            Some(Event::Wheel { x, y, delta_y, .. }) => {
                let l = layout(w as f32, h as f32, app.jobs.len(), app.job_scroll);
                if !app.dialog
                    && !app.health_dialog
                    && l.jobs_panel.contains(Point::new(x as f32, y as f32))
                {
                    app.scroll_jobs(delta_y);
                } else {
                    dirty = false;
                }
            }
            Some(Event::Key {
                key, pressed: true, ..
            }) => match key {
                Key::Escape => {
                    if app.health_dialog {
                        app.health_dialog = false;
                    } else if app.dialog {
                        app.dialog = false;
                    } else {
                        break;
                    }
                }
                Key::Char(c) if c.eq_ignore_ascii_case(&'h') => {
                    app.health_dialog = !app.health_dialog;
                }
                Key::Down if !app.dialog && !app.health_dialog => app.move_selection(1),
                Key::Up if !app.dialog && !app.health_dialog => app.move_selection(-1),
                Key::PageDown if !app.dialog && !app.health_dialog => app.page_selection(1),
                Key::PageUp if !app.dialog && !app.health_dialog => app.page_selection(-1),
                Key::Home if !app.dialog && !app.health_dialog => app.select_job(0),
                Key::End if !app.dialog && !app.health_dialog => {
                    app.select_job(app.jobs.len().saturating_sub(1))
                }
                _ => dirty = false,
            },
            _ => {}
        }
        if dirty {
            let scale = window.scale_factor();
            let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
            let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
            draw(&app, &text, &mut fb, w as f32, h as f32, scale);
            window.present(fb.pixels(), pw, ph);
        }
    }
}

#[cfg(test)]
mod gui_wiring_tests {
    use super::*;

    #[test]
    fn health_lines_are_honest_without_snapshots_or_real_with_them() {
        let app = App::with_jobs_path(ThemeKind::Light, None);
        let lines = app.health_lines();
        assert!(!lines.is_empty());
        // Either the honest empty state or real chain/compare
        // lines from demo snapshots in the temp folder.
        assert!(
            lines[0].contains("No demo snapshots")
                || lines[0].contains("snapshot(s) for Documents"),
            "{lines:?}"
        );
    }
    #[test]
    fn render_state_names_parse_and_unknown_is_none() {
        assert_eq!(parse_render_state("health"), Some(RenderState::Health));
        assert_eq!(
            parse_render_state("restore-plan"),
            Some(RenderState::RestorePlan)
        );
        assert_eq!(
            parse_render_state("restore-empty"),
            Some(RenderState::RestoreEmpty)
        );
        assert_eq!(parse_render_state("verified"), Some(RenderState::Verified));
        assert_eq!(parse_render_state("bogus"), None);
        assert_eq!(parse_render_state(""), None);
    }

    #[test]
    fn restore_empty_render_state_is_the_honest_no_snapshot_dialog() {
        let mut app = App::with_jobs_path(ThemeKind::Light, None);
        apply_render_state(&mut app, RenderState::RestoreEmpty);
        assert!(app.dialog);
        assert!(!app.health_dialog);
        assert!(app.demo_snapshot.is_none());
        assert!(
            app.restore_plan_summary().contains("No demo snapshot yet"),
            "{}",
            app.restore_plan_summary()
        );
    }

    #[test]
    fn real_jobs_file_drives_gui_state_and_actions() {
        let dir =
            std::env::temp_dir().join(format!("crabby-backup-gui-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("docs");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), "alpha").unwrap();
        let job = BackupJob::new("Docs", vec![src], dir.join("backups"));
        let jobs_path = dir.join("jobs.txt");
        save_jobs_file(&jobs_path, std::slice::from_ref(&job)).unwrap();
        let mut app = App::with_jobs_path(ThemeKind::Light, Some(jobs_path));
        assert!(app.real);
        assert_eq!(app.jobs.len(), 1);
        assert_eq!(app.jobs[0].files, 0);
        app.run_backup_action();
        assert!(app.status.contains("Snapshot"), "{}", app.status);
        assert_eq!(app.jobs[0].files, 1);
        app.verify_action();
        assert!(app.status.contains("Verify"), "{}", app.status);
        assert_eq!(app.jobs[0].status, "Verified OK");
        assert!(app.health_lines()[0].contains("1 snapshot(s) for Docs"));
        assert!(app.restore_plan_summary().contains("docs-restore"));
        app.execute_restore_action();
        assert!(dir.join("backups/docs-restore/0-docs/a.txt").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn app_with_jobs(count: usize) -> App {
        let mut app = App::with_jobs_path(ThemeKind::Light, None);
        while app.jobs.len() < count {
            let n = app.jobs.len() + 1;
            app.jobs.push(JobView {
                job: BackupJob::new(
                    format!("Job {n}"),
                    vec![PathBuf::from(format!("/tmp/job-{n}"))],
                    PathBuf::from("/tmp/backups"),
                ),
                status: "Manual".into(),
                last_run: "Never".into(),
                last_snapshot: "none yet".into(),
                files: 0,
                size_bytes: 0,
                diff: Diff::default(),
            });
        }
        app.jobs.truncate(count);
        app
    }

    #[test]
    fn job_list_pages_past_three_with_clicks() {
        let mut app = app_with_jobs(7);
        let l = layout(1180.0, 760.0, app.jobs.len(), app.job_scroll);
        assert_eq!(l.job_rows.len(), JOBS_PER_PAGE);
        // Next button: second page, selection follows.
        click(
            &mut app,
            l.next_jobs_btn.center().x,
            l.next_jobs_btn.center().y,
            1180.0,
            760.0,
        );
        assert_eq!((app.selected, app.job_scroll), (3, 3));
        // Next again: last partial page, viewport clamps so the
        // final three jobs show.
        let l = layout(1180.0, 760.0, app.jobs.len(), app.job_scroll);
        click(
            &mut app,
            l.next_jobs_btn.center().x,
            l.next_jobs_btn.center().y,
            1180.0,
            760.0,
        );
        assert_eq!((app.selected, app.job_scroll), (6, 4));
        // Clicking the first visible row selects its global index.
        let l = layout(1180.0, 760.0, app.jobs.len(), app.job_scroll);
        click(
            &mut app,
            l.job_rows[0].center().x,
            l.job_rows[0].center().y,
            1180.0,
            760.0,
        );
        assert_eq!(app.selected, 4);
        // Previous pages back; at the top it is a no-op.
        click(
            &mut app,
            l.prev_jobs_btn.center().x,
            l.prev_jobs_btn.center().y,
            1180.0,
            760.0,
        );
        assert_eq!((app.selected, app.job_scroll), (1, 0));
        click(
            &mut app,
            l.prev_jobs_btn.center().x,
            l.prev_jobs_btn.center().y,
            1180.0,
            760.0,
        );
        assert_eq!((app.selected, app.job_scroll), (0, 0));
    }

    #[test]
    fn job_list_keyboard_and_wheel_beyond_three() {
        let mut app = app_with_jobs(7);
        // Down past the visible rows scrolls the viewport along.
        for _ in 0..4 {
            app.move_selection(1);
        }
        assert_eq!((app.selected, app.job_scroll), (4, 2));
        app.move_selection(100);
        assert_eq!((app.selected, app.job_scroll), (6, 4));
        app.move_selection(-100);
        assert_eq!((app.selected, app.job_scroll), (0, 0));
        // Page keys align to whole pages.
        app.page_selection(1);
        assert_eq!((app.selected, app.job_scroll), (3, 3));
        app.page_selection(-1);
        assert_eq!((app.selected, app.job_scroll), (0, 0));
        // Home/End.
        app.select_job(app.jobs.len() - 1);
        assert_eq!((app.selected, app.job_scroll), (6, 4));
        app.select_job(0);
        assert_eq!((app.selected, app.job_scroll), (0, 0));
        // Wheel scrolls the viewport only, clamped at both ends.
        for _ in 0..10 {
            app.scroll_jobs(1.0);
        }
        assert_eq!((app.selected, app.job_scroll), (0, 4));
        for _ in 0..10 {
            app.scroll_jobs(-1.0);
        }
        assert_eq!(app.job_scroll, 0);
        // Three or fewer jobs: nothing to page.
        let mut small = app_with_jobs(3);
        small.page_selection(1);
        small.scroll_jobs(1.0);
        assert_eq!((small.selected, small.job_scroll), (2, 0));
    }

    #[test]
    fn job_list_paging_draws_non_blank_in_all_themes() {
        for kind in [ThemeKind::Light, ThemeKind::Dark, ThemeKind::Glass] {
            let mut app = app_with_jobs(7);
            app.pal = palette(kind);
            app.selected = 4;
            app.job_scroll = 3;
            let text = Text::load();
            let mut fb = Framebuffer::new(1180, 760);
            draw(&app, &text, &mut fb, 1180.0, 760.0, 1.0);
            let mut distinct: Vec<u32> = fb.pixels().to_vec();
            distinct.sort_unstable();
            distinct.dedup();
            assert!(distinct.len() > 20, "{kind:?} frame looks blank");
        }
    }
}
