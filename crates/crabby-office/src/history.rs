//! Document-history planner (Leap-11): version-history
//! decisions for Writer / Sheets / Slides documents.
//!
//! The models have undo/redo inside a session, but nothing
//! plans the *persisted* history a host keeps next to a
//! document: manual saves, autosaves, named versions, exports.
//! This module is that pure planning layer over caller-supplied
//! history entries — no filesystem, no clock, no network:
//!
//! * [`plan_history`] — which entries to keep/prune under a
//!   policy (keep-last, daily winners, named/pinned versions
//!   never pruned, autosaves superseded by a manual save expire,
//!   a total-bytes budget prunes oldest unprotected entries
//!   first and says so when it cannot fit).
//! * [`recovery_candidate`] — the crash-recovery question: is
//!   there an autosave newer than the last manual save worth
//!   offering to recover, and how much work would it save?
//! * [`restore_point`] — "give me the version from Tuesday":
//!   nearest entry at or before a target time, with the gap
//!   stated, or the earliest entry after it flagged as such.
//! * A strict bounded text codec ([`encode_entries`] /
//!   [`decode_entries`]) so a host can persist history next to
//!   the document in the crate's own line format.
//!
//! Honest limits: entries are metadata only. This module never
//! reads document bytes, cannot verify that an entry's content
//! still exists, and its prune plan deletes nothing — the host
//! applies it. Duplicate content hashes are reported as
//! redundant copies, not silently merged, because two entries
//! with one hash can still carry different labels/history.
//!
//! Hostile-input posture: entry count, id/label/hash lengths
//! and codec size are capped; duplicate ids and future-dated
//! entries are anomalies that are kept, never pruned; byte sums
//! saturate; ordering is deterministic under duplicate
//! timestamps.

use std::collections::{BTreeMap, HashMap, HashSet};

/// Most history entries one plan/codec will consider.
pub const MAX_HISTORY_ENTRIES: usize = 10_000;
/// Longest encoded history text [`decode_entries`] will parse.
pub const MAX_HISTORY_TEXT_BYTES: usize = 1_048_576;
const MAX_ID_CHARS: usize = 128;
const MAX_LABEL_CHARS: usize = 256;
const MAX_HASH_CHARS: usize = 128;
const DAY: u64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocKind {
    Writer,
    Sheet,
    Slides,
}

impl DocKind {
    pub fn code(self) -> &'static str {
        match self {
            DocKind::Writer => "writer",
            DocKind::Sheet => "sheet",
            DocKind::Slides => "slides",
        }
    }
    pub fn from_code(s: &str) -> Option<DocKind> {
        Some(match s {
            "writer" => DocKind::Writer,
            "sheet" => DocKind::Sheet,
            "slides" => DocKind::Slides,
            _ => return None,
        })
    }
}

/// How a history entry came to exist. Origin drives expiry:
/// autosaves are disposable once superseded; manual saves and
/// named versions are the user's deliberate record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryOrigin {
    Manual,
    Autosave,
    /// A version the user named ("before restructure").
    Named,
    /// An export snapshot (.docx/.pdf/... handed out).
    Export,
    /// Recovered after a crash and kept.
    Recovery,
}

impl HistoryOrigin {
    pub fn code(self) -> &'static str {
        match self {
            HistoryOrigin::Manual => "manual",
            HistoryOrigin::Autosave => "autosave",
            HistoryOrigin::Named => "named",
            HistoryOrigin::Export => "export",
            HistoryOrigin::Recovery => "recovery",
        }
    }
    pub fn from_code(s: &str) -> Option<HistoryOrigin> {
        Some(match s {
            "manual" => HistoryOrigin::Manual,
            "autosave" => HistoryOrigin::Autosave,
            "named" => HistoryOrigin::Named,
            "export" => HistoryOrigin::Export,
            "recovery" => HistoryOrigin::Recovery,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: String,
    pub kind: DocKind,
    pub saved_unix: u64,
    pub bytes: u64,
    /// Content hash as supplied by the host (hex). May be empty
    /// when the host did not hash; empty hashes never count as
    /// duplicates of each other.
    pub content_hash: String,
    /// User label; non-empty labels are treated as named.
    pub label: String,
    pub origin: HistoryOrigin,
    pub pinned: bool,
}

impl HistoryEntry {
    pub fn new(id: impl Into<String>, kind: DocKind, saved_unix: u64) -> Self {
        Self {
            id: id.into(),
            kind,
            saved_unix,
            bytes: 0,
            content_hash: String::new(),
            label: String::new(),
            origin: HistoryOrigin::Manual,
            pinned: false,
        }
    }

    fn is_named(&self) -> bool {
        self.origin == HistoryOrigin::Named || !self.label.trim().is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryPolicy {
    /// Newest entries always kept (any origin).
    pub keep_last: usize,
    /// Newest entry of each of the most recent N days kept.
    pub keep_daily: usize,
    /// Autosaves older than this many days *and* superseded by
    /// a newer manual/named save are prunable. `None` = autosaves
    /// only expire via tiers/budget.
    pub autosave_max_age_days: Option<u64>,
    /// Total bytes budget for kept history. When exceeded, the
    /// oldest unprotected kept entries are pruned until it fits
    /// or only protected entries remain (then the plan warns).
    pub max_total_bytes: Option<u64>,
}

impl Default for HistoryPolicy {
    fn default() -> Self {
        Self {
            keep_last: 10,
            keep_daily: 14,
            autosave_max_age_days: Some(7),
            max_total_bytes: None,
        }
    }
}

impl HistoryPolicy {
    pub fn validate(&self) -> Result<(), String> {
        if self.keep_last > MAX_HISTORY_ENTRIES {
            return Err(format!("keep_last over the {MAX_HISTORY_ENTRIES} limit"));
        }
        if self.keep_daily > 3_660 {
            return Err("keep_daily over the 3660 limit".into());
        }
        if let Some(days) = self.autosave_max_age_days {
            if days > 36_500 {
                return Err("autosave_max_age_days over the 36500 limit".into());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryKeepReason {
    Pinned,
    Named,
    Newest,
    NewestManual,
    KeepLast,
    DailyTier,
    FutureDated,
    Unidentifiable,
}

impl HistoryKeepReason {
    pub fn label(self) -> &'static str {
        match self {
            HistoryKeepReason::Pinned => "pinned",
            HistoryKeepReason::Named => "named version",
            HistoryKeepReason::Newest => "newest entry",
            HistoryKeepReason::NewestManual => "newest manual save",
            HistoryKeepReason::KeepLast => "within keep-last",
            HistoryKeepReason::DailyTier => "daily tier",
            HistoryKeepReason::FutureDated => "future-dated (clock skew)",
            HistoryKeepReason::Unidentifiable => "empty id (unidentifiable)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryAction {
    Keep,
    Prune,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryDecision {
    pub entry_id: String,
    pub saved_unix: u64,
    pub action: HistoryAction,
    pub keep_reasons: Vec<HistoryKeepReason>,
    /// Why it is pruned (empty when kept): tier expiry,
    /// superseded autosave, duplicate content, or budget.
    pub prune_reason: Option<&'static str>,
    pub bytes: u64,
    pub explanation: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryPlan {
    /// Oldest first.
    pub decisions: Vec<HistoryDecision>,
    pub anomalies: Vec<String>,
    pub warnings: Vec<String>,
    pub kept_count: usize,
    pub prune_count: usize,
    pub kept_bytes: u64,
    pub prune_bytes: u64,
}

impl HistoryPlan {
    pub fn summary(&self) -> String {
        format!(
            "{} kept ({} bytes), {} to prune ({} bytes)",
            self.kept_count, self.kept_bytes, self.prune_count, self.prune_bytes
        )
    }

    pub fn explain_lines(&self) -> Vec<String> {
        let mut lines = vec![self.summary()];
        lines.extend(self.warnings.iter().map(|w| format!("warning: {w}")));
        lines.extend(self.anomalies.iter().map(|a| format!("anomaly: {a}")));
        lines.extend(self.decisions.iter().map(|d| d.explanation.clone()));
        lines
    }
}

/// Sort oldest first, deterministic under duplicate timestamps,
/// and report duplicate ids. Duplicates are kept (both copies):
/// a planner must not delete what it cannot tell apart.
fn sorted_entries(
    entries: &[HistoryEntry],
) -> Result<(Vec<HistoryEntry>, Vec<String>, HashSet<String>), String> {
    if entries.len() > MAX_HISTORY_ENTRIES {
        return Err(format!(
            "{} entries over the {MAX_HISTORY_ENTRIES} planner limit",
            entries.len()
        ));
    }
    let mut sorted = entries.to_vec();
    sorted.sort_by(|a, b| {
        a.saved_unix
            .cmp(&b.saved_unix)
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut seen: HashSet<&str> = HashSet::new();
    let mut dup_ids: HashSet<String> = HashSet::new();
    let mut anomalies = Vec::new();
    for e in &sorted {
        if e.id.is_empty() {
            anomalies.push("entry with empty id kept (unidentifiable)".into());
        } else if !seen.insert(e.id.as_str()) && dup_ids.insert(e.id.clone()) {
            anomalies.push(format!("duplicate entry id {:?}; all copies kept", e.id));
        }
    }
    Ok((sorted, anomalies, dup_ids))
}

/// Plan which history entries to keep. Pure; deletes nothing.
pub fn plan_history(
    entries: &[HistoryEntry],
    policy: &HistoryPolicy,
    now_unix: u64,
) -> Result<HistoryPlan, String> {
    policy.validate()?;
    let (sorted, anomalies, dup_ids) = sorted_entries(entries)?;
    let n = sorted.len();

    let non_future: Vec<usize> = (0..n)
        .filter(|&i| sorted[i].saved_unix <= now_unix)
        .collect();
    let newest_idx = non_future.last().copied();
    let newest_manual_idx = non_future
        .iter()
        .rev()
        .find(|&&i| {
            matches!(
                sorted[i].origin,
                HistoryOrigin::Manual | HistoryOrigin::Named
            )
        })
        .copied();
    let keep_last_set: HashSet<usize> = non_future
        .iter()
        .rev()
        .take(policy.keep_last)
        .copied()
        .collect();

    // Daily winners: newest entry of each of the most recent
    // keep_daily day-buckets that contain entries.
    let mut daily_winners: HashSet<usize> = HashSet::new();
    if policy.keep_daily > 0 {
        let mut newest_in_day: BTreeMap<i64, usize> = BTreeMap::new();
        for &i in &non_future {
            newest_in_day.insert((sorted[i].saved_unix / DAY) as i64, i);
        }
        daily_winners = newest_in_day
            .values()
            .rev()
            .take(policy.keep_daily)
            .copied()
            .collect();
    }

    // Newest manual/named save time, for autosave supersession.
    let newest_manual_unix = newest_manual_idx.map(|i| sorted[i].saved_unix);

    // Duplicate content: for a non-empty hash, all but the
    // newest entry carrying it are redundant copies.
    let mut newest_by_hash: HashMap<&str, usize> = HashMap::new();
    for (i, e) in sorted.iter().enumerate() {
        if !e.content_hash.is_empty() {
            newest_by_hash.insert(e.content_hash.as_str(), i);
        }
    }

    let mut reasons: Vec<Vec<HistoryKeepReason>> = vec![Vec::new(); n];
    let mut prune_reason: Vec<Option<&'static str>> = vec![None; n];
    for (i, e) in sorted.iter().enumerate() {
        let r = &mut reasons[i];
        if e.id.is_empty() || dup_ids.contains(&e.id) {
            r.push(HistoryKeepReason::Unidentifiable);
        }
        if e.pinned {
            r.push(HistoryKeepReason::Pinned);
        }
        if e.is_named() {
            r.push(HistoryKeepReason::Named);
        }
        if Some(i) == newest_idx {
            r.push(HistoryKeepReason::Newest);
        }
        if Some(i) == newest_manual_idx {
            r.push(HistoryKeepReason::NewestManual);
        }
        if e.saved_unix > now_unix {
            r.push(HistoryKeepReason::FutureDated);
        }
        if keep_last_set.contains(&i) {
            r.push(HistoryKeepReason::KeepLast);
        }
        if daily_winners.contains(&i) {
            r.push(HistoryKeepReason::DailyTier);
        }
        if r.is_empty() {
            prune_reason[i] = Some(
                if e.origin == HistoryOrigin::Autosave
                    && policy.autosave_max_age_days.is_some_and(|days| {
                        now_unix.saturating_sub(e.saved_unix) > days.saturating_mul(DAY)
                    })
                    && newest_manual_unix.is_some_and(|m| m > e.saved_unix)
                {
                    "autosave superseded by a newer manual save"
                } else if !e.content_hash.is_empty()
                    && newest_by_hash.get(e.content_hash.as_str()) != Some(&i)
                {
                    "duplicate content of a newer entry"
                } else {
                    "outside keep-last and daily tiers"
                },
            );
        }
    }

    // Budget: prune oldest kept-but-unprotected entries until
    // the kept total fits. Protected = pinned, named, newest,
    // newest manual, future-dated, unidentifiable.
    let mut warnings = Vec::new();
    let protected = |i: usize| {
        reasons[i].iter().any(|r| {
            matches!(
                r,
                HistoryKeepReason::Pinned
                    | HistoryKeepReason::Named
                    | HistoryKeepReason::Newest
                    | HistoryKeepReason::NewestManual
                    | HistoryKeepReason::FutureDated
                    | HistoryKeepReason::Unidentifiable
            )
        })
    };
    let mut budget_pruned: HashSet<usize> = HashSet::new();
    if let Some(budget) = policy.max_total_bytes {
        let mut kept_total: u64 = (0..n)
            .filter(|&i| !reasons[i].is_empty())
            .fold(0u64, |acc, i| acc.saturating_add(sorted[i].bytes));
        for i in 0..n {
            if kept_total <= budget {
                break;
            }
            if !reasons[i].is_empty() && !protected(i) {
                budget_pruned.insert(i);
                kept_total = kept_total.saturating_sub(sorted[i].bytes);
            }
        }
        if kept_total > budget {
            warnings.push(format!(
                "kept history is {kept_total} bytes, over the {budget}-byte budget, \
                 and only protected entries remain"
            ));
        }
    }

    let mut decisions = Vec::with_capacity(n);
    let (mut kept_count, mut prune_count) = (0usize, 0usize);
    let (mut kept_bytes, mut prune_bytes) = (0u64, 0u64);
    for (i, e) in sorted.iter().enumerate() {
        let over_budget = budget_pruned.contains(&i);
        let action = if reasons[i].is_empty() || over_budget {
            HistoryAction::Prune
        } else {
            HistoryAction::Keep
        };
        let reason = if over_budget {
            Some("oldest unprotected entry over the bytes budget")
        } else {
            prune_reason[i]
        };
        match action {
            HistoryAction::Keep => {
                kept_count += 1;
                kept_bytes = kept_bytes.saturating_add(e.bytes);
            }
            HistoryAction::Prune => {
                prune_count += 1;
                prune_bytes = prune_bytes.saturating_add(e.bytes);
            }
        }
        let age_days = now_unix.saturating_sub(e.saved_unix) / DAY;
        let explanation = match action {
            HistoryAction::Keep => format!(
                "keep {} ({}d old): {}",
                e.id,
                age_days,
                reasons[i]
                    .iter()
                    .map(|r| r.label())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            HistoryAction::Prune => format!(
                "prune {} ({}d old): {}",
                e.id,
                age_days,
                reason.unwrap_or("outside retention")
            ),
        };
        decisions.push(HistoryDecision {
            entry_id: e.id.clone(),
            saved_unix: e.saved_unix,
            action,
            keep_reasons: if action == HistoryAction::Keep {
                reasons[i].clone()
            } else {
                Vec::new()
            },
            prune_reason: if action == HistoryAction::Prune {
                reason
            } else {
                None
            },
            bytes: e.bytes,
            explanation,
        });
    }

    Ok(HistoryPlan {
        decisions,
        anomalies,
        warnings,
        kept_count,
        prune_count,
        kept_bytes,
        prune_bytes,
    })
}

/// Crash-recovery candidate: newest autosave/recovery entry
/// strictly newer than the newest manual/named save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryCandidate {
    pub entry: HistoryEntry,
    /// Seconds of work after the last manual save that only
    /// this entry holds (0 when there is no manual save).
    pub unsaved_secs: u64,
    pub has_manual_save: bool,
    /// Entry is future-dated relative to `now_unix`: recover
    /// with care, the clock that wrote it was skewed.
    pub future_dated: bool,
}

pub fn recovery_candidate(
    entries: &[HistoryEntry],
    now_unix: u64,
) -> Result<Option<RecoveryCandidate>, String> {
    let (sorted, _, _) = sorted_entries(entries)?;
    let newest_manual = sorted
        .iter()
        .filter(|e| matches!(e.origin, HistoryOrigin::Manual | HistoryOrigin::Named))
        .map(|e| e.saved_unix)
        .max();
    let candidate = sorted
        .iter()
        .filter(|e| matches!(e.origin, HistoryOrigin::Autosave | HistoryOrigin::Recovery))
        .filter(|e| newest_manual.is_none_or(|m| e.saved_unix > m))
        .max_by(|a, b| {
            a.saved_unix
                .cmp(&b.saved_unix)
                .then_with(|| a.id.cmp(&b.id))
        });
    Ok(candidate.map(|e| RecoveryCandidate {
        unsaved_secs: newest_manual.map_or(0, |m| e.saved_unix.saturating_sub(m)),
        has_manual_save: newest_manual.is_some(),
        future_dated: e.saved_unix > now_unix,
        entry: e.clone(),
    }))
}

/// "The version from time T": nearest entry at or before the
/// target, else the earliest after it (flagged).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestorePoint {
    pub entry: HistoryEntry,
    /// True when no entry exists at or before the target and
    /// this is the earliest entry after it.
    pub after_target: bool,
    /// Distance in seconds between the entry and the target.
    pub delta_secs: u64,
}

pub fn restore_point(
    entries: &[HistoryEntry],
    target_unix: u64,
) -> Result<Option<RestorePoint>, String> {
    let (sorted, _, _) = sorted_entries(entries)?;
    if let Some(e) = sorted.iter().rev().find(|e| e.saved_unix <= target_unix) {
        return Ok(Some(RestorePoint {
            delta_secs: target_unix - e.saved_unix,
            after_target: false,
            entry: e.clone(),
        }));
    }
    Ok(sorted.first().map(|e| RestorePoint {
        delta_secs: e.saved_unix.saturating_sub(target_unix),
        after_target: true,
        entry: e.clone(),
    }))
}

/// Encode entries in the crate line format:
/// `id|kind|saved_unix|bytes|hash|origin|pinned|label` per
/// line, fields escaped with the crate escaper.
pub fn encode_entries(entries: &[HistoryEntry]) -> Result<String, String> {
    if entries.len() > MAX_HISTORY_ENTRIES {
        return Err(format!("over the {MAX_HISTORY_ENTRIES} entry limit"));
    }
    let mut out = String::from("crabby-office-history 1\n");
    for e in entries {
        validate_entry(e)?;
        out.push_str(&format!(
            "{}|{}|{}|{}|{}|{}|{}|{}\n",
            crate::esc(&e.id),
            e.kind.code(),
            e.saved_unix,
            e.bytes,
            crate::esc(&e.content_hash),
            e.origin.code(),
            u8::from(e.pinned),
            crate::esc(&e.label),
        ));
    }
    Ok(out)
}

fn validate_entry(e: &HistoryEntry) -> Result<(), String> {
    if e.id.chars().count() > MAX_ID_CHARS {
        return Err(format!("entry id over {MAX_ID_CHARS} characters"));
    }
    if e.label.chars().count() > MAX_LABEL_CHARS {
        return Err(format!("entry label over {MAX_LABEL_CHARS} characters"));
    }
    if e.content_hash.chars().count() > MAX_HASH_CHARS {
        return Err(format!("content hash over {MAX_HASH_CHARS} characters"));
    }
    Ok(())
}

/// Parse [`encode_entries`] output. Strict: bad header, wrong
/// field count, unknown kind/origin, non-numeric numbers and
/// oversized fields are errors with line numbers, never
/// silently skipped entries.
pub fn decode_entries(text: &str) -> Result<Vec<HistoryEntry>, String> {
    if text.len() > MAX_HISTORY_TEXT_BYTES {
        return Err(format!(
            "history text over the {MAX_HISTORY_TEXT_BYTES}-byte limit"
        ));
    }
    let mut lines = text.lines();
    match lines.next() {
        Some("crabby-office-history 1") => {}
        other => return Err(format!("bad history header {other:?}")),
    }
    let mut out = Vec::new();
    for (idx, line) in lines.enumerate() {
        let lineno = idx + 2;
        if line.is_empty() {
            continue;
        }
        if out.len() >= MAX_HISTORY_ENTRIES {
            return Err(format!("over the {MAX_HISTORY_ENTRIES} entry limit"));
        }
        let fields = crate::split_fields(line);
        if fields.len() != 8 {
            return Err(format!(
                "history line {lineno}: expected 8 fields, got {}",
                fields.len()
            ));
        }
        let num = |v: &str, what: &str| -> Result<u64, String> {
            v.parse::<u64>()
                .map_err(|_| format!("history line {lineno}: bad {what} {v:?}"))
        };
        let entry = HistoryEntry {
            id: fields[0].clone(),
            kind: DocKind::from_code(&fields[1])
                .ok_or_else(|| format!("history line {lineno}: unknown kind {:?}", fields[1]))?,
            saved_unix: num(&fields[2], "saved_unix")?,
            bytes: num(&fields[3], "bytes")?,
            content_hash: fields[4].clone(),
            origin: HistoryOrigin::from_code(&fields[5])
                .ok_or_else(|| format!("history line {lineno}: unknown origin {:?}", fields[5]))?,
            pinned: match fields[6].as_str() {
                "0" => false,
                "1" => true,
                v => return Err(format!("history line {lineno}: bad pinned flag {v:?}")),
            },
            label: fields[7].clone(),
        };
        validate_entry(&entry).map_err(|e| format!("history line {lineno}: {e}"))?;
        out.push(entry);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_797_336_000; // 2026-12-15 12:00 UTC

    fn entry(id: &str, age_days: u64, origin: HistoryOrigin) -> HistoryEntry {
        let mut e = HistoryEntry::new(id, DocKind::Writer, NOW - age_days * DAY);
        e.origin = origin;
        e.bytes = 1_000;
        e
    }

    #[test]
    fn named_pinned_and_newest_manual_survive() {
        let mut named = entry("named", 300, HistoryOrigin::Named);
        named.label = "before restructure".into();
        let mut pinned = entry("pinned", 200, HistoryOrigin::Autosave);
        pinned.pinned = true;
        let entries = vec![
            named,
            pinned,
            entry("old-manual", 100, HistoryOrigin::Manual),
            entry("new-manual", 1, HistoryOrigin::Manual),
        ];
        let policy = HistoryPolicy {
            keep_last: 0,
            keep_daily: 0,
            ..HistoryPolicy::default()
        };
        let plan = plan_history(&entries, &policy, NOW).unwrap();
        let action = |id: &str| {
            plan.decisions
                .iter()
                .find(|d| d.entry_id == id)
                .unwrap()
                .action
        };
        assert_eq!(action("named"), HistoryAction::Keep);
        assert_eq!(action("pinned"), HistoryAction::Keep);
        assert_eq!(action("new-manual"), HistoryAction::Keep);
        assert_eq!(action("old-manual"), HistoryAction::Prune);
    }

    #[test]
    fn superseded_autosaves_expire_but_recent_ones_keep() {
        let entries = vec![
            entry("auto-old", 30, HistoryOrigin::Autosave),
            entry("manual", 10, HistoryOrigin::Manual),
            entry("auto-new", 0, HistoryOrigin::Autosave),
        ];
        let policy = HistoryPolicy {
            keep_last: 1,
            keep_daily: 0,
            autosave_max_age_days: Some(7),
            max_total_bytes: None,
        };
        let plan = plan_history(&entries, &policy, NOW).unwrap();
        let old = plan
            .decisions
            .iter()
            .find(|d| d.entry_id == "auto-old")
            .unwrap();
        assert_eq!(old.action, HistoryAction::Prune);
        assert_eq!(
            old.prune_reason,
            Some("autosave superseded by a newer manual save")
        );
        assert_eq!(plan.kept_count, 2);
    }

    #[test]
    fn budget_prunes_oldest_unprotected_and_warns_when_stuck() {
        let mut entries: Vec<HistoryEntry> = (0..10)
            .map(|i| entry(&format!("e{i}"), 20 - i, HistoryOrigin::Manual))
            .collect();
        entries[0].pinned = true; // oldest, protected
        let policy = HistoryPolicy {
            keep_last: 10,
            keep_daily: 0,
            autosave_max_age_days: None,
            max_total_bytes: Some(5_000),
        };
        let plan = plan_history(&entries, &policy, NOW).unwrap();
        assert_eq!(plan.kept_bytes, 5_000);
        assert_eq!(
            plan.decisions[0].action,
            HistoryAction::Keep,
            "pinned oldest survives the budget"
        );
        assert!(plan
            .decisions
            .iter()
            .any(|d| d.prune_reason == Some("oldest unprotected entry over the bytes budget")));

        // Budget below the protected floor: warn, keep protected.
        let policy = HistoryPolicy {
            max_total_bytes: Some(500),
            ..policy
        };
        let plan = plan_history(&entries, &policy, NOW).unwrap();
        assert!(!plan.warnings.is_empty());
        assert_eq!(plan.decisions[0].action, HistoryAction::Keep);
    }

    #[test]
    fn recovery_candidate_finds_unsaved_work() {
        let entries = vec![
            entry("manual", 1, HistoryOrigin::Manual),
            entry("auto", 0, HistoryOrigin::Autosave),
        ];
        // autosave is 12h after the manual save in this fixture
        // only if ages differ by a day; assert the shape instead.
        let cand = recovery_candidate(&entries, NOW).unwrap().unwrap();
        assert_eq!(cand.entry.id, "auto");
        assert!(cand.has_manual_save);
        assert_eq!(cand.unsaved_secs, DAY);
        assert!(!cand.future_dated);

        // Manual save after the autosave: nothing to recover.
        let entries = vec![
            entry("auto", 2, HistoryOrigin::Autosave),
            entry("manual", 1, HistoryOrigin::Manual),
        ];
        assert!(recovery_candidate(&entries, NOW).unwrap().is_none());

        // No manual save at all: autosave is the only copy.
        let entries = vec![entry("auto", 1, HistoryOrigin::Autosave)];
        let cand = recovery_candidate(&entries, NOW).unwrap().unwrap();
        assert!(!cand.has_manual_save);

        // Future-dated autosave is flagged, not hidden.
        let mut future = entry("auto", 0, HistoryOrigin::Autosave);
        future.saved_unix = NOW + DAY;
        let cand = recovery_candidate(&[future], NOW).unwrap().unwrap();
        assert!(cand.future_dated);
    }

    #[test]
    fn restore_point_nearest_at_or_before() {
        let entries = vec![
            entry("a", 10, HistoryOrigin::Manual),
            entry("b", 5, HistoryOrigin::Manual),
            entry("c", 1, HistoryOrigin::Manual),
        ];
        let rp = restore_point(&entries, NOW - 3 * DAY).unwrap().unwrap();
        assert_eq!(rp.entry.id, "b");
        assert!(!rp.after_target);
        assert_eq!(rp.delta_secs, 2 * DAY);
        // Before everything: earliest after, flagged.
        let rp = restore_point(&entries, NOW - 30 * DAY).unwrap().unwrap();
        assert_eq!(rp.entry.id, "a");
        assert!(rp.after_target);
        assert!(restore_point(&[], NOW).unwrap().is_none());
    }

    #[test]
    fn codec_roundtrip_and_hostile_input() {
        let mut e = entry("v1", 2, HistoryOrigin::Named);
        e.label = "draft | with \\ escapes\nand newline".into();
        e.content_hash = "abc123".into();
        e.pinned = true;
        let text = encode_entries(&[e.clone()]).unwrap();
        assert_eq!(decode_entries(&text).unwrap(), vec![e]);

        assert!(decode_entries("garbage\n").is_err());
        assert!(decode_entries("crabby-office-history 1\nonly|three|fields\n").is_err());
        assert!(decode_entries("crabby-office-history 1\nv1|writer|soon|10||manual|0|\n").is_err());
        assert!(decode_entries("crabby-office-history 1\nv1|scroll|100|10||manual|0|\n").is_err());
        assert!(decode_entries(&"x".repeat(MAX_HISTORY_TEXT_BYTES + 1)).is_err());
        // Oversized label refused on encode and decode.
        let mut big = entry("v", 1, HistoryOrigin::Manual);
        big.label = "x".repeat(MAX_LABEL_CHARS + 1);
        assert!(encode_entries(&[big]).is_err());
    }

    #[test]
    fn duplicates_future_and_caps() {
        let entries = vec![
            entry("dup", 100, HistoryOrigin::Manual),
            entry("dup", 90, HistoryOrigin::Manual),
            entry("new", 0, HistoryOrigin::Manual),
        ];
        let policy = HistoryPolicy {
            keep_last: 0,
            keep_daily: 0,
            ..HistoryPolicy::default()
        };
        let plan = plan_history(&entries, &policy, NOW).unwrap();
        assert!(plan
            .decisions
            .iter()
            .filter(|d| d.entry_id == "dup")
            .all(|d| d.action == HistoryAction::Keep));
        assert!(plan.anomalies.iter().any(|a| a.contains("duplicate")));

        let mut future = entry("future", 0, HistoryOrigin::Autosave);
        future.saved_unix = NOW + 30 * DAY;
        let plan = plan_history(
            &[future, entry("new", 0, HistoryOrigin::Manual)],
            &policy,
            NOW,
        )
        .unwrap();
        assert_eq!(plan.kept_count, 2);

        let many: Vec<HistoryEntry> = (0..=MAX_HISTORY_ENTRIES)
            .map(|i| entry(&format!("e{i}"), 1, HistoryOrigin::Manual))
            .collect();
        assert!(plan_history(&many, &policy, NOW).is_err());
        // Saturating byte sums.
        let mut a = entry("a", 50, HistoryOrigin::Manual);
        a.bytes = u64::MAX;
        let mut b = entry("b", 40, HistoryOrigin::Manual);
        b.bytes = u64::MAX;
        let plan = plan_history(
            &[a, b, entry("new", 0, HistoryOrigin::Manual)],
            &policy,
            NOW,
        )
        .unwrap();
        assert_eq!(plan.prune_bytes, u64::MAX);
    }

    #[test]
    fn daily_tier_and_duplicate_content() {
        // Two entries a day for 30 days; keep_daily 7 keeps the
        // newest of each of the last 7 days.
        let mut entries = Vec::new();
        for d in 0..30u64 {
            entries.push(entry(&format!("d{d}-am"), 29 - d, HistoryOrigin::Manual));
            let mut pm = entry(&format!("d{d}-pm"), 29 - d, HistoryOrigin::Manual);
            pm.saved_unix += 3600;
            entries.push(pm);
        }
        let policy = HistoryPolicy {
            keep_last: 0,
            keep_daily: 7,
            autosave_max_age_days: None,
            max_total_bytes: None,
        };
        let plan = plan_history(&entries, &policy, NOW).unwrap();
        let daily_kept = plan
            .decisions
            .iter()
            .filter(|d| d.keep_reasons.contains(&HistoryKeepReason::DailyTier))
            .count();
        assert_eq!(daily_kept, 7);

        // Same hash: older copy is redundant, newest kept.
        let mut a = entry("a", 20, HistoryOrigin::Manual);
        a.content_hash = "same".into();
        let mut b = entry("b", 10, HistoryOrigin::Manual);
        b.content_hash = "same".into();
        let policy = HistoryPolicy {
            keep_last: 1,
            keep_daily: 0,
            autosave_max_age_days: None,
            max_total_bytes: None,
        };
        let plan = plan_history(&[a, b], &policy, NOW).unwrap();
        assert_eq!(
            plan.decisions[0].prune_reason,
            Some("duplicate content of a newer entry")
        );
    }
}
