//! Operations queue UI: progress dialog (per-job + overall bars,
//! pause/resume/cancel) and the conflict prompt (replace / skip /
//! keep both, with apply-to-all), backed by `crabby_core::opqueue`.
//! Paste, delete-to-trash, and drag-and-drop all submit jobs here;
//! finished jobs push their undo actions onto the app undo stack.

use crate::{App, TextRenderer};
use crabby_core::opqueue::{
    ConflictAnswer, ConflictChoice, JobControl, JobKind, OpEvent, OpJob, OpQueue,
};
use crabby_core::ops::OpProgress;
use foundation::{Color, Point, Rect};
use platform::Key;
use render::Painter;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};

pub(crate) struct JobView {
    id: u64,
    desc: String,
    control: JobControl,
    item: usize,
    items_total: usize,
    progress: Option<OpProgress>,
    verifying: bool,
    finished: Option<String>,
}

impl JobView {
    fn fraction(&self) -> f64 {
        if self.finished.is_some() {
            return 1.0;
        }
        let item_frac = self.progress.as_ref().map(|p| p.fraction()).unwrap_or(0.0);
        if self.items_total == 0 {
            return item_frac;
        }
        ((self.item as f64 + item_frac) / self.items_total as f64).clamp(0.0, 1.0)
    }
    fn active(&self) -> bool {
        self.finished.is_none()
    }
}

pub(crate) struct ConflictView {
    source: PathBuf,
    dest: PathBuf,
    reply: Sender<ConflictAnswer>,
    apply_all: bool,
}

pub(crate) struct OpsUi {
    queue: OpQueue,
    rx: Receiver<OpEvent>,
    jobs: Vec<JobView>,
    conflict: Option<ConflictView>,
    /// Dialog dismissed by the user; jobs keep running, reopened by the
    /// next submit or conflict.
    hidden: bool,
}

impl OpsUi {
    pub(crate) fn new() -> Self {
        let (queue, rx) = OpQueue::spawn();
        Self {
            queue,
            rx,
            jobs: Vec::new(),
            conflict: None,
            hidden: false,
        }
    }
    pub(crate) fn visible(&self) -> bool {
        !self.hidden && (!self.jobs.is_empty() || self.conflict.is_some())
    }
    fn any_active(&self) -> bool {
        self.jobs.iter().any(|j| j.active())
    }
}

fn dialog_rect(w: f32, h: f32, rows: usize, conflict: bool) -> Rect {
    let bw = 620.0f32.min(w - 32.0).max(320.0);
    // Sized to content: header + job rows + conflict block (or the
    // Hide/Close footer), 24px bottom padding. The old formula left
    // a ~70px void above the conflict prompt.
    let bh = (152.0 + rows as f32 * 76.0 + if conflict { 84.0 } else { 0.0 })
        .min(h - 32.0)
        .max(200.0);
    Rect::new((w - bw) / 2.0, (h - bh) / 2.0, bw, bh)
}

/// Button rects inside the conflict block (relative to dialog rect).
fn conflict_rects(r: Rect) -> (Rect, Rect, Rect, Rect) {
    let y = r.bottom() - 100.0;
    let bw = (r.width() - 48.0 - 16.0) / 3.0;
    (
        Rect::new(r.left() + 24.0, y, bw, 36.0),            // replace
        Rect::new(r.left() + 24.0 + bw + 8.0, y, bw, 36.0), // skip
        Rect::new(r.left() + 24.0 + 2.0 * (bw + 8.0), y, bw, 36.0), // keep both
        Rect::new(r.left() + 24.0, y + 48.0, 280.0, 28.0),  // apply-all
    )
}

/// Localized job description (core `describe` is English-only).
fn describe_job(job: &OpJob) -> String {
    let count = crate::i18n::fmt_int(job.sources.len() as i64);
    match job.kind {
        JobKind::Copy => crate::i18n::tf(
            "ops.desc_copy",
            &[
                ("count", &count),
                ("dest", &job.dest_dir.display().to_string()),
            ],
        ),
        JobKind::Move => crate::i18n::tf(
            "ops.desc_move",
            &[
                ("count", &count),
                ("dest", &job.dest_dir.display().to_string()),
            ],
        ),
        JobKind::Trash => crate::i18n::tf("ops.desc_trash", &[("count", &count)]),
        JobKind::Delete => crate::i18n::tf("ops.desc_delete", &[("count", &count)]),
    }
}

/// Localized finished-job summary (core `summary` is English-only;
/// individual error strings inside remain core/OS English).
fn summarize_outcome(outcome: &crabby_core::opqueue::JobOutcome, kind: JobKind) -> String {
    let key = match kind {
        JobKind::Copy => "ops.sum_copied",
        JobKind::Move => "ops.sum_moved",
        JobKind::Trash => "ops.sum_trashed",
        JobKind::Delete => "ops.sum_deleted",
    };
    let mut s = crate::i18n::tf(
        key,
        &[("count", &crate::i18n::fmt_int(outcome.done as i64))],
    );
    if outcome.skipped > 0 {
        s += &crate::i18n::tf(
            "ops.sum_skipped",
            &[("count", &crate::i18n::fmt_int(outcome.skipped as i64))],
        );
    }
    if outcome.cancelled {
        s += &crate::i18n::t("ops.sum_cancelled");
    }
    if !outcome.errors.is_empty() {
        s += &crate::i18n::tf("ops.sum_errors", &[("errors", &outcome.errors.join("; "))]);
    }
    s
}

impl App {
    /// Submit a job to the background queue and show the dialog.
    pub(crate) fn submit_op(&mut self, mut job: OpJob) {
        if job.sources.is_empty() {
            return;
        }
        if job.kind == JobKind::Copy {
            job.verify = self.settings.verify_copies;
        }
        let desc = describe_job(&job);
        let items_total = job.sources.len();
        let (id, control) = self.ops.queue.submit(job);
        self.ops.jobs.push(JobView {
            id,
            desc,
            control,
            item: 0,
            items_total,
            progress: None,
            verifying: false,
            finished: None,
        });
        self.ops.hidden = false;
        self.tab().status = crate::i18n::t("ops.working_bg");
    }

    /// Drain queue events. Returns true if the UI needs a redraw.
    pub(crate) fn poll_ops(&mut self) -> bool {
        let mut dirty = false;
        while let Ok(event) = self.ops.rx.try_recv() {
            dirty = true;
            match event {
                OpEvent::Started { .. } => {}
                OpEvent::Progress {
                    id,
                    item,
                    items_total,
                    progress,
                    verifying,
                } => {
                    if let Some(job) = self.ops.jobs.iter_mut().find(|j| j.id == id) {
                        job.item = item;
                        job.items_total = items_total;
                        job.progress = Some(progress);
                        job.verifying = verifying;
                    }
                }
                OpEvent::Conflict {
                    source,
                    dest,
                    reply,
                    ..
                } => {
                    self.ops.conflict = Some(ConflictView {
                        source,
                        dest,
                        reply,
                        apply_all: false,
                    });
                    self.ops.hidden = false;
                }
                OpEvent::Finished { id, kind, outcome } => {
                    let summary = summarize_outcome(&outcome, kind);
                    for action in outcome.undo {
                        self.undo_stack.push(action);
                    }
                    if let Some(job) = self.ops.jobs.iter_mut().find(|j| j.id == id) {
                        job.finished = Some(summary.clone());
                        job.verifying = false;
                    }
                    self.tab().status = summary;
                    self.reload();
                }
            }
        }
        // Progress bars animate even between events while paused state
        // may have changed; cheap enough at the 50ms poll cadence.
        dirty || self.ops.any_active()
    }

    fn answer_conflict(&mut self, choice: ConflictChoice) {
        if let Some(conflict) = self.ops.conflict.take() {
            let _ = conflict.reply.send(ConflictAnswer {
                choice,
                apply_to_all: conflict.apply_all,
            });
        }
    }

    pub(crate) fn ops_key(&mut self, key: Key) -> bool {
        if self.ops.conflict.is_some() {
            match key {
                Key::Char('r') | Key::Char('R') => self.answer_conflict(ConflictChoice::Replace),
                Key::Char('s') | Key::Char('S') | Key::Escape => {
                    self.answer_conflict(ConflictChoice::Skip)
                }
                Key::Char('k') | Key::Char('K') | Key::Enter => {
                    self.answer_conflict(ConflictChoice::KeepBoth)
                }
                Key::Char('a') | Key::Char('A') => {
                    if let Some(c) = &mut self.ops.conflict {
                        c.apply_all = !c.apply_all;
                    }
                }
                _ => {}
            }
            return true;
        }
        if self.ops.visible() && key == Key::Escape {
            self.ops.hidden = true;
            return true;
        }
        false
    }

    pub(crate) fn ops_click(&mut self, x: f32, y: f32, w: f32, h: f32) -> bool {
        if !self.ops.visible() {
            return false;
        }
        let r = dialog_rect(w, h, self.ops.jobs.len(), self.ops.conflict.is_some());
        let pt = Point::new(x, y);
        if self.ops.conflict.is_some() {
            let (replace, skip, keep, apply) = conflict_rects(r);
            if replace.contains(pt) {
                self.answer_conflict(ConflictChoice::Replace);
            } else if skip.contains(pt) {
                self.answer_conflict(ConflictChoice::Skip);
            } else if keep.contains(pt) {
                self.answer_conflict(ConflictChoice::KeepBoth);
            } else if apply.contains(pt) {
                if let Some(c) = &mut self.ops.conflict {
                    c.apply_all = !c.apply_all;
                }
            }
            return true;
        }
        // Per-job pause/cancel buttons.
        for (i, job) in self.ops.jobs.iter().enumerate() {
            if !job.active() {
                continue;
            }
            let (pause, cancel) = job_button_rects(r, i);
            if pause.contains(pt) {
                if job.control.is_paused() {
                    job.control.resume();
                } else {
                    job.control.pause();
                }
                return true;
            }
            if cancel.contains(pt) {
                job.control.cancel();
                return true;
            }
        }
        let close = Rect::new(r.right() - 24.0 - 110.0, r.bottom() - 60.0, 110.0, 36.0);
        if close.contains(pt) || !r.contains(pt) {
            if self.ops.any_active() {
                self.ops.hidden = true;
            } else {
                self.ops.jobs.clear();
            }
        }
        true
    }

    pub(crate) fn draw_ops(&self, p: &mut Painter, text: &TextRenderer, w: f32, h: f32) {
        if !self.ops.visible() {
            return;
        }
        let t = &self.theme;
        p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::from_argb_u32(0x6600_0000));
        let r = dialog_rect(w, h, self.ops.jobs.len(), self.ops.conflict.is_some());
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
            &crate::i18n::t("ops.title"),
            r.left() + 24.0,
            r.top() + 44.0,
            20.0,
            t.text,
        );
        // Overall progress across all listed jobs.
        let overall = if self.ops.jobs.is_empty() {
            0.0
        } else {
            self.ops.jobs.iter().map(|j| j.fraction()).sum::<f64>() / self.ops.jobs.len() as f64
        };
        let bar = Rect::new(r.left() + 24.0, r.top() + 56.0, r.width() - 48.0, 8.0);
        draw_bar(p, bar, overall as f32, t.accent, t.surface_hover);
        let pct = format!("{}%", (overall * 100.0).round() as i64);
        text.draw(
            p,
            &pct,
            r.right() - 24.0 - text.width(&pct, 12.0),
            r.top() + 44.0,
            12.0,
            t.text_muted,
        );

        for (i, job) in self.ops.jobs.iter().enumerate() {
            let y = r.top() + 84.0 + i as f32 * 76.0;
            text.draw(
                p,
                &text.fit(&job.desc, 13.5, r.width() - 220.0),
                r.left() + 24.0,
                y + 16.0,
                13.5,
                t.text,
            );
            let detail = if let Some(done) = &job.finished {
                done.clone()
            } else if job.control.is_paused() {
                crate::i18n::t("ops.paused")
            } else if let Some(progress) = &job.progress {
                let name = progress
                    .current_file
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                crate::i18n::tf(
                    "ops.item_detail",
                    &[
                        (
                            "verb",
                            &if job.verifying {
                                crate::i18n::t("ops.verifying")
                            } else {
                                crate::i18n::t("ops.working_on")
                            },
                        ),
                        ("item", &crate::i18n::fmt_int((job.item + 1) as i64)),
                        ("total", &crate::i18n::fmt_int(job.items_total as i64)),
                        ("done", &crate::i18n::fmt_size(progress.bytes_done)),
                        ("size", &crate::i18n::fmt_size(progress.bytes_total)),
                        (
                            "name",
                            &if name.is_empty() {
                                String::new()
                            } else {
                                format!(" · {name}")
                            },
                        ),
                    ],
                )
            } else {
                crate::i18n::t("ops.queued")
            };
            text.draw(
                p,
                &text.fit(&detail, 12.0, r.width() - 48.0),
                r.left() + 24.0,
                y + 38.0,
                12.0,
                t.text_muted,
            );
            let bar = Rect::new(r.left() + 24.0, y + 48.0, r.width() - 48.0, 8.0);
            draw_bar(p, bar, job.fraction() as f32, t.accent, t.surface_hover);
            if job.active() {
                let (pause, cancel) = job_button_rects(r, i);
                self.draw_segment(
                    p,
                    text,
                    pause,
                    &if job.control.is_paused() {
                        crate::i18n::t("common.resume")
                    } else {
                        crate::i18n::t("common.pause")
                    },
                    job.control.is_paused(),
                );
                self.draw_segment(p, text, cancel, &crate::i18n::t("common.cancel"), false);
            }
        }

        if let Some(conflict) = &self.ops.conflict {
            let name = conflict
                .dest
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            // Divider separating progress from the conflict prompt.
            p.fill_rect(
                Rect::new(r.left() + 24.0, r.bottom() - 156.0, r.width() - 48.0, 1.0),
                t.border,
            );
            let y = r.bottom() - 156.0;
            text.draw(
                p,
                &text.fit(
                    &crate::i18n::tf("ops.conflict_exists", &[("name", &name)]),
                    14.0,
                    r.width() - 48.0,
                ),
                r.left() + 24.0,
                y + 28.0,
                14.0,
                t.text,
            );
            text.draw(
                p,
                &text.fit(
                    &crate::i18n::tf(
                        "ops.conflict_from",
                        &[
                            ("source", &conflict.source.display().to_string()),
                            ("dest", &conflict.dest.display().to_string()),
                        ],
                    ),
                    12.0,
                    r.width() - 48.0,
                ),
                r.left() + 24.0,
                y + 48.0,
                12.0,
                t.text_muted,
            );
            let (replace, skip, keep, apply) = conflict_rects(r);
            self.draw_segment(p, text, replace, &crate::i18n::t("ops.replace"), false);
            self.draw_segment(p, text, skip, &crate::i18n::t("ops.skip"), false);
            self.draw_segment(p, text, keep, &crate::i18n::t("ops.keep_both"), true);
            // Apply-to-all checkbox.
            let box_r = Rect::new(apply.left(), apply.center().y - 10.0, 20.0, 20.0);
            p.rounded_rect(
                box_r,
                5.0,
                if conflict.apply_all {
                    t.accent
                } else {
                    t.control
                },
            );
            p.border(
                box_r,
                5.0,
                1.0,
                if conflict.apply_all {
                    t.accent
                } else {
                    t.border
                },
            );
            if conflict.apply_all {
                let c = box_r.center();
                p.line(
                    Point::new(c.x - 5.0, c.y + 0.5),
                    Point::new(c.x - 1.5, c.y + 4.0),
                    2.0,
                    t.accent_text,
                );
                p.line(
                    Point::new(c.x - 1.5, c.y + 4.0),
                    Point::new(c.x + 5.5, c.y - 4.5),
                    2.0,
                    t.accent_text,
                );
            }
            text.draw(
                p,
                &crate::i18n::t("ops.apply_all"),
                apply.left() + 30.0,
                apply.center().y + 5.0,
                13.5,
                t.text,
            );
        } else {
            let close = Rect::new(r.right() - 24.0 - 110.0, r.bottom() - 60.0, 110.0, 36.0);
            self.draw_segment(
                p,
                text,
                close,
                &if self.ops.any_active() {
                    crate::i18n::t("ops.hide")
                } else {
                    crate::i18n::t("common.close")
                },
                false,
            );
            text.draw(
                p,
                &text.fit(
                    &crate::i18n::t("ops.hint"),
                    12.0,
                    (r.width() - 48.0 - 126.0).max(40.0),
                ),
                r.left() + 24.0,
                r.bottom() - 37.0,
                12.0,
                t.text_muted,
            );
        }
    }
}

fn job_button_rects(r: Rect, i: usize) -> (Rect, Rect) {
    let y = r.top() + 84.0 + i as f32 * 76.0;
    (
        Rect::new(r.right() - 196.0, y, 84.0, 32.0),
        Rect::new(r.right() - 104.0, y, 80.0, 32.0),
    )
}

fn draw_bar(p: &mut Painter, bar: Rect, fraction: f32, fill: Color, track: Color) {
    p.rounded_rect(bar, 4.0, track);
    let w = if fraction > 0.0 {
        (bar.width() * fraction.clamp(0.0, 1.0)).max(bar.height())
    } else {
        0.0
    };
    if w > 0.0 {
        p.rounded_rect(Rect::new(bar.left(), bar.top(), w, bar.height()), 4.0, fill);
    }
}
