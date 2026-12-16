//! `@font-face` parsing and font matching model -- the design
//! slice for webfonts. See `WEBFONTS.md` for the full design
//! (fetch, decoding, layout/paint plumbing, security).
//!
//! What is real today: `@font-face` rules are parsed out of
//! inline and external stylesheets into [`FontFace`] records on
//! the stylesheet, `font-family` stacks are carried through
//! computed style into `Paint::Text`, and a page that declares
//! webfonts gets an honest banner note. What is *not* done yet:
//! fonts are not fetched or decoded, so text renders in the
//! fallback stack. Nothing here pretends otherwise.

/// One `@font-face` rule.
#[derive(Clone, Debug, PartialEq)]
pub struct FontFace {
    /// Family name as declared (unquoted, whitespace-collapsed).
    pub family: String,
    /// `src:` candidates in authored order.
    pub sources: Vec<FontSource>,
    /// Weight range (min, max); single weights have min == max.
    /// `normal` = 400, `bold` = 700.
    pub weight: (u16, u16),
    pub italic: bool,
    /// `font-display` value (`auto` when absent).
    pub display: String,
    /// `unicode-range` intervals; empty means all codepoints.
    pub unicode_ranges: Vec<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FontSource {
    /// `url(...)` target, unresolved (resolve against the
    /// stylesheet/document base at load time).
    pub url: Option<String>,
    /// `local(...)` family name.
    pub local: Option<String>,
    /// `format(...)` hint, lowercased (`woff2`, `woff`,
    /// `truetype`, `opentype`, ...).
    pub format: Option<String>,
}

impl FontFace {
    /// Whether this face serves `family` at `weight`/`italic`
    /// for codepoint `ch` (unicode-range check).
    pub fn matches(&self, family: &str, weight: u16, italic: bool, ch: char) -> bool {
        if !self.family.eq_ignore_ascii_case(family.trim()) {
            return false;
        }
        if self.italic != italic {
            // An italic request can use an upright face with
            // synthetic oblique; the reverse is not acceptable.
            if !(italic && !self.italic) {
                return false;
            }
        }
        let _ = weight; // weight is a ranking signal, see score()
        self.unicode_ranges.is_empty()
            || self
                .unicode_ranges
                .iter()
                .any(|(lo, hi)| *lo <= ch as u32 && ch as u32 <= *hi)
    }

    /// Ranking score for matching: lower is better. Exact style
    /// beats synthetic, then closest weight.
    pub fn score(&self, weight: u16, italic: bool) -> u32 {
        let style_penalty = if self.italic == italic { 0 } else { 10_000 };
        let weight_distance = if weight < self.weight.0 {
            self.weight.0 - weight
        } else if weight > self.weight.1 {
            weight - self.weight.1
        } else {
            0
        };
        style_penalty + weight_distance as u32
    }

    /// The source a loader should try first. Until a Brotli
    /// decoder lands (see WEBFONTS.md), WOFF2 cannot be decoded
    /// by the own-code stack, so decodable formats rank ahead of
    /// it even when the author listed WOFF2 first -- most sites
    /// list WOFF/TTF fallbacks after WOFF2, and using them is
    /// strictly better than no webfont at all.
    pub fn preferred_source(&self) -> Option<&FontSource> {
        let rank = |source: &FontSource| -> u8 {
            if source.local.is_some() {
                return 0; // already on the system: free
            }
            match source.format.as_deref() {
                Some("truetype") | Some("opentype") => 1,
                Some("woff") => 2,
                Some("woff2") => 4,
                Some(_) => 5,
                // No hint: guess from the extension.
                None => match source
                    .url
                    .as_deref()
                    .and_then(|url| url.rsplit('.').next())
                    .map(|ext| ext.to_ascii_lowercase())
                    .as_deref()
                {
                    Some("ttf") | Some("otf") => 1,
                    Some("woff") => 2,
                    Some("woff2") => 4,
                    _ => 3,
                },
            }
        };
        self.sources.iter().min_by_key(|source| rank(source))
    }
}

/// Pick the best face for a family stack: first family with any
/// matching face wins (CSS font matching), best score within it.
pub fn match_font<'a>(
    faces: &'a [FontFace],
    families: &[String],
    weight: u16,
    italic: bool,
    ch: char,
) -> Option<&'a FontFace> {
    for family in families {
        let best = faces
            .iter()
            .filter(|face| face.matches(family, weight, italic, ch))
            .min_by_key(|face| face.score(weight, italic));
        if best.is_some() {
            return best;
        }
    }
    None
}

/// Parse a `font-family` value into the family stack
/// (`"Helvetica Neue", Arial, sans-serif` -> three names).
pub fn parse_font_family_list(value: &str) -> Vec<String> {
    split_top_level(value, ',')
        .iter()
        .map(|part| unquote(part.trim()))
        .filter(|name| !name.is_empty())
        .collect()
}

/// Build a [`FontFace`] from `@font-face` declarations
/// (name/value pairs, names lowercased). Returns `None` without
/// a family or any source -- such a rule can never load.
pub fn font_face_from_declarations(decls: &[(String, String)]) -> Option<FontFace> {
    let get = |name: &str| {
        decls
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    let family = unquote(get("font-family")?.trim());
    if family.is_empty() {
        return None;
    }
    let sources = parse_src(get("src")?);
    if sources.is_empty() {
        return None;
    }
    let weight = get("font-weight")
        .map(parse_weight_range)
        .unwrap_or((400, 400));
    let italic = matches!(
        get("font-style")
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref(),
        Some("italic") | Some("oblique")
    ) || get("font-style")
        .is_some_and(|v| v.trim().to_ascii_lowercase().starts_with("oblique"));
    let display = get("font-display")
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| {
            matches!(
                v.as_str(),
                "auto" | "block" | "swap" | "fallback" | "optional"
            )
        })
        .unwrap_or_else(|| "auto".into());
    let unicode_ranges = get("unicode-range")
        .map(parse_unicode_ranges)
        .unwrap_or_default();
    Some(FontFace {
        family,
        sources,
        weight,
        italic,
        display,
        unicode_ranges,
    })
}

fn parse_weight_range(value: &str) -> (u16, u16) {
    let numbers: Vec<u16> = value
        .split_whitespace()
        .filter_map(|token| match token.to_ascii_lowercase().as_str() {
            "normal" => Some(400),
            "bold" => Some(700),
            other => other.parse::<u16>().ok(),
        })
        .collect();
    match numbers.as_slice() {
        [single] => (*single, *single),
        [lo, hi, ..] => (*lo.min(hi), *lo.max(hi)),
        _ => (400, 400),
    }
}

fn parse_unicode_ranges(value: &str) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for part in value.split(',') {
        let part = part.trim().to_ascii_uppercase();
        let Some(hex) = part.strip_prefix("U+") else {
            continue;
        };
        if let Some((lo, hi)) = hex.split_once('-') {
            if let (Ok(lo), Ok(hi)) = (u32::from_str_radix(lo, 16), u32::from_str_radix(hi, 16)) {
                out.push((lo, hi));
            }
        } else if hex.contains('?') {
            // Wildcard form U+4?? means U+400..U+4FF.
            let lo = u32::from_str_radix(&hex.replace('?', "0"), 16).unwrap_or(0);
            let hi = u32::from_str_radix(&hex.replace('?', "F"), 16).unwrap_or(0);
            out.push((lo, hi));
        } else if let Ok(single) = u32::from_str_radix(hex, 16) {
            out.push((single, single));
        }
    }
    out
}

/// Parse a `src:` value: comma-separated `local(...)` /
/// `url(...) format(...)` candidates. Commas inside parentheses
/// or quotes (data: URLs) do not split.
pub fn parse_src(value: &str) -> Vec<FontSource> {
    split_top_level(value, ',')
        .iter()
        .filter_map(|candidate| {
            let candidate = candidate.trim();
            let mut source = FontSource {
                url: None,
                local: None,
                format: None,
            };
            let mut rest = candidate;
            while let Some(open) = rest.find('(') {
                let name = rest[..open]
                    .trim()
                    .rsplit(|c: char| c.is_whitespace())
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let Some(close) = matching_paren(rest, open) else {
                    break;
                };
                let inner = unquote(rest[open + 1..close].trim());
                match name.as_str() {
                    "url" => source.url = Some(inner),
                    "local" => source.local = Some(inner),
                    "format" => source.format = Some(inner.to_ascii_lowercase()),
                    _ => {}
                }
                rest = &rest[close + 1..];
            }
            if source.url.is_some() || source.local.is_some() {
                Some(source)
            } else {
                None
            }
        })
        .collect()
}

fn matching_paren(text: &str, open: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    for (i, &byte) in bytes.iter().enumerate().skip(open) {
        match quote {
            Some(q) => {
                if byte == q {
                    quote = None;
                }
            }
            None => match byte {
                b'"' | b'\'' => quote = Some(byte),
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            },
        }
    }
    None
}

fn split_top_level(value: &str, separator: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    for ch in value.chars() {
        match quote {
            Some(q) => {
                current.push(ch);
                if ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => {
                    quote = Some(ch);
                    current.push(ch);
                }
                '(' => {
                    depth += 1;
                    current.push(ch);
                }
                ')' => {
                    depth -= 1;
                    current.push(ch);
                }
                c if c == separator && depth == 0 => {
                    parts.push(std::mem::take(&mut current));
                }
                _ => current.push(ch),
            },
        }
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    parts
}

fn unquote(text: &str) -> String {
    let text = text.trim();
    let unquoted = if text.len() >= 2
        && ((text.starts_with('"') && text.ends_with('"'))
            || (text.starts_with('\'') && text.ends_with('\'')))
    {
        &text[1..text.len() - 1]
    } else {
        text
    };
    unquoted.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decls(css: &str) -> Vec<(String, String)> {
        crate::engine::parse_declarations(css)
    }

    #[test]
    fn parses_google_fonts_style_rule() {
        let face = font_face_from_declarations(&decls(
            "font-family: 'Inter'; font-style: normal; font-weight: 100 900; \
             font-display: swap; \
             src: url(https://fonts.gstatic.com/s/inter/v13/UcCO3FwrK3iLTeHuS_fvQtMwCp50KnMw2boKoduKmMEVuLyfAZ9hiA.woff2) format('woff2'); \
             unicode-range: U+0000-00FF, U+0131, U+4??;",
        ))
        .unwrap();
        assert_eq!(face.family, "Inter");
        assert_eq!(face.weight, (100, 900));
        assert!(!face.italic);
        assert_eq!(face.display, "swap");
        assert_eq!(face.sources.len(), 1);
        assert_eq!(face.sources[0].format.as_deref(), Some("woff2"));
        assert!(face.matches("inter", 700, false, 'A'));
        assert!(!face.matches("Inter", 700, false, '\u{4e2d}'));
        assert!(face.matches("Inter", 700, false, '\u{0410}'));
    }

    #[test]
    fn src_candidates_and_preferred_source() {
        let face = font_face_from_declarations(&decls(
            "font-family: Crab; \
             src: local('Crab Regular'), url(crab.woff2) format('woff2'), \
                  url(crab.woff) format('woff'), url(crab.ttf) format('truetype');",
        ))
        .unwrap();
        assert_eq!(face.sources.len(), 4);
        // local() wins; without it, decodable formats beat woff2.
        assert_eq!(
            face.preferred_source().unwrap().local.as_deref(),
            Some("Crab Regular")
        );
        let face = font_face_from_declarations(&decls(
            "font-family: Crab; src: url(crab.woff2) format('woff2'), url(crab.woff) format('woff');",
        ))
        .unwrap();
        assert_eq!(
            face.preferred_source().unwrap().url.as_deref(),
            Some("crab.woff")
        );
    }

    #[test]
    fn family_list_and_matching() {
        assert_eq!(
            parse_font_family_list("\"Helvetica Neue\", Arial, sans-serif"),
            vec!["Helvetica Neue", "Arial", "sans-serif"]
        );
        let faces = vec![
            font_face_from_declarations(&decls(
                "font-family: Crab; font-weight: 400; src: url(a.woff);",
            ))
            .unwrap(),
            font_face_from_declarations(&decls(
                "font-family: Crab; font-weight: 700; src: url(b.woff);",
            ))
            .unwrap(),
        ];
        let families = vec!["Missing".to_string(), "Crab".to_string()];
        let best = match_font(&faces, &families, 700, false, 'x').unwrap();
        assert_eq!(best.weight, (700, 700));
        assert!(match_font(&faces, &["Nope".into()], 400, false, 'x').is_none());
    }

    #[test]
    fn incomplete_rules_are_dropped() {
        assert!(font_face_from_declarations(&decls("src: url(a.woff);")).is_none());
        assert!(font_face_from_declarations(&decls("font-family: Crab;")).is_none());
    }
}
