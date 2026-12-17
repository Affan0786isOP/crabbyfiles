//! Sunrise/sunset estimate for world-clock cities, from the
//! standard NOAA solar-position approximation (fractional
//! year, equation of time, declination, hour angle at the
//! conventional 90.833-degree zenith that accounts for
//! refraction and the solar disc).
//!
//! Accuracy is a few minutes for the listed city-centre
//! coordinates; the UI labels the times as approximate.
//! Polar day/night (the sun never crosses the horizon that
//! day) is reported honestly instead of a fake time. No
//! listed city is inside the polar circles, but Reykjavik
//! in midsummer has no true night and the estimate still
//! returns a (very late/early) crossing.

use crate::model::WorldCity;
use crate::time::days_from_civil;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SunTimes {
    /// Minutes after local midnight, always wrapped into
    /// 0..1440 (extreme longitude/offset pairings such as
    /// Kiritimati UTC+14 at longitude -157 would otherwise
    /// report a sunrise near minute 1829 and read as night
    /// all day). Sunset may be less than sunrise when the
    /// daylight interval crosses local midnight.
    RiseSet { sunrise_min: f64, sunset_min: f64 },
    /// Sun stays above the horizon all day.
    PolarDay,
    /// Sun stays below the horizon all day.
    PolarNight,
}

impl SunTimes {
    pub fn day_length_min(&self) -> Option<f64> {
        match *self {
            SunTimes::RiseSet {
                sunrise_min,
                sunset_min,
            } => Some(if sunset_min >= sunrise_min {
                sunset_min - sunrise_min
            } else {
                sunset_min - sunrise_min + 1440.0
            }),
            SunTimes::PolarDay => Some(1440.0),
            SunTimes::PolarNight => Some(0.0),
        }
    }

    /// Whether local minute-of-day falls between sunrise
    /// and sunset (for the day/night marker).
    pub fn is_daylight(&self, minute_of_day: f64) -> bool {
        match *self {
            SunTimes::RiseSet {
                sunrise_min,
                sunset_min,
            } => {
                let m = minute_of_day.rem_euclid(1440.0);
                if sunset_min >= sunrise_min {
                    m >= sunrise_min && m < sunset_min
                } else {
                    // Daylight interval crosses local midnight.
                    m >= sunrise_min || m < sunset_min
                }
            }
            SunTimes::PolarDay => true,
            SunTimes::PolarNight => false,
        }
    }
}

/// Sunrise/sunset for a city on a local civil date, given
/// the UTC offset (minutes) in force that day.
pub fn sun_times(city: &WorldCity, year: i64, month: u32, day: u32, offset_min: i32) -> SunTimes {
    sun_times_at(city.lat_deg, city.lon_deg, year, month, day, offset_min)
}

pub fn sun_times_at(
    lat_deg: f64,
    lon_deg: f64,
    year: i64,
    month: u32,
    day: u32,
    offset_min: i32,
) -> SunTimes {
    if !lat_deg.is_finite() || !lon_deg.is_finite() || lat_deg.abs() > 90.0 {
        return SunTimes::PolarNight;
    }
    let doy = (days_from_civil(year, month, day) - days_from_civil(year, 1, 1) + 1) as f64;
    // Fractional year at local noon, radians.
    let gamma = 2.0 * std::f64::consts::PI / 365.0 * (doy - 1.0 + 0.5);
    // Equation of time, minutes.
    let eqtime = 229.18
        * (0.000075 + 0.001868 * gamma.cos()
            - 0.032077 * gamma.sin()
            - 0.014615 * (2.0 * gamma).cos()
            - 0.040849 * (2.0 * gamma).sin());
    // Solar declination, radians.
    let decl = 0.006918 - 0.399912 * gamma.cos() + 0.070257 * gamma.sin()
        - 0.006758 * (2.0 * gamma).cos()
        + 0.000907 * (2.0 * gamma).sin()
        - 0.002697 * (3.0 * gamma).cos()
        + 0.00148 * (3.0 * gamma).sin();
    let lat = lat_deg.to_radians();
    // Hour angle at sunrise/sunset (zenith 90.833 degrees).
    let cos_ha = (90.833f64.to_radians().cos() / (lat.cos() * decl.cos())) - lat.tan() * decl.tan();
    if cos_ha < -1.0 {
        return SunTimes::PolarDay;
    }
    if cos_ha > 1.0 {
        return SunTimes::PolarNight;
    }
    let ha_deg = cos_ha.acos().to_degrees();
    // Solar noon in minutes after local midnight; longitude
    // east positive, offset east positive.
    let noon_min = 720.0 - 4.0 * lon_deg - eqtime + offset_min as f64;
    SunTimes::RiseSet {
        sunrise_min: (noon_min - ha_deg * 4.0).rem_euclid(1440.0),
        sunset_min: (noon_min + ha_deg * 4.0).rem_euclid(1440.0),
    }
}

/// Format minutes-after-midnight as `HH:MM` (24-hour, wraps
/// into the day) for compact display.
pub fn format_sun_minute(minute: f64) -> String {
    let total = minute.round() as i64;
    let wrapped = total.rem_euclid(1440);
    format!("{:02}:{:02}", wrapped / 60, wrapped % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WORLD_CITIES;

    fn city(name: &str) -> &'static WorldCity {
        WORLD_CITIES.iter().find(|c| c.name == name).unwrap()
    }

    fn close(actual: f64, expected: f64, tol: f64, what: &str) {
        assert!(
            (actual - expected).abs() <= tol,
            "{what}: got {actual}, expected {expected} +/- {tol}"
        );
    }

    #[test]
    fn london_midsummer_and_midwinter() {
        // London 2026-06-21: sunrise ~04:43 BST, sunset ~21:21 BST.
        match sun_times(city("London"), 2026, 6, 21, 60) {
            SunTimes::RiseSet {
                sunrise_min,
                sunset_min,
            } => {
                close(sunrise_min, 4.0 * 60.0 + 43.0, 6.0, "london june sunrise");
                close(sunset_min, 21.0 * 60.0 + 21.0, 6.0, "london june sunset");
            }
            other => panic!("expected RiseSet, got {other:?}"),
        }
        // London 2026-12-21: sunrise ~08:04 GMT, sunset ~15:53 GMT.
        match sun_times(city("London"), 2026, 12, 21, 0) {
            SunTimes::RiseSet {
                sunrise_min,
                sunset_min,
            } => {
                close(sunrise_min, 8.0 * 60.0 + 4.0, 6.0, "london dec sunrise");
                close(sunset_min, 15.0 * 60.0 + 53.0, 6.0, "london dec sunset");
            }
            other => panic!("expected RiseSet, got {other:?}"),
        }
    }

    #[test]
    fn equator_and_southern_hemisphere() {
        // Singapore near equinox: ~07:02 rise, ~19:09 set (UTC+8).
        match sun_times(city("Singapore"), 2026, 3, 20, 480) {
            SunTimes::RiseSet {
                sunrise_min,
                sunset_min,
            } => {
                close(sunrise_min, 7.0 * 60.0 + 2.0, 8.0, "singapore sunrise");
                close(sunset_min, 19.0 * 60.0 + 9.0, 8.0, "singapore sunset");
                let len = sunset_min - sunrise_min;
                assert!(
                    (12.0 * 60.0..12.5 * 60.0).contains(&len),
                    "day length {len}"
                );
            }
            other => panic!("expected RiseSet, got {other:?}"),
        }
        // Sydney December day is long, June day is short.
        let dec = sun_times(city("Sydney"), 2026, 12, 21, 660)
            .day_length_min()
            .unwrap();
        let jun = sun_times(city("Sydney"), 2026, 6, 21, 600)
            .day_length_min()
            .unwrap();
        assert!(dec > 14.0 * 60.0, "sydney dec day {dec}");
        assert!(jun < 10.5 * 60.0, "sydney jun day {jun}");
    }

    #[test]
    fn polar_and_daylight() {
        assert_eq!(sun_times_at(85.0, 0.0, 2026, 6, 21, 0), SunTimes::PolarDay);
        assert_eq!(
            sun_times_at(85.0, 0.0, 2026, 12, 21, 0),
            SunTimes::PolarNight
        );
        let t = SunTimes::RiseSet {
            sunrise_min: 360.0,
            sunset_min: 1080.0,
        };
        assert!(t.is_daylight(720.0));
        assert!(!t.is_daylight(300.0));
        assert_eq!(format_sun_minute(1500.0), "01:00");
        assert_eq!(format_sun_minute(-30.0), "23:30");
    }

    #[test]
    fn extreme_longitude_offset_wraps_into_day() {
        // Kiritimati (UTC+14, lon -157.4) and Apia (UTC+13,
        // lon -171.75) sit across the dateline: unwrapped
        // solar noon lands near minute 2190, so sunrise used
        // to report ~1829 and is_daylight was false all day.
        for (name, offset) in [("Kiritimati", 840), ("Apia", 780)] {
            let t = sun_times(city(name), 2026, 12, 21, offset);
            match t {
                SunTimes::RiseSet {
                    sunrise_min,
                    sunset_min,
                } => {
                    assert!(
                        (0.0..1440.0).contains(&sunrise_min),
                        "{name} sunrise {sunrise_min}"
                    );
                    assert!(
                        (0.0..1440.0).contains(&sunset_min),
                        "{name} sunset {sunset_min}"
                    );
                    // Equatorial: roughly 06:xx rise, 18:xx set.
                    close(sunrise_min, 6.5 * 60.0, 60.0, "dateline sunrise");
                    close(sunset_min, 18.5 * 60.0, 60.0, "dateline sunset");
                }
                other => panic!("{name}: expected RiseSet, got {other:?}"),
            }
            assert!(t.is_daylight(12.0 * 60.0), "{name} noon is daylight");
            assert!(!t.is_daylight(0.0), "{name} midnight is night");
            let len = t.day_length_min().unwrap();
            assert!(
                (11.0 * 60.0..13.0 * 60.0).contains(&len),
                "{name} day {len}"
            );
        }
        // Daylight crossing local midnight (sunset wraps
        // below sunrise) still reads correctly.
        let t = SunTimes::RiseSet {
            sunrise_min: 1400.0,
            sunset_min: 260.0,
        };
        assert!(t.is_daylight(1430.0));
        assert!(t.is_daylight(100.0));
        assert!(!t.is_daylight(720.0));
        assert_eq!(t.day_length_min(), Some(300.0));
    }
}
