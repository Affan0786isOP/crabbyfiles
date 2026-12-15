//! Crabby Media — music/video player and library for the Crabby
//! suite, on the Crabby UI engine (own platform/render/text/theme
//! crates, pure Rust, no C/frameworks/webview).
//!
//! P1 core (this library):
//! - [`library`]: recursive folder scan, catalog, search/filter/sort,
//!   album/artist grouping.
//! - [`track`]: media-kind classification, ID3v2/FLAC tag overlay via
//!   the explorer's preview parsers, plus own duration readers
//!   (ID3 TLEN, FLAC STREAMINFO, WAV RIFF, MP4 mvhd).
//! - [`playlist`]: playlists and recently-played history.
//! - [`player`]: queue, shuffle (deterministic), repeat, seek,
//!   history-aware previous, volume/mute, end-of-track rules.
//! - [`subtitles`]: sidecar discovery, SRT/WebVTT cue parsing,
//!   language/forced/HI flags, track selection.
//!
//! Honest stub: there is no decoder or audio/video output yet.
//! [`player::StubOutput`] records transport commands and labels
//! itself a stub; the UI shows that label. Wiring a real backend is
//! an `AudioOutput` implementation, not a state-machine rewrite.
//!
//! The binary (`src/main.rs`) renders the library + now-playing UI
//! over a labeled demo catalog, or a real folder when given paths.

pub mod agent;
pub mod demo;
pub mod library;
pub mod player;
pub mod playlist;
pub mod subtitles;
pub mod track;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry};
pub use library::{Library, Query, ScanOptions, ScanReport, SortOrder};
pub use player::{AudioOutput, PlaybackState, Player, RepeatMode, StubOutput};
pub use playlist::{Playlist, RecentlyPlayed};
pub use subtitles::{Cue, CueSheet, SubtitleFormat, SubtitleSelection, SubtitleTrack};
pub use track::{classify_extension, classify_path, format_duration, MediaKind, Track};
