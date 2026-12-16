//! Civil date/time conversion without a date crate (suite pattern
//! from crabby-clock): Howard Hinnant's days-from-civil
//! algorithms, fixed UTC offsets, and formatting. There is no
//! timezone database here: offsets are fixed minutes east of UTC,
//! so daylight-saving transitions are NOT applied.
//!
//! Local offset discovery follows the Crabby Shell precedent:
//! `CRABBY_TZ_OFFSET_SECS` env, else `date +%z` on Unix, else UTC.
//! The source is reported so the UI can label it honestly.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Civil {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0 = Sunday .. 6 = Saturday.
    pub weekday: u32,
}

pub const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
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

/// Days since 1970-01-01 for a civil date (Hinnant).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Civil date for days since 1970-01-01 (Hinnant inverse).
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn weekday_from_days(days: i64) -> u32 {
    // 1970-01-01 was a Thursday (4).
    (days + 4).rem_euclid(7) as u32
}

/// Civil time at a fixed offset (minutes east of UTC).
pub fn civil_from_unix(unix_secs: i64, offset_min: i32) -> Civil {
    let local = unix_secs + offset_min as i64 * 60;
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    Civil {
        year,
        month,
        day,
        hour: (secs / 3600) as u32,
        minute: ((secs % 3600) / 60) as u32,
        second: (secs % 60) as u32,
        weekday: weekday_from_days(days),
    }
}

/// `17:05`, `17:05:30`, `5:05 PM` or `5:05:30 PM`.
pub fn format_time(c: &Civil, hour12: bool, seconds: bool) -> String {
    if hour12 {
        let (h, suffix) = match c.hour {
            0 => (12, "AM"),
            1..=11 => (c.hour, "AM"),
            12 => (12, "PM"),
            _ => (c.hour - 12, "PM"),
        };
        if seconds {
            format!("{h}:{:02}:{:02} {suffix}", c.minute, c.second)
        } else {
            format!("{h}:{:02} {suffix}", c.minute)
        }
    } else if seconds {
        format!("{:02}:{:02}:{:02}", c.hour, c.minute, c.second)
    } else {
        format!("{:02}:{:02}", c.hour, c.minute)
    }
}

/// `Tuesday, 15 December 2026`.
pub fn format_date_long(c: &Civil) -> String {
    format!(
        "{}, {} {} {}",
        WEEKDAYS[c.weekday as usize],
        c.day,
        MONTHS[(c.month - 1) as usize],
        c.year
    )
}

/// Parse `+HHMM` / `-HHMM` (the `date +%z` shape) to offset minutes.
pub fn parse_offset_hhmm(s: &str) -> Option<i32> {
    let s = s.trim();
    let (sign, rest) = match s.strip_prefix('-') {
        Some(r) => (-1, r),
        None => (1, s.strip_prefix('+').unwrap_or(s)),
    };
    if rest.len() != 4 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hh: i32 = rest[..2].parse().ok()?;
    let mm: i32 = rest[2..].parse().ok()?;
    if hh > 14 || mm > 59 {
        return None;
    }
    Some(sign * (hh * 60 + mm))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OffsetSource {
    Explicit,
    Env,
    SystemDate,
    UtcFallback,
}

impl OffsetSource {
    pub fn label(self) -> &'static str {
        match self {
            OffsetSource::Explicit => "set explicitly",
            OffsetSource::Env => "from CRABBY_TZ_OFFSET_SECS",
            OffsetSource::SystemDate => "from system date",
            OffsetSource::UtcFallback => "UTC fallback (no local offset found)",
        }
    }
}

/// Discover the local fixed offset; the returned source lets the
/// UI label it honestly.
pub fn discover_offset_min() -> (i32, OffsetSource) {
    if let Ok(v) = std::env::var("CRABBY_TZ_OFFSET_SECS") {
        if let Ok(secs) = v.trim().parse::<i64>() {
            return ((secs / 60) as i32, OffsetSource::Env);
        }
    }
    #[cfg(unix)]
    {
        if let Ok(out) = std::process::Command::new("date").arg("+%z").output() {
            if let Ok(s) = String::from_utf8(out.stdout) {
                if let Some(min) = parse_offset_hhmm(&s) {
                    return (min, OffsetSource::SystemDate);
                }
            }
        }
    }
    (0, OffsetSource::UtcFallback)
}

/// Human remaining time for lockout countdowns: `2 min 5 s`, `45 s`.
pub fn format_countdown(secs: i64) -> String {
    if secs <= 0 {
        return "0 s".into();
    }
    let (m, s) = (secs / 60, secs % 60);
    if m > 0 {
        if s > 0 {
            format!("{m} min {s} s")
        } else {
            format!("{m} min")
        }
    } else {
        format!("{s} s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_known_dates_and_formatting() {
        let c = civil_from_unix(0, 0);
        assert_eq!(
            (c.year, c.month, c.day, c.hour, c.weekday),
            (1970, 1, 1, 0, 4)
        );
        // 2026-12-15 22:05:30 UTC = 17:05:30 at UTC-5, a Tuesday.
        let c = civil_from_unix(1_797_372_330, -300);
        assert_eq!(
            (c.year, c.month, c.day, c.hour, c.minute, c.second, c.weekday),
            (2026, 12, 15, 17, 5, 30, 2)
        );
        assert_eq!(format_time(&c, true, false), "5:05 PM");
        assert_eq!(format_time(&c, false, true), "17:05:30");
        assert_eq!(format_date_long(&c), "Tuesday, 15 December 2026");
        assert_eq!(parse_offset_hhmm("-0500"), Some(-300));
        assert_eq!(parse_offset_hhmm("garbage"), None);
        assert_eq!(format_countdown(45), "45 s");
        assert_eq!(format_countdown(125), "2 min 5 s");
        assert_eq!(format_countdown(0), "0 s");
    }
}
