//! Leap-13 structured-data depth: a queryable value model
//! with parsers and emitters for JSON, a YAML subset and a
//! TOML subset, conversion between the three, and a
//! JSONPath-lite query language (`$.a.b[0]`, `[*]`,
//! recursive `..name`, slices, and `[?(@.price < 10)]`
//! filters) that returns values with their concrete paths.
//!
//! Subset honesty: YAML covers block/flow mappings and
//! sequences, quoted and plain scalars and comments;
//! anchors, aliases, tags and block scalars are refused
//! with a clear error rather than misparsed. TOML covers
//! key/value pairs, tables, array-of-tables, dotted keys,
//! inline tables, arrays and the scalar types (datetimes
//! are preserved as strings). Object key order is preserved
//! as written; duplicate keys are counted (JSON/YAML keep
//! the last, TOML refuses, matching each format's culture).
//!
//! Privacy: entry wrappers refuse sensitive entries and
//! refuse to emit output that looks sensitive, so a config
//! blob containing a secret cannot be laundered into
//! another format through this module.
//!
//! Hostile-input stance: input size, nesting depth, node
//! count, query result count and output size are capped;
//! parsers are iterative-or-bounded-recursive and never
//! panic on malformed input.

use std::collections::HashMap;

use crate::model::{looks_sensitive, Entry};

pub const MAX_DATA_INPUT_BYTES: usize = 262_144;
pub const MAX_DATA_OUTPUT_BYTES: usize = 524_288;
pub const MAX_DATA_DEPTH: usize = 64;
pub const MAX_DATA_NODES: usize = 50_000;
pub const MAX_QUERY_RESULTS: usize = 1_000;
const MAX_QUERY_VISITS: usize = 100_000;

#[derive(Clone, Debug, PartialEq)]
pub enum DataValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Arr(Vec<DataValue>),
    Obj(Vec<(String, DataValue)>),
}

impl DataValue {
    pub fn type_name(&self) -> &'static str {
        match self {
            DataValue::Null => "null",
            DataValue::Bool(_) => "bool",
            DataValue::Int(_) => "int",
            DataValue::Float(_) => "float",
            DataValue::Str(_) => "string",
            DataValue::Arr(_) => "array",
            DataValue::Obj(_) => "object",
        }
    }
    pub fn get(&self, key: &str) -> Option<&DataValue> {
        match self {
            DataValue::Obj(pairs) => pairs.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn node_count(&self) -> usize {
        match self {
            DataValue::Arr(items) => 1 + items.iter().map(|v| v.node_count()).sum::<usize>(),
            DataValue::Obj(pairs) => 1 + pairs.iter().map(|(_, v)| v.node_count()).sum::<usize>(),
            _ => 1,
        }
    }
    pub fn depth(&self) -> usize {
        match self {
            DataValue::Arr(items) => 1 + items.iter().map(|v| v.depth()).max().unwrap_or(0),
            DataValue::Obj(pairs) => 1 + pairs.iter().map(|(_, v)| v.depth()).max().unwrap_or(0),
            _ => 1,
        }
    }
    fn as_f64(&self) -> Option<f64> {
        match self {
            DataValue::Int(i) => Some(*i as f64),
            DataValue::Float(f) => Some(*f),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataFormat {
    Json,
    Yaml,
    Toml,
}

impl DataFormat {
    pub fn from_token(token: &str) -> Option<DataFormat> {
        match token {
            "json" => Some(DataFormat::Json),
            "yaml" | "yml" => Some(DataFormat::Yaml),
            "toml" => Some(DataFormat::Toml),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            DataFormat::Json => "json",
            DataFormat::Yaml => "yaml",
            DataFormat::Toml => "toml",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParseOutcome {
    pub value: DataValue,
    pub duplicate_keys: usize,
    pub nodes: usize,
    pub depth: usize,
}

fn check_input(text: &str) -> Result<(), String> {
    if text.len() > MAX_DATA_INPUT_BYTES {
        return Err("data input exceeds cap".into());
    }
    Ok(())
}

fn outcome(value: DataValue, duplicate_keys: usize) -> Result<ParseOutcome, String> {
    let nodes = value.node_count();
    if nodes > MAX_DATA_NODES {
        return Err("data value has too many nodes".into());
    }
    let depth = value.depth();
    Ok(ParseOutcome {
        value,
        duplicate_keys,
        nodes,
        depth,
    })
}

// ------------------------------------------------------------------- JSON

struct JsonParser<'a> {
    bytes: &'a [u8],
    at: usize,
    duplicates: usize,
    nodes: usize,
}

impl<'a> JsonParser<'a> {
    fn ws(&mut self) {
        while self.at < self.bytes.len()
            && matches!(self.bytes[self.at], b' ' | b'\t' | b'\n' | b'\r')
        {
            self.at += 1;
        }
    }
    fn peek(&self) -> Result<u8, String> {
        self.bytes
            .get(self.at)
            .copied()
            .ok_or_else(|| "unexpected end of JSON".to_string())
    }
    fn expect(&mut self, byte: u8) -> Result<(), String> {
        self.ws();
        if self.peek()? == byte {
            self.at += 1;
            Ok(())
        } else {
            Err(format!("expected '{}' in JSON", byte as char))
        }
    }
    fn value(&mut self, depth: usize) -> Result<DataValue, String> {
        if depth > MAX_DATA_DEPTH {
            return Err("JSON nested too deeply".into());
        }
        self.nodes += 1;
        if self.nodes > MAX_DATA_NODES {
            return Err("JSON has too many nodes".into());
        }
        self.ws();
        match self.peek()? {
            b'{' => {
                self.at += 1;
                self.ws();
                if self.peek()? == b'}' {
                    self.at += 1;
                    return Ok(DataValue::Obj(Vec::new()));
                }
                // Index map + tombstones keep duplicate-key
                // handling O(1) per key instead of rescanning
                // (and retaining over) all prior pairs.
                let mut pairs: Vec<Option<(String, DataValue)>> = Vec::new();
                let mut seen: HashMap<String, usize> = HashMap::new();
                loop {
                    self.ws();
                    let key = self.string()?;
                    self.expect(b':')?;
                    let val = self.value(depth + 1)?;
                    if let Some(&old) = seen.get(&key) {
                        self.duplicates += 1;
                        pairs[old] = None;
                    }
                    seen.insert(key.clone(), pairs.len());
                    pairs.push(Some((key, val)));
                    self.ws();
                    match self.peek()? {
                        b',' => self.at += 1,
                        b'}' => {
                            self.at += 1;
                            return Ok(DataValue::Obj(pairs.into_iter().flatten().collect()));
                        }
                        _ => return Err("expected ',' or '}' in JSON object".into()),
                    }
                }
            }
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                self.ws();
                if self.peek()? == b']' {
                    self.at += 1;
                    return Ok(DataValue::Arr(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.ws();
                    match self.peek()? {
                        b',' => self.at += 1,
                        b']' => {
                            self.at += 1;
                            return Ok(DataValue::Arr(items));
                        }
                        _ => return Err("expected ',' or ']' in JSON array".into()),
                    }
                }
            }
            b'"' => Ok(DataValue::Str(self.string()?)),
            b't' => self.literal("true", DataValue::Bool(true)),
            b'f' => self.literal("false", DataValue::Bool(false)),
            b'n' => self.literal("null", DataValue::Null),
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err("unexpected character in JSON".into()),
        }
    }
    fn literal(&mut self, word: &str, value: DataValue) -> Result<DataValue, String> {
        if self.bytes[self.at..].starts_with(word.as_bytes()) {
            self.at += word.len();
            Ok(value)
        } else {
            Err("invalid JSON literal".into())
        }
    }
    fn number(&mut self) -> Result<DataValue, String> {
        let start = self.at;
        if self.peek()? == b'-' {
            self.at += 1;
        }
        while self.at < self.bytes.len()
            && matches!(
                self.bytes[self.at],
                b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'
            )
        {
            self.at += 1;
        }
        let text =
            std::str::from_utf8(&self.bytes[start..self.at]).map_err(|_| "invalid JSON number")?;
        if !text.contains(['.', 'e', 'E']) {
            if let Ok(i) = text.parse::<i64>() {
                return Ok(DataValue::Int(i));
            }
        }
        let f: f64 = text.parse().map_err(|_| "invalid JSON number")?;
        if !f.is_finite() {
            return Err("JSON number out of range".into());
        }
        Ok(DataValue::Float(f))
    }
    fn string(&mut self) -> Result<String, String> {
        if self.peek()? != b'"' {
            return Err("expected JSON string".into());
        }
        self.at += 1;
        let mut out = String::new();
        loop {
            let byte = self.peek()?;
            self.at += 1;
            match byte {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = self.peek()?;
                    self.at += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            if (0xD800..0xDC00).contains(&hi) {
                                // Surrogate pair.
                                if self.bytes.get(self.at) == Some(&b'\\')
                                    && self.bytes.get(self.at + 1) == Some(&b'u')
                                {
                                    self.at += 2;
                                    let lo = self.hex4()?;
                                    if !(0xDC00..0xE000).contains(&lo) {
                                        return Err("invalid JSON surrogate pair".into());
                                    }
                                    let cp = 0x1_0000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
                                    out.push(char::from_u32(cp).ok_or("invalid JSON code point")?);
                                } else {
                                    return Err("unpaired JSON surrogate".into());
                                }
                            } else {
                                out.push(char::from_u32(hi).ok_or("invalid JSON code point")?);
                            }
                        }
                        _ => return Err("invalid JSON escape".into()),
                    }
                }
                0x00..=0x1F => return Err("control character in JSON string".into()),
                _ => {
                    // Copy the full UTF-8 sequence.
                    let start = self.at - 1;
                    let len = utf8_len(byte);
                    let end = start + len;
                    let slice = self.bytes.get(start..end).ok_or("truncated JSON string")?;
                    out.push_str(std::str::from_utf8(slice).map_err(|_| "invalid UTF-8 in JSON")?);
                    self.at = end;
                }
            }
            if out.len() > MAX_DATA_INPUT_BYTES {
                return Err("JSON string too long".into());
            }
        }
    }
    fn hex4(&mut self) -> Result<u32, String> {
        let slice = self
            .bytes
            .get(self.at..self.at + 4)
            .ok_or("truncated JSON unicode escape")?;
        let text = std::str::from_utf8(slice).map_err(|_| "invalid unicode escape")?;
        let value = u32::from_str_radix(text, 16).map_err(|_| "invalid unicode escape")?;
        self.at += 4;
        Ok(value)
    }
}

fn utf8_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first >> 5 == 0b110 {
        2
    } else if first >> 4 == 0b1110 {
        3
    } else {
        4
    }
}

pub fn parse_json(text: &str) -> Result<ParseOutcome, String> {
    check_input(text)?;
    let mut parser = JsonParser {
        bytes: text.as_bytes(),
        at: 0,
        duplicates: 0,
        nodes: 0,
    };
    let value = parser.value(0)?;
    parser.ws();
    if parser.at != text.len() {
        return Err("trailing characters after JSON value".into());
    }
    outcome(value, parser.duplicates)
}

// ---------------------------------------------------------------- scalars

/// Type a plain (unquoted) scalar the YAML-1.2-core way;
/// also used for TOML datetime detection by the caller.
fn plain_scalar(text: &str) -> DataValue {
    let trimmed = text.trim();
    match trimmed {
        "null" | "Null" | "NULL" | "~" | "" => return DataValue::Null,
        "true" | "True" | "TRUE" => return DataValue::Bool(true),
        "false" | "False" | "FALSE" => return DataValue::Bool(false),
        _ => {}
    }
    if let Ok(i) = trimmed.replace('_', "").parse::<i64>() {
        // Avoid typing things like "0123" or "+1" as ints:
        // they are usually identifiers.
        if trimmed == i.to_string() {
            return DataValue::Int(i);
        }
    }
    if let Ok(f) = trimmed.parse::<f64>() {
        if f.is_finite()
            && trimmed
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))
            && trimmed.contains(['.', 'e', 'E'])
        {
            return DataValue::Float(f);
        }
    }
    DataValue::Str(trimmed.to_string())
}

fn parse_quoted(text: &str) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        return Ok(trimmed[1..trimmed.len() - 1].replace("''", "'"));
    }
    if trimmed.starts_with('"') {
        // Reuse the JSON string parser for double quotes.
        let mut parser = JsonParser {
            bytes: trimmed.as_bytes(),
            at: 0,
            duplicates: 0,
            nodes: 0,
        };
        let value = parser.string()?;
        if parser.at != trimmed.len() {
            return Err("trailing characters after quoted string".into());
        }
        return Ok(value);
    }
    Err("not a quoted string".into())
}

fn strip_comment(line: &str) -> &str {
    // A # starts a comment when preceded by whitespace (or
    // at line start) and not inside quotes.
    let bytes = line.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single && !in_double && (i == 0 || bytes[i - 1].is_ascii_whitespace()) => {
                return &line[..i];
            }
            _ => {}
        }
        i += 1;
    }
    line
}

// ------------------------------------------------------------------- YAML

struct YamlLine {
    indent: usize,
    content: String,
}

fn yaml_lines(text: &str) -> Result<Vec<YamlLine>, String> {
    let mut lines = Vec::new();
    for raw in text.lines() {
        if raw.contains('\t') {
            return Err("tabs are not supported in YAML indentation".into());
        }
        let without = strip_comment(raw);
        let trimmed = without.trim();
        if trimmed.is_empty() || trimmed == "---" {
            continue;
        }
        if trimmed == "..." {
            break;
        }
        let indent = without.len() - without.trim_start().len();
        lines.push(YamlLine {
            indent,
            content: trimmed.to_string(),
        });
        if lines.len() > MAX_DATA_NODES {
            return Err("YAML has too many lines".into());
        }
    }
    Ok(lines)
}

fn yaml_flow(text: &str, depth: usize) -> Result<DataValue, String> {
    if depth > MAX_DATA_DEPTH {
        return Err("YAML nested too deeply".into());
    }
    let trimmed = text.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('[') && trimmed.ends_with(']') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut items = Vec::new();
        for part in split_flow(inner)? {
            if !part.trim().is_empty() {
                items.push(yaml_flow(&part, depth + 1)?);
            }
        }
        return Ok(DataValue::Arr(items));
    }
    if trimmed.len() >= 2 && trimmed.starts_with('{') && trimmed.ends_with('}') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut pairs = Vec::new();
        for part in split_flow(inner)? {
            if part.trim().is_empty() {
                continue;
            }
            let (key, value) = split_key_value(&part)
                .ok_or_else(|| "invalid YAML flow mapping entry".to_string())?;
            pairs.push((yaml_key(&key)?, yaml_flow(&value, depth + 1)?));
        }
        return Ok(DataValue::Obj(pairs));
    }
    if trimmed.starts_with('"') || trimmed.starts_with('\'') {
        return Ok(DataValue::Str(parse_quoted(trimmed)?));
    }
    if trimmed.starts_with(['&', '*', '!', '|', '>', '%']) {
        return Err("YAML anchors/tags/block scalars are not supported".into());
    }
    Ok(plain_scalar(trimmed))
}

fn split_flow(inner: &str) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut in_single = false;
    let mut in_double = false;
    let mut current = String::new();
    for c in inner.chars() {
        match c {
            '\'' if !in_double => {
                in_single = !in_single;
                current.push(c);
            }
            '"' if !in_single => {
                in_double = !in_double;
                current.push(c);
            }
            '[' | '{' if !in_single && !in_double => {
                depth += 1;
                current.push(c);
            }
            ']' | '}' if !in_single && !in_double => {
                depth -= 1;
                if depth < 0 {
                    return Err("unbalanced YAML flow collection".into());
                }
                current.push(c);
            }
            ',' if depth == 0 && !in_single && !in_double => {
                parts.push(std::mem::take(&mut current));
            }
            _ => current.push(c),
        }
    }
    if depth != 0 || in_single || in_double {
        return Err("unbalanced YAML flow collection".into());
    }
    parts.push(current);
    Ok(parts)
}

/// Split `key: value` at the first colon that is followed
/// by a space or end-of-line and outside quotes/flow.
fn split_key_value(text: &str) -> Option<(String, String)> {
    let bytes = text.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut depth = 0i32;
    for i in 0..bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'[' | b'{' if !in_single && !in_double => depth += 1,
            b']' | b'}' if !in_single && !in_double => depth -= 1,
            b':' if depth == 0
                && !in_single
                && !in_double
                && (i + 1 == bytes.len() || bytes[i + 1] == b' ') =>
            {
                return Some((
                    text[..i].trim().to_string(),
                    text[i + 1..].trim().to_string(),
                ));
            }
            _ => {}
        }
    }
    None
}

fn yaml_key(text: &str) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.starts_with('"') || trimmed.starts_with('\'') {
        parse_quoted(trimmed)
    } else if trimmed.is_empty() {
        Err("empty YAML key".into())
    } else {
        Ok(trimmed.to_string())
    }
}

struct YamlParser {
    lines: Vec<YamlLine>,
    at: usize,
    duplicates: usize,
}

impl YamlParser {
    fn block(&mut self, indent: usize, depth: usize) -> Result<DataValue, String> {
        if depth > MAX_DATA_DEPTH {
            return Err("YAML nested too deeply".into());
        }
        let Some(line) = self.lines.get(self.at) else {
            return Ok(DataValue::Null);
        };
        if line.indent < indent {
            return Ok(DataValue::Null);
        }
        if line.content == "-" || line.content.starts_with("- ") {
            self.sequence(line.indent, depth)
        } else if split_key_value(&line.content).is_some() {
            self.mapping(line.indent, depth)
        } else {
            let value = yaml_flow(&line.content, depth)?;
            self.at += 1;
            Ok(value)
        }
    }

    fn sequence(&mut self, indent: usize, depth: usize) -> Result<DataValue, String> {
        let mut items = Vec::new();
        while let Some(line) = self.lines.get(self.at) {
            if line.indent != indent || !(line.content == "-" || line.content.starts_with("- ")) {
                break;
            }
            let rest = line.content[1..].trim().to_string();
            self.at += 1;
            if rest.is_empty() {
                let next_indent = self
                    .lines
                    .get(self.at)
                    .map(|l| l.indent)
                    .unwrap_or(indent + 1);
                items.push(self.block(next_indent.max(indent + 1), depth + 1)?);
            } else if split_key_value(&rest).is_some() {
                // Inline first key of a mapping whose remaining
                // keys sit at indent + 2.
                let virtual_indent = indent + 2;
                let mut pairs: Vec<Option<(String, DataValue)>> = Vec::new();
                let mut seen: HashMap<String, usize> = HashMap::new();
                self.mapping_entry(&rest, virtual_indent, depth + 1, &mut pairs, &mut seen)?;
                while let Some(next) = self.lines.get(self.at) {
                    if next.indent != virtual_indent || split_key_value(&next.content).is_none() {
                        break;
                    }
                    let content = next.content.clone();
                    self.at += 1;
                    self.mapping_entry(&content, virtual_indent, depth + 1, &mut pairs, &mut seen)?;
                }
                items.push(DataValue::Obj(pairs.into_iter().flatten().collect()));
            } else {
                items.push(yaml_flow(&rest, depth + 1)?);
            }
            if items.len() > MAX_DATA_NODES {
                return Err("YAML sequence too large".into());
            }
        }
        Ok(DataValue::Arr(items))
    }

    fn mapping(&mut self, indent: usize, depth: usize) -> Result<DataValue, String> {
        let mut pairs: Vec<Option<(String, DataValue)>> = Vec::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        while let Some(line) = self.lines.get(self.at) {
            if line.indent != indent || split_key_value(&line.content).is_none() {
                break;
            }
            let content = line.content.clone();
            self.at += 1;
            self.mapping_entry(&content, indent, depth, &mut pairs, &mut seen)?;
        }
        Ok(DataValue::Obj(pairs.into_iter().flatten().collect()))
    }

    fn mapping_entry(
        &mut self,
        content: &str,
        indent: usize,
        depth: usize,
        pairs: &mut Vec<Option<(String, DataValue)>>,
        seen: &mut HashMap<String, usize>,
    ) -> Result<(), String> {
        let (key, value_text) = split_key_value(content).ok_or("invalid YAML mapping entry")?;
        let key = yaml_key(&key)?;
        let value = if value_text.is_empty() {
            match self.lines.get(self.at) {
                Some(next) if next.indent > indent => self.block(next.indent, depth + 1)?,
                Some(next)
                    if next.indent == indent
                        && (next.content == "-" || next.content.starts_with("- ")) =>
                {
                    // Sequences may sit at the key's indent.
                    self.sequence(indent, depth + 1)?
                }
                _ => DataValue::Null,
            }
        } else {
            yaml_flow(&value_text, depth + 1)?
        };
        // Index map + tombstone: O(1) duplicate handling
        // instead of rescanning all prior pairs per key.
        if let Some(&old) = seen.get(&key) {
            self.duplicates += 1;
            pairs[old] = None;
        }
        seen.insert(key.clone(), pairs.len());
        pairs.push(Some((key, value)));
        Ok(())
    }
}

pub fn parse_yaml(text: &str) -> Result<ParseOutcome, String> {
    check_input(text)?;
    let lines = yaml_lines(text)?;
    if lines.is_empty() {
        return outcome(DataValue::Null, 0);
    }
    let mut parser = YamlParser {
        lines,
        at: 0,
        duplicates: 0,
    };
    let base = parser.lines[0].indent;
    let value = parser.block(base, 0)?;
    if parser.at != parser.lines.len() {
        return Err("inconsistent YAML indentation".into());
    }
    outcome(value, parser.duplicates)
}

// ------------------------------------------------------------------- TOML

fn toml_value(text: &str, depth: usize) -> Result<DataValue, String> {
    if depth > MAX_DATA_DEPTH {
        return Err("TOML nested too deeply".into());
    }
    let trimmed = text.trim();
    if trimmed.starts_with('"') || trimmed.starts_with('\'') {
        if trimmed.starts_with("\"\"\"") || trimmed.starts_with("'''") {
            return Err("TOML multiline strings are not supported".into());
        }
        // Literal strings have no escapes.
        if trimmed.starts_with('\'') {
            if trimmed.len() >= 2 && trimmed.ends_with('\'') {
                return Ok(DataValue::Str(trimmed[1..trimmed.len() - 1].to_string()));
            }
            return Err("unterminated TOML literal string".into());
        }
        return Ok(DataValue::Str(parse_quoted(trimmed)?));
    }
    if trimmed.len() >= 2 && trimmed.starts_with('[') && trimmed.ends_with(']') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut items = Vec::new();
        for part in split_flow(inner)? {
            if !part.trim().is_empty() {
                items.push(toml_value(&part, depth + 1)?);
            }
        }
        return Ok(DataValue::Arr(items));
    }
    if trimmed.len() >= 2 && trimmed.starts_with('{') && trimmed.ends_with('}') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut pairs: Vec<(String, DataValue)> = Vec::new();
        for part in split_flow(inner)? {
            if part.trim().is_empty() {
                continue;
            }
            let (key, value) = part
                .split_once('=')
                .ok_or("invalid TOML inline table entry")?;
            insert_dotted(
                &mut pairs,
                &toml_key_path(key)?,
                toml_value(value, depth + 1)?,
            )?;
        }
        return Ok(DataValue::Obj(pairs));
    }
    match trimmed {
        "true" => return Ok(DataValue::Bool(true)),
        "false" => return Ok(DataValue::Bool(false)),
        _ => {}
    }
    let cleaned = trimmed.replace('_', "");
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(rest) = cleaned.strip_prefix(prefix) {
            let value = i64::from_str_radix(rest, radix).map_err(|_| "invalid TOML integer")?;
            return Ok(DataValue::Int(value));
        }
    }
    if let Ok(i) = cleaned.parse::<i64>() {
        return Ok(DataValue::Int(i));
    }
    if let Ok(f) = cleaned.parse::<f64>() {
        if f.is_finite() && cleaned.contains(['.', 'e', 'E']) {
            return Ok(DataValue::Float(f));
        }
    }
    // Datetimes are preserved verbatim as strings.
    if is_toml_datetime(trimmed) {
        return Ok(DataValue::Str(trimmed.to_string()));
    }
    Err("unsupported TOML value".into())
}

fn is_toml_datetime(text: &str) -> bool {
    let bytes = text.as_bytes();
    let digit = |i: usize| bytes.get(i).map(|b| b.is_ascii_digit()).unwrap_or(false);
    // YYYY-MM-DD... or HH:MM:SS
    (bytes.len() >= 10
        && digit(0)
        && digit(1)
        && digit(2)
        && digit(3)
        && bytes.get(4) == Some(&b'-')
        && digit(5)
        && digit(6)
        && bytes.get(7) == Some(&b'-'))
        || (bytes.len() >= 8
            && digit(0)
            && digit(1)
            && bytes.get(2) == Some(&b':')
            && digit(3)
            && digit(4)
            && bytes.get(5) == Some(&b':'))
}

fn toml_key_path(text: &str) -> Result<Vec<String>, String> {
    let mut keys = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    for c in text.trim().chars() {
        match c {
            '\'' if !in_double => {
                in_single = !in_single;
                current.push(c);
            }
            '"' if !in_single => {
                in_double = !in_double;
                current.push(c);
            }
            '.' if !in_single && !in_double => {
                keys.push(toml_key(&current)?);
                current.clear();
            }
            _ => current.push(c),
        }
    }
    keys.push(toml_key(&current)?);
    if keys.len() > 16 {
        return Err("TOML key path too deep".into());
    }
    Ok(keys)
}

fn toml_key(text: &str) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.starts_with('"') || trimmed.starts_with('\'') {
        if trimmed.starts_with('\'') && trimmed.len() >= 2 && trimmed.ends_with('\'') {
            return Ok(trimmed[1..trimmed.len() - 1].to_string());
        }
        return parse_quoted(trimmed);
    }
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("invalid TOML key".into());
    }
    Ok(trimmed.to_string())
}

fn insert_dotted(
    pairs: &mut Vec<(String, DataValue)>,
    path: &[String],
    value: DataValue,
) -> Result<(), String> {
    let (first, rest) = path.split_first().ok_or("empty TOML key path")?;
    if rest.is_empty() {
        if pairs.iter().any(|(k, _)| k == first) {
            return Err("duplicate TOML key".into());
        }
        pairs.push((first.clone(), value));
        return Ok(());
    }
    match pairs.iter_mut().find(|(k, _)| k == first) {
        Some((_, DataValue::Obj(inner))) => insert_dotted(inner, rest, value),
        Some(_) => Err("TOML key conflicts with existing value".into()),
        None => {
            let mut inner = Vec::new();
            insert_dotted(&mut inner, rest, value)?;
            pairs.push((first.clone(), DataValue::Obj(inner)));
            Ok(())
        }
    }
}

/// Navigate/create the table at `path`, returning its pairs.
/// With `array_table`, appends a fresh table to an array.
fn toml_table<'a>(
    root: &'a mut Vec<(String, DataValue)>,
    path: &[String],
    array_table: bool,
) -> Result<&'a mut Vec<(String, DataValue)>, String> {
    let (first, rest) = path.split_first().ok_or("empty TOML table path")?;
    let index = match root.iter().position(|(k, _)| k == first) {
        Some(i) => i,
        None => {
            root.push((
                first.clone(),
                if rest.is_empty() && array_table {
                    DataValue::Arr(Vec::new())
                } else {
                    DataValue::Obj(Vec::new())
                },
            ));
            root.len() - 1
        }
    };
    if rest.is_empty() {
        if array_table {
            match &mut root[index].1 {
                DataValue::Arr(items) => {
                    items.push(DataValue::Obj(Vec::new()));
                    match items.last_mut() {
                        Some(DataValue::Obj(pairs)) => Ok(pairs),
                        _ => Err("TOML array table corrupted".into()),
                    }
                }
                _ => Err("TOML key is not an array of tables".into()),
            }
        } else {
            match &mut root[index].1 {
                DataValue::Obj(pairs) => Ok(pairs),
                DataValue::Arr(items) => match items.last_mut() {
                    Some(DataValue::Obj(pairs)) => Ok(pairs),
                    _ => Err("TOML table path enters a non-table".into()),
                },
                _ => Err("TOML key conflicts with existing value".into()),
            }
        }
    } else {
        match &mut root[index].1 {
            DataValue::Obj(inner) => toml_table(inner, rest, array_table),
            DataValue::Arr(items) => match items.last_mut() {
                Some(DataValue::Obj(inner)) => toml_table(inner, rest, array_table),
                _ => Err("TOML table path enters a non-table".into()),
            },
            _ => Err("TOML key conflicts with existing value".into()),
        }
    }
}

pub fn parse_toml(text: &str) -> Result<ParseOutcome, String> {
    check_input(text)?;
    let mut root: Vec<(String, DataValue)> = Vec::new();
    let mut current_path: Vec<String> = Vec::new();
    // Multi-line arrays/inline tables are joined until
    // brackets balance.
    let mut pending = String::new();
    // Running bracket counts over `pending`: counting only
    // each newly appended line keeps multi-line values
    // linear instead of rescanning the whole pending
    // statement per line (quadratic on large arrays).
    let mut opens = 0usize;
    let mut closes = 0usize;
    for raw in text.lines() {
        let line = strip_comment(raw).trim();
        if pending.is_empty() && line.is_empty() {
            continue;
        }
        if !pending.is_empty() {
            pending.push(' ');
        }
        pending.push_str(line);
        opens += line.matches(['[', '{']).count();
        closes += line.matches([']', '}']).count();
        // Table headers balance on one line; a lone "[table]"
        // has opens == closes, key = [..] waits for balance.
        if opens > closes {
            if pending.len() > MAX_DATA_INPUT_BYTES {
                return Err("TOML value too large".into());
            }
            continue;
        }
        let statement = std::mem::take(&mut pending);
        opens = 0;
        closes = 0;
        if let Some(inner) = statement
            .strip_prefix("[[")
            .and_then(|s| s.strip_suffix("]]"))
        {
            current_path = toml_key_path(inner)?;
            toml_table(&mut root, &current_path, true)?;
        } else if let Some(inner) = statement
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
        {
            if statement.contains('=') {
                return Err("invalid TOML statement".into());
            }
            current_path = toml_key_path(inner)?;
            toml_table(&mut root, &current_path, false)?;
        } else {
            let (key, value_text) = statement.split_once('=').ok_or("invalid TOML statement")?;
            let path = toml_key_path(key)?;
            let value = toml_value(value_text, 0)?;
            if current_path.is_empty() {
                insert_dotted(&mut root, &path, value)?;
            } else {
                let table = toml_table(&mut root, &current_path, false)?;
                insert_dotted(table, &path, value)?;
            }
        }
    }
    if !pending.is_empty() {
        return Err("unterminated TOML value".into());
    }
    outcome(DataValue::Obj(root), 0)
}

pub fn parse_data(text: &str, format: DataFormat) -> Result<ParseOutcome, String> {
    match format {
        DataFormat::Json => parse_json(text),
        DataFormat::Yaml => parse_yaml(text),
        DataFormat::Toml => parse_toml(text),
    }
}

/// Sniff a format: JSON braces/brackets, TOML `key =` or
/// `[table]` lines, otherwise YAML.
pub fn detect_format(text: &str) -> DataFormat {
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') {
        return DataFormat::Json;
    }
    if trimmed.starts_with('[') {
        // "[table]" / "[[items]]" are TOML headers; anything
        // else bracket-led (numbers, strings, nested arrays)
        // is JSON.
        let first_line = trimmed.lines().next().unwrap_or("").trim();
        let inner = first_line
            .strip_prefix("[[")
            .and_then(|s| s.strip_suffix("]]"))
            .or_else(|| {
                first_line
                    .strip_prefix('[')
                    .and_then(|s| s.strip_suffix(']'))
            });
        let is_toml_header = inner
            .map(|name| {
                !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '))
                    && name
                        .chars()
                        .next()
                        .map(|c| !c.is_ascii_digit())
                        .unwrap_or(false)
            })
            .unwrap_or(false);
        return if is_toml_header {
            DataFormat::Toml
        } else {
            DataFormat::Json
        };
    }
    for line in text.lines().take(20) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, _)) = line.split_once('=') {
            let key = key.trim();
            if !key.is_empty()
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '))
            {
                return DataFormat::Toml;
            }
        }
        break;
    }
    DataFormat::Yaml
}

// ---------------------------------------------------------------- emitters

fn json_escape(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn float_text(f: f64) -> String {
    if f == f.trunc() && f.abs() < 1e15 {
        format!("{f:.1}")
    } else {
        format!("{f}")
    }
}

fn emit_json(value: &DataValue, indent: usize, out: &mut String) {
    match value {
        DataValue::Null => out.push_str("null"),
        DataValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        DataValue::Int(i) => out.push_str(&i.to_string()),
        DataValue::Float(f) => out.push_str(&float_text(*f)),
        DataValue::Str(s) => json_escape(s, out),
        DataValue::Arr(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                out.push_str(&"  ".repeat(indent + 1));
                emit_json(item, indent + 1, out);
                if i + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&"  ".repeat(indent));
            out.push(']');
        }
        DataValue::Obj(pairs) => {
            if pairs.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            for (i, (key, val)) in pairs.iter().enumerate() {
                out.push_str(&"  ".repeat(indent + 1));
                json_escape(key, out);
                out.push_str(": ");
                emit_json(val, indent + 1, out);
                if i + 1 < pairs.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&"  ".repeat(indent));
            out.push('}');
        }
    }
}

fn yaml_scalar(value: &DataValue) -> Option<String> {
    Some(match value {
        DataValue::Null => "null".into(),
        DataValue::Bool(b) => b.to_string(),
        DataValue::Int(i) => i.to_string(),
        DataValue::Float(f) => float_text(*f),
        DataValue::Str(s) => {
            // Quote when the plain form would re-parse as a
            // different type or break the structure.
            let needs_quote = s.is_empty()
                || s.trim() != s
                || !matches!(plain_scalar(s), DataValue::Str(ref t) if t == s)
                || s.contains([':', '#', '[', ']', '{', '}', ',', '\n', '\'', '"'])
                || s.starts_with(['-', '?', '!', '&', '*', '|', '>', '%', '@', '`']);
            if needs_quote {
                let mut out = String::new();
                json_escape(s, &mut out);
                out
            } else {
                s.clone()
            }
        }
        _ => return None,
    })
}

fn emit_yaml(value: &DataValue, indent: usize, out: &mut String) {
    let pad = "  ".repeat(indent);
    match value {
        DataValue::Obj(pairs) => {
            if pairs.is_empty() {
                out.push_str(&format!("{pad}{{}}"));
                return;
            }
            for (i, (key, val)) in pairs.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                let key_text = yaml_scalar(&DataValue::Str(key.clone())).unwrap_or_default();
                match yaml_scalar(val) {
                    Some(scalar) => out.push_str(&format!("{pad}{key_text}: {scalar}")),
                    None => {
                        out.push_str(&format!("{pad}{key_text}:"));
                        if matches!(val, DataValue::Arr(items) if !items.is_empty()) {
                            out.push('\n');
                            emit_yaml(val, indent, out);
                        } else if matches!(val, DataValue::Obj(p) if p.is_empty())
                            || matches!(val, DataValue::Arr(a) if a.is_empty())
                        {
                            out.push_str(if matches!(val, DataValue::Obj(_)) {
                                " {}"
                            } else {
                                " []"
                            });
                        } else {
                            out.push('\n');
                            emit_yaml(val, indent + 1, out);
                        }
                    }
                }
            }
        }
        DataValue::Arr(items) => {
            if items.is_empty() {
                out.push_str(&format!("{pad}[]"));
                return;
            }
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                match yaml_scalar(item) {
                    Some(scalar) => out.push_str(&format!("{pad}- {scalar}")),
                    None => {
                        // Render nested block, then splice the
                        // "- " marker over its first line pad.
                        let mut nested = String::new();
                        emit_yaml(item, indent + 1, &mut nested);
                        let nested_pad = "  ".repeat(indent + 1);
                        if let Some(rest) = nested.strip_prefix(&nested_pad) {
                            out.push_str(&format!("{pad}- {rest}"));
                        } else {
                            out.push_str(&format!("{pad}-\n{nested}"));
                        }
                    }
                }
            }
        }
        scalar => {
            out.push_str(&pad);
            out.push_str(&yaml_scalar(scalar).unwrap_or_default());
        }
    }
}

fn toml_key_text(key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        key.to_string()
    } else {
        let mut out = String::new();
        json_escape(key, &mut out);
        out
    }
}

fn toml_scalar(value: &DataValue) -> Option<String> {
    Some(match value {
        DataValue::Bool(b) => b.to_string(),
        DataValue::Int(i) => i.to_string(),
        DataValue::Float(f) => float_text(*f),
        DataValue::Str(s) => {
            let mut out = String::new();
            json_escape(s, &mut out);
            out
        }
        DataValue::Arr(items) => {
            let mut parts = Vec::new();
            for item in items {
                parts.push(toml_scalar(item)?);
            }
            format!("[{}]", parts.join(", "))
        }
        // TOML has no null; caller must refuse.
        _ => return None,
    })
}

fn is_array_of_tables(value: &DataValue) -> bool {
    matches!(value, DataValue::Arr(items) if !items.is_empty()
        && items.iter().all(|i| matches!(i, DataValue::Obj(_))))
}

fn emit_toml_table(
    pairs: &[(String, DataValue)],
    path: &[String],
    out: &mut String,
) -> Result<(), String> {
    // Scalars and plain arrays first, then sub-tables.
    for (key, value) in pairs {
        if matches!(value, DataValue::Obj(_)) || is_array_of_tables(value) {
            continue;
        }
        if matches!(value, DataValue::Null) {
            return Err("TOML cannot represent null".into());
        }
        let scalar = toml_scalar(value).ok_or("value cannot be emitted as TOML")?;
        out.push_str(&format!("{} = {scalar}\n", toml_key_text(key)));
    }
    for (key, value) in pairs {
        let mut child_path = path.to_vec();
        child_path.push(key.clone());
        let header = child_path
            .iter()
            .map(|k| toml_key_text(k))
            .collect::<Vec<_>>()
            .join(".");
        match value {
            DataValue::Obj(inner) => {
                out.push_str(&format!("\n[{header}]\n"));
                emit_toml_table(inner, &child_path, out)?;
            }
            DataValue::Arr(items) if is_array_of_tables(value) => {
                for item in items {
                    if let DataValue::Obj(inner) = item {
                        out.push_str(&format!("\n[[{header}]]\n"));
                        emit_toml_table(inner, &child_path, out)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub fn emit_data(value: &DataValue, format: DataFormat) -> Result<String, String> {
    let mut out = String::new();
    match format {
        DataFormat::Json => {
            emit_json(value, 0, &mut out);
            out.push('\n');
        }
        DataFormat::Yaml => {
            emit_yaml(value, 0, &mut out);
            out.push('\n');
        }
        DataFormat::Toml => {
            let DataValue::Obj(pairs) = value else {
                return Err("TOML documents must be tables at the root".into());
            };
            emit_toml_table(pairs, &[], &mut out)?;
        }
    }
    if out.len() > MAX_DATA_OUTPUT_BYTES {
        return Err("data output exceeds cap".into());
    }
    Ok(out)
}

/// Convert between formats. `from` may be `None` to sniff.
pub fn convert_data(
    text: &str,
    from: Option<DataFormat>,
    to: DataFormat,
) -> Result<String, String> {
    let format = from.unwrap_or_else(|| detect_format(text));
    let parsed = parse_data(text, format)?;
    emit_data(&parsed.value, to)
}

// --------------------------------------------------------------- JSONPath

#[derive(Clone, Debug, PartialEq)]
enum Segment {
    Child(String),
    Index(i64),
    Wildcard,
    RecursiveChild(String),
    RecursiveWildcard,
    Slice(Option<i64>, Option<i64>, Option<i64>),
    Filter(Filter),
}

#[derive(Clone, Debug, PartialEq)]
struct Filter {
    /// Field path under `@`; empty means `@` itself.
    field: Vec<String>,
    op: &'static str,
    literal: DataValue,
}

fn parse_path(path: &str) -> Result<Vec<Segment>, String> {
    let chars: Vec<char> = path.chars().collect();
    if chars.first() != Some(&'$') {
        return Err("query path must start with $".into());
    }
    if path.len() > 1024 {
        return Err("query path too long".into());
    }
    let mut segments = Vec::new();
    let mut i = 1usize;
    while i < chars.len() {
        if chars[i] == '.' && chars.get(i + 1) == Some(&'.') {
            i += 2;
            if chars.get(i) == Some(&'*') {
                segments.push(Segment::RecursiveWildcard);
                i += 1;
            } else {
                let name = read_name(&chars, &mut i)?;
                segments.push(Segment::RecursiveChild(name));
            }
        } else if chars[i] == '.' {
            i += 1;
            if chars.get(i) == Some(&'*') {
                segments.push(Segment::Wildcard);
                i += 1;
            } else {
                let name = read_name(&chars, &mut i)?;
                segments.push(Segment::Child(name));
            }
        } else if chars[i] == '[' {
            let close = find_bracket_close(&chars, i)?;
            let inner: String = chars[i + 1..close].iter().collect();
            segments.push(parse_bracket(&inner)?);
            i = close + 1;
        } else {
            return Err("invalid query path".into());
        }
        if segments.len() > 64 {
            return Err("query path has too many segments".into());
        }
    }
    Ok(segments)
}

fn read_name(chars: &[char], i: &mut usize) -> Result<String, String> {
    let start = *i;
    while *i < chars.len() && (chars[*i].is_ascii_alphanumeric() || matches!(chars[*i], '_' | '-'))
    {
        *i += 1;
    }
    if *i == start {
        return Err("expected name in query path".into());
    }
    Ok(chars[start..*i].iter().collect())
}

fn find_bracket_close(chars: &[char], open: usize) -> Result<usize, String> {
    let mut depth = 0i32;
    let mut in_single = false;
    let mut in_double = false;
    for i in open..chars.len() {
        match chars[i] {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '[' if !in_single && !in_double => depth += 1,
            ']' if !in_single && !in_double => {
                depth -= 1;
                if depth == 0 {
                    return Ok(i);
                }
            }
            _ => {}
        }
    }
    Err("unclosed [ in query path".into())
}

fn parse_bracket(inner: &str) -> Result<Segment, String> {
    let inner = inner.trim();
    if inner == "*" {
        return Ok(Segment::Wildcard);
    }
    if let Some(filter) = inner.strip_prefix("?(").and_then(|s| s.strip_suffix(')')) {
        return Ok(Segment::Filter(parse_filter(filter)?));
    }
    if inner.contains(':') {
        let parts: Vec<&str> = inner.split(':').collect();
        if parts.len() > 3 {
            return Err("invalid slice in query path".into());
        }
        let mut nums = [None, None, None];
        for (slot, part) in nums.iter_mut().zip(parts.iter()) {
            let part = part.trim();
            if !part.is_empty() {
                *slot = Some(
                    part.parse::<i64>()
                        .map_err(|_| "invalid slice bound".to_string())?,
                );
            }
        }
        if nums[2] == Some(0) {
            return Err("slice step cannot be zero".into());
        }
        return Ok(Segment::Slice(nums[0], nums[1], nums[2]));
    }
    if inner.len() >= 2
        && ((inner.starts_with('\'') && inner.ends_with('\''))
            || (inner.starts_with('"') && inner.ends_with('"')))
    {
        let key = if inner.starts_with('\'') {
            inner[1..inner.len() - 1].replace("\\'", "'")
        } else {
            parse_quoted(inner)?
        };
        return Ok(Segment::Child(key));
    }
    let index: i64 = inner
        .parse()
        .map_err(|_| "invalid bracket segment in query path".to_string())?;
    Ok(Segment::Index(index))
}

fn parse_filter(text: &str) -> Result<Filter, String> {
    let text = text.trim();
    let rest = text.strip_prefix('@').ok_or("filter must start with @")?;
    // Find the operator outside quotes.
    let ops = ["==", "!=", "<=", ">=", "<", ">", "=~"];
    let mut found: Option<(usize, &'static str)> = None;
    let mut in_single = false;
    let mut in_double = false;
    // Iterate char boundaries only: bytewise slicing at
    // `rest[i..]` panics inside multibyte characters.
    for (i, c) in rest.char_indices() {
        match c {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            _ if !in_single && !in_double => {
                for op in ops {
                    if rest[i..].starts_with(op) {
                        found = Some((i, op));
                        break;
                    }
                }
                if found.is_some() {
                    break;
                }
            }
            _ => {}
        }
    }
    let (at, op) = found.ok_or("filter needs a comparison operator")?;
    let field_text = rest[..at].trim();
    let mut field = Vec::new();
    if !field_text.is_empty() {
        for part in field_text.split('.') {
            if part.is_empty() {
                continue;
            }
            if !part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            {
                return Err("invalid filter field".into());
            }
            field.push(part.to_string());
        }
    }
    let literal_text = rest[at + op.len()..].trim();
    if literal_text.is_empty() || literal_text.starts_with(['=', '<', '>', '!']) {
        return Err("invalid filter literal".into());
    }
    let literal = if literal_text.len() >= 2
        && literal_text.starts_with('\'')
        && literal_text.ends_with('\'')
    {
        DataValue::Str(literal_text[1..literal_text.len() - 1].to_string())
    } else if literal_text.starts_with('"') {
        DataValue::Str(parse_quoted(literal_text)?)
    } else {
        plain_scalar(literal_text)
    };
    Ok(Filter { field, op, literal })
}

fn filter_matches(value: &DataValue, filter: &Filter) -> bool {
    let mut current = value;
    for key in &filter.field {
        match current.get(key) {
            Some(next) => current = next,
            None => return false,
        }
    }
    match filter.op {
        "==" => values_equal(current, &filter.literal),
        "!=" => !values_equal(current, &filter.literal),
        "=~" => match (current, &filter.literal) {
            (DataValue::Str(haystack), DataValue::Str(needle)) => {
                haystack.to_lowercase().contains(&needle.to_lowercase())
            }
            _ => false,
        },
        "<" | "<=" | ">" | ">=" => {
            let ordering = match (current.as_f64(), filter.literal.as_f64()) {
                (Some(a), Some(b)) => a.partial_cmp(&b),
                _ => match (current, &filter.literal) {
                    (DataValue::Str(a), DataValue::Str(b)) => Some(a.cmp(b)),
                    _ => None,
                },
            };
            match (ordering, filter.op) {
                (Some(std::cmp::Ordering::Less), "<" | "<=") => true,
                (Some(std::cmp::Ordering::Equal), "<=" | ">=") => true,
                (Some(std::cmp::Ordering::Greater), ">" | ">=") => true,
                _ => false,
            }
        }
        _ => false,
    }
}

fn values_equal(a: &DataValue, b: &DataValue) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y))
            if matches!(a, DataValue::Int(_) | DataValue::Float(_))
                && matches!(b, DataValue::Int(_) | DataValue::Float(_)) =>
        {
            x == y
        }
        _ => a == b,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DataQueryHit {
    /// Concrete path, e.g. `$.items[2].name`.
    pub path: String,
    pub value: DataValue,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DataQueryOutcome {
    pub hits: Vec<DataQueryHit>,
    pub truncated: bool,
}

fn child_path(base: &str, key: &str) -> String {
    if !key.is_empty()
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !key
            .chars()
            .next()
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false)
    {
        format!("{base}.{key}")
    } else {
        let mut quoted = String::new();
        json_escape(key, &mut quoted);
        format!("{base}[{quoted}]")
    }
}

fn collect_recursive<'a>(
    value: &'a DataValue,
    path: &str,
    name: Option<&str>,
    out: &mut Vec<(String, &'a DataValue)>,
    visits: &mut usize,
) {
    if *visits > MAX_QUERY_VISITS || out.len() > MAX_QUERY_RESULTS {
        return;
    }
    *visits += 1;
    match value {
        DataValue::Obj(pairs) => {
            for (key, val) in pairs {
                let child = child_path(path, key);
                if name.map(|n| n == key).unwrap_or(true) {
                    out.push((child.clone(), val));
                }
                collect_recursive(val, &child, name, out, visits);
            }
        }
        DataValue::Arr(items) => {
            for (i, item) in items.iter().enumerate() {
                let child = format!("{path}[{i}]");
                if name.is_none() {
                    out.push((child.clone(), item));
                }
                collect_recursive(item, &child, name, out, visits);
            }
        }
        _ => {}
    }
}

/// Run a JSONPath-lite query. Hits carry cloned values so
/// callers never hold borrows into the parsed document.
pub fn query_data(value: &DataValue, path: &str) -> Result<DataQueryOutcome, String> {
    let segments = parse_path(path)?;
    let mut current: Vec<(String, &DataValue)> = vec![("$".to_string(), value)];
    let mut visits = 0usize;
    for segment in &segments {
        let mut next: Vec<(String, &DataValue)> = Vec::new();
        for (base, node) in &current {
            visits += 1;
            if visits > MAX_QUERY_VISITS {
                return Err("query visited too many nodes".into());
            }
            match segment {
                Segment::Child(name) => {
                    if let Some(val) = node.get(name) {
                        next.push((child_path(base, name), val));
                    }
                }
                Segment::Index(index) => {
                    if let DataValue::Arr(items) = node {
                        let len = items.len() as i64;
                        let resolved = if *index < 0 { len + index } else { *index };
                        if resolved >= 0 && resolved < len {
                            next.push((format!("{base}[{resolved}]"), &items[resolved as usize]));
                        }
                    }
                }
                Segment::Wildcard => match node {
                    DataValue::Arr(items) => {
                        for (i, item) in items.iter().enumerate() {
                            next.push((format!("{base}[{i}]"), item));
                        }
                    }
                    DataValue::Obj(pairs) => {
                        for (key, val) in pairs {
                            next.push((child_path(base, key), val));
                        }
                    }
                    _ => {}
                },
                Segment::RecursiveChild(name) => {
                    collect_recursive(node, base, Some(name), &mut next, &mut visits);
                }
                Segment::RecursiveWildcard => {
                    collect_recursive(node, base, None, &mut next, &mut visits);
                }
                Segment::Slice(start, end, step) => {
                    if let DataValue::Arr(items) = node {
                        let len = items.len() as i64;
                        let step = step.unwrap_or(1);
                        let resolve = |v: Option<i64>, default: i64| -> i64 {
                            match v {
                                Some(n) if n < 0 => (len + n).max(0),
                                Some(n) => n.min(len),
                                None => default,
                            }
                        };
                        if step > 0 {
                            let mut i = resolve(*start, 0);
                            let stop = resolve(*end, len);
                            while i < stop {
                                next.push((format!("{base}[{i}]"), &items[i as usize]));
                                // A huge step must end the
                                // slice, not overflow.
                                match i.checked_add(step) {
                                    Some(next_i) => i = next_i,
                                    None => break,
                                }
                            }
                        } else {
                            let mut i = match start {
                                Some(n) if *n < 0 => len + n,
                                Some(n) => (*n).min(len - 1),
                                None => len - 1,
                            };
                            let stop = match end {
                                Some(n) if *n < 0 => len + n,
                                Some(n) => *n,
                                None => -1,
                            };
                            while i > stop && i >= 0 {
                                next.push((format!("{base}[{i}]"), &items[i as usize]));
                                match i.checked_add(step) {
                                    Some(next_i) => i = next_i,
                                    None => break,
                                }
                            }
                        }
                    }
                }
                Segment::Filter(filter) => match node {
                    DataValue::Arr(items) => {
                        for (i, item) in items.iter().enumerate() {
                            if filter_matches(item, filter) {
                                next.push((format!("{base}[{i}]"), item));
                            }
                        }
                    }
                    DataValue::Obj(pairs) => {
                        for (key, val) in pairs {
                            if filter_matches(val, filter) {
                                next.push((child_path(base, key), val));
                            }
                        }
                    }
                    _ => {}
                },
            }
            if next.len() > MAX_QUERY_RESULTS * 4 {
                break;
            }
        }
        current = next;
        if current.is_empty() {
            break;
        }
    }
    let truncated = current.len() > MAX_QUERY_RESULTS;
    let hits = current
        .into_iter()
        .take(MAX_QUERY_RESULTS)
        .map(|(path, value)| DataQueryHit {
            path,
            value: value.clone(),
        })
        .collect();
    Ok(DataQueryOutcome { hits, truncated })
}

// --------------------------------------------------------------- wrappers

/// Convert one entry between data formats. Sensitive
/// entries are refused, and so is output that looks
/// sensitive (a parsed-then-emitted secret is still a
/// secret).
pub fn convert_entry_data(
    entry: &Entry,
    from: Option<DataFormat>,
    to: DataFormat,
) -> Result<String, String> {
    if entry.is_sensitive() {
        return Err("refused: sensitive entries are never converted".into());
    }
    let output = convert_data(&entry.text, from, to)?;
    if looks_sensitive(&output) {
        return Err("refused: converted output looks sensitive".into());
    }
    Ok(output)
}

/// Query one entry's structured content. Sensitive entries
/// are refused; hit values that look sensitive are dropped
/// rather than returned.
pub fn query_entry_data(
    entry: &Entry,
    from: Option<DataFormat>,
    path: &str,
) -> Result<DataQueryOutcome, String> {
    if entry.is_sensitive() {
        return Err("refused: sensitive entries are never queried".into());
    }
    let format = from.unwrap_or_else(|| detect_format(&entry.text));
    let parsed = parse_data(&entry.text, format)?;
    let mut outcome = query_data(&parsed.value, path)?;
    // Fail closed: a hit whose rendering fails (e.g. over
    // the output cap) cannot be verified non-sensitive, so
    // it is dropped rather than returned unchecked.
    outcome
        .hits
        .retain(|hit| match emit_data(&hit.value, DataFormat::Json) {
            Ok(rendered) => !looks_sensitive(&rendered),
            Err(_) => false,
        });
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EntryKind, Source};

    #[test]
    fn json_parse_and_emit_roundtrip() {
        let parsed =
            parse_json(r#"{"name":"Ada","tags":["a","b"],"n":3,"f":1.5,"ok":true,"x":null}"#)
                .unwrap();
        assert_eq!(
            parsed.value.get("name"),
            Some(&DataValue::Str("Ada".into()))
        );
        let emitted = emit_data(&parsed.value, DataFormat::Json).unwrap();
        let reparsed = parse_json(&emitted).unwrap();
        assert_eq!(reparsed.value, parsed.value);
    }

    #[test]
    fn json_escapes_and_surrogates() {
        let parsed = parse_json(r#""a\nbé😀""#).unwrap();
        assert_eq!(parsed.value, DataValue::Str("a\nbé\u{1F600}".into()));
        assert!(parse_json(r#""\ud800x""#).is_err());
        assert!(parse_json("{").is_err());
        assert!(parse_json("{} extra").is_err());
        let deep = "[".repeat(200) + &"]".repeat(200);
        assert!(parse_json(&deep).is_err());
    }

    #[test]
    fn json_duplicate_keys_counted() {
        let parsed = parse_json(r#"{"a":1,"a":2}"#).unwrap();
        assert_eq!(parsed.duplicate_keys, 1);
        assert_eq!(parsed.value.get("a"), Some(&DataValue::Int(2)));
    }

    #[test]
    fn yaml_block_structures() {
        let parsed = parse_yaml(
            "name: Ada\nage: 36\ntags:\n  - math\n  - code\naddress:\n  city: London\n  zip: '0123'\nactive: true\nnote: null\n",
        )
        .unwrap();
        assert_eq!(
            parsed.value.get("name"),
            Some(&DataValue::Str("Ada".into()))
        );
        assert_eq!(
            parsed.value.get("address").and_then(|a| a.get("zip")),
            Some(&DataValue::Str("0123".into()))
        );
        assert_eq!(parsed.value.get("active"), Some(&DataValue::Bool(true)));
    }

    #[test]
    fn yaml_sequence_of_mappings_and_flow() {
        let parsed = parse_yaml(
            "items:\n  - name: one\n    qty: 2\n  - name: two\n    qty: 3\npoint: {x: 1, y: [2, 3]}\n",
        )
        .unwrap();
        let items = parsed.value.get("items").unwrap();
        let outcome = query_data(&parsed.value, "$.items[*].name").unwrap();
        assert_eq!(outcome.hits.len(), 2);
        assert_eq!(outcome.hits[1].value, DataValue::Str("two".into()));
        assert!(matches!(items, DataValue::Arr(a) if a.len() == 2));
    }

    #[test]
    fn yaml_refuses_anchors_and_tabs() {
        assert!(parse_yaml("a: &anchor 1\nb: *anchor\n").is_err());
        assert!(parse_yaml("a:\n\tb: 1\n").is_err());
        assert!(parse_yaml("a: |\n  block\n").is_err());
    }

    #[test]
    fn toml_tables_and_arrays() {
        let parsed = parse_toml(
            "title = \"demo\"\ncount = 0x10\n[owner]\nname = \"Ada\"\n[server]\nhost = \"localhost\"\nports = [8000, 8001]\n[[items]]\nname = \"one\"\n[[items]]\nname = \"two\"\n",
        )
        .unwrap();
        assert_eq!(parsed.value.get("count"), Some(&DataValue::Int(16)));
        let outcome = query_data(&parsed.value, "$.items[*].name").unwrap();
        assert_eq!(outcome.hits.len(), 2);
        assert_eq!(
            parsed.value.get("server").and_then(|s| s.get("host")),
            Some(&DataValue::Str("localhost".into()))
        );
    }

    #[test]
    fn toml_duplicate_refused_and_dotted_keys() {
        assert!(parse_toml("a = 1\na = 2\n").is_err());
        let parsed = parse_toml("a.b.c = 1\na.b.d = 2\n").unwrap();
        let outcome = query_data(&parsed.value, "$.a.b.d").unwrap();
        assert_eq!(outcome.hits[0].value, DataValue::Int(2));
    }

    #[test]
    fn conversions_roundtrip() {
        let json = r#"{"name":"Ada","scores":[1,2],"nested":{"ok":true}}"#;
        let yaml = convert_data(json, Some(DataFormat::Json), DataFormat::Yaml).unwrap();
        let back = convert_data(&yaml, Some(DataFormat::Yaml), DataFormat::Json).unwrap();
        assert_eq!(
            parse_json(&back).unwrap().value,
            parse_json(json).unwrap().value
        );
        let toml = convert_data(json, Some(DataFormat::Json), DataFormat::Toml).unwrap();
        let back = convert_data(&toml, Some(DataFormat::Toml), DataFormat::Json).unwrap();
        assert_eq!(
            parse_json(&back).unwrap().value,
            parse_json(json).unwrap().value
        );
        // Null cannot go to TOML.
        assert!(convert_data(r#"{"a":null}"#, Some(DataFormat::Json), DataFormat::Toml).is_err());
    }

    #[test]
    fn detect_format_sniffs() {
        assert_eq!(detect_format("{\"a\":1}"), DataFormat::Json);
        assert_eq!(detect_format("[1,2]"), DataFormat::Json);
        assert_eq!(detect_format("[server]\nhost = \"x\"\n"), DataFormat::Toml);
        assert_eq!(detect_format("key = 1\n"), DataFormat::Toml);
        assert_eq!(detect_format("key: value\n"), DataFormat::Yaml);
    }

    #[test]
    fn jsonpath_features() {
        let doc = parse_json(
            r#"{"store":{"book":[{"title":"A","price":5},{"title":"B","price":15}],"bicycle":{"price":100}}}"#,
        )
        .unwrap()
        .value;
        let titles = query_data(&doc, "$.store.book[*].title").unwrap();
        assert_eq!(titles.hits.len(), 2);
        assert_eq!(titles.hits[0].path, "$.store.book[0].title");
        let prices = query_data(&doc, "$..price").unwrap();
        assert_eq!(prices.hits.len(), 3);
        let cheap = query_data(&doc, "$.store.book[?(@.price < 10)].title").unwrap();
        assert_eq!(cheap.hits.len(), 1);
        assert_eq!(cheap.hits[0].value, DataValue::Str("A".into()));
        let last = query_data(&doc, "$.store.book[-1].title").unwrap();
        assert_eq!(last.hits[0].value, DataValue::Str("B".into()));
        let slice = query_data(&doc, "$.store.book[0:1]").unwrap();
        assert_eq!(slice.hits.len(), 1);
        let contains = query_data(&doc, "$.store.book[?(@.title =~ 'a')]").unwrap();
        assert_eq!(contains.hits.len(), 1);
        assert!(query_data(&doc, "store.book").is_err());
        assert!(query_data(&doc, "$.store[").is_err());
        assert!(query_data(&doc, "$[?(@.x === 1)]").is_err());
    }

    #[test]
    fn entry_wrappers_refuse_sensitive() {
        let entry = |text: &str, sensitive: bool| Entry {
            id: 11,
            text: text.into(),
            kind: EntryKind::Code,
            pinned: false,
            created_unix: 0,
            source: Source::Manual,
            sensitive,
            copy_count: 1,
        };
        let yaml = convert_entry_data(&entry("{\"a\": 1}", false), None, DataFormat::Yaml).unwrap();
        assert!(yaml.contains("a: 1"));
        assert!(convert_entry_data(&entry("{\"a\": 1}", true), None, DataFormat::Yaml).is_err());
        assert!(convert_entry_data(
            &entry("{\"api_key\": \"abc123secret\"}", false),
            None,
            DataFormat::Yaml
        )
        .is_err());
        let hits = query_entry_data(&entry("{\"a\": [1,2]}", false), None, "$.a[*]").unwrap();
        assert_eq!(hits.hits.len(), 2);
        assert!(query_entry_data(&entry("{\"a\": 1}", true), None, "$.a").is_err());
    }

    #[test]
    fn slice_huge_step_does_not_overflow() {
        let doc = parse_json("[10,20,30]").unwrap().value;
        let hits = query_data(&doc, "$[1:3:9223372036854775807]").unwrap();
        assert_eq!(hits.hits.len(), 1);
        assert_eq!(hits.hits[0].value, DataValue::Int(20));
        let hits = query_data(&doc, "$[2::-9223372036854775808]").unwrap();
        assert_eq!(hits.hits.len(), 1);
        assert_eq!(hits.hits[0].value, DataValue::Int(30));
        let hits = query_data(&doc, "$[::-9223372036854775807]").unwrap();
        assert_eq!(hits.hits.len(), 1);
    }

    #[test]
    fn multibyte_and_lone_quote_paths_do_not_panic() {
        let doc = parse_json(r#"[{"a":1}]"#).unwrap().value;
        // Multibyte in a filter field: clean error, no
        // byte-boundary panic.
        assert!(query_data(&doc, "$[?(@.\u{e9} == 1)]").is_err());
        // Multibyte inside a quoted filter literal is fine.
        let hits = query_data(&doc, "$[?(@.a == '\u{e9}')]").unwrap();
        assert!(hits.hits.is_empty());
        // Lone quotes / brackets: errors or plain scalars,
        // never reversed-slice panics.
        assert!(query_data(&doc, "$[']").is_err());
        assert!(query_data(&doc, "$[?(@.a == ')]").is_err());
        assert!(parse_yaml("[").is_ok());
        assert!(parse_yaml("{").is_ok());
        assert!(parse_yaml("a: [\n").is_ok());
        assert!(parse_toml("a = [\n").is_err());
        assert!(parse_toml("a = {\n").is_err());
    }

    #[test]
    fn oversized_hit_is_dropped_fail_closed() {
        // A hit whose JSON rendering exceeds the output cap
        // cannot be verified non-sensitive; it must be
        // dropped, not returned unchecked.
        let big = DataValue::Str("\u{1}".repeat(100_000));
        assert!(emit_data(&big, DataFormat::Json).is_err());
        let entry = |text: String| Entry {
            id: 12,
            text,
            kind: EntryKind::Code,
            pinned: false,
            created_unix: 0,
            source: Source::Manual,
            sensitive: false,
            copy_count: 1,
        };
        let text = format!("k = '{}'\n", "\u{1}".repeat(100_000));
        let hits = query_entry_data(&entry(text), Some(DataFormat::Toml), "$.k").unwrap();
        assert!(hits.hits.is_empty(), "oversized hit must be dropped");
        // A small verifiable hit is still returned.
        let hits =
            query_entry_data(&entry("k = 'abc'\n".into()), Some(DataFormat::Toml), "$.k").unwrap();
        assert_eq!(hits.hits.len(), 1);
    }

    #[test]
    fn toml_multiline_array_parses_in_linear_time() {
        // 40k lines joining one array: rescanning the whole
        // pending statement per line would be quadratic.
        let mut text = String::from("a = [\n");
        for _ in 0..40_000 {
            text.push_str("1,\n");
        }
        text.push_str("]\n");
        let start = std::time::Instant::now();
        let parsed = parse_toml(&text).unwrap();
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "TOML parse took {:?}",
            start.elapsed()
        );
        assert!(
            matches!(parsed.value.get("a"), Some(DataValue::Arr(items)) if items.len() == 40_000)
        );
    }

    #[test]
    fn many_keys_duplicate_handling_stays_fast() {
        // 15k distinct keys plus a duplicate of the first:
        // duplicate handling must not rescan all prior keys.
        let mut json = String::from("{");
        for i in 0..15_000 {
            if i > 0 {
                json.push(',');
            }
            json.push_str(&format!("\"k{i}\":{i}"));
        }
        json.push_str(",\"k0\":99999}");
        let start = std::time::Instant::now();
        let parsed = parse_json(&json).unwrap();
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(parsed.duplicate_keys, 1);
        assert_eq!(parsed.value.get("k0"), Some(&DataValue::Int(99999)));
        assert_eq!(parsed.value.get("k14999"), Some(&DataValue::Int(14999)));

        let mut yaml = String::new();
        for i in 0..15_000 {
            yaml.push_str(&format!("k{i}: {i}\n"));
        }
        yaml.push_str("k0: 99999\n");
        let start = std::time::Instant::now();
        let parsed = parse_yaml(&yaml).unwrap();
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(parsed.duplicate_keys, 1);
        assert_eq!(parsed.value.get("k0"), Some(&DataValue::Int(99999)));
    }

    #[test]
    fn yaml_emit_quotes_ambiguous_strings() {
        let value = DataValue::Obj(vec![
            ("a".into(), DataValue::Str("true".into())),
            ("b".into(), DataValue::Str("0123".into())),
            ("c".into(), DataValue::Str("plain".into())),
        ]);
        let yaml = emit_data(&value, DataFormat::Yaml).unwrap();
        let back = parse_yaml(&yaml).unwrap();
        assert_eq!(back.value, value);
    }
}
