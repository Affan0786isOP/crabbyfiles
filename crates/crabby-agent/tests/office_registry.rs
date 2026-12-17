//! Office adapter on the agent bus: deny-by-default, read
//! summaries under `readonly`, confirmation-gated writes over
//! in-process models, and honest unknown-action errors.

use crabby_agent::bus::CallOptions;
use crabby_agent::{HostOptions, Json, Registry};

fn registry(grants: &[&str]) -> Registry {
    let opts = HostOptions {
        grants: grants.iter().map(|g| g.to_string()).collect(),
        actor: "test".into(),
        // Registry-level confirmed path, as in bus.rs/host.rs
        // helpers; host-token approval is covered by host.rs.
        trust_client_confirmation: true,
        ..Default::default()
    };
    opts.build_registry().unwrap()
}

fn args(pairs: Vec<(&str, Json)>) -> Json {
    Json::obj(pairs)
}

#[test]
fn office_verbs_registered_and_deny_by_default() {
    let mut reg = registry(&[]);
    let office: Vec<_> = reg
        .descriptors()
        .into_iter()
        .filter(|(d, _, _)| d.app == "office")
        .collect();
    assert_eq!(office.len(), 11);
    assert_eq!(
        office.iter().filter(|(d, _, _)| d.mutates).count(),
        5,
        "five write verbs, all confirmation-gated"
    );
    assert!(office
        .iter()
        .filter(|(d, _, _)| d.mutates)
        .all(|(d, _, _)| d.requires_confirmation));

    let err = reg
        .call(
            "test",
            "office.writer_summary",
            &args(vec![]),
            CallOptions::default(),
            100,
        )
        .unwrap_err();
    assert_eq!(err.code(), "permission_denied");
}

#[test]
fn office_reads_under_readonly_writes_need_grant_and_confirmation() {
    let mut reg = registry(&["readonly"]);
    let out = reg
        .call(
            "test",
            "office.writer_summary",
            &args(vec![]),
            CallOptions::default(),
            100,
        )
        .unwrap();
    // Registry::call returns the outcome result Json directly
    // (the {"result": ...} wrapper exists only at MCP/host layer).
    let summary = out
        .get("summary")
        .and_then(Json::as_str)
        .unwrap_or_default();
    assert!(summary.contains("words"), "{summary}");

    // Readonly cannot write even when confirmed.
    let err = reg
        .call(
            "test",
            "office.sheets_set_cell",
            &args(vec![
                ("sheet", Json::Num(0.0)),
                ("addr", Json::s("A1")),
                ("input", Json::s("42")),
            ]),
            CallOptions {
                dry_run: false,
                confirmed: true,
            },
            100,
        )
        .unwrap_err();
    assert_eq!(err.code(), "permission_denied");

    // Explicit grant without confirmation is still refused.
    let mut reg = registry(&["office.sheets_set_cell", "office.sheets_get_cell"]);
    let err = reg
        .call(
            "test",
            "office.sheets_set_cell",
            &args(vec![
                ("sheet", Json::Num(0.0)),
                ("addr", Json::s("A1")),
                ("input", Json::s("42")),
            ]),
            CallOptions::default(),
            100,
        )
        .unwrap_err();
    assert_eq!(err.code(), "needs_confirmation", "grant passed: {err:?}");

    // Grant + confirmation writes, and the read sees it.
    reg.call(
        "test",
        "office.sheets_set_cell",
        &args(vec![
            ("sheet", Json::Num(0.0)),
            ("addr", Json::s("A1")),
            ("input", Json::s("42")),
        ]),
        CallOptions {
            dry_run: false,
            confirmed: true,
        },
        100,
    )
    .unwrap();
    let out = reg
        .call(
            "test",
            "office.sheets_get_cell",
            &args(vec![("sheet", Json::Num(0.0)), ("addr", Json::s("A1"))]),
            CallOptions::default(),
            100,
        )
        .unwrap();
    // Registry::call returns the outcome result Json directly
    // (the {"result": ...} wrapper exists only at MCP/host layer).
    let summary = out
        .get("summary")
        .and_then(Json::as_str)
        .unwrap_or_default();
    assert!(summary.contains("42"), "{summary}");
}
