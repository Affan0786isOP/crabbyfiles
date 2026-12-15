//! MCP server (stdio JSON-RPC) for the Crabby semantic bus.
//!
//! Example MCP host config:
//! ```json
//! {"mcpServers":{"crabby":{"command":"crabby-agent-mcp","args":[
//!   "--root-ro","/home/user/Documents","--readonly"]}}}
//! ```
//! Deny-by-default: with no `--allow`/`--readonly` flags every
//! tool call is refused (and audited). Stdout is protocol-only.

use std::io::{stdin, stdout, BufReader};

use crabby_agent::{mcp, now_unix, usage, HostOptions};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        eprintln!("crabby-agent-mcp — MCP stdio server\n{}", usage());
        return;
    }
    let opts = match HostOptions::parse(&args) {
        Ok(opts) => opts,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let mut registry = match opts.build_registry() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("crabby-agent-mcp: {e}");
            std::process::exit(2);
        }
    };
    eprintln!(
        "crabby-agent-mcp: {} actions, grants={:?} (deny by default)",
        registry.descriptors().len(),
        opts.grants
    );
    let input = BufReader::new(stdin());
    if let Err(e) = mcp::serve_stdio(&mut registry, &opts.actor, input, stdout(), &now_unix) {
        eprintln!("crabby-agent-mcp: {e}");
        std::process::exit(1);
    }
}
