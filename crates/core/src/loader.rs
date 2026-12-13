//! Channel-based background directory loader.
//!
//! The UI thread sends load requests; a worker thread enumerates and
//! streams entries back in batches ([`LoadEvent::Batch`]) so the UI
//! never blocks on a huge or slow folder, then sends
//! [`LoadEvent::Done`]. Each request carries a generation number:
//! submitting a newer request (or calling [`Loader::cancel`])
//! invalidates older generations, the worker abandons a stale
//! enumeration between batches, and the receiver drops any events
//! whose generation is not current.
//!
//! Batches arrive in filesystem enumeration order with full metadata
//! (size / mtime / kind / hidden / symlink) already attached — the
//! stat happens on the worker, not the UI thread. Sorting is left to
//! the receiver (sort once on `Done`, or incrementally); the legacy
//! one-shot [`Loader::load`] still returns a sorted [`Listing`].

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use crate::entry::{list_directory, sort_entries, Entry, Listing, SortKey};

/// Entries per streamed batch. Large enough that a 100k folder is
/// ~100 channel messages, small enough that the first paint lands
/// after enumerating only the first slice.
pub const LOAD_BATCH_SIZE: usize = 1024;

#[derive(Debug, Clone)]
pub struct LoadRequest {
    pub generation: u64,
    pub path: PathBuf,
    pub sort_key: SortKey,
    pub ascending: bool,
}

#[derive(Debug)]
pub struct LoadResult {
    pub generation: u64,
    pub path: PathBuf,
    pub listing: Result<Listing, String>,
}

/// Streaming load events. `Batch` entries are unsorted (enumeration
/// order); `Done` carries totals so the receiver can sort, prune
/// selection, and update status exactly once.
#[derive(Debug)]
pub enum LoadEvent {
    Batch {
        generation: u64,
        path: PathBuf,
        entries: Vec<Entry>,
        /// Entries delivered so far, including this batch.
        total_so_far: usize,
    },
    Done {
        generation: u64,
        path: PathBuf,
        total: usize,
        /// Entries that could not be stat'ed and were skipped.
        skipped: usize,
    },
    Error {
        generation: u64,
        path: PathBuf,
        message: String,
    },
}

impl LoadEvent {
    pub fn generation(&self) -> u64 {
        match self {
            LoadEvent::Batch { generation, .. }
            | LoadEvent::Done { generation, .. }
            | LoadEvent::Error { generation, .. } => *generation,
        }
    }
    pub fn path(&self) -> &PathBuf {
        match self {
            LoadEvent::Batch { path, .. }
            | LoadEvent::Done { path, .. }
            | LoadEvent::Error { path, .. } => path,
        }
    }
}

enum Request {
    OneShot(LoadRequest),
    Stream {
        generation: u64,
        path: PathBuf,
        batch_size: usize,
    },
}

/// Handle to the loader thread. Dropping it closes the request channel
/// and the worker exits.
pub struct Loader {
    requests: Sender<Request>,
    pub results: Receiver<LoadResult>,
    pub events: Receiver<LoadEvent>,
    /// Newest generation submitted; the worker abandons enumeration
    /// of anything older between batches.
    latest: Arc<AtomicU64>,
    handle: Option<JoinHandle<()>>,
    next_generation: u64,
}

impl Loader {
    fn next_gen(&mut self) -> u64 {
        self.next_generation += 1;
        self.latest.store(self.next_generation, Ordering::SeqCst);
        self.next_generation
    }

    /// Queue a one-shot sorted directory load; returns its generation.
    pub fn load(&mut self, path: PathBuf, sort_key: SortKey, ascending: bool) -> u64 {
        let generation = self.next_gen();
        let _ = self.requests.send(Request::OneShot(LoadRequest {
            generation,
            path,
            sort_key,
            ascending,
        }));
        generation
    }

    /// Queue a streaming load: entries arrive as [`LoadEvent::Batch`]
    /// on [`Loader::events`], followed by `Done` or `Error`.
    /// Submitting a new load invalidates any in-flight one.
    pub fn load_streaming(&mut self, path: PathBuf) -> u64 {
        self.load_streaming_batched(path, LOAD_BATCH_SIZE)
    }

    pub fn load_streaming_batched(&mut self, path: PathBuf, batch_size: usize) -> u64 {
        let generation = self.next_gen();
        let _ = self.requests.send(Request::Stream {
            generation,
            path,
            batch_size: batch_size.max(1),
        });
        generation
    }

    /// Invalidate any in-flight load without queueing a new one.
    /// Returns the new current generation (events for older
    /// generations must be dropped by the receiver).
    pub fn cancel(&mut self) -> u64 {
        self.next_gen()
    }

    /// The newest generation submitted (or the cancel marker).
    pub fn current_generation(&self) -> u64 {
        self.next_generation
    }

    /// Non-blocking drain of finished one-shot results.
    pub fn poll(&self) -> Vec<LoadResult> {
        let mut out = Vec::new();
        while let Ok(result) = self.results.try_recv() {
            out.push(result);
        }
        out
    }

    /// Non-blocking drain of streaming events, dropping stale
    /// generations. This is the UI-thread entry point.
    pub fn poll_events(&self) -> Vec<LoadEvent> {
        let current = self.latest.load(Ordering::SeqCst);
        let mut out = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            if event.generation() == current {
                out.push(event);
            }
        }
        out
    }

    /// Block until the next one-shot result arrives (tests, CLI use).
    pub fn wait_next(&self) -> Option<LoadResult> {
        self.results.recv().ok()
    }

    /// Block until the next streaming event arrives (tests, CLI use).
    /// Stale generations are skipped.
    pub fn wait_event(&self) -> Option<LoadEvent> {
        loop {
            let event = self.events.recv().ok()?;
            if event.generation() == self.latest.load(Ordering::SeqCst) {
                return Some(event);
            }
        }
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        // Close the request channel by replacing the sender with a dead one,
        // then join so the worker doesn't outlive the handle.
        let (dead, _) = channel::<Request>();
        let old = std::mem::replace(&mut self.requests, dead);
        // Invalidate in-flight enumeration so the join is prompt even
        // mid-100k-folder.
        self.latest.store(u64::MAX, Ordering::SeqCst);
        drop(old);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Spawn the loader worker thread.
pub fn spawn_loader() -> Loader {
    let (req_tx, req_rx) = channel::<Request>();
    let (res_tx, res_rx) = channel::<LoadResult>();
    let (event_tx, event_rx) = channel::<LoadEvent>();
    let latest = Arc::new(AtomicU64::new(0));
    let worker_latest = latest.clone();
    let handle = thread::Builder::new()
        .name("crabby-loader".into())
        .spawn(move || {
            while let Ok(request) = req_rx.recv() {
                // Coalesce: if newer requests are already queued, skip
                // straight to the newest (fast navigation through folders).
                let mut request = request;
                while let Ok(newer) = req_rx.try_recv() {
                    request = newer;
                }
                match request {
                    Request::OneShot(request) => {
                        let listing = list_directory(&request.path)
                            .map(|mut listing| {
                                sort_entries(
                                    &mut listing.entries,
                                    request.sort_key,
                                    request.ascending,
                                );
                                listing
                            })
                            .map_err(|e| e.to_string());
                        let result = LoadResult {
                            generation: request.generation,
                            path: request.path,
                            listing,
                        };
                        if res_tx.send(result).is_err() {
                            break;
                        }
                    }
                    Request::Stream {
                        generation,
                        path,
                        batch_size,
                    } => {
                        if !stream_directory(
                            generation,
                            &path,
                            batch_size,
                            &worker_latest,
                            &event_tx,
                        ) {
                            break; // receiver gone
                        }
                    }
                }
            }
        })
        .expect("spawn loader thread");
    Loader {
        requests: req_tx,
        results: res_rx,
        events: event_rx,
        latest,
        handle: Some(handle),
        next_generation: 0,
    }
}

/// Enumerate `path`, sending batches. Returns false when the event
/// receiver is gone (worker should exit). Abandons silently when a
/// newer generation supersedes this one.
fn stream_directory(
    generation: u64,
    path: &std::path::Path,
    batch_size: usize,
    latest: &AtomicU64,
    events: &Sender<LoadEvent>,
) -> bool {
    let stale = |latest: &AtomicU64| latest.load(Ordering::SeqCst) != generation;
    if stale(latest) {
        return true;
    }
    let read = match std::fs::read_dir(path) {
        Ok(read) => read,
        Err(e) => {
            return events
                .send(LoadEvent::Error {
                    generation,
                    path: path.to_path_buf(),
                    message: e.to_string(),
                })
                .is_ok();
        }
    };
    let mut batch: Vec<Entry> = Vec::with_capacity(batch_size);
    let mut total = 0usize;
    let mut skipped = 0usize;
    for item in read {
        match item {
            Ok(dir_entry) => match dir_entry.metadata() {
                // DirEntry::metadata does not traverse symlinks.
                Ok(meta) => {
                    let name = dir_entry.file_name().to_string_lossy().into_owned();
                    batch.push(Entry::from_parts(dir_entry.path(), name, &meta));
                }
                Err(_) => skipped += 1,
            },
            Err(_) => skipped += 1,
        }
        if batch.len() >= batch_size {
            total += batch.len();
            let entries = std::mem::replace(&mut batch, Vec::with_capacity(batch_size));
            if events
                .send(LoadEvent::Batch {
                    generation,
                    path: path.to_path_buf(),
                    entries,
                    total_so_far: total,
                })
                .is_err()
            {
                return false;
            }
            // A newer navigation (or cancel) abandons this folder
            // instead of enumerating the remaining 99k entries.
            if stale(latest) {
                return true;
            }
        }
    }
    if stale(latest) {
        return true;
    }
    if !batch.is_empty() {
        total += batch.len();
        if events
            .send(LoadEvent::Batch {
                generation,
                path: path.to_path_buf(),
                entries: batch,
                total_so_far: total,
            })
            .is_err()
        {
            return false;
        }
    }
    events
        .send(LoadEvent::Done {
            generation,
            path: path.to_path_buf(),
            total,
            skipped,
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::TempDir;

    #[test]
    fn loads_directory_sorted() {
        let dir = TempDir::new("loader");
        dir.write("b.txt", b"2");
        dir.write("a.txt", b"1");
        dir.mkdir("folder");

        let mut loader = spawn_loader();
        let generation = loader.load(dir.path().to_path_buf(), SortKey::Name, true);
        let result = loader.wait_next().expect("result");
        assert_eq!(result.generation, generation);
        let listing = result.listing.unwrap();
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["folder", "a.txt", "b.txt"]);
    }

    #[test]
    fn missing_directory_reports_error_not_panic() {
        let mut loader = spawn_loader();
        loader.load(
            PathBuf::from("/definitely/not/here/crabby"),
            SortKey::Name,
            true,
        );
        let result = loader.wait_next().expect("result");
        assert!(result.listing.is_err());
    }

    #[test]
    fn generations_increase() {
        let dir = TempDir::new("loadergen");
        let mut loader = spawn_loader();
        let g1 = loader.load(dir.path().to_path_buf(), SortKey::Name, true);
        let first = loader.wait_next().unwrap();
        let g2 = loader.load(dir.path().to_path_buf(), SortKey::Size, false);
        let second = loader.wait_next().unwrap();
        assert!(g2 > g1);
        assert_eq!(first.generation, g1);
        assert_eq!(second.generation, g2);
    }

    #[test]
    fn streaming_delivers_batches_then_done() {
        let dir = TempDir::new("loader-stream");
        for i in 0..25 {
            dir.write(&format!("f{i:02}.txt"), b"x");
        }
        dir.mkdir("sub");
        let mut loader = spawn_loader();
        let generation = loader.load_streaming_batched(dir.path().to_path_buf(), 10);
        let mut names = Vec::new();
        let mut batches = 0;
        loop {
            match loader.wait_event().expect("event") {
                LoadEvent::Batch {
                    generation: g,
                    entries,
                    total_so_far,
                    ..
                } => {
                    assert_eq!(g, generation);
                    batches += 1;
                    names.extend(entries.into_iter().map(|e| e.name));
                    assert_eq!(total_so_far, names.len());
                }
                LoadEvent::Done {
                    generation: g,
                    total,
                    skipped,
                    ..
                } => {
                    assert_eq!(g, generation);
                    assert_eq!(total, 26);
                    assert_eq!(skipped, 0);
                    break;
                }
                LoadEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            }
        }
        assert!(batches >= 3, "25 files at batch 10 must stream: {batches}");
        names.sort();
        assert_eq!(names.len(), 26);
        assert_eq!(names[0], "f00.txt");
        assert!(names.contains(&"sub".to_string()));
    }

    #[test]
    fn streaming_missing_dir_is_error_event() {
        let mut loader = spawn_loader();
        loader.load_streaming(PathBuf::from("/definitely/not/here/crabby"));
        match loader.wait_event().expect("event") {
            LoadEvent::Error { message, .. } => assert!(!message.is_empty()),
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn stale_generation_events_are_dropped() {
        let dir = TempDir::new("loader-stale");
        for i in 0..2000 {
            dir.write(&format!("f{i:04}.txt"), b"x");
        }
        let other = TempDir::new("loader-stale-other");
        other.write("only.txt", b"y");
        let mut loader = spawn_loader();
        // Start the big folder, immediately supersede it. Whatever
        // batches were already queued for gen1 must be filtered by
        // poll_events/wait_event; only gen2 events surface.
        let g1 = loader.load_streaming_batched(dir.path().to_path_buf(), 16);
        let g2 = loader.load_streaming(other.path().to_path_buf());
        assert!(g2 > g1);
        let mut saw_done = false;
        while !saw_done {
            match loader.wait_event().expect("event") {
                LoadEvent::Batch {
                    generation,
                    entries,
                    ..
                } => {
                    assert_eq!(generation, g2);
                    assert_eq!(entries.len(), 1);
                    assert_eq!(entries[0].name, "only.txt");
                }
                LoadEvent::Done {
                    generation, total, ..
                } => {
                    assert_eq!(generation, g2);
                    assert_eq!(total, 1);
                    saw_done = true;
                }
                LoadEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            }
        }
        // Cancel invalidates without a new load.
        let g3 = loader.cancel();
        assert!(g3 > g2);
        assert_eq!(loader.current_generation(), g3);
        assert!(loader.poll_events().is_empty());
    }
}
