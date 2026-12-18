//! Crabby Search core: a Spotlight-like unified search model
//! over apps, files, settings, actions, calculator and
//! clipboard, with a provider trait, fuzzy ranking, frecency
//! recents/frequents, and a semantic agent API with
//! permissions, audit and undo.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`)
//! renders the overlay on the shared Crabby UI engine.
//!
//! Honest limits: apps/settings/system-actions are catalogs
//! (executing explains the missing shell hookup instead of
//! pretending), files are a bounded live scan of a home subset
//! by default or the persistent CrabbyFiles index with
//! operator/content search when opted in (`file_search`,
//! `--index`/`--index-cache`; synchronous at open, no watcher
//! yet), clipboard reads the real Crabby Clipboard store
//! when one is supplied (`--clipboard-store`, loaded once
//! read-only, sensitive entries excluded) and is honestly
//! not wired otherwise, the global-hotkey chord/overlay model
//! exists (`overlay`) but OS registration is the shell's
//! platform job, and the
//! agent API is a library facade, not a network endpoint.

pub mod agent;
pub mod calc;
pub mod file_search;
pub mod model;
pub mod overlay;
pub use crabby_suite_ui::png;
pub mod providers;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry, Execution, ResultView};
pub use file_search::{
    overlay_index_options, FileSearchHit, IndexOpenReport, IndexSource, IndexedFilesProvider,
    SavedSearch, SavedSearchError, SavedSearchStore,
};
pub use overlay::{
    empty_state_message, hotkey_conflict, EscapeResult, HotkeyChord, OverlayState,
    ProviderHealth, RecentQueries,
};
pub use model::{
    fuzzy_score, human_size, parse_query, relative_time, score_item, Category, Engine, History,
    ItemAction, ParsedQuery, Preview, Provider, ScoredItem, SearchItem, SourceStatus,
};
pub use png::{encode_png_argb, encode_png_rgba};
pub use providers::{
    demo_providers, live_providers, live_providers_indexed, live_providers_indexed_with_clipboard,
    live_providers_with_clipboard, ClipboardProvider,
};

/// Wall-clock Unix seconds.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Seeded history for demo/render mode so Recents/Frequents
/// are visible and labelled as demo.
pub fn demo_history(now: i64) -> History {
    let mut h = History::default();
    for (id, uses, age_secs) in [
        ("apps:terminal", 14, 1_800),
        ("apps:files", 22, 7_200),
        ("files:~/Documents/Quarterly report.pdf", 6, 86_400),
        ("settings:appearance", 4, 2 * 86_400),
        ("apps:calculator", 9, 3 * 86_400),
        ("actions:theme-glass", 3, 4 * 86_400),
    ] {
        for _ in 0..uses {
            h.record(id, now - age_secs);
        }
    }
    h
}
