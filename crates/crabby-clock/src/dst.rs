//! Daylight-saving rules for the world-clock cities.
//!
//! This is a small rule engine, not a timezone database: each
//! city carries the rule family its jurisdiction uses today
//! (US, EU/UK, Australia, New Zealand, or none) and the offset
//! in force at any instant is computed from the current rules.
//! Historical rule changes and one-off government decisions are
//! NOT modelled, so times far in the past/future may differ
//! from a full tz database. The UI labels this honestly.
//!
//! Rules encoded (as of 2026):
//! - US: DST from the second Sunday of March 02:00 local
//!   standard time to the first Sunday of November 02:00 local
//!   daylight time.
//! - EU/UK: last Sunday of March 01:00 UTC to last Sunday of
//!   October 01:00 UTC.
//! - Australia (Sydney): first Sunday of October 02:00 standard
//!   to first Sunday of April 03:00 daylight.
//! - New Zealand: last Sunday of September 02:00 standard to
//!   first Sunday of April 03:00 daylight.
//! - Brazil abolished DST in 2019; Hawaii, UAE, India,
//!   Singapore, Japan and Egypt entries here use no DST rule
//!   (Egypt reintroduced DST in 2023 with Friday-based dates
//!   this small engine does not encode, so Cairo may be an
//!   hour off during its DST season; labelled in the UI).

use crate::model::WorldCity;
use crate::time::{civil_from_unix, days_from_civil, days_in_month, weekday_from_days};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DstRule {
    None,
    Us,
    Eu,
    Australia,
    NewZealand,
}

/// The rule family for a world-clock city, by name.
pub fn rule_for_city(city: &WorldCity) -> DstRule {
    match city.name {
        "Anchorage" | "Los Angeles" | "Denver" | "Chicago" | "New York" => DstRule::Us,
        "London" | "Berlin" => DstRule::Eu,
        "Sydney" => DstRule::Australia,
        "Auckland" => DstRule::NewZealand,
        _ => DstRule::None,
    }
}

/// Day-of-month of the n-th `weekday` (0=Sunday) of a month.
fn nth_weekday(year: i64, month: u32, weekday: u32, n: u32) -> u32 {
    let first = days_from_civil(year, month, 1);
    let offset = (weekday as i64 - weekday_from_days(first) as i64).rem_euclid(7) as u32;
    1 + offset + (n - 1) * 7
}

/// Day-of-month of the last `weekday` of a month.
fn last_weekday(year: i64, month: u32, weekday: u32) -> u32 {
    let last_day = days_in_month(year, month);
    let last = days_from_civil(year, month, last_day);
    let back = (weekday_from_days(last) as i64 - weekday as i64).rem_euclid(7) as u32;
    last_day - back
}

/// Unix time of a local wall-clock moment at a fixed offset.
fn local_unix(year: i64, month: u32, day: u32, hour: i64, offset_min: i32) -> i64 {
    days_from_civil(year, month, day) * 86_400 + hour * 3600 - offset_min as i64 * 60
}

/// (DST start, DST end) instants for the DST season that begins
/// in `year`, for a city whose standard offset is `std_min`.
/// Southern-hemisphere seasons end in `year + 1`.
fn season(rule: DstRule, std_min: i32, year: i64) -> Option<(i64, i64)> {
    let dst_min = std_min + 60;
    match rule {
        DstRule::None => None,
        DstRule::Us => Some((
            local_unix(year, 3, nth_weekday(year, 3, 0, 2), 2, std_min),
            local_unix(year, 11, nth_weekday(year, 11, 0, 1), 2, dst_min),
        )),
        DstRule::Eu => Some((
            local_unix(year, 3, last_weekday(year, 3, 0), 1, 0),
            local_unix(year, 10, last_weekday(year, 10, 0), 1, 0),
        )),
        DstRule::Australia => Some((
            local_unix(year, 10, nth_weekday(year, 10, 0, 1), 2, std_min),
            local_unix(year + 1, 4, nth_weekday(year + 1, 4, 0, 1), 3, dst_min),
        )),
        DstRule::NewZealand => Some((
            local_unix(year, 9, last_weekday(year, 9, 0), 2, std_min),
            local_unix(year + 1, 4, nth_weekday(year + 1, 4, 0, 1), 3, dst_min),
        )),
    }
}

/// Whether DST is in force at `unix` under `rule`.
pub fn is_dst(rule: DstRule, std_min: i32, unix: i64) -> bool {
    if rule == DstRule::None {
        return false;
    }
    // Check seasons starting this year and last year (the latter
    // covers southern-hemisphere seasons spanning New Year).
    let year = civil_from_unix(unix, 0).year;
    for y in [year - 1, year] {
        if let Some((start, end)) = season(rule, std_min, y) {
            if unix >= start && unix < end {
                return true;
            }
        }
    }
    false
}

/// Effective offset (minutes east of UTC) and DST flag for a
/// city at an instant.
pub fn effective_offset(city: &WorldCity, unix: i64) -> (i32, bool) {
    let dst = is_dst(rule_for_city(city), city.offset_min, unix);
    (city.offset_min + if dst { 60 } else { 0 }, dst)
}

/// Next DST transition after `unix`: (instant, dst_after).
pub fn next_transition(city: &WorldCity, unix: i64) -> Option<(i64, bool)> {
    let rule = rule_for_city(city);
    if rule == DstRule::None {
        return None;
    }
    let year = civil_from_unix(unix, 0).year;
    let mut best: Option<(i64, bool)> = None;
    for y in year - 1..=year + 1 {
        if let Some((start, end)) = season(rule, city.offset_min, y) {
            for (instant, after) in [(start, true), (end, false)] {
                if instant > unix && best.map(|(b, _)| instant < b).unwrap_or(true) {
                    best = Some((instant, after));
                }
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WORLD_CITIES;
    use crate::time::Civil;

    fn city(name: &str) -> &'static WorldCity {
        WORLD_CITIES.iter().find(|c| c.name == name).unwrap()
    }
    fn utc(y: i64, m: u32, d: u32, h: u32) -> i64 {
        crate::time::unix_from_civil(
            &Civil {
                year: y,
                month: m,
                day: d,
                hour: h,
                minute: 0,
                second: 0,
                weekday: 0,
            },
            0,
        )
    }

    #[test]
    fn us_dst_2026() {
        let ny = city("New York");
        // Winter: EST (-5). Summer: EDT (-4).
        assert_eq!(effective_offset(ny, utc(2026, 1, 15, 12)), (-300, false));
        assert_eq!(effective_offset(ny, utc(2026, 7, 15, 12)), (-240, true));
        // 2026 spring forward: Sun 8 Mar 02:00 EST = 07:00 UTC.
        assert_eq!(effective_offset(ny, utc(2026, 3, 8, 6)).1, false);
        assert_eq!(effective_offset(ny, utc(2026, 3, 8, 7)).1, true);
        // Fall back: Sun 1 Nov 02:00 EDT = 06:00 UTC.
        assert_eq!(effective_offset(ny, utc(2026, 11, 1, 5)).1, true);
        assert_eq!(effective_offset(ny, utc(2026, 11, 1, 6)).1, false);
        // Honolulu never observes DST.
        assert_eq!(
            effective_offset(city("Honolulu"), utc(2026, 7, 15, 12)),
            (-600, false)
        );
    }

    #[test]
    fn eu_and_southern_hemisphere() {
        let london = city("London");
        assert_eq!(effective_offset(london, utc(2026, 1, 15, 12)), (0, false));
        assert_eq!(effective_offset(london, utc(2026, 7, 15, 12)), (60, true));
        // BST starts last Sun of Mar (29th) 01:00 UTC.
        assert_eq!(effective_offset(london, utc(2026, 3, 29, 0)).1, false);
        assert_eq!(effective_offset(london, utc(2026, 3, 29, 1)).1, true);
        assert_eq!(
            effective_offset(city("Berlin"), utc(2026, 7, 15, 12)),
            (120, true)
        );
        // Sydney: DST in January (+11), standard in July (+10).
        assert_eq!(
            effective_offset(city("Sydney"), utc(2026, 1, 15, 12)),
            (660, true)
        );
        assert_eq!(
            effective_offset(city("Sydney"), utc(2026, 7, 15, 12)),
            (600, false)
        );
        // Auckland: +13 in January, +12 in July.
        assert_eq!(
            effective_offset(city("Auckland"), utc(2026, 1, 15, 12)),
            (780, true)
        );
        assert_eq!(
            effective_offset(city("Auckland"), utc(2026, 7, 15, 12)),
            (720, false)
        );
        // No-DST cities stay fixed.
        assert_eq!(
            effective_offset(city("Mumbai"), utc(2026, 7, 15, 12)),
            (330, false)
        );
        assert_eq!(
            effective_offset(city("Sao Paulo"), utc(2026, 1, 15, 12)),
            (-180, false)
        );
    }

    #[test]
    fn next_transition_is_the_coming_change() {
        let ny = city("New York");
        let (when, after) = next_transition(ny, utc(2026, 1, 15, 12)).unwrap();
        assert!(after);
        assert_eq!(when, utc(2026, 3, 8, 7));
        let (when, after) = next_transition(ny, utc(2026, 7, 15, 12)).unwrap();
        assert!(!after);
        assert_eq!(when, utc(2026, 11, 1, 6));
        assert_eq!(next_transition(city("Tokyo"), utc(2026, 7, 15, 12)), None);
    }
}
