//! Watch-event coalescing, refresh planning, and polling fallback.
//!
//! Why this module exists: [`crate::watch`] delivers raw platform
//! events (Linux inotify today; `Unsupported` elsewhere) and
//! [`crate::index`] / the Explorer view each need *decisions*, not
//! raw events. A single save from an editor can produce
//! create-temp / write / close / rename-over / chmod storms; a
//! `git checkout` can produce tens of thousands of events. Feeding
//! those verbatim into a view reload or an index update is both
//! slow and flickery, and on platforms without a native watcher
//! there was no fallback at all.
//!
//! This module is the missing middle layer, platform-independent
//! and dependency-free:
//!
//! 1. [`Coalescer`] — bounded, debounced folding of raw events
//!    into semantic [`Change`]s: create+delete cancel out,
//!    modify storms collapse to one content change, metadata-only
//!    churn stays metadata, rename halves pair by cookie (and
//!    unpaired halves degrade honestly to delete/create), an
//!    overflow or self-move/delete escalates to a full rescan
//!    instead of pretending the event stream is complete.
//! 2. [`plan_refresh`] — turns a batch of changes plus the
//!    currently-open folders and index roots into a
//!    [`RefreshPlan`]: which open folders actually need reloading
//!    (ancestor/descendant aware), which index roots need an
//!    incremental update vs a full refresh, which files need
//!    content re-tokenization, and which selected paths vanished
//!    (so the view can move selection instead of leaving it
//!    dangling). Nothing outside the affected subtrees is touched.
//! 3. [`diff_snapshots`] — the polling fallback for platforms
//!    without a native watcher (Windows/macOS until
//!    ReadDirectoryChangesW/FSEvents land): diff two bounded
//!    directory snapshots into the same [`Change`] vocabulary, so
//!    the rest of the pipeline is identical. Honest limits:
//!    polling sees net state only (a create+delete between polls
//!    is invisible; a rename looks like delete+create unless the
//!    caller supplies stable file ids, in which case renames are
//!    paired by id).
//!
//! All inputs are bounded: a hostile or runaway event source
//! cannot grow memory without limit — past the cap the coalescer
//! drops detail and escalates to `FullRescan`, which is always a
//! correct (if slower) answer. No telemetry, no threads, no I/O:
//! the caller owns the clock (`now_ms` is injected) and the
//! watcher, which keeps this layer deterministic and testable.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// Hard cap on distinct paths tracked in one coalescing window.
/// Past this, detail is dropped and the batch escalates to a full
/// rescan (correct, bounded) rather than growing without limit.
pub const MAX_TRACKED_PATHS: usize = 50_000;
/// Hard cap on entries accepted from one polling snapshot side.
pub const MAX_SNAPSHOT_ENTRIES: usize = 200_000;
/// Default quiet period before a batch is ready to drain.
pub const DEFAULT_DEBOUNCE_MS: u64 = 150;
/// Default ceiling on how long a continuous event storm may delay
/// a drain (starvation guard: a busy tree must still refresh).
pub const DEFAULT_MAX_DELAY_MS: u64 = 2_000;

/// Raw event kinds, mirroring `crate::watch::WatchKind` so the
/// adapter in `watch.rs` is a mechanical match. Kept as a local
/// enum so this module has no intra-crate coupling beyond paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RawKind {
    Created,
    Modified,
    Metadata,
    Deleted,
    MovedFrom,
    MovedTo,
    ClosedWrite,
    Opened,
    SelfDeleted,
    SelfMoved,
    Overflow,
    Other,
}

/// One raw watcher event (adapter output / polling input shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawEvent {
    pub kind: RawKind,
    pub path: PathBuf,
    pub is_dir: bool,
    /// Rename cookie pairing MovedFrom/MovedTo (0 = unpaired).
    pub cookie: u32,
}

impl RawEvent {
    pub fn new(kind: RawKind, path: impl Into<PathBuf>, is_dir: bool) -> Self {
        Self {
            kind,
            path: path.into(),
            is_dir,
            cookie: 0,
        }
    }
    pub fn with_cookie(mut self, cookie: u32) -> Self {
        self.cookie = cookie;
        self
    }
}

/// Semantic change after coalescing. This is the vocabulary the
/// Explorer view and the persistent index consume.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Change {
    /// Path appeared (was not present at window start).
    Created { path: PathBuf, is_dir: bool },
    /// File contents changed (write/close-write). Directories
    /// never get this; their child changes speak for themselves.
    ContentModified { path: PathBuf },
    /// Metadata only (chmod/attrib/timestamps), contents intact.
    MetadataModified { path: PathBuf, is_dir: bool },
    /// Path disappeared (was present at window start).
    Deleted { path: PathBuf, is_dir: bool },
    /// Paired rename/move within the watched set.
    Renamed {
        from: PathBuf,
        to: PathBuf,
        is_dir: bool,
    },
    /// The event stream cannot be trusted to be complete
    /// (overflow, watched root itself moved/deleted, cap hit).
    /// Consumers must rescan `root` instead of applying deltas.
    FullRescan { root: PathBuf },
}

impl Change {
    /// Primary path used for sorting/dedup diagnostics.
    pub fn path(&self) -> &Path {
        match self {
            Change::Created { path, .. }
            | Change::ContentModified { path }
            | Change::MetadataModified { path, .. }
            | Change::Deleted { path, .. } => path,
            Change::Renamed { to, .. } => to,
            Change::FullRescan { root } => root,
        }
    }
    /// True when directory structure changed (affects folder
    /// listings, folder sizes, and index structure), as opposed
    /// to an in-place content/metadata edit.
    pub fn is_structural(&self) -> bool {
        matches!(
            self,
            Change::Created { .. }
                | Change::Deleted { .. }
                | Change::Renamed { .. }
                | Change::FullRescan { .. }
        )
    }
}

/// Counters for honest status reporting ("12,431 events folded
/// into 38 changes; 1 overflow forced a rescan").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CoalesceStats {
    pub raw_events: u64,
    pub ignored_events: u64,
    pub batches_drained: u64,
    pub changes_emitted: u64,
    pub overflows: u64,
    pub cap_escalations: u64,
    pub unpaired_moves: u64,
}

/// Per-path state inside one window. `existed_at_start` is
/// tri-state: known-present (delete/metadata seen first, or the
/// caller seeded it), known-absent (create seen first), or
/// unknown (modify seen first — assume present, the common case
/// for an editor saving an existing file).
#[derive(Debug, Clone, Copy, Default)]
struct PathState {
    is_dir: bool,
    created: bool,
    deleted: bool,
    content: bool,
    metadata: bool,
}

/// Bounded debouncing coalescer. Feed raw events with
/// [`Coalescer::push`]; poll [`Coalescer::drain_ready`] from the
/// UI tick; [`Coalescer::flush`] forces a drain (window close,
/// explicit refresh).
#[derive(Debug)]
pub struct Coalescer {
    debounce_ms: u64,
    max_delay_ms: u64,
    max_paths: usize,
    states: BTreeMap<PathBuf, PathState>,
    /// Pending MovedFrom halves awaiting their cookie pair.
    pending_from: HashMap<u32, (PathBuf, bool)>,
    /// Completed renames in this window (from, to, is_dir).
    renames: Vec<(PathBuf, PathBuf, bool)>,
    /// Roots that escalated to full rescan this window.
    rescan_roots: BTreeSet<PathBuf>,
    first_event_ms: Option<u64>,
    last_event_ms: u64,
    stats: CoalesceStats,
}

impl Default for Coalescer {
    fn default() -> Self {
        Self::new(DEFAULT_DEBOUNCE_MS, DEFAULT_MAX_DELAY_MS)
    }
}

impl Coalescer {
    pub fn new(debounce_ms: u64, max_delay_ms: u64) -> Self {
        Self::with_cap(debounce_ms, max_delay_ms, MAX_TRACKED_PATHS)
    }

    pub fn with_cap(debounce_ms: u64, max_delay_ms: u64, max_paths: usize) -> Self {
        Self {
            debounce_ms,
            // A max delay below the debounce would make the
            // quiet-period rule unreachable; clamp, don't panic.
            max_delay_ms: max_delay_ms.max(debounce_ms),
            max_paths: max_paths.max(1),
            states: BTreeMap::new(),
            pending_from: HashMap::new(),
            renames: Vec::new(),
            rescan_roots: BTreeSet::new(),
            first_event_ms: None,
            last_event_ms: 0,
            stats: CoalesceStats::default(),
        }
    }

    pub fn stats(&self) -> CoalesceStats {
        self.stats
    }

    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
            && self.pending_from.is_empty()
            && self.renames.is_empty()
            && self.rescan_roots.is_empty()
    }

    /// True when the quiet period elapsed, or the starvation
    /// ceiling was hit during a continuous storm.
    pub fn ready(&self, now_ms: u64) -> bool {
        let Some(first) = self.first_event_ms else {
            return false;
        };
        if self.is_empty() {
            return false;
        }
        now_ms.saturating_sub(self.last_event_ms) >= self.debounce_ms
            || now_ms.saturating_sub(first) >= self.max_delay_ms
    }

    fn note_event(&mut self, now_ms: u64) {
        if self.first_event_ms.is_none() {
            self.first_event_ms = Some(now_ms);
        }
        self.last_event_ms = self.last_event_ms.max(now_ms);
    }

    fn escalate(&mut self, root: PathBuf) {
        // Detail under an escalated root is worthless: the
        // consumer rescans it wholesale. Drop it to stay bounded.
        self.states.retain(|p, _| !p.starts_with(&root));
        self.renames
            .retain(|(from, to, _)| !from.starts_with(&root) && !to.starts_with(&root));
        self.pending_from.retain(|_, (p, _)| !p.starts_with(&root));
        // Keep only the shallowest roots.
        if self.rescan_roots.iter().any(|r| root.starts_with(r)) {
            return;
        }
        self.rescan_roots.retain(|r| !r.starts_with(&root));
        self.rescan_roots.insert(root);
    }

    fn state_for(&mut self, path: &Path, is_dir: bool) -> Option<&mut PathState> {
        if self.rescan_roots.iter().any(|r| path.starts_with(r)) {
            return None; // already covered by a rescan
        }
        if !self.states.contains_key(path) && self.states.len() >= self.max_paths {
            self.stats.cap_escalations += 1;
            let root = path
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| path.to_path_buf());
            self.escalate(root);
            return None;
        }
        let st = self.states.entry(path.to_path_buf()).or_default();
        st.is_dir = is_dir;
        Some(st)
    }

    /// Feed one raw event. `now_ms` is a monotonic millisecond
    /// clock owned by the caller (injected for determinism).
    pub fn push(&mut self, now_ms: u64, ev: RawEvent) {
        self.stats.raw_events += 1;
        match ev.kind {
            RawKind::Opened | RawKind::Other => {
                // Opens are noise for refresh purposes; counting
                // them keeps the status line honest.
                self.stats.ignored_events += 1;
                return;
            }
            RawKind::Overflow => {
                self.stats.overflows += 1;
                self.note_event(now_ms);
                self.escalate(ev.path);
                return;
            }
            RawKind::SelfDeleted | RawKind::SelfMoved => {
                // The watched root itself went away/moved: no
                // delta stream can describe the new state.
                self.note_event(now_ms);
                self.escalate(ev.path);
                return;
            }
            RawKind::MovedFrom if ev.cookie != 0 => {
                self.note_event(now_ms);
                if self.rescan_roots.iter().any(|r| ev.path.starts_with(r)) {
                    return;
                }
                // A second MovedFrom reusing a cookie replaces
                // the first, which degrades to a plain delete.
                if let Some((old_path, old_dir)) =
                    self.pending_from.insert(ev.cookie, (ev.path, ev.is_dir))
                {
                    self.stats.unpaired_moves += 1;
                    self.apply_delete(&old_path, old_dir);
                }
                return;
            }
            RawKind::MovedTo if ev.cookie != 0 => {
                self.note_event(now_ms);
                match self.pending_from.remove(&ev.cookie) {
                    Some((from, is_dir)) => {
                        if from != ev.path {
                            self.renames.push((from, ev.path, is_dir || ev.is_dir));
                        }
                        // from == to: rename onto itself, no change.
                    }
                    None => {
                        // Moved in from outside the watched set.
                        self.stats.unpaired_moves += 1;
                        self.apply_create(&ev.path, ev.is_dir);
                    }
                }
                return;
            }
            RawKind::MovedFrom => {
                self.note_event(now_ms);
                self.stats.unpaired_moves += 1;
                self.apply_delete(&ev.path, ev.is_dir);
            }
            RawKind::MovedTo | RawKind::Created => {
                self.note_event(now_ms);
                self.apply_create(&ev.path, ev.is_dir);
            }
            RawKind::Deleted => {
                self.note_event(now_ms);
                self.apply_delete(&ev.path, ev.is_dir);
            }
            RawKind::Modified | RawKind::ClosedWrite => {
                self.note_event(now_ms);
                if ev.is_dir {
                    // Directory "modified" is a child-structure
                    // hint already covered by child events; treat
                    // as metadata so folder mtime still refreshes.
                    if let Some(st) = self.state_for(&ev.path, true) {
                        st.metadata = true;
                    }
                } else if let Some(st) = self.state_for(&ev.path, false) {
                    st.content = true;
                }
            }
            RawKind::Metadata => {
                self.note_event(now_ms);
                if let Some(st) = self.state_for(&ev.path, ev.is_dir) {
                    st.metadata = true;
                }
            }
        }
    }

    fn apply_create(&mut self, path: &Path, is_dir: bool) {
        if let Some(st) = self.state_for(path, is_dir) {
            if st.deleted && !st.created {
                // Deleted then recreated in one window (editor
                // atomic-save via unlink+create, log rotation):
                // net effect is a content change, not a
                // delete+create pair that would churn selection.
                st.deleted = false;
                st.content = !is_dir;
                st.metadata = true;
            } else {
                st.created = true;
            }
        }
    }

    fn apply_delete(&mut self, path: &Path, is_dir: bool) {
        // Deleting a directory deletes its tracked subtree too:
        // child states under it must not emit phantom changes.
        if is_dir {
            let prefix = path.to_path_buf();
            self.states
                .retain(|p, _| p == &prefix || !p.starts_with(&prefix));
            self.renames
                .retain(|(from, to, _)| !from.starts_with(&prefix) && !to.starts_with(&prefix));
        }
        if let Some(st) = self.state_for(path, is_dir) {
            if st.created && !st.deleted {
                // Created and deleted inside one window (temp
                // files): net nothing. Erase the state entirely
                // unless it also carried metadata we must keep —
                // it cannot: the file is gone.
                self.states.remove(path);
            } else {
                st.deleted = true;
                st.content = false;
                st.metadata = false;
            }
        }
    }

    /// Drain if [`Coalescer::ready`]; otherwise return `None`
    /// and keep accumulating.
    pub fn drain_ready(&mut self, now_ms: u64) -> Option<Vec<Change>> {
        if self.ready(now_ms) {
            Some(self.flush())
        } else {
            None
        }
    }

    /// Force-drain the current window into sorted semantic
    /// changes. Unpaired MovedFrom halves degrade to deletes at
    /// drain time (their pair may still arrive within the
    /// window, which is exactly what the debounce is for).
    pub fn flush(&mut self) -> Vec<Change> {
        let mut out: Vec<Change> = Vec::new();
        for root in std::mem::take(&mut self.rescan_roots) {
            out.push(Change::FullRescan { root });
        }
        let pending: Vec<(PathBuf, bool)> = self.pending_from.drain().map(|(_, v)| v).collect();
        for (path, is_dir) in pending {
            self.stats.unpaired_moves += 1;
            self.apply_delete(&path, is_dir);
        }
        for (from, to, is_dir) in std::mem::take(&mut self.renames) {
            // A rename whose target was then deleted in-window
            // is a delete of the source; whose source-side state
            // was a fresh create is a create at the target.
            let target_deleted = self
                .states
                .get(&to)
                .map(|s| s.deleted && !s.created)
                .unwrap_or(false);
            let source_created = self
                .states
                .get(&from)
                .map(|s| s.created && !s.deleted)
                .unwrap_or(false);
            if target_deleted {
                self.states.remove(&to);
                out.push(Change::Deleted { path: from, is_dir });
            } else if source_created {
                self.states.remove(&from);
                out.push(Change::Created { path: to, is_dir });
            } else {
                // Content edits after the rename ride along as a
                // separate ContentModified at the new path.
                if let Some(st) = self.states.remove(&to) {
                    if st.content && !is_dir {
                        out.push(Change::ContentModified { path: to.clone() });
                    }
                }
                self.states.remove(&from);
                out.push(Change::Renamed { from, to, is_dir });
            }
        }
        for (path, st) in std::mem::take(&mut self.states) {
            if st.deleted {
                out.push(Change::Deleted {
                    path,
                    is_dir: st.is_dir,
                });
            } else if st.created {
                out.push(Change::Created {
                    path: path.clone(),
                    is_dir: st.is_dir,
                });
                if st.content && !st.is_dir {
                    out.push(Change::ContentModified { path });
                }
            } else if st.content {
                out.push(Change::ContentModified { path });
            } else if st.metadata {
                out.push(Change::MetadataModified {
                    path,
                    is_dir: st.is_dir,
                });
            }
            // A state with no flags (e.g. only an ignored event
            // touched it) emits nothing.
        }
        out.sort();
        out.dedup();
        self.first_event_ms = None;
        self.stats.batches_drained += 1;
        self.stats.changes_emitted += out.len() as u64;
        out
    }
}

// ---------------------------------------------------------------------
// Refresh planning
// ---------------------------------------------------------------------

/// What the Explorer view + persistent index should do with one
/// coalesced batch. All sets are sorted and deduplicated; empty
/// means "do nothing", which is the common case for background
/// churn outside the open folders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RefreshPlan {
    /// Open folders whose listing must reload: a structural
    /// change happened directly inside them, or an ancestor was
    /// renamed/deleted/rescanned (the folder itself may be gone;
    /// the view decides navigation, we only flag it).
    pub reload_folders: BTreeSet<PathBuf>,
    /// Open folders with only in-place edits inside: update rows
    /// in place (size/date) without a full listing reload, so
    /// scroll/selection/edit state survives a save.
    pub update_rows_in: BTreeSet<PathBuf>,
    /// Index roots needing `FileIndex::update` (incremental,
    /// mtime-pruned): structural change under the root.
    pub index_incremental: BTreeSet<PathBuf>,
    /// Index roots needing `FileIndex::refresh` (full re-crawl):
    /// a rescan escalation under the root, or in-place content
    /// edits the incremental path is documented to miss.
    pub index_full_refresh: BTreeSet<PathBuf>,
    /// Files whose content tokens must be re-extracted.
    pub content_reindex: BTreeSet<PathBuf>,
    /// Selected paths that no longer exist at their old location
    /// (deleted, or renamed away — `renamed_selection` carries
    /// the follow target for the latter).
    pub vanished_selection: BTreeSet<PathBuf>,
    /// Selection follow-map for renames: old -> new, so selection
    /// tracks the file instead of vanishing.
    pub renamed_selection: BTreeMap<PathBuf, PathBuf>,
    /// True when any FullRescan was in the batch.
    pub had_rescan: bool,
}

impl RefreshPlan {
    pub fn is_noop(&self) -> bool {
        self.reload_folders.is_empty()
            && self.update_rows_in.is_empty()
            && self.index_incremental.is_empty()
            && self.index_full_refresh.is_empty()
            && self.content_reindex.is_empty()
            && self.vanished_selection.is_empty()
            && self.renamed_selection.is_empty()
    }
}

fn parent_of(path: &Path) -> PathBuf {
    path.parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| path.to_path_buf())
}

/// Plan refresh work for one coalesced batch.
///
/// - `open_folders`: folders currently shown (tabs/panes).
/// - `index_roots`: roots of the persistent search index.
/// - `selection`: currently selected paths (any folder).
///
/// Rules, deliberately conservative in the safe direction
/// (extra reload beats stale listing; extra index work beats
/// wrong search results):
/// - Structural change directly inside an open folder reloads
///   it; structural change in a *descendant* only updates rows
///   (folder size changed) unless the descendant is itself open.
/// - Rename/delete of an open folder or its ancestor reloads
///   (flags) that folder; the view handles navigation.
/// - Content edit inside an open folder updates rows in place.
/// - Any structural change under an index root schedules an
///   incremental update; a rescan escalation, or a pure
///   in-place content edit (the incremental path's documented
///   blind spot), schedules a full refresh of that root —
///   unless the caller re-tokenizes `content_reindex` itself,
///   in which case it may downgrade. We still schedule it:
///   correctness first, the index layer may coalesce further.
/// - Changes outside every open folder and index root plan
///   nothing except selection bookkeeping.
pub fn plan_refresh(
    changes: &[Change],
    open_folders: &[PathBuf],
    index_roots: &[PathBuf],
    selection: &[PathBuf],
) -> RefreshPlan {
    let mut plan = RefreshPlan::default();
    let selected: BTreeSet<&Path> = selection.iter().map(|p| p.as_path()).collect();

    for change in changes {
        match change {
            Change::FullRescan { root } => {
                plan.had_rescan = true;
                for folder in open_folders {
                    if folder.starts_with(root) || root.starts_with(folder) {
                        plan.reload_folders.insert(folder.clone());
                    }
                }
                for idx in index_roots {
                    if idx.starts_with(root) || root.starts_with(idx) {
                        plan.index_full_refresh.insert(idx.clone());
                    }
                }
                for sel in &selected {
                    if sel.starts_with(root) {
                        plan.vanished_selection.insert(sel.to_path_buf());
                    }
                }
            }
            Change::Created { path, .. } | Change::Deleted { path, .. } => {
                let parent = parent_of(path);
                for folder in open_folders {
                    if &parent == folder || folder.starts_with(path) {
                        plan.reload_folders.insert(folder.clone());
                    } else if path.starts_with(folder) {
                        plan.update_rows_in.insert(folder.clone());
                    }
                }
                for idx in index_roots {
                    if path.starts_with(idx) {
                        plan.index_incremental.insert(idx.clone());
                    }
                }
                if matches!(change, Change::Deleted { .. }) {
                    for sel in &selected {
                        if sel.starts_with(path) {
                            plan.vanished_selection.insert(sel.to_path_buf());
                        }
                    }
                }
            }
            Change::Renamed { from, to, .. } => {
                for endpoint in [from, to] {
                    let parent = parent_of(endpoint);
                    for folder in open_folders {
                        if &parent == folder || folder.starts_with(endpoint) {
                            plan.reload_folders.insert(folder.clone());
                        } else if endpoint.starts_with(folder) {
                            plan.update_rows_in.insert(folder.clone());
                        }
                    }
                    for idx in index_roots {
                        if endpoint.starts_with(idx) {
                            plan.index_incremental.insert(idx.clone());
                        }
                    }
                }
                for sel in &selected {
                    if let Ok(rest) = sel.strip_prefix(from) {
                        let followed = if rest.as_os_str().is_empty() {
                            to.clone()
                        } else {
                            to.join(rest)
                        };
                        plan.renamed_selection.insert(sel.to_path_buf(), followed);
                    }
                }
            }
            Change::ContentModified { path } => {
                let parent = parent_of(path);
                for folder in open_folders {
                    if &parent == folder {
                        plan.update_rows_in.insert(folder.clone());
                    }
                }
                plan.content_reindex.insert(path.clone());
                for idx in index_roots {
                    if path.starts_with(idx) {
                        plan.index_full_refresh.insert(idx.clone());
                    }
                }
            }
            Change::MetadataModified { path, .. } => {
                let parent = parent_of(path);
                for folder in open_folders {
                    if &parent == folder {
                        plan.update_rows_in.insert(folder.clone());
                    }
                }
                // Metadata (mtime) is exactly what the
                // incremental index keys on; no full refresh.
                for idx in index_roots {
                    if path.starts_with(idx) {
                        plan.index_incremental.insert(idx.clone());
                    }
                }
            }
        }
    }
    // A folder scheduled for reload does not also need row
    // updates; a root scheduled for full refresh does not also
    // need incremental. Keep the plan minimal and unambiguous.
    plan.update_rows_in
        .retain(|f| !plan.reload_folders.contains(f));
    plan.index_incremental
        .retain(|r| !plan.index_full_refresh.contains(r));
    // A selection that followed a rename did not vanish.
    plan.vanished_selection
        .retain(|s| !plan.renamed_selection.contains_key(s));
    plan
}

// ---------------------------------------------------------------------
// Polling fallback (platforms without a native watcher yet)
// ---------------------------------------------------------------------

/// One entry of a polling snapshot. `file_id` is a stable
/// identity when the platform provides one (Unix inode, Windows
/// file index); 0 means unknown, and renames then honestly
/// degrade to delete+create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotEntry {
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified_unix: i64,
    pub modified_nanos: u32,
    pub file_id: u64,
}

/// Result of diffing two snapshots, with truncation honesty:
/// if either side exceeded [`MAX_SNAPSHOT_ENTRIES`], `truncated`
/// is set and the caller must treat the diff as partial (a
/// rescan of the root is the safe response).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotDiff {
    pub changes: Vec<Change>,
    pub truncated: bool,
}

/// Diff `before` -> `after` into semantic changes.
///
/// - Same path, size or mtime changed: `ContentModified`
///   (files) / `MetadataModified` (dirs).
/// - Same `file_id` (non-zero) at a new path: `Renamed`,
///   plus `ContentModified` if it also changed.
/// - Vanished path: `Deleted`; new path: `Created`.
/// - A path whose kind flipped file<->dir: `Deleted` +
///   `Created` (never a fake modify).
///
/// Bounded: inputs past the cap are truncated deterministically
/// (sorted by path first, so truncation is stable) and flagged.
pub fn diff_snapshots(before: &[SnapshotEntry], after: &[SnapshotEntry]) -> SnapshotDiff {
    let truncated = before.len() > MAX_SNAPSHOT_ENTRIES || after.len() > MAX_SNAPSHOT_ENTRIES;
    let mut before_sorted: Vec<&SnapshotEntry> = before.iter().collect();
    let mut after_sorted: Vec<&SnapshotEntry> = after.iter().collect();
    before_sorted.sort_by(|a, b| a.path.cmp(&b.path));
    after_sorted.sort_by(|a, b| a.path.cmp(&b.path));
    before_sorted.truncate(MAX_SNAPSHOT_ENTRIES);
    after_sorted.truncate(MAX_SNAPSHOT_ENTRIES);

    let before_by_path: HashMap<&Path, &SnapshotEntry> = before_sorted
        .iter()
        .map(|e| (e.path.as_path(), *e))
        .collect();
    let after_by_path: HashMap<&Path, &SnapshotEntry> = after_sorted
        .iter()
        .map(|e| (e.path.as_path(), *e))
        .collect();
    // file_id -> before entry, only for ids unique on both sides
    // (hardlinks share an id; pairing those would invent renames).
    let mut before_ids: HashMap<u64, &SnapshotEntry> = HashMap::new();
    let mut dup_ids: BTreeSet<u64> = BTreeSet::new();
    for e in &before_sorted {
        if e.file_id != 0 && before_ids.insert(e.file_id, e).is_some() {
            dup_ids.insert(e.file_id);
        }
    }
    let mut after_id_count: HashMap<u64, usize> = HashMap::new();
    for e in &after_sorted {
        if e.file_id != 0 {
            *after_id_count.entry(e.file_id).or_default() += 1;
        }
    }

    let mut changes: Vec<Change> = Vec::new();
    let mut consumed_before: BTreeSet<&Path> = BTreeSet::new();

    for entry in &after_sorted {
        match before_by_path.get(entry.path.as_path()) {
            Some(old) if old.is_dir == entry.is_dir => {
                consumed_before.insert(old.path.as_path());
                let changed = old.size != entry.size
                    || old.modified_unix != entry.modified_unix
                    || old.modified_nanos != entry.modified_nanos;
                if changed {
                    if entry.is_dir {
                        changes.push(Change::MetadataModified {
                            path: entry.path.clone(),
                            is_dir: true,
                        });
                    } else {
                        changes.push(Change::ContentModified {
                            path: entry.path.clone(),
                        });
                    }
                }
            }
            Some(old) => {
                // Kind flip at the same path.
                consumed_before.insert(old.path.as_path());
                changes.push(Change::Deleted {
                    path: entry.path.clone(),
                    is_dir: old.is_dir,
                });
                changes.push(Change::Created {
                    path: entry.path.clone(),
                    is_dir: entry.is_dir,
                });
            }
            None => {
                let rename_from = if entry.file_id != 0
                    && !dup_ids.contains(&entry.file_id)
                    && after_id_count.get(&entry.file_id) == Some(&1)
                {
                    before_ids.get(&entry.file_id).copied().filter(|old| {
                        !after_by_path.contains_key(old.path.as_path())
                            && old.is_dir == entry.is_dir
                    })
                } else {
                    None
                };
                match rename_from {
                    Some(old) => {
                        consumed_before.insert(old.path.as_path());
                        changes.push(Change::Renamed {
                            from: old.path.clone(),
                            to: entry.path.clone(),
                            is_dir: entry.is_dir,
                        });
                        if !entry.is_dir
                            && (old.size != entry.size
                                || old.modified_unix != entry.modified_unix
                                || old.modified_nanos != entry.modified_nanos)
                        {
                            changes.push(Change::ContentModified {
                                path: entry.path.clone(),
                            });
                        }
                    }
                    None => changes.push(Change::Created {
                        path: entry.path.clone(),
                        is_dir: entry.is_dir,
                    }),
                }
            }
        }
    }
    for old in &before_sorted {
        if !consumed_before.contains(old.path.as_path())
            && !after_by_path.contains_key(old.path.as_path())
        {
            changes.push(Change::Deleted {
                path: old.path.clone(),
                is_dir: old.is_dir,
            });
        }
    }
    changes.sort();
    changes.dedup();
    SnapshotDiff { changes, truncated }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(kind: RawKind, path: &str) -> RawEvent {
        RawEvent::new(kind, path, false)
    }
    fn dir_ev(kind: RawKind, path: &str) -> RawEvent {
        RawEvent::new(kind, path, true)
    }
    fn snap(path: &str, size: u64, mtime: i64, id: u64) -> SnapshotEntry {
        SnapshotEntry {
            path: PathBuf::from(path),
            is_dir: false,
            size,
            modified_unix: mtime,
            modified_nanos: 0,
            file_id: id,
        }
    }

    #[test]
    fn modify_storm_collapses_to_one_content_change() {
        let mut c = Coalescer::default();
        for i in 0..500 {
            c.push(i, ev(RawKind::Modified, "/home/u/doc.txt"));
            c.push(i, ev(RawKind::Metadata, "/home/u/doc.txt"));
        }
        c.push(500, ev(RawKind::ClosedWrite, "/home/u/doc.txt"));
        let out = c.flush();
        assert_eq!(
            out,
            vec![Change::ContentModified {
                path: PathBuf::from("/home/u/doc.txt")
            }]
        );
        assert_eq!(c.stats().raw_events, 1001);
    }

    #[test]
    fn temp_create_delete_cancels_out() {
        let mut c = Coalescer::default();
        c.push(0, ev(RawKind::Created, "/tmp/.save-123"));
        c.push(1, ev(RawKind::Modified, "/tmp/.save-123"));
        c.push(2, ev(RawKind::Deleted, "/tmp/.save-123"));
        assert!(c.flush().is_empty());
    }

    #[test]
    fn delete_then_recreate_is_content_change_not_churn() {
        let mut c = Coalescer::default();
        c.push(0, ev(RawKind::Deleted, "/var/log/app.log"));
        c.push(1, ev(RawKind::Created, "/var/log/app.log"));
        assert_eq!(
            c.flush(),
            vec![Change::ContentModified {
                path: PathBuf::from("/var/log/app.log")
            }]
        );
    }

    #[test]
    fn create_then_write_reports_created_and_content() {
        let mut c = Coalescer::default();
        c.push(0, ev(RawKind::Created, "/home/u/new.txt"));
        c.push(1, ev(RawKind::Modified, "/home/u/new.txt"));
        let out = c.flush();
        assert!(out.contains(&Change::Created {
            path: PathBuf::from("/home/u/new.txt"),
            is_dir: false
        }));
        assert!(out.contains(&Change::ContentModified {
            path: PathBuf::from("/home/u/new.txt")
        }));
    }

    #[test]
    fn metadata_only_stays_metadata() {
        let mut c = Coalescer::default();
        c.push(0, ev(RawKind::Metadata, "/home/u/run.sh"));
        assert_eq!(
            c.flush(),
            vec![Change::MetadataModified {
                path: PathBuf::from("/home/u/run.sh"),
                is_dir: false
            }]
        );
    }

    #[test]
    fn rename_pairs_by_cookie_and_carries_later_edit() {
        let mut c = Coalescer::default();
        c.push(0, ev(RawKind::MovedFrom, "/a/old.txt").with_cookie(7));
        c.push(1, ev(RawKind::MovedTo, "/a/new.txt").with_cookie(7));
        c.push(2, ev(RawKind::Modified, "/a/new.txt"));
        let out = c.flush();
        assert!(out.contains(&Change::Renamed {
            from: PathBuf::from("/a/old.txt"),
            to: PathBuf::from("/a/new.txt"),
            is_dir: false
        }));
        assert!(out.contains(&Change::ContentModified {
            path: PathBuf::from("/a/new.txt")
        }));
        assert_eq!(c.stats().unpaired_moves, 0);
    }

    #[test]
    fn unpaired_move_halves_degrade_honestly() {
        let mut c = Coalescer::default();
        c.push(0, ev(RawKind::MovedFrom, "/a/gone.txt").with_cookie(1));
        c.push(1, ev(RawKind::MovedTo, "/a/arrived.txt").with_cookie(2));
        let out = c.flush();
        assert!(out.contains(&Change::Deleted {
            path: PathBuf::from("/a/gone.txt"),
            is_dir: false
        }));
        assert!(out.contains(&Change::Created {
            path: PathBuf::from("/a/arrived.txt"),
            is_dir: false
        }));
        assert_eq!(c.stats().unpaired_moves, 2);
    }

    #[test]
    fn atomic_save_temp_rename_over_existing_is_rename() {
        // Editor pattern: write temp, rename temp over target.
        let mut c = Coalescer::default();
        c.push(0, ev(RawKind::Created, "/a/.doc.txt.tmp"));
        c.push(1, ev(RawKind::Modified, "/a/.doc.txt.tmp"));
        c.push(2, ev(RawKind::MovedFrom, "/a/.doc.txt.tmp").with_cookie(9));
        c.push(3, ev(RawKind::MovedTo, "/a/doc.txt").with_cookie(9));
        let out = c.flush();
        // Source was created in-window, so this is a create at
        // the target (content included via the create), never a
        // phantom delete of the old doc.
        assert!(out.contains(&Change::Created {
            path: PathBuf::from("/a/doc.txt"),
            is_dir: false
        }));
        assert!(!out.iter().any(|ch| matches!(ch, Change::Deleted { .. })));
    }

    #[test]
    fn overflow_escalates_and_swallows_detail_under_root() {
        let mut c = Coalescer::default();
        c.push(0, ev(RawKind::Modified, "/tree/a.txt"));
        c.push(1, dir_ev(RawKind::Overflow, "/tree"));
        c.push(2, ev(RawKind::Created, "/tree/b.txt"));
        c.push(3, ev(RawKind::Modified, "/elsewhere/c.txt"));
        let out = c.flush();
        assert!(out.contains(&Change::FullRescan {
            root: PathBuf::from("/tree")
        }));
        assert!(out.contains(&Change::ContentModified {
            path: PathBuf::from("/elsewhere/c.txt")
        }));
        assert_eq!(out.len(), 2);
        assert_eq!(c.stats().overflows, 1);
    }

    #[test]
    fn nested_rescans_keep_only_shallowest() {
        let mut c = Coalescer::default();
        c.push(0, dir_ev(RawKind::Overflow, "/tree/sub"));
        c.push(1, dir_ev(RawKind::SelfMoved, "/tree"));
        assert_eq!(
            c.flush(),
            vec![Change::FullRescan {
                root: PathBuf::from("/tree")
            }]
        );
    }

    #[test]
    fn deleting_directory_drops_tracked_children() {
        let mut c = Coalescer::default();
        c.push(0, ev(RawKind::Modified, "/d/sub/file.txt"));
        c.push(1, ev(RawKind::Created, "/d/new.txt"));
        c.push(2, dir_ev(RawKind::Deleted, "/d"));
        assert_eq!(
            c.flush(),
            vec![Change::Deleted {
                path: PathBuf::from("/d"),
                is_dir: true
            }]
        );
    }

    #[test]
    fn cap_escalates_instead_of_growing() {
        let mut c = Coalescer::with_cap(150, 2000, 3);
        for i in 0..10 {
            c.push(i, ev(RawKind::Created, &format!("/big/f{i}.txt")));
        }
        let out = c.flush();
        assert!(out.iter().any(|ch| matches!(ch, Change::FullRescan { .. })));
        assert!(c.stats().cap_escalations >= 1);
    }

    #[test]
    fn debounce_and_starvation_ceiling() {
        let mut c = Coalescer::new(150, 1000);
        c.push(0, ev(RawKind::Modified, "/a.txt"));
        assert!(c.drain_ready(100).is_none());
        assert!(c.drain_ready(150).is_some());
        // Continuous storm: events keep arriving, quiet period
        // never elapses, but the ceiling forces a drain.
        let mut c = Coalescer::new(150, 1000);
        for t in (0..1000).step_by(100) {
            c.push(t, ev(RawKind::Modified, "/a.txt"));
            assert!(c.drain_ready(t).is_none(), "drained early at {t}");
        }
        c.push(1000, ev(RawKind::Modified, "/a.txt"));
        assert!(c.drain_ready(1000).is_some());
    }

    #[test]
    fn opens_are_ignored_but_counted() {
        let mut c = Coalescer::default();
        c.push(0, ev(RawKind::Opened, "/a.txt"));
        assert!(c.is_empty());
        assert_eq!(c.stats().ignored_events, 1);
        assert!(c.flush().is_empty());
    }

    #[test]
    fn plan_reloads_only_affected_open_folders() {
        let changes = vec![
            Change::Created {
                path: PathBuf::from("/home/u/Downloads/new.zip"),
                is_dir: false,
            },
            Change::ContentModified {
                path: PathBuf::from("/home/u/Documents/report.md"),
            },
            Change::Created {
                path: PathBuf::from("/var/tmp/unrelated"),
                is_dir: false,
            },
        ];
        let open = vec![
            PathBuf::from("/home/u/Downloads"),
            PathBuf::from("/home/u/Documents"),
            PathBuf::from("/home/u/Pictures"),
        ];
        let roots = vec![PathBuf::from("/home/u")];
        let plan = plan_refresh(&changes, &open, &roots, &[]);
        assert!(plan
            .reload_folders
            .contains(&PathBuf::from("/home/u/Downloads")));
        assert!(!plan
            .reload_folders
            .contains(&PathBuf::from("/home/u/Pictures")));
        // In-place edit updates rows, does not reload listing.
        assert!(plan
            .update_rows_in
            .contains(&PathBuf::from("/home/u/Documents")));
        assert!(!plan
            .reload_folders
            .contains(&PathBuf::from("/home/u/Documents")));
        assert!(plan
            .content_reindex
            .contains(&PathBuf::from("/home/u/Documents/report.md")));
        // Content edit is the incremental index blind spot:
        // full refresh scheduled, incremental subsumed.
        assert!(plan.index_full_refresh.contains(&PathBuf::from("/home/u")));
        assert!(plan.index_incremental.is_empty());
    }

    #[test]
    fn plan_descendant_change_updates_ancestor_rows_only() {
        let changes = vec![Change::Created {
            path: PathBuf::from("/home/u/projects/deep/nested/file.rs"),
            is_dir: false,
        }];
        let open = vec![PathBuf::from("/home/u/projects")];
        let plan = plan_refresh(&changes, &open, &[], &[]);
        assert!(plan.reload_folders.is_empty());
        assert!(plan
            .update_rows_in
            .contains(&PathBuf::from("/home/u/projects")));
    }

    #[test]
    fn plan_selection_follows_rename_and_reports_vanished() {
        let changes = vec![
            Change::Renamed {
                from: PathBuf::from("/a/old"),
                to: PathBuf::from("/a/new"),
                is_dir: true,
            },
            Change::Deleted {
                path: PathBuf::from("/a/doomed.txt"),
                is_dir: false,
            },
        ];
        let selection = vec![
            PathBuf::from("/a/old/child.txt"),
            PathBuf::from("/a/doomed.txt"),
            PathBuf::from("/a/kept.txt"),
        ];
        let plan = plan_refresh(&changes, &[], &[], &selection);
        assert_eq!(
            plan.renamed_selection
                .get(&PathBuf::from("/a/old/child.txt")),
            Some(&PathBuf::from("/a/new/child.txt"))
        );
        assert!(plan
            .vanished_selection
            .contains(&PathBuf::from("/a/doomed.txt")));
        assert!(!plan
            .vanished_selection
            .contains(&PathBuf::from("/a/kept.txt")));
    }

    #[test]
    fn plan_background_churn_is_noop() {
        let changes = vec![Change::ContentModified {
            path: PathBuf::from("/opt/other/app.log"),
        }];
        let plan = plan_refresh(
            &changes,
            &[PathBuf::from("/home/u")],
            &[PathBuf::from("/home/u")],
            &[],
        );
        // Content reindex is still recorded for the caller, but
        // no folder/index work is planned outside the roots.
        assert!(plan.reload_folders.is_empty());
        assert!(plan.index_full_refresh.is_empty());
        assert_eq!(plan.content_reindex.len(), 1);
    }

    #[test]
    fn diff_detects_create_delete_modify() {
        let before = vec![snap("/r/a.txt", 10, 100, 1), snap("/r/b.txt", 5, 100, 2)];
        let after = vec![snap("/r/a.txt", 12, 200, 1), snap("/r/c.txt", 1, 200, 3)];
        let diff = diff_snapshots(&before, &after);
        assert!(!diff.truncated);
        assert!(diff.changes.contains(&Change::ContentModified {
            path: PathBuf::from("/r/a.txt")
        }));
        assert!(diff.changes.contains(&Change::Deleted {
            path: PathBuf::from("/r/b.txt"),
            is_dir: false
        }));
        assert!(diff.changes.contains(&Change::Created {
            path: PathBuf::from("/r/c.txt"),
            is_dir: false
        }));
    }

    #[test]
    fn diff_pairs_rename_by_file_id_only_when_unique() {
        let before = vec![snap("/r/old.txt", 10, 100, 42)];
        let after = vec![snap("/r/new.txt", 10, 100, 42)];
        let diff = diff_snapshots(&before, &after);
        assert_eq!(
            diff.changes,
            vec![Change::Renamed {
                from: PathBuf::from("/r/old.txt"),
                to: PathBuf::from("/r/new.txt"),
                is_dir: false
            }]
        );
        // Hardlink-shared id: no invented rename.
        let before = vec![snap("/r/x.txt", 10, 100, 42), snap("/r/y.txt", 10, 100, 42)];
        let after = vec![snap("/r/z.txt", 10, 100, 42)];
        let diff = diff_snapshots(&before, &after);
        assert!(!diff
            .changes
            .iter()
            .any(|c| matches!(c, Change::Renamed { .. })));
        // Unknown id (0): delete+create, honestly.
        let diff = diff_snapshots(&[snap("/r/a", 1, 1, 0)], &[snap("/r/b", 1, 1, 0)]);
        assert_eq!(diff.changes.len(), 2);
    }

    #[test]
    fn diff_kind_flip_is_delete_plus_create() {
        let before = vec![snap("/r/thing", 10, 100, 1)];
        let mut after_entry = snap("/r/thing", 0, 200, 2);
        after_entry.is_dir = true;
        let diff = diff_snapshots(&before, &[after_entry]);
        assert!(diff.changes.contains(&Change::Deleted {
            path: PathBuf::from("/r/thing"),
            is_dir: false
        }));
        assert!(diff.changes.contains(&Change::Created {
            path: PathBuf::from("/r/thing"),
            is_dir: true
        }));
    }

    #[test]
    fn diff_unchanged_is_empty_and_dir_mtime_is_metadata() {
        let mut d = snap("/r/sub", 0, 100, 9);
        d.is_dir = true;
        assert!(diff_snapshots(&[d.clone()], &[d.clone()])
            .changes
            .is_empty());
        let mut d2 = d.clone();
        d2.modified_unix = 200;
        assert_eq!(
            diff_snapshots(&[d], &[d2]).changes,
            vec![Change::MetadataModified {
                path: PathBuf::from("/r/sub"),
                is_dir: true
            }]
        );
    }

    #[test]
    fn end_to_end_storm_to_plan() {
        // git-checkout-like storm in an open, indexed folder.
        let mut c = Coalescer::default();
        for i in 0..2000 {
            c.push(
                i % 100,
                ev(RawKind::Modified, &format!("/repo/src/f{}.rs", i % 50)),
            );
        }
        c.push(100, ev(RawKind::Created, "/repo/src/new.rs"));
        c.push(101, ev(RawKind::Deleted, "/repo/src/old.rs"));
        let changes = c.drain_ready(1000).expect("ready after quiet period");
        // 50 content + 1 created + 1 deleted, not 2002.
        assert_eq!(changes.len(), 52);
        let plan = plan_refresh(
            &changes,
            &[PathBuf::from("/repo/src")],
            &[PathBuf::from("/repo")],
            &[PathBuf::from("/repo/src/old.rs")],
        );
        assert!(plan.reload_folders.contains(&PathBuf::from("/repo/src")));
        assert!(plan
            .vanished_selection
            .contains(&PathBuf::from("/repo/src/old.rs")));
        assert_eq!(plan.content_reindex.len(), 50);
    }
}
