//! Cross-job shared chunk-store planner.
//!
//! Dedup today is per job (see `GAPS.md`): two jobs backing up
//! the same content each keep their own copy of every shared
//! chunk in their own `<job-id>/chunks/` store. This module is
//! the pure planner for the missing shared store: given each
//! job's chunk inventory (usually adapted from its snapshot
//! manifests with [`inventory_from_manifests`]), it computes
//! exactly what a single shared content-addressed store would
//! save, which jobs would reclaim what, and the ordered,
//! safety-gated migration steps to get there.
//!
//! Safety discipline, enforced by the plan shape rather than
//! by caller care:
//!
//! * A chunk hash recorded at two different lengths anywhere
//!   is corruption or splicing: the whole plan blocks, naming
//!   the hash. A shared store must never bless it.
//! * Malformed hashes, duplicate/empty job ids and oversized
//!   inventories block instead of planning around them.
//! * Migration copies into the shared store and verifies it
//!   *before* any job is repointed, and per-job copies are
//!   retired last, per job, only after that job's repoint —
//!   there is no step that deletes the only copy of a chunk.
//! * Legacy (pre-dedup, unchunked) file bytes are counted and
//!   reported as not shareable; they never inflate the saving.
//! * Below the policy's saving floor the verdict is an honest
//!   "not worth it" with the numbers, not a migration.
//!
//! Pure planning over caller-supplied inventories: no
//! filesystem, no hashing, no copying, no deletion. Executing
//! a migration stays with the backup engine behind its own
//! grants; this module only decides and explains.

use std::collections::{BTreeMap, BTreeSet};

use crate::dedup::ChunkRef;
use crate::SnapshotManifest;

/// Most jobs one shared-store plan will consider.
pub const MAX_SHARED_JOBS: usize = 1_024;
/// Most chunk references across all job inventories.
pub const MAX_SHARED_CHUNK_REFS: usize = 4_000_000;
/// Longest job id treated as legitimate.
pub const MAX_SHARED_JOB_ID_LEN: usize = 256;
/// Shared chunks listed per plan (counts/bytes stay exact).
pub const MAX_SHARED_LISTED: usize = 1_000;

/// One job's chunk inventory: every chunk reference its
/// snapshots hold (repeats across snapshots are expected and
/// deduplicated by the planner), plus legacy unchunked bytes
/// that a shared store cannot deduplicate.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JobChunkInventory {
    pub job_id: String,
    pub snapshots: usize,
    pub chunks: Vec<ChunkRef>,
    pub legacy_files: usize,
    pub legacy_bytes: u64,
}

/// Adapt snapshot manifests into one job inventory. Chunk
/// references are collected verbatim (the planner dedups);
/// files without chunks count as legacy.
pub fn inventory_from_manifests(
    job_id: impl Into<String>,
    manifests: &[SnapshotManifest],
) -> JobChunkInventory {
    let mut inv = JobChunkInventory {
        job_id: job_id.into(),
        snapshots: manifests.len(),
        ..Default::default()
    };
    for manifest in manifests {
        for file in &manifest.files {
            if file.chunks.is_empty() {
                inv.legacy_files += 1;
                inv.legacy_bytes = inv.legacy_bytes.saturating_add(file.size);
            } else {
                inv.chunks.extend(file.chunks.iter().cloned());
            }
        }
    }
    inv
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedStorePolicy {
    /// Do not recommend migrating below this saving.
    pub min_saving_bytes: u64,
    /// Do not recommend below this saving share of currently
    /// stored chunk bytes, in basis points (100 = 1%).
    pub min_saving_basis_points: u32,
    /// Keep each job's own copies until its repoint is
    /// verified (the safe default; disabling only removes the
    /// explicit verify-before-retire step wording, retirement
    /// still happens last).
    pub verify_before_retire: bool,
}

impl Default for SharedStorePolicy {
    fn default() -> Self {
        Self {
            min_saving_bytes: 1,
            min_saving_basis_points: 0,
            verify_before_retire: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobSharing {
    pub job_id: String,
    pub snapshots: usize,
    /// Distinct chunks this job stores.
    pub unique_chunks: usize,
    /// Bytes this job stores today (distinct chunks).
    pub stored_bytes: u64,
    /// Distinct chunks also held by at least one other job.
    pub shared_chunks: usize,
    pub shared_bytes: u64,
    /// Bytes only this job holds.
    pub exclusive_bytes: u64,
    /// Bytes this job stops storing after migration. For a
    /// shared chunk the lexicographically first job holding it
    /// is canonical (its copy becomes the shared one, reclaim
    /// 0 for that chunk); every other holder reclaims the full
    /// length. The per-job reclaims sum to the plan saving.
    pub reclaimable_bytes: u64,
    pub legacy_files: usize,
    pub legacy_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SharedStoreStep {
    /// Re-hash this job's store before trusting its inventory.
    VerifyJobStore { job_id: String },
    /// Copy the union of all chunks into the shared store.
    CopyToSharedStore { chunks: usize, bytes: u64 },
    /// Re-hash the shared store against the union inventory.
    VerifySharedStore { chunks: usize, bytes: u64 },
    /// Point this job at the shared store.
    RepointJob { job_id: String },
    /// Delete this job's now-redundant per-job copies. Only
    /// ever planned after its repoint (and, by default, a
    /// verification of the repointed job).
    RetirePerJobCopies {
        job_id: String,
        bytes: u64,
        verify_first: bool,
    },
}

impl SharedStoreStep {
    pub fn label(&self) -> String {
        match self {
            Self::VerifyJobStore { job_id } => format!("verify job store {job_id}"),
            Self::CopyToSharedStore { chunks, bytes } => {
                format!("copy {chunks} chunks ({bytes} bytes) to shared store")
            }
            Self::VerifySharedStore { chunks, bytes } => {
                format!("verify shared store ({chunks} chunks, {bytes} bytes)")
            }
            Self::RepointJob { job_id } => format!("repoint job {job_id} at shared store"),
            Self::RetirePerJobCopies {
                job_id,
                bytes,
                verify_first,
            } => format!(
                "retire per-job copies for {job_id} ({bytes} bytes{})",
                if *verify_first {
                    ", after verifying the repointed job"
                } else {
                    ""
                }
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharedStoreVerdict {
    /// Saving clears the policy floor; steps are planned.
    Recommend,
    /// Numbers are sound but below the floor; no steps.
    NotWorthIt,
    /// Corrupt/hostile/oversized input; no steps, see blockers.
    Blocked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedStorePlan {
    pub verdict: SharedStoreVerdict,
    pub jobs: Vec<JobSharing>,
    /// Sum of per-job stored chunk bytes today.
    pub stored_bytes: u64,
    /// Size of the union (the shared store).
    pub shared_store_bytes: u64,
    pub shared_store_chunks: usize,
    /// `stored_bytes - shared_store_bytes`.
    pub saving_bytes: u64,
    /// Saving as basis points of stored bytes (0 when empty).
    pub saving_basis_points: u32,
    /// Chunks held by more than one job.
    pub cross_job_chunks: usize,
    pub cross_job_bytes: u64,
    /// Largest shared chunks first, capped at
    /// [`MAX_SHARED_LISTED`]: (sha256, len, holding jobs).
    pub top_shared: Vec<(String, u32, usize)>,
    pub legacy_files: usize,
    pub legacy_bytes: u64,
    pub steps: Vec<SharedStoreStep>,
    pub blockers: Vec<String>,
    /// Non-cryptographic FNV-1a fingerprint of the canonical
    /// plan lines, binding a confirmation to this exact plan.
    pub fingerprint: String,
}

impl SharedStorePlan {
    pub fn summary(&self) -> String {
        match self.verdict {
            SharedStoreVerdict::Recommend => format!(
                "shared store saves {} of {} chunk bytes ({} bp) across {} jobs; {} steps",
                self.saving_bytes,
                self.stored_bytes,
                self.saving_basis_points,
                self.jobs.len(),
                self.steps.len()
            ),
            SharedStoreVerdict::NotWorthIt => format!(
                "shared store would save {} of {} chunk bytes ({} bp); below policy floor",
                self.saving_bytes, self.stored_bytes, self.saving_basis_points
            ),
            SharedStoreVerdict::Blocked => {
                format!("shared store plan blocked: {}", self.blockers.join("; "))
            }
        }
    }
}

fn valid_hash(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

fn fingerprint(lines: &[String]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for line in lines {
        for b in line.bytes().chain(std::iter::once(b'\n')) {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

/// Plan a cross-job shared chunk store. See module docs.
pub fn plan_shared_store(
    inventories: &[JobChunkInventory],
    policy: &SharedStorePolicy,
) -> SharedStorePlan {
    let mut blockers: Vec<String> = Vec::new();
    if inventories.len() > MAX_SHARED_JOBS {
        blockers.push(format!(
            "{} jobs exceeds the {MAX_SHARED_JOBS} job cap",
            inventories.len()
        ));
    }
    let total_refs: usize = inventories.iter().map(|i| i.chunks.len()).sum();
    if total_refs > MAX_SHARED_CHUNK_REFS {
        blockers.push(format!(
            "{total_refs} chunk references exceeds the {MAX_SHARED_CHUNK_REFS} cap"
        ));
    }
    let mut seen_jobs: BTreeSet<&str> = BTreeSet::new();
    for inv in inventories {
        if inv.job_id.is_empty() || inv.job_id.len() > MAX_SHARED_JOB_ID_LEN {
            blockers.push(format!("invalid job id {:?}", inv.job_id));
        } else if !seen_jobs.insert(inv.job_id.as_str()) {
            blockers.push(format!("duplicate job id {:?}", inv.job_id));
        }
        if inv.job_id.chars().any(|c| c.is_control()) {
            blockers.push(format!(
                "job id {:?} contains control characters",
                inv.job_id
            ));
        }
    }

    // hash -> (len, holding jobs); a second length for one
    // hash is corruption and blocks everything.
    let mut holders: BTreeMap<&str, (u32, BTreeSet<&str>)> = BTreeMap::new();
    let mut per_job: Vec<BTreeMap<&str, u32>> = Vec::with_capacity(inventories.len());
    for inv in inventories {
        let mut mine: BTreeMap<&str, u32> = BTreeMap::new();
        for chunk in &inv.chunks {
            if !valid_hash(&chunk.sha256_hex) {
                blockers.push(format!(
                    "job {:?} has a malformed chunk hash {:?}",
                    inv.job_id,
                    chunk.sha256_hex.chars().take(80).collect::<String>()
                ));
                continue;
            }
            match holders.get(chunk.sha256_hex.as_str()) {
                Some((len, _)) if *len != chunk.len => {
                    blockers.push(format!(
                        "chunk {} recorded at {} and {} bytes; refusing to share a corrupt chunk",
                        chunk.sha256_hex, len, chunk.len
                    ));
                }
                _ => {}
            }
            holders
                .entry(chunk.sha256_hex.as_str())
                .or_insert_with(|| (chunk.len, BTreeSet::new()))
                .1
                .insert(inv.job_id.as_str());
            mine.insert(chunk.sha256_hex.as_str(), chunk.len);
        }
        per_job.push(mine);
    }
    blockers.sort();
    blockers.dedup();

    let shared_store_bytes: u64 = holders.values().map(|(len, _)| *len as u64).sum();
    let cross: Vec<(&str, u32, usize)> = holders
        .iter()
        .filter(|(_, (_, jobs))| jobs.len() > 1)
        .map(|(hash, (len, jobs))| (*hash, *len, jobs.len()))
        .collect();
    let cross_job_bytes: u64 = cross.iter().map(|(_, len, _)| *len as u64).sum();

    let mut jobs: Vec<JobSharing> = Vec::with_capacity(inventories.len());
    let mut stored_bytes: u64 = 0;
    for (inv, mine) in inventories.iter().zip(&per_job) {
        let stored: u64 = mine.values().map(|len| *len as u64).sum();
        stored_bytes = stored_bytes.saturating_add(stored);
        let mut shared_chunks = 0usize;
        let mut shared_bytes = 0u64;
        let mut reclaimable = 0u64;
        for (hash, len) in mine {
            let holding = &holders[hash].1;
            if holding.len() > 1 {
                shared_chunks += 1;
                shared_bytes += *len as u64;
                // Canonical holder keeps the copy that becomes
                // the shared one; others reclaim in full.
                if holding.iter().next().copied() != Some(inv.job_id.as_str()) {
                    reclaimable += *len as u64;
                }
            }
        }
        jobs.push(JobSharing {
            job_id: inv.job_id.clone(),
            snapshots: inv.snapshots,
            unique_chunks: mine.len(),
            stored_bytes: stored,
            shared_chunks,
            shared_bytes,
            exclusive_bytes: stored - shared_bytes,
            reclaimable_bytes: reclaimable,
            legacy_files: inv.legacy_files,
            legacy_bytes: inv.legacy_bytes,
        });
    }
    jobs.sort_by(|a, b| a.job_id.cmp(&b.job_id));

    let saving_bytes = stored_bytes.saturating_sub(shared_store_bytes);
    let saving_basis_points = if stored_bytes == 0 {
        0
    } else {
        ((saving_bytes as u128 * 10_000) / stored_bytes as u128) as u32
    };

    let mut top_shared: Vec<(String, u32, usize)> = cross
        .iter()
        .map(|(hash, len, n)| (hash.to_string(), *len, *n))
        .collect();
    top_shared.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top_shared.truncate(MAX_SHARED_LISTED);

    let verdict = if !blockers.is_empty() {
        SharedStoreVerdict::Blocked
    } else if inventories.len() < 2
        || saving_bytes < policy.min_saving_bytes
        || saving_basis_points < policy.min_saving_basis_points
    {
        SharedStoreVerdict::NotWorthIt
    } else {
        SharedStoreVerdict::Recommend
    };

    let mut steps: Vec<SharedStoreStep> = Vec::new();
    if verdict == SharedStoreVerdict::Recommend {
        for job in &jobs {
            steps.push(SharedStoreStep::VerifyJobStore {
                job_id: job.job_id.clone(),
            });
        }
        steps.push(SharedStoreStep::CopyToSharedStore {
            chunks: holders.len(),
            bytes: shared_store_bytes,
        });
        steps.push(SharedStoreStep::VerifySharedStore {
            chunks: holders.len(),
            bytes: shared_store_bytes,
        });
        for job in &jobs {
            steps.push(SharedStoreStep::RepointJob {
                job_id: job.job_id.clone(),
            });
        }
        for job in &jobs {
            if job.reclaimable_bytes > 0 {
                steps.push(SharedStoreStep::RetirePerJobCopies {
                    job_id: job.job_id.clone(),
                    bytes: job.reclaimable_bytes,
                    verify_first: policy.verify_before_retire,
                });
            }
        }
    }

    let mut lines: Vec<String> = jobs
        .iter()
        .map(|j| {
            format!(
                "job|{}|{}|{}|{}",
                j.job_id, j.unique_chunks, j.stored_bytes, j.reclaimable_bytes
            )
        })
        .collect();
    lines.push(format!(
        "union|{}|{}|{}",
        holders.len(),
        shared_store_bytes,
        saving_bytes
    ));

    SharedStorePlan {
        verdict,
        legacy_files: inventories.iter().map(|i| i.legacy_files).sum(),
        legacy_bytes: inventories
            .iter()
            .fold(0u64, |acc, i| acc.saturating_add(i.legacy_bytes)),
        jobs,
        stored_bytes,
        shared_store_bytes,
        shared_store_chunks: holders.len(),
        saving_bytes,
        saving_basis_points,
        cross_job_chunks: cross.len(),
        cross_job_bytes,
        top_shared,
        steps,
        blockers,
        fingerprint: fingerprint(&lines),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FileEntry, SnapshotManifest};

    fn chunk(byte: u8, len: u32) -> ChunkRef {
        ChunkRef {
            sha256_hex: format!("{:02x}", byte).repeat(32),
            len,
        }
    }
    fn inv(job: &str, chunks: Vec<ChunkRef>) -> JobChunkInventory {
        JobChunkInventory {
            job_id: job.into(),
            snapshots: 1,
            chunks,
            legacy_files: 0,
            legacy_bytes: 0,
        }
    }

    #[test]
    fn saving_and_reclaim_attribution() {
        // a and b share chunk 1 (100 bytes); each has an
        // exclusive chunk. Stored 100+50 + 100+70 = 320,
        // union 220, saving 100, reclaimed by b (a canonical).
        let plan = plan_shared_store(
            &[
                inv("b", vec![chunk(1, 100), chunk(3, 70), chunk(1, 100)]),
                inv("a", vec![chunk(1, 100), chunk(2, 50)]),
            ],
            &SharedStorePolicy::default(),
        );
        assert_eq!(plan.verdict, SharedStoreVerdict::Recommend);
        assert_eq!(plan.stored_bytes, 320);
        assert_eq!(plan.shared_store_bytes, 220);
        assert_eq!(plan.saving_bytes, 100);
        assert_eq!(plan.cross_job_chunks, 1);
        let a = &plan.jobs[0];
        let b = &plan.jobs[1];
        assert_eq!((a.job_id.as_str(), a.reclaimable_bytes), ("a", 0));
        assert_eq!((b.job_id.as_str(), b.reclaimable_bytes), ("b", 100));
        assert_eq!(a.exclusive_bytes, 50);
        assert_eq!(
            plan.jobs.iter().map(|j| j.reclaimable_bytes).sum::<u64>(),
            plan.saving_bytes
        );
        // Steps: verify, verify, copy, verify shared,
        // repoint x2, retire b only.
        assert_eq!(plan.steps.len(), 7);
        assert!(matches!(
            plan.steps.last(),
            Some(SharedStoreStep::RetirePerJobCopies { job_id, .. }) if job_id == "b"
        ));
        assert!(!plan.fingerprint.is_empty());
        assert!(plan.summary().contains("saves 100"));
    }

    #[test]
    fn corrupt_chunk_blocks_everything() {
        let plan = plan_shared_store(
            &[inv("a", vec![chunk(1, 100)]), inv("b", vec![chunk(1, 999)])],
            &SharedStorePolicy::default(),
        );
        assert_eq!(plan.verdict, SharedStoreVerdict::Blocked);
        assert!(plan.steps.is_empty());
        assert!(plan.blockers[0].contains("corrupt"));
        // Malformed hash and duplicate job ids also block.
        let bad = plan_shared_store(
            &[
                inv(
                    "a",
                    vec![ChunkRef {
                        sha256_hex: "nope".into(),
                        len: 1,
                    }],
                ),
                inv("a", vec![]),
            ],
            &SharedStorePolicy::default(),
        );
        assert_eq!(bad.verdict, SharedStoreVerdict::Blocked);
        assert_eq!(bad.blockers.len(), 2);
    }

    #[test]
    fn below_floor_is_not_worth_it() {
        let policy = SharedStorePolicy {
            min_saving_bytes: 1_000,
            ..Default::default()
        };
        let plan = plan_shared_store(
            &[inv("a", vec![chunk(1, 10)]), inv("b", vec![chunk(1, 10)])],
            &policy,
        );
        assert_eq!(plan.verdict, SharedStoreVerdict::NotWorthIt);
        assert!(plan.steps.is_empty());
        assert_eq!(plan.saving_bytes, 10);
        // One job can never save.
        let solo = plan_shared_store(&[inv("a", vec![chunk(1, 10)])], &Default::default());
        assert_eq!(solo.verdict, SharedStoreVerdict::NotWorthIt);
        assert_eq!(solo.saving_bytes, 0);
    }

    #[test]
    fn manifest_adapter_counts_legacy() {
        let manifest = SnapshotManifest {
            version: 1,
            snapshot_id: "s1".into(),
            job_id: "a".into(),
            job_name: "A".into(),
            created_unix: 0,
            parent_id: None,
            parent_manifest_sha256: None,
            sources: vec![],
            empty_dirs: vec![],
            symlinks: vec![],
            dirs: vec![],
            files: vec![
                FileEntry {
                    rel_path: "0-f".into(),
                    size: 100,
                    modified_unix: 0,
                    sha256_hex: "00".repeat(32),
                    chunks: vec![chunk(1, 100)],
                    mode: None,
                    hardlink_of: None,
                },
                FileEntry {
                    rel_path: "0-old".into(),
                    size: 42,
                    modified_unix: 0,
                    sha256_hex: "11".repeat(32),
                    chunks: vec![],
                    mode: None,
                    hardlink_of: None,
                },
            ],
        };
        let inv = inventory_from_manifests("a", &[manifest]);
        assert_eq!(inv.chunks.len(), 1);
        assert_eq!((inv.legacy_files, inv.legacy_bytes), (1, 42));
    }
}
