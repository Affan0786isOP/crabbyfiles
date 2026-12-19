//! Media (now-playing) model with a live MPRIS provider on
//! Linux (session bus, `org.mpris.MediaPlayer2.*`) and an
//! honest stub elsewhere / in demo mode. System Media
//! Transport Controls on Windows and MediaRemote on macOS are
//! not wired yet; there the widget shows a plain "no media
//! session connected" state with disabled transport controls
//! instead of a fabricated track. Every session carries its
//! source attribution.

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
    /// MPRIS bus name for transport actions; empty when the
    /// session has no live transport (controls stay disabled).
    pub bus_name: String,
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
            MediaState::NotConnected => "No media player session was found (MPRIS on \
                 Linux; SMTC / MediaRemote not wired yet). Nothing is \
                 shown as playing because nothing was read."
                .into(),
            MediaState::Session(s) => {
                format!("{} · {}", s.artist_album_label(), s.source)
            }
        }
    }

    /// Transport controls are only live with a real session
    /// that carries a transport destination.
    pub fn controls_enabled(&self) -> bool {
        matches!(self, MediaState::Session(s) if !s.bus_name.is_empty())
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


// ------------------------------------------------------------ MPRIS (Linux)

/// Transport actions the widget can send to an MPRIS player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportAction {
    PlayPause,
    Next,
    Previous,
}

impl TransportAction {
    pub fn method(self) -> &'static str {
        match self {
            TransportAction::PlayPause => "PlayPause",
            TransportAction::Next => "Next",
            TransportAction::Previous => "Previous",
        }
    }
}

const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
const MAX_PLAYERS_QUERIED: usize = 8;
const MAX_MEDIA_TEXT: usize = 200;

fn clean_media_text(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        if c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
        {
            continue;
        }
        if out.chars().count() >= MAX_MEDIA_TEXT {
            break;
        }
        out.push(c);
    }
    out.trim().to_string()
}

/// Player bus names from a `ListNames` reply: well-formed
/// `org.mpris.MediaPlayer2.*` names only, sorted, capped. A
/// hostile bus peer cannot make us query arbitrary destinations.
pub fn mpris_player_names(names: &[String]) -> Vec<String> {
    let mut out: Vec<String> = names
        .iter()
        .filter(|n| {
            n.starts_with(MPRIS_PREFIX)
                && n.len() > MPRIS_PREFIX.len()
                && n.len() <= 255
                && n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
                && !n.ends_with('.')
                && !n.contains("..")
        })
        .cloned()
        .collect();
    out.sort();
    out.dedup();
    out.truncate(MAX_PLAYERS_QUERIED);
    out
}

fn player_label(bus_name: &str) -> String {
    let rest = bus_name.strip_prefix(MPRIS_PREFIX).unwrap_or(bus_name);
    // Drop instance suffixes ("spotify.instance1234" -> "spotify").
    let base = rest.split('.').next().unwrap_or(rest);
    format!("{} (MPRIS)", clean_media_text(base))
}

#[cfg(unix)]
fn variant<'a>(props: &'a [(String, platform::dbus::Value)], key: &str) -> Option<&'a platform::dbus::Value> {
    props.iter().find(|(k, _)| k == key).map(|(_, v)| match v {
        platform::dbus::Value::Variant { value, .. } => value.as_ref(),
        other => other,
    })
}

/// Build a session from MPRIS `Properties.GetAll` output for
/// `org.mpris.MediaPlayer2.Player`. Pure and hostile-input safe:
/// wrong types, negative/absurd times and spoofing text are
/// dropped or refused; no title means no session (never a
/// fabricated track).
#[cfg(unix)]
pub fn session_from_mpris_properties(
    bus_name: &str,
    props: &[(String, platform::dbus::Value)],
) -> Option<MediaSession> {
    use platform::dbus::Value as V;
    let state = match variant(props, "PlaybackStatus") {
        Some(V::String(s)) if s == "Playing" => PlaybackState::Playing,
        Some(V::String(s)) if s == "Paused" => PlaybackState::Paused,
        Some(V::String(s)) if s == "Stopped" => PlaybackState::Stopped,
        _ => return None,
    };
    let metadata = match variant(props, "Metadata") {
        Some(V::Array { items, .. }) => items,
        _ => return None,
    };
    let mut title = String::new();
    let mut artist = String::new();
    let mut album = String::new();
    let mut duration_secs = None;
    for item in metadata.iter().take(64) {
        let V::DictEntry(k, v) = item else { continue };
        let V::String(key) = k.as_ref() else { continue };
        let value = match v.as_ref() {
            V::Variant { value, .. } => value.as_ref(),
            other => other,
        };
        match (key.as_str(), value) {
            ("xesam:title", V::String(s)) => title = clean_media_text(s),
            ("xesam:album", V::String(s)) => album = clean_media_text(s),
            ("xesam:artist", V::Array { items, .. }) => {
                let names: Vec<String> = items
                    .iter()
                    .take(8)
                    .filter_map(|i| match i {
                        V::String(s) => Some(clean_media_text(s)),
                        _ => None,
                    })
                    .filter(|s| !s.is_empty())
                    .collect();
                artist = clean_media_text(&names.join(", "));
            }
            ("mpris:length", V::Int64(us)) if *us > 0 && *us <= 7 * 86_400 * 1_000_000 => {
                duration_secs = Some(*us as f64 / 1_000_000.0);
            }
            _ => {}
        }
    }
    if title.is_empty() {
        return None;
    }
    let position_secs = match variant(props, "Position") {
        Some(V::Int64(us)) if *us >= 0 && *us <= 7 * 86_400 * 1_000_000 => {
            Some(*us as f64 / 1_000_000.0)
        }
        _ => None,
    };
    // Position past the end (stale player) is dropped, not shown.
    let position_secs = match (position_secs, duration_secs) {
        (Some(p), Some(d)) if p > d + 1.0 => None,
        (p, _) => p,
    };
    let session = MediaSession {
        title,
        artist,
        album,
        state,
        position_secs,
        duration_secs,
        source: player_label(bus_name),
        bus_name: bus_name.to_string(),
    };
    session.validate().ok().map(|()| session)
}

/// Live MPRIS provider over the session bus. Any failure (no
/// bus, no player, hostile reply) is `NotConnected`, never a
/// fabricated session. Prefers a Playing player, then Paused.
#[derive(Clone, Copy, Debug, Default)]
pub struct MprisMediaProvider;

impl MediaProvider for MprisMediaProvider {
    fn current(&self) -> MediaState {
        #[cfg(unix)]
        {
            mpris_current().unwrap_or(MediaState::NotConnected)
        }
        #[cfg(not(unix))]
        {
            MediaState::NotConnected
        }
    }
}

#[cfg(unix)]
fn mpris_connect() -> Option<platform::dbus_client::Connection> {
    let addresses = platform::dbus_client::session_bus_addresses().ok()?;
    platform::dbus_client::Connection::connect_any(&addresses).ok()
}

#[cfg(unix)]
fn mpris_current() -> Option<MediaState> {
    use platform::dbus::Value as V;
    use std::time::Duration;
    let mut conn = mpris_connect()?;
    let reply = conn
        .call_timeout(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "ListNames",
            &[],
            Duration::from_millis(750),
        )
        .ok()?;
    let names: Vec<String> = match reply.first() {
        Some(V::Array { items, .. }) => items
            .iter()
            .filter_map(|i| match i {
                V::String(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => return None,
    };
    let mut best: Option<MediaSession> = None;
    for bus_name in mpris_player_names(&names) {
        let Ok(reply) = conn.call_timeout(
            Some(&bus_name),
            "/org/mpris/MediaPlayer2",
            Some("org.freedesktop.DBus.Properties"),
            "GetAll",
            &[V::String("org.mpris.MediaPlayer2.Player".into())],
            Duration::from_millis(750),
        ) else {
            continue;
        };
        let props: Vec<(String, V)> = match reply.first() {
            Some(V::Array { items, .. }) => items
                .iter()
                .filter_map(|i| match i {
                    V::DictEntry(k, v) => match k.as_ref() {
                        V::String(key) => Some((key.clone(), (**v).clone())),
                        _ => None,
                    },
                    _ => None,
                })
                .collect(),
            _ => continue,
        };
        let Some(session) = session_from_mpris_properties(&bus_name, &props) else {
            continue;
        };
        match (&best, session.state) {
            (_, PlaybackState::Playing) => return Some(MediaState::Session(session)),
            (None, _) => best = Some(session),
            (Some(prev), PlaybackState::Paused) if prev.state == PlaybackState::Stopped => {
                best = Some(session)
            }
            _ => {}
        }
    }
    best.map(MediaState::Session)
}

/// Send a transport action to the session's player. The bus
/// name is re-validated against the MPRIS shape before use as a
/// call destination.
pub fn send_transport(bus_name: &str, action: TransportAction) -> Result<(), String> {
    if mpris_player_names(&[bus_name.to_string()]).is_empty() {
        return Err("not an MPRIS player name; nothing sent".into());
    }
    #[cfg(unix)]
    {
        use std::time::Duration;
        let mut conn = mpris_connect().ok_or("no session bus; nothing sent")?;
        conn.call_timeout(
            Some(bus_name),
            "/org/mpris/MediaPlayer2",
            Some("org.mpris.MediaPlayer2.Player"),
            action.method(),
            &[],
            Duration::from_millis(1500),
        )
        .map_err(|e| format!("{} failed: {e}", action.method()))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = action;
        Err("MPRIS transport is Linux-only in this build".into())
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
            bus_name: "org.mpris.MediaPlayer2.player".into(),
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

    #[cfg(unix)]
    #[test]
    fn mpris_properties_parse_and_hostile_refused() {
        use platform::dbus::Value as V;
        let props = vec![
            ("PlaybackStatus".into(), V::variant(V::String("Playing".into())).unwrap()),
            ("Position".into(), V::variant(V::Int64(93_000_000)).unwrap()),
            (
                "Metadata".into(),
                V::variant(V::dict(
                    "s",
                    "v",
                    vec![
                        (V::String("xesam:title".into()), V::variant(V::String("Track\u{202e}X".into())).unwrap()),
                        (V::String("xesam:artist".into()), V::variant(V::array("s", vec![V::String("Artist".into())])).unwrap()),
                        (V::String("xesam:album".into()), V::variant(V::String("Album".into())).unwrap()),
                        (V::String("mpris:length".into()), V::variant(V::Int64(186_000_000)).unwrap()),
                    ],
                ))
                .unwrap(),
            ),
        ];
        let s = session_from_mpris_properties("org.mpris.MediaPlayer2.spotify.instance1", &props)
            .unwrap();
        assert_eq!(s.title, "TrackX"); // bidi override stripped
        assert_eq!(s.artist, "Artist");
        assert_eq!(s.source, "spotify (MPRIS)");
        assert_eq!(s.progress(), Some(0.5));
        // No title / bad status / wrong types: no session.
        assert!(session_from_mpris_properties("org.mpris.MediaPlayer2.x", &[]).is_none());
        let bad = vec![("PlaybackStatus".into(), V::variant(V::String("Exploding".into())).unwrap())];
        assert!(session_from_mpris_properties("org.mpris.MediaPlayer2.x", &bad).is_none());
        // Player-name filter refuses arbitrary destinations.
        assert_eq!(
            mpris_player_names(&[
                "org.mpris.MediaPlayer2.vlc".into(),
                "org.freedesktop.Notifications".into(),
                "org.mpris.MediaPlayer2.".into(),
                "org.mpris.MediaPlayer2.evil name".into(),
                ":1.42".into(),
            ]),
            vec!["org.mpris.MediaPlayer2.vlc".to_string()]
        );
        assert!(send_transport("org.freedesktop.DBus", TransportAction::PlayPause).is_err());
    }
}
