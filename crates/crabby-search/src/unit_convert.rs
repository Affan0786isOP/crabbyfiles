//! Unit-conversion quick answers for the search overlay:
//! `5 km in miles`, `100 f to c`, `2.5 hours in minutes`,
//! `1 GiB in MB`, `72 mph to kmh`.
//!
//! What existed before: the arithmetic evaluator
//! ([`crate::calc`]), which explicitly owns no units. This is
//! the sibling quick-answer path. The full Crabby Calculator
//! owns richer conversion UI; the overlay needs one-line
//! answers with zero ambiguity.
//!
//! Honesty rules:
//! - No currency: exchange rates need a network source and a
//!   timestamp, so currency queries return `None` here instead
//!   of a stale fabricated rate.
//! - Decimal (KB/MB/GB, 1000-based) and binary (KiB/MiB/GiB,
//!   1024-based) data units are distinct and labelled as such;
//!   bare `kb` is treated as kilobytes and the answer says so.
//! - Temperature is affine, not a ratio; it is handled
//!   explicitly, never through the factor table.
//! - A query only converts when it parses completely as
//!   `<number> <unit> (in|to|as) <unit>` with both units in the
//!   same dimension. Anything else is ordinary search text and
//!   returns `None`, so file/app search is never hijacked.
//! - Hostile-input bounds mirror [`crate::calc`]: bounded
//!   length, finite numbers only, no control characters.

/// Longest query considered; longer is search text.
pub const MAX_QUERY_CHARS: usize = 128;

/// Physical dimension a unit belongs to. Conversion is only
/// defined inside one dimension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dimension {
    Length,
    Mass,
    Volume,
    Time,
    Temperature,
    Data,
    Speed,
    Area,
    Energy,
    Pressure,
}

impl Dimension {
    pub fn label(self) -> &'static str {
        match self {
            Dimension::Length => "length",
            Dimension::Mass => "mass",
            Dimension::Volume => "volume",
            Dimension::Time => "time",
            Dimension::Temperature => "temperature",
            Dimension::Data => "data",
            Dimension::Speed => "speed",
            Dimension::Area => "area",
            Dimension::Energy => "energy",
            Dimension::Pressure => "pressure",
        }
    }
}

/// One unit: canonical symbol, display name, dimension, and the
/// factor to the dimension's base unit (metre, kilogram, litre,
/// second, byte, metre/second, square metre, joule, pascal).
/// Temperature units carry factor 1.0 and are converted through
/// Celsius explicitly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Unit {
    pub symbol: &'static str,
    pub name: &'static str,
    pub dimension: Dimension,
    pub to_base: f64,
}

const fn u(symbol: &'static str, name: &'static str, dimension: Dimension, to_base: f64) -> Unit {
    Unit {
        symbol,
        name,
        dimension,
        to_base,
    }
}

use Dimension as D;

/// The unit table. Aliases resolve through [`ALIASES`] to a
/// symbol here; keep symbols unique.
pub const UNITS: &[Unit] = &[
    // Length, base metre.
    u("mm", "millimetres", D::Length, 0.001),
    u("cm", "centimetres", D::Length, 0.01),
    u("m", "metres", D::Length, 1.0),
    u("km", "kilometres", D::Length, 1_000.0),
    u("in", "inches", D::Length, 0.0254),
    u("ft", "feet", D::Length, 0.3048),
    u("yd", "yards", D::Length, 0.9144),
    u("mi", "miles", D::Length, 1_609.344),
    u("nmi", "nautical miles", D::Length, 1_852.0),
    // Mass, base kilogram.
    u("mg", "milligrams", D::Mass, 0.000_001),
    u("g", "grams", D::Mass, 0.001),
    u("kg", "kilograms", D::Mass, 1.0),
    u("t", "tonnes", D::Mass, 1_000.0),
    u("oz", "ounces", D::Mass, 0.028_349_523_125),
    u("lb", "pounds", D::Mass, 0.453_592_37),
    u("st", "stone", D::Mass, 6.350_293_18),
    // Volume, base litre.
    u("ml", "millilitres", D::Volume, 0.001),
    u("l", "litres", D::Volume, 1.0),
    u("tsp", "teaspoons", D::Volume, 0.004_928_921_593_75),
    u("tbsp", "tablespoons", D::Volume, 0.014_786_764_781_25),
    u("cup", "cups", D::Volume, 0.236_588_236_5),
    u("floz", "fluid ounces", D::Volume, 0.029_573_529_562_5),
    u("gal", "US gallons", D::Volume, 3.785_411_784),
    u("galuk", "imperial gallons", D::Volume, 4.546_09),
    // Time, base second.
    u("ms", "milliseconds", D::Time, 0.001),
    u("s", "seconds", D::Time, 1.0),
    u("min", "minutes", D::Time, 60.0),
    u("h", "hours", D::Time, 3_600.0),
    u("day", "days", D::Time, 86_400.0),
    u("week", "weeks", D::Time, 604_800.0),
    u("year", "years (365.25 days)", D::Time, 31_557_600.0),
    // Temperature, affine through Celsius.
    u("c", "degrees Celsius", D::Temperature, 1.0),
    u("f", "degrees Fahrenheit", D::Temperature, 1.0),
    u("k", "kelvin", D::Temperature, 1.0),
    // Data, base byte. Decimal and binary are distinct units.
    u("b", "bytes", D::Data, 1.0),
    u("bit", "bits", D::Data, 0.125),
    u("kb", "kilobytes (decimal)", D::Data, 1_000.0),
    u("mb", "megabytes (decimal)", D::Data, 1_000_000.0),
    u("gb", "gigabytes (decimal)", D::Data, 1_000_000_000.0),
    u("tb", "terabytes (decimal)", D::Data, 1_000_000_000_000.0),
    u("kib", "kibibytes (binary)", D::Data, 1_024.0),
    u("mib", "mebibytes (binary)", D::Data, 1_048_576.0),
    u("gib", "gibibytes (binary)", D::Data, 1_073_741_824.0),
    u("tib", "tebibytes (binary)", D::Data, 1_099_511_627_776.0),
    // Speed, base metre/second.
    u("mps", "metres per second", D::Speed, 1.0),
    u("kmh", "kilometres per hour", D::Speed, 1.0 / 3.6),
    u("mph", "miles per hour", D::Speed, 0.447_04),
    u("kn", "knots", D::Speed, 1_852.0 / 3_600.0),
    u("fps", "feet per second", D::Speed, 0.3048),
    // Area, base square metre.
    u("m2", "square metres", D::Area, 1.0),
    u("km2", "square kilometres", D::Area, 1_000_000.0),
    u("ha", "hectares", D::Area, 10_000.0),
    u("acre", "acres", D::Area, 4_046.856_422_4),
    u("ft2", "square feet", D::Area, 0.092_903_04),
    u("mi2", "square miles", D::Area, 2_589_988.110_336),
    // Energy, base joule.
    u("j", "joules", D::Energy, 1.0),
    u("kj", "kilojoules", D::Energy, 1_000.0),
    u("cal", "calories", D::Energy, 4.184),
    u("kcal", "kilocalories", D::Energy, 4_184.0),
    u("wh", "watt-hours", D::Energy, 3_600.0),
    u("kwh", "kilowatt-hours", D::Energy, 3_600_000.0),
    // Pressure, base pascal.
    u("pa", "pascals", D::Pressure, 1.0),
    u("kpa", "kilopascals", D::Pressure, 1_000.0),
    u("bar", "bar", D::Pressure, 100_000.0),
    u("atm", "atmospheres", D::Pressure, 101_325.0),
    u(
        "psi",
        "pounds per square inch",
        D::Pressure,
        6_894.757_293_168,
    ),
    u(
        "mmhg",
        "millimetres of mercury",
        D::Pressure,
        133.322_387_415,
    ),
];

/// Spelling aliases -> canonical symbol. Lowercase, no spaces;
/// multi-word input is normalised by removing spaces and the
/// degree sign before lookup (`"km / h"`, `"°F"`, `"sq ft"`).
const ALIASES: &[(&str, &str)] = &[
    ("millimetre", "mm"),
    ("millimetres", "mm"),
    ("millimeter", "mm"),
    ("millimeters", "mm"),
    ("centimetre", "cm"),
    ("centimetres", "cm"),
    ("centimeter", "cm"),
    ("centimeters", "cm"),
    ("metre", "m"),
    ("metres", "m"),
    ("meter", "m"),
    ("meters", "m"),
    ("kilometre", "km"),
    ("kilometres", "km"),
    ("kilometer", "km"),
    ("kilometers", "km"),
    ("inch", "in"),
    ("inches", "in"),
    ("foot", "ft"),
    ("feet", "ft"),
    ("yard", "yd"),
    ("yards", "yd"),
    ("mile", "mi"),
    ("miles", "mi"),
    ("milligram", "mg"),
    ("milligrams", "mg"),
    ("gram", "g"),
    ("grams", "g"),
    ("kilogram", "kg"),
    ("kilograms", "kg"),
    ("tonne", "t"),
    ("tonnes", "t"),
    ("ton", "t"),
    ("tons", "t"),
    ("ounce", "oz"),
    ("ounces", "oz"),
    ("pound", "lb"),
    ("pounds", "lb"),
    ("lbs", "lb"),
    ("millilitre", "ml"),
    ("millilitres", "ml"),
    ("milliliter", "ml"),
    ("milliliters", "ml"),
    ("litre", "l"),
    ("litres", "l"),
    ("liter", "l"),
    ("liters", "l"),
    ("teaspoon", "tsp"),
    ("teaspoons", "tsp"),
    ("tablespoon", "tbsp"),
    ("tablespoons", "tbsp"),
    ("cups", "cup"),
    ("gallon", "gal"),
    ("gallons", "gal"),
    ("millisecond", "ms"),
    ("milliseconds", "ms"),
    ("second", "s"),
    ("seconds", "s"),
    ("sec", "s"),
    ("secs", "s"),
    ("minute", "min"),
    ("minutes", "min"),
    ("mins", "min"),
    ("hour", "h"),
    ("hours", "h"),
    ("hr", "h"),
    ("hrs", "h"),
    ("days", "day"),
    ("weeks", "week"),
    ("years", "year"),
    ("yr", "year"),
    ("yrs", "year"),
    ("celsius", "c"),
    ("centigrade", "c"),
    ("fahrenheit", "f"),
    ("kelvin", "k"),
    ("byte", "b"),
    ("bytes", "b"),
    ("bits", "bit"),
    ("kilobyte", "kb"),
    ("kilobytes", "kb"),
    ("megabyte", "mb"),
    ("megabytes", "mb"),
    ("gigabyte", "gb"),
    ("gigabytes", "gb"),
    ("terabyte", "tb"),
    ("terabytes", "tb"),
    ("kibibyte", "kib"),
    ("kibibytes", "kib"),
    ("mebibyte", "mib"),
    ("mebibytes", "mib"),
    ("gibibyte", "gib"),
    ("gibibytes", "gib"),
    ("tebibyte", "tib"),
    ("tebibytes", "tib"),
    ("km/h", "kmh"),
    ("kph", "kmh"),
    ("m/s", "mps"),
    ("knot", "kn"),
    ("knots", "kn"),
    ("ft/s", "fps"),
    ("hectare", "ha"),
    ("hectares", "ha"),
    ("acres", "acre"),
    ("sqm", "m2"),
    ("sqft", "ft2"),
    ("sqmi", "mi2"),
    ("sqkm", "km2"),
    ("joule", "j"),
    ("joules", "j"),
    ("kilojoule", "kj"),
    ("kilojoules", "kj"),
    ("calorie", "cal"),
    ("calories", "cal"),
    ("kilocalorie", "kcal"),
    ("kilocalories", "kcal"),
    ("pascal", "pa"),
    ("pascals", "pa"),
    ("kilopascal", "kpa"),
    ("kilopascals", "kpa"),
    ("atmosphere", "atm"),
    ("atmospheres", "atm"),
];

fn normalize_unit(raw: &str) -> String {
    raw.trim()
        .strip_prefix('°')
        .unwrap_or(raw.trim())
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
}

/// Resolve a unit spelling (symbol or alias, any case, optional
/// degree sign / spaces) to its table entry.
pub fn lookup_unit(raw: &str) -> Option<&'static Unit> {
    let key = normalize_unit(raw);
    if key.is_empty() {
        return None;
    }
    if let Some(unit) = UNITS.iter().find(|unit| unit.symbol == key) {
        return Some(unit);
    }
    let symbol = ALIASES.iter().find(|(a, _)| *a == key).map(|(_, s)| *s)?;
    UNITS.iter().find(|unit| unit.symbol == symbol)
}

fn to_celsius(value: f64, from: &Unit) -> f64 {
    match from.symbol {
        "f" => (value - 32.0) * 5.0 / 9.0,
        "k" => value - 273.15,
        _ => value,
    }
}

fn from_celsius(celsius: f64, to: &Unit) -> f64 {
    match to.symbol {
        "f" => celsius * 9.0 / 5.0 + 32.0,
        "k" => celsius + 273.15,
        _ => celsius,
    }
}

/// Convert a value between two units of one dimension.
/// `None` for cross-dimension or non-finite input/result.
pub fn convert(value: f64, from: &Unit, to: &Unit) -> Option<f64> {
    if !value.is_finite() || from.dimension != to.dimension {
        return None;
    }
    let out = if from.dimension == Dimension::Temperature {
        let celsius = to_celsius(value, from);
        // Below absolute zero is not a temperature, however
        // cleanly the affine arithmetic comes out.
        if celsius < -273.15 - 1e-9 {
            return None;
        }
        from_celsius(celsius, to)
    } else {
        value * from.to_base / to.to_base
    };
    if out.is_finite() {
        Some(out)
    } else {
        None
    }
}

/// A parsed, answered conversion query.
#[derive(Clone, Debug, PartialEq)]
pub struct Conversion {
    pub value: f64,
    pub from: &'static Unit,
    pub result: f64,
    pub to: &'static Unit,
}

impl Conversion {
    /// One-line answer: `5 km = 3.10686 mi`. Temperature gets
    /// the degree sign; data units keep their decimal/binary
    /// label in the long form below.
    pub fn answer_line(&self) -> String {
        format!(
            "{} {} = {} {}",
            format_number(self.value),
            display_symbol(self.from),
            format_number(self.result),
            display_symbol(self.to)
        )
    }

    /// Long form naming both units fully, so decimal-vs-binary
    /// and US-vs-imperial choices are never hidden:
    /// `5 kilometres = 3.10686 miles`.
    pub fn answer_long(&self) -> String {
        format!(
            "{} {} = {} {}",
            format_number(self.value),
            self.from.name,
            format_number(self.result),
            self.to.name
        )
    }
}

/// Parse a leading number: plain, grouped (`1,000`), fraction
/// (`1/2`, `3/4`), or scientific (`1.5e3`, `2E-2`). Finite only;
/// a zero denominator or malformed exponent is `None`, never a
/// guessed value.
fn valid_grouped(text: &str) -> bool {
    // Thousands separators must group by thousands in the
    // integer part only: '1,2' is not silently 12 (calc parity).
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    let (int_part, frac) = match unsigned.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (unsigned, None),
    };
    if frac.is_some_and(|f| f.contains(',')) {
        return false;
    }
    if !int_part.contains(',') {
        return !text.ends_with(',');
    }
    let mut groups = int_part.split(',');
    let first = groups.next().unwrap_or("");
    !first.is_empty()
        && first.len() <= 3
        && first.bytes().all(|b| b.is_ascii_digit())
        && groups.all(|g| g.len() == 3 && g.bytes().all(|b| b.is_ascii_digit()))
}

pub fn parse_number(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    // Each side of a fraction is grouped independently.
    if raw.split('/').any(|side| !valid_grouped(side.trim())) {
        return None;
    }
    let text = raw.replace(',', "");
    if text.is_empty() || text.chars().count() > 40 {
        return None;
    }
    let value = if let Some((num, den)) = text.split_once('/') {
        if den.contains('/') {
            return None;
        }
        let n: f64 = num.parse().ok()?;
        let d: f64 = den.parse().ok()?;
        if d == 0.0 {
            return None;
        }
        n / d
    } else {
        text.parse::<f64>().ok()?
    };
    value.is_finite().then_some(value)
}

impl Conversion {
    /// Text Enter copies: result with its unit, so a pasted
    /// answer is never a bare ambiguous number.
    pub fn copy_text(&self) -> String {
        format!("{} {}", format_number(self.result), display_symbol(self.to))
    }

    /// The reverse conversion (`3.10686 mi = 5 km`), for the
    /// preview pane. Temperature round-trips through Celsius.
    pub fn inverse(&self) -> Option<Conversion> {
        Some(Conversion {
            value: self.result,
            from: self.to,
            result: convert(self.result, self.to, self.from)?,
            to: self.from,
        })
    }

    /// How the answer was derived, honestly: a ratio for
    /// linear dimensions, the affine rule for temperature.
    pub fn factor_line(&self) -> String {
        if self.from.dimension == Dimension::Temperature {
            return "Temperature converts through Celsius (affine, not a ratio).".into();
        }
        let per = self.from.to_base / self.to.to_base;
        format!(
            "1 {} = {} {}",
            display_symbol(self.from),
            format_number(per),
            display_symbol(self.to)
        )
    }

    /// Same value in other units of the dimension (preview
    /// context), excluding the two already shown, capped.
    /// Order follows the unit table (small to large).
    pub fn related(&self, cap: usize) -> Vec<Conversion> {
        UNITS
            .iter()
            .filter(|u| {
                u.dimension == self.from.dimension
                    && u.symbol != self.from.symbol
                    && u.symbol != self.to.symbol
            })
            .filter_map(|u| {
                convert(self.value, self.from, u).map(|result| Conversion {
                    value: self.value,
                    from: self.from,
                    result,
                    to: u,
                })
            })
            .take(cap.min(8))
            .collect()
    }
}

pub fn display_symbol(unit: &Unit) -> String {
    if unit.dimension == Dimension::Temperature && unit.symbol != "k" {
        format!("°{}", unit.symbol.to_uppercase())
    } else if unit.dimension == Dimension::Data {
        // Conventional casing: KB/MB vs KiB/MiB stays readable.
        match unit.symbol {
            "kb" => "KB".into(),
            "mb" => "MB".into(),
            "gb" => "GB".into(),
            "tb" => "TB".into(),
            "kib" => "KiB".into(),
            "mib" => "MiB".into(),
            "gib" => "GiB".into(),
            "tib" => "TiB".into(),
            other => other.to_string(),
        }
    } else {
        unit.symbol.to_string()
    }
}

/// Format with up to 6 significant decimals, trailing zeros
/// trimmed, thousands grouped in the integer part. Very small
/// or large magnitudes fall back to scientific notation rather
/// than a wall of zeros.
pub fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return "unknown".to_string();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    let abs = value.abs();
    if !(0.000_001..1e15).contains(&abs) {
        let s = format!("{value:.6e}");
        // Trim trailing zeros in the mantissa.
        if let Some((mantissa, exp)) = s.split_once('e') {
            let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
            return format!("{mantissa}e{exp}");
        }
        return s;
    }
    // Choose decimals so ~6 significant figures survive.
    let decimals = if abs >= 1000.0 {
        2
    } else if abs >= 100.0 {
        3
    } else if abs >= 1.0 {
        5
    } else {
        6
    };
    let raw = format!("{value:.decimals$}");
    let raw = raw.trim_end_matches('0').trim_end_matches('.').to_string();
    group_thousands(&raw)
}

fn group_thousands(raw: &str) -> String {
    let (sign, rest) = match raw.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", raw),
    };
    let (int_part, frac_part) = match rest.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (rest, None),
    };
    let mut grouped = String::new();
    for (i, ch) in int_part.chars().enumerate() {
        if i > 0 && (int_part.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    match frac_part {
        Some(f) => format!("{sign}{grouped}.{f}"),
        None => format!("{sign}{grouped}"),
    }
}

/// Parse and answer a conversion query, or `None` when the
/// text is not exactly a conversion (ordinary search text,
/// currency, cross-dimension, malformed number).
///
/// Accepted shapes (case-insensitive):
/// - `5 km in miles`, `5km to mi`, `5 km as miles`
/// - `100 °F in °C`, `-40 c to f`
/// - `1,000 m in km` (grouped thousands), `2.5 hours in minutes`
/// - optional leading `convert` / `=` like the calc path
pub fn parse_conversion(raw: &str) -> Option<Conversion> {
    if raw.chars().count() > MAX_QUERY_CHARS {
        return None;
    }
    if raw.chars().any(|c| c.is_control() && c != '\t') {
        return None;
    }
    let mut text = raw.trim().strip_prefix('=').unwrap_or(raw.trim()).trim();
    if text.starts_with('=') {
        return None;
    }
    if let Some(rest) = strip_word_prefix(text, "convert") {
        text = rest.trim();
    }
    // Split on the connector word. The left side must end with
    // a unit, the right side must be exactly a unit.
    // ASCII-only lowering keeps byte indices aligned with
    // `text` (Unicode lowering can change byte length).
    let lower = text.to_ascii_lowercase();
    let (left, right) = [" in ", " to ", " as ", "->", "=>"]
        .iter()
        .find_map(|conn| {
            lower
                .find(conn)
                .map(|idx| (&text[..idx], &text[idx + conn.len()..]))
        })?;
    let to = lookup_unit(right.trim())?;
    // Left: leading number, then the from-unit (which may be
    // attached: "5km", or spaced: "5 km", or degree: "100 °F").
    let left = left.trim();
    let num_end = left
        .char_indices()
        .take_while(|(i, c)| {
            c.is_ascii_digit()
                || *c == '.'
                || *c == ','
                || *c == '/'
                || *c == 'e'
                || *c == 'E'
                || ((*i > 0) && (*c == '-' || *c == '+'))
                || (*i == 0 && (*c == '-' || *c == '+'))
        })
        .map(|(i, c)| i + c.len_utf8())
        .last()?;
    let (num_text, unit_text) = left.split_at(num_end);
    // The scan may have absorbed a unit's leading 'e' (no unit
    // starts with e today, but stay safe): if the number does
    // not parse, retry without a trailing e/E/sign.
    let (value, unit_text) = match parse_number(num_text) {
        Some(v) => (v, unit_text),
        None => {
            let trimmed = num_text.trim_end_matches(['e', 'E', '+', '-']);
            let extra = &num_text[trimmed.len()..];
            (parse_number(trimmed)?, {
                // leak-free: rebuild via a thread-local is overkill;
                // unit_text is re-sliced below from `left`.
                let _ = extra;
                &left[trimmed.len()..]
            })
        }
    };
    let from = lookup_unit(unit_text.trim())?;
    let result = convert(value, from, to)?;
    Some(Conversion {
        value,
        from,
        result,
        to,
    })
}

fn strip_word_prefix<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let head = text.get(..word.len())?;
    if head.eq_ignore_ascii_case(word)
        && text[word.len()..].starts_with(|c: char| c.is_whitespace())
    {
        Some(&text[word.len()..])
    } else {
        None
    }
}

/// True when the overlay should offer this as a quick answer.
/// Same test as parsing; kept as a named predicate mirroring
/// [`crate::calc::looks_like_math`].
pub fn looks_like_conversion(query: &str) -> bool {
    parse_conversion(query).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(q: &str) -> Conversion {
        parse_conversion(q).unwrap_or_else(|| panic!("no conversion for {q:?}"))
    }

    fn approx(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6 * b.abs().max(1.0), "{a} != {b}");
    }

    #[test]
    fn length_mass_volume_time() {
        approx(conv("5 km in miles").result, 3.106_855_961_186_669_7);
        approx(conv("100 cm to m").result, 1.0);
        approx(conv("1 lb in kg").result, 0.453_592_37);
        approx(conv("2.5 hours in minutes").result, 150.0);
        approx(conv("1 gal in litres").result, 3.785_411_784);
        approx(conv("3 tsp to tbsp").result, 1.0);
        assert_eq!(conv("5 km in miles").answer_line(), "5 km = 3.10686 mi");
    }

    #[test]
    fn attached_units_grouping_and_prefixes() {
        approx(conv("5km to mi").result, 3.106_855_961_186_669_7);
        approx(conv("1,000 m in km").result, 1.0);
        approx(conv("convert 60 mph to kmh").result, 96.560_64);
        approx(conv("= 72 mph -> kmh").result, 115.872_768);
        approx(conv("10 km/h in m/s").result, 2.777_777_777_8);
    }

    #[test]
    fn temperature_is_affine() {
        approx(conv("100 f to c").result, 37.777_777_777_8);
        approx(conv("0 c in f").result, 32.0);
        approx(conv("-40 c to f").result, -40.0);
        approx(conv("273.15 k in c").result, 0.0);
        assert_eq!(conv("100 °F in °C").answer_line(), "100 °F = 37.77778 °C");
    }

    #[test]
    fn data_decimal_vs_binary_is_explicit() {
        approx(conv("1 gib in mb").result, 1073.741_824);
        approx(conv("1 gb in gib").result, 0.931_322_574_615_478_5);
        approx(conv("8 bit in b").result, 1.0);
        let c = conv("1 GiB in MB");
        assert_eq!(c.answer_line(), "1 GiB = 1,073.74 MB");
        assert!(c.answer_long().contains("gibibytes (binary)"));
        assert!(c.answer_long().contains("megabytes (decimal)"));
    }

    #[test]
    fn speed_area_energy_pressure() {
        approx(conv("60 mph in kmh").result, 96.560_64);
        approx(conv("1 acre in m2").result, 4_046.856_422_4);
        approx(conv("1 kwh in j").result, 3_600_000.0);
        approx(conv("1 atm in kpa").result, 101.325);
        approx(conv("1000 kcal to kj").result, 4_184.0);
    }

    #[test]
    fn non_conversions_stay_search_text() {
        for q in [
            "5 km",               // no target
            "km in miles",        // no number
            "5 km in kg",         // cross-dimension
            "5 dollars in euros", // currency: never fabricated
            "5 usd in eur",
            "hello in world",
            "files in downloads",
            "5 blargs in km", // unknown unit
            "5 km in blargs",
            "in miles",
            "",
            "5.5.5 km in mi",
        ] {
            assert!(parse_conversion(q).is_none(), "{q:?} must not convert");
            assert!(!looks_like_conversion(q));
        }
    }

    #[test]
    fn bounds_and_hostile_input() {
        let long = format!("5 {} in km", "x".repeat(200));
        assert!(parse_conversion(&long).is_none());
        assert!(parse_conversion("5 km\u{7} in mi").is_none());
        assert!(convert(
            f64::NAN,
            lookup_unit("km").unwrap(),
            lookup_unit("mi").unwrap()
        )
        .is_none());
        assert!(convert(
            1e308,
            lookup_unit("km").unwrap(),
            lookup_unit("mm").unwrap()
        )
        .is_none());
    }

    #[test]
    fn lookup_aliases_and_case() {
        assert_eq!(lookup_unit("Kilometres").unwrap().symbol, "km");
        assert_eq!(lookup_unit("°F").unwrap().symbol, "f");
        assert_eq!(lookup_unit(" km / h ").unwrap().symbol, "kmh");
        assert_eq!(lookup_unit("LBS").unwrap().symbol, "lb");
        assert!(lookup_unit("").is_none());
        assert!(lookup_unit("parsecs").is_none());
        // Table integrity: symbols unique, factors positive.
        let mut symbols: Vec<&str> = UNITS.iter().map(|u| u.symbol).collect();
        symbols.sort_unstable();
        symbols.dedup();
        assert_eq!(symbols.len(), UNITS.len());
        assert!(UNITS.iter().all(|u| u.to_base > 0.0));
        // Every alias resolves.
        for (alias, _) in ALIASES {
            assert!(lookup_unit(alias).is_some(), "alias {alias}");
        }
    }

    #[test]
    fn number_formatting() {
        assert_eq!(format_number(0.0), "0");
        assert_eq!(format_number(150.0), "150");
        assert_eq!(format_number(3.106_855_96), "3.10686");
        assert_eq!(format_number(1073.741_824), "1,073.74");
        assert_eq!(format_number(-1234567.5), "-1,234,567.5");
        assert_eq!(format_number(0.000_001_5), "0.000002");
        assert_eq!(format_number(1.5e-9), "1.5e-9");
        assert_eq!(format_number(f64::INFINITY), "unknown");
    }

    #[test]
    fn round_trip_identity() {
        for unit in UNITS {
            let back = convert(42.0, unit, unit).unwrap();
            approx(back, 42.0);
        }
        // There and back again.
        let km = lookup_unit("km").unwrap();
        let mi = lookup_unit("mi").unwrap();
        approx(convert(convert(7.0, km, mi).unwrap(), mi, km).unwrap(), 7.0);
    }
    #[test]
    fn fractions_and_scientific_notation() {
        approx(conv("1/2 inch in mm").result, 12.7);
        approx(conv("3/4 cup in ml").result, 177.441_177_375);
        approx(conv("1.5e3 m in km").result, 1.5);
        approx(conv("2E-2 kg in g").result, 20.0);
        assert!(parse_conversion("1/0 inch in mm").is_none());
        assert!(parse_conversion("1/2/3 inch in mm").is_none());
        assert_eq!(parse_number("1,000.5"), Some(1000.5));
        assert_eq!(parse_number(""), None);
        assert_eq!(parse_number("inf"), None);
    }

    #[test]
    fn inverse_factor_related_and_copy() {
        let c = conv("5 km in miles");
        assert_eq!(c.copy_text(), "3.10686 mi");
        let inv = c.inverse().unwrap();
        approx(inv.result, 5.0);
        assert!(c.factor_line().starts_with("1 km = 0.621371 mi"));
        let rel = c.related(3);
        assert_eq!(rel.len(), 3);
        assert!(rel.iter().all(|r| r.to.dimension == Dimension::Length));
        assert!(rel
            .iter()
            .all(|r| r.to.symbol != "km" && r.to.symbol != "mi"));
        let t = conv("100 f to c");
        assert!(t.factor_line().contains("Celsius"));
        approx(t.inverse().unwrap().result, 100.0);
        assert_eq!(conv("1 GiB in MB").copy_text(), "1,073.74 MB");
    }
}

#[cfg(test)]
mod proof65_tests {
    use super::*;
    #[test]
    fn proof65_unit_grouping_absolute_zero_and_unicode_connector() {
        for q in [
            "1,2 km in m",
            ",5 km in m",
            "5, km in m",
            "1,,000 km in m",
            "1,000.5,0 km in m",
        ] {
            assert!(parse_conversion(q).is_none(), "{q}");
        }
        assert_eq!(parse_number("1,2"), None);
        assert_eq!(parse_number("1,000.5"), Some(1000.5));
        for q in ["-500 c in f", "-1 k in c", "-459.68 f in c", "==5 km in m"] {
            assert!(parse_conversion(q).is_none(), "{q}");
        }
        assert!(parse_conversion("-273.15 c in k").is_some());
        // Lowercasing İ changes byte length; connector indices
        // must stay aligned with the original text (no panic).
        assert!(parse_conversion("İ 5 km in mi").is_none());
        assert!(lookup_unit("°°F").is_none());
    }
}
