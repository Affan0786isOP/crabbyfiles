//! Crabby Clipboard core: clipboard history with kind
//! detection, sensitive-entry masking, pinning, dedupe,
//! search, persistence (sensitive entries never written), and
//! a semantic agent API with permissions and audit, and
//! JSON/CSV/text import/export (sensitive entries are never
//! exported and never imported).
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`)
//! captures/copies through the platform clipboard and renders
//! on the shared Crabby UI engine.
//!
//! Honest limits: no background watcher (capture is on-demand
//! or poll-while-open), secret detection is heuristic, the
//! store file and its last-good backup are plain text, and
//! the agent API is a library facade, not a network endpoint.

pub mod agent;
pub mod exchange;
pub mod i18n;
pub mod model;
pub mod persist;
pub mod transform;
pub use crabby_suite_ui::png;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry, EntryView};
pub use exchange::{
    export_history, import_into, ExportFormat, ExportOutcome, ImportReport, MAX_IMPORT_BYTES,
    MAX_IMPORT_ENTRIES,
};
pub use model::{
    classify, demo_history, looks_sensitive, masked_preview, relative_time, AddOutcome, Entry,
    EntryKind, History, HistoryStats, RetentionPolicy, Source, DEFAULT_BYTE_BUDGET,
    MAX_ENTRY_BYTES,
};
pub use persist::{
    backup_path, deserialize_history, deserialize_history_with_report, load_history,
    load_history_for_session, load_history_with_report, save_history, serialize_history,
    LoadReport, SessionLoad, MAX_STORE_BYTES, MAX_STORE_ENTRIES,
};
pub use png::{encode_png_argb, encode_png_rgba};
pub use transform::{apply as apply_transform, apply_text, Transform};

/// Wall-clock Unix seconds.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
