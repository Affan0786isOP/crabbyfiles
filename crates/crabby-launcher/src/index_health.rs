//! Launcher index freshness, broken-shortcut diagnosis and repair
//! planning.
//!
//! Pure analysis over [`AppEntry`] values plus caller-supplied
//! observations (did the target exist when last probed?). This module
//! never touches the filesystem, never launches anything and never
//! edits a shortcut: it produces a *repair plan* a human or a gated
//! helper can review. Guessing a replacement target is labelled with
//! a confidence score, never applied silently — a Start menu that
//! quietly rewires shortcuts is worse than one that admits a target
//! is gone.
//!
//! Hostile-input posture: entry/observation lists are capped, field
//! lengths are bounded before any edit-distance work, control
//! characters are flagged, and shell metacharacters in a program
//! path are treated as suspicious because launching here is
//! shell-free by design.

use std::collections::BTreeMap;

use crate::registry::{AppEntry, AppSource};

pub const MAX_ENTRIES: usize = 8192;
pub const MAX_OBSERVATIONS: usize = 8192;
pub const MAX_FIELD_CHARS: usize = 512;
/// Edit-distance inputs are truncated to this many chars so a hostile
/// name cannot turn suggestion scoring quadratic without bound.
pub const MAX_COMPARE_CHARS: usize = 96;

const DAY: i64 = 86_400;

/// What a probe observed about one entry's target. `None` means "not
/// probed" — unknown, never assumed present or absent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetObservation {
    pub entry_id: String,
    pub program_exists: Option<bool>,
    pub working_dir_exists: Option<bool>,
    pub icon_exists: Option<bool>,
    pub observed_unix: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreshnessPolicy {
    /// Observation older than this is stale evidence.
    pub stale_after_secs: i64,
    /// Whole-index rescan interval.
    pub rescan_interval_secs: i64,
}

impl Default for FreshnessPolicy {
    fn default() -> Self {
        FreshnessPolicy {
            stale_after_secs: 7 * DAY,
            rescan_interval_secs: DAY,
        }
    }
}

impl FreshnessPolicy {
    pub fn sanitized(self) -> Self {
        FreshnessPolicy {
            stale_after_secs: self.stale_after_secs.clamp(3600, 365 * DAY),
            rescan_interval_secs: self.rescan_interval_secs.clamp(300, 90 * DAY),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warning,
    Broken,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssueKind {
    MissingId,
    DuplicateId,
    DuplicateNameAndProgram,
    EmptyName,
    EmptyArgvButLaunchable,
    NotLaunchableWithoutReason,
    ProgramMissing,
    ProgramNotProbed,
    RelativeProgramPath,
    ShellMetacharacters,
    WorkingDirMissing,
    IconMissing,
    StaleObservation,
    FutureObservation,
    OversizedField,
    ControlCharacters,
    DemoFixtureInRealIndex,
}

impl IssueKind {
    pub fn label(self) -> &'static str {
        match self {
            IssueKind::MissingId => "missing id",
            IssueKind::DuplicateId => "duplicate id",
            IssueKind::DuplicateNameAndProgram => "duplicate name and program",
            IssueKind::EmptyName => "empty name",
            IssueKind::EmptyArgvButLaunchable => "marked launchable but argv is empty",
            IssueKind::NotLaunchableWithoutReason => "not launchable and no reason given",
            IssueKind::ProgramMissing => "program target missing",
            IssueKind::ProgramNotProbed => "program target never probed",
            IssueKind::RelativeProgramPath => "relative program path",
            IssueKind::ShellMetacharacters => "shell metacharacters in program path",
            IssueKind::WorkingDirMissing => "working directory missing",
            IssueKind::IconMissing => "icon missing",
            IssueKind::StaleObservation => "observation is stale",
            IssueKind::FutureObservation => "observation timestamp in the future",
            IssueKind::OversizedField => "oversized field",
            IssueKind::ControlCharacters => "control characters in field",
            IssueKind::DemoFixtureInRealIndex => "demo fixture in a real index",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub kind: IssueKind,
    pub severity: Severity,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EntryHealth {
    pub entry_id: String,
    pub name: String,
    pub score: u8,
    pub broken: bool,
    pub issues: Vec<Issue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepairAction {
    /// Re-probe the target before deciding anything.
    ReprobeTarget,
    /// Mark unlaunchable with an honest reason (planner only).
    MarkUnlaunchable,
    /// Drop the duplicate, keeping `keep_id`.
    DropDuplicate,
    /// Clear a working directory that no longer exists.
    ClearWorkingDir,
    /// Fall back to the generic glyph; cosmetic only.
    UseGenericIcon,
    /// Remove a demo fixture from a real index.
    RemoveDemoFixture,
    /// Point at a suggested replacement after human confirmation.
    RepointToSuggestion,
    /// Rescan the whole index.
    RefreshIndex,
}

impl RepairAction {
    pub fn label(self) -> &'static str {
        match self {
            RepairAction::ReprobeTarget => "re-probe target",
            RepairAction::MarkUnlaunchable => "mark unlaunchable with reason",
            RepairAction::DropDuplicate => "drop duplicate",
            RepairAction::ClearWorkingDir => "clear missing working directory",
            RepairAction::UseGenericIcon => "use generic icon",
            RepairAction::RemoveDemoFixture => "remove demo fixture",
            RepairAction::RepointToSuggestion => "repoint to suggested target",
            RepairAction::RefreshIndex => "refresh index",
        }
    }
}

/// One planned repair. Nothing here executes; `safe_automatic` only
/// means the change is reversible and loses no user data if a future
/// gated applier chooses to run it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepairStep {
    pub entry_id: String,
    pub action: RepairAction,
    pub rationale: String,
    pub safe_automatic: bool,
    pub requires_confirmation: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IndexHealthReport {
    pub entries: Vec<EntryHealth>,
    pub total_entries: usize,
    pub truncated_entries: usize,
    pub broken_entries: usize,
    pub duplicate_ids: Vec<String>,
    pub repair_plan: Vec<RepairStep>,
    pub summary: String,
}

fn clean(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_FIELD_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

fn issue(kind: IssueKind, severity: Severity, detail: impl Into<String>) -> Issue {
    Issue {
        kind,
        severity,
        detail: detail.into(),
    }
}

fn has_control(s: &str) -> bool {
    s.chars().any(|c| c.is_control())
}

fn oversized(s: &str) -> bool {
    s.chars().count() > MAX_FIELD_CHARS
}

/// True for paths that are absolute on either platform family.
/// `C:\...`, `\\server\share`, `/usr/bin/...` count; `bin/app` and
/// bare `app` do not (bare names may still resolve via PATH, which is
/// why this is a warning, not breakage).
pub fn is_absolute_program(program: &str) -> bool {
    let p = program.trim();
    if p.starts_with('/') || p.starts_with("\\\\") {
        return true;
    }
    let bytes = p.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn has_shell_metachars(program: &str) -> bool {
    // Spaces and parentheses are legal in real paths; command
    // separators, substitution and redirection are not.
    program
        .chars()
        .any(|c| matches!(c, ';' | '|' | '&' | '$' | '`' | '<' | '>' | '\n' | '\r'))
}

/// Assess the whole index. `real_index` should be false only for
/// `--demo`/QA renders, where demo fixtures are expected.
pub fn assess_index(
    entries: &[AppEntry],
    observations: &[TargetObservation],
    now_unix: i64,
    policy: &FreshnessPolicy,
    real_index: bool,
) -> IndexHealthReport {
    let policy = policy.sanitized();
    let total_entries = entries.len();
    let truncated_entries = total_entries.saturating_sub(MAX_ENTRIES);
    let entries = &entries[..entries.len().min(MAX_ENTRIES)];

    let mut obs_by_id: BTreeMap<&str, &TargetObservation> = BTreeMap::new();
    for obs in observations.iter().take(MAX_OBSERVATIONS) {
        // Keep the freshest observation per id.
        match obs_by_id.get(obs.entry_id.as_str()) {
            Some(existing) if existing.observed_unix >= obs.observed_unix => {}
            _ => {
                obs_by_id.insert(obs.entry_id.as_str(), obs);
            }
        }
    }

    let mut seen_ids: Vec<String> = Vec::new();
    let mut duplicate_ids: Vec<String> = Vec::new();
    let mut seen_name_program: Vec<(String, String, String)> = Vec::new();
    let mut health: Vec<EntryHealth> = Vec::new();
    let mut repair_plan: Vec<RepairStep> = Vec::new();

    for entry in entries {
        let mut score: i32 = 100;
        let mut issues: Vec<Issue> = Vec::new();
        let id = clean(&entry.id);
        let name = clean(&entry.name);
        let program = entry.program().map(clean).unwrap_or_default();

        if id.is_empty() {
            score -= 40;
            issues.push(issue(
                IssueKind::MissingId,
                Severity::Broken,
                "entry has no id",
            ));
        } else if seen_ids.contains(&id) {
            score -= 30;
            if !duplicate_ids.contains(&id) && duplicate_ids.len() < 64 {
                duplicate_ids.push(id.clone());
            }
            issues.push(issue(
                IssueKind::DuplicateId,
                Severity::Broken,
                "another entry shares this id; pins/recents would be ambiguous",
            ));
            repair_plan.push(RepairStep {
                entry_id: id.clone(),
                action: RepairAction::DropDuplicate,
                rationale: "keep the first entry with this id, drop this one".into(),
                safe_automatic: false,
                requires_confirmation: true,
            });
        } else {
            seen_ids.push(id.clone());
        }

        if name.is_empty() {
            score -= 20;
            issues.push(issue(
                IssueKind::EmptyName,
                Severity::Warning,
                "entry has no display name",
            ));
        }
        for (field, value) in [
            ("id", entry.id.as_str()),
            ("name", entry.name.as_str()),
            ("description", entry.description.as_str()),
            ("note", entry.note.as_str()),
        ] {
            if has_control(value) {
                score -= 5;
                issues.push(issue(
                    IssueKind::ControlCharacters,
                    Severity::Info,
                    format!("{field} contains control characters"),
                ));
            }
            if oversized(value) {
                score -= 5;
                issues.push(issue(
                    IssueKind::OversizedField,
                    Severity::Info,
                    format!("{field} exceeds {MAX_FIELD_CHARS} characters"),
                ));
            }
        }

        if entry.launchable && entry.argv.is_empty() {
            score -= 50;
            issues.push(issue(
                IssueKind::EmptyArgvButLaunchable,
                Severity::Broken,
                "launchable flag set but there is no program to launch",
            ));
            repair_plan.push(RepairStep {
                entry_id: id.clone(),
                action: RepairAction::MarkUnlaunchable,
                rationale: "no argv; show the honest reason instead of failing on click".into(),
                safe_automatic: true,
                requires_confirmation: false,
            });
        }
        if !entry.launchable && entry.note.trim().is_empty() && !entry.argv.is_empty() {
            score -= 10;
            issues.push(issue(
                IssueKind::NotLaunchableWithoutReason,
                Severity::Warning,
                "entry is not launchable but carries no explanation",
            ));
        }

        if !program.is_empty() {
            if has_shell_metachars(&program) {
                score -= 30;
                issues.push(issue(
                    IssueKind::ShellMetacharacters,
                    Severity::Broken,
                    "program path contains shell metacharacters; launching is shell-free, so this entry is malformed or hostile",
                ));
                repair_plan.push(RepairStep {
                    entry_id: id.clone(),
                    action: RepairAction::MarkUnlaunchable,
                    rationale: "never spawn a program path with shell syntax".into(),
                    safe_automatic: true,
                    requires_confirmation: false,
                });
            } else if !is_absolute_program(&program) {
                score -= 10;
                issues.push(issue(
                    IssueKind::RelativeProgramPath,
                    Severity::Warning,
                    "program path is relative; resolution depends on PATH/current directory",
                ));
            }
            let key = (name.to_ascii_lowercase(), program.to_ascii_lowercase());
            if let Some((_, _, first_id)) = seen_name_program
                .iter()
                .find(|(n, p, _)| *n == key.0 && *p == key.1)
            {
                if *first_id != id {
                    score -= 15;
                    issues.push(issue(
                        IssueKind::DuplicateNameAndProgram,
                        Severity::Warning,
                        format!("same name and program as entry '{first_id}'"),
                    ));
                    repair_plan.push(RepairStep {
                        entry_id: id.clone(),
                        action: RepairAction::DropDuplicate,
                        rationale: format!("duplicate of '{first_id}'"),
                        safe_automatic: false,
                        requires_confirmation: true,
                    });
                }
            } else {
                seen_name_program.push((key.0, key.1, id.clone()));
            }
        }

        if real_index && entry.source == AppSource::DemoFixture {
            score -= 25;
            issues.push(issue(
                IssueKind::DemoFixtureInRealIndex,
                Severity::Warning,
                "demo fixture leaked into a real index",
            ));
            repair_plan.push(RepairStep {
                entry_id: id.clone(),
                action: RepairAction::RemoveDemoFixture,
                rationale: "fixtures belong in demo/QA renders only".into(),
                safe_automatic: true,
                requires_confirmation: false,
            });
        }

        match obs_by_id.get(entry.id.as_str()) {
            None => {
                if entry.launchable && !program.is_empty() {
                    score -= 10;
                    issues.push(issue(
                        IssueKind::ProgramNotProbed,
                        Severity::Info,
                        "target existence has never been probed",
                    ));
                    repair_plan.push(RepairStep {
                        entry_id: id.clone(),
                        action: RepairAction::ReprobeTarget,
                        rationale: "no observation on record".into(),
                        safe_automatic: true,
                        requires_confirmation: false,
                    });
                }
            }
            Some(obs) => {
                if obs.observed_unix > now_unix.saturating_add(300) {
                    score -= 10;
                    issues.push(issue(
                        IssueKind::FutureObservation,
                        Severity::Warning,
                        "observation timestamp is in the future; freshness unknown",
                    ));
                } else if now_unix.saturating_sub(obs.observed_unix) > policy.stale_after_secs {
                    score -= 10;
                    issues.push(issue(
                        IssueKind::StaleObservation,
                        Severity::Warning,
                        "observation is older than the freshness policy",
                    ));
                    repair_plan.push(RepairStep {
                        entry_id: id.clone(),
                        action: RepairAction::ReprobeTarget,
                        rationale: "stale observation".into(),
                        safe_automatic: true,
                        requires_confirmation: false,
                    });
                }
                match obs.program_exists {
                    Some(false) if entry.launchable => {
                        score -= 60;
                        issues.push(issue(
                            IssueKind::ProgramMissing,
                            Severity::Broken,
                            format!("program '{program}' did not exist when probed"),
                        ));
                        repair_plan.push(RepairStep {
                            entry_id: id.clone(),
                            action: RepairAction::RepointToSuggestion,
                            rationale:
                                "target missing; offer ranked replacements, never rewire silently"
                                    .into(),
                            safe_automatic: false,
                            requires_confirmation: true,
                        });
                    }
                    Some(false) => {
                        score -= 10;
                        issues.push(issue(
                            IssueKind::ProgramMissing,
                            Severity::Info,
                            "program missing (entry already unlaunchable)",
                        ));
                    }
                    _ => {}
                }
                if obs.working_dir_exists == Some(false) && entry.working_dir.is_some() {
                    score -= 15;
                    issues.push(issue(
                        IssueKind::WorkingDirMissing,
                        Severity::Warning,
                        "working directory no longer exists; launch would fail or start elsewhere",
                    ));
                    repair_plan.push(RepairStep {
                        entry_id: id.clone(),
                        action: RepairAction::ClearWorkingDir,
                        rationale: "inherit the launcher directory instead".into(),
                        safe_automatic: true,
                        requires_confirmation: false,
                    });
                }
                if obs.icon_exists == Some(false) && !entry.icon_name.trim().is_empty() {
                    score -= 5;
                    issues.push(issue(
                        IssueKind::IconMissing,
                        Severity::Info,
                        "icon file missing; generic glyph will show",
                    ));
                    repair_plan.push(RepairStep {
                        entry_id: id.clone(),
                        action: RepairAction::UseGenericIcon,
                        rationale: "cosmetic fallback".into(),
                        safe_automatic: true,
                        requires_confirmation: false,
                    });
                }
            }
        }

        let broken = issues.iter().any(|i| i.severity == Severity::Broken);
        health.push(EntryHealth {
            entry_id: id,
            name,
            score: score.clamp(0, 100) as u8,
            broken,
            issues,
        });
    }

    let broken_entries = health.iter().filter(|h| h.broken).count();
    // Worst first, stable by id.
    health.sort_by(|a, b| {
        b.broken
            .cmp(&a.broken)
            .then(a.score.cmp(&b.score))
            .then(a.entry_id.cmp(&b.entry_id))
    });
    // Cap the plan so a pathological index cannot produce an
    // unbounded repair list; the summary still reports totals.
    repair_plan.truncate(MAX_ENTRIES);

    let summary = format!(
        "{} entries assessed, {} broken, {} duplicate id(s), {} repair step(s) planned{}",
        health.len(),
        broken_entries,
        duplicate_ids.len(),
        repair_plan.len(),
        if truncated_entries > 0 {
            format!(", {truncated_entries} entr(ies) beyond cap not assessed")
        } else {
            String::new()
        },
    );

    IndexHealthReport {
        entries: health,
        total_entries,
        truncated_entries,
        broken_entries,
        duplicate_ids,
        repair_plan,
        summary,
    }
}

/// Bounded Levenshtein distance (inputs truncated first).
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().take(MAX_COMPARE_CHARS).collect();
    let b: Vec<char> = b.chars().take(MAX_COMPARE_CHARS).collect();
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur: Vec<usize> = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Program basename without directory or known executable suffix,
/// lower-cased, for comparison.
pub fn program_stem(program: &str) -> String {
    let base = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .trim()
        .to_ascii_lowercase();
    for suffix in [".exe", ".bat", ".cmd", ".lnk", ".desktop", ".app"] {
        if let Some(stripped) = base.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    base
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReplacementSuggestion {
    pub entry_id: String,
    pub name: String,
    pub program: String,
    /// 0..=100. Below 50 is a guess and labelled as such by callers.
    pub confidence: u8,
    pub reasons: Vec<String>,
}

/// Rank plausible replacements for a broken entry among launchable
/// candidates. Pure ranking: applying one always needs confirmation.
pub fn suggest_replacements(
    broken: &AppEntry,
    candidates: &[AppEntry],
    max_suggestions: usize,
) -> Vec<ReplacementSuggestion> {
    let cap = max_suggestions.clamp(1, 20);
    let broken_stem = program_stem(broken.program().unwrap_or_default());
    let broken_name = clean(&broken.name).to_ascii_lowercase();
    let mut out: Vec<ReplacementSuggestion> = Vec::new();

    for cand in candidates.iter().take(MAX_ENTRIES) {
        if cand.id == broken.id || !cand.launchable || cand.argv.is_empty() {
            continue;
        }
        let program = clean(cand.program().unwrap_or_default());
        if program.is_empty() || has_shell_metachars(&program) {
            continue;
        }
        let stem = program_stem(&program);
        let mut confidence: i32 = 0;
        let mut reasons: Vec<String> = Vec::new();

        if !broken_stem.is_empty() && stem == broken_stem {
            confidence += 60;
            reasons.push("same program name in a new location".into());
        } else if !broken_stem.is_empty() {
            let dist = edit_distance(&broken_stem, &stem);
            let longest = broken_stem.chars().count().max(stem.chars().count()).max(1);
            if dist <= 2 && longest >= 4 {
                confidence += 35;
                reasons.push(format!("program name differs by {dist} edit(s)"));
            }
            if stem.starts_with(&broken_stem) || broken_stem.starts_with(&stem) {
                if broken_stem.chars().count() >= 3 {
                    confidence += 20;
                    reasons.push("one program name is a prefix of the other".into());
                }
            }
        }
        let cand_name = clean(&cand.name).to_ascii_lowercase();
        if !broken_name.is_empty() && cand_name == broken_name {
            confidence += 30;
            reasons.push("same display name".into());
        } else if !broken_name.is_empty()
            && edit_distance(&broken_name, &cand_name) <= 2
            && broken_name.chars().count() >= 4
        {
            confidence += 15;
            reasons.push("similar display name".into());
        }
        if cand.category == broken.category {
            confidence += 10;
            reasons.push("same category".into());
        }
        if confidence >= 25 {
            out.push(ReplacementSuggestion {
                entry_id: clean(&cand.id),
                name: clean(&cand.name),
                program,
                confidence: confidence.clamp(0, 100) as u8,
                reasons,
            });
        }
    }
    out.sort_by(|a, b| {
        b.confidence
            .cmp(&a.confidence)
            .then(a.entry_id.cmp(&b.entry_id))
    });
    out.truncate(cap);
    out
}

/// Fingerprint of index contents (ids + argv) for change detection
/// between scans. FNV-1a over bounded input; not a security hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanFingerprint {
    pub entry_count: usize,
    pub hash: u64,
    /// id -> per-entry hash, capped, for diffing.
    pub per_entry: BTreeMap<String, u64>,
    pub truncated: bool,
}

fn fnv1a(bytes: &[u8], mut hash: u64) -> u64 {
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub fn fingerprint(entries: &[AppEntry]) -> ScanFingerprint {
    let truncated = entries.len() > MAX_ENTRIES;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut per_entry = BTreeMap::new();
    for entry in entries.iter().take(MAX_ENTRIES) {
        let mut entry_hash: u64 = 0xcbf2_9ce4_8422_2325;
        entry_hash = fnv1a(clean(&entry.id).as_bytes(), entry_hash);
        entry_hash = fnv1a(&[0], entry_hash);
        for arg in entry.argv.iter().take(64) {
            entry_hash = fnv1a(clean(arg).as_bytes(), entry_hash);
            entry_hash = fnv1a(&[0], entry_hash);
        }
        entry_hash = fnv1a(&[u8::from(entry.launchable)], entry_hash);
        hash = fnv1a(&entry_hash.to_le_bytes(), hash);
        per_entry.insert(clean(&entry.id), entry_hash);
    }
    ScanFingerprint {
        entry_count: entries.len(),
        hash,
        per_entry,
        truncated,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexDiff {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
}

impl IndexDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
    pub fn total(&self) -> usize {
        self.added.len() + self.removed.len() + self.changed.len()
    }
}

/// Diff two scans. Lists are capped; totals in the summary sense are
/// the caller's job if a diff is pathologically large.
pub fn diff_fingerprints(old: &ScanFingerprint, new: &ScanFingerprint) -> IndexDiff {
    const CAP: usize = 1024;
    let mut diff = IndexDiff::default();
    for (id, hash) in &new.per_entry {
        match old.per_entry.get(id) {
            None => {
                if diff.added.len() < CAP {
                    diff.added.push(id.clone());
                }
            }
            Some(old_hash) if old_hash != hash => {
                if diff.changed.len() < CAP {
                    diff.changed.push(id.clone());
                }
            }
            _ => {}
        }
    }
    for id in old.per_entry.keys() {
        if !new.per_entry.contains_key(id) && diff.removed.len() < CAP {
            diff.removed.push(id.clone());
        }
    }
    diff
}

/// Is a rescan due? Never scanned (`None`) is always due; a future
/// last-scan timestamp is clock skew and also due, so skew cannot
/// suppress refreshes forever.
pub fn rescan_due(last_scan_unix: Option<i64>, now_unix: i64, policy: &FreshnessPolicy) -> bool {
    let policy = policy.sanitized();
    match last_scan_unix {
        None => true,
        Some(last) if last > now_unix.saturating_add(300) => true,
        Some(last) => now_unix.saturating_sub(last) >= policy.rescan_interval_secs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{Category, IconGlyph};

    const NOW: i64 = 1_800_000_000;

    fn entry(id: &str, name: &str, program: &str) -> AppEntry {
        AppEntry {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            category: Category::Utilities,
            keywords: String::new(),
            argv: if program.is_empty() {
                Vec::new()
            } else {
                vec![program.into()]
            },
            working_dir: None,
            icon: IconGlyph::Generic,
            icon_name: String::new(),
            source: AppSource::DesktopFile,
            terminal: false,
            launchable: true,
            note: String::new(),
        }
    }

    fn obs(id: &str, exists: Option<bool>, at: i64) -> TargetObservation {
        TargetObservation {
            entry_id: id.into(),
            program_exists: exists,
            working_dir_exists: None,
            icon_exists: None,
            observed_unix: at,
        }
    }

    #[test]
    fn healthy_entry_scores_high() {
        let entries = vec![entry("desktop:foo", "Foo", "/usr/bin/foo")];
        let r = assess_index(
            &entries,
            &[obs("desktop:foo", Some(true), NOW - 60)],
            NOW,
            &FreshnessPolicy::default(),
            true,
        );
        assert_eq!(r.broken_entries, 0);
        assert_eq!(r.entries[0].score, 100);
        assert!(r.repair_plan.is_empty());
    }

    #[test]
    fn missing_program_broken_with_repoint_plan() {
        let entries = vec![entry("desktop:foo", "Foo", "/usr/bin/foo")];
        let r = assess_index(
            &entries,
            &[obs("desktop:foo", Some(false), NOW - 60)],
            NOW,
            &FreshnessPolicy::default(),
            true,
        );
        assert_eq!(r.broken_entries, 1);
        assert!(r
            .repair_plan
            .iter()
            .any(|s| s.action == RepairAction::RepointToSuggestion
                && s.requires_confirmation
                && !s.safe_automatic));
    }

    #[test]
    fn shell_metachars_broken() {
        let entries = vec![entry("x", "X", "/usr/bin/foo; rm -rf /")];
        let r = assess_index(&entries, &[], NOW, &FreshnessPolicy::default(), true);
        assert_eq!(r.broken_entries, 1);
        assert!(r.entries[0]
            .issues
            .iter()
            .any(|i| i.kind == IssueKind::ShellMetacharacters));
    }

    #[test]
    fn duplicate_ids_and_name_program() {
        let entries = vec![
            entry("a", "Foo", "/usr/bin/foo"),
            entry("a", "Foo", "/usr/bin/foo"),
            entry("b", "Foo", "/usr/bin/foo"),
        ];
        let r = assess_index(&entries, &[], NOW, &FreshnessPolicy::default(), true);
        assert_eq!(r.duplicate_ids, vec!["a".to_string()]);
        assert!(r.entries.iter().any(|e| e
            .issues
            .iter()
            .any(|i| i.kind == IssueKind::DuplicateNameAndProgram)));
    }

    #[test]
    fn stale_and_future_observations() {
        let entries = vec![entry("a", "A", "/usr/bin/a")];
        let stale = assess_index(
            &entries,
            &[obs("a", Some(true), NOW - 30 * DAY)],
            NOW,
            &FreshnessPolicy::default(),
            true,
        );
        assert!(stale.entries[0]
            .issues
            .iter()
            .any(|i| i.kind == IssueKind::StaleObservation));
        let future = assess_index(
            &entries,
            &[obs("a", Some(true), NOW + DAY)],
            NOW,
            &FreshnessPolicy::default(),
            true,
        );
        assert!(future.entries[0]
            .issues
            .iter()
            .any(|i| i.kind == IssueKind::FutureObservation));
    }

    #[test]
    fn freshest_observation_wins() {
        let entries = vec![entry("a", "A", "/usr/bin/a")];
        let r = assess_index(
            &entries,
            &[
                obs("a", Some(false), NOW - 10 * DAY),
                obs("a", Some(true), NOW - 60),
            ],
            NOW,
            &FreshnessPolicy::default(),
            true,
        );
        assert_eq!(r.broken_entries, 0);
    }

    #[test]
    fn demo_fixture_flagged_only_in_real_index() {
        let mut e = entry("demo:x", "X", "/usr/bin/x");
        e.source = AppSource::DemoFixture;
        let real = assess_index(
            std::slice::from_ref(&e),
            &[],
            NOW,
            &FreshnessPolicy::default(),
            true,
        );
        assert!(real.entries[0]
            .issues
            .iter()
            .any(|i| i.kind == IssueKind::DemoFixtureInRealIndex));
        let demo = assess_index(&[e], &[], NOW, &FreshnessPolicy::default(), false);
        assert!(!demo.entries[0]
            .issues
            .iter()
            .any(|i| i.kind == IssueKind::DemoFixtureInRealIndex));
    }

    #[test]
    fn empty_argv_launchable_broken() {
        let entries = vec![entry("a", "A", "")];
        let r = assess_index(&entries, &[], NOW, &FreshnessPolicy::default(), true);
        assert_eq!(r.broken_entries, 1);
    }

    #[test]
    fn absolute_path_detection() {
        assert!(is_absolute_program("/usr/bin/foo"));
        assert!(is_absolute_program("C:\\Program Files\\foo.exe"));
        assert!(is_absolute_program("\\\\server\\share\\foo.exe"));
        assert!(!is_absolute_program("foo"));
        assert!(!is_absolute_program("bin/foo"));
        assert!(!is_absolute_program(""));
    }

    #[test]
    fn edit_distance_bounded_and_correct() {
        assert_eq!(edit_distance("kitten", "sitting"), 3);
        assert_eq!(edit_distance("", "abc"), 3);
        assert_eq!(
            edit_distance(&"x".repeat(10_000), "x"),
            MAX_COMPARE_CHARS - 1
        );
    }

    #[test]
    fn suggestions_rank_same_stem_first() {
        let broken = entry("old", "Foo Editor", "/opt/old/foo.exe");
        let candidates = vec![
            entry("new", "Foo Editor", "/usr/bin/foo"),
            entry("other", "Bar", "/usr/bin/barbazqux"),
            entry("old", "Foo Editor", "/usr/bin/foo"),
        ];
        let s = suggest_replacements(&broken, &candidates, 5);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].entry_id, "new");
        assert!(s[0].confidence >= 90);
    }

    #[test]
    fn suggestions_skip_unlaunchable_and_metachars() {
        let broken = entry("old", "Foo", "/opt/foo");
        let mut unlaunchable = entry("u", "Foo", "/usr/bin/foo");
        unlaunchable.launchable = false;
        let hostile = entry("h", "Foo", "/usr/bin/foo;evil");
        let s = suggest_replacements(&broken, &[unlaunchable, hostile], 5);
        assert!(s.is_empty());
    }

    #[test]
    fn fingerprint_diff_detects_changes() {
        let old = fingerprint(&[entry("a", "A", "/usr/bin/a"), entry("b", "B", "/usr/bin/b")]);
        let new = fingerprint(&[
            entry("a", "A", "/usr/bin/a2"),
            entry("c", "C", "/usr/bin/c"),
        ]);
        let d = diff_fingerprints(&old, &new);
        assert_eq!(d.added, vec!["c".to_string()]);
        assert_eq!(d.removed, vec!["b".to_string()]);
        assert_eq!(d.changed, vec!["a".to_string()]);
        assert!(diff_fingerprints(&old, &old).is_empty());
    }

    #[test]
    fn rescan_due_logic() {
        let p = FreshnessPolicy::default();
        assert!(rescan_due(None, NOW, &p));
        assert!(!rescan_due(Some(NOW - 60), NOW, &p));
        assert!(rescan_due(Some(NOW - 2 * DAY), NOW, &p));
        assert!(rescan_due(Some(NOW + DAY), NOW, &p));
    }

    #[test]
    fn working_dir_and_icon_repairs() {
        let mut e = entry("a", "A", "/usr/bin/a");
        e.working_dir = Some("/gone".into());
        e.icon_name = "a-icon".into();
        let mut o = obs("a", Some(true), NOW - 60);
        o.working_dir_exists = Some(false);
        o.icon_exists = Some(false);
        let r = assess_index(&[e], &[o], NOW, &FreshnessPolicy::default(), true);
        assert!(r
            .repair_plan
            .iter()
            .any(|s| s.action == RepairAction::ClearWorkingDir && s.safe_automatic));
        assert!(r
            .repair_plan
            .iter()
            .any(|s| s.action == RepairAction::UseGenericIcon));
    }

    #[test]
    fn program_stem_strips_dirs_and_suffixes() {
        assert_eq!(program_stem("C:\\Apps\\Foo.EXE"), "foo");
        assert_eq!(program_stem("/usr/bin/foo.desktop"), "foo");
        assert_eq!(program_stem("foo"), "foo");
    }
}
