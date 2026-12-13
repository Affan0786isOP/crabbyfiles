//! Operations queue UI: progress dialog (per-job + overall bars,
//! pause/resume/cancel) and the conflict prompt (replace / skip /
//! keep both, with apply-to-all), backed by `unify_core::opqueue`.
//! Paste, delete-to-trash, and drag-and-drop all submit jobs here;
//! finished jobs push their undo actions onto the app undo stack.

use crate::{App, TextRenderer};
use foundation::{Color, Point, Rect};
use platform::Key;
use render::Painter;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use unify_core::opqueue::{
    ConflictAnswer, ConflictChoice, JobControl, JobKind, OpEvent, OpJob, OpQueue,
};
use unify_core::ops::OpProgress;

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
    let bh = (120.0 + rows as f32 * 76.0 + if conflict { 190.0 } else { 0.0 })
        .min(h - 32.0)
        .max(200.0);
    Rect::new((w - bw) / 2.0, (h - bh) / 2.0, bw, bh)
}

/// Button rects inside the conflict block (relative to dialog rect).
fn conflict_rects(r: Rect) -> (Rect, Rect, Rect, Rect) {
    let y = r.bottom() - 118.0;
    let bw = (r.width() - 48.0 - 24.0) / 3.0;
    (
        Rect::new(r.left() + 24.0, y, bw, 42.0), // replace
        Rect::new(r.left() + 24.0 + bw + 12.0, y, bw, 42.0), // skip
        Rect::new(r.left() + 24.0 + 2.0 * (bw + 12.0), y, bw, 42.0), // keep both
        Rect::new(r.left() + 24.0, y + 54.0, 260.0, 30.0), // apply-all
    )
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
        let desc = job.describe();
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
        self.tab().status = "Working in background…".into();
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
                    let summary = outcome.summary(kind);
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
        let close = Rect::new(r.right() - 124.0, r.bottom() - 56.0, 100.0, 40.0);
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
            14.0,
            Point::new(0.0, 8.0),
            28.0,
            Color::from_argb_u32(0x5500_0000),
        );
        p.rounded_rect(r, 14.0, t.surface);
        p.border(r, 14.0, 1.0, t.border);
        text.draw(
            p.framebuffer(),
            "File operations",
            r.left() + 24.0,
            r.top() + 38.0,
            16.0,
            t.text,
        );
        // Overall progress across all listed jobs.
        let overall = if self.ops.jobs.is_empty() {
            0.0
        } else {
            self.ops.jobs.iter().map(|j| j.fraction()).sum::<f64>() / self.ops.jobs.len() as f64
        };
        let bar = Rect::new(r.left() + 24.0, r.top() + 50.0, r.width() - 48.0, 8.0);
        draw_bar(p, bar, overall as f32, t.accent, t.surface_hover);
        let pct = format!("{}%", (overall * 100.0).round() as i64);
        text.draw(
            p.framebuffer(),
            &pct,
            r.right() - 24.0 - text.width(&pct, 12.0),
            r.top() + 38.0,
            12.0,
            t.text_muted,
        );

        for (i, job) in self.ops.jobs.iter().enumerate() {
            let y = r.top() + 76.0 + i as f32 * 76.0;
            text.draw(
                p.framebuffer(),
                &text.fit(&job.desc, 13.5, r.width() - 220.0),
                r.left() + 24.0,
                y + 16.0,
                13.5,
                t.text,
            );
            let detail = if let Some(done) = &job.finished {
                done.clone()
            } else if job.control.is_paused() {
                "Paused".to_string()
            } else if let Some(progress) = &job.progress {
                let name = progress
                    .current_file
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                format!(
                    "{} item {}/{} · {} of {}{}",
                    if job.verifying {
                        "Verifying"
                    } else {
                        "Working on"
                    },
                    job.item + 1,
                    job.items_total,
                    unify_core::format_size(progress.bytes_done),
                    unify_core::format_size(progress.bytes_total),
                    if name.is_empty() {
                        String::new()
                    } else {
                        format!(" · {name}")
                    }
                )
            } else {
                "Queued…".to_string()
            };
            text.draw(
                p.framebuffer(),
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
                    if job.control.is_paused() {
                        "Resume"
                    } else {
                        "Pause"
                    },
                    job.control.is_paused(),
                );
                self.draw_segment(p, text, cancel, "Cancel", false);
            }
        }

        if let Some(conflict) = &self.ops.conflict {
            let name = conflict
                .dest
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let y = r.bottom() - 182.0;
            text.draw(
                p.framebuffer(),
                &text.fit(
                    &format!("“{name}” already exists in the destination."),
                    14.0,
                    r.width() - 48.0,
                ),
                r.left() + 24.0,
                y + 18.0,
                14.0,
                t.text,
            );
            text.draw(
                p.framebuffer(),
                &text.fit(
                    &format!(
                        "From {}  →  {}",
                        conflict.source.display(),
                        conflict.dest.display()
                    ),
                    12.0,
                    r.width() - 48.0,
                ),
                r.left() + 24.0,
                y + 40.0,
                12.0,
                t.text_muted,
            );
            let (replace, skip, keep, apply) = conflict_rects(r);
            self.draw_segment(p, text, replace, "Replace (R)", false);
            self.draw_segment(p, text, skip, "Skip (S)", false);
            self.draw_segment(p, text, keep, "Keep both (K)", true);
            // Apply-to-all checkbox.
            let box_r = Rect::new(apply.left(), apply.top() + 4.0, 20.0, 20.0);
            p.rounded_rect(
                box_r,
                5.0,
                if conflict.apply_all {
                    t.accent
                } else {
                    t.surface_hover
                },
            );
            p.border(box_r, 5.0, 1.0, t.border);
            if conflict.apply_all {
                text.draw(
                    p.framebuffer(),
                    "✓",
                    box_r.left() + 4.0,
                    box_r.bottom() - 5.0,
                    13.0,
                    Color::WHITE,
                );
            }
            text.draw(
                p.framebuffer(),
                "Apply to all conflicts (A)",
                apply.left() + 30.0,
                apply.top() + 20.0,
                12.5,
                t.text,
            );
        } else {
            let close = Rect::new(r.right() - 124.0, r.bottom() - 56.0, 100.0, 40.0);
            self.draw_segment(
                p,
                text,
                close,
                if self.ops.any_active() {
                    "Hide"
                } else {
                    "Close"
                },
                false,
            );
            text.draw(
                p.framebuffer(),
                "Jobs run in the background; Esc hides this dialog.",
                r.left() + 24.0,
                r.bottom() - 30.0,
                12.0,
                t.text_muted,
            );
        }
    }
}

fn job_button_rects(r: Rect, i: usize) -> (Rect, Rect) {
    let y = r.top() + 76.0 + i as f32 * 76.0;
    (
        Rect::new(r.right() - 196.0, y, 84.0, 34.0),
        Rect::new(r.right() - 104.0, y, 80.0, 34.0),
    )
}

fn draw_bar(p: &mut Painter, bar: Rect, fraction: f32, fill: Color, track: Color) {
    p.rounded_rect(bar, 4.0, track);
    let w = (bar.width() * fraction.clamp(0.0, 1.0)).max(0.0);
    if w > 0.0 {
        p.rounded_rect(Rect::new(bar.left(), bar.top(), w, bar.height()), 4.0, fill);
    }
}
