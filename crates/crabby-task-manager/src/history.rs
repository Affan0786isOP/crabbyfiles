//! Usage history (Leap-3): persisted per-app resource usage
//! over time — the "App history" surface. The GUI records one
//! aggregate per refresh while it runs; nothing records while
//! the app is closed, and gaps are counted, never interpolated.
//!
//! Honesty rules:
//! - CPU seconds are credited from the measured per-core CPU%
//!   over the real sample interval, capped per sample
//!   ([`MAX_CREDIT_SECS`]) so a long pause/sleep cannot credit
//!   hours at the last measured rate; the excess is a counted
//!   gap, not usage.
//! - Apps are grouped by process *name* (pids are reused; a
//!   name may cover several processes — the peak instance count
//!   is kept so that is visible, not hidden).
//! - I/O totals are deltas of the per-process cumulative
//!   counters between consecutive samples of the same pid.
//!   A pid whose counters are unreadable contributes nothing
//!   and the app's I/O is marked partial (`io_partial`), never
//!   silently presented as complete; counter resets (pid
//!   reuse) contribute nothing for that interval.
//! - Only process names are stored — never command lines,
//!   users, or pids — so the history file is not an argv log.
//! - Storage is bounded ([`MAX_HISTORY_APPS`],
//!   [`MAX_HISTORY_POINTS`], [`MAX_HISTORY_BYTES`]); pruning
//!   drops the smallest CPU consumers first and is counted.

use std::collections::{BTreeMap, HashMap, VecDeque};

use crate::{human_cpu_time, human_kb, ProcRow};

pub const MAX_HISTORY_APPS: usize = 512;
pub const MAX_HISTORY_POINTS: usize = 3600;
pub const MAX_HISTORY_BYTES: u64 = 2 * 1024 * 1024;
/// Longest interval credited at the measured rate in one
/// sample. Beyond this the excess counts as a gap.
pub const MAX_CREDIT_SECS: f64 = 60.0;
/// Intervals longer than this count as a recording gap.
pub const GAP_SECS: f64 = 15.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppUsage {
    pub name: String,
    /// Samples in which at least one process of this name ran.
    pub samples: u64,
    /// Credited CPU seconds (100% of one core for 1s = 1.0).
    pub cpu_secs: f64,
    /// Peak summed CPU% (per-core scale) in one sample.
    pub peak_cpu_pct: f32,
    /// Peak summed RSS across same-named processes.
    pub peak_rss_kb: u64,
    /// Summed RSS at the most recent sample it appeared in.
    pub last_rss_kb: u64,
    /// Most same-named processes seen in one sample.
    pub peak_instances: u32,
    /// Storage bytes read/written, summed from per-pid deltas.
    pub io_read_bytes: u64,
    pub io_write_bytes: u64,
    /// True when some sample had unreadable I/O counters, so
    /// the I/O totals understate the truth by an unknown amount.
    pub io_partial: bool,
    pub first_seen_unix: i64,
    pub last_seen_unix: i64,
}

impl AppUsage {
    /// Mean CPU% (per-core scale) over credited samples is not
    /// stored; this is CPU seconds per recorded sample-second
    /// of presence, i.e. average cores busy while present,
    /// approximated from samples (interval varies 1/2/5s).
    pub fn cpu_share_pct(&self, total_cpu_secs: f64) -> f64 {
        if total_cpu_secs > 0.0 {
            self.cpu_secs / total_cpu_secs * 100.0
        } else {
            0.0
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SystemPoint {
    pub at_unix: i64,
    pub cpu_pct: f32,
    pub mem_pct: f32,
    pub load1: f32,
    pub processes: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageHistory {
    pub apps: BTreeMap<String, AppUsage>,
    pub points: VecDeque<SystemPoint>,
    pub total_samples: u64,
    pub gap_count: u64,
    pub gap_secs: f64,
    pub pruned_apps: u64,
    /// Transient per-pid I/O baselines; never persisted.
    io_baseline: HashMap<u32, (Option<u64>, Option<u64>)>,
}

impl UsageHistory {
    pub fn is_empty(&self) -> bool {
        self.total_samples == 0 && self.apps.is_empty()
    }

    pub fn total_cpu_secs(&self) -> f64 {
        self.apps.values().map(|a| a.cpu_secs).sum()
    }

    pub fn span_secs(&self) -> i64 {
        match (self.points.front(), self.points.back()) {
            (Some(a), Some(b)) => (b.at_unix - a.at_unix).max(0),
            _ => 0,
        }
    }

    /// Record one refresh. `dt_secs` is the real interval the
    /// rows' CPU% was measured over. Returns false (records
    /// nothing) for a non-finite/non-positive interval or an
    /// empty row set from a failed sampler — an unavailable
    /// sampler must not write a fake idle sample.
    pub fn ingest(
        &mut self,
        rows: &[ProcRow],
        cpu_pct: f32,
        mem_pct: f32,
        load1: f32,
        at_unix: i64,
        dt_secs: f64,
    ) -> bool {
        if rows.is_empty() || !dt_secs.is_finite() || dt_secs <= 0.0 {
            return false;
        }
        if dt_secs > GAP_SECS {
            self.gap_count += 1;
            self.gap_secs += dt_secs - MAX_CREDIT_SECS.min(dt_secs);
        }
        let credit = dt_secs.min(MAX_CREDIT_SECS);
        // Aggregate this sample by name first.
        struct Agg {
            cpu_pct: f32,
            rss_kb: u64,
            instances: u32,
            io_read: u64,
            io_write: u64,
            io_partial: bool,
        }
        let mut agg: HashMap<&str, Agg> = HashMap::new();
        let mut seen_pids = std::collections::HashSet::new();
        for row in rows {
            let p = &row.proc;
            seen_pids.insert(p.pid);
            let e = agg.entry(p.name.as_str()).or_insert(Agg {
                cpu_pct: 0.0,
                rss_kb: 0,
                instances: 0,
                io_read: 0,
                io_write: 0,
                io_partial: false,
            });
            e.cpu_pct += row.cpu_pct.max(0.0);
            e.rss_kb = e.rss_kb.saturating_add(p.rss_kb);
            e.instances += 1;
            match (
                self.io_baseline.get(&p.pid),
                p.io_read_bytes,
                p.io_write_bytes,
            ) {
                (Some(&(Some(pr), Some(pw))), Some(r), Some(w)) => {
                    // Reset/reuse: counters going backwards
                    // contribute nothing this interval.
                    e.io_read = e.io_read.saturating_add(r.saturating_sub(pr));
                    e.io_write = e.io_write.saturating_add(w.saturating_sub(pw));
                }
                _ => {
                    if p.io_read_bytes.is_none() || p.io_write_bytes.is_none() {
                        e.io_partial = true;
                    }
                }
            }
            self.io_baseline
                .insert(p.pid, (p.io_read_bytes, p.io_write_bytes));
        }
        // Baselines for exited pids are dropped so a reused
        // pid starts fresh instead of delta-ing a stranger.
        self.io_baseline.retain(|pid, _| seen_pids.contains(pid));
        for (name, a) in agg {
            let e = self
                .apps
                .entry(name.to_string())
                .or_insert_with(|| AppUsage {
                    name: name.to_string(),
                    first_seen_unix: at_unix,
                    last_seen_unix: at_unix,
                    ..Default::default()
                });
            e.samples += 1;
            e.cpu_secs += a.cpu_pct as f64 / 100.0 * credit;
            e.peak_cpu_pct = e.peak_cpu_pct.max(a.cpu_pct);
            e.peak_rss_kb = e.peak_rss_kb.max(a.rss_kb);
            e.last_rss_kb = a.rss_kb;
            e.peak_instances = e.peak_instances.max(a.instances);
            e.io_read_bytes = e.io_read_bytes.saturating_add(a.io_read);
            e.io_write_bytes = e.io_write_bytes.saturating_add(a.io_write);
            e.io_partial |= a.io_partial;
            if e.first_seen_unix == 0 {
                e.first_seen_unix = at_unix;
            }
            e.last_seen_unix = at_unix;
        }
        self.prune();
        self.points.push_back(SystemPoint {
            at_unix,
            cpu_pct: if cpu_pct.is_finite() { cpu_pct } else { 0.0 },
            mem_pct: if mem_pct.is_finite() { mem_pct } else { 0.0 },
            load1: if load1.is_finite() { load1 } else { 0.0 },
            processes: rows.len() as u32,
        });
        while self.points.len() > MAX_HISTORY_POINTS {
            self.points.pop_front();
        }
        self.total_samples += 1;
        true
    }

    fn prune(&mut self) {
        while self.apps.len() > MAX_HISTORY_APPS {
            let victim = self
                .apps
                .values()
                .min_by(|a, b| {
                    a.cpu_secs
                        .partial_cmp(&b.cpu_secs)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then(a.last_seen_unix.cmp(&b.last_seen_unix))
                })
                .map(|a| a.name.clone());
            match victim {
                Some(name) => {
                    self.apps.remove(&name);
                    self.pruned_apps += 1;
                }
                None => break,
            }
        }
    }

    /// Top consumers by credited CPU seconds, optionally
    /// filtered by a case-insensitive name substring.
    pub fn top(&self, query: &str, limit: usize) -> Vec<AppUsage> {
        let q = query.trim().to_lowercase();
        let mut v: Vec<AppUsage> = self
            .apps
            .values()
            .filter(|a| q.is_empty() || a.name.to_lowercase().contains(&q))
            .cloned()
            .collect();
        v.sort_by(|a, b| {
            b.cpu_secs
                .partial_cmp(&a.cpu_secs)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(b.peak_rss_kb.cmp(&a.peak_rss_kb))
                .then(a.name.cmp(&b.name))
        });
        v.truncate(limit);
        v
    }

    pub fn clear(&mut self) {
        *self = UsageHistory::default();
    }

    pub fn summary_label(&self) -> String {
        if self.is_empty() {
            return "No usage recorded yet — recording runs while this app is open".into();
        }
        let mut s = format!(
            "{} samples · {} apps · {} CPU credited",
            self.total_samples,
            self.apps.len(),
            human_cpu_time(self.total_cpu_secs())
        );
        if self.gap_count > 0 {
            s.push_str(&format!(
                " · {} recording gap{} (not interpolated)",
                self.gap_count,
                if self.gap_count == 1 { "" } else { "s" }
            ));
        }
        if self.pruned_apps > 0 {
            s.push_str(&format!(" · {} smallest apps pruned", self.pruned_apps));
        }
        s
    }

    pub fn serialize(&self) -> String {
        let mut out = String::from("crabby-tm-history\t1\n");
        out.push_str(&format!(
            "meta\t{}\t{}\t{:.3}\t{}\n",
            self.total_samples, self.gap_count, self.gap_secs, self.pruned_apps
        ));
        for a in self.apps.values() {
            out.push_str(&format!(
                "app\t{}\t{}\t{:.4}\t{:.2}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                escape(&a.name),
                a.samples,
                a.cpu_secs,
                a.peak_cpu_pct,
                a.peak_rss_kb,
                a.last_rss_kb,
                a.peak_instances,
                a.io_read_bytes,
                a.io_write_bytes,
                u8::from(a.io_partial),
                a.first_seen_unix,
                a.last_seen_unix,
            ));
        }
        for p in &self.points {
            out.push_str(&format!(
                "point\t{}\t{:.2}\t{:.2}\t{:.3}\t{}\n",
                p.at_unix, p.cpu_pct, p.mem_pct, p.load1, p.processes
            ));
        }
        out
    }

    /// Strict-enough parse: unknown lines are ignored (a newer
    /// version's records survive a downgrade read as absent,
    /// not corrupt), malformed known lines are skipped, and a
    /// missing/wrong header is an error so a foreign file is
    /// never silently treated as empty history.
    pub fn parse(text: &str) -> Result<UsageHistory, String> {
        let mut lines = text.lines();
        match lines.next() {
            Some(h) if h == "crabby-tm-history\t1" => {}
            _ => return Err("not a crabby-tm-history v1 file".into()),
        }
        let mut h = UsageHistory::default();
        // Bounded work even for a cap-sized hostile file:
        // real history is <=512 apps + <=3600 points + meta.
        for line in lines.take(8_192) {
            let f: Vec<&str> = line.split('\t').collect();
            match f.first().copied() {
                Some("meta") if f.len() == 5 => {
                    h.total_samples = f[1].parse().unwrap_or(0);
                    h.gap_count = f[2].parse().unwrap_or(0);
                    h.gap_secs = f[3].parse::<f64>().unwrap_or(0.0).max(0.0);
                    h.pruned_apps = f[4].parse().unwrap_or(0);
                }
                Some("app") if f.len() == 13 && h.apps.len() < MAX_HISTORY_APPS => {
                    let name = unescape(f[1]);
                    if name.is_empty() || name.chars().count() > 256 {
                        continue;
                    }
                    let parse_f = |s: &str| s.parse::<f64>().unwrap_or(0.0);
                    h.apps.insert(
                        name.clone(),
                        AppUsage {
                            name,
                            samples: f[2].parse().unwrap_or(0),
                            cpu_secs: parse_f(f[3]).max(0.0),
                            peak_cpu_pct: (parse_f(f[4]) as f32).max(0.0),
                            peak_rss_kb: f[5].parse().unwrap_or(0),
                            last_rss_kb: f[6].parse().unwrap_or(0),
                            peak_instances: f[7].parse().unwrap_or(0),
                            io_read_bytes: f[8].parse().unwrap_or(0),
                            io_write_bytes: f[9].parse().unwrap_or(0),
                            io_partial: f[10] == "1",
                            first_seen_unix: f[11].parse().unwrap_or(0),
                            last_seen_unix: f[12].parse().unwrap_or(0),
                        },
                    );
                }
                Some("point") if f.len() == 6 => {
                    if h.points.len() >= MAX_HISTORY_POINTS {
                        h.points.pop_front();
                    }
                    // Non-finite/hostile magnitudes clamp to a
                    // sane range instead of poisoning graphs.
                    let finite = |v: f32, hi: f32| {
                        if v.is_finite() {
                            v.clamp(0.0, hi)
                        } else {
                            0.0
                        }
                    };
                    h.points.push_back(SystemPoint {
                        at_unix: f[1].parse().unwrap_or(0),
                        cpu_pct: finite(f[2].parse().unwrap_or(0.0), 100_000.0),
                        mem_pct: finite(f[3].parse().unwrap_or(0.0), 100.0),
                        load1: finite(f[4].parse().unwrap_or(0.0), 100_000.0),
                        processes: f[5].parse().unwrap_or(0),
                    });
                }
                _ => {}
            }
        }
        Ok(h)
    }
}

fn escape(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\t', "%09")
        .replace('\n', "%0A")
        .replace('\r', "%0D")
}

fn unescape(s: &str) -> String {
    s.replace("%09", "\t")
        .replace("%0A", "\n")
        .replace("%0D", "\r")
        .replace("%25", "%")
}

/// Where usage history lives: `$CRABBY_TM_HISTORY` override
/// (empty disables), else beside the prefs file
/// (`task-history.conf` in the same config directory).
pub fn history_path_from_env(get: impl Fn(&str) -> Option<String>) -> Option<std::path::PathBuf> {
    if let Some(v) = get("CRABBY_TM_HISTORY") {
        return if v.trim().is_empty() {
            None
        } else {
            Some(std::path::PathBuf::from(v))
        };
    }
    crate::tree_prefs_path_from_env(get)
        .and_then(|p| p.parent().map(|d| d.join("task-history.conf")))
}

/// Load history. Missing file = empty (first run). Oversized,
/// non-UTF-8, non-regular or foreign-header files are errors:
/// the caller must not overwrite them with fresh history.
pub fn load_history(path: &std::path::Path) -> Result<UsageHistory, String> {
    // Race-safe bounded read (bounded::read_capped): a FIFO
    // or device swapped in at the history path cannot block
    // the load, and the fstat on the opened handle — not a
    // path check — decides regular-file/size.
    let bytes = match crate::bounded::read_capped(path, MAX_HISTORY_BYTES) {
        Ok(bytes) => bytes,
        Err(e) => {
            // Missing file = empty (first run); anything else
            // is refused so save_history never overwrites it.
            if !path.symlink_metadata().is_ok() {
                return Ok(UsageHistory::default());
            }
            return Err(format!(
                "not using {}: {e}; move it aside to record new history",
                path.display()
            ));
        }
    };
    let text =
        String::from_utf8(bytes).map_err(|_| format!("not using {}: not UTF-8", path.display()))?;
    UsageHistory::parse(&text).map_err(|e| format!("not using {}: {e}", path.display()))
}

/// Atomic save (same discipline as prefs). Refuses to replace
/// a file [`load_history`] would reject, so corrupt/foreign
/// history is never silently destroyed.
pub fn save_history(path: &std::path::Path, history: &UsageHistory) -> Result<(), String> {
    if path.exists() {
        load_history(path)?;
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
        }
    }
    crate::startup::write_atomic(path, &history.serialize())
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn export_history_csv(history: &UsageHistory) -> String {
    let total = history.total_cpu_secs();
    let mut out = String::from(
        "name,samples,cpu_secs,cpu_share_pct,peak_cpu_pct,peak_rss_kb,last_rss_kb,peak_instances,io_read_bytes,io_write_bytes,io_partial,first_seen_unix,last_seen_unix\n",
    );
    for a in history.top("", usize::MAX) {
        out.push_str(&format!(
            "{},{},{:.4},{:.2},{:.2},{},{},{},{},{},{},{},{}\n",
            csv_field(&a.name),
            a.samples,
            a.cpu_secs,
            a.cpu_share_pct(total),
            a.peak_cpu_pct,
            a.peak_rss_kb,
            a.last_rss_kb,
            a.peak_instances,
            a.io_read_bytes,
            a.io_write_bytes,
            a.io_partial,
            a.first_seen_unix,
            a.last_seen_unix,
        ));
    }
    out
}

/// Deterministic sample history for screenshot QA, labelled
/// as sample data by the caller (same pattern as the Startup
/// tab's sample entries).
pub fn sample_history() -> UsageHistory {
    let mut h = UsageHistory::default();
    let mk = |name: &str, cpu: f64, peak: f32, rss: u64, inst: u32, rd: u64, wr: u64| AppUsage {
        name: name.into(),
        samples: 1800,
        cpu_secs: cpu,
        peak_cpu_pct: peak,
        peak_rss_kb: rss,
        last_rss_kb: rss * 3 / 4,
        peak_instances: inst,
        io_read_bytes: rd,
        io_write_bytes: wr,
        io_partial: name == "systemd",
        first_seen_unix: 1_700_000_000,
        last_seen_unix: 1_700_001_800,
    };
    for a in [
        mk(
            "crabbyfiles",
            412.5,
            186.0,
            512_000,
            3,
            84_000_000,
            21_000_000,
        ),
        mk("rustc", 268.0, 392.0, 1_450_000, 8, 210_000_000, 96_000_000),
        mk("firefox", 154.2, 121.0, 890_000, 12, 45_000_000, 18_000_000),
        mk("crabby-tasks", 38.7, 44.0, 96_000, 1, 2_000_000, 900_000),
        mk("systemd", 12.1, 18.0, 24_000, 1, 0, 0),
    ] {
        h.apps.insert(a.name.clone(), a);
    }
    for i in 0..60 {
        h.points.push_back(SystemPoint {
            at_unix: 1_700_000_000 + i * 30,
            cpu_pct: 22.0 + ((i * 7) % 31) as f32,
            mem_pct: 41.0 + ((i * 3) % 9) as f32,
            load1: 1.2 + (i % 5) as f32 * 0.3,
            processes: 214,
        });
    }
    h.total_samples = 1800;
    h.gap_count = 1;
    h
}

pub fn app_usage_label(a: &AppUsage, total_cpu_secs: f64) -> String {
    format!(
        "{} CPU ({:.1}% of credited) · peak {:.0}% · peak {} · {} sample{}",
        human_cpu_time(a.cpu_secs),
        a.cpu_share_pct(total_cpu_secs),
        a.peak_cpu_pct,
        human_kb(a.peak_rss_kb),
        a.samples,
        if a.samples == 1 { "" } else { "s" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ProcInfo;

    fn row(pid: u32, name: &str, cpu: f32, rss: u64, io: Option<(u64, u64)>) -> ProcRow {
        ProcRow {
            proc: ProcInfo {
                pid,
                name: name.into(),
                rss_kb: rss,
                io_read_bytes: io.map(|i| i.0),
                io_write_bytes: io.map(|i| i.1),
                ..Default::default()
            },
            cpu_pct: cpu,
        }
    }

    #[test]
    fn ingest_credits_groups_and_counts_gaps() {
        let mut h = UsageHistory::default();
        assert!(!h.ingest(&[], 0.0, 0.0, 0.0, 100, 1.0));
        assert!(!h.ingest(&[row(1, "a", 50.0, 10, None)], 0.0, 0.0, 0.0, 100, 0.0));
        // Two same-named at 50%+150% for 2s = 4 CPU-seconds.
        let rows = vec![
            row(10, "build", 50.0, 100, Some((1000, 0))),
            row(11, "build", 150.0, 200, None),
        ];
        assert!(h.ingest(&rows, 40.0, 50.0, 1.0, 100, 2.0));
        let a = &h.apps["build"];
        assert_eq!(a.cpu_secs, 4.0);
        assert_eq!(a.peak_instances, 2);
        assert_eq!(a.peak_rss_kb, 300);
        assert!(a.io_partial, "unreadable counters mark partial");
        // I/O delta from the readable pid only.
        let rows = vec![row(10, "build", 100.0, 100, Some((3000, 500)))];
        assert!(h.ingest(&rows, 40.0, 50.0, 1.0, 101, 1.0));
        assert_eq!(h.apps["build"].io_read_bytes, 2000);
        assert_eq!(h.apps["build"].io_write_bytes, 500);
        // A 10-minute pause credits at most MAX_CREDIT_SECS.
        let before = h.apps["build"].cpu_secs;
        assert!(h.ingest(&rows, 40.0, 50.0, 1.0, 701, 600.0));
        assert_eq!(h.apps["build"].cpu_secs - before, MAX_CREDIT_SECS);
        assert_eq!(h.gap_count, 1);
        // Reused pid with reset counters contributes no I/O.
        let rows = vec![row(10, "build", 0.0, 100, Some((10, 10)))];
        assert!(h.ingest(&rows, 0.0, 50.0, 1.0, 702, 1.0));
        assert_eq!(h.apps["build"].io_read_bytes, 2000);
    }

    #[test]
    fn serialize_round_trip_and_foreign_refusal() {
        let mut h = sample_history();
        h.apps.insert(
            "weird\tname%".into(),
            AppUsage {
                name: "weird\tname%".into(),
                samples: 1,
                cpu_secs: 0.5,
                ..Default::default()
            },
        );
        let back = UsageHistory::parse(&h.serialize()).unwrap();
        assert_eq!(back.apps.len(), h.apps.len());
        assert!(back.apps.contains_key("weird\tname%"));
        assert_eq!(back.total_samples, h.total_samples);
        assert_eq!(back.points.len(), h.points.len());
        assert!(UsageHistory::parse("hello\n").is_err());
        let csv = export_history_csv(&h);
        assert!(csv.starts_with("name,samples,"));
        assert!(csv.contains("crabbyfiles"));
    }

    #[test]
    fn save_load_and_no_clobber_foreign() {
        let dir =
            std::env::temp_dir().join(format!("crabby-tm-history-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("task-history.conf");
        assert!(load_history(&path).unwrap().is_empty());
        save_history(&path, &sample_history()).unwrap();
        assert_eq!(load_history(&path).unwrap().apps.len(), 5);
        std::fs::write(&path, "foreign").unwrap();
        assert!(save_history(&path, &UsageHistory::default()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "foreign");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[cfg(unix)]
    #[test]
    fn leap4_load_history_refuses_fifo_without_blocking() {
        let dir = std::env::temp_dir().join(format!("crabby-tm-hist-fifo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("task-history.conf");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        // Would hang on a blocking open; must refuse, and the
        // save path must refuse to overwrite it too.
        assert!(load_history(&fifo).is_err());
        assert!(save_history(&fifo, &UsageHistory::default()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
