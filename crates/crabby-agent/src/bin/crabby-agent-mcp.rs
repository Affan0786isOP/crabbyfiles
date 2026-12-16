//! MCP server (stdio JSON-RPC) for the Crabby semantic bus.
//!
//! Example MCP host config:
//! ```json
//! {"mcpServers":{"crabby":{"command":"crabby-agent-mcp","args":[
//!   "--root-ro","/home/user/Documents","--readonly"]}}}
//! ```
//! Deny-by-default: with no `--allow`/`--readonly` flags every
//! tool call is refused (and audited). Stdout is protocol-only.
//!
//! Auditing is persistent by default: attempts go to a
//! hash-chained, fsynced, head-anchored log at the per-user
//! default location (`crabby_agent::default_audit_file`), or to
//! `--audit-file FILE`; `--no-audit-file` opts out explicitly.
//! A log that fails verification refuses startup rather than
//! running unaudited. See `docs/AGENT_AUDIT_PERSISTENCE.md`.
//! The process is the host: actor and grants come from launch
//! flags and are bound to a host-owned session for this stdio
//! connection. Confirmation-gated mutations return a plan and
//! a single-use token and execute only after host approval —
//! with no approver installed they stay pending and expire,
//! unless the operator explicitly launched with
//! `--preapprove-confirmations`. Agent-supplied `_confirmed`,
//! `actor`, or `permissions` fields are stripped and ignored.

use std::io::{stdin, stdout, BufReader};

use crabby_agent::{default_audit_file, mcp, now_unix, usage, HostOptions};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        eprintln!("crabby-agent-mcp — MCP stdio server\n{}", usage());
        return;
    }
    let mut opts = match HostOptions::parse(&args) {
        Ok(opts) => opts,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    if opts.audit_file.is_none() && !opts.no_audit_file {
        match default_audit_file() {
            Some(path) => {
                if let Some(parent) = path.parent() {
                    if let Err(e) = std::fs::create_dir_all(parent) {
                        eprintln!(
                            "crabby-agent-mcp: cannot create audit dir {}: {e} \
                             (pass --audit-file or --no-audit-file)",
                            parent.display()
                        );
                        std::process::exit(2);
                    }
                }
                opts.audit_file = Some(path);
            }
            None => {
                eprintln!(
                    "crabby-agent-mcp: no per-user data directory for the audit log \
                     (pass --audit-file or --no-audit-file)"
                );
                std::process::exit(2);
            }
        }
    }
    if opts.trust_client_confirmation {
        eprintln!(
            "crabby-agent-mcp: --trust-client-confirmation is deprecated and ignored; \
             confirmation is host-approved via single-use tokens \
             (see --preapprove-confirmations for unattended operation)"
        );
    }
    let mut host = match opts.build_host() {
        Ok(h) => h,
        Err(e) => {
            eprintln!("crabby-agent-mcp: {e}");
            std::process::exit(2);
        }
    };
    let session = match opts.open_session(&mut host) {
        Ok(session) => session,
        Err(e) => {
            eprintln!("crabby-agent-mcp: {e}");
            std::process::exit(2);
        }
    };
    eprintln!(
        "crabby-agent-mcp: {} actions, actor={:?}, grants={:?} (deny by default), \
         preapprove_confirmations={}, audit={}",
        host.registry().descriptors().len(),
        opts.actor,
        opts.grants,
        opts.preapprove_confirmations,
        opts.audit_file
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "in-memory only (--no-audit-file)".to_string())
    );
    let input = BufReader::new(stdin());
    if let Err(e) = mcp::serve_stdio(&mut host, &session, input, stdout(), &now_unix) {
        eprintln!("crabby-agent-mcp: {e}");
        std::process::exit(1);
    }
}
