//! Built-in speed test: honest, on-device benchmarks of the three
//! operations a file manager lives or dies by — opening a huge
//! folder, copying many small files, and searching by name.
//!
//! Methodology (also shown in the app and in [`SpeedReport::to_text`]):
//! - Everything runs in a fresh temporary directory on this machine;
//!   fixtures are synthetic (empty `file-NNNNNN.txt` entries for the
//!   folder/search tests, deterministic-pattern 4 KiB files for the
//!   copy test) and are deleted afterwards, even on cancel/error.
//! - Fixture creation is setup, timed separately and never counted
//!   in a result. Because setup just wrote the fixtures, the OS page
//!   cache is warm: these are warm-cache numbers, not cold-disk ones.
//! - Folder open = enumerate + metadata + natural sort + visible
//!   count, exactly what navigation does before first paint. It
//!   excludes window painting, thumbnails, and icons. Reported as
//!   the median of several runs (best run shown too).
//! - Search = case-insensitive substring filter over the opened
//!   folder's names (search-as-you-type), median of many runs.
//! - Copy = the app's real parallel copy queue (same workers and
//!   small-file threshold as a user copy), same volume, no fsync and
//!   no post-copy verification inside the timed section; the result
//!   is verified (file count + bytes) after the clock stops.
//! - Numbers describe this machine, this filesystem, and this
//!   moment. They are not comparable to another app measured
//!   elsewhere, and the report says so.

use crate::entry::{list_directory, sort_entries, SortKey};
use crate::opqueue::{JobKind, OpEvent, OpJob, OpQueue};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// What to benchmark. [`SpeedConfig::default`] is the shipping
/// fixture; tests use a miniature version.
#[derive(Clone, Debug)]
pub struct SpeedConfig {
    /// Entries in the synthetic folder (folder-open + search).
    pub entries: usize,
    /// Small files in the copy fixture.
    pub copy_files: usize,
    /// Bytes per copy-fixture file.
    pub copy_file_bytes: usize,
    /// Folders the copy fixture is spread across.
    pub copy_folders: usize,
    /// Folder-open repetitions (median reported).
    pub open_runs: usize,
    /// Search repetitions (median reported).
    pub search_runs: usize,
    /// Parent for the temporary fixture root. `None` = system temp.
    pub temp_parent: Option<PathBuf>,
}

impl Default for SpeedConfig {
    fn default() -> Self {
        Self {
            entries: 100_000,
            copy_files: 5_000,
            copy_file_bytes: 4 * 1024,
            copy_folders: 50,
            open_runs: 3,
            search_runs: 21,
            temp_parent: None,
        }
    }
}

impl SpeedConfig {
    fn validate(&self) -> Result<(), String> {
        if self.entries == 0 || self.copy_files == 0 || self.copy_folders == 0 {
            return Err("speed test fixture sizes must be non-zero".into());
        }
        if self.open_runs == 0 || self.search_runs == 0 {
            return Err("speed test needs at least one run per benchmark".into());
        }
        Ok(())
    }
}

/// Progress snapshot for the dialog. `fraction` is overall 0..=1
/// across setup + the three benchmarks (setup is the long pole).
#[derive(Clone, Debug)]
pub struct SpeedProgress {
    pub stage: &'static str,
    pub detail: String,
    pub fraction: f32,
}

#[derive(Clone, Debug)]
pub struct SpeedReport {
    pub entries: usize,
    pub copy_files: usize,
    pub copy_file_bytes: usize,
    pub copy_folders: usize,
    pub copy_workers: usize,
    /// Fixture creation time (not counted in any result).
    pub setup: Duration,
    /// Folder-open median / best, and how many runs fed them.
    pub open_median: Duration,
    pub open_best: Duration,
    pub open_runs: usize,
    /// Search median per query, matches found, and the query used.
    pub search_median: Duration,
    pub search_matches: usize,
    pub search_query: String,
    pub search_runs: usize,
    /// Copy wall time and verified destination totals.
    pub copy_time: Duration,
    pub copy_verified_files: usize,
    pub copy_verified_bytes: u64,
    /// Where the fixtures lived (deleted after the run).
    pub temp_root: PathBuf,
    pub total: Duration,
}

impl SpeedReport {
    pub fn open_entries_per_sec(&self) -> f64 {
        rate(self.entries as f64, self.open_median)
    }
    pub fn search_entries_per_sec(&self) -> f64 {
        rate(self.entries as f64, self.search_median)
    }
    pub fn copy_files_per_sec(&self) -> f64 {
        rate(self.copy_files as f64, self.copy_time)
    }
    pub fn copy_mib_per_sec(&self) -> f64 {
        rate(
            self.copy_verified_bytes as f64 / (1024.0 * 1024.0),
            self.copy_time,
        )
    }

    /// Plain-text report for copy/paste sharing. Includes the
    /// methodology caveats so a shared screenshot/text cannot be
    /// read as a cold-disk or cross-machine claim.
    pub fn to_text(&self) -> String {
        format!(
            "CrabbyFiles speed test (this machine, warm cache)\n\
             Folder open: {} entries in {} (median of {}, best {}) — {:.0} entries/s\n\
             Search: \"{}\" over {} names in {} (median of {}, {} matches) — {:.0} names/s\n\
             Small-file copy: {} x {} in {} folders in {} — {:.0} files/s, {:.1} MiB/s ({} workers)\n\
             Fixture setup (not counted): {}. Total: {}.\n\
             Methodology: synthetic fixtures in a temp folder ({}), deleted after. \
             Setup just wrote the fixtures, so the OS cache is warm — not cold-disk numbers. \
             Folder open is enumerate+metadata+sort before first paint (no thumbnails/icons). \
             Copy uses the app's parallel copy queue, same volume, no fsync; verified after timing. \
             Results describe this machine/filesystem/moment and are not comparable to other apps measured elsewhere.",
            fmt_count(self.entries),
            fmt_duration(self.open_median),
            self.open_runs,
            fmt_duration(self.open_best),
            self.open_entries_per_sec(),
            self.search_query,
            fmt_count(self.entries),
            fmt_duration(self.search_median),
            self.search_runs,
            self.search_matches,
            self.search_entries_per_sec(),
            fmt_count(self.copy_files),
            fmt_bytes(self.copy_file_bytes as u64),
            self.copy_folders,
            fmt_duration(self.copy_time),
            self.copy_files_per_sec(),
            self.copy_mib_per_sec(),
            self.copy_workers,
            fmt_duration(self.setup),
            fmt_duration(self.total),
            self.temp_root.display(),
        )
    }
}

fn rate(amount: f64, over: Duration) -> f64 {
    let secs = over.as_secs_f64();
    if secs <= 0.0 {
        0.0
    } else {
        amount / secs
    }
}

/// `100,000` style grouping.
pub fn fmt_count(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn fmt_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

/// Human duration: µs/ms/s with sensible precision.
pub fn fmt_duration(d: Duration) -> String {
    let micros = d.as_micros();
    if micros < 1_000 {
        format!("{micros} µs")
    } else if micros < 10_000 {
        format!("{:.2} ms", micros as f64 / 1_000.0)
    } else if micros < 1_000_000 {
        format!("{:.1} ms", micros as f64 / 1_000.0)
    } else {
        format!("{:.2} s", d.as_secs_f64())
    }
}

fn median(mut runs: Vec<Duration>) -> Duration {
    runs.sort();
    let n = runs.len();
    if n == 0 {
        return Duration::ZERO;
    }
    if n % 2 == 1 {
        runs[n / 2]
    } else {
        (runs[n / 2 - 1] + runs[n / 2]) / 2
    }
}

/// Case-insensitive substring match, mirroring the app's folder
/// search (`name_matches` in the app crate): ASCII fast path, no
/// allocation. `query` must already be lowercase.
fn name_matches(name: &str, query: &str) -> bool {
    if name.is_ascii() && query.is_ascii() {
        let (n, q) = (name.as_bytes(), query.as_bytes());
        if q.len() > n.len() {
            return false;
        }
        return n.windows(q.len()).any(|w| w.eq_ignore_ascii_case(q));
    }
    name.to_lowercase().contains(query)
}

/// Search needle that matches a small, predictable slice of the
/// synthetic names at any fixture size.
fn search_query(entries: usize) -> String {
    if entries < 100 {
        "file-".to_string()
    } else {
        // e.g. 100_000 entries -> "file-0500" (100 matches).
        format!("file-{:04}", (entries / 2) / 100)
    }
}

/// Deletes the fixture root on drop, whatever happens.
struct TempRoot(PathBuf);
impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn make_temp_root(parent: &Path) -> Result<PathBuf, String> {
    for attempt in 0..100u32 {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = parent.join(format!(
            "crabbyfiles-speedtest-{}-{}-{}",
            std::process::id(),
            stamp,
            attempt
        ));
        match std::fs::create_dir(&root) {
            Ok(()) => return Ok(root),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("cannot create temp folder {}: {e}", root.display())),
        }
    }
    Err("cannot create a unique temp folder for the speed test".into())
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::SeqCst) {
        Err("cancelled".into())
    } else {
        Ok(())
    }
}

/// Create `count` empty files named `file-NNNNNN.txt` in `dir`,
/// spread over worker threads. Setup only; never timed as a result.
fn create_empty_files(dir: &Path, count: usize, cancel: &AtomicBool) -> Result<(), String> {
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 8)
        .min(count.max(1));
    let chunk = count.div_ceil(workers);
    let dir = dir.to_path_buf();
    let mut handles = Vec::new();
    for w in 0..workers {
        let start = w * chunk;
        let end = ((w + 1) * chunk).min(count);
        if start >= end {
            break;
        }
        let dir = dir.clone();
        handles.push(std::thread::spawn(move || -> Result<(), String> {
            for i in start..end {
                let path = dir.join(format!("file-{i:06}.txt"));
                std::fs::File::create(&path)
                    .map_err(|e| format!("creating {}: {e}", path.display()))?;
            }
            Ok(())
        }));
    }
    for handle in handles {
        handle
            .join()
            .map_err(|_| "fixture worker panicked".to_string())??;
        check_cancel(cancel)?;
    }
    Ok(())
}

/// Create the copy fixture: `files` pattern-filled files spread
/// across `folders` subfolders of `dir`.
fn create_copy_fixture(
    dir: &Path,
    files: usize,
    file_bytes: usize,
    folders: usize,
    cancel: &AtomicBool,
) -> Result<(), String> {
    for f in 0..folders {
        std::fs::create_dir_all(dir.join(format!("folder-{f:03}")))
            .map_err(|e| format!("creating copy fixture folder: {e}"))?;
    }
    // Deterministic non-zero pattern (zeros can be compressed or
    // deduplicated by some filesystems, flattering the copy).
    let mut pattern = vec![0u8; file_bytes];
    let mut state = 0x9e37_79b9u32;
    for byte in pattern.iter_mut() {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *byte = (state >> 24) as u8;
    }
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 8)
        .min(files.max(1));
    let chunk = files.div_ceil(workers);
    let mut handles = Vec::new();
    for w in 0..workers {
        let start = w * chunk;
        let end = ((w + 1) * chunk).min(files);
        if start >= end {
            break;
        }
        let dir = dir.to_path_buf();
        let pattern = pattern.clone();
        handles.push(std::thread::spawn(move || -> Result<(), String> {
            for i in start..end {
                let path = dir
                    .join(format!("folder-{:03}", i % folders))
                    .join(format!("small-{i:06}.bin"));
                std::fs::write(&path, &pattern)
                    .map_err(|e| format!("creating {}: {e}", path.display()))?;
            }
            Ok(())
        }));
    }
    for handle in handles {
        handle
            .join()
            .map_err(|_| "fixture worker panicked".to_string())??;
        check_cancel(cancel)?;
    }
    Ok(())
}

fn count_tree(dir: &Path) -> (usize, u64) {
    let (mut files, mut bytes) = (0usize, 0u64);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        if let Ok(read) = std::fs::read_dir(&current) {
            for item in read.flatten() {
                match item.metadata() {
                    Ok(meta) if meta.is_dir() => stack.push(item.path()),
                    Ok(meta) => {
                        files += 1;
                        bytes += meta.len();
                    }
                    Err(_) => {}
                }
            }
        }
    }
    (files, bytes)
}

/// Run the full speed test. Blocking; call from a worker thread.
/// `progress` receives stage updates; set `cancel` to abort (the
/// fixture is still cleaned up).
pub fn run_speed_test(
    config: &SpeedConfig,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&SpeedProgress),
) -> Result<SpeedReport, String> {
    config.validate()?;
    check_cancel(cancel)?;
    let total_start = Instant::now();
    let parent = config
        .temp_parent
        .clone()
        .unwrap_or_else(std::env::temp_dir);
    let root = make_temp_root(&parent)?;
    let _guard = TempRoot(root.clone());
    let big = root.join("big-folder");
    let copy_src = root.join("copy-source");
    let copy_dst_parent = root.join("copy-destination");
    for dir in [&big, &copy_src, &copy_dst_parent] {
        std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    }

    // ---- setup (untimed) ----
    let setup_start = Instant::now();
    progress(&SpeedProgress {
        stage: "Preparing fixtures",
        detail: format!(
            "Creating {} synthetic files (setup, not timed)…",
            fmt_count(config.entries + config.copy_files)
        ),
        fraction: 0.02,
    });
    create_empty_files(&big, config.entries, cancel)?;
    progress(&SpeedProgress {
        stage: "Preparing fixtures",
        detail: format!(
            "Creating {} small files to copy (setup, not timed)…",
            fmt_count(config.copy_files)
        ),
        fraction: 0.30,
    });
    create_copy_fixture(
        &copy_src,
        config.copy_files,
        config.copy_file_bytes,
        config.copy_folders,
        cancel,
    )?;
    let setup = setup_start.elapsed();

    // ---- folder open ----
    progress(&SpeedProgress {
        stage: "Folder open",
        detail: format!(
            "Opening a {}-entry folder ({} runs)…",
            fmt_count(config.entries),
            config.open_runs
        ),
        fraction: 0.45,
    });
    let mut open_runs = Vec::with_capacity(config.open_runs);
    let mut last_names: Vec<String> = Vec::new();
    for _ in 0..config.open_runs {
        check_cancel(cancel)?;
        let start = Instant::now();
        let mut listing =
            list_directory(&big).map_err(|e| format!("listing synthetic folder: {e}"))?;
        sort_entries(&mut listing.entries, SortKey::Name, true);
        let visible = listing.entries.iter().filter(|e| !e.is_hidden).count();
        open_runs.push(start.elapsed());
        if visible != config.entries {
            return Err(format!(
                "synthetic folder listed {visible} entries, expected {}",
                config.entries
            ));
        }
        last_names = listing.entries.into_iter().map(|e| e.name).collect();
    }
    let open_best = *open_runs.iter().min().unwrap_or(&Duration::ZERO);
    let open_median = median(open_runs);

    // ---- search ----
    let query = search_query(config.entries);
    progress(&SpeedProgress {
        stage: "Search",
        detail: format!(
            "Searching {} names for \"{query}\" ({} runs)…",
            fmt_count(config.entries),
            config.search_runs
        ),
        fraction: 0.58,
    });
    let mut search_runs = Vec::with_capacity(config.search_runs);
    let mut search_matches = 0usize;
    for _ in 0..config.search_runs {
        check_cancel(cancel)?;
        let start = Instant::now();
        search_matches = last_names
            .iter()
            .filter(|name| name_matches(name, &query))
            .count();
        search_runs.push(start.elapsed());
    }
    let search_median = median(search_runs);
    drop(last_names);

    // ---- small-file copy (the app's real parallel queue) ----
    let workers = crate::opqueue::default_copy_workers();
    progress(&SpeedProgress {
        stage: "Small-file copy",
        detail: format!(
            "Copying {} x {} with {} workers…",
            fmt_count(config.copy_files),
            fmt_bytes(config.copy_file_bytes as u64),
            workers
        ),
        fraction: 0.65,
    });
    check_cancel(cancel)?;
    let (mut queue, events) = OpQueue::spawn();
    let job = OpJob::new(
        JobKind::Copy,
        vec![copy_src.clone()],
        copy_dst_parent.clone(),
    )
    .with_workers(workers);
    let copy_start = Instant::now();
    let (job_id, control) = queue.submit(job);
    let copy_time = loop {
        if cancel.load(Ordering::SeqCst) {
            control.cancel();
        }
        match events.recv_timeout(Duration::from_millis(50)) {
            Ok(OpEvent::Finished { id, outcome, .. }) if id == job_id => {
                let elapsed = copy_start.elapsed();
                if outcome.cancelled {
                    return Err("cancelled".into());
                }
                if !outcome.errors.is_empty() {
                    return Err(format!("copy failed: {}", outcome.errors.join("; ")));
                }
                break elapsed;
            }
            Ok(OpEvent::Progress { progress: p, .. }) => {
                let frac = if p.files_total > 0 {
                    p.files_done as f32 / p.files_total as f32
                } else {
                    0.0
                };
                progress(&SpeedProgress {
                    stage: "Small-file copy",
                    detail: format!(
                        "Copying {} / {} files…",
                        fmt_count(p.files_done as usize),
                        fmt_count(p.files_total as usize)
                    ),
                    fraction: 0.65 + 0.30 * frac.clamp(0.0, 1.0),
                });
            }
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {
                if cancel.load(Ordering::SeqCst) {
                    control.cancel();
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err("copy queue stopped unexpectedly".into());
            }
        }
    };
    drop(queue);

    // Verify after the clock stops.
    progress(&SpeedProgress {
        stage: "Verifying",
        detail: "Checking the copy landed complete…".into(),
        fraction: 0.97,
    });
    let dest = copy_dst_parent.join("copy-source");
    let (verified_files, verified_bytes) = count_tree(&dest);
    let expected_bytes = config.copy_files as u64 * config.copy_file_bytes as u64;
    if verified_files != config.copy_files || verified_bytes != expected_bytes {
        return Err(format!(
            "copy verification failed: {verified_files} files / {verified_bytes} bytes, expected {} / {expected_bytes}",
            config.copy_files
        ));
    }
    progress(&SpeedProgress {
        stage: "Done",
        detail: "Cleaning up fixtures…".into(),
        fraction: 1.0,
    });

    Ok(SpeedReport {
        entries: config.entries,
        copy_files: config.copy_files,
        copy_file_bytes: config.copy_file_bytes,
        copy_folders: config.copy_folders,
        copy_workers: workers,
        setup,
        open_median,
        open_best,
        open_runs: config.open_runs,
        search_median,
        search_matches,
        search_query: query,
        search_runs: config.search_runs,
        copy_time,
        copy_verified_files: verified_files,
        copy_verified_bytes: verified_bytes,
        temp_root: root,
        total: total_start.elapsed(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_config() -> SpeedConfig {
        SpeedConfig {
            entries: 2_000,
            copy_files: 200,
            copy_file_bytes: 4096,
            copy_folders: 10,
            open_runs: 3,
            search_runs: 5,
            temp_parent: None,
        }
    }

    #[test]
    fn formatting_helpers() {
        assert_eq!(fmt_count(100_000), "100,000");
        assert_eq!(fmt_count(999), "999");
        assert_eq!(fmt_count(1_234_567), "1,234,567");
        assert_eq!(fmt_bytes(4096), "4 KiB");
        assert_eq!(fmt_duration(Duration::from_micros(850)), "850 µs");
        assert_eq!(fmt_duration(Duration::from_micros(3_250)), "3.25 ms");
        assert_eq!(fmt_duration(Duration::from_millis(350)), "350.0 ms");
        assert_eq!(fmt_duration(Duration::from_millis(1_250)), "1.25 s");
        assert_eq!(
            median(vec![
                Duration::from_millis(30),
                Duration::from_millis(10),
                Duration::from_millis(20),
            ]),
            Duration::from_millis(20)
        );
        assert_eq!(search_query(100_000), "file-0500");
        assert!(name_matches("file-050042.txt", "file-0500"));
        assert!(!name_matches("file-060042.txt", "file-0500"));
    }

    #[test]
    fn tiny_run_end_to_end_and_cleans_up() {
        let cancel = AtomicBool::new(false);
        let mut stages: Vec<&str> = Vec::new();
        let report = run_speed_test(&tiny_config(), &cancel, &mut |p| {
            stages.push(p.stage);
        })
        .expect("tiny speed test");
        assert_eq!(report.entries, 2_000);
        assert_eq!(report.copy_verified_files, 200);
        assert_eq!(report.copy_verified_bytes, 200 * 4096);
        // "file-0010" over file-000000..001999 matches 100 names.
        assert_eq!(report.search_matches, 100);
        assert!(report.open_median > Duration::ZERO);
        assert!(report.copy_files_per_sec() > 0.0);
        assert!(stages.contains(&"Folder open"));
        assert!(stages.contains(&"Small-file copy"));
        // Fixtures are gone afterwards.
        assert!(!report.temp_root.exists(), "temp root cleaned up");
        let text = report.to_text();
        assert!(text.contains("warm cache"), "{text}");
        assert!(text.contains("not cold-disk"), "{text}");
        assert!(text.contains("not comparable"), "{text}");
        assert!(text.contains("2,000 entries"), "{text}");
    }

    #[test]
    fn cancelled_before_start_creates_nothing() {
        let cancel = AtomicBool::new(true);
        let err =
            run_speed_test(&tiny_config(), &cancel, &mut |_| {}).expect_err("cancelled run errors");
        assert_eq!(err, "cancelled");
    }

    #[test]
    fn invalid_config_rejected() {
        let mut config = tiny_config();
        config.entries = 0;
        let cancel = AtomicBool::new(false);
        assert!(run_speed_test(&config, &cancel, &mut |_| {}).is_err());
    }
}
