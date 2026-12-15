//! Crabby Settings: Power & battery completeness model
//! (`settings.power`).
//!
//! Self-contained pure model (std only, no dependencies) covering
//! battery/AC readout, power plans, screen/sleep/hibernate
//! timeouts per power source, lid and power-button actions, and
//! battery-saver thresholds. The shell renders this generically;
//! logind / power-profiles-daemon / the compositor apply it.
//!
//! Honesty rules:
//! - Linux readout helpers only *read*
//!   `/sys/class/power_supply/*/uevent`; they never write to
//!   sysfs. No battery (desktop, VM, container) yields an empty
//!   list and the page shows its empty state — a desktop must
//!   never be shown a fake 100% battery.
//! - Timeouts, plans, and lid actions are stored preferences
//!   until the shell is wired to logind/idle-inhibit and a power
//!   profiles backend; the capability table says which piece is
//!   missing for each row instead of implying it works.
//! - There is deliberately **no agent action to sleep, shut
//!   down, restart, or hibernate the machine**. Agents may read
//!   power state and, with separate grants, change *settings*;
//!   powering off is a human action in the shell UI. Lid/power
//!   button actions that shut down are confirm-gated settings,
//!   and changing them needs its own permission.
//! - Windows/macOS backends are explicit stubs.
//!
//! Persistence is a small `key=value` text format (one key per
//! line, `#` comments). Parsing is strict: unknown keys, duplicate
//! keys, and bad values are all reported, never silently dropped.
//! [`PowerSettings::normalized`] clamps/repairs values constructed
//! in code.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

pub const PAGE_ID: &str = "power";
pub const PAGE_LABEL: &str = "Power & battery";

// ---------------------------------------------------------------------------
// Row classification (integrator lifts this into the registry)
// ---------------------------------------------------------------------------

/// How a row relates to the real system (SETTINGS_CONTROL_PANEL §8.1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RowClass {
    LiveRead,
    Applied,
    AppliedIfBackend,
    /// Stored preference; no consumer yet. Copy must say "Stored".
    Stored,
    Locked,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RowMeta {
    pub id: &'static str,
    pub class: RowClass,
    pub agent_writable: bool,
    pub confirm_gated: bool,
}

pub const ROW_META: &[RowMeta] = &[
    RowMeta {
        id: "power.battery",
        class: RowClass::LiveRead,
        agent_writable: false,
        confirm_gated: false,
    },
    RowMeta {
        id: "power.plan",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "power.screen_off",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "power.sleep",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "power.hibernate",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "power.lid_action",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: true,
    },
    RowMeta {
        id: "power.power_button",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: true,
    },
    RowMeta {
        id: "power.battery_saver",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "power.low_battery",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "power.wake_timers",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "power.usb_suspend",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
];

pub const KEYWORDS: &[(&str, &[&str])] = &[
    (
        "power.battery",
        &["battery", "charge", "battery health", "percent"],
    ),
    (
        "power.plan",
        &[
            "power plan",
            "power mode",
            "performance",
            "balanced",
            "power saver",
        ],
    ),
    (
        "power.screen_off",
        &[
            "screen timeout",
            "turn off screen",
            "display off",
            "blank screen",
        ],
    ),
    ("power.sleep", &["sleep", "suspend", "standby", "idle"]),
    ("power.hibernate", &["hibernate", "hibernation"]),
    ("power.lid_action", &["lid", "close lid", "laptop lid"]),
    ("power.power_button", &["power button", "sleep button"]),
    (
        "power.battery_saver",
        &["battery saver", "energy saver", "low power mode"],
    ),
    (
        "power.low_battery",
        &["low battery", "critical battery", "battery warning"],
    ),
    (
        "power.wake_timers",
        &["wake timers", "wake up", "scheduled wake"],
    ),
    ("power.usb_suspend", &["usb selective suspend", "usb power"]),
];

// ---------------------------------------------------------------------------
// Battery readout (live, read-only)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BatteryStatus {
    Charging,
    Discharging,
    Full,
    NotCharging,
    Unknown,
}

impl BatteryStatus {
    pub fn label(self) -> &'static str {
        match self {
            BatteryStatus::Charging => "Charging",
            BatteryStatus::Discharging => "Discharging",
            BatteryStatus::Full => "Full",
            BatteryStatus::NotCharging => "Not charging",
            BatteryStatus::Unknown => "Unknown",
        }
    }
    /// Kernel `POWER_SUPPLY_STATUS` strings.
    pub fn from_sysfs(text: &str) -> BatteryStatus {
        match text.trim() {
            "Charging" => BatteryStatus::Charging,
            "Discharging" => BatteryStatus::Discharging,
            "Full" => BatteryStatus::Full,
            "Not charging" => BatteryStatus::NotCharging,
            _ => BatteryStatus::Unknown,
        }
    }
}

/// One battery as the kernel reports it. Energy values are
/// microwatt-hours and power is microwatts, exactly as sysfs
/// reports them; conversions happen in the accessor methods so
/// no precision is lost at parse time. Every field beyond name
/// and status is optional: real hardware omits plenty.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BatteryReading {
    pub name: String,
    pub status: BatteryStatus,
    pub present: bool,
    /// `POWER_SUPPLY_CAPACITY`, percent. Clamped to 0..=100 at
    /// parse time (some firmware reports 101+; showing that
    /// would be a lie of a different kind).
    pub capacity_pct: Option<u8>,
    pub energy_now_uwh: Option<u64>,
    pub energy_full_uwh: Option<u64>,
    pub energy_full_design_uwh: Option<u64>,
    /// Charge-based reporting (µAh) for hardware that uses it.
    pub charge_now_uah: Option<u64>,
    pub charge_full_uah: Option<u64>,
    pub charge_full_design_uah: Option<u64>,
    pub power_now_uw: Option<u64>,
    pub voltage_now_uv: Option<u64>,
    pub cycle_count: Option<u32>,
    pub technology: Option<String>,
    pub model_name: Option<String>,
    pub manufacturer: Option<String>,
    pub serial_number: Option<String>,
}

impl BatteryReading {
    pub fn new(name: &str) -> BatteryReading {
        BatteryReading {
            name: name.to_string(),
            status: BatteryStatus::Unknown,
            present: true,
            capacity_pct: None,
            energy_now_uwh: None,
            energy_full_uwh: None,
            energy_full_design_uwh: None,
            charge_now_uah: None,
            charge_full_uah: None,
            charge_full_design_uah: None,
            power_now_uw: None,
            voltage_now_uv: None,
            cycle_count: None,
            technology: None,
            model_name: None,
            manufacturer: None,
            serial_number: None,
        }
    }

    /// Charge percent from the best available source: the
    /// kernel's capacity if present, else energy/charge ratios.
    pub fn percent(&self) -> Option<u8> {
        if let Some(pct) = self.capacity_pct {
            return Some(pct.min(100));
        }
        let ratio = match (self.energy_now_uwh, self.energy_full_uwh) {
            (Some(now), Some(full)) if full > 0 => Some((now, full)),
            _ => match (self.charge_now_uah, self.charge_full_uah) {
                (Some(now), Some(full)) if full > 0 => Some((now, full)),
                _ => None,
            },
        };
        ratio.map(|(now, full)| ((now.saturating_mul(100)) / full).min(100) as u8)
    }

    /// Health: full-charge capacity vs design capacity, percent.
    /// `None` when the hardware does not report both — the UI
    /// must show "not reported", never invent 100%.
    pub fn health_pct(&self) -> Option<u8> {
        let (full, design) = match (self.energy_full_uwh, self.energy_full_design_uwh) {
            (Some(full), Some(design)) if design > 0 => (full, design),
            _ => match (self.charge_full_uah, self.charge_full_design_uah) {
                (Some(full), Some(design)) if design > 0 => (full, design),
                _ => return None,
            },
        };
        Some(((full.saturating_mul(100)) / design).min(100) as u8)
    }

    /// Estimated minutes to empty (discharging) or to full
    /// (charging), from instantaneous power draw. An estimate
    /// from one sample, and labelled as one in [`Self::summary`].
    pub fn estimated_minutes_remaining(&self) -> Option<u32> {
        let power = self.power_now_uw.filter(|p| *p > 0)?;
        let remaining_uwh = match self.status {
            BatteryStatus::Discharging => self.energy_now_uwh?,
            BatteryStatus::Charging => self.energy_full_uwh?.saturating_sub(self.energy_now_uwh?),
            _ => return None,
        };
        // minutes = uWh / uW * 60
        let minutes = (remaining_uwh.saturating_mul(60)) / power;
        Some(minutes.min(u64::from(u32::MAX)) as u32)
    }

    pub fn summary(&self) -> String {
        let pct = match self.percent() {
            Some(pct) => format!("{pct}%"),
            None => "charge unknown".to_string(),
        };
        let mut text = format!(
            "{}: {}, {}",
            self.name,
            pct,
            self.status.label().to_lowercase()
        );
        if let Some(minutes) = self.estimated_minutes_remaining() {
            let verb = if self.status == BatteryStatus::Charging {
                "until full"
            } else {
                "remaining"
            };
            text.push_str(&format!(", about {} {verb}", format_minutes(minutes)));
        }
        if let Some(health) = self.health_pct() {
            text.push_str(&format!(", health {health}%"));
        }
        text
    }
}

/// "2 h 5 min" / "45 min" / "1 min".
pub fn format_minutes(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AcAdapter {
    pub name: String,
    pub online: bool,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct PowerSnapshot {
    pub batteries: Vec<BatteryReading>,
    pub ac_adapters: Vec<AcAdapter>,
}

impl PowerSnapshot {
    pub fn on_ac_power(&self) -> Option<bool> {
        if self.ac_adapters.is_empty() {
            // No adapter reported: a discharging battery implies
            // battery power; anything else is genuinely unknown.
            if self
                .batteries
                .iter()
                .any(|b| b.status == BatteryStatus::Discharging)
            {
                Some(false)
            } else {
                None
            }
        } else {
            Some(self.ac_adapters.iter().any(|a| a.online))
        }
    }
    pub fn has_battery(&self) -> bool {
        self.batteries.iter().any(|b| b.present)
    }
    /// Lowest battery percent (the one that will run out first).
    pub fn lowest_percent(&self) -> Option<u8> {
        self.batteries
            .iter()
            .filter(|b| b.present)
            .filter_map(|b| b.percent())
            .min()
    }
    pub fn summary(&self) -> String {
        if !self.has_battery() {
            return match self.on_ac_power() {
                Some(true) => "On AC power, no battery detected".to_string(),
                _ => "No battery detected".to_string(),
            };
        }
        self.batteries
            .iter()
            .filter(|b| b.present)
            .map(|b| b.summary())
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Parse one `/sys/class/power_supply/<name>/uevent` file
/// (`POWER_SUPPLY_*=value` lines). Returns `None` for supplies
/// that are neither battery nor mains (UPS, USB, …) so callers
/// do not present them as laptop batteries. Pure over text:
/// fixture-testable without hardware.
pub enum PowerSupply {
    Battery(BatteryReading),
    Ac(AcAdapter),
}

pub fn parse_power_supply_uevent(name: &str, text: &str) -> Option<PowerSupply> {
    let mut fields: BTreeMap<&str, &str> = BTreeMap::new();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once('=') {
            fields.insert(key.trim(), value.trim());
        }
    }
    let get_u64 = |key: &str| fields.get(key).and_then(|v| v.parse::<u64>().ok());
    match fields.get("POWER_SUPPLY_TYPE").copied() {
        Some("Battery") => {
            let mut battery = BatteryReading::new(name);
            battery.status = fields
                .get("POWER_SUPPLY_STATUS")
                .map(|s| BatteryStatus::from_sysfs(s))
                .unwrap_or(BatteryStatus::Unknown);
            battery.present = fields.get("POWER_SUPPLY_PRESENT").is_none_or(|v| *v != "0");
            battery.capacity_pct = get_u64("POWER_SUPPLY_CAPACITY").map(|v| v.min(100) as u8);
            battery.energy_now_uwh = get_u64("POWER_SUPPLY_ENERGY_NOW");
            battery.energy_full_uwh = get_u64("POWER_SUPPLY_ENERGY_FULL");
            battery.energy_full_design_uwh = get_u64("POWER_SUPPLY_ENERGY_FULL_DESIGN");
            battery.charge_now_uah = get_u64("POWER_SUPPLY_CHARGE_NOW");
            battery.charge_full_uah = get_u64("POWER_SUPPLY_CHARGE_FULL");
            battery.charge_full_design_uah = get_u64("POWER_SUPPLY_CHARGE_FULL_DESIGN");
            // Some drivers report current instead of power; only
            // use POWER_NOW directly rather than deriving watts
            // from a possibly-stale voltage.
            battery.power_now_uw = get_u64("POWER_SUPPLY_POWER_NOW");
            battery.voltage_now_uv = get_u64("POWER_SUPPLY_VOLTAGE_NOW");
            battery.cycle_count =
                get_u64("POWER_SUPPLY_CYCLE_COUNT").map(|v| v.min(u64::from(u32::MAX)) as u32);
            battery.technology = fields.get("POWER_SUPPLY_TECHNOLOGY").map(|s| s.to_string());
            battery.model_name = fields.get("POWER_SUPPLY_MODEL_NAME").map(|s| s.to_string());
            battery.manufacturer = fields
                .get("POWER_SUPPLY_MANUFACTURER")
                .map(|s| s.to_string());
            battery.serial_number = fields
                .get("POWER_SUPPLY_SERIAL_NUMBER")
                .map(|s| s.to_string());
            Some(PowerSupply::Battery(battery))
        }
        Some("Mains") => Some(PowerSupply::Ac(AcAdapter {
            name: name.to_string(),
            online: fields.get("POWER_SUPPLY_ONLINE").is_some_and(|v| *v == "1"),
        })),
        _ => None,
    }
}

/// Read every supply under `root` (`/sys/class/power_supply` on a
/// real system; a fixture directory in tests). Unreadable entries
/// are skipped, never fatal.
pub fn read_power_supplies(root: &Path) -> PowerSnapshot {
    let mut snapshot = PowerSnapshot::default();
    let Ok(entries) = std::fs::read_dir(root) else {
        return snapshot;
    };
    let mut names: Vec<_> = entries.flatten().collect();
    names.sort_by_key(|e| e.file_name());
    for entry in names {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(text) = std::fs::read_to_string(entry.path().join("uevent")) else {
            continue;
        };
        match parse_power_supply_uevent(&name, &text) {
            Some(PowerSupply::Battery(battery)) => snapshot.batteries.push(battery),
            Some(PowerSupply::Ac(adapter)) => snapshot.ac_adapters.push(adapter),
            None => {}
        }
    }
    snapshot
}

pub fn read_system_power() -> PowerSnapshot {
    read_power_supplies(Path::new("/sys/class/power_supply"))
}

// ---------------------------------------------------------------------------
// Settings model
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PowerSource {
    OnBattery,
    PluggedIn,
}

impl PowerSource {
    pub fn label(self) -> &'static str {
        match self {
            PowerSource::OnBattery => "On battery",
            PowerSource::PluggedIn => "Plugged in",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PowerPlan {
    PowerSaver,
    Balanced,
    Performance,
    /// User-tuned timeouts/processor limits; choosing a preset
    /// plan overwrites timeouts only when the UI asks it to.
    Custom,
}

impl PowerPlan {
    pub const ALL: [PowerPlan; 4] = [
        PowerPlan::PowerSaver,
        PowerPlan::Balanced,
        PowerPlan::Performance,
        PowerPlan::Custom,
    ];
    pub fn label(self) -> &'static str {
        match self {
            PowerPlan::PowerSaver => "Power saver",
            PowerPlan::Balanced => "Balanced",
            PowerPlan::Performance => "Performance",
            PowerPlan::Custom => "Custom",
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            PowerPlan::PowerSaver => "Shorter timeouts and capped processor speed",
            PowerPlan::Balanced => "Everyday timeouts and full processor range",
            PowerPlan::Performance => "Long timeouts and full processor speed",
            PowerPlan::Custom => "Your own timeouts and processor limits",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            PowerPlan::PowerSaver => "power-saver",
            PowerPlan::Balanced => "balanced",
            PowerPlan::Performance => "performance",
            PowerPlan::Custom => "custom",
        }
    }
    pub fn from_name(name: &str) -> Option<PowerPlan> {
        PowerPlan::ALL
            .iter()
            .copied()
            .find(|p| p.name() == name.trim().to_ascii_lowercase())
    }
    /// Timeout/processor preset for this plan. `Custom` has no
    /// preset: it means "whatever the user set".
    pub fn preset(self) -> Option<(Timeouts, ProcessorLimits)> {
        match self {
            PowerPlan::PowerSaver => Some((
                Timeouts {
                    on_battery: TimeoutSet {
                        screen_off_minutes: 3,
                        sleep_minutes: 10,
                        hibernate_minutes: 0,
                    },
                    plugged_in: TimeoutSet {
                        screen_off_minutes: 5,
                        sleep_minutes: 15,
                        hibernate_minutes: 0,
                    },
                },
                ProcessorLimits {
                    min_pct: 5,
                    max_pct: 60,
                },
            )),
            PowerPlan::Balanced => Some((
                Timeouts::default(),
                ProcessorLimits {
                    min_pct: 5,
                    max_pct: 100,
                },
            )),
            PowerPlan::Performance => Some((
                Timeouts {
                    on_battery: TimeoutSet {
                        screen_off_minutes: 15,
                        sleep_minutes: 0,
                        hibernate_minutes: 0,
                    },
                    plugged_in: TimeoutSet {
                        screen_off_minutes: 0,
                        sleep_minutes: 0,
                        hibernate_minutes: 0,
                    },
                },
                ProcessorLimits {
                    min_pct: 50,
                    max_pct: 100,
                },
            )),
            PowerPlan::Custom => None,
        }
    }
}

/// Idle timeouts for one power source. `0` means never — the
/// classic Control Panel convention, kept so values mean the
/// same thing to anyone arriving from Windows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TimeoutSet {
    pub screen_off_minutes: u16,
    pub sleep_minutes: u16,
    pub hibernate_minutes: u16,
}

impl TimeoutSet {
    pub fn label(minutes: u16) -> String {
        if minutes == 0 {
            "Never".to_string()
        } else {
            format!("After {}", format_minutes(u32::from(minutes)))
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Timeouts {
    pub on_battery: TimeoutSet,
    pub plugged_in: TimeoutSet,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            on_battery: TimeoutSet {
                screen_off_minutes: 5,
                sleep_minutes: 15,
                hibernate_minutes: 0,
            },
            plugged_in: TimeoutSet {
                screen_off_minutes: 10,
                sleep_minutes: 30,
                hibernate_minutes: 0,
            },
        }
    }
}

impl Timeouts {
    pub fn for_source(&self, source: PowerSource) -> &TimeoutSet {
        match source {
            PowerSource::OnBattery => &self.on_battery,
            PowerSource::PluggedIn => &self.plugged_in,
        }
    }
    pub fn for_source_mut(&mut self, source: PowerSource) -> &mut TimeoutSet {
        match source {
            PowerSource::OnBattery => &mut self.on_battery,
            PowerSource::PluggedIn => &mut self.plugged_in,
        }
    }
}

/// What closing the lid / pressing a button should do. Stored
/// until logind wiring lands; `Shutdown` and `Hibernate` are
/// confirm-gated wherever they are chosen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PowerAction {
    DoNothing,
    Sleep,
    Hibernate,
    Shutdown,
    LockScreen,
}

impl PowerAction {
    pub const ALL: [PowerAction; 5] = [
        PowerAction::DoNothing,
        PowerAction::Sleep,
        PowerAction::Hibernate,
        PowerAction::Shutdown,
        PowerAction::LockScreen,
    ];
    pub fn label(self) -> &'static str {
        match self {
            PowerAction::DoNothing => "Do nothing",
            PowerAction::Sleep => "Sleep",
            PowerAction::Hibernate => "Hibernate",
            PowerAction::Shutdown => "Shut down",
            PowerAction::LockScreen => "Lock screen",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            PowerAction::DoNothing => "nothing",
            PowerAction::Sleep => "sleep",
            PowerAction::Hibernate => "hibernate",
            PowerAction::Shutdown => "shutdown",
            PowerAction::LockScreen => "lock",
        }
    }
    pub fn from_name(name: &str) -> Option<PowerAction> {
        PowerAction::ALL
            .iter()
            .copied()
            .find(|a| a.name() == name.trim().to_ascii_lowercase())
    }
    /// Actions that can lose unsaved work or take minutes to undo.
    pub fn is_destructive(self) -> bool {
        matches!(self, PowerAction::Shutdown | PowerAction::Hibernate)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ProcessorLimits {
    pub min_pct: u8,
    pub max_pct: u8,
}

impl Default for ProcessorLimits {
    fn default() -> Self {
        ProcessorLimits {
            min_pct: 5,
            max_pct: 100,
        }
    }
}

/// Battery saver: automatic engagement threshold plus what it
/// turns down while active. All stored; nothing consumes it yet,
/// and the row copy must say so.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BatterySaver {
    pub enabled: bool,
    /// Turn saver on automatically at or below this percent.
    /// `0` = manual only.
    pub auto_on_at_pct: u8,
    pub reduce_brightness: bool,
    pub reduce_animations: bool,
    pub limit_background_activity: bool,
}

impl Default for BatterySaver {
    fn default() -> Self {
        BatterySaver {
            enabled: false,
            auto_on_at_pct: 20,
            reduce_brightness: true,
            reduce_animations: true,
            limit_background_activity: true,
        }
    }
}

impl BatterySaver {
    /// Should saver be active right now, given a snapshot?
    /// Manual `enabled` wins; otherwise the threshold applies
    /// only while discharging (saver on AC is pointless).
    pub fn should_be_active(&self, snapshot: &PowerSnapshot) -> bool {
        if self.enabled {
            return true;
        }
        if self.auto_on_at_pct == 0 || snapshot.on_ac_power() == Some(true) {
            return false;
        }
        snapshot
            .lowest_percent()
            .is_some_and(|pct| pct <= self.auto_on_at_pct)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LowBatteryAlerts {
    /// Warn at or below this percent (0 = off).
    pub low_pct: u8,
    /// Urgent warning at or below this percent (0 = off).
    pub critical_pct: u8,
    /// Action at the critical level, once a backend can do it.
    pub critical_action: PowerAction,
}

impl Default for LowBatteryAlerts {
    fn default() -> Self {
        LowBatteryAlerts {
            low_pct: 20,
            critical_pct: 7,
            critical_action: PowerAction::Hibernate,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BatteryAlert {
    None,
    Low,
    Critical,
}

impl LowBatteryAlerts {
    pub fn evaluate(&self, snapshot: &PowerSnapshot) -> BatteryAlert {
        if snapshot.on_ac_power() == Some(true) {
            return BatteryAlert::None;
        }
        let Some(pct) = snapshot.lowest_percent() else {
            return BatteryAlert::None;
        };
        if self.critical_pct > 0 && pct <= self.critical_pct {
            BatteryAlert::Critical
        } else if self.low_pct > 0 && pct <= self.low_pct {
            BatteryAlert::Low
        } else {
            BatteryAlert::None
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PowerSettings {
    pub plan: PowerPlan,
    pub timeouts: Timeouts,
    pub lid_action_on_battery: PowerAction,
    pub lid_action_plugged_in: PowerAction,
    pub power_button_action: PowerAction,
    pub sleep_button_action: PowerAction,
    pub processor: ProcessorLimits,
    pub battery_saver: BatterySaver,
    pub low_battery: LowBatteryAlerts,
    /// Allow timers to wake the machine from sleep (stored).
    pub wake_timers: bool,
    /// USB selective suspend (stored; kernel policy, not ours).
    pub usb_selective_suspend: bool,
    /// Show battery percent next to the tray icon (shell-drawn).
    pub show_percent_in_tray: bool,
    /// Charge limit for battery longevity, percent; 100 = full.
    /// Stored: writing charge thresholds needs a privileged
    /// helper and per-vendor sysfs support.
    pub charge_limit_pct: u8,
}

impl Default for PowerSettings {
    fn default() -> Self {
        PowerSettings {
            plan: PowerPlan::Balanced,
            timeouts: Timeouts::default(),
            // Sleep is the safe lid default; shutdown on lid
            // close surprises people and loses work.
            lid_action_on_battery: PowerAction::Sleep,
            lid_action_plugged_in: PowerAction::Sleep,
            power_button_action: PowerAction::Sleep,
            sleep_button_action: PowerAction::Sleep,
            processor: ProcessorLimits::default(),
            battery_saver: BatterySaver::default(),
            low_battery: LowBatteryAlerts::default(),
            wake_timers: false,
            usb_selective_suspend: true,
            show_percent_in_tray: true,
            charge_limit_pct: 100,
        }
    }
}

impl PowerSettings {
    pub fn lid_action(&self, source: PowerSource) -> PowerAction {
        match source {
            PowerSource::OnBattery => self.lid_action_on_battery,
            PowerSource::PluggedIn => self.lid_action_plugged_in,
        }
    }
    /// Apply a plan and its preset. `Custom` keeps current
    /// timeouts; editing any timeout afterwards should flip the
    /// plan to Custom (see [`PowerSettings::note_manual_edit`]).
    pub fn apply_plan(&mut self, plan: PowerPlan) {
        self.plan = plan;
        if let Some((timeouts, processor)) = plan.preset() {
            self.timeouts = timeouts;
            self.processor = processor;
        }
    }
    /// Call after a manual timeout/processor edit so the plan
    /// label never claims a preset the values no longer match.
    pub fn note_manual_edit(&mut self) {
        if let Some((timeouts, processor)) = self.plan.preset() {
            if self.timeouts != timeouts || self.processor != processor {
                self.plan = PowerPlan::Custom;
            }
        }
    }
    pub fn summary(&self, snapshot: &PowerSnapshot) -> String {
        format!("{} plan; {}", self.plan.label(), snapshot.summary())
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

pub const MAX_TIMEOUT_MINUTES: u16 = 24 * 60;

impl PowerSettings {
    /// Collect *all* problems, so a UI can show them together.
    pub fn validate(&self) -> Vec<ConfigError> {
        let mut errors = Vec::new();
        for (label, set) in [
            ("on_battery", &self.timeouts.on_battery),
            ("plugged_in", &self.timeouts.plugged_in),
        ] {
            for (field, minutes) in [
                ("screen_off_minutes", set.screen_off_minutes),
                ("sleep_minutes", set.sleep_minutes),
                ("hibernate_minutes", set.hibernate_minutes),
            ] {
                if minutes > MAX_TIMEOUT_MINUTES {
                    errors.push(ConfigError::new(
                        &format!("timeouts.{label}.{field}"),
                        format!("timeout {minutes} min exceeds 24 h (0 means never)"),
                    ));
                }
            }
            // Ordering traps: sleeping before the screen blanks,
            // or hibernating before sleeping, means the earlier
            // step can never be observed. Flag, do not forbid
            // silently by reordering the user's values.
            if set.sleep_minutes > 0
                && set.screen_off_minutes > 0
                && set.sleep_minutes < set.screen_off_minutes
            {
                errors.push(ConfigError::new(
                    &format!("timeouts.{label}"),
                    "sleep timeout is shorter than screen-off; the screen would never blank first",
                ));
            }
            if set.hibernate_minutes > 0
                && set.sleep_minutes > 0
                && set.hibernate_minutes < set.sleep_minutes
            {
                errors.push(ConfigError::new(
                    &format!("timeouts.{label}"),
                    "hibernate timeout is shorter than sleep; the machine would never sleep first",
                ));
            }
        }
        if self.processor.min_pct > 100 || self.processor.max_pct > 100 {
            errors.push(ConfigError::new(
                "processor",
                "processor limits are percents, 0..=100",
            ));
        }
        if self.processor.min_pct > self.processor.max_pct {
            errors.push(ConfigError::new(
                "processor",
                format!(
                    "minimum {}% is above maximum {}%",
                    self.processor.min_pct, self.processor.max_pct
                ),
            ));
        }
        if self.battery_saver.auto_on_at_pct > 100 {
            errors.push(ConfigError::new(
                "battery_saver.auto_on_at_pct",
                "percent above 100",
            ));
        }
        if self.low_battery.low_pct > 100 || self.low_battery.critical_pct > 100 {
            errors.push(ConfigError::new("low_battery", "alert percents above 100"));
        }
        if self.low_battery.critical_pct > 0
            && self.low_battery.low_pct > 0
            && self.low_battery.critical_pct >= self.low_battery.low_pct
        {
            errors.push(ConfigError::new(
                "low_battery",
                "critical level must be below the low level",
            ));
        }
        if !(50..=100).contains(&self.charge_limit_pct) {
            errors.push(ConfigError::new(
                "charge_limit_pct",
                format!(
                    "charge limit {}% is outside 50..=100",
                    self.charge_limit_pct
                ),
            ));
        }
        errors
    }

    /// Clamp ranges and repair ordering by raising the later
    /// timeout to match the earlier one. Repair for in-code
    /// construction; config *parsing* stays strict.
    pub fn normalized(mut self) -> Self {
        for set in [&mut self.timeouts.on_battery, &mut self.timeouts.plugged_in] {
            set.screen_off_minutes = set.screen_off_minutes.min(MAX_TIMEOUT_MINUTES);
            set.sleep_minutes = set.sleep_minutes.min(MAX_TIMEOUT_MINUTES);
            set.hibernate_minutes = set.hibernate_minutes.min(MAX_TIMEOUT_MINUTES);
            if set.sleep_minutes > 0 && set.screen_off_minutes > set.sleep_minutes {
                set.screen_off_minutes = set.sleep_minutes;
            }
            if set.hibernate_minutes > 0 && set.sleep_minutes > set.hibernate_minutes {
                set.sleep_minutes = set.hibernate_minutes;
                if set.screen_off_minutes > set.sleep_minutes && set.sleep_minutes > 0 {
                    set.screen_off_minutes = set.sleep_minutes;
                }
            }
        }
        self.processor.min_pct = self.processor.min_pct.min(100);
        self.processor.max_pct = self.processor.max_pct.min(100);
        if self.processor.min_pct > self.processor.max_pct {
            self.processor.min_pct = self.processor.max_pct;
        }
        self.battery_saver.auto_on_at_pct = self.battery_saver.auto_on_at_pct.min(100);
        self.low_battery.low_pct = self.low_battery.low_pct.min(100);
        self.low_battery.critical_pct = self.low_battery.critical_pct.min(100);
        if self.low_battery.critical_pct >= self.low_battery.low_pct && self.low_battery.low_pct > 0
        {
            self.low_battery.critical_pct = self.low_battery.low_pct.saturating_sub(1);
        }
        self.charge_limit_pct = self.charge_limit_pct.clamp(50, 100);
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

impl PowerSettings {
    /// Canonical text form: fixed key order, so equal settings
    /// produce equal text.
    pub fn to_config_text(&self) -> String {
        let mut out = String::from("# Crabby power settings\nversion=1\n");
        let mut line = |key: &str, value: &str| {
            out.push_str(key);
            out.push('=');
            out.push_str(value);
            out.push('\n');
        };
        line("plan", self.plan.name());
        for (label, set) in [
            ("on_battery", &self.timeouts.on_battery),
            ("plugged_in", &self.timeouts.plugged_in),
        ] {
            line(
                &format!("timeouts.{label}.screen_off_minutes"),
                &set.screen_off_minutes.to_string(),
            );
            line(
                &format!("timeouts.{label}.sleep_minutes"),
                &set.sleep_minutes.to_string(),
            );
            line(
                &format!("timeouts.{label}.hibernate_minutes"),
                &set.hibernate_minutes.to_string(),
            );
        }
        line("lid_action.on_battery", self.lid_action_on_battery.name());
        line("lid_action.plugged_in", self.lid_action_plugged_in.name());
        line("power_button_action", self.power_button_action.name());
        line("sleep_button_action", self.sleep_button_action.name());
        line("processor.min_pct", &self.processor.min_pct.to_string());
        line("processor.max_pct", &self.processor.max_pct.to_string());
        line(
            "battery_saver.enabled",
            bool_text(self.battery_saver.enabled),
        );
        line(
            "battery_saver.auto_on_at_pct",
            &self.battery_saver.auto_on_at_pct.to_string(),
        );
        line(
            "battery_saver.reduce_brightness",
            bool_text(self.battery_saver.reduce_brightness),
        );
        line(
            "battery_saver.reduce_animations",
            bool_text(self.battery_saver.reduce_animations),
        );
        line(
            "battery_saver.limit_background_activity",
            bool_text(self.battery_saver.limit_background_activity),
        );
        line("low_battery.low_pct", &self.low_battery.low_pct.to_string());
        line(
            "low_battery.critical_pct",
            &self.low_battery.critical_pct.to_string(),
        );
        line(
            "low_battery.critical_action",
            self.low_battery.critical_action.name(),
        );
        line("wake_timers", bool_text(self.wake_timers));
        line(
            "usb_selective_suspend",
            bool_text(self.usb_selective_suspend),
        );
        line("show_percent_in_tray", bool_text(self.show_percent_in_tray));
        line("charge_limit_pct", &self.charge_limit_pct.to_string());
        out
    }

    /// Strict parse: every unknown key, duplicate, and bad value
    /// is reported. Missing keys fall back to defaults.
    pub fn from_config_text(text: &str) -> Result<PowerSettings, Vec<ConfigError>> {
        let mut map: BTreeMap<String, String> = BTreeMap::new();
        let mut errors = Vec::new();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                errors.push(ConfigError::new(line, "expected key=value"));
                continue;
            };
            let (key, value) = (key.trim().to_string(), value.trim().to_string());
            if map.insert(key.clone(), value).is_some() {
                errors.push(ConfigError::new(&key, "duplicate key"));
            }
        }
        const KNOWN: &[&str] = &[
            "version",
            "plan",
            "timeouts.on_battery.screen_off_minutes",
            "timeouts.on_battery.sleep_minutes",
            "timeouts.on_battery.hibernate_minutes",
            "timeouts.plugged_in.screen_off_minutes",
            "timeouts.plugged_in.sleep_minutes",
            "timeouts.plugged_in.hibernate_minutes",
            "lid_action.on_battery",
            "lid_action.plugged_in",
            "power_button_action",
            "sleep_button_action",
            "processor.min_pct",
            "processor.max_pct",
            "battery_saver.enabled",
            "battery_saver.auto_on_at_pct",
            "battery_saver.reduce_brightness",
            "battery_saver.reduce_animations",
            "battery_saver.limit_background_activity",
            "low_battery.low_pct",
            "low_battery.critical_pct",
            "low_battery.critical_action",
            "wake_timers",
            "usb_selective_suspend",
            "show_percent_in_tray",
            "charge_limit_pct",
        ];
        for key in map.keys() {
            if !KNOWN.contains(&key.as_str()) {
                errors.push(ConfigError::new(key, "unknown key"));
            }
        }

        let mut s = PowerSettings::default();
        let get = |key: &str| map.get(key).map(|v| v.as_str());
        if let Some(value) = get("version") {
            if value != "1" {
                errors.push(ConfigError::new(
                    "version",
                    format!("unsupported version {value:?}"),
                ));
            }
        }
        if let Some(value) = get("plan") {
            match PowerPlan::from_name(value) {
                Some(plan) => s.plan = plan,
                None => errors.push(ConfigError::new(
                    "plan",
                    format!("unknown power plan {value:?}"),
                )),
            }
        }
        let parse_minutes = |key: &str, slot: &mut u16, errors: &mut Vec<ConfigError>| {
            if let Some(value) = get(key) {
                match value.parse::<u16>() {
                    Ok(n) => *slot = n,
                    Err(_) => errors.push(ConfigError::new(
                        key,
                        format!("expected minutes (0 = never), got {value:?}"),
                    )),
                }
            }
        };
        parse_minutes(
            "timeouts.on_battery.screen_off_minutes",
            &mut s.timeouts.on_battery.screen_off_minutes,
            &mut errors,
        );
        parse_minutes(
            "timeouts.on_battery.sleep_minutes",
            &mut s.timeouts.on_battery.sleep_minutes,
            &mut errors,
        );
        parse_minutes(
            "timeouts.on_battery.hibernate_minutes",
            &mut s.timeouts.on_battery.hibernate_minutes,
            &mut errors,
        );
        parse_minutes(
            "timeouts.plugged_in.screen_off_minutes",
            &mut s.timeouts.plugged_in.screen_off_minutes,
            &mut errors,
        );
        parse_minutes(
            "timeouts.plugged_in.sleep_minutes",
            &mut s.timeouts.plugged_in.sleep_minutes,
            &mut errors,
        );
        parse_minutes(
            "timeouts.plugged_in.hibernate_minutes",
            &mut s.timeouts.plugged_in.hibernate_minutes,
            &mut errors,
        );

        let parse_action = |key: &str, slot: &mut PowerAction, errors: &mut Vec<ConfigError>| {
            if let Some(value) = get(key) {
                match PowerAction::from_name(value) {
                    Some(action) => *slot = action,
                    None => errors.push(ConfigError::new(
                        key,
                        format!("unknown power action {value:?}"),
                    )),
                }
            }
        };
        parse_action(
            "lid_action.on_battery",
            &mut s.lid_action_on_battery,
            &mut errors,
        );
        parse_action(
            "lid_action.plugged_in",
            &mut s.lid_action_plugged_in,
            &mut errors,
        );
        parse_action(
            "power_button_action",
            &mut s.power_button_action,
            &mut errors,
        );
        parse_action(
            "sleep_button_action",
            &mut s.sleep_button_action,
            &mut errors,
        );
        parse_action(
            "low_battery.critical_action",
            &mut s.low_battery.critical_action,
            &mut errors,
        );

        let parse_pct = |key: &str, slot: &mut u8, errors: &mut Vec<ConfigError>| {
            if let Some(value) = get(key) {
                match value.parse::<u8>() {
                    Ok(n) => *slot = n,
                    Err(_) => errors.push(ConfigError::new(
                        key,
                        format!("expected a percent, got {value:?}"),
                    )),
                }
            }
        };
        parse_pct("processor.min_pct", &mut s.processor.min_pct, &mut errors);
        parse_pct("processor.max_pct", &mut s.processor.max_pct, &mut errors);
        parse_pct(
            "battery_saver.auto_on_at_pct",
            &mut s.battery_saver.auto_on_at_pct,
            &mut errors,
        );
        parse_pct(
            "low_battery.low_pct",
            &mut s.low_battery.low_pct,
            &mut errors,
        );
        parse_pct(
            "low_battery.critical_pct",
            &mut s.low_battery.critical_pct,
            &mut errors,
        );
        parse_pct("charge_limit_pct", &mut s.charge_limit_pct, &mut errors);

        let parse_bool = |key: &str, slot: &mut bool, errors: &mut Vec<ConfigError>| {
            if let Some(value) = get(key) {
                match value {
                    "true" => *slot = true,
                    "false" => *slot = false,
                    _ => errors.push(ConfigError::new(
                        key,
                        format!("expected true/false, got {value:?}"),
                    )),
                }
            }
        };
        parse_bool(
            "battery_saver.enabled",
            &mut s.battery_saver.enabled,
            &mut errors,
        );
        parse_bool(
            "battery_saver.reduce_brightness",
            &mut s.battery_saver.reduce_brightness,
            &mut errors,
        );
        parse_bool(
            "battery_saver.reduce_animations",
            &mut s.battery_saver.reduce_animations,
            &mut errors,
        );
        parse_bool(
            "battery_saver.limit_background_activity",
            &mut s.battery_saver.limit_background_activity,
            &mut errors,
        );
        parse_bool("wake_timers", &mut s.wake_timers, &mut errors);
        parse_bool(
            "usb_selective_suspend",
            &mut s.usb_selective_suspend,
            &mut errors,
        );
        parse_bool(
            "show_percent_in_tray",
            &mut s.show_percent_in_tray,
            &mut errors,
        );

        errors.extend(s.validate());
        if errors.is_empty() {
            Ok(s)
        } else {
            Err(errors)
        }
    }
}

// ---------------------------------------------------------------------------
// Honest platform capabilities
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
    Supported,
    ReadOnly(&'static str),
    /// Preference is stored; nothing consumes it yet.
    Stored(&'static str),
    NotImplemented(&'static str),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BackendCapabilities {
    pub battery_readout: Support,
    pub apply_plan: Support,
    pub screen_timeout: Support,
    pub sleep_timeout: Support,
    pub lid_action: Support,
    pub battery_saver: Support,
    pub charge_limit: Support,
    pub wake_timers: Support,
}

/// What each platform backend can really do today. On Linux the
/// readout is real and everything that *changes* power behaviour
/// is stored until logind / power-profiles / compositor idle
/// wiring lands. Windows/macOS are stubs.
pub fn backend_capabilities(platform: Platform) -> BackendCapabilities {
    match platform {
        Platform::Linux => BackendCapabilities {
            battery_readout: Support::ReadOnly("reads /sys/class/power_supply"),
            apply_plan: Support::Stored(
                "power-profiles-daemon / cpufreq wiring pending; plan is stored",
            ),
            screen_timeout: Support::Stored(
                "compositor idle protocol wiring pending; timeout is stored",
            ),
            sleep_timeout: Support::Stored("logind idle wiring pending; timeout is stored"),
            lid_action: Support::Stored("logind HandleLidSwitch wiring pending; action is stored"),
            battery_saver: Support::Stored("nothing consumes battery-saver options yet"),
            charge_limit: Support::Stored(
                "writing charge thresholds needs a privileged helper; limit is stored",
            ),
            wake_timers: Support::Stored("RTC wake wiring pending; preference is stored"),
        },
        Platform::Windows => BackendCapabilities {
            battery_readout: Support::NotImplemented(
                "Windows power backend not written yet (GetSystemPowerStatus)",
            ),
            apply_plan: Support::NotImplemented("Windows power backend not written yet"),
            screen_timeout: Support::NotImplemented("Windows power backend not written yet"),
            sleep_timeout: Support::NotImplemented("Windows power backend not written yet"),
            lid_action: Support::NotImplemented("Windows power backend not written yet"),
            battery_saver: Support::NotImplemented("Windows power backend not written yet"),
            charge_limit: Support::NotImplemented("Windows power backend not written yet"),
            wake_timers: Support::NotImplemented("Windows power backend not written yet"),
        },
        Platform::MacOs => BackendCapabilities {
            battery_readout: Support::NotImplemented(
                "macOS power backend not written yet (IOPowerSources)",
            ),
            apply_plan: Support::NotImplemented("macOS power backend not written yet"),
            screen_timeout: Support::NotImplemented("macOS power backend not written yet"),
            sleep_timeout: Support::NotImplemented("macOS power backend not written yet"),
            lid_action: Support::NotImplemented("macOS power backend not written yet"),
            battery_saver: Support::NotImplemented("macOS power backend not written yet"),
            charge_limit: Support::NotImplemented("macOS power backend not written yet"),
            wake_timers: Support::NotImplemented("macOS power backend not written yet"),
        },
        Platform::Other => BackendCapabilities {
            battery_readout: Support::NotImplemented("no power backend for this platform"),
            apply_plan: Support::NotImplemented("no power backend for this platform"),
            screen_timeout: Support::NotImplemented("no power backend for this platform"),
            sleep_timeout: Support::NotImplemented("no power backend for this platform"),
            lid_action: Support::NotImplemented("no power backend for this platform"),
            battery_saver: Support::NotImplemented("no power backend for this platform"),
            charge_limit: Support::NotImplemented("no power backend for this platform"),
            wake_timers: Support::NotImplemented("no power backend for this platform"),
        },
    }
}

// ---------------------------------------------------------------------------
// Semantic agent actions, permissions, audit
// ---------------------------------------------------------------------------

/// Deny-by-default: an action runs only if its exact permission
/// was granted. Reading battery state, changing timeouts/plans,
/// changing lid/button behaviour, and resetting are separate
/// grants. There is no action that powers the machine off.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentPermission {
    ReadPower,
    ModifyTimeouts,
    ModifyPlan,
    /// Lid/button actions: the grant that can make a lid close
    /// shut the machine down, so it stands alone.
    ModifyPowerActions,
    ResetPower,
}

impl AgentPermission {
    pub fn label(self) -> &'static str {
        match self {
            AgentPermission::ReadPower => "read power settings and battery state",
            AgentPermission::ModifyTimeouts => "change screen/sleep timeouts",
            AgentPermission::ModifyPlan => "change power plan and battery saver",
            AgentPermission::ModifyPowerActions => "change lid and power-button actions",
            AgentPermission::ResetPower => "reset power settings",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PowerSettingsAction {
    GetSettings,
    /// Read live battery state. The snapshot is supplied by the
    /// caller (this module's readout), never fabricated here.
    GetBattery,
    SetPlan {
        plan: PowerPlan,
    },
    SetScreenOff {
        source: PowerSource,
        minutes: u16,
    },
    SetSleep {
        source: PowerSource,
        minutes: u16,
    },
    SetHibernate {
        source: PowerSource,
        minutes: u16,
    },
    SetLidAction {
        source: PowerSource,
        action: PowerAction,
    },
    SetPowerButtonAction {
        action: PowerAction,
    },
    SetBatterySaver {
        enabled: bool,
    },
    SetBatterySaverThreshold {
        percent: u8,
    },
    SetChargeLimit {
        percent: u8,
    },
    ResetAll,
}

impl PowerSettingsAction {
    pub fn required_permission(&self) -> AgentPermission {
        use PowerSettingsAction::*;
        match self {
            GetSettings | GetBattery => AgentPermission::ReadPower,
            SetScreenOff { .. } | SetSleep { .. } | SetHibernate { .. } => {
                AgentPermission::ModifyTimeouts
            }
            SetPlan { .. }
            | SetBatterySaver { .. }
            | SetBatterySaverThreshold { .. }
            | SetChargeLimit { .. } => AgentPermission::ModifyPlan,
            SetLidAction { .. } | SetPowerButtonAction { .. } => {
                AgentPermission::ModifyPowerActions
            }
            ResetAll => AgentPermission::ResetPower,
        }
    }
    pub fn requires_confirmation(&self) -> bool {
        use PowerSettingsAction::*;
        match self {
            ResetAll => true,
            SetLidAction { action, .. } | SetPowerButtonAction { action } => {
                action.is_destructive()
            }
            _ => false,
        }
    }
    pub fn describe(&self) -> String {
        use PowerSettingsAction::*;
        match self {
            GetSettings => "Read power settings".to_string(),
            GetBattery => "Read battery state".to_string(),
            SetPlan { plan } => format!("Set power plan to {}", plan.label()),
            SetScreenOff { source, minutes } => format!(
                "{}: turn the screen off {}",
                source.label(),
                TimeoutSet::label(*minutes).to_ascii_lowercase()
            ),
            SetSleep { source, minutes } => format!(
                "{}: sleep {}",
                source.label(),
                TimeoutSet::label(*minutes).to_ascii_lowercase()
            ),
            SetHibernate { source, minutes } => format!(
                "{}: hibernate {}",
                source.label(),
                TimeoutSet::label(*minutes).to_ascii_lowercase()
            ),
            SetLidAction { source, action } => format!(
                "{}: closing the lid will {}",
                source.label(),
                action.label().to_ascii_lowercase()
            ),
            SetPowerButtonAction { action } => {
                format!("Power button will {}", action.label().to_ascii_lowercase())
            }
            SetBatterySaver { enabled } => {
                format!("Turn battery saver {}", if *enabled { "on" } else { "off" })
            }
            SetBatterySaverThreshold { percent } => {
                if *percent == 0 {
                    "Battery saver: manual only".to_string()
                } else {
                    format!("Turn battery saver on automatically at {percent}%")
                }
            }
            SetChargeLimit { percent } => format!("Limit charging to {percent}% (stored)"),
            ResetAll => "Reset all power settings to defaults".to_string(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PowerError {
    PermissionDenied(AgentPermission),
    Invalid(Vec<ConfigError>),
}

impl fmt::Display for PowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PowerError::PermissionDenied(p) => write!(f, "missing permission: {}", p.label()),
            PowerError::Invalid(errors) => {
                let joined: Vec<String> = errors.iter().map(|e| e.to_string()).collect();
                write!(f, "invalid power settings: {}", joined.join("; "))
            }
        }
    }
}

impl std::error::Error for PowerError {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AuditOutcome {
    Read,
    /// Model updated; a backend still has to apply it for real.
    ModelOnly,
    AppliedByBackend,
    Rejected,
}

/// One audit-log entry; caller supplies timestamp and actor.
/// Denied attempts are the caller's to log with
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
/// mutate a copy, validate, and only then commit. `snapshot` is
/// the caller's live readout, used for read summaries; pass a
/// default snapshot when no readout is available and reads will
/// honestly say "no battery detected".
pub fn apply_action(
    settings: &mut PowerSettings,
    snapshot: &PowerSnapshot,
    action: &PowerSettingsAction,
    granted: &[AgentPermission],
    actor: &str,
    timestamp_unix: u64,
) -> Result<AuditEntry, PowerError> {
    let permission = action.required_permission();
    if !granted.contains(&permission) {
        return Err(PowerError::PermissionDenied(permission));
    }
    let mut next = settings.clone();
    use PowerSettingsAction::*;
    match action {
        GetSettings | GetBattery => {}
        SetPlan { plan } => next.apply_plan(*plan),
        SetScreenOff { source, minutes } => {
            next.timeouts.for_source_mut(*source).screen_off_minutes = *minutes;
            next.note_manual_edit();
        }
        SetSleep { source, minutes } => {
            next.timeouts.for_source_mut(*source).sleep_minutes = *minutes;
            next.note_manual_edit();
        }
        SetHibernate { source, minutes } => {
            next.timeouts.for_source_mut(*source).hibernate_minutes = *minutes;
            next.note_manual_edit();
        }
        SetLidAction { source, action } => match source {
            PowerSource::OnBattery => next.lid_action_on_battery = *action,
            PowerSource::PluggedIn => next.lid_action_plugged_in = *action,
        },
        SetPowerButtonAction { action } => next.power_button_action = *action,
        SetBatterySaver { enabled } => next.battery_saver.enabled = *enabled,
        SetBatterySaverThreshold { percent } => next.battery_saver.auto_on_at_pct = *percent,
        SetChargeLimit { percent } => next.charge_limit_pct = *percent,
        ResetAll => next = PowerSettings::default(),
    }
    let errors = next.validate();
    if !errors.is_empty() {
        return Err(PowerError::Invalid(errors));
    }
    let read_only = matches!(action, GetSettings | GetBattery);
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
            settings.summary(snapshot)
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
    use std::collections::BTreeSet;

    const BATTERY_UEVENT: &str = "\
POWER_SUPPLY_NAME=BAT0
POWER_SUPPLY_TYPE=Battery
POWER_SUPPLY_STATUS=Discharging
POWER_SUPPLY_PRESENT=1
POWER_SUPPLY_TECHNOLOGY=Li-poly
POWER_SUPPLY_CYCLE_COUNT=212
POWER_SUPPLY_VOLTAGE_NOW=11400000
POWER_SUPPLY_POWER_NOW=12000000
POWER_SUPPLY_ENERGY_FULL_DESIGN=50000000
POWER_SUPPLY_ENERGY_FULL=45000000
POWER_SUPPLY_ENERGY_NOW=27000000
POWER_SUPPLY_CAPACITY=60
POWER_SUPPLY_MODEL_NAME=ExampleCell
POWER_SUPPLY_MANUFACTURER=ExampleCorp
";

    const AC_UEVENT: &str = "\
POWER_SUPPLY_NAME=AC
POWER_SUPPLY_TYPE=Mains
POWER_SUPPLY_ONLINE=1
";

    #[test]
    fn defaults_are_safe() {
        let s = PowerSettings::default();
        assert_eq!(s.plan, PowerPlan::Balanced);
        assert_eq!(s.lid_action_on_battery, PowerAction::Sleep);
        assert_eq!(s.power_button_action, PowerAction::Sleep);
        assert!(s.validate().is_empty());
    }

    #[test]
    fn row_meta_ids_are_unique_prefixed_and_keyworded() {
        let mut ids = BTreeSet::new();
        for row in ROW_META {
            assert!(row.id.starts_with("power."), "{}", row.id);
            assert!(ids.insert(row.id), "duplicate {}", row.id);
            assert!(
                KEYWORDS
                    .iter()
                    .any(|(id, words)| *id == row.id && !words.is_empty()),
                "no keywords for {}",
                row.id
            );
        }
        // Battery readout is live data, never agent-writable.
        let battery = ROW_META.iter().find(|r| r.id == "power.battery").unwrap();
        assert_eq!(battery.class, RowClass::LiveRead);
        assert!(!battery.agent_writable);
    }

    #[test]
    fn parse_battery_uevent_fixture() {
        let Some(PowerSupply::Battery(battery)) = parse_power_supply_uevent("BAT0", BATTERY_UEVENT)
        else {
            panic!("expected battery");
        };
        assert_eq!(battery.status, BatteryStatus::Discharging);
        assert_eq!(battery.percent(), Some(60));
        assert_eq!(battery.health_pct(), Some(90));
        assert_eq!(battery.cycle_count, Some(212));
        // 27 Wh at 12 W = 2.25 h = 135 min.
        assert_eq!(battery.estimated_minutes_remaining(), Some(135));
        assert!(battery.summary().contains("60%"));
        assert!(battery.summary().contains("health 90%"));
    }

    #[test]
    fn parse_ac_and_ignore_other_supplies() {
        let Some(PowerSupply::Ac(adapter)) = parse_power_supply_uevent("AC", AC_UEVENT) else {
            panic!("expected AC adapter");
        };
        assert!(adapter.online);
        assert!(parse_power_supply_uevent("UPS0", "POWER_SUPPLY_TYPE=UPS\n").is_none());
        assert!(parse_power_supply_uevent("BAT0", "garbage\n").is_none());
        assert!(parse_power_supply_uevent("BAT0", "").is_none());
    }

    #[test]
    fn percent_falls_back_to_energy_ratio_and_clamps() {
        let mut battery = BatteryReading::new("BAT1");
        battery.energy_now_uwh = Some(15_000_000);
        battery.energy_full_uwh = Some(50_000_000);
        assert_eq!(battery.percent(), Some(30));
        battery.capacity_pct = Some(101);
        assert_eq!(
            battery.percent(),
            Some(100),
            "firmware over-report is clamped"
        );
        let empty = BatteryReading::new("BAT2");
        assert_eq!(empty.percent(), None);
        assert_eq!(empty.health_pct(), None, "health is never invented");
        assert_eq!(empty.estimated_minutes_remaining(), None);
    }

    #[test]
    fn charging_estimate_counts_up_to_full() {
        let mut battery = BatteryReading::new("BAT0");
        battery.status = BatteryStatus::Charging;
        battery.energy_now_uwh = Some(30_000_000);
        battery.energy_full_uwh = Some(50_000_000);
        battery.power_now_uw = Some(20_000_000);
        assert_eq!(battery.estimated_minutes_remaining(), Some(60));
        battery.status = BatteryStatus::Full;
        assert_eq!(battery.estimated_minutes_remaining(), None);
    }

    #[test]
    fn snapshot_without_battery_is_honest() {
        let snapshot = PowerSnapshot::default();
        assert!(!snapshot.has_battery());
        assert_eq!(snapshot.on_ac_power(), None);
        assert_eq!(snapshot.summary(), "No battery detected");
        let desktop = PowerSnapshot {
            batteries: Vec::new(),
            ac_adapters: vec![AcAdapter {
                name: "AC".into(),
                online: true,
            }],
        };
        assert_eq!(desktop.summary(), "On AC power, no battery detected");
        assert_eq!(desktop.on_ac_power(), Some(true));
    }

    #[test]
    fn read_power_supplies_from_fixture_dir() {
        let root = std::env::temp_dir().join(format!("crabby-power-test-{}", std::process::id()));
        let bat = root.join("BAT0");
        let ac = root.join("AC");
        std::fs::create_dir_all(&bat).unwrap();
        std::fs::create_dir_all(&ac).unwrap();
        std::fs::write(bat.join("uevent"), BATTERY_UEVENT).unwrap();
        std::fs::write(ac.join("uevent"), AC_UEVENT).unwrap();
        let snapshot = read_power_supplies(&root);
        assert_eq!(snapshot.batteries.len(), 1);
        assert_eq!(snapshot.ac_adapters.len(), 1);
        assert_eq!(snapshot.lowest_percent(), Some(60));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            read_power_supplies(Path::new("/nonexistent/power_supply")),
            PowerSnapshot::default()
        );
    }

    #[test]
    fn plan_presets_and_manual_edit_flips_to_custom() {
        let mut s = PowerSettings::default();
        s.apply_plan(PowerPlan::PowerSaver);
        assert_eq!(s.timeouts.on_battery.screen_off_minutes, 3);
        assert_eq!(s.processor.max_pct, 60);
        s.timeouts.on_battery.screen_off_minutes = 4;
        s.note_manual_edit();
        assert_eq!(s.plan, PowerPlan::Custom);
        // Custom has no preset and keeps values.
        let before = s.timeouts;
        s.apply_plan(PowerPlan::Custom);
        assert_eq!(s.timeouts, before);
        for plan in PowerPlan::ALL {
            assert_eq!(PowerPlan::from_name(plan.name()), Some(plan));
        }
    }

    #[test]
    fn timeout_labels() {
        assert_eq!(TimeoutSet::label(0), "Never");
        assert_eq!(TimeoutSet::label(5), "After 5 min");
        assert_eq!(TimeoutSet::label(90), "After 1 h 30 min");
        assert_eq!(format_minutes(60), "1 h");
    }

    #[test]
    fn battery_saver_and_alert_evaluation() {
        let mut battery = BatteryReading::new("BAT0");
        battery.status = BatteryStatus::Discharging;
        battery.capacity_pct = Some(15);
        let snapshot = PowerSnapshot {
            batteries: vec![battery],
            ac_adapters: Vec::new(),
        };
        let saver = BatterySaver::default();
        assert!(
            saver.should_be_active(&snapshot),
            "15% <= 20% threshold, discharging"
        );
        let alerts = LowBatteryAlerts::default();
        assert_eq!(alerts.evaluate(&snapshot), BatteryAlert::Low);
        let on_ac = PowerSnapshot {
            ac_adapters: vec![AcAdapter {
                name: "AC".into(),
                online: true,
            }],
            ..snapshot.clone()
        };
        assert!(!saver.should_be_active(&on_ac));
        assert_eq!(alerts.evaluate(&on_ac), BatteryAlert::None);
        let manual = BatterySaver {
            enabled: true,
            ..saver
        };
        assert!(manual.should_be_active(&on_ac), "manual on wins");
        let mut critical_battery = BatteryReading::new("BAT0");
        critical_battery.status = BatteryStatus::Discharging;
        critical_battery.capacity_pct = Some(5);
        let critical = PowerSnapshot {
            batteries: vec![critical_battery],
            ac_adapters: Vec::new(),
        };
        assert_eq!(alerts.evaluate(&critical), BatteryAlert::Critical);
    }

    #[test]
    fn validate_collects_all_problems() {
        let mut s = PowerSettings::default();
        s.timeouts.on_battery = TimeoutSet {
            screen_off_minutes: 30,
            sleep_minutes: 10,
            hibernate_minutes: 5,
        };
        s.processor = ProcessorLimits {
            min_pct: 90,
            max_pct: 50,
        };
        s.low_battery.low_pct = 10;
        s.low_battery.critical_pct = 10;
        s.charge_limit_pct = 20;
        let errors = s.validate();
        assert_eq!(errors.len(), 5, "{errors:?}");
    }

    #[test]
    fn normalized_repairs_ordering_and_ranges() {
        let mut s = PowerSettings::default();
        s.timeouts.on_battery = TimeoutSet {
            screen_off_minutes: 30,
            sleep_minutes: 10,
            hibernate_minutes: 5,
        };
        s.processor = ProcessorLimits {
            min_pct: 90,
            max_pct: 50,
        };
        s.charge_limit_pct = 20;
        let s = s.normalized();
        assert!(s.validate().is_empty(), "{:?}", s.validate());
        assert_eq!(s.timeouts.on_battery.hibernate_minutes, 5);
        assert_eq!(s.charge_limit_pct, 50);
    }

    #[test]
    fn config_round_trips() {
        let mut s = PowerSettings::default();
        s.apply_plan(PowerPlan::Performance);
        s.lid_action_plugged_in = PowerAction::DoNothing;
        s.battery_saver.enabled = true;
        s.charge_limit_pct = 80;
        s.wake_timers = true;
        let text = s.to_config_text();
        let parsed = PowerSettings::from_config_text(&text).expect("round trip");
        assert_eq!(parsed, s);
        assert_eq!(parsed.to_config_text(), text);
    }

    #[test]
    fn config_missing_keys_use_defaults_and_strictness() {
        let s = PowerSettings::from_config_text("plan=power-saver\n").unwrap();
        assert_eq!(s.plan, PowerPlan::PowerSaver);
        assert_eq!(
            s.timeouts,
            Timeouts::default(),
            "plan name alone does not rewrite timeouts"
        );
        let errors = PowerSettings::from_config_text(
            "plan=balanced\nplan=custom\nbogus=1\nlid_action.on_battery=explode\nwake_timers=maybe\n",
        )
        .unwrap_err();
        assert_eq!(errors.len(), 4, "{errors:?}");
        assert!(PowerSettings::from_config_text("version=2\n").is_err());
        assert!(PowerSettings::from_config_text(
            "timeouts.on_battery.screen_off_minutes=30\ntimeouts.on_battery.sleep_minutes=10\n"
        )
        .is_err());
    }

    #[test]
    fn capabilities_are_honest_stubs_off_linux() {
        let linux = backend_capabilities(Platform::Linux);
        assert!(matches!(linux.battery_readout, Support::ReadOnly(_)));
        assert!(matches!(linux.sleep_timeout, Support::Stored(_)));
        assert!(matches!(linux.lid_action, Support::Stored(_)));
        for platform in [Platform::Windows, Platform::MacOs, Platform::Other] {
            let caps = backend_capabilities(platform);
            assert!(matches!(caps.battery_readout, Support::NotImplemented(_)));
            assert!(matches!(caps.apply_plan, Support::NotImplemented(_)));
        }
    }

    #[test]
    fn agent_actions_are_deny_by_default() {
        let mut s = PowerSettings::default();
        let snapshot = PowerSnapshot::default();
        let action = PowerSettingsAction::SetSleep {
            source: PowerSource::OnBattery,
            minutes: 20,
        };
        let err = apply_action(&mut s, &snapshot, &action, &[], "agent", 1).unwrap_err();
        assert_eq!(
            err,
            PowerError::PermissionDenied(AgentPermission::ModifyTimeouts)
        );
        assert_eq!(
            s.timeouts.on_battery.sleep_minutes, 15,
            "denied action must not mutate"
        );
        // Timeout grant does not imply lid-action grant.
        let lid = PowerSettingsAction::SetLidAction {
            source: PowerSource::OnBattery,
            action: PowerAction::Shutdown,
        };
        assert!(apply_action(
            &mut s,
            &snapshot,
            &lid,
            &[AgentPermission::ModifyTimeouts],
            "agent",
            1
        )
        .is_err());
        assert!(lid.requires_confirmation());
        assert!(!PowerSettingsAction::SetLidAction {
            source: PowerSource::OnBattery,
            action: PowerAction::Sleep
        }
        .requires_confirmation());
    }

    #[test]
    fn agent_action_applies_validates_and_audits() {
        let mut s = PowerSettings::default();
        let snapshot = PowerSnapshot::default();
        let entry = apply_action(
            &mut s,
            &snapshot,
            &PowerSettingsAction::SetPlan {
                plan: PowerPlan::PowerSaver,
            },
            &[AgentPermission::ModifyPlan],
            "agent-1",
            1_700_000_000,
        )
        .unwrap();
        assert_eq!(s.plan, PowerPlan::PowerSaver);
        assert_eq!(s.timeouts.on_battery.screen_off_minutes, 3);
        assert_eq!(entry.outcome, AuditOutcome::ModelOnly);
        assert!(entry.to_log_line().contains("page=power"));
        // Manual timeout edit flips the plan label to Custom.
        apply_action(
            &mut s,
            &snapshot,
            &PowerSettingsAction::SetScreenOff {
                source: PowerSource::OnBattery,
                minutes: 7,
            },
            &[AgentPermission::ModifyTimeouts],
            "agent-1",
            2,
        )
        .unwrap();
        assert_eq!(s.plan, PowerPlan::Custom);
        // Invalid ordering rejected, original untouched.
        let err = apply_action(
            &mut s,
            &snapshot,
            &PowerSettingsAction::SetSleep {
                source: PowerSource::OnBattery,
                minutes: 1,
            },
            &[AgentPermission::ModifyTimeouts],
            "agent-1",
            3,
        )
        .unwrap_err();
        assert!(matches!(err, PowerError::Invalid(_)));
        assert_eq!(s.timeouts.on_battery.sleep_minutes, 10);
    }

    #[test]
    fn agent_read_reports_live_snapshot_honestly() {
        let mut s = PowerSettings::default();
        let entry = apply_action(
            &mut s,
            &PowerSnapshot::default(),
            &PowerSettingsAction::GetBattery,
            &[AgentPermission::ReadPower],
            "agent",
            4,
        )
        .unwrap();
        assert_eq!(entry.outcome, AuditOutcome::Read);
        assert!(entry
            .detail
            .as_ref()
            .unwrap()
            .contains("No battery detected"));
        assert!(PowerSettingsAction::ResetAll.requires_confirmation());
    }
}
