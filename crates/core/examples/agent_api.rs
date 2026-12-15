//! Demo of the safe typed agent semantic API (`crabby_core::agent`).
//!
//! Run: `cargo run -p crabby-core --example agent_api`
//!
//! Builds a throwaway workspace, grants an agent read-write access to
//! one folder inside it, then shows plan/execute/undo and a denied
//! escape attempt, finishing with the audit trail.

use std::fs;
use std::path::PathBuf;

use crabby_core::{Agent, AgentConflict, AgentPolicy, AgentRequest, AgentResponse};

fn main() {
    let base = std::env::temp_dir().join(format!("crabby-agent-demo-{}", std::process::id()));
    let root = base.join("workspace");
    let trash = base.join("agent-trash");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/report.txt"), b"quarterly numbers").unwrap();
    fs::write(base.join("outside-secret.txt"), b"not for agents").unwrap();

    let policy = AgentPolicy::read_write(&root).with_trash(true);
    let mut agent = Agent::new("demo-agent", policy, &trash).unwrap();

    // Plan first: validated and described, nothing mutated yet.
    let copy = AgentRequest::Copy {
        src: root.join("docs/report.txt"),
        dest: root.join("docs/report-copy.txt"),
        conflict: AgentConflict::Fail,
    };
    let plan = agent.plan(&copy).unwrap();
    println!("plan: {} (mutates: {})", plan.description, plan.mutates);
    println!("executed: {:?}", agent.execute(copy).unwrap());

    // Search uses the CrabbyFiles query syntax.
    if let AgentResponse::SearchResults { entries, .. } = agent
        .execute(AgentRequest::Search {
            root: root.clone(),
            query: "ext:txt".into(),
            include_hidden: false,
            limit: None,
        })
        .unwrap()
    {
        for e in entries {
            println!("found: {}", e.path.display());
        }
    }

    // Escaping the granted root is denied and audited.
    let escape = AgentRequest::ReadText {
        path: PathBuf::from(&root).join("../outside-secret.txt"),
        max_bytes: None,
    };
    println!("escape attempt: {:?}", agent.execute(escape).unwrap_err());

    // Undo trashes the copy instead of deleting it.
    println!("undo: {:?}", agent.execute(AgentRequest::Undo).unwrap());

    println!("\naudit trail:");
    println!("{}", agent.audit_jsonl());

    let _ = fs::remove_dir_all(&base);
}
