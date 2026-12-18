//! Per-window watch session: the app-facing wiring layer that
//! turns a platform watcher (or the polling fallback) plus a
//! [`Coalescer`] into semantic [`Change`] batches on a UI tick.
//!
//! One session per Explorer window. The app tells it which
//! folders are open ([`WatchSession::set_open_folders`], cheap
//! to call every tick — it no-ops when the set is unchanged),
//! calls [`WatchSession::tick`] from its UI loop with a
//! monotonic millisecond clock, and applies any returned batch
//! through [`crate::watch_coalesce::plan_refresh`]. Everything
//! platform-shaped is contained here:
//!
//! - Linux: native inotify watches on each open folder
//!   (non-recursive, matching what a listing shows), raw events
//!   folded by the coalescer with its debounce/starvation rules.
//! - Windows/macOS (no native backend yet — see
//!   [`crate::watch::native_backend`]), and Linux when inotify
//!   setup or polling fails at runtime: bounded polling
//!   snapshots ([`crate::watch_snapshot`]) diffed into the same
//!   [`Change`] vocabulary. The mode and the reason for any
//!   fallback are exposed, never hidden: a session that silently
//!   stopped watching would leave stale listings with no signal.
//! - Degrading native -> polling queues a `FullRescan` per open
//!   folder: events may have been missed around the failure, and
//!   a fresh baseline snapshot taken after the fact would absorb
//!   those changes invisibly. Rescan is the correct answer.
//! - A polling snapshot that truncates (folder larger than the
//!   cap) or whose root vanishes escalates to `FullRescan`
//!   instead of diffing a partial view into phantom deletions.
//!   Truncation rescans are cooldown-limited so a permanently
//!   huge folder reloads periodically, not every poll cycle.
//!
//! The caller owns the clock and the thread: `tick` never blocks
//! (native poll is zero-timeout; a polling cycle is one bounded
//! depth-1 walk per open folder). No telemetry, no threads.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::watch::{native_backend, WatchBackend, WatchKind, Watcher};
use crate::watch_coalesce::{
    diff_snapshots, Change, CoalesceStats, Coalescer, RawEvent, SnapshotEntry, DEFAULT_DEBOUNCE_MS,
    DEFAULT_MAX_DELAY_MS,
};
use crate::watch_snapshot::{collect_snapshot, SnapshotOptions};

/// Default interval between polling snapshot cycles. Long enough
/// that a depth-1 walk per open folder is background noise,
/// short enough that an external save shows up promptly.
pub const DEFAULT_POLL_INTERVAL_MS: u64 = 1_500;
/// Minimum gap between truncation-driven rescans of one root.
pub const DEFAULT_TRUNCATION_RESCAN_COOLDOWN_MS: u64 = 30_000;
/// Bound on queued human-readable notices (fallback reasons,
/// root errors) awaiting the app's status line.
pub const MAX_WATCH_NOTICES: usize = 16;

/// How this session is actually obtaining changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchMode {
    /// Native platform watcher (Linux inotify today).
    Native,
    /// Bounded polling snapshots (no native backend yet, or
    /// native watching failed and the session degraded).
    Polling,
    /// Watching turned off by the caller; listings refresh only
    /// on explicit reload, exactly as before this wiring.
    Disabled,
}

impl WatchMode {
    pub fn label(self) -> &'static str {
        match self {
            WatchMode::Native => "native",
            WatchMode::Polling => "polling",
            WatchMode::Disabled => "disabled",
        }
    }
}

/// Session tuning. Zero values are clamped, never panics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchSessionOptions {
    pub debounce_ms: u64,
    pub max_delay_ms: u64,
    pub poll_interval_ms: u64,
    pub snapshot: SnapshotOptions,
    pub truncation_rescan_cooldown_ms: u64,
    pub enabled: bool,
    /// Force polling even where a native watcher exists
    /// (testing, diagnostics, filesystems where inotify lies).
    pub force_polling: bool,
}

impl Default for WatchSessionOptions {
    fn default() -> Self {
        Self {
            debounce_ms: DEFAULT_DEBOUNCE_MS,
            max_delay_ms: DEFAULT_MAX_DELAY_MS,
            poll_interval_ms: DEFAULT_POLL_INTERVAL_MS,
            snapshot: SnapshotOptions::listing(),
            truncation_rescan_cooldown_ms: DEFAULT_TRUNCATION_RESCAN_COOLDOWN_MS,
            enabled: true,
            force_polling: false,
        }
    }
}

/// Counters for honest status/diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WatchSessionStats {
    pub native_events: u64,
    pub poll_cycles: u64,
    pub snapshots_collected: u64,
    pub snapshot_error_count: u64,
    pub truncated_snapshots: u64,
    pub root_errors: u64,
    pub watch_failures: u64,
    pub mode_fallbacks: u64,
    pub batches_emitted: u64,
    pub changes_emitted: u64,
    pub coalesce: CoalesceStats,
}

/// Merge two change batches into one sorted, deduplicated batch
/// where a `FullRescan` swallows detail under its root (the
/// consumer rescans wholesale; applying deltas first would be
/// wasted and could resurrect vanished selection). Only the
/// shallowest rescan roots survive.
pub fn merge_changes(a: Vec<Change>, b: Vec<Change>) -> Vec<Change> {
    let mut roots: BTreeSet<PathBuf> = BTreeSet::new();
    for change in a.iter().chain(b.iter()) {
        if let Change::FullRescan { root } = change {
            if roots.iter().any(|r| root.starts_with(r)) {
                continue;
            }
            roots.retain(|r| !r.starts_with(root));
            roots.insert(root.clone());
        }
    }
    let mut out: Vec<Change> = Vec::new();
    for root in &roots {
        out.push(Change::FullRescan { root: root.clone() });
    }
    for change in a.into_iter().chain(b) {
        if matches!(change, Change::FullRescan { .. }) {
            continue;
        }
        let swallowed = match &change {
            Change::Renamed { from, to, .. } => roots
                .iter()
                .any(|r| from.starts_with(r) || to.starts_with(r)),
            other => roots.iter().any(|r| other.path().starts_with(r)),
        };
        if !swallowed {
            out.push(change);
        }
    }
    out.sort();
    out.dedup();
    out
}

/// One Explorer window's watch state. See the module docs.
pub struct WatchSession {
    options: WatchSessionOptions,
    mode: WatchMode,
    /// Why polling is in use when a native backend was expected
    /// (or why watching is disabled). `None` in native mode and
    /// in expected polling on Windows/macOS, where
    /// [`native_backend`] already explains it.
    fallback_reason: Option<String>,
    coalescer: Coalescer,
    watcher: Option<Watcher>,
    /// Open folders currently tracked (tabs + panes, deduped).
    open_folders: BTreeSet<PathBuf>,
    /// Native watch descriptors by folder.
    watches: BTreeMap<PathBuf, i32>,
    /// Polling baselines by folder.
    baselines: BTreeMap<PathBuf, Vec<SnapshotEntry>>,
    /// Folders whose baseline snapshot was partial (truncated);
    /// diffs against them are skipped in favor of rescans.
    partial_baselines: BTreeSet<PathBuf>,
    /// Folders currently in root-error state, so the rescan +
    /// notice fire on entry to the state, not every cycle.
    root_error_folders: BTreeSet<PathBuf>,
    /// Polling/degradation changes awaiting the debounce window.
    pending: Vec<Change>,
    pending_since_ms: Option<u64>,
    last_poll_ms: Option<u64>,
    /// Total entries seen in the last polling cycle, driving
    /// adaptive poll backoff for huge folders.
    last_poll_entries: usize,
    /// Last native watch-retry instant for open folders that
    /// could not be watched yet (missing/unreadable at open).
    last_watch_retry_ms: Option<u64>,
    last_truncation_rescan_ms: BTreeMap<PathBuf, u64>,
    notices: Vec<String>,
    stats: WatchSessionStats,
}

impl WatchSession {
    /// Session with default options: native where available,
    /// polling where not, degrading honestly on runtime failure.
    pub fn new() -> Self {
        Self::with_options(WatchSessionOptions::default())
    }

    pub fn with_options(options: WatchSessionOptions) -> Self {
        let mut session = Self {
            options,
            mode: WatchMode::Polling,
            fallback_reason: None,
            coalescer: Coalescer::new(options.debounce_ms, options.max_delay_ms),
            watcher: None,
            open_folders: BTreeSet::new(),
            watches: BTreeMap::new(),
            baselines: BTreeMap::new(),
            partial_baselines: BTreeSet::new(),
            root_error_folders: BTreeSet::new(),
            pending: Vec::new(),
            pending_since_ms: None,
            last_poll_ms: None,
            last_poll_entries: 0,
            last_watch_retry_ms: None,
            last_truncation_rescan_ms: BTreeMap::new(),
            notices: Vec::new(),
            stats: WatchSessionStats::default(),
        };
        if !options.enabled {
            session.mode = WatchMode::Disabled;
            session.fallback_reason = Some("folder watching disabled".to_string());
            return session;
        }
        if options.force_polling {
            session.fallback_reason = Some("polling forced by caller".to_string());
            return session;
        }
        match native_backend() {
            WatchBackend::NativeInotify => match Watcher::new() {
                Ok(watcher) => {
                    session.watcher = Some(watcher);
                    session.mode = WatchMode::Native;
                }
                Err(e) => {
                    session.stats.watch_failures += 1;
                    session.stats.mode_fallbacks += 1;
                    session.fallback_reason =
                        Some(format!("native watcher unavailable ({e}); polling instead"));
                    session.push_notice(
                        "Folder watching fell back to polling: native watcher unavailable."
                            .to_string(),
                    );
                }
            },
            WatchBackend::PollingFallback { .. } => {
                // Expected on this platform; native_backend()
                // carries the explanation, no notice noise.
            }
        }
        session
    }

    /// Polling-only session (tests, forced fallback). The reason
    /// is recorded verbatim for diagnostics.
    pub fn polling_only(options: WatchSessionOptions, reason: impl Into<String>) -> Self {
        let mut options = options;
        options.force_polling = true;
        let mut session = Self::with_options(options);
        if session.mode == WatchMode::Polling {
            session.fallback_reason = Some(reason.into());
        }
        session
    }

    pub fn mode(&self) -> WatchMode {
        self.mode
    }

    pub fn backend(&self) -> WatchBackend {
        native_backend()
    }

    pub fn fallback_reason(&self) -> Option<&str> {
        self.fallback_reason.as_deref()
    }

    pub fn open_folders(&self) -> Vec<PathBuf> {
        self.open_folders.iter().cloned().collect()
    }

    pub fn stats(&self) -> WatchSessionStats {
        let mut stats = self.stats;
        stats.coalesce = self.coalescer.stats();
        stats
    }

    /// One-line honest status, e.g. for a diagnostics surface:
    /// names the mechanism actually in use, never implying a
    /// native watcher on a polling platform.
    pub fn status_label(&self) -> String {
        let n = self.open_folders.len();
        let folders = if n == 1 { "folder" } else { "folders" };
        match self.mode {
            WatchMode::Native => format!("Watching {n} {folders} (inotify)"),
            WatchMode::Polling => match &self.fallback_reason {
                Some(reason) => format!("Watching {n} {folders} (polling: {reason})"),
                None => format!(
                    "Watching {n} {folders} (polling; {})",
                    native_backend().describe()
                ),
            },
            WatchMode::Disabled => "Folder watching disabled".to_string(),
        }
    }

    /// Drain queued notices (fallback/root-error explanations
    /// for the status line). Bounded; oldest drop first.
    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    fn push_notice(&mut self, notice: String) {
        if self.notices.len() >= MAX_WATCH_NOTICES {
            self.notices.remove(0);
        }
        self.notices.push(notice);
    }

    /// Tell the session which folders are open now (all tabs and
    /// panes). Returns true when the set changed. Cheap no-op
    /// when unchanged, so the app may call it every UI tick and
    /// before every listing load (watch-before-enumerate closes
    /// the race where a change lands during the load itself).
    ///
    /// Newly opened folders are baselined immediately in polling
    /// mode — deferring the baseline would absorb changes made
    /// in the first poll interval invisibly. The walk is the
    /// same bounded depth-1 shape as the listing being loaded.
    pub fn set_open_folders(&mut self, folders: &[PathBuf], now_ms: u64) -> bool {
        let wanted: BTreeSet<PathBuf> = folders.iter().cloned().collect();
        if wanted == self.open_folders {
            return false;
        }
        let removed: Vec<PathBuf> = self.open_folders.difference(&wanted).cloned().collect();
        let added: Vec<PathBuf> = wanted.difference(&self.open_folders).cloned().collect();
        self.open_folders = wanted;

        for folder in &removed {
            if let Some(wd) = self.watches.remove(folder) {
                if let Some(watcher) = &mut self.watcher {
                    watcher.unwatch(wd);
                }
            }
            self.baselines.remove(folder);
            self.partial_baselines.remove(folder);
            self.root_error_folders.remove(folder);
            self.last_truncation_rescan_ms.remove(folder);
            // Queued detail for a closed folder is moot; the
            // coalescer's share is left to plan as a no-op for
            // folders (it may still matter to the index).
            self.pending.retain(|c| !change_under(c, folder));
        }
        if self.pending.is_empty() {
            self.pending_since_ms = None;
        }

        match self.mode {
            WatchMode::Disabled => {}
            WatchMode::Native => {
                for folder in &added {
                    let result = match &mut self.watcher {
                        Some(watcher) => watcher.watch(folder.clone()),
                        None => Err(crate::watch::WatchError::Unsupported),
                    };
                    match result {
                        Ok(wd) => {
                            self.watches.insert(folder.clone(), wd);
                        }
                        Err(e) => {
                            self.stats.watch_failures += 1;
                            if folder.exists() {
                                // An existing folder we cannot
                                // watch (descriptor limits, exotic
                                // filesystem) silently going stale
                                // is worse than polling
                                // everything: degrade the whole
                                // session, rescan to cover the gap.
                                self.degrade_to_polling(
                                    format!(
                                        "could not watch {} ({e}); polling instead",
                                        folder.display()
                                    ),
                                    now_ms,
                                );
                                break;
                            }
                            // Missing folder: the listing load
                            // already surfaces the error. Leave
                            // it unwatched; tick retries so a
                            // folder created later gets watched
                            // (and rescanned) without degrading
                            // every other folder to polling.
                        }
                    }
                }
            }
            WatchMode::Polling => {
                for folder in &added {
                    self.collect_baseline(folder);
                }
            }
        }
        true
    }

    /// UI-tick entry point. Polls the native watcher
    /// (zero-timeout) or runs a due polling cycle, then drains
    /// whatever batch the debounce window has made ready.
    /// Returns `None` when nothing is ready to apply.
    pub fn tick(&mut self, now_ms: u64) -> Option<Vec<Change>> {
        match self.mode {
            WatchMode::Disabled => return None,
            WatchMode::Native => {
                self.retry_missing_watches(now_ms);
                let events = match &mut self.watcher {
                    Some(watcher) => watcher.poll(Duration::ZERO),
                    None => Err(crate::watch::WatchError::Unsupported),
                };
                match events {
                    Ok(events) => {
                        self.stats.native_events += events.len() as u64;
                        for event in &events {
                            if matches!(event.kind, WatchKind::SelfDeleted | WatchKind::SelfMoved) {
                                // The watched inode is gone; the
                                // descriptor is dead even if the
                                // path is recreated. Drop it so
                                // retry re-watches the new inode.
                                if let Some(wd) = self.watches.remove(&event.path) {
                                    if let Some(watcher) = &mut self.watcher {
                                        watcher.unwatch(wd);
                                    }
                                }
                            }
                            self.coalescer.push(now_ms, RawEvent::from(event));
                        }
                    }
                    Err(e) => {
                        self.stats.watch_failures += 1;
                        self.degrade_to_polling(
                            format!("native watcher failed ({e}); polling instead"),
                            now_ms,
                        );
                    }
                }
            }
            WatchMode::Polling => {
                let due = match self.last_poll_ms {
                    None => true,
                    Some(last) => now_ms.saturating_sub(last) >= self.effective_poll_interval_ms(),
                };
                if due && !self.open_folders.is_empty() {
                    self.poll_cycle(now_ms);
                }
            }
        }

        let coalesced = self.coalescer.drain_ready(now_ms);
        let pending_ready = self.pending_since_ms.is_some_and(|since| {
            now_ms.saturating_sub(since) >= self.options.debounce_ms
                || now_ms.saturating_sub(since) >= self.options.max_delay_ms
        });
        let pending = if pending_ready {
            self.pending_since_ms = None;
            std::mem::take(&mut self.pending)
        } else {
            Vec::new()
        };
        match (coalesced, pending.is_empty()) {
            (None, true) => None,
            (Some(changes), true) => Some(self.emit(changes)),
            (None, false) => Some(self.emit(pending)),
            (Some(changes), false) => Some(self.emit(merge_changes(changes, pending))),
        }
    }

    /// Force-drain everything queued (window close, explicit
    /// refresh, tests). Empty when nothing is pending.
    pub fn flush(&mut self) -> Vec<Change> {
        let coalesced = self.coalescer.flush();
        self.pending_since_ms = None;
        let pending = std::mem::take(&mut self.pending);
        if coalesced.is_empty() && pending.is_empty() {
            return Vec::new();
        }
        self.emit(merge_changes(coalesced, pending))
    }

    /// Polling interval actually in force: the configured base,
    /// backed off as the total snapshot size grows so a huge
    /// open folder (tens of thousands of entries re-stat'ed per
    /// cycle) cannot turn polling into a background CPU load.
    /// Native mode never polls; this reports the base there.
    pub fn effective_poll_interval_ms(&self) -> u64 {
        let base = self.options.poll_interval_ms.max(1);
        let factor = match self.last_poll_entries {
            0..=2_000 => 1,
            2_001..=10_000 => 2,
            10_001..=40_000 => 4,
            _ => 8,
        };
        base.saturating_mul(factor).min(30_000).max(base)
    }

    fn emit(&mut self, changes: Vec<Change>) -> Vec<Change> {
        self.stats.batches_emitted += 1;
        self.stats.changes_emitted += changes.len() as u64;
        changes
    }

    fn queue_changes(&mut self, changes: Vec<Change>, now_ms: u64) {
        if changes.is_empty() {
            return;
        }
        if self.pending_since_ms.is_none() {
            self.pending_since_ms = Some(now_ms);
        }
        self.pending.extend(changes);
    }

    /// Re-attempt native watches for open folders that have
    /// none (missing at open, or deleted and recreated since),
    /// throttled to the poll interval. A folder that becomes
    /// watchable queues a rescan: its listing may predate the
    /// watch, so deltas alone cannot be trusted.
    fn retry_missing_watches(&mut self, now_ms: u64) {
        let missing: Vec<PathBuf> = self
            .open_folders
            .iter()
            .filter(|f| !self.watches.contains_key(*f))
            .cloned()
            .collect();
        if missing.is_empty() {
            return;
        }
        let due = match self.last_watch_retry_ms {
            None => true,
            Some(last) => now_ms.saturating_sub(last) >= self.options.poll_interval_ms.max(1),
        };
        if !due {
            return;
        }
        self.last_watch_retry_ms = Some(now_ms);
        for folder in missing {
            if !folder.exists() {
                continue;
            }
            let result = match &mut self.watcher {
                Some(watcher) => watcher.watch(folder.clone()),
                None => Err(crate::watch::WatchError::Unsupported),
            };
            match result {
                Ok(wd) => {
                    self.watches.insert(folder.clone(), wd);
                    self.queue_changes(vec![Change::FullRescan { root: folder }], now_ms);
                }
                Err(e) => {
                    self.stats.watch_failures += 1;
                    self.degrade_to_polling(
                        format!(
                            "could not watch {} ({e}); polling instead",
                            folder.display()
                        ),
                        now_ms,
                    );
                    return;
                }
            }
        }
    }

    /// Native watching failed: drop the watcher, baseline every
    /// open folder for polling, and rescan them all — changes
    /// around the failure may have been missed, and the fresh
    /// baselines would otherwise absorb them invisibly.
    fn degrade_to_polling(&mut self, reason: String, now_ms: u64) {
        self.mode = WatchMode::Polling;
        self.stats.mode_fallbacks += 1;
        self.watcher = None;
        self.watches.clear();
        self.push_notice(format!("Folder watching fell back to polling: {reason}."));
        self.fallback_reason = Some(reason);
        let folders: Vec<PathBuf> = self.open_folders.iter().cloned().collect();
        for folder in &folders {
            self.collect_baseline(folder);
        }
        let rescans = folders
            .into_iter()
            .map(|root| Change::FullRescan { root })
            .collect();
        self.queue_changes(rescans, now_ms);
        // Poll from now, not from a stale pre-failure instant.
        self.last_poll_ms = Some(now_ms);
    }

    fn collect_baseline(&mut self, folder: &Path) {
        let snap = collect_snapshot(folder, self.options.snapshot);
        self.stats.snapshots_collected += 1;
        self.stats.snapshot_error_count += snap.error_count as u64;
        if snap.truncated {
            self.stats.truncated_snapshots += 1;
            self.partial_baselines.insert(folder.to_path_buf());
        } else {
            self.partial_baselines.remove(folder);
        }
        if snap.root_error.is_some() {
            self.stats.root_errors += 1;
            self.root_error_folders.insert(folder.to_path_buf());
        }
        self.baselines.insert(folder.to_path_buf(), snap.entries);
    }

    fn poll_cycle(&mut self, now_ms: u64) {
        self.last_poll_ms = Some(now_ms);
        self.stats.poll_cycles += 1;
        let folders: Vec<PathBuf> = self.open_folders.iter().cloned().collect();
        let mut total_entries = 0usize;
        for folder in folders {
            let snap = collect_snapshot(&folder, self.options.snapshot);
            total_entries += snap.entries.len();
            self.stats.snapshots_collected += 1;
            self.stats.snapshot_error_count += snap.error_count as u64;

            if let Some(error) = &snap.root_error {
                self.stats.root_errors += 1;
                if self.root_error_folders.insert(folder.clone()) {
                    // Entering root-error state: one rescan so
                    // the view runs its normal load-error path,
                    // one notice; repeated cycles stay quiet
                    // until the folder recovers.
                    self.push_notice(format!(
                        "Watched folder {} is unavailable ({error}); will keep checking.",
                        folder.display()
                    ));
                    self.queue_changes(
                        vec![Change::FullRescan {
                            root: folder.clone(),
                        }],
                        now_ms,
                    );
                }
                self.baselines.insert(folder.clone(), snap.entries);
                self.partial_baselines.remove(&folder);
                continue;
            }
            self.root_error_folders.remove(&folder);

            let baseline_partial = self.partial_baselines.contains(&folder);
            if snap.truncated || baseline_partial {
                if snap.truncated {
                    self.stats.truncated_snapshots += 1;
                }
                // Partial views must not diff into phantom
                // deletions. Periodic rescan (cooldown-limited)
                // is the honest refresh for an over-cap folder.
                let last = self
                    .last_truncation_rescan_ms
                    .get(&folder)
                    .copied()
                    .unwrap_or(0);
                let cooled = !self.last_truncation_rescan_ms.contains_key(&folder)
                    || now_ms.saturating_sub(last) >= self.options.truncation_rescan_cooldown_ms;
                if cooled {
                    self.last_truncation_rescan_ms
                        .insert(folder.clone(), now_ms);
                    self.queue_changes(
                        vec![Change::FullRescan {
                            root: folder.clone(),
                        }],
                        now_ms,
                    );
                }
                if snap.truncated {
                    self.partial_baselines.insert(folder.clone());
                } else {
                    self.partial_baselines.remove(&folder);
                }
                self.baselines.insert(folder, snap.entries);
                continue;
            }

            let baseline = self.baselines.get(&folder).cloned().unwrap_or_default();
            let diff = diff_snapshots(&baseline, &snap.entries);
            if diff.truncated {
                self.stats.truncated_snapshots += 1;
                self.queue_changes(
                    vec![Change::FullRescan {
                        root: folder.clone(),
                    }],
                    now_ms,
                );
            } else {
                self.queue_changes(diff.changes, now_ms);
            }
            self.baselines.insert(folder, snap.entries);
        }
        self.last_poll_entries = total_entries;
    }
}

impl Default for WatchSession {
    fn default() -> Self {
        Self::new()
    }
}

fn change_under(change: &Change, root: &Path) -> bool {
    match change {
        Change::Renamed { from, to, .. } => from.starts_with(root) || to.starts_with(root),
        other => other.path().starts_with(root),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-watch-session-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn polling_session() -> WatchSession {
        WatchSession::polling_only(
            WatchSessionOptions {
                debounce_ms: 100,
                max_delay_ms: 1_000,
                poll_interval_ms: 500,
                ..Default::default()
            },
            "test polling",
        )
    }

    #[test]
    fn merge_changes_rescan_swallows_detail() {
        let merged = merge_changes(
            vec![
                Change::Created {
                    path: PathBuf::from("/tree/new.txt"),
                    is_dir: false,
                },
                Change::ContentModified {
                    path: PathBuf::from("/elsewhere/a.txt"),
                },
            ],
            vec![
                Change::FullRescan {
                    root: PathBuf::from("/tree/sub"),
                },
                Change::FullRescan {
                    root: PathBuf::from("/tree"),
                },
                Change::Renamed {
                    from: PathBuf::from("/tree/old.txt"),
                    to: PathBuf::from("/outside/new.txt"),
                    is_dir: false,
                },
            ],
        );
        assert_eq!(
            merged,
            vec![
                Change::ContentModified {
                    path: PathBuf::from("/elsewhere/a.txt")
                },
                Change::FullRescan {
                    root: PathBuf::from("/tree")
                },
            ]
        );
    }

    #[test]
    fn polling_session_detects_create_edit_delete_rename() {
        let dir = temp_dir("polling");
        fs::write(dir.join("edit.txt"), b"before").unwrap();
        fs::write(dir.join("gone.txt"), b"bye").unwrap();
        fs::write(dir.join("old.txt"), b"rename").unwrap();

        let mut session = polling_session();
        assert_eq!(session.mode(), WatchMode::Polling);
        assert!(session.set_open_folders(&[dir.clone()], 0));
        assert!(!session.set_open_folders(&[dir.clone()], 0), "no-op sync");
        // Baseline only: first poll cycle sees no change.
        assert!(session.tick(0).is_none());
        assert!(session.tick(10_000).is_none());

        fs::write(dir.join("edit.txt"), b"after, longer").unwrap();
        fs::remove_file(dir.join("gone.txt")).unwrap();
        fs::write(dir.join("new.txt"), b"hi").unwrap();
        fs::rename(dir.join("old.txt"), dir.join("renamed.txt")).unwrap();

        // Poll cycle queues, debounce holds, then the batch drains.
        assert!(session.tick(20_000).is_none(), "debounce window");
        let changes = session.tick(20_100).expect("batch after debounce");
        assert!(changes.contains(&Change::ContentModified {
            path: dir.join("edit.txt")
        }));
        assert!(changes.contains(&Change::Deleted {
            path: dir.join("gone.txt"),
            is_dir: false
        }));
        assert!(changes.contains(&Change::Created {
            path: dir.join("new.txt"),
            is_dir: false
        }));
        #[cfg(unix)]
        assert!(changes.contains(&Change::Renamed {
            from: dir.join("old.txt"),
            to: dir.join("renamed.txt"),
            is_dir: false
        }));
        assert_eq!(session.stats().batches_emitted, 1);
        assert!(session.status_label().contains("polling"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn polling_root_vanish_rescans_once_then_recovers() {
        let dir = temp_dir("vanish");
        fs::write(dir.join("a.txt"), b"a").unwrap();
        let mut session = polling_session();
        session.set_open_folders(&[dir.clone()], 0);
        assert!(session.tick(0).is_none());

        fs::remove_dir_all(&dir).unwrap();
        assert!(session.tick(1_000).is_none(), "queued, debouncing");
        let changes = session.tick(1_100).expect("rescan batch");
        assert_eq!(changes, vec![Change::FullRescan { root: dir.clone() }]);
        assert_eq!(session.take_notices().len(), 1);
        // Still gone next cycle: no repeat rescan/notice spam.
        assert!(session.tick(2_000).is_none());
        assert!(session.tick(2_100).is_none());
        assert!(session.take_notices().is_empty());

        // Recovery: folder reappears with a file; diff resumes.
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("back.txt"), b"back").unwrap();
        assert!(session.tick(3_000).is_none());
        let changes = session.tick(3_100).expect("recovery batch");
        assert!(changes.iter().any(|c| c.path() == dir.join("back.txt")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncated_folder_rescans_on_cooldown_not_every_poll() {
        let dir = temp_dir("truncated");
        for i in 0..10 {
            fs::write(dir.join(format!("f{i}.txt")), b"x").unwrap();
        }
        let mut session = WatchSession::polling_only(
            WatchSessionOptions {
                debounce_ms: 100,
                max_delay_ms: 1_000,
                poll_interval_ms: 500,
                snapshot: SnapshotOptions {
                    max_entries: 4,
                    max_depth: 1,
                    include_root: true,
                },
                truncation_rescan_cooldown_ms: 10_000,
                ..Default::default()
            },
            "test polling",
        );
        session.set_open_folders(&[dir.clone()], 0);
        assert!(session.tick(0).is_none(), "queued, debouncing");
        let changes = session.tick(100).expect("first truncation rescan");
        assert_eq!(changes, vec![Change::FullRescan { root: dir.clone() }]);
        // Within cooldown: quiet, no phantom deletions.
        assert!(session.tick(1_000).is_none());
        assert!(session.tick(1_100).is_none());
        // After cooldown: periodic rescan resumes.
        assert!(session.tick(11_000).is_none());
        let changes = session.tick(11_100).expect("cooldown rescan");
        assert_eq!(changes, vec![Change::FullRescan { root: dir.clone() }]);
        assert!(session.stats().truncated_snapshots >= 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_folder_drops_its_queued_changes() {
        let dir = temp_dir("close");
        let other = temp_dir("close-other");
        fs::write(dir.join("a.txt"), b"a").unwrap();
        let mut session = polling_session();
        session.set_open_folders(&[dir.clone(), other.clone()], 0);
        assert!(session.tick(0).is_none());
        fs::write(dir.join("b.txt"), b"b").unwrap();
        assert!(session.tick(1_000).is_none(), "queued, debouncing");
        // Folder closed before the debounce elapsed: its queued
        // detail is dropped, not applied to a closed tab.
        session.set_open_folders(&[other.clone()], 1_050);
        assert!(session.tick(1_200).is_none());
        assert_eq!(session.open_folders(), vec![other.clone()]);
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&other);
    }

    #[test]
    fn poll_interval_backs_off_for_huge_folders() {
        let mut session = polling_session();
        assert_eq!(session.effective_poll_interval_ms(), 500);
        session.last_poll_entries = 5_000;
        assert_eq!(session.effective_poll_interval_ms(), 1_000);
        session.last_poll_entries = 20_000;
        assert_eq!(session.effective_poll_interval_ms(), 2_000);
        session.last_poll_entries = 100_000;
        assert_eq!(session.effective_poll_interval_ms(), 4_000);
    }

    #[test]
    fn disabled_session_never_emits() {
        let dir = temp_dir("disabled");
        let mut session = WatchSession::with_options(WatchSessionOptions {
            enabled: false,
            ..Default::default()
        });
        assert_eq!(session.mode(), WatchMode::Disabled);
        session.set_open_folders(&[dir.clone()], 0);
        fs::write(dir.join("a.txt"), b"a").unwrap();
        assert!(session.tick(10_000).is_none());
        assert!(session.flush().is_empty());
        assert!(session.status_label().contains("disabled"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn native_session_end_to_end_inotify() {
        let dir = temp_dir("native");
        fs::write(dir.join("before.txt"), b"before").unwrap();
        let mut session = WatchSession::with_options(WatchSessionOptions {
            debounce_ms: 50,
            max_delay_ms: 500,
            ..Default::default()
        });
        if session.mode() != WatchMode::Native {
            // inotify unavailable in this sandbox: the honest
            // fallback is the behavior under test elsewhere.
            assert_eq!(session.mode(), WatchMode::Polling);
            assert!(session.fallback_reason().is_some());
            let _ = fs::remove_dir_all(&dir);
            return;
        }
        session.set_open_folders(&[dir.clone()], 0);
        assert!(session.tick(0).is_none());
        fs::write(dir.join("created.txt"), b"new").unwrap();
        fs::rename(dir.join("before.txt"), dir.join("after.txt")).unwrap();

        // Drive ticks with a synthetic clock, sleeping briefly
        // so inotify delivery lands; debounce is 50ms of
        // synthetic time, advanced per iteration.
        let mut batch = None;
        for i in 1..=40u64 {
            std::thread::sleep(Duration::from_millis(25));
            if let Some(changes) = session.tick(i * 50) {
                batch = Some(changes);
                break;
            }
        }
        let changes = batch.expect("native batch within 1s");
        assert!(
            changes.iter().any(|c| c.path() == dir.join("created.txt")),
            "created file in batch: {changes:?}"
        );
        assert!(
            changes.contains(&Change::Renamed {
                from: dir.join("before.txt"),
                to: dir.join("after.txt"),
                is_dir: false
            }),
            "cookie-paired rename in batch: {changes:?}"
        );
        assert!(session.stats().native_events > 0);
        assert!(session.status_label().contains("inotify"));
        let _ = fs::remove_dir_all(&dir);
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn native_missing_folder_does_not_degrade_and_recovers() {
        let dir = temp_dir("native-missing");
        let missing = dir.join("not-yet");
        let mut session = WatchSession::with_options(WatchSessionOptions {
            debounce_ms: 50,
            max_delay_ms: 500,
            poll_interval_ms: 100,
            ..Default::default()
        });
        if session.mode() != WatchMode::Native {
            let _ = fs::remove_dir_all(&dir);
            return;
        }
        session.set_open_folders(&[missing.clone()], 0);
        assert_eq!(
            session.mode(),
            WatchMode::Native,
            "missing folder must not degrade the session"
        );
        assert!(session.tick(0).is_none());
        // Folder appears later: retry watches it and rescans.
        fs::create_dir_all(&missing).unwrap();
        fs::write(missing.join("a.txt"), b"a").unwrap();
        assert!(session.tick(200).is_none(), "rescan queued, debouncing");
        let changes = session.tick(300).expect("recovery rescan");
        assert!(changes.contains(&Change::FullRescan {
            root: missing.clone()
        }));
        assert_eq!(session.mode(), WatchMode::Native);
        let _ = fs::remove_dir_all(&dir);
    }
}
