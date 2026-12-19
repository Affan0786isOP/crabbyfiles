//! Weather model with an honest stub provider.
//!
//! There is no weather provider connected yet: no API key, no
//! network call, and — critically — no invented forecast. The
//! widget shows the configured location and a plain
//! "not connected" state. The types below are the shape a real
//! provider will fill: a reading must carry its source and
//! fetch time, and stale readings are labelled stale rather
//! than presented as current.

/// A single observation/forecast point from a provider.
#[derive(Clone, Debug, PartialEq)]
pub struct WeatherReading {
    pub location: String,
    /// Air temperature in degrees Celsius (storage unit;
    /// display converts per widget config).
    pub temp_c: f32,
    pub condition: String,
    pub humidity_percent: Option<u8>,
    pub wind_kmh: Option<f32>,
    /// Provider attribution, e.g. "Open-Meteo". Required:
    /// a reading without a source is not displayable.
    pub source: String,
    pub fetched_unix: i64,
}

impl WeatherReading {
    pub fn validate(&self) -> Result<(), String> {
        if self.location.trim().is_empty() {
            return Err("weather reading has no location".into());
        }
        if self.source.trim().is_empty() {
            return Err("weather reading has no source attribution".into());
        }
        if !self.temp_c.is_finite() || !(-90.0..=60.0).contains(&self.temp_c) {
            return Err(format!("implausible temperature {} C", self.temp_c));
        }
        if let Some(w) = self.wind_kmh {
            if !w.is_finite() || !(0.0..=500.0).contains(&w) {
                return Err(format!("implausible wind {w} km/h"));
            }
        }
        if let Some(h) = self.humidity_percent {
            if h > 100 {
                return Err("humidity over 100%".into());
            }
        }
        Ok(())
    }

    /// Readings older than an hour are stale and must be
    /// labelled as such.
    pub fn is_stale(&self, now_unix: i64) -> bool {
        now_unix.saturating_sub(self.fetched_unix) > 3600
    }

    pub fn temp_label(&self, celsius: bool) -> String {
        format_temp(self.temp_c, celsius)
    }
}

pub fn format_temp(temp_c: f32, celsius: bool) -> String {
    if !temp_c.is_finite() {
        return if celsius {
            "--°C".into()
        } else {
            "--°F".into()
        };
    }
    if celsius {
        format!("{temp_c:.0}°C")
    } else {
        format!("{:.0}°F", temp_c * 9.0 / 5.0 + 32.0)
    }
}

/// What the weather widget can show right now.
#[derive(Clone, Debug, PartialEq)]
pub enum WeatherState {
    /// No provider is connected. This is the only state the
    /// shipped stub provider produces.
    NotConnected { location: String },
    /// A provider returned a reading (future backend).
    Reading(WeatherReading),
    /// A provider is configured but the fetch failed; the
    /// error is shown, never papered over with old numbers
    /// presented as fresh.
    Unavailable { location: String, reason: String },
}

impl WeatherState {
    pub fn headline(&self) -> String {
        match self {
            WeatherState::NotConnected { .. } => "Not connected".into(),
            WeatherState::Reading(r) => r.condition.clone(),
            WeatherState::Unavailable { .. } => "Unavailable".into(),
        }
    }

    pub fn detail(&self) -> String {
        match self {
            WeatherState::NotConnected { location } => {
                if location.trim().is_empty() {
                    "No weather provider is connected, and no place is set. \
                     Crabby Widgets will not invent a forecast."
                        .into()
                } else {
                    format!(
                        "No weather provider is connected for {location}. \
                         Crabby Widgets will not invent a forecast."
                    )
                }
            }
            WeatherState::Reading(r) => {
                format!("{} via {}", r.location, r.source)
            }
            WeatherState::Unavailable { location, reason } => {
                format!("Could not fetch weather for {location}: {reason}")
            }
        }
    }
}

/// Provider seam for the future backend (Open-Meteo needs no
/// key; a keyed provider would go through the secure vault).
/// Implementations must return `NotConnected`/`Unavailable`
/// rather than fabricating a reading.
pub trait WeatherProvider {
    fn fetch(&self, location: &str, now_unix: i64) -> WeatherState;
}

/// The shipped provider: honestly not connected.
#[derive(Clone, Copy, Debug, Default)]
pub struct StubWeatherProvider;

impl WeatherProvider for StubWeatherProvider {
    fn fetch(&self, location: &str, _now_unix: i64) -> WeatherState {
        WeatherState::NotConnected {
            location: location.trim().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_never_invents_a_forecast() {
        let p = StubWeatherProvider;
        let state = p.fetch("Bethlehem, PA", 1_797_372_330);
        assert_eq!(
            state,
            WeatherState::NotConnected {
                location: "Bethlehem, PA".into()
            }
        );
        assert_eq!(state.headline(), "Not connected");
        assert!(state.detail().contains("will not invent"));
        // No temperature anywhere in the stub's output.
        assert!(!state.detail().contains('°'));
        let unset = p.fetch("  ", 0);
        assert!(unset.detail().contains("no place is set"));
    }

    #[test]
    fn reading_validation_and_staleness() {
        let mut r = WeatherReading {
            location: "Bethlehem, PA".into(),
            temp_c: 4.0,
            condition: "Clear".into(),
            humidity_percent: Some(40),
            wind_kmh: Some(12.0),
            source: "Example Provider".into(),
            fetched_unix: 1_000_000,
        };
        assert!(r.validate().is_ok());
        assert!(!r.is_stale(1_000_000 + 1800));
        assert!(r.is_stale(1_000_000 + 3601));
        assert_eq!(r.temp_label(true), "4°C");
        assert_eq!(r.temp_label(false), "39°F");
        r.source = String::new();
        assert!(r.validate().is_err());
        r.source = "Example Provider".into();
        r.temp_c = 200.0;
        assert!(r.validate().is_err());
        r.temp_c = 4.0;
        r.humidity_percent = Some(101);
        assert!(r.validate().is_err());
        r.humidity_percent = Some(40);
        r.temp_c = f32::NAN;
        assert!(r.validate().is_err());
        assert_eq!(r.temp_label(true), "--°C");
        r.temp_c = 4.0;
        r.wind_kmh = Some(f32::NAN);
        assert!(r.validate().is_err());
        r.wind_kmh = Some(f32::INFINITY);
        assert!(r.validate().is_err());
        r.wind_kmh = Some(-1.0);
        assert!(r.validate().is_err());
        // Staleness saturates at extreme timestamps.
        r.fetched_unix = i64::MIN;
        assert!(r.is_stale(i64::MAX));
        r.fetched_unix = i64::MAX;
        assert!(!r.is_stale(i64::MIN));
    }
}
