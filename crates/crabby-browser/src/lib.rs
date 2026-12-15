//! Crabby Browser core (P1): the browser shell's logic, with no
//! rendering or network dependencies so it unit-tests anywhere.
//!
//! What is real here: tab/session navigation state, address-bar
//! parsing and normalization, history, bookmarks (including
//! Netscape HTML import/export), downloads list state machine,
//! find-in-page, reader-mode text extraction from supplied HTML,
//! privacy settings and clear-data, address suggestions.
//!
//! `agent` adds the semantic agent facade (permissions,
//! confirmation, audit; history behind its own grant).
//!
//! What is honestly NOT here yet: a web engine. External URLs are
//! recorded and shown on an explanatory page; nothing fetches or
//! renders web pages. Building Crabby's own engine (HTML/CSS/JS)
//! is the long-term work this shell is shaped for — see README.md.

pub mod agent;
pub mod library;
pub mod png;
pub mod session;
pub mod tools;
pub mod url;

pub use agent::{
    ActionInfo as AgentActionInfo, AgentApi, AgentPermissions, AuditEntry as AgentAuditEntry,
    TabView,
};
pub use library::{
    filename_from_url, human_bytes, sanitize_filename, Bookmark, Bookmarks, Download,
    DownloadState, Downloads, History, HistoryEntry,
};
pub use png::encode_png_argb;
pub use session::{LoadState, NavEntry, Session, Tab};
pub use tools::{
    apply_clear, extract_reader, suggestions, ClearReport, ClearSelection, DataStores, FindInPage,
    PrivacySettings, ReaderDoc, Suggestion, TrackingProtection,
};
pub use url::{parse_absolute, parse_address, Address, InternalPage, ParsedUrl, SearchEngine};
