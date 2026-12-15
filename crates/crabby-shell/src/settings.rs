//! Crabby Settings / Control Center basics: seven categories
//! (Display, Sound, Network, Personalization, Accounts, Privacy,
//! Accessibility) as a pure model the shell renders generically.
//!
//! Honesty rules: rows that read the real system say so (backlight,
//! `/proc/asound`, `/sys/class/net`, `/etc/passwd`, resolv.conf);
//! rows that only persist a preference say "stored" in their
//! description until a compositor/audio backend applies them.
//! Telemetry is not a preference: Crabby collects none, so the row
//! is locked off.
//!
//! Agent posture: there is deliberately **no** agent API / MCP
//! surface here yet — no permissions model, no confirmation flow,
//! and no audit log. [`apply`] is a human-GUI entry point only and
//! must not be exposed to an agent or MCP tool as-is; rows flagged
//! by [`is_sensitive`] (auto-login, location, microphone, camera)
//! would additionally need per-action human confirmation and an
//! audit entry before any such exposure. Preferences persist to
//! `~/.config/crabby/settings.toml` (foundation Config TOML subset);
//! `CRABBY_SETTINGS_FILE` overrides the path for tests/screenshots.

use std::path::PathBuf;

use foundation::{Config, ConfigValue};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    Display,
    Sound,
    Network,
    Personalization,
    Accounts,
    Privacy,
    Accessibility,
}

impl Category {
    pub const ALL: [Category; 7] = [
        Category::Display,
        Category::Sound,
        Category::Network,
        Category::Personalization,
        Category::Accounts,
        Category::Privacy,
        Category::Accessibility,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Category::Display => "Display",
            Category::Sound => "Sound",
            Category::Network => "Network",
            Category::Personalization => "Personalization",
            Category::Accounts => "Accounts",
            Category::Privacy => "Privacy",
            Category::Accessibility => "Accessibility",
        }
    }
    pub fn from_name(name: &str) -> Option<Category> {
        Category::ALL
            .iter()
            .copied()
            .find(|c| c.label().eq_ignore_ascii_case(name.trim()))
    }
    pub fn index(self) -> usize {
        Category::ALL.iter().position(|c| *c == self).unwrap_or(0)
    }
    pub fn shifted(self, delta: i32) -> Category {
        let n = Category::ALL.len() as i32;
        Category::ALL[(self.index() as i32 + delta).rem_euclid(n) as usize]
    }
}

/// Persisted preferences. Every field has a sane default and is
/// clamped/validated on load, so a hand-edited or corrupt file can
/// never put the shell in a broken state.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub brightness_pct: u8,
    pub night_light: bool,
    pub display_scale_pct: u16,
    pub volume_pct: u8,
    pub muted: bool,
    pub system_sounds: bool,
    pub wifi: bool,
    pub airplane_mode: bool,
    pub theme: String,
    pub accent: String,
    pub wallpaper: String,
    pub auto_login: bool,
    pub location: bool,
    pub microphone: bool,
    pub camera: bool,
    pub text_scale_pct: u16,
    pub high_contrast: bool,
    pub reduce_motion: bool,
    pub large_cursor: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            brightness_pct: 80,
            night_light: false,
            display_scale_pct: 100,
            volume_pct: 60,
            muted: false,
            system_sounds: true,
            wifi: true,
            airplane_mode: false,
            theme: "glass".into(),
            accent: "orange".into(),
            wallpaper: "deep-sea".into(),
            auto_login: false,
            location: false,
            microphone: false,
            camera: false,
            text_scale_pct: 100,
            high_contrast: false,
            reduce_motion: false,
            large_cursor: false,
        }
    }
}

pub const THEMES: [&str; 3] = ["light", "dark", "glass"];
pub const ACCENTS: [&str; 4] = ["orange", "blue", "green", "purple"];
pub const WALLPAPERS: [&str; 4] = ["deep-sea", "sunset", "forest", "mono"];
pub const DISPLAY_SCALES: [u16; 3] = [100, 125, 150];
pub const TEXT_SCALES: [u16; 3] = [100, 115, 130];

fn pick<'a>(value: Option<&str>, allowed: &[&'a str], fallback: &'a str) -> String {
    match value {
        Some(v) if allowed.contains(&v) => v.to_string(),
        _ => fallback.to_string(),
    }
}
fn pick_int(value: Option<i64>, allowed: &[u16], fallback: u16) -> u16 {
    match value {
        Some(v) if allowed.contains(&(v as u16)) => v as u16,
        _ => fallback,
    }
}
fn pct(value: Option<i64>, fallback: u8) -> u8 {
    value.map(|v| v.clamp(0, 100) as u8).unwrap_or(fallback)
}

impl Settings {
    pub fn from_config(cfg: &Config) -> Self {
        let d = Settings::default();
        Self {
            brightness_pct: pct(cfg.get_int("display.brightness_pct"), d.brightness_pct),
            night_light: cfg.get_bool("display.night_light").unwrap_or(d.night_light),
            display_scale_pct: pick_int(
                cfg.get_int("display.scale_pct"),
                &DISPLAY_SCALES,
                d.display_scale_pct,
            ),
            volume_pct: pct(cfg.get_int("sound.volume_pct"), d.volume_pct),
            muted: cfg.get_bool("sound.muted").unwrap_or(d.muted),
            system_sounds: cfg
                .get_bool("sound.system_sounds")
                .unwrap_or(d.system_sounds),
            wifi: cfg.get_bool("network.wifi").unwrap_or(d.wifi),
            airplane_mode: cfg
                .get_bool("network.airplane_mode")
                .unwrap_or(d.airplane_mode),
            theme: pick(cfg.get_string("personalization.theme"), &THEMES, "glass"),
            accent: pick(cfg.get_string("personalization.accent"), &ACCENTS, "orange"),
            wallpaper: pick(
                cfg.get_string("personalization.wallpaper"),
                &WALLPAPERS,
                "deep-sea",
            ),
            auto_login: cfg.get_bool("accounts.auto_login").unwrap_or(d.auto_login),
            location: cfg.get_bool("privacy.location").unwrap_or(d.location),
            microphone: cfg.get_bool("privacy.microphone").unwrap_or(d.microphone),
            camera: cfg.get_bool("privacy.camera").unwrap_or(d.camera),
            text_scale_pct: pick_int(
                cfg.get_int("accessibility.text_scale_pct"),
                &TEXT_SCALES,
                d.text_scale_pct,
            ),
            high_contrast: cfg
                .get_bool("accessibility.high_contrast")
                .unwrap_or(d.high_contrast),
            reduce_motion: cfg
                .get_bool("accessibility.reduce_motion")
                .unwrap_or(d.reduce_motion),
            large_cursor: cfg
                .get_bool("accessibility.large_cursor")
                .unwrap_or(d.large_cursor),
        }
    }

    pub fn to_config(&self) -> Config {
        let mut c = Config::new();
        let mut set = |k: &str, v: ConfigValue| c.set(k, v);
        set(
            "display.brightness_pct",
            ConfigValue::Integer(self.brightness_pct as i64),
        );
        set("display.night_light", ConfigValue::Bool(self.night_light));
        set(
            "display.scale_pct",
            ConfigValue::Integer(self.display_scale_pct as i64),
        );
        set(
            "sound.volume_pct",
            ConfigValue::Integer(self.volume_pct as i64),
        );
        set("sound.muted", ConfigValue::Bool(self.muted));
        set("sound.system_sounds", ConfigValue::Bool(self.system_sounds));
        set("network.wifi", ConfigValue::Bool(self.wifi));
        set(
            "network.airplane_mode",
            ConfigValue::Bool(self.airplane_mode),
        );
        set(
            "personalization.theme",
            ConfigValue::String(self.theme.clone()),
        );
        set(
            "personalization.accent",
            ConfigValue::String(self.accent.clone()),
        );
        set(
            "personalization.wallpaper",
            ConfigValue::String(self.wallpaper.clone()),
        );
        set("accounts.auto_login", ConfigValue::Bool(self.auto_login));
        set("privacy.location", ConfigValue::Bool(self.location));
        set("privacy.microphone", ConfigValue::Bool(self.microphone));
        set("privacy.camera", ConfigValue::Bool(self.camera));
        set(
            "accessibility.text_scale_pct",
            ConfigValue::Integer(self.text_scale_pct as i64),
        );
        set(
            "accessibility.high_contrast",
            ConfigValue::Bool(self.high_contrast),
        );
        set(
            "accessibility.reduce_motion",
            ConfigValue::Bool(self.reduce_motion),
        );
        set(
            "accessibility.large_cursor",
            ConfigValue::Bool(self.large_cursor),
        );
        c
    }

    pub fn file_path() -> PathBuf {
        if let Ok(p) = std::env::var("CRABBY_SETTINGS_FILE") {
            if !p.trim().is_empty() {
                return PathBuf::from(p);
            }
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        PathBuf::from(home).join(".config/crabby/settings.toml")
    }

    /// Missing/corrupt file -> defaults (never a startup failure).
    pub fn load() -> Self {
        std::fs::read_to_string(Self::file_path())
            .ok()
            .and_then(|t| Config::parse(&t).ok())
            .map(|c| Self::from_config(&c))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::file_path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Privacy preferences: owner-only on unix (0600), matching
        // the quarantine/audit handling elsewhere in the suite.
        #[cfg(unix)]
        {
            // (tail via return: cfg'd block is a statement, not tail)
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)?;
            // mode() only applies on creation; tighten existing files.
            use std::os::unix::fs::PermissionsExt;
            let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
            return f.write_all(self.to_config().serialize().as_bytes());
        }
        #[cfg(not(unix))]
        std::fs::write(&path, self.to_config().serialize())
    }
}

// ---------- live system snapshot (read-only, honest) ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Account {
    pub name: String,
    pub uid: u32,
    pub home: String,
    pub shell: String,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// e.g. "1920x1080 (card0-HDMI-A-1)"; empty when no DRM connector.
    pub displays: Vec<String>,
    /// (percent, device name) when a backlight exists.
    pub backlight: Option<(u8, String)>,
    pub audio_cards: Vec<String>,
    pub interfaces: Vec<(String, String)>,
    pub gateway: Option<String>,
    pub dns: Vec<String>,
    pub hostname: String,
    pub current_user: String,
    pub accounts: Vec<Account>,
    pub mem_avail_kb: u64,
    pub mem_total_kb: u64,
    pub cpu_count: usize,
}

/// First mode line of a DRM connector's `modes` file is preferred.
pub fn parse_display_mode(modes: &str) -> Option<String> {
    modes
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string)
}

pub fn backlight_pct(brightness: u64, max: u64) -> Option<u8> {
    if max == 0 {
        return None;
    }
    Some(((brightness.min(max) as u128 * 100 + max as u128 / 2) / max as u128) as u8)
}

/// `/proc/asound/cards`: lines like ` 0 [PCH ]: HDA-Intel - HDA Intel PCH`.
pub fn parse_asound_cards(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((_, rest)) = line.split_once("]:") else {
            continue;
        };
        let name = rest
            .trim()
            .split(" - ")
            .last()
            .unwrap_or(rest.trim())
            .trim();
        if !name.is_empty() {
            out.push(name.to_string());
        }
    }
    out
}

pub fn parse_resolv(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver"))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

/// Default gateway from `/proc/net/route` (little-endian hex IPv4).
pub fn parse_default_gateway(text: &str) -> Option<String> {
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() >= 3 && f[1] == "00000000" && f[2] != "00000000" {
            let v = u32::from_str_radix(f[2], 16).ok()?;
            return Some(format!(
                "{}.{}.{}.{}",
                v & 0xff,
                (v >> 8) & 0xff,
                (v >> 16) & 0xff,
                (v >> 24) & 0xff
            ));
        }
    }
    None
}

/// Human accounts from `/etc/passwd` (uid 1000..60000, real shell).
pub fn parse_passwd(text: &str) -> Vec<Account> {
    let mut out = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split(':').collect();
        if f.len() < 7 {
            continue;
        }
        let Ok(uid) = f[2].parse::<u32>() else {
            continue;
        };
        let shell = f[6].trim();
        if !(1000..60000).contains(&uid) || shell.ends_with("nologin") || shell.ends_with("/false")
        {
            continue;
        }
        out.push(Account {
            name: f[0].to_string(),
            uid,
            home: f[5].to_string(),
            shell: shell.to_string(),
        });
    }
    out.sort_by_key(|a| a.uid);
    out
}

pub fn snapshot() -> Snapshot {
    let mut displays = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/class/drm") {
        let mut names: Vec<_> = rd.flatten().collect();
        names.sort_by_key(|e| e.file_name());
        for e in names {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.contains('-') {
                continue; // card0 itself, not a connector
            }
            let status = std::fs::read_to_string(e.path().join("status")).unwrap_or_default();
            if status.trim() != "connected" {
                continue;
            }
            if let Some(mode) = std::fs::read_to_string(e.path().join("modes"))
                .ok()
                .and_then(|m| parse_display_mode(&m))
            {
                displays.push(format!("{mode} ({name})"));
            }
        }
    }
    let mut backlight = None;
    if let Ok(rd) = std::fs::read_dir("/sys/class/backlight") {
        for e in rd.flatten() {
            let read = |f: &str| {
                std::fs::read_to_string(e.path().join(f))
                    .ok()
                    .and_then(|s| s.trim().parse::<u64>().ok())
            };
            if let (Some(cur), Some(max)) = (read("brightness"), read("max_brightness")) {
                if let Some(p) = backlight_pct(cur, max) {
                    backlight = Some((p, e.file_name().to_string_lossy().into_owned()));
                    break;
                }
            }
        }
    }
    let info = crate::sys_info();
    let accounts = std::fs::read_to_string("/etc/passwd")
        .map(|t| parse_passwd(&t))
        .unwrap_or_default();
    // USER is unset in some sessions; fall back to matching $HOME.
    let current_user = std::env::var("USER")
        .ok()
        .filter(|u| !u.trim().is_empty())
        .or_else(|| {
            let home = std::env::var("HOME").ok()?;
            accounts
                .iter()
                .find(|a| a.home == home)
                .map(|a| a.name.clone())
        })
        .unwrap_or_else(|| "unknown".into());
    Snapshot {
        displays,
        backlight,
        audio_cards: std::fs::read_to_string("/proc/asound/cards")
            .map(|t| parse_asound_cards(&t))
            .unwrap_or_default(),
        interfaces: crate::net_interfaces(),
        gateway: std::fs::read_to_string("/proc/net/route")
            .ok()
            .and_then(|t| parse_default_gateway(&t)),
        dns: std::fs::read_to_string("/etc/resolv.conf")
            .map(|t| parse_resolv(&t))
            .unwrap_or_default(),
        hostname: crate::hostname(),
        current_user,
        accounts,
        mem_avail_kb: info.mem_avail_kb,
        mem_total_kb: info.mem_total_kb,
        cpu_count: info.cpu_count,
    }
}

// ---------- row model the shell renders ----------

#[derive(Clone, Debug, PartialEq)]
pub enum RowKind {
    Info(String),
    Toggle {
        on: bool,
        locked: bool,
    },
    Choice {
        options: Vec<String>,
        selected: usize,
    },
    /// Percent stepper; `frac` drives the mini bar.
    Stepper {
        label: String,
        frac: f32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: &'static str,
    pub label: String,
    pub desc: String,
    pub kind: RowKind,
}

fn info(id: &'static str, label: &str, desc: &str, value: String) -> Row {
    Row {
        id,
        label: label.into(),
        desc: desc.into(),
        kind: RowKind::Info(value),
    }
}
fn toggle(id: &'static str, label: &str, desc: &str, on: bool) -> Row {
    Row {
        id,
        label: label.into(),
        desc: desc.into(),
        kind: RowKind::Toggle { on, locked: false },
    }
}
fn choice(id: &'static str, label: &str, desc: &str, options: &[&str], selected: &str) -> Row {
    Row {
        id,
        label: label.into(),
        desc: desc.into(),
        kind: RowKind::Choice {
            options: options.iter().map(|s| title_case(s)).collect(),
            selected: options.iter().position(|o| *o == selected).unwrap_or(0),
        },
    }
}
fn title_case(s: &str) -> String {
    s.split('-')
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn rows(cat: Category, s: &Settings, snap: &Snapshot) -> Vec<Row> {
    match cat {
        Category::Display => {
            let disp = if snap.displays.is_empty() {
                "No DRM display detected".into()
            } else {
                snap.displays.join(", ")
            };
            let (bright, bdesc) = match &snap.backlight {
                Some((p, dev)) => (*p, format!("Backlight {dev}; applied when writable")),
                None => (
                    s.brightness_pct,
                    "No backlight device; preference stored".into(),
                ),
            };
            vec![
                info(
                    "display.resolution",
                    "Resolution",
                    "Connected displays (DRM)",
                    disp,
                ),
                Row {
                    id: "display.brightness",
                    label: "Brightness".into(),
                    desc: bdesc,
                    kind: RowKind::Stepper {
                        label: format!("{bright}%"),
                        frac: bright as f32 / 100.0,
                    },
                },
                choice(
                    "display.scale",
                    "Scale",
                    "Stored for next session",
                    &["100%", "125%", "150%"],
                    &format!("{}%", s.display_scale_pct),
                ),
                toggle(
                    "display.night_light",
                    "Night light",
                    "Stored; warm filter pending compositor support",
                    s.night_light,
                ),
            ]
        }
        Category::Sound => {
            let out = if snap.audio_cards.is_empty() {
                "No audio device detected".into()
            } else {
                snap.audio_cards.join(", ")
            };
            vec![
                info(
                    "sound.output",
                    "Output device",
                    "From /proc/asound/cards",
                    out,
                ),
                Row {
                    id: "sound.volume",
                    label: "Volume".into(),
                    desc: "Applied via wpctl/pactl when present, else stored".into(),
                    kind: RowKind::Stepper {
                        label: if s.muted {
                            "Muted".into()
                        } else {
                            format!("{}%", s.volume_pct)
                        },
                        frac: if s.muted {
                            0.0
                        } else {
                            s.volume_pct as f32 / 100.0
                        },
                    },
                },
                toggle("sound.muted", "Mute", "Silence output", s.muted),
                toggle(
                    "sound.system_sounds",
                    "System sounds",
                    "Stored preference",
                    s.system_sounds,
                ),
            ]
        }
        Category::Network => {
            let ifaces = if snap.interfaces.is_empty() {
                "No interfaces found".into()
            } else {
                snap.interfaces
                    .iter()
                    .map(|(n, st)| format!("{n} ({st})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            vec![
                info(
                    "network.interfaces",
                    "Interfaces",
                    "From /sys/class/net",
                    ifaces,
                ),
                info(
                    "network.gateway",
                    "Default gateway",
                    "From /proc/net/route",
                    snap.gateway.clone().unwrap_or_else(|| "None".into()),
                ),
                info(
                    "network.dns",
                    "DNS servers",
                    "From /etc/resolv.conf",
                    if snap.dns.is_empty() {
                        "None configured".into()
                    } else {
                        snap.dns.join(", ")
                    },
                ),
                toggle(
                    "network.wifi",
                    "Wi-Fi",
                    "Stored; radio control pending NetworkManager wiring",
                    s.wifi,
                ),
                toggle(
                    "network.airplane",
                    "Airplane mode",
                    "Stored preference",
                    s.airplane_mode,
                ),
            ]
        }
        Category::Personalization => vec![
            choice(
                "personalization.theme",
                "Theme",
                "Applies to shell chrome now",
                &THEMES,
                &s.theme,
            ),
            choice(
                "personalization.accent",
                "Accent color",
                "Applies to shell highlights now",
                &ACCENTS,
                &s.accent,
            ),
            choice(
                "personalization.wallpaper",
                "Wallpaper",
                "Desktop gradient, applies now",
                &WALLPAPERS,
                &s.wallpaper,
            ),
            info(
                "personalization.device",
                "Device name",
                "Hostname",
                snap.hostname.clone(),
            ),
        ],
        Category::Accounts => {
            let me = snap.accounts.iter().find(|a| a.name == snap.current_user);
            let mut v = vec![
                info(
                    "accounts.current",
                    "Signed in as",
                    &format!(
                        "{} · {}",
                        snap.hostname,
                        me.map(|a| a.shell.as_str()).unwrap_or("shell unknown")
                    ),
                    snap.current_user.clone(),
                ),
                info(
                    "accounts.home",
                    "Home folder",
                    "Account home directory",
                    me.map(|a| a.home.clone()).unwrap_or_else(|| {
                        std::env::var("HOME").unwrap_or_else(|_| "unknown".into())
                    }),
                ),
                info(
                    "accounts.others",
                    "Other accounts",
                    "Human users in /etc/passwd",
                    {
                        let others: Vec<&str> = snap
                            .accounts
                            .iter()
                            .filter(|a| a.name != snap.current_user)
                            .map(|a| a.name.as_str())
                            .collect();
                        if others.is_empty() {
                            "None".into()
                        } else {
                            others.join(", ")
                        }
                    },
                ),
                toggle(
                    "accounts.auto_login",
                    "Automatic login",
                    "Stored; display-manager wiring pending",
                    s.auto_login,
                ),
            ];
            v.truncate(5);
            v
        }
        Category::Privacy => vec![
            Row {
                id: "privacy.telemetry",
                label: "Telemetry".into(),
                desc: "Crabby collects none. This cannot be turned on.".into(),
                kind: RowKind::Toggle {
                    on: false,
                    locked: true,
                },
            },
            toggle(
                "privacy.location",
                "Location access",
                "Stored; per-app prompts pending",
                s.location,
            ),
            toggle(
                "privacy.microphone",
                "Microphone access",
                "Stored; per-app prompts pending",
                s.microphone,
            ),
            toggle(
                "privacy.camera",
                "Camera access",
                "Stored; per-app prompts pending",
                s.camera,
            ),
            info(
                "privacy.storage",
                "Where settings live",
                "Local file only, never uploaded",
                "~/.config/crabby/settings.toml".into(),
            ),
        ],
        Category::Accessibility => vec![
            choice(
                "accessibility.text_scale",
                "Text size",
                "Applies to Settings text now",
                &["100%", "115%", "130%"],
                &format!("{}%", s.text_scale_pct),
            ),
            toggle(
                "accessibility.high_contrast",
                "High contrast",
                "Stronger panel contrast, applies now",
                s.high_contrast,
            ),
            toggle(
                "accessibility.reduce_motion",
                "Reduce motion",
                "Stored; animations honor it as they land",
                s.reduce_motion,
            ),
            toggle(
                "accessibility.large_cursor",
                "Large cursor",
                "Stored; compositor cursor pending",
                s.large_cursor,
            ),
        ],
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Toggle,
    Choice(usize),
    Step(i32),
}

/// Side effect the shell must perform after `apply` (beyond saving).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    None,
    Theme,
    Volume,
    Brightness,
}

/// Rows whose change weakens sign-in or grants sensor/location
/// access. Human GUI clicks apply them directly today (stored
/// preferences, not yet system-applied); any future agent/MCP
/// exposure must gate these behind a granted permission, explicit
/// per-action human confirmation, and an audit entry.
pub fn is_sensitive(id: &str) -> bool {
    matches!(
        id,
        "accounts.auto_login" | "privacy.location" | "privacy.microphone" | "privacy.camera"
    )
}

/// Apply one interaction. Returns the effect + a status line.
/// Locked/info rows are no-ops with an explanatory status.
/// Human-GUI only: no permission check, confirmation, or audit —
/// see the module-level agent posture note.
pub fn apply(s: &mut Settings, id: &str, action: Action) -> (Effect, String) {
    let step_pct = |v: u8, d: i32| (v as i32 + d * 5).clamp(0, 100) as u8;
    match (id, action) {
        ("display.brightness", Action::Step(d)) => {
            s.brightness_pct = step_pct(s.brightness_pct, d);
            (
                Effect::Brightness,
                format!("Brightness {}%", s.brightness_pct),
            )
        }
        ("display.scale", Action::Choice(i)) => {
            if let Some(v) = DISPLAY_SCALES.get(i) {
                s.display_scale_pct = *v;
            }
            (
                Effect::None,
                format!("Display scale {}% (stored)", s.display_scale_pct),
            )
        }
        ("display.night_light", Action::Toggle) => {
            s.night_light = !s.night_light;
            (
                Effect::None,
                format!("Night light {} (stored)", on_off(s.night_light)),
            )
        }
        ("sound.volume", Action::Step(d)) => {
            s.volume_pct = step_pct(s.volume_pct, d);
            if d > 0 {
                s.muted = false;
            }
            (Effect::Volume, format!("Volume {}%", s.volume_pct))
        }
        ("sound.muted", Action::Toggle) => {
            s.muted = !s.muted;
            (
                Effect::Volume,
                if s.muted {
                    "Muted".into()
                } else {
                    format!("Volume {}%", s.volume_pct)
                },
            )
        }
        ("sound.system_sounds", Action::Toggle) => {
            s.system_sounds = !s.system_sounds;
            (
                Effect::None,
                format!("System sounds {} (stored)", on_off(s.system_sounds)),
            )
        }
        ("network.wifi", Action::Toggle) => {
            s.wifi = !s.wifi;
            (Effect::None, format!("Wi-Fi {} (stored)", on_off(s.wifi)))
        }
        ("network.airplane", Action::Toggle) => {
            s.airplane_mode = !s.airplane_mode;
            if s.airplane_mode {
                s.wifi = false;
            }
            (
                Effect::None,
                format!("Airplane mode {} (stored)", on_off(s.airplane_mode)),
            )
        }
        ("personalization.theme", Action::Choice(i)) => {
            if let Some(v) = THEMES.get(i) {
                s.theme = v.to_string();
            }
            (Effect::Theme, format!("Theme: {}", title_case(&s.theme)))
        }
        ("personalization.accent", Action::Choice(i)) => {
            if let Some(v) = ACCENTS.get(i) {
                s.accent = v.to_string();
            }
            (Effect::None, format!("Accent: {}", title_case(&s.accent)))
        }
        ("personalization.wallpaper", Action::Choice(i)) => {
            if let Some(v) = WALLPAPERS.get(i) {
                s.wallpaper = v.to_string();
            }
            (
                Effect::None,
                format!("Wallpaper: {}", title_case(&s.wallpaper)),
            )
        }
        ("accounts.auto_login", Action::Toggle) => {
            s.auto_login = !s.auto_login;
            (
                Effect::None,
                format!("Automatic login {} (stored)", on_off(s.auto_login)),
            )
        }
        ("privacy.telemetry", _) => (Effect::None, "Telemetry is always off in Crabby".into()),
        ("privacy.location", Action::Toggle) => {
            s.location = !s.location;
            (
                Effect::None,
                format!("Location access {} (stored)", on_off(s.location)),
            )
        }
        ("privacy.microphone", Action::Toggle) => {
            s.microphone = !s.microphone;
            (
                Effect::None,
                format!("Microphone access {} (stored)", on_off(s.microphone)),
            )
        }
        ("privacy.camera", Action::Toggle) => {
            s.camera = !s.camera;
            (
                Effect::None,
                format!("Camera access {} (stored)", on_off(s.camera)),
            )
        }
        ("accessibility.text_scale", Action::Choice(i)) => {
            if let Some(v) = TEXT_SCALES.get(i) {
                s.text_scale_pct = *v;
            }
            (Effect::None, format!("Text size {}%", s.text_scale_pct))
        }
        ("accessibility.high_contrast", Action::Toggle) => {
            s.high_contrast = !s.high_contrast;
            (
                Effect::None,
                format!("High contrast {}", on_off(s.high_contrast)),
            )
        }
        ("accessibility.reduce_motion", Action::Toggle) => {
            s.reduce_motion = !s.reduce_motion;
            (
                Effect::None,
                format!("Reduce motion {} (stored)", on_off(s.reduce_motion)),
            )
        }
        ("accessibility.large_cursor", Action::Toggle) => {
            s.large_cursor = !s.large_cursor;
            (
                Effect::None,
                format!("Large cursor {} (stored)", on_off(s.large_cursor)),
            )
        }
        _ => (Effect::None, format!("Unknown setting: {id}")),
    }
}

fn on_off(b: bool) -> &'static str {
    if b {
        "on"
    } else {
        "off"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_clamp() {
        let mut s = Settings::default();
        s.volume_pct = 42;
        s.theme = "dark".into();
        s.high_contrast = true;
        let back = Settings::from_config(&Config::parse(&s.to_config().serialize()).unwrap());
        assert_eq!(back, s);
        // Corrupt / out-of-range values fall back or clamp, never panic.
        let bad = Config::parse(
            "[sound]\nvolume_pct = 999\n[personalization]\ntheme = \"neon\"\n[display]\nscale_pct = 137\n",
        )
        .unwrap();
        let s = Settings::from_config(&bad);
        assert_eq!(s.volume_pct, 100);
        assert_eq!(s.theme, "glass");
        assert_eq!(s.display_scale_pct, 100);
    }

    #[test]
    fn parsers() {
        assert_eq!(
            parse_display_mode("1920x1080\n1280x720\n").as_deref(),
            Some("1920x1080")
        );
        assert_eq!(backlight_pct(50, 200), Some(25));
        assert_eq!(backlight_pct(1, 0), None);
        let cards = parse_asound_cards(
            " 0 [PCH            ]: HDA-Intel - HDA Intel PCH\n 1 [HDMI           ]: HDA-Intel - HDA ATI HDMI\n",
        );
        assert_eq!(cards, vec!["HDA Intel PCH", "HDA ATI HDMI"]);
        assert_eq!(
            parse_resolv("# c\nnameserver 1.1.1.1\nnameserver 8.8.8.8\n"),
            vec!["1.1.1.1", "8.8.8.8"]
        );
        // Gateway 192.168.1.1 little-endian hex = 0101A8C0.
        let route = "Iface Destination Gateway Flags\neth0 00000000 0101A8C0 0003\neth0 0001A8C0 00000000 0001\n";
        assert_eq!(parse_default_gateway(route).as_deref(), Some("192.168.1.1"));
        let users = parse_passwd(
            "root:x:0:0:root:/root:/bin/bash\nroshan:x:1000:1000:R:/home/roshan:/bin/bash\nsvc:x:999:999::/home/svc:/usr/sbin/nologin\nnobody:x:65534:65534::/nonexistent:/usr/sbin/nologin\n",
        );
        assert_eq!(users.len(), 1);
        assert_eq!(users[0].name, "roshan");
    }

    #[test]
    fn every_category_has_rows_and_actions_apply() {
        let snap = Snapshot {
            hostname: "crabby".into(),
            current_user: "roshan".into(),
            ..Default::default()
        };
        let mut s = Settings::default();
        for cat in Category::ALL {
            let r = rows(cat, &s, &snap);
            assert!(r.len() >= 4, "{} has {} rows", cat.label(), r.len());
            assert_eq!(Category::from_name(cat.label()), Some(cat));
        }
        // Telemetry is locked: applying does nothing.
        let before = s.clone();
        apply(&mut s, "privacy.telemetry", Action::Toggle);
        assert_eq!(s, before);
        // Steppers clamp; volume-up unmutes; airplane kills wifi pref.
        s.volume_pct = 98;
        s.muted = true;
        let (fx, _) = apply(&mut s, "sound.volume", Action::Step(1));
        assert_eq!((fx, s.volume_pct, s.muted), (Effect::Volume, 100, false));
        apply(&mut s, "network.airplane", Action::Toggle);
        assert!(s.airplane_mode && !s.wifi);
        // Choices validate.
        apply(&mut s, "personalization.theme", Action::Choice(99));
        assert_eq!(s.theme, "glass");
        apply(&mut s, "personalization.theme", Action::Choice(1));
        assert_eq!(s.theme, "dark");
        assert_eq!(Category::Display.shifted(-1), Category::Accessibility);
    }

    #[test]
    fn sensitive_rows_and_safe_defaults() {
        // Deny-by-default posture for sign-in/sensors.
        let s = Settings::default();
        assert!(!s.auto_login && !s.location && !s.microphone && !s.camera);
        for id in [
            "accounts.auto_login",
            "privacy.location",
            "privacy.microphone",
            "privacy.camera",
        ] {
            assert!(is_sensitive(id), "{id}");
        }
        assert!(!is_sensitive("personalization.theme"));
        assert!(!is_sensitive("privacy.telemetry")); // locked, not sensitive-toggleable
        // Unknown ids are an explicit no-op, never a silent mutation.
        let mut s = Settings::default();
        let before = s.clone();
        let (_, status) = apply(&mut s, "privacy.explode", Action::Toggle);
        assert_eq!(s, before);
        assert!(status.contains("Unknown setting"));
    }
}
