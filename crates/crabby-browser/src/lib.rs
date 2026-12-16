//! Crabby Browser core: shell logic plus the minimal pure-Rust
//! web engine slice in [`engine`].
//!
//! What is real here: tab/session navigation state, address-bar
//! parsing and normalization, history, bookmarks (including
//! Netscape HTML import/export), downloads list state machine,
//! find-in-page, reader-mode extraction, privacy settings and
//! clear-data, address suggestions -- and now fetching plus
//! rendering simple pages: `file://`, `data:text/html|plain`,
//! `http://`, and `https://` over the foundation TLS 1.3 client,
//! with an own HTML tokenizer/DOM, basic CSS cascade and box /
//! inline-flow layout, and hit-testable links.
//!
//! JavaScript runs in the own subset interpreter in [`js`]
//! (inline + external scripts, DOM hooks, timers/promises drained
//! after load); external stylesheets load as subresources and
//! gzip/deflate bodies decode via the own inflate in [`gzip`].
//!
//! Honest limits (labeled in the UI): JS is a subset, not a full
//! engine (see `js` module docs); images/fonts are not fetched,
//! no flex/grid/positioning, no form submission, no
//! cookies/cache, synchronous fetch.
//! See README.md and `engine` module docs. `agent` adds the
//! semantic agent facade (permissions, confirmation, audit;
//! history behind its own grant).

pub mod agent;
pub mod engine;
pub mod gzip;
pub mod js;
pub mod library;
pub use crabby_suite_ui::png;
pub mod session;
pub mod tools;
pub mod url;

pub use agent::{
    ActionInfo as AgentActionInfo, AgentApi, AgentPermissions, AuditEntry as AgentAuditEntry,
    TabView,
};
pub use engine::{
    approx_measure, decode_entities, fetch, fetch_subresource, is_blocked_link, layout_document,
    parse_css, parse_html, resolve_url, CssColor, Document, FetchError, Fetched, Layout, LinkHit,
    Paint,
};
pub use js::{run_document_scripts, ScriptReport};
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
