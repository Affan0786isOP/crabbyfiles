//! Adversarial startup checks for the audit sink placement
//! (H2 residual): the bus/MCP audit file must clear not only
//! granted file/export/archive roots, but also the agent trash
//! directory and the live app stores.

use std::path::PathBuf;

use crabby_agent::HostOptions;

fn temp_workspace(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "crabby-agent-sec-high-{}-{tag}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("workspace")).unwrap();
    dir
}

#[test]
fn audit_file_inside_trash_dir_refused_at_startup() {
    // The trash is agent-reachable by construction (trash/undo
    // move files through it) even when no file root covers it.
    let base = temp_workspace("audit-trash");
    let trash = base.join("trash");
    std::fs::create_dir_all(&trash).unwrap();
    let opts = HostOptions {
        read_write_roots: vec![base.join("workspace")],
        audit_file: Some(trash.join("audit.jsonl")),
        trash_dir: Some(trash),
        ..Default::default()
    };
    match opts.build_registry() {
        Ok(_) => panic!("audit file inside the trash dir must refuse startup"),
        Err(e) => assert!(
            e.to_string().contains("outside granted roots"),
            "unexpected error: {e}"
        ),
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn audit_file_colliding_with_live_store_refused_at_startup() {
    // Live facades persist their stores on mutation; an audit
    // file at a store path would be overwritten by app data
    // (and the trail would corrupt the store in return).
    let base = temp_workspace("audit-live");
    let live_dir = base.join("live");
    std::fs::create_dir_all(&live_dir).unwrap();
    let opts = HostOptions {
        read_write_roots: vec![base.join("workspace")],
        audit_file: Some(live_dir.join("clock-alarms.txt")),
        trash_dir: Some(base.join("trash")),
        live: true,
        live_dir: Some(live_dir),
        ..Default::default()
    };
    match opts.build_registry() {
        Ok(_) => panic!("audit file colliding with a live store must refuse startup"),
        Err(e) => assert!(
            e.to_string().contains("collides with live"),
            "unexpected error: {e}"
        ),
    }
    let _ = std::fs::remove_dir_all(&base);
}
