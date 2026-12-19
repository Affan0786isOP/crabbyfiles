//! CLI client/demo for the Crabby semantic bus.
//!
//! ```text
//! crabby-agent demo
//! crabby-agent actions [--root-ro DIR] [--readonly] ...
//! crabby-agent call <action> '<json-args>' [host options] [--dry-run] [--confirmed]
//! crabby-agent serve-ipc --dir DIR [host options] [--prompt]
//! crabby-agent ipc --dir DIR call <action> '<json-args>' [--dry-run]
//! crabby-agent ipc --dir DIR call <action> '<json-args>' --confirmation-token TOKEN
//! crabby-agent simulate <action> ['<json-args>'] [host options]
//!              [--session-grant PATTERN]... [--approver pending|approve|deny]
//!              [--token none|pending|approved|denied|expired|consumed|
//!                       wrong-session|plan-mismatch|unknown]
//! crabby-agent facade-audit [host options]
//! crabby-agent audit-export --audit-file FILE [--format json|csv]
//!              [--out FILE] [--query TEXT] [--actor NAME] [--app APP]
//!              [--outcome completed|denied|dry_run|failed|approved]
//!              [--since UNIX] [--until UNIX] [--no-redact]
//! ```
//! `simulate` is a pure policy prediction (allow/deny/confirm
//! with reasons): no execution, no audit entry, no token.
//! `audit-export` verifies the persistent log's hash chain
//! before exporting, and redacts secrets/home paths unless
//! `--no-redact` is given explicitly.
//! `demo` runs a self-contained tour (grants, denial, dry-run,
//! confirmed mutation, undo, audit) in a temp workspace.
//! `call` is in-process host code (the operator), so its
//! `--confirmed` is the operator's own assertion. `serve-ipc`
//! binds the authenticated local IPC endpoint (Unix socket /
//! Windows named pipe) behind the host gate;
//! with `--prompt`, confirmation-gated mutations ask on the
//! server terminal at plan time, and the client then executes
//! the approved plan once by presenting its confirmation
//! token — the client cannot self-approve.

use crabby_agent::audit_export;
use crabby_agent::bus::AuditOutcome;
use crabby_agent::bus::CallOptions;
use crabby_agent::{
    approval_prompt_text, export_audit_file, now_unix, usage, ApprovalDecision, ApproverAssumption,
    AuditFilter, ExportFormat, ExportOptions, HostOptions, Json, Registry, SimulationContext,
    TokenAssumption, APPROVAL_ARGUMENTS_DISPLAY_LIMIT,
};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = run(&args);
    std::process::exit(code);
}

fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("demo") => demo(),
        Some("actions") => with_registry(&args[1..], |registry, _| {
            for (desc, allowed, reason) in registry.descriptors() {
                println!(
                    "{:<28} {:<6} {:<8} {} ({reason})",
                    desc.id,
                    if desc.mutates { "mutate" } else { "read" },
                    if allowed { "granted" } else { "denied" },
                    desc.description
                );
            }
            0
        }),
        Some("call") => {
            let Some(action) = args.get(1) else {
                eprintln!("usage: crabby-agent call <action> '<json-args>' [host options]");
                return 2;
            };
            let json_args = args.get(2).map(String::as_str).unwrap_or("{}");
            let rest: Vec<String> = args[3.min(args.len())..]
                .iter()
                .filter(|a| *a != "--dry-run" && *a != "--confirmed")
                .cloned()
                .collect();
            let opts = CallOptions {
                dry_run: args.iter().any(|a| a == "--dry-run"),
                confirmed: args.iter().any(|a| a == "--confirmed"),
            };
            let parsed = match Json::parse(json_args) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("bad json args: {e}");
                    return 2;
                }
            };
            with_registry(&rest, |registry, actor| {
                print_result(registry.call(actor, action, &parsed, opts, now_unix()))
            })
        }
        Some("simulate") => simulate_cmd(&args[1..]),
        Some("facade-audit") => with_registry(&args[1..], |registry, _| {
            println!(
                "{}",
                audit_export::pretty_json(&registry.facade_audit().to_json())
            );
            0
        }),
        Some("audit-export") => audit_export_cmd(&args[1..]),
        Some("serve-ipc") => serve_ipc(&args[1..]),
        Some("ipc") => ipc_client(&args[1..]),
        _ => {
            eprintln!(
                "crabby-agent — Crabby semantic bus CLI\n\
                 commands: demo | actions | call | simulate | facade-audit | audit-export | serve-ipc | ipc\n{}",
                usage()
            );
            2
        }
    }
}

fn print_result(result: Result<Json, crabby_agent::BusError>) -> i32 {
    match result {
        Ok(v) => {
            println!("{}", v.to_string_compact());
            0
        }
        Err(e) => {
            println!(
                "{}",
                Json::obj(vec![("ok", Json::Bool(false)), ("error", e.to_json())])
                    .to_string_compact()
            );
            1
        }
    }
}

fn with_registry(args: &[String], f: impl FnOnce(&mut Registry, &str) -> i32) -> i32 {
    let opts = match HostOptions::parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    match opts.build_registry() {
        Ok(mut registry) => f(&mut registry, &opts.actor.clone()),
        Err(e) => {
            eprintln!("{e}");
            2
        }
    }
}

fn take_flag(args: &mut Vec<String>, flag: &str) -> Option<String> {
    let pos = args.iter().position(|a| a == flag)?;
    args.remove(pos);
    if pos < args.len() {
        Some(args.remove(pos))
    } else {
        None
    }
}

#[cfg(any(unix, windows))]
fn serve_ipc(args: &[String]) -> i32 {
    use crabby_agent::ipc::IpcServer;
    let mut args: Vec<String> = args.to_vec();
    let Some(dir) = take_flag(&mut args, "--dir") else {
        eprintln!("usage: crabby-agent serve-ipc --dir DIR [host options] [--prompt]");
        return 2;
    };
    let prompt = args.iter().any(|a| a == "--prompt");
    args.retain(|a| a != "--prompt");
    let opts = match HostOptions::parse(&args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    if opts.trust_client_confirmation {
        eprintln!(
            "crabby-agent serve-ipc: --trust-client-confirmation is deprecated and \
             ignored; confirmation is host-approved via single-use tokens"
        );
    }
    let mut host = match opts.build_host() {
        Ok(h) => h,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    if prompt {
        // Host approver: asked at plan time on the server
        // terminal. Approval binds to the exact plan/token;
        // the client still has to present the token to execute.
        host.set_approver(Box::new(|request| {
            // Show the exact arguments, not just the plan:
            // many plans are generic while the arguments carry
            // the value/path/argv being approved. Oversized
            // arguments cannot be shown in full, so they are
            // denied rather than approved from a truncated view.
            eprint!("{}", approval_prompt_text(request));
            if request.arguments.to_string_compact().len() > APPROVAL_ARGUMENTS_DISPLAY_LIMIT {
                eprintln!("arguments too large to display in full; denying");
                return ApprovalDecision::Deny;
            }
            eprint!("approve? [y/N] ");
            // Bounded answer read: store only the first bytes,
            // drain the rest of the line so a long paste cannot
            // park unbounded input in memory or smuggle the
            // next prompt's answer in its remainder.
            let mut line = String::new();
            {
                use std::io::Read as _;
                let stdin = std::io::stdin();
                let mut lock = stdin.lock();
                let mut byte = [0u8; 1];
                loop {
                    match lock.read(&mut byte) {
                        Ok(0) | Err(_) => break,
                        Ok(_) if byte[0] == b'\n' => break,
                        Ok(_) => {
                            if line.len() < 16 {
                                line.push(byte[0] as char);
                            }
                        }
                    }
                }
            }
            if matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                ApprovalDecision::Approve
            } else {
                ApprovalDecision::Deny
            }
        }));
    }
    let session = match opts.open_session(&mut host) {
        Ok(session) => session,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let server = match IpcServer::bind(std::path::Path::new(&dir)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("bind {}: {e}", dir);
            return 1;
        }
    };
    eprintln!(
        "crabby-agent ipc: listening on {} (token file {}, grants={:?})",
        server.socket_path().display(),
        server.token_path().display(),
        opts.grants
    );
    match server.serve(&mut host, &session, None, &now_unix) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("serve: {e}");
            1
        }
    }
}

#[cfg(not(any(unix, windows)))]
fn serve_ipc(_args: &[String]) -> i32 {
    eprintln!("{}", crabby_agent::ipc::unsupported());
    1
}

#[cfg(any(unix, windows))]
fn ipc_client(args: &[String]) -> i32 {
    use crabby_agent::ipc::{client_call, endpoint_path, read_token, request_json};
    let mut args: Vec<String> = args.to_vec();
    let Some(dir) = take_flag(&mut args, "--dir") else {
        eprintln!("usage: crabby-agent ipc --dir DIR call <action> '<json-args>' [--dry-run] [--confirmation-token TOKEN]");
        return 2;
    };
    if args.first().map(String::as_str) != Some("call") || args.len() < 2 {
        eprintln!("usage: crabby-agent ipc --dir DIR call <action> '<json-args>'");
        return 2;
    }
    let action = args[1].clone();
    let json_args = args.get(2).map(String::as_str).unwrap_or("{}");
    let parsed = match Json::parse(json_args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("bad json args: {e}");
            return 2;
        }
    };
    if args.iter().any(|a| a == "--confirmed") {
        eprintln!(
            "crabby-agent ipc: --confirmed is ignored; the server host approves \
             plans and issues single-use confirmation tokens"
        );
    }
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let confirmation_token = take_flag(&mut args, "--confirmation-token");
    let dir_path = std::path::Path::new(&dir);
    let token = match read_token(dir_path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("read token: {e}");
            return 1;
        }
    };
    let request = request_json(
        &token,
        &action,
        parsed,
        dry_run,
        confirmation_token.as_deref(),
    );
    match client_call(&endpoint_path(dir_path), &request) {
        Ok(reply) => {
            println!("{}", reply.to_string_compact());
            if reply.get("ok").and_then(Json::as_bool) == Some(true) {
                0
            } else {
                1
            }
        }
        Err(e) => {
            eprintln!("ipc: {e}");
            1
        }
    }
}

#[cfg(not(any(unix, windows)))]
fn ipc_client(_args: &[String]) -> i32 {
    eprintln!("{}", crabby_agent::ipc::unsupported());
    1
}

fn take_all_flags(args: &mut Vec<String>, flag: &str) -> Vec<String> {
    let mut out = Vec::new();
    while let Some(value) = take_flag(args, flag) {
        out.push(value);
    }
    out
}

/// Pure policy simulation: builds the registry (descriptor
/// snapshot only), predicts allow/deny/confirm, prints JSON.
/// Nothing executes, nothing is audited, no token is issued.
fn simulate_cmd(args: &[String]) -> i32 {
    let Some(action) = args.first() else {
        eprintln!("usage: crabby-agent simulate <action> ['<json-args>'] [host options] [--session-grant PATTERN]...");
        return 2;
    };
    let action = action.clone();
    let mut rest: Vec<String> = args[1..].to_vec();
    // Optional JSON args as the first non-flag argument.
    let mut json_args = Json::obj(vec![]);
    if let Some(first) = rest.first() {
        if first.starts_with('{') {
            match Json::parse(first) {
                Ok(v) => json_args = v,
                Err(e) => {
                    eprintln!("bad json args: {e}");
                    return 2;
                }
            }
            rest.remove(0);
        }
    }
    let session_grants = take_all_flags(&mut rest, "--session-grant");
    let approver = take_flag(&mut rest, "--approver");
    let token = take_flag(&mut rest, "--token");
    let undo_original = take_flag(&mut rest, "--undo-original");
    let client_confirmed = rest.iter().any(|a| a == "--client-confirmed");
    rest.retain(|a| a != "--client-confirmed");
    let approver = match approver.as_deref().map(ApproverAssumption::parse) {
        None => ApproverAssumption::Pending,
        Some(Some(a)) => a,
        Some(None) => {
            eprintln!("--approver must be pending|approve|deny");
            return 2;
        }
    };
    let token = match token.as_deref().map(TokenAssumption::parse) {
        None => TokenAssumption::None,
        Some(Some(t)) => t,
        Some(None) => {
            eprintln!("--token must be none|pending|approved|denied|expired|consumed|wrong-session|plan-mismatch|unknown");
            return 2;
        }
    };
    with_registry(&rest, |registry, _| {
        // Default session grants mirror the host launch grants
        // (the MCP/IPC shape); --session-grant overrides.
        let session_grants = if session_grants.is_empty() {
            registry.grants().to_vec()
        } else {
            session_grants.clone()
        };
        let ctx = SimulationContext {
            session_grants: Some(session_grants),
            approver,
            token,
            client_confirmed,
            undo_original: undo_original.clone(),
            ..Default::default()
        };
        let sim = registry.simulate(&action, &json_args, &ctx);
        println!("{}", audit_export::pretty_json(&sim.to_json()));
        match sim.decision {
            crabby_agent::PolicyDecision::Deny => 1,
            _ => 0,
        }
    })
}

/// Export a persistent audit log after verifying its hash
/// chain. Redaction is on unless `--no-redact`.
fn audit_export_cmd(args: &[String]) -> i32 {
    let mut args: Vec<String> = args.to_vec();
    let Some(audit_file) = take_flag(&mut args, "--audit-file") else {
        eprintln!("usage: crabby-agent audit-export --audit-file FILE [--format json|csv] [--out FILE] [--query TEXT] [--actor NAME] [--app APP] [--outcome LABEL] [--since UNIX] [--until UNIX] [--no-redact]");
        return 2;
    };
    let format = match take_flag(&mut args, "--format")
        .as_deref()
        .map(ExportFormat::parse)
    {
        None => ExportFormat::Json,
        Some(Some(f)) => f,
        Some(None) => {
            eprintln!("--format must be json|csv");
            return 2;
        }
    };
    let out_path = take_flag(&mut args, "--out");
    let mut filter = AuditFilter {
        query: take_flag(&mut args, "--query").unwrap_or_default(),
        actor: take_flag(&mut args, "--actor"),
        app: take_flag(&mut args, "--app"),
        action: take_flag(&mut args, "--action"),
        ..Default::default()
    };
    if let Some(label) = take_flag(&mut args, "--outcome") {
        filter.outcomes = vec![match label.as_str() {
            "completed" => AuditOutcome::Completed,
            "denied" => AuditOutcome::Denied,
            "dry_run" => AuditOutcome::DryRun,
            "failed" => AuditOutcome::Failed,
            "approved" => AuditOutcome::Approved,
            _ => {
                eprintln!("--outcome must be completed|denied|dry_run|failed|approved");
                return 2;
            }
        }];
    }
    for (flag, slot) in [
        ("--since", &mut filter.since_unix),
        ("--until", &mut filter.until_unix),
    ] {
        if let Some(value) = take_flag(&mut args, flag) {
            match value.parse::<i64>() {
                Ok(v) => *slot = Some(v),
                Err(_) => {
                    eprintln!("{flag} requires a unix timestamp");
                    return 2;
                }
            }
        }
    }
    let no_redact = args.iter().any(|a| a == "--no-redact");
    args.retain(|a| a != "--no-redact");
    if !args.is_empty() {
        eprintln!("unknown audit-export options: {}", args.join(" "));
        return 2;
    }
    if no_redact {
        eprintln!(
            "crabby-agent audit-export: WARNING --no-redact: secrets and home \
             paths in audit detail will be exported verbatim"
        );
    }
    let options = ExportOptions {
        redact_secrets: !no_redact,
        redact_home_paths: !no_redact,
        ..Default::default()
    };
    match export_audit_file(
        std::path::Path::new(&audit_file),
        &filter,
        format,
        &options,
        now_unix(),
    ) {
        Ok(text) => match out_path {
            Some(path) => match std::fs::write(&path, &text) {
                Ok(()) => {
                    eprintln!(
                        "wrote {} ({} bytes, redacted={})",
                        path,
                        text.len(),
                        !no_redact
                    );
                    0
                }
                Err(e) => {
                    eprintln!("write {path}: {e}");
                    1
                }
            },
            None => {
                print!("{text}");
                0
            }
        },
        Err(e) => {
            eprintln!("audit-export: {e}");
            1
        }
    }
}

/// Self-contained tour in a temp workspace.
fn demo() -> i32 {
    let base = std::env::temp_dir().join(format!("crabby-agent-demo-{}", std::process::id()));
    let root = base.join("workspace");
    let _ = std::fs::remove_dir_all(&base);
    if let Err(e) = std::fs::create_dir_all(root.join("docs"))
        .and_then(|()| std::fs::write(root.join("docs/report.txt"), b"quarterly numbers"))
        .and_then(|()| std::fs::write(base.join("outside-secret.txt"), b"not for agents"))
    {
        eprintln!("demo setup: {e}");
        return 1;
    }
    let opts = HostOptions {
        read_write_roots: vec![root.clone()],
        allow_trash: true,
        grants: vec!["readonly".into(), "files.copy".into(), "clock.*".into()],
        trust_client_confirmation: true,
        trash_dir: Some(base.join("agent-trash")),
        actor: "demo-agent".into(),
        ..Default::default()
    };
    let mut registry = match opts.build_registry() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("demo: {e}");
            return 1;
        }
    };
    let now = now_unix();
    let show = |label: &str, result: Result<Json, crabby_agent::BusError>| match result {
        Ok(v) => println!("{label}: {}", v.to_string_compact()),
        Err(e) => println!("{label}: DENIED/ERROR {}", e.to_json().to_string_compact()),
    };
    let report = root.join("docs/report.txt").to_string_lossy().into_owned();
    let copy = root
        .join("docs/report-copy.txt")
        .to_string_lossy()
        .into_owned();

    show(
        "1. granted read  files.list",
        registry.call(
            "demo-agent",
            "files.list",
            &Json::obj(vec![("path", Json::s(root.to_string_lossy()))]),
            CallOptions::default(),
            now,
        ),
    );
    show(
        "2. ungranted     files.trash (deny by default)",
        registry.call(
            "demo-agent",
            "files.trash",
            &Json::obj(vec![("path", Json::s(&report))]),
            CallOptions {
                confirmed: true,
                ..Default::default()
            },
            now,
        ),
    );
    show(
        "3. escape        files.read_text ../outside-secret.txt",
        registry.call(
            "demo-agent",
            "files.read_text",
            &Json::obj(vec![(
                "path",
                Json::s(root.join("../outside-secret.txt").to_string_lossy()),
            )]),
            CallOptions::default(),
            now,
        ),
    );
    let copy_args = Json::obj(vec![("src", Json::s(&report)), ("dest", Json::s(&copy))]);
    show(
        "4. dry-run       files.copy",
        registry.call(
            "demo-agent",
            "files.copy",
            &copy_args,
            CallOptions {
                dry_run: true,
                ..Default::default()
            },
            now,
        ),
    );
    show(
        "5. unconfirmed   files.copy (needs confirmation)",
        registry.call(
            "demo-agent",
            "files.copy",
            &copy_args,
            CallOptions::default(),
            now,
        ),
    );
    let copied = registry.call(
        "demo-agent",
        "files.copy",
        &copy_args,
        CallOptions {
            confirmed: true,
            ..Default::default()
        },
        now,
    );
    let undo_id = copied
        .as_ref()
        .ok()
        .and_then(|v| v.get("undo_id").and_then(Json::as_str).map(String::from));
    show("6. confirmed     files.copy", copied);
    if let Some(undo_id) = undo_id {
        show(
            "7. undo          bus.undo",
            registry.call(
                "demo-agent",
                "bus.undo",
                &Json::obj(vec![("undo_id", Json::s(undo_id))]),
                CallOptions {
                    confirmed: true,
                    ..Default::default()
                },
                now,
            ),
        );
    }
    show(
        "8. suite         calculator.evaluate",
        registry.call(
            "demo-agent",
            "calculator.evaluate",
            &Json::obj(vec![("expression", Json::s("2+3*4"))]),
            CallOptions::default(),
            now,
        ),
    );
    println!("\naudit trail:");
    for entry in registry.audit_log() {
        println!("  {}", entry.to_json().to_string_compact());
    }
    let _ = std::fs::remove_dir_all(&base);
    0
}
