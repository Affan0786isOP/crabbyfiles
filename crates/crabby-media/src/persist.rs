//! Local session persistence for Crabby Media: playlists, recently
//! played (with counts), queue + position, volume/mute, shuffle and
//! repeat survive restarts. Tracks are referenced by path because
//! library ids are only stable within one scan; entries whose files
//! are not in the current library are dropped on restore and counted
//! so the UI can say so honestly instead of silently losing them.
//!
//! Format is a small line-based text file (no new dependencies):
//! tab-separated fields, `\t`/`\n`/`\\` escaped in names and paths.
//! Saving is atomic: an unpredictable `create_new` temp file
//! (0600 on Unix) is synced and renamed over the destination,
//! then the parent directory is synced, so a planted temp or
//! destination symlink is never followed and a crash leaves
//! the previous file intact. Loading is capped (4 MiB, entry
//! caps below) so a planted/corrupt state file cannot exhaust
//! memory or stall restore. Parsing is strict for lines this
//! build knows: a malformed known line (bad number, missing
//! or extra field, duplicate scalar, invalid escape, empty
//! path) fails the whole load instead of half-applying as a
//! near-empty session that the next save would cement over
//! the original. Lines this build does not know (a newer
//! build's additions, incl. unknown `setting` keys) are
//! preserved verbatim in [`MediaState::unknown_lines`] and
//! written back on save, so downgrading never silently
//! deletes a newer build's state. Capture/serialize apply the same
//! entry caps plus the 4 MiB byte cap (first entries win, in
//! queue/recent/playlist order), so a huge library can never
//! write a state file that the next load would refuse. If the
//! saved state was unreadable
//! at startup, saves are refused ([`save_after_load`]) so the
//! original file is never clobbered by a fresh empty session.
//! Nothing here touches the network; the file is local-only.

use std::path::{Path, PathBuf};

use crate::library::Library;
use crate::player::{Player, RepeatMode};
use crate::playlist::{Playlist, RecentlyPlayed};
use crate::settings::MediaSettings;

pub const STATE_HEADER: &str = "crabby-media-state v1";

/// Hard cap on the state file size accepted by [`load`].
pub const MAX_STATE_BYTES: u64 = 4 * 1024 * 1024;
/// Entry caps applied by [`deserialize`]: excess entries are
/// dropped (first entries win), never an unbounded allocation
/// or an O(n*m) restore from a flooded file.
pub const MAX_PLAYLISTS: usize = 512;
pub const MAX_PLAYLIST_TRACKS_TOTAL: usize = 100_000;
pub const MAX_QUEUE_ENTRIES: usize = 10_000;
pub const MAX_RECENT_ENTRIES: usize = 10_000;
pub const MAX_BOOKMARKS: usize = 10_000;
/// Cap on preserved unknown (future-build) lines.
pub const MAX_UNKNOWN_LINES: usize = 1024;
/// Volume used when a saved/player value is not finite.
pub const DEFAULT_VOLUME: f32 = 0.8;

/// Everything restored at startup / saved on change and exit.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaState {
    pub volume: f32,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    /// (playlist name, track paths in order)
    pub playlists: Vec<(String, Vec<PathBuf>)>,
    /// (track path, last played unix secs, play count), MRU first.
    pub recent: Vec<(PathBuf, u64, u32)>,
    /// Queue in play order (paths), current track path, position.
    pub queue: Vec<PathBuf>,
    pub current: Option<PathBuf>,
    pub position_secs: f64,
    /// Leap-3 settings (additive `setting` lines; old state
    /// files load with defaults).
    pub settings: MediaSettings,
    /// (track path, position secs, label) bookmarks.
    pub bookmarks: Vec<(PathBuf, f64, String)>,
    /// Raw lines this build does not understand, preserved
    /// verbatim across load/save (forward compatibility).
    pub unknown_lines: Vec<String>,
}

impl Default for MediaState {
    fn default() -> Self {
        Self {
            volume: DEFAULT_VOLUME,
            muted: false,
            shuffle: false,
            repeat: RepeatMode::Off,
            playlists: Vec::new(),
            recent: Vec::new(),
            queue: Vec::new(),
            current: None,
            position_secs: 0.0,
            settings: MediaSettings::default(),
            bookmarks: Vec::new(),
            unknown_lines: Vec::new(),
        }
    }
}

/// Snapshot the live app state against the current library.
pub fn capture(
    library: &Library,
    playlists: &[Playlist],
    recent: &RecentlyPlayed,
    player: &Player,
) -> MediaState {
    let path_of = |id: u64| library.get(id).map(|t| t.path.clone());
    MediaState {
        volume: player.volume,
        muted: player.muted,
        shuffle: player.shuffle,
        repeat: player.repeat,
        playlists: {
            let mut total = 0usize;
            playlists
                .iter()
                .take(MAX_PLAYLISTS)
                .map(|pl| {
                    let paths: Vec<PathBuf> = pl
                        .track_ids
                        .iter()
                        .filter_map(|id| path_of(*id))
                        .take(MAX_PLAYLIST_TRACKS_TOTAL.saturating_sub(total))
                        .collect();
                    total += paths.len();
                    (pl.name.clone(), paths)
                })
                .collect()
        },
        recent: recent
            .entries()
            .iter()
            .filter_map(|(id, ts, count)| path_of(*id).map(|p| (p, *ts, *count)))
            .take(MAX_RECENT_ENTRIES)
            .collect(),
        queue: player
            .queue_in_play_order()
            .iter()
            .filter_map(|id| path_of(*id))
            .take(MAX_QUEUE_ENTRIES)
            .collect(),
        current: player.current_id().and_then(path_of),
        position_secs: player.position_secs,
        settings: player.settings.clone(),
        bookmarks: Vec::new(),
        unknown_lines: Vec::new(),
    }
}

/// Capture plus caller-held bookmarks (path-keyed, capped)
/// and the unknown lines preserved from the loaded state,
/// so a GUI save never drops either.
pub fn capture_with_bookmarks(
    library: &Library,
    playlists: &[Playlist],
    recent: &RecentlyPlayed,
    player: &Player,
    bookmarks: &[(PathBuf, f64, String)],
    unknown_lines: &[String],
) -> MediaState {
    let mut state = capture(library, playlists, recent, player);
    state.unknown_lines = unknown_lines
        .iter()
        .take(MAX_UNKNOWN_LINES)
        .cloned()
        .collect();
    state.bookmarks = bookmarks
        .iter()
        .filter(|(_, pos, _)| pos.is_finite() && *pos >= 0.0)
        .take(MAX_BOOKMARKS)
        .cloned()
        .collect();
    state
}

/// What a restore had to drop because files left the library.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RestoreReport {
    pub playlists: usize,
    pub playlist_tracks_dropped: usize,
    pub recent_dropped: usize,
    pub queue_dropped: usize,
}

/// Apply a saved state to fresh app objects. Playback restores
/// paused at the saved position (never auto-plays on launch).
/// Returns counts of dropped entries for an honest status line.
pub fn apply(
    state: &MediaState,
    library: &Library,
    playlists: &mut Vec<Playlist>,
    recent: &mut RecentlyPlayed,
    player: &mut Player,
) -> RestoreReport {
    // One hash-map build, then O(1) lookups: a linear scan
    // per saved path is O(library * saved) on restore.
    // First track wins for a duplicated path, matching the
    // old linear `find`.
    let mut id_by_path: std::collections::HashMap<&Path, u64> =
        std::collections::HashMap::with_capacity(library.tracks().len());
    for track in library.tracks() {
        id_by_path.entry(track.path.as_path()).or_insert(track.id);
    }
    let id_of = |path: &Path| id_by_path.get(path).copied();
    let mut report = RestoreReport::default();
    *playlists = state
        .playlists
        .iter()
        .map(|(name, paths)| {
            let mut pl = Playlist::new(name.clone());
            for path in paths {
                match id_of(path) {
                    Some(id) => {
                        pl.add(id, true);
                    }
                    None => report.playlist_tracks_dropped += 1,
                }
            }
            pl
        })
        .collect();
    report.playlists = playlists.len();
    let mut recent_entries = Vec::new();
    for (path, ts, count) in &state.recent {
        match id_of(path) {
            Some(id) => recent_entries.push((id, *ts, *count)),
            None => report.recent_dropped += 1,
        }
    }
    recent.restore(recent_entries);
    player.settings = state.settings.clone().validated();
    player.set_volume(state.volume);
    if state.muted && !player.muted {
        player.toggle_mute();
    }
    player.shuffle = state.shuffle;
    player.repeat = state.repeat;
    let queue: Vec<u64> = state
        .queue
        .iter()
        .filter_map(|path| match id_of(path) {
            Some(id) => Some(id),
            None => {
                report.queue_dropped += 1;
                None
            }
        })
        .collect();
    if !queue.is_empty() {
        let current = state.current.as_deref().and_then(id_of);
        player.restore_queue(library, queue, current);
        // restore_queue pauses at 0; seek keeps it paused. Only
        // restore the position when the saved current track itself
        // survived, never onto a different track.
        if current.is_some() {
            player.seek(library, state.position_secs);
        }
    }
    report
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

/// Inverse of [`esc`]. `None` on an invalid/dangling escape:
/// the writer only ever emits `\\t`/`\\n`/`\\r`/`\\\\`, so
/// anything else is corruption, not a name to guess at.
fn unesc(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                _ => return None,
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

fn path_str(path: &Path) -> String {
    esc(&path.to_string_lossy())
}

pub fn serialize(state: &MediaState) -> String {
    // Serialize-side caps mirror deserialize + load: entry caps
    // (first entries win) and the MAX_STATE_BYTES byte cap, so
    // the written file always loads again. Lines are appended
    // in queue/recent/playlist order; a line that would cross
    // the byte cap (and everything after it in that section's
    // remaining budget) is dropped rather than truncated
    // mid-line, which would corrupt a path/name.
    let cap = MAX_STATE_BYTES as usize;
    let mut out = String::new();
    let push = |out: &mut String, line: String| -> bool {
        if out.len() + line.len() > cap {
            return false;
        }
        out.push_str(&line);
        true
    };
    push(&mut out, format!("{STATE_HEADER}\n"));
    let volume = if state.volume.is_finite() {
        state.volume.clamp(0.0, 1.0)
    } else {
        DEFAULT_VOLUME
    };
    push(&mut out, format!("volume\t{volume:.4}\n"));
    push(&mut out, format!("muted\t{}\n", u8::from(state.muted)));
    push(&mut out, format!("shuffle\t{}\n", u8::from(state.shuffle)));
    push(
        &mut out,
        format!(
            "repeat\t{}\n",
            match state.repeat {
                RepeatMode::Off => "off",
                RepeatMode::All => "all",
                RepeatMode::One => "one",
            }
        ),
    );
    let position = if state.position_secs.is_finite() {
        state.position_secs.max(0.0)
    } else {
        0.0
    };
    push(&mut out, format!("position\t{position:.3}\n"));
    if let Some(current) = &state.current {
        push(&mut out, format!("current\t{}\n", path_str(current)));
    }
    for path in state.queue.iter().take(MAX_QUEUE_ENTRIES) {
        if !push(&mut out, format!("queue\t{}\n", path_str(path))) {
            break;
        }
    }
    for (path, ts, count) in state.recent.iter().take(MAX_RECENT_ENTRIES) {
        if !push(
            &mut out,
            format!("recent\t{ts}\t{count}\t{}\n", path_str(path)),
        ) {
            break;
        }
    }
    for (key, value) in state.settings.to_pairs() {
        if !push(&mut out, format!("setting\t{key}\t{}\n", esc(&value))) {
            break;
        }
    }
    for (path, pos, label) in state.bookmarks.iter().take(MAX_BOOKMARKS) {
        if !pos.is_finite() || *pos < 0.0 {
            continue;
        }
        if !push(
            &mut out,
            format!("bookmark\t{pos:.3}\t{}\t{}\n", esc(label), path_str(path)),
        ) {
            break;
        }
    }
    for line in state.unknown_lines.iter().take(MAX_UNKNOWN_LINES) {
        // Never let a preserved line masquerade as a known
        // record or break line framing on the way back out.
        let key = line.split('\t').next().unwrap_or("");
        // A preserved `setting` line is only legitimate for
        // a setting key this build does not know.
        let future_setting = key == "setting"
            && line
                .split('\t')
                .nth(1)
                .map(|k| !MediaSettings::is_known_key(k))
                .unwrap_or(false);
        if line.is_empty()
            || line.contains(['\n', '\r', '\0'])
            || (KNOWN_KEYS.contains(&key) && !future_setting)
        {
            continue;
        }
        if !push(&mut out, format!("{line}\n")) {
            break;
        }
    }
    let mut playlist_tracks_total = 0usize;
    'playlists: for (name, paths) in state.playlists.iter().take(MAX_PLAYLISTS) {
        if !push(&mut out, format!("playlist\t{}\n", esc(name))) {
            break;
        }
        for path in paths {
            if playlist_tracks_total >= MAX_PLAYLIST_TRACKS_TOTAL {
                break 'playlists;
            }
            if !push(&mut out, format!("track\t{}\n", path_str(path))) {
                break 'playlists;
            }
            playlist_tracks_total += 1;
        }
    }
    debug_assert!(out.len() <= cap);
    out
}

/// Record keys this build writes; anything else in a state
/// file is a future build's line and is preserved verbatim.
const KNOWN_KEYS: &[&str] = &[
    "volume", "muted", "shuffle", "repeat", "position", "current", "queue", "recent", "playlist",
    "track", "setting", "bookmark",
];

/// Parse a state file strictly (see module docs): unknown
/// lines are preserved, malformed known lines fail the load
/// so the caller disables saving and the original file is
/// never clobbered by a half-applied empty session. Entry
/// caps still drop excess entries (first wins) rather than
/// failing, matching the serialize-side caps.
pub fn deserialize(text: &str) -> Result<MediaState, String> {
    if text.contains('\0') {
        return Err("corrupt state file: NUL byte".into());
    }
    let mut lines = text.lines();
    match lines.next() {
        Some(h) if h == STATE_HEADER => {}
        _ => return Err("not a crabby-media state file".into()),
    }
    let mut state = MediaState::default();
    let mut playlist_tracks_total = 0usize;
    // Whether the most recent `playlist` line was accepted;
    // tracks under a dropped (over-cap) playlist are dropped
    // too, never appended to the previous accepted playlist.
    let mut current_playlist_accepted = false;
    let mut seen_playlist = false;
    let mut seen_scalars: Vec<&str> = Vec::new();
    for (idx, line) in lines.enumerate() {
        let lineno = idx + 2;
        let corrupt = |what: &str| format!("corrupt state file: line {lineno}: {what}");
        if line.is_empty() {
            return Err(corrupt("blank line"));
        }
        let mut parts = line.split('\t');
        let key = parts.next().unwrap_or("");
        // Exact field count for known records: names/paths are
        // escaped, so a stray tab is corruption, not data.
        let fields: Vec<&str> = parts.collect();
        let exact = |n: usize| -> Result<&Vec<&str>, String> {
            if fields.len() == n {
                Ok(&fields)
            } else {
                Err(corrupt("wrong field count"))
            }
        };
        let path_field = |raw: &str| -> Result<PathBuf, String> {
            let p = unesc(raw).ok_or_else(|| corrupt("invalid escape"))?;
            if p.is_empty() {
                return Err(corrupt("empty path"));
            }
            Ok(PathBuf::from(p))
        };
        match key {
            "volume" | "muted" | "shuffle" | "repeat" | "position" | "current" => {
                if seen_scalars.contains(&key) {
                    return Err(corrupt("duplicate scalar"));
                }
                seen_scalars.push(match key {
                    "volume" => "volume",
                    "muted" => "muted",
                    "shuffle" => "shuffle",
                    "repeat" => "repeat",
                    "position" => "position",
                    _ => "current",
                });
                let f = exact(1)?;
                match key {
                    "volume" => {
                        let v: f32 = f[0].parse().map_err(|_| corrupt("bad volume"))?;
                        if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                            return Err(corrupt("volume out of range"));
                        }
                        state.volume = v;
                    }
                    "muted" | "shuffle" => {
                        let v = match f[0] {
                            "0" => false,
                            "1" => true,
                            _ => return Err(corrupt("bad boolean")),
                        };
                        if key == "muted" {
                            state.muted = v;
                        } else {
                            state.shuffle = v;
                        }
                    }
                    "repeat" => {
                        state.repeat = match f[0] {
                            "off" => RepeatMode::Off,
                            "all" => RepeatMode::All,
                            "one" => RepeatMode::One,
                            _ => return Err(corrupt("bad repeat mode")),
                        }
                    }
                    "position" => {
                        let v: f64 = f[0].parse().map_err(|_| corrupt("bad position"))?;
                        if !v.is_finite() || v < 0.0 {
                            return Err(corrupt("position out of range"));
                        }
                        state.position_secs = v;
                    }
                    _ => state.current = Some(path_field(f[0])?),
                }
            }
            "queue" => {
                let f = exact(1)?;
                let p = path_field(f[0])?;
                if state.queue.len() < MAX_QUEUE_ENTRIES {
                    state.queue.push(p);
                }
            }
            "recent" => {
                let f = exact(3)?;
                let ts: u64 = f[0].parse().map_err(|_| corrupt("bad recent timestamp"))?;
                let count: u32 = f[1].parse().map_err(|_| corrupt("bad recent count"))?;
                let p = path_field(f[2])?;
                if state.recent.len() < MAX_RECENT_ENTRIES {
                    state.recent.push((p, ts, count));
                }
            }
            "playlist" => {
                let f = exact(1)?;
                let name = unesc(f[0]).ok_or_else(|| corrupt("invalid escape"))?;
                seen_playlist = true;
                current_playlist_accepted = state.playlists.len() < MAX_PLAYLISTS;
                if current_playlist_accepted {
                    state.playlists.push((name, Vec::new()));
                }
            }
            "track" => {
                let f = exact(1)?;
                let p = path_field(f[0])?;
                if !seen_playlist {
                    return Err(corrupt("track before any playlist"));
                }
                if current_playlist_accepted && playlist_tracks_total < MAX_PLAYLIST_TRACKS_TOTAL {
                    if let Some((_, paths)) = state.playlists.last_mut() {
                        paths.push(p);
                        playlist_tracks_total += 1;
                    }
                }
            }
            "setting" => {
                let f = exact(2)?;
                if MediaSettings::is_known_key(f[0]) {
                    let v = unesc(f[1]).ok_or_else(|| corrupt("invalid escape"))?;
                    state
                        .settings
                        .apply_pair(f[0], &v)
                        .map_err(|_| corrupt("invalid setting value"))?;
                } else if state.unknown_lines.len() < MAX_UNKNOWN_LINES {
                    // A newer build's setting: preserve verbatim.
                    state.unknown_lines.push(line.to_string());
                }
            }
            "bookmark" => {
                let f = exact(3)?;
                let pos: f64 = f[0].parse().map_err(|_| corrupt("bad bookmark position"))?;
                if !pos.is_finite() || pos < 0.0 {
                    return Err(corrupt("bookmark position out of range"));
                }
                let label = unesc(f[1]).ok_or_else(|| corrupt("invalid escape"))?;
                let p = path_field(f[2])?;
                if state.bookmarks.len() < MAX_BOOKMARKS {
                    state.bookmarks.push((p, pos, label));
                }
            }
            _ => {
                if state.unknown_lines.len() < MAX_UNKNOWN_LINES {
                    state.unknown_lines.push(line.to_string());
                }
            }
        }
    }
    state.settings = state.settings.clone().validated();
    Ok(state)
}

/// Write `bytes` to `path` atomically, porting the
/// CrabbyFiles PDF `atomic_write` pattern: a sibling temp
/// file under an unpredictable name (pid + wall-clock nanos
/// + monotonic counter, retried on collision) created with
/// `create_new` and mode 0600 on Unix, synced, then renamed
/// over the destination, then the parent directory synced.
/// A predictable temp name opened with truncate would follow
/// a planted temp symlink and write through it; rename
/// replaces a symlinked destination itself instead of
/// following it. A crash mid-write leaves the previous file
/// intact instead of a truncated one.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut last_err = None;
    for _ in 0..16 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = path.as_os_str().to_os_string();
        tmp_name.push(format!(".tmp-{}-{nanos}-{seq}", std::process::id()));
        let tmp = PathBuf::from(tmp_name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = match options.open(&tmp) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                last_err = Some(e);
                continue;
            }
            Err(e) => return Err(e),
        };
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, path)?;
            // Sync the parent directory so the rename itself
            // is durable. Unix only: opening a directory as a
            // File is not portable to Windows.
            #[cfg(unix)]
            {
                let parent = match path.parent() {
                    Some(p) if !p.as_os_str().is_empty() => p,
                    _ => Path::new("."),
                };
                std::fs::File::open(parent)?.sync_all()?;
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        return result;
    }
    Err(last_err.unwrap_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::AlreadyExists, "temp name collision")
    }))
}

/// Atomic save of the session state (see [`atomic_write`]).
pub fn save(state: &MediaState, path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    atomic_write(path, serialize(state).as_bytes())
}

/// Outcome of [`save_after_load`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved,
    /// The state file was unreadable at startup, so the save
    /// was refused and the original file left byte-identical
    /// for manual recovery instead of being clobbered by a
    /// fresh empty session.
    SkippedLoadFailed,
}

/// Save unless the startup load failed. Callers remember the
/// load-failed flag for the whole session (including the
/// exit save) and surface [`SaveOutcome::SkippedLoadFailed`]
/// honestly in the UI.
pub fn save_after_load(
    state: &MediaState,
    path: &Path,
    load_failed: bool,
) -> std::io::Result<SaveOutcome> {
    if load_failed {
        return Ok(SaveOutcome::SkippedLoadFailed);
    }
    save(state, path)?;
    Ok(SaveOutcome::Saved)
}

/// Load the state file, capped at [`MAX_STATE_BYTES`] and
/// refusing non-regular files.
pub fn load(path: &Path) -> Result<MediaState, String> {
    let text =
        crate::bounded::read_text_capped(path, MAX_STATE_BYTES).map_err(|e| e.to_string())?;
    deserialize(&text)
}

/// Default state path: `$CRABBY_MEDIA_STATE`, else
/// `$XDG_DATA_HOME/crabby-media/state.txt`, else
/// `~/.local/share/crabby-media/state.txt` (Windows/macOS fall back
/// to the same home-relative layout; no platform crates).
pub fn default_state_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("CRABBY_MEDIA_STATE") {
        return Some(PathBuf::from(p));
    }
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return Some(PathBuf::from(dir).join("crabby-media/state.txt"));
    }
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".local/share/crabby-media/state.txt"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::Track;

    fn library_with(paths: &[&str]) -> (Library, Vec<u64>) {
        let mut lib = Library::new();
        let ids = paths
            .iter()
            .map(|p| {
                let mut t = Track::from_path(0, PathBuf::from(p), 1).unwrap();
                t.duration_secs = Some(300.0);
                lib.insert(t)
            })
            .collect();
        (lib, ids)
    }

    #[test]
    fn round_trip_escapes_and_values() {
        let state = MediaState {
            volume: 0.35,
            muted: true,
            shuffle: true,
            repeat: RepeatMode::One,
            playlists: vec![(
                "Late\tNight\nMix".into(),
                vec![PathBuf::from("/m/a\\b.mp3"), PathBuf::from("/m/c.mp3")],
            )],
            recent: vec![(PathBuf::from("/m/c.mp3"), 1_700_000_000, 7)],
            queue: vec![PathBuf::from("/m/a\\b.mp3"), PathBuf::from("/m/c.mp3")],
            current: Some(PathBuf::from("/m/c.mp3")),
            position_secs: 42.5,
            settings: {
                let mut s = MediaSettings::default();
                s.apply_pair("playback_speed", "1.25").unwrap();
                s.apply_pair("eq_preset", "jazz").unwrap();
                s
            },
            bookmarks: vec![(PathBuf::from("/m/c.mp3"), 12.5, "chorus\ttab".into())],
            unknown_lines: Vec::new(),
        };
        let back = deserialize(&serialize(&state)).unwrap();
        assert_eq!(back, state);
        assert!(deserialize("hello\nvolume\t0.5\n").is_err());
        // Unknown future lines are preserved verbatim, not
        // fatal and not dropped.
        let mut text = serialize(&state);
        text.push_str("future-thing\txyz\n");
        text.push_str("setting\tfuture_key\t1\n");
        let back = deserialize(&text).unwrap();
        assert_eq!(
            back.unknown_lines,
            vec!["future-thing\txyz", "setting\tfuture_key\t1"]
        );
        assert_eq!(deserialize(&serialize(&back)).unwrap(), back);
    }

    #[test]
    fn capture_apply_restores_paused_and_counts_drops() {
        let (lib, ids) = library_with(&["/m/a.mp3", "/m/b.mp3"]);
        let mut playlists = vec![Playlist::new("Mix")];
        playlists[0].add(ids[0], false);
        playlists[0].add(ids[1], false);
        let mut recent = RecentlyPlayed::default();
        recent.record(ids[1], 100);
        recent.record(ids[1], 200);
        let mut player = Player::new(7);
        player.set_volume(0.4);
        player.play_queue(&lib, ids.clone(), 1, &mut recent, 300);
        player.seek(&lib, 61.0);
        let state = capture(&lib, &playlists, &recent, &player);

        // Restore into a library missing b.mp3: drops are counted.
        let (lib2, ids2) = library_with(&["/m/a.mp3"]);
        let (mut pl2, mut rec2, mut player2) =
            (Vec::new(), RecentlyPlayed::default(), Player::new(9));
        let report = apply(&state, &lib2, &mut pl2, &mut rec2, &mut player2);
        assert_eq!(report.playlist_tracks_dropped, 1);
        assert_eq!(report.queue_dropped, 1);
        assert_eq!(pl2[0].track_ids, vec![ids2[0]]);
        assert_eq!(player2.volume, 0.4);
        // Current was b.mp3 (dropped): queue restores paused.
        assert_eq!(player2.state, crate::player::PlaybackState::Paused);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("crabby-media-persist-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn corrupt_known_lines_fail_load_instead_of_half_applying() {
        // Leap-5 strictness: a structurally invalid file must
        // fail load (caller disables saving, original kept),
        // never load as a near-empty session.
        for bad in [
            "volume\tNaN",
            "volume\tinf",
            "volume\t2.5",
            "volume\tloud",
            "volume",
            "volume\t0.5\textra",
            "muted\tyes",
            "repeat\tsometimes",
            "position\t-3",
            "position\tNaN",
            "queue\t",
            "queue\t/m/bad\\q.mp3",
            "recent\tx\t1\t/m/a.mp3",
            "track\t/m/a.mp3",
            "setting\tplayback_speed\tfast",
            "bookmark\t-1\tlabel\t/m/a.mp3",
            "",
        ] {
            let text = format!("{STATE_HEADER}\n{bad}\n");
            assert!(deserialize(&text).is_err(), "accepted {bad:?}");
        }
        // Duplicate scalar.
        let text = format!("{STATE_HEADER}\nvolume\t0.5\nvolume\t0.6\n");
        assert!(deserialize(&text).is_err());
        // Header must be exact; NUL anywhere is corruption.
        assert!(deserialize(&format!("{STATE_HEADER} \n")).is_err());
        assert!(deserialize(&format!("{STATE_HEADER}\nvolume\t0.5\0\n")).is_err());
        // Serializing a poisoned in-memory state stays safe.
        let poisoned = MediaState {
            volume: f32::NAN,
            position_secs: f64::INFINITY,
            ..MediaState::default()
        };
        let back = deserialize(&serialize(&poisoned)).unwrap();
        assert_eq!(back.volume, DEFAULT_VOLUME);
        assert_eq!(back.position_secs, 0.0);
    }

    #[test]
    fn deserialize_caps_flooded_entries() {
        let mut text = String::from(STATE_HEADER);
        text.push('\n');
        for i in 0..(MAX_QUEUE_ENTRIES + 5) {
            text.push_str(&format!("queue\t/m/q{i}.mp3\n"));
        }
        for i in 0..(MAX_RECENT_ENTRIES + 5) {
            text.push_str(&format!("recent\t{i}\t1\t/m/r{i}.mp3\n"));
        }
        for i in 0..(MAX_PLAYLISTS + 3) {
            text.push_str(&format!("playlist\tP{i}\ntrack\t/m/p{i}.mp3\n"));
        }
        let state = deserialize(&text).unwrap();
        assert_eq!(state.queue.len(), MAX_QUEUE_ENTRIES);
        assert_eq!(state.recent.len(), MAX_RECENT_ENTRIES);
        assert_eq!(state.playlists.len(), MAX_PLAYLISTS);
        // Tracks under dropped playlists are not appended to
        // the last accepted playlist.
        assert_eq!(state.playlists.last().unwrap().1.len(), 1);

        // Total playlist-track cap across playlists.
        let mut text = String::from(STATE_HEADER);
        text.push_str("\nplaylist\tBig\n");
        for i in 0..(MAX_PLAYLIST_TRACKS_TOTAL + 5) {
            text.push_str(&format!("track\t/m/t{i}.mp3\n"));
        }
        let state = deserialize(&text).unwrap();
        assert_eq!(state.playlists[0].1.len(), MAX_PLAYLIST_TRACKS_TOTAL);
    }

    #[test]
    fn load_rejects_oversized_state_file() {
        let dir = temp_dir("oversized");
        let path = dir.join("state.txt");
        // Sparse file one byte over the 4 MiB cap.
        let f = std::fs::File::create(&path).unwrap();
        f.set_len(MAX_STATE_BYTES + 1).unwrap();
        drop(f);
        let err = load(&path).unwrap_err();
        assert!(err.contains("too large"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_state_is_not_clobbered_after_failed_load() {
        let dir = temp_dir("corrupt");
        let path = dir.join("state.txt");
        let corrupt = b"\x00\xff not a state file {{{";
        std::fs::write(&path, corrupt).unwrap();
        assert!(load(&path).is_err());
        // The exit/debounced save with the load-failed flag
        // set refuses and leaves the file byte-identical.
        let outcome = save_after_load(&MediaState::default(), &path, true).unwrap();
        assert_eq!(outcome, SaveOutcome::SkippedLoadFailed);
        assert_eq!(std::fs::read(&path).unwrap(), corrupt);
        // Without the flag the same save goes through.
        let outcome = save_after_load(&MediaState::default(), &path, false).unwrap();
        assert_eq!(outcome, SaveOutcome::Saved);
        assert_eq!(load(&path).unwrap(), MediaState::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_save_never_follows_tmp_or_dest_symlinks_and_is_0600() {
        use std::os::unix::fs::{symlink, PermissionsExt as _};
        let dir = temp_dir("symlinks");
        let victim = dir.join("victim.txt");
        std::fs::write(&victim, b"original").unwrap();

        // Planted symlink at the old predictable temp name:
        // the unpredictable create_new temp must not write
        // through it.
        let path = dir.join("state.txt");
        symlink(&victim, path.with_extension("tmp")).unwrap();
        save(&MediaState::default(), &path).unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"original");
        assert_eq!(load(&path).unwrap(), MediaState::default());
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "state file mode {mode:o}");

        // Symlinked destination: rename replaces the link
        // itself, the target is untouched.
        let dest = dir.join("linked-state.txt");
        symlink(&victim, &dest).unwrap();
        save(&MediaState::default(), &dest).unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"original");
        assert!(!std::fs::symlink_metadata(&dest)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(load(&dest).unwrap(), MediaState::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_load_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("crabby-media-state-{}", std::process::id()));
        let path = dir.join("state.txt");
        let state = MediaState {
            volume: 0.25,
            ..MediaState::default()
        };
        save(&state, &path).unwrap();
        assert_eq!(load(&path).unwrap(), state);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn serialize_never_exceeds_load_caps() {
        // Entry caps: more entries than deserialize accepts.
        let mut state = MediaState {
            queue: (0..MAX_QUEUE_ENTRIES + 50)
                .map(|i| PathBuf::from(format!("/music/q{i}.flac")))
                .collect(),
            recent: (0..MAX_RECENT_ENTRIES + 50)
                .map(|i| (PathBuf::from(format!("/music/r{i}.flac")), i as u64, 1))
                .collect(),
            playlists: (0..MAX_PLAYLISTS + 10)
                .map(|i| (format!("pl{i}"), vec![PathBuf::from("/music/a.flac")]))
                .collect(),
            ..MediaState::default()
        };
        let text = serialize(&state);
        assert!(text.len() as u64 <= MAX_STATE_BYTES);
        let back = deserialize(&text).unwrap();
        assert_eq!(back.queue.len(), MAX_QUEUE_ENTRIES);
        assert_eq!(back.recent.len(), MAX_RECENT_ENTRIES);
        assert_eq!(back.playlists.len(), MAX_PLAYLISTS);
        // Byte cap: individually huge paths/names must drop
        // whole lines, never truncate mid-line or exceed the
        // load cap, and scalars must survive.
        let huge = "x".repeat(1024 * 1024);
        state.queue = (0..16)
            .map(|i| PathBuf::from(format!("/music/{huge}{i}.flac")))
            .collect();
        state.recent.clear();
        state.playlists = vec![(huge.clone(), vec![PathBuf::from("/music/a.flac")])];
        state.current = Some(PathBuf::from(format!("/music/{huge}.flac")));
        let text = serialize(&state);
        assert!(text.len() as u64 <= MAX_STATE_BYTES, "{}", text.len());
        let back = deserialize(&text).unwrap();
        assert!(back.queue.len() < 16);
        assert!(back
            .queue
            .iter()
            .all(|p| p.to_string_lossy().ends_with(".flac")));
        // Playlist-track total cap across playlists.
        state.queue.clear();
        state.current = None;
        state.playlists = vec![
            (
                "a".into(),
                (0..60_000)
                    .map(|i| PathBuf::from(format!("/m/{i}.flac")))
                    .collect(),
            ),
            (
                "b".into(),
                (0..60_000)
                    .map(|i| PathBuf::from(format!("/m/{i}.flac")))
                    .collect(),
            ),
        ];
        let back = deserialize(&serialize(&state)).unwrap();
        let total: usize = back.playlists.iter().map(|(_, p)| p.len()).sum();
        assert_eq!(total, MAX_PLAYLIST_TRACKS_TOTAL);
    }
}
