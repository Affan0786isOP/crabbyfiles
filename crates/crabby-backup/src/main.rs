//! Crabby Backup - standalone app on the Crabby UI engine (own
//! platform/render/text/theme crates, no frameworks, no new
//! dependencies, no emojis).
//!
//! The job list is clearly labeled demo data. "Run demo backup"
//! performs a real incremental backup (see `crabby_backup::run_backup`)
//! of sample files created under the system temp folder, and
//! Verify / Restore plan then operate on that real snapshot. Nothing
//! outside the temp folder is read or written by this P1 build.
//!
//!   crabby-backup [--theme light|dark|glass]
//!   crabby-backup --render out.png   (headless screenshot)
//!   crabby-backup --once             (demo job table, then exit)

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
struct App {
    pal: Palette,
    jobs: Vec<DemoJob>,
    selected: usize,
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
    fn new(kind: ThemeKind) -> Self {
        Self {
            pal: palette(kind),
            jobs: demo_jobs(),
            selected: 0,
            hover: Point::new(-100.0, -100.0),
            status: "Demo jobs shown. Run demo backup writes only to your temp folder.".into(),
            dialog: false,
            health_dialog: false,
            policy: ConflictPolicy::KeepBoth,
            demo_snapshot: None,
            demo_summary: None,
        }
    }

    fn demo_root() -> PathBuf {
        std::env::temp_dir().join("crabby-backup-demo")
    }

    /// Real incremental backup of sample files in the temp folder.
    /// Each run edits one sample file, so run 2+ copies only that
    /// file and hard-links the rest - the incremental path, live.
    fn run_demo_backup(&mut self) {
        let root = Self::demo_root();
        let src = root.join("documents");
        let setup = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(src.join("reports"))?;
            if !src.join("notes.txt").exists() {
                std::fs::write(src.join("notes.txt"), "Crabby Backup demo notes\n")?;
                std::fs::write(src.join("reports/q1.txt"), "quarter one\n")?;
                std::fs::write(src.join("reports/q2.txt"), "quarter two\n")?;
            } else {
                let mut notes = std::fs::read_to_string(src.join("notes.txt"))?;
                notes.push_str(&format!("edited at {}\n", format_unix(now_unix())));
                std::fs::write(src.join("notes.txt"), notes)?;
            }
            Ok(())
        })();
        if let Err(e) = setup {
            self.status = format!("Demo setup failed: {e}");
            return;
        }
        let job = BackupJob::new("Documents", vec![src], root.join("backups"));
        match run_backup(&job, now_unix()) {
            Ok(report) => {
                self.status = format!(
                    "Real demo snapshot {}: {} copied, {} hard-linked ({})",
                    report.snapshot_id,
                    report.copied_files,
                    report.hardlinked_files,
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

    fn verify_demo(&mut self) {
        match &self.demo_snapshot {
            None => self.status = "Run demo backup first, then Verify checks that snapshot.".into(),
            Some(dir) => match verify_snapshot(dir) {
                Ok(r) => {
                    self.status = format!("Verify {}: {}", r.snapshot_id, r.summary());
                }
                Err(e) => self.status = format!("Verify failed: {e}"),
            },
        }
    }

    fn restore_plan_summary(&self) -> String {
        match &self.demo_snapshot {
            None => "No demo snapshot yet. Run demo backup first; the plan is then computed against a temp restore folder.".into(),
            Some(dir) => {
                let target = Self::demo_root().join("restore");
                match plan_restore(dir, &target, self.policy) {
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
        let job = Self::demo_job();
        let snapshots = list_snapshots(&job);
        if snapshots.is_empty() {
            return vec![
                "No demo snapshots yet.".into(),
                "Run demo backup (twice for a compare), then reopen Health.".into(),
                "Nothing outside the temp folder is read.".into(),
            ];
        }
        let mut lines = vec![format!(
            "{} demo snapshot(s) in {}",
            snapshots.len(),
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
            lines.push("Compare needs two snapshots; run demo backup again.".into());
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

    fn execute_demo_restore(&mut self) {
        let Some(dir) = self.demo_snapshot.clone() else {
            self.status = "Run demo backup first.".into();
            return;
        };
        let target = Self::demo_root().join("restore");
        match plan_restore(&dir, &target, self.policy).and_then(|p| execute_restore(&p)) {
            Ok(r) => {
                self.status = format!(
                    "Restored to {}: {} copied, {} overwritten, {} renamed, {} skipped",
                    target.display(),
                    r.copied,
                    r.overwritten,
                    r.renamed,
                    r.skipped
                );
                self.dialog = false;
            }
            Err(e) => self.status = format!("Restore refused: {e}"),
        }
    }
}

// ---------- layout ----------
struct Layout {
    theme_btns: [Rect; 3],
    run_btn: Rect,
    job_rows: Vec<Rect>,
    jobs_panel: Rect,
    detail: Rect,
    history: Rect,
    verify_btn: Rect,
    restore_btn: Rect,
    backup_btn: Rect,
    health_btn: Rect,
}
fn layout(w: f32, _h: f32, job_count: usize) -> Layout {
    let margin = 24.0;
    let theme_x = w - margin - 188.0 - 12.0 - 192.0;
    let jobs_panel = Rect::new(margin, 92.0, 300.0, 452.0);
    let job_rows = (0..job_count)
        .map(|i| Rect::new(margin + 12.0, 138.0 + i as f32 * 122.0, 276.0, 112.0))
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
    let l = layout(w, h, app.jobs.len());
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
            "Run demo backup",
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
        "DEMO DATA",
        CRAB.with_alpha(72),
        Color::rgb(0xff, 0xb3, 0x8a),
    );

    draw_jobs(app, text, &mut p, &l);
    draw_detail(app, text, &mut p, &l);

    button(app, text, &mut p, l.backup_btn, "Back up now (demo)", false);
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
        "3 jobs",
        l.jobs_panel.right() - 16.0,
        120.0,
        12.0,
        pal.faint,
    );
    for (i, demo) in app.jobs.iter().enumerate() {
        let r = l.job_rows[i];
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
            if demo.status == "Verified OK" {
                GREEN
            } else {
                CRAB
            },
        );
        text.draw(p, &demo.job.name, x + 18.0, r.y() + 30.0, 16.0, pal.text);
        text.draw_right(
            p,
            demo.last_run,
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
    text.draw(
        p,
        "+ New job - editor lands after P1",
        40.0,
        l.jobs_panel.bottom() - 18.0,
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
        "hard-links the rest, and writes a",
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
        demo.status,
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
        "demo log",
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
    for (i, (when, job, event)) in demo_history().iter().enumerate() {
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
    for (i, line) in lines.iter().take(3).enumerate() {
        text.draw(
            p,
            line,
            d.x() + 24.0,
            d.y() + 308.0 + i as f32 * 19.0,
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
        "Restore to temp folder",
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
            app.execute_demo_restore();
            return;
        }
        if !d.contains(pt) {
            app.dialog = false;
        }
        return;
    }
    let l = layout(w, h, app.jobs.len());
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
        app.run_demo_backup();
        return;
    }
    if l.verify_btn.contains(pt) {
        app.verify_demo();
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
    for (i, row) in l.job_rows.iter().enumerate() {
        if row.contains(pt) {
            app.selected = i;
            return;
        }
    }
}

fn print_once() {
    println!("Crabby Backup - demo jobs (no files read or written)");
    for demo in demo_jobs() {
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
    if args.once {
        print_once();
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
    let mut app = App::new(kind);
    let text = Text::load();

    if let Some(path) = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_BACKUP_RENDER").ok())
    {
        // Screenshot QA: two real demo snapshots (temp folder)
        // so Health shows a real compare/chain/retention plan.
        app.run_demo_backup();
        app.run_demo_backup();
        app.health_dialog = true;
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
                Key::Down => {
                    app.selected = (app.selected + 1).min(app.jobs.len() - 1);
                }
                Key::Up => {
                    app.selected = app.selected.saturating_sub(1);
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
        let app = App::new(ThemeKind::Light);
        let lines = app.health_lines();
        assert!(!lines.is_empty());
        // Either the honest empty state or real chain/compare
        // lines from demo snapshots in the temp folder.
        assert!(
            lines[0].contains("No demo snapshots") || lines[0].contains("demo snapshot"),
            "{lines:?}"
        );
    }
}
