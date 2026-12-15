//! Crabby Shell logic: .desktop app discovery, /proc process and
//! system info, clock formatting. Pure std, unit-tested; the binary
//! (`main.rs`) renders it with the Crabby UI engine.

use std::path::{Path, PathBuf};

pub mod settings;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopApp {
    pub name: String,
    pub exec: String,
    pub icon: String,
    pub comment: String,
    pub categories: String,
    pub terminal: bool,
}

/// Parse one `.desktop` file's `[Desktop Entry]` group. Returns None
/// for non-Application / NoDisplay / Hidden / missing Name+Exec.
pub fn parse_desktop(text: &str) -> Option<DesktopApp> {
    let mut in_entry = false;
    let (mut name, mut exec, mut icon, mut comment, mut cats) = (
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
    );
    let (mut typ, mut nodisplay, mut hidden, mut terminal) = (String::new(), false, false, false);
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "Name" if name.is_empty() => name = v.into(),
            "Exec" => exec = v.into(),
            "Icon" => icon = v.into(),
            "Comment" if comment.is_empty() => comment = v.into(),
            "Categories" => cats = v.into(),
            "Type" => typ = v.into(),
            "NoDisplay" => nodisplay = v == "true",
            "Hidden" => hidden = v == "true",
            "Terminal" => terminal = v == "true",
            _ => {}
        }
    }
    if name.is_empty() || exec.is_empty() || nodisplay || hidden {
        return None;
    }
    if !typ.is_empty() && typ != "Application" {
        return None;
    }
    Some(DesktopApp {
        name,
        exec,
        icon,
        comment,
        categories: cats,
        terminal,
    })
}

/// Strip freedesktop field codes (%f %F %u %U %i %c %k ...) from Exec
/// and split into argv (simple quote handling).
pub fn exec_argv(exec: &str) -> Vec<String> {
    let mut argv = Vec::new();
    let mut cur = String::new();
    let mut chars = exec.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '%' if !quoted => {
                // Drop field code; %% is a literal %.
                match chars.next() {
                    Some('%') => cur.push('%'),
                    _ => {}
                }
            }
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    argv.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        argv.push(cur);
    }
    argv
}

pub fn app_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    let xdg =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for d in xdg.split(':').filter(|s| !s.is_empty()) {
        dirs.push(Path::new(d).join("applications"));
    }
    dirs
}

/// Discover installed apps, de-duplicated by name, sorted.
pub fn discover_apps() -> Vec<DesktopApp> {
    let mut apps: Vec<DesktopApp> = Vec::new();
    for dir in app_dirs() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "desktop") {
                if let Ok(text) = std::fs::read_to_string(&p) {
                    if let Some(app) = parse_desktop(&text) {
                        if !apps.iter().any(|a| a.name == app.name) {
                            apps.push(app);
                        }
                    }
                }
            }
        }
    }
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

pub fn filter_apps<'a>(apps: &'a [DesktopApp], query: &str) -> Vec<&'a DesktopApp> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return apps.iter().collect();
    }
    apps.iter()
        .filter(|a| {
            a.name.to_lowercase().contains(&q)
                || a.comment.to_lowercase().contains(&q)
                || a.categories.to_lowercase().contains(&q)
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProcInfo {
    pub pid: u32,
    pub name: String,
    pub state: char,
    /// utime+stime in clock ticks (for CPU% deltas).
    pub ticks: u64,
    pub rss_kb: u64,
}

/// Parse /proc/<pid>/stat + status VmRSS. comm may contain spaces/parens.
pub fn parse_stat(stat: &str, status: &str) -> Option<ProcInfo> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let pid: u32 = stat[..open].trim().parse().ok()?;
    let name = stat[open + 1..close].to_string();
    let rest: Vec<&str> = stat[close + 1..].split_whitespace().collect();
    // rest[0]=state(field3); utime field14 -> rest[11], stime -> rest[12]
    let state = rest.first()?.chars().next()?;
    let utime: u64 = rest.get(11)?.parse().ok()?;
    let stime: u64 = rest.get(12)?.parse().ok()?;
    let rss_kb = status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|v| v.split_whitespace().next())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    Some(ProcInfo {
        pid,
        name,
        state,
        ticks: utime + stime,
        rss_kb,
    })
}

pub fn list_processes() -> Vec<ProcInfo> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/proc") else {
        return out;
    };
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let base = format!("/proc/{pid}");
        if let Ok(stat) = std::fs::read_to_string(format!("{base}/stat")) {
            let status = std::fs::read_to_string(format!("{base}/status")).unwrap_or_default();
            if let Some(p) = parse_stat(&stat, &status) {
                out.push(p);
            }
        }
    }
    out.sort_by(|a, b| b.rss_kb.cmp(&a.rss_kb));
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SysInfo {
    pub mem_total_kb: u64,
    pub mem_avail_kb: u64,
    pub cpu_count: usize,
    pub load1: f32,
}

pub fn parse_meminfo(text: &str) -> (u64, u64) {
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(k))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    };
    (get("MemTotal:"), get("MemAvailable:"))
}

pub fn sys_info() -> SysInfo {
    let (t, a) = std::fs::read_to_string("/proc/meminfo")
        .map(|s| parse_meminfo(&s))
        .unwrap_or((0, 0));
    let load1 = std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| {
            s.split_whitespace()
                .next()
                .map(|v| v.parse().unwrap_or(0.0))
        })
        .unwrap_or(0.0);
    SysInfo {
        mem_total_kb: t,
        mem_avail_kb: a,
        cpu_count: std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1),
        load1,
    }
}

/// Network interfaces with IPv4 addresses, from /proc/net/fib_trie is
/// complex; use `ip`/`hostname` free approach: /sys/class/net + operstate.
pub fn net_interfaces() -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/class/net") {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name == "lo" {
                continue;
            }
            let state = std::fs::read_to_string(e.path().join("operstate"))
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|_| "unknown".into());
            out.push((name, state));
        }
    }
    out.sort();
    out
}

pub fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "crabby".into())
}

/// HH:MM from unix seconds + tz offset seconds (localtime via /etc/localtime
/// is out of scope; caller passes offset from `date +%z` equivalent env).
pub fn format_clock(unix_secs: i64, offset_secs: i64) -> String {
    let t = (unix_secs + offset_secs).rem_euclid(86_400);
    format!("{:02}:{:02}", t / 3600, (t % 3600) / 60)
}

pub fn format_date(unix_secs: i64, offset_secs: i64) -> String {
    // Civil-from-days (Howard Hinnant algorithm).
    let days = (unix_secs + offset_secs).div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    const MON: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!("{} {} {}", d, MON[(m - 1) as usize], y)
}

pub fn human_kb(kb: u64) -> String {
    if kb >= 1_048_576 {
        format!("{:.1} GiB", kb as f64 / 1_048_576.0)
    } else if kb >= 1024 {
        format!("{:.0} MiB", kb as f64 / 1024.0)
    } else {
        format!("{kb} KiB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_parse_and_filter() {
        let a = parse_desktop("[Desktop Entry]\nType=Application\nName=Files\nExec=crabbyfiles %U\nIcon=crabbyfiles\nComment=Browse files\nCategories=Utility;FileManager;\n").unwrap();
        assert_eq!(a.name, "Files");
        assert!(parse_desktop("[Desktop Entry]\nName=X\nExec=x\nNoDisplay=true\n").is_none());
        assert!(parse_desktop("[Desktop Entry]\nName=X\nExec=x\nType=Link\n").is_none());
        let apps = vec![a];
        assert_eq!(filter_apps(&apps, "file").len(), 1);
        assert_eq!(filter_apps(&apps, "zzz").len(), 0);
    }

    #[test]
    fn exec_codes_stripped() {
        assert_eq!(exec_argv("firefox %u"), vec!["firefox"]);
        assert_eq!(exec_argv("\"my app\" --flag %F"), vec!["my app", "--flag"]);
        assert_eq!(exec_argv("echo 100%%"), vec!["echo", "100%"]);
    }

    #[test]
    fn stat_parse_with_spaces_in_comm() {
        // fields: pid (comm) state ppid pgrp session tty tpgid flags
        // minflt cminflt majflt cmajflt utime stime ...
        let stat = "123 (my proc) S 1 123 123 0 -1 4194304 100 0 0 0 50 25 0 0 20 0 1 0 1000";
        let p = parse_stat(stat, "VmRSS:\t  20480 kB\n").unwrap();
        assert_eq!(
            (p.pid, p.name.as_str(), p.ticks, p.rss_kb),
            (123, "my proc", 75, 20480)
        );
    }

    #[test]
    fn meminfo_and_clock() {
        assert_eq!(
            parse_meminfo("MemTotal: 8000 kB\nMemAvailable: 3000 kB\n"),
            (8000, 3000)
        );
        assert_eq!(format_clock(0, 0), "00:00");
        assert_eq!(format_clock(3661, 3600), "02:01");
        assert_eq!(format_date(0, 0), "1 Jan 1970");
        assert_eq!(human_kb(2_097_152), "2.0 GiB");
    }
}
