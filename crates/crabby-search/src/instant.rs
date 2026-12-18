//! Instant answers for the overlay: unit conversion, percent
//! arithmetic, calendar arithmetic and numeral-base conversion.
//!
//! Everything here is deterministic and offline. Currency and
//! other live-rate questions are classified as
//! [`InstantOutcome::NeedsLiveData`] and never answered from a
//! baked-in rate: a stale exchange rate presented as fact is
//! worse than no answer. Pure Rust, zero dependencies.
//!
//! Accepted shapes (case-insensitive, bounded length):
//! - `5 km to miles`, `100 f in c`, `2 gib -> mb`, `3 lb = kg`
//! - `15% of 240`, `240 plus 15%`, `240 minus 15%`,
//!   `15 percent of 240`
//! - `days between 2026-01-01 and 2026-12-18`,
//!   `2026-12-18 + 30 days`, `2026-12-18 - 2 weeks`
//! - `255 in hex`, `0xff in decimal`, `1010 binary to decimal`,
//!   `0o17 to hex`
//!
//! A bare number or an ordinary search phrase is not an
//! instant answer, so files/apps named like units still win.

pub const MAX_INSTANT_CHARS: usize = 256;
const MAX_MAGNITUDE: f64 = 1e15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstantKind {
    Conversion,
    Percent,
    Calendar,
    NumeralBase,
}

impl InstantKind {
    pub fn label(self) -> &'static str {
        match self {
            InstantKind::Conversion => "Unit conversion",
            InstantKind::Percent => "Percent",
            InstantKind::Calendar => "Calendar",
            InstantKind::NumeralBase => "Numeral base",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct InstantAnswer {
    pub kind: InstantKind,
    /// Normalised question, e.g. `5 km to mi`.
    pub question: String,
    /// Display answer, e.g. `3.10686 mi`.
    pub answer: String,
    /// Text copied on Enter (the bare answer value).
    pub copy_text: String,
    /// One-line derivation / definition note.
    pub note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InstantOutcome {
    Answer(InstantAnswer),
    /// Recognised, but answering honestly needs live data the
    /// overlay does not have (currency rates, weather, ...).
    NeedsLiveData {
        topic: &'static str,
    },
    NotInstant,
}

/// Classify a query. Never panics on hostile input.
pub fn instant_outcome(raw: &str) -> InstantOutcome {
    let q = raw.trim().trim_start_matches('=').trim();
    if q.is_empty() || q.chars().count() > MAX_INSTANT_CHARS {
        return InstantOutcome::NotInstant;
    }
    if q.chars().any(|c| c.is_control()) {
        return InstantOutcome::NotInstant;
    }
    if let Some(topic) = live_data_topic(q) {
        return InstantOutcome::NeedsLiveData { topic };
    }
    for attempt in [
        percent_answer,
        calendar_answer,
        base_answer,
        conversion_answer,
    ] {
        if let Some(a) = attempt(q) {
            return InstantOutcome::Answer(a);
        }
    }
    InstantOutcome::NotInstant
}

pub fn instant_answer(raw: &str) -> Option<InstantAnswer> {
    match instant_outcome(raw) {
        InstantOutcome::Answer(a) => Some(a),
        _ => None,
    }
}

fn live_data_topic(q: &str) -> Option<&'static str> {
    let lower = q.to_lowercase();
    let has_connector = [" to ", " in ", " -> ", " = "]
        .iter()
        .any(|c| lower.contains(c));
    if !has_connector {
        return None;
    }
    const CURRENCIES: &[&str] = &[
        "usd", "eur", "gbp", "inr", "jpy", "aud", "cad", "chf", "cny", "dollar", "dollars", "euro",
        "euros", "pound", "pounds", "rupee", "rupees", "yen",
    ];
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if words.iter().filter(|w| CURRENCIES.contains(w)).count() >= 2 {
        return Some("currency conversion (needs a live exchange rate)");
    }
    None
}

// ---------- units ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dimension {
    Length,
    Mass,
    Volume,
    Area,
    Speed,
    Data,
    Time,
    Energy,
    Pressure,
    Temperature,
}

struct Unit {
    symbol: &'static str,
    dimension: Dimension,
    /// Multiply by this to reach the dimension's base unit.
    /// Temperature is affine and handled separately.
    to_base: f64,
    aliases: &'static [&'static str],
}

const UNITS: &[Unit] = &[
    // Length, base metre. Exact definitions where they exist
    // (inch/foot/yard/mile are exact by international agreement).
    u(
        "mm",
        Dimension::Length,
        0.001,
        &["millimetre", "millimetres", "millimeter", "millimeters"],
    ),
    u(
        "cm",
        Dimension::Length,
        0.01,
        &["centimetre", "centimetres", "centimeter", "centimeters"],
    ),
    u(
        "m",
        Dimension::Length,
        1.0,
        &["metre", "metres", "meter", "meters"],
    ),
    u(
        "km",
        Dimension::Length,
        1000.0,
        &["kilometre", "kilometres", "kilometer", "kilometers"],
    ),
    u("in", Dimension::Length, 0.0254, &["inch", "inches"]),
    u("ft", Dimension::Length, 0.3048, &["foot", "feet"]),
    u("yd", Dimension::Length, 0.9144, &["yard", "yards"]),
    u("mi", Dimension::Length, 1609.344, &["mile", "miles"]),
    u(
        "nmi",
        Dimension::Length,
        1852.0,
        &["nautical mile", "nautical miles"],
    ),
    // Mass, base kilogram.
    u("mg", Dimension::Mass, 1e-6, &["milligram", "milligrams"]),
    u(
        "g",
        Dimension::Mass,
        0.001,
        &["gram", "grams", "gramme", "grammes"],
    ),
    u(
        "kg",
        Dimension::Mass,
        1.0,
        &["kilogram", "kilograms", "kilo", "kilos"],
    ),
    u(
        "t",
        Dimension::Mass,
        1000.0,
        &["tonne", "tonnes", "metric ton", "metric tons"],
    ),
    u("oz", Dimension::Mass, 0.028349523125, &["ounce", "ounces"]),
    u(
        "lb",
        Dimension::Mass,
        0.45359237,
        &["pound", "pounds", "lbs"],
    ),
    u("st", Dimension::Mass, 6.35029318, &["stone", "stones"]),
    // Volume, base litre.
    u(
        "ml",
        Dimension::Volume,
        0.001,
        &["millilitre", "millilitres", "milliliter", "milliliters"],
    ),
    u(
        "l",
        Dimension::Volume,
        1.0,
        &["litre", "litres", "liter", "liters"],
    ),
    u(
        "gal",
        Dimension::Volume,
        3.785411784,
        &["gallon", "gallons", "us gallon", "us gallons"],
    ),
    u("qt", Dimension::Volume, 0.946352946, &["quart", "quarts"]),
    u("pt", Dimension::Volume, 0.473176473, &["pint", "pints"]),
    u("cup", Dimension::Volume, 0.2365882365, &["cups"]),
    u(
        "floz",
        Dimension::Volume,
        0.0295735295625,
        &["fl oz", "fluid ounce", "fluid ounces"],
    ),
    // Area, base square metre.
    u(
        "m2",
        Dimension::Area,
        1.0,
        &[
            "sq m",
            "square metre",
            "square metres",
            "square meter",
            "square meters",
        ],
    ),
    u(
        "km2",
        Dimension::Area,
        1e6,
        &[
            "sq km",
            "square kilometre",
            "square kilometres",
            "square kilometer",
            "square kilometers",
        ],
    ),
    u("ha", Dimension::Area, 10_000.0, &["hectare", "hectares"]),
    u("acre", Dimension::Area, 4046.8564224, &["acres"]),
    u(
        "ft2",
        Dimension::Area,
        0.09290304,
        &["sq ft", "square foot", "square feet"],
    ),
    u(
        "mi2",
        Dimension::Area,
        2_589_988.110336,
        &["sq mi", "square mile", "square miles"],
    ),
    // Speed, base metre per second.
    u(
        "m/s",
        Dimension::Speed,
        1.0,
        &["mps", "metres per second", "meters per second"],
    ),
    u(
        "km/h",
        Dimension::Speed,
        1000.0 / 3600.0,
        &["kmh", "kph", "kilometres per hour", "kilometers per hour"],
    ),
    u("mph", Dimension::Speed, 0.44704, &["miles per hour"]),
    u("kn", Dimension::Speed, 1852.0 / 3600.0, &["knot", "knots"]),
    // Data, base byte. Decimal SI and binary IEC are distinct
    // units here on purpose: MB != MiB and the answer says so.
    u("B", Dimension::Data, 1.0, &["byte", "bytes"]),
    u("kB", Dimension::Data, 1e3, &["kb", "kilobyte", "kilobytes"]),
    u("MB", Dimension::Data, 1e6, &["mb", "megabyte", "megabytes"]),
    u("GB", Dimension::Data, 1e9, &["gb", "gigabyte", "gigabytes"]),
    u(
        "TB",
        Dimension::Data,
        1e12,
        &["tb", "terabyte", "terabytes"],
    ),
    u(
        "KiB",
        Dimension::Data,
        1024.0,
        &["kib", "kibibyte", "kibibytes"],
    ),
    u(
        "MiB",
        Dimension::Data,
        1_048_576.0,
        &["mib", "mebibyte", "mebibytes"],
    ),
    u(
        "GiB",
        Dimension::Data,
        1_073_741_824.0,
        &["gib", "gibibyte", "gibibytes"],
    ),
    u(
        "TiB",
        Dimension::Data,
        1_099_511_627_776.0,
        &["tib", "tebibyte", "tebibytes"],
    ),
    u("bit", Dimension::Data, 0.125, &["bits"]),
    // Time, base second. Month/year use mean Gregorian values
    // and the note on the answer says so.
    u(
        "ms",
        Dimension::Time,
        0.001,
        &["millisecond", "milliseconds"],
    ),
    u(
        "s",
        Dimension::Time,
        1.0,
        &["sec", "secs", "second", "seconds"],
    ),
    u("min", Dimension::Time, 60.0, &["minute", "minutes", "mins"]),
    u(
        "h",
        Dimension::Time,
        3600.0,
        &["hr", "hrs", "hour", "hours"],
    ),
    u("day", Dimension::Time, 86_400.0, &["days"]),
    u("week", Dimension::Time, 604_800.0, &["weeks"]),
    u(
        "year",
        Dimension::Time,
        31_556_952.0,
        &["years", "yr", "yrs"],
    ),
    // Energy, base joule.
    u("J", Dimension::Energy, 1.0, &["joule", "joules"]),
    u(
        "kJ",
        Dimension::Energy,
        1e3,
        &["kj", "kilojoule", "kilojoules"],
    ),
    u("cal", Dimension::Energy, 4.184, &["calorie", "calories"]),
    u(
        "kcal",
        Dimension::Energy,
        4184.0,
        &["kilocalorie", "kilocalories"],
    ),
    u(
        "kWh",
        Dimension::Energy,
        3.6e6,
        &["kwh", "kilowatt hour", "kilowatt hours"],
    ),
    // Pressure, base pascal.
    u("Pa", Dimension::Pressure, 1.0, &["pascal", "pascals"]),
    u(
        "kPa",
        Dimension::Pressure,
        1e3,
        &["kpa", "kilopascal", "kilopascals"],
    ),
    u("bar", Dimension::Pressure, 1e5, &["bars"]),
    u("psi", Dimension::Pressure, 6894.757293168, &[]),
    u(
        "atm",
        Dimension::Pressure,
        101_325.0,
        &["atmosphere", "atmospheres"],
    ),
    // Temperature, affine; to_base unused.
    u(
        "C",
        Dimension::Temperature,
        1.0,
        &["celsius", "centigrade", "°c"],
    ),
    u("F", Dimension::Temperature, 1.0, &["fahrenheit", "°f"]),
    u("K", Dimension::Temperature, 1.0, &["kelvin", "kelvins"]),
];

const fn u(
    symbol: &'static str,
    dimension: Dimension,
    to_base: f64,
    aliases: &'static [&'static str],
) -> Unit {
    Unit {
        symbol,
        dimension,
        to_base,
        aliases,
    }
}

fn lookup_unit(text: &str) -> Option<&'static Unit> {
    let t = text.trim().to_lowercase();
    if t.is_empty() {
        return None;
    }
    // Exact symbol first (case-insensitively), then aliases.
    // `in` is both inch and the connector word; it only reaches
    // here as a unit slot, never as the connector itself.
    UNITS
        .iter()
        .find(|unit| unit.symbol.eq_ignore_ascii_case(&t))
        .or_else(|| UNITS.iter().find(|unit| unit.aliases.contains(&t.as_str())))
}

fn to_celsius(value: f64, unit: &Unit) -> f64 {
    match unit.symbol {
        "F" => (value - 32.0) * 5.0 / 9.0,
        "K" => value - 273.15,
        _ => value,
    }
}

fn from_celsius(value: f64, unit: &Unit) -> f64 {
    match unit.symbol {
        "F" => value * 9.0 / 5.0 + 32.0,
        "K" => value + 273.15,
        _ => value,
    }
}

/// Split `<number> <from> <connector> <to>`. Connectors are
/// tried longest-first; `in` as connector only counts when a
/// unit precedes it, so `5 in to cm` parses as inch->cm.
fn split_conversion(q: &str) -> Option<(f64, &'static Unit, &'static Unit)> {
    let lower = q.to_lowercase();
    for connector in [" -> ", " to ", " in ", " = ", " as "] {
        // Try every occurrence: `5 in in cm` (inch in cm) needs
        // the second `in`, not the first.
        let mut start = 0;
        while let Some(rel) = lower[start..].find(connector) {
            let at = start + rel;
            let left = &q[..at];
            let right = &q[at + connector.len()..];
            if let Some(parsed) =
                parse_left(left).and_then(|(v, from)| lookup_unit(right).map(|to| (v, from, to)))
            {
                return Some(parsed);
            }
            start = at + 1; // overlap: `5 in in cm`
        }
    }
    None
}

fn parse_left(left: &str) -> Option<(f64, &'static Unit)> {
    let left = left.trim();
    // Number may be glued to the unit (`5km`) or spaced (`5 km`,
    // `5 nautical miles`). Try the longest unit suffix first.
    let mut best: Option<(f64, &'static Unit)> = None;
    for unit in UNITS {
        for name in std::iter::once(unit.symbol).chain(unit.aliases.iter().copied()) {
            if left.len() > name.len() && left[left.len() - name.len()..].eq_ignore_ascii_case(name)
            {
                let num = left[..left.len() - name.len()].trim();
                if let Some(v) = parse_number(num) {
                    let longer = best
                        .map(|(_, b)| name.len() > b.symbol.len())
                        .unwrap_or(true);
                    if longer {
                        best = Some((v, unit));
                    }
                }
            }
        }
    }
    best
}

/// Plain decimal with optional sign, thousands commas and
/// fraction (`1/2`). Rejects exponents beyond magnitude bounds
/// and anything the calculator would own.
fn parse_number(text: &str) -> Option<f64> {
    let t = text.trim().replace(',', "");
    if t.is_empty() || t.len() > 40 {
        return None;
    }
    let v = if let Some((a, b)) = t.split_once('/') {
        let (a, b): (f64, f64) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
        if b == 0.0 {
            return None;
        }
        a / b
    } else {
        t.parse::<f64>().ok()?
    };
    (v.is_finite() && v.abs() <= MAX_MAGNITUDE).then_some(v)
}

fn conversion_answer(q: &str) -> Option<InstantAnswer> {
    let (value, from, to) = split_conversion(q)?;
    if from.dimension != to.dimension {
        return None;
    }
    let result = if from.dimension == Dimension::Temperature {
        // Below absolute zero is not a temperature.
        let c = to_celsius(value, from);
        if c < -273.15 - 1e-9 {
            return None;
        }
        from_celsius(c, to)
    } else {
        value * from.to_base / to.to_base
    };
    if !result.is_finite() || result.abs() > MAX_MAGNITUDE * 1e6 {
        return None;
    }
    let shown = format_value(result);
    let note = match from.dimension {
        Dimension::Data => "Decimal SI (MB) and binary IEC (MiB) units are distinct.".into(),
        Dimension::Time if from.symbol == "year" || to.symbol == "year" => {
            "Year = mean Gregorian year (365.2425 days).".into()
        }
        Dimension::Temperature => "Exact scale relation; 0 K is absolute zero.".into(),
        _ => format!(
            "1 {} = {} {}",
            from.symbol,
            format_value(from.to_base / to.to_base),
            to.symbol
        ),
    };
    Some(InstantAnswer {
        kind: InstantKind::Conversion,
        question: format!("{} {} to {}", format_value(value), from.symbol, to.symbol),
        answer: format!("{shown} {}", to.symbol),
        copy_text: shown,
        note,
    })
}

/// Display formatting: up to 6 significant decimals, no
/// trailing zeros, scientific only for extreme magnitudes.
pub fn format_value(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    if v.abs() >= 1e15 || v.abs() < 1e-9 {
        let s = format!("{v:.6e}");
        return s.replace("e", "e");
    }
    let mut s = format!("{v:.6}");
    while s.contains('.') && s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

// ---------- percent ----------

fn percent_answer(q: &str) -> Option<InstantAnswer> {
    let lower = q.to_lowercase();
    // `<p>% of <n>` / `<p> percent of <n>`
    for marker in ["% of ", " percent of "] {
        if let Some(at) = lower.find(marker) {
            let p = parse_number(&q[..at])?;
            let n = parse_number(&q[at + marker.len()..])?;
            let result = n * p / 100.0;
            return Some(percent_result(
                format!("{}% of {}", format_value(p), format_value(n)),
                result,
                format!("{} / 100 x {}", format_value(p), format_value(n)),
            ));
        }
    }
    // `<n> plus <p>%` / `<n> minus <p>%` (also + / - spellings
    // only with the % sign, so plain arithmetic stays calc's).
    for (marker, sign, word) in [
        (" plus ", 1.0, "plus"),
        (" minus ", -1.0, "minus"),
        (" + ", 1.0, "plus"),
        (" - ", -1.0, "minus"),
    ] {
        if let Some(at) = lower.find(marker) {
            let rest = q[at + marker.len()..].trim();
            let Some(p_text) = rest.strip_suffix('%') else {
                continue;
            };
            let n = parse_number(&q[..at])?;
            let p = parse_number(p_text)?;
            let result = n + sign * n * p / 100.0;
            return Some(percent_result(
                format!("{} {} {}%", format_value(n), word, format_value(p)),
                result,
                format!(
                    "{} {} {}% of {} ({})",
                    format_value(n),
                    if sign > 0.0 { "+" } else { "-" },
                    format_value(p),
                    format_value(n),
                    format_value(n * p / 100.0)
                ),
            ));
        }
    }
    None
}

fn percent_result(question: String, result: f64, note: String) -> InstantAnswer {
    let shown = format_value(result);
    InstantAnswer {
        kind: InstantKind::Percent,
        question,
        answer: shown.clone(),
        copy_text: shown,
        note,
    }
}

// ---------- calendar ----------

/// Days since civil epoch (Howard Hinnant's algorithm),
/// proleptic Gregorian. Validated date in, exact count out.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((m + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn parse_date(text: &str) -> Option<(i64, u32, u32)> {
    let mut parts = text.trim().split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=9999).contains(&y) || !(1..=12).contains(&m) {
        return None;
    }
    let dim = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap(y) => 29,
        _ => 28,
    };
    (1..=dim).contains(&d).then_some((y, m, d))
}

fn fmt_date((y, m, d): (i64, u32, u32)) -> String {
    format!("{y:04}-{m:02}-{d:02}")
}

/// Weekday name for a day count (1970-01-01 was a Thursday).
fn weekday(days: i64) -> &'static str {
    const NAMES: [&str; 7] = [
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
    ];
    NAMES[days.rem_euclid(7) as usize]
}

fn calendar_answer(q: &str) -> Option<InstantAnswer> {
    let lower = q.to_lowercase();
    // `days between A and B`
    if let Some(rest) = lower.strip_prefix("days between ") {
        let (a, b) = rest.split_once(" and ")?;
        let a = parse_date(a)?;
        let b = parse_date(b)?;
        let diff = (days_from_civil(b.0, b.1, b.2) - days_from_civil(a.0, a.1, a.2)).abs();
        return Some(InstantAnswer {
            kind: InstantKind::Calendar,
            question: format!("days between {} and {}", fmt_date(a), fmt_date(b)),
            answer: format!("{diff} days"),
            copy_text: diff.to_string(),
            note: format!(
                "{} is a {}; {} is a {}.",
                fmt_date(a),
                weekday(days_from_civil(a.0, a.1, a.2)),
                fmt_date(b),
                weekday(days_from_civil(b.0, b.1, b.2))
            ),
        });
    }
    // `YYYY-MM-DD + N days|weeks` / `- N days|weeks`
    for (marker, sign) in [(" + ", 1i64), (" - ", -1i64)] {
        if let Some(at) = q.find(marker) {
            let Some(date) = parse_date(&q[..at]) else {
                continue;
            };
            let rest = q[at + marker.len()..].trim().to_lowercase();
            let mut it = rest.split_whitespace();
            let n: i64 = it.next()?.parse().ok()?;
            let unit = it.next()?;
            if it.next().is_some() || !(0..=365_000).contains(&n) {
                return None;
            }
            let per = match unit {
                "day" | "days" => 1,
                "week" | "weeks" => 7,
                _ => return None,
            };
            let days = days_from_civil(date.0, date.1, date.2) + sign * n * per;
            let out = civil_from_days(days);
            if !(1..=9999).contains(&out.0) {
                return None;
            }
            return Some(InstantAnswer {
                kind: InstantKind::Calendar,
                question: format!(
                    "{} {} {} {}",
                    fmt_date(date),
                    if sign > 0 { "+" } else { "-" },
                    n,
                    unit
                ),
                answer: format!("{} ({})", fmt_date(out), weekday(days)),
                copy_text: fmt_date(out),
                note: "Proleptic Gregorian calendar.".into(),
            });
        }
    }
    None
}

// ---------- numeral bases ----------

fn base_of(word: &str) -> Option<(u32, &'static str)> {
    match word.trim().to_lowercase().as_str() {
        "binary" | "bin" => Some((2, "binary")),
        "octal" | "oct" => Some((8, "octal")),
        "decimal" | "dec" => Some((10, "decimal")),
        "hex" | "hexadecimal" => Some((16, "hex")),
        _ => None,
    }
}

fn base_answer(q: &str) -> Option<InstantAnswer> {
    let lower = q.to_lowercase();
    for connector in [" to ", " in ", " -> ", " as "] {
        let Some(at) = lower.find(connector) else {
            continue;
        };
        let left = q[..at].trim();
        let Some((to_base, to_name)) = base_of(&q[at + connector.len()..]) else {
            continue;
        };
        // Left: `<digits> [binary|octal|decimal|hex]` or a
        // 0x/0o/0b-prefixed literal (prefix wins).
        let (digits, from_base, from_name) = {
            let mut it = left.rsplitn(2, char::is_whitespace);
            let last = it.next().unwrap_or("");
            match (it.next(), base_of(last)) {
                (Some(head), Some((b, name))) => (head.trim(), b, name),
                _ => {
                    let l = left.to_lowercase();
                    if l.strip_prefix("0x").is_some() {
                        (left[2..].trim(), 16, "hex")
                    } else if let Some(d) = l.strip_prefix("0o") {
                        let _ = d;
                        (left[2..].trim(), 8, "octal")
                    } else if let Some(d) = l.strip_prefix("0b") {
                        let _ = d;
                        (left[2..].trim(), 2, "binary")
                    } else {
                        (left, 10, "decimal")
                    }
                }
            }
        };
        if digits.is_empty() || digits.len() > 64 {
            return None;
        }
        let value = i128::from_str_radix(digits, from_base).ok()?;
        let shown = format_radix(value, to_base);
        return Some(InstantAnswer {
            kind: InstantKind::NumeralBase,
            question: format!("{digits} ({from_name}) to {to_name}"),
            answer: shown.clone(),
            copy_text: shown,
            note: format!("Decimal value {value}."),
        });
    }
    None
}

fn format_radix(mut value: i128, base: u32) -> String {
    if value == 0 {
        return "0".into();
    }
    let neg = value < 0;
    let mut digits = Vec::new();
    while value != 0 {
        let d = (value % base as i128).unsigned_abs() as u32;
        digits.push(char::from_digit(d, base).unwrap_or('0'));
        value /= base as i128;
    }
    let body: String = digits.iter().rev().collect();
    let prefix = match base {
        2 => "0b",
        8 => "0o",
        16 => "0x",
        _ => "",
    };
    format!(
        "{}{prefix}{}",
        if neg { "-" } else { "" },
        body.to_uppercase()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ans(q: &str) -> InstantAnswer {
        instant_answer(q).unwrap_or_else(|| panic!("no instant answer for {q:?}"))
    }

    #[test]
    fn length_conversions_exact_definitions() {
        assert_eq!(ans("1 mi to km").answer, "1.609344 km");
        assert_eq!(ans("5 km to miles").answer, "3.106856 mi");
        assert_eq!(ans("12 in to ft").answer, "1 ft");
        assert_eq!(ans("5km in m").answer, "5000 m");
        assert_eq!(ans("5 in in cm").answer, "12.7 cm");
        assert_eq!(ans("1/2 mi to ft").answer, "2640 ft");
        assert_eq!(ans("1,000 m to km").answer, "1 km");
    }

    #[test]
    fn mass_volume_area_speed_energy_pressure() {
        assert_eq!(ans("1 lb to kg").answer, "0.453592 kg");
        assert_eq!(ans("1 gal to l").answer, "3.785412 l");
        assert_eq!(ans("1 acre to m2").answer, "4046.856422 m2");
        assert_eq!(ans("60 mph to km/h").answer, "96.56064 km/h");
        assert_eq!(ans("1 kWh to kJ").answer, "3600 kJ");
        assert_eq!(ans("1 atm to kPa").answer, "101.325 kPa");
    }

    #[test]
    fn data_units_keep_si_and_iec_distinct() {
        assert_eq!(ans("1 GiB to MB").answer, "1073.741824 MB");
        assert_eq!(ans("1 GB to MiB").answer, "953.674316 MiB");
        assert!(ans("2 gib to mb").note.contains("distinct"));
        assert_eq!(ans("8 bit to B").answer, "1 B");
    }

    #[test]
    fn temperature_affine_and_absolute_zero() {
        assert_eq!(ans("100 f to c").answer, "37.777778 C");
        assert_eq!(ans("0 c to f").answer, "32 F");
        assert_eq!(ans("-40 c to fahrenheit").answer, "-40 F");
        assert_eq!(ans("0 k to c").answer, "-273.15 C");
        assert!(instant_answer("-500 c to f").is_none());
        assert!(instant_answer("-1 k to c").is_none());
    }

    #[test]
    fn cross_dimension_and_plain_text_are_not_answers() {
        assert!(instant_answer("5 km to kg").is_none());
        assert!(instant_answer("terminal").is_none());
        assert!(instant_answer("5").is_none());
        assert!(instant_answer("report to send").is_none());
        assert!(instant_answer("").is_none());
        assert!(instant_answer(&"9".repeat(300)).is_none());
    }

    #[test]
    fn currency_needs_live_data_never_baked_rate() {
        assert!(matches!(
            instant_outcome("100 usd to eur"),
            InstantOutcome::NeedsLiveData { .. }
        ));
        assert!(instant_answer("100 dollars to rupees").is_none());
        // A file named with one currency word is plain search.
        assert_eq!(instant_outcome("dollar report"), InstantOutcome::NotInstant);
    }

    #[test]
    fn percent_shapes() {
        assert_eq!(ans("15% of 240").answer, "36");
        assert_eq!(ans("15 percent of 240").answer, "36");
        assert_eq!(ans("240 plus 15%").answer, "276");
        assert_eq!(ans("240 minus 15%").answer, "204");
        assert_eq!(ans("240 + 15%").answer, "276");
        // Plain addition stays with the calculator.
        assert!(instant_answer("240 + 15").is_none());
    }

    #[test]
    fn calendar_arithmetic() {
        let a = ans("days between 2026-01-01 and 2026-12-18");
        assert_eq!(a.answer, "351 days");
        assert!(a.note.contains("Thursday")); // 2026-01-01
        assert_eq!(ans("2026-12-18 + 30 days").copy_text, "2027-01-17");
        assert_eq!(ans("2026-12-18 - 2 weeks").copy_text, "2026-12-04");
        assert_eq!(ans("2024-02-28 + 1 days").copy_text, "2024-02-29");
        assert_eq!(ans("2023-02-28 + 1 days").copy_text, "2023-03-01");
        assert_eq!(ans("2000-02-28 + 1 days").copy_text, "2000-02-29");
        assert_eq!(ans("1900-02-28 + 1 days").copy_text, "1900-03-01");
        assert!(instant_answer("2026-02-30 + 1 days").is_none());
        assert!(instant_answer("2026-13-01 + 1 days").is_none());
    }

    #[test]
    fn civil_round_trip() {
        for days in [-719_162, -1, 0, 1, 20_000, 100_000, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days, "day {days}");
        }
        assert_eq!(weekday(0), "Thursday");
    }

    #[test]
    fn numeral_bases() {
        assert_eq!(ans("255 in hex").answer, "0xFF");
        assert_eq!(ans("0xff in decimal").answer, "255");
        assert_eq!(ans("1010 binary to decimal").answer, "10");
        assert_eq!(ans("0o17 to hex").answer, "0xF");
        assert_eq!(ans("10 to binary").answer, "0b1010");
        assert!(instant_answer("102 binary to decimal").is_none());
        assert!(instant_answer("zz in hex").is_none());
    }

    #[test]
    fn hostile_input_never_panics() {
        for q in [
            "999999999999999999999 km to m",
            "1e999 km to m",
            "- km to m",
            "km to m",
            "5 km to",
            "to km",
            "% of",
            "2026-12-18 + 999999999 days",
            "0x in decimal",
        ] {
            let _ = instant_outcome(q);
        }
        assert!(instant_answer("1e999 km to m").is_none());
    }
}
