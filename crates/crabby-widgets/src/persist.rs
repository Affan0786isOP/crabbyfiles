//! Board persistence as JSON, with a small hand-written
//! serializer and a strict recursive-descent parser (no serde:
//! zero new dependencies, per the suite dependency policy).
//!
//! Format (v1):
//! ```json
//! {
//!   "format": "crabby-widgets-board",
//!   "version": 1,
//!   "next_id": 9,
//!   "widgets": [
//!     {"id": 1, "kind": "clock", "size": "large",
//!      "config": {"title": "", "hour12": true,
//!                 "show_seconds": true, "location": "",
//!                 "units_celsius": true, "note": "",
//!                 "todos": [{"text": "Ship it", "done": false}]}}
//!   ]
//! }
//! ```
//! Unknown fields are ignored (forward compatibility), missing
//! config fields default, but structural problems — wrong
//! format tag, unknown kind/size, duplicate ids, trailing
//! garbage — are hard errors: a corrupt store must never
//! silently become a different board. Saves are atomic
//! (write temp, then rename), following the suite pattern.

use std::path::Path;

use crate::model::{Board, TodoItem, WidgetConfig, WidgetInstance, WidgetKind, WidgetSize};

pub const FORMAT_TAG: &str = "crabby-widgets-board";
pub const FORMAT_VERSION: u64 = 1;

// ---------- serializer ----------

fn escape_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn serialize_board(board: &Board) -> String {
    let mut out = String::new();
    out.push_str("{\n  \"format\": ");
    escape_json_string(FORMAT_TAG, &mut out);
    out.push_str(&format!(
        ",\n  \"version\": {FORMAT_VERSION},\n  \"next_id\": {},\n  \"widgets\": [",
        board.next_id
    ));
    for (i, w) in board.widgets.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!("\n    {{\"id\": {}, \"kind\": ", w.id));
        escape_json_string(w.kind.id(), &mut out);
        out.push_str(", \"size\": ");
        escape_json_string(w.size.id(), &mut out);
        out.push_str(", \"config\": {\"title\": ");
        escape_json_string(&w.config.title, &mut out);
        out.push_str(&format!(
            ", \"hour12\": {}, \"show_seconds\": {}, \"location\": ",
            w.config.hour12, w.config.show_seconds
        ));
        escape_json_string(&w.config.location, &mut out);
        out.push_str(&format!(
            ", \"units_celsius\": {}, \"note\": ",
            w.config.units_celsius
        ));
        escape_json_string(&w.config.note, &mut out);
        out.push_str(", \"todos\": [");
        for (j, t) in w.config.todos.iter().enumerate() {
            if j > 0 {
                out.push_str(", ");
            }
            out.push_str("{\"text\": ");
            escape_json_string(&t.text, &mut out);
            out.push_str(&format!(", \"done\": {}}}", t.done));
        }
        out.push_str("]}}");
    }
    if !board.widgets.is_empty() {
        out.push('\n');
    }
    out.push_str("  ]\n}\n");
    out
}

// ---------- parser ----------

#[derive(Clone, Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }
    fn as_u64(&self) -> Option<u64> {
        match self {
            Json::Num(n) if *n >= 0.0 && n.fract() == 0.0 && *n <= u64::MAX as f64 => {
                Some(*n as u64)
            }
            _ => None,
        }
    }
    fn as_arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

/// Nesting cap so a hostile/corrupt file cannot overflow the
/// stack through `[[[[...`.
const MAX_DEPTH: usize = 64;

impl<'a> Parser<'a> {
    fn error(&self, what: &str) -> String {
        format!("invalid JSON at byte {}: {what}", self.pos)
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\n' | b'\r')
        {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Result<u8, String> {
        self.skip_ws();
        self.bytes
            .get(self.pos)
            .copied()
            .ok_or_else(|| self.error("unexpected end of input"))
    }

    fn expect(&mut self, b: u8) -> Result<(), String> {
        if self.peek()? == b {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.error(&format!("expected {:?}", b as char)))
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Result<Json, String> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(value)
        } else {
            Err(self.error("bad literal"))
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            let b = *self
                .bytes
                .get(self.pos)
                .ok_or_else(|| self.error("unterminated string"))?;
            match b {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let esc = *self
                        .bytes
                        .get(self.pos)
                        .ok_or_else(|| self.error("unterminated escape"))?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            if (0xd800..0xdc00).contains(&hi) {
                                // High surrogate: a low one must follow.
                                if self.bytes[self.pos..].starts_with(b"\\u") {
                                    self.pos += 2;
                                    let lo = self.hex4()?;
                                    if (0xdc00..0xe000).contains(&lo) {
                                        let cp = 0x1_0000 + ((hi - 0xd800) << 10) + (lo - 0xdc00);
                                        out.push(
                                            char::from_u32(cp)
                                                .ok_or_else(|| self.error("bad surrogate pair"))?,
                                        );
                                    } else {
                                        return Err(self.error("bad low surrogate"));
                                    }
                                } else {
                                    return Err(self.error("lone high surrogate"));
                                }
                            } else if (0xdc00..0xe000).contains(&hi) {
                                return Err(self.error("lone low surrogate"));
                            } else {
                                out.push(
                                    char::from_u32(hi)
                                        .ok_or_else(|| self.error("bad unicode escape"))?,
                                );
                            }
                        }
                        _ => return Err(self.error("unknown escape")),
                    }
                }
                0x00..=0x1f => return Err(self.error("control character in string")),
                _ => {
                    // Copy one UTF-8 scalar. Input is &str, so
                    // sequences are valid; decode the lead byte
                    // to find its length.
                    let len = if b < 0x80 {
                        1
                    } else if b >= 0xf0 {
                        4
                    } else if b >= 0xe0 {
                        3
                    } else {
                        2
                    };
                    let end = (self.pos + len).min(self.bytes.len());
                    match std::str::from_utf8(&self.bytes[self.pos..end]) {
                        Ok(s) => {
                            out.push_str(s);
                            self.pos = end;
                        }
                        Err(_) => return Err(self.error("invalid UTF-8 in string")),
                    }
                }
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let slice = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| self.error("short unicode escape"))?;
        let text = std::str::from_utf8(slice).map_err(|_| self.error("bad unicode escape"))?;
        let value = u32::from_str_radix(text, 16).map_err(|_| self.error("bad unicode escape"))?;
        self.pos += 4;
        Ok(value)
    }

    fn number(&mut self) -> Result<Json, String> {
        self.skip_ws();
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        while self.pos < self.bytes.len()
            && matches!(
                self.bytes[self.pos],
                b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'
            )
        {
            self.pos += 1;
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| self.error("bad number"))?;
        text.parse::<f64>()
            .map(Json::Num)
            .map_err(|_| self.error("bad number"))
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > MAX_DEPTH {
            return Err(self.error("nesting too deep"));
        }
        match self.peek()? {
            b'{' => {
                self.pos += 1;
                let mut pairs = Vec::new();
                if self.peek()? == b'}' {
                    self.pos += 1;
                    return Ok(Json::Obj(pairs));
                }
                loop {
                    let key = self.string()?;
                    self.expect(b':')?;
                    let value = self.value(depth + 1)?;
                    pairs.push((key, value));
                    match self.peek()? {
                        b',' => self.pos += 1,
                        b'}' => {
                            self.pos += 1;
                            return Ok(Json::Obj(pairs));
                        }
                        _ => return Err(self.error("expected ',' or '}'")),
                    }
                }
            }
            b'[' => {
                self.pos += 1;
                let mut items = Vec::new();
                if self.peek()? == b']' {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    match self.peek()? {
                        b',' => self.pos += 1,
                        b']' => {
                            self.pos += 1;
                            return Ok(Json::Arr(items));
                        }
                        _ => return Err(self.error("expected ',' or ']'")),
                    }
                }
            }
            b'"' => Ok(Json::Str(self.string()?)),
            b't' => self.literal("true", Json::Bool(true)),
            b'f' => self.literal("false", Json::Bool(false)),
            b'n' => self.literal("null", Json::Null),
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err(self.error("unexpected character")),
        }
    }
}

fn parse_json(text: &str) -> Result<Json, String> {
    let mut parser = Parser {
        bytes: text.as_bytes(),
        pos: 0,
    };
    let value = parser.value(0)?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(parser.error("trailing data after JSON value"));
    }
    Ok(value)
}

// ---------- board mapping ----------

fn config_from_json(json: Option<&Json>, kind: WidgetKind) -> WidgetConfig {
    let mut cfg = WidgetConfig::for_kind(kind);
    let Some(json) = json else { return cfg };
    if let Some(v) = json.get("title").and_then(Json::as_str) {
        cfg.title = v.to_string();
    }
    if let Some(v) = json.get("hour12").and_then(Json::as_bool) {
        cfg.hour12 = v;
    }
    if let Some(v) = json.get("show_seconds").and_then(Json::as_bool) {
        cfg.show_seconds = v;
    }
    if let Some(v) = json.get("location").and_then(Json::as_str) {
        cfg.location = v.to_string();
    }
    if let Some(v) = json.get("units_celsius").and_then(Json::as_bool) {
        cfg.units_celsius = v;
    }
    if let Some(v) = json.get("note").and_then(Json::as_str) {
        cfg.note = v.to_string();
    }
    if let Some(todos) = json.get("todos").and_then(Json::as_arr) {
        cfg.todos = todos
            .iter()
            .filter_map(|t| {
                let text = t.get("text")?.as_str()?.to_string();
                let done = t.get("done").and_then(Json::as_bool).unwrap_or(false);
                Some(TodoItem { text, done })
            })
            .collect();
    }
    cfg.sanitised()
}

pub fn deserialize_board(text: &str) -> Result<Board, String> {
    let root = parse_json(text)?;
    match root.get("format").and_then(Json::as_str) {
        Some(tag) if tag == FORMAT_TAG => {}
        _ => return Err("not a crabby-widgets board file (bad format tag)".into()),
    }
    match root.get("version").and_then(Json::as_u64) {
        Some(v) if v == FORMAT_VERSION => {}
        Some(v) => return Err(format!("unsupported board format version {v}")),
        None => return Err("board file has no version".into()),
    }
    let widgets_json = root
        .get("widgets")
        .and_then(Json::as_arr)
        .ok_or("board file has no widgets array")?;
    if widgets_json.len() > crate::model::MAX_WIDGETS {
        return Err(format!(
            "board file has {} widgets, over the {} cap",
            widgets_json.len(),
            crate::model::MAX_WIDGETS
        ));
    }
    let mut widgets = Vec::with_capacity(widgets_json.len());
    let mut seen_ids = std::collections::HashSet::new();
    let mut max_id = 0u64;
    for (i, w) in widgets_json.iter().enumerate() {
        let id = w
            .get("id")
            .and_then(Json::as_u64)
            .filter(|id| *id > 0)
            .ok_or_else(|| format!("widget {i}: missing or invalid id"))?;
        if !seen_ids.insert(id) {
            return Err(format!("widget {i}: duplicate id {id}"));
        }
        max_id = max_id.max(id);
        let kind_id = w
            .get("kind")
            .and_then(Json::as_str)
            .ok_or_else(|| format!("widget {i}: missing kind"))?;
        let kind = WidgetKind::from_id(kind_id)
            .ok_or_else(|| format!("widget {i}: unknown kind {kind_id:?}"))?;
        let size = match w.get("size").and_then(Json::as_str) {
            Some(s) => {
                WidgetSize::from_id(s).ok_or_else(|| format!("widget {i}: unknown size {s:?}"))?
            }
            None => kind.default_size(),
        };
        widgets.push(WidgetInstance {
            id,
            kind,
            size,
            config: config_from_json(w.get("config"), kind),
        });
    }
    // next_id from the file, but never at or below an existing
    // id (a hand-edited file must not cause id reuse).
    let next_id = root
        .get("next_id")
        .and_then(Json::as_u64)
        .unwrap_or(max_id + 1)
        .max(max_id + 1);
    Ok(Board { widgets, next_id })
}

pub fn save_board(board: &Board, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serialize_board(board))
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot rename to {}: {e}", path.display()))
}

pub fn load_board(path: &Path) -> Result<Board, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    deserialize_board(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Board;

    #[test]
    fn roundtrip_starter_and_rich_config() {
        let board = Board::starter();
        let text = serialize_board(&board);
        assert_eq!(deserialize_board(&text).unwrap(), board);

        let mut board = Board::new();
        let notes = board.add(WidgetKind::Notes).unwrap();
        let weather = board.add(WidgetKind::Weather).unwrap();
        board
            .configure(
                notes,
                WidgetConfig {
                    title: "Quotes \"and\" \\ slashes".into(),
                    note: "Line one\nLine two\ttabbed — café — naïve".into(),
                    todos: vec![
                        TodoItem {
                            text: "Ship \"widgets\"".into(),
                            done: true,
                        },
                        TodoItem {
                            text: "Review".into(),
                            done: false,
                        },
                    ],
                    ..WidgetConfig::default()
                },
            )
            .unwrap();
        board
            .configure(
                weather,
                WidgetConfig {
                    location: "Bethlehem, PA".into(),
                    units_celsius: false,
                    ..WidgetConfig::default()
                },
            )
            .unwrap();
        board.resize(weather, WidgetSize::Wide).unwrap();
        let back = deserialize_board(&serialize_board(&board)).unwrap();
        assert_eq!(back, board);
    }

    #[test]
    fn rejects_corrupt_files() {
        assert!(deserialize_board("nope").is_err());
        assert!(deserialize_board("{}").is_err());
        assert!(
            deserialize_board(r#"{"format":"crabby-widgets-board","version":2,"widgets":[]}"#)
                .is_err()
        );
        assert!(deserialize_board(
            r#"{"format":"crabby-widgets-board","version":1,"widgets":[{"id":1,"kind":"nope"}]}"#
        )
        .is_err());
        assert!(deserialize_board(
            r#"{"format":"crabby-widgets-board","version":1,"widgets":[{"id":1,"kind":"clock","size":"huge"}]}"#
        )
        .is_err());
        // Duplicate ids.
        assert!(deserialize_board(
            r#"{"format":"crabby-widgets-board","version":1,"widgets":[{"id":1,"kind":"clock"},{"id":1,"kind":"notes"}]}"#
        )
        .is_err());
        // Trailing garbage and deep nesting.
        assert!(deserialize_board(
            r#"{"format":"crabby-widgets-board","version":1,"widgets":[]} extra"#
        )
        .is_err());
        let deep = "[".repeat(200);
        assert!(deserialize_board(&deep).is_err());
        // Bad escapes / surrogates.
        assert!(deserialize_board(r#"{"x":"\q"}"#).is_err());
        assert!(deserialize_board(r#"{"x":"\ud800"}"#).is_err());
    }

    #[test]
    fn tolerant_of_unknown_and_missing_fields() {
        let board = deserialize_board(
            r#"{"format":"crabby-widgets-board","version":1,"future":true,
                "widgets":[{"id":7,"kind":"clock","extra":[1,2]}]}"#,
        )
        .unwrap();
        assert_eq!(board.widgets.len(), 1);
        assert_eq!(board.widgets[0].size, WidgetSize::Large);
        assert!(board.widgets[0].config.show_seconds);
        // next_id repaired above the max existing id.
        assert_eq!(board.next_id, 8);
        // Unicode escapes including surrogate pairs.
        let board = deserialize_board(
            "{\"format\":\"crabby-widgets-board\",\"version\":1,\"widgets\":[{\"id\":1,\"kind\":\"notes\",\"config\":{\"note\":\"caf\\u00e9 \\ud834\\udd1e\"}}]}",
        )
        .unwrap();
        assert_eq!(board.widgets[0].config.note, "café 𝄞");
    }
}
