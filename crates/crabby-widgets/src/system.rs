//! Real system readouts, read-only, from Linux `/proc` and
//! `/sys`. Parsers are pure functions over file contents so
//! they are unit-tested with fixtures; the `read_*` functions
//! are thin file reads on Linux and honest "unavailable" on
//! other platforms (Windows/macOS backends are future work and
//! are labelled as such in the UI, never faked).
//!
//! Sources:
//! - CPU times + per-core count: `/proc/stat`
//! - Memory: `/proc/meminfo` (MemTotal / MemAvailable)
//! - Load average: `/proc/loadavg`
//! - Uptime: `/proc/uptime`
//! - Network totals: `/proc/net/dev`
//! - Battery: `/sys/class/power_supply/*/capacity|status|type`

/// One CPU times sample from the aggregate `cpu` line of
/// `/proc/stat`, in USER_HZ ticks. Percentages need two
/// samples; see [`cpu_busy_percent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuTimes {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuTimes {
    pub fn total(&self) -> u64 {
        // Saturating: hostile counters near u64::MAX must
        // not panic (debug) or wrap (release).
        [
            self.user,
            self.nice,
            self.system,
            self.idle,
            self.iowait,
            self.irq,
            self.softirq,
            self.steal,
        ]
        .into_iter()
        .fold(0u64, u64::saturating_add)
    }
    pub fn idle_all(&self) -> u64 {
        self.idle.saturating_add(self.iowait)
    }
}

/// Parse the aggregate `cpu` line (not `cpu0`, `cpu1`, ...).
pub fn parse_cpu_times(stat: &str) -> Option<CpuTimes> {
    for line in stat.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() != Some("cpu") {
            continue;
        }
        // Strict positional parse: a malformed field must
        // not be skipped, shifting later counters into the
        // wrong slots.
        let mut nums: Vec<u64> = Vec::new();
        for p in parts {
            nums.push(p.parse().ok()?);
        }
        if nums.len() < 8 {
            return None;
        }
        return Some(CpuTimes {
            user: nums[0],
            nice: nums[1],
            system: nums[2],
            idle: nums[3],
            iowait: nums[4],
            irq: nums[5],
            softirq: nums[6],
            steal: nums[7],
        });
    }
    None
}

/// Count `cpuN` lines in `/proc/stat`.
pub fn parse_cpu_count(stat: &str) -> usize {
    stat.lines()
        .filter(|line| {
            let name = line.split_whitespace().next().unwrap_or("");
            name.len() > 3
                && name.starts_with("cpu")
                && name[3..].bytes().all(|b| b.is_ascii_digit())
        })
        .count()
}

/// Busy percentage between two samples. `None` when the
/// interval has no elapsed ticks (or counters went backwards),
/// so the UI can say "sampling" instead of inventing a number.
pub fn cpu_busy_percent(prev: &CpuTimes, now: &CpuTimes) -> Option<f32> {
    let total_delta = now.total().checked_sub(prev.total())?;
    if total_delta == 0 {
        return None;
    }
    let idle_delta = now.idle_all().checked_sub(prev.idle_all())?;
    let busy = total_delta.saturating_sub(idle_delta);
    Some((busy as f64 / total_delta as f64 * 100.0) as f32)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryInfo {
    pub total_kb: u64,
    pub available_kb: u64,
}

impl MemoryInfo {
    pub fn used_kb(&self) -> u64 {
        self.total_kb.saturating_sub(self.available_kb)
    }
    pub fn used_percent(&self) -> f32 {
        if self.total_kb == 0 {
            return 0.0;
        }
        (self.used_kb() as f64 / self.total_kb as f64 * 100.0) as f32
    }
}

pub fn parse_meminfo(text: &str) -> Option<MemoryInfo> {
    let mut total: Option<u64> = None;
    let mut available: Option<u64> = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        match parts.next() {
            Some("MemTotal:") => total = parts.next().and_then(|v| v.parse().ok()),
            Some("MemAvailable:") => available = parts.next().and_then(|v| v.parse().ok()),
            _ => {}
        }
    }
    match (total, available) {
        (Some(total_kb), Some(available_kb)) if total_kb > 0 => Some(MemoryInfo {
            total_kb,
            available_kb: available_kb.min(total_kb),
        }),
        _ => None,
    }
}

/// `(1 min, 5 min, 15 min)` load averages.
pub fn parse_loadavg(text: &str) -> Option<(f32, f32, f32)> {
    let mut parts = text.split_whitespace();
    let a: f32 = parts.next()?.parse().ok()?;
    let b: f32 = parts.next()?.parse().ok()?;
    let c: f32 = parts.next()?.parse().ok()?;
    // NaN/inf/negative load is corrupt, not a reading.
    [a, b, c]
        .iter()
        .all(|v| v.is_finite() && *v >= 0.0)
        .then_some((a, b, c))
}

/// Uptime seconds (first field of `/proc/uptime`).
pub fn parse_uptime(text: &str) -> Option<f64> {
    let v: f64 = text.split_whitespace().next()?.parse().ok()?;
    (v.is_finite() && v >= 0.0).then_some(v)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetInterface {
    pub name: String,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
}

/// Parse `/proc/net/dev`. Header lines are skipped by shape:
/// data lines carry a `name:` prefix and 16 counters.
pub fn parse_net_dev(text: &str) -> Vec<NetInterface> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            continue;
        }
        // Strict positional parse (see parse_cpu_times).
        let mut nums: Vec<u64> = Vec::new();
        let mut malformed = false;
        for p in rest.split_whitespace() {
            match p.parse() {
                Ok(n) => nums.push(n),
                Err(_) => {
                    malformed = true;
                    break;
                }
            }
        }
        if malformed || nums.len() < 16 {
            continue;
        }
        out.push(NetInterface {
            name: name.to_string(),
            rx_bytes: nums[0],
            rx_packets: nums[1],
            tx_bytes: nums[8],
            tx_packets: nums[9],
        });
    }
    out
}

impl NetInterface {
    pub fn is_loopback(&self) -> bool {
        self.name == "lo"
    }
}

/// Busiest non-loopback interface by total bytes, if any.
pub fn primary_interface(ifaces: &[NetInterface]) -> Option<&NetInterface> {
    ifaces
        .iter()
        .filter(|i| !i.is_loopback())
        .max_by_key(|i| i.rx_bytes.saturating_add(i.tx_bytes))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatteryInfo {
    /// `/sys/class/power_supply` entry name, e.g. `BAT0`.
    pub name: String,
    pub percent: u8,
    /// Raw status string: Charging / Discharging / Full / ...
    pub status: String,
}

impl BatteryInfo {
    pub fn is_charging(&self) -> bool {
        self.status.eq_ignore_ascii_case("charging")
    }
    pub fn is_full(&self) -> bool {
        self.status.eq_ignore_ascii_case("full")
    }
}

/// Parse one battery from its sysfs file contents. `type` must
/// be `Battery` (mains adapters report `Mains` and are not
/// batteries); capacity is clamped to 0..=100.
pub fn parse_battery(
    name: &str,
    type_text: &str,
    capacity_text: &str,
    status_text: &str,
) -> Option<BatteryInfo> {
    if !type_text.trim().eq_ignore_ascii_case("battery") {
        return None;
    }
    let percent: i64 = capacity_text.trim().parse().ok()?;
    Some(BatteryInfo {
        name: name.to_string(),
        percent: percent.clamp(0, 100) as u8,
        status: status_text.trim().to_string(),
    })
}

/// `1.4 GiB`, `512 MiB`, `900 B` (binary units, labelled).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// A point-in-time system snapshot for the System / Battery /
/// Network widgets. Every field is optional: absent hardware
/// or a missing file stays absent, with `source_note` saying
/// where the numbers came from (or why there are none).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemSnapshot {
    pub cpu_times: Option<CpuTimes>,
    pub cpu_count: usize,
    pub memory: Option<MemoryInfo>,
    pub load: Option<(f32, f32, f32)>,
    pub uptime_secs: Option<f64>,
    pub interfaces: Vec<NetInterface>,
    pub batteries: Vec<BatteryInfo>,
    /// e.g. "Live readout from /proc and /sys" or the reason
    /// nothing could be read on this platform.
    pub source_note: String,
}

#[cfg(target_os = "linux")]
pub fn read_snapshot() -> SystemSnapshot {
    let stat = std::fs::read_to_string("/proc/stat").unwrap_or_default();
    let mut batteries = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") {
        for entry in entries.flatten() {
            let path = entry.path();
            let read = |f: &str| std::fs::read_to_string(path.join(f)).unwrap_or_default();
            if let Some(b) = parse_battery(
                &entry.file_name().to_string_lossy(),
                &read("type"),
                &read("capacity"),
                &read("status"),
            ) {
                batteries.push(b);
            }
        }
    }
    batteries.sort_by(|a, b| a.name.cmp(&b.name));
    SystemSnapshot {
        cpu_times: parse_cpu_times(&stat),
        cpu_count: parse_cpu_count(&stat),
        memory: std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|t| parse_meminfo(&t)),
        load: std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|t| parse_loadavg(&t)),
        uptime_secs: std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|t| parse_uptime(&t)),
        interfaces: std::fs::read_to_string("/proc/net/dev")
            .map(|t| parse_net_dev(&t))
            .unwrap_or_default(),
        batteries,
        source_note: "Live readout from /proc and /sys".into(),
    }
}

#[cfg(not(target_os = "linux"))]
pub fn read_snapshot() -> SystemSnapshot {
    SystemSnapshot {
        source_note: format!(
            "System readout is not wired up on {} yet (Linux /proc backend only)",
            std::env::consts::OS
        ),
        ..SystemSnapshot::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "\
cpu  1000 10 500 8000 200 0 50 20 0 0
cpu0 500 5 250 4000 100 0 25 10 0 0
cpu1 500 5 250 4000 100 0 25 10 0 0
intr 12345
";

    #[test]
    fn cpu_parse_and_busy_percent() {
        let a = parse_cpu_times(STAT).unwrap();
        assert_eq!(a.user, 1000);
        assert_eq!(a.idle_all(), 8200);
        assert_eq!(parse_cpu_count(STAT), 2);
        // 1000 ticks later, 250 idle: 75% busy.
        let mut b = a;
        b.user += 750;
        b.idle += 250;
        assert_eq!(cpu_busy_percent(&a, &b), Some(75.0));
        // No elapsed ticks / backwards counters: no number.
        assert_eq!(cpu_busy_percent(&a, &a), None);
        assert_eq!(cpu_busy_percent(&b, &a), None);
        assert_eq!(parse_cpu_times("cpu0 1 2 3\n"), None);
        assert_eq!(parse_cpu_count(""), 0);
    }

    #[test]
    fn meminfo_load_uptime() {
        let mem = parse_meminfo(
            "MemTotal:       16384000 kB\nMemFree:         100000 kB\nMemAvailable:    8192000 kB\n",
        )
        .unwrap();
        assert_eq!(mem.used_kb(), 8_192_000);
        assert!((mem.used_percent() - 50.0).abs() < 0.01);
        assert_eq!(parse_meminfo("MemTotal: 0 kB\n"), None);
        assert_eq!(parse_meminfo("garbage"), None);
        assert_eq!(
            parse_loadavg("0.52 0.58 0.59 2/123 4567"),
            Some((0.52, 0.58, 0.59))
        );
        assert_eq!(parse_loadavg("x y"), None);
        assert_eq!(parse_uptime("12345.67 98765.43"), Some(12345.67));
        assert_eq!(parse_uptime(""), None);
    }

    #[test]
    fn net_dev_parse_and_primary() {
        let text = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 26693776    7988    0    0    0     0          0         0 26693776    7988    0    0    0     0       0          0
  eth0: 1413480    1425    0    0    0     0          0         0   190685    1406    0    0    0     0       0          0
 wlan0:  500000     900    0    0    0     0          0         0   100000     800    0    0    0     0       0          0
";
        let ifaces = parse_net_dev(text);
        assert_eq!(ifaces.len(), 3);
        assert_eq!(ifaces[1].name, "eth0");
        assert_eq!(ifaces[1].rx_bytes, 1_413_480);
        assert_eq!(ifaces[1].tx_packets, 1406);
        // Loopback is busiest but never "primary".
        assert_eq!(primary_interface(&ifaces).unwrap().name, "eth0");
        assert!(primary_interface(&ifaces[..1]).is_none());
        assert!(parse_net_dev("").is_empty());
    }

    #[test]
    fn battery_parse() {
        let b = parse_battery("BAT0", "Battery\n", "87\n", "Discharging\n").unwrap();
        assert_eq!(b.percent, 87);
        assert!(!b.is_charging() && !b.is_full());
        assert!(parse_battery("BAT0", "Battery", "101", "Charging")
            .unwrap()
            .is_charging());
        assert_eq!(
            parse_battery("BAT0", "Battery", "101", "Full")
                .unwrap()
                .percent,
            100
        );
        // Mains adapters are not batteries; junk capacity is absent.
        assert_eq!(parse_battery("AC", "Mains", "100", "Full"), None);
        assert_eq!(parse_battery("BAT0", "Battery", "?", "Full"), None);
    }

    #[test]
    fn byte_formatting() {
        assert_eq!(format_bytes(900), "900 B");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(512 * 1024 * 1024), "512 MiB");
        assert_eq!(format_bytes(8 * 1024 * 1024 * 1024), "8.0 GiB");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn live_snapshot_reads_proc() {
        // The test host is Linux with /proc mounted; the readout
        // must be real, not a fixture.
        let snap = read_snapshot();
        assert!(snap.cpu_times.is_some(), "cpu times from /proc/stat");
        assert!(snap.cpu_count >= 1);
        assert!(snap.memory.is_some(), "memory from /proc/meminfo");
        assert!(snap.load.is_some());
        assert!(snap.uptime_secs.is_some());
        assert!(!snap.interfaces.is_empty());
    }
}

#[cfg(test)]
mod proof3_tests {
    use super::*;
    #[test]
    fn hostile_proc_fixtures_never_panic_or_shift() {
        let max = CpuTimes {
            user: u64::MAX,
            nice: 1,
            system: 1,
            idle: u64::MAX,
            iowait: 1,
            irq: 0,
            softirq: 0,
            steal: 0,
        };
        assert_eq!(max.total(), u64::MAX);
        assert_eq!(max.idle_all(), u64::MAX);
        assert!(parse_cpu_times("cpu 1 garbage 2 3 4 5 6 7 8\n").is_none());
        assert!(parse_loadavg("nan inf -1 1/2 3").is_none());
        assert!(parse_uptime("inf 1").is_none());
        assert!(parse_uptime("-5 1").is_none());
        let dev = "  eth0: 1 garbage 3 4 5 6 7 8 9 10 11 12 13 14 15 16\n";
        assert!(parse_net_dev(dev).is_empty());
    }
}
