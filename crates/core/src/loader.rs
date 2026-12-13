//! Channel-based background directory loader.
//!
//! The UI thread sends [`LoadRequest`]s; a worker thread enumerates and
//! sorts, then sends [`LoadResult`]s back. Each request carries a
//! generation number so stale results (user already navigated away)
//! can be dropped by the receiver.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::{self, JoinHandle};

use crate::entry::{list_directory, sort_entries, Listing, SortKey};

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

/// Handle to the loader thread. Dropping it closes the request channel
/// and the worker exits.
pub struct Loader {
    requests: Sender<LoadRequest>,
    pub results: Receiver<LoadResult>,
    handle: Option<JoinHandle<()>>,
    next_generation: u64,
}

impl Loader {
    /// Queue a directory load; returns its generation number.
    pub fn load(&mut self, path: PathBuf, sort_key: SortKey, ascending: bool) -> u64 {
        self.next_generation += 1;
        let generation = self.next_generation;
        let _ = self.requests.send(LoadRequest {
            generation,
            path,
            sort_key,
            ascending,
        });
        generation
    }

    /// Non-blocking drain of finished results.
    pub fn poll(&self) -> Vec<LoadResult> {
        let mut out = Vec::new();
        while let Ok(result) = self.results.try_recv() {
            out.push(result);
        }
        out
    }

    /// Block until the next result arrives (tests, CLI use).
    pub fn wait_next(&self) -> Option<LoadResult> {
        self.results.recv().ok()
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        // Close the request channel by replacing the sender with a dead one,
        // then join so the worker doesn't outlive the handle.
        let (dead, _) = channel::<LoadRequest>();
        let old = std::mem::replace(&mut self.requests, dead);
        drop(old);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Spawn the loader worker thread.
pub fn spawn_loader() -> Loader {
    let (req_tx, req_rx) = channel::<LoadRequest>();
    let (res_tx, res_rx) = channel::<LoadResult>();
    let handle = thread::Builder::new()
        .name("unify-loader".into())
        .spawn(move || {
            while let Ok(request) = req_rx.recv() {
                // Coalesce: if newer requests are already queued, skip
                // straight to the newest (fast navigation through folders).
                let mut request = request;
                while let Ok(newer) = req_rx.try_recv() {
                    request = newer;
                }
                let listing = list_directory(&request.path)
                    .map(|mut listing| {
                        sort_entries(&mut listing.entries, request.sort_key, request.ascending);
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
        })
        .expect("spawn loader thread");
    Loader {
        requests: req_tx,
        results: res_rx,
        handle: Some(handle),
        next_generation: 0,
    }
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
            PathBuf::from("/definitely/not/here/unify"),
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
}
