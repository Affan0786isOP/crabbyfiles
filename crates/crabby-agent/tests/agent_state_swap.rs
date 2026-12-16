//! Adversarial state-swap tests: approval must bind the exact
//! state the human saw, not just the argument object.
//!
//! `backup.execute_restore` takes no arguments — the pending
//! plan lives in facade state. Before the host re-planned at
//! execute time, an agent could get approval for restoring to
//! target A, swap the pending plan to target B (or to an
//! Overwrite policy) with an ungated `plan_restore`, and spend
//! the token on B. These tests pin the fix, the verb
//! separation for Overwrite, and the sensitive-metadata
//! classification that keeps laundering reads out of `readonly`.

use std::path::PathBuf;

use crabby_agent::apps_p1::BackupApp;
use crabby_agent::{Host, Json, Registry, RequestOutcome};

const NOW: i64 = 1_797_379_200; // 2026-12-16T00:00Z

fn setup(name: &str) -> (PathBuf, crabby_backup::BackupJob, String) {
    let base =
        std::env::temp_dir().join(format!("crabby-agent-swap-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let src = base.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("doc.txt"), b"important").unwrap();
    let job = crabby_backup::BackupJob::new("docs", vec![src], base.join("dest"));
    let report = crabby_backup::run_backup(&job, NOW as u64).unwrap();
    (base, job, report.snapshot_id)
}

fn host_with_backup(job: crabby_backup::BackupJob) -> (Host, crabby_agent::SessionId) {
    let mut registry = Registry::new();
    registry.register(Box::new(BackupApp::new(vec![job], true, false)));
    registry.grant("backup.*");
    let mut host = Host::new(registry);
    let session = host
        .open_session("agent", vec!["backup.*".to_string()])
        .unwrap();
    (host, session)
}

fn plan_restore(
    host: &mut Host,
    session: &crabby_agent::SessionId,
    snapshot: &str,
    target: &PathBuf,
    policy: &str,
    now: i64,
) {
    let args = Json::obj(vec![
        ("job_id", Json::s("docs")),
        ("snapshot_id", Json::s(snapshot)),
        ("target_root", Json::s(target.display().to_string())),
        ("policy", Json::s(policy)),
    ]);
    match host
        .request(session, "backup.plan_restore", &args, false, now)
        .unwrap()
    {
        RequestOutcome::Completed(_) => {}
        other => panic!("plan_restore should complete, got {other:?}"),
    }
}

fn request_execute(
    host: &mut Host,
    session: &crabby_agent::SessionId,
    verb: &str,
    now: i64,
) -> crabby_agent::PendingPlan {
    match host
        .request(session, verb, &Json::obj(vec![]), false, now)
        .unwrap()
    {
        RequestOutcome::Confirmation(pending) => pending,
        other => panic!("{verb} should need confirmation, got {other:?}"),
    }
}

#[test]
fn pending_plan_swap_after_approval_is_plan_mismatch() {
    let (base, job, snapshot) = setup("swap");
    let target_a = base.join("target-a");
    let target_b = base.join("target-b");
    std::fs::create_dir_all(&target_a).unwrap();
    std::fs::create_dir_all(&target_b).unwrap();
    let (mut host, session) = host_with_backup(job);

    plan_restore(
        &mut host,
        &session,
        &snapshot,
        &target_a,
        "skip_existing",
        NOW,
    );
    let pending = request_execute(&mut host, &session, "backup.execute_restore", NOW + 1);
    // The approver sees the exact pending plan, not `{}`.
    assert!(pending.plan.contains("target-a"), "{}", pending.plan);
    assert!(pending.plan.contains(&snapshot), "{}", pending.plan);
    host.approve(pending.token.as_str(), NOW + 2).unwrap();

    // Swap the pending plan after approval.
    plan_restore(
        &mut host,
        &session,
        &snapshot,
        &target_b,
        "skip_existing",
        NOW + 3,
    );
    let err = host
        .execute(
            &session,
            pending.token.as_str(),
            "backup.execute_restore",
            &Json::obj(vec![]),
            NOW + 4,
        )
        .unwrap_err();
    assert_eq!(err.code(), "confirmation_plan_mismatch");
    assert!(!target_b.join("0-src/doc.txt").exists());
    assert!(!target_a.join("0-src/doc.txt").exists());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn overwrite_plan_requires_overwrite_verb() {
    let (base, job, snapshot) = setup("verb");
    let target = base.join("target");
    std::fs::create_dir_all(target.join("0-src")).unwrap();
    std::fs::write(target.join("0-src/doc.txt"), b"existing").unwrap();
    let (mut host, session) = host_with_backup(job);

    plan_restore(&mut host, &session, &snapshot, &target, "overwrite", NOW);
    // Plain verb: approval may be issued, but execution refuses
    // the Overwrite plan even though the host enabled overwrite.
    let pending = request_execute(&mut host, &session, "backup.execute_restore", NOW + 1);
    assert!(pending.plan.contains("Overwrite"), "{}", pending.plan);
    host.approve(pending.token.as_str(), NOW + 2).unwrap();
    let err = host
        .execute(
            &session,
            pending.token.as_str(),
            "backup.execute_restore",
            &Json::obj(vec![]),
            NOW + 3,
        )
        .unwrap_err();
    assert_eq!(err.code(), "permission_denied");
    assert_eq!(
        std::fs::read(target.join("0-src/doc.txt")).unwrap(),
        b"existing"
    );

    // The overwrite verb with its own approval executes.
    let pending = request_execute(
        &mut host,
        &session,
        "backup.execute_restore_overwrite",
        NOW + 4,
    );
    host.approve(pending.token.as_str(), NOW + 5).unwrap();
    host.execute(
        &session,
        pending.token.as_str(),
        "backup.execute_restore_overwrite",
        &Json::obj(vec![]),
        NOW + 6,
    )
    .unwrap();
    assert_eq!(
        std::fs::read(target.join("0-src/doc.txt")).unwrap(),
        b"important"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn readonly_cannot_launder_sensitive_metadata() {
    // Representative laundering verbs across adapters must be
    // sensitive (excluded from readonly) while staying
    // available to explicit grants.
    let host = crabby_agent::HostOptions::default().build_host().unwrap();
    let registry = host.registry();
    let sensitive_expected = [
        "browser.list_tabs",
        "browser.list_bookmarks",
        "browser.list_downloads",
        "clipboard.list",
        "clipboard.get",
        "mail.list_messages",
        "calendar.occurrences_between",
        "notes.list_notes",
        "archive.list",
        "archive.test_integrity",
        "backup.list_jobs",
        "backup.history",
        "backup.verify",
        "backup.plan_restore",
        "pdf.info",
        "settings.list",
        "shell.list_notifications",
        "notifications.list",
        "notifications.search",
        "wm.list_windows",
    ];
    let descriptors: std::collections::HashMap<String, bool> = registry
        .descriptors()
        .into_iter()
        .map(|(d, _, _)| (d.id.clone(), d.sensitive))
        .collect();
    for id in sensitive_expected {
        assert_eq!(
            descriptors.get(id),
            Some(&true),
            "{id} must be sensitive (not readonly)"
        );
    }
    // plan_restore also mutates facade state: not readonly on
    // that axis either.
    let plan_restore = registry
        .descriptors()
        .into_iter()
        .find(|(d, _, _)| d.id == "backup.plan_restore")
        .map(|(d, _, _)| d)
        .unwrap();
    assert!(plan_restore.mutates);
}
