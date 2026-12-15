//! Crabby Settings: Sound completeness model (`settings.sound`).
//!
//! Self-contained pure model (std only, no dependencies) covering
//! output/input devices, volume, mute, balance, per-app volume,
//! system sounds, and advanced format options. The shell renders
//! this generically; a platform backend applies it.
//!
//! Honesty rules:
//! - This module never shells out and never writes to `/proc` or
//!   `/sys`. Linux readout helpers only *read* `/proc/asound/cards`;
//!   parsers for `pactl` short listings are pure functions over text
//!   a caller captured, so they are fixture-testable.
//! - Applying volume/mute for real belongs to the shell/backend
//!   (`wpctl`, then `pactl`, per `docs/SETTINGS_CONTROL_PANEL.md`
//!   §1.2); until a backend confirms, an agent action here mutates
//!   only this model and its audit entry says `ModelOnly`.
//! - Per-app volume, input monitoring, spatial audio, and format
//!   negotiation are stored preferences: no PipeWire/PulseAudio
//!   client exists in Crabby yet, and the capability table says so
//!   instead of pretending otherwise.
//! - Windows/macOS backends are explicit stubs.
//!
//! Defaults mirror the existing shell settings (`settings.rs`):
//! volume 60%, unmuted, system sounds on.
//!
//! Persistence is a small `key=value` text format (one key per
//! line, `#` comments). Parsing is strict: unknown keys, duplicate
//! keys, and bad values are all reported, never silently dropped,
//! so a hand-edited file fails loudly in tests and a settings UI
//! can show every problem at once. [`SoundSettings::normalized`]
//! clamps numeric ranges for values constructed in code.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

pub const PAGE_ID: &str = "sound";
pub const PAGE_LABEL: &str = "Sound";

// ---------------------------------------------------------------------------
// Row classification (integrator lifts this into the registry)
// ---------------------------------------------------------------------------

/// How a row relates to the real system (SETTINGS_CONTROL_PANEL §8.1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RowClass {
    /// Read from the live system; not a preference.
    LiveRead,
    /// Applies when a backend/tool is present, else stored; the
    /// status line must say which happened, every time.
    AppliedIfBackend,
    /// Stored preference; no consumer yet. Copy must say "Stored".
    Stored,
    /// Fixed statement of fact; the control is a no-op.
    Locked,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RowMeta {
    pub id: &'static str,
    pub class: RowClass,
    /// Agent may change it only with the named permission class;
    /// `false` means human-only / read-only for agents.
    pub agent_writable: bool,
    pub confirm_gated: bool,
}

pub const ROW_META: &[RowMeta] = &[
    RowMeta {
        id: "sound.output_device",
        class: RowClass::LiveRead,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "sound.volume",
        class: RowClass::AppliedIfBackend,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "sound.muted",
        class: RowClass::AppliedIfBackend,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "sound.balance",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "sound.mono",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "sound.input_device",
        class: RowClass::LiveRead,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "sound.input_level",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "sound.input_muted",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "sound.app_volume",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "sound.system_sounds",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "sound.advanced_format",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
];

/// Search keywords per row id, including synonyms (§5.3).
pub const KEYWORDS: &[(&str, &[&str])] = &[
    (
        "sound.output_device",
        &[
            "speaker",
            "speakers",
            "headphones",
            "output",
            "sink",
            "hdmi audio",
        ],
    ),
    ("sound.volume", &["volume", "loudness", "quiet", "loud"]),
    ("sound.muted", &["mute", "silence", "unmute"]),
    ("sound.balance", &["balance", "left right", "stereo"]),
    ("sound.mono", &["mono", "downmix"]),
    (
        "sound.input_device",
        &["microphone", "mic", "input", "source", "recording"],
    ),
    ("sound.input_level", &["mic level", "input volume", "gain"]),
    ("sound.input_muted", &["mute microphone", "mic mute"]),
    (
        "sound.app_volume",
        &["per app", "app volume", "mixer", "volume mixer"],
    ),
    (
        "sound.system_sounds",
        &[
            "system sounds",
            "alert sounds",
            "notification sound",
            "chime",
        ],
    ),
    (
        "sound.advanced_format",
        &[
            "sample rate",
            "bit depth",
            "khz",
            "latency",
            "exclusive mode",
        ],
    ),
];

// ---------------------------------------------------------------------------
// Basic value types
// ---------------------------------------------------------------------------

/// Volume as a whole percent, 0..=100. Values above 100 are kept
/// representable (a hand-edited config can hold one) so validation
/// can report them; [`Volume::clamped`] is the repair.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct Volume {
    pub percent: u8,
}

impl Volume {
    pub const MAX: u8 = 100;
    pub fn new(percent: u8) -> Volume {
        Volume { percent }
    }
    pub fn clamped(self) -> Volume {
        Volume {
            percent: self.percent.min(Volume::MAX),
        }
    }
    pub fn is_valid(self) -> bool {
        self.percent <= Volume::MAX
    }
    /// Fraction 0.0..=1.0 for sliders/meters.
    pub fn fraction(self) -> f32 {
        f32::from(self.percent.min(Volume::MAX)) / 100.0
    }
    /// Approximate attenuation in decibels using the cubic taper
    /// PipeWire/PulseAudio use for perceptual volume: amplitude is
    /// roughly `(percent/100)^3`. 100% is 0 dB; 0% is silence,
    /// reported as negative infinity by convention — here clamped
    /// to -120 dB so UIs can render a finite number.
    pub fn approx_db(self) -> f32 {
        let f = self.fraction();
        if f <= 0.0 {
            -120.0
        } else {
            (60.0 * f.log10()).max(-120.0)
        }
    }
    /// Inverse of [`Volume::approx_db`], rounded to whole percent.
    pub fn from_approx_db(db: f32) -> Volume {
        if !db.is_finite() || db <= -120.0 {
            return Volume::new(0);
        }
        let f = 10f32.powf(db.min(0.0) / 60.0);
        Volume::new((f * 100.0).round().clamp(0.0, 100.0) as u8)
    }
    pub fn label(self) -> String {
        format!("{}%", self.percent)
    }
}

impl Default for Volume {
    fn default() -> Self {
        Volume::new(60)
    }
}

/// Stereo balance: -100 (full left) .. 0 (centre) .. 100 (full right).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct Balance {
    pub value: i8,
}

impl Balance {
    pub const CENTRE: Balance = Balance { value: 0 };
    pub fn new(value: i8) -> Balance {
        Balance {
            value: value.clamp(-100, 100),
        }
    }
    pub fn is_centre(self) -> bool {
        self.value == 0
    }
    /// (left, right) gain multipliers 0.0..=1.0. Panning attenuates
    /// the opposite channel; it never boosts past unity.
    pub fn gains(self) -> (f32, f32) {
        let v = f32::from(self.value) / 100.0;
        if v >= 0.0 {
            (1.0 - v, 1.0)
        } else {
            (1.0, 1.0 + v)
        }
    }
    pub fn label(self) -> String {
        match self.value {
            0 => "Centre".to_string(),
            v if v < 0 => format!("{}% left", -v),
            v => format!("{v}% right"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeviceKind {
    Output,
    Input,
}

impl DeviceKind {
    pub fn label(self) -> &'static str {
        match self {
            DeviceKind::Output => "Output",
            DeviceKind::Input => "Input",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            DeviceKind::Output => "output",
            DeviceKind::Input => "input",
        }
    }
}

/// One audio endpoint as a backend enumerated it. `id` is the
/// backend's stable name (e.g. a PipeWire node name or ALSA card
/// id); `name` is display copy and is never used as a key.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub available: bool,
    pub channels: u8,
    /// Sample rates the device advertises, Hz; empty = unknown.
    pub sample_rates_hz: Vec<u32>,
}

impl AudioDevice {
    pub fn new(id: &str, name: &str, kind: DeviceKind) -> AudioDevice {
        AudioDevice {
            id: id.to_string(),
            name: name.to_string(),
            kind,
            available: true,
            channels: 2,
            sample_rates_hz: Vec::new(),
        }
    }
    pub fn supports_rate(&self, hz: u32) -> bool {
        self.sample_rates_hz.is_empty() || self.sample_rates_hz.contains(&hz)
    }
}

/// Device/app ids: lowercase-ish tokens, no whitespace or `=`/`#`,
/// so they survive the `key=value` config format unescaped.
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '/'))
        && !id.starts_with(['.', '-'])
}

// ---------------------------------------------------------------------------
// Settings model
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct OutputSettings {
    /// `None` = follow the system default device.
    pub device_id: Option<String>,
    pub volume: Volume,
    pub muted: bool,
    pub balance: Balance,
    /// Downmix stereo to mono (accessibility-adjacent; stored).
    pub mono: bool,
    /// Virtual/spatial surround preference (stored; no DSP yet).
    pub spatial_audio: bool,
}

impl Default for OutputSettings {
    fn default() -> Self {
        OutputSettings {
            device_id: None,
            volume: Volume::default(),
            muted: false,
            balance: Balance::CENTRE,
            mono: false,
            spatial_audio: false,
        }
    }
}

impl OutputSettings {
    /// What a listener actually hears: mute wins over volume.
    pub fn effective_volume(&self) -> Volume {
        if self.muted {
            Volume::new(0)
        } else {
            self.volume.clamped()
        }
    }
    /// Step volume by `delta` points, clamped. Stepping *up* from
    /// mute unmutes (matches the existing shell behaviour);
    /// stepping down never mutes by itself.
    pub fn step_volume(&mut self, delta: i16) {
        let next = (i16::from(self.volume.percent) + delta).clamp(0, 100);
        self.volume = Volume::new(next as u8);
        if delta > 0 && next > 0 {
            self.muted = false;
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct InputSettings {
    pub device_id: Option<String>,
    pub level: Volume,
    pub muted: bool,
    /// Listen to this device through the output (stored; feedback
    /// risk, so the UI must warn — see `requires_confirmation` on
    /// the matching agent action).
    pub monitor: bool,
    /// Noise suppression preference (stored; no DSP yet).
    pub noise_suppression: bool,
}

impl Default for InputSettings {
    fn default() -> Self {
        InputSettings {
            device_id: None,
            level: Volume::new(80),
            muted: false,
            monitor: false,
            noise_suppression: true,
        }
    }
}

/// Per-application volume (the classic volume mixer). Stored until
/// a PipeWire client can apply it per stream.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AppVolume {
    pub app_id: String,
    pub volume: Volume,
    pub muted: bool,
}

impl AppVolume {
    pub fn new(app_id: &str) -> AppVolume {
        AppVolume {
            app_id: app_id.to_string(),
            volume: Volume::new(100),
            muted: false,
        }
    }
    /// App volume is relative to the master output volume.
    pub fn effective_percent(&self, master: &OutputSettings) -> u8 {
        if self.muted {
            return 0;
        }
        let m = u16::from(master.effective_volume().percent);
        let a = u16::from(self.volume.clamped().percent);
        ((m * a) / 100) as u8
    }
}

/// Named system-sound events. The set is deliberately small and
/// closed; an event with no sound file in the active theme is
/// silent, which is a theme property, not a settings error.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum SoundEvent {
    Login,
    Logout,
    Notification,
    Error,
    Warning,
    DeviceConnect,
    DeviceDisconnect,
    Screenshot,
    Trash,
}

impl SoundEvent {
    pub const ALL: [SoundEvent; 9] = [
        SoundEvent::Login,
        SoundEvent::Logout,
        SoundEvent::Notification,
        SoundEvent::Error,
        SoundEvent::Warning,
        SoundEvent::DeviceConnect,
        SoundEvent::DeviceDisconnect,
        SoundEvent::Screenshot,
        SoundEvent::Trash,
    ];
    pub fn name(self) -> &'static str {
        match self {
            SoundEvent::Login => "login",
            SoundEvent::Logout => "logout",
            SoundEvent::Notification => "notification",
            SoundEvent::Error => "error",
            SoundEvent::Warning => "warning",
            SoundEvent::DeviceConnect => "device-connect",
            SoundEvent::DeviceDisconnect => "device-disconnect",
            SoundEvent::Screenshot => "screenshot",
            SoundEvent::Trash => "trash",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            SoundEvent::Login => "Sign-in",
            SoundEvent::Logout => "Sign-out",
            SoundEvent::Notification => "Notification",
            SoundEvent::Error => "Error",
            SoundEvent::Warning => "Warning",
            SoundEvent::DeviceConnect => "Device connected",
            SoundEvent::DeviceDisconnect => "Device disconnected",
            SoundEvent::Screenshot => "Screenshot",
            SoundEvent::Trash => "Move to trash",
        }
    }
    pub fn from_name(name: &str) -> Option<SoundEvent> {
        SoundEvent::ALL
            .iter()
            .copied()
            .find(|e| e.name() == name.trim().to_ascii_lowercase())
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SystemSounds {
    pub enabled: bool,
    /// Sound theme name (`crabby` is the bundled theme; any other
    /// name is stored and resolved by a future theme loader).
    pub theme: String,
    pub volume: Volume,
    /// Events explicitly turned off; everything else follows
    /// `enabled`. Storing the off-set keeps new events on by
    /// default when the enum grows.
    pub disabled_events: BTreeSet<SoundEvent>,
}

impl Default for SystemSounds {
    fn default() -> Self {
        SystemSounds {
            enabled: true,
            theme: "crabby".to_string(),
            volume: Volume::new(80),
            disabled_events: BTreeSet::new(),
        }
    }
}

impl SystemSounds {
    pub fn event_enabled(&self, event: SoundEvent) -> bool {
        self.enabled && !self.disabled_events.contains(&event)
    }
    pub fn set_event(&mut self, event: SoundEvent, on: bool) {
        if on {
            self.disabled_events.remove(&event);
        } else {
            self.disabled_events.insert(event);
        }
    }
}

/// Advanced output format preference. All stored: format
/// negotiation belongs to the audio server, and forcing a rate a
/// device does not support is exactly the kind of placebo this
/// page must not offer as applied.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AdvancedFormat {
    /// `None` = let the audio server choose (recommended).
    pub sample_rate_hz: Option<u32>,
    pub bit_depth: u8,
    pub latency: LatencyProfile,
    /// Allow one app to take exclusive control of the device.
    pub exclusive_mode: bool,
    pub enhancements: Enhancements,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LatencyProfile {
    Low,
    Balanced,
    /// Large buffers; for pro-audio stability over responsiveness.
    Stable,
}

impl LatencyProfile {
    pub fn label(self) -> &'static str {
        match self {
            LatencyProfile::Low => "Low latency",
            LatencyProfile::Balanced => "Balanced",
            LatencyProfile::Stable => "Stable (large buffers)",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            LatencyProfile::Low => "low",
            LatencyProfile::Balanced => "balanced",
            LatencyProfile::Stable => "stable",
        }
    }
    pub fn from_name(name: &str) -> Option<LatencyProfile> {
        match name.trim().to_ascii_lowercase().as_str() {
            "low" => Some(LatencyProfile::Low),
            "balanced" => Some(LatencyProfile::Balanced),
            "stable" => Some(LatencyProfile::Stable),
            _ => None,
        }
    }
    /// Suggested period size in frames at 48 kHz, for UI copy.
    pub fn suggested_period_frames(self) -> u32 {
        match self {
            LatencyProfile::Low => 128,
            LatencyProfile::Balanced => 512,
            LatencyProfile::Stable => 2048,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Enhancements {
    pub bass_boost: bool,
    pub loudness_equalization: bool,
    pub virtual_surround: bool,
}

impl Default for AdvancedFormat {
    fn default() -> Self {
        AdvancedFormat {
            sample_rate_hz: None,
            bit_depth: 16,
            latency: LatencyProfile::Balanced,
            exclusive_mode: false,
            enhancements: Enhancements::default(),
        }
    }
}

impl AdvancedFormat {
    pub const SAMPLE_RATES_HZ: [u32; 8] = [8000, 16000, 22050, 44100, 48000, 88200, 96000, 192000];
    pub const BIT_DEPTHS: [u8; 4] = [16, 24, 32, 8];
    pub fn rate_label(&self) -> String {
        match self.sample_rate_hz {
            None => "Automatic".to_string(),
            Some(hz) if hz % 1000 == 0 => format!("{} kHz, {}-bit", hz / 1000, self.bit_depth),
            Some(hz) => format!("{:.1} kHz, {}-bit", hz as f32 / 1000.0, self.bit_depth),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct SoundSettings {
    pub output: OutputSettings,
    pub input: InputSettings,
    pub apps: BTreeMap<String, AppVolume>,
    pub system_sounds: SystemSounds,
    pub advanced: AdvancedFormat,
}

impl SoundSettings {
    pub fn app_volume_mut(&mut self, app_id: &str) -> &mut AppVolume {
        self.apps
            .entry(app_id.to_string())
            .or_insert_with(|| AppVolume::new(app_id))
    }
    /// One-line summary for a settings home card / agent read.
    pub fn summary(&self) -> String {
        let out = match &self.output.device_id {
            Some(id) => id.as_str(),
            None => "System default output",
        };
        if self.output.muted {
            format!("{out}, muted")
        } else {
            format!("{out}, volume {}", self.output.volume.label())
        }
    }
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ConfigError {
    pub key: String,
    pub message: String,
}

impl ConfigError {
    fn new(key: &str, message: impl Into<String>) -> ConfigError {
        ConfigError {
            key: key.to_string(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.key, self.message)
    }
}

impl SoundSettings {
    /// Collect *all* problems, so a UI can show them together.
    /// An empty result means the model is safe to persist/apply.
    pub fn validate(&self) -> Vec<ConfigError> {
        let mut errors = Vec::new();
        fn volume_error(key: &str, v: Volume) -> Option<ConfigError> {
            if v.is_valid() {
                None
            } else {
                Some(ConfigError::new(
                    key,
                    format!("volume {}% is above 100%", v.percent),
                ))
            }
        }
        errors.extend(volume_error("output.volume", self.output.volume));
        errors.extend(volume_error("input.level", self.input.level));
        errors.extend(volume_error(
            "system_sounds.volume",
            self.system_sounds.volume,
        ));
        for (id, app) in &self.apps {
            if !is_valid_id(id) || id != &app.app_id {
                errors.push(ConfigError::new(
                    "apps",
                    format!("invalid or mismatched app id {id:?}"),
                ));
            }
            errors.extend(volume_error(&format!("apps.{id}.volume"), app.volume));
        }
        for (key, device) in [
            ("output.device", &self.output.device_id),
            ("input.device", &self.input.device_id),
        ] {
            if let Some(id) = device {
                if !is_valid_id(id) {
                    errors.push(ConfigError::new(key, format!("invalid device id {id:?}")));
                }
            }
        }
        if !is_valid_id(&self.system_sounds.theme) {
            errors.push(ConfigError::new(
                "system_sounds.theme",
                format!("invalid theme name {:?}", self.system_sounds.theme),
            ));
        }
        if let Some(hz) = self.advanced.sample_rate_hz {
            if !AdvancedFormat::SAMPLE_RATES_HZ.contains(&hz) {
                errors.push(ConfigError::new(
                    "advanced.sample_rate_hz",
                    format!("unsupported sample rate {hz} Hz"),
                ));
            }
        }
        if !AdvancedFormat::BIT_DEPTHS.contains(&self.advanced.bit_depth) {
            errors.push(ConfigError::new(
                "advanced.bit_depth",
                format!("unsupported bit depth {}", self.advanced.bit_depth),
            ));
        }
        if self.input.monitor && self.input.muted {
            errors.push(ConfigError::new(
                "input.monitor",
                "monitoring a muted input can never be heard; unmute or stop monitoring",
            ));
        }
        errors
    }

    /// Check chosen devices against what a backend enumerated.
    /// Unknown/unavailable devices are *warnings* (hardware comes
    /// and goes; the preference should survive a dock unplug), so
    /// this is separate from [`SoundSettings::validate`].
    pub fn device_warnings(&self, known: &[AudioDevice]) -> Vec<String> {
        let mut warnings = Vec::new();
        for (label, chosen, kind) in [
            ("output", &self.output.device_id, DeviceKind::Output),
            ("input", &self.input.device_id, DeviceKind::Input),
        ] {
            if let Some(id) = chosen {
                match known.iter().find(|d| &d.id == id && d.kind == kind) {
                    None => warnings.push(format!(
                        "chosen {label} device {id:?} is not currently present; \
                         the system default will be used until it returns"
                    )),
                    Some(d) if !d.available => warnings.push(format!(
                        "chosen {label} device {:?} is present but unavailable",
                        d.name
                    )),
                    Some(d) => {
                        if kind == DeviceKind::Output {
                            if let Some(hz) = self.advanced.sample_rate_hz {
                                if !d.supports_rate(hz) {
                                    warnings.push(format!(
                                        "{:?} does not advertise {hz} Hz; \
                                         the stored format preference will be ignored for it",
                                        d.name
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        warnings
    }

    /// Clamp numeric ranges and drop structurally invalid entries.
    /// Repair for in-code construction; config *parsing* stays
    /// strict instead of silently repairing a hand-edited file.
    pub fn normalized(mut self) -> Self {
        self.output.volume = self.output.volume.clamped();
        self.input.level = self.input.level.clamped();
        self.system_sounds.volume = self.system_sounds.volume.clamped();
        self.output.balance = Balance::new(self.output.balance.value);
        self.apps
            .retain(|id, app| is_valid_id(id) && id == &app.app_id);
        for app in self.apps.values_mut() {
            app.volume = app.volume.clamped();
        }
        if let Some(id) = &self.output.device_id {
            if !is_valid_id(id) {
                self.output.device_id = None;
            }
        }
        if let Some(id) = &self.input.device_id {
            if !is_valid_id(id) {
                self.input.device_id = None;
            }
        }
        if !is_valid_id(&self.system_sounds.theme) {
            self.system_sounds.theme = "crabby".to_string();
        }
        if let Some(hz) = self.advanced.sample_rate_hz {
            if !AdvancedFormat::SAMPLE_RATES_HZ.contains(&hz) {
                self.advanced.sample_rate_hz = None;
            }
        }
        if !AdvancedFormat::BIT_DEPTHS.contains(&self.advanced.bit_depth) {
            self.advanced.bit_depth = 16;
        }
        if self.input.muted {
            self.input.monitor = false;
        }
        self
    }
}

// ---------------------------------------------------------------------------
// Config text (key=value, strict)
// ---------------------------------------------------------------------------

fn bool_text(v: bool) -> &'static str {
    if v {
        "true"
    } else {
        "false"
    }
}

fn parse_bool(key: &str, value: &str) -> Result<bool, ConfigError> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(ConfigError::new(
            key,
            format!("expected true/false, got {value:?}"),
        )),
    }
}

fn parse_u8(key: &str, value: &str) -> Result<u8, ConfigError> {
    value
        .parse::<u8>()
        .map_err(|_| ConfigError::new(key, format!("expected a number 0-255, got {value:?}")))
}

impl SoundSettings {
    /// Canonical text form. Keys are emitted in a fixed order and
    /// maps iterate sorted, so equal settings produce equal text
    /// (diff-friendly, and round-trip tests can assert equality).
    pub fn to_config_text(&self) -> String {
        let mut out = String::from("# Crabby sound settings\nversion=1\n");
        let mut line = |key: &str, value: &str| {
            out.push_str(key);
            out.push('=');
            out.push_str(value);
            out.push('\n');
        };
        line(
            "output.device",
            self.output.device_id.as_deref().unwrap_or("default"),
        );
        line("output.volume", &self.output.volume.percent.to_string());
        line("output.muted", bool_text(self.output.muted));
        line("output.balance", &self.output.balance.value.to_string());
        line("output.mono", bool_text(self.output.mono));
        line("output.spatial_audio", bool_text(self.output.spatial_audio));
        line(
            "input.device",
            self.input.device_id.as_deref().unwrap_or("default"),
        );
        line("input.level", &self.input.level.percent.to_string());
        line("input.muted", bool_text(self.input.muted));
        line("input.monitor", bool_text(self.input.monitor));
        line(
            "input.noise_suppression",
            bool_text(self.input.noise_suppression),
        );
        line(
            "system_sounds.enabled",
            bool_text(self.system_sounds.enabled),
        );
        line("system_sounds.theme", &self.system_sounds.theme);
        line(
            "system_sounds.volume",
            &self.system_sounds.volume.percent.to_string(),
        );
        let disabled: Vec<&str> = self
            .system_sounds
            .disabled_events
            .iter()
            .map(|e| e.name())
            .collect();
        line("system_sounds.disabled_events", &disabled.join(","));
        line(
            "advanced.sample_rate_hz",
            &self
                .advanced
                .sample_rate_hz
                .map(|hz| hz.to_string())
                .unwrap_or_else(|| "auto".into()),
        );
        line("advanced.bit_depth", &self.advanced.bit_depth.to_string());
        line("advanced.latency", self.advanced.latency.name());
        line(
            "advanced.exclusive_mode",
            bool_text(self.advanced.exclusive_mode),
        );
        line(
            "advanced.bass_boost",
            bool_text(self.advanced.enhancements.bass_boost),
        );
        line(
            "advanced.loudness_equalization",
            bool_text(self.advanced.enhancements.loudness_equalization),
        );
        line(
            "advanced.virtual_surround",
            bool_text(self.advanced.enhancements.virtual_surround),
        );
        for (id, app) in &self.apps {
            line(
                &format!("apps.{id}.volume"),
                &app.volume.percent.to_string(),
            );
            line(&format!("apps.{id}.muted"), bool_text(app.muted));
        }
        out
    }

    /// Strict parse: every unknown key, duplicate, and bad value
    /// is reported. Missing keys fall back to defaults, so older
    /// files keep loading as the model grows.
    pub fn from_config_text(text: &str) -> Result<SoundSettings, Vec<ConfigError>> {
        let mut settings = SoundSettings::default();
        let mut errors = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                errors.push(ConfigError::new(line, "expected key=value"));
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            if !seen.insert(key.to_string()) {
                errors.push(ConfigError::new(key, "duplicate key"));
                continue;
            }
            let result: Result<(), ConfigError> = (|| {
                match key {
                    "version" => {
                        if value != "1" {
                            return Err(ConfigError::new(
                                key,
                                format!("unsupported version {value:?}"),
                            ));
                        }
                    }
                    "output.device" => {
                        settings.output.device_id = if value == "default" {
                            None
                        } else {
                            Some(value.to_string())
                        };
                    }
                    "output.volume" => settings.output.volume = Volume::new(parse_u8(key, value)?),
                    "output.muted" => settings.output.muted = parse_bool(key, value)?,
                    "output.balance" => {
                        let v: i8 = value.parse().map_err(|_| {
                            ConfigError::new(key, format!("expected -100..100, got {value:?}"))
                        })?;
                        if !(-100..=100).contains(&v) {
                            return Err(ConfigError::new(key, format!("balance {v} out of range")));
                        }
                        settings.output.balance = Balance { value: v };
                    }
                    "output.mono" => settings.output.mono = parse_bool(key, value)?,
                    "output.spatial_audio" => {
                        settings.output.spatial_audio = parse_bool(key, value)?
                    }
                    "input.device" => {
                        settings.input.device_id = if value == "default" {
                            None
                        } else {
                            Some(value.to_string())
                        };
                    }
                    "input.level" => settings.input.level = Volume::new(parse_u8(key, value)?),
                    "input.muted" => settings.input.muted = parse_bool(key, value)?,
                    "input.monitor" => settings.input.monitor = parse_bool(key, value)?,
                    "input.noise_suppression" => {
                        settings.input.noise_suppression = parse_bool(key, value)?
                    }
                    "system_sounds.enabled" => {
                        settings.system_sounds.enabled = parse_bool(key, value)?
                    }
                    "system_sounds.theme" => settings.system_sounds.theme = value.to_string(),
                    "system_sounds.volume" => {
                        settings.system_sounds.volume = Volume::new(parse_u8(key, value)?)
                    }
                    "system_sounds.disabled_events" => {
                        if !value.is_empty() {
                            for name in value.split(',') {
                                match SoundEvent::from_name(name) {
                                    Some(event) => {
                                        settings.system_sounds.disabled_events.insert(event);
                                    }
                                    None => {
                                        return Err(ConfigError::new(
                                            key,
                                            format!("unknown sound event {name:?}"),
                                        ))
                                    }
                                }
                            }
                        }
                    }
                    "advanced.sample_rate_hz" => {
                        settings.advanced.sample_rate_hz = if value == "auto" {
                            None
                        } else {
                            Some(value.parse().map_err(|_| {
                                ConfigError::new(key, format!("expected Hz or auto, got {value:?}"))
                            })?)
                        };
                    }
                    "advanced.bit_depth" => settings.advanced.bit_depth = parse_u8(key, value)?,
                    "advanced.latency" => {
                        settings.advanced.latency =
                            LatencyProfile::from_name(value).ok_or_else(|| {
                                ConfigError::new(key, format!("unknown latency profile {value:?}"))
                            })?;
                    }
                    "advanced.exclusive_mode" => {
                        settings.advanced.exclusive_mode = parse_bool(key, value)?
                    }
                    "advanced.bass_boost" => {
                        settings.advanced.enhancements.bass_boost = parse_bool(key, value)?
                    }
                    "advanced.loudness_equalization" => {
                        settings.advanced.enhancements.loudness_equalization =
                            parse_bool(key, value)?
                    }
                    "advanced.virtual_surround" => {
                        settings.advanced.enhancements.virtual_surround = parse_bool(key, value)?
                    }
                    _ => {
                        // apps.<id>.volume / apps.<id>.muted — the id
                        // itself may contain dots, so strip the known
                        // prefix and suffix rather than splitting.
                        let app_key = key.strip_prefix("apps.").and_then(|rest| {
                            rest.strip_suffix(".volume")
                                .map(|id| (id, true))
                                .or_else(|| rest.strip_suffix(".muted").map(|id| (id, false)))
                        });
                        match app_key {
                            Some((id, is_volume)) if is_valid_id(id) => {
                                let app = settings.app_volume_mut(id);
                                if is_volume {
                                    app.volume = Volume::new(parse_u8(key, value)?);
                                } else {
                                    app.muted = parse_bool(key, value)?;
                                }
                            }
                            _ => return Err(ConfigError::new(key, "unknown key")),
                        }
                    }
                }
                Ok(())
            })();
            if let Err(e) = result {
                errors.push(e);
            }
        }
        errors.extend(settings.validate());
        if errors.is_empty() {
            Ok(settings)
        } else {
            Err(errors)
        }
    }
}

// ---------------------------------------------------------------------------
// Linux readout (read-only) + honest platform stubs
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Platform {
    Linux,
    Windows,
    MacOs,
    Other,
}

impl Platform {
    pub fn current() -> Platform {
        if cfg!(target_os = "linux") {
            Platform::Linux
        } else if cfg!(target_os = "windows") {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Other
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Support {
    /// Real implementation exists.
    Supported,
    /// Values can be shown, not changed from here.
    ReadOnly(&'static str),
    /// Preference is stored; nothing consumes it yet.
    Stored(&'static str),
    /// Honest stub: not implemented yet, with the reason.
    NotImplemented(&'static str),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BackendCapabilities {
    pub enumerate_devices: Support,
    pub apply_volume_mute: Support,
    pub apply_device_choice: Support,
    pub input_level_meter: Support,
    pub per_app_volume: Support,
    pub system_sounds: Support,
    pub advanced_format: Support,
}

/// What each platform backend can really do today. The shell (not
/// this module) owns the `wpctl`/`pactl` side effect for volume;
/// everything else on Linux is stored until a PipeWire client
/// exists. Windows/macOS are stubs: model and UI work, applying
/// changes does not (yet).
pub fn backend_capabilities(platform: Platform) -> BackendCapabilities {
    match platform {
        Platform::Linux => BackendCapabilities {
            enumerate_devices: Support::ReadOnly("reads /proc/asound/cards"),
            apply_volume_mute: Support::Stored(
                "shell applies via wpctl then pactl when present; \
                 this module only stores the preference",
            ),
            apply_device_choice: Support::NotImplemented(
                "default-device switching needs a PipeWire/PulseAudio client; preference is stored",
            ),
            input_level_meter: Support::NotImplemented(
                "live input metering needs a PipeWire/PulseAudio client",
            ),
            per_app_volume: Support::Stored(
                "per-stream volume needs a PipeWire client; preferences are stored",
            ),
            system_sounds: Support::Stored("no sound-theme player in the shell yet"),
            advanced_format: Support::Stored(
                "format negotiation belongs to the audio server; preference is stored",
            ),
        },
        Platform::Windows => BackendCapabilities {
            enumerate_devices: Support::NotImplemented(
                "Windows audio backend not written yet (MMDevice / WASAPI)",
            ),
            apply_volume_mute: Support::NotImplemented("Windows audio backend not written yet"),
            apply_device_choice: Support::NotImplemented("Windows audio backend not written yet"),
            input_level_meter: Support::NotImplemented("Windows audio backend not written yet"),
            per_app_volume: Support::NotImplemented("Windows audio backend not written yet"),
            system_sounds: Support::NotImplemented("Windows audio backend not written yet"),
            advanced_format: Support::NotImplemented("Windows audio backend not written yet"),
        },
        Platform::MacOs => BackendCapabilities {
            enumerate_devices: Support::NotImplemented(
                "macOS audio backend not written yet (CoreAudio)",
            ),
            apply_volume_mute: Support::NotImplemented("macOS audio backend not written yet"),
            apply_device_choice: Support::NotImplemented("macOS audio backend not written yet"),
            input_level_meter: Support::NotImplemented("macOS audio backend not written yet"),
            per_app_volume: Support::NotImplemented("macOS audio backend not written yet"),
            system_sounds: Support::NotImplemented("macOS audio backend not written yet"),
            advanced_format: Support::NotImplemented("macOS audio backend not written yet"),
        },
        Platform::Other => BackendCapabilities {
            enumerate_devices: Support::NotImplemented("no audio backend for this platform"),
            apply_volume_mute: Support::NotImplemented("no audio backend for this platform"),
            apply_device_choice: Support::NotImplemented("no audio backend for this platform"),
            input_level_meter: Support::NotImplemented("no audio backend for this platform"),
            per_app_volume: Support::NotImplemented("no audio backend for this platform"),
            system_sounds: Support::NotImplemented("no audio backend for this platform"),
            advanced_format: Support::NotImplemented("no audio backend for this platform"),
        },
    }
}

/// Parse `/proc/asound/cards`. Format (two lines per card):
///
/// ```text
///  0 [PCH            ]: HDA-Intel - HDA Intel PCH
///                       HDA Intel PCH at 0xf7f34000 irq 177
/// ```
///
/// Each card yields one output device; ALSA card presence does
/// not prove an input exists, so inputs are not invented here.
pub fn parse_asound_cards(text: &str) -> Vec<AudioDevice> {
    let mut devices = Vec::new();
    for line in text.lines() {
        let Some(open) = line.find('[') else { continue };
        let Some(close) = line.find(']') else {
            continue;
        };
        if close <= open {
            continue;
        }
        // Card header lines start with the card number.
        if !line[..open].trim().chars().all(|c| c.is_ascii_digit())
            || line[..open].trim().is_empty()
        {
            continue;
        }
        let id = line[open + 1..close].trim();
        if id.is_empty() {
            continue;
        }
        let rest = line[close + 1..].trim_start_matches([':', ' ']);
        // "HDA-Intel - HDA Intel PCH" -> display name after " - ".
        let name = rest.rsplit(" - ").next().unwrap_or(rest).trim();
        let name = if name.is_empty() { id } else { name };
        devices.push(AudioDevice::new(id, name, DeviceKind::Output));
    }
    devices
}

/// Read the live card list. Missing file (no ALSA, container,
/// non-Linux) yields an empty list, never an error: the page
/// shows its empty state and preferences still work.
pub fn read_system_audio_cards() -> Vec<AudioDevice> {
    read_audio_cards_from(Path::new("/proc/asound/cards"))
}

pub fn read_audio_cards_from(path: &Path) -> Vec<AudioDevice> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_asound_cards(&text),
        Err(_) => Vec::new(),
    }
}

/// Parse one `pactl list short sinks` / `... sources` listing:
/// tab-separated `index, name, driver, sample-spec, state`.
/// Pure over caller-captured text; this module never runs pactl.
/// The sample spec (`s16le 2ch 48000Hz`) fills channels/rate
/// when it parses, and a `SUSPENDED`/`IDLE` sink is still
/// available — only `UNAVAILABLE`-style states are not.
pub fn parse_pactl_short(text: &str, kind: DeviceKind) -> Vec<AudioDevice> {
    let mut devices = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() < 2 || fields[0].trim().parse::<u32>().is_err() {
            continue;
        }
        let id = fields[1].trim();
        if id.is_empty() {
            continue;
        }
        // Monitor sources are loopbacks of an output, not mics;
        // listing them as inputs would confuse the picker.
        if kind == DeviceKind::Input && id.ends_with(".monitor") {
            continue;
        }
        let mut device = AudioDevice::new(id, &prettify_device_id(id), kind);
        if let Some(spec) = fields.get(3) {
            for token in spec.split_whitespace() {
                if let Some(ch) = token.strip_suffix("ch") {
                    if let Ok(n) = ch.parse::<u8>() {
                        device.channels = n;
                    }
                }
                if let Some(hz) = token.strip_suffix("Hz") {
                    if let Ok(n) = hz.parse::<u32>() {
                        device.sample_rates_hz = vec![n];
                    }
                }
            }
        }
        if let Some(state) = fields.get(4) {
            device.available = !state.trim().eq_ignore_ascii_case("unavailable");
        }
        devices.push(device);
    }
    devices
}

/// `alsa_output.pci-0000_00_1f.3.analog-stereo` -> a readable
/// fallback label. A real backend supplies proper descriptions;
/// this only keeps the picker honest-but-readable meanwhile.
pub fn prettify_device_id(id: &str) -> String {
    let tail = id.rsplit('.').next().unwrap_or(id);
    let mut label = tail.replace(['-', '_'], " ");
    if label.is_empty() {
        label = id.to_string();
    }
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => label,
    }
}

// ---------------------------------------------------------------------------
// Semantic agent actions, permissions, audit
// ---------------------------------------------------------------------------

/// Deny-by-default: an action runs only if its exact permission
/// was granted. There is no wildcard and no raw-config escape
/// hatch; `ResetAll` is its own permission so "may tweak volume"
/// never implies "may wipe the page".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentPermission {
    ReadSound,
    ModifyVolume,
    ModifyDevices,
    ModifyApps,
    ResetSound,
}

impl AgentPermission {
    pub fn label(self) -> &'static str {
        match self {
            AgentPermission::ReadSound => "read sound settings",
            AgentPermission::ModifyVolume => "change volume/mute",
            AgentPermission::ModifyDevices => "change audio devices and format",
            AgentPermission::ModifyApps => "change per-app volume and system sounds",
            AgentPermission::ResetSound => "reset sound settings",
        }
    }
}

/// Typed, semantic actions an agent may request. Each maps to one
/// user-visible change on this page.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SoundAction {
    GetSettings,
    SetVolume { percent: u8 },
    StepVolume { delta: i16 },
    SetMuted { muted: bool },
    SetBalance { value: i8 },
    SetMono { mono: bool },
    SetOutputDevice { device_id: Option<String> },
    SetInputDevice { device_id: Option<String> },
    SetInputLevel { percent: u8 },
    SetInputMuted { muted: bool },
    SetInputMonitor { monitor: bool },
    SetAppVolume { app_id: String, percent: u8 },
    SetAppMuted { app_id: String, muted: bool },
    SetSystemSounds { enabled: bool },
    SetSystemSoundEvent { event: SoundEvent, enabled: bool },
    SetSampleRate { hz: Option<u32> },
    ResetAll,
}

impl SoundAction {
    pub fn required_permission(&self) -> AgentPermission {
        use SoundAction::*;
        match self {
            GetSettings => AgentPermission::ReadSound,
            SetVolume { .. }
            | StepVolume { .. }
            | SetMuted { .. }
            | SetBalance { .. }
            | SetMono { .. }
            | SetInputLevel { .. }
            | SetInputMuted { .. } => AgentPermission::ModifyVolume,
            SetOutputDevice { .. }
            | SetInputDevice { .. }
            | SetInputMonitor { .. }
            | SetSampleRate { .. } => AgentPermission::ModifyDevices,
            SetAppVolume { .. }
            | SetAppMuted { .. }
            | SetSystemSounds { .. }
            | SetSystemSoundEvent { .. } => AgentPermission::ModifyApps,
            ResetAll => AgentPermission::ResetSound,
        }
    }
    /// Changes a user should confirm first: monitoring a mic can
    /// feed back loudly, and reset discards every preference here.
    pub fn requires_confirmation(&self) -> bool {
        matches!(
            self,
            SoundAction::SetInputMonitor { monitor: true } | SoundAction::ResetAll
        )
    }
    pub fn describe(&self) -> String {
        use SoundAction::*;
        match self {
            GetSettings => "Read sound settings".to_string(),
            SetVolume { percent } => format!("Set volume to {percent}%"),
            StepVolume { delta } => format!("Step volume by {delta:+} points"),
            SetMuted { muted } => if *muted {
                "Mute output"
            } else {
                "Unmute output"
            }
            .to_string(),
            SetBalance { value } => format!("Set balance to {}", Balance::new(*value).label()),
            SetMono { mono } => format!("Turn mono audio {}", if *mono { "on" } else { "off" }),
            SetOutputDevice { device_id } => match device_id {
                Some(id) => format!("Use output device {id}"),
                None => "Use the system default output device".to_string(),
            },
            SetInputDevice { device_id } => match device_id {
                Some(id) => format!("Use input device {id}"),
                None => "Use the system default input device".to_string(),
            },
            SetInputLevel { percent } => format!("Set input level to {percent}%"),
            SetInputMuted { muted } => {
                if *muted { "Mute input" } else { "Unmute input" }.to_string()
            }
            SetInputMonitor { monitor } => {
                format!(
                    "Turn input monitoring {}",
                    if *monitor { "on" } else { "off" }
                )
            }
            SetAppVolume { app_id, percent } => format!("Set {app_id} volume to {percent}%"),
            SetAppMuted { app_id, muted } => {
                format!("{} {app_id}", if *muted { "Mute" } else { "Unmute" })
            }
            SetSystemSounds { enabled } => {
                format!("Turn system sounds {}", if *enabled { "on" } else { "off" })
            }
            SetSystemSoundEvent { event, enabled } => format!(
                "Turn the {} sound {}",
                event.label().to_ascii_lowercase(),
                if *enabled { "on" } else { "off" }
            ),
            SetSampleRate { hz } => match hz {
                Some(hz) => format!("Prefer a {hz} Hz output format (stored)"),
                None => "Let the audio server choose the output format".to_string(),
            },
            ResetAll => "Reset all sound settings to defaults".to_string(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SoundError {
    PermissionDenied(AgentPermission),
    Invalid(Vec<ConfigError>),
}

impl fmt::Display for SoundError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SoundError::PermissionDenied(p) => write!(f, "missing permission: {}", p.label()),
            SoundError::Invalid(errors) => {
                let joined: Vec<String> = errors.iter().map(|e| e.to_string()).collect();
                write!(f, "invalid sound settings: {}", joined.join("; "))
            }
        }
    }
}

impl std::error::Error for SoundError {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AuditOutcome {
    /// Read-only action; nothing changed.
    Read,
    /// Model updated; a backend still has to apply it for real.
    ModelOnly,
    /// Backend confirmed the change on hardware.
    AppliedByBackend,
    /// Rejected (validation or permission); nothing changed.
    Rejected,
}

/// One audit-log entry. The caller supplies the timestamp and
/// actor so this module stays pure and deterministic in tests.
/// Denied attempts are the caller's to log too: `apply_action`
/// returns the error, and the integrator records the denial with
/// `AuditOutcome::Rejected` (audit cannot be disabled).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AuditEntry {
    pub timestamp_unix: u64,
    pub actor: String,
    pub action: String,
    pub permission: AgentPermission,
    pub outcome: AuditOutcome,
    pub detail: Option<String>,
}

impl AuditEntry {
    pub fn to_log_line(&self) -> String {
        format!(
            "{} actor={} page={} permission={:?} outcome={:?} action={:?}{}",
            self.timestamp_unix,
            self.actor,
            PAGE_ID,
            self.permission,
            self.outcome,
            self.action,
            match &self.detail {
                Some(d) => format!(" detail={d:?}"),
                None => String::new(),
            }
        )
    }
}

/// Apply one agent action: check permission (deny by default),
/// mutate a copy, validate the result, and only then commit. On
/// any error the original settings are untouched.
pub fn apply_action(
    settings: &mut SoundSettings,
    action: &SoundAction,
    granted: &[AgentPermission],
    actor: &str,
    timestamp_unix: u64,
) -> Result<AuditEntry, SoundError> {
    let permission = action.required_permission();
    if !granted.contains(&permission) {
        return Err(SoundError::PermissionDenied(permission));
    }
    let mut next = settings.clone();
    use SoundAction::*;
    match action {
        GetSettings => {}
        SetVolume { percent } => {
            next.output.volume = Volume::new(*percent);
            if *percent > 0 {
                next.output.muted = false;
            }
        }
        StepVolume { delta } => next.output.step_volume(*delta),
        SetMuted { muted } => next.output.muted = *muted,
        SetBalance { value } => next.output.balance = Balance::new(*value),
        SetMono { mono } => next.output.mono = *mono,
        SetOutputDevice { device_id } => next.output.device_id = device_id.clone(),
        SetInputDevice { device_id } => next.input.device_id = device_id.clone(),
        SetInputLevel { percent } => next.input.level = Volume::new(*percent),
        SetInputMuted { muted } => {
            next.input.muted = *muted;
            if *muted {
                next.input.monitor = false;
            }
        }
        SetInputMonitor { monitor } => next.input.monitor = *monitor,
        SetAppVolume { app_id, percent } => {
            next.app_volume_mut(app_id).volume = Volume::new(*percent);
        }
        SetAppMuted { app_id, muted } => next.app_volume_mut(app_id).muted = *muted,
        SetSystemSounds { enabled } => next.system_sounds.enabled = *enabled,
        SetSystemSoundEvent { event, enabled } => next.system_sounds.set_event(*event, *enabled),
        SetSampleRate { hz } => next.advanced.sample_rate_hz = *hz,
        ResetAll => next = SoundSettings::default(),
    }
    let errors = next.validate();
    if !errors.is_empty() {
        return Err(SoundError::Invalid(errors));
    }
    let read_only = matches!(action, GetSettings);
    *settings = next;
    Ok(AuditEntry {
        timestamp_unix,
        actor: actor.to_string(),
        action: action.describe(),
        permission,
        outcome: if read_only {
            AuditOutcome::Read
        } else {
            AuditOutcome::ModelOnly
        },
        detail: Some(if read_only {
            settings.summary()
        } else {
            "model updated; platform backend must apply and confirm".to_string()
        }),
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_mirror_existing_shell() {
        let s = SoundSettings::default();
        assert_eq!(s.output.volume.percent, 60);
        assert!(!s.output.muted);
        assert!(s.system_sounds.enabled);
        assert_eq!(s.output.device_id, None);
        assert!(s.validate().is_empty());
    }

    #[test]
    fn row_meta_ids_are_unique_prefixed_and_keyworded() {
        let mut ids = BTreeSet::new();
        for row in ROW_META {
            assert!(row.id.starts_with("sound."), "{}", row.id);
            assert!(ids.insert(row.id), "duplicate {}", row.id);
            assert!(
                KEYWORDS
                    .iter()
                    .any(|(id, words)| *id == row.id && !words.is_empty()),
                "no keywords for {}",
                row.id
            );
        }
    }

    #[test]
    fn volume_db_round_trips() {
        assert_eq!(Volume::new(100).approx_db(), 0.0);
        assert_eq!(Volume::new(0).approx_db(), -120.0);
        for pct in [1u8, 10, 25, 50, 60, 80, 99, 100] {
            let back = Volume::from_approx_db(Volume::new(pct).approx_db());
            assert!(
                (i16::from(back.percent) - i16::from(pct)).abs() <= 1,
                "{pct} -> {back:?}"
            );
        }
        assert_eq!(Volume::from_approx_db(f32::NAN).percent, 0);
        assert_eq!(Volume::from_approx_db(12.0).percent, 100);
    }

    #[test]
    fn balance_gains_attenuate_opposite_channel() {
        assert_eq!(Balance::CENTRE.gains(), (1.0, 1.0));
        assert_eq!(Balance::new(-100).gains(), (1.0, 0.0));
        assert_eq!(Balance::new(100).gains(), (0.0, 1.0));
        assert_eq!(Balance::new(50).label(), "50% right");
        assert_eq!(Balance::new(-25).label(), "25% left");
        assert_eq!(Balance::new(127).value, 100);
    }

    #[test]
    fn stepping_up_unmutes_and_clamps() {
        let mut out = OutputSettings {
            volume: Volume::new(98),
            muted: true,
            ..Default::default()
        };
        out.step_volume(5);
        assert_eq!((out.volume.percent, out.muted), (100, false));
        out.step_volume(-250);
        assert_eq!(out.volume.percent, 0);
        assert_eq!(out.effective_volume().percent, 0);
    }

    #[test]
    fn app_volume_is_relative_to_master() {
        let master = OutputSettings {
            volume: Volume::new(60),
            ..Default::default()
        };
        let app = AppVolume {
            app_id: "player".into(),
            volume: Volume::new(50),
            muted: false,
        };
        assert_eq!(app.effective_percent(&master), 30);
        let muted_master = OutputSettings {
            muted: true,
            ..master.clone()
        };
        assert_eq!(app.effective_percent(&muted_master), 0);
    }

    #[test]
    fn system_sound_events_default_on_and_toggle() {
        let mut sounds = SystemSounds::default();
        assert!(sounds.event_enabled(SoundEvent::Error));
        sounds.set_event(SoundEvent::Error, false);
        assert!(!sounds.event_enabled(SoundEvent::Error));
        sounds.enabled = false;
        assert!(!sounds.event_enabled(SoundEvent::Login));
        assert_eq!(
            SoundEvent::from_name("device-connect"),
            Some(SoundEvent::DeviceConnect)
        );
        assert_eq!(SoundEvent::from_name("nope"), None);
    }

    #[test]
    fn validate_collects_all_problems() {
        let mut s = SoundSettings::default();
        s.output.volume = Volume::new(140);
        s.input.level = Volume::new(101);
        s.advanced.sample_rate_hz = Some(12345);
        s.advanced.bit_depth = 12;
        s.input.monitor = true;
        s.input.muted = true;
        let errors = s.validate();
        assert_eq!(errors.len(), 5, "{errors:?}");
    }

    #[test]
    fn normalized_repairs_without_touching_valid_values() {
        let mut s = SoundSettings::default();
        s.output.volume = Volume::new(200);
        s.output.device_id = Some("bad id!".into());
        s.advanced.sample_rate_hz = Some(1);
        s.apps.insert("bad id".into(), AppVolume::new("bad id"));
        let s = s.normalized();
        assert_eq!(s.output.volume.percent, 100);
        assert_eq!(s.output.device_id, None);
        assert_eq!(s.advanced.sample_rate_hz, None);
        assert!(s.apps.is_empty());
        assert!(s.validate().is_empty());
    }

    #[test]
    fn config_round_trips() {
        let mut s = SoundSettings::default();
        s.output.device_id = Some("alsa_output.pci.analog-stereo".into());
        s.output.balance = Balance::new(-30);
        s.input.monitor = true;
        s.system_sounds.set_event(SoundEvent::Trash, false);
        s.advanced.sample_rate_hz = Some(48000);
        s.app_volume_mut("org.example.Player").volume = Volume::new(35);
        s.app_volume_mut("chat").muted = true;
        let text = s.to_config_text();
        let parsed = SoundSettings::from_config_text(&text).expect("round trip");
        assert_eq!(parsed, s);
        assert_eq!(parsed.to_config_text(), text);
    }

    #[test]
    fn config_missing_keys_use_defaults_and_comments_are_ignored() {
        let s = SoundSettings::from_config_text("# hi\n\noutput.volume=25\n").unwrap();
        assert_eq!(s.output.volume.percent, 25);
        assert_eq!(s.input.level.percent, 80);
    }

    #[test]
    fn config_strictness_reports_unknown_duplicate_and_bad() {
        let errors = SoundSettings::from_config_text(
            "version=1\noutput.volume=50\noutput.volume=51\nbogus.key=1\noutput.muted=maybe\nnoequals\n",
        )
        .unwrap_err();
        assert_eq!(errors.len(), 4, "{errors:?}");
        assert!(SoundSettings::from_config_text("version=2\n").is_err());
        assert!(SoundSettings::from_config_text("output.volume=140\n").is_err());
        assert!(SoundSettings::from_config_text("output.balance=101\n").is_err());
        assert!(SoundSettings::from_config_text("system_sounds.disabled_events=nope\n").is_err());
    }

    #[test]
    fn parse_asound_cards_fixture_and_garbage() {
        let text = " 0 [PCH            ]: HDA-Intel - HDA Intel PCH\n\
                    \x20                     HDA Intel PCH at 0xf7f34000 irq 177\n\
                    \x201 [HDMI           ]: HDA-Intel - HDA ATI HDMI\n\
                    \x20                     HDA ATI HDMI at 0xf7e64000 irq 178\n";
        let devices = parse_asound_cards(text);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].id, "PCH");
        assert_eq!(devices[0].name, "HDA Intel PCH");
        assert_eq!(devices[1].name, "HDA ATI HDMI");
        assert!(parse_asound_cards("").is_empty());
        assert!(parse_asound_cards("no cards here\n[broken").is_empty());
        assert!(read_audio_cards_from(Path::new("/nonexistent/asound/cards")).is_empty());
    }

    #[test]
    fn parse_pactl_short_sinks_and_sources() {
        let sinks = "51\talsa_output.pci-0000_00_1f.3.analog-stereo\tmodule-alsa-card.c\ts16le 2ch 48000Hz\tRUNNING\n\
                     52\talsa_output.usb.headset\tmodule-alsa-card.c\ts24le 2ch 96000Hz\tSUSPENDED\n";
        let devices = parse_pactl_short(sinks, DeviceKind::Output);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].channels, 2);
        assert_eq!(devices[0].sample_rates_hz, vec![48000]);
        assert!(devices[1].available, "suspended is still available");
        let sources = "53\talsa_input.pci.analog-stereo\tmodule-alsa-card.c\ts16le 2ch 44100Hz\tIDLE\n\
                       54\talsa_output.pci.analog-stereo.monitor\tmodule-alsa-card.c\ts16le 2ch 48000Hz\tIDLE\n";
        let inputs = parse_pactl_short(sources, DeviceKind::Input);
        assert_eq!(inputs.len(), 1, "monitor loopback is not a mic");
        assert!(parse_pactl_short("garbage\n", DeviceKind::Output).is_empty());
    }

    #[test]
    fn device_warnings_for_missing_and_unsupported_rate() {
        let mut s = SoundSettings::default();
        s.output.device_id = Some("gone".into());
        assert_eq!(s.device_warnings(&[]).len(), 1);
        let known = vec![AudioDevice {
            sample_rates_hz: vec![44100],
            ..AudioDevice::new("dac", "USB DAC", DeviceKind::Output)
        }];
        s.output.device_id = Some("dac".into());
        s.advanced.sample_rate_hz = Some(192000);
        let warnings = s.device_warnings(&known);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("does not advertise"));
        s.advanced.sample_rate_hz = Some(44100);
        assert!(s.device_warnings(&known).is_empty());
    }

    #[test]
    fn capabilities_are_honest_stubs_off_linux() {
        let linux = backend_capabilities(Platform::Linux);
        assert!(matches!(linux.enumerate_devices, Support::ReadOnly(_)));
        assert!(matches!(linux.per_app_volume, Support::Stored(_)));
        for platform in [Platform::Windows, Platform::MacOs, Platform::Other] {
            let caps = backend_capabilities(platform);
            assert!(matches!(caps.apply_volume_mute, Support::NotImplemented(_)));
            assert!(matches!(caps.enumerate_devices, Support::NotImplemented(_)));
        }
    }

    #[test]
    fn agent_actions_are_deny_by_default() {
        let mut s = SoundSettings::default();
        let action = SoundAction::SetVolume { percent: 30 };
        let err = apply_action(&mut s, &action, &[], "agent", 1).unwrap_err();
        assert_eq!(
            err,
            SoundError::PermissionDenied(AgentPermission::ModifyVolume)
        );
        assert_eq!(s.output.volume.percent, 60, "denied action must not mutate");
        // A read grant does not imply a write grant.
        let err =
            apply_action(&mut s, &action, &[AgentPermission::ReadSound], "agent", 1).unwrap_err();
        assert!(matches!(err, SoundError::PermissionDenied(_)));
    }

    #[test]
    fn agent_action_applies_validates_and_audits() {
        let mut s = SoundSettings::default();
        s.output.muted = true;
        let entry = apply_action(
            &mut s,
            &SoundAction::SetVolume { percent: 45 },
            &[AgentPermission::ModifyVolume],
            "agent-1",
            1_700_000_000,
        )
        .unwrap();
        assert_eq!((s.output.volume.percent, s.output.muted), (45, false));
        assert_eq!(entry.outcome, AuditOutcome::ModelOnly);
        assert!(entry.to_log_line().contains("page=sound"));
        // Invalid value: rejected, original untouched.
        let err = apply_action(
            &mut s,
            &SoundAction::SetVolume { percent: 200 },
            &[AgentPermission::ModifyVolume],
            "agent-1",
            2,
        )
        .unwrap_err();
        assert!(matches!(err, SoundError::Invalid(_)));
        assert_eq!(s.output.volume.percent, 45);
    }

    #[test]
    fn agent_read_and_reset_permissions_are_separate() {
        let mut s = SoundSettings::default();
        s.output.volume = Volume::new(10);
        let entry = apply_action(
            &mut s,
            &SoundAction::GetSettings,
            &[AgentPermission::ReadSound],
            "agent",
            3,
        )
        .unwrap();
        assert_eq!(entry.outcome, AuditOutcome::Read);
        assert!(SoundAction::ResetAll.requires_confirmation());
        assert!(SoundAction::SetInputMonitor { monitor: true }.requires_confirmation());
        assert!(!SoundAction::SetInputMonitor { monitor: false }.requires_confirmation());
        assert!(apply_action(
            &mut s,
            &SoundAction::ResetAll,
            &[AgentPermission::ModifyVolume],
            "agent",
            4,
        )
        .is_err());
        apply_action(
            &mut s,
            &SoundAction::ResetAll,
            &[AgentPermission::ResetSound],
            "agent",
            5,
        )
        .unwrap();
        assert_eq!(s, SoundSettings::default());
    }

    #[test]
    fn muting_input_stops_monitoring() {
        let mut s = SoundSettings::default();
        s.input.monitor = true;
        apply_action(
            &mut s,
            &SoundAction::SetInputMuted { muted: true },
            &[AgentPermission::ModifyVolume],
            "agent",
            6,
        )
        .unwrap();
        assert!(!s.input.monitor);
        assert!(s.validate().is_empty());
    }

    #[test]
    fn advanced_rate_label() {
        let mut adv = AdvancedFormat::default();
        assert_eq!(adv.rate_label(), "Automatic");
        adv.sample_rate_hz = Some(48000);
        assert_eq!(adv.rate_label(), "48 kHz, 16-bit");
        adv.sample_rate_hz = Some(44100);
        assert_eq!(adv.rate_label(), "44.1 kHz, 16-bit");
        adv.sample_rate_hz = Some(192000);
        assert_eq!(adv.rate_label(), "192 kHz, 16-bit");
    }

    #[test]
    fn id_validation() {
        assert!(is_valid_id("alsa_output.pci.analog-stereo"));
        assert!(is_valid_id("org.example.Player"));
        assert!(!is_valid_id(""));
        assert!(!is_valid_id("has space"));
        assert!(!is_valid_id("a=b"));
        assert!(!is_valid_id("-leading"));
    }
}
