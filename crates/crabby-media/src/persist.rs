//! Local session persistence for Crabby Media: playlists, recently
//! played (with counts), queue + position, volume/mute, shuffle and
//! repeat survive restarts. Tracks are referenced by path because
//! library ids are only stable within one scan; entries whose files
//! are not in the current library are dropped on restore and counted
//! so the UI can say so honestly instead of silently losing them.
//!
//! Format is a small line-based text file (no new dependencies):
//! tab-separated fields, `\t`/`\n`/`\\` escaped in names and paths.
//! Saving is atomic (write `.tmp`, rename), like Crabby Notes.
//! Nothing here touches the network; the file is local-only.

use std::path::{Path, PathBuf};

use crate::library::Library;
use crate::player::{Player, RepeatMode};
use crate::playlist::{Playlist, RecentlyPlayed};

pub const STATE_HEADER: &str = "crabby-media-state v1";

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
}

impl Default for MediaState {
    fn default() -> Self {
        Self {
            volume: 0.8,
            muted: false,
            shuffle: false,
            repeat: RepeatMode::Off,
            playlists: Vec::new(),
            recent: Vec::new(),
            queue: Vec::new(),
            current: None,
            position_secs: 0.0,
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
        playlists: playlists
            .iter()
            .map(|pl| {
                (
                    pl.name.clone(),
                    pl.track_ids.iter().filter_map(|id| path_of(*id)).collect(),
                )
            })
            .collect(),
        recent: recent
            .entries()
            .iter()
            .filter_map(|(id, ts, count)| path_of(*id).map(|p| (p, *ts, *count)))
            .collect(),
        queue: player
            .queue_in_play_order()
            .iter()
            .filter_map(|id| path_of(*id))
            .collect(),
        current: player.current_id().and_then(path_of),
        position_secs: player.position_secs,
    }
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
    let id_of = |path: &Path| {
        library
            .tracks()
            .iter()
            .find(|t| t.path == path)
            .map(|t| t.id)
    };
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

fn unesc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn path_str(path: &Path) -> String {
    esc(&path.to_string_lossy())
}

pub fn serialize(state: &MediaState) -> String {
    let mut out = String::new();
    out.push_str(STATE_HEADER);
    out.push('\n');
    out.push_str(&format!("volume\t{:.4}\n", state.volume.clamp(0.0, 1.0)));
    out.push_str(&format!("muted\t{}\n", u8::from(state.muted)));
    out.push_str(&format!("shuffle\t{}\n", u8::from(state.shuffle)));
    out.push_str(&format!(
        "repeat\t{}\n",
        match state.repeat {
            RepeatMode::Off => "off",
            RepeatMode::All => "all",
            RepeatMode::One => "one",
        }
    ));
    out.push_str(&format!("position\t{:.3}\n", state.position_secs.max(0.0)));
    if let Some(current) = &state.current {
        out.push_str(&format!("current\t{}\n", path_str(current)));
    }
    for path in &state.queue {
        out.push_str(&format!("queue\t{}\n", path_str(path)));
    }
    for (path, ts, count) in &state.recent {
        out.push_str(&format!("recent\t{ts}\t{count}\t{}\n", path_str(path)));
    }
    for (name, paths) in &state.playlists {
        out.push_str(&format!("playlist\t{}\n", esc(name)));
        for path in paths {
            out.push_str(&format!("track\t{}\n", path_str(path)));
        }
    }
    out
}

/// Parse a state file. Unknown lines are ignored (forward
/// compatible); a wrong header is an error so a foreign file is
/// never half-applied.
pub fn deserialize(text: &str) -> Result<MediaState, String> {
    let mut lines = text.lines();
    match lines.next() {
        Some(h) if h.trim() == STATE_HEADER => {}
        _ => return Err("not a crabby-media state file".into()),
    }
    let mut state = MediaState::default();
    for line in lines {
        let mut parts = line.split('\t');
        let Some(key) = parts.next() else { continue };
        match key {
            "volume" => {
                if let Some(v) = parts.next().and_then(|v| v.parse::<f32>().ok()) {
                    state.volume = v.clamp(0.0, 1.0);
                }
            }
            "muted" => state.muted = parts.next() == Some("1"),
            "shuffle" => state.shuffle = parts.next() == Some("1"),
            "repeat" => {
                state.repeat = match parts.next() {
                    Some("all") => RepeatMode::All,
                    Some("one") => RepeatMode::One,
                    _ => RepeatMode::Off,
                }
            }
            "position" => {
                if let Some(v) = parts.next().and_then(|v| v.parse::<f64>().ok()) {
                    state.position_secs = v.max(0.0);
                }
            }
            "current" => {
                if let Some(p) = parts.next() {
                    state.current = Some(PathBuf::from(unesc(p)));
                }
            }
            "queue" => {
                if let Some(p) = parts.next() {
                    state.queue.push(PathBuf::from(unesc(p)));
                }
            }
            "recent" => {
                let ts = parts.next().and_then(|v| v.parse::<u64>().ok());
                let count = parts.next().and_then(|v| v.parse::<u32>().ok());
                if let (Some(ts), Some(count), Some(p)) = (ts, count, parts.next()) {
                    state.recent.push((PathBuf::from(unesc(p)), ts, count));
                }
            }
            "playlist" => {
                let name = parts.next().map(unesc).unwrap_or_default();
                state.playlists.push((name, Vec::new()));
            }
            "track" => {
                if let (Some((_, paths)), Some(p)) = (state.playlists.last_mut(), parts.next()) {
                    paths.push(PathBuf::from(unesc(p)));
                }
            }
            _ => {}
        }
    }
    Ok(state)
}

/// Atomic save: write `<path>.tmp`, rename over `<path>`.
pub fn save(state: &MediaState, path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serialize(state))?;
    std::fs::rename(&tmp, path)
}

pub fn load(path: &Path) -> Result<MediaState, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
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
        };
        let back = deserialize(&serialize(&state)).unwrap();
        assert_eq!(back, state);
        assert!(deserialize("hello\nvolume\t0.5\n").is_err());
        // Unknown future lines are ignored, not fatal.
        let mut text = serialize(&state);
        text.push_str("future-thing\txyz\n");
        assert_eq!(deserialize(&text).unwrap(), state);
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
}
