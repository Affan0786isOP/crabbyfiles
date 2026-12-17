//! Unit conversion and programmer-mode integer math.
//!
//! Linear categories convert through a base unit factor.
//! Temperature is affine (offset + scale) and handled specially.
//! There is deliberately no currency category: live exchange
//! rates need a network service, and inventing rates would be
//! dishonest. The UI labels that limit.

#[derive(Clone, Copy, Debug)]
pub struct Unit {
    pub name: &'static str,
    pub symbol: &'static str,
    /// Multiplier to the category base unit (unused for temperature).
    pub to_base: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Category {
    pub name: &'static str,
    pub units: &'static [Unit],
}

const fn u(name: &'static str, symbol: &'static str, to_base: f64) -> Unit {
    Unit {
        name,
        symbol,
        to_base,
    }
}

pub const CATEGORIES: &[Category] = &[
    Category {
        name: "Length",
        units: &[
            u("Millimetre", "mm", 0.001),
            u("Centimetre", "cm", 0.01),
            u("Metre", "m", 1.0),
            u("Kilometre", "km", 1000.0),
            u("Inch", "in", 0.0254),
            u("Foot", "ft", 0.3048),
            u("Yard", "yd", 0.9144),
            u("Mile", "mi", 1609.344),
            u("Nautical mile", "nmi", 1852.0),
        ],
    },
    Category {
        name: "Mass",
        units: &[
            u("Milligram", "mg", 0.000_001),
            u("Gram", "g", 0.001),
            u("Kilogram", "kg", 1.0),
            u("Tonne", "t", 1000.0),
            u("Ounce", "oz", 0.028_349_523_125),
            u("Pound", "lb", 0.453_592_37),
            u("Stone", "st", 6.350_293_18),
        ],
    },
    Category {
        name: "Temperature",
        units: &[
            u("Celsius", "°C", 1.0),
            u("Fahrenheit", "°F", 1.0),
            u("Kelvin", "K", 1.0),
        ],
    },
    Category {
        name: "Area",
        units: &[
            u("Square metre", "m²", 1.0),
            u("Square kilometre", "km²", 1_000_000.0),
            u("Hectare", "ha", 10_000.0),
            u("Acre", "ac", 4046.856_422_4),
            u("Square foot", "ft²", 0.092_903_04),
            u("Square mile", "mi²", 2_589_988.110_336),
        ],
    },
    Category {
        name: "Volume",
        units: &[
            u("Millilitre", "ml", 0.001),
            u("Litre", "l", 1.0),
            u("Cubic metre", "m³", 1000.0),
            u("US gallon", "gal", 3.785_411_784),
            u("US fluid ounce", "fl oz", 0.029_573_529_562_5),
            u("Imperial gallon", "imp gal", 4.546_09),
        ],
    },
    Category {
        name: "Speed",
        units: &[
            u("Metre / second", "m/s", 1.0),
            u("Kilometre / hour", "km/h", 1.0 / 3.6),
            u("Mile / hour", "mph", 0.447_04),
            u("Knot", "kn", 1852.0 / 3600.0),
            u("Foot / second", "ft/s", 0.3048),
        ],
    },
    Category {
        name: "Data",
        units: &[
            u("Bit", "bit", 0.125),
            u("Byte", "B", 1.0),
            u("Kilobyte", "KB", 1_000.0),
            u("Megabyte", "MB", 1_000_000.0),
            u("Gigabyte", "GB", 1_000_000_000.0),
            u("Terabyte", "TB", 1_000_000_000_000.0),
            u("Kibibyte", "KiB", 1024.0),
            u("Mebibyte", "MiB", 1_048_576.0),
            u("Gibibyte", "GiB", 1_073_741_824.0),
        ],
    },
    Category {
        name: "Time",
        units: &[
            u("Millisecond", "ms", 0.001),
            u("Second", "s", 1.0),
            u("Minute", "min", 60.0),
            u("Hour", "h", 3600.0),
            u("Day", "d", 86_400.0),
            u("Week", "wk", 604_800.0),
            u("Year (365.25 d)", "yr", 31_557_600.0),
        ],
    },
    Category {
        name: "Energy",
        units: &[
            u("Joule", "J", 1.0),
            u("Kilojoule", "kJ", 1000.0),
            u("Calorie", "cal", 4.184),
            u("Kilocalorie", "kcal", 4184.0),
            u("Watt-hour", "Wh", 3600.0),
            u("Kilowatt-hour", "kWh", 3_600_000.0),
        ],
    },
    Category {
        name: "Pressure",
        units: &[
            u("Pascal", "Pa", 1.0),
            u("Kilopascal", "kPa", 1000.0),
            u("Bar", "bar", 100_000.0),
            u("Atmosphere", "atm", 101_325.0),
            u("Pounds / sq inch", "psi", 6894.757_293_168),
            u("Millimetre of mercury", "mmHg", 133.322_387_415),
        ],
    },
    Category {
        name: "Power",
        units: &[
            u("Watt", "W", 1.0),
            u("Kilowatt", "kW", 1000.0),
            u("Horsepower", "hp", 745.699_872),
            u("BTU / hour", "BTU/h", 0.293_071_07),
        ],
    },
    Category {
        name: "Force",
        units: &[
            u("Newton", "N", 1.0),
            u("Kilonewton", "kN", 1000.0),
            u("Pound-force", "lbf", 4.448_221_615_260_5),
            u("Kilogram-force", "kgf", 9.806_65),
        ],
    },
    Category {
        name: "Angle",
        units: &[
            u("Degree", "deg", 1.0),
            u("Radian", "rad", 57.295_779_513_082_32),
            u("Gradian", "grad", 0.9),
            u("Turn", "turn", 360.0),
            u("Arcminute", "arcmin", 1.0 / 60.0),
            u("Arcsecond", "arcsec", 1.0 / 3600.0),
        ],
    },
    Category {
        name: "Frequency",
        // Base unit hertz; rpm is revolutions per minute, so
        // 1 rpm = 1/60 Hz exactly.
        units: &[
            u("Hertz", "Hz", 1.0),
            u("Kilohertz", "kHz", 1_000.0),
            u("Megahertz", "MHz", 1_000_000.0),
            u("Gigahertz", "GHz", 1_000_000_000.0),
            u("Terahertz", "THz", 1_000_000_000_000.0),
            u("Revolutions / minute", "rpm", 1.0 / 60.0),
        ],
    },
    Category {
        name: "Fuel economy",
        // Stored as litres per 100 km is reciprocal, so this
        // category is handled specially in convert() like
        // temperature; to_base is unused here.
        units: &[
            u("Litres / 100 km", "l/100km", 1.0),
            u("Miles / US gallon", "mpg", 1.0),
            u("Miles / imperial gallon", "mpg imp", 1.0),
            u("Kilometres / litre", "km/l", 1.0),
        ],
    },
];

pub fn category(name: &str) -> Option<&'static Category> {
    CATEGORIES
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(name))
}

fn to_celsius(value: f64, symbol: &str) -> f64 {
    match symbol {
        "°F" => (value - 32.0) * 5.0 / 9.0,
        "K" => value - 273.15,
        _ => value,
    }
}

fn from_celsius(value: f64, symbol: &str) -> f64 {
    match symbol {
        "°F" => value * 9.0 / 5.0 + 32.0,
        "K" => value + 273.15,
        _ => value,
    }
}

/// Convert within a category by unit indices. Returns `None` for
/// out-of-range indices.
pub fn convert(cat: &Category, value: f64, from: usize, to: usize) -> Option<f64> {
    let f = cat.units.get(from)?;
    let t = cat.units.get(to)?;
    if cat.name == "Temperature" {
        return Some(from_celsius(to_celsius(value, f.symbol), t.symbol));
    }
    if cat.name == "Fuel economy" {
        return fuel_convert(value, f.symbol, t.symbol);
    }
    Some(value * f.to_base / t.to_base)
}

/// Convert by names/symbols, e.g. `convert_named("Length", 1.0, "mi", "km")`.
pub fn convert_named(category_name: &str, value: f64, from: &str, to: &str) -> Result<f64, String> {
    let cat =
        category(category_name).ok_or_else(|| format!("unknown category {category_name:?}"))?;
    let find = |want: &str| {
        cat.units
            .iter()
            .position(|unit| {
                unit.symbol.eq_ignore_ascii_case(want) || unit.name.eq_ignore_ascii_case(want)
            })
            .ok_or_else(|| format!("unknown unit {want:?} in {}", cat.name))
    };
    convert(cat, value, find(from)?, find(to)?).ok_or_else(|| "conversion failed".into())
}

/// Fuel economy is reciprocal (consumption vs distance per
/// volume), so it cannot use linear factors. Convert through
/// litres per 100 km. Zero/negative consumption is rejected
/// (it would mean infinite economy) rather than faked.
fn fuel_convert(value: f64, from: &str, to: &str) -> Option<f64> {
    if value <= 0.0 || !value.is_finite() {
        return None;
    }
    // 1 US mpg = 235.214583 l/100km; imperial = 282.480936.
    let l_per_100 = match from {
        "l/100km" => value,
        "mpg" => 235.214_583 / value,
        "mpg imp" => 282.480_936 / value,
        "km/l" => 100.0 / value,
        _ => return None,
    };
    Some(match to {
        "l/100km" => l_per_100,
        "mpg" => 235.214_583 / l_per_100,
        "mpg imp" => 282.480_936 / l_per_100,
        "km/l" => 100.0 / l_per_100,
        _ => return None,
    })
}

/// Every unit in a category converted from one value, in
/// category order: (unit, converted value). Units whose
/// conversion is undefined (fuel economy at zero) are omitted.
pub fn convert_all(cat: &Category, value: f64, from: usize) -> Vec<(&'static Unit, f64)> {
    cat.units
        .iter()
        .enumerate()
        .filter_map(|(i, unit)| convert(cat, value, from, i).map(|v| (unit, v)))
        .collect()
}

/// Pick the most readable unit for a value: the largest unit
/// whose converted magnitude is at least 1 (so 1500 m reads as
/// 1.5 km, 0.5 m stays 50 cm). Temperature and fuel economy
/// keep the source unit; their scales are not magnitude ladders.
pub fn best_unit(cat: &Category, value: f64, from: usize) -> Option<(&'static Unit, f64)> {
    if cat.name == "Temperature" || cat.name == "Fuel economy" {
        let unit = cat.units.get(from)?;
        return Some((unit, value));
    }
    let mut best: Option<(&'static Unit, f64)> = None;
    for (unit, v) in convert_all(cat, value, from) {
        if v.abs() >= 1.0 {
            match best {
                Some((_, bv)) if bv.abs() < v.abs() => {}
                _ => best = Some((unit, v)),
            }
        }
    }
    best.or_else(|| convert_all(cat, value, from).into_iter().last())
}

/// Parse a typed quantity like `1.5 km`, `72°F`, `5ft` or
/// `100 mph` into (value, category, unit index). The unit is
/// matched by symbol or name, case-insensitively, across all
/// categories; ambiguous symbols resolve to the first category
/// that has them (documented, deterministic).
pub fn parse_quantity(text: &str) -> Result<(f64, &'static Category, usize), String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("enter a quantity like 1.5 km".into());
    }
    // Split leading number (sign, digits, dot, exponent) from unit.
    let mut split = 0;
    for (i, c) in t.char_indices() {
        if c.is_ascii_digit()
            || matches!(c, '.' | '-' | '+' | 'e' | 'E') && i > 0
            || i == 0 && matches!(c, '-' | '+')
        {
            split = i + c.len_utf8();
        } else {
            break;
        }
    }
    // A trailing e/E with no digits after it belongs to the unit.
    let (num, unit) = t.split_at(split);
    let (num, unit) = if num.ends_with(['e', 'E']) {
        (&num[..num.len() - 1], &t[num.len() - 1..])
    } else {
        (num, unit)
    };
    let value: f64 = num
        .trim()
        .parse()
        .map_err(|_| format!("{num:?} is not a number"))?;
    let want = unit.trim();
    if want.is_empty() {
        return Err("add a unit, e.g. 1.5 km".into());
    }
    for cat in CATEGORIES {
        if let Some(idx) = cat
            .units
            .iter()
            .position(|u| u.symbol.eq_ignore_ascii_case(want) || u.name.eq_ignore_ascii_case(want))
        {
            return Ok((value, cat, idx));
        }
    }
    Err(format!("unknown unit {want:?}"))
}

/// Compound imperial length: `5 ft 10 in` style result for a
/// metre value, and the inverse parse for feet/inches input.
/// Returns (feet, inches) with inches in [0, 12).
pub fn metres_to_feet_inches(metres: f64) -> (i64, f64) {
    let total_inches = metres / 0.0254;
    let sign = if total_inches < 0.0 { -1 } else { 1 };
    let abs = total_inches.abs();
    let feet = (abs / 12.0).floor() as i64;
    (sign * feet, abs - feet as f64 * 12.0)
}

pub fn feet_inches_to_metres(feet: f64, inches: f64) -> f64 {
    (feet * 12.0 + inches) * 0.0254
}

// ---------- programmer mode ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base {
    Bin,
    Oct,
    Dec,
    Hex,
}

impl Base {
    pub fn radix(self) -> u32 {
        match self {
            Base::Bin => 2,
            Base::Oct => 8,
            Base::Dec => 10,
            Base::Hex => 16,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Base::Bin => "BIN",
            Base::Oct => "OCT",
            Base::Dec => "DEC",
            Base::Hex => "HEX",
        }
    }
    pub fn digit_ok(self, d: u32) -> bool {
        d < self.radix()
    }
}

/// Word sizes for programmer mode masking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WordSize {
    Bits8,
    Bits16,
    Bits32,
    Bits64,
}

impl WordSize {
    pub fn bits(self) -> u32 {
        match self {
            WordSize::Bits8 => 8,
            WordSize::Bits16 => 16,
            WordSize::Bits32 => 32,
            WordSize::Bits64 => 64,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            WordSize::Bits8 => "8-bit",
            WordSize::Bits16 => "16-bit",
            WordSize::Bits32 => "32-bit",
            WordSize::Bits64 => "64-bit",
        }
    }
    pub fn mask(self) -> u64 {
        if self.bits() == 64 {
            u64::MAX
        } else {
            (1u64 << self.bits()) - 1
        }
    }
    /// Mask a value into the word size.
    pub fn apply(self, v: u64) -> u64 {
        v & self.mask()
    }
    /// Interpret the masked bits as a signed two's-complement value.
    pub fn signed(self, v: u64) -> i64 {
        let v = self.apply(v);
        if self.bits() == 64 {
            v as i64
        } else if v >> (self.bits() - 1) & 1 == 1 {
            (v as i64) - (1i64 << self.bits())
        } else {
            v as i64
        }
    }
}

/// Format an integer in a base with digit grouping (4 for
/// binary/hex, 3 for octal/decimal). Negative decimal values keep
/// their sign; other bases show the two's-complement bit pattern
/// of the word size, like Windows Calculator programmer mode.
pub fn format_int(value: u64, base: Base, word: WordSize) -> String {
    let masked = word.apply(value);
    let raw = match base {
        Base::Bin => format!("{masked:b}"),
        Base::Oct => format!("{masked:o}"),
        Base::Dec => {
            let s = word.signed(value);
            return group_digits(&s.unsigned_abs().to_string(), 3, s < 0);
        }
        Base::Hex => format!("{masked:X}"),
    };
    let group = match base {
        Base::Bin | Base::Hex => 4,
        _ => 3,
    };
    group_digits(&raw, group, false)
}

fn group_digits(digits: &str, group: usize, negative: bool) -> String {
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % group == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

/// Parse an integer literal in a base (spaces/underscores ignored,
/// optional leading `-` for decimal).
pub fn parse_int(text: &str, base: Base, word: WordSize) -> Result<u64, String> {
    let cleaned: String = text
        .chars()
        .filter(|c| !matches!(c, ' ' | '_' | ','))
        .collect();
    if cleaned.is_empty() {
        return Err("empty value".into());
    }
    if let Some(rest) = cleaned.strip_prefix('-') {
        if base != Base::Dec {
            return Err("negative values are entered in DEC".into());
        }
        let magnitude =
            u64::from_str_radix(rest, 10).map_err(|_| format!("invalid decimal value {text:?}"))?;
        return Ok(word.apply((magnitude as i64).wrapping_neg() as u64));
    }
    let v = u64::from_str_radix(&cleaned, base.radix())
        .map_err(|_| format!("invalid {} value {text:?}", base.label()))?;
    Ok(word.apply(v))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitOp {
    And,
    Or,
    Xor,
    Not,
    Shl,
    Shr,
}

impl BitOp {
    pub fn label(self) -> &'static str {
        match self {
            BitOp::And => "AND",
            BitOp::Or => "OR",
            BitOp::Xor => "XOR",
            BitOp::Not => "NOT",
            BitOp::Shl => "<<",
            BitOp::Shr => ">>",
        }
    }
    pub fn is_unary(self) -> bool {
        matches!(self, BitOp::Not)
    }
    /// Apply within the word size. Shifts are logical and masked.
    pub fn apply(self, a: u64, b: u64, word: WordSize) -> u64 {
        let (a, b) = (word.apply(a), word.apply(b));
        let v = match self {
            BitOp::And => a & b,
            BitOp::Or => a | b,
            BitOp::Xor => a ^ b,
            BitOp::Not => !a,
            BitOp::Shl => {
                if b >= 64 {
                    0
                } else {
                    a << b
                }
            }
            BitOp::Shr => {
                if b >= 64 {
                    0
                } else {
                    a >> b
                }
            }
        };
        word.apply(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn linear_conversions() {
        close(convert_named("Length", 1.0, "mi", "km").unwrap(), 1.609344);
        close(convert_named("Length", 100.0, "cm", "m").unwrap(), 1.0);
        close(convert_named("Mass", 1.0, "lb", "kg").unwrap(), 0.45359237);
        close(
            convert_named("Speed", 100.0, "km/h", "mph").unwrap(),
            62.1371192237334,
        );
        close(
            convert_named("Data", 1.0, "GiB", "MB").unwrap(),
            1073.741824,
        );
        close(convert_named("Time", 2.0, "h", "min").unwrap(), 120.0);
        assert!(convert_named("Currency", 1.0, "USD", "EUR").is_err());
        assert!(convert_named("Length", 1.0, "parsec", "m").is_err());
    }

    #[test]
    fn temperature_is_affine() {
        close(
            convert_named("Temperature", 100.0, "°C", "°F").unwrap(),
            212.0,
        );
        close(convert_named("Temperature", 32.0, "°F", "°C").unwrap(), 0.0);
        close(
            convert_named("Temperature", 0.0, "K", "°C").unwrap(),
            -273.15,
        );
        close(
            convert_named("Temperature", -40.0, "°C", "°F").unwrap(),
            -40.0,
        );
    }

    #[test]
    fn programmer_bases_and_words() {
        assert_eq!(format_int(255, Base::Hex, WordSize::Bits8), "FF");
        assert_eq!(format_int(255, Base::Bin, WordSize::Bits8), "1111 1111");
        assert_eq!(
            format_int(0xDEAD_BEEF, Base::Hex, WordSize::Bits32),
            "DEAD BEEF"
        );
        assert_eq!(
            format_int(1234567, Base::Dec, WordSize::Bits32),
            "1 234 567"
        );
        // 8-bit two's complement: 0xFF is -1 in DEC, FF in HEX.
        assert_eq!(format_int(0xFF, Base::Dec, WordSize::Bits8), "-1");
        assert_eq!(WordSize::Bits8.signed(0x80), -128);
        assert_eq!(parse_int("FF", Base::Hex, WordSize::Bits8).unwrap(), 255);
        assert_eq!(parse_int("-1", Base::Dec, WordSize::Bits8).unwrap(), 255);
        assert_eq!(parse_int("1010", Base::Bin, WordSize::Bits8).unwrap(), 10);
        assert!(parse_int("2", Base::Bin, WordSize::Bits8).is_err());
        // Masking on parse: 0x1FF in 8-bit wraps to 0xFF.
        assert_eq!(parse_int("1FF", Base::Hex, WordSize::Bits8).unwrap(), 255);
    }

    #[test]
    fn bit_ops() {
        let w = WordSize::Bits8;
        assert_eq!(BitOp::And.apply(0b1100, 0b1010, w), 0b1000);
        assert_eq!(BitOp::Or.apply(0b1100, 0b1010, w), 0b1110);
        assert_eq!(BitOp::Xor.apply(0b1100, 0b1010, w), 0b0110);
        assert_eq!(BitOp::Not.apply(0, 0, w), 255);
        assert_eq!(BitOp::Shl.apply(1, 7, w), 128);
        assert_eq!(BitOp::Shl.apply(1, 8, w), 0); // masked out of the word
        assert_eq!(BitOp::Shr.apply(128, 7, w), 1);
    }

    #[test]
    fn new_categories_and_fuel() {
        close(
            convert_named("Pressure", 1.0, "atm", "kPa").unwrap(),
            101.325,
        );
        close(convert_named("Power", 1.0, "hp", "W").unwrap(), 745.699872);
        close(
            convert_named("Angle", 180.0, "deg", "rad").unwrap(),
            std::f64::consts::PI,
        );
        close(convert_named("Angle", 1.0, "turn", "deg").unwrap(), 360.0);
        // 30 mpg (US) is about 7.84 l/100km, and back.
        let l = convert_named("Fuel economy", 30.0, "mpg", "l/100km").unwrap();
        assert!((l - 7.8405).abs() < 0.001, "{l}");
        close(
            convert_named("Fuel economy", l, "l/100km", "mpg").unwrap(),
            30.0,
        );
        assert!(convert_named("Fuel economy", 0.0, "mpg", "l/100km").is_err());
    }

    #[test]
    fn frequency_conversions() {
        // Known values: SI prefixes are exact powers of 1000,
        // and 60 rpm is exactly 1 Hz.
        close(
            convert_named("Frequency", 1.0, "kHz", "Hz").unwrap(),
            1000.0,
        );
        close(
            convert_named("Frequency", 2.4, "GHz", "MHz").unwrap(),
            2400.0,
        );
        close(
            convert_named("Frequency", 1.0, "THz", "GHz").unwrap(),
            1000.0,
        );
        close(convert_named("Frequency", 60.0, "rpm", "Hz").unwrap(), 1.0);
        close(
            convert_named("Frequency", 3000.0, "rpm", "Hz").unwrap(),
            50.0,
        );
        close(
            convert_named("Frequency", 50.0, "Hz", "rpm").unwrap(),
            3000.0,
        );
        // Round-trip every ordered pair.
        let cat = category("Frequency").unwrap();
        for (i, from) in cat.units.iter().enumerate() {
            for (j, to) in cat.units.iter().enumerate() {
                let there = convert(cat, 123.456, i, j).unwrap();
                let back = convert(cat, there, j, i).unwrap();
                assert!(
                    (back - 123.456).abs() < 1e-9,
                    "{} -> {} -> {}: {back}",
                    from.symbol,
                    to.symbol,
                    from.symbol
                );
            }
        }
        // Typed quantities and readable-unit picking see it too.
        let (value, cat, idx) = parse_quantity("2.4 GHz").unwrap();
        close(value, 2.4);
        assert_eq!(cat.name, "Frequency");
        assert_eq!(cat.units[idx].symbol, "GHz");
        let hz = cat.units.iter().position(|u| u.symbol == "Hz").unwrap();
        let (unit, v) = best_unit(cat, 2_400_000_000.0, hz).unwrap();
        assert_eq!(unit.symbol, "GHz");
        close(v, 2.4);
    }

    #[test]
    fn best_unit_and_quantity_parsing() {
        let len = category("Length").unwrap();
        let m = len.units.iter().position(|u| u.symbol == "m").unwrap();
        let (unit, v) = best_unit(len, 1500.0, m).unwrap();
        assert_eq!(unit.symbol, "km");
        close(v, 1.5);
        // Largest unit still >= 1: 0.5 m reads as feet.
        let (unit, v) = best_unit(len, 0.5, m).unwrap();
        assert_eq!(unit.symbol, "ft");
        assert!((v - 1.640_419_947_5).abs() < 1e-9, "{v}");
        let (unit, v) = best_unit(len, 0.02, m).unwrap();
        assert_eq!(unit.symbol, "cm");
        close(v, 2.0);
        let (value, cat, idx) = parse_quantity("1.5 km").unwrap();
        close(value, 1.5);
        assert_eq!(cat.name, "Length");
        assert_eq!(cat.units[idx].symbol, "km");
        let (value, cat, _) = parse_quantity("72°F").unwrap();
        close(value, 72.0);
        assert_eq!(cat.name, "Temperature");
        assert!(parse_quantity("5 parsecs").is_err());
        assert!(parse_quantity("km").is_err());
        assert_eq!(convert_all(len, 1.0, m).len(), len.units.len());
        let (ft, inch) = metres_to_feet_inches(1.778); // 5'10"
        assert_eq!(ft, 5);
        assert!((inch - 10.0).abs() < 0.01, "{inch}");
        close(feet_inches_to_metres(5.0, 10.0), 1.778);
    }
}
