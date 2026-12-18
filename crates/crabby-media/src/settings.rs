//! Media settings backend (Leap 3: Settings wired to real
//! backends). One validated value object every surface shares:
//! the in-app Settings view, session persistence, the agent
//! verbs and the player/DSP chain all read/write this struct,
//! so a setting changed anywhere applies everywhere and no
//! surface invents its own clamp rules.
//!
//! Honest scope: settings that need a backend Crabby does not
//! have yet (WASAPI/CoreAudio device choice, hardware decode)
//! are absent rather than decorative. `output_sink` names the
//! Linux sinks that exist (auto/ALSA/pipe/decode-only).

/// Loudness normalization mode (ReplayGain-style; gains are
/// computed from decoded peak/RMS, see `crate::dsp`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NormalizeMode {
    #[default]
    Off,
    Track,
    Album,
}
impl NormalizeMode {
    pub fn id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Track => "track",
            Self::Album => "album",
        }
    }
    pub fn from_id(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "track" => Some(Self::Track),
            "album" => Some(Self::Album),
            _ => None,
        }
    }
    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::Track,
            Self::Track => Self::Album,
            Self::Album => Self::Off,
        }
    }
}

/// Preferred PCM sink. `Auto` is the engine default order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputSink {
    #[default]
    Auto,
    Alsa,
    Pipe,
    DecodeOnly,
}
impl OutputSink {
    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Alsa => "alsa",
            Self::Pipe => "pipe",
            Self::DecodeOnly => "decode_only",
        }
    }
    pub fn from_id(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "alsa" => Some(Self::Alsa),
            "pipe" => Some(Self::Pipe),
            "decode_only" => Some(Self::DecodeOnly),
            _ => None,
        }
    }
    pub fn cycle(self) -> Self {
        match self {
            Self::Auto => Self::Alsa,
            Self::Alsa => Self::Pipe,
            Self::Pipe => Self::DecodeOnly,
            Self::DecodeOnly => Self::Auto,
        }
    }
}

/// EQ presets: 5-band gains in dB at 60/230/910/3600/14000 Hz
/// (band centres in `crate::dsp::EQ_BANDS_HZ`). Preset curves
/// are plain authored numbers, not copied tables.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EqPreset {
    #[default]
    Flat,
    Bass,
    Treble,
    Vocal,
    Rock,
    Jazz,
    Custom,
}
impl EqPreset {
    pub const ALL: [EqPreset; 7] = [
        Self::Flat,
        Self::Bass,
        Self::Treble,
        Self::Vocal,
        Self::Rock,
        Self::Jazz,
        Self::Custom,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::Bass => "bass",
            Self::Treble => "treble",
            Self::Vocal => "vocal",
            Self::Rock => "rock",
            Self::Jazz => "jazz",
            Self::Custom => "custom",
        }
    }
    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|p| p.id() == s)
    }
    pub fn cycle(self) -> Self {
        let i = Self::ALL.iter().position(|p| *p == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
    pub fn gains_db(self) -> [f32; 5] {
        match self {
            Self::Flat | Self::Custom => [0.0; 5],
            Self::Bass => [6.0, 4.0, 0.0, -1.0, -2.0],
            Self::Treble => [-2.0, -1.0, 0.0, 4.0, 6.0],
            Self::Vocal => [-3.0, -1.0, 4.0, 3.0, 0.0],
            Self::Rock => [5.0, 2.0, -1.0, 2.0, 5.0],
            Self::Jazz => [3.0, 1.0, 1.0, 2.0, 3.0],
        }
    }
}

pub const SPEED_MIN: f32 = 0.25;
pub const SPEED_MAX: f32 = 3.0;
pub const CROSSFADE_MAX_SECS: f32 = 12.0;
pub const EQ_GAIN_LIMIT_DB: f32 = 12.0;
pub const SLEEP_TIMER_MAX_MINS: u32 = 24 * 60;

#[derive(Clone, Debug, PartialEq)]
pub struct MediaSettings {
    /// Varispeed factor (pitch follows speed; no time-stretch
    /// claim). 1.0 = normal.
    pub playback_speed: f32,
    /// 0 = off. Equal-power crossfade length between tracks.
    pub crossfade_secs: f32,
    pub gapless: bool,
    pub normalize: NormalizeMode,
    /// Preamp applied with normalization, dB.
    pub normalize_preamp_db: f32,
    pub eq_preset: EqPreset,
    pub eq_gains_db: [f32; 5],
    pub eq_enabled: bool,
    /// 0 = off. Pauses playback (with fade) after N minutes.
    pub sleep_timer_mins: u32,
    /// Preferred subtitle language code ("en", "fr", ...; ""
    /// = no preference beyond forced tracks).
    pub subtitle_lang: String,
    pub subtitles_forced_only: bool,
    pub subtitles_prefer_hi: bool,
    /// Subtitle/lyric text scale percent, 50..=200.
    pub subtitle_scale_pct: u16,
    /// Restore queue paused at saved position (never autoplay
    /// unless `autoplay_on_launch` is also on).
    pub resume_on_launch: bool,
    pub autoplay_on_launch: bool,
    pub output_sink: OutputSink,
    /// Arrow-key / skip-button seek step.
    pub seek_step_secs: f32,
    pub scan_hidden: bool,
    pub scan_follow_symlinks: bool,
    /// Keep screen awake while video plays (honoured where the
    /// platform seam exists; recorded honestly otherwise).
    pub keep_awake_video: bool,
}

impl Default for MediaSettings {
    fn default() -> Self {
        Self {
            playback_speed: 1.0,
            crossfade_secs: 0.0,
            gapless: true,
            normalize: NormalizeMode::Off,
            normalize_preamp_db: 0.0,
            eq_preset: EqPreset::Flat,
            eq_gains_db: [0.0; 5],
            eq_enabled: false,
            sleep_timer_mins: 0,
            subtitle_lang: "en".into(),
            subtitles_forced_only: false,
            subtitles_prefer_hi: false,
            subtitle_scale_pct: 100,
            resume_on_launch: true,
            autoplay_on_launch: false,
            output_sink: OutputSink::Auto,
            seek_step_secs: 10.0,
            scan_hidden: false,
            scan_follow_symlinks: false,
            keep_awake_video: true,
        }
    }
}

fn finite_clamp(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

impl MediaSettings {
    /// Clamp every field into its valid range; non-finite
    /// numbers fall back to defaults. Idempotent.
    pub fn validated(mut self) -> Self {
        let d = MediaSettings::default();
        self.playback_speed =
            finite_clamp(self.playback_speed, SPEED_MIN, SPEED_MAX, d.playback_speed);
        self.crossfade_secs = finite_clamp(self.crossfade_secs, 0.0, CROSSFADE_MAX_SECS, 0.0);
        self.normalize_preamp_db = finite_clamp(self.normalize_preamp_db, -12.0, 12.0, 0.0);
        for g in &mut self.eq_gains_db {
            *g = finite_clamp(*g, -EQ_GAIN_LIMIT_DB, EQ_GAIN_LIMIT_DB, 0.0);
        }
        self.sleep_timer_mins = self.sleep_timer_mins.min(SLEEP_TIMER_MAX_MINS);
        self.subtitle_lang = self.subtitle_lang.trim().to_ascii_lowercase();
        self.subtitle_lang
            .retain(|c| c.is_ascii_alphabetic() || c == '-');
        self.subtitle_lang.truncate(16);
        self.subtitle_scale_pct = self.subtitle_scale_pct.clamp(50, 200);
        self.seek_step_secs = finite_clamp(self.seek_step_secs, 1.0, 120.0, d.seek_step_secs);
        self
    }

    pub fn set_eq_preset(&mut self, preset: EqPreset) {
        self.eq_preset = preset;
        if preset != EqPreset::Custom {
            self.eq_gains_db = preset.gains_db();
        }
        self.eq_enabled = preset != EqPreset::Flat || self.eq_gains_db.iter().any(|g| *g != 0.0);
    }

    pub fn set_eq_band(&mut self, band: usize, gain_db: f32) {
        if band < 5 {
            self.eq_gains_db[band] =
                finite_clamp(gain_db, -EQ_GAIN_LIMIT_DB, EQ_GAIN_LIMIT_DB, 0.0);
            self.eq_preset = EqPreset::Custom;
            self.eq_enabled = true;
        }
    }

    /// Whether `key` is a setting this build knows. Lets
    /// persistence distinguish a future build's setting line
    /// (preserve verbatim) from a corrupt value for a known
    /// key (refuse the file).
    pub fn is_known_key(key: &str) -> bool {
        matches!(
            key,
            "playback_speed"
                | "crossfade_secs"
                | "gapless"
                | "normalize"
                | "normalize_preamp_db"
                | "eq_preset"
                | "eq_enabled"
                | "eq_gains_db"
                | "sleep_timer_mins"
                | "subtitle_lang"
                | "subtitles_forced_only"
                | "subtitles_prefer_hi"
                | "subtitle_scale_pct"
                | "resume_on_launch"
                | "autoplay_on_launch"
                | "output_sink"
                | "seek_step_secs"
                | "scan_hidden"
                | "scan_follow_symlinks"
                | "keep_awake_video"
        )
    }

    /// Apply one `key=value` pair (agent verbs + persistence
    /// share this). Unknown keys and unparsable values are
    /// errors, never silently ignored, so an agent cannot
    /// believe a setting stuck when it did not.
    pub fn apply_pair(&mut self, key: &str, value: &str) -> Result<(), String> {
        let bad = || format!("invalid value for {key}: {value}");
        let parse_f32 = |v: &str| {
            v.parse::<f32>()
                .ok()
                .filter(|x| x.is_finite())
                .ok_or_else(bad)
        };
        let parse_bool = |v: &str| match v {
            "1" | "true" | "on" => Ok(true),
            "0" | "false" | "off" => Ok(false),
            _ => Err(bad()),
        };
        match key {
            "playback_speed" => self.playback_speed = parse_f32(value)?,
            "crossfade_secs" => self.crossfade_secs = parse_f32(value)?,
            "gapless" => self.gapless = parse_bool(value)?,
            "normalize" => self.normalize = NormalizeMode::from_id(value).ok_or_else(bad)?,
            "normalize_preamp_db" => self.normalize_preamp_db = parse_f32(value)?,
            "eq_preset" => self.set_eq_preset(EqPreset::from_id(value).ok_or_else(bad)?),
            "eq_enabled" => self.eq_enabled = parse_bool(value)?,
            "eq_gains_db" => {
                let parts: Vec<&str> = value.split(',').collect();
                if parts.len() != 5 {
                    return Err(bad());
                }
                let mut gains = [0.0f32; 5];
                for (i, p) in parts.iter().enumerate() {
                    gains[i] = parse_f32(p)?;
                }
                self.eq_gains_db = gains;
                if gains != self.eq_preset.gains_db() {
                    self.eq_preset = EqPreset::Custom;
                }
            }
            "sleep_timer_mins" => self.sleep_timer_mins = value.parse().map_err(|_| bad())?,
            "subtitle_lang" => self.subtitle_lang = value.to_string(),
            "subtitles_forced_only" => self.subtitles_forced_only = parse_bool(value)?,
            "subtitles_prefer_hi" => self.subtitles_prefer_hi = parse_bool(value)?,
            "subtitle_scale_pct" => self.subtitle_scale_pct = value.parse().map_err(|_| bad())?,
            "resume_on_launch" => self.resume_on_launch = parse_bool(value)?,
            "autoplay_on_launch" => self.autoplay_on_launch = parse_bool(value)?,
            "output_sink" => self.output_sink = OutputSink::from_id(value).ok_or_else(bad)?,
            "seek_step_secs" => self.seek_step_secs = parse_f32(value)?,
            "scan_hidden" => self.scan_hidden = parse_bool(value)?,
            "scan_follow_symlinks" => self.scan_follow_symlinks = parse_bool(value)?,
            "keep_awake_video" => self.keep_awake_video = parse_bool(value)?,
            _ => return Err(format!("unknown media setting: {key}")),
        }
        *self = self.clone().validated();
        Ok(())
    }

    /// Stable `key=value` lines for persistence/agent reads.
    pub fn to_pairs(&self) -> Vec<(&'static str, String)> {
        let b = |v: bool| if v { "1".into() } else { "0".into() };
        vec![
            ("playback_speed", format!("{:.3}", self.playback_speed)),
            ("crossfade_secs", format!("{:.2}", self.crossfade_secs)),
            ("gapless", b(self.gapless)),
            ("normalize", self.normalize.id().into()),
            (
                "normalize_preamp_db",
                format!("{:.2}", self.normalize_preamp_db),
            ),
            ("eq_preset", self.eq_preset.id().into()),
            ("eq_enabled", b(self.eq_enabled)),
            (
                "eq_gains_db",
                self.eq_gains_db
                    .iter()
                    .map(|g| format!("{g:.2}"))
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            ("sleep_timer_mins", self.sleep_timer_mins.to_string()),
            ("subtitle_lang", self.subtitle_lang.clone()),
            ("subtitles_forced_only", b(self.subtitles_forced_only)),
            ("subtitles_prefer_hi", b(self.subtitles_prefer_hi)),
            ("subtitle_scale_pct", self.subtitle_scale_pct.to_string()),
            ("resume_on_launch", b(self.resume_on_launch)),
            ("autoplay_on_launch", b(self.autoplay_on_launch)),
            ("output_sink", self.output_sink.id().into()),
            ("seek_step_secs", format!("{:.1}", self.seek_step_secs)),
            ("scan_hidden", b(self.scan_hidden)),
            ("scan_follow_symlinks", b(self.scan_follow_symlinks)),
            ("keep_awake_video", b(self.keep_awake_video)),
        ]
    }

    pub fn from_pairs<'a>(pairs: impl Iterator<Item = (&'a str, &'a str)>) -> Self {
        let mut s = MediaSettings::default();
        for (k, v) in pairs {
            // Persistence is lenient (forward compat): unknown
            // or corrupt lines keep defaults, unlike the agent
            // path which reports errors via apply_pair.
            let _ = s.apply_pair(k, v);
        }
        s.validated()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validation_clamps_and_repairs_non_finite() {
        let s = MediaSettings {
            playback_speed: f32::NAN,
            crossfade_secs: 99.0,
            subtitle_scale_pct: 999,
            subtitle_lang: " EN_us!! ".into(),
            ..Default::default()
        }
        .validated();
        assert_eq!(s.playback_speed, 1.0);
        assert_eq!(s.crossfade_secs, CROSSFADE_MAX_SECS);
        assert_eq!(s.subtitle_scale_pct, 200);
        assert_eq!(s.subtitle_lang, "enus");
        assert_eq!(s.clone().validated(), s);
    }
    #[test]
    fn pairs_round_trip_and_unknown_key_errors() {
        let mut s = MediaSettings::default();
        s.apply_pair("playback_speed", "1.5").unwrap();
        s.apply_pair("eq_preset", "bass").unwrap();
        s.apply_pair("normalize", "album").unwrap();
        let pairs = s.to_pairs();
        let back = MediaSettings::from_pairs(pairs.iter().map(|(k, v)| (*k, v.as_str())));
        assert_eq!(back.playback_speed, 1.5);
        assert_eq!(back.eq_gains_db, EqPreset::Bass.gains_db());
        assert_eq!(back.normalize, NormalizeMode::Album);
        assert!(s.apply_pair("nope", "1").is_err());
        assert!(s.apply_pair("playback_speed", "fast").is_err());
        assert!(s.apply_pair("playback_speed", "NaN").is_err());
    }
    #[test]
    fn eq_band_edit_becomes_custom() {
        let mut s = MediaSettings::default();
        s.set_eq_preset(EqPreset::Rock);
        assert!(s.eq_enabled);
        s.set_eq_band(2, 3.0);
        assert_eq!(s.eq_preset, EqPreset::Custom);
        assert_eq!(s.eq_gains_db[2], 3.0);
        s.set_eq_band(9, 3.0); // out of range: inert
    }
}
