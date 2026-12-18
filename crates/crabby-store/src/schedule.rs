//! Update scheduling policy (Leap-4): maintenance windows,
//! device conditions, snooze/defer rules, retry backoff and a
//! deterministic pending-update queue plan.
//!
//! The channel/policy layer (`channels`) decides *whether* an
//! offer may be taken (channel, pin/skip, hold, rollout). This
//! module decides *when* an already-accepted update should run
//! on this device: inside the user's maintenance window, not on
//! a metered connection or a dying battery, security updates
//! first, bounded bytes per session, with exponential backoff
//! after failures and a hard defer deadline after which a
//! security update stops being deferrable.
//!
//! Everything is a pure function over caller-supplied facts
//! (epoch seconds, UTC offset, conditions): no clock, no OS
//! probes, no network, no telemetry. The host supplies real
//! conditions; tests supply synthetic ones. Times are epoch
//! seconds; windows are local wall-clock via a caller-supplied
//! UTC offset in minutes (the platform layer owns timezones).
//!
//! Honest limits: this plans, it does not download or install
//! (that stays with `remote`/`state`), and it does not persist
//! anything itself — [`AutoUpdatePolicy::to_text`] /
//! [`AutoUpdatePolicy::from_text`] give the host a strict,
//! bounded round-trip format to store next to the store state.

use std::collections::BTreeSet;
use std::path::Path;

use crate::Version;

/// Most pending updates one plan will consider.
pub const MAX_PENDING_UPDATES: usize = 1_000;
/// Most maintenance windows a policy may carry.
pub const MAX_WINDOWS: usize = 32;
/// Backoff ceiling: a failing update retries at most daily.
pub const MAX_BACKOFF_SECS: i64 = 86_400;
/// First retry delay after a failure.
pub const BASE_BACKOFF_SECS: i64 = 300;

/// How eagerly accepted updates run without the user pressing
/// anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoUpdateMode {
    /// Never automatic: offers are listed, the user acts.
    Manual,
    /// Notify when updates are ready; never download alone.
    Notify,
    /// Download in-window; installing waits for the user.
    DownloadOnly,
    /// Download and install in-window.
    AutoInstall,
}

impl AutoUpdateMode {
    pub fn code(&self) -> &'static str {
        match self {
            AutoUpdateMode::Manual => "manual",
            AutoUpdateMode::Notify => "notify",
            AutoUpdateMode::DownloadOnly => "download",
            AutoUpdateMode::AutoInstall => "auto",
        }
    }
    pub fn from_code(s: &str) -> Option<AutoUpdateMode> {
        Some(match s {
            "manual" => AutoUpdateMode::Manual,
            "notify" => AutoUpdateMode::Notify,
            "download" => AutoUpdateMode::DownloadOnly,
            "auto" => AutoUpdateMode::AutoInstall,
            _ => return None,
        })
    }
}

/// One weekly maintenance window in local wall-clock time.
/// `days` is Monday=0..Sunday=6. A window whose end is not
/// after its start wraps past midnight into the next day
/// (e.g. 23:00-05:00); the day mask names the day it *starts*.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaintenanceWindow {
    pub days: [bool; 7],
    /// Minutes after local midnight, 0..1440.
    pub start_minute: u16,
    /// Minutes after local midnight, 0..1440. Equal to start
    /// means the whole masked days.
    pub end_minute: u16,
}

impl MaintenanceWindow {
    pub fn new(days: [bool; 7], start_minute: u16, end_minute: u16) -> Option<Self> {
        if start_minute >= 1440 || end_minute >= 1440 || !days.iter().any(|&d| d) {
            return None;
        }
        Some(MaintenanceWindow {
            days,
            start_minute,
            end_minute,
        })
    }

    /// Every day, all day.
    pub fn always() -> Self {
        MaintenanceWindow {
            days: [true; 7],
            start_minute: 0,
            end_minute: 0,
        }
    }

    fn contains_local(&self, weekday_mon0: usize, minute: u16) -> bool {
        if self.start_minute == self.end_minute {
            return self.days[weekday_mon0];
        }
        if self.start_minute < self.end_minute {
            self.days[weekday_mon0] && minute >= self.start_minute && minute < self.end_minute
        } else {
            // Wraps: the evening part belongs to the start day,
            // the after-midnight part to the previous day's mask.
            (self.days[weekday_mon0] && minute >= self.start_minute)
                || (self.days[(weekday_mon0 + 6) % 7] && minute < self.end_minute)
        }
    }
}

/// Local (weekday Monday=0, minute of day) for an epoch second
/// at a fixed UTC offset.
fn local_parts(epoch_secs: i64, utc_offset_minutes: i32) -> (usize, u16) {
    let local = epoch_secs + utc_offset_minutes as i64 * 60;
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    // 1970-01-01 was a Thursday (Monday=0 -> 3).
    let weekday = (days + 3).rem_euclid(7) as usize;
    (weekday, (secs / 60) as u16)
}

/// Device facts the host reports at decision time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceConditions {
    pub metered_connection: bool,
    pub on_battery: bool,
    /// 0..=100 when known.
    pub battery_percent: Option<u8>,
    pub charging: bool,
    /// User actively using the device (foreground session).
    pub user_active: bool,
    /// Free disk bytes when known.
    pub free_disk_bytes: Option<u64>,
}

impl Default for DeviceConditions {
    fn default() -> Self {
        DeviceConditions {
            metered_connection: false,
            on_battery: false,
            battery_percent: None,
            charging: false,
            user_active: false,
            free_disk_bytes: None,
        }
    }
}

/// The user's scheduling policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoUpdatePolicy {
    pub mode: AutoUpdateMode,
    /// Empty means no window restriction (any time).
    pub windows: Vec<MaintenanceWindow>,
    pub allow_metered: bool,
    /// Refuse automatic work on battery below this percent
    /// (ignored while charging or on AC).
    pub min_battery_percent: u8,
    /// Refuse automatic installs while the user is active
    /// (downloads still allowed in DownloadOnly/AutoInstall).
    pub defer_while_active: bool,
    /// Cap on total download bytes per planning session;
    /// 0 means uncapped. Security updates may exceed it alone
    /// (one security update is never starved by the cap).
    pub max_bytes_per_session: u64,
    /// A security update released more than this many days ago
    /// stops deferring for window/metered/battery reasons
    /// (disk space still gates). 0 disables the deadline.
    pub security_defer_deadline_days: u32,
    /// User snooze: no automatic work before this epoch.
    pub snoozed_until_unix: Option<i64>,
}

impl Default for AutoUpdatePolicy {
    fn default() -> Self {
        AutoUpdatePolicy {
            mode: AutoUpdateMode::Notify,
            windows: Vec::new(),
            allow_metered: false,
            min_battery_percent: 30,
            defer_while_active: true,
            max_bytes_per_session: 0,
            security_defer_deadline_days: 7,
            snoozed_until_unix: None,
        }
    }
}

/// One accepted update waiting to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingUpdate {
    pub app_id: String,
    pub from_version: Version,
    pub to_version: Version,
    pub download_bytes: u64,
    pub security: bool,
    pub released_unix: i64,
    /// Failed attempts so far.
    pub attempts: u32,
    pub last_attempt_unix: Option<i64>,
}

/// Why an update is not running now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeferReason {
    ManualMode,
    NotifyOnly,
    Snoozed,
    OutsideWindow,
    MeteredConnection,
    LowBattery,
    UserActive,
    SessionByteCap,
    Backoff,
    InsufficientDisk,
}

impl DeferReason {
    pub fn code(&self) -> &'static str {
        match self {
            DeferReason::ManualMode => "manual",
            DeferReason::NotifyOnly => "notify-only",
            DeferReason::Snoozed => "snoozed",
            DeferReason::OutsideWindow => "outside-window",
            DeferReason::MeteredConnection => "metered",
            DeferReason::LowBattery => "low-battery",
            DeferReason::UserActive => "user-active",
            DeferReason::SessionByteCap => "session-cap",
            DeferReason::Backoff => "backoff",
            DeferReason::InsufficientDisk => "disk",
        }
    }
}

/// The decision for one pending update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateDecision {
    pub app_id: String,
    pub action: UpdateAction,
    /// Earliest epoch worth re-planning, when known (snooze
    /// end, next window opening, backoff expiry).
    pub retry_after_unix: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateAction {
    InstallNow,
    DownloadOnly,
    Defer(DeferReason),
}

/// A whole queue plan, in execution order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuePlan {
    pub decisions: Vec<UpdateDecision>,
    pub install_count: usize,
    pub download_count: usize,
    pub deferred_count: usize,
    /// Bytes the install/download decisions will fetch.
    pub planned_download_bytes: u64,
    /// Seconds at the caller's throughput estimate, when given.
    pub estimated_seconds: Option<u64>,
}

/// Deterministic retry delay after `attempts` failures:
/// 5m, 10m, 20m, ... capped at a day, plus a stable per-app
/// jitter (0..60s) so a fleet does not retry in lockstep. The
/// jitter is a hash of the app id only — no device identifier
/// is needed or used.
pub fn backoff_secs(app_id: &str, attempts: u32) -> i64 {
    if attempts == 0 {
        return 0;
    }
    let shift = (attempts - 1).min(20);
    let base = BASE_BACKOFF_SECS
        .saturating_mul(1i64 << shift)
        .min(MAX_BACKOFF_SECS);
    // FNV-1a over the app id, same family as rollout bucketing.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in app_id.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    base + (hash % 60) as i64
}

impl AutoUpdatePolicy {
    /// True when `epoch_secs` is inside any window (or the
    /// policy has no window restriction).
    pub fn in_window(&self, epoch_secs: i64, utc_offset_minutes: i32) -> bool {
        if self.windows.is_empty() {
            return true;
        }
        let (weekday, minute) = local_parts(epoch_secs, utc_offset_minutes);
        self.windows
            .iter()
            .any(|w| w.contains_local(weekday, minute))
    }

    /// Next epoch at which a window opens, searching up to
    /// eight days ahead at minute granularity. `None` when
    /// unrestricted (already open) or no window opens in range
    /// (impossible for a valid weekly window, kept honest).
    pub fn next_window_open(&self, epoch_secs: i64, utc_offset_minutes: i32) -> Option<i64> {
        if self.windows.is_empty() || self.in_window(epoch_secs, utc_offset_minutes) {
            return None;
        }
        // Step to the next whole minute, then minute by minute.
        let mut t = epoch_secs - epoch_secs.rem_euclid(60) + 60;
        for _ in 0..(8 * 24 * 60) {
            if self.in_window(t, utc_offset_minutes) {
                return Some(t);
            }
            t += 60;
        }
        None
    }

    /// Plan the pending queue at `now_unix`. Order: security
    /// updates first, then oldest release, then app id — fully
    /// deterministic. Duplicate app ids keep only the newest
    /// target version (an older pending entry for the same app
    /// is superseded, not queued twice).
    pub fn plan_queue(
        &self,
        pending: &[PendingUpdate],
        conditions: &DeviceConditions,
        now_unix: i64,
        utc_offset_minutes: i32,
        throughput_bytes_per_sec: Option<u64>,
    ) -> QueuePlan {
        // Dedupe by app, newest target wins.
        let mut by_app: std::collections::BTreeMap<&str, &PendingUpdate> =
            std::collections::BTreeMap::new();
        for u in pending.iter().take(MAX_PENDING_UPDATES) {
            match by_app.get(u.app_id.as_str()) {
                Some(existing) if existing.to_version >= u.to_version => {}
                _ => {
                    by_app.insert(u.app_id.as_str(), u);
                }
            }
        }
        let mut queue: Vec<&PendingUpdate> = by_app.into_values().collect();
        queue.sort_by(|a, b| {
            b.security
                .cmp(&a.security)
                .then_with(|| a.released_unix.cmp(&b.released_unix))
                .then_with(|| a.app_id.cmp(&b.app_id))
        });

        let mut plan = QueuePlan {
            decisions: Vec::new(),
            install_count: 0,
            download_count: 0,
            deferred_count: 0,
            planned_download_bytes: 0,
            estimated_seconds: None,
        };
        let mut session_bytes: u64 = 0;
        let mut security_taken = false;
        for u in queue {
            let (action, retry) = self.decide(
                u,
                conditions,
                now_unix,
                utc_offset_minutes,
                session_bytes,
                security_taken,
            );
            match action {
                UpdateAction::InstallNow => {
                    plan.install_count += 1;
                    session_bytes = session_bytes.saturating_add(u.download_bytes);
                    if u.security {
                        security_taken = true;
                    }
                }
                UpdateAction::DownloadOnly => {
                    plan.download_count += 1;
                    session_bytes = session_bytes.saturating_add(u.download_bytes);
                    if u.security {
                        security_taken = true;
                    }
                }
                UpdateAction::Defer(_) => plan.deferred_count += 1,
            }
            plan.decisions.push(UpdateDecision {
                app_id: u.app_id.clone(),
                action,
                retry_after_unix: retry,
            });
        }
        plan.planned_download_bytes = session_bytes;
        plan.estimated_seconds = throughput_bytes_per_sec
            .filter(|&rate| rate > 0)
            .map(|rate| session_bytes.div_ceil(rate));
        plan
    }

    fn decide(
        &self,
        u: &PendingUpdate,
        c: &DeviceConditions,
        now: i64,
        utc_offset_minutes: i32,
        session_bytes: u64,
        security_taken: bool,
    ) -> (UpdateAction, Option<i64>) {
        // Disk space gates everything, deadline or not: an
        // install that cannot fit must not start.
        if let Some(free) = c.free_disk_bytes {
            // Download + unpack headroom, saturating.
            let needed = u.download_bytes.saturating_mul(2);
            if free < needed {
                return (UpdateAction::Defer(DeferReason::InsufficientDisk), None);
            }
        }
        // Failure backoff gates even manual retries through the
        // automatic path; the user can still act in the GUI.
        if let Some(last) = u.last_attempt_unix {
            let until = last + backoff_secs(&u.app_id, u.attempts);
            if now < until {
                return (UpdateAction::Defer(DeferReason::Backoff), Some(until));
            }
        }
        match self.mode {
            AutoUpdateMode::Manual => return (UpdateAction::Defer(DeferReason::ManualMode), None),
            AutoUpdateMode::Notify => return (UpdateAction::Defer(DeferReason::NotifyOnly), None),
            AutoUpdateMode::DownloadOnly | AutoUpdateMode::AutoInstall => {}
        }
        let past_deadline = u.security
            && self.security_defer_deadline_days > 0
            && now - u.released_unix > self.security_defer_deadline_days as i64 * 86_400;
        if !past_deadline {
            if let Some(until) = self.snoozed_until_unix {
                if now < until {
                    return (UpdateAction::Defer(DeferReason::Snoozed), Some(until));
                }
            }
            if !self.in_window(now, utc_offset_minutes) {
                return (
                    UpdateAction::Defer(DeferReason::OutsideWindow),
                    self.next_window_open(now, utc_offset_minutes),
                );
            }
            if c.metered_connection && !self.allow_metered {
                return (UpdateAction::Defer(DeferReason::MeteredConnection), None);
            }
            if c.on_battery && !c.charging {
                if let Some(pct) = c.battery_percent {
                    if pct < self.min_battery_percent {
                        return (UpdateAction::Defer(DeferReason::LowBattery), None);
                    }
                }
            }
        }
        // Session byte cap: security updates are never starved
        // by it, but only the first security update may exceed
        // it alone; the rest queue for the next session.
        if self.max_bytes_per_session > 0
            && session_bytes.saturating_add(u.download_bytes) > self.max_bytes_per_session
            && !(u.security && !security_taken && session_bytes == 0)
        {
            return (UpdateAction::Defer(DeferReason::SessionByteCap), None);
        }
        if self.mode == AutoUpdateMode::DownloadOnly
            || (self.defer_while_active && c.user_active && !past_deadline)
        {
            // Download now, install later. When the user is
            // active this is the honest middle state, not a
            // defer: bytes land, nothing restarts under them.
            if self.mode == AutoUpdateMode::AutoInstall && self.defer_while_active && c.user_active
            {
                return (UpdateAction::DownloadOnly, None);
            }
            return (UpdateAction::DownloadOnly, None);
        }
        (UpdateAction::InstallNow, None)
    }

    /// Strict line format for host persistence. Unknown keys,
    /// out-of-range values and oversized inputs are refused,
    /// never silently repaired (same rule as store state).
    pub fn to_text(&self) -> String {
        let mut s = String::from("crabby-store-schedule 1\n");
        s.push_str(&format!("mode: {}\n", self.mode.code()));
        for w in &self.windows {
            let days: String = w.days.iter().map(|&d| if d { '1' } else { '0' }).collect();
            s.push_str(&format!(
                "window: {days} {} {}\n",
                w.start_minute, w.end_minute
            ));
        }
        s.push_str(&format!("allow-metered: {}\n", self.allow_metered as u8));
        s.push_str(&format!("min-battery: {}\n", self.min_battery_percent));
        s.push_str(&format!(
            "defer-while-active: {}\n",
            self.defer_while_active as u8
        ));
        s.push_str(&format!(
            "max-bytes-per-session: {}\n",
            self.max_bytes_per_session
        ));
        s.push_str(&format!(
            "security-deadline-days: {}\n",
            self.security_defer_deadline_days
        ));
        if let Some(until) = self.snoozed_until_unix {
            s.push_str(&format!("snoozed-until: {until}\n"));
        }
        s
    }

    pub fn from_text(text: &str) -> Result<AutoUpdatePolicy, String> {
        if text.len() > 64 * 1024 {
            return Err("schedule policy text too large".into());
        }
        let mut lines = text.lines();
        if lines.next() != Some("crabby-store-schedule 1") {
            return Err("bad schedule policy header".into());
        }
        let mut policy = AutoUpdatePolicy::default();
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for line in lines {
            if line.is_empty() {
                continue;
            }
            let (key, value) = line
                .split_once(": ")
                .ok_or_else(|| format!("bad schedule line {line:?}"))?;
            if key != "window" && !seen.insert(key) {
                return Err(format!("duplicate schedule key {key:?}"));
            }
            let parse_u64 = |v: &str| {
                v.parse::<u64>()
                    .map_err(|_| format!("bad number for {key}: {v:?}"))
            };
            match key {
                "mode" => {
                    policy.mode = AutoUpdateMode::from_code(value)
                        .ok_or_else(|| format!("unknown mode {value:?}"))?
                }
                "window" => {
                    if policy.windows.len() >= MAX_WINDOWS {
                        return Err("too many maintenance windows".into());
                    }
                    let parts: Vec<&str> = value.split(' ').collect();
                    if parts.len() != 3
                        || parts[0].len() != 7
                        || !parts[0].bytes().all(|b| b == b'0' || b == b'1')
                    {
                        return Err(format!("bad window {value:?}"));
                    }
                    let mut days = [false; 7];
                    for (i, b) in parts[0].bytes().enumerate() {
                        days[i] = b == b'1';
                    }
                    let start = parse_u64(parts[1])? as u16;
                    let end = parse_u64(parts[2])? as u16;
                    policy.windows.push(
                        MaintenanceWindow::new(days, start, end)
                            .ok_or_else(|| format!("bad window {value:?}"))?,
                    );
                }
                "allow-metered" => policy.allow_metered = parse_flag(key, value)?,
                "defer-while-active" => policy.defer_while_active = parse_flag(key, value)?,
                "min-battery" => {
                    let v = parse_u64(value)?;
                    if v > 100 {
                        return Err("min-battery over 100".into());
                    }
                    policy.min_battery_percent = v as u8;
                }
                "max-bytes-per-session" => policy.max_bytes_per_session = parse_u64(value)?,
                "security-deadline-days" => {
                    let v = parse_u64(value)?;
                    if v > 3650 {
                        return Err("security-deadline-days too large".into());
                    }
                    policy.security_defer_deadline_days = v as u32;
                }
                "snoozed-until" => {
                    policy.snoozed_until_unix = Some(
                        value
                            .parse::<i64>()
                            .map_err(|_| format!("bad snoozed-until {value:?}"))?,
                    );
                }
                _ => return Err(format!("unknown schedule key {key:?}")),
            }
        }
        Ok(policy)
    }
}

fn parse_flag(key: &str, value: &str) -> Result<bool, String> {
    match value {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(format!("bad flag for {key}: {value:?}")),
    }
}

/// Result of probing real host facts (Leap-7): the conditions
/// plus an honest account of what was actually observed.
/// Fields the probe cannot know stay at their defaults and are
/// named in `unknown` — never guessed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostProbe {
    pub conditions: DeviceConditions,
    /// Human lines naming each observed fact and its source.
    pub observed: Vec<String>,
    /// Condition fields no source answered for.
    pub unknown: Vec<&'static str>,
}

impl HostProbe {
    pub fn lines(&self) -> Vec<String> {
        let c = &self.conditions;
        let mut lines = vec![format!(
            "host conditions: on_battery={} charging={} battery_percent={} metered={} user_active={} free_disk_bytes={}",
            c.on_battery,
            c.charging,
            c.battery_percent.map(|b| b.to_string()).unwrap_or_else(|| "unknown".into()),
            c.metered_connection,
            c.user_active,
            c.free_disk_bytes.map(|b| b.to_string()).unwrap_or_else(|| "unknown".into()),
        )];
        for o in &self.observed {
            lines.push(format!("observed: {o}"));
        }
        if !self.unknown.is_empty() {
            lines.push(format!(
                "unknown (defaults used, host may override): {}",
                self.unknown.join(", ")
            ));
        }
        lines
    }
}

/// Probe device conditions from a Linux sysfs tree rooted at
/// `sys_root` (normally `/sys`; tests pass a fixture tree):
/// `class/power_supply/*/{type,status,capacity,online}` for
/// battery/AC state and `class/net/*/operstate` for link state.
/// Bounded (at most 64 supplies / 64 interfaces, small files
/// only), read-only, no network. Metered-ness, user activity
/// and free disk have no sysfs source and are reported
/// unknown. On a tree without power supplies (desktop VM,
/// container) battery fields are unknown, not invented; AC
/// online with no battery reads as not-on-battery.
pub fn probe_host_conditions(sys_root: &Path) -> HostProbe {
    fn read_small(path: &Path) -> Option<String> {
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > 4096 {
            return None;
        }
        std::fs::read_to_string(path)
            .ok()
            .map(|t| t.trim().to_string())
    }
    let mut conditions = DeviceConditions::default();
    let mut observed = Vec::new();
    let mut saw_battery = false;
    let mut saw_ac_online = false;
    let mut saw_ac = false;
    if let Ok(entries) = std::fs::read_dir(sys_root.join("class/power_supply")) {
        let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs.into_iter().take(64) {
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let kind = read_small(&dir.join("type")).unwrap_or_default();
            match kind.as_str() {
                "Battery" => {
                    saw_battery = true;
                    let status = read_small(&dir.join("status")).unwrap_or_default();
                    if let Some(cap) = read_small(&dir.join("capacity"))
                        .and_then(|v| v.parse::<u8>().ok())
                        .filter(|c| *c <= 100)
                    {
                        // Lowest battery governs deferral.
                        conditions.battery_percent =
                            Some(conditions.battery_percent.map_or(cap, |b: u8| b.min(cap)));
                    }
                    match status.as_str() {
                        "Charging" => {
                            conditions.charging = true;
                            conditions.on_battery = false;
                        }
                        "Discharging" => conditions.on_battery = true,
                        "Full" | "Not charging" => conditions.on_battery = false,
                        _ => {}
                    }
                    observed.push(format!(
                        "power_supply/{name}: battery status={status:?} capacity={}",
                        conditions
                            .battery_percent
                            .map(|b| b.to_string())
                            .unwrap_or_else(|| "unknown".into())
                    ));
                }
                "Mains" | "USB" | "USB_C" | "Wireless" => {
                    saw_ac = true;
                    if read_small(&dir.join("online")).as_deref() == Some("1") {
                        saw_ac_online = true;
                        conditions.on_battery = false;
                    }
                    observed.push(format!(
                        "power_supply/{name}: {kind} online={}",
                        read_small(&dir.join("online")).unwrap_or_else(|| "unknown".into())
                    ));
                }
                _ => {}
            }
        }
    }
    if saw_ac_online {
        conditions.on_battery = false;
    }
    let mut links_up = 0usize;
    if let Ok(entries) = std::fs::read_dir(sys_root.join("class/net")) {
        let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs.into_iter().take(64) {
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name == "lo" {
                continue;
            }
            if read_small(&dir.join("operstate")).as_deref() == Some("up") {
                links_up += 1;
                observed.push(format!("net/{name}: operstate=up"));
            }
        }
    }
    if links_up == 0 {
        observed.push("net: no non-loopback interface up (metered state still unknown)".into());
    }
    let mut unknown = vec!["metered_connection", "user_active", "free_disk_bytes"];
    if !saw_battery {
        unknown.push("battery_percent");
        if !saw_ac {
            unknown.push("on_battery");
            unknown.push("charging");
        }
    } else if conditions.battery_percent.is_none() {
        unknown.push("battery_percent");
    }
    HostProbe {
        conditions,
        observed,
        unknown,
    }
}

/// Probe the real host (`/sys` on Linux; elsewhere the tree is
/// absent and every field reports unknown rather than guessed).
pub fn probe_real_host_conditions() -> HostProbe {
    probe_host_conditions(Path::new("/sys"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(app: &str, bytes: u64, security: bool, released: i64) -> PendingUpdate {
        PendingUpdate {
            app_id: app.into(),
            from_version: Version::parse("1.0.0").unwrap(),
            to_version: Version::parse("1.1.0").unwrap(),
            download_bytes: bytes,
            security,
            released_unix: released,
            attempts: 0,
            last_attempt_unix: None,
        }
    }

    // 2024-01-01 00:00 UTC was a Monday.
    const MON_2024: i64 = 1_704_067_200;

    fn auto_policy() -> AutoUpdatePolicy {
        AutoUpdatePolicy {
            mode: AutoUpdateMode::AutoInstall,
            ..AutoUpdatePolicy::default()
        }
    }

    #[test]
    fn windows_wrap_and_next_open() {
        // Mon-Fri 23:00-05:00 (wraps).
        let w = MaintenanceWindow::new([true, true, true, true, true, false, false], 1380, 300)
            .unwrap();
        let p = AutoUpdatePolicy {
            windows: vec![w],
            ..auto_policy()
        };
        assert!(p.in_window(MON_2024 + 23 * 3600, 0));
        assert!(
            !p.in_window(MON_2024 + 4 * 3600, 0),
            "Monday 04:00 belongs to Sunday, unmasked"
        );
        assert!(
            p.in_window(MON_2024 + 86_400 + 4 * 3600, 0),
            "Tuesday 04:00 belongs to Monday"
        );
        assert!(!p.in_window(MON_2024 + 12 * 3600, 0));
        // Saturday 04:00 belongs to Friday's window; Sunday not.
        assert!(p.in_window(MON_2024 + 5 * 86_400 + 4 * 3600, 0));
        assert!(!p.in_window(MON_2024 + 6 * 86_400 + 4 * 3600, 0));
        let next = p.next_window_open(MON_2024 + 12 * 3600, 0).unwrap();
        assert_eq!(next, MON_2024 + 23 * 3600);
        // UTC offset shifts the local view: 12:00 UTC = 07:00 at -5.
        assert!(!p.in_window(MON_2024 + 12 * 3600, -300));
        assert!(
            !p.in_window(MON_2024 + 4 * 3600, 600),
            "14:00 at +10 is outside"
        );
    }

    #[test]
    fn queue_order_modes_and_conditions() {
        let now = MON_2024 + 3600;
        let queue = vec![
            pending("notes", 100, false, now - 100),
            pending("browser", 200, true, now - 50),
            pending("mail", 300, false, now - 200),
        ];
        let plan =
            auto_policy().plan_queue(&queue, &DeviceConditions::default(), now, 0, Some(100));
        let order: Vec<&str> = plan.decisions.iter().map(|d| d.app_id.as_str()).collect();
        assert_eq!(order, ["browser", "mail", "notes"], "security, then oldest");
        assert_eq!(plan.install_count, 3);
        assert_eq!(plan.planned_download_bytes, 600);
        assert_eq!(plan.estimated_seconds, Some(6));

        // Manual / notify never run automatically.
        for mode in [AutoUpdateMode::Manual, AutoUpdateMode::Notify] {
            let p = AutoUpdatePolicy {
                mode,
                ..auto_policy()
            };
            let plan = p.plan_queue(&queue, &DeviceConditions::default(), now, 0, None);
            assert_eq!(plan.deferred_count, 3);
        }
        // Metered + low battery defer; user-active downloads only.
        let metered = DeviceConditions {
            metered_connection: true,
            ..Default::default()
        };
        let plan = auto_policy().plan_queue(&queue, &metered, now, 0, None);
        assert!(matches!(
            plan.decisions[0].action,
            UpdateAction::Defer(DeferReason::MeteredConnection)
        ));
        let active = DeviceConditions {
            user_active: true,
            ..Default::default()
        };
        let plan = auto_policy().plan_queue(&queue, &active, now, 0, None);
        assert_eq!(plan.download_count, 3);
        assert_eq!(plan.install_count, 0);
        // Disk gates everything.
        let full = DeviceConditions {
            free_disk_bytes: Some(100),
            ..Default::default()
        };
        let plan = auto_policy().plan_queue(&queue, &full, now, 0, None);
        assert!(matches!(
            plan.decisions[0].action,
            UpdateAction::Defer(DeferReason::InsufficientDisk)
        ));
    }

    #[test]
    fn snooze_cap_deadline_and_backoff() {
        let now = MON_2024 + 3600;
        // Snoozed: deferred with retry time, unless the security
        // deadline has passed.
        let mut p = auto_policy();
        p.snoozed_until_unix = Some(now + 3600);
        let fresh = vec![pending("browser", 10, true, now - 3600)];
        let plan = p.plan_queue(&fresh, &DeviceConditions::default(), now, 0, None);
        assert_eq!(
            plan.decisions[0].action,
            UpdateAction::Defer(DeferReason::Snoozed)
        );
        assert_eq!(plan.decisions[0].retry_after_unix, Some(now + 3600));
        let stale = vec![pending("browser", 10, true, now - 8 * 86_400)];
        let plan = p.plan_queue(&stale, &DeviceConditions::default(), now, 0, None);
        assert_eq!(plan.decisions[0].action, UpdateAction::InstallNow);

        // Session cap: first security update may exceed alone.
        let mut p = auto_policy();
        p.max_bytes_per_session = 150;
        let queue = vec![
            pending("browser", 200, true, now - 10),
            pending("notes", 100, false, now - 20),
        ];
        let plan = p.plan_queue(&queue, &DeviceConditions::default(), now, 0, None);
        assert_eq!(plan.decisions[0].action, UpdateAction::InstallNow);
        assert_eq!(
            plan.decisions[1].action,
            UpdateAction::Defer(DeferReason::SessionByteCap)
        );

        // Backoff grows, caps, and is deterministic per app.
        assert_eq!(backoff_secs("a", 0), 0);
        assert!(backoff_secs("a", 2) > backoff_secs("a", 1));
        assert!(backoff_secs("a", 50) <= MAX_BACKOFF_SECS + 60);
        assert_eq!(backoff_secs("a", 3), backoff_secs("a", 3));
        let mut failed = pending("notes", 10, false, now - 10_000);
        failed.attempts = 2;
        failed.last_attempt_unix = Some(now - 60);
        let plan = auto_policy().plan_queue(&[failed], &DeviceConditions::default(), now, 0, None);
        assert_eq!(
            plan.decisions[0].action,
            UpdateAction::Defer(DeferReason::Backoff)
        );
        assert!(plan.decisions[0].retry_after_unix.unwrap() > now);
    }

    #[test]
    fn dedupe_and_policy_round_trip() {
        let now = MON_2024;
        let mut older = pending("notes", 10, false, now - 100);
        older.to_version = Version::parse("1.1.0").unwrap();
        let mut newer = pending("notes", 10, false, now - 50);
        newer.to_version = Version::parse("1.2.0").unwrap();
        let plan =
            auto_policy().plan_queue(&[older, newer], &DeviceConditions::default(), now, 0, None);
        assert_eq!(plan.decisions.len(), 1);

        let p = AutoUpdatePolicy {
            mode: AutoUpdateMode::DownloadOnly,
            windows: vec![MaintenanceWindow::new(
                [true, false, true, false, true, false, false],
                60,
                300,
            )
            .unwrap()],
            allow_metered: true,
            min_battery_percent: 50,
            defer_while_active: false,
            max_bytes_per_session: 1_000_000,
            security_defer_deadline_days: 3,
            snoozed_until_unix: Some(now + 60),
        };
        assert_eq!(AutoUpdatePolicy::from_text(&p.to_text()).unwrap(), p);
        assert!(AutoUpdatePolicy::from_text("nope\n").is_err());
        assert!(
            AutoUpdatePolicy::from_text("crabby-store-schedule 1\nmode: auto\nmode: manual\n")
                .is_err()
        );
        assert!(
            AutoUpdatePolicy::from_text("crabby-store-schedule 1\nmin-battery: 101\n").is_err()
        );
        assert!(
            AutoUpdatePolicy::from_text("crabby-store-schedule 1\nwindow: 0000000 0 60\n").is_err()
        );
    }

    #[test]
    fn leap7_host_probe_reads_sysfs_fixture_honestly() {
        let root = std::env::temp_dir().join(format!("crabby-store-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bat = root.join("class/power_supply/BAT0");
        let ac = root.join("class/power_supply/AC");
        let net = root.join("class/net/wlan0");
        for d in [&bat, &ac, &net] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(bat.join("type"), "Battery\n").unwrap();
        std::fs::write(bat.join("status"), "Discharging\n").unwrap();
        std::fs::write(bat.join("capacity"), "23\n").unwrap();
        std::fs::write(ac.join("type"), "Mains\n").unwrap();
        std::fs::write(ac.join("online"), "0\n").unwrap();
        std::fs::write(net.join("operstate"), "up\n").unwrap();
        let probe = probe_host_conditions(&root);
        assert!(probe.conditions.on_battery);
        assert!(!probe.conditions.charging);
        assert_eq!(probe.conditions.battery_percent, Some(23));
        assert!(probe.unknown.contains(&"metered_connection"));
        assert!(!probe.unknown.contains(&"battery_percent"));
        assert!(probe
            .lines()
            .iter()
            .any(|l| l.contains("battery_percent=23")));
        // Charging on AC flips both flags.
        std::fs::write(bat.join("status"), "Charging\n").unwrap();
        std::fs::write(ac.join("online"), "1\n").unwrap();
        let probe = probe_host_conditions(&root);
        assert!(probe.conditions.charging && !probe.conditions.on_battery);
        let _ = std::fs::remove_dir_all(&root);
        // Absent tree: everything unknown, nothing invented.
        let probe = probe_host_conditions(Path::new("/nonexistent-crabby-sys"));
        assert_eq!(probe.conditions, DeviceConditions::default());
        assert!(probe.unknown.contains(&"on_battery"));
        assert!(probe.unknown.contains(&"battery_percent"));
    }
}
