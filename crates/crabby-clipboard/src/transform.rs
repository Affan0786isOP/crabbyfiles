//! Text transforms for clipboard entries: case conversion,
//! line operations, extraction, and encodings. Pure functions;
//! the GUI applies a transform by adding the result as a new
//! entry, so the original is never destroyed.
//!
//! Privacy: `apply` refuses sensitive entries outright. A
//! transform of a secret is still a secret, and results land
//! in history where they could be persisted; masking is
//! preserved by never producing the transformed secret at all.
//!
//! Honest limits: JSON minify validates with a strict
//! recursive-descent parser (depth-capped) and copies string,
//! number, and literal tokens verbatim; pretty-printing runs
//! the same validation, then structurally re-indents. Hex
//! decode accepts only an unseparated even-length hex string
//! (outer whitespace trimmed); embedded whitespace, `0x`
//! prefixes, and separators are refused as ambiguous. HTML stripping
//! removes tags and decodes the common entities; it is not a
//! sanitizer and must not be used as one.

use crate::model::Entry;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transform {
    Trim,
    Uppercase,
    Lowercase,
    TitleCase,
    SentenceCase,
    Slugify,
    SnakeCase,
    CamelCase,
    SortLines,
    DedupeLines,
    ReverseLines,
    StripHtml,
    ExtractUrls,
    ExtractEmails,
    ExtractNumbers,
    JsonPretty,
    JsonMinify,
    Base64Encode,
    Base64Decode,
    HexEncode,
    HexDecode,
    UrlEncode,
    UrlDecode,
    QuoteLines,
    MarkdownLink,
}

impl Transform {
    pub const ALL: [Transform; 25] = [
        Transform::Trim,
        Transform::Uppercase,
        Transform::Lowercase,
        Transform::TitleCase,
        Transform::SentenceCase,
        Transform::Slugify,
        Transform::SnakeCase,
        Transform::CamelCase,
        Transform::SortLines,
        Transform::DedupeLines,
        Transform::ReverseLines,
        Transform::StripHtml,
        Transform::ExtractUrls,
        Transform::ExtractEmails,
        Transform::ExtractNumbers,
        Transform::JsonPretty,
        Transform::JsonMinify,
        Transform::Base64Encode,
        Transform::Base64Decode,
        Transform::HexEncode,
        Transform::HexDecode,
        Transform::UrlEncode,
        Transform::UrlDecode,
        Transform::QuoteLines,
        Transform::MarkdownLink,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Transform::Trim => "Trim whitespace",
            Transform::Uppercase => "UPPERCASE",
            Transform::Lowercase => "lowercase",
            Transform::TitleCase => "Title Case",
            Transform::SentenceCase => "Sentence case",
            Transform::Slugify => "slugify",
            Transform::SnakeCase => "snake_case",
            Transform::CamelCase => "camelCase",
            Transform::SortLines => "Sort lines",
            Transform::DedupeLines => "Remove duplicate lines",
            Transform::ReverseLines => "Reverse lines",
            Transform::StripHtml => "Strip HTML tags",
            Transform::ExtractUrls => "Extract URLs",
            Transform::ExtractEmails => "Extract emails",
            Transform::ExtractNumbers => "Extract numbers",
            Transform::JsonPretty => "Pretty-print JSON",
            Transform::JsonMinify => "Minify JSON",
            Transform::Base64Encode => "Base64 encode",
            Transform::Base64Decode => "Base64 decode",
            Transform::HexEncode => "Hex encode",
            Transform::HexDecode => "Hex decode",
            Transform::UrlEncode => "URL encode",
            Transform::UrlDecode => "URL decode",
            Transform::QuoteLines => "Quote lines",
            Transform::MarkdownLink => "Markdown link",
        }
    }
}

/// Apply to an entry, refusing sensitive entries (see module
/// docs). Errors name the problem; nothing is mutated.
pub fn apply(entry: &Entry, transform: Transform) -> Result<String, String> {
    if entry.sensitive {
        return Err("sensitive entries cannot be transformed".into());
    }
    apply_text(&entry.text, transform)
}

pub fn apply_text(text: &str, transform: Transform) -> Result<String, String> {
    let out = match transform {
        Transform::Trim => text.trim().to_string(),
        Transform::Uppercase => text.to_uppercase(),
        Transform::Lowercase => text.to_lowercase(),
        Transform::TitleCase => title_case(text),
        Transform::SentenceCase => sentence_case(text),
        Transform::Slugify => slugify(text),
        Transform::SnakeCase => words(text).join("_").to_lowercase(),
        Transform::CamelCase => {
            let w = words(text);
            let mut s = String::new();
            for (i, word) in w.iter().enumerate() {
                let lower = word.to_lowercase();
                if i == 0 {
                    s.push_str(&lower);
                } else {
                    let mut chars = lower.chars();
                    if let Some(first) = chars.next() {
                        s.extend(first.to_uppercase());
                        s.push_str(chars.as_str());
                    }
                }
            }
            s
        }
        Transform::SortLines => {
            let mut lines: Vec<&str> = text.lines().collect();
            lines.sort_by_key(|l| l.to_lowercase());
            lines.join("\n")
        }
        Transform::DedupeLines => {
            let mut seen: Vec<&str> = Vec::new();
            for line in text.lines() {
                if !seen.contains(&line) {
                    seen.push(line);
                }
            }
            seen.join("\n")
        }
        Transform::ReverseLines => text.lines().rev().collect::<Vec<_>>().join("\n"),
        Transform::StripHtml => strip_html(text),
        Transform::ExtractUrls => extract(text, is_url_token).join("\n"),
        Transform::ExtractEmails => extract(text, is_email_token).join("\n"),
        Transform::ExtractNumbers => extract_numbers(text).join("\n"),
        Transform::JsonPretty => json_pretty(text)?,
        Transform::JsonMinify => json_minify(text)?,
        Transform::Base64Encode => base64_encode(text.as_bytes()),
        Transform::Base64Decode => {
            let bytes = base64_decode(text.trim())?;
            String::from_utf8(bytes).map_err(|_| "decoded bytes are not UTF-8 text".to_string())?
        }
        Transform::HexEncode => hex_encode(text.as_bytes()),
        Transform::HexDecode => {
            let bytes = hex_decode(text)?;
            String::from_utf8(bytes).map_err(|_| "decoded bytes are not UTF-8 text".to_string())?
        }
        Transform::UrlEncode => url_encode(text),
        Transform::UrlDecode => url_decode(text)?,
        Transform::QuoteLines => text
            .lines()
            .map(|l| format!("\"{}\"", l.replace('"', "\\\"")))
            .collect::<Vec<_>>()
            .join("\n"),
        Transform::MarkdownLink => {
            let t = text.trim();
            if is_url_token(t) {
                format!("[{t}]({t})")
            } else {
                return Err("entry is not a single URL".into());
            }
        }
    };
    if out.is_empty() && !text.trim().is_empty() {
        return Err(format!("{} found nothing to keep", transform.label()));
    }
    Ok(out)
}

/// Split into alphanumeric words, also breaking camelCase humps.
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut prev_lower = false;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if prev_lower && c.is_uppercase() && !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            prev_lower = c.is_lowercase() || c.is_ascii_digit();
            current.push(c);
        } else {
            prev_lower = false;
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn title_case(text: &str) -> String {
    text.split_inclusive(char::is_whitespace)
        .map(|chunk| {
            let mut chars = chunk.chars();
            match chars.next() {
                Some(first) => {
                    first.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase()
                }
                None => String::new(),
            }
        })
        .collect()
}

fn sentence_case(text: &str) -> String {
    let lower = text.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut capitalize = true;
    for c in lower.chars() {
        if capitalize && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            capitalize = false;
        } else {
            out.push(c);
            if matches!(c, '.' | '!' | '?') {
                capitalize = true;
            }
        }
    }
    out
}

fn slugify(text: &str) -> String {
    words(text).join("-").to_lowercase()
}

fn strip_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

fn tokens(text: &str) -> Vec<&str> {
    text.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '(' | ')'))
        .map(|t| t.trim_matches(|c| matches!(c, ',' | ';' | '.' | '!' | '?')))
        .filter(|t| !t.is_empty())
        .collect()
}

fn is_url_token(t: &str) -> bool {
    (t.starts_with("https://") || t.starts_with("http://")) && t.len() > 10 && t.contains('.')
}

fn is_email_token(t: &str) -> bool {
    match t.split_once('@') {
        Some((local, domain)) => {
            !local.is_empty()
                && domain.contains('.')
                && domain
                    .rsplit('.')
                    .next()
                    .map(|tld| tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic()))
                    .unwrap_or(false)
        }
        None => false,
    }
}

fn extract(text: &str, keep: fn(&str) -> bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tok in tokens(text) {
        if keep(tok) && !out.iter().any(|o| o == tok) {
            out.push(tok.to_string());
        }
    }
    out
}

fn extract_numbers(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit()
            || (c == '.' && current.chars().any(|d| d.is_ascii_digit()))
            || (c == '-'
                && current.is_empty()
                && chars.peek().map(|n| n.is_ascii_digit()).unwrap_or(false))
        {
            current.push(c);
        } else {
            if current.chars().any(|d| d.is_ascii_digit()) {
                out.push(current.trim_end_matches('.').to_string());
            }
            current.clear();
        }
    }
    if current.chars().any(|d| d.is_ascii_digit()) {
        out.push(current.trim_end_matches('.').to_string());
    }
    out
}

/// Structural JSON re-indent (2 spaces). Validates bracket
/// balance and string termination; rejects trailing content
/// after the top-level value. Not a full parser (see docs).
pub fn json_pretty(text: &str) -> Result<String, String> {
    // Strict validation first (numbers, keywords, bracket
    // matching); the re-indent below is purely structural.
    json_minify(text)?;
    let t = text.trim();
    if t.is_empty() {
        return Err("empty input".into());
    }
    let mut out = String::new();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut chars = t.chars().peekable();
    let mut top_done = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '{' | '[' => {
                depth += 1;
                out.push(c);
                if chars
                    .peek()
                    .map(|n| matches!(n, '}' | ']'))
                    .unwrap_or(false)
                {
                    // Empty container stays on one line.
                } else {
                    out.push('\n');
                    out.push_str(&"  ".repeat(depth));
                }
            }
            '}' | ']' => {
                if depth == 0 {
                    return Err("unbalanced closing bracket".into());
                }
                depth -= 1;
                if out.ends_with(['{', '[']) {
                    out.push(c);
                } else {
                    out.push('\n');
                    out.push_str(&"  ".repeat(depth));
                    out.push(c);
                }
                if depth == 0 {
                    top_done = true;
                }
            }
            ',' => {
                out.push_str(",\n");
                out.push_str(&"  ".repeat(depth));
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => {
                if top_done {
                    return Err("trailing content after JSON value".into());
                }
                out.push(c);
            }
        }
    }
    if in_string {
        return Err("unterminated string".into());
    }
    if depth != 0 {
        return Err("unbalanced brackets".into());
    }
    Ok(out)
}

/// Maximum JSON nesting depth accepted by `json_minify`;
/// deeper input is refused instead of recursing unboundedly.
const JSON_MAX_DEPTH: usize = 128;

/// Validate JSON strictly and return it minified: whitespace
/// outside strings is removed, while string contents (including
/// escapes), number spellings, and literals are copied verbatim.
/// Invalid input is refused with the reason; nothing is
/// partially emitted. Duplicate object keys are preserved.
pub fn json_minify(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut pos = 0usize;
    let mut out = String::with_capacity(text.len());
    json_skip_ws(bytes, &mut pos);
    if pos >= bytes.len() {
        return Err("empty input".into());
    }
    json_value(bytes, &mut pos, 0, &mut out)?;
    json_skip_ws(bytes, &mut pos);
    if pos != bytes.len() {
        return Err("trailing content after JSON value".into());
    }
    Ok(out)
}

fn json_skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\n' | b'\r') {
        *pos += 1;
    }
}

fn json_peek(bytes: &[u8], pos: usize) -> Result<u8, String> {
    bytes
        .get(pos)
        .copied()
        .ok_or_else(|| "unexpected end of JSON input".to_string())
}

fn json_value(bytes: &[u8], pos: &mut usize, depth: usize, out: &mut String) -> Result<(), String> {
    if depth > JSON_MAX_DEPTH {
        return Err(format!("JSON nested deeper than {JSON_MAX_DEPTH} levels"));
    }
    match json_peek(bytes, *pos)? {
        b'{' => {
            *pos += 1;
            out.push('{');
            json_skip_ws(bytes, pos);
            if json_peek(bytes, *pos)? == b'}' {
                *pos += 1;
                out.push('}');
                return Ok(());
            }
            loop {
                json_skip_ws(bytes, pos);
                if json_peek(bytes, *pos)? != b'"' {
                    return Err("object key must be a string".into());
                }
                json_string(bytes, pos, out)?;
                json_skip_ws(bytes, pos);
                if json_peek(bytes, *pos)? != b':' {
                    return Err("expected ':' after object key".into());
                }
                *pos += 1;
                out.push(':');
                json_skip_ws(bytes, pos);
                json_value(bytes, pos, depth + 1, out)?;
                json_skip_ws(bytes, pos);
                match json_peek(bytes, *pos)? {
                    b',' => {
                        *pos += 1;
                        out.push(',');
                    }
                    b'}' => {
                        *pos += 1;
                        out.push('}');
                        return Ok(());
                    }
                    _ => return Err("expected ',' or '}' in object".into()),
                }
            }
        }
        b'[' => {
            *pos += 1;
            out.push('[');
            json_skip_ws(bytes, pos);
            if json_peek(bytes, *pos)? == b']' {
                *pos += 1;
                out.push(']');
                return Ok(());
            }
            loop {
                json_skip_ws(bytes, pos);
                json_value(bytes, pos, depth + 1, out)?;
                json_skip_ws(bytes, pos);
                match json_peek(bytes, *pos)? {
                    b',' => {
                        *pos += 1;
                        out.push(',');
                    }
                    b']' => {
                        *pos += 1;
                        out.push(']');
                        return Ok(());
                    }
                    _ => return Err("expected ',' or ']' in array".into()),
                }
            }
        }
        b'"' => json_string(bytes, pos, out),
        b't' => json_literal(bytes, pos, "true", out),
        b'f' => json_literal(bytes, pos, "false", out),
        b'n' => json_literal(bytes, pos, "null", out),
        b'-' | b'0'..=b'9' => json_number(bytes, pos, out),
        other => Err(format!("unexpected character {:?} in JSON", other as char)),
    }
}

fn json_literal(
    bytes: &[u8],
    pos: &mut usize,
    literal: &str,
    out: &mut String,
) -> Result<(), String> {
    if bytes[*pos..].starts_with(literal.as_bytes()) {
        *pos += literal.len();
        out.push_str(literal);
        Ok(())
    } else {
        Err(format!("invalid JSON literal, expected {literal}"))
    }
}

/// Validate a string token and copy it verbatim, escapes and
/// all, so minifying never changes string contents.
fn json_string(bytes: &[u8], pos: &mut usize, out: &mut String) -> Result<(), String> {
    let start = *pos;
    *pos += 1; // opening quote, checked by caller
    loop {
        let b = json_peek(bytes, *pos).map_err(|_| "unterminated string".to_string())?;
        match b {
            b'"' => {
                *pos += 1;
                // The slice is a substring of a &str cut only at
                // ASCII quote boundaries, so it is valid UTF-8.
                out.push_str(std::str::from_utf8(&bytes[start..*pos]).unwrap_or_default());
                return Ok(());
            }
            b'\\' => {
                *pos += 1;
                match json_peek(bytes, *pos).map_err(|_| "unterminated string".to_string())? {
                    b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => *pos += 1,
                    b'u' => {
                        *pos += 1;
                        let unit = json_hex4(bytes, pos)?;
                        if (0xD800..0xDC00).contains(&unit) {
                            // High surrogate must pair with a low one.
                            if bytes.get(*pos) == Some(&b'\\') && bytes.get(*pos + 1) == Some(&b'u')
                            {
                                *pos += 2;
                                let low = json_hex4(bytes, pos)?;
                                if !(0xDC00..0xE000).contains(&low) {
                                    return Err("unpaired surrogate in \\u escape".into());
                                }
                            } else {
                                return Err("unpaired surrogate in \\u escape".into());
                            }
                        } else if (0xDC00..0xE000).contains(&unit) {
                            return Err("unpaired surrogate in \\u escape".into());
                        }
                    }
                    _ => return Err("invalid escape in string".into()),
                }
            }
            0x00..=0x1F => return Err("unescaped control character in string".into()),
            _ => *pos += 1,
        }
    }
}

fn json_hex4(bytes: &[u8], pos: &mut usize) -> Result<u32, String> {
    let mut value = 0u32;
    for _ in 0..4 {
        let b = json_peek(bytes, *pos).map_err(|_| "truncated \\u escape".to_string())?;
        let digit = (b as char)
            .to_digit(16)
            .ok_or_else(|| "invalid hex digit in \\u escape".to_string())?;
        value = value * 16 + digit;
        *pos += 1;
    }
    Ok(value)
}

fn json_number(bytes: &[u8], pos: &mut usize, out: &mut String) -> Result<(), String> {
    let start = *pos;
    if json_peek(bytes, *pos)? == b'-' {
        *pos += 1;
    }
    match json_peek(bytes, *pos)? {
        b'0' => *pos += 1,
        b'1'..=b'9' => {
            while matches!(bytes.get(*pos), Some(b'0'..=b'9')) {
                *pos += 1;
            }
        }
        _ => return Err("invalid JSON number".into()),
    }
    if bytes.get(*pos) == Some(&b'.') {
        *pos += 1;
        if !matches!(bytes.get(*pos), Some(b'0'..=b'9')) {
            return Err("invalid JSON number: fraction needs a digit".into());
        }
        while matches!(bytes.get(*pos), Some(b'0'..=b'9')) {
            *pos += 1;
        }
    }
    if matches!(bytes.get(*pos), Some(b'e' | b'E')) {
        *pos += 1;
        if matches!(bytes.get(*pos), Some(b'+' | b'-')) {
            *pos += 1;
        }
        if !matches!(bytes.get(*pos), Some(b'0'..=b'9')) {
            return Err("invalid JSON number: exponent needs a digit".into());
        }
        while matches!(bytes.get(*pos), Some(b'0'..=b'9')) {
            *pos += 1;
        }
    }
    out.push_str(std::str::from_utf8(&bytes[start..*pos]).unwrap_or_default());
    Ok(())
}

const HEX: &[u8; 16] = b"0123456789abcdef";

pub fn hex_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 2);
    for b in data {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

/// Decode an unseparated hex string. Outer whitespace is
/// trimmed; embedded whitespace, separators, and `0x` prefixes
/// are refused as ambiguous rather than guessed at.
pub fn hex_decode(text: &str) -> Result<Vec<u8>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("empty hex input".into());
    }
    if t.bytes().any(|b| b.is_ascii_whitespace()) {
        return Err("hex input contains whitespace; remove separators first".into());
    }
    if t.len() % 2 != 0 {
        return Err("hex length must be even".into());
    }
    let bytes = t.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = (pair[0] as char)
            .to_digit(16)
            .ok_or_else(|| format!("invalid hex character {:?}", pair[0] as char))?;
        let lo = (pair[1] as char)
            .to_digit(16)
            .ok_or_else(|| format!("invalid hex character {:?}", pair[1] as char))?;
        out.push(((hi << 4) | lo) as u8);
    }
    Ok(out)
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0] as u32,
            *chunk.get(1).unwrap_or(&0) as u32,
            *chunk.get(2).unwrap_or(&0) as u32,
        ];
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.len() % 4 != 0 {
        return Err("base64 length must be a multiple of 4".into());
    }
    let val = |b: u8| -> Result<u32, String> {
        match b {
            b'A'..=b'Z' => Ok((b - b'A') as u32),
            b'a'..=b'z' => Ok((b - b'a' + 26) as u32),
            b'0'..=b'9' => Ok((b - b'0' + 52) as u32),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("invalid base64 character {:?}", b as char)),
        }
    };
    let mut out = Vec::new();
    for chunk in clean.chunks(4) {
        let pad = chunk.iter().filter(|b| **b == b'=').count();
        if pad > 2 {
            return Err("too much base64 padding".into());
        }
        let mut n = 0u32;
        for (i, b) in chunk.iter().enumerate() {
            n |= if *b == b'=' { 0 } else { val(*b)? } << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

fn url_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn url_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                if i + 2 >= bytes.len() {
                    return Err("truncated % escape".into());
                }
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3])
                    .map_err(|_| "invalid % escape".to_string())?;
                out.push(
                    u8::from_str_radix(hex, 16).map_err(|_| format!("invalid % escape %{hex}"))?,
                );
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| "decoded bytes are not UTF-8 text".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{History, Source};

    #[test]
    fn case_and_word_transforms() {
        assert_eq!(
            apply_text("hello brave world", Transform::TitleCase).unwrap(),
            "Hello Brave World"
        );
        assert_eq!(
            apply_text("HELLO WORLD. HOW ARE YOU?", Transform::SentenceCase).unwrap(),
            "Hello world. How are you?"
        );
        assert_eq!(
            apply_text("Hello, Brave World!", Transform::Slugify).unwrap(),
            "hello-brave-world"
        );
        assert_eq!(
            apply_text("camelCase already", Transform::SnakeCase).unwrap(),
            "camel_case_already"
        );
        assert_eq!(
            apply_text("snake_case words", Transform::CamelCase).unwrap(),
            "snakeCaseWords"
        );
    }

    #[test]
    fn line_and_extract_transforms() {
        assert_eq!(
            apply_text("banana\nApple\ncherry", Transform::SortLines).unwrap(),
            "Apple\nbanana\ncherry"
        );
        assert_eq!(
            apply_text("a\nb\na\nc\nb", Transform::DedupeLines).unwrap(),
            "a\nb\nc"
        );
        let text = "see https://example.com/x, mail hello@crabbyfiles.com or https://example.com/x";
        assert_eq!(
            apply_text(text, Transform::ExtractUrls).unwrap(),
            "https://example.com/x"
        );
        assert_eq!(
            apply_text(text, Transform::ExtractEmails).unwrap(),
            "hello@crabbyfiles.com"
        );
        assert_eq!(
            apply_text("paid 12.50 for 3 items, -4 due", Transform::ExtractNumbers).unwrap(),
            "12.50\n3\n-4"
        );
        assert_eq!(
            apply_text("<p>Hello <b>world</b> &amp; crab</p>", Transform::StripHtml).unwrap(),
            "Hello world & crab"
        );
        assert!(apply_text("no links here", Transform::ExtractUrls).is_err());
    }

    #[test]
    fn encodings_roundtrip() {
        // RFC 4648 test vectors.
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_decode("Zm9vYmFy").unwrap(), b"foobar");
        assert!(base64_decode("Zm9").is_err());
        assert!(base64_decode("Zm$v").is_err());
        let enc = apply_text("a b&c=d", Transform::UrlEncode).unwrap();
        assert_eq!(enc, "a%20b%26c%3Dd");
        assert_eq!(apply_text(&enc, Transform::UrlDecode).unwrap(), "a b&c=d");
        assert!(apply_text("%zz", Transform::UrlDecode).is_err());
    }

    #[test]
    fn json_pretty_and_errors() {
        let pretty = json_pretty(r#"{"a":1,"b":[true,null],"c":{}}"#).unwrap();
        assert!(pretty.contains("\"a\": 1"), "{pretty}");
        assert!(pretty.contains("\"c\": {}"), "{pretty}");
        assert!(json_pretty("{").is_err());
        assert!(json_pretty(r#"{"a":"x}"#).is_err());
        assert!(json_pretty("{} extra").is_err());
    }

    #[test]
    fn hex_roundtrip_and_refusals() {
        assert_eq!(hex_encode(b"foo"), "666f6f");
        assert_eq!(hex_encode(b""), "");
        assert_eq!(
            apply_text("héllo", Transform::HexEncode).unwrap(),
            "68c3a96c6c6f"
        );
        assert_eq!(hex_decode("666F6f").unwrap(), b"foo");
        assert_eq!(
            apply_text(" 68656c6c6f\n", Transform::HexDecode).unwrap(),
            "hello"
        );
        // Odd length, non-hex, embedded whitespace/separators,
        // 0x prefix, and empty input are refused, never guessed.
        for bad in [
            "666", "66zz", "66 6f", "66\n6f", "66:6f", "0x666f", "", "  ",
        ] {
            assert!(hex_decode(bad).is_err(), "{bad:?} must be refused");
        }
        // Valid hex that is not UTF-8 text is refused as text.
        assert!(apply_text("fffe", Transform::HexDecode).is_err());
    }

    #[test]
    fn json_minify_preserves_tokens_and_refuses_invalid() {
        assert_eq!(
            json_minify(r#"{ "a" : [ 1 , 2.50e+3 , true , null ] , "b" : { } }"#).unwrap(),
            r#"{"a":[1,2.50e+3,true,null],"b":{}}"#
        );
        // String contents are copied exactly: spaces, escapes,
        // and \u sequences survive untouched.
        assert_eq!(
            json_minify(r#"{ "s" : "a b \"q\" \u0041\n" }"#).unwrap(),
            r#"{"s":"a b \"q\" \u0041\n"}"#
        );
        assert_eq!(json_minify(" [ ] ").unwrap(), "[]");
        assert_eq!(json_minify("-0.5E-2").unwrap(), "-0.5E-2");
        assert_eq!(
            apply_text(r#"{ "a" : 1 }"#, Transform::JsonMinify).unwrap(),
            r#"{"a":1}"#
        );
        for bad in [
            "",
            "{",
            r#"{"a":1,}"#,
            "{'a':1}",
            "{a:1}",
            "[1,]",
            "01",
            "+1",
            ".5",
            "1.",
            "1e",
            "NaN",
            "tru",
            "{} extra",
            "1 2",
            "{[}]",
            r#"{"a":"x}"#,
            r#"{"a":"\x"}"#,
            r#"{"a":"\ud800"}"#,
            r#"{"a":"\udc00"}"#,
            "[1 2]",
            r#"{"a" 1}"#,
        ] {
            assert!(json_minify(bad).is_err(), "{bad:?} must be refused");
        }
        // Unescaped control character inside a string.
        assert!(json_minify("{\"a\":\"x\ty\"}").is_err());
        // Deep nesting is refused, not a stack overflow.
        let deep = "[".repeat(JSON_MAX_DEPTH + 10);
        assert!(json_minify(&deep).is_err());
        // Pretty-printing shares the strict validation now.
        assert!(json_pretty("{[}]").is_err());
        assert!(json_pretty(r#"{"a":01}"#).is_err());
    }

    #[test]
    fn sensitive_entries_are_refused() {
        let mut h = History::new(10);
        h.add(
            &["ghp", "_1234567890abcdef"].concat(),
            Source::Captured,
            100,
        );
        let entry = &h.entries[0];
        assert!(entry.sensitive);
        for t in Transform::ALL {
            assert!(apply(entry, t).is_err(), "{t:?} must refuse secrets");
        }
        // Non-sensitive entries transform fine.
        h.add("hello world", Source::Manual, 101);
        assert_eq!(
            apply(&h.entries[0], Transform::Uppercase).unwrap(),
            "HELLO WORLD"
        );
    }
}
