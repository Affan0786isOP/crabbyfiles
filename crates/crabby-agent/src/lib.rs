//! Crabby suite semantic action bus.
//!
//! One registry unifying every suite app's semantic actions
//! (files, calculator, clock, clipboard, paint, terminal,
//! task manager, text editor, image viewer) behind
//! deny-by-default grants, confirmation prompts, dry-run
//! plans, an audit log, and undo ids — exposed to agents via
//! MCP over stdio ([`mcp`]) and to local processes via an
//! authenticated Unix-socket IPC ([`ipc`]). No network
//! listener exists in this crate.
//!
//! See `docs/AGENT_BUS.md` for the operator/agent guide.

pub mod apps;
pub mod bus;
pub mod ipc;
pub mod json;
pub mod mcp;
pub mod ttev;

pub use bus::{
    ActionDescriptor, AuditEntry, AuditOutcome, BusError, CallOptions, Prompt, Registry,
    SemanticApp,
};
pub use json::Json;

use std::path::PathBuf;

use crabby_core::{Access, AgentPolicy};

/// Host configuration shared by the MCP server and CLI.
/// Everything defaults to denied; flags opt in explicitly.
#[derive(Clone, Debug, Default)]
pub struct HostOptions {
    pub read_only_roots: Vec<PathBuf>,
    pub read_write_roots: Vec<PathBuf>,
    pub allow_trash: bool,
    pub allow_content_search: bool,
    /// High-risk facade capabilities (see `ttev`); all
    /// default off and are separate from bus grants.
    pub allow_terminal_output: bool,
    pub allow_terminal_execute: bool,
    pub allow_task_cmdline: bool,
    pub allow_task_kill: bool,
    pub allow_editor_body: bool,
    pub allow_editor_save: bool,
    pub allow_viewer_exif: bool,
    pub allow_viewer_location: bool,
    /// Grant patterns: `readonly`, `files.*`, `files.list`, `*`.
    pub grants: Vec<String>,
    pub trust_client_confirmation: bool,
    pub audit_file: Option<PathBuf>,
    pub trash_dir: Option<PathBuf>,
    pub export_root: Option<PathBuf>,
    pub actor: String,
}

impl HostOptions {
    pub fn parse(args: &[String]) -> Result<HostOptions, String> {
        let mut opts = HostOptions {
            actor: "agent".into(),
            ..Default::default()
        };
        let mut i = 0;
        while i < args.len() {
            let arg = &args[i];
            let mut value = |opts: &HostOptions| -> Result<String, String> {
                let _ = opts;
                i += 1;
                args.get(i)
                    .cloned()
                    .ok_or_else(|| format!("{arg} requires a value"))
            };
            match arg.as_str() {
                "--root-ro" => opts.read_only_roots.push(value(&opts)?.into()),
                "--root-rw" => opts.read_write_roots.push(value(&opts)?.into()),
                "--allow" => opts.grants.push(value(&opts)?),
                "--readonly" => opts.grants.push("readonly".into()),
                "--allow-all" => opts.grants.push("*".into()),
                "--allow-trash" => opts.allow_trash = true,
                "--allow-content-search" => opts.allow_content_search = true,
                "--allow-terminal-output" => opts.allow_terminal_output = true,
                "--allow-terminal-execute" => opts.allow_terminal_execute = true,
                "--allow-task-cmdline" => opts.allow_task_cmdline = true,
                "--allow-task-kill" => opts.allow_task_kill = true,
                "--allow-editor-body" => opts.allow_editor_body = true,
                "--allow-editor-save" => opts.allow_editor_save = true,
                "--allow-viewer-exif" => opts.allow_viewer_exif = true,
                "--allow-viewer-location" => opts.allow_viewer_location = true,
                "--trust-client-confirmation" => opts.trust_client_confirmation = true,
                "--audit-file" => opts.audit_file = Some(value(&opts)?.into()),
                "--trash-dir" => opts.trash_dir = Some(value(&opts)?.into()),
                "--export-root" => opts.export_root = Some(value(&opts)?.into()),
                "--actor" => opts.actor = value(&opts)?,
                other => return Err(format!("unknown option {other:?}\n{}", usage())),
            }
            i += 1;
        }
        Ok(opts)
    }

    /// Build a registry with the full suite registered and the
    /// configured grants applied. Files roots come from the
    /// host options; with no roots, every files action is
    /// denied by the core policy even if granted on the bus.
    pub fn build_registry(&self) -> Result<Registry, BusError> {
        let mut policy = AgentPolicy::default()
            .with_trash(self.allow_trash)
            .with_content_search(self.allow_content_search);
        for root in &self.read_only_roots {
            policy = policy.grant(root.clone(), Access::ReadOnly);
        }
        for root in &self.read_write_roots {
            policy = policy.grant(root.clone(), Access::ReadWrite);
        }
        let trash_dir = self.trash_dir.clone().unwrap_or_else(|| {
            std::env::temp_dir().join(format!("crabby-agent-trash-{}", std::process::id()))
        });
        let export_root = self
            .export_root
            .clone()
            .or_else(|| self.read_write_roots.first().cloned());
        let mut registry = Registry::new();
        let mut read_roots = self.read_only_roots.clone();
        read_roots.extend(self.read_write_roots.iter().cloned());
        let caps = ttev::SuiteCapabilities {
            terminal_read_output: self.allow_terminal_output,
            terminal_execute: self.allow_terminal_execute,
            task_read_cmdline: self.allow_task_cmdline,
            task_kill: self.allow_task_kill,
            editor_read_body: self.allow_editor_body,
            editor_save: self.allow_editor_save,
            viewer_read_exif: self.allow_viewer_exif,
            viewer_read_location: self.allow_viewer_location,
            read_roots,
            write_roots: self.read_write_roots.clone(),
        };
        apps::register_suite(
            &mut registry,
            &self.actor,
            policy,
            trash_dir,
            export_root,
            &caps,
            now_unix(),
        )?;
        for grant in &self.grants {
            registry.grant(grant.clone());
        }
        registry.set_trust_client_confirmation(self.trust_client_confirmation);
        if let Some(file) = &self.audit_file {
            registry.set_audit_file(file.clone());
        }
        Ok(registry)
    }
}

pub fn usage() -> &'static str {
    "host options:\n\
     \x20 --root-ro DIR        grant read-only file root (repeatable)\n\
     \x20 --root-rw DIR        grant read-write file root (repeatable)\n\
     \x20 --readonly           grant every non-mutating action\n\
     \x20 --allow PATTERN      grant action id, app.*, readonly, or * (repeatable)\n\
     \x20 --allow-all          grant every action (confirmation still applies)\n\
     \x20 --allow-trash        enable files.trash (needs a read-write root)\n\
     \x20 --allow-content-search  enable content: search phrases\n\
     \x20 --allow-terminal-output  terminal screen-text reads (sensitive)\n\
     \x20 --allow-terminal-execute  terminal open_tab/run_argv (host confirmation only)\n\
     \x20 --allow-task-cmdline  process command-line reads (sensitive)\n\
     \x20 --allow-task-kill     task_manager.kill_process (host confirmation only)\n\
     \x20 --allow-editor-body   editor document-body reads/search (sensitive)\n\
     \x20 --allow-editor-save   editor save/save_as (host confirmation only)\n\
     \x20 --allow-viewer-exif   image EXIF reads (sensitive)\n\
     \x20 --allow-viewer-location  GPS field inside EXIF (needs --allow-viewer-exif)\n\
     \x20 --trust-client-confirmation  honor client _confirmed:true\n\
     \x20 --audit-file FILE    append audit JSON lines\n\
     \x20 --trash-dir DIR      agent trash directory\n\
     \x20 --export-root DIR    confine paint.export here (default: first --root-rw)\n\
     \x20 --actor NAME         actor name recorded in audit"
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
