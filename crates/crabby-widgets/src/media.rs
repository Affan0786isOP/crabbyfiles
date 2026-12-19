//! Media (now-playing) model with an honest stub provider.
//!
//! No system media session is wired up yet (MPRIS over D-Bus
//! on Linux, System Media Transport Controls on Windows,
//! MediaRemote on macOS are the future backends). The widget
//! therefore shows a plain "no media session connected" state
//! with disabled transport controls, instead of a fabricated
//! track. The session type below is the shape a real backend
//! will fill, including its source attribution.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Playing,
    Paused,
    Stopped,
}

impl PlaybackState {
    pub fn label(self) -> &'static str {
        match self {
            PlaybackState::Playing => "Playing",
            PlaybackState::Paused => "Paused",
            PlaybackState::Stopped => "Stopped",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaSession {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub state: PlaybackState,
    pub position_secs: Option<f64>,
    pub duration_secs: Option<f64>,
    /// Which app/session this came from, e.g. "Spotify (MPRIS)".
    /// Required for display, like weather attribution.
    pub source: String,
}

impl MediaSession {
    pub fn validate(&self) -> Result<(), String> {
        if self.title.trim().is_empty() {
            return Err("media session has no title".into());
        }
        if self.source.trim().is_empty() {
            return Err("media session has no source attribution".into());
        }
        for (name, v) in [
            ("position", self.position_secs),
            ("duration", self.duration_secs),
        ] {
            if let Some(v) = v {
                if !v.is_finite() || v < 0.0 {
                    return Err(format!("media {name} is not a finite non-negative time"));
                }
            }
        }
        if let (Some(pos), Some(dur)) = (self.position_secs, self.duration_secs) {
            if pos > dur + 1.0 {
                return Err("media position outside duration".into());
            }
        }
        Ok(())
    }

    /// 0.0..=1.0 progress, when both position and a positive
    /// duration are known.
    pub fn progress(&self) -> Option<f32> {
        match (self.position_secs, self.duration_secs) {
            (Some(pos), Some(dur))
                if pos.is_finite() && dur.is_finite() && pos >= 0.0 && dur > 0.0 =>
            {
                Some((pos / dur).clamp(0.0, 1.0) as f32)
            }
            _ => None,
        }
    }

    pub fn artist_album_label(&self) -> String {
        match (self.artist.trim(), self.album.trim()) {
            ("", "") => self.source.clone(),
            (artist, "") => artist.to_string(),
            ("", album) => album.to_string(),
            (artist, album) => format!("{artist} — {album}"),
        }
    }
}

/// `3:07` for a position/duration in seconds.
pub fn format_track_time(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "0:00".into();
    }
    // Cap at a week so a hostile duration cannot print an
    // unbounded minute count.
    let secs = secs.min(7.0 * 86_400.0) as i64;
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// What the media widget can show right now.
#[derive(Clone, Debug, PartialEq)]
pub enum MediaState {
    /// No media session backend is connected. The only state
    /// the shipped stub produces.
    NotConnected,
    Session(MediaSession),
}

impl MediaState {
    pub fn headline(&self) -> String {
        match self {
            MediaState::NotConnected => "No media session".into(),
            MediaState::Session(s) => s.title.clone(),
        }
    }

    pub fn detail(&self) -> String {
        match self {
            MediaState::NotConnected => "No system media session is connected yet (MPRIS / \
                 SMTC / MediaRemote). Nothing is shown as playing \
                 because nothing was read."
                .into(),
            MediaState::Session(s) => {
                format!("{} · {}", s.artist_album_label(), s.source)
            }
        }
    }

    /// Transport controls are only live with a real session.
    pub fn controls_enabled(&self) -> bool {
        matches!(self, MediaState::Session(_))
    }
}

/// Provider seam for the future media-session backends.
pub trait MediaProvider {
    fn current(&self) -> MediaState;
}

/// The shipped provider: honestly not connected.
#[derive(Clone, Copy, Debug, Default)]
pub struct StubMediaProvider;

impl MediaProvider for StubMediaProvider {
    fn current(&self) -> MediaState {
        MediaState::NotConnected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_shows_no_fake_track() {
        let state = StubMediaProvider.current();
        assert_eq!(state, MediaState::NotConnected);
        assert_eq!(state.headline(), "No media session");
        assert!(!state.controls_enabled());
        assert!(state.detail().contains("nothing was read"));
    }

    #[test]
    fn session_progress_and_labels() {
        let s = MediaSession {
            title: "Track".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            state: PlaybackState::Playing,
            position_secs: Some(93.0),
            duration_secs: Some(186.0),
            source: "Player (MPRIS)".into(),
        };
        assert!(s.validate().is_ok());
        assert_eq!(s.progress(), Some(0.5));
        assert_eq!(s.artist_album_label(), "Artist — Album");
        assert_eq!(format_track_time(187.0), "3:07");
        assert_eq!(format_track_time(-5.0), "0:00");
        let mut bad = s.clone();
        bad.source = String::new();
        assert!(bad.validate().is_err());
        bad = s.clone();
        bad.position_secs = Some(999.0);
        assert!(bad.validate().is_err());
        bad = s.clone();
        bad.duration_secs = None;
        assert_eq!(bad.progress(), None);
        for v in [f64::NAN, f64::INFINITY, -1.0] {
            bad = s.clone();
            bad.position_secs = Some(v);
            assert!(bad.validate().is_err(), "{v}");
            assert_eq!(bad.progress(), None);
            bad = s.clone();
            bad.duration_secs = Some(v);
            assert!(bad.validate().is_err(), "{v}");
            assert_eq!(bad.progress(), None);
        }
        assert_eq!(format_track_time(f64::NAN), "0:00");
        assert_eq!(format_track_time(f64::INFINITY), "0:00");
    }
}
