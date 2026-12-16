//! Quick-settings model: toggles, sliders, battery / power
//! profile, mutation plans and the calendar-flyout date math.
//!
//! Honesty rules baked into the model:
//! - System mutations (Wi-Fi, Bluetooth, airplane, brightness,
//!   volume, power profile) never run directly. They produce a
//!   [`MutationPlan`] that a human (or a confirmed agent call)
//!   must approve, and even then the executor in this crate is a
//!   labelled stub: it updates the model and records the exact
//!   unprivileged command a real backend would run. Nothing here
//!   invokes sudo or writes to /sys.
//! - Local preferences (Do Not Disturb, night light, dark mode)
//!   are Crabby-owned state and apply immediately, with undo.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Toggle {
    Wifi,
    Bluetooth,
    Airplane,
    DoNotDisturb,
    NightLight,
    DarkMode,
}

impl Toggle {
    pub const ALL: [Toggle; 6] = [
        Toggle::Wifi,
        Toggle::Bluetooth,
        Toggle::Airplane,
        Toggle::DoNotDisturb,
        Toggle::NightLight,
        Toggle::DarkMode,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Toggle::Wifi => "wifi",
            Toggle::Bluetooth => "bluetooth",
            Toggle::Airplane => "airplane",
            Toggle::DoNotDisturb => "dnd",
            Toggle::NightLight => "night-light",
            Toggle::DarkMode => "dark-mode",
        }
    }
    pub fn from_id(s: &str) -> Option<Toggle> {
        Toggle::ALL.into_iter().find(|t| t.id() == s)
    }
    pub fn label(self) -> &'static str {
        match self {
            Toggle::Wifi => "Wi-Fi",
            Toggle::Bluetooth => "Bluetooth",
            Toggle::Airplane => "Airplane mode",
            Toggle::DoNotDisturb => "Do Not Disturb",
            Toggle::NightLight => "Night light",
            Toggle::DarkMode => "Dark mode",
        }
    }
    /// System toggles need a plan + confirmation; Crabby-local
    /// preferences apply immediately.
    pub fn is_system(self) -> bool {
        matches!(self, Toggle::Wifi | Toggle::Bluetooth | Toggle::Airplane)
    }
    pub fn detail(self, on: bool) -> &'static str {
        match (self, on) {
            (Toggle::Wifi, true) => "Radio on",
            (Toggle::Wifi, false) => "Radio off",
            (Toggle::Bluetooth, true) => "Adapter on",
            (Toggle::Bluetooth, false) => "Adapter off",
            (Toggle::Airplane, true) => "All radios off",
            (Toggle::Airplane, false) => "Radios allowed",
            (Toggle::DoNotDisturb, true) => "Banners silenced",
            (Toggle::DoNotDisturb, false) => "Banners shown",
            (Toggle::NightLight, true) => "Warm tint on",
            (Toggle::NightLight, false) => "Warm tint off",
            (Toggle::DarkMode, true) => "Dark theme",
            (Toggle::DarkMode, false) => "Light theme",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slider {
    Brightness,
    Volume,
}

impl Slider {
    pub fn id(self) -> &'static str {
        match self {
            Slider::Brightness => "brightness",
            Slider::Volume => "volume",
        }
    }
    pub fn from_id(s: &str) -> Option<Slider> {
        match s {
            "brightness" => Some(Slider::Brightness),
            "volume" => Some(Slider::Volume),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Slider::Brightness => "Brightness",
            Slider::Volume => "Volume",
        }
    }
    /// Lowest value the UI will plan: a fully black panel or a
    /// silent-but-unmuted output is a trap, so brightness floors
    /// at 5% and mute is its own explicit toggle.
    pub fn floor(self) -> u8 {
        match self {
            Slider::Brightness => 5,
            Slider::Volume => 0,
        }
    }
    pub fn clamp(self, v: i32) -> u8 {
        v.clamp(self.floor() as i32, 100) as u8
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerProfile {
    PowerSaver,
    Balanced,
    Performance,
}

impl PowerProfile {
    pub const ALL: [PowerProfile; 3] = [
        PowerProfile::PowerSaver,
        PowerProfile::Balanced,
        PowerProfile::Performance,
    ];
    pub fn id(self) -> &'static str {
        match self {
            PowerProfile::PowerSaver => "power-saver",
            PowerProfile::Balanced => "balanced",
            PowerProfile::Performance => "performance",
        }
    }
    pub fn from_id(s: &str) -> Option<PowerProfile> {
        PowerProfile::ALL.into_iter().find(|p| p.id() == s)
    }
    pub fn label(self) -> &'static str {
        match self {
            PowerProfile::PowerSaver => "Power saver",
            PowerProfile::Balanced => "Balanced",
            PowerProfile::Performance => "Performance",
        }
    }
    pub fn detail(self) -> &'static str {
        match self {
            PowerProfile::PowerSaver => "Caps clocks, dims sooner",
            PowerProfile::Balanced => "Everyday default",
            PowerProfile::Performance => "Full clocks, fans up",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
    pub plugged: bool,
    /// Minutes remaining estimate, when the source provides one.
    pub minutes_left: Option<u32>,
    pub source: String,
}

impl Battery {
    pub fn label(&self) -> String {
        let state = if self.charging {
            "Charging"
        } else if self.plugged {
            "Plugged in, not charging"
        } else {
            "On battery"
        };
        match self.minutes_left {
            Some(m) if !self.charging => {
                format!("{}% - {state}, about {}", self.percent, fmt_minutes(m))
            }
            Some(m) => format!(
                "{}% - {state}, full in about {}",
                self.percent,
                fmt_minutes(m)
            ),
            None => format!("{}% - {state}", self.percent),
        }
    }
    pub fn is_low(&self) -> bool {
        !self.plugged && self.percent <= 20
    }
}

pub fn fmt_minutes(m: u32) -> String {
    if m < 60 {
        format!("{m} min")
    } else {
        format!("{} h {:02} min", m / 60, m % 60)
    }
}

/// One planned, confirmable change. `command` is shown to the
/// user verbatim; this crate never executes it (stub executor).
#[derive(Clone, Debug, PartialEq)]
pub struct MutationPlan {
    pub title: String,
    pub summary: String,
    pub steps: Vec<String>,
    pub command: String,
    pub reversible: String,
    pub change: Change,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Toggle(Toggle, bool),
    Slider(Slider, u8),
    Muted(bool),
    PowerProfile(PowerProfile),
}

impl Change {
    pub fn describe(&self) -> String {
        match self {
            Change::Toggle(t, on) => format!("{} {}", t.label(), if *on { "on" } else { "off" }),
            Change::Slider(s, v) => format!("{} {v}%", s.label()),
            Change::Muted(m) => {
                if *m {
                    "Mute output".into()
                } else {
                    "Unmute output".into()
                }
            }
            Change::PowerProfile(p) => format!("Power profile: {}", p.label()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuickState {
    pub wifi: bool,
    pub bluetooth: bool,
    pub airplane: bool,
    pub dnd: bool,
    pub night_light: bool,
    pub dark_mode: bool,
    pub brightness: u8,
    pub volume: u8,
    pub muted: bool,
    pub power_profile: PowerProfile,
    pub battery: Option<Battery>,
    /// Wi-Fi/Bluetooth state saved when airplane mode turned on,
    /// restored when it turns off (standard shell behaviour).
    saved_radios: Option<(bool, bool)>,
}

impl Default for QuickState {
    fn default() -> Self {
        Self {
            wifi: true,
            bluetooth: false,
            airplane: false,
            dnd: false,
            night_light: false,
            dark_mode: false,
            brightness: 70,
            volume: 45,
            muted: false,
            power_profile: PowerProfile::Balanced,
            battery: None,
            saved_radios: None,
        }
    }
}

impl QuickState {
    pub fn get(&self, t: Toggle) -> bool {
        match t {
            Toggle::Wifi => self.wifi,
            Toggle::Bluetooth => self.bluetooth,
            Toggle::Airplane => self.airplane,
            Toggle::DoNotDisturb => self.dnd,
            Toggle::NightLight => self.night_light,
            Toggle::DarkMode => self.dark_mode,
        }
    }
    fn set_raw(&mut self, t: Toggle, on: bool) {
        match t {
            Toggle::Wifi => self.wifi = on,
            Toggle::Bluetooth => self.bluetooth = on,
            Toggle::Airplane => self.airplane = on,
            Toggle::DoNotDisturb => self.dnd = on,
            Toggle::NightLight => self.night_light = on,
            Toggle::DarkMode => self.dark_mode = on,
        }
    }
    pub fn slider(&self, s: Slider) -> u8 {
        match s {
            Slider::Brightness => self.brightness,
            Slider::Volume => self.volume,
        }
    }

    /// Build the confirmable plan for a system change. Returns
    /// None when the change is a no-op. Plans never contain sudo:
    /// the real backends (NetworkManager / BlueZ / rfkill via
    /// logind, logind SetBrightness, PipeWire, power-profiles-
    /// daemon) are all unprivileged D-Bus calls for the seat user.
    pub fn plan(&self, change: Change) -> Option<MutationPlan> {
        let (title, summary, steps, command, reversible) = match &change {
            Change::Toggle(t, on) => {
                if self.get(*t) == *on {
                    return None;
                }
                let verb = if *on { "Turn on" } else { "Turn off" };
                let (steps, command) = match t {
                    Toggle::Wifi => (
                        vec![
                            format!(
                                "Ask NetworkManager to {} the Wi-Fi radio",
                                if *on { "enable" } else { "disable" }
                            ),
                            "Existing Wi-Fi connections drop when turning off".into(),
                        ],
                        format!("nmcli radio wifi {}", if *on { "on" } else { "off" }),
                    ),
                    Toggle::Bluetooth => (
                        vec![
                            format!(
                                "Ask BlueZ to {} the adapter",
                                if *on { "power" } else { "unpower" }
                            ),
                            "Paired devices disconnect when turning off".into(),
                        ],
                        format!("bluetoothctl power {}", if *on { "on" } else { "off" }),
                    ),
                    Toggle::Airplane => (
                        vec![
                            if *on {
                                "Block Wi-Fi and Bluetooth radios (rfkill), remembering their current state".into()
                            } else {
                                "Unblock radios and restore the Wi-Fi/Bluetooth state from before airplane mode".into()
                            },
                            "Wired networking is unaffected".into(),
                        ],
                        format!("rfkill {} all", if *on { "block" } else { "unblock" }),
                    ),
                    _ => (vec!["Apply Crabby-local preference".into()], String::new()),
                };
                (
                    format!("{verb} {}", t.label()),
                    format!(
                        "{} is currently {}.",
                        t.label(),
                        if self.get(*t) { "on" } else { "off" }
                    ),
                    steps,
                    command,
                    format!(
                        "Undo restores {} {}.",
                        t.label(),
                        if self.get(*t) { "on" } else { "off" }
                    ),
                )
            }
            Change::Slider(s, v) => {
                let v = s.clamp(*v as i32);
                if self.slider(*s) == v {
                    return None;
                }
                let (steps, command) = match s {
                    Slider::Brightness => (
                        vec![
                            "Ask logind to set the backlight (SetBrightness, unprivileged for the active seat)".into(),
                            format!("Panel goes from {}% to {v}%", self.brightness),
                        ],
                        format!("brightnessctl set {v}%  (via logind in the real backend)"),
                    ),
                    Slider::Volume => (
                        vec![
                            "Ask PipeWire/WirePlumber to set the default sink volume".into(),
                            format!("Output goes from {}% to {v}%", self.volume),
                        ],
                        format!("wpctl set-volume @DEFAULT_AUDIO_SINK@ {v}%"),
                    ),
                };
                (
                    format!("Set {} to {v}%", s.label().to_lowercase()),
                    format!("{} is currently {}%.", s.label(), self.slider(*s)),
                    steps,
                    command,
                    format!("Undo restores {}%.", self.slider(*s)),
                )
            }
            Change::Muted(m) => {
                if self.muted == *m {
                    return None;
                }
                (
                    if *m {
                        "Mute output".into()
                    } else {
                        "Unmute output".into()
                    },
                    format!("Volume stays at {}%.", self.volume),
                    vec!["Ask PipeWire/WirePlumber to toggle sink mute".into()],
                    format!(
                        "wpctl set-mute @DEFAULT_AUDIO_SINK@ {}",
                        if *m { "1" } else { "0" }
                    ),
                    "Undo toggles mute back.".into(),
                )
            }
            Change::PowerProfile(p) => {
                if self.power_profile == *p {
                    return None;
                }
                (
                    format!("Switch to {}", p.label()),
                    format!(
                        "Current profile: {}. {}",
                        self.power_profile.label(),
                        p.detail()
                    ),
                    vec![
                        "Ask power-profiles-daemon to activate the profile".into(),
                        "CPU governor and platform profile follow the daemon".into(),
                    ],
                    format!("powerprofilesctl set {}", p.id()),
                    format!("Undo restores {}.", self.power_profile.label()),
                )
            }
        };
        Some(MutationPlan {
            title,
            summary,
            steps,
            command,
            reversible,
            change,
        })
    }

    /// Apply a confirmed change to the model. This is the stub
    /// executor: it records intent in state, it does not touch
    /// hardware. Returns the inverse change for undo.
    pub fn apply(&mut self, change: &Change) -> Change {
        match change {
            Change::Toggle(t, on) => {
                let prev = self.get(*t);
                match (t, on) {
                    (Toggle::Airplane, true) => {
                        self.saved_radios = Some((self.wifi, self.bluetooth));
                        self.wifi = false;
                        self.bluetooth = false;
                        self.airplane = true;
                    }
                    (Toggle::Airplane, false) => {
                        self.airplane = false;
                        if let Some((w, b)) = self.saved_radios.take() {
                            self.wifi = w;
                            self.bluetooth = b;
                        }
                    }
                    (Toggle::Wifi, true) | (Toggle::Bluetooth, true) => {
                        // Turning a radio on exits airplane mode.
                        self.airplane = false;
                        self.saved_radios = None;
                        self.set_raw(*t, true);
                    }
                    _ => self.set_raw(*t, *on),
                }
                Change::Toggle(*t, prev)
            }
            Change::Slider(s, v) => {
                let prev = self.slider(*s);
                let v = s.clamp(*v as i32);
                match s {
                    Slider::Brightness => self.brightness = v,
                    Slider::Volume => {
                        self.volume = v;
                        if v > 0 {
                            self.muted = false;
                        }
                    }
                }
                Change::Slider(*s, prev)
            }
            Change::Muted(m) => {
                let prev = self.muted;
                self.muted = *m;
                Change::Muted(prev)
            }
            Change::PowerProfile(p) => {
                let prev = self.power_profile;
                self.power_profile = *p;
                Change::PowerProfile(prev)
            }
        }
    }
}

impl QuickState {
    /// Radio state saved when airplane mode turned on (persisted so
    /// turning airplane off after a restart restores it too).
    pub fn saved_radios(&self) -> Option<(bool, bool)> {
        self.saved_radios
    }
    pub fn set_saved_radios(&mut self, saved: Option<(bool, bool)>) {
        self.saved_radios = saved;
    }
    /// Raw setters for the persistence loader only: they bypass
    /// plan/confirm because restoring your own saved settings is
    /// not a new system change. Invariants are repaired after load.
    pub fn set_persisted_toggle(&mut self, t: Toggle, on: bool) {
        self.set_raw(t, on);
    }
    pub fn set_persisted_slider(&mut self, s: Slider, v: u8) {
        match s {
            Slider::Brightness => self.brightness = s.clamp(v as i32),
            Slider::Volume => self.volume = s.clamp(v as i32),
        }
    }

    /// Enforce cross-toggle invariants, returning repair notes.
    /// The one hard invariant: airplane mode on means both radios
    /// off (their pre-airplane state is remembered for restore).
    pub fn repair_invariants(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        if self.airplane && (self.wifi || self.bluetooth) {
            if self.saved_radios.is_none() {
                self.saved_radios = Some((self.wifi, self.bluetooth));
            }
            self.wifi = false;
            self.bluetooth = false;
            notes.push(
                "Airplane mode was on with radios enabled; radios turned off                  (previous radio state remembered)"
                    .into(),
            );
        }
        if !self.airplane && self.saved_radios.is_some() {
            // Saved radios only mean something while airplane is on.
            self.saved_radios = None;
        }
        let b = Slider::Brightness.clamp(self.brightness as i32);
        if b != self.brightness {
            self.brightness = b;
            notes.push("Brightness clamped to the allowed range".into());
        }
        let v = Slider::Volume.clamp(self.volume as i32);
        if v != self.volume {
            self.volume = v;
            notes.push("Volume clamped to the allowed range".into());
        }
        notes
    }

    /// True when a radio toggle is currently blocked by airplane
    /// mode (the tile should render disabled-with-reason, and
    /// turning it on is the gesture that exits airplane mode).
    pub fn radio_blocked(&self, t: Toggle) -> bool {
        self.airplane && matches!(t, Toggle::Wifi | Toggle::Bluetooth)
    }

    /// Detail line for a toggle tile that reflects interdependencies
    /// and is honest about the stub executor for system toggles.
    pub fn effective_detail(&self, t: Toggle) -> String {
        if self.radio_blocked(t) {
            return "Off (airplane mode)".into();
        }
        let base = t.detail(self.get(t));
        if t.is_system() {
            format!("{base} (model only, stub backend)")
        } else {
            base.to_string()
        }
    }

    /// Keyboard step for a slider (e.g. +/- keys, scroll wheel):
    /// returns the change to plan, or None at the limit. Stepping
    /// volume up from muted unmutes via the normal apply path.
    pub fn step_slider(&self, s: Slider, delta: i32) -> Option<Change> {
        let next = s.clamp(self.slider(s) as i32 + delta);
        if next == self.slider(s) && !(s == Slider::Volume && self.muted && delta > 0) {
            None
        } else {
            Some(Change::Slider(s, next))
        }
    }

    /// Power-profile suggestion from battery state. Suggestion
    /// only: the model never switches profiles on its own, and the
    /// UI must present this as a recommendation, not an action
    /// already taken. None when no battery readout exists (desktop
    /// / VM) or the current profile already fits.
    pub fn suggested_power_profile(&self) -> Option<(PowerProfile, &'static str)> {
        let battery = self.battery.as_ref()?;
        if !battery.plugged && battery.percent <= 20 {
            if self.power_profile != PowerProfile::PowerSaver {
                return Some((
                    PowerProfile::PowerSaver,
                    "Battery is low and unplugged; power saver extends runtime",
                ));
            }
            return None;
        }
        if battery.plugged && self.power_profile == PowerProfile::PowerSaver {
            return Some((
                PowerProfile::Balanced,
                "Plugged in; balanced restores full responsiveness",
            ));
        }
        None
    }

    /// One-line status summary for the panel header / tray tooltip.
    pub fn summary_line(&self) -> String {
        let mut parts = Vec::new();
        if self.airplane {
            parts.push("Airplane mode".to_string());
        } else {
            parts.push(if self.wifi { "Wi-Fi on" } else { "Wi-Fi off" }.to_string());
            if self.bluetooth {
                parts.push("Bluetooth on".to_string());
            }
        }
        if self.dnd {
            parts.push("Do Not Disturb".to_string());
        }
        parts.push(format!("Brightness {}%", self.brightness));
        parts.push(if self.muted {
            "Muted".to_string()
        } else {
            format!("Volume {}%", self.volume)
        });
        if let Some(b) = &self.battery {
            parts.push(b.label());
        }
        parts.join(" - ")
    }
}

// ---------- calendar flyout date math (proleptic Gregorian) ----------

pub const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
pub const WEEKDAYS_SHORT: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];
pub const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

pub fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}
pub fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}
/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
/// 0 = Sunday .. 6 = Saturday.
pub fn weekday(y: i64, m: u32, d: u32) -> u32 {
    (days_from_civil(y, m, d) + 4).rem_euclid(7) as u32
}
pub fn add_months(y: i64, m: u32, delta: i64) -> (i64, u32) {
    let total = y * 12 + (m as i64 - 1) + delta;
    (total.div_euclid(12), (total.rem_euclid(12) + 1) as u32)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Civil {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub weekday: u32,
}

pub fn civil_from_unix(unix_secs: i64, offset_min: i32) -> Civil {
    let local = unix_secs + offset_min as i64 * 60;
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    // civil_from_days (Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    Civil {
        year: if m <= 2 { y + 1 } else { y },
        month: m,
        day: d,
        hour: (secs / 3600) as u32,
        minute: ((secs % 3600) / 60) as u32,
        second: (secs % 60) as u32,
        weekday: (days + 4).rem_euclid(7) as u32,
    }
}

impl Civil {
    pub fn time_label(&self, hour12: bool) -> String {
        if hour12 {
            let h = match self.hour % 12 {
                0 => 12,
                h => h,
            };
            format!(
                "{h}:{:02} {}",
                self.minute,
                if self.hour < 12 { "AM" } else { "PM" }
            )
        } else {
            format!("{:02}:{:02}", self.hour, self.minute)
        }
    }
    pub fn date_long(&self) -> String {
        format!(
            "{}, {} {} {}",
            WEEKDAYS[self.weekday as usize],
            MONTHS[(self.month - 1) as usize],
            self.day,
            self.year
        )
    }
}

/// One cell of the 6x7 month grid; `in_month` false for the
/// leading/trailing days borrowed from neighbouring months.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalCell {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub in_month: bool,
}

pub fn month_grid(year: i64, month: u32) -> Vec<CalCell> {
    let first_wd = weekday(year, month, 1) as i64;
    let start = days_from_civil(year, month, 1) - first_wd;
    (0..42)
        .map(|i| {
            let days = start + i;
            let c = civil_from_unix(days * 86_400, 0);
            CalCell {
                year: c.year,
                month: c.month,
                day: c.day,
                in_month: c.month == month,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn airplane_saves_and_restores_radios() {
        let mut s = QuickState {
            wifi: true,
            bluetooth: true,
            ..Default::default()
        };
        s.apply(&Change::Toggle(Toggle::Airplane, true));
        assert!(s.airplane && !s.wifi && !s.bluetooth);
        s.apply(&Change::Toggle(Toggle::Airplane, false));
        assert!(!s.airplane && s.wifi && s.bluetooth);
    }

    #[test]
    fn radio_on_exits_airplane() {
        let mut s = QuickState::default();
        s.apply(&Change::Toggle(Toggle::Airplane, true));
        s.apply(&Change::Toggle(Toggle::Wifi, true));
        assert!(s.wifi && !s.airplane);
    }

    #[test]
    fn plans_are_noop_aware_and_never_sudo() {
        let s = QuickState::default();
        assert!(s.plan(Change::Toggle(Toggle::Wifi, true)).is_none());
        for change in [
            Change::Toggle(Toggle::Wifi, false),
            Change::Toggle(Toggle::Bluetooth, true),
            Change::Toggle(Toggle::Airplane, true),
            Change::Slider(Slider::Brightness, 30),
            Change::Slider(Slider::Volume, 80),
            Change::Muted(true),
            Change::PowerProfile(PowerProfile::Performance),
        ] {
            let plan = s.plan(change).expect("plan");
            assert!(!plan.command.contains("sudo"), "{}", plan.command);
            assert!(!plan.steps.is_empty());
            assert!(!plan.reversible.is_empty());
        }
    }

    #[test]
    fn slider_clamps_and_volume_unmutes() {
        assert_eq!(Slider::Brightness.clamp(0), 5);
        assert_eq!(Slider::Brightness.clamp(250), 100);
        assert_eq!(Slider::Volume.clamp(-3), 0);
        let mut s = QuickState {
            muted: true,
            ..Default::default()
        };
        let inv = s.apply(&Change::Slider(Slider::Volume, 60));
        assert!(!s.muted && s.volume == 60);
        assert_eq!(inv, Change::Slider(Slider::Volume, 45));
    }

    #[test]
    fn undo_inverse_restores() {
        let mut s = QuickState::default();
        let inv = s.apply(&Change::PowerProfile(PowerProfile::PowerSaver));
        s.apply(&inv);
        assert_eq!(s.power_profile, PowerProfile::Balanced);
    }

    #[test]
    fn battery_labels() {
        let b = Battery {
            percent: 82,
            charging: false,
            plugged: false,
            minutes_left: Some(245),
            source: "test".into(),
        };
        assert_eq!(b.label(), "82% - On battery, about 4 h 05 min");
        assert!(!b.is_low());
        let low = Battery {
            percent: 12,
            ..b.clone()
        };
        assert!(low.is_low());
    }

    #[test]
    fn calendar_december_2026() {
        // 2026-12-15 was a Tuesday.
        assert_eq!(weekday(2026, 12, 15), 2);
        assert_eq!(days_in_month(2026, 12), 31);
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
        let grid = month_grid(2026, 12);
        assert_eq!(grid.len(), 42);
        // Dec 1 2026 is a Tuesday, so grid starts Sun Nov 29.
        assert_eq!(
            (grid[0].month, grid[0].day, grid[0].in_month),
            (11, 29, false)
        );
        assert_eq!(
            (grid[2].month, grid[2].day, grid[2].in_month),
            (12, 1, true)
        );
        assert_eq!(add_months(2026, 12, 1), (2027, 1));
        assert_eq!(add_months(2026, 1, -1), (2025, 12));
    }

    #[test]
    fn civil_roundtrip() {
        // 2026-12-15 17:05:30 at UTC-5.
        let c = civil_from_unix(1_797_372_330, -300);
        assert_eq!(
            (c.year, c.month, c.day, c.hour, c.minute),
            (2026, 12, 15, 17, 5)
        );
        assert_eq!(c.time_label(true), "5:05 PM");
        assert_eq!(c.date_long(), "Tuesday, December 15 2026");
    }
    #[test]
    fn interdependencies_detail_step_and_suggestion() {
        let mut state = QuickState::default();
        state.apply(&Change::Toggle(Toggle::Bluetooth, true));
        state.apply(&Change::Toggle(Toggle::Airplane, true));
        assert!(state.radio_blocked(Toggle::Wifi));
        assert_eq!(state.effective_detail(Toggle::Wifi), "Off (airplane mode)");
        assert!(state.effective_detail(Toggle::Airplane).contains("stub"));
        assert_eq!(state.effective_detail(Toggle::NightLight), "Warm tint off");
        assert!(state.summary_line().contains("Airplane mode"));

        // Slider stepping clamps and reports no-op at the limit.
        state.brightness = 98;
        assert_eq!(
            state.step_slider(Slider::Brightness, 10),
            Some(Change::Slider(Slider::Brightness, 100))
        );
        state.brightness = 100;
        assert_eq!(state.step_slider(Slider::Brightness, 10), None);
        // Stepping volume up while muted is a real change (unmute).
        state.muted = true;
        state.volume = 100;
        assert_eq!(
            state.step_slider(Slider::Volume, 5),
            Some(Change::Slider(Slider::Volume, 100))
        );

        // Battery-driven suggestion is advisory and state-aware.
        assert_eq!(state.suggested_power_profile(), None); // no battery readout
        state.battery = Some(Battery {
            percent: 12,
            charging: false,
            plugged: false,
            minutes_left: Some(40),
            source: "test".into(),
        });
        let (profile, why) = state.suggested_power_profile().unwrap();
        assert_eq!(profile, PowerProfile::PowerSaver);
        assert!(why.contains("low"));
        state.apply(&Change::PowerProfile(PowerProfile::PowerSaver));
        assert_eq!(state.suggested_power_profile(), None);
        state.battery.as_mut().unwrap().plugged = true;
        assert_eq!(
            state.suggested_power_profile().unwrap().0,
            PowerProfile::Balanced
        );
    }

    #[test]
    fn repair_invariants_fixes_airplane_and_sliders() {
        let mut state = QuickState {
            airplane: true,
            wifi: true,
            brightness: 0,
            ..QuickState::default()
        };
        let notes = state.repair_invariants();
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(!state.wifi);
        assert_eq!(state.saved_radios(), Some((true, false)));
        assert_eq!(state.brightness, Slider::Brightness.floor());
        // Clean state repairs nothing.
        assert!(QuickState::default().repair_invariants().is_empty());
    }
}
