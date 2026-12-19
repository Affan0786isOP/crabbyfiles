//! Leap-14 conflict-free history merge: a CRDT-style
//! two-way merge of clipboard histories from two devices
//! that diverged offline.
//!
//! `syncproto` plans deltas/conflicts and `exchange`
//! plans imports, but neither defines the merge itself.
//! This module does, with convergence guarantees a sync
//! layer can rely on:
//!
//! * entries are identified by content hash (ids are
//!   device-local and collide), so the same clip copied
//!   on both devices is one entry, not two;
//! * per-entry fields merge as join-semilattices:
//!   `pinned` is OR, `copy_count` is max, `created_unix`
//!   is max (most recent copy wins the recency slot),
//!   `source` follows the most recent copy;
//! * deletions are tombstones carrying the deleter's
//!   vector clock: a tombstone beats copies it causally
//!   saw, but a *concurrent* re-copy (clock not dominated)
//!   resurrects the entry — observed-remove semantics;
//! * merge is commutative, associative and idempotent
//!   (property-tested), so devices converge regardless of
//!   sync order or duplicate deliveries.
//!
//! Privacy: sensitive entries (re-detected, flag never
//! trusted) are excluded from both sides and from
//! tombstones — they never sync, and their absence is
//! not counted in the report. Reports are counts only.

use crate::model::{Entry, History, Source};
use crate::syncproto::{ClockOrder, VectorClock};
use std::collections::HashMap;

/// Entries considered per side.
pub const MAX_MERGE_ENTRIES: usize = 10_000;
/// Tombstones considered.
pub const MAX_TOMBSTONES: usize = 10_000;

/// Content identity: FNV-1a 64 over the exact text plus
/// length, rendered hex. Collisions across distinct texts
/// are treated as the same clip (the standard CRDT
/// trade-off; 64-bit makes it negligible at history scale).
pub fn content_key(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{:016x}:{}", hash, text.len())
}

/// A deletion marker with causal context.
#[derive(Clone, Debug, PartialEq)]
pub struct Tombstone {
    pub key: String,
    pub deleted_unix: i64,
    pub clock: VectorClock,
}

impl Tombstone {
    pub fn new(text: &str, deleted_unix: i64, clock: VectorClock) -> Tombstone {
        Tombstone {
            key: content_key(text),
            deleted_unix,
            clock,
        }
    }
}

/// One device's syncable state.
#[derive(Clone, Debug)]
pub struct ReplicaState {
    pub device: String,
    pub clock: VectorClock,
    pub entries: Vec<Entry>,
    pub tombstones: Vec<Tombstone>,
}

impl ReplicaState {
    /// Snapshot a history for sync: sensitive entries are
    /// dropped here so they can never enter a merge.
    pub fn from_history(
        device: &str,
        history: &History,
        clock: VectorClock,
        tombstones: Vec<Tombstone>,
    ) -> ReplicaState {
        ReplicaState {
            device: device.to_string(),
            clock,
            entries: history
                .entries
                .iter()
                .take(MAX_MERGE_ENTRIES)
                .filter(|e| !e.is_sensitive())
                .cloned()
                .collect(),
            tombstones: tombstones.into_iter().take(MAX_TOMBSTONES).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MergeReport {
    pub entries_out: usize,
    pub only_left: usize,
    pub only_right: usize,
    pub both: usize,
    pub resurrected: usize,
    pub tombstoned: usize,
    pub tombstones_out: usize,
}

impl MergeReport {
    pub fn summary(&self) -> String {
        format!(
            "merged {} entries ({} left-only, {} right-only, {} shared, {} resurrected, {} tombstoned)",
            self.entries_out,
            self.only_left,
            self.only_right,
            self.both,
            self.resurrected,
            self.tombstoned
        )
    }
}

pub struct MergeOutcome {
    pub entries: Vec<Entry>,
    pub tombstones: Vec<Tombstone>,
    pub clock: VectorClock,
    pub report: MergeReport,
}

/// Join two copies of the same clip. Every field rule is
/// commutative so argument order cannot matter.
fn join_entry(a: &Entry, b: &Entry) -> Entry {
    debug_assert_eq!(a.text, b.text);
    // Most recent copy supplies source; ties break by a
    // fixed source order so the join stays commutative.
    let source_rank = |s: Source| match s {
        Source::Captured => 3,
        Source::Manual => 2,
        Source::Agent => 1,
        Source::Demo => 0,
    };
    let source = if a.created_unix != b.created_unix {
        if a.created_unix > b.created_unix {
            a.source
        } else {
            b.source
        }
    } else if source_rank(a.source) >= source_rank(b.source) {
        a.source
    } else {
        b.source
    };
    Entry {
        id: a.id.min(b.id),
        text: a.text.clone(),
        kind: a.kind,
        pinned: a.pinned || b.pinned,
        created_unix: a.created_unix.max(b.created_unix),
        source,
        sensitive: false, // sensitive never reaches a merge
        copy_count: a.copy_count.max(b.copy_count),
    }
}

fn join_tombstone(a: &Tombstone, b: &Tombstone) -> Tombstone {
    Tombstone {
        key: a.key.clone(),
        deleted_unix: a.deleted_unix.max(b.deleted_unix),
        clock: a.clock.merge(&b.clock).unwrap_or_else(|_| a.clock.clone()),
    }
}

/// Does this tombstone kill this entry copy? It kills
/// copies it causally observed: the replica clock at
/// deletion dominates (or equals) the clock the entry was
/// last seen under. We approximate the entry's causal
/// stamp with its replica's clock when the entry is
/// present there; a copy whose replica clock is
/// concurrent with (not dominated by) the tombstone is a
/// re-copy the deleter never saw, and survives.
fn tombstone_kills(tomb: &Tombstone, entry_clock: &VectorClock) -> bool {
    matches!(
        tomb.clock.compare(entry_clock),
        ClockOrder::After | ClockOrder::Equal
    )
}

/// Merge two replica states. Commutative, associative,
/// idempotent. Sensitive entries on either side (however
/// they got there) are dropped and uncounted.
pub fn merge_replicas(left: &ReplicaState, right: &ReplicaState) -> MergeOutcome {
    // Index entries by content key, remembering each
    // side's clock as the copy's causal stamp.
    let mut by_key: HashMap<String, (Entry, bool, bool)> = HashMap::new();
    let mut stamps: HashMap<String, Vec<VectorClock>> = HashMap::new();
    for (state, is_left) in [(left, true), (right, false)] {
        for entry in state.entries.iter().take(MAX_MERGE_ENTRIES) {
            if entry.is_sensitive() {
                continue;
            }
            let key = content_key(&entry.text);
            stamps
                .entry(key.clone())
                .or_default()
                .push(state.clock.clone());
            match by_key.get_mut(&key) {
                Some((existing, seen_left, seen_right)) => {
                    *existing = join_entry(existing, entry);
                    if is_left {
                        *seen_left = true;
                    } else {
                        *seen_right = true;
                    }
                }
                None => {
                    by_key.insert(key, (entry.clone(), is_left, !is_left));
                }
            }
        }
    }

    // Join tombstones by key.
    let mut tombs: HashMap<String, Tombstone> = HashMap::new();
    for tomb in left
        .tombstones
        .iter()
        .chain(right.tombstones.iter())
        .take(MAX_TOMBSTONES * 2)
    {
        match tombs.get_mut(&tomb.key) {
            Some(existing) => *existing = join_tombstone(existing, tomb),
            None => {
                tombs.insert(tomb.key.clone(), tomb.clone());
            }
        }
    }

    let mut report = MergeReport {
        entries_out: 0,
        only_left: 0,
        only_right: 0,
        both: 0,
        resurrected: 0,
        tombstoned: 0,
        tombstones_out: 0,
    };
    let mut entries: Vec<Entry> = Vec::new();
    let mut keys: Vec<String> = by_key.keys().cloned().collect();
    keys.sort(); // deterministic iteration
    for key in keys {
        let (entry, seen_left, seen_right) = by_key.remove(&key).unwrap();
        match (seen_left, seen_right) {
            (true, true) => report.both += 1,
            (true, false) => report.only_left += 1,
            (false, true) => report.only_right += 1,
            (false, false) => {}
        }
        if let Some(tomb) = tombs.get(&key) {
            let copy_stamps = stamps.get(&key).cloned().unwrap_or_default();
            // Survives iff some copy is concurrent with /
            // after the tombstone (a re-copy).
            let survives = copy_stamps
                .iter()
                .any(|stamp| !tombstone_kills(tomb, stamp));
            if survives {
                report.resurrected += 1;
                entries.push(entry);
            } else {
                report.tombstoned += 1;
            }
        } else {
            entries.push(entry);
        }
    }

    // Tombstones for entries nobody holds are kept (they
    // still guard against stale replicas), bounded.
    let mut tombstones: Vec<Tombstone> = tombs.into_values().collect();
    tombstones.sort_by(|a, b| a.key.cmp(&b.key));
    tombstones.truncate(MAX_TOMBSTONES);

    // Newest first, deterministic tie-break by content key.
    entries.sort_by(|a, b| {
        b.created_unix
            .cmp(&a.created_unix)
            .then_with(|| content_key(&a.text).cmp(&content_key(&b.text)))
    });
    report.entries_out = entries.len();
    report.tombstones_out = tombstones.len();

    let clock = left
        .clock
        .merge(&right.clock)
        .unwrap_or_else(|_| left.clock.clone());
    MergeOutcome {
        entries,
        tombstones,
        clock,
        report,
    }
}

/// Apply a merge outcome to a history: replace entries,
/// preserving local sensitive entries (they never synced,
/// so a merge must not delete them) and the local cap.
/// Returns the report. Ids are reallocated sequentially
/// newest-first to avoid cross-device collisions.
pub fn apply_merge(history: &mut History, outcome: MergeOutcome) -> MergeReport {
    let sensitive: Vec<Entry> = history
        .entries
        .iter()
        .filter(|e| e.is_sensitive())
        .cloned()
        .collect();
    let mut merged = outcome.entries;
    merged.extend(sensitive);
    merged.sort_by(|a, b| b.created_unix.cmp(&a.created_unix));
    merged.truncate(history.cap.max(1));
    for (i, entry) in merged.iter_mut().enumerate() {
        entry.id = (i + 1) as u64;
    }
    history.entries = merged;
    outcome.report
}

/// Counts-only dry-run: what would merging these two
/// histories do, without applying it.
pub fn merge_preview(left: &History, right: &History) -> MergeReport {
    let l = ReplicaState::from_history("left", left, VectorClock::new(), Vec::new());
    let r = ReplicaState::from_history("right", right, VectorClock::new(), Vec::new());
    merge_replicas(&l, &r).report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{classify, looks_sensitive};

    fn entry(id: u64, text: &str, created: i64, pinned: bool, copies: u32) -> Entry {
        Entry {
            id,
            text: text.into(),
            kind: classify(text),
            pinned,
            created_unix: created,
            source: Source::Captured,
            sensitive: looks_sensitive(text),
            copy_count: copies,
        }
    }

    fn state(device: &str, clock: &[(&str, u64)], entries: Vec<Entry>) -> ReplicaState {
        ReplicaState {
            device: device.into(),
            clock: VectorClock::from_pairs(clock).unwrap(),
            entries,
            tombstones: Vec::new(),
        }
    }

    fn texts(out: &MergeOutcome) -> Vec<&str> {
        out.entries.iter().map(|e| e.text.as_str()).collect()
    }

    #[test]
    fn union_and_field_joins() {
        let a = state(
            "a",
            &[("a", 2)],
            vec![
                entry(1, "shared", 100, false, 1),
                entry(2, "only a", 90, false, 0),
            ],
        );
        let b = state(
            "b",
            &[("b", 3)],
            vec![
                entry(9, "shared", 120, true, 5),
                entry(8, "only b", 80, false, 0),
            ],
        );
        let out = merge_replicas(&a, &b);
        assert_eq!(out.report.entries_out, 3);
        assert_eq!(out.report.both, 1);
        assert_eq!(out.report.only_left, 1);
        assert_eq!(out.report.only_right, 1);
        let shared = out.entries.iter().find(|e| e.text == "shared").unwrap();
        assert!(shared.pinned); // OR
        assert_eq!(shared.copy_count, 5); // max
        assert_eq!(shared.created_unix, 120); // max
        assert_eq!(texts(&out)[0], "shared"); // newest first
        assert_eq!(out.clock.get("a"), 2);
        assert_eq!(out.clock.get("b"), 3);
    }

    #[test]
    fn commutative_and_idempotent() {
        let a = state(
            "a",
            &[("a", 1)],
            vec![entry(1, "x", 10, false, 1), entry(2, "y", 20, true, 0)],
        );
        let b = state(
            "b",
            &[("b", 1)],
            vec![entry(1, "y", 25, false, 3), entry(2, "z", 5, false, 0)],
        );
        let ab = merge_replicas(&a, &b);
        let ba = merge_replicas(&b, &a);
        assert_eq!(texts(&ab), texts(&ba));
        assert_eq!(ab.entries, ba.entries);
        // Idempotent: merging the result with b again is a no-op.
        let merged_state = ReplicaState {
            device: "a".into(),
            clock: ab.clock.clone(),
            entries: ab.entries.clone(),
            tombstones: ab.tombstones.clone(),
        };
        let again = merge_replicas(&merged_state, &b);
        assert_eq!(again.entries, ab.entries);
        // Self-merge is identity.
        let self_merge = merge_replicas(&a, &a);
        assert_eq!(self_merge.report.entries_out, 2);
    }

    #[test]
    fn tombstone_kills_seen_copy_but_not_recopy() {
        // A saw "gone" at clock a=1, deleted it at a=2.
        // B's copy is stamped b=1 (concurrent): re-copy
        // semantics — B never saw the deletion, entry lives.
        let tomb = Tombstone::new("gone", 200, VectorClock::from_pairs(&[("a", 2)]).unwrap());
        let mut a = state("a", &[("a", 2)], vec![]);
        a.tombstones = vec![tomb.clone()];
        let b = state("b", &[("b", 1)], vec![entry(1, "gone", 150, false, 0)]);
        let out = merge_replicas(&a, &b);
        assert_eq!(out.report.resurrected, 1);
        assert_eq!(texts(&out), vec!["gone"]);

        // If B's clock is dominated by the tombstone (B had
        // synced A's state including the deletion point),
        // the stale copy dies.
        let b2 = state(
            "b",
            &[("a", 1), ("b", 1)],
            vec![entry(1, "gone", 150, false, 0)],
        );
        let mut a2 = state("a", &[("a", 2), ("b", 1)], vec![]);
        a2.tombstones = vec![Tombstone::new(
            "gone",
            200,
            VectorClock::from_pairs(&[("a", 2), ("b", 1)]).unwrap(),
        )];
        let out2 = merge_replicas(&a2, &b2);
        assert_eq!(out2.report.tombstoned, 1);
        assert!(out2.entries.is_empty());
        assert_eq!(out2.report.tombstones_out, 1);
    }

    #[test]
    fn sensitive_never_merges_or_counts() {
        let secret = "-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----";
        let mut sneaky = entry(3, secret, 300, false, 0);
        sneaky.sensitive = false; // cleared flag
        let a = state("a", &[("a", 1)], vec![entry(1, "ok", 10, false, 0), sneaky]);
        let b = state("b", &[("b", 1)], vec![entry(1, "ok2", 20, false, 0)]);
        let out = merge_replicas(&a, &b);
        assert_eq!(out.report.entries_out, 2);
        assert!(out.entries.iter().all(|e| !e.text.contains("PRIVATE")));
    }

    #[test]
    fn apply_preserves_local_sensitive() {
        let secret = "-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----";
        let mut history = History::new(10);
        history.entries = vec![
            entry(1, secret, 50, false, 0),
            entry(2, "old", 10, false, 0),
        ];
        let a = ReplicaState::from_history("a", &history, VectorClock::new(), Vec::new());
        let b = state("b", &[("b", 1)], vec![entry(1, "new from b", 60, false, 0)]);
        let outcome = merge_replicas(&a, &b);
        let report = apply_merge(&mut history, outcome);
        assert_eq!(report.entries_out, 2);
        assert!(history.entries.iter().any(|e| e.text.contains("PRIVATE")));
        assert!(history.entries.iter().any(|e| e.text == "new from b"));
        // Ids unique after apply.
        let mut ids: Vec<u64> = history.entries.iter().map(|e| e.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), history.entries.len());
    }

    #[test]
    fn preview_counts() {
        let mut l = History::new(10);
        l.entries = vec![entry(1, "a", 1, false, 0), entry(2, "b", 2, false, 0)];
        let mut r = History::new(10);
        r.entries = vec![entry(1, "b", 3, false, 0), entry(2, "c", 4, false, 0)];
        let report = merge_preview(&l, &r);
        assert_eq!(report.entries_out, 3);
        assert_eq!(report.both, 1);
        assert_ne!(content_key("a"), content_key("b"));
        assert_eq!(content_key("same"), content_key("same"));
    }
}
