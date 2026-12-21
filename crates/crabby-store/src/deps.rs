//! Dependency / conflict resolution planning (Leap-2; signed
//! manifest lines Leap-8).
//!
//! Relations come from the signature-verified manifest
//! (`depends:` / `conflicts:` lines, see
//! [`relations_from_manifest`]) and may be extended, never
//! weakened, by caller-declared relations (host policy) via
//! [`merge_relations`]. This module is the pure planner over
//! them: given requested apps, declared relations, the
//! offered (manifest) entries and what is installed, it produces
//! a deterministic install order (dependencies first) or the
//! exact blockers. It installs nothing and trusts nothing: the
//! offered entries it sizes from must already have passed
//! signature verification by the caller, exactly like
//! [`crate::plan::build_install_plan`], and a revoked offered
//! version is a blocker here too.
//!
//! Leap-20 unified resolution ([`resolve_install_full`]): the
//! batch resolver now honours signed ranged relations too —
//! required ranges pull their target in and block when the
//! version that would be present falls outside the range,
//! recommended relations are included when they (and their own
//! plain/ranged requirements) resolve cleanly and skipped with
//! a named reason otherwise, optional relations only on caller
//! opt-in, with an optional download budget dropping optional
//! then recommended inclusions. A recommended/optional app
//! whose own requirements cannot be met is dropped, never a
//! blocker for the apps that merely recommended it.
//!
//! Leap-22 adds uninstall planning ([`plan_uninstall`]): the
//! mirror image of resolution. Removing an app that installed
//! dependents require is blocked (or cascades, only when the
//! caller opts in), orphaned dependencies are named and only
//! removed on opt-in, and the removal order is dependents
//! first. Replacement planning still does not exist: a
//! conflict with an installed app blocks, it never proposes
//! removing the installed app. Bounds are hard: an over-large
//! relation graph is refused with a blocker instead of being
//! walked unbounded.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::preflight::{assess_space, SpaceRequirement, SpaceVerdict};
use crate::version_range::{
    plan_optional, OfferedApp, OptionalPolicy, RangedRelation, RelationKind, SkippedApp,
    VersionRange,
};
use crate::{Manifest, ManifestEntry, Version};

pub const MAX_RESOLVE_APPS: usize = 1_024;
pub const MAX_RELATIONS: usize = 4_096;
pub const MAX_DEPS_PER_APP: usize = 64;
pub const MAX_RESOLVE_DEPTH: usize = 64;

/// One declared dependency: `app_id` must be present at
/// `min_version` or newer (any version when `None`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    pub app_id: String,
    pub min_version: Option<Version>,
}

/// Declared relations for one app.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppRelations {
    pub app_id: String,
    pub depends_on: Vec<Dependency>,
    pub conflicts_with: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolveAction {
    Install,
    Update,
    /// Installed build already satisfies every requirement;
    /// nothing downloads for this app.
    AlreadySatisfied,
}

impl ResolveAction {
    pub fn label(self) -> &'static str {
        match self {
            ResolveAction::Install => "Install",
            ResolveAction::Update => "Update",
            ResolveAction::AlreadySatisfied => "Already satisfied",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedApp {
    pub app_id: String,
    /// Version that will be present after the plan (offered for
    /// install/update, installed for already-satisfied).
    pub version: Version,
    pub action: ResolveAction,
    pub download_bytes: u64,
    pub peak_bytes: u64,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolutionPlan {
    /// Dependencies before dependents; deterministic for a
    /// given input order.
    pub ordered: Vec<ResolvedApp>,
    pub blockers: Vec<String>,
    pub total_download_bytes: u64,
    pub total_peak_bytes: u64,
}

impl ResolutionPlan {
    pub fn can_proceed(&self) -> bool {
        self.blockers.is_empty() && !self.ordered.is_empty()
    }

    pub fn space_verdict(&self, available_bytes: Option<u64>) -> SpaceVerdict {
        assess_space(self.total_peak_bytes, available_bytes)
    }

    pub fn summary(&self) -> String {
        if !self.blockers.is_empty() {
            return format!(
                "cannot resolve: {} blocker(s); first: {}",
                self.blockers.len(),
                self.blockers[0]
            );
        }
        let installs = self
            .ordered
            .iter()
            .filter(|a| a.action != ResolveAction::AlreadySatisfied)
            .count();
        format!(
            "{} app(s) in order, {} to download ({} bytes, {} peak)",
            self.ordered.len(),
            installs,
            self.total_download_bytes,
            self.total_peak_bytes
        )
    }
}

/// Relations declared by a signature-verified manifest
/// (Leap-8): one row per entry that carries signed
/// `depends:`/`conflicts:` lines, in manifest order. Entries
/// with no signed relations get no row. The caller must have
/// verified the manifest signature first; this only reshapes
/// already-trusted data for the planner.
pub fn relations_from_manifest(manifest: &Manifest) -> Vec<AppRelations> {
    manifest
        .entries
        .iter()
        .filter(|e| !e.depends_on.is_empty() || !e.conflicts_with.is_empty())
        .map(|e| AppRelations {
            app_id: e.app_id.clone(),
            depends_on: e.depends_on.clone(),
            conflicts_with: e.conflicts_with.clone(),
        })
        .collect()
}

/// Merge signed relations with caller-declared ones (Leap-8).
/// The union wins: a caller may add dependencies/conflicts or
/// raise a minimum version, but can never drop or weaken what
/// the publisher signed. Duplicate rows (within either side)
/// fold into one row per app, first-seen order; for a repeated
/// dependency the stricter (higher) minimum is kept, and an
/// absent minimum never overrides a stated one.
pub fn merge_relations(signed: &[AppRelations], caller: &[AppRelations]) -> Vec<AppRelations> {
    let mut merged: Vec<AppRelations> = Vec::new();
    for row in signed.iter().chain(caller.iter()) {
        let idx = match merged.iter().position(|r| r.app_id == row.app_id) {
            Some(i) => i,
            None => {
                merged.push(AppRelations {
                    app_id: row.app_id.clone(),
                    depends_on: Vec::new(),
                    conflicts_with: Vec::new(),
                });
                merged.len() - 1
            }
        };
        for dep in &row.depends_on {
            match merged[idx]
                .depends_on
                .iter_mut()
                .find(|d| d.app_id == dep.app_id)
            {
                Some(existing) => {
                    if let Some(min) = &dep.min_version {
                        if existing.min_version.as_ref().is_none_or(|cur| min > cur) {
                            existing.min_version = Some(min.clone());
                        }
                    }
                }
                None => merged[idx].depends_on.push(dep.clone()),
            }
        }
        for conflict in &row.conflicts_with {
            if !merged[idx].conflicts_with.contains(conflict) {
                merged[idx].conflicts_with.push(conflict.clone());
            }
        }
    }
    merged
}

/// Why installing `entry` right now would violate its signed
/// relations (Leap-8), against the currently installed set:
/// every dependency must already be installed at its minimum
/// or newer, and no conflict may be installed. Empty = clear.
/// This is the single-app install gate; multi-app installs go
/// through [`resolve_install`], which orders dependencies
/// first instead of refusing.
pub fn signed_install_blockers(
    entry: &ManifestEntry,
    installed: &[(String, Version)],
) -> Vec<String> {
    let mut blockers = Vec::new();
    for dep in &entry.depends_on {
        match installed.iter().find(|(id, _)| id == &dep.app_id) {
            None => blockers.push(match &dep.min_version {
                Some(min) => format!(
                    "{} requires {} v{min} or newer, which is not installed; install it first (or resolve the set together)",
                    entry.app_id, dep.app_id
                ),
                None => format!(
                    "{} requires {}, which is not installed; install it first (or resolve the set together)",
                    entry.app_id, dep.app_id
                ),
            }),
            Some((_, have)) => {
                if let Some(min) = &dep.min_version {
                    if have < min {
                        blockers.push(format!(
                            "{} requires {} v{min} or newer, but v{have} is installed; update it first",
                            entry.app_id, dep.app_id
                        ));
                    }
                }
            }
        }
    }
    for conflict in &entry.conflicts_with {
        if installed.iter().any(|(id, _)| id == conflict) {
            blockers.push(format!(
                "{} conflicts with installed {conflict}; uninstall it first (nothing is removed automatically)",
                entry.app_id
            ));
        }
    }
    // Leap-19: signed required ranged relations gate the
    // single-app install the same way.
    blockers.extend(crate::version_range::signed_range_blockers(
        entry, installed,
    ));
    blockers
}

fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= 128
        && !id
            .chars()
            .any(|c| c.is_control() || crate::is_format_char(c))
}

/// Resolve `requested` against declared `relations`, offered
/// manifest `offered` entries, and `installed` versions.
/// Pure: no I/O, no state change.
pub fn resolve_install(
    requested: &[String],
    relations: &[AppRelations],
    offered: &[ManifestEntry],
    installed: &[(String, Version)],
) -> ResolutionPlan {
    let mut plan = ResolutionPlan::default();
    let blocker = |plan: &mut ResolutionPlan, msg: String| {
        if !plan.blockers.contains(&msg) {
            plan.blockers.push(msg);
        }
    };

    if requested.is_empty() {
        blocker(&mut plan, "nothing requested".into());
        return plan;
    }
    if requested.len() > MAX_RESOLVE_APPS
        || relations.len() > MAX_RELATIONS
        || offered.len() > MAX_RESOLVE_APPS
        || installed.len() > MAX_RESOLVE_APPS
    {
        blocker(
            &mut plan,
            format!(
                "resolution input too large (max {MAX_RESOLVE_APPS} apps, {MAX_RELATIONS} relation rows)"
            ),
        );
        return plan;
    }

    // Index inputs, refusing duplicates instead of picking one.
    let mut rel_map: HashMap<&str, &AppRelations> = HashMap::new();
    for rel in relations {
        if !id_ok(&rel.app_id)
            || rel.depends_on.len() > MAX_DEPS_PER_APP
            || rel.conflicts_with.len() > MAX_DEPS_PER_APP
        {
            blocker(
                &mut plan,
                format!("relations for {:?} are malformed or over-large", rel.app_id),
            );
            continue;
        }
        if rel_map.insert(rel.app_id.as_str(), rel).is_some() {
            blocker(&mut plan, format!("duplicate relations for {}", rel.app_id));
        }
        for dep in &rel.depends_on {
            if dep.app_id == rel.app_id {
                blocker(&mut plan, format!("{} depends on itself", rel.app_id));
            } else if !id_ok(&dep.app_id) {
                blocker(
                    &mut plan,
                    format!("{} has a malformed dependency id", rel.app_id),
                );
            }
        }
        if rel.conflicts_with.iter().any(|c| c == &rel.app_id) {
            blocker(&mut plan, format!("{} conflicts with itself", rel.app_id));
        }
    }
    let mut offered_map: HashMap<&str, &ManifestEntry> = HashMap::new();
    for entry in offered {
        if offered_map.insert(entry.app_id.as_str(), entry).is_some() {
            blocker(
                &mut plan,
                format!("duplicate offered entry for {}", entry.app_id),
            );
        }
    }
    let installed_map: BTreeMap<&str, &Version> =
        installed.iter().map(|(id, v)| (id.as_str(), v)).collect();

    let mut requested_set: HashSet<&str> = HashSet::new();
    let mut roots: Vec<&str> = Vec::new();
    for id in requested {
        if !id_ok(id) {
            blocker(&mut plan, format!("malformed requested app id {id:?}"));
        } else if requested_set.insert(id.as_str()) {
            roots.push(id.as_str());
        }
    }

    // Closure + strictest minimum per app, expanding until stable
    // (a later dependent can raise an earlier app's minimum).
    let mut required_min: HashMap<String, Option<Version>> = HashMap::new();
    for root in &roots {
        required_min.entry(root.to_string()).or_insert(None);
    }
    loop {
        let mut changed = false;
        let snapshot: Vec<String> = required_min.keys().cloned().collect();
        if snapshot.len() > MAX_RESOLVE_APPS {
            blocker(
                &mut plan,
                format!("dependency closure exceeds {MAX_RESOLVE_APPS} apps"),
            );
            return plan;
        }
        for app in &snapshot {
            if let Some(rel) = rel_map.get(app.as_str()) {
                for dep in &rel.depends_on {
                    if dep.app_id == *app || !id_ok(&dep.app_id) {
                        continue;
                    }
                    match required_min.get_mut(&dep.app_id) {
                        None => {
                            required_min.insert(dep.app_id.clone(), dep.min_version.clone());
                            changed = true;
                        }
                        Some(slot) => {
                            if let Some(min) = &dep.min_version {
                                if slot.as_ref().is_none_or(|cur| min > cur) {
                                    *slot = Some(min.clone());
                                    changed = true;
                                }
                            }
                        }
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }

    // Conflicts: inside the closure, or against an installed app
    // that is not itself being replaced by this plan.
    for app in required_min.keys() {
        if let Some(rel) = rel_map.get(app.as_str()) {
            for conflict in &rel.conflicts_with {
                if conflict == app {
                    continue;
                }
                if required_min.contains_key(conflict) {
                    blocker(
                        &mut plan,
                        format!("{app} conflicts with {conflict}, both in this plan"),
                    );
                } else if installed_map.contains_key(conflict.as_str()) {
                    blocker(
                        &mut plan,
                        format!(
                            "{app} conflicts with installed {conflict}; uninstall it first (this planner never removes apps)"
                        ),
                    );
                }
            }
        }
    }

    // Topological order, dependencies first, cycle-reporting DFS.
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        Visiting,
        Done,
    }
    fn visit<'a>(
        app: &'a str,
        depth: usize,
        rel_map: &HashMap<&str, &'a AppRelations>,
        marks: &mut HashMap<String, Mark>,
        stack: &mut Vec<String>,
        order: &mut Vec<String>,
        blockers: &mut Vec<String>,
    ) {
        if depth > MAX_RESOLVE_DEPTH {
            let msg = format!("dependency chain deeper than {MAX_RESOLVE_DEPTH} at {app}");
            if !blockers.contains(&msg) {
                blockers.push(msg);
            }
            return;
        }
        match marks.get(app) {
            Some(Mark::Done) => return,
            Some(Mark::Visiting) => {
                let start = stack.iter().position(|s| s == app).unwrap_or(0);
                let mut cycle: Vec<&str> = stack[start..].iter().map(String::as_str).collect();
                cycle.push(app);
                let msg = format!("dependency cycle: {}", cycle.join(" -> "));
                if !blockers.contains(&msg) {
                    blockers.push(msg);
                }
                return;
            }
            None => {}
        }
        marks.insert(app.to_string(), Mark::Visiting);
        stack.push(app.to_string());
        if let Some(rel) = rel_map.get(app) {
            for dep in &rel.depends_on {
                if dep.app_id != app && id_ok(&dep.app_id) {
                    visit(
                        &dep.app_id,
                        depth + 1,
                        rel_map,
                        marks,
                        stack,
                        order,
                        blockers,
                    );
                }
            }
        }
        stack.pop();
        marks.insert(app.to_string(), Mark::Done);
        order.push(app.to_string());
    }

    let mut marks: HashMap<String, Mark> = HashMap::new();
    let mut stack: Vec<String> = Vec::new();
    let mut order: Vec<String> = Vec::new();
    let mut dfs_blockers: Vec<String> = Vec::new();
    for root in &roots {
        visit(
            root,
            0,
            &rel_map,
            &mut marks,
            &mut stack,
            &mut order,
            &mut dfs_blockers,
        );
    }
    for msg in dfs_blockers {
        blocker(&mut plan, msg);
    }

    // Evaluate each app in order against offered/installed/minimum.
    for app in &order {
        let min = required_min.get(app).cloned().flatten();
        let installed_v = installed_map.get(app.as_str()).copied();
        let offered_e = offered_map.get(app.as_str()).copied();
        let is_requested = requested_set.contains(app.as_str());

        if let Some(entry) = offered_e {
            if let Some(revoked) = entry.revocation(&entry.version) {
                blocker(
                    &mut plan,
                    format!(
                        "{app} v{} was revoked by the publisher ({})",
                        entry.version, revoked.reason
                    ),
                );
                continue;
            }
        }
        let satisfied_by_installed =
            installed_v.is_some_and(|v| min.as_ref().is_none_or(|m| v >= m));
        if satisfied_by_installed && !is_requested {
            // A dependency already present at a good version is
            // not force-updated just because a newer build exists.
            plan.ordered.push(ResolvedApp {
                app_id: app.clone(),
                version: installed_v.expect("satisfied implies installed").clone(),
                action: ResolveAction::AlreadySatisfied,
                download_bytes: 0,
                peak_bytes: 0,
                reason: "installed version satisfies the requirement".into(),
            });
            continue;
        }
        let Some(entry) = offered_e else {
            blocker(
                &mut plan,
                match &min {
                    Some(m) => format!("{app} >= {m} is required but not offered or installed"),
                    None => format!("{app} is required but not offered or installed"),
                },
            );
            continue;
        };
        if let Some(m) = &min {
            if entry.version < *m {
                blocker(
                    &mut plan,
                    format!(
                        "{app} offered v{} is below the required minimum {m}",
                        entry.version
                    ),
                );
                continue;
            }
        }
        if let Some(inst) = installed_v {
            if entry.version <= *inst {
                if is_requested {
                    blocker(
                        &mut plan,
                        format!(
                            "{app} offered v{} is not newer than installed {inst} (no downgrade/reinstall)",
                            entry.version
                        ),
                    );
                } else {
                    plan.ordered.push(ResolvedApp {
                        app_id: app.clone(),
                        version: inst.clone(),
                        action: ResolveAction::AlreadySatisfied,
                        download_bytes: 0,
                        peak_bytes: 0,
                        reason: "installed version satisfies the requirement".into(),
                    });
                }
                continue;
            }
        }
        let req = SpaceRequirement::for_entry(entry, None);
        plan.total_download_bytes = plan.total_download_bytes.saturating_add(req.download_bytes);
        plan.total_peak_bytes = plan.total_peak_bytes.saturating_add(req.peak_bytes);
        plan.ordered.push(ResolvedApp {
            app_id: app.clone(),
            version: entry.version.clone(),
            action: if installed_v.is_some() {
                ResolveAction::Update
            } else {
                ResolveAction::Install
            },
            download_bytes: req.download_bytes,
            peak_bytes: req.peak_bytes,
            reason: if is_requested {
                "requested".into()
            } else {
                "required dependency".into()
            },
        });
    }
    plan
}

/// Merge signed ranged relations with caller-declared ones
/// (Leap-20): the union wins, exactly like [`merge_relations`]
/// — a caller may add a ranged relation or tighten one (both
/// spellings then must hold), but can never drop or weaken
/// what the publisher signed. Exact duplicates fold.
pub fn merge_ranged_relations(
    signed: &[RangedRelation],
    caller: &[RangedRelation],
) -> Vec<RangedRelation> {
    let mut merged: Vec<RangedRelation> = Vec::new();
    for rel in signed.iter().chain(caller.iter()) {
        if !merged.contains(rel) {
            merged.push(rel.clone());
        }
    }
    merged
}

/// Result of [`resolve_install_full`]: the batch resolution
/// (dependencies first, conflicts/revocation/peak bytes as in
/// [`resolve_install`]) plus every recommended/optional
/// relation that was not taken, with the reason.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FullResolutionPlan {
    pub plan: ResolutionPlan,
    pub skipped: Vec<SkippedApp>,
    /// Strongest relation kind that pulled each ordered app
    /// in (`Required` for requested and plain dependencies).
    pub kinds: Vec<(String, RelationKind)>,
}

impl FullResolutionPlan {
    pub fn can_proceed(&self) -> bool {
        self.plan.can_proceed()
    }
    pub fn summary(&self) -> String {
        format!(
            "{}; {} recommended/optional skipped",
            self.plan.summary(),
            self.skipped.len()
        )
    }
}

/// Unified batch resolution (Leap-20): plain depends/conflicts
/// plus ranged required/recommended/optional relations in one
/// plan. `ranged` should already be the merged signed+caller
/// set ([`merge_ranged_relations`] over
/// `version_range::ranged_relations_from_manifest`); note that
/// extractor also restates plain `depends:` minimums as
/// required ranges, which is harmless (both must hold).
///
/// Discipline: a required ranged target is pulled in like a
/// plain dependency and the version that would be present
/// (installed-satisfied or offered) must match every required
/// range on it, else the plan blocks naming the range. A
/// recommended target is included when it resolves cleanly —
/// including its own plain and required-ranged requirements —
/// and skipped with a named reason otherwise; dropping it
/// never blocks the app that recommended it. Optional targets
/// need `policy.opt_in`. `policy.max_download_bytes` drops
/// optional then recommended inclusions (largest first);
/// required downloads over budget block. Plan only.
pub fn resolve_install_full(
    requested: &[String],
    relations: &[AppRelations],
    ranged: &[RangedRelation],
    offered: &[ManifestEntry],
    installed: &[(String, Version)],
    policy: &OptionalPolicy,
) -> FullResolutionPlan {
    let offered_apps: Vec<OfferedApp> = offered
        .iter()
        .map(|e| OfferedApp {
            app_id: e.app_id.clone(),
            version: e.version.clone(),
            size_bytes: e.size_bytes,
            revoked: e.revocation(&e.version).is_some(),
            conflicts_with: e.conflicts_with.clone(),
        })
        .collect();
    let requested_set: HashSet<&str> = requested.iter().map(String::as_str).collect();
    // Recommended/optional apps dropped because their own
    // requirements could not be met; excluded from later
    // rounds so the rest of the plan can proceed without them.
    let mut excluded: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut dropped: Vec<SkippedApp> = Vec::new();

    // Each round drops at most one droppable app, so the loop
    // is bounded by the number of included apps.
    for _round in 0..=MAX_RESOLVE_APPS {
        let live_ranged: Vec<RangedRelation> = ranged
            .iter()
            .filter(|r| !excluded.contains(&r.app_id) && !excluded.contains(&r.dependency))
            .cloned()
            .collect();
        let optional = plan_optional(requested, &live_ranged, &offered_apps, installed, policy);
        let included: HashMap<&str, RelationKind> = optional
            .included
            .iter()
            .map(|a| (a.app_id.as_str(), a.kind))
            .collect();

        // Synthetic plain edges for every taken ranged edge,
        // so ordering/conflicts/peak bytes come from the one
        // batch resolver instead of a second implementation.
        let mut merged = relations.to_vec();
        for edge in &live_ranged {
            let taken = match edge.kind {
                RelationKind::Required => true,
                RelationKind::Recommended => policy.include_recommended,
                RelationKind::Optional => policy.opt_in.contains(&edge.dependency),
            };
            if !taken
                || !included.contains_key(edge.app_id.as_str())
                || !included.contains_key(edge.dependency.as_str())
            {
                continue;
            }
            let row = match merged.iter_mut().find(|r| r.app_id == edge.app_id) {
                Some(row) => row,
                None => {
                    merged.push(AppRelations {
                        app_id: edge.app_id.clone(),
                        depends_on: Vec::new(),
                        conflicts_with: Vec::new(),
                    });
                    merged.last_mut().expect("just pushed")
                }
            };
            if !row.depends_on.iter().any(|d| d.app_id == edge.dependency) {
                row.depends_on.push(Dependency {
                    app_id: edge.dependency.clone(),
                    min_version: None,
                });
            }
        }
        // An installed build outside a taken range must move
        // to the offered in-range build: the batch resolver
        // alone would call it already-satisfied (it only knows
        // minimums), so such targets are forced like requests
        // (which also makes a would-be downgrade block).
        let mut forced: Vec<String> = requested.to_vec();
        for edge in &live_ranged {
            let taken = match edge.kind {
                RelationKind::Required => true,
                RelationKind::Recommended => policy.include_recommended,
                RelationKind::Optional => policy.opt_in.contains(&edge.dependency),
            };
            if !taken || !included.contains_key(edge.dependency.as_str()) {
                continue;
            }
            if let Some((_, have)) = installed.iter().find(|(id, _)| id == &edge.dependency) {
                if VersionRange::parse(&edge.range).is_some_and(|r| !r.matches(have))
                    && !forced.contains(&edge.dependency)
                {
                    forced.push(edge.dependency.clone());
                }
            }
        }
        let mut plan = resolve_install(&forced, &merged, offered, installed);

        // Range verdicts against the version that would be
        // present. A required range violated for a droppable
        // parent drops the parent; for a required parent it
        // blocks. Recommended/optional ranges on an app that
        // is present for another reason are notes, not blocks.
        let present: HashMap<&str, &Version> = plan
            .ordered
            .iter()
            .map(|a| (a.app_id.as_str(), &a.version))
            .collect();
        let mut range_blockers: Vec<String> = Vec::new();
        let mut droppable_parent: Option<(String, RelationKind, String)> = None;
        for edge in &live_ranged {
            if !included.contains_key(edge.app_id.as_str()) {
                continue;
            }
            let Some(version) = present.get(edge.dependency.as_str()) else {
                continue;
            };
            let Some(range) = VersionRange::parse(&edge.range) else {
                continue; // plan_optional already named it
            };
            if range.matches(version) {
                continue;
            }
            let msg = if range.is_empty() {
                format!(
                    "{} requires {} {}, which admits no version at all",
                    edge.app_id,
                    edge.dependency,
                    range.canonical()
                )
            } else {
                format!(
                    "{} requires {} {}, but v{} would be present",
                    edge.app_id,
                    edge.dependency,
                    range.canonical(),
                    version.raw
                )
            };
            match edge.kind {
                RelationKind::Required => {
                    let parent_kind = included[edge.app_id.as_str()];
                    if parent_kind != RelationKind::Required
                        && !requested_set.contains(edge.app_id.as_str())
                        && droppable_parent.is_none()
                    {
                        droppable_parent = Some((edge.app_id.clone(), parent_kind, msg));
                    } else {
                        range_blockers.push(msg);
                    }
                }
                _ => {}
            }
        }

        // Optional-planner blockers that name a droppable
        // app's own requirement drop that app instead of
        // blocking the whole plan.
        let mut blockers: Vec<String> = Vec::new();
        for blocker in &optional.blockers {
            let parent = live_ranged.iter().find(|edge| {
                edge.kind == RelationKind::Required
                    && included
                        .get(edge.app_id.as_str())
                        .is_some_and(|k| *k != RelationKind::Required)
                    && !requested_set.contains(edge.app_id.as_str())
                    && blocker.contains(&edge.dependency)
            });
            match parent {
                Some(edge) if droppable_parent.is_none() => {
                    droppable_parent = Some((
                        edge.app_id.clone(),
                        included[edge.app_id.as_str()],
                        blocker.clone(),
                    ));
                }
                _ => blockers.push(blocker.clone()),
            }
        }
        // Batch-resolver blockers attributable to a droppable
        // inclusion (its plain dependency missing/conflicting,
        // its own offered build revoked, ...) drop it too.
        if droppable_parent.is_none() && !plan.blockers.is_empty() {
            'outer: for app in &optional.included {
                if app.kind == RelationKind::Required || requested_set.contains(app.app_id.as_str())
                {
                    continue;
                }
                let mut names: Vec<&str> = vec![app.app_id.as_str()];
                if let Some(row) = relations.iter().find(|r| r.app_id == app.app_id) {
                    names.extend(row.depends_on.iter().map(|d| d.app_id.as_str()));
                    names.extend(row.conflicts_with.iter().map(String::as_str));
                }
                for blocker in &plan.blockers {
                    if names.iter().any(|n| blocker.contains(n)) {
                        droppable_parent = Some((app.app_id.clone(), app.kind, blocker.clone()));
                        break 'outer;
                    }
                }
            }
        }

        if let Some((app_id, kind, reason)) = droppable_parent {
            excluded.insert(app_id.clone());
            dropped.push(SkippedApp {
                app_id,
                kind,
                reason: format!("dropped: its own requirement cannot be met ({reason})"),
            });
            continue;
        }

        for blocker in blockers.into_iter().chain(range_blockers) {
            if !plan.blockers.contains(&blocker) {
                plan.blockers.push(blocker);
            }
        }
        // Kinds for the ordered apps; plain-dependency pulls
        // that plan_optional never saw are Required.
        let kinds = plan
            .ordered
            .iter()
            .map(|a| {
                (
                    a.app_id.clone(),
                    included
                        .get(a.app_id.as_str())
                        .copied()
                        .unwrap_or(RelationKind::Required),
                )
            })
            .collect();
        let mut skipped = optional.skipped;
        skipped.extend(dropped);
        skipped.sort_by(|a, b| a.app_id.cmp(&b.app_id).then(a.reason.cmp(&b.reason)));
        skipped.dedup();
        return FullResolutionPlan {
            plan,
            skipped,
            kinds,
        };
    }
    FullResolutionPlan {
        plan: ResolutionPlan {
            blockers: vec!["resolution did not converge".into()],
            ..Default::default()
        },
        skipped: dropped,
        kinds: Vec::new(),
    }
}

// ------------------------------------------------------- uninstall (Leap-22)

/// Caller choices for [`plan_uninstall`]. Both default off:
/// the safe plan removes exactly what was requested and
/// blocks when that would break an installed dependent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UninstallPolicy {
    /// Also remove installed apps that (transitively) require
    /// a requested app, instead of blocking.
    pub cascade_dependents: bool,
    /// Also remove dependencies of the removal set that no
    /// remaining installed app requires (orphans), instead of
    /// only naming them in `kept_orphans`. An orphan may have
    /// been installed deliberately, hence opt-in.
    pub remove_orphans: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UninstallReason {
    Requested,
    /// Installed dependent pulled in by cascade; names the
    /// removed app it requires (the first found, sorted).
    DependentOf(String),
    /// Dependency of the removal set that nothing remaining
    /// requires; names a removed app that required it.
    OrphanedBy(String),
}

impl UninstallReason {
    pub fn label(&self) -> String {
        match self {
            Self::Requested => "requested".into(),
            Self::DependentOf(id) => format!("depends on removed {id}"),
            Self::OrphanedBy(id) => format!("orphaned by removal of {id}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedUninstall {
    pub app_id: String,
    pub version: Version,
    pub reason: UninstallReason,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UninstallPlan {
    /// Removal order: dependents before the apps they
    /// require, deterministic (alphabetical tie-break).
    pub ordered: Vec<PlannedUninstall>,
    pub blockers: Vec<String>,
    /// Recommended/optional relations a remaining app holds
    /// on a removed app: removal proceeds, the loss is named.
    pub warnings: Vec<String>,
    /// Orphaned dependencies kept because `remove_orphans`
    /// was off (sorted).
    pub kept_orphans: Vec<String>,
}

impl UninstallPlan {
    pub fn can_proceed(&self) -> bool {
        self.blockers.is_empty() && !self.ordered.is_empty()
    }
    pub fn summary(&self) -> String {
        if !self.blockers.is_empty() {
            return format!(
                "cannot uninstall: {} blocker(s); first: {}",
                self.blockers.len(),
                self.blockers[0]
            );
        }
        format!(
            "{} app(s) to remove in order, {} warning(s), {} orphan(s) kept",
            self.ordered.len(),
            self.warnings.len(),
            self.kept_orphans.len()
        )
    }
    pub fn report_text(&self) -> String {
        let mut out = String::new();
        for app in &self.ordered {
            out.push_str(&format!(
                "remove: {} v{} ({})\n",
                app.app_id,
                app.version,
                app.reason.label()
            ));
        }
        for orphan in &self.kept_orphans {
            out.push_str(&format!(
                "kept orphan: {orphan} (nothing remaining requires it; remove explicitly or opt in)\n"
            ));
        }
        for warning in &self.warnings {
            out.push_str(&format!("warning: {warning}\n"));
        }
        for blocker in &self.blockers {
            out.push_str(&format!("blocked: {blocker}\n"));
        }
        out.push_str(&format!("uninstall plan: {}\n", self.summary()));
        out
    }
}

/// Plan removing `requested` from the installed set under the
/// declared relations (signed merged with caller, as for
/// resolution; ranged `Required` counts as a requirement,
/// `Recommended`/`Optional` only warn). Pure: removes
/// nothing. A requested app that is not installed, a
/// duplicate request, an over-large graph, a dependency
/// cycle inside the removal set, and (without cascade) any
/// installed dependent of a removed app are blockers.
pub fn plan_uninstall(
    requested: &[String],
    installed: &[(String, Version)],
    relations: &[AppRelations],
    ranged: &[RangedRelation],
    policy: &UninstallPolicy,
) -> UninstallPlan {
    let mut plan = UninstallPlan::default();
    if requested.is_empty() {
        plan.blockers.push("no apps requested for removal".into());
        return plan;
    }
    if requested.len() > MAX_RESOLVE_APPS || installed.len() > MAX_RESOLVE_APPS {
        plan.blockers.push(format!(
            "over the {MAX_RESOLVE_APPS}-app cap ({} requested, {} installed)",
            requested.len(),
            installed.len()
        ));
        return plan;
    }
    let edges: usize = relations.iter().map(|r| r.depends_on.len()).sum::<usize>() + ranged.len();
    if relations.len() > MAX_RELATIONS || edges > MAX_RELATIONS {
        plan.blockers.push(format!(
            "relation graph over the {MAX_RELATIONS} cap ({edges} edges)"
        ));
        return plan;
    }
    let installed_map: BTreeMap<&str, &Version> =
        installed.iter().map(|(id, v)| (id.as_str(), v)).collect();
    if installed_map.len() != installed.len() {
        plan.blockers
            .push("installed set lists an app twice".into());
        return plan;
    }
    // Required edges among installed apps: app -> requirements.
    let mut requires: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut soft: Vec<(String, String, RelationKind)> = Vec::new();
    for row in relations {
        if !installed_map.contains_key(row.app_id.as_str()) {
            continue;
        }
        for dep in &row.depends_on {
            if installed_map.contains_key(dep.app_id.as_str()) {
                requires
                    .entry(row.app_id.clone())
                    .or_default()
                    .insert(dep.app_id.clone());
            }
        }
    }
    for rel in ranged {
        if !installed_map.contains_key(rel.app_id.as_str())
            || !installed_map.contains_key(rel.dependency.as_str())
        {
            continue;
        }
        if rel.kind == RelationKind::Required {
            requires
                .entry(rel.app_id.clone())
                .or_default()
                .insert(rel.dependency.clone());
        } else {
            soft.push((rel.app_id.clone(), rel.dependency.clone(), rel.kind));
        }
    }
    // Reverse edges: app -> installed dependents.
    let mut dependents: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (app, deps) in &requires {
        for dep in deps {
            dependents
                .entry(dep.clone())
                .or_default()
                .insert(app.clone());
        }
    }

    let mut removal: BTreeMap<String, UninstallReason> = BTreeMap::new();
    for id in requested {
        if removal.contains_key(id) {
            plan.blockers.push(format!("{id} requested twice"));
        } else if !installed_map.contains_key(id.as_str()) {
            plan.blockers.push(format!("{id} is not installed"));
        } else {
            removal.insert(id.clone(), UninstallReason::Requested);
        }
    }
    if !plan.blockers.is_empty() {
        return plan;
    }

    // Dependents closure over the requested set.
    let mut frontier: Vec<String> = removal.keys().cloned().collect();
    let mut dependent_of: BTreeMap<String, String> = BTreeMap::new();
    while let Some(id) = frontier.pop() {
        if let Some(deps) = dependents.get(&id) {
            for dependent in deps {
                if !removal.contains_key(dependent) && !dependent_of.contains_key(dependent) {
                    dependent_of.insert(dependent.clone(), id.clone());
                    frontier.push(dependent.clone());
                }
            }
        }
    }
    if !dependent_of.is_empty() {
        if policy.cascade_dependents {
            for (dependent, of) in &dependent_of {
                removal.insert(dependent.clone(), UninstallReason::DependentOf(of.clone()));
            }
        } else {
            for (dependent, of) in &dependent_of {
                plan.blockers.push(format!(
                    "installed {dependent} requires {of}; remove {dependent} too or opt in to cascade"
                ));
            }
            return plan;
        }
    }

    // Orphans: requirements of the removal set that no
    // remaining installed app requires. Iterated, because
    // removing an orphan can orphan its own requirements.
    loop {
        let mut orphans: BTreeMap<String, String> = BTreeMap::new();
        for removed in removal.keys() {
            if let Some(deps) = requires.get(removed) {
                for dep in deps {
                    if removal.contains_key(dep) {
                        continue;
                    }
                    let still_needed = dependents
                        .get(dep)
                        .is_some_and(|ds| ds.iter().any(|d| !removal.contains_key(d)));
                    if !still_needed {
                        orphans
                            .entry(dep.clone())
                            .or_insert_with(|| removed.clone());
                    }
                }
            }
        }
        if orphans.is_empty() {
            break;
        }
        if policy.remove_orphans {
            for (orphan, by) in orphans {
                removal.insert(orphan, UninstallReason::OrphanedBy(by));
            }
        } else {
            plan.kept_orphans = orphans.keys().cloned().collect();
            break;
        }
    }

    // Soft relations from remaining apps onto removed apps.
    for (app, dep, kind) in &soft {
        if !removal.contains_key(app) && removal.contains_key(dep) {
            plan.warnings.push(format!(
                "{app} {} {dep}, which is being removed",
                match kind {
                    RelationKind::Recommended => "recommends",
                    RelationKind::Optional => "optionally uses",
                    RelationKind::Required => "requires",
                }
            ));
        }
    }
    plan.warnings.sort();
    plan.warnings.dedup();

    // Removal order: dependents first. Kahn over the removal
    // set with alphabetical tie-break; a cycle blocks.
    let mut ordered: Vec<PlannedUninstall> = Vec::new();
    let mut placed: BTreeSet<String> = BTreeSet::new();
    while placed.len() < removal.len() {
        let next = removal
            .keys()
            .filter(|id| !placed.contains(*id))
            .find(|id| {
                // Ready when every dependent inside the removal
                // set is already placed.
                dependents.get(*id).is_none_or(|ds| {
                    ds.iter()
                        .filter(|d| removal.contains_key(*d))
                        .all(|d| placed.contains(d))
                })
            })
            .cloned();
        let Some(id) = next else {
            let stuck: Vec<&str> = removal
                .keys()
                .filter(|id| !placed.contains(*id))
                .map(String::as_str)
                .collect();
            plan.blockers.push(format!(
                "dependency cycle among installed apps: {}",
                stuck.join(", ")
            ));
            return plan;
        };
        placed.insert(id.clone());
        ordered.push(PlannedUninstall {
            version: installed_map[id.as_str()].clone(),
            reason: removal[&id].clone(),
            app_id: id,
        });
    }
    plan.ordered = ordered;
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn entry(id: &str, version: &str, size: u64) -> ManifestEntry {
        ManifestEntry {
            app_id: id.into(),
            version: v(version),
            size_bytes: size,
            sha256_hex: "a".repeat(64),
            url: format!("https://example.invalid/{id}"),
            release_notes: String::new(),
            deltas: Vec::new(),
            security_floor: None,
            revoked: Vec::new(),
            depends_on: Vec::new(),
            conflicts_with: Vec::new(),
            range_relations: Vec::new(),
        }
    }

    fn rel(id: &str, deps: &[(&str, Option<&str>)], conflicts: &[&str]) -> AppRelations {
        AppRelations {
            app_id: id.into(),
            depends_on: deps
                .iter()
                .map(|(d, min)| Dependency {
                    app_id: d.to_string(),
                    min_version: min.map(v),
                })
                .collect(),
            conflicts_with: conflicts.iter().map(|c| c.to_string()).collect(),
        }
    }

    #[test]
    fn leap2_chain_and_diamond_order_dependencies_first() {
        let relations = vec![
            rel("app", &[("lib", Some("2.0.0")), ("util", None)], &[]),
            rel("lib", &[("core", None)], &[]),
            rel("util", &[("core", None)], &[]),
        ];
        let offered = vec![
            entry("app", "1.0.0", 100),
            entry("lib", "2.1.0", 200),
            entry("util", "1.0.0", 50),
            entry("core", "3.0.0", 10),
        ];
        let plan = resolve_install(&["app".into()], &relations, &offered, &[]);
        assert!(plan.can_proceed(), "{:?}", plan.blockers);
        let ids: Vec<&str> = plan.ordered.iter().map(|a| a.app_id.as_str()).collect();
        assert_eq!(ids, vec!["core", "lib", "util", "app"]);
        assert_eq!(plan.total_download_bytes, 360);
        assert!(plan.total_peak_bytes > plan.total_download_bytes);
        assert!(plan.space_verdict(Some(u64::MAX)).needed() == plan.total_peak_bytes);
        assert!(plan.space_verdict(Some(0)).blocks());
        assert!(matches!(
            plan.space_verdict(None),
            SpaceVerdict::Unknown { .. }
        ));
    }

    #[test]
    fn leap2_cycle_missing_and_minimum_block() {
        let relations = vec![rel("a", &[("b", None)], &[]), rel("b", &[("a", None)], &[])];
        let offered = vec![entry("a", "1.0.0", 1), entry("b", "1.0.0", 1)];
        let plan = resolve_install(&["a".into()], &relations, &offered, &[]);
        assert!(!plan.can_proceed());
        assert!(
            plan.blockers.iter().any(|b| b.contains("cycle")),
            "{:?}",
            plan.blockers
        );

        let relations = vec![rel("app", &[("ghost", Some("1.0.0"))], &[])];
        let plan = resolve_install(
            &["app".into()],
            &relations,
            &[entry("app", "1.0.0", 1)],
            &[],
        );
        assert!(plan.blockers.iter().any(|b| b.contains("ghost")));

        let relations = vec![rel("app", &[("lib", Some("2.0.0"))], &[])];
        let offered = vec![entry("app", "1.0.0", 1), entry("lib", "1.9.0", 1)];
        let plan = resolve_install(&["app".into()], &relations, &offered, &[]);
        assert!(plan
            .blockers
            .iter()
            .any(|b| b.contains("below the required minimum")));
    }

    #[test]
    fn leap2_conflicts_revoked_and_satisfied_dependency() {
        // Conflict with an installed app blocks; never auto-removes.
        let relations = vec![rel("app", &[], &["old"])];
        let plan = resolve_install(
            &["app".into()],
            &relations,
            &[entry("app", "1.0.0", 1)],
            &[("old".into(), v("1.0.0"))],
        );
        assert!(plan
            .blockers
            .iter()
            .any(|b| b.contains("conflicts with installed")));

        // Satisfied dependency is not force-updated.
        let relations = vec![rel("app", &[("lib", Some("2.0.0"))], &[])];
        let offered = vec![entry("app", "1.0.0", 10), entry("lib", "3.0.0", 999)];
        let plan = resolve_install(
            &["app".into()],
            &relations,
            &offered,
            &[("lib".into(), v("2.5.0"))],
        );
        assert!(plan.can_proceed(), "{:?}", plan.blockers);
        assert_eq!(plan.ordered[0].action, ResolveAction::AlreadySatisfied);
        assert_eq!(plan.total_download_bytes, 10);

        // Requested downgrade/reinstall blocks.
        let plan = resolve_install(
            &["app".into()],
            &[],
            &[entry("app", "1.0.0", 1)],
            &[("app".into(), v("1.0.0"))],
        );
        assert!(plan.blockers.iter().any(|b| b.contains("no downgrade")));

        // Revoked offered version blocks.
        let mut e = entry("app", "1.0.0", 1);
        e.revoked.push(crate::RevokedVersion {
            version: v("1.0.0"),
            reason: "bad build".into(),
        });
        let plan = resolve_install(&["app".into()], &[], &[e], &[]);
        assert!(plan.blockers.iter().any(|b| b.contains("revoked")));
    }

    #[test]
    fn leap2_bounds_and_duplicates_refused() {
        let plan = resolve_install(&[], &[], &[], &[]);
        assert!(!plan.can_proceed());
        let dup = vec![entry("app", "1.0.0", 1), entry("app", "2.0.0", 1)];
        let plan = resolve_install(&["app".into()], &[], &dup, &[]);
        assert!(plan
            .blockers
            .iter()
            .any(|b| b.contains("duplicate offered")));
        let many: Vec<String> = (0..=MAX_RESOLVE_APPS).map(|i| format!("app{i}")).collect();
        let plan = resolve_install(&many, &[], &[], &[]);
        assert!(plan.blockers.iter().any(|b| b.contains("too large")));
        let self_dep = vec![rel("app", &[("app", None)], &[])];
        let plan = resolve_install(&["app".into()], &self_dep, &[entry("app", "1.0.0", 1)], &[]);
        assert!(plan
            .blockers
            .iter()
            .any(|b| b.contains("depends on itself")));
    }

    #[test]
    fn leap8_signed_relations_extract_merge_and_gate_install() {
        // Extraction: only entries carrying signed lines get a
        // row, in manifest order.
        let mut app = entry("app", "1.0.0", 100);
        app.depends_on = vec![Dependency {
            app_id: "lib".into(),
            min_version: Some(v("2.0.0")),
        }];
        app.conflicts_with = vec!["legacy".into()];
        let manifest = Manifest {
            channel: "stable".into(),
            generated_at: "2026-12-18T00:00:00Z".into(),
            expires_at: None,
            rollout_percent: None,
            entries: vec![app.clone(), entry("lib", "2.1.0", 50)],
        };
        let signed = relations_from_manifest(&manifest);
        assert_eq!(signed.len(), 1);
        assert_eq!(signed[0].app_id, "app");
        assert_eq!(signed[0].depends_on[0].min_version, Some(v("2.0.0")));

        // Merge: caller additions union in, a caller minimum
        // below the signed one never weakens it, a higher one
        // tightens, and signed conflicts survive a caller row
        // that omits them.
        let caller = vec![
            rel("app", &[("lib", Some("1.0.0")), ("util", None)], &[]),
            rel("util", &[("core", None)], &[]),
        ];
        let merged = merge_relations(&signed, &caller);
        let app_row = merged.iter().find(|r| r.app_id == "app").unwrap();
        assert_eq!(app_row.depends_on.len(), 2);
        assert_eq!(
            app_row
                .depends_on
                .iter()
                .find(|d| d.app_id == "lib")
                .unwrap()
                .min_version,
            Some(v("2.0.0")),
            "signed minimum is not weakened by the caller"
        );
        assert_eq!(app_row.conflicts_with, vec!["legacy".to_string()]);
        let tightened = merge_relations(&signed, &[rel("app", &[("lib", Some("2.5.0"))], &[])]);
        assert_eq!(
            tightened[0].depends_on[0].min_version,
            Some(v("2.5.0")),
            "caller may tighten"
        );
        // The merged graph resolves dependencies first.
        let offered = vec![
            entry("app", "1.0.0", 100),
            entry("lib", "2.1.0", 50),
            entry("util", "1.0.0", 10),
            entry("core", "1.0.0", 10),
        ];
        let plan = resolve_install(&["app".into()], &merged, &offered, &[]);
        assert!(plan.can_proceed(), "{:?}", plan.blockers);
        let ids: Vec<&str> = plan.ordered.iter().map(|a| a.app_id.as_str()).collect();
        assert_eq!(ids.last(), Some(&"app"));
        assert!(ids.iter().position(|i| *i == "lib") < ids.iter().position(|i| *i == "app"));

        // Single-app install gate: missing dependency, too-old
        // dependency, and installed conflict each block with a
        // named reason; satisfied set is clear.
        let blockers = signed_install_blockers(&app, &[]);
        assert_eq!(blockers.len(), 1);
        assert!(blockers[0].contains("requires lib v2.0.0"), "{blockers:?}");
        let blockers = signed_install_blockers(&app, &[("lib".into(), v("1.9.0"))]);
        assert!(
            blockers[0].contains("but v1.9.0 is installed"),
            "{blockers:?}"
        );
        let blockers = signed_install_blockers(
            &app,
            &[("lib".into(), v("2.0.0")), ("legacy".into(), v("0.9.0"))],
        );
        assert_eq!(blockers.len(), 1);
        assert!(blockers[0].contains("conflicts with installed legacy"));
        assert!(signed_install_blockers(&app, &[("lib".into(), v("2.1.0"))]).is_empty());
        // No signed relations = never blocked by this gate.
        assert!(signed_install_blockers(&entry("plain", "1.0.0", 1), &[]).is_empty());
    }
    fn ranged(app: &str, dep: &str, kind: RelationKind, range: &str) -> RangedRelation {
        RangedRelation {
            app_id: app.into(),
            dependency: dep.into(),
            kind,
            range: range.into(),
        }
    }

    #[test]
    fn leap20_required_range_pulls_and_blocks_outside_range() {
        let offered = vec![entry("app", "1.0.0", 100), entry("lib", "1.5.0", 50)];
        let rels = vec![ranged("app", "lib", RelationKind::Required, "^1.0.0")];
        let full = resolve_install_full(
            &["app".into()],
            &[],
            &rels,
            &offered,
            &[],
            &OptionalPolicy::new(),
        );
        assert!(full.can_proceed(), "{:?}", full.plan.blockers);
        let ids: Vec<&str> = full
            .plan
            .ordered
            .iter()
            .map(|a| a.app_id.as_str())
            .collect();
        assert_eq!(ids, ["lib", "app"]);
        assert_eq!(full.plan.total_download_bytes, 150);

        // Offered lib outside the required range blocks, named.
        let offered = vec![entry("app", "1.0.0", 100), entry("lib", "2.0.0", 50)];
        let full = resolve_install_full(
            &["app".into()],
            &[],
            &rels,
            &offered,
            &[],
            &OptionalPolicy::new(),
        );
        assert!(!full.can_proceed());
        assert!(
            full.plan.blockers.iter().any(|b| b.contains("lib")),
            "{:?}",
            full.plan.blockers
        );

        // Installed lib inside the range satisfies; installed
        // outside with an in-range offer updates into range.
        let full = resolve_install_full(
            &["app".into()],
            &[],
            &rels,
            &offered,
            &[("lib".into(), v("1.2.0"))],
            &OptionalPolicy::new(),
        );
        // Offered 2.0.0 is outside ^1; installed 1.2.0 is in
        // range and must not be force-updated out of it.
        assert!(full.can_proceed(), "{:?}", full.plan.blockers);
        let lib = full
            .plan
            .ordered
            .iter()
            .find(|a| a.app_id == "lib")
            .unwrap();
        assert_eq!(lib.action, ResolveAction::AlreadySatisfied);
        assert_eq!(lib.version, v("1.2.0"));
    }

    #[test]
    fn leap20_recommended_and_optional_discipline() {
        let offered = vec![
            entry("app", "1.0.0", 100),
            entry("spell", "1.0.0", 10),
            entry("themes", "1.0.0", 20),
            entry("broken", "1.0.0", 5),
        ];
        // broken's own plain dependency is missing: as a
        // recommended inclusion it drops with a reason instead
        // of blocking app.
        let relations = vec![rel("broken", &[("ghost", None)], &[])];
        let rels = vec![
            ranged("app", "spell", RelationKind::Recommended, "*"),
            ranged("app", "themes", RelationKind::Optional, "*"),
            ranged("app", "broken", RelationKind::Recommended, "*"),
        ];
        let full = resolve_install_full(
            &["app".into()],
            &relations,
            &rels,
            &offered,
            &[],
            &OptionalPolicy::new(),
        );
        assert!(full.can_proceed(), "{:?}", full.plan.blockers);
        let ids: Vec<&str> = full
            .plan
            .ordered
            .iter()
            .map(|a| a.app_id.as_str())
            .collect();
        assert!(ids.contains(&"spell") && ids.contains(&"app"));
        assert!(!ids.contains(&"themes") && !ids.contains(&"broken"));
        assert!(full.skipped.iter().any(|s| s.app_id == "themes"));
        assert!(full
            .skipped
            .iter()
            .any(|s| s.app_id == "broken" && s.reason.contains("ghost")));
        // Opt-in pulls themes; budget drops it again.
        let mut policy = OptionalPolicy::new();
        policy.opt_in.insert("themes".into());
        let full = resolve_install_full(&["app".into()], &relations, &rels, &offered, &[], &policy);
        assert!(full.plan.ordered.iter().any(|a| a.app_id == "themes"));
        policy.max_download_bytes = Some(115);
        let full = resolve_install_full(&["app".into()], &relations, &rels, &offered, &[], &policy);
        assert!(full.can_proceed(), "{:?}", full.plan.blockers);
        assert!(!full.plan.ordered.iter().any(|a| a.app_id == "themes"));
        assert!(full.plan.ordered.iter().any(|a| a.app_id == "spell"));
        // Recommended disabled: spell skipped, app still plans.
        let mut policy = OptionalPolicy::new();
        policy.include_recommended = false;
        let full = resolve_install_full(&["app".into()], &relations, &rels, &offered, &[], &policy);
        assert!(full.can_proceed(), "{:?}", full.plan.blockers);
        assert!(!full.plan.ordered.iter().any(|a| a.app_id == "spell"));
    }

    #[test]
    fn leap20_merge_ranged_never_drops_signed() {
        let signed = vec![ranged("app", "lib", RelationKind::Required, "^1.0.0")];
        let caller = vec![
            ranged("app", "lib", RelationKind::Optional, "*"),
            ranged("app", "lib", RelationKind::Required, "^1.0.0"),
        ];
        let merged = merge_ranged_relations(&signed, &caller);
        assert_eq!(merged.len(), 2);
        assert!(merged.contains(&signed[0]));
    }

    fn inst(ids: &[&str]) -> Vec<(String, Version)> {
        ids.iter()
            .map(|id| (id.to_string(), Version::parse("1.0.0").unwrap()))
            .collect()
    }
    fn urel(app: &str, deps: &[&str]) -> AppRelations {
        AppRelations {
            app_id: app.into(),
            depends_on: deps
                .iter()
                .map(|d| Dependency {
                    app_id: d.to_string(),
                    min_version: None,
                })
                .collect(),
            conflicts_with: Vec::new(),
        }
    }

    #[test]
    fn uninstall_blocks_on_dependents_and_cascades_in_order() {
        // app -> lib -> runtime; tool -> lib
        let installed = inst(&["app", "lib", "runtime", "tool"]);
        let relations = vec![
            urel("app", &["lib"]),
            urel("lib", &["runtime"]),
            urel("tool", &["lib"]),
        ];
        let plan = plan_uninstall(
            &["lib".into()],
            &installed,
            &relations,
            &[],
            &UninstallPolicy::default(),
        );
        assert!(!plan.can_proceed());
        assert_eq!(plan.blockers.len(), 2, "{:?}", plan.blockers);
        // Cascade: dependents first, lib last; runtime orphan kept.
        let policy = UninstallPolicy {
            cascade_dependents: true,
            remove_orphans: false,
        };
        let plan = plan_uninstall(&["lib".into()], &installed, &relations, &[], &policy);
        assert!(plan.can_proceed(), "{:?}", plan.blockers);
        let ids: Vec<&str> = plan.ordered.iter().map(|a| a.app_id.as_str()).collect();
        assert_eq!(ids, vec!["app", "tool", "lib"]);
        assert_eq!(plan.kept_orphans, vec!["runtime"]);
        // Orphan removal iterates: runtime goes too, after lib.
        let policy = UninstallPolicy {
            cascade_dependents: true,
            remove_orphans: true,
        };
        let plan = plan_uninstall(&["lib".into()], &installed, &relations, &[], &policy);
        let ids: Vec<&str> = plan.ordered.iter().map(|a| a.app_id.as_str()).collect();
        assert_eq!(ids, vec!["app", "tool", "lib", "runtime"]);
        assert!(matches!(
            plan.ordered[3].reason,
            UninstallReason::OrphanedBy(ref by) if by == "lib"
        ));
    }

    #[test]
    fn uninstall_orphan_kept_when_still_needed_and_soft_relations_warn() {
        let installed = inst(&["app", "lib", "other", "fan"]);
        let relations = vec![urel("app", &["lib"]), urel("other", &["lib"])];
        let ranged = vec![
            RangedRelation {
                app_id: "fan".into(),
                dependency: "app".into(),
                kind: RelationKind::Recommended,
                range: "*".into(),
            },
            RangedRelation {
                app_id: "other".into(),
                dependency: "app".into(),
                kind: RelationKind::Required,
                range: "*".into(),
            },
        ];
        // other requires app (ranged required): blocks.
        let plan = plan_uninstall(
            &["app".into()],
            &installed,
            &relations,
            &ranged,
            &UninstallPolicy::default(),
        );
        assert!(!plan.can_proceed(), "{:?}", plan.blockers);
        // Cascade removes other too; lib still needed by nobody
        // after app+other go, so it orphans; fan warns.
        let policy = UninstallPolicy {
            cascade_dependents: true,
            remove_orphans: false,
        };
        let plan = plan_uninstall(&["app".into()], &installed, &relations, &ranged, &policy);
        assert!(plan.can_proceed(), "{:?}", plan.blockers);
        assert_eq!(plan.kept_orphans, vec!["lib"]);
        assert_eq!(plan.warnings.len(), 1);
        assert!(
            plan.warnings[0].contains("fan recommends app"),
            "{:?}",
            plan.warnings
        );
    }

    #[test]
    fn uninstall_refusals() {
        let installed = inst(&["a", "b"]);
        let relations = vec![urel("a", &["b"]), urel("b", &["a"])];
        // Cycle inside removal set blocks.
        let plan = plan_uninstall(
            &["a".into(), "b".into()],
            &installed,
            &relations,
            &[],
            &UninstallPolicy::default(),
        );
        assert!(!plan.can_proceed());
        assert!(plan.blockers[0].contains("cycle"), "{:?}", plan.blockers);
        // Not installed / duplicate / empty.
        assert!(!plan_uninstall(
            &["ghost".into()],
            &installed,
            &[],
            &[],
            &UninstallPolicy::default()
        )
        .can_proceed());
        assert!(!plan_uninstall(
            &["a".into(), "a".into()],
            &installed,
            &[],
            &[],
            &UninstallPolicy::default()
        )
        .can_proceed());
        assert!(
            !plan_uninstall(&[], &installed, &[], &[], &UninstallPolicy::default()).can_proceed()
        );
    }
}
