//! Civil date/time conversion without a date crate: Howard
//! Hinnant's days-from-civil algorithms, fixed UTC offsets, and
//! formatting. This module works in fixed offsets (minutes east
//! of UTC); the `dst` module computes the effective offset for
//! world-clock cities from current DST rule families.
//!
//! Local offset discovery follows the Crabby Shell precedent:
//! `CRABBY_TZ_OFFSET_SECS` env, else `date +%z` on Unix, else
//! UTC. The source is reported so the UI can label it honestly.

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
pub const WEEKDAYS_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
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
    let local = unix_secs.saturating_add(offset_min as i64 * 60);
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

/// Inverse of [`civil_from_unix`].
pub fn unix_from_civil(c: &Civil, offset_min: i32) -> i64 {
    days_from_civil(c.year, c.month, c.day)
        .saturating_mul(86_400)
        .saturating_add(c.hour as i64 * 3600)
        .saturating_add(c.minute as i64 * 60)
        .saturating_add(c.second as i64)
        .saturating_sub(offset_min as i64 * 60)
}

pub fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 0,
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
        WEEKDAYS.get(c.weekday as usize).copied().unwrap_or("?"),
        c.day,
        c.month
            .checked_sub(1)
            .and_then(|m| MONTHS.get(m as usize))
            .copied()
            .unwrap_or("?"),
        c.year
    )
}

/// `Tue 15 Dec 2026`.
pub fn format_date_short(c: &Civil) -> String {
    let month = c
        .month
        .checked_sub(1)
        .and_then(|m| MONTHS.get(m as usize))
        .copied()
        .unwrap_or("?");
    format!(
        "{} {} {} {}",
        WEEKDAYS_SHORT
            .get(c.weekday as usize)
            .copied()
            .unwrap_or("?"),
        c.day,
        &month[..month.len().min(3)],
        c.year
    )
}

/// `UTC-05:00`, `UTC+05:30`, `UTC` for zero.
pub fn format_offset(offset_min: i32) -> String {
    if offset_min == 0 {
        return "UTC".into();
    }
    let sign = if offset_min < 0 { '-' } else { '+' };
    let a = (offset_min as i64).abs();
    format!("UTC{sign}{:02}:{:02}", a / 60, a % 60)
}

/// Parse `+HHMM` / `-HHMM` (the `date +%z` shape) to offset minutes.
pub fn parse_offset_hhmm(s: &str) -> Option<i32> {
    let s = s.trim();
    let (sign, rest) = match s.strip_prefix('-') {
        Some(r) => (-1, r),
        None => (1, s.strip_prefix('+')?),
    };
    if rest.len() != 4 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hh: i32 = rest[..2].parse().ok()?;
    let mm: i32 = rest[2..].parse().ok()?;
    if hh > 14 || mm > 59 {
        return None;
    }
    let total = sign * (hh * 60 + mm);
    // Real civil offsets run UTC-12:00..UTC+14:00.
    (-720..=840).contains(&total).then_some(total)
}

/// Parse `HH:MM` (24-hour) for alarm entry.
pub fn parse_hhmm(s: &str) -> Option<(u32, u32)> {
    let (h, m) = s.trim().split_once(':')?;
    if h.is_empty()
        || h.len() > 2
        || m.len() != 2
        || !h.bytes().all(|b| b.is_ascii_digit())
        || !m.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let h: u32 = h.parse().ok()?;
    let m: u32 = m.parse().ok()?;
    (h < 24 && m < 60).then_some((h, m))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OffsetSource {
    /// `--offset-min` argument or explicit user choice.
    Explicit,
    /// `CRABBY_TZ_OFFSET_SECS` environment variable.
    Env,
    /// `date +%z` subprocess (Unix).
    SystemDate,
    /// Nothing found; UTC assumed and labelled.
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

/// Discover the local fixed offset. See module docs for the
/// chain; the returned source lets the UI label it honestly.
pub fn discover_offset_min() -> (i32, OffsetSource) {
    if let Ok(v) = std::env::var("CRABBY_TZ_OFFSET_SECS") {
        if let Ok(secs) = v.trim().parse::<i64>() {
            // Ignore implausible/sub-minute env values rather
            // than wrapping them into a bogus offset.
            if secs % 60 == 0 && (-720 * 60..=840 * 60).contains(&secs) {
                return ((secs / 60) as i32, OffsetSource::Env);
            }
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

/// Duration as `MM:SS.cc`, `H:MM:SS` or `H:MM:SS.cc`.
pub fn format_duration_ms(ms: i64, centis: bool) -> String {
    let ms = ms.max(0);
    let total_secs = ms / 1000;
    let (h, m, s) = (total_secs / 3600, (total_secs % 3600) / 60, total_secs % 60);
    let base = if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    };
    if centis {
        format!("{base}.{:02}", (ms % 1000) / 10)
    } else {
        base
    }
}

/// Human remaining time: `2 h 5 min`, `45 min`, `30 s`, `now`.
pub fn format_remaining(secs: i64) -> String {
    if secs <= 0 {
        return "now".into();
    }
    let (d, h, m, s) = (
        secs / 86_400,
        (secs % 86_400) / 3600,
        (secs % 3600) / 60,
        secs % 60,
    );
    if d > 0 {
        format!("{d} d {h} h")
    } else if h > 0 {
        format!("{h} h {m} min")
    } else if m > 0 {
        if s > 0 && m < 10 {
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
    fn civil_roundtrip_and_known_dates() {
        // Epoch: Thursday 1 Jan 1970 00:00 UTC.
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
        assert_eq!(unix_from_civil(&c, -300), 1_797_372_330);
        // Leap day.
        let c = civil_from_unix(days_from_civil(2024, 2, 29) * 86_400, 0);
        assert_eq!((c.year, c.month, c.day), (2024, 2, 29));
        assert!(is_leap_year(2024) && !is_leap_year(2026) && is_leap_year(2000));
        assert_eq!(days_in_month(2026, 2), 28);
        // Negative offset crossing midnight backwards.
        let c = civil_from_unix(3600, -300);
        assert_eq!((c.year, c.month, c.day, c.hour), (1969, 12, 31, 20));
        // Half-hour offset.
        let c = civil_from_unix(0, 330);
        assert_eq!((c.hour, c.minute), (5, 30));
    }

    #[test]
    fn formatting() {
        let c = civil_from_unix(1_797_372_330, -300);
        assert_eq!(format_time(&c, false, false), "17:05");
        assert_eq!(format_time(&c, false, true), "17:05:30");
        assert_eq!(format_time(&c, true, false), "5:05 PM");
        assert_eq!(format_date_long(&c), "Tuesday, 15 December 2026");
        assert_eq!(format_date_short(&c), "Tue 15 Dec 2026");
        assert_eq!(format_offset(-300), "UTC-05:00");
        assert_eq!(format_offset(330), "UTC+05:30");
        assert_eq!(format_offset(0), "UTC");
        assert_eq!(parse_offset_hhmm("-0500"), Some(-300));
        assert_eq!(parse_offset_hhmm("+0530"), Some(330));
        assert_eq!(parse_offset_hhmm("garbage"), None);
        assert_eq!(parse_hhmm("07:30"), Some((7, 30)));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(format_duration_ms(83_450, true), "01:23.45");
        assert_eq!(format_duration_ms(3_723_000, false), "1:02:03");
        assert_eq!(format_remaining(7_500), "2 h 5 min");
        assert_eq!(format_remaining(45), "45 s");
        assert_eq!(format_remaining(0), "now");
    }

    #[test]
    fn extreme_and_malformed_inputs_do_not_panic_or_wrap() {
        assert_eq!(parse_offset_hhmm("+1400"), Some(840));
        assert_eq!(parse_offset_hhmm("+1401"), None);
        assert_eq!(parse_offset_hhmm("-1200"), Some(-720));
        assert_eq!(parse_offset_hhmm("-1201"), None);
        assert_eq!(parse_offset_hhmm("0530"), None);
        assert_eq!(parse_hhmm("7:05"), Some((7, 5)));
        assert_eq!(parse_hhmm("+7:05"), None);
        assert_eq!(parse_hhmm("07:5"), None);
        assert_eq!(parse_hhmm("07:60"), None);
        assert!(format_offset(i32::MIN).starts_with("UTC-"));
        let bad = Civil {
            year: 2026,
            month: 0,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
            weekday: 99,
        };
        assert!(format_date_long(&bad).contains('?'));
        assert!(format_date_short(&bad).contains('?'));
        let _ = civil_from_unix(i64::MAX, 840);
        let _ = unix_from_civil(&bad, i32::MIN);
    }
}
