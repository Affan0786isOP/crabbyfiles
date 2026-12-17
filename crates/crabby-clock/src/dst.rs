//! Daylight-saving rules for the world-clock cities.
//!
//! This is a small rule engine, not a timezone database: each
//! city carries the rule family its jurisdiction uses today
//! (US, EU/UK, Australia, New Zealand, Egypt, or none) and
//! the offset in force at any instant is computed from the
//! current rules.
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
//! - Egypt (reintroduced 2023): last Friday of April 00:00
//!   standard to last Thursday of October 24:00 daylight.
//! - Brazil abolished DST in 2019 and Mexico in 2022; Hawaii,
//!   UAE, India, Singapore, Japan, Korea and South Africa
//!   entries here use no DST rule.

use crate::model::WorldCity;
use crate::time::{civil_from_unix, days_from_civil, days_in_month, weekday_from_days};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DstRule {
    None,
    Us,
    Eu,
    Australia,
    NewZealand,
    Egypt,
}

/// The rule family for a world-clock city, by name.
pub fn rule_for_city(city: &WorldCity) -> DstRule {
    match city.name {
        "Anchorage" | "Los Angeles" | "Denver" | "Chicago" | "New York" | "Toronto" => DstRule::Us,
        "London" | "Berlin" | "Paris" => DstRule::Eu,
        "Cairo" => DstRule::Egypt,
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
        DstRule::Egypt => Some((
            // Last Friday of April at 00:00 standard time.
            local_unix(year, 4, last_weekday(year, 4, 5), 0, std_min),
            // Last Thursday of October at 24:00 daylight time
            // (= Friday 00:00 daylight).
            local_unix(year, 10, last_weekday(year, 10, 4) + 1, 0, dst_min),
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

/// How a local wall-clock time maps to real instants in a city.
/// Spring-forward gaps and fall-back repeats are real; callers
/// (alarm editors, meeting planners) must not silently pick one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalResolution {
    /// Exactly one instant has this wall time.
    Unique(i64),
    /// Fall-back: the wall time occurs twice (earlier, later),
    /// one hour apart, daylight first.
    Ambiguous(i64, i64),
    /// Spring-forward: the wall time never occurs. The value
    /// is the transition instant (first valid moment after).
    Nonexistent(i64),
}

/// Resolve a local date/time in `city` to Unix instant(s).
/// `hour` 0..=23, `minute`/`second` 0..=59; invalid fields
/// return None.
pub fn resolve_local(
    city: &WorldCity,
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> Option<LocalResolution> {
    if hour > 23 || minute > 59 || second > 59 || !(1..=12).contains(&month) {
        return None;
    }
    if day < 1 || day > days_in_month(year, month) {
        return None;
    }
    let wall = days_from_civil(year, month, day) * 86_400
        + hour as i64 * 3600
        + minute as i64 * 60
        + second as i64;
    // Candidate instants under standard and daylight offsets;
    // keep those whose effective offset matches the assumption.
    let mut valid = Vec::new();
    for offset in [city.offset_min, city.offset_min + 60] {
        let instant = wall - offset as i64 * 60;
        if effective_offset(city, instant).0 == offset && !valid.contains(&instant) {
            valid.push(instant);
        }
    }
    valid.sort_unstable();
    match valid.len() {
        1 => Some(LocalResolution::Unique(valid[0])),
        2 => Some(LocalResolution::Ambiguous(valid[0], valid[1])),
        _ => {
            // In the gap: the next transition is the first
            // valid instant at/after the requested wall time.
            let probe = wall - city.offset_min as i64 * 60 - 7200;
            let transition = next_transition(city, probe)
                .map(|(t, _)| t)
                .unwrap_or(wall - city.offset_min as i64 * 60);
            Some(LocalResolution::Nonexistent(transition))
        }
    }
}

/// Minutes until the next DST transition, for "clocks go back
/// in 12 days" labels. None for no-DST cities.
pub fn minutes_until_transition(city: &WorldCity, unix: i64) -> Option<i64> {
    next_transition(city, unix).map(|(t, _)| (t - unix) / 60)
}

/// Overlap window (Unix start, end) on the UTC day containing
/// `day_unix` where every city in `cities` is inside local
/// business hours [start_hour, end_hour). Computed at 15-minute
/// resolution against DST-effective offsets, so a transition
/// day is handled by the offsets actually in force. Returns
/// the longest contiguous overlap, or None if there is none.
/// Honest limit: business hours are the caller's convention,
/// weekends/holidays are not modelled.
pub fn business_overlap(
    cities: &[&WorldCity],
    day_unix: i64,
    start_hour: u32,
    end_hour: u32,
) -> Option<(i64, i64)> {
    if cities.is_empty() || start_hour >= end_hour || end_hour > 24 {
        return None;
    }
    let day_start = day_unix.div_euclid(86_400) * 86_400;
    let step = 900i64; // 15 minutes
    let mut best: Option<(i64, i64)> = None;
    let mut run_start: Option<i64> = None;
    for i in 0..=(86_400 / step) {
        let t = day_start + i * step;
        let ok = i < 86_400 / step
            && cities.iter().all(|city| {
                let (offset, _) = effective_offset(city, t);
                let hour = civil_from_unix(t, offset).hour;
                hour >= start_hour && hour < end_hour
            });
        match (ok, run_start) {
            (true, None) => run_start = Some(t),
            (false, Some(start)) => {
                if best.map(|(a, b)| t - start > b - a).unwrap_or(true) {
                    best = Some((start, t));
                }
                run_start = None;
            }
            _ => {}
        }
    }
    best
}

/// Cities sorted by effective offset at `unix` (west to east),
/// for a world list that stays ordered across DST changes.
pub fn cities_by_offset<'a>(cities: &[&'a WorldCity], unix: i64) -> Vec<&'a WorldCity> {
    let mut out = cities.to_vec();
    out.sort_by_key(|c| effective_offset(c, unix).0);
    out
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

    #[test]
    fn egypt_dst_2026() {
        let cairo = city("Cairo");
        // Winter +2, summer +3 (DST since 2023).
        assert_eq!(effective_offset(cairo, utc(2026, 1, 15, 12)), (120, false));
        assert_eq!(effective_offset(cairo, utc(2026, 7, 15, 12)), (180, true));
        // Starts last Fri of Apr 2026 (24th) 00:00 +2 = 23 Apr 22:00 UTC.
        assert_eq!(effective_offset(cairo, utc(2026, 4, 23, 21)).1, false);
        assert_eq!(effective_offset(cairo, utc(2026, 4, 23, 22)).1, true);
        // Ends last Thu of Oct 2026 (29th) 24:00 +3 = 29 Oct 21:00 UTC.
        assert_eq!(effective_offset(cairo, utc(2026, 10, 29, 20)).1, true);
        assert_eq!(effective_offset(cairo, utc(2026, 10, 29, 21)).1, false);
    }

    #[test]
    fn egypt_dst_edge_years() {
        let cairo = city("Cairo");
        // 2024: last Thursday of October is the 31st, so the
        // season end rolls into 1 Nov local daylight time;
        // 31 Oct 24:00 +3 = 31 Oct 21:00 UTC.
        assert_eq!(effective_offset(cairo, utc(2024, 10, 31, 20)), (180, true));
        assert_eq!(effective_offset(cairo, utc(2024, 10, 31, 21)), (120, false));
        // 2024 start: last Fri of Apr (26th) 00:00 +2 =
        // 25 Apr 22:00 UTC.
        assert_eq!(effective_offset(cairo, utc(2024, 4, 25, 21)).1, false);
        assert_eq!(effective_offset(cairo, utc(2024, 4, 25, 22)).1, true);
        // 2023, the first year of the reintroduced rule:
        // 28 Apr 00:00 +2 = 27 Apr 22:00 UTC start, and
        // 26 Oct 24:00 +3 = 26 Oct 21:00 UTC end.
        assert_eq!(effective_offset(cairo, utc(2023, 4, 27, 22)), (180, true));
        assert_eq!(effective_offset(cairo, utc(2023, 10, 26, 21)), (120, false));
        // Second precision at both 2026 boundaries: the
        // start instant is already DST, the end instant is
        // already standard time.
        assert_eq!(effective_offset(cairo, utc(2026, 4, 23, 22) - 1).1, false);
        assert_eq!(effective_offset(cairo, utc(2026, 4, 23, 22)).1, true);
        assert_eq!(effective_offset(cairo, utc(2026, 10, 29, 21) - 1).1, true);
        assert_eq!(effective_offset(cairo, utc(2026, 10, 29, 21)).1, false);
    }

    #[test]
    fn egypt_local_resolution() {
        let cairo = city("Cairo");
        // Ordinary summer time is unique (12:00 +3 = 09:00 UTC).
        match resolve_local(cairo, 2026, 7, 15, 12, 0, 0).unwrap() {
            LocalResolution::Unique(t) => assert_eq!(t, utc(2026, 7, 15, 9)),
            other => panic!("{other:?}"),
        }
        // 24 Apr 2026 00:30 never happens: clocks jump from
        // 00:00 +2 straight to 01:00 +3 that Friday.
        match resolve_local(cairo, 2026, 4, 24, 0, 30, 0).unwrap() {
            LocalResolution::Nonexistent(t) => assert_eq!(t, utc(2026, 4, 23, 22)),
            other => panic!("{other:?}"),
        }
        // 29 Oct 2026 23:30 happens twice (EEST then EET) as
        // clocks fall back at 24:00 daylight time.
        match resolve_local(cairo, 2026, 10, 29, 23, 30, 0).unwrap() {
            LocalResolution::Ambiguous(a, b) => {
                assert_eq!(a, utc(2026, 10, 29, 20) + 1800);
                assert_eq!(b - a, 3600);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn egypt_next_transition() {
        let cairo = city("Cairo");
        let (when, after) = next_transition(cairo, utc(2026, 1, 15, 12)).unwrap();
        assert!(after);
        assert_eq!(when, utc(2026, 4, 23, 22));
        let (when, after) = next_transition(cairo, utc(2026, 7, 15, 12)).unwrap();
        assert!(!after);
        assert_eq!(when, utc(2026, 10, 29, 21));
    }

    #[test]
    fn local_resolution_gap_and_repeat() {
        let ny = city("New York");
        // Ordinary time is unique.
        match resolve_local(ny, 2026, 7, 15, 12, 0, 0).unwrap() {
            LocalResolution::Unique(t) => assert_eq!(t, utc(2026, 7, 15, 16)),
            other => panic!("{other:?}"),
        }
        // 8 Mar 2026 02:30 never happens in New York.
        match resolve_local(ny, 2026, 3, 8, 2, 30, 0).unwrap() {
            LocalResolution::Nonexistent(t) => assert_eq!(t, utc(2026, 3, 8, 7)),
            other => panic!("{other:?}"),
        }
        // 1 Nov 2026 01:30 happens twice (EDT then EST).
        match resolve_local(ny, 2026, 11, 1, 1, 30, 0).unwrap() {
            LocalResolution::Ambiguous(a, b) => {
                assert_eq!(a, utc(2026, 11, 1, 5) + 1800);
                assert_eq!(b - a, 3600);
            }
            other => panic!("{other:?}"),
        }
        // No-DST city is always unique; invalid fields rejected.
        assert!(matches!(
            resolve_local(city("Tokyo"), 2026, 3, 8, 2, 30, 0),
            Some(LocalResolution::Unique(_))
        ));
        assert!(resolve_local(ny, 2026, 2, 30, 12, 0, 0).is_none());
        assert!(resolve_local(ny, 2026, 1, 1, 24, 0, 0).is_none());
    }

    #[test]
    fn business_overlap_and_ordering() {
        let ny = city("New York");
        let london = city("London");
        let tokyo = city("Tokyo");
        // NY + London 9-17 in January: 14:00-17:00 UTC.
        let (a, b) = business_overlap(&[ny, london], utc(2026, 1, 15, 0), 9, 17).unwrap();
        assert_eq!((a, b), (utc(2026, 1, 15, 14), utc(2026, 1, 15, 17)));
        // NY + Tokyo business hours never overlap on a UTC day.
        assert!(business_overlap(&[ny, tokyo], utc(2026, 1, 15, 0), 9, 17).is_none());
        // Summer DST shifts London: overlap starts 13:00 UTC.
        let (a, _) = business_overlap(&[ny, london], utc(2026, 7, 15, 0), 9, 17).unwrap();
        assert_eq!(a, utc(2026, 7, 15, 13));
        let ordered = cities_by_offset(&[tokyo, ny, london], utc(2026, 1, 15, 12));
        assert_eq!(
            ordered.iter().map(|c| c.name).collect::<Vec<_>>(),
            vec!["New York", "London", "Tokyo"]
        );
        assert!(minutes_until_transition(ny, utc(2026, 1, 15, 12)).unwrap() > 0);
        assert_eq!(minutes_until_transition(tokyo, utc(2026, 1, 15, 12)), None);
    }
}
