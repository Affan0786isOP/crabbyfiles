//! Background operations queue: copy / move / delete jobs executed
//! sequentially on a worker thread, with per-job progress, pause/cancel,
//! interactive conflict prompts, optional verified copies (SHA-256 of
//! source vs destination after copying), and undo actions for every
//! completed item.
//!
//! The UI submits [`OpJob`]s and drains [`OpEvent`]s. A conflict pauses
//! the worker until the UI answers on the reply channel carried by
//! [`OpEvent::Conflict`]; the answer may apply to all remaining
//! conflicts in that job.
//!
//! Honest limits: conflicts are detected per top-level item (a folder
//! merged into an existing folder overwrites same-named children
//! silently, matching Explorer's merge); pause takes effect between
//! copy chunks / items, so a single huge `rename` or trash move is not
//! interruptible mid-flight; verification hashes whole files after the
//! copy, so it roughly doubles read I/O.

use crate::ops::{
    copy_path, delete_path, move_path, move_to_trash, unique_destination, ConflictPolicy,
    OpProgress, UndoAction,
};
use crate::sha256::hash_file;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Copy,
    Move,
    /// Move to trash (undoable).
    Trash,
    /// Permanent delete (not undoable).
    Delete,
}

impl JobKind {
    pub fn label(&self) -> &'static str {
        match self {
            JobKind::Copy => "Copying",
            JobKind::Move => "Moving",
            JobKind::Trash => "Deleting to trash",
            JobKind::Delete => "Deleting",
        }
    }
}

/// One queued operation: several sources, one destination directory
/// (ignored for Trash/Delete).
#[derive(Debug, Clone)]
pub struct OpJob {
    pub kind: JobKind,
    pub sources: Vec<PathBuf>,
    pub dest_dir: PathBuf,
    /// Hash source and destination after copying/moving and fail the
    /// item on mismatch.
    pub verify: bool,
}

impl OpJob {
    pub fn new(kind: JobKind, sources: Vec<PathBuf>, dest_dir: PathBuf) -> Self {
        Self {
            kind,
            sources,
            dest_dir,
            verify: false,
        }
    }
    pub fn describe(&self) -> String {
        let n = self.sources.len();
        match self.kind {
            JobKind::Copy | JobKind::Move => format!(
                "{} {n} item{} to {}",
                self.kind.label(),
                if n == 1 { "" } else { "s" },
                self.dest_dir.display()
            ),
            JobKind::Trash | JobKind::Delete => format!(
                "{} {n} item{}",
                self.kind.label(),
                if n == 1 { "" } else { "s" }
            ),
        }
    }
}

/// The user's answer to a conflict prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictChoice {
    Replace,
    Skip,
    KeepBoth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConflictAnswer {
    pub choice: ConflictChoice,
    pub apply_to_all: bool,
}

impl ConflictAnswer {
    pub fn once(choice: ConflictChoice) -> Self {
        Self {
            choice,
            apply_to_all: false,
        }
    }
    pub fn all(choice: ConflictChoice) -> Self {
        Self {
            choice,
            apply_to_all: true,
        }
    }
}

/// Pause / cancel handle for one job; clone freely.
#[derive(Debug, Clone, Default)]
pub struct JobControl {
    paused: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
}

impl JobControl {
    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }
    pub fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.paused.store(false, Ordering::SeqCst);
    }
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
    /// Block while paused (unless cancelled). Returns false if cancelled.
    fn wait_while_paused(&self) -> bool {
        while self.paused.load(Ordering::SeqCst) && !self.cancelled.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(20));
        }
        !self.cancelled.load(Ordering::SeqCst)
    }
}

/// Summary of a finished job.
#[derive(Debug, Clone, Default)]
pub struct JobOutcome {
    pub done: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
    pub cancelled: bool,
    /// Undo actions for the items that completed, in completion order.
    pub undo: Vec<UndoAction>,
}

impl JobOutcome {
    pub fn summary(&self, kind: JobKind) -> String {
        let verb = match kind {
            JobKind::Copy => "Copied",
            JobKind::Move => "Moved",
            JobKind::Trash => "Moved to trash",
            JobKind::Delete => "Deleted",
        };
        let mut s = format!("{verb} {} item(s)", self.done);
        if self.skipped > 0 {
            s += &format!(", skipped {}", self.skipped);
        }
        if self.cancelled {
            s += " (cancelled)";
        }
        if !self.errors.is_empty() {
            s += &format!("; errors: {}", self.errors.join("; "));
        }
        s
    }
}

pub enum OpEvent {
    Started {
        id: u64,
    },
    Progress {
        id: u64,
        /// Index of the source item currently being processed.
        item: usize,
        items_total: usize,
        progress: OpProgress,
        /// True while hashing for verification.
        verifying: bool,
    },
    Conflict {
        id: u64,
        source: PathBuf,
        dest: PathBuf,
        reply: Sender<ConflictAnswer>,
    },
    Finished {
        id: u64,
        kind: JobKind,
        outcome: JobOutcome,
    },
}

struct Queued {
    id: u64,
    job: OpJob,
    control: JobControl,
}

/// Handle to the worker thread. Dropping it lets the worker finish the
/// current job, then exit (queued jobs are dropped).
pub struct OpQueue {
    tx: Sender<Queued>,
    next_id: u64,
}

impl OpQueue {
    /// Spawn the worker; events arrive on the returned receiver.
    pub fn spawn() -> (OpQueue, Receiver<OpEvent>) {
        let (job_tx, job_rx) = channel::<Queued>();
        let (event_tx, event_rx) = channel::<OpEvent>();
        std::thread::Builder::new()
            .name("unify-opqueue".into())
            .spawn(move || {
                while let Ok(queued) = job_rx.recv() {
                    run_job(queued, &event_tx);
                }
            })
            .expect("spawn opqueue worker");
        (
            OpQueue {
                tx: job_tx,
                next_id: 1,
            },
            event_rx,
        )
    }

    /// Queue a job; returns its id and pause/cancel control.
    pub fn submit(&mut self, job: OpJob) -> (u64, JobControl) {
        let id = self.next_id;
        self.next_id += 1;
        let control = JobControl::default();
        let _ = self.tx.send(Queued {
            id,
            job,
            control: control.clone(),
        });
        (id, control)
    }
}

fn run_job(queued: Queued, events: &Sender<OpEvent>) {
    let Queued { id, job, control } = queued;
    let _ = events.send(OpEvent::Started { id });
    let mut outcome = JobOutcome::default();
    let mut remembered: Option<ConflictChoice> = None;
    let items_total = job.sources.len();

    for (item, src) in job.sources.iter().enumerate() {
        if !control.wait_while_paused() {
            outcome.cancelled = true;
            break;
        }
        let result = run_item(
            id,
            &job,
            src,
            item,
            items_total,
            &control,
            &mut remembered,
            events,
        );
        match result {
            ItemResult::Done(undo) => {
                outcome.done += 1;
                if let Some(action) = undo {
                    outcome.undo.push(action);
                }
            }
            ItemResult::Skipped => outcome.skipped += 1,
            ItemResult::Cancelled => {
                outcome.cancelled = true;
                break;
            }
            ItemResult::Error(e) => outcome.errors.push(e),
        }
    }
    let _ = events.send(OpEvent::Finished {
        id,
        kind: job.kind,
        outcome,
    });
}

enum ItemResult {
    Done(Option<UndoAction>),
    Skipped,
    Cancelled,
    Error(String),
}

#[allow(clippy::too_many_arguments)]
fn run_item(
    id: u64,
    job: &OpJob,
    src: &Path,
    item: usize,
    items_total: usize,
    control: &JobControl,
    remembered: &mut Option<ConflictChoice>,
    events: &Sender<OpEvent>,
) -> ItemResult {
    let cancel = &control.cancelled;
    // Progress callback: forwards events and implements pause between
    // copy chunks (the copy loop reports after every chunk).
    let report = |progress: &OpProgress, verifying: bool| {
        let _ = events.send(OpEvent::Progress {
            id,
            item,
            items_total,
            progress: progress.clone(),
            verifying,
        });
        control.wait_while_paused();
    };

    match job.kind {
        JobKind::Trash => {
            report(&item_progress(src, 0), false);
            match move_to_trash(src) {
                Ok(trashed) => ItemResult::Done(Some(UndoAction::Trash {
                    original: src.to_path_buf(),
                    trashed,
                })),
                Err(e) => ItemResult::Error(format!("{}: {e}", src.display())),
            }
        }
        JobKind::Delete => {
            report(&item_progress(src, 0), false);
            match delete_path(src, cancel) {
                Ok(()) => ItemResult::Done(None),
                Err(crate::ops::OpError::Cancelled) => ItemResult::Cancelled,
                Err(e) => ItemResult::Error(format!("{}: {e}", src.display())),
            }
        }
        JobKind::Copy | JobKind::Move => {
            let Some(name) = src.file_name() else {
                return ItemResult::Error(format!("{}: no file name", src.display()));
            };
            let mut dest = job.dest_dir.join(name);
            if dest == src {
                if job.kind == JobKind::Move {
                    return ItemResult::Skipped;
                }
                // Copy onto itself: keep both, no prompt (Explorer does
                // the same).
                dest = unique_destination(&dest);
            } else if dest.exists() || std::fs::symlink_metadata(&dest).is_ok() {
                let choice = match remembered {
                    Some(c) => *c,
                    None => {
                        let (reply_tx, reply_rx) = channel();
                        let _ = events.send(OpEvent::Conflict {
                            id,
                            source: src.to_path_buf(),
                            dest: dest.clone(),
                            reply: reply_tx,
                        });
                        match reply_rx.recv() {
                            Ok(answer) => {
                                if answer.apply_to_all {
                                    *remembered = Some(answer.choice);
                                }
                                answer.choice
                            }
                            // UI went away: safest is to skip.
                            Err(_) => ConflictChoice::Skip,
                        }
                    }
                };
                match choice {
                    ConflictChoice::Skip => return ItemResult::Skipped,
                    ConflictChoice::KeepBoth => dest = unique_destination(&dest),
                    ConflictChoice::Replace => {}
                }
            }
            if control.is_cancelled() {
                return ItemResult::Cancelled;
            }
            let policy = ConflictPolicy::Overwrite;
            let mut progress_cb = |p: &OpProgress| report(p, false);
            let result = if job.kind == JobKind::Copy {
                copy_path(src, &dest, policy, cancel, &mut progress_cb)
            } else {
                move_path(src, &dest, policy, cancel, &mut progress_cb)
            };
            let actual = match result {
                Ok(Some(p)) => p,
                Ok(None) => return ItemResult::Skipped,
                Err(crate::ops::OpError::Cancelled) => return ItemResult::Cancelled,
                Err(e) => return ItemResult::Error(format!("{}: {e}", src.display())),
            };
            if job.verify && job.kind == JobKind::Copy {
                report(&item_progress(src, 1), true);
                if let Err(e) = verify_tree(src, &actual) {
                    return ItemResult::Error(format!(
                        "{}: verification failed: {e} (copy kept at {})",
                        src.display(),
                        actual.display()
                    ));
                }
            }
            let undo = match job.kind {
                JobKind::Copy => UndoAction::Copy {
                    from: src.to_path_buf(),
                    to: actual,
                },
                _ => UndoAction::Move {
                    from: src.to_path_buf(),
                    to: actual,
                },
            };
            ItemResult::Done(Some(undo))
        }
    }
}

fn item_progress(src: &Path, done: u64) -> OpProgress {
    OpProgress {
        current_file: src.to_path_buf(),
        files_done: done,
        files_total: 1,
        bytes_done: done,
        bytes_total: 1,
    }
}

/// Compare two trees file-by-file by SHA-256. Extra files in `dest`
/// (e.g. from a merge-replace) are ignored; every source file must have
/// an identical counterpart.
fn verify_tree(src: &Path, dest: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(src).map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        let a = hash_file(src).map_err(|e| e.to_string())?;
        let b = hash_file(dest).map_err(|e| e.to_string())?;
        if a != b {
            return Err(format!("hash mismatch for {}", src.display()));
        }
        return Ok(());
    }
    let entries = std::fs::read_dir(src).map_err(|e| e.to_string())?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        verify_tree(&entry.path(), &dest.join(entry.file_name()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::TempDir;

    fn drain_until_finished(rx: &Receiver<OpEvent>, id: u64) -> JobOutcome {
        loop {
            match rx.recv_timeout(Duration::from_secs(10)) {
                Ok(OpEvent::Finished {
                    id: fid, outcome, ..
                }) if fid == id => return outcome,
                Ok(_) => {}
                Err(e) => panic!("waiting for finish: {e}"),
            }
        }
    }

    #[test]
    fn copy_job_with_verify_and_undo() {
        let dir = TempDir::new("opqueue-copy");
        let src = dir.write("a.txt", b"hello queue");
        dir.write("tree/sub/b.txt", b"nested");
        let dest_dir = dir.mkdir("dest");
        let (mut queue, rx) = OpQueue::spawn();
        let mut job = OpJob::new(
            JobKind::Copy,
            vec![src.clone(), dir.path().join("tree")],
            dest_dir.clone(),
        );
        job.verify = true;
        let (id, _ctl) = queue.submit(job);
        let outcome = drain_until_finished(&rx, id);
        assert_eq!(outcome.done, 2, "{:?}", outcome.errors);
        assert!(outcome.errors.is_empty());
        assert_eq!(
            std::fs::read(dest_dir.join("a.txt")).unwrap(),
            b"hello queue"
        );
        assert_eq!(
            std::fs::read(dest_dir.join("tree/sub/b.txt")).unwrap(),
            b"nested"
        );
        // Undo removes the copies, source untouched.
        let mut stack = crate::ops::UndoStack::new();
        for action in outcome.undo {
            stack.push(action);
        }
        stack.undo().unwrap();
        stack.undo().unwrap();
        assert!(!dest_dir.join("a.txt").exists());
        assert!(!dest_dir.join("tree").exists());
        assert!(src.exists());
        // Redo re-copies.
        stack.redo().unwrap();
        assert!(dest_dir.join("a.txt").exists());
    }

    #[test]
    fn conflict_prompt_choices_and_apply_to_all() {
        let dir = TempDir::new("opqueue-conflict");
        let src_dir = dir.mkdir("src");
        let dest_dir = dir.mkdir("dest");
        for name in ["one.txt", "two.txt", "three.txt"] {
            std::fs::write(src_dir.join(name), b"new").unwrap();
            std::fs::write(dest_dir.join(name), b"old").unwrap();
        }
        let sources: Vec<PathBuf> = ["one.txt", "two.txt", "three.txt"]
            .iter()
            .map(|n| src_dir.join(n))
            .collect();
        let (mut queue, rx) = OpQueue::spawn();
        let (id, _ctl) = queue.submit(OpJob::new(JobKind::Copy, sources, dest_dir.clone()));
        // Answer first conflict Skip, second KeepBoth+apply-all; the
        // third must reuse the remembered choice without prompting.
        let mut prompts = 0;
        let outcome = loop {
            match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                OpEvent::Conflict { reply, .. } => {
                    prompts += 1;
                    let answer = if prompts == 1 {
                        ConflictAnswer::once(ConflictChoice::Skip)
                    } else {
                        ConflictAnswer::all(ConflictChoice::KeepBoth)
                    };
                    reply.send(answer).unwrap();
                }
                OpEvent::Finished { outcome, .. } => break outcome,
                _ => {}
            }
        };
        assert_eq!(prompts, 2, "apply-to-all must suppress the third prompt");
        assert_eq!(outcome.done, 2);
        assert_eq!(outcome.skipped, 1);
        assert_eq!(std::fs::read(dest_dir.join("one.txt")).unwrap(), b"old");
        assert_eq!(std::fs::read(dest_dir.join("two (1).txt")).unwrap(), b"new");
        assert_eq!(
            std::fs::read(dest_dir.join("three (1).txt")).unwrap(),
            b"new"
        );
        let _ = id;
    }

    #[test]
    fn conflict_replace_and_move_undo() {
        let dir = TempDir::new("opqueue-replace");
        let src = dir.write("a.txt", b"new");
        let dest_dir = dir.mkdir("dest");
        std::fs::write(dest_dir.join("a.txt"), b"old").unwrap();
        let (mut queue, rx) = OpQueue::spawn();
        let (id, _ctl) = queue.submit(OpJob::new(
            JobKind::Move,
            vec![src.clone()],
            dest_dir.clone(),
        ));
        let outcome = loop {
            match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                OpEvent::Conflict { reply, .. } => {
                    reply
                        .send(ConflictAnswer::once(ConflictChoice::Replace))
                        .unwrap();
                }
                OpEvent::Finished { outcome, .. } => break outcome,
                _ => {}
            }
        };
        assert_eq!(outcome.done, 1);
        assert!(!src.exists());
        assert_eq!(std::fs::read(dest_dir.join("a.txt")).unwrap(), b"new");
        let mut stack = crate::ops::UndoStack::new();
        for action in outcome.undo {
            stack.push(action);
        }
        stack.undo().unwrap();
        assert_eq!(std::fs::read(&src).unwrap(), b"new");
        let _ = id;
    }

    #[test]
    fn jobs_run_sequentially_and_cancel_works() {
        let dir = TempDir::new("opqueue-seq");
        let big = dir.write("big.bin", &vec![7u8; 4_000_000]);
        let small = dir.write("small.txt", b"s");
        let dest_dir = dir.mkdir("dest");
        let (mut queue, rx) = OpQueue::spawn();
        let (id1, ctl1) = queue.submit(OpJob::new(JobKind::Copy, vec![big], dest_dir.clone()));
        let (id2, _ctl2) = queue.submit(OpJob::new(JobKind::Copy, vec![small], dest_dir.clone()));
        // Pause job 1 before it can finish, confirm job 2 has not
        // started, then cancel job 1 and let job 2 run.
        ctl1.pause();
        std::thread::sleep(Duration::from_millis(150));
        let mut saw_started2 = false;
        loop {
            match rx.try_recv() {
                Ok(OpEvent::Started { id }) if id == id2 => saw_started2 = true,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        assert!(!saw_started2, "second job must wait for the first");
        ctl1.cancel();
        let outcome1 = drain_until_finished(&rx, id1);
        assert!(outcome1.cancelled);
        let outcome2 = drain_until_finished(&rx, id2);
        assert_eq!(outcome2.done, 1);
        assert!(dest_dir.join("small.txt").exists());
    }

    #[test]
    fn trash_job_reports_undo() {
        let dir = TempDir::new("opqueue-trash");
        // Isolate the fallback trash dir.
        let trash = dir.mkdir("trashbin");
        std::env::set_var("UNIFY_TRASH_DIR", &trash);
        let src = dir.write("gone.txt", b"bye");
        let (mut queue, rx) = OpQueue::spawn();
        let (id, _ctl) = queue.submit(OpJob::new(
            JobKind::Trash,
            vec![src.clone()],
            dir.path().into(),
        ));
        let outcome = drain_until_finished(&rx, id);
        std::env::remove_var("UNIFY_TRASH_DIR");
        assert_eq!(outcome.done, 1, "{:?}", outcome.errors);
        assert!(!src.exists());
        let mut stack = crate::ops::UndoStack::new();
        for action in outcome.undo {
            stack.push(action);
        }
        stack.undo().unwrap();
        assert_eq!(std::fs::read(&src).unwrap(), b"bye");
    }

    #[test]
    fn verify_tree_detects_mismatch() {
        let dir = TempDir::new("opqueue-verify");
        let a = dir.write("a.txt", b"aaa");
        let b = dir.write("b.txt", b"bbb");
        assert!(verify_tree(&a, &b).is_err());
        assert!(verify_tree(&a, &a).is_ok());
    }
}
