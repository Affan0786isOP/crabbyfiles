//! Per-verb schema-vs-handler consistency audit.
//!
//! The declared `input_schema` is the contract an agent codes
//! against, so the bus must enforce it exactly: required
//! arguments are actually required (missing or `null` is
//! refused, never defaulted), present arguments match their
//! declared type, and arguments the schema does not declare
//! are refused instead of silently ignored (a typo'd
//! `include_hiden` must not run with the default). This suite
//! enumerates the whole registry and probes every available
//! verb; every probe is malformed on purpose, so a correct
//! bus refuses it at validation time and no handler ever
//! executes during the audit.

use std::collections::BTreeSet;
use std::path::PathBuf;

use crabby_agent::bus::{validate_against_schema, CallOptions};
use crabby_agent::{HostOptions, Json, Registry};

fn registry() -> Registry {
    let base =
        std::env::temp_dir().join(format!("crabby-agent-verb-schema-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("workspace/src")).unwrap();
    std::fs::create_dir_all(base.join("workspace/dest")).unwrap();
    let opts = HostOptions {
        read_write_roots: vec![base.join("workspace")],
        allow_trash: true,
        grants: vec!["*".to_string()],
        trust_client_confirmation: true,
        trash_dir: Some(base.join("trash")),
        actor: "schema-audit".into(),
        ..Default::default()
    };
    opts.build_registry().unwrap()
}

fn call(reg: &mut Registry, id: &str, args: Json) -> Result<Json, crabby_agent::bus::BusError> {
    reg.call(
        "schema-audit",
        id,
        &args,
        CallOptions {
            dry_run: false,
            confirmed: true,
        },
        1_797_372_330,
    )
}

fn props_of(schema: &Json) -> Vec<(String, Json)> {
    match schema.get("properties") {
        Some(Json::Obj(map)) => map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        _ => Vec::new(),
    }
}

fn required_of(schema: &Json) -> Vec<String> {
    match schema.get("required") {
        Some(Json::Arr(items)) => items
            .iter()
            .filter_map(|i| i.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// A value that cannot satisfy the declared type.
fn wrong_value(prop_schema: &Json) -> Json {
    if prop_schema.get("anyOf").is_some() {
        return Json::Bool(true);
    }
    match prop_schema.get("type").and_then(Json::as_str) {
        Some("string") => Json::Num(7.0),
        Some("boolean") => Json::s("yes"),
        Some("array") => Json::s("a,b"),
        Some("object") => Json::Arr(vec![]),
        // integer / number
        _ => Json::s("7"),
    }
}

#[test]
fn every_verb_schema_is_well_formed_and_enforced() {
    let mut reg = registry();
    let descriptors: Vec<_> = reg
        .descriptors()
        .into_iter()
        .map(|(desc, _, _)| desc)
        .collect();
    assert!(
        descriptors.len() > 600,
        "audit must cover the whole catalog, saw {}",
        descriptors.len()
    );
    let mut probed_verbs = 0usize;
    let mut probed_props = 0usize;
    for desc in &descriptors {
        let schema = &desc.input_schema;
        assert_eq!(
            schema.get("type").and_then(Json::as_str),
            Some("object"),
            "{}: schema must declare type object",
            desc.id
        );
        assert!(
            matches!(schema.get("properties"), Some(Json::Obj(_))),
            "{}: schema must declare properties",
            desc.id
        );
        assert!(
            matches!(schema.get("required"), Some(Json::Arr(_))),
            "{}: schema must declare required (possibly empty)",
            desc.id
        );
        let props = props_of(schema);
        let prop_names: BTreeSet<&str> = props.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            prop_names.len(),
            props.len(),
            "{}: duplicate property names",
            desc.id
        );
        for name in &prop_names {
            assert!(
                !crabby_agent::bus::RESERVED_ARGUMENT_KEYS.contains(name),
                "{}: property {name} collides with a reserved authority key",
                desc.id
            );
        }
        let required = required_of(schema);
        let required_set: BTreeSet<&str> = required.iter().map(String::as_str).collect();
        assert_eq!(
            required_set.len(),
            required.len(),
            "{}: duplicate required entries",
            desc.id
        );
        for name in &required {
            assert!(
                prop_names.contains(name.as_str()),
                "{}: required {name} is not a declared property",
                desc.id
            );
        }
        for (name, prop_schema) in &props {
            let ty = prop_schema.get("type").and_then(Json::as_str);
            assert!(
                matches!(
                    ty,
                    Some("string" | "integer" | "number" | "boolean" | "array" | "object")
                ) || prop_schema.get("anyOf").is_some(),
                "{}: property {name} has unknown type {ty:?}",
                desc.id
            );
        }
        if !desc.available {
            // Unavailable verbs refuse before argument
            // validation: never grantable, whatever the args.
            let err = call(&mut reg, &desc.id, Json::obj(vec![])).unwrap_err();
            assert_eq!(err.code(), "not_available", "{}", desc.id);
            continue;
        }
        probed_verbs += 1;
        // Undeclared arguments are refused, never ignored.
        let err = call(
            &mut reg,
            &desc.id,
            Json::obj(vec![("__schema_probe_unknown__", Json::Num(1.0))]),
        )
        .unwrap_err();
        assert_eq!(
            err.code(),
            "invalid_input",
            "{}: undeclared argument must be refused, got {err}",
            desc.id
        );
        // Required arguments are actually required: missing
        // or explicit null is refused, never defaulted.
        if !required.is_empty() {
            let err = validate_against_schema(desc, &Json::obj(vec![])).unwrap_err();
            assert_eq!(
                err.code(),
                "invalid_input",
                "{}: missing required {required:?} must be refused, got {err}",
                desc.id
            );
            for name in &required {
                let err =
                    validate_against_schema(desc, &Json::obj(vec![(name.as_str(), Json::Null)]))
                        .unwrap_err();
                assert_eq!(
                    err.code(),
                    "invalid_input",
                    "{}: required {name}=null must be refused, got {err}",
                    desc.id
                );
            }
        }
        // Present arguments must match the declared type,
        // required and optional alike.
        for (name, prop_schema) in &props {
            probed_props += 1;
            let err = validate_against_schema(
                desc,
                &Json::obj(vec![(name.as_str(), wrong_value(prop_schema))]),
            )
            .unwrap_err();
            assert_eq!(
                err.code(),
                "invalid_input",
                "{}: wrong-typed {name} must be refused, got {err}",
                desc.id
            );
            if prop_schema.get("type").and_then(Json::as_str) == Some("integer") {
                let err = validate_against_schema(
                    desc,
                    &Json::obj(vec![(name.as_str(), Json::Num(1.5))]),
                )
                .unwrap_err();
                assert_eq!(
                    err.code(),
                    "invalid_input",
                    "{}: fractional {name} must be refused, got {err}",
                    desc.id
                );
            }
        }
        // Planning applies the same contract: a confirmation
        // token must never bind to a malformed call.
        let err = reg
            .plan(
                "schema-audit",
                &desc.id,
                &Json::obj(vec![("__schema_probe_unknown__", Json::Num(1.0))]),
                1_797_372_330,
            )
            .unwrap_err();
        assert_eq!(
            err.code(),
            "invalid_input",
            "{}: plan must refuse undeclared arguments, got {err}",
            desc.id
        );
    }
    assert!(probed_verbs > 600, "probed {probed_verbs} verbs");
    assert!(probed_props > 1000, "probed {probed_props} properties");
}

#[test]
fn security_relevant_defaults_do_not_widen() {
    let mut reg = registry();
    // A firewall rule with no stated action must not plan an
    // allow rule; direction/protocol are explicit too, and an
    // out-of-range port is refused, not clamped to 65535.
    for args in [
        Json::obj(vec![("name", Json::s("x")), ("port", Json::Num(22.0))]),
        Json::obj(vec![
            ("name", Json::s("x")),
            ("port", Json::Num(22.0)),
            ("action", Json::s("block")),
        ]),
        Json::obj(vec![
            ("name", Json::s("x")),
            ("port", Json::Num(70000.0)),
            ("action", Json::s("block")),
            ("direction", Json::s("inbound")),
            ("protocol", Json::s("tcp")),
        ]),
        Json::obj(vec![
            ("name", Json::s("x")),
            ("port", Json::Num(0.0)),
            ("action", Json::s("block")),
            ("direction", Json::s("inbound")),
            ("protocol", Json::s("tcp")),
        ]),
    ] {
        let err = call(&mut reg, "firewall.create_rule", args).unwrap_err();
        assert_eq!(err.code(), "invalid_input", "{err}");
    }
    // Applying a settings import overwrites existing values:
    // the conflict policy must be stated, not defaulted to
    // prefer-incoming.
    // (Unavailable without live settings state, so assert the
    // declared contract: policy is required, and the validator
    // refuses a call that omits it.)
    let desc = reg
        .descriptors()
        .into_iter()
        .map(|(d, _, _)| d)
        .find(|d| d.id == "shell.apply_settings_import")
        .unwrap();
    assert!(
        required_of(&desc.input_schema).contains(&"policy".to_string()),
        "apply_settings_import must require policy"
    );
    let err =
        validate_against_schema(&desc, &Json::obj(vec![("text", Json::s("{}"))])).unwrap_err();
    assert_eq!(err.code(), "invalid_input", "{err}");
    // A history-forget plan with no scope must not silently
    // widen to "all".
    for id in [
        "shell.plan_start_history_forget",
        "search.plan_history_forget",
    ] {
        let err = call(&mut reg, id, Json::obj(vec![])).unwrap_err();
        assert_eq!(err.code(), "invalid_input", "{id}: {err}");
    }
    // pid arguments must not wrap: 2^32+1 is not pid 1.
    // Planning is where the host sees the exact pid, so the
    // plan must refuse it before any token can bind.
    let err = reg
        .plan(
            "schema-audit",
            "task_manager.kill_process",
            &Json::obj(vec![
                ("pid", Json::Num(4_294_967_297.0)),
                ("expected_name", Json::s("init")),
            ]),
            1_797_372_330,
        )
        .unwrap_err();
    assert_eq!(err.code(), "invalid_input", "{err}");
}

#[test]
fn handler_reads_are_declared_in_schema() {
    let mut reg = registry();
    // files.transfer_plan documents conflict block|skip|...;
    // the copy/move conflict parser (fail|skip|rename) must
    // not reject it, and conflict on a verb that does not
    // declare it must be refused rather than ignored.
    let root = std::env::temp_dir().join(format!(
        "crabby-agent-verb-schema-{}/workspace",
        std::process::id()
    ));
    let plan = call(
        &mut reg,
        "files.transfer_plan",
        Json::obj(vec![
            ("path", Json::s(root.join("src").to_string_lossy())),
            ("dest", Json::s(root.join("dest").to_string_lossy())),
            ("conflict", Json::s("block")),
        ]),
    );
    assert!(plan.is_ok(), "transfer_plan conflict=block: {plan:?}");
    let err = call(
        &mut reg,
        "files.list",
        Json::obj(vec![
            ("path", Json::s(root.to_string_lossy())),
            ("conflict", Json::s("rename")),
        ]),
    )
    .unwrap_err();
    assert_eq!(err.code(), "invalid_input", "{err}");
    // dismiss_notification does not take action_id;
    // activate_notification_action requires it.
    let err = call(
        &mut reg,
        "shell.dismiss_notification",
        Json::obj(vec![("id", Json::Num(1.0)), ("action_id", Json::s("open"))]),
    )
    .unwrap_err();
    assert_eq!(err.code(), "invalid_input", "{err}");
    // The shared calendar conflict-planner config and the
    // mail deferral policy overrides are real handler reads:
    // they must be declared, not refused as undeclared.
    let audit = call(
        &mut reg,
        "calendar.audit_conflicts",
        Json::obj(vec![
            ("start_unix", Json::Num(0.0)),
            ("end_unix", Json::Num(86_400.0)),
            ("max_alternatives", Json::Num(3.0)),
            ("buffer_minutes", Json::Num(5.0)),
        ]),
    );
    assert!(audit.is_ok(), "audit_conflicts config: {audit:?}");
    let deferral = call(
        &mut reg,
        "mail.plan_deferral",
        Json::obj(vec![
            ("kind", Json::s("snooze")),
            ("preset", Json::s("after_secs")),
            ("secs", Json::Num(3600.0)),
            ("min_lead_secs", Json::Num(60.0)),
            ("max_ahead_secs", Json::Num(604_800.0)),
        ]),
    );
    assert!(
        deferral.is_ok(),
        "plan_deferral policy overrides: {deferral:?}"
    );
    let _ = PathBuf::new();
}
