//! Semantic agent API: a UI-free facade over the library/player
//! for agents and automation, following the suite pattern
//! (crabby-paint / crabby-clipboard): explicit permissions,
//! confirmation for destructive control actions, and an audit
//! entry for every control attempt.
//!
//! Privacy/safety shape:
//! - Default is read-only. Track views omit filesystem paths
//!   (title/artist/album only), so a read grant does not leak the
//!   user's folder layout.
//! - Scanning new folders reads arbitrary filesystem roots, so it
//!   needs its own `can_scan` grant on top of control +
//!   confirmation, and is audited with the roots named.
//! - There is no file-deletion verb at all: `remove_from_library`
//!   only drops the in-memory catalog entry; the media file on
//!   disk is never touched by this facade.
//! - Every control attempt is audited, success or refusal
//!   (including validation failures); the audit log is capped
//!   ([`MAX_AUDIT_ENTRIES`], oldest dropped and counted via
//!   [`AgentApi::audit_dropped`]) and details are sanitized
//!   (control chars stripped, length capped) so a crafted
//!   playlist name/setting value cannot inject log lines.
//! - Read verbs report truncation: `search_page`/`queue_page`
//!   return the total match count alongside the clamped page.
//!
//! Library facade only, not a network service / MCP endpoint;
//! see README. A future MCP transport must authenticate the
//! caller and map tools onto these methods, not bypass them.

use std::path::PathBuf;

use crate::library::{Library, Query, ScanOptions, ScanReport};
use crate::player::Player;
use crate::playlist::{Playlist, RecentlyPlayed};
use crate::playlist_io::{
    export_m3u, export_pls, export_xspf, parse_playlist, playlist_from_import, resolve_import,
    PlaylistFormat,
};

/// Audit log cap; oldest entries drop past this.
pub const MAX_AUDIT_ENTRIES: usize = 4096;
/// Per-call page cap for search/queue reads.
pub const MAX_PAGE: usize = 500;
/// Search text cap (chars); longer queries are truncated.
pub const MAX_QUERY_CHARS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    pub can_read: bool,
    pub can_control: bool,
    /// Scan new filesystem roots into the library. Separate from
    /// control because it reads paths the user never added.
    pub can_scan: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: true,
            can_control: false,
            can_scan: false,
            require_confirmation: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuditEntry {
    pub at_unix: i64,
    pub action: String,
    pub detail: String,
    pub ok: bool,
    pub undo_note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub allowed: bool,
    pub requires_confirmation: bool,
    pub reason: String,
}

/// What an agent sees of a track: no filesystem path.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackView {
    pub id: u64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub kind: String,
    pub duration_secs: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerInfo {
    pub state: String,
    pub current_id: Option<u64>,
    pub queue_len: usize,
    pub position_secs: f64,
    pub volume: f32,
    pub muted: bool,
}

pub struct AgentApi {
    pub library: Library,
    pub player: Player,
    pub playlists: Vec<Playlist>,
    pub recent: RecentlyPlayed,
    /// (track id, position secs, label) bookmarks.
    pub bookmarks: Vec<(u64, f64, String)>,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
    audit_dropped: usize,
}

impl AgentApi {
    pub fn new(library: Library, permissions: AgentPermissions) -> Self {
        Self {
            library,
            player: Player::default(),
            playlists: Vec::new(),
            recent: RecentlyPlayed::new(50),
            bookmarks: Vec::new(),
            permissions,
            audit: Vec::new(),
            audit_dropped: 0,
        }
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool, undo: &str) {
        // Sanitize caller-influenced detail (playlist names,
        // setting values, scan roots): no control chars, no
        // unbounded length in the audit trail.
        let detail: String = detail
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(200)
            .collect();
        if self.audit.len() >= MAX_AUDIT_ENTRIES {
            self.audit.remove(0);
            self.audit_dropped += 1;
        }
        self.audit.push(AuditEntry {
            at_unix: now,
            action: action.to_string(),
            detail,
            ok,
            undo_note: undo.to_string(),
        });
    }

    /// Audit entries dropped past [`MAX_AUDIT_ENTRIES`].
    pub fn audit_dropped(&self) -> usize {
        self.audit_dropped
    }

    fn view(t: &crate::track::Track) -> TrackView {
        TrackView {
            id: t.id,
            title: t.title.clone(),
            artist: t.display_artist().to_string(),
            album: t.display_album().to_string(),
            kind: t.kind.label().to_string(),
            duration_secs: t.duration_secs,
        }
    }

    /// Search the catalog. `limit` is clamped to 1..=500 so a
    /// caller cannot pull the whole library in one call.
    pub fn search(&self, text: &str, limit: usize) -> Result<Vec<TrackView>, String> {
        Ok(self.search_page(text, limit)?.0)
    }

    /// Like [`Self::search`], plus the total match count so
    /// truncation by the page cap is reported, not silent.
    /// Returns `(page, total_matches)`.
    pub fn search_page(&self, text: &str, limit: usize) -> Result<(Vec<TrackView>, usize), String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the library".into());
        }
        let text: String = text.chars().take(MAX_QUERY_CHARS).collect();
        let hits = self.library.search(&Query::text(text));
        let total = hits.len();
        Ok((
            hits.into_iter()
                .take(limit.clamp(1, MAX_PAGE))
                .map(Self::view)
                .collect(),
            total,
        ))
    }

    pub fn player_info(&self) -> Result<PlayerInfo, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the player".into());
        }
        Ok(PlayerInfo {
            state: format!("{:?}", self.player.state),
            current_id: self.player.current_id(),
            queue_len: self.player.queue.len(),
            position_secs: self.player.position_secs,
            volume: self.player.volume,
            muted: self.player.muted,
        })
    }

    /// Import M3U/PLS text as a new playlist, resolved against
    /// the library. Missing/remote entries are reported, never
    /// fetched or faked. Control + confirmation (adds state).
    pub fn import_playlist(
        &mut self,
        name: &str,
        text: &str,
        format: PlaylistFormat,
        base_dir: &std::path::Path,
        confirmed: bool,
        now: i64,
    ) -> Result<String, String> {
        self.gate("import_playlist", confirmed, now)?;
        let parsed = parse_playlist(text, format);
        let report = resolve_import(&parsed, base_dir, &self.library);
        let playlist = playlist_from_import(name, &parsed, &report);
        let summary = format!("{}: {}", playlist.name, report.summary());
        self.playlists.push(playlist);
        self.log(
            now,
            "import_playlist",
            summary.clone(),
            true,
            "delete the playlist to undo",
        );
        Ok(summary)
    }

    /// Export a playlist as M3U8/PLS/XSPF text. The text contains
    /// filesystem paths, so this is a control verb (audited),
    /// not a read verb: read grants never leak folder layout.
    pub fn export_playlist(
        &mut self,
        name: &str,
        format: PlaylistFormat,
        now: i64,
    ) -> Result<String, String> {
        self.gate_control("export_playlist", now)?;
        let playlist = self
            .playlists
            .iter()
            .find(|p| p.name == name)
            .ok_or_else(|| format!("no playlist named {name:?}"))?
            .clone();
        let report = match format {
            PlaylistFormat::M3u => export_m3u(&playlist, &self.library, None),
            PlaylistFormat::Pls => export_pls(&playlist, &self.library, None),
            PlaylistFormat::Xspf => export_xspf(&playlist, &self.library, None),
        };
        self.log(
            now,
            "export_playlist",
            format!(
                "{name}: {} tracks exported with paths{}",
                report.written,
                report.loss_summary()
            ),
            true,
            "paths were disclosed to the agent",
        );
        Ok(report.text)
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let read_reason = if self.permissions.can_read {
            "allowed".to_string()
        } else {
            "permission denied: agent may not read".to_string()
        };
        let control_reason = if !self.permissions.can_control {
            "permission denied: agent has read-only access".to_string()
        } else if self.permissions.require_confirmation {
            "allowed with explicit confirmation".to_string()
        } else {
            "allowed".to_string()
        };
        let mk = |name, description, allowed, confirmation, reason: String| ActionInfo {
            name,
            description,
            allowed,
            requires_confirmation: confirmation,
            reason,
        };
        vec![
            mk(
                "search",
                "Search catalog (no paths)",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "player_info",
                "Playback state",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "queue",
                "Up-next queue (no paths)",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "play",
                "Play a track by id",
                self.permissions.can_control,
                false,
                control_reason.clone(),
            ),
            mk(
                "pause",
                "Pause playback",
                self.permissions.can_control,
                false,
                control_reason.clone(),
            ),
            mk(
                "next",
                "Skip to next track",
                self.permissions.can_control,
                false,
                control_reason.clone(),
            ),
            mk(
                "previous",
                "Back to previous track",
                self.permissions.can_control,
                false,
                control_reason.clone(),
            ),
            mk(
                "enqueue",
                "Add a track to the queue",
                self.permissions.can_control,
                false,
                control_reason.clone(),
            ),
            mk(
                "clear_queue",
                "Stop and clear the queue",
                self.permissions.can_control,
                self.permissions.require_confirmation,
                control_reason.clone(),
            ),
            mk(
                "clear_playlist",
                "Empty a playlist by name",
                self.permissions.can_control,
                self.permissions.require_confirmation,
                control_reason.clone(),
            ),
            mk(
                "remove_from_library",
                "Drop a catalog entry (file untouched)",
                self.permissions.can_control,
                self.permissions.require_confirmation,
                control_reason.clone(),
            ),
            mk(
                "settings",
                "Read media settings (speed/EQ/crossfade/normalize/sleep/subtitles)",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "set_setting",
                "Set one media setting by key=value (validated)",
                self.permissions.can_control,
                false,
                control_reason.clone(),
            ),
            mk(
                "ab_loop",
                "Set or clear the A-B loop on the current track",
                self.permissions.can_control,
                false,
                control_reason.clone(),
            ),
            mk(
                "bookmark",
                "Add a bookmark at a position on a track; returns all bookmarks",
                self.permissions.can_control,
                false,
                control_reason.clone(),
            ),
            mk(
                "import_playlist",
                "Import M3U/PLS text as a playlist (missing/remote reported)",
                self.permissions.can_control,
                self.permissions.require_confirmation,
                control_reason.clone(),
            ),
            mk(
                "export_playlist",
                "Export a playlist as M3U8/PLS text (contains paths, audited)",
                self.permissions.can_control,
                false,
                control_reason.clone(),
            ),
            mk(
                "scan",
                "Scan filesystem roots into the library",
                self.permissions.can_control && self.permissions.can_scan,
                self.permissions.require_confirmation,
                if !self.permissions.can_scan {
                    "permission denied: scanning needs can_scan".into()
                } else {
                    control_reason
                },
            ),
        ]
    }

    fn gate(&mut self, action: &str, confirmed: bool, now: i64) -> Result<(), String> {
        if !self.permissions.can_control {
            self.log(
                now,
                action,
                "refused: read-only".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent has read-only access".into());
        }
        if self.permissions.require_confirmation && !confirmed {
            self.log(
                now,
                action,
                "refused: confirmation required".into(),
                false,
                "no state changed",
            );
            return Err("confirmation required for this action".into());
        }
        Ok(())
    }

    fn gate_control(&mut self, action: &str, now: i64) -> Result<(), String> {
        if !self.permissions.can_control {
            self.log(
                now,
                action,
                "refused: read-only".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent has read-only access".into());
        }
        Ok(())
    }

    pub fn play(&mut self, id: u64, now: i64) -> Result<(), String> {
        self.gate_control("play", now)?;
        if self.library.get(id).is_none() {
            self.log(
                now,
                "play",
                format!("no track {id}"),
                false,
                "no state changed",
            );
            return Err(format!("no track with id {id}"));
        }
        let all: Vec<u64> = self.library.tracks().iter().map(|t| t.id).collect();
        let pos = all.iter().position(|t| *t == id).unwrap_or(0);
        // Window the queue at the persistence cap so playing
        // from a huge library cannot build an unbounded queue
        // (the chosen track is always inside the window).
        let cap = crate::persist::MAX_QUEUE_ENTRIES;
        let begin = pos
            .saturating_sub(cap / 2)
            .min(all.len().saturating_sub(cap.min(all.len())));
        let ids: Vec<u64> = all[begin..(begin + cap).min(all.len())].to_vec();
        let start = pos - begin;
        self.player.play_queue(
            &self.library,
            ids,
            start,
            &mut self.recent,
            now.max(0) as u64,
        );
        self.log(
            now,
            "play",
            format!("track {id}"),
            true,
            "pause/stop to undo",
        );
        Ok(())
    }

    pub fn pause(&mut self, now: i64) -> Result<(), String> {
        self.gate_control("pause", now)?;
        self.player.pause();
        self.log(now, "pause", "paused".into(), true, "resume to undo");
        Ok(())
    }

    /// Up-next queue as path-free views, in play order.
    /// `limit` is clamped to 1..=500 like `search`.
    pub fn queue(&self, limit: usize) -> Result<Vec<TrackView>, String> {
        Ok(self.queue_page(limit)?.0)
    }

    /// Like [`Self::queue`], plus the total up-next count so
    /// truncation by the page cap is reported, not silent.
    pub fn queue_page(&self, limit: usize) -> Result<(Vec<TrackView>, usize), String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read the queue".into());
        }
        let total = self.player.up_next_len();
        Ok((
            self.player
                .up_next(limit.clamp(1, MAX_PAGE))
                .into_iter()
                .filter_map(|id| self.library.get(id))
                .map(Self::view)
                .collect(),
            total,
        ))
    }

    pub fn next(&mut self, now: i64) -> Result<(), String> {
        self.gate_control("next", now)?;
        let moved = self
            .player
            .next(&self.library, &mut self.recent, now.max(0) as u64);
        self.log(
            now,
            "next",
            format!("current {:?}", self.player.current_id()),
            moved,
            "previous to undo",
        );
        if moved {
            Ok(())
        } else {
            Err("no next track".into())
        }
    }

    pub fn previous(&mut self, now: i64) -> Result<(), String> {
        self.gate_control("previous", now)?;
        self.player
            .previous(&self.library, &mut self.recent, now.max(0) as u64);
        self.log(
            now,
            "previous",
            format!("current {:?}", self.player.current_id()),
            true,
            "next to undo",
        );
        Ok(())
    }

    pub fn enqueue(&mut self, id: u64, play_next: bool, now: i64) -> Result<(), String> {
        self.gate_control("enqueue", now)?;
        if self.library.get(id).is_none() {
            self.log(
                now,
                "enqueue",
                format!("no track {id}"),
                false,
                "no state changed",
            );
            return Err(format!("no track with id {id}"));
        }
        if self.player.queue.len() >= crate::persist::MAX_QUEUE_ENTRIES {
            self.log(
                now,
                "enqueue",
                "queue cap reached".into(),
                false,
                "no state changed",
            );
            return Err("queue cap reached".into());
        }
        self.player.enqueue(id, play_next);
        self.log(
            now,
            "enqueue",
            format!("track {id}"),
            true,
            "clear_queue to undo",
        );
        Ok(())
    }

    pub fn clear_queue(&mut self, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("clear_queue", confirmed, now)?;
        let n = self.player.queue.len();
        self.player.clear_queue();
        self.log(
            now,
            "clear_queue",
            format!("cleared {n} queued"),
            true,
            "queue cannot be restored",
        );
        Ok(())
    }

    pub fn clear_playlist(
        &mut self,
        name: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<usize, String> {
        self.gate("clear_playlist", confirmed, now)?;
        match self.playlists.iter_mut().find(|p| p.name == name) {
            Some(p) => {
                let n = p.track_ids.len();
                p.clear();
                self.log(
                    now,
                    "clear_playlist",
                    format!("{name:?}: removed {n}"),
                    true,
                    "entries cannot be restored",
                );
                Ok(n)
            }
            None => {
                self.log(
                    now,
                    "clear_playlist",
                    format!("no playlist {name:?}"),
                    false,
                    "no state changed",
                );
                Err(format!("no playlist named {name:?}"))
            }
        }
    }

    /// Drop a catalog entry. The media file itself is never
    /// deleted or moved by this facade.
    pub fn remove_from_library(
        &mut self,
        id: u64,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("remove_from_library", confirmed, now)?;
        if self.library.remove(id) {
            self.log(
                now,
                "remove_from_library",
                format!("track {id}"),
                true,
                "re-scan the folder to restore the entry; file was not touched",
            );
            Ok(())
        } else {
            self.log(
                now,
                "remove_from_library",
                format!("no track {id}"),
                false,
                "no state changed",
            );
            Err(format!("no track with id {id}"))
        }
    }

    /// Scan roots into the library. Needs `can_scan` in addition
    /// to control + confirmation: this reads filesystem paths the
    /// user never added to the library.
    pub fn scan(
        &mut self,
        roots: &[PathBuf],
        confirmed: bool,
        now: i64,
    ) -> Result<ScanReport, String> {
        self.gate("scan", confirmed, now)?;
        if !self.permissions.can_scan {
            self.log(
                now,
                "scan",
                "refused: can_scan not granted".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: scanning needs can_scan".into());
        }
        if roots.is_empty() || roots.len() > 32 {
            self.log(
                now,
                "scan",
                format!("bad root count {}", roots.len()),
                false,
                "no state changed",
            );
            return Err("scan needs 1..=32 roots".into());
        }
        let report = self.library.scan(roots, &ScanOptions::default());
        let names: Vec<String> = roots.iter().map(|r| r.display().to_string()).collect();
        self.log(
            now,
            "scan",
            format!(
                "roots {names:?}: +{} audio +{} video, {} errors",
                report.audio, report.video, report.errors
            ),
            true,
            "remove_from_library / restart without the scan to undo",
        );
        Ok(report)
    }

    pub fn settings(&self) -> Result<Vec<(&'static str, String)>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read settings".into());
        }
        Ok(self.player.settings.to_pairs())
    }

    pub fn set_setting(&mut self, key: &str, value: &str, now: i64) -> Result<(), String> {
        self.gate_control("set_setting", now)?;
        let mut next = self.player.settings.clone();
        next.apply_pair(key, value).map_err(|e| {
            // apply_pair echoes key=value; cap it so a huge
            // caller string is not reflected unbounded.
            let e: String = e.chars().take(200).collect();
            self.log(now, "set_setting", e.clone(), false, "no state changed");
            e
        })?;
        self.player.apply_settings(&self.library, next);
        self.log(
            now,
            "set_setting",
            format!("{key}={value}"),
            true,
            "set_setting back to undo",
        );
        Ok(())
    }

    pub fn set_ab_loop(
        &mut self,
        a: Option<f64>,
        b: Option<f64>,
        now: i64,
    ) -> Result<bool, String> {
        self.gate_control("ab_loop", now)?;
        let set = self.player.set_ab_loop(a, b);
        self.log(
            now,
            "ab_loop",
            format!("{a:?}..{b:?} set={set}"),
            true,
            "ab_loop clear to undo",
        );
        Ok(set)
    }

    pub fn add_bookmark(
        &mut self,
        id: u64,
        position_secs: f64,
        label: &str,
        now: i64,
    ) -> Result<Vec<(u64, f64, String)>, String> {
        self.gate_control("bookmark", now)?;
        if self.library.get(id).is_none() {
            self.log(
                now,
                "bookmark",
                format!("no track {id}"),
                false,
                "no state changed",
            );
            return Err(format!("no track with id {id}"));
        }
        if !position_secs.is_finite() || position_secs < 0.0 {
            self.log(
                now,
                "bookmark",
                "bad position".into(),
                false,
                "no state changed",
            );
            return Err("bookmark position must be finite and >= 0".into());
        }
        if self.bookmarks.len() >= crate::persist::MAX_BOOKMARKS {
            self.log(
                now,
                "bookmark",
                "bookmark cap reached".into(),
                false,
                "no state changed",
            );
            return Err("bookmark cap reached".into());
        }
        let truncated = label.chars().count() > 200;
        let label: String = label.chars().take(200).collect();
        self.bookmarks.push((id, position_secs, label));
        self.log(
            now,
            "bookmark",
            format!(
                "track {id} at {position_secs:.1}s{}",
                if truncated {
                    " (label truncated to 200 chars)"
                } else {
                    ""
                }
            ),
            true,
            "bookmarks are additive",
        );
        Ok(self.bookmarks.clone())
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::demo_library;

    #[test]
    fn read_only_default_and_no_paths() {
        let (lib, playlists) = demo_library();
        let mut api = AgentApi::new(lib, AgentPermissions::default());
        api.playlists = playlists;
        let hits = api.search("miles", 10).unwrap();
        assert!(!hits.is_empty());
        // Views carry no path field at all; titles only.
        assert!(hits.iter().all(|h| !h.title.contains('/')));
        let id = hits[0].id;
        assert!(api.play(id, 100).is_err());
        assert!(api.remove_from_library(id, true, 101).is_err());
        assert!(api.scan(&[PathBuf::from("/tmp")], true, 102).is_err());
        assert_eq!(api.audit().len(), 3);
        assert!(api.audit().iter().all(|e| !e.ok));
    }

    #[test]
    fn control_flow_confirmation_and_scan_grant() {
        let (lib, playlists) = demo_library();
        let perms = AgentPermissions {
            can_read: true,
            can_control: true,
            can_scan: false,
            require_confirmation: true,
        };
        let mut api = AgentApi::new(lib, perms);
        api.playlists = playlists;
        let id = api.search("", 1).unwrap()[0].id;
        api.play(id, 200).unwrap();
        assert_eq!(api.player_info().unwrap().current_id, Some(id));
        // Destructive: confirmation required.
        assert!(api.clear_queue(false, 201).is_err());
        api.clear_queue(true, 202).unwrap();
        // Scan still refused without can_scan, even confirmed.
        assert!(api.scan(&[PathBuf::from("/tmp")], true, 203).is_err());
        // Queue read + next/previous control verbs.
        api.play(id, 205).unwrap();
        assert!(!api.queue(5).unwrap().is_empty());
        api.next(206).unwrap();
        assert_ne!(api.player_info().unwrap().current_id, Some(id));
        api.previous(207).unwrap();
        assert!(api.actions().iter().any(|a| a.name == "queue" && a.allowed));
        assert!(api.actions().iter().any(|a| a.name == "next" && a.allowed));
        // Remove is catalog-only.
        let before = api.library.len();
        api.remove_from_library(id, true, 204).unwrap();
        assert_eq!(api.library.len(), before - 1);
        assert!(api
            .audit()
            .last()
            .unwrap()
            .undo_note
            .contains("not touched"));
    }

    #[test]
    fn audit_capped_sanitized_and_failures_logged() {
        let (lib, _) = demo_library();
        let perms = AgentPermissions {
            can_read: true,
            can_control: true,
            can_scan: false,
            require_confirmation: true,
        };
        let mut api = AgentApi::new(lib, perms);
        // Bookmark validation failures are audited too.
        assert!(api.add_bookmark(999_999, 1.0, "x", 1).is_err());
        let id = api.search("", 1).unwrap()[0].id;
        assert!(api.add_bookmark(id, f64::NAN, "x", 2).is_err());
        assert_eq!(api.audit().len(), 2);
        assert!(api.audit().iter().all(|e| !e.ok));
        // Control chars in caller strings cannot inject
        // audit lines; detail is length-capped.
        let evil = format!("x\nforged\t{}", "y".repeat(500));
        assert!(api.clear_playlist(&evil, true, 3).is_err());
        let detail = &api.audit().last().unwrap().detail;
        assert!(!detail.contains('\n') && detail.chars().count() <= 200);
        // Truncation is reported by the page verbs.
        let (page, total) = api.search_page("", 1).unwrap();
        assert_eq!(page.len(), 1);
        assert!(total > 1);
        api.play(id, 4).unwrap();
        let (page, total) = api.queue_page(1).unwrap();
        assert_eq!(page.len(), 1);
        assert!(total >= page.len());
    }

    #[test]
    fn settings_ab_loop_bookmark_verbs() {
        let (lib, _) = demo_library();
        let perms = AgentPermissions {
            can_read: true,
            can_control: true,
            can_scan: false,
            require_confirmation: true,
        };
        let mut api = AgentApi::new(lib, perms);
        assert!(api
            .settings()
            .unwrap()
            .iter()
            .any(|(k, _)| *k == "playback_speed"));
        api.set_setting("playback_speed", "1.5", 300).unwrap();
        assert_eq!(api.player.settings.playback_speed, 1.5);
        assert!(api.set_setting("bogus", "1", 301).is_err());
        assert!(api.set_ab_loop(Some(1.0), Some(2.0), 302).unwrap());
        assert!(!api.set_ab_loop(None, None, 303).unwrap());
        let id = api.search("", 1).unwrap()[0].id;
        assert_eq!(api.add_bookmark(id, 42.0, "chorus", 304).unwrap().len(), 1);
        assert!(api.add_bookmark(id, f64::NAN, "", 305).is_err());
        for name in ["settings", "set_setting", "ab_loop", "bookmark"] {
            assert!(
                api.actions().iter().any(|a| a.name == name && a.allowed),
                "{name}"
            );
        }
    }
}
