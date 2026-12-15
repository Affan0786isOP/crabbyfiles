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
}
