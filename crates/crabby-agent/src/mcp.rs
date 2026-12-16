//! MCP (Model Context Protocol) adapter over stdio JSON-RPC.
//!
//! Newline-delimited JSON-RPC 2.0 on stdin/stdout, the MCP
//! stdio transport. Each bus action becomes one MCP tool
//! (`files.copy` → `files__copy`; dots are not valid in every
//! client's tool-name grammar). `tools/list` reflects grant
//! state in tool annotations/descriptions, but listing is not
//! authorization: every `tools/call` re-checks grants and
//! confirmation in the registry, and denials come back as
//! `isError` results with a stable machine-readable code so the
//! calling agent can adjust instead of retrying blindly.
//!
//! Two meta-arguments are accepted on every tool call and
//! stripped before dispatch: `_dry_run` (plan only) and
//! `_confirmed` (client asserts a human approved — honored
//! only when the host enabled trust-client-confirmation).
//! Caller-asserted authority fields (`actor`, `permissions`,
//! `confirmed`, and their underscore variants) are stripped
//! too: identity, grants, and confirmation state are host-side
//! only, never agent-supplied. Note the residual limitation:
//! when the host enables trust-client-confirmation, `_confirmed`
//! is still a caller assertion, not a host-issued token; hosts
//! that need proof should use the server-side prompt callback
//! instead (see `bus`).
//!
//! Nothing here opens a socket. Stdout is protocol-only; all
//! diagnostics go to stderr.

use std::io::{BufRead, Write};

use crate::bus::{CallOptions, Registry};
use crate::json::Json;

pub const SUPPORTED_PROTOCOLS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
pub const DEFAULT_PROTOCOL: &str = "2025-03-26";

pub fn tool_name(action_id: &str) -> String {
    action_id.replace('.', "__")
}
pub fn action_id(tool: &str) -> String {
    tool.replace("__", ".")
}

/// Handle one JSON-RPC message; `None` for notifications.
pub fn handle_message(
    registry: &mut Registry,
    actor: &str,
    msg: &Json,
    now_unix: i64,
) -> Option<Json> {
    let method = msg.get("method").and_then(Json::as_str).unwrap_or("");
    let id = msg.get("id").cloned();
    if id.is_none() {
        // Notification (initialized, cancelled, …): no reply.
        return None;
    }
    let id = id.unwrap();
    let params = msg.get("params").cloned().unwrap_or(Json::Null);
    let result = match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Json::as_str)
                .unwrap_or(DEFAULT_PROTOCOL);
            let version = if SUPPORTED_PROTOCOLS.contains(&requested) {
                requested
            } else {
                DEFAULT_PROTOCOL
            };
            Ok(Json::obj(vec![
                ("protocolVersion", Json::s(version)),
                (
                    "capabilities",
                    Json::obj(vec![(
                        "tools",
                        Json::obj(vec![("listChanged", Json::Bool(false))]),
                    )]),
                ),
                (
                    "serverInfo",
                    Json::obj(vec![
                        ("name", Json::s("crabby-agent")),
                        ("version", Json::s(env!("CARGO_PKG_VERSION"))),
                    ]),
                ),
                (
                    "instructions",
                    Json::s(
                        "Crabby suite semantic actions. Deny-by-default: ungranted tools \
                         return permission_denied. Pass _dry_run:true to plan a mutation, \
                         _confirmed:true only after human approval. Mutations return an \
                         undo_id usable with bus__undo.",
                    ),
                ),
            ]))
        }
        "ping" => Ok(Json::obj(vec![])),
        "tools/list" => Ok(tools_list(registry)),
        "tools/call" => Ok(tools_call(registry, actor, &params, now_unix)),
        other => Err((-32601, format!("method not found: {other}"))),
    };
    Some(match result {
        Ok(result) => Json::obj(vec![
            ("jsonrpc", Json::s("2.0")),
            ("id", id),
            ("result", result),
        ]),
        Err((code, message)) => Json::obj(vec![
            ("jsonrpc", Json::s("2.0")),
            ("id", id),
            (
                "error",
                Json::obj(vec![
                    ("code", Json::Num(code as f64)),
                    ("message", Json::s(message)),
                ]),
            ),
        ]),
    })
}

fn tools_list(registry: &Registry) -> Json {
    let tools: Vec<Json> = registry
        .descriptors()
        .iter()
        .map(|(desc, allowed, reason)| {
            let mut schema = desc.input_schema.clone();
            if let Json::Obj(map) = &mut schema {
                if let Some(Json::Obj(props)) = map.get_mut("properties") {
                    props.insert(
                        "_dry_run".into(),
                        Json::obj(vec![
                            ("type", Json::s("boolean")),
                            ("description", Json::s("Plan only; do not execute")),
                        ]),
                    );
                    props.insert(
                        "_confirmed".into(),
                        Json::obj(vec![
                            ("type", Json::s("boolean")),
                            ("description", Json::s("A human approved this exact call")),
                        ]),
                    );
                }
            }
            Json::obj(vec![
                ("name", Json::s(tool_name(&desc.id))),
                (
                    "description",
                    Json::s(format!("{} [{reason}]", desc.description)),
                ),
                ("inputSchema", schema),
                (
                    "annotations",
                    Json::obj(vec![
                        ("readOnlyHint", Json::Bool(!desc.mutates)),
                        (
                            "destructiveHint",
                            Json::Bool(desc.mutates && desc.requires_confirmation),
                        ),
                        ("idempotentHint", Json::Bool(false)),
                        ("openWorldHint", Json::Bool(false)),
                    ]),
                ),
                // Non-standard but harmless extras for Crabby-aware
                // clients; strict MCP clients ignore them.
                ("x-crabby-action", Json::s(&desc.id)),
                ("x-crabby-allowed", Json::Bool(*allowed)),
            ])
        })
        .collect();
    Json::obj(vec![("tools", Json::Arr(tools))])
}

fn tools_call(registry: &mut Registry, actor: &str, params: &Json, now_unix: i64) -> Json {
    let name = params.get("name").and_then(Json::as_str).unwrap_or("");
    let mut arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| Json::obj(vec![]));
    let mut opts = CallOptions::default();
    if let Json::Obj(map) = &mut arguments {
        opts.dry_run = map
            .remove("_dry_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        opts.confirmed = map
            .remove("_confirmed")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        // Authority is host-side only: drop anything that looks
        // like caller-asserted identity/grants/confirmation so
        // adapters can never see (or be confused by) it.
        for key in [
            "actor",
            "_actor",
            "permissions",
            "_permissions",
            "confirmed",
            "dry_run",
        ] {
            map.remove(key);
        }
    }
    match registry.call(actor, &action_id(name), &arguments, opts, now_unix) {
        Ok(result) => Json::obj(vec![
            (
                "content",
                Json::Arr(vec![Json::obj(vec![
                    ("type", Json::s("text")),
                    ("text", Json::s(result.to_string_compact())),
                ])]),
            ),
            ("structuredContent", result),
            ("isError", Json::Bool(false)),
        ]),
        Err(e) => {
            let error = e.to_json();
            Json::obj(vec![
                (
                    "content",
                    Json::Arr(vec![Json::obj(vec![
                        ("type", Json::s("text")),
                        ("text", Json::s(error.to_string_compact())),
                    ])]),
                ),
                ("structuredContent", error),
                ("isError", Json::Bool(true)),
            ])
        }
    }
}

/// Serve MCP on the given streams until EOF. One request per
/// line; oversized or malformed lines get a JSON-RPC parse
/// error and the session continues.
pub fn serve_stdio<R: BufRead, W: Write>(
    registry: &mut Registry,
    actor: &str,
    mut input: R,
    mut output: W,
    now: &dyn Fn() -> i64,
) -> std::io::Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let response = match Json::parse(trimmed) {
            Ok(msg) => handle_message(registry, actor, &msg, now()),
            Err(e) => Some(Json::obj(vec![
                ("jsonrpc", Json::s("2.0")),
                ("id", Json::Null),
                (
                    "error",
                    Json::obj(vec![
                        ("code", Json::Num(-32700.0)),
                        ("message", Json::s(format!("parse error: {e}"))),
                    ]),
                ),
            ])),
        };
        if let Some(response) = response {
            writeln!(output, "{}", response.to_string_compact())?;
            output.flush()?;
        }
    }
}
