//! Internationalization basics: locale tags with fallback, message
//! catalogs with named placeholders, CLDR-style plural rules, per-locale
//! number/date formatting, and RTL detection. Std only, no external data
//! files: the handful of locales we ship rules for are baked in, and
//! unknown locales degrade gracefully to English conventions.

use std::collections::HashMap;

/// A parsed BCP-47-ish locale tag: `language[-script][-region]`,
/// e.g. `en`, `en-US`, `pt-BR`, `zh-Hans-CN`. Underscores are accepted
/// (`en_US`) since that is what POSIX `LANG` uses.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Locale {
    pub language: String,
    pub script: Option<String>,
    pub region: Option<String>,
}

impl Locale {
    pub fn parse(tag: &str) -> Locale {
        let mut parts = tag.split(['-', '_']).filter(|p| !p.is_empty());
        let language = parts.next().unwrap_or("en").to_ascii_lowercase();
        let mut script = None;
        let mut region = None;
        for part in parts {
            if part.len() == 4 && part.chars().all(|c| c.is_ascii_alphabetic()) && script.is_none()
            {
                let mut s = part.to_ascii_lowercase();
                s[..1].make_ascii_uppercase();
                script = Some(s);
            } else if region.is_none() {
                region = Some(part.to_ascii_uppercase());
            }
        }
        Locale {
            language,
            script,
            region,
        }
    }

    pub fn english() -> Locale {
        Locale::parse("en")
    }

    /// Canonical tag, e.g. `zh-Hans-CN`.
    pub fn tag(&self) -> String {
        let mut out = self.language.clone();
        if let Some(s) = &self.script {
            out.push('-');
            out.push_str(s);
        }
        if let Some(r) = &self.region {
            out.push('-');
            out.push_str(r);
        }
        out
    }

    /// Fallback chain from most to least specific, always ending in `en`:
    /// `pt-BR -> [pt-BR, pt, en]`, `zh-Hans-CN -> [zh-Hans-CN, zh-Hans, zh, en]`.
    pub fn fallback_chain(&self) -> Vec<String> {
        let mut chain = vec![self.tag()];
        if self.region.is_some() {
            let mut l = self.clone();
            l.region = None;
            chain.push(l.tag());
        }
        if self.script.is_some() {
            chain.push(self.language.clone());
        }
        if self.language != "en" {
            chain.push("en".to_string());
        }
        chain.dedup();
        chain
    }

    pub fn is_rtl(&self) -> bool {
        is_rtl_language(&self.language)
    }

    pub fn direction(&self) -> Direction {
        if self.is_rtl() {
            Direction::Rtl
        } else {
            Direction::Ltr
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Ltr,
    Rtl,
}

/// Languages written right-to-left (ISO 639 primary subtags).
pub fn is_rtl_language(language: &str) -> bool {
    matches!(
        language,
        "ar" | "arc"
            | "ckb"
            | "dv"
            | "fa"
            | "ha"
            | "he"
            | "iw"
            | "khw"
            | "ks"
            | "ku"
            | "ps"
            | "sd"
            | "ug"
            | "ur"
            | "yi"
    )
}

// ---------- Plural rules (CLDR cardinal categories) ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PluralCategory {
    Zero,
    One,
    Two,
    Few,
    Many,
    Other,
}

impl PluralCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            PluralCategory::Zero => "zero",
            PluralCategory::One => "one",
            PluralCategory::Two => "two",
            PluralCategory::Few => "few",
            PluralCategory::Many => "many",
            PluralCategory::Other => "other",
        }
    }
}

/// CLDR cardinal plural category for `count` in `language`.
/// Covers en/es/fr/de/ru/ja/ar; unknown languages use the English rule.
pub fn plural_category(language: &str, count: f64) -> PluralCategory {
    use PluralCategory::*;
    let n = count.abs();
    let i = n.trunc() as i64;
    let is_int = (n - i as f64).abs() < f64::EPSILON;
    match language {
        // Japanese (and other no-plural languages): always other.
        "ja" | "zh" | "ko" | "vi" | "th" | "id" | "ms" => Other,
        // French/Portuguese: 0 and 1 are "one".
        "fr" | "pt" => {
            if i == 0 || i == 1 {
                One
            } else {
                Other
            }
        }
        // Spanish: 1 is one; exact millions are many.
        "es" => {
            if n == 1.0 {
                One
            } else if is_int && i != 0 && i % 1_000_000 == 0 {
                Many
            } else {
                Other
            }
        }
        // Russian/Ukrainian/Belarusian: one/few/many by last digits.
        "ru" | "uk" | "be" => {
            if !is_int {
                return Other;
            }
            let mod10 = i % 10;
            let mod100 = i % 100;
            if mod10 == 1 && mod100 != 11 {
                One
            } else if (2..=4).contains(&mod10) && !(12..=14).contains(&mod100) {
                Few
            } else if mod10 == 0 || (5..=9).contains(&mod10) || (11..=14).contains(&mod100) {
                Many
            } else {
                Other
            }
        }
        // Arabic: the full six-category system.
        "ar" => {
            if n == 0.0 {
                Zero
            } else if n == 1.0 {
                One
            } else if n == 2.0 {
                Two
            } else if is_int {
                let mod100 = i % 100;
                if (3..=10).contains(&mod100) {
                    Few
                } else if (11..=99).contains(&mod100) {
                    Many
                } else {
                    Other
                }
            } else {
                Other
            }
        }
        // English, German, Dutch, Italian, ...: 1 is one.
        _ => {
            if n == 1.0 {
                One
            } else {
                Other
            }
        }
    }
}

// ---------- Message catalog ----------

/// Translated strings keyed by locale tag, then message key.
/// Templates use `{name}` placeholders; `{{` and `}}` escape braces.
#[derive(Clone, Debug, Default)]
pub struct MessageCatalog {
    default_locale: String,
    messages: HashMap<String, HashMap<String, String>>,
}

impl MessageCatalog {
    pub fn new(default_locale: &str) -> Self {
        MessageCatalog {
            default_locale: Locale::parse(default_locale).tag(),
            messages: HashMap::new(),
        }
    }

    pub fn add(&mut self, locale: &str, key: &str, template: &str) {
        self.messages
            .entry(Locale::parse(locale).tag())
            .or_default()
            .insert(key.to_string(), template.to_string());
    }

    /// Add a pluralized message: stored under `key.<category>`.
    pub fn add_plural(
        &mut self,
        locale: &str,
        key: &str,
        category: PluralCategory,
        template: &str,
    ) {
        self.add(locale, &format!("{key}.{}", category.as_str()), template);
    }

    fn lookup(&self, locale: &Locale, key: &str) -> Option<&str> {
        for tag in locale.fallback_chain() {
            if let Some(template) = self.messages.get(&tag).and_then(|m| m.get(key)) {
                return Some(template);
            }
        }
        self.messages
            .get(&self.default_locale)
            .and_then(|m| m.get(key))
            .map(String::as_str)
    }

    /// Format `key` for `locale`, substituting `{name}` from `args`.
    /// Falls back through the locale chain, then the default locale,
    /// then returns the key itself so missing strings are visible.
    pub fn format(&self, locale: &Locale, key: &str, args: &[(&str, &str)]) -> String {
        match self.lookup(locale, key) {
            Some(template) => render_template(template, args),
            None => key.to_string(),
        }
    }

    /// Plural-aware format: picks `key.<category>` for `count`
    /// (falling back to `key.other`, then `key`), and provides a
    /// locale-formatted `{count}` placeholder automatically.
    pub fn format_plural(
        &self,
        locale: &Locale,
        key: &str,
        count: f64,
        args: &[(&str, &str)],
    ) -> String {
        let category = plural_category(&locale.language, count);
        let count_str = format_number(locale, count, 0);
        let mut all_args: Vec<(&str, &str)> = vec![("count", count_str.as_str())];
        all_args.extend_from_slice(args);
        for candidate in [
            format!("{key}.{}", category.as_str()),
            format!("{key}.other"),
            key.to_string(),
        ] {
            if let Some(template) = self.lookup(locale, &candidate) {
                return render_template(template, &all_args);
            }
        }
        key.to_string()
    }

    pub fn locales(&self) -> Vec<String> {
        let mut tags: Vec<String> = self.messages.keys().cloned().collect();
        tags.sort();
        tags
    }
}

fn render_template(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let mut name = String::new();
                let mut closed = false;
                for c in chars.by_ref() {
                    if c == '}' {
                        closed = true;
                        break;
                    }
                    name.push(c);
                }
                if closed {
                    match args.iter().find(|(k, _)| *k == name) {
                        Some((_, value)) => out.push_str(value),
                        None => {
                            out.push('{');
                            out.push_str(&name);
                            out.push('}');
                        }
                    }
                } else {
                    out.push('{');
                    out.push_str(&name);
                }
            }
            _ => out.push(c),
        }
    }
    out
}

// ---------- Number formatting ----------

struct NumberStyle {
    group: &'static str,
    decimal: &'static str,
    arabic_digits: bool,
}

fn number_style(locale: &Locale) -> NumberStyle {
    match locale.language.as_str() {
        "de" | "es" | "it" | "nl" | "pt" => NumberStyle {
            group: ".",
            decimal: ",",
            arabic_digits: false,
        },
        "fr" => NumberStyle {
            group: "\u{202f}",
            decimal: ",",
            arabic_digits: false,
        },
        "ru" | "uk" | "pl" | "cs" => NumberStyle {
            group: "\u{00a0}",
            decimal: ",",
            arabic_digits: false,
        },
        "ar" => NumberStyle {
            group: "\u{066c}",
            decimal: "\u{066b}",
            arabic_digits: true,
        },
        // en, ja, zh, ko and everything else: 1,234.56
        _ => NumberStyle {
            group: ",",
            decimal: ".",
            arabic_digits: false,
        },
    }
}

fn shape_digits(s: &str, arabic: bool) -> String {
    if !arabic {
        return s.to_string();
    }
    s.chars()
        .map(|c| {
            if c.is_ascii_digit() {
                char::from_u32(0x0660 + (c as u32 - '0' as u32)).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

/// Format with thousands grouping and exactly `decimals` fraction digits,
/// using the locale's separators (and Arabic-Indic digits for `ar`).
pub fn format_number(locale: &Locale, value: f64, decimals: usize) -> String {
    let style = number_style(locale);
    if !value.is_finite() {
        return if value.is_nan() {
            "NaN".to_string()
        } else if value > 0.0 {
            "\u{221e}".to_string()
        } else {
            "-\u{221e}".to_string()
        };
    }
    let negative = value < 0.0;
    let rendered = format!("{:.*}", decimals, value.abs());
    let (int_part, frac_part) = match rendered.split_once('.') {
        Some((i, f)) => (i.to_string(), Some(f.to_string())),
        None => (rendered, None),
    };
    let mut grouped = String::new();
    for (idx, c) in int_part.chars().enumerate() {
        if idx > 0 && (int_part.len() - idx) % 3 == 0 {
            grouped.push_str(style.group);
        }
        grouped.push(c);
    }
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    out.push_str(&grouped);
    if let Some(frac) = frac_part {
        out.push_str(style.decimal);
        out.push_str(&frac);
    }
    shape_digits(&out, style.arabic_digits)
}

pub fn format_integer(locale: &Locale, value: i64) -> String {
    format_number(locale, value as f64, 0)
}

// ---------- Date formatting ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl Date {
    pub fn new(year: i32, month: u32, day: u32) -> Option<Date> {
        if !(1..=12).contains(&month) {
            return None;
        }
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => unreachable!(),
        };
        if day == 0 || day > days {
            return None;
        }
        Some(Date { year, month, day })
    }

    /// 0 = Sunday .. 6 = Saturday (Sakamoto's algorithm).
    pub fn weekday(&self) -> u32 {
        const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
        let mut y = self.year;
        if self.month < 3 {
            y -= 1;
        }
        ((y + y / 4 - y / 100 + y / 400 + T[(self.month - 1) as usize] + self.day as i32) % 7)
            as u32
    }
}

const MONTHS_SHORT: &[(&str, [&str; 12])] = &[
    (
        "en",
        [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ],
    ),
    (
        "de",
        [
            "Jan", "Feb", "Mär", "Apr", "Mai", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov", "Dez",
        ],
    ),
    (
        "es",
        [
            "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
        ],
    ),
    (
        "fr",
        [
            "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.",
            "nov.", "déc.",
        ],
    ),
    (
        "ru",
        [
            "янв.",
            "февр.",
            "мар.",
            "апр.",
            "мая",
            "июн.",
            "июл.",
            "авг.",
            "сент.",
            "окт.",
            "нояб.",
            "дек.",
        ],
    ),
    (
        "ja",
        [
            "1月", "2月", "3月", "4月", "5月", "6月", "7月", "8月", "9月", "10月", "11月", "12月",
        ],
    ),
    (
        "ar",
        [
            "يناير",
            "فبراير",
            "مارس",
            "أبريل",
            "مايو",
            "يونيو",
            "يوليو",
            "أغسطس",
            "سبتمبر",
            "أكتوبر",
            "نوفمبر",
            "ديسمبر",
        ],
    ),
];

pub fn month_name_short(locale: &Locale, month: u32) -> &'static str {
    let table = MONTHS_SHORT
        .iter()
        .find(|(lang, _)| *lang == locale.language)
        .unwrap_or(&MONTHS_SHORT[0]);
    table.1[((month.max(1).min(12)) - 1) as usize]
}

/// Short numeric date in the locale's field order:
/// en-US `12/13/2026`, most of Europe `13.12.2026` / `13/12/2026`,
/// ja `2026/12/13`.
pub fn format_date(locale: &Locale, date: Date) -> String {
    let (y, m, d) = (date.year, date.month, date.day);
    let out = match (locale.language.as_str(), locale.region.as_deref()) {
        ("en", Some("US")) | ("en", None) => format!("{m:02}/{d:02}/{y}"),
        ("ja" | "zh" | "ko", _) => format!("{y}/{m:02}/{d:02}"),
        ("de" | "ru" | "uk" | "pl" | "cs", _) => format!("{d:02}.{m:02}.{y}"),
        _ => format!("{d:02}/{m:02}/{y}"),
    };
    shape_digits(&out, locale.language == "ar")
}

/// Long date with a month name: en-US `Dec 13, 2026`, de `13. Dez 2026`,
/// ja `2026年12月13日`.
pub fn format_date_long(locale: &Locale, date: Date) -> String {
    let month = month_name_short(locale, date.month);
    let out = match locale.language.as_str() {
        "ja" => format!("{}年{}月{}日", date.year, date.month, date.day),
        "en" => format!("{month} {}, {}", date.day, date.year),
        "de" | "ru" | "uk" => format!("{}. {month} {}", date.day, date.year),
        _ => format!("{} {month} {}", date.day, date.year),
    };
    shape_digits(&out, locale.language == "ar")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_parse_and_fallback() {
        let l = Locale::parse("zh-Hans-CN");
        assert_eq!(l.language, "zh");
        assert_eq!(l.script.as_deref(), Some("Hans"));
        assert_eq!(l.region.as_deref(), Some("CN"));
        assert_eq!(l.tag(), "zh-Hans-CN");
        assert_eq!(
            l.fallback_chain(),
            vec!["zh-Hans-CN", "zh-Hans", "zh", "en"]
        );
        assert_eq!(Locale::parse("pt_BR").tag(), "pt-BR");
        assert_eq!(
            Locale::parse("pt-BR").fallback_chain(),
            vec!["pt-BR", "pt", "en"]
        );
        assert_eq!(Locale::parse("en-US").fallback_chain(), vec!["en-US", "en"]);
        assert_eq!(Locale::parse("en").fallback_chain(), vec!["en"]);
    }

    #[test]
    fn catalog_fallback_and_placeholders() {
        let mut cat = MessageCatalog::new("en");
        cat.add("en", "greeting", "Hello, {name}!");
        cat.add("pt", "greeting", "Olá, {name}!");
        cat.add("en", "only.en", "Only English");
        assert_eq!(
            cat.format(&Locale::parse("pt-BR"), "greeting", &[("name", "Ana")]),
            "Olá, Ana!"
        );
        assert_eq!(
            cat.format(&Locale::parse("de-DE"), "greeting", &[("name", "Ana")]),
            "Hello, Ana!"
        );
        assert_eq!(
            cat.format(&Locale::parse("fr"), "only.en", &[]),
            "Only English"
        );
        assert_eq!(
            cat.format(&Locale::parse("fr"), "missing.key", &[]),
            "missing.key"
        );
        // Unknown placeholder stays visible; braces escape.
        cat.add("en", "esc", "{{count}} = {count}");
        assert_eq!(
            cat.format(&Locale::english(), "esc", &[("count", "3")]),
            "{count} = 3"
        );
    }

    #[test]
    fn plural_rules() {
        use PluralCategory::*;
        assert_eq!(plural_category("en", 1.0), One);
        assert_eq!(plural_category("en", 0.0), Other);
        assert_eq!(plural_category("de", 2.0), Other);
        assert_eq!(plural_category("fr", 0.0), One);
        assert_eq!(plural_category("fr", 1.5), One);
        assert_eq!(plural_category("es", 1_000_000.0), Many);
        assert_eq!(plural_category("ja", 1.0), Other);
        assert_eq!(plural_category("ru", 1.0), One);
        assert_eq!(plural_category("ru", 3.0), Few);
        assert_eq!(plural_category("ru", 5.0), Many);
        assert_eq!(plural_category("ru", 11.0), Many);
        assert_eq!(plural_category("ru", 21.0), One);
        assert_eq!(plural_category("ru", 1.5), Other);
        assert_eq!(plural_category("ar", 0.0), Zero);
        assert_eq!(plural_category("ar", 2.0), Two);
        assert_eq!(plural_category("ar", 5.0), Few);
        assert_eq!(plural_category("ar", 20.0), Many);
        assert_eq!(plural_category("ar", 100.0), Other);
    }

    #[test]
    fn plural_messages() {
        let mut cat = MessageCatalog::new("en");
        cat.add_plural("en", "files", PluralCategory::One, "{count} file");
        cat.add_plural("en", "files", PluralCategory::Other, "{count} files");
        cat.add_plural("ru", "files", PluralCategory::One, "{count} файл");
        cat.add_plural("ru", "files", PluralCategory::Few, "{count} файла");
        cat.add_plural("ru", "files", PluralCategory::Many, "{count} файлов");
        let en = Locale::english();
        assert_eq!(cat.format_plural(&en, "files", 1.0, &[]), "1 file");
        assert_eq!(cat.format_plural(&en, "files", 1_234.0, &[]), "1,234 files");
        let ru = Locale::parse("ru");
        assert_eq!(cat.format_plural(&ru, "files", 3.0, &[]), "3 файла");
        assert_eq!(cat.format_plural(&ru, "files", 5.0, &[]), "5 файлов");
    }

    #[test]
    fn number_formatting() {
        assert_eq!(
            format_number(&Locale::parse("en-US"), 1234567.891, 2),
            "1,234,567.89"
        );
        assert_eq!(
            format_number(&Locale::parse("de-DE"), 1234567.891, 2),
            "1.234.567,89"
        );
        assert_eq!(format_number(&Locale::parse("es"), -1234.5, 1), "-1.234,5");
        assert_eq!(
            format_number(&Locale::parse("fr-FR"), 1234.5, 1),
            "1\u{202f}234,5"
        );
        assert_eq!(
            format_number(&Locale::parse("ru-RU"), 1234.5, 1),
            "1\u{00a0}234,5"
        );
        assert_eq!(format_integer(&Locale::parse("ja"), 1234567), "1,234,567");
        // Arabic-Indic digits with Arabic separators.
        assert_eq!(
            format_number(&Locale::parse("ar-EG"), 1234.5, 1),
            "١\u{066c}٢٣٤\u{066b}٥"
        );
        assert_eq!(format_number(&Locale::english(), 0.0, 2), "0.00");
    }

    #[test]
    fn date_formatting_and_validation() {
        let d = Date::new(2026, 12, 13).unwrap();
        assert_eq!(d.weekday(), 0); // Sunday
        assert_eq!(format_date(&Locale::parse("en-US"), d), "12/13/2026");
        assert_eq!(format_date(&Locale::parse("en-GB"), d), "13/12/2026");
        assert_eq!(format_date(&Locale::parse("de-DE"), d), "13.12.2026");
        assert_eq!(format_date(&Locale::parse("ja-JP"), d), "2026/12/13");
        assert_eq!(format_date_long(&Locale::parse("en-US"), d), "Dec 13, 2026");
        assert_eq!(format_date_long(&Locale::parse("de"), d), "13. Dez 2026");
        assert_eq!(format_date_long(&Locale::parse("ja"), d), "2026年12月13日");
        assert!(Date::new(2024, 2, 29).is_some());
        assert!(Date::new(2026, 2, 29).is_none());
        assert!(Date::new(2026, 13, 1).is_none());
    }

    #[test]
    fn rtl_detection() {
        assert!(Locale::parse("ar-EG").is_rtl());
        assert!(Locale::parse("he").is_rtl());
        assert!(Locale::parse("fa").is_rtl());
        assert!(!Locale::parse("en-US").is_rtl());
        assert_eq!(Locale::parse("ur").direction(), Direction::Rtl);
        assert_eq!(Locale::parse("de").direction(), Direction::Ltr);
    }
}
