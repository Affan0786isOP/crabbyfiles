//! unify-core: the file engine for Unify Explorer.
//!
//! Std-only, no external dependencies. Plain synchronous functions plus a
//! channel-based loader thread for async-friendly use from a UI thread.
//!
//! Modules:
//! - [`entry`]: directory enumeration, metadata, sorting, places, folder size
//! - [`ops`]: copy/move/delete with progress, cancellation, conflicts, undo
//! - [`rename`]: batch rename with pattern placeholders and find/replace
//! - [`sha256`]: self-contained SHA-256 implementation
//! - [`duplicates`]: duplicate finder (size grouping, then hashing)
//! - [`search`]: in-memory instant name index with query operators
//! - [`loader`]: background directory loading over a channel

pub mod duplicates;
pub mod entry;
pub mod loader;
pub mod ops;
pub mod rename;
pub mod search;
pub mod sha256;

pub use duplicates::{find_duplicates, DuplicateGroup};
pub use entry::{
    folder_size, format_size, home_dir, list_directory, places, sort_entries, Entry, Kind, Listing,
    Place, SortKey,
};
pub use loader::{spawn_loader, LoadRequest, LoadResult, Loader};
pub use ops::{
    copy_path, delete_path, move_path, ConflictPolicy, OpError, OpProgress, OpResult, UndoStack,
};
pub use rename::{batch_rename, plan_batch_rename, RenamePlan, RenameSpec};
pub use search::{parse_query, Query, SearchIndex};
pub use sha256::{sha256_hex, Sha256};
