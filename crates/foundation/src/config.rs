//! A small TOML-subset parser/serializer for application settings.
//!
//! Supported: `[section]` and `[nested.section]` headers, `key = value`
//! with string (basic `"..."` with escapes, and literal `'...'`), integer,
//! float, boolean, and arrays of values (nested arrays allowed), `#`
//! comments, and dotted keys (`a.b = 1`). This is deliberately a subset —
//! enough for settings files, with deterministic serialization so
//! round-tripping a parsed config is stable.

use std::collections::BTreeMap;
use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    String(String),
    Integer(i64),
    Float(f64),
    Bool(bool),
    Array(Vec<Value>),
    Table(BTreeMap<String, Value>),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Integer(i) => Some(*i),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }
    pub fn as_table(&self) -> Option<&BTreeMap<String, Value>> {
        match self {
            Value::Table(t) => Some(t),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "config error at line {}: {}", self.line, self.message)
    }
}
impl std::error::Error for ConfigError {}

/// A parsed settings document: a root table of values/sections.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    root: BTreeMap<String, Value>,
}

impl Config {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn parse(text: &str) -> Result<Config, ConfigError> {
        let mut config = Config::new();
        let mut current_path: Vec<String> = Vec::new();
        for (idx, raw_line) in text.lines().enumerate() {
            let line_no = idx + 1;
            let line = strip_comment(raw_line).trim().to_string();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix('[') {
                let Some(inner) = rest.strip_suffix(']') else {
                    return Err(err(line_no, "unterminated section header"));
                };
                current_path = parse_key_path(inner.trim())
                    .ok_or_else(|| err(line_no, "invalid section name"))?;
                // Ensure the section table exists.
                config.ensure_table(&current_path);
                continue;
            }
            let Some(eq) = find_unquoted(&line, '=') else {
                return Err(err(line_no, "expected `key = value`"));
            };
            let key_part = line[..eq].trim();
            let value_part = line[eq + 1..].trim();
            let keys = parse_key_path(key_part).ok_or_else(|| err(line_no, "invalid key"))?;
            if value_part.is_empty() {
                return Err(err(line_no, "missing value"));
            }
            let mut parser = ValueParser {
                chars: value_part.chars().collect(),
                pos: 0,
                line: line_no,
            };
            let value = parser.parse_value()?;
            parser.skip_ws();
            if parser.pos != parser.chars.len() {
                return Err(err(line_no, "trailing characters after value"));
            }
            let mut full_path = current_path.clone();
            full_path.extend(keys);
            config.set_path(&full_path, value);
        }
        Ok(config)
    }

    /// Look up by dotted path, e.g. `config.get("ui.theme")`.
    pub fn get(&self, path: &str) -> Option<&Value> {
        let mut current: Option<&Value> = None;
        let mut table = &self.root;
        for (i, part) in path.split('.').enumerate() {
            let value = table.get(part)?;
            if i == path.split('.').count() - 1 {
                current = Some(value);
            } else {
                table = value.as_table()?;
            }
        }
        current
    }

    pub fn get_string(&self, path: &str) -> Option<&str> {
        self.get(path).and_then(Value::as_str)
    }
    pub fn get_int(&self, path: &str) -> Option<i64> {
        self.get(path).and_then(Value::as_int)
    }
    pub fn get_bool(&self, path: &str) -> Option<bool> {
        self.get(path).and_then(Value::as_bool)
    }
    pub fn get_array(&self, path: &str) -> Option<&[Value]> {
        self.get(path).and_then(Value::as_array)
    }

    /// Set by dotted path, creating intermediate tables.
    pub fn set(&mut self, path: &str, value: Value) {
        let keys: Vec<String> = path.split('.').map(|s| s.to_string()).collect();
        self.set_path(&keys, value);
    }

    fn set_path(&mut self, path: &[String], value: Value) {
        fn insert(table: &mut BTreeMap<String, Value>, path: &[String], value: Value) {
            if path.len() == 1 {
                table.insert(path[0].clone(), value);
                return;
            }
            let entry = table
                .entry(path[0].clone())
                .or_insert_with(|| Value::Table(BTreeMap::new()));
            if !matches!(entry, Value::Table(_)) {
                *entry = Value::Table(BTreeMap::new());
            }
            if let Value::Table(inner) = entry {
                insert(inner, &path[1..], value);
            }
        }
        if !path.is_empty() {
            insert(&mut self.root, path, value);
        }
    }

    fn ensure_table(&mut self, path: &[String]) {
        if path.is_empty() {
            return;
        }
        if self.get(&path.join(".")).is_none() {
            self.set_path(path, Value::Table(BTreeMap::new()));
        }
    }

    /// Overlay `other` onto `self`: tables merge recursively, every
    /// other value replaces. Keys only in `self` are preserved, so a
    /// writer that owns a subset of a shared settings file (shell vs
    /// explorer vs extension modules, all reachable through one
    /// `CRABBY_SETTINGS_FILE`) can save without clobbering the rest.
    pub fn merge(&mut self, other: &Config) {
        fn merge_into(dst: &mut BTreeMap<String, Value>, src: &BTreeMap<String, Value>) {
            for (key, value) in src {
                match (dst.get_mut(key), value) {
                    (Some(Value::Table(dst_inner)), Value::Table(src_inner)) => {
                        merge_into(dst_inner, src_inner);
                    }
                    _ => {
                        dst.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        merge_into(&mut self.root, &other.root);
    }

    /// All leaf (non-table) entries as dotted keys, sorted.
    /// Used by settings export/import/reset to diff and redact
    /// whole documents without reaching into the table tree.
    pub fn flatten(&self) -> Vec<(String, Value)> {
        fn walk(path: &str, table: &BTreeMap<String, Value>, out: &mut Vec<(String, Value)>) {
            for (key, value) in table {
                let full = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                match value {
                    Value::Table(inner) => walk(&full, inner, out),
                    leaf => out.push((full, leaf.clone())),
                }
            }
        }
        let mut out = Vec::new();
        walk("", &self.root, &mut out);
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Remove the leaf (or table) at a dotted path. Returns true
    /// when something was removed. Empty parent tables are pruned
    /// so serialization never leaves hollow sections behind.
    pub fn remove(&mut self, path: &str) -> bool {
        fn remove_from(table: &mut BTreeMap<String, Value>, parts: &[&str]) -> bool {
            if parts.len() == 1 {
                return table.remove(parts[0]).is_some();
            }
            let removed = match table.get_mut(parts[0]) {
                Some(Value::Table(inner)) => remove_from(inner, &parts[1..]),
                _ => false,
            };
            if removed {
                if matches!(table.get(parts[0]), Some(Value::Table(inner)) if inner.is_empty()) {
                    table.remove(parts[0]);
                }
            }
            removed
        }
        let parts: Vec<&str> = path.split('.').collect();
        !parts.is_empty() && remove_from(&mut self.root, &parts)
    }

    /// Deterministic serialization: root scalars first, then sections
    /// sorted by name (BTreeMap order), nested sections flattened to
    /// dotted headers.
    pub fn serialize(&self) -> String {
        let mut out = String::new();
        write_table(&mut out, &[], &self.root);
        out
    }
}

fn write_table(out: &mut String, path: &[String], table: &BTreeMap<String, Value>) {
    // Scalars/arrays first.
    let mut wrote_scalar = false;
    for (key, value) in table {
        if !matches!(value, Value::Table(_)) {
            out.push_str(&format!("{} = {}\n", format_key(key), format_value(value)));
            wrote_scalar = true;
        }
    }
    for (key, value) in table {
        if let Value::Table(inner) = value {
            let mut child_path = path.to_vec();
            child_path.push(key.clone());
            let has_scalars = inner.values().any(|v| !matches!(v, Value::Table(_)));
            let has_tables = inner.values().any(|v| matches!(v, Value::Table(_)));
            if has_scalars || !has_tables {
                if wrote_scalar || !out.is_empty() {
                    out.push('\n');
                }
                let header: Vec<String> = child_path.iter().map(|k| format_key(k)).collect();
                out.push_str(&format!("[{}]\n", header.join(".")));
                wrote_scalar = true;
            }
            write_table(out, &child_path, inner);
        }
    }
}

fn format_key(key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        key.to_string()
    } else {
        format_string(key)
    }
}

fn format_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn format_value(value: &Value) -> String {
    match value {
        Value::String(s) => format_string(s),
        Value::Integer(i) => i.to_string(),
        Value::Float(f) => {
            if f.fract() == 0.0 && f.is_finite() {
                format!("{f:.1}")
            } else {
                f.to_string()
            }
        }
        Value::Bool(b) => b.to_string(),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(format_value).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Table(_) => "{}".to_string(),
    }
}

fn err(line: usize, message: &str) -> ConfigError {
    ConfigError {
        line,
        message: message.to_string(),
    }
}

fn strip_comment(line: &str) -> &str {
    let mut in_basic = false;
    let mut in_literal = false;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' if in_basic => escaped = true,
            '"' if !in_literal => in_basic = !in_basic,
            '\'' if !in_basic => in_literal = !in_literal,
            '#' if !in_basic && !in_literal => return &line[..i],
            _ => {}
        }
    }
    line
}

fn find_unquoted(line: &str, target: char) -> Option<usize> {
    let mut in_basic = false;
    let mut in_literal = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' if !in_literal => in_basic = !in_basic,
            '\'' if !in_basic => in_literal = !in_literal,
            c if c == target && !in_basic && !in_literal => return Some(i),
            _ => {}
        }
    }
    None
}

fn parse_key_path(text: &str) -> Option<Vec<String>> {
    // Split on dots that are not inside a quoted key segment, so
    // `"my.plugin" = [...]` is one key (plugin ids may contain dots).
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_basic = false;
    let mut in_literal = false;
    for c in text.chars() {
        match c {
            '"' if !in_literal => {
                in_basic = !in_basic;
                cur.push(c);
            }
            '\'' if !in_basic => {
                in_literal = !in_literal;
                cur.push(c);
            }
            '.' if !in_basic && !in_literal => {
                parts.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    if in_basic || in_literal {
        return None;
    }
    parts.push(cur);
    let mut keys = Vec::new();
    for part in &parts {
        let part = part.as_str();
        let part = part.trim();
        if part.is_empty() {
            return None;
        }
        if let Some(stripped) = part.strip_prefix('"').and_then(|p| p.strip_suffix('"')) {
            keys.push(stripped.to_string());
        } else if part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            keys.push(part.to_string());
        } else {
            return None;
        }
    }
    Some(keys)
}

struct ValueParser {
    chars: Vec<char>,
    pos: usize,
    line: usize,
}

impl ValueParser {
    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<Value, ConfigError> {
        self.skip_ws();
        match self.peek() {
            Some('"') => Ok(Value::String(self.parse_basic_string()?)),
            Some('\'') => Ok(Value::String(self.parse_literal_string()?)),
            Some('[') => self.parse_array(),
            Some(_) => self.parse_scalar(),
            None => Err(err(self.line, "missing value")),
        }
    }

    fn parse_basic_string(&mut self) -> Result<String, ConfigError> {
        self.pos += 1; // opening quote
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return Err(err(self.line, "unterminated string"));
            };
            self.pos += 1;
            match c {
                '"' => return Ok(out),
                '\\' => {
                    let Some(esc) = self.peek() else {
                        return Err(err(self.line, "unterminated escape"));
                    };
                    self.pos += 1;
                    match esc {
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        'u' => {
                            let hex: String = self.chars[self.pos..].iter().take(4).collect();
                            if hex.len() < 4 {
                                return Err(err(self.line, "bad \\u escape"));
                            }
                            let code = u32::from_str_radix(&hex, 16)
                                .map_err(|_| err(self.line, "bad \\u escape"))?;
                            out.push(
                                char::from_u32(code)
                                    .ok_or_else(|| err(self.line, "bad \\u escape"))?,
                            );
                            self.pos += 4;
                        }
                        _ => return Err(err(self.line, "unknown escape")),
                    }
                }
                c => out.push(c),
            }
        }
    }

    fn parse_literal_string(&mut self) -> Result<String, ConfigError> {
        self.pos += 1;
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c == '\'' {
                let s: String = self.chars[start..self.pos].iter().collect();
                self.pos += 1;
                return Ok(s);
            }
            self.pos += 1;
        }
        Err(err(self.line, "unterminated literal string"))
    }

    fn parse_array(&mut self) -> Result<Value, ConfigError> {
        self.pos += 1; // [
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                Some(']') => {
                    self.pos += 1;
                    return Ok(Value::Array(items));
                }
                None => return Err(err(self.line, "unterminated array")),
                _ => {
                    items.push(self.parse_value()?);
                    self.skip_ws();
                    match self.peek() {
                        Some(',') => {
                            self.pos += 1;
                        }
                        Some(']') => {}
                        _ => return Err(err(self.line, "expected `,` or `]` in array")),
                    }
                }
            }
        }
    }

    fn parse_scalar(&mut self) -> Result<Value, ConfigError> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c == ',' || c == ']' || c.is_whitespace() {
                break;
            }
            self.pos += 1;
        }
        let token: String = self.chars[start..self.pos].iter().collect();
        match token.as_str() {
            "true" => return Ok(Value::Bool(true)),
            "false" => return Ok(Value::Bool(false)),
            _ => {}
        }
        let cleaned = token.replace('_', "");
        if let Ok(i) = cleaned.parse::<i64>() {
            return Ok(Value::Integer(i));
        }
        if let Some(hex) = cleaned.strip_prefix("0x") {
            if let Ok(i) = i64::from_str_radix(hex, 16) {
                return Ok(Value::Integer(i));
            }
        }
        if let Ok(f) = cleaned.parse::<f64>() {
            if cleaned.chars().any(|c| c == '.' || c == 'e' || c == 'E') {
                return Ok(Value::Float(f));
            }
        }
        Err(err(self.line, &format!("invalid value `{token}`")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_get() {
        let text = r#"
            # CrabbyFiles settings
            title = "My Explorer #1"
            count = 42
            ratio = 1.5
            enabled = true
            tags = ["work", "urgent", 3, false]

            [ui]
            theme = "dark"
            font_size = 14

            [ui.sidebar]
            width = 220
            pinned = ['Home', 'Downloads']

            [network.share]
            visibility = "trusted"
        "#;
        let config = Config::parse(text).unwrap();
        assert_eq!(config.get_string("title"), Some("My Explorer #1"));
        assert_eq!(config.get_int("count"), Some(42));
        assert_eq!(config.get_bool("enabled"), Some(true));
        assert_eq!(config.get_string("ui.theme"), Some("dark"));
        assert_eq!(config.get_int("ui.font_size"), Some(14));
        assert_eq!(config.get_int("ui.sidebar.width"), Some(220));
        assert_eq!(
            config.get_string("network.share.visibility"),
            Some("trusted")
        );
        let tags = config.get_array("tags").unwrap();
        assert_eq!(tags.len(), 4);
        assert_eq!(tags[0].as_str(), Some("work"));
        assert_eq!(tags[2].as_int(), Some(3));
        assert!(config.get("missing.key").is_none());
    }

    #[test]
    fn round_trip() {
        let mut config = Config::new();
        config.set("title", Value::String("Hello \"World\"\nline2".into()));
        config.set("count", Value::Integer(-7));
        config.set("enabled", Value::Bool(false));
        config.set(
            "tags",
            Value::Array(vec![
                Value::String("a".into()),
                Value::Integer(1),
                Value::Array(vec![Value::Bool(true)]),
            ]),
        );
        config.set("ui.theme", Value::String("light".into()));
        config.set("ui.sidebar.width", Value::Integer(200));
        config.set("empty_section.marker", Value::Integer(0));

        let text = config.serialize();
        let reparsed = Config::parse(&text).unwrap();
        assert_eq!(reparsed, config);
        // Serialization is stable.
        assert_eq!(reparsed.serialize(), text);
    }

    #[test]
    fn dotted_keys_and_escapes() {
        let config = Config::parse("a.b.c = \"x\\ty\\u0041\"\nplain = 'C:\\path'\n").unwrap();
        assert_eq!(config.get_string("a.b.c"), Some("x\tyA"));
        assert_eq!(config.get_string("plain"), Some("C:\\path"));
    }

    #[test]
    fn merge_preserves_unknown_keys() {
        // Shared-file writers: shell keys overlay, explorer and
        // extension keys already on disk survive untouched.
        let mut disk = Config::parse(
            "[appearance]\ntheme = \"dark\"\n[personalization]\ntheme = \"glass\"\n[ext.gaming.game]\nmode = \"on\"\n",
        )
        .unwrap();
        let mut shell = Config::new();
        shell.set("personalization.theme", Value::String("light".into()));
        shell.set("display.brightness_pct", Value::Integer(70));
        disk.merge(&shell);
        assert_eq!(disk.get_string("personalization.theme"), Some("light"));
        assert_eq!(disk.get_string("appearance.theme"), Some("dark"));
        assert_eq!(disk.get_string("ext.gaming.game.mode"), Some("on"));
        assert_eq!(disk.get_int("display.brightness_pct"), Some(70));
        // A scalar replacing a table (and vice versa) still wins.
        let mut other = Config::new();
        other.set("appearance", Value::String("flat".into()));
        disk.merge(&other);
        assert_eq!(disk.get_string("appearance"), Some("flat"));
    }

    #[test]
    fn flatten_and_remove_round_trip() {
        let mut c = Config::parse("[a.b]\nx = 1\ny = \"s\"\n[a]\nz = true\n").unwrap();
        let keys: Vec<String> = c.flatten().into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, vec!["a.b.x", "a.b.y", "a.z"]);
        assert!(c.remove("a.b.x"));
        assert!(!c.remove("a.b.x"));
        assert!(c.remove("a.b.y"));
        // Hollow [a.b] section pruned; sibling survives.
        assert_eq!(c.get_bool("a.z"), Some(true));
        assert!(!c.serialize().contains("[a.b]"));
    }

    #[test]
    fn errors_are_reported() {
        assert!(Config::parse("key = ").is_err());
        assert!(Config::parse("[unterminated").is_err());
        assert!(Config::parse("key = \"unterminated").is_err());
        assert!(Config::parse("not a setting").is_err());
        let e = Config::parse("ok = 1\nbad line here\n").unwrap_err();
        assert_eq!(e.line, 2);
    }
}
