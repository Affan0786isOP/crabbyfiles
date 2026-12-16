//! Resource Monitor model: network / disk I/O / pressure sampling
//! from `/proc` (Linux), fixed-capacity history ring buffers, rate
//! deltas, and sortable/filterable rows. Pure std, read-only: this
//! module never writes to `/proc` or signals anything. Off Linux the
//! sampler returns an empty snapshot and the UI says so honestly.

use std::collections::{HashMap, VecDeque};

/// Fixed-capacity ring buffer: oldest samples fall off the front.
/// Backs every history graph so memory stays flat however long the
/// app runs (no unbounded Vec growth).
#[derive(Clone, Debug, PartialEq)]
pub struct RingBuffer {
    cap: usize,
    buf: VecDeque<f64>,
}

impl RingBuffer {
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            buf: VecDeque::new(),
        }
    }
    pub fn push(&mut self, v: f64) {
        if self.buf.len() == self.cap {
            self.buf.pop_front();
        }
        self.buf
            .push_back(if v.is_finite() { v.max(0.0) } else { 0.0 });
    }
    pub fn len(&self) -> usize {
        self.buf.len()
    }
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
    pub fn capacity(&self) -> usize {
        self.cap
    }
    pub fn last(&self) -> f64 {
        self.buf.back().copied().unwrap_or(0.0)
    }
    pub fn peak(&self) -> f64 {
        self.buf.iter().copied().fold(0.0, f64::max)
    }
    pub fn mean(&self) -> f64 {
        if self.buf.is_empty() {
            0.0
        } else {
            self.buf.iter().sum::<f64>() / self.buf.len() as f64
        }
    }
    /// Oldest-first copy for graph drawing.
    pub fn values(&self) -> Vec<f64> {
        self.buf.iter().copied().collect()
    }
    /// Values scaled to 0..=100 against the peak (min scale avoids a
    /// flat-zero graph looking like a spike). For area graphs whose
    /// axis is a rate, not a percentage.
    pub fn scaled_pct(&self) -> Vec<f32> {
        let peak = self.peak().max(1.0);
        self.buf.iter().map(|v| (v / peak * 100.0) as f32).collect()
    }
}

impl Default for RingBuffer {
    fn default() -> Self {
        Self::new(60)
    }
}

// ---------- /proc/net/dev ----------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetDev {
    pub name: String,
    pub rx_bytes: u64,
    pub rx_packets: u64,
    pub rx_errors: u64,
    pub rx_drops: u64,
    pub tx_bytes: u64,
    pub tx_packets: u64,
    pub tx_errors: u64,
    pub tx_drops: u64,
}
impl NetDev {
    pub fn is_loopback(&self) -> bool {
        self.name == "lo"
    }
}

/// Parse `/proc/net/dev`. Header lines (containing `|`) are skipped;
/// malformed rows are dropped, never guessed.
pub fn parse_net_dev(text: &str) -> Vec<NetDev> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || name.contains('|') || name.contains(char::is_whitespace) {
            continue;
        }
        let f: Vec<u64> = rest
            .split_whitespace()
            .map(|v| v.parse().unwrap_or(0))
            .collect();
        if f.len() < 16 {
            continue;
        }
        out.push(NetDev {
            name: name.to_string(),
            rx_bytes: f[0],
            rx_packets: f[1],
            rx_errors: f[2],
            rx_drops: f[3],
            tx_bytes: f[8],
            tx_packets: f[9],
            tx_errors: f[10],
            tx_drops: f[11],
        });
    }
    out
}

// ---------- /proc/diskstats ----------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiskStat {
    pub name: String,
    pub reads: u64,
    pub sectors_read: u64,
    pub read_ms: u64,
    pub writes: u64,
    pub sectors_written: u64,
    pub write_ms: u64,
    pub io_in_progress: u64,
    pub io_ms: u64,
}
impl DiskStat {
    pub fn read_bytes(&self) -> u64 {
        self.sectors_read.saturating_mul(512)
    }
    pub fn write_bytes(&self) -> u64 {
        self.sectors_written.saturating_mul(512)
    }
    /// Whole disks only (not partitions / loop / ram): the rows a
    /// Resource Monitor disk graph should sum to avoid double count.
    pub fn is_whole_disk(&self) -> bool {
        let n = &self.name;
        if n.starts_with("loop") || n.starts_with("ram") || n.starts_with("dm-") {
            return false;
        }
        // nvme0n1 / mmcblk0 are whole; nvme0n1p2 / mmcblk0p1 are parts.
        if n.starts_with("nvme") || n.starts_with("mmcblk") {
            return !n
                .rsplit('p')
                .next()
                .is_some_and(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
                || n.ends_with(|c: char| c.is_ascii_digit()) && !n.contains('p');
        }
        // sd/vd/xvd/hd: trailing digit means partition (sda1).
        !n.chars().last().is_some_and(|c| c.is_ascii_digit())
    }
}

/// Parse `/proc/diskstats` (major minor name + 11+ counters).
pub fn parse_diskstats(text: &str) -> Vec<DiskStat> {
    let mut out = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 14 {
            continue;
        }
        let num = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        out.push(DiskStat {
            name: f[2].to_string(),
            reads: num(3),
            sectors_read: num(5),
            read_ms: num(6),
            writes: num(7),
            sectors_written: num(9),
            write_ms: num(10),
            io_in_progress: num(11),
            io_ms: num(12),
        });
    }
    out
}

// ---------- /proc/pressure/* (PSI) ----------

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pressure {
    pub some_avg10: f32,
    pub some_avg60: f32,
    pub full_avg10: f32,
    pub full_avg60: f32,
}
/// Parse one PSI file (`some avg10=.. avg60=.. avg300=.. total=..`).
pub fn parse_pressure(text: &str) -> Pressure {
    let mut p = Pressure::default();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let kind = it.next().unwrap_or("");
        for tok in it {
            if let Some((k, v)) = tok.split_once('=') {
                let val: f32 = v.parse().unwrap_or(0.0);
                match (kind, k) {
                    ("some", "avg10") => p.some_avg10 = val,
                    ("some", "avg60") => p.some_avg60 = val,
                    ("full", "avg10") => p.full_avg10 = val,
                    ("full", "avg60") => p.full_avg60 = val,
                    _ => {}
                }
            }
        }
    }
    p
}

// ---------- /proc/<pid>/io ----------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcIo {
    pub read_bytes: u64,
    pub write_bytes: u64,
    pub cancelled_write_bytes: u64,
}
pub fn parse_proc_io(text: &str) -> ProcIo {
    let mut io = ProcIo::default();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let n: u64 = v.trim().parse().unwrap_or(0);
            match k.trim() {
                "read_bytes" => io.read_bytes = n,
                "write_bytes" => io.write_bytes = n,
                "cancelled_write_bytes" => io.cancelled_write_bytes = n,
                _ => {}
            }
        }
    }
    io
}

// ---------- snapshot + rates ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResourceSnapshot {
    pub net: Vec<NetDev>,
    pub disks: Vec<DiskStat>,
    pub cpu_pressure: Pressure,
    pub mem_pressure: Pressure,
    pub io_pressure: Pressure,
    /// False off Linux / when /proc is unreadable: UI shows an honest
    /// "not available on this platform" instead of zeroed graphs.
    pub available: bool,
}

pub fn sample_resources() -> ResourceSnapshot {
    #[cfg(target_os = "linux")]
    {
        let net = std::fs::read_to_string("/proc/net/dev")
            .map(|s| parse_net_dev(&s))
            .unwrap_or_default();
        let disks = std::fs::read_to_string("/proc/diskstats")
            .map(|s| parse_diskstats(&s))
            .unwrap_or_default();
        let psi = |n: &str| {
            std::fs::read_to_string(format!("/proc/pressure/{n}"))
                .map(|s| parse_pressure(&s))
                .unwrap_or_default()
        };
        ResourceSnapshot {
            available: !net.is_empty() || !disks.is_empty(),
            cpu_pressure: psi("cpu"),
            mem_pressure: psi("memory"),
            io_pressure: psi("io"),
            net,
            disks,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        ResourceSnapshot::default()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetRate {
    pub name: String,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub errors: u64,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiskRate {
    pub name: String,
    pub read_bps: f64,
    pub write_bps: f64,
    pub reads_per_sec: f64,
    pub writes_per_sec: f64,
    /// % of wall time the device had I/O in flight (io_ms delta).
    pub busy_pct: f32,
}

fn rate(now: u64, prev: u64, dt: f64) -> f64 {
    // Counter reset/wrap (interface bounce): report 0, not a spike.
    if now < prev || dt <= 0.0 {
        0.0
    } else {
        (now - prev) as f64 / dt
    }
}

/// Stateful rate tracker with history ring buffers for the graphs.
/// Totals exclude loopback (net) and partitions (disk) by default so
/// the headline numbers match what a user means by "network/disk".
#[derive(Clone, Debug)]
pub struct ResourceTracker {
    prev_net: HashMap<String, NetDev>,
    prev_disks: HashMap<String, DiskStat>,
    pub net_rates: Vec<NetRate>,
    pub disk_rates: Vec<DiskRate>,
    pub rx_history: RingBuffer,
    pub tx_history: RingBuffer,
    pub read_history: RingBuffer,
    pub write_history: RingBuffer,
    pub cpu_pressure_history: RingBuffer,
    pub available: bool,
    primed: bool,
}
impl Default for ResourceTracker {
    fn default() -> Self {
        Self {
            prev_net: HashMap::new(),
            prev_disks: HashMap::new(),
            net_rates: Vec::new(),
            disk_rates: Vec::new(),
            rx_history: RingBuffer::new(60),
            tx_history: RingBuffer::new(60),
            read_history: RingBuffer::new(60),
            write_history: RingBuffer::new(60),
            cpu_pressure_history: RingBuffer::new(60),
            available: false,
            primed: false,
        }
    }
}
impl ResourceTracker {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn update(&mut self, snap: &ResourceSnapshot, dt_secs: f32) {
        let dt = (dt_secs as f64).max(0.05);
        self.available = snap.available;
        self.net_rates = snap
            .net
            .iter()
            .map(|n| {
                let p = self.prev_net.get(&n.name);
                NetRate {
                    name: n.name.clone(),
                    rx_bps: p.map(|p| rate(n.rx_bytes, p.rx_bytes, dt)).unwrap_or(0.0),
                    tx_bps: p.map(|p| rate(n.tx_bytes, p.tx_bytes, dt)).unwrap_or(0.0),
                    rx_bytes: n.rx_bytes,
                    tx_bytes: n.tx_bytes,
                    errors: n.rx_errors + n.tx_errors + n.rx_drops + n.tx_drops,
                }
            })
            .collect();
        self.disk_rates = snap
            .disks
            .iter()
            .map(|d| {
                let p = self.prev_disks.get(&d.name);
                DiskRate {
                    name: d.name.clone(),
                    read_bps: p
                        .map(|p| rate(d.read_bytes(), p.read_bytes(), dt))
                        .unwrap_or(0.0),
                    write_bps: p
                        .map(|p| rate(d.write_bytes(), p.write_bytes(), dt))
                        .unwrap_or(0.0),
                    reads_per_sec: p.map(|p| rate(d.reads, p.reads, dt)).unwrap_or(0.0),
                    writes_per_sec: p.map(|p| rate(d.writes, p.writes, dt)).unwrap_or(0.0),
                    busy_pct: p
                        .map(|p| (rate(d.io_ms, p.io_ms, dt) / 10.0).min(100.0) as f32)
                        .unwrap_or(0.0),
                }
            })
            .collect();
        if self.primed {
            self.rx_history.push(self.total_rx_bps());
            self.tx_history.push(self.total_tx_bps());
            self.read_history.push(self.total_read_bps());
            self.write_history.push(self.total_write_bps());
            self.cpu_pressure_history
                .push(snap.cpu_pressure.some_avg10 as f64);
        }
        self.prev_net = snap
            .net
            .iter()
            .map(|n| (n.name.clone(), n.clone()))
            .collect();
        self.prev_disks = snap
            .disks
            .iter()
            .map(|d| (d.name.clone(), d.clone()))
            .collect();
        self.primed = true;
    }
    pub fn total_rx_bps(&self) -> f64 {
        self.net_rates
            .iter()
            .filter(|r| r.name != "lo")
            .map(|r| r.rx_bps)
            .sum()
    }
    pub fn total_tx_bps(&self) -> f64 {
        self.net_rates
            .iter()
            .filter(|r| r.name != "lo")
            .map(|r| r.tx_bps)
            .sum()
    }
    pub fn total_read_bps(&self) -> f64 {
        self.disk_rates
            .iter()
            .filter(|r| {
                DiskStat {
                    name: r.name.clone(),
                    ..Default::default()
                }
                .is_whole_disk()
            })
            .map(|r| r.read_bps)
            .sum()
    }
    pub fn total_write_bps(&self) -> f64 {
        self.disk_rates
            .iter()
            .filter(|r| {
                DiskStat {
                    name: r.name.clone(),
                    ..Default::default()
                }
                .is_whole_disk()
            })
            .map(|r| r.write_bps)
            .sum()
    }
}

/// Sort net rows busiest-first; filter by substring (search box).
pub fn sort_net_rates(rows: &mut [NetRate]) {
    rows.sort_by(|a, b| {
        (b.rx_bps + b.tx_bps)
            .partial_cmp(&(a.rx_bps + a.tx_bps))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.name.cmp(&b.name))
    });
}
pub fn sort_disk_rates(rows: &mut [DiskRate]) {
    rows.sort_by(|a, b| {
        (b.read_bps + b.write_bps)
            .partial_cmp(&(a.read_bps + a.write_bps))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.name.cmp(&b.name))
    });
}
pub fn filter_net<'a>(rows: &'a [NetRate], q: &str) -> Vec<&'a NetRate> {
    let q = q.trim().to_lowercase();
    rows.iter()
        .filter(|r| q.is_empty() || r.name.to_lowercase().contains(&q))
        .collect()
}
pub fn filter_disks<'a>(rows: &'a [DiskRate], q: &str) -> Vec<&'a DiskRate> {
    let q = q.trim().to_lowercase();
    rows.iter()
        .filter(|r| q.is_empty() || r.name.to_lowercase().contains(&q))
        .collect()
}

/// "1.2 MB/s" style rate; B/KB/MB/GB per second, 1024-based.
pub fn human_rate(bps: f64) -> String {
    const UNITS: [&str; 5] = ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"];
    let mut v = bps.max(0.0);
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{v:.0} {}", UNITS[i])
    } else if v >= 100.0 {
        format!("{v:.0} {}", UNITS[i])
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// Group process rows by name (Windows 11 "Apps" style rollup):
/// (name, count, total cpu%, total rss_kb), busiest first.
pub fn group_by_name(rows: &[crate::ProcRow]) -> Vec<(String, usize, f32, u64)> {
    let mut map: HashMap<String, (usize, f32, u64)> = HashMap::new();
    for r in rows {
        let e = map.entry(r.proc.name.clone()).or_default();
        e.0 += 1;
        e.1 += r.cpu_pct;
        e.2 += r.proc.rss_kb;
    }
    let mut out: Vec<_> = map
        .into_iter()
        .map(|(n, (c, cpu, rss))| (n, c, cpu, rss))
        .collect();
    out.sort_by(|a, b| {
        b.2.partial_cmp(&a.2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.3.cmp(&a.3))
            .then_with(|| a.0.cmp(&b.0))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    const NET: &str = "Inter-|   Receive                                                |  Transmit\n face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n    lo: 1000000    5000    0    0    0     0          0         0  1000000    5000    0    0    0     0       0          0\n  eth0: 5000000   20000    2    1    0     0          0         0  2000000   10000    3    0    0     0       0          0\nbad line without colon\n wlan0: 1 2 3\n";
    const DISK: &str = "   8       0 sda 1000 0 80000 500 2000 0 160000 900 0 1200 1400\n   8       1 sda1 900 0 70000 400 1800 0 150000 800 0 1000 1200\n 259       0 nvme0n1 5000 0 400000 2000 6000 0 480000 3000 2 4000 5000\n 259       1 nvme0n1p1 100 0 8000 50 100 0 8000 60 0 100 110\n   7       0 loop0 10 0 80 1 0 0 0 0 0 1 1\n";
    #[test]
    fn net_dev_parses_and_skips_headers() {
        let v = parse_net_dev(NET);
        assert_eq!(v.len(), 2);
        assert_eq!(v[1].name, "eth0");
        assert_eq!(
            (v[1].rx_bytes, v[1].tx_bytes, v[1].rx_errors),
            (5_000_000, 2_000_000, 2)
        );
        assert!(v[0].is_loopback());
    }
    #[test]
    fn diskstats_parses_sectors_to_bytes() {
        let v = parse_diskstats(DISK);
        assert_eq!(v.len(), 5);
        assert_eq!(v[0].read_bytes(), 80_000 * 512);
        assert_eq!(v[2].io_in_progress, 2);
    }
    #[test]
    fn whole_disk_classification() {
        let v = parse_diskstats(DISK);
        let whole: Vec<&str> = v
            .iter()
            .filter(|d| d.is_whole_disk())
            .map(|d| d.name.as_str())
            .collect();
        assert_eq!(whole, ["sda", "nvme0n1"]);
    }
    #[test]
    fn pressure_parses_some_and_full() {
        let p = parse_pressure("some avg10=1.50 avg60=0.75 avg300=0.10 total=123\nfull avg10=0.25 avg60=0.10 avg300=0.00 total=45\n");
        assert_eq!((p.some_avg10, p.full_avg10), (1.5, 0.25));
        assert_eq!(parse_pressure(""), Pressure::default());
    }
    #[test]
    fn proc_io_parses() {
        let io = parse_proc_io(
            "rchar: 9\nread_bytes: 4096\nwrite_bytes: 8192\ncancelled_write_bytes: 512\n",
        );
        assert_eq!((io.read_bytes, io.write_bytes), (4096, 8192));
    }
    #[test]
    fn ring_buffer_caps_and_scales() {
        let mut r = RingBuffer::new(3);
        for v in [1.0, 2.0, 3.0, 4.0] {
            r.push(v);
        }
        assert_eq!(r.values(), [2.0, 3.0, 4.0]);
        assert_eq!(r.peak(), 4.0);
        assert_eq!(r.scaled_pct(), [50.0, 75.0, 100.0]);
        r.push(f64::NAN);
        assert_eq!(r.last(), 0.0);
    }
    #[test]
    fn tracker_rates_exclude_loopback_and_partitions() {
        let mut t = ResourceTracker::new();
        let s1 = ResourceSnapshot {
            net: parse_net_dev(NET),
            disks: parse_diskstats(DISK),
            available: true,
            ..Default::default()
        };
        t.update(&s1, 1.0);
        assert_eq!(t.total_rx_bps(), 0.0, "first sample primes only");
        let mut s2 = s1.clone();
        s2.net[0].rx_bytes += 10_000_000; // lo: must not count
        s2.net[1].rx_bytes += 2_000_000;
        s2.net[1].tx_bytes += 1_000_000;
        s2.disks[0].sectors_read += 2048; // sda +1 MiB
        s2.disks[1].sectors_read += 999_999; // sda1 partition: must not count
        t.update(&s2, 2.0);
        assert_eq!(t.total_rx_bps(), 1_000_000.0);
        assert_eq!(t.total_tx_bps(), 500_000.0);
        assert_eq!(t.total_read_bps(), 512.0 * 1024.0);
        assert_eq!(t.rx_history.len(), 1);
    }
    #[test]
    fn counter_reset_is_zero_not_spike() {
        let mut t = ResourceTracker::new();
        let s1 = ResourceSnapshot {
            net: parse_net_dev(NET),
            available: true,
            ..Default::default()
        };
        t.update(&s1, 1.0);
        let mut s2 = s1.clone();
        s2.net[1].rx_bytes = 10;
        t.update(&s2, 1.0);
        assert_eq!(t.total_rx_bps(), 0.0);
    }
    #[test]
    fn human_rate_units() {
        assert_eq!(human_rate(0.0), "0 B/s");
        assert_eq!(human_rate(512.0), "512 B/s");
        assert_eq!(human_rate(1536.0), "1.5 KB/s");
        assert_eq!(human_rate(5.0 * 1024.0 * 1024.0), "5.0 MB/s");
    }
    #[test]
    fn sort_and_filter_rows() {
        let mut rows = vec![
            NetRate {
                name: "eth0".into(),
                rx_bps: 10.0,
                ..Default::default()
            },
            NetRate {
                name: "wlan0".into(),
                rx_bps: 99.0,
                ..Default::default()
            },
        ];
        sort_net_rates(&mut rows);
        assert_eq!(rows[0].name, "wlan0");
        assert_eq!(filter_net(&rows, "ETH").len(), 1);
        assert_eq!(filter_net(&rows, "").len(), 2);
    }
    #[test]
    fn group_by_name_rolls_up() {
        let mk = |pid: u32, name: &str, cpu: f32, rss: u64| crate::ProcRow {
            proc: crate::ProcInfo {
                pid,
                name: name.into(),
                rss_kb: rss,
                ..Default::default()
            },
            cpu_pct: cpu,
        };
        let g = group_by_name(&[
            mk(1, "firefox", 10.0, 100),
            mk(2, "firefox", 5.0, 50),
            mk(3, "code", 20.0, 10),
        ]);
        assert_eq!(g[0].0, "code");
        assert_eq!(g[1], ("firefox".to_string(), 2, 15.0, 150));
    }
}
