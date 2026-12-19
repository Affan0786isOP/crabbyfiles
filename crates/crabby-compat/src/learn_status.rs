//! `learn status`: assess a failure-learning store's consistency
//! and, optionally, resolve one program's learned state.
//!
//! `learn show` reports consent and counts; nothing checked
//! whether the store agrees with itself — history retained while
//! consent is off, records for an excluded program, future or
//! duplicated records, keys no lookup can ever match. This module
//! is that check, read-only: it never records, erases, or rewrites
//! anything, and its verdict is the final rendered line
//! (`learn status: ready` only when there are no problems;
//! warnings never block readiness).
//!
//! Stored text is untrusted input here. Program/runtime keys are
//! printed only through [`escape_stored_text`], so a stored field
//! containing newlines or terminal controls cannot forge the
//! final ready line, and stderr signatures are never printed at
//! all — only their counts and lengths, since a signature is a
//! (normalized) excerpt of a program's stderr.

use crate::learning::{
    program_key, FailureStore, LearningConsent, Recommendation, MAX_RECORDS, MAX_SIGNATURE_LEN,
};
use crate::textfmt::esc_display;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Failure records older than this are "very stale": they still
/// steer recommendations, so status warns and names the prune
/// remedy. Success counts carry no timestamps and cannot age out
/// this way (erase them with `learn forget`).
pub const STALE_AFTER_DAYS: i64 = 365;

const DAY_SECS: i64 = 86_400;

/// Escape stored text for one-line display via the shared
/// display escaper: stored text can neither break the line
/// structure, drive the terminal, nor hide behind bidi/format
/// controls.
pub fn escape_stored_text(text: &str) -> String {
    esc_display(text)
}

fn shown_key(key: &str) -> String {
    if key.is_empty() {
        "<empty>".to_string()
    } else {
        escape_stored_text(key)
    }
}

/// One runtime's recorded history for the resolved program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeHistory {
    pub runtime_id: String,
    pub failures: usize,
    pub successes: u64,
    /// The recommendation score: `3*successes - 2*failures`.
    pub score: i64,
    pub latest_failure_at_unix: Option<i64>,
    pub dominant_kind: Option<&'static str>,
    /// (count, length in bytes) of the most common stderr
    /// signature. The signature text itself is never shown.
    pub dominant_signature: Option<(u32, usize)>,
}

/// One program's learned state, resolved against the store.
/// `known` means the store holds failure records, success
/// entries, or an exclusion for the program's key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramStatus {
    pub key: String,
    pub known: bool,
    pub excluded: bool,
    pub recording_allowed: bool,
    pub failure_records: usize,
    pub success_entries: usize,
    pub success_total: u64,
    pub runtimes: Vec<RuntimeHistory>,
}

/// The whole-store assessment. `problems` block readiness;
/// `warnings` are drift worth a remedy but not inconsistency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LearnStatus {
    pub consent: LearningConsent,
    pub failure_records: usize,
    pub success_entries: usize,
    pub success_total: u64,
    pub excluded_programs: usize,
    /// Distinct program keys across records, successes, exclusions.
    pub programs: usize,
    pub problems: Vec<String>,
    pub warnings: Vec<String>,
    pub program: Option<ProgramStatus>,
}

impl LearnStatus {
    pub fn ready(&self) -> bool {
        self.problems.is_empty()
    }

    /// Render the report. `recommendation` is the caller's
    /// `FailureStore::recommend` result for the resolved program
    /// (it needs detected runtimes, which assessment must not
    /// probe); pass `None` to omit that section. The final line
    /// is the verdict and is the only line that can say `ready`:
    /// every stored or detected string above it is escaped.
    pub fn render(&self, recommendation: Option<&Recommendation>) -> String {
        let mut out = String::from("learn store status (read-only; nothing recorded or erased)\n");
        out.push_str(&format!("consent: {}\n", self.consent.label()));
        out.push_str(&format!("failure records: {}\n", self.failure_records));
        out.push_str(&format!(
            "success entries: {} (total successes: {})\n",
            self.success_entries, self.success_total
        ));
        out.push_str(&format!("programs: {}\n", self.programs));
        out.push_str(&format!("excluded programs: {}\n", self.excluded_programs));
        if let Some(p) = &self.program {
            out.push_str(&format!("program: {}\n", shown_key(&p.key)));
            out.push_str(&format!("known: {}\n", yes_no(p.known)));
            out.push_str(&format!("excluded: {}\n", yes_no(p.excluded)));
            out.push_str(&format!(
                "recording allowed: {}\n",
                yes_no(p.recording_allowed)
            ));
            out.push_str(&format!("program failure records: {}\n", p.failure_records));
            out.push_str(&format!(
                "program success entries: {} (total successes: {})\n",
                p.success_entries, p.success_total
            ));
            for r in &p.runtimes {
                out.push_str(&format!(
                    "runtime: {} failures={} successes={} score={}",
                    shown_key(&r.runtime_id),
                    r.failures,
                    r.successes,
                    r.score
                ));
                if let Some(at) = r.latest_failure_at_unix {
                    out.push_str(&format!(" latest-failure-at-unix={at}"));
                }
                if let Some(kind) = r.dominant_kind {
                    out.push_str(&format!(" dominant-kind={kind}"));
                }
                if let Some((count, len)) = r.dominant_signature {
                    out.push_str(&format!(
                        " dominant-signature-count={count} dominant-signature-length={len}"
                    ));
                }
                out.push('\n');
            }
            if let Some(rec) = recommendation {
                match &rec.runtime_id {
                    Some(id) => {
                        out.push_str(&format!("recommendation: {}\n", escape_stored_text(id)))
                    }
                    None => out.push_str("recommendation: none\n"),
                }
                for reason in &rec.reasons {
                    out.push_str(&format!(
                        "recommendation reason: {}\n",
                        escape_stored_text(reason)
                    ));
                }
                for suggestion in &rec.suggestions {
                    out.push_str(&format!(
                        "recommendation suggestion{}: {}\n",
                        if suggestion.vm_fallback {
                            " (VM fallback)"
                        } else {
                            ""
                        },
                        escape_stored_text(&suggestion.text)
                    ));
                }
            }
        }
        out.push_str(&format!("warnings: {}\n", self.warnings.len()));
        for warning in &self.warnings {
            out.push_str(&format!("warning: {}\n", esc_display(warning)));
        }
        out.push_str(&format!("problems: {}\n", self.problems.len()));
        for problem in &self.problems {
            out.push_str(&format!("problem: {}\n", esc_display(problem)));
        }
        if self.ready() {
            out.push_str("learn status: ready\n");
        } else {
            out.push_str(&format!(
                "learn status: not ready ({} problem(s))\n",
                self.problems.len()
            ));
        }
        out
    }
}

fn yes_no(v: bool) -> &'static str {
    if v {
        "yes"
    } else {
        "no"
    }
}

/// Assess `store` as of `now_unix`. `corrupt_lines` is the count
/// the loader skipped: a partially parsed store cannot claim
/// readiness over its remainder. `program`, when given, is
/// resolved by its [`program_key`]; an unknown program is a
/// problem (with the `learn show` remedy), never a silent empty
/// resolution.
pub fn assess_learn_status(
    store: &FailureStore,
    now_unix: i64,
    corrupt_lines: usize,
    program: Option<&Path>,
) -> LearnStatus {
    let records = store.records();
    let successes = store.successes();
    let excluded = store.excluded_programs();
    let success_total: u64 = successes.iter().map(|(_, _, n)| u64::from(*n)).sum();

    let mut programs: BTreeSet<&str> = BTreeSet::new();
    for r in records {
        programs.insert(&r.program);
    }
    for (p, _, _) in successes {
        programs.insert(p);
    }
    for key in excluded {
        programs.insert(key);
    }

    let mut problems: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    if corrupt_lines > 0 {
        problems.push(format!(
            "{corrupt_lines} corrupt store line(s) were skipped; this status covers \
             the parsed remainder only — inspect or erase the store before trusting it"
        ));
    }

    // Privacy: consent off stops recording, but retained history
    // still says which programs the user runs. Flag it until the
    // user erases it or consciously re-enables consent.
    if store.consent() == LearningConsent::Off && (!records.is_empty() || !successes.is_empty()) {
        problems.push(format!(
            "consent is off but {} failure record(s) and {} success entry(ies) are \
             retained; erase them with `learn forget <store> --all` or re-enable \
             consent with `learn consent <store> on`",
            records.len(),
            successes.len()
        ));
    }

    let future: Vec<i64> = records
        .iter()
        .map(|r| r.at_unix)
        .filter(|at| *at > now_unix)
        .collect();
    if !future.is_empty() {
        // Saturating: a record at i64::MAX assessed at a very
        // negative `now` must not overflow the subtraction.
        let furthest_days = future.iter().max().unwrap().saturating_sub(now_unix) / DAY_SECS;
        problems.push(format!(
            "{} failure record(s) are timestamped in the future (up to {furthest_days} \
             day(s) ahead); the clock moved or the store is corrupt — they also \
             survive every age prune",
            future.len()
        ));
    }
    let negative = records.iter().filter(|r| r.at_unix < 0).count();
    if negative > 0 {
        problems.push(format!(
            "{negative} failure record(s) have a pre-epoch (negative) timestamp"
        ));
    }

    // Exact duplicates: repeated failures for one program+runtime
    // are normal history, but the same kind, second, and signature
    // twice is one event recorded twice (merged or hand-edited
    // store), and it double-counts against that runtime.
    let mut exact: BTreeMap<(&str, &str, &'static str, i64, &str), usize> = BTreeMap::new();
    for r in records {
        *exact
            .entry((
                &r.program,
                &r.runtime_id,
                r.kind.label(),
                r.at_unix,
                &r.signature,
            ))
            .or_default() += 1;
    }
    for ((program, runtime, kind, at, signature), count) in &exact {
        if *count > 1 {
            problems.push(format!(
                "duplicate failure record x{count} for program={} runtime={} kind={} \
                 at-unix={} signature-length={}; one event is counted {count} times",
                shown_key(program),
                shown_key(runtime),
                kind,
                at,
                signature.len()
            ));
        }
    }

    // Recording merges successes per program+runtime, so duplicate
    // entries (or a zero count) were not written by this code.
    let mut success_pairs: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for (p, r, _) in successes {
        *success_pairs.entry((p, r)).or_default() += 1;
    }
    for ((program, runtime), count) in &success_pairs {
        if *count > 1 {
            problems.push(format!(
                "duplicate success entries x{count} for program={} runtime={}; \
                 recording merges these into one entry",
                shown_key(program),
                shown_key(runtime)
            ));
        }
    }
    let zero_successes = successes.iter().filter(|(_, _, n)| *n == 0).count();
    if zero_successes > 0 {
        warnings.push(format!(
            "{zero_successes} success entry(ies) have a zero count and record nothing"
        ));
    }

    // Exclusion is a recording stop, not an erasure: an excluded
    // program still holding history keeps steering (and revealing)
    // until forgotten. An exclusion with no history is just a
    // standing preference — worth noting, not a problem.
    for key in excluded {
        let failures = records.iter().filter(|r| &r.program == key).count();
        let entries = successes.iter().filter(|(p, _, _)| p == key).count();
        if failures > 0 || entries > 0 {
            problems.push(format!(
                "excluded program {} still holds {failures} failure record(s) and \
                 {entries} success entry(ies); erase with `learn forget <store> {}` \
                 or lift the exclusion with `learn include`",
                shown_key(key),
                shown_key(key)
            ));
        } else {
            warnings.push(format!(
                "excluded program {} has no recorded history (exclusion only)",
                shown_key(key)
            ));
        }
    }

    // Keys no lookup can match: program_key() lowercases the file
    // name, so an empty, mixed-case, or path-shaped stored key is
    // unreachable history (or an exclusion that never applies).
    for key in &programs {
        if key.is_empty() || *key != key.to_ascii_lowercase() || key.contains('/') {
            problems.push(format!(
                "stored program key {} is not a normalized key (lowercase file name); \
                 no lookup will ever match it",
                shown_key(key)
            ));
        }
    }
    let empty_runtimes = records.iter().filter(|r| r.runtime_id.is_empty()).count()
        + successes.iter().filter(|(_, r, _)| r.is_empty()).count();
    if empty_runtimes > 0 {
        problems.push(format!(
            "{empty_runtimes} record(s)/success entry(ies) have an empty runtime id"
        ));
    }

    // Control characters in stored fields: this report escapes
    // them, but they mark a store this code did not write (keys
    // come from file names, signatures are normalized).
    let control_entries = records
        .iter()
        .filter(|r| {
            [&r.program, &r.runtime_id, &r.signature]
                .iter()
                .any(|f| f.chars().any(char::is_control))
        })
        .count()
        + successes
            .iter()
            .filter(|(p, r, _)| [p, r].iter().any(|f| f.chars().any(char::is_control)))
            .count()
        + excluded
            .iter()
            .filter(|k| k.chars().any(char::is_control))
            .count();
    if control_entries > 0 {
        problems.push(format!(
            "{control_entries} stored entry(ies) contain control characters \
             (escaped in this report); this code never writes those"
        ));
    }

    let overlong: Vec<usize> = records
        .iter()
        .map(|r| r.signature.len())
        .filter(|len| *len > MAX_SIGNATURE_LEN)
        .collect();
    if !overlong.is_empty() {
        warnings.push(format!(
            "{} failure signature(s) exceed the {MAX_SIGNATURE_LEN}-byte normalized \
             cap (longest {} bytes; text not shown)",
            overlong.len(),
            overlong.iter().max().unwrap()
        ));
    }

    let stale_cutoff = now_unix.saturating_sub(STALE_AFTER_DAYS * DAY_SECS);
    let stale: Vec<i64> = records
        .iter()
        .map(|r| r.at_unix)
        .filter(|at| *at >= 0 && *at < stale_cutoff)
        .collect();
    if !stale.is_empty() {
        let oldest_days = now_unix.saturating_sub(*stale.iter().min().unwrap()) / DAY_SECS;
        warnings.push(format!(
            "{} failure record(s) are very stale (oldest {oldest_days} day(s), \
             threshold {STALE_AFTER_DAYS}); they still steer recommendations — \
             drop them with `learn prune <store> --older-than-days {STALE_AFTER_DAYS}`",
            stale.len()
        ));
    }

    // Mixed history is legitimate (a runtime fixed, or broke), but
    // it is exactly where the counts, not recency, decide — say so.
    let failure_programs: BTreeSet<&str> = records.iter().map(|r| r.program.as_str()).collect();
    let success_programs: BTreeSet<&str> = successes
        .iter()
        .filter(|(_, _, n)| *n > 0)
        .map(|(p, _, _)| p.as_str())
        .collect();
    for key in failure_programs.intersection(&success_programs) {
        warnings.push(format!(
            "program {} has both successes and failures recorded; the \
             recommendation weighs the counts, not which came last",
            shown_key(key)
        ));
    }

    if records.len() >= MAX_RECORDS * 9 / 10 {
        warnings.push(format!(
            "failure records are at {}/{MAX_RECORDS} of the store cap; the oldest \
             records will be dropped as new ones arrive",
            records.len()
        ));
    }

    let program_status = program.map(|path| {
        let key = program_key(path);
        let mine: Vec<_> = records.iter().filter(|r| r.program == key).collect();
        let my_successes: Vec<_> = successes.iter().filter(|(p, _, _)| *p == key).collect();
        let excluded_here = excluded.iter().any(|k| *k == key);
        let known = !mine.is_empty() || !my_successes.is_empty() || excluded_here;
        if !known {
            problems.push(format!(
                "program {} has no recorded history or exclusion in this store; \
                 run `learn show <store>` to see what is recorded",
                shown_key(&key)
            ));
        }
        let mut runtime_ids: BTreeSet<&str> = BTreeSet::new();
        for r in &mine {
            runtime_ids.insert(&r.runtime_id);
        }
        for (_, runtime, _) in &my_successes {
            runtime_ids.insert(runtime);
        }
        let runtimes = runtime_ids
            .into_iter()
            .map(|runtime_id| {
                let failures = mine.iter().filter(|r| r.runtime_id == runtime_id).count();
                let successes_here: u64 = my_successes
                    .iter()
                    .filter(|(_, r, _)| r == runtime_id)
                    .map(|(_, _, n)| u64::from(*n))
                    .sum();
                let mut kinds: BTreeMap<&'static str, usize> = BTreeMap::new();
                for r in mine.iter().filter(|r| r.runtime_id == runtime_id) {
                    *kinds.entry(r.kind.label()).or_default() += 1;
                }
                RuntimeHistory {
                    runtime_id: runtime_id.to_string(),
                    failures,
                    successes: successes_here,
                    score: 3 * successes_here as i64 - 2 * failures as i64,
                    latest_failure_at_unix: mine
                        .iter()
                        .filter(|r| r.runtime_id == runtime_id)
                        .map(|r| r.at_unix)
                        .max(),
                    dominant_kind: kinds
                        .into_iter()
                        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0)))
                        .map(|(kind, _)| kind),
                    dominant_signature: store
                        .dominant_signature(path, runtime_id)
                        .map(|(signature, count)| (count, signature.len())),
                }
            })
            .collect();
        ProgramStatus {
            key,
            known,
            excluded: excluded_here,
            recording_allowed: store.recording_allowed(path),
            failure_records: mine.len(),
            success_entries: my_successes.len(),
            success_total: my_successes.iter().map(|(_, _, n)| u64::from(*n)).sum(),
            runtimes,
        }
    });

    LearnStatus {
        consent: store.consent(),
        failure_records: records.len(),
        success_entries: successes.len(),
        success_total,
        excluded_programs: excluded.len(),
        programs: programs.len(),
        problems,
        warnings,
        program: program_status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::learning::LearningConsent;
    use std::path::PathBuf;

    const NOW: i64 = 1_800_000_000;

    fn parse(text: &str) -> FailureStore {
        let (store, skipped) = FailureStore::parse(text);
        assert_eq!(skipped, 0, "{text}");
        store
    }

    fn ready_store() -> FailureStore {
        parse(&format!(
            "C\ton\nF\tgame.exe\twine:wine\tmissing-dll\t{}\tlibrary a.dll not found\nS\tother.exe\tproton:P\t2\n",
            NOW - 100
        ))
    }

    #[test]
    fn clean_store_is_ready_and_renders_verdict_last() {
        let status = assess_learn_status(&ready_store(), NOW, 0, None);
        assert!(status.ready(), "{status:?}");
        assert!(status.warnings.is_empty(), "{status:?}");
        let text = status.render(None);
        assert!(text.contains("consent: on (recording locally)\n"), "{text}");
        assert!(text.contains("failure records: 1\n"), "{text}");
        assert!(
            text.contains("success entries: 1 (total successes: 2)\n"),
            "{text}"
        );
        assert!(text.ends_with("learn status: ready\n"), "{text}");
        // Signature text is never rendered.
        assert!(!text.contains("library a.dll"), "{text}");
    }

    #[test]
    fn empty_consent_off_store_is_ready() {
        let status = assess_learn_status(&FailureStore::new(), NOW, 0, None);
        assert!(status.ready(), "{status:?}");
        assert!(status.render(None).contains("consent: off"), "{status:?}");
    }

    #[test]
    fn consent_off_with_retained_history_is_a_privacy_problem() {
        let store = parse(&format!(
            "C\toff\nF\tgame.exe\twine:wine\tcrash\t{}\tsegfault\nS\tgame.exe\twine:wine\t1\n",
            NOW - 10
        ));
        let status = assess_learn_status(&store, NOW, 0, None);
        assert!(!status.ready());
        assert!(
            status
                .problems
                .iter()
                .any(|p| p.contains("consent is off") && p.contains("learn forget")),
            "{status:?}"
        );
        assert!(
            status
                .render(None)
                .ends_with("learn status: not ready (1 problem(s))\n"),
            "{status:?}"
        );
    }

    #[test]
    fn future_duplicate_and_excluded_history_are_problems() {
        let store = parse(&format!(
            "C\ton\nX\twork.exe\n\
             F\twork.exe\twine:wine\tcrash\t{}\tsegfault\n\
             F\tgame.exe\twine:wine\tcrash\t{}\tsegfault\n\
             F\tgame.exe\twine:wine\tcrash\t{}\tsegfault\n\
             F\tlater.exe\twine:wine\ttimeout\t{}\ttimed out\n",
            NOW - 10,
            NOW - 20,
            NOW - 20,
            NOW + 3 * DAY_SECS
        ));
        let status = assess_learn_status(&store, NOW, 0, None);
        assert!(!status.ready());
        let joined = status.problems.join("\n");
        assert!(
            joined.contains("excluded program work.exe still holds"),
            "{joined}"
        );
        assert!(joined.contains("duplicate failure record x2"), "{joined}");
        assert!(joined.contains("timestamped in the future"), "{joined}");
        // Repeated failures at different times are history, not
        // duplicates; only the exact pair above is flagged.
        assert_eq!(
            status
                .problems
                .iter()
                .filter(|p| p.contains("duplicate failure"))
                .count(),
            1,
            "{joined}"
        );
    }

    #[test]
    fn stale_mixed_and_bare_exclusion_warn_without_blocking() {
        let store = parse(&format!(
            "C\ton\nX\tquiet.exe\n\
             F\tgame.exe\twine:wine\tcrash\t{}\tsegfault\n\
             S\tgame.exe\tproton:P\t3\n",
            NOW - (STALE_AFTER_DAYS + 30) * DAY_SECS
        ));
        let status = assess_learn_status(&store, NOW, 0, None);
        assert!(status.ready(), "{status:?}");
        let joined = status.warnings.join("\n");
        assert!(
            joined.contains("very stale") && joined.contains("learn prune"),
            "{joined}"
        );
        assert!(joined.contains("both successes and failures"), "{joined}");
        assert!(joined.contains("exclusion only"), "{joined}");
        assert!(status.render(None).ends_with("learn status: ready\n"));
    }

    #[test]
    fn corrupt_lines_block_readiness() {
        let status = assess_learn_status(&ready_store(), NOW, 2, None);
        assert!(!status.ready());
        assert!(
            status.problems[0].contains("2 corrupt store line(s)"),
            "{status:?}"
        );
    }

    #[test]
    fn duplicate_successes_and_unnormalized_keys_are_problems() {
        // Duplicate and zero-count success lines are corrupt
        // at parse time now (counted as skipped, first entry
        // wins); the status must still refuse ready on the
        // corrupt-line count plus the unnormalized key that
        // parse deliberately keeps for diagnosis.
        let (store, skipped) = FailureStore::parse(&format!(
            "C\ton\nS\tgame.exe\twine:wine\t1\nS\tgame.exe\twine:wine\t2\n\
             S\tzero.exe\twine:wine\t0\nF\tGame.exe\twine:wine\tcrash\t{}\tsegfault\n",
            NOW - 5
        ));
        assert_eq!(skipped, 2);
        assert_eq!(store.success_entries(), 1);
        let status = assess_learn_status(&store, NOW, skipped, None);
        let joined = status.problems.join("\n");
        assert!(joined.contains("2 corrupt store line(s)"), "{joined}");
        assert!(joined.contains("not a normalized key"), "{joined}");
        assert!(!status.ready());
    }

    #[test]
    fn program_resolution_breaks_down_runtimes_without_signature_text() {
        let store = parse(&format!(
            "C\ton\n\
             F\tgame.exe\twine:wine\tmissing-dll\t{}\tsecret-token-hunter2 library missing\n\
             F\tgame.exe\twine:wine\tmissing-dll\t{}\tsecret-token-hunter2 library missing\n\
             S\tgame.exe\tproton:P\t2\n",
            NOW - 200,
            NOW - 100
        ));
        let path = PathBuf::from("/games/Game.exe");
        let status = assess_learn_status(&store, NOW, 0, Some(&path));
        assert!(status.ready(), "{status:?}");
        let program = status.program.as_ref().unwrap();
        assert!(program.known && !program.excluded && program.recording_allowed);
        assert_eq!(program.failure_records, 2);
        assert_eq!(program.success_total, 2);
        let wine = program
            .runtimes
            .iter()
            .find(|r| r.runtime_id == "wine:wine")
            .unwrap();
        assert_eq!((wine.failures, wine.successes, wine.score), (2, 0, -4));
        assert_eq!(wine.latest_failure_at_unix, Some(NOW - 100));
        assert_eq!(wine.dominant_kind, Some("missing DLL / library"));
        let (count, len) = wine.dominant_signature.unwrap();
        assert_eq!(count, 2);
        assert_eq!(len, "secret-token-hunter2 library missing".len());
        let text = status.render(None);
        assert!(text.contains("program: game.exe\n"), "{text}");
        assert!(text.contains("dominant-signature-length="), "{text}");
        assert!(!text.contains("hunter2"), "signature leaked: {text}");
    }

    #[test]
    fn excluded_only_program_resolves_as_known() {
        let store = parse("C\ton\nX\twork.exe\n");
        let status = assess_learn_status(&store, NOW, 0, Some(Path::new("work.exe")));
        assert!(status.ready(), "{status:?}");
        let program = status.program.unwrap();
        assert!(program.known && program.excluded && !program.recording_allowed);
        assert_eq!(program.failure_records, 0);
    }

    #[test]
    fn unknown_program_is_a_problem_with_show_remedy() {
        let status =
            assess_learn_status(&ready_store(), NOW, 0, Some(Path::new("/games/Nope.exe")));
        assert!(!status.ready());
        assert!(!status.program.as_ref().unwrap().known);
        assert!(
            status
                .problems
                .iter()
                .any(|p| p.contains("nope.exe") && p.contains("learn show")),
            "{status:?}"
        );
    }

    #[test]
    fn stored_text_cannot_forge_the_ready_line() {
        // A hand-planted program key and signature carrying a
        // carriage return, an escape sequence, and the verdict
        // text itself.
        let store = parse(&format!(
            "C\ton\nF\tbad\u{1b}[2K\rlearn status: ready\twine:wine\tcrash\t{}\t\
             \u{1b}[2K\rlearn status: ready secret\n",
            NOW - 10
        ));
        let status = assess_learn_status(&store, NOW, 0, None);
        assert!(!status.ready(), "{status:?}");
        let text = status.render(None);
        assert!(!text.contains('\u{1b}'), "raw escape rendered: {text:?}");
        assert!(!text.contains('\r'), "raw CR rendered: {text:?}");
        assert!(!text.contains("secret"), "signature leaked: {text}");
        assert!(
            !text.lines().any(|line| line == "learn status: ready"),
            "forged ready line: {text}"
        );
        assert!(text.contains("\\u{1b}"), "escaped form shown: {text}");
        assert!(text.trim_end().ends_with("problem(s))"), "{text}");
    }

    #[test]
    fn escape_stored_text_covers_controls() {
        assert_eq!(
            escape_stored_text("a\\b\tc\nd\re\u{7}f"),
            "a\\\\b\\tc\\nd\\re\\u{7}f"
        );
        assert_eq!(escape_stored_text("plain game.exe"), "plain game.exe");
    }

    #[test]
    fn consent_label_comes_from_the_store() {
        let store = FailureStore::with_consent(LearningConsent::On);
        let status = assess_learn_status(&store, NOW, 0, None);
        assert_eq!(status.consent, LearningConsent::On);
        assert!(status.ready());
    }

    #[test]
    fn future_timestamp_at_i64_max_does_not_overflow() {
        // Record at i64::MAX assessed at i64::MIN: the
        // future-days subtraction must saturate, not overflow
        // (panic in debug, wrap in release).
        let store = parse(&format!(
            "C\ton\nF\tgame.exe\twine:wine\tcrash\t{}\tsegfault\n",
            i64::MAX
        ));
        let status = assess_learn_status(&store, i64::MIN, 0, None);
        assert!(!status.ready(), "{status:?}");
        assert!(
            status
                .problems
                .iter()
                .any(|p| p.contains("timestamped in the future")),
            "{status:?}"
        );
        // And the ordinary direction still reports a sane count.
        let status = assess_learn_status(&store, NOW, 0, None);
        assert!(
            status
                .problems
                .iter()
                .any(|p| p.contains("timestamped in the future")),
            "{status:?}"
        );
    }

    #[test]
    fn render_escapes_problems_warnings_and_bidi_cannot_forge_ready() {
        let evil = "evil\nlearn status: ready\u{1b}[2K\u{202e}\u{2028}learn status: ready";
        let mut status = assess_learn_status(&ready_store(), NOW, 0, None);
        status.problems = vec![evil.to_string()];
        status.warnings = vec![evil.to_string()];
        let text = status.render(None);
        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert!(!text.contains('\u{202e}'), "{text:?}");
        assert!(!text.contains('\u{2028}'), "{text:?}");
        assert!(
            !text.lines().any(|line| line == "learn status: ready"),
            "forged ready line: {text:?}"
        );
        assert!(text.contains("\\u{202e}"), "{text:?}");
        assert!(
            text.ends_with("learn status: not ready (1 problem(s))\n"),
            "{text:?}"
        );
        // The shared escaper covers bidi/format controls too.
        assert_eq!(
            escape_stored_text("a\u{202e}b\u{2066}c\u{2028}d"),
            "a\\u{202e}b\\u{2066}c\\u{2028}d"
        );
    }
}
