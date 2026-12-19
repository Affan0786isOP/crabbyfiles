//! MCP (Model Context Protocol) adapter over stdio JSON-RPC.
//!
//! Newline-delimited JSON-RPC 2.0 on stdin/stdout, the MCP
//! stdio transport. Each bus action becomes one MCP tool
//! (`files.copy` → `files__copy`; dots are not valid in every
//! client's tool-name grammar). `tools/list` shows only tools
//! this session is granted — ungranted, sensitive, host-only,
//! and unavailable verbs are not disclosed to a caller that
//! cannot use them (a zero-grant session lists nothing) — and
//! listing is not authorization: every `tools/call` re-checks
//! grants and confirmation in the registry, and denials come back as
//! `isError` results with a stable machine-readable code so the
//! calling agent can adjust instead of retrying blindly.
//!
//! Two meta-arguments are accepted on every tool call and
//! stripped before dispatch: `_dry_run` (plan only) and
//! `_confirmation_token` (execute a previously planned,
//! host-approved mutation exactly once). Every other
//! identity/authority assertion an agent might write —
//! `_confirmed`, `actor`, `permissions`, `session_id`, … — is
//! stripped and ignored by the host gate ([`crate::host`]):
//! actor identity and grants come from the host-owned session
//! bound to this stdio connection, and approval is a host-side
//! decision no tool argument can express. A confirmation-gated
//! call without a token returns the plan plus a single-use
//! token (`needs_confirmation`, or
//! `approved_pending_execution` when the host approver already
//! approved); re-calling with `_confirmation_token` executes
//! that exact plan once.
//!
//! Nothing here opens a socket. Stdout is protocol-only; all
//! diagnostics go to stderr.

use std::io::{BufRead, Write};

use crate::host::{Host, SessionId};
use crate::json::{read_frame_line, Json};

pub const SUPPORTED_PROTOCOLS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
pub const DEFAULT_PROTOCOL: &str = "2025-03-26";

pub fn tool_name(action_id: &str) -> String {
    action_id.replace('.', "__")
}
pub fn action_id(tool: &str) -> String {
    tool.replace("__", ".")
}

/// Handle one JSON-RPC message; `None` for notifications.
/// `session` is the host-owned session bound to this
/// transport; it, not anything in the message, determines
/// actor identity and grants.
pub fn handle_message(
    host: &mut Host,
    session: &SessionId,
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
                        "Crabby suite semantic actions. Call bus__session to introspect this session's effective grants and allowed actions. Deny-by-default: ungranted tools \
                         return permission_denied. Pass _dry_run:true to plan a mutation. \
                         A confirmation-gated mutation returns a plan and a single-use \
                         confirmation_token; it executes only after host approval, by \
                         re-calling the same tool with the same arguments plus \
                         _confirmation_token before it expires. There is no argument \
                         that asserts approval, identity, or permissions. Host-confirmation-only tools (terminal execute, kill, editor \
                         save/open, viewer open) additionally need their host \
                         capability flag; client _confirmed never approves them. \
                         Mutations return an undo_id usable with bus__undo (itself confirmation-\
                         gated the same way).",
                    ),
                ),
            ]))
        }
        "ping" => Ok(Json::obj(vec![])),
        "tools/list" => Ok(tools_list(host, session)),
        "tools/call" => Ok(tools_call(host, session, &params, now_unix)),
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

fn tools_list(host: &Host, session: &SessionId) -> Json {
    let tools: Vec<Json> = host
        .descriptors(session)
        .iter()
        .filter(|(_, allowed, _)| *allowed)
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
                        "_confirmation_token".into(),
                        Json::obj(vec![
                            ("type", Json::s("string")),
                            (
                                "description",
                                Json::s(
                                    "Single-use token from a prior planned call;                                      executes that exact host-approved plan once",
                                ),
                            ),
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
                ("x-crabby-available", Json::Bool(desc.available)),
                ("x-crabby-sensitive", Json::Bool(desc.sensitive)),
                (
                    "x-crabby-host-confirmation-only",
                    Json::Bool(desc.host_confirmation_only),
                ),
            ])
        })
        .collect();
    Json::obj(vec![("tools", Json::Arr(tools))])
}

fn tools_call(host: &mut Host, session: &SessionId, params: &Json, now_unix: i64) -> Json {
    let name = params.get("name").and_then(Json::as_str).unwrap_or("");
    let mut arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| Json::obj(vec![]));
    // Only the two meta-arguments are read here. Reserved
    // identity/approval keys are stripped inside the host gate
    // before planning or hashing, so they cannot influence
    // dispatch even if a future transport forgets to.
    let mut dry_run = false;
    let mut confirmation_token: Option<String> = None;
    if let Json::Obj(map) = &mut arguments {
        dry_run = map
            .remove("_dry_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        confirmation_token = map
            .remove("_confirmation_token")
            .and_then(|v| v.as_str().map(str::to_string));
    }
    let action = action_id(name);
    let outcome = match &confirmation_token {
        Some(token) => host
            .execute(session, token, &action, &arguments, now_unix)
            .map(|result| (false, result)),
        None => host
            .request(session, &action, &arguments, dry_run, now_unix)
            .map(|outcome| outcome.to_json()),
    };
    let (structured, is_error) = match outcome {
        Ok((is_error, structured)) => (structured, is_error),
        Err(e) => (e.to_json(), true),
    };
    Json::obj(vec![
        (
            "content",
            Json::Arr(vec![Json::obj(vec![
                ("type", Json::s("text")),
                ("text", Json::s(structured.to_string_compact())),
            ])]),
        ),
        ("structuredContent", structured),
        ("isError", Json::Bool(is_error)),
    ])
}

/// Serve MCP on the given streams until EOF. One request per
/// line; oversized or malformed lines get a JSON-RPC parse
/// error and the session continues.
pub fn serve_stdio<R: BufRead, W: Write>(
    host: &mut Host,
    session: &SessionId,
    mut input: R,
    mut output: W,
    now: &dyn Fn() -> i64,
) -> std::io::Result<()> {
    let mut line = String::new();
    loop {
        // Bounded frame read: an oversized/endless line is
        // refused by the parser cap without being buffered
        // whole first (see json::read_frame_line).
        if !read_frame_line(&mut input, &mut line)? {
            return Ok(());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let response = match Json::parse(trimmed) {
            Ok(msg) => handle_message(host, session, &msg, now()),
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
