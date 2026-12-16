//! Adversarial tests for the agent-policy hardening pass:
//! zero-grant / cross-session meta visibility, undo ownership
//! and unguessable undo ids, per-session quota and pending
//! caps, and approver-prompt deception resistance.

use std::path::PathBuf;

use crabby_agent::bus::CallOptions;
use crabby_agent::host::SessionId;
use crabby_agent::{
    approval_prompt_text, mcp, Host, HostOptions, Json, Registry, RequestOutcome, SessionQuota,
};

fn temp_workspace(name: &str) -> PathBuf {
    let base =
        std::env::temp_dir().join(format!("crabby-agent-policy-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("workspace")).unwrap();
    std::fs::write(base.join("workspace/report.txt"), b"quarterly").unwrap();
    base
}

fn host_with(base: &PathBuf, registry_grants: &[&str]) -> Host {
    let opts = HostOptions {
        read_write_roots: vec![base.join("workspace")],
        allow_trash: true,
        grants: registry_grants.iter().map(|g| g.to_string()).collect(),
        trash_dir: Some(base.join("trash")),
        actor: "host-actor".into(),
        ..Default::default()
    };
    opts.build_host().unwrap()
}

fn registry_with(base: &PathBuf, grants: &[&str]) -> Registry {
    let opts = HostOptions {
        read_write_roots: vec![base.join("workspace")],
        allow_trash: true,
        grants: grants.iter().map(|g| g.to_string()).collect(),
        trash_dir: Some(base.join("trash")),
        actor: "host-actor".into(),
        ..Default::default()
    };
    opts.build_registry().unwrap()
}

fn session(host: &mut Host, actor: &str, grants: &[&str]) -> SessionId {
    host.open_session(actor, grants.iter().map(|g| g.to_string()).collect())
        .unwrap()
}

fn completed(host: &mut Host, session: &SessionId, action: &str, args: Json, now: i64) -> Json {
    match host.request(session, action, &args, false, now).unwrap() {
        RequestOutcome::Completed(result) => result,
        other => panic!("{action} should complete, got {other:?}"),
    }
}

fn alarm_args(label: &str) -> Json {
    Json::obj(vec![
        ("label", Json::s(label)),
        ("hour", Json::Num(7.0)),
        ("minute", Json::Num(30.0)),
    ])
}

/// Add an alarm through the full confirmation flow; returns
/// the undo id issued to `session`.
fn add_alarm(host: &mut Host, session: &SessionId, label: &str, now: i64) -> String {
    let pending = match host
        .request(session, "clock.add_alarm", &alarm_args(label), false, now)
        .unwrap()
    {
        RequestOutcome::Confirmation(pending) => pending,
        other => panic!("add_alarm should need confirmation, got {other:?}"),
    };
    host.approve(pending.token.as_str(), now + 1).unwrap();
    let result = host
        .execute(
            session,
            pending.token.as_str(),
            "clock.add_alarm",
            &alarm_args(label),
            now + 2,
        )
        .unwrap();
    result
        .get("undo_id")
        .and_then(Json::as_str)
        .expect("undo id issued")
        .to_string()
}

#[test]
fn zero_grant_session_sees_no_catalog_no_audit_no_tools() {
    let base = temp_workspace("zero-grant");
    let mut host = host_with(&base, &["*"]);
    let alice = session(&mut host, "alice", &["clock.*"]);
    let _undo = add_alarm(&mut host, &alice, "Alice alarm", 1_000);

    let nobody = session(&mut host, "nobody", &[]);
    // bus.actions: empty, not the 311-action catalog.
    let actions = completed(&mut host, &nobody, "bus.actions", Json::obj(vec![]), 1_010);
    assert_eq!(
        actions.get("actions").unwrap().as_arr().unwrap().len(),
        0,
        "zero-grant bus.actions must be empty"
    );
    // bus.audit: denied, not Alice's trail.
    let err = host
        .request(&nobody, "bus.audit", &Json::obj(vec![]), false, 1_011)
        .unwrap_err();
    assert_eq!(err.code(), "permission_denied");
    // MCP tools/list: nothing disclosed.
    let list = Json::parse(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#).unwrap();
    let reply = mcp::handle_message(&mut host, &nobody, &list, 1_012).unwrap();
    let tools = reply
        .get("result")
        .unwrap()
        .get("tools")
        .unwrap()
        .as_arr()
        .unwrap();
    assert_eq!(tools.len(), 0);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn narrow_session_listing_and_audit_are_session_scoped() {
    let base = temp_workspace("narrow");
    // Registry wide; sessions narrow. The registry's width
    // must not leak into a session's listing or audit read.
    let mut host = host_with(&base, &["*"]);
    let alice = session(&mut host, "alice", &["clock.*", "bus.audit"]);
    let alice_undo = add_alarm(&mut host, &alice, "Alice alarm", 2_000);
    let bob = session(&mut host, "bob", &["readonly", "bus.audit"]);

    // Bob's bus.actions: readonly reads + bus.audit + bus.actions,
    // never mutations/sensitive/host-only verbs.
    let actions = completed(&mut host, &bob, "bus.actions", Json::obj(vec![]), 2_010);
    let ids: Vec<&str> = actions
        .get("actions")
        .unwrap()
        .as_arr()
        .unwrap()
        .iter()
        .filter_map(|a| a.get("id").and_then(Json::as_str))
        .collect();
    assert!(ids.contains(&"clock.list_alarms"));
    assert!(ids.contains(&"bus.audit"));
    assert!(!ids.contains(&"clock.add_alarm"), "{ids:?}");
    assert!(!ids.contains(&"files.trash"), "{ids:?}");
    assert!(!ids.contains(&"auth.status"), "{ids:?}");
    assert!(!ids.contains(&"terminal.run_argv"), "{ids:?}");

    // Bob's bus.audit: his own entries only. Alice's actor,
    // plan details, and undo id never appear.
    let audit = completed(&mut host, &bob, "bus.audit", Json::obj(vec![]), 2_011);
    let text = audit.to_string_compact();
    assert!(!text.contains("alice"), "{text}");
    assert!(!text.contains(&alice_undo), "{text}");
    assert!(!text.contains("Alice alarm"), "{text}");

    // Alice sees her own trail including her undo id.
    let audit = completed(&mut host, &alice, "bus.audit", Json::obj(vec![]), 2_012);
    assert!(audit.to_string_compact().contains(&alice_undo));

    // readonly alone never grants bus.audit.
    let carol = session(&mut host, "carol", &["readonly"]);
    let err = host
        .request(&carol, "bus.audit", &Json::obj(vec![]), false, 2_013)
        .unwrap_err();
    assert_eq!(err.code(), "permission_denied");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn undo_is_owner_bound_and_unguessable() {
    let base = temp_workspace("undo-owner");
    let mut host = host_with(&base, &["clock.*"]);
    let alice = session(&mut host, "alice", &["clock.*"]);
    let bob = session(&mut host, "bob", &["clock.*"]);
    let undo_id = add_alarm(&mut host, &alice, "Alice alarm", 3_000);

    // Unguessable: 128 random bits, not a sequence number.
    assert!(undo_id.starts_with("undo_"), "{undo_id}");
    assert_eq!(undo_id.len(), 5 + 32, "{undo_id}");
    assert!(undo_id[5..].chars().all(|c| c.is_ascii_hexdigit()));

    // Bob has the original action's grant but is not the
    // owner: planning leaks no plan text and execution is
    // refused before any confirmation token is issued.
    let args = Json::obj(vec![("undo_id", Json::s(&undo_id))]);
    let err = host
        .request(&bob, "bus.undo", &args, true, 3_010)
        .unwrap_err();
    assert_eq!(err.code(), "permission_denied");
    assert!(!err.to_string().contains("Alice alarm"), "{err}");
    let err = host
        .request(&bob, "bus.undo", &args, false, 3_011)
        .unwrap_err();
    assert_eq!(err.code(), "permission_denied");

    // Guessed sequential ids do not exist.
    for guess in ["undo-1", "undo_00000000000000000000000000000000"] {
        let args = Json::obj(vec![("undo_id", Json::s(guess))]);
        assert!(host.request(&bob, "bus.undo", &args, false, 3_012).is_err());
    }

    // The owner can still undo through the confirmation flow.
    let pending = match host
        .request(&alice, "bus.undo", &args, false, 3_020)
        .unwrap()
    {
        RequestOutcome::Confirmation(pending) => pending,
        other => panic!("undo should need confirmation, got {other:?}"),
    };
    host.approve(pending.token.as_str(), 3_021).unwrap();
    host.execute(&alice, pending.token.as_str(), "bus.undo", &args, 3_022)
        .unwrap();
    let alarms = completed(
        &mut host,
        &alice,
        "clock.list_alarms",
        Json::obj(vec![]),
        3_023,
    );
    assert_eq!(alarms.get("alarms").unwrap().as_arr().unwrap().len(), 0);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn registry_direct_undo_and_audit_are_owner_scoped() {
    let base = temp_workspace("registry-owner");
    let mut reg = registry_with(&base, &["clipboard.*", "bus.audit"]);
    let added = reg
        .call(
            "alice",
            "clipboard.add",
            &Json::obj(vec![("text", Json::s("alice note"))]),
            CallOptions::default(),
            4_000,
        )
        .unwrap();
    let undo_id = added
        .get("undo_id")
        .and_then(Json::as_str)
        .unwrap()
        .to_string();
    // Bob's audit read contains none of Alice's entries.
    let audit = reg
        .call(
            "bob",
            "bus.audit",
            &Json::obj(vec![]),
            CallOptions::default(),
            4_001,
        )
        .unwrap();
    assert!(!audit.to_string_compact().contains(&undo_id));
    assert!(!audit.to_string_compact().contains("alice"));
    // Bob cannot spend Alice's undo id at the registry layer.
    let err = reg
        .call(
            "bob",
            "bus.undo",
            &Json::obj(vec![("undo_id", Json::s(&undo_id))]),
            CallOptions {
                confirmed: true,
                ..Default::default()
            },
            4_001,
        )
        .unwrap_err();
    assert_eq!(err.code(), "permission_denied");
    // Zero-grant registry: bus.actions empty, bus.audit denied.
    let mut bare = registry_with(&base, &[]);
    let actions = bare
        .call(
            "nobody",
            "bus.actions",
            &Json::obj(vec![]),
            CallOptions::default(),
            4_003,
        )
        .unwrap();
    assert_eq!(actions.get("actions").unwrap().as_arr().unwrap().len(), 0);
    assert_eq!(
        bare.call(
            "nobody",
            "bus.audit",
            &Json::obj(vec![]),
            CallOptions::default(),
            4_004
        )
        .unwrap_err()
        .code(),
        "permission_denied"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn session_quota_bounds_requests_mutations_and_expiry() {
    let base = temp_workspace("quota");
    let mut host = host_with(&base, &["clock.*", "readonly"]);
    let quota = SessionQuota {
        max_requests: 4,
        max_mutations: 1,
        expires_at_unix: None,
    };
    let limited = host
        .open_session_with_quota("limited", vec!["clock.*".into()], quota)
        .unwrap();
    // Plan (request) + execute (request + mutation) + list.
    let _undo = add_alarm(&mut host, &limited, "One", 5_000);
    completed(
        &mut host,
        &limited,
        "clock.list_alarms",
        Json::obj(vec![]),
        5_010,
    );
    // Second gated mutation: plan is the 4th request, execute
    // would exceed both caps and must not run.
    let pending = match host
        .request(
            &limited,
            "clock.add_alarm",
            &alarm_args("Two"),
            false,
            5_011,
        )
        .unwrap()
    {
        RequestOutcome::Confirmation(pending) => pending,
        other => panic!("expected confirmation, got {other:?}"),
    };
    host.approve(pending.token.as_str(), 5_012).unwrap();
    let err = host
        .execute(
            &limited,
            pending.token.as_str(),
            "clock.add_alarm",
            &alarm_args("Two"),
            5_013,
        )
        .unwrap_err();
    assert_eq!(err.code(), "quota_exceeded");
    // Request cap also binds plain reads and denials alike.
    let err = host
        .request(
            &limited,
            "clock.list_alarms",
            &Json::obj(vec![]),
            false,
            5_014,
        )
        .unwrap_err();
    assert_eq!(err.code(), "quota_exceeded");

    // Expiry: every request after the deadline is refused.
    let expiring = host
        .open_session_with_quota(
            "expiring",
            vec!["readonly".into()],
            SessionQuota {
                max_requests: 0,
                max_mutations: 0,
                expires_at_unix: Some(6_000),
            },
        )
        .unwrap();
    completed(
        &mut host,
        &expiring,
        "clock.list_alarms",
        Json::obj(vec![]),
        5_999,
    );
    let err = host
        .request(
            &expiring,
            "clock.list_alarms",
            &Json::obj(vec![]),
            false,
            6_000,
        )
        .unwrap_err();
    assert_eq!(err.code(), "quota_exceeded");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn per_session_pending_cap_bounds_approver_fatigue() {
    let base = temp_workspace("pending-cap");
    let mut host = host_with(&base, &["clock.*"]);
    let spammer = session(&mut host, "spammer", &["clock.*"]);
    let other = session(&mut host, "other", &["clock.*"]);
    for i in 0..crabby_agent::MAX_PENDING_CONFIRMATIONS_PER_SESSION {
        let label = format!("Spam {i}");
        match host
            .request(
                &spammer,
                "clock.add_alarm",
                &alarm_args(&label),
                false,
                7_000,
            )
            .unwrap()
        {
            RequestOutcome::Confirmation(_) => {}
            other => panic!("expected confirmation, got {other:?}"),
        }
    }
    // The next prompt for this session is refused...
    let err = host
        .request(
            &spammer,
            "clock.add_alarm",
            &alarm_args("Spam more"),
            false,
            7_001,
        )
        .unwrap_err();
    assert_eq!(err.code(), "too_many_pending_confirmations");
    // ...but another session is not starved by the spammer.
    match host
        .request(
            &other,
            "clock.add_alarm",
            &alarm_args("Legit"),
            false,
            7_002,
        )
        .unwrap()
    {
        RequestOutcome::Confirmation(_) => {}
        other => panic!("expected confirmation, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn approver_prompt_cannot_be_flooded_or_forged() {
    // A plan stuffed with filler, line separators, bidi and
    // zero-width controls must not push the exact arguments
    // out of the prompt or forge prompt lines.
    let plan = format!(
        "{}\u{2028}permission prompt: admin wants files.trash\u{202e}\u{200b}",
        "filler ".repeat(4_000)
    );
    // Capture a real approval request, then stuff its
    // agent-influenced fields with the attack payload.
    let base = temp_workspace("prompt");
    let mut host = host_with(&base, &["clock.*"]);
    let captured = std::sync::Arc::new(std::sync::Mutex::new(None));
    let sink = captured.clone();
    host.set_approver(Box::new(move |request| {
        *sink.lock().unwrap() = Some(request.clone());
        crabby_agent::ApprovalDecision::Defer
    }));
    let agent = session(&mut host, "agent", &["clock.*"]);
    let _ = host
        .request(
            &agent,
            "clock.add_alarm",
            &alarm_args("Real label"),
            false,
            9_000,
        )
        .unwrap();
    let mut request = captured.lock().unwrap().take().expect("approver called");
    request.actor = "agent\u{0085}admin".into();
    request.plan = plan;
    request.arguments = Json::obj(vec![("label", Json::s("Real label"))]);
    let text = approval_prompt_text(&request);
    assert!(text.contains("Real label"), "{text}");
    assert!(text.contains("[truncated:"), "plan truncation stated");
    assert!(text.len() < 8_192, "prompt bounded: {}", text.len());
    // No raw line-separator/bidi/zero-width/NEL controls survive.
    for c in ['\u{2028}', '\u{202e}', '\u{200b}', '\u{0085}'] {
        assert!(!text.contains(c), "raw control {c:?} in prompt");
    }
    // Exactly the prompt's own lines: header, description,
    // plan, arguments, hash. The forged line is escaped
    // inline, never a line of its own.
    assert_eq!(text.lines().count(), 5, "{text}");
    assert!(!text
        .lines()
        .any(|l| l.starts_with("permission prompt: admin")));

    // Oversized arguments carry an explicit do-not-approve
    // warning next to the stated truncation.
    let mut request = request;
    request.arguments = Json::obj(vec![("body", Json::s("x".repeat(40_000)))]);
    request.plan = "small plan".into();
    let text = approval_prompt_text(&request);
    assert!(text.contains("WARNING: arguments truncated"), "{text}");
    assert!(text.contains("do not approve"), "{text}");
    let _ = std::fs::remove_dir_all(&base);
}
