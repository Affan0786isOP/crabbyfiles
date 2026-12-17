//! Language Server Protocol client (LSP 3.17 subset), pure Rust.
//!
//! The editor previously had no language-server support at all:
//! highlighting/outline are lexical. This module is a real client
//! for an external server process the user opts into
//! (`CRABBY_EDIT_LSP=<command...>` in the binary; nothing is
//! spawned by default and no server is bundled or downloaded).
//!
//! Implemented honestly:
//! - JSON-RPC 2.0 over `Content-Length` framing (own bounded JSON
//!   parser/serializer, no new dependencies), incremental decode.
//! - `initialize`/`initialized` handshake advertising only what
//!   this client actually does: full-document sync, `didSave`,
//!   publish-diagnostics, hover (plaintext/markdown), completion
//!   (no snippet support claimed), definition with link support,
//!   `workspace/configuration` (answered with nulls: we have no
//!   settings to give), UTF-16 positions.
//! - `textDocument/didOpen|didChange|didClose|didSave` with
//!   per-document version tracking; unchanged text is not resent.
//! - `textDocument/publishDiagnostics` stored per URI.
//! - `textDocument/hover`, `textDocument/completion`,
//!   `textDocument/definition` requests with a caller timeout
//!   (`$/cancelRequest` on expiry) and tolerant result parsing
//!   (MarkupContent/MarkedString/array hovers, CompletionList or
//!   bare arrays, Location/LocationLink/array definitions).
//! - Server-to-client requests: `workspace/configuration`,
//!   `window/workDoneProgress/create` and capability
//!   register/unregister are acknowledged; `workspace/applyEdit`
//!   is refused with `applied: false` (edits are not applied
//!   silently); anything else gets MethodNotFound.
//! - UTF-16 code-unit position <-> byte offset conversion and
//!   `file://` URI percent-encoding/decoding.
//!
//! Not implemented (not advertised): incremental sync, rename,
//! references, formatting, code actions, semantic tokens,
//! workspace edits, watched-files, snippet completion items.
//! Requests are synchronous-with-timeout from the caller's point
//! of view; diagnostics/notifications are drained non-blockingly
//! via [`LspClient::poll`].

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::Language;

/// Largest single JSON-RPC message accepted from a server.
pub const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
/// Deepest JSON nesting accepted from a server.
const MAX_JSON_DEPTH: usize = 128;

// ------------------------------------------------------------------ JSON

/// Minimal JSON value: enough for JSON-RPC, bounded on parse.
#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    pub fn obj(fields: Vec<(&str, Json)>) -> Json {
        Json::Object(
            fields
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        )
    }
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(fields) => fields.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Num(n) if n.is_finite() => Some(*n as i64),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Array(items) => Some(items),
            _ => None,
        }
    }
    pub fn is_null(&self) -> bool {
        matches!(self, Json::Null)
    }

    pub fn parse(text: &str) -> Result<Json, String> {
        let bytes = text.as_bytes();
        let mut pos = 0usize;
        let value = parse_value(bytes, &mut pos, 0)?;
        skip_ws(bytes, &mut pos);
        if pos != bytes.len() {
            return Err(format!("trailing data at byte {pos}"));
        }
        Ok(value)
    }

    pub fn to_string_compact(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(true) => out.push_str("true"),
            Json::Bool(false) => out.push_str("false"),
            Json::Num(n) => {
                if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
                    out.push_str(&format!("{}", *n as i64));
                } else {
                    out.push_str(&format!("{n}"));
                }
            }
            Json::Str(s) => write_json_string(s, out),
            Json::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Json::Object(fields) => {
                out.push('{');
                for (i, (k, v)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_json_string(k, out);
                    out.push(':');
                    v.write(out);
                }
                out.push('}');
            }
        }
    }
}

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\n' | b'\r') {
        *pos += 1;
    }
}

fn parse_value(bytes: &[u8], pos: &mut usize, depth: usize) -> Result<Json, String> {
    if depth > MAX_JSON_DEPTH {
        return Err("JSON nested too deeply".into());
    }
    skip_ws(bytes, pos);
    let Some(&b) = bytes.get(*pos) else {
        return Err("unexpected end of JSON".into());
    };
    match b {
        b'{' => {
            *pos += 1;
            let mut fields = Vec::new();
            skip_ws(bytes, pos);
            if bytes.get(*pos) == Some(&b'}') {
                *pos += 1;
                return Ok(Json::Object(fields));
            }
            loop {
                skip_ws(bytes, pos);
                let key = match parse_value(bytes, pos, depth + 1)? {
                    Json::Str(s) => s,
                    _ => return Err("object key is not a string".into()),
                };
                skip_ws(bytes, pos);
                if bytes.get(*pos) != Some(&b':') {
                    return Err("expected ':' in object".into());
                }
                *pos += 1;
                let value = parse_value(bytes, pos, depth + 1)?;
                fields.push((key, value));
                skip_ws(bytes, pos);
                match bytes.get(*pos) {
                    Some(b',') => *pos += 1,
                    Some(b'}') => {
                        *pos += 1;
                        return Ok(Json::Object(fields));
                    }
                    _ => return Err("expected ',' or '}' in object".into()),
                }
            }
        }
        b'[' => {
            *pos += 1;
            let mut items = Vec::new();
            skip_ws(bytes, pos);
            if bytes.get(*pos) == Some(&b']') {
                *pos += 1;
                return Ok(Json::Array(items));
            }
            loop {
                items.push(parse_value(bytes, pos, depth + 1)?);
                skip_ws(bytes, pos);
                match bytes.get(*pos) {
                    Some(b',') => *pos += 1,
                    Some(b']') => {
                        *pos += 1;
                        return Ok(Json::Array(items));
                    }
                    _ => return Err("expected ',' or ']' in array".into()),
                }
            }
        }
        b'"' => Ok(Json::Str(parse_json_string(bytes, pos)?)),
        b't' => parse_literal(bytes, pos, "true", Json::Bool(true)),
        b'f' => parse_literal(bytes, pos, "false", Json::Bool(false)),
        b'n' => parse_literal(bytes, pos, "null", Json::Null),
        b'-' | b'0'..=b'9' => parse_number(bytes, pos),
        _ => Err(format!("unexpected byte {b:#x} in JSON")),
    }
}

fn parse_literal(bytes: &[u8], pos: &mut usize, lit: &str, value: Json) -> Result<Json, String> {
    if bytes[*pos..].starts_with(lit.as_bytes()) {
        *pos += lit.len();
        Ok(value)
    } else {
        Err(format!("invalid literal, expected {lit}"))
    }
}

fn parse_number(bytes: &[u8], pos: &mut usize) -> Result<Json, String> {
    let start = *pos;
    if bytes.get(*pos) == Some(&b'-') {
        *pos += 1;
    }
    while matches!(
        bytes.get(*pos),
        Some(b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
    ) {
        *pos += 1;
    }
    let text = std::str::from_utf8(&bytes[start..*pos]).map_err(|_| "bad number")?;
    text.parse::<f64>()
        .map(Json::Num)
        .map_err(|_| format!("bad number {text:?}"))
}

fn parse_hex4(bytes: &[u8], pos: &mut usize) -> Result<u32, String> {
    if *pos + 4 > bytes.len() {
        return Err("truncated \\u escape".into());
    }
    let text = std::str::from_utf8(&bytes[*pos..*pos + 4]).map_err(|_| "bad \\u escape")?;
    let value = u32::from_str_radix(text, 16).map_err(|_| "bad \\u escape")?;
    *pos += 4;
    Ok(value)
}

fn parse_json_string(bytes: &[u8], pos: &mut usize) -> Result<String, String> {
    // Caller checked the opening quote.
    *pos += 1;
    let mut out = String::new();
    loop {
        let Some(&b) = bytes.get(*pos) else {
            return Err("unterminated string".into());
        };
        match b {
            b'"' => {
                *pos += 1;
                return Ok(out);
            }
            b'\\' => {
                *pos += 1;
                let esc = *bytes.get(*pos).ok_or("unterminated escape")?;
                *pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{08}'),
                    b'f' => out.push('\u{0c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let unit = parse_hex4(bytes, pos)?;
                        if (0xD800..0xDC00).contains(&unit) {
                            // High surrogate: expect a low one.
                            if bytes[*pos..].starts_with(b"\\u") {
                                *pos += 2;
                                let low = parse_hex4(bytes, pos)?;
                                if (0xDC00..0xE000).contains(&low) {
                                    let cp = 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                                    out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                                } else {
                                    out.push('\u{FFFD}');
                                    out.push(char::from_u32(low).unwrap_or('\u{FFFD}'));
                                }
                            } else {
                                out.push('\u{FFFD}');
                            }
                        } else {
                            out.push(char::from_u32(unit).unwrap_or('\u{FFFD}'));
                        }
                    }
                    _ => return Err("invalid string escape".into()),
                }
            }
            _ => {
                // Copy one UTF-8 scalar; the input is &str-derived
                // bytes, so sequences are valid.
                let rest = std::str::from_utf8(&bytes[*pos..]).map_err(|_| "bad UTF-8")?;
                let ch = rest.chars().next().ok_or("unterminated string")?;
                if (ch as u32) < 0x20 {
                    return Err("raw control character in string".into());
                }
                out.push(ch);
                *pos += ch.len_utf8();
            }
        }
    }
}

// ---------------------------------------------------------------- framing

/// Encode one JSON-RPC message with LSP `Content-Length` framing.
pub fn encode_frame(message: &Json) -> Vec<u8> {
    let body = message.to_string_compact();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

/// Incremental decoder for the server's framed byte stream.
/// Partial headers/bodies are buffered across `push` calls.
#[derive(Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    pub fn new() -> FrameDecoder {
        FrameDecoder { buf: Vec::new() }
    }

    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Json>, String> {
        self.buf.extend_from_slice(chunk);
        let mut messages = Vec::new();
        loop {
            let Some(header_end) = find_header_end(&self.buf) else {
                if self.buf.len() > 64 * 1024 {
                    return Err("LSP header exceeds 64 KiB without terminator".into());
                }
                break;
            };
            let header = std::str::from_utf8(&self.buf[..header_end])
                .map_err(|_| "LSP header is not UTF-8")?
                .to_string();
            let mut content_length: Option<usize> = None;
            for line in header.split("\r\n") {
                let Some((name, value)) = line.split_once(':') else {
                    continue;
                };
                if name.trim().eq_ignore_ascii_case("content-length") {
                    content_length = Some(
                        value
                            .trim()
                            .parse::<usize>()
                            .map_err(|_| "bad Content-Length header")?,
                    );
                }
                // Content-Type and anything else: ignored per spec.
            }
            let len = content_length.ok_or("missing Content-Length header")?;
            if len > MAX_MESSAGE_BYTES {
                return Err(format!("LSP message of {len} bytes exceeds cap"));
            }
            let body_start = header_end + 4;
            if self.buf.len() < body_start + len {
                break; // wait for the rest of the body
            }
            let body = std::str::from_utf8(&self.buf[body_start..body_start + len])
                .map_err(|_| "LSP message body is not UTF-8")?
                .to_string();
            self.buf.drain(..body_start + len);
            messages.push(Json::parse(&body)?);
        }
        Ok(messages)
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

// ------------------------------------------------------------------ types

/// LSP position: zero-based line, zero-based UTF-16 code-unit column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

impl Position {
    fn to_json(self) -> Json {
        Json::obj(vec![
            ("line", Json::Num(self.line as f64)),
            ("character", Json::Num(self.character as f64)),
        ])
    }
    fn from_json(value: &Json) -> Option<Position> {
        Some(Position {
            line: value.get("line")?.as_i64()?.max(0) as u32,
            character: value.get("character")?.as_i64()?.max(0) as u32,
        })
    }
}

impl Range {
    fn from_json(value: &Json) -> Option<Range> {
        Some(Range {
            start: Position::from_json(value.get("start")?)?,
            end: Position::from_json(value.get("end")?)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error = 1,
    Warning = 2,
    Information = 3,
    Hint = 4,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Error => "Error",
            Severity::Warning => "Warning",
            Severity::Information => "Info",
            Severity::Hint => "Hint",
        }
    }
    fn from_i64(n: i64) -> Severity {
        match n {
            2 => Severity::Warning,
            3 => Severity::Information,
            4 => Severity::Hint,
            // Spec: omitted severity reads as Error; unknown values
            // are treated the same rather than dropped.
            _ => Severity::Error,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub range: Range,
    pub severity: Severity,
    pub code: Option<String>,
    pub source: Option<String>,
    pub message: String,
}

impl Diagnostic {
    fn from_json(value: &Json) -> Option<Diagnostic> {
        let range = Range::from_json(value.get("range")?)?;
        let message = value.get("message")?.as_str()?.to_string();
        let severity = value
            .get("severity")
            .and_then(Json::as_i64)
            .map(Severity::from_i64)
            .unwrap_or(Severity::Error);
        let code = match value.get("code") {
            Some(Json::Str(s)) => Some(s.clone()),
            Some(Json::Num(n)) => Some(format!("{}", *n as i64)),
            _ => None,
        };
        Some(Diagnostic {
            range,
            severity,
            code,
            source: value
                .get("source")
                .and_then(Json::as_str)
                .map(str::to_string),
            message,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hover {
    pub text: String,
    pub range: Option<Range>,
}

/// Parse a `textDocument/hover` result (null, MarkupContent,
/// MarkedString, or an array of MarkedStrings).
pub fn parse_hover(result: &Json) -> Option<Hover> {
    if result.is_null() {
        return None;
    }
    let contents = result.get("contents")?;
    let text = match contents {
        Json::Str(s) => s.clone(),
        Json::Array(items) => items
            .iter()
            .filter_map(|item| match item {
                Json::Str(s) => Some(s.clone()),
                other => other
                    .get("value")
                    .and_then(Json::as_str)
                    .map(str::to_string),
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
        other => other.get("value")?.as_str()?.to_string(),
    };
    if text.trim().is_empty() {
        return None;
    }
    Some(Hover {
        text,
        range: result.get("range").and_then(Range::from_json),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompletionItem {
    pub label: String,
    pub detail: Option<String>,
    /// Text to insert: `textEdit.newText`, else `insertText`,
    /// else the label. Snippet syntax is not advertised, so this
    /// is plain text.
    pub insert_text: String,
    pub kind: Option<i64>,
}

/// Parse a `textDocument/completion` result: bare array or
/// CompletionList. Returns items plus the `isIncomplete` flag.
pub fn parse_completion(result: &Json) -> (Vec<CompletionItem>, bool) {
    let (items, incomplete) = match result {
        Json::Array(items) => (items.as_slice(), false),
        Json::Object(_) => (
            result.get("items").and_then(Json::as_array).unwrap_or(&[]),
            matches!(result.get("isIncomplete"), Some(Json::Bool(true))),
        ),
        _ => return (Vec::new(), false),
    };
    let parsed = items
        .iter()
        .filter_map(|item| {
            let label = item.get("label")?.as_str()?.to_string();
            let insert_text = item
                .get("textEdit")
                .and_then(|edit| edit.get("newText"))
                .and_then(Json::as_str)
                .or_else(|| item.get("insertText").and_then(Json::as_str))
                .unwrap_or(&label)
                .to_string();
            Some(CompletionItem {
                label,
                detail: item
                    .get("detail")
                    .and_then(Json::as_str)
                    .map(str::to_string),
                insert_text,
                kind: item.get("kind").and_then(Json::as_i64),
            })
        })
        .collect();
    (parsed, incomplete)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    pub uri: String,
    pub range: Range,
}

/// Parse a `textDocument/definition` result: null, one Location,
/// a LocationLink, or an array mixing both.
pub fn parse_locations(result: &Json) -> Vec<Location> {
    fn one(value: &Json) -> Option<Location> {
        if let (Some(uri), Some(range)) = (
            value.get("uri").and_then(Json::as_str),
            value.get("range").and_then(Range::from_json),
        ) {
            return Some(Location {
                uri: uri.to_string(),
                range,
            });
        }
        let uri = value.get("targetUri")?.as_str()?;
        let range = value
            .get("targetSelectionRange")
            .and_then(Range::from_json)
            .or_else(|| value.get("targetRange").and_then(Range::from_json))?;
        Some(Location {
            uri: uri.to_string(),
            range,
        })
    }
    match result {
        Json::Array(items) => items.iter().filter_map(one).collect(),
        Json::Null => Vec::new(),
        other => one(other).into_iter().collect(),
    }
}

// ------------------------------------------------------- position mapping

/// Byte offset in `text` -> LSP position (UTF-16 code units).
pub fn offset_to_position(text: &str, offset: usize) -> Position {
    let offset = offset.min(text.len());
    let offset = (0..=offset)
        .rev()
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(0);
    let mut line = 0u32;
    let mut character = 0u32;
    for ch in text[..offset].chars() {
        if ch == '\n' {
            line += 1;
            character = 0;
        } else {
            character += ch.len_utf16() as u32;
        }
    }
    Position { line, character }
}

/// LSP position -> byte offset in `text`, clamped to the document.
/// A column landing inside a surrogate pair snaps to that
/// character's start; a column past the line end clamps to it.
pub fn position_to_offset(text: &str, position: Position) -> usize {
    let mut line_start = 0usize;
    for _ in 0..position.line {
        match text[line_start..].find('\n') {
            Some(nl) => line_start += nl + 1,
            None => return text.len(),
        }
    }
    let line_end = text[line_start..]
        .find('\n')
        .map(|nl| line_start + nl)
        .unwrap_or(text.len());
    let mut units = 0u32;
    for (i, ch) in text[line_start..line_end].char_indices() {
        if units >= position.character {
            return line_start + i;
        }
        let width = ch.len_utf16() as u32;
        if units + width > position.character {
            return line_start + i; // inside a surrogate pair
        }
        units += width;
    }
    line_end
}

// ------------------------------------------------------------------- URIs

/// LSP `languageId` for a document language.
pub fn language_id(language: Language) -> &'static str {
    match language {
        Language::Plain => "plaintext",
        Language::Rust => "rust",
        Language::Python => "python",
        Language::JavaScript => "javascript",
        Language::TypeScript => "typescript",
        Language::Json => "json",
        Language::Toml => "toml",
        Language::Markdown => "markdown",
        Language::Shell => "shellscript",
        Language::C => "c",
        Language::Cpp => "cpp",
        Language::Go => "go",
        Language::Html => "html",
        Language::Css => "css",
        Language::Yaml => "yaml",
    }
}

/// `file://` URI for a path (relative paths resolve against the
/// current directory). Non-ASCII and reserved bytes are
/// percent-encoded; Windows drive paths become `file:///C:/...`.
pub fn uri_for_path(path: &Path) -> String {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let raw = absolute.to_string_lossy().replace('\\', "/");
    let mut uri = String::from("file://");
    if !raw.starts_with('/') {
        uri.push('/');
    }
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'.' | b'_' | b'~' => {
                uri.push(byte as char)
            }
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

/// Inverse of [`uri_for_path`]; `None` for non-file URIs.
pub fn path_for_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let mut bytes = Vec::with_capacity(rest.len());
    let raw = rest.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            let hex = std::str::from_utf8(&raw[i + 1..i + 3]).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    let mut path = String::from_utf8(bytes).ok()?;
    // file:///C:/... -> C:/... on Windows-style URIs.
    if path.len() > 2
        && path.as_bytes()[0] == b'/'
        && path.as_bytes()[2] == b':'
        && path.as_bytes()[1].is_ascii_alphabetic()
    {
        path.remove(0);
    }
    Some(PathBuf::from(path))
}

// ----------------------------------------------------------------- client

#[derive(Clone, Debug, PartialEq)]
pub enum LspEvent {
    /// Diagnostics for this URI were replaced (possibly cleared).
    Diagnostics { uri: String },
    /// `window/logMessage` / `window/showMessage` from the server.
    Message { severity: Severity, text: String },
    /// The transport died (EOF, framing error, process exit).
    Died { reason: String },
}

struct OpenDoc {
    version: i64,
    text: String,
}

pub struct LspClient {
    writer: Box<dyn Write + Send>,
    rx: Receiver<Result<Json, String>>,
    next_id: i64,
    pending: HashMap<i64, String>,
    responses: HashMap<i64, Result<Json, String>>,
    diagnostics: HashMap<String, Vec<Diagnostic>>,
    open: HashMap<String, OpenDoc>,
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    capabilities: Json,
    initialized: bool,
    dead: Option<String>,
    child: Option<Child>,
}

impl LspClient {
    /// Client over an arbitrary transport: `writer` receives framed
    /// messages, `rx` delivers decoded server messages (or a fatal
    /// transport error). Used by [`LspClient::spawn`] and tests.
    pub fn from_transport(
        writer: Box<dyn Write + Send>,
        rx: Receiver<Result<Json, String>>,
    ) -> LspClient {
        LspClient {
            writer,
            rx,
            next_id: 1,
            pending: HashMap::new(),
            responses: HashMap::new(),
            diagnostics: HashMap::new(),
            open: HashMap::new(),
            server_name: None,
            server_version: None,
            capabilities: Json::Null,
            initialized: false,
            dead: None,
            child: None,
        }
    }

    /// Spawn a language server process and talk to its stdio.
    /// The server's stderr is inherited so its own errors stay
    /// visible in the launching terminal; stdout is protocol-only.
    pub fn spawn(program: &str, args: &[String]) -> std::io::Result<LspClient> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let mut stdout = child.stdout.take().expect("piped stdout");
        let (tx, rx) = channel::<Result<Json, String>>();
        std::thread::spawn(move || {
            let mut decoder = FrameDecoder::new();
            let mut buf = [0u8; 8192];
            loop {
                match stdout.read(&mut buf) {
                    Ok(0) => {
                        let _ = tx.send(Err("language server closed its output".into()));
                        return;
                    }
                    Ok(n) => match decoder.push(&buf[..n]) {
                        Ok(messages) => {
                            for message in messages {
                                if tx.send(Ok(message)).is_err() {
                                    return;
                                }
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            return;
                        }
                    },
                    Err(e) => {
                        let _ = tx.send(Err(format!("reading from language server: {e}")));
                        return;
                    }
                }
            }
        });
        let mut client = LspClient::from_transport(Box::new(stdin), rx);
        client.child = Some(child);
        Ok(client)
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized && self.dead.is_none()
    }
    pub fn dead_reason(&self) -> Option<&str> {
        self.dead.as_deref()
    }
    /// Raw server capabilities from the initialize result.
    pub fn capabilities(&self) -> &Json {
        &self.capabilities
    }
    pub fn diagnostics_for(&self, uri: &str) -> &[Diagnostic] {
        self.diagnostics.get(uri).map(Vec::as_slice).unwrap_or(&[])
    }
    /// (errors, warnings) across every URI the server reported on.
    pub fn diagnostic_counts(&self) -> (usize, usize) {
        let mut errors = 0;
        let mut warnings = 0;
        for diags in self.diagnostics.values() {
            for diag in diags {
                match diag.severity {
                    Severity::Error => errors += 1,
                    Severity::Warning => warnings += 1,
                    _ => {}
                }
            }
        }
        (errors, warnings)
    }

    fn send(&mut self, message: &Json) -> Result<(), String> {
        if let Some(reason) = &self.dead {
            return Err(format!("language server unavailable: {reason}"));
        }
        let frame = encode_frame(message);
        self.writer
            .write_all(&frame)
            .and_then(|()| self.writer.flush())
            .map_err(|e| format!("writing to language server: {e}"))
    }

    fn notify(&mut self, method: &str, params: Json) -> Result<(), String> {
        self.send(&Json::obj(vec![
            ("jsonrpc", Json::Str("2.0".into())),
            ("method", Json::Str(method.into())),
            ("params", params),
        ]))
    }

    fn request(&mut self, method: &str, params: Json) -> Result<i64, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, method.to_string());
        let sent = self.send(&Json::obj(vec![
            ("jsonrpc", Json::Str("2.0".into())),
            ("id", Json::Num(id as f64)),
            ("method", Json::Str(method.into())),
            ("params", params),
        ]));
        if sent.is_err() {
            self.pending.remove(&id);
        }
        sent.map(|()| id)
    }

    /// Drain queued server messages without blocking. Diagnostics
    /// are stored; notable notifications come back as events.
    pub fn poll(&mut self) -> Vec<LspEvent> {
        let mut events = Vec::new();
        if self.dead.is_none() {
            if let Some(child) = &mut self.child {
                if let Ok(Some(status)) = child.try_wait() {
                    self.dead = Some(format!("language server exited ({status})"));
                    events.push(LspEvent::Died {
                        reason: self.dead.clone().unwrap(),
                    });
                }
            }
        }
        loop {
            match self.rx.try_recv() {
                Ok(Ok(message)) => {
                    if let Some(event) = self.handle(message) {
                        events.push(event);
                    }
                }
                Ok(Err(reason)) => {
                    if self.dead.is_none() {
                        self.dead = Some(reason.clone());
                        events.push(LspEvent::Died { reason });
                    }
                    break;
                }
                Err(_) => break,
            }
        }
        events
    }

    fn handle(&mut self, message: Json) -> Option<LspEvent> {
        let id = message.get("id").and_then(Json::as_i64);
        let method = message
            .get("method")
            .and_then(Json::as_str)
            .map(str::to_string);
        match (id, method) {
            // Response to one of our requests.
            (Some(id), None) => {
                self.pending.remove(&id);
                let result = if let Some(error) = message.get("error") {
                    let text = error
                        .get("message")
                        .and_then(Json::as_str)
                        .unwrap_or("unknown server error");
                    let code = error.get("code").and_then(Json::as_i64).unwrap_or(0);
                    Err(format!("server error {code}: {text}"))
                } else {
                    Ok(message.get("result").cloned().unwrap_or(Json::Null))
                };
                self.responses.insert(id, result);
                None
            }
            // Server-to-client request: must be answered.
            (Some(id), Some(method)) => {
                let params = message.get("params").cloned().unwrap_or(Json::Null);
                self.answer_server_request(id, &method, &params);
                None
            }
            // Notification.
            (None, Some(method)) => {
                let params = message.get("params").cloned().unwrap_or(Json::Null);
                self.handle_notification(&method, &params)
            }
            (None, None) => None,
        }
    }

    fn answer_server_request(&mut self, id: i64, method: &str, params: &Json) {
        let reply = |client: &mut LspClient, body: Json| {
            let mut fields = vec![
                ("jsonrpc".to_string(), Json::Str("2.0".into())),
                ("id".to_string(), Json::Num(id as f64)),
            ];
            if let Json::Object(extra) = body {
                fields.extend(extra);
            }
            let _ = client.send(&Json::Object(fields));
        };
        match method {
            "workspace/configuration" => {
                // We keep no server settings; one null per item,
                // exactly as the spec prescribes for that case.
                let count = params
                    .get("items")
                    .and_then(Json::as_array)
                    .map(<[Json]>::len)
                    .unwrap_or(0);
                reply(
                    self,
                    Json::obj(vec![("result", Json::Array(vec![Json::Null; count]))]),
                );
            }
            "window/workDoneProgress/create"
            | "client/registerCapability"
            | "client/unregisterCapability" => {
                reply(self, Json::obj(vec![("result", Json::Null)]));
            }
            "workspace/applyEdit" => {
                // Never mutate the user's buffers on a server's say
                // so; refuse honestly so the server can fall back.
                reply(
                    self,
                    Json::obj(vec![(
                        "result",
                        Json::obj(vec![
                            ("applied", Json::Bool(false)),
                            (
                                "failureReason",
                                Json::Str(
                                    "Crabby Text Editor does not apply server workspace edits"
                                        .into(),
                                ),
                            ),
                        ]),
                    )]),
                );
            }
            _ => {
                reply(
                    self,
                    Json::obj(vec![(
                        "error",
                        Json::obj(vec![
                            ("code", Json::Num(-32601.0)),
                            (
                                "message",
                                Json::Str(format!("method not supported by client: {method}")),
                            ),
                        ]),
                    )]),
                );
            }
        }
    }

    fn handle_notification(&mut self, method: &str, params: &Json) -> Option<LspEvent> {
        match method {
            "textDocument/publishDiagnostics" => {
                let uri = params.get("uri")?.as_str()?.to_string();
                let diags = params
                    .get("diagnostics")
                    .and_then(Json::as_array)
                    .map(|items| items.iter().filter_map(Diagnostic::from_json).collect())
                    .unwrap_or_default();
                self.diagnostics.insert(uri.clone(), diags);
                Some(LspEvent::Diagnostics { uri })
            }
            "window/logMessage" | "window/showMessage" => {
                let text = params.get("message")?.as_str()?.to_string();
                let severity = params
                    .get("type")
                    .and_then(Json::as_i64)
                    .map(Severity::from_i64)
                    .unwrap_or(Severity::Information);
                Some(LspEvent::Message { severity, text })
            }
            // $/progress, telemetry/event, cancel notifications and
            // anything unknown: deliberately ignored.
            _ => None,
        }
    }

    fn wait_response(&mut self, id: i64, timeout: Duration) -> Result<Json, String> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(result) = self.responses.remove(&id) {
                return result;
            }
            if let Some(reason) = &self.dead {
                return Err(format!("language server unavailable: {reason}"));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let _ = self.notify(
                    "$/cancelRequest",
                    Json::obj(vec![("id", Json::Num(id as f64))]),
                );
                self.pending.remove(&id);
                return Err(format!(
                    "language server did not answer within {} ms",
                    timeout.as_millis()
                ));
            }
            match self.rx.recv_timeout(remaining) {
                Ok(Ok(message)) => {
                    let _ = self.handle(message);
                }
                Ok(Err(reason)) => {
                    self.dead = Some(reason.clone());
                    return Err(format!("language server unavailable: {reason}"));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.dead = Some("language server connection closed".into());
                    return Err("language server connection closed".into());
                }
            }
        }
    }

    fn call(&mut self, method: &str, params: Json, timeout: Duration) -> Result<Json, String> {
        let id = self.request(method, params)?;
        self.wait_response(id, timeout)
    }

    /// `initialize` handshake + `initialized` notification.
    /// Advertises only capabilities this client really implements.
    pub fn initialize(&mut self, root_uri: Option<&str>, timeout: Duration) -> Result<(), String> {
        let text_document = Json::obj(vec![
            (
                "synchronization",
                Json::obj(vec![
                    ("dynamicRegistration", Json::Bool(false)),
                    ("willSave", Json::Bool(false)),
                    ("willSaveWaitUntil", Json::Bool(false)),
                    ("didSave", Json::Bool(true)),
                ]),
            ),
            (
                "publishDiagnostics",
                Json::obj(vec![("relatedInformation", Json::Bool(false))]),
            ),
            (
                "hover",
                Json::obj(vec![(
                    "contentFormat",
                    Json::Array(vec![
                        Json::Str("plaintext".into()),
                        Json::Str("markdown".into()),
                    ]),
                )]),
            ),
            (
                "completion",
                Json::obj(vec![(
                    "completionItem",
                    Json::obj(vec![("snippetSupport", Json::Bool(false))]),
                )]),
            ),
            (
                "definition",
                Json::obj(vec![("linkSupport", Json::Bool(true))]),
            ),
        ]);
        let params = Json::obj(vec![
            ("processId", Json::Num(std::process::id() as f64)),
            (
                "rootUri",
                root_uri.map(|u| Json::Str(u.into())).unwrap_or(Json::Null),
            ),
            (
                "capabilities",
                Json::obj(vec![
                    ("textDocument", text_document),
                    (
                        "workspace",
                        Json::obj(vec![("configuration", Json::Bool(true))]),
                    ),
                    (
                        "general",
                        Json::obj(vec![(
                            "positionEncodings",
                            Json::Array(vec![Json::Str("utf-16".into())]),
                        )]),
                    ),
                ]),
            ),
            (
                "clientInfo",
                Json::obj(vec![
                    ("name", Json::Str("Crabby Text Editor".into())),
                    ("version", Json::Str(env!("CARGO_PKG_VERSION").into())),
                ]),
            ),
        ]);
        let result = self.call("initialize", params, timeout)?;
        self.capabilities = result.get("capabilities").cloned().unwrap_or(Json::Null);
        if let Some(info) = result.get("serverInfo") {
            self.server_name = info.get("name").and_then(Json::as_str).map(str::to_string);
            self.server_version = info
                .get("version")
                .and_then(Json::as_str)
                .map(str::to_string);
        }
        self.notify("initialized", Json::obj(vec![]))?;
        self.initialized = true;
        Ok(())
    }

    /// Orderly `shutdown` + `exit`; kills the child if it lingers.
    pub fn shutdown(&mut self, timeout: Duration) {
        if self.initialized && self.dead.is_none() {
            let _ = self.call("shutdown", Json::Null, timeout);
            let _ = self.notify("exit", Json::Null);
        }
        self.initialized = false;
        if let Some(mut child) = self.child.take() {
            for _ in 0..20 {
                match child.try_wait() {
                    Ok(Some(_)) => return,
                    _ => std::thread::sleep(Duration::from_millis(25)),
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn did_open(&mut self, uri: &str, language: Language, text: &str) -> Result<(), String> {
        if self.open.contains_key(uri) {
            return self.did_change(uri, text).map(|_| ());
        }
        self.notify(
            "textDocument/didOpen",
            Json::obj(vec![(
                "textDocument",
                Json::obj(vec![
                    ("uri", Json::Str(uri.into())),
                    ("languageId", Json::Str(language_id(language).into())),
                    ("version", Json::Num(1.0)),
                    ("text", Json::Str(text.into())),
                ]),
            )]),
        )?;
        self.open.insert(
            uri.to_string(),
            OpenDoc {
                version: 1,
                text: text.to_string(),
            },
        );
        Ok(())
    }

    /// Full-sync change; returns false (sends nothing) when the
    /// text is unchanged or the document was never opened.
    pub fn did_change(&mut self, uri: &str, text: &str) -> Result<bool, String> {
        let Some(doc) = self.open.get_mut(uri) else {
            return Ok(false);
        };
        if doc.text == text {
            return Ok(false);
        }
        doc.version += 1;
        let version = doc.version;
        doc.text = text.to_string();
        self.notify(
            "textDocument/didChange",
            Json::obj(vec![
                (
                    "textDocument",
                    Json::obj(vec![
                        ("uri", Json::Str(uri.into())),
                        ("version", Json::Num(version as f64)),
                    ]),
                ),
                (
                    "contentChanges",
                    Json::Array(vec![Json::obj(vec![("text", Json::Str(text.into()))])]),
                ),
            ]),
        )?;
        Ok(true)
    }

    pub fn did_save(&mut self, uri: &str, text: Option<&str>) -> Result<(), String> {
        if !self.open.contains_key(uri) {
            return Ok(());
        }
        let mut fields = vec![(
            "textDocument",
            Json::obj(vec![("uri", Json::Str(uri.into()))]),
        )];
        if let Some(text) = text {
            fields.push(("text", Json::Str(text.into())));
        }
        self.notify("textDocument/didSave", Json::obj(fields))
    }

    pub fn did_close(&mut self, uri: &str) -> Result<(), String> {
        if self.open.remove(uri).is_none() {
            return Ok(());
        }
        self.diagnostics.remove(uri);
        self.notify(
            "textDocument/didClose",
            Json::obj(vec![(
                "textDocument",
                Json::obj(vec![("uri", Json::Str(uri.into()))]),
            )]),
        )
    }

    pub fn is_open(&self, uri: &str) -> bool {
        self.open.contains_key(uri)
    }

    fn position_params(uri: &str, position: Position) -> Json {
        Json::obj(vec![
            (
                "textDocument",
                Json::obj(vec![("uri", Json::Str(uri.into()))]),
            ),
            ("position", position.to_json()),
        ])
    }

    pub fn hover(
        &mut self,
        uri: &str,
        position: Position,
        timeout: Duration,
    ) -> Result<Option<Hover>, String> {
        let result = self.call(
            "textDocument/hover",
            Self::position_params(uri, position),
            timeout,
        )?;
        Ok(parse_hover(&result))
    }

    pub fn completion(
        &mut self,
        uri: &str,
        position: Position,
        timeout: Duration,
    ) -> Result<(Vec<CompletionItem>, bool), String> {
        let result = self.call(
            "textDocument/completion",
            Self::position_params(uri, position),
            timeout,
        )?;
        Ok(parse_completion(&result))
    }

    pub fn definition(
        &mut self,
        uri: &str,
        position: Position,
        timeout: Duration,
    ) -> Result<Vec<Location>, String> {
        let result = self.call(
            "textDocument/definition",
            Self::position_params(uri, position),
            timeout,
        )?;
        Ok(parse_locations(&result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn json_round_trip_and_escapes() {
        let value = Json::parse(r#"{"a":[1,-2.5e2,true,null,"x\né😀"],"b":{"c":"d"}}"#).unwrap();
        assert_eq!(value.get("a").unwrap().as_array().unwrap().len(), 5);
        let text = value.to_string_compact();
        assert_eq!(Json::parse(&text).unwrap(), value);
        // Surrogate pair escape decodes to the astral character.
        assert_eq!(
            Json::parse(r#""\ud83e\udd80""#).unwrap(),
            Json::Str("🦀".into())
        );
        // Lone surrogate degrades to replacement char, not a panic.
        assert_eq!(
            Json::parse(r#""\ud83e x""#).unwrap(),
            Json::Str("\u{FFFD} x".into())
        );
        for bad in ["{", "[1,]", "\"unterminated", "tru", "{\"a\":}", "01x", ""] {
            assert!(Json::parse(bad).is_err(), "should reject {bad:?}");
        }
        let deep = "[".repeat(200) + &"]".repeat(200);
        assert!(Json::parse(&deep).is_err(), "depth cap");
    }

    #[test]
    fn framing_incremental_and_headers() {
        let msg = Json::obj(vec![("jsonrpc", Json::Str("2.0".into()))]);
        let frame = encode_frame(&msg);
        let mut decoder = FrameDecoder::new();
        let mut got = Vec::new();
        for chunk in frame.chunks(3) {
            got.extend(decoder.push(chunk).unwrap());
        }
        assert_eq!(got, vec![msg.clone()]);
        // Content-Type header + two frames in one chunk.
        let body = msg.to_string_compact();
        let raw = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut both = raw.into_bytes();
        both.extend_from_slice(&encode_frame(&msg));
        let mut decoder = FrameDecoder::new();
        assert_eq!(decoder.push(&both).unwrap().len(), 2);
        // Missing / bogus length and oversize are hard errors.
        let mut decoder = FrameDecoder::new();
        assert!(decoder.push(b"X-Test: 1\r\n\r\n{}").is_err());
        let mut decoder = FrameDecoder::new();
        assert!(decoder.push(b"Content-Length: nope\r\n\r\n{}").is_err());
        let mut decoder = FrameDecoder::new();
        let huge = format!("Content-Length: {}\r\n\r\n", MAX_MESSAGE_BYTES + 1);
        assert!(decoder.push(huge.as_bytes()).is_err());
    }

    #[test]
    fn utf16_position_mapping() {
        let text = "aé🦀b\nsecond\n";
        // 'a'(1) 'é'(1) '🦀'(2) -> b at unit 4, byte 1+2+4=7.
        assert_eq!(
            offset_to_position(text, 7),
            Position {
                line: 0,
                character: 4
            }
        );
        assert_eq!(
            position_to_offset(
                text,
                Position {
                    line: 0,
                    character: 4
                }
            ),
            7
        );
        // Inside the crab's surrogate pair snaps to its start.
        assert_eq!(
            position_to_offset(
                text,
                Position {
                    line: 0,
                    character: 3
                }
            ),
            3
        );
        // Clamps: past line end, past document end.
        assert_eq!(
            position_to_offset(
                text,
                Position {
                    line: 0,
                    character: 99
                }
            ),
            8
        );
        assert_eq!(
            position_to_offset(
                text,
                Position {
                    line: 99,
                    character: 0
                }
            ),
            text.len()
        );
        assert_eq!(
            offset_to_position(text, 9),
            Position {
                line: 1,
                character: 0
            }
        );
    }

    #[test]
    fn uri_round_trip() {
        let uri = uri_for_path(Path::new("/home/u/my file #1.rs"));
        assert_eq!(uri, "file:///home/u/my%20file%20%231.rs");
        assert_eq!(
            path_for_uri(&uri),
            Some(PathBuf::from("/home/u/my file #1.rs"))
        );
        assert_eq!(
            path_for_uri("file:///C:/Users/u/a%20b.rs"),
            Some(PathBuf::from("C:/Users/u/a b.rs"))
        );
        assert_eq!(path_for_uri("untitled:Untitled-1"), None);
        assert_eq!(language_id(Language::Rust), "rust");
        assert_eq!(language_id(Language::Shell), "shellscript");
    }

    #[test]
    fn result_parsers() {
        let hover = Json::parse(
            r#"{"contents":{"kind":"markdown","value":"fn open()"},"range":{"start":{"line":1,"character":2},"end":{"line":1,"character":6}}}"#,
        )
        .unwrap();
        let parsed = parse_hover(&hover).unwrap();
        assert_eq!(parsed.text, "fn open()");
        assert_eq!(parsed.range.unwrap().start.line, 1);
        let legacy =
            Json::parse(r#"{"contents":[{"language":"rust","value":"let x"},"docs"]}"#).unwrap();
        assert_eq!(parse_hover(&legacy).unwrap().text, "let x\n\ndocs");
        assert!(parse_hover(&Json::Null).is_none());

        let list = Json::parse(
            r#"{"isIncomplete":true,"items":[{"label":"open","detail":"fn","textEdit":{"newText":"open()"}},{"label":"close","insertText":"close()"},{"label":"plain"}]}"#,
        )
        .unwrap();
        let (items, incomplete) = parse_completion(&list);
        assert!(incomplete);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].insert_text, "open()");
        assert_eq!(items[1].insert_text, "close()");
        assert_eq!(items[2].insert_text, "plain");
        let (items, incomplete) = parse_completion(&Json::parse(r#"[{"label":"a"}]"#).unwrap());
        assert_eq!(items.len(), 1);
        assert!(!incomplete);

        let defs = Json::parse(
            r#"[{"uri":"file:///a.rs","range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}}},{"targetUri":"file:///b.rs","targetRange":{"start":{"line":2,"character":0},"end":{"line":9,"character":0}},"targetSelectionRange":{"start":{"line":2,"character":3},"end":{"line":2,"character":7}}}]"#,
        )
        .unwrap();
        let locations = parse_locations(&defs);
        assert_eq!(locations.len(), 2);
        assert_eq!(locations[1].uri, "file:///b.rs");
        assert_eq!(locations[1].range.start.character, 3);
        assert!(parse_locations(&Json::Null).is_empty());
    }

    /// In-memory transport: written frames collect in a shared
    /// buffer; the test injects server messages through the channel.
    struct SharedWriter(Arc<Mutex<Vec<u8>>>);
    impl Write for SharedWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    type TestTransport = (
        LspClient,
        Arc<Mutex<Vec<u8>>>,
        std::sync::mpsc::Sender<Result<Json, String>>,
    );

    fn test_client() -> TestTransport {
        let written = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = channel();
        let client = LspClient::from_transport(Box::new(SharedWriter(written.clone())), rx);
        (client, written, tx)
    }

    fn written_messages(written: &Arc<Mutex<Vec<u8>>>) -> Vec<Json> {
        let bytes = written.lock().unwrap().clone();
        FrameDecoder::new().push(&bytes).unwrap()
    }

    /// Spawn a fake server thread that answers each request with
    /// `responder(method)` and records notifications.
    fn fake_server(
        written: Arc<Mutex<Vec<u8>>>,
        tx: std::sync::mpsc::Sender<Result<Json, String>>,
        responder: impl Fn(&str) -> Json + Send + 'static,
    ) -> Arc<Mutex<Vec<Json>>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        std::thread::spawn(move || {
            let mut decoder = FrameDecoder::new();
            let mut consumed = 0usize;
            for _ in 0..20000 {
                let bytes = written.lock().unwrap().clone();
                if bytes.len() > consumed {
                    let fresh = bytes[consumed..].to_vec();
                    consumed = bytes.len();
                    if let Ok(messages) = decoder.push(&fresh) {
                        for message in messages {
                            seen_thread.lock().unwrap().push(message.clone());
                            if let (Some(id), Some(method)) = (
                                message.get("id").and_then(Json::as_i64),
                                message.get("method").and_then(Json::as_str),
                            ) {
                                let reply = Json::obj(vec![
                                    ("jsonrpc", Json::Str("2.0".into())),
                                    ("id", Json::Num(id as f64)),
                                    ("result", responder(method)),
                                ]);
                                if tx.send(Ok(reply)).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        seen
    }

    #[test]
    fn initialize_did_open_change_close_flow() {
        let (mut client, written, tx) = test_client();
        let seen = fake_server(written.clone(), tx, |method| {
            match method {
            "initialize" => Json::parse(
                r#"{"capabilities":{"hoverProvider":true},"serverInfo":{"name":"fake-ls","version":"1.2"}}"#,
            )
            .unwrap(),
            _ => Json::Null,
        }
        });
        client
            .initialize(Some("file:///home/u"), Duration::from_secs(5))
            .unwrap();
        assert!(client.is_initialized());
        assert_eq!(client.server_name.as_deref(), Some("fake-ls"));
        assert_eq!(
            client.capabilities().get("hoverProvider"),
            Some(&Json::Bool(true))
        );
        // The initialize params advertise only real capabilities.
        let init = seen.lock().unwrap()[0].clone();
        let caps = init.get("params").unwrap().get("capabilities").unwrap();
        assert_eq!(
            caps.get("textDocument")
                .unwrap()
                .get("completion")
                .unwrap()
                .get("completionItem")
                .unwrap()
                .get("snippetSupport"),
            Some(&Json::Bool(false))
        );

        let uri = "file:///home/u/main.rs";
        client
            .did_open(uri, Language::Rust, "fn main() {}")
            .unwrap();
        // Unchanged text sends nothing; changed text bumps version.
        assert!(!client.did_change(uri, "fn main() {}").unwrap());
        assert!(client.did_change(uri, "fn main() { }").unwrap());
        client.did_save(uri, Some("fn main() { }")).unwrap();
        client.did_close(uri).unwrap();
        assert!(!client.is_open(uri));
        std::thread::sleep(Duration::from_millis(30));
        let methods: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(|m| m.get("method").and_then(Json::as_str).map(str::to_string))
            .collect();
        assert_eq!(
            methods,
            vec![
                "initialize",
                "initialized",
                "textDocument/didOpen",
                "textDocument/didChange",
                "textDocument/didSave",
                "textDocument/didClose",
            ]
        );
        let change = seen
            .lock()
            .unwrap()
            .iter()
            .find(|m| m.get("method").and_then(Json::as_str) == Some("textDocument/didChange"))
            .unwrap()
            .clone();
        assert_eq!(
            change
                .get("params")
                .unwrap()
                .get("textDocument")
                .unwrap()
                .get("version"),
            Some(&Json::Num(2.0))
        );
    }

    #[test]
    fn diagnostics_and_server_requests() {
        let (mut client, written, tx) = test_client();
        let uri = "file:///home/u/main.rs";
        tx.send(Ok(Json::parse(&format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{{"uri":"{uri}","diagnostics":[{{"range":{{"start":{{"line":0,"character":3}},"end":{{"line":0,"character":7}}}},"severity":1,"code":"E0308","source":"rustc","message":"mismatched types"}},{{"range":{{"start":{{"line":1,"character":0}},"end":{{"line":1,"character":1}}}},"severity":2,"message":"unused"}}]}}}}"#
        ))
        .unwrap()))
        .unwrap();
        tx.send(Ok(Json::parse(
            r#"{"jsonrpc":"2.0","id":99,"method":"workspace/configuration","params":{"items":[{"section":"a"},{"section":"b"}]}}"#,
        )
        .unwrap()))
        .unwrap();
        tx.send(Ok(Json::parse(
            r#"{"jsonrpc":"2.0","id":100,"method":"workspace/applyEdit","params":{"edit":{}}}"#,
        )
        .unwrap()))
            .unwrap();
        tx.send(Ok(Json::parse(
            r#"{"jsonrpc":"2.0","id":101,"method":"workspace/symbol","params":{}}"#,
        )
        .unwrap()))
            .unwrap();
        let events = client.poll();
        assert_eq!(
            events,
            vec![LspEvent::Diagnostics {
                uri: uri.to_string()
            }]
        );
        let diags = client.diagnostics_for(uri);
        assert_eq!(diags.len(), 2);
        assert_eq!(diags[0].severity, Severity::Error);
        assert_eq!(diags[0].code.as_deref(), Some("E0308"));
        assert_eq!(client.diagnostic_counts(), (1, 1));
        let replies = written_messages(&written);
        assert_eq!(replies.len(), 3);
        assert_eq!(
            replies[0].get("result"),
            Some(&Json::Array(vec![Json::Null, Json::Null]))
        );
        assert_eq!(
            replies[1].get("result").unwrap().get("applied"),
            Some(&Json::Bool(false))
        );
        assert_eq!(
            replies[2].get("error").unwrap().get("code"),
            Some(&Json::Num(-32601.0))
        );
    }

    #[test]
    fn hover_completion_definition_requests_and_timeout() {
        let (mut client, written, tx) = test_client();
        let _seen = fake_server(written, tx, |method| {
            match method {
            "textDocument/hover" => {
                Json::parse(r#"{"contents":{"kind":"plaintext","value":"fn open()"}}"#).unwrap()
            }
            "textDocument/completion" => {
                Json::parse(r#"[{"label":"open","detail":"fn"}]"#).unwrap()
            }
            "textDocument/definition" => Json::parse(
                r#"{"uri":"file:///a.rs","range":{"start":{"line":4,"character":1},"end":{"line":4,"character":5}}}"#,
            )
            .unwrap(),
            _ => Json::Null,
        }
        });
        let pos = Position {
            line: 0,
            character: 3,
        };
        let hover = client
            .hover("file:///a.rs", pos, Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(hover.text, "fn open()");
        let (items, _) = client
            .completion("file:///a.rs", pos, Duration::from_secs(5))
            .unwrap();
        assert_eq!(items[0].label, "open");
        let defs = client
            .definition("file:///a.rs", pos, Duration::from_secs(5))
            .unwrap();
        assert_eq!(defs[0].range.start.line, 4);

        // A server that never answers times out and gets cancelled.
        let (mut silent, written, _tx) = test_client();
        let err = silent
            .hover("file:///a.rs", pos, Duration::from_millis(60))
            .unwrap_err();
        assert!(err.contains("did not answer"), "{err}");
        let sent = written_messages(&written);
        assert_eq!(
            sent.last().unwrap().get("method").and_then(Json::as_str),
            Some("$/cancelRequest")
        );
    }

    #[test]
    fn transport_death_is_reported_once() {
        let (mut client, _written, tx) = test_client();
        tx.send(Err("language server closed its output".into()))
            .unwrap();
        let events = client.poll();
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], LspEvent::Died { .. }));
        assert!(client.poll().is_empty());
        assert!(client
            .hover(
                "file:///a.rs",
                Position {
                    line: 0,
                    character: 0
                },
                Duration::from_millis(10)
            )
            .is_err());
    }
}
