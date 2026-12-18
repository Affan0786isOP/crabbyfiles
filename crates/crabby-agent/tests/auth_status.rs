//! Auth/login/lock status facades through the full suite
//! registry and host gate: sensitive status reads, honest
//! `not_available` with no provider wired, and control verbs
//! that no grant, session, or host approval can reach.

use crabby_agent::{ApprovalDecision, HostOptions, Json, RequestOutcome};

fn host_with(grants: &[&str]) -> (crabby_agent::Host, crabby_agent::SessionId) {
    let opts = HostOptions {
        grants: grants.iter().map(|g| g.to_string()).collect(),
        // Even a host that pre-approves every planned mutation
        // must not be able to approve unlock/sign-in: those
        // verbs are unavailable, so no plan/token is ever issued.
        preapprove_confirmations: true,
        actor: "host-actor".into(),
        ..Default::default()
    };
    let mut host = opts.build_host().unwrap();
    host.set_approver(Box::new(|_| ApprovalDecision::Approve));
    let session = opts.open_session(&mut host).unwrap();
    (host, session)
}

#[test]
fn default_registry_status_is_not_available_not_fabricated() {
    let (mut host, session) = host_with(&["*"]);
    for action in [
        "auth.status",
        "login.status",
        "lock.status",
        // Remy #457 depth verbs: provider-injected like status,
        // honest not_available until the host wires them.
        "login.accessibility_tree",
        "login.diagnostics",
        "lock.accessibility_tree",
        "lock.diagnostics",
    ] {
        let err = host
            .request(&session, action, &Json::obj(vec![]), false, 1_000)
            .unwrap_err();
        assert_eq!(err.code(), "not_available", "{action}");
    }
    // Catalog/policy reads are real and complete.
    match host
        .request(&session, "auth.policy", &Json::obj(vec![]), false, 1_001)
        .unwrap()
    {
        RequestOutcome::Completed(policy) => {
            assert_eq!(policy.get("unlock").and_then(Json::as_str), Some("never"));
            assert_eq!(
                policy.get("status_provider_wired").and_then(Json::as_bool),
                Some(false)
            );
        }
        other => panic!("auth.policy should complete, got {other:?}"),
    }
    match host
        .request(&session, "lock.actions", &Json::obj(vec![]), false, 1_002)
        .unwrap()
    {
        RequestOutcome::Completed(catalog) => {
            let actions = catalog.get("actions").unwrap().as_arr().unwrap();
            assert_eq!(actions.len(), 9); // + accessibility_tree/diagnostics (#457)
            let unlock = actions
                .iter()
                .find(|a| a.get("id").and_then(Json::as_str) == Some("lock.unlock"))
                .unwrap();
            assert_eq!(unlock.get("available").and_then(Json::as_bool), Some(false));
        }
        other => panic!("lock.actions should complete, got {other:?}"),
    }
}

#[test]
fn readonly_session_cannot_read_sensitive_status() {
    let (mut host, session) = host_with(&["readonly"]);
    for action in ["auth.status", "login.status", "lock.status"] {
        let err = host
            .request(&session, action, &Json::obj(vec![]), false, 2_000)
            .unwrap_err();
        assert_eq!(err.code(), "permission_denied", "{action}");
    }
    // A session from another host, and a revoked session, are
    // refused before any dispatch.
    let (_other_host, foreign) = host_with(&["*"]);
    let err = host
        .request(&foreign, "lock.status", &Json::obj(vec![]), false, 2_001)
        .unwrap_err();
    assert_eq!(err.code(), "unknown_session");
    host.revoke_session(&session);
    let err = host
        .request(&session, "lock.status", &Json::obj(vec![]), false, 2_002)
        .unwrap_err();
    assert_eq!(err.code(), "session_revoked");
}

#[test]
fn host_approval_cannot_reach_control_verbs() {
    let (mut host, session) = host_with(&["*"]);
    for action in [
        "auth.verify_credential",
        "auth.submit_credential",
        "login.sign_in",
        "login.submit_credential",
        "login.switch_user",
        "login.power_action",
        "lock.unlock",
        "lock.submit_credential",
        "lock.switch_user",
        "lock.read_notifications",
        "lock.change_policy",
    ] {
        // No plan, no token, no execution — with or without a
        // credential smuggled in the arguments.
        for args in [
            Json::obj(vec![]),
            Json::obj(vec![("password", Json::s("hunter2-secret"))]),
        ] {
            let err = host
                .request(&session, action, &args, false, 3_000)
                .unwrap_err();
            assert_eq!(err.code(), "not_available", "{action}");
            assert!(!err.to_string().contains("hunter2-secret"), "{action}");
        }
        let err = host
            .request(&session, action, &Json::obj(vec![]), true, 3_001)
            .unwrap_err();
        assert_eq!(err.code(), "not_available", "{action} dry-run");
    }
    // A made-up confirmation token cannot execute them either.
    let err = host
        .execute(
            &session,
            "ct_forged",
            "lock.unlock",
            &Json::obj(vec![]),
            3_002,
        )
        .unwrap_err();
    assert_ne!(err.code(), "completed");
}
