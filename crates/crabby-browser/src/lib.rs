//! Crabby Browser core (P1): the browser shell's logic, with no
//! rendering or network dependencies so it unit-tests anywhere.
//!
//! What is real here: tab/session navigation state, address-bar
//! parsing and normalization, history, bookmarks (including
//! Netscape HTML import/export), downloads list state machine,
//! find-in-page, reader-mode text extraction from supplied HTML,
//! privacy settings and clear-data, address suggestions.
//!
//! What is honestly NOT here yet: a web engine. External URLs are
//! recorded and shown on an explanatory page; nothing fetches or
//! renders web pages. Building Crabby's own engine (HTML/CSS/JS)
//! is the long-term work this shell is shaped for — see README.md.

pub mod library;
pub use crabby_suite_ui::png;
pub mod session;
pub mod tools;
pub mod url;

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
