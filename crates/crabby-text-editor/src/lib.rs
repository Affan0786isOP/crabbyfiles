//! Crabby Text Editor core: documents, tabs, editing, syntax
//! highlighting and find/replace.
//!
//! This crate is the standalone Phase-3 suite editor. It runs on the
//! Crabby UI engine (own platform/render/text/theme crates, no
//! frameworks, no webview) and this library half is pure logic with
//! no GUI dependencies, so every editing behaviour is unit-tested
//! headlessly. The binary in `main.rs` is only presentation + input.
//!
//! Model notes:
//! - A document is one `String`; cursor/anchor are byte offsets that
//!   always sit on char boundaries. That is plenty for the file sizes
//!   a Notepad-class editor opens, and keeps undo snapshots trivial.
//! - Undo snapshots are `(text, cursor, anchor)` taken *before* a
//!   mutation, capped at 200. Consecutive typed characters coalesce
//!   into one undo step (a newline or a jump breaks the run).
//! - Highlighting is a small hand-written tokenizer per language
//!   family (keywords, strings, comments incl. multi-line block
//!   comments, numbers, types, call sites). It is deliberately not a
//!   parser: fast, predictable, and honest about being lexical.

pub mod agent;
pub mod encoding;
pub mod folding;
pub mod lsp;
pub mod multicursor;
pub mod outline;
pub mod save;
pub mod session;
pub mod snippet_regex;
pub mod snippets;

pub use agent::{
    ActionInfo as AgentActionInfo, AgentApi, AgentPermissions, AuditEntry as AgentAuditEntry,
    SearchMatch as AgentSearchMatch, TabSummary,
};
pub use encoding::{Decoded, Encoding, LineEnding};
pub use folding::{compute_folds, FoldKind, FoldRange, FoldState};
pub use lsp::{
    CompletionItem as LspCompletionItem, Diagnostic as LspDiagnostic,
    FormattingOptions as LspFormattingOptions, Hover as LspHover, Location as LspLocation,
    LspClient, LspEvent, Position as LspPosition, PrepareRename as LspPrepareRename,
    Range as LspRange, Severity as LspSeverity, TextEdit as LspTextEdit,
    WorkspaceEdit as LspWorkspaceEdit,
};
pub use multicursor::{MultiCursor, Selection};
pub use outline::{MinimapKind, MinimapRow, OutlineItem, SymbolKind};
pub use snippets::{Snippet, TabStop, TabStopSession};

use std::path::{Path, PathBuf};

// ------------------------------------------------------------------
// Language
// ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    Plain,
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Json,
    Toml,
    Markdown,
    Shell,
    C,
    Cpp,
    Go,
    Html,
    Css,
    Yaml,
}

impl Language {
    pub fn detect(path: Option<&Path>) -> Language {
        let Some(path) = path else {
            return Language::Plain;
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        match name.as_str() {
            "cargo.toml" | "cargo.lock" => return Language::Toml,
            "makefile" | "dockerfile" | ".bashrc" | ".zshrc" | ".profile" => {
                return Language::Shell
            }
            "readme" | "license" | "changelog" => return Language::Markdown,
            _ => {}
        }
        match path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .as_deref()
        {
            Some("rs") => Language::Rust,
            Some("py" | "pyw") => Language::Python,
            Some("js" | "mjs" | "cjs" | "jsx") => Language::JavaScript,
            Some("ts" | "tsx" | "mts") => Language::TypeScript,
            Some("json" | "jsonc") => Language::Json,
            Some("toml") => Language::Toml,
            Some("md" | "markdown") => Language::Markdown,
            Some("sh" | "bash" | "zsh" | "fish") => Language::Shell,
            Some("c" | "h") => Language::C,
            Some("cpp" | "cc" | "cxx" | "hpp" | "hh") => Language::Cpp,
            Some("go") => Language::Go,
            Some("html" | "htm" | "xml" | "svg") => Language::Html,
            Some("css" | "scss") => Language::Css,
            Some("yaml" | "yml") => Language::Yaml,
            Some("txt" | "text" | "log") => Language::Plain,
            _ => Language::Plain,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Language::Plain => "Plain Text",
            Language::Rust => "Rust",
            Language::Python => "Python",
            Language::JavaScript => "JavaScript",
            Language::TypeScript => "TypeScript",
            Language::Json => "JSON",
            Language::Toml => "TOML",
            Language::Markdown => "Markdown",
            Language::Shell => "Shell",
            Language::C => "C",
            Language::Cpp => "C++",
            Language::Go => "Go",
            Language::Html => "HTML",
            Language::Css => "CSS",
            Language::Yaml => "YAML",
        }
    }

    /// Line-comment prefix for toggle-comment, if the language has one.
    pub fn line_comment(self) -> Option<&'static str> {
        match self {
            Language::Rust
            | Language::JavaScript
            | Language::TypeScript
            | Language::C
            | Language::Cpp
            | Language::Go
            | Language::Css => Some("//"),
            Language::Python | Language::Shell | Language::Toml | Language::Yaml => Some("#"),
            _ => None,
        }
    }

    fn keywords(self) -> &'static [&'static str] {
        match self {
            Language::Rust => &[
                "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else",
                "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match",
                "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct",
                "super", "trait", "true", "type", "unsafe", "use", "where", "while",
            ],
            Language::Python => &[
                "and", "as", "assert", "async", "await", "break", "class", "continue", "def",
                "del", "elif", "else", "except", "False", "finally", "for", "from", "global", "if",
                "import", "in", "is", "lambda", "None", "nonlocal", "not", "or", "pass", "raise",
                "return", "True", "try", "while", "with", "yield",
            ],
            Language::JavaScript | Language::TypeScript => &[
                "async",
                "await",
                "break",
                "case",
                "catch",
                "class",
                "const",
                "continue",
                "default",
                "delete",
                "do",
                "else",
                "export",
                "extends",
                "false",
                "finally",
                "for",
                "from",
                "function",
                "if",
                "import",
                "in",
                "instanceof",
                "let",
                "new",
                "null",
                "of",
                "return",
                "static",
                "super",
                "switch",
                "this",
                "throw",
                "true",
                "try",
                "typeof",
                "undefined",
                "var",
                "void",
                "while",
                "yield",
                "interface",
                "type",
                "enum",
                "implements",
                "readonly",
                "private",
                "public",
            ],
            Language::C | Language::Cpp => &[
                "auto",
                "bool",
                "break",
                "case",
                "char",
                "class",
                "const",
                "constexpr",
                "continue",
                "default",
                "delete",
                "do",
                "double",
                "else",
                "enum",
                "explicit",
                "extern",
                "false",
                "float",
                "for",
                "friend",
                "goto",
                "if",
                "inline",
                "int",
                "long",
                "namespace",
                "new",
                "noexcept",
                "nullptr",
                "private",
                "protected",
                "public",
                "return",
                "short",
                "signed",
                "sizeof",
                "static",
                "struct",
                "switch",
                "template",
                "this",
                "throw",
                "true",
                "try",
                "typedef",
                "typename",
                "unsigned",
                "using",
                "virtual",
                "void",
                "volatile",
                "while",
            ],
            Language::Go => &[
                "break",
                "case",
                "chan",
                "const",
                "continue",
                "default",
                "defer",
                "else",
                "fallthrough",
                "for",
                "func",
                "go",
                "goto",
                "if",
                "import",
                "interface",
                "map",
                "package",
                "range",
                "return",
                "select",
                "struct",
                "switch",
                "type",
                "var",
                "true",
                "false",
                "nil",
            ],
            Language::Shell => &[
                "case", "do", "done", "echo", "elif", "else", "esac", "export", "fi", "for",
                "function", "if", "in", "local", "return", "set", "shift", "source", "then",
                "until", "while",
            ],
            Language::Toml | Language::Yaml => &["true", "false"],
            Language::Json => &["true", "false", "null"],
            Language::Css => &[
                "important",
                "media",
                "keyframes",
                "root",
                "hover",
                "focus",
                "active",
            ],
            _ => &[],
        }
    }

    fn hash_comments(self) -> bool {
        matches!(
            self,
            Language::Python | Language::Shell | Language::Toml | Language::Yaml
        )
    }

    fn slash_comments(self) -> bool {
        matches!(
            self,
            Language::Rust
                | Language::JavaScript
                | Language::TypeScript
                | Language::C
                | Language::Cpp
                | Language::Go
                | Language::Css
                | Language::Json
        )
    }
}

// ------------------------------------------------------------------
// Highlighting
// ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    String,
    Comment,
    Number,
    Type,
    Function,
    Property,
    Heading,
    Link,
    Punctuation,
}

/// One highlighted span inside a single line (byte offsets in the line).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub kind: TokenKind,
}

/// Highlight every line of `text`. Returns one span list per line
/// (same count as `text.split('\n')`), spans sorted, non-overlapping,
/// covering only non-plain runs. Block comments carry across lines.
pub fn highlight(text: &str, lang: Language) -> Vec<Vec<Span>> {
    let mut out = Vec::new();
    let mut in_block = false;
    for line in text.split('\n') {
        out.push(highlight_line(line, lang, &mut in_block));
    }
    out
}

fn highlight_line(line: &str, lang: Language, in_block: &mut bool) -> Vec<Span> {
    if lang == Language::Plain {
        return Vec::new();
    }
    if lang == Language::Markdown {
        return highlight_markdown(line);
    }
    let b = line.as_bytes();
    let mut spans: Vec<Span> = Vec::new();
    let mut i = 0usize;
    let push = |spans: &mut Vec<Span>, start: usize, end: usize, kind: TokenKind| {
        if end > start {
            spans.push(Span { start, end, kind });
        }
    };
    while i < b.len() {
        // Inside a /* ... */ block comment from a previous line.
        if *in_block {
            match find_sub(&b[i..], b"*/") {
                Some(off) => {
                    push(&mut spans, i, i + off + 2, TokenKind::Comment);
                    i += off + 2;
                    *in_block = false;
                }
                None => {
                    push(&mut spans, i, b.len(), TokenKind::Comment);
                    i = b.len();
                }
            }
            continue;
        }
        let c = b[i] as char;
        // Comments.
        if lang.slash_comments() && line[i..].starts_with("//") {
            push(&mut spans, i, b.len(), TokenKind::Comment);
            break;
        }
        if lang.slash_comments() && line[i..].starts_with("/*") {
            match find_sub(&b[i + 2..], b"*/") {
                Some(off) => {
                    push(&mut spans, i, i + 2 + off + 2, TokenKind::Comment);
                    i += 2 + off + 2;
                }
                None => {
                    push(&mut spans, i, b.len(), TokenKind::Comment);
                    *in_block = true;
                    break;
                }
            }
            continue;
        }
        if lang.hash_comments() && c == '#' {
            push(&mut spans, i, b.len(), TokenKind::Comment);
            break;
        }
        if lang == Language::Html && line[i..].starts_with("<!--") {
            let end = find_sub(&b[i + 4..], b"-->")
                .map(|o| i + 4 + o + 3)
                .unwrap_or(b.len());
            push(&mut spans, i, end, TokenKind::Comment);
            i = end;
            continue;
        }
        // Strings (single, double, backtick; Rust char literals are
        // single-quoted too and lex the same way for colouring).
        if c == '"' || c == '\'' || c == '`' {
            // A lone apostrophe in prose-ish code (don't) or a Rust
            // lifetime ('a) is not a string: only treat ' as a string
            // when a closing ' exists on this line with <= 4 chars
            // between (char literal) or the language is JS/Py/shell.
            let is_string = if c == '\'' && lang == Language::Rust {
                let rest = &line[i + 1..];
                match rest.find('\'') {
                    Some(close) => close <= 6 && !rest[..close].contains(char::is_whitespace),
                    None => false,
                }
            } else {
                true
            };
            if is_string {
                let mut j = i + 1;
                while j < b.len() {
                    if b[j] == b'\\' {
                        j += 2;
                        continue;
                    }
                    if b[j] == b[i] {
                        j += 1;
                        break;
                    }
                    j += 1;
                }
                let j = j.min(b.len());
                // JSON/TOML/YAML keys: a string followed by ':'/'='.
                let after = line[j..].trim_start();
                let kind = if matches!(lang, Language::Json | Language::Toml | Language::Yaml)
                    && (after.starts_with(':') || after.starts_with('='))
                {
                    TokenKind::Property
                } else {
                    TokenKind::String
                };
                push(&mut spans, i, j, kind);
                i = j;
                continue;
            }
        }
        // Numbers.
        if c.is_ascii_digit()
            && (i == 0 || !(b[i - 1] as char).is_alphanumeric() && b[i - 1] != b'_')
        {
            let mut j = i;
            while j < b.len() && ((b[j] as char).is_alphanumeric() || matches!(b[j], b'.' | b'_')) {
                j += 1;
            }
            push(&mut spans, i, j, TokenKind::Number);
            i = j;
            continue;
        }
        // Identifiers / keywords / types / calls.
        if c.is_alphabetic() || c == '_' || c == '$' || c == '@' {
            let start = i;
            while i < b.len() {
                let ch = line[i..].chars().next().unwrap();
                if ch.is_alphanumeric()
                    || ch == '_'
                    || ch == '$'
                    || ch == '-' && lang == Language::Css
                {
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[start..i];
            let after = line[i..].trim_start();
            let kind = if lang.keywords().contains(&word) {
                TokenKind::Keyword
            } else if matches!(lang, Language::Toml | Language::Yaml | Language::Css)
                && (after.starts_with('=') || after.starts_with(':'))
            {
                TokenKind::Property
            } else if after.starts_with('(') || after.starts_with('!') {
                TokenKind::Function
            } else if matches!(
                word,
                "usize"
                    | "isize"
                    | "u8"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "u128"
                    | "i8"
                    | "i16"
                    | "i32"
                    | "i64"
                    | "i128"
                    | "f32"
                    | "f64"
                    | "bool"
                    | "char"
                    | "str"
                    | "int"
                    | "float"
                    | "double"
                    | "void"
                    | "string"
                    | "number"
                    | "boolean"
            ) && lang != Language::Plain
            {
                TokenKind::Type
            } else if word.chars().next().is_some_and(|f| f.is_uppercase())
                && matches!(
                    lang,
                    Language::Rust
                        | Language::TypeScript
                        | Language::JavaScript
                        | Language::C
                        | Language::Cpp
                        | Language::Go
                        | Language::Python
                )
            {
                TokenKind::Type
            } else {
                TokenKind::Plain
            };
            if kind != TokenKind::Plain {
                push(&mut spans, start, i, kind);
            }
            continue;
        }
        // HTML tags.
        if lang == Language::Html && c == '<' {
            let end = line[i..].find('>').map(|o| i + o + 1).unwrap_or(b.len());
            push(&mut spans, i, end, TokenKind::Keyword);
            i = end;
            continue;
        }
        i += line[i..]
            .chars()
            .next()
            .map(|ch| ch.len_utf8())
            .unwrap_or(1);
    }
    spans
}

fn highlight_markdown(line: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        spans.push(Span {
            start: 0,
            end: line.len(),
            kind: TokenKind::Heading,
        });
        return spans;
    }
    if trimmed.starts_with("> ") || trimmed == ">" {
        spans.push(Span {
            start: 0,
            end: line.len(),
            kind: TokenKind::Comment,
        });
        return spans;
    }
    // Inline `code`, **bold** (shown as keyword), [text](url).
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'`' {
            if let Some(off) = find_sub(&b[i + 1..], b"`") {
                spans.push(Span {
                    start: i,
                    end: i + 1 + off + 1,
                    kind: TokenKind::String,
                });
                i += off + 2;
                continue;
            }
        }
        if line[i..].starts_with("**") {
            if let Some(off) = find_sub(&b[i + 2..], b"**") {
                spans.push(Span {
                    start: i,
                    end: i + 2 + off + 2,
                    kind: TokenKind::Keyword,
                });
                i += off + 4;
                continue;
            }
        }
        if b[i] == b'[' {
            if let Some(close) = line[i..].find("](") {
                if let Some(paren) = line[i + close..].find(')') {
                    spans.push(Span {
                        start: i,
                        end: i + close + paren + 1,
                        kind: TokenKind::Link,
                    });
                    i += close + paren + 1;
                    continue;
                }
            }
        }
        i += line[i..]
            .chars()
            .next()
            .map(|ch| ch.len_utf8())
            .unwrap_or(1);
    }
    spans
}

fn find_sub(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

// ------------------------------------------------------------------
// Document
// ------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Typing,
    Other,
}

#[derive(Clone)]
struct Snapshot {
    text: String,
    cursor: usize,
    anchor: usize,
}

pub struct Document {
    pub path: Option<PathBuf>,
    pub untitled: String,
    pub text: String,
    /// Byte offset of the caret (char boundary).
    pub cursor: usize,
    /// Byte offset of the selection anchor (== cursor: no selection).
    pub anchor: usize,
    pub dirty: bool,
    /// Encoding detected on open; preserved on save (see
    /// `encoding.rs`). Untitled documents are UTF-8.
    pub encoding: Encoding,
    /// Dominant line ending detected on open; `text` is always
    /// LF-normalised in memory and this is written back on save.
    pub line_ending: LineEnding,
    /// True when decoding had to repair invalid bytes on open.
    pub decode_had_errors: bool,
    /// Concrete ending written on save (majority kind when the
    /// file was `Mixed`, whose label is kept for the status bar).
    save_line_ending: LineEnding,
    /// First visible line (scroll), owned by the view but kept per tab.
    /// Multi-cursor selection set (primary mirrors cursor/anchor).
    pub multi: MultiCursor,
    /// Collapsed code folds for this tab/file (per-file state;
    /// persisted in the session, see `folding.rs`/`session.rs`).
    pub folds: FoldState,
    pub scroll_line: usize,
    pub scroll_col: usize,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_edit: EditKind,
    /// Preferred column (chars) for vertical movement.
    goal_col: Option<usize>,
}

impl Document {
    pub fn untitled(n: usize) -> Document {
        Document {
            path: None,
            untitled: format!("Untitled-{n}"),
            text: String::new(),
            cursor: 0,
            anchor: 0,
            dirty: false,
            encoding: Encoding::Utf8,
            line_ending: LineEnding::Lf,
            decode_had_errors: false,
            save_line_ending: LineEnding::Lf,
            multi: MultiCursor::single(0, 0),
            folds: FoldState::new(),
            scroll_line: 0,
            scroll_col: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: EditKind::Other,
            goal_col: None,
        }
    }

    pub fn from_path(path: PathBuf, text: String) -> Document {
        // Normalise CRLF/CR to LF in memory (offsets stay sane);
        // the detected ending is written back on save.
        let line_ending = encoding::detect_line_ending(&text);
        let save_line_ending = encoding::majority_line_ending(&text);
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        Document {
            path: Some(path),
            untitled: String::new(),
            text,
            cursor: 0,
            anchor: 0,
            dirty: false,
            encoding: Encoding::Utf8,
            line_ending,
            decode_had_errors: false,
            save_line_ending,
            multi: MultiCursor::single(0, 0),
            folds: FoldState::new(),
            scroll_line: 0,
            scroll_col: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: EditKind::Other,
            goal_col: None,
        }
    }

    /// Document from raw file bytes: encoding + line-ending
    /// detection (UTF-16 PowerShell files, legacy Windows-1252,
    /// BOMs). Returns Err for content that decodes to binary.
    pub fn from_bytes(path: PathBuf, bytes: &[u8]) -> Result<Document, String> {
        let decoded = encoding::decode(bytes);
        if encoding::looks_binary(&decoded.text) {
            return Err(format!("{} looks like a binary file", path.display()));
        }
        let mut doc = Document::from_path(path, decoded.text);
        doc.encoding = decoded.encoding;
        doc.line_ending = decoded.line_ending;
        doc.decode_had_errors = decoded.had_errors;
        Ok(doc)
    }

    /// Bytes to write on save: the detected encoding (BOM kept)
    /// and line ending are preserved. Second value counts
    /// characters unrepresentable in the encoding (replaced by
    /// `?`; only possible for Windows-1252) so the UI can warn.
    pub fn to_bytes(&self) -> (Vec<u8>, usize) {
        encoding::encode(&self.text, self.encoding, self.save_line_ending)
    }

    pub fn title(&self) -> String {
        match &self.path {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.to_string_lossy().into_owned()),
            None => self.untitled.clone(),
        }
    }

    pub fn language(&self) -> Language {
        Language::detect(self.path.as_deref())
    }

    pub fn line_count(&self) -> usize {
        self.text.bytes().filter(|&b| b == b'\n').count() + 1
    }

    /// (start, end) byte range of line `idx`, excluding the newline.
    pub fn line_range(&self, idx: usize) -> (usize, usize) {
        let mut start = 0usize;
        for _ in 0..idx {
            match self.text[start..].find('\n') {
                Some(off) => start += off + 1,
                None => return (self.text.len(), self.text.len()),
            }
        }
        let end = self.text[start..]
            .find('\n')
            .map(|off| start + off)
            .unwrap_or(self.text.len());
        (start, end)
    }

    pub fn line_text(&self, idx: usize) -> &str {
        let (s, e) = self.line_range(idx);
        &self.text[s..e]
    }

    /// 0-based (line, column-in-chars) for a byte offset.
    pub fn line_col(&self, offset: usize) -> (usize, usize) {
        let offset = offset.min(self.text.len());
        let before = &self.text[..offset];
        let line = before.bytes().filter(|&b| b == b'\n').count();
        let col = before.rsplit('\n').next().unwrap_or("").chars().count();
        (line, col)
    }

    pub fn offset_of(&self, line: usize, col_chars: usize) -> usize {
        let (s, e) = self.line_range(line);
        let mut off = s;
        for ch in self.text[s..e].chars().take(col_chars) {
            off += ch.len_utf8();
        }
        off
    }

    pub fn selection(&self) -> (usize, usize) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }

    pub fn has_selection(&self) -> bool {
        self.cursor != self.anchor
    }

    pub fn selected_text(&self) -> &str {
        let (s, e) = self.selection();
        &self.text[s..e]
    }

    fn snapshot(&mut self, kind: EditKind) {
        if !(kind == EditKind::Typing && self.last_edit == EditKind::Typing) {
            self.undo.push(Snapshot {
                text: self.text.clone(),
                cursor: self.cursor,
                anchor: self.anchor,
            });
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last_edit = kind;
    }

    fn break_coalesce(&mut self) {
        self.last_edit = EditKind::Other;
    }

    pub fn undo(&mut self) -> bool {
        let Some(snap) = self.undo.pop() else {
            return false;
        };
        self.redo.push(Snapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        self.text = snap.text;
        self.cursor = snap.cursor.min(self.text.len());
        self.anchor = snap.anchor.min(self.text.len());
        self.dirty = true;
        self.break_coalesce();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snap) = self.redo.pop() else {
            return false;
        };
        self.undo.push(Snapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        self.text = snap.text;
        self.cursor = snap.cursor.min(self.text.len());
        self.anchor = snap.anchor.min(self.text.len());
        self.dirty = true;
        self.break_coalesce();
        true
    }

    /// Insert text replacing any selection. Single typed characters
    /// (no newline) coalesce for undo.
    pub fn insert(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let typing = !s.contains('\n') && s.chars().count() == 1;
        self.snapshot(if typing {
            EditKind::Typing
        } else {
            EditKind::Other
        });
        let (a, b) = self.selection();
        self.text.replace_range(a..b, s);
        self.cursor = a + s.len();
        self.anchor = self.cursor;
        self.dirty = true;
        self.goal_col = None;
    }

    /// Enter key: newline + copy of the current line's indent, plus
    /// one level after `{`, `[`, `(` or a trailing `:` (Python).
    pub fn insert_newline(&mut self) {
        let (line, _) = self.line_col(self.selection().0);
        let line_text = self.line_text(line).to_string();
        let indent: String = line_text
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let before_cursor = &line_text[..self.selection().0 - self.line_range(line).0];
        let extra = if before_cursor.trim_end().ends_with(['{', '[', '(', ':']) {
            "    "
        } else {
            ""
        };
        self.insert(&format!("\n{indent}{extra}"));
    }

    pub fn backspace(&mut self) {
        if self.has_selection() {
            self.snapshot(EditKind::Other);
            let (a, b) = self.selection();
            self.text.replace_range(a..b, "");
            self.cursor = a;
            self.anchor = a;
            self.dirty = true;
            return;
        }
        if self.cursor == 0 {
            return;
        }
        self.snapshot(EditKind::Other);
        let prev = prev_boundary(&self.text, self.cursor);
        self.text.replace_range(prev..self.cursor, "");
        self.cursor = prev;
        self.anchor = prev;
        self.dirty = true;
        self.goal_col = None;
    }

    pub fn delete_forward(&mut self) {
        if self.has_selection() {
            self.backspace();
            return;
        }
        if self.cursor >= self.text.len() {
            return;
        }
        self.snapshot(EditKind::Other);
        let next = next_boundary(&self.text, self.cursor);
        self.text.replace_range(self.cursor..next, "");
        self.dirty = true;
        self.goal_col = None;
    }

    /// Ctrl+Backspace: delete the word before the caret.
    pub fn delete_word_back(&mut self) {
        if self.has_selection() {
            self.backspace();
            return;
        }
        let target = word_left(&self.text, self.cursor);
        if target == self.cursor {
            return;
        }
        self.snapshot(EditKind::Other);
        self.text.replace_range(target..self.cursor, "");
        self.cursor = target;
        self.anchor = target;
        self.dirty = true;
    }

    pub fn move_to(&mut self, offset: usize, extend: bool) {
        self.cursor = clamp_boundary(&self.text, offset);
        if !extend {
            self.anchor = self.cursor;
        }
        self.break_coalesce();
        self.goal_col = None;
    }

    pub fn move_left(&mut self, extend: bool) {
        if !extend && self.has_selection() {
            let (a, _) = self.selection();
            self.move_to(a, false);
            return;
        }
        self.move_to(prev_boundary(&self.text, self.cursor), extend);
    }

    pub fn move_right(&mut self, extend: bool) {
        if !extend && self.has_selection() {
            let (_, b) = self.selection();
            self.move_to(b, false);
            return;
        }
        self.move_to(next_boundary(&self.text, self.cursor), extend);
    }

    pub fn move_word_left(&mut self, extend: bool) {
        let t = word_left(&self.text, self.cursor);
        self.move_to(t, extend);
    }

    pub fn move_word_right(&mut self, extend: bool) {
        let t = word_right(&self.text, self.cursor);
        self.move_to(t, extend);
    }

    pub fn move_vertical(&mut self, delta_lines: isize, extend: bool) {
        let (line, col) = self.line_col(self.cursor);
        let goal = self.goal_col.unwrap_or(col);
        // Step over folded (hidden) lines so the caret never lands
        // inside a collapsed block; extending a selection this way
        // still spans the hidden text between anchor and caret.
        let target = if self.folds.collapsed_count() > 0 {
            let folds = compute_folds(self);
            self.folds
                .visible_step(&folds, self.line_count(), line, delta_lines)
        } else {
            (line as isize + delta_lines).clamp(0, self.line_count() as isize - 1) as usize
        };
        let offset = self.offset_of(target, goal);
        self.cursor = offset;
        if !extend {
            self.anchor = offset;
        }
        self.goal_col = Some(goal);
        self.break_coalesce();
    }

    pub fn move_home(&mut self, extend: bool) {
        // Smart home: first non-whitespace, then column 0.
        let (line, col) = self.line_col(self.cursor);
        let text = self.line_text(line);
        let first_non_ws = text.chars().take_while(|c| *c == ' ' || *c == '\t').count();
        let target_col = if col == first_non_ws { 0 } else { first_non_ws };
        let offset = self.offset_of(line, target_col);
        self.cursor = offset;
        if !extend {
            self.anchor = offset;
        }
        self.goal_col = None;
        self.break_coalesce();
    }

    pub fn move_end(&mut self, extend: bool) {
        let (line, _) = self.line_col(self.cursor);
        let (_, e) = self.line_range(line);
        self.cursor = e;
        if !extend {
            self.anchor = e;
        }
        self.goal_col = None;
        self.break_coalesce();
    }

    /// Go to a 1-based `line` (and optional 1-based column in
    /// chars), clamped to the document. Returns the (line, col)
    /// actually landed on, 0-based. Clears the selection and
    /// breaks undo coalescing, like any other jump.
    pub fn goto_line_col(&mut self, line: usize, col: Option<usize>) -> (usize, usize) {
        let line = line.saturating_sub(1).min(self.line_count() - 1);
        let col = col.unwrap_or(1).saturating_sub(1);
        let off = self.offset_of(line, col);
        self.cursor = off;
        self.anchor = off;
        self.goal_col = None;
        self.break_coalesce();
        self.line_col(off)
    }

    /// Parse a Go-to-Line entry: `42`, `42:7`, `42,7` or `42 7`
    /// (1-based line, optional column). `None` for anything else,
    /// including 0 and overflowing numbers.
    pub fn parse_goto(text: &str) -> Option<(usize, Option<usize>)> {
        let text = text.trim();
        let (line, col) = match text.split_once([':', ',', ' ']) {
            Some((l, c)) => (l.trim(), Some(c.trim())),
            None => (text, None),
        };
        let line: usize = line.parse().ok().filter(|n| *n >= 1)?;
        let col = match col {
            Some(c) if !c.is_empty() => Some(c.parse().ok().filter(|n| *n >= 1)?),
            _ => None,
        };
        Some((line, col))
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.text.len();
        self.break_coalesce();
    }

    /// Select the word at `offset` (double-click).
    pub fn select_word_at(&mut self, offset: usize) {
        let offset = clamp_boundary(&self.text, offset);
        let (a, b) = word_bounds(&self.text, offset);
        self.anchor = a;
        self.cursor = b;
        self.break_coalesce();
    }

    pub fn duplicate_line(&mut self) {
        let (line, col) = self.line_col(self.cursor);
        let (s, e) = self.line_range(line);
        let content = self.text[s..e].to_string();
        self.snapshot(EditKind::Other);
        let insert_at = if e < self.text.len() { e + 1 } else { e };
        let payload = if e < self.text.len() {
            format!("{content}\n")
        } else {
            format!("\n{content}")
        };
        self.text.insert_str(insert_at, &payload);
        self.cursor = self.offset_of(line + 1, col);
        self.anchor = self.cursor;
        self.dirty = true;
    }

    pub fn delete_line(&mut self) {
        let (line, col) = self.line_col(self.cursor);
        let (s, e) = self.line_range(line);
        self.snapshot(EditKind::Other);
        if e < self.text.len() {
            self.text.replace_range(s..e + 1, "");
        } else if s > 0 {
            self.text.replace_range(s - 1..e, "");
        } else {
            self.text.replace_range(s..e, "");
        }
        let new_line = line.min(self.line_count() - 1);
        self.cursor = self.offset_of(new_line, col);
        self.anchor = self.cursor;
        self.dirty = true;
    }

    /// Tab / Shift+Tab over the selected lines (or insert spaces at
    /// a bare caret when `outdent` is false and nothing selected).
    pub fn indent(&mut self, outdent: bool) {
        if !self.has_selection() && !outdent {
            self.insert("    ");
            return;
        }
        let (a, b) = self.selection();
        let (first, _) = self.line_col(a);
        let (last, last_col) = self.line_col(b);
        let last = if last_col == 0 && last > first {
            last - 1
        } else {
            last
        };
        self.snapshot(EditKind::Other);
        // Work bottom-up so offsets above stay valid.
        for line in (first..=last).rev() {
            let (s, _) = self.line_range(line);
            if outdent {
                let text = self.line_text(line).to_string();
                let strip = if text.starts_with('\t') {
                    1
                } else {
                    text.chars().take(4).take_while(|c| *c == ' ').count()
                };
                if strip > 0 {
                    self.text.replace_range(s..s + strip, "");
                }
            } else if !self.line_text(line).is_empty() {
                self.text.insert_str(s, "    ");
            }
        }
        let (s, _) = self.line_range(first);
        let (_, e) = self.line_range(last);
        self.anchor = s;
        self.cursor = e;
        self.dirty = true;
    }

    /// Ctrl+/ line-comment toggle over the selected lines.
    pub fn toggle_comment(&mut self) -> bool {
        let Some(prefix) = self.language().line_comment() else {
            return false;
        };
        let (a, b) = self.selection();
        let (first, _) = self.line_col(a);
        let (last, last_col) = self.line_col(b);
        let last = if last_col == 0 && last > first {
            last - 1
        } else {
            last
        };
        let all_commented = (first..=last).all(|l| {
            let t = self.line_text(l).trim_start();
            t.is_empty() || t.starts_with(prefix)
        });
        self.snapshot(EditKind::Other);
        for line in (first..=last).rev() {
            let (s, _) = self.line_range(line);
            let text = self.line_text(line).to_string();
            if text.trim().is_empty() {
                continue;
            }
            let indent_len = text.len() - text.trim_start().len();
            if all_commented {
                let rest = &text[indent_len + prefix.len()..];
                let strip = prefix.len() + usize::from(rest.starts_with(' '));
                self.text
                    .replace_range(s + indent_len..s + indent_len + strip, "");
            } else {
                self.text.insert_str(s + indent_len, &format!("{prefix} "));
            }
        }
        let (s, _) = self.line_range(first);
        let (_, e) = self.line_range(last);
        self.anchor = s;
        self.cursor = e;
        self.dirty = true;
        true
    }

    // ---- find / replace ----

    pub fn find_all(
        &self,
        query: &str,
        case_sensitive: bool,
        whole_word: bool,
    ) -> Vec<(usize, usize)> {
        if query.is_empty() {
            return Vec::new();
        }
        let hay: Vec<char> = self.text.chars().collect();
        let needle: Vec<char> = query.chars().collect();
        // Byte offset of each char index, plus a sentinel.
        let mut offsets: Vec<usize> = self.text.char_indices().map(|(i, _)| i).collect();
        offsets.push(self.text.len());
        let eq = |a: char, b: char| {
            if case_sensitive {
                a == b
            } else {
                a.to_lowercase().eq(b.to_lowercase())
            }
        };
        let mut out = Vec::new();
        if needle.len() > hay.len() {
            return out;
        }
        let mut i = 0;
        while i + needle.len() <= hay.len() {
            if (0..needle.len()).all(|k| eq(hay[i + k], needle[k])) {
                let word_ok = !whole_word
                    || ((i == 0 || !is_word_char(hay[i - 1]))
                        && (i + needle.len() >= hay.len() || !is_word_char(hay[i + needle.len()])));
                if word_ok {
                    out.push((offsets[i], offsets[i + needle.len()]));
                    i += needle.len().max(1);
                    continue;
                }
            }
            i += 1;
        }
        out
    }

    /// Select the next match at/after `from` (wrapping). Returns the
    /// 0-based match index and total, for "3 of 12" UI.
    pub fn find_next(
        &mut self,
        query: &str,
        case_sensitive: bool,
        whole_word: bool,
        forward: bool,
    ) -> Option<(usize, usize)> {
        let matches = self.find_all(query, case_sensitive, whole_word);
        if matches.is_empty() {
            return None;
        }
        let (sel_a, sel_b) = self.selection();
        let idx = if forward {
            matches
                .iter()
                .position(|&(s, _)| s >= sel_b || (s == sel_a && sel_a == sel_b))
                .unwrap_or(0)
        } else {
            matches
                .iter()
                .rposition(|&(_, e)| e <= sel_a)
                .unwrap_or(matches.len() - 1)
        };
        let (s, e) = matches[idx];
        self.anchor = s;
        self.cursor = e;
        self.break_coalesce();
        Some((idx, matches.len()))
    }

    /// Replace the current selection if it matches the query, then
    /// advance to the next match. Returns false when nothing matched.
    pub fn replace_current(
        &mut self,
        query: &str,
        replacement: &str,
        case_sensitive: bool,
        whole_word: bool,
    ) -> bool {
        let (a, b) = self.selection();
        let matches = self.find_all(query, case_sensitive, whole_word);
        if !matches.contains(&(a, b)) {
            // Not sitting on a match: just jump to the next one.
            return self
                .find_next(query, case_sensitive, whole_word, true)
                .is_some();
        }
        self.snapshot(EditKind::Other);
        self.text.replace_range(a..b, replacement);
        self.cursor = a + replacement.len();
        self.anchor = self.cursor;
        self.dirty = true;
        self.find_next(query, case_sensitive, whole_word, true);
        true
    }

    /// Replace every match as one undo step. Returns the count.
    pub fn replace_all(
        &mut self,
        query: &str,
        replacement: &str,
        case_sensitive: bool,
        whole_word: bool,
    ) -> usize {
        let matches = self.find_all(query, case_sensitive, whole_word);
        if matches.is_empty() {
            return 0;
        }
        self.snapshot(EditKind::Other);
        for &(s, e) in matches.iter().rev() {
            self.text.replace_range(s..e, replacement);
        }
        self.cursor = clamp_boundary(&self.text, self.cursor);
        self.anchor = self.cursor;
        self.dirty = true;
        matches.len()
    }

    /// Replace the whole text with an externally computed version
    /// (LSP formatting) as ONE undo step, landing the caret and
    /// anchor at the caller-mapped offsets in the new text (see
    /// `lsp::map_offset_through_edits`). Returns false and
    /// changes nothing when the text is already identical (no
    /// undo step, no dirty flag).
    pub fn apply_formatted_text(&mut self, new_text: String, cursor: usize, anchor: usize) -> bool {
        if new_text == self.text {
            return false;
        }
        let old = std::mem::replace(&mut self.text, new_text);
        // Snapshot the pre-format state manually: snapshot()
        // records self.text, which is already the new text here.
        self.undo.push(Snapshot {
            text: old,
            cursor: self.cursor,
            anchor: self.anchor,
        });
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.break_coalesce();
        self.cursor = clamp_boundary(&self.text, cursor);
        self.anchor = clamp_boundary(&self.text, anchor);
        self.dirty = true;
        self.goal_col = None;
        true
    }

    pub fn mark_saved(&mut self, path: PathBuf) {
        self.path = Some(path);
        self.dirty = false;
    }

    pub fn word_count(&self) -> usize {
        self.text.split_whitespace().count()
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn clamp_boundary(text: &str, offset: usize) -> usize {
    let mut o = offset.min(text.len());
    while o > 0 && !text.is_char_boundary(o) {
        o -= 1;
    }
    o
}

fn prev_boundary(text: &str, offset: usize) -> usize {
    if offset == 0 {
        return 0;
    }
    text[..offset]
        .char_indices()
        .last()
        .map(|(i, _)| i)
        .unwrap_or(0)
}

fn next_boundary(text: &str, offset: usize) -> usize {
    if offset >= text.len() {
        return text.len();
    }
    offset
        + text[offset..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(0)
}

fn word_left(text: &str, offset: usize) -> usize {
    let mut i = clamp_boundary(text, offset);
    // Skip whitespace/newlines, then the word/punct run.
    while i > 0 {
        let p = prev_boundary(text, i);
        if text[p..i].chars().next().is_some_and(|c| c.is_whitespace()) {
            i = p;
        } else {
            break;
        }
    }
    if i == 0 {
        return 0;
    }
    let first = text[prev_boundary(text, i)..i].chars().next().unwrap();
    let wordy = is_word_char(first);
    while i > 0 {
        let p = prev_boundary(text, i);
        let c = text[p..i].chars().next().unwrap();
        if c.is_whitespace() || is_word_char(c) != wordy {
            break;
        }
        i = p;
    }
    i
}

fn word_right(text: &str, offset: usize) -> usize {
    let mut i = clamp_boundary(text, offset);
    while i < text.len() {
        let c = text[i..].chars().next().unwrap();
        if c.is_whitespace() {
            i += c.len_utf8();
        } else {
            break;
        }
    }
    if i >= text.len() {
        return text.len();
    }
    let wordy = is_word_char(text[i..].chars().next().unwrap());
    while i < text.len() {
        let c = text[i..].chars().next().unwrap();
        if c.is_whitespace() || is_word_char(c) != wordy {
            break;
        }
        i += c.len_utf8();
    }
    i
}

fn word_bounds(text: &str, offset: usize) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }
    // Probe the char at the offset, or just before it at line end.
    let probe = if offset < text.len() && !text[offset..].starts_with('\n') {
        offset
    } else if offset > 0 {
        prev_boundary(text, offset)
    } else {
        offset
    };
    let Some(c) = text[probe..].chars().next() else {
        return (offset, offset);
    };
    if c.is_whitespace() {
        return (probe, probe + c.len_utf8());
    }
    let wordy = is_word_char(c);
    let mut a = probe;
    while a > 0 {
        let p = prev_boundary(text, a);
        let pc = text[p..a].chars().next().unwrap();
        if pc.is_whitespace() || is_word_char(pc) != wordy {
            break;
        }
        a = p;
    }
    let mut b = probe + c.len_utf8();
    while b < text.len() {
        let nc = text[b..].chars().next().unwrap();
        if nc.is_whitespace() || is_word_char(nc) != wordy {
            break;
        }
        b += nc.len_utf8();
    }
    (a, b)
}

// ------------------------------------------------------------------
// Editor (tabs)
// ------------------------------------------------------------------

pub struct Editor {
    pub tabs: Vec<Document>,
    pub active: usize,
    untitled_seq: usize,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    pub fn new() -> Editor {
        let mut e = Editor {
            tabs: Vec::new(),
            active: 0,
            untitled_seq: 0,
        };
        e.new_tab();
        e
    }

    pub fn new_tab(&mut self) -> usize {
        self.untitled_seq += 1;
        self.tabs.push(Document::untitled(self.untitled_seq));
        self.active = self.tabs.len() - 1;
        self.active
    }

    /// Open a file, or focus its tab if already open. Returns the
    /// tab index, or an error string for the status bar.
    pub fn open_path(&mut self, path: PathBuf) -> Result<usize, String> {
        let canon = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        for (i, doc) in self.tabs.iter().enumerate() {
            if let Some(p) = &doc.path {
                let existing = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
                if existing == canon {
                    self.active = i;
                    return Ok(i);
                }
            }
        }
        let bytes =
            std::fs::read(&path).map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
        // Encoding-aware decode: UTF-16 files contain NUL bytes
        // legitimately, so the binary check runs on decoded text.
        let doc = Document::from_bytes(path.clone(), &bytes)?;
        // Reuse a pristine untitled tab instead of piling up empties.
        if self.tabs.len() == 1
            && self.tabs[0].path.is_none()
            && self.tabs[0].text.is_empty()
            && !self.tabs[0].dirty
        {
            self.tabs[0] = doc;
            self.active = 0;
            return Ok(0);
        }
        self.tabs.push(doc);
        self.active = self.tabs.len() - 1;
        Ok(self.active)
    }

    /// Close a tab. The editor always keeps at least one tab open.
    pub fn close_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.new_tab();
            return;
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        } else if idx < self.active {
            self.active -= 1;
        }
    }

    pub fn cycle(&mut self, forward: bool) {
        if self.tabs.len() < 2 {
            return;
        }
        self.active = if forward {
            (self.active + 1) % self.tabs.len()
        } else {
            (self.active + self.tabs.len() - 1) % self.tabs.len()
        };
    }

    pub fn doc(&self) -> &Document {
        &self.tabs[self.active]
    }

    pub fn doc_mut(&mut self) -> &mut Document {
        &mut self.tabs[self.active]
    }

    pub fn any_dirty(&self) -> bool {
        self.tabs.iter().any(|d| d.dirty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Document {
        let mut d = Document::untitled(1);
        d.text = text.to_string();
        d
    }

    #[test]
    fn typing_coalesces_undo() {
        let mut d = doc("");
        for c in "hello".chars() {
            d.insert(&c.to_string());
        }
        assert_eq!(d.text, "hello");
        assert!(d.undo());
        assert_eq!(d.text, "");
        assert!(d.redo());
        assert_eq!(d.text, "hello");
    }

    #[test]
    fn selection_replace_and_backspace() {
        let mut d = doc("hello world");
        d.anchor = 6;
        d.cursor = 11;
        assert_eq!(d.selected_text(), "world");
        d.insert("crabby");
        assert_eq!(d.text, "hello crabby");
        d.select_all();
        d.backspace();
        assert_eq!(d.text, "");
        assert!(d.undo());
        assert_eq!(d.text, "hello crabby");
    }

    #[test]
    fn auto_indent_newline() {
        let mut d = doc("fn main() {");
        d.cursor = d.text.len();
        d.anchor = d.cursor;
        d.insert_newline();
        assert_eq!(d.text, "fn main() {\n    ");
        let mut p = doc("    if x:");
        p.cursor = p.text.len();
        p.anchor = p.cursor;
        p.insert_newline();
        assert_eq!(p.text, "    if x:\n        ");
    }

    #[test]
    fn movement_and_smart_home() {
        let mut d = doc("    let x = 1;\nsecond line");
        d.cursor = 10;
        d.anchor = 10;
        d.move_home(false);
        assert_eq!(d.line_col(d.cursor), (0, 4));
        d.move_home(false);
        assert_eq!(d.line_col(d.cursor), (0, 0));
        d.move_vertical(1, false);
        assert_eq!(d.line_col(d.cursor).0, 1);
        d.move_end(false);
        assert_eq!(d.selected_text(), "");
        assert_eq!(d.line_col(d.cursor), (1, 11));
    }

    #[test]
    fn vertical_movement_skips_folded_lines() {
        let mut d = Document::from_path(
            PathBuf::from("a.rs"),
            "fn f() {\n    a();\n    b();\n}\nfn g() {}\n".into(),
        );
        let folds = compute_folds(&d);
        d.folds.toggle_at(&folds, 0);
        d.cursor = 0;
        d.anchor = 0;
        // Down steps over the folded body to the closing line.
        d.move_vertical(1, false);
        assert_eq!(d.line_col(d.cursor).0, 3);
        d.move_vertical(-1, false);
        assert_eq!(d.line_col(d.cursor).0, 0);
        // Extending a selection across the fold spans hidden text.
        d.move_vertical(2, true);
        assert_eq!(d.line_col(d.cursor).0, 4);
        assert!(d.selected_text().contains("a();"));
    }

    #[test]
    fn unicode_boundaries() {
        let mut d = doc("aé🦀b");
        d.cursor = d.text.len();
        d.anchor = d.cursor;
        d.move_left(false);
        d.move_left(false);
        assert_eq!(&d.text[d.cursor..], "🦀b");
        d.backspace();
        assert_eq!(d.text, "a🦀b");
    }

    #[test]
    fn word_ops() {
        let mut d = doc("foo_bar baz.qux");
        d.cursor = d.text.len();
        d.anchor = d.cursor;
        d.move_word_left(false);
        assert_eq!(&d.text[d.cursor..], "qux");
        d.select_word_at(2);
        assert_eq!(d.selected_text(), "foo_bar");
        let mut e = doc("hello world  ");
        e.cursor = e.text.len();
        e.anchor = e.cursor;
        e.delete_word_back();
        assert_eq!(e.text, "hello ");
    }

    #[test]
    fn goto_line_col_clamps_and_parses() {
        let mut d = doc("one\ntwo three\nfour");
        assert_eq!(d.goto_line_col(2, Some(5)), (1, 4));
        assert_eq!(&d.text[d.cursor..], "three\nfour");
        assert!(!d.has_selection());
        // Past-the-end line/column clamp instead of panicking.
        assert_eq!(d.goto_line_col(999, Some(999)), (2, 4));
        assert_eq!(d.goto_line_col(0, None), (0, 0));
        assert_eq!(Document::parse_goto("42"), Some((42, None)));
        assert_eq!(Document::parse_goto(" 42:7 "), Some((42, Some(7))));
        assert_eq!(Document::parse_goto("42,7"), Some((42, Some(7))));
        assert_eq!(Document::parse_goto("42 7"), Some((42, Some(7))));
        assert_eq!(Document::parse_goto(""), None);
        assert_eq!(Document::parse_goto("0"), None);
        assert_eq!(Document::parse_goto("abc"), None);
        assert_eq!(Document::parse_goto("1:0"), None);
        assert_eq!(Document::parse_goto("99999999999999999999"), None);
    }

    #[test]
    fn duplicate_and_delete_line() {
        let mut d = doc("one\ntwo\nthree");
        d.cursor = 5;
        d.anchor = 5;
        d.duplicate_line();
        assert_eq!(d.text, "one\ntwo\ntwo\nthree");
        assert_eq!(d.line_col(d.cursor).0, 2);
        d.delete_line();
        assert_eq!(d.text, "one\ntwo\nthree");
    }

    #[test]
    fn indent_outdent_and_comment() {
        let mut d = Document::from_path(PathBuf::from("x.rs"), "let a = 1;\nlet b = 2;".into());
        d.select_all();
        d.indent(false);
        assert_eq!(d.text, "    let a = 1;\n    let b = 2;");
        d.indent(true);
        assert_eq!(d.text, "let a = 1;\nlet b = 2;");
        d.select_all();
        assert!(d.toggle_comment());
        assert_eq!(d.text, "// let a = 1;\n// let b = 2;");
        d.select_all();
        assert!(d.toggle_comment());
        assert_eq!(d.text, "let a = 1;\nlet b = 2;");
    }

    #[test]
    fn find_case_and_whole_word() {
        let d = doc("Cat cat scatter CAT");
        assert_eq!(d.find_all("cat", false, false).len(), 4);
        assert_eq!(d.find_all("cat", true, false).len(), 2); // "cat" + s-cat-ter
        assert_eq!(d.find_all("cat", false, true).len(), 3);
        assert!(d.find_all("", false, false).is_empty());
    }

    #[test]
    fn find_next_wraps_and_replace_all_one_undo() {
        let mut d = doc("a b a b a");
        d.cursor = 8;
        d.anchor = 8;
        let (idx, total) = d.find_next("a", true, true, true).unwrap();
        assert_eq!((idx, total), (2, 3));
        let (idx, _) = d.find_next("a", true, true, true).unwrap();
        assert_eq!(idx, 0, "wraps to first");
        assert_eq!(d.replace_all("a", "z", true, true), 3);
        assert_eq!(d.text, "z b z b z");
        assert!(d.undo());
        assert_eq!(d.text, "a b a b a");
    }

    #[test]
    fn replace_current_advances() {
        let mut d = doc("x x x");
        d.find_next("x", true, true, true);
        assert!(d.replace_current("x", "y", true, true));
        assert_eq!(d.text, "y x x");
        assert_eq!(d.selected_text(), "x");
    }

    #[test]
    fn language_detect() {
        assert_eq!(Language::detect(Some(Path::new("a/b.rs"))), Language::Rust);
        assert_eq!(
            Language::detect(Some(Path::new("Cargo.toml"))),
            Language::Toml
        );
        assert_eq!(
            Language::detect(Some(Path::new("README.md"))),
            Language::Markdown
        );
        assert_eq!(Language::detect(None), Language::Plain);
    }

    #[test]
    fn highlight_rust() {
        let lines = highlight("fn main() { let s = \"hi // x\"; } // done", Language::Rust);
        let kinds: Vec<TokenKind> = lines[0].iter().map(|s| s.kind).collect();
        assert!(kinds.contains(&TokenKind::Keyword), "{kinds:?}");
        assert!(kinds.contains(&TokenKind::String), "{kinds:?}");
        assert!(kinds.contains(&TokenKind::Comment), "{kinds:?}");
        assert!(kinds.contains(&TokenKind::Function), "{kinds:?}");
        // The // inside the string must not start the comment.
        let comment = lines[0]
            .iter()
            .find(|s| s.kind == TokenKind::Comment)
            .unwrap();
        assert_eq!(
            &"fn main() { let s = \"hi // x\"; } // done"[comment.start..],
            "// done"
        );
    }

    #[test]
    fn highlight_block_comment_across_lines_and_lifetime() {
        let lines = highlight(
            "let a = 1; /* start\nmiddle\nend */ let b = 2;",
            Language::Rust,
        );
        assert!(lines[1].iter().any(|s| s.kind == TokenKind::Comment));
        assert!(lines[2].iter().any(|s| s.kind == TokenKind::Keyword));
        let lt = highlight("fn f<'a>(x: &'a str) -> char { 'x' }", Language::Rust);
        // 'x' is a char literal string; 'a lifetimes are not.
        let strings: Vec<&Span> = lt[0]
            .iter()
            .filter(|s| s.kind == TokenKind::String)
            .collect();
        assert_eq!(strings.len(), 1);
    }

    #[test]
    fn highlight_markdown_and_json() {
        let md = highlight(
            "# Title\nsee `code` and [x](https://e.dev)",
            Language::Markdown,
        );
        assert_eq!(md[0][0].kind, TokenKind::Heading);
        assert!(md[1].iter().any(|s| s.kind == TokenKind::String));
        assert!(md[1].iter().any(|s| s.kind == TokenKind::Link));
        let js = highlight("{\"name\": \"crabby\", \"n\": 42}", Language::Json);
        assert!(js[0].iter().any(|s| s.kind == TokenKind::Property));
        assert!(js[0].iter().any(|s| s.kind == TokenKind::Number));
    }

    #[test]
    fn apply_formatted_text_one_undo_step_and_caret_mapping() {
        use crate::lsp::{apply_text_edits, map_offset_through_edits, Position, Range, TextEdit};
        let edit = |sc: u32, ec: u32, new_text: &str| TextEdit {
            range: Range {
                start: Position {
                    line: 0,
                    character: sc,
                },
                end: Position {
                    line: 0,
                    character: ec,
                },
            },
            new_text: new_text.to_string(),
        };
        // Unchanged text: no undo step, no dirty flag.
        let mut d = doc("fn main() {}\n");
        assert!(!d.apply_formatted_text("fn main() {}\n".into(), 0, 0));
        assert!(!d.dirty);
        assert!(!d.undo());

        // Formatter edits: collapse the double space, break the
        // body onto its own indented line. The caret sits on
        // `println` and must stay on it; the anchor at 0 stays.
        let mut d = doc("fn  main( ) { println!(\"x\"); }\n");
        let caret = d.text.find("println").unwrap();
        d.anchor = 0;
        d.cursor = caret;
        let edits = vec![
            edit(2, 4, " "),
            edit(8, 14, "() {\n    "),
            edit(28, 30, "\n}"),
        ];
        let formatted = apply_text_edits(&d.text, &edits).unwrap();
        assert_eq!(formatted, "fn main() {\n    println!(\"x\");\n}\n");
        let mapped_cursor = map_offset_through_edits(&d.text, &edits, d.cursor).unwrap();
        let mapped_anchor = map_offset_through_edits(&d.text, &edits, d.anchor).unwrap();
        assert!(d.apply_formatted_text(formatted, mapped_cursor, mapped_anchor));
        assert!(d.dirty);
        assert_eq!(d.anchor, 0);
        assert_eq!(&d.text[d.cursor..d.cursor + 7], "println");
        // One undo restores text AND caret/anchor; redo reapplies.
        assert!(d.undo());
        assert_eq!(d.text, "fn  main( ) { println!(\"x\"); }\n");
        assert_eq!(d.cursor, caret);
        assert!(d.redo());
        assert_eq!(&d.text[d.cursor..d.cursor + 7], "println");
    }

    #[test]
    fn tabs_open_dedupe_close() {
        let dir = std::env::temp_dir().join(format!("crabby-edit-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.rs");
        std::fs::write(&f, "fn a() {}\r\n").unwrap();
        let mut e = Editor::new();
        let i = e.open_path(f.clone()).unwrap();
        assert_eq!(e.tabs.len(), 1, "pristine untitled reused");
        assert_eq!(e.doc().text, "fn a() {}\n", "CRLF normalised");
        e.new_tab();
        assert_eq!(e.tabs.len(), 2);
        let again = e.open_path(f.clone()).unwrap();
        assert_eq!(again, i, "already-open file focuses its tab");
        assert_eq!(e.tabs.len(), 2);
        e.close_tab(0);
        e.close_tab(0);
        assert_eq!(e.tabs.len(), 1, "always one tab");
        let bin = dir.join("b.bin");
        std::fs::write(&bin, [1u8, 0, 2]).unwrap();
        assert!(e.open_path(bin).is_err());
        // UTF-16LE + CRLF (PowerShell Out-File) opens and saves
        // back byte-identical in encoding + line ending.
        let ps = dir.join("script.ps1");
        let (bytes, _) = encoding::encode("Get-ChildItem\n", Encoding::Utf16Le, LineEnding::CrLf);
        std::fs::write(&ps, &bytes).unwrap();
        e.open_path(ps).unwrap();
        assert_eq!(e.doc().text, "Get-ChildItem\n");
        assert_eq!(e.doc().encoding, Encoding::Utf16Le);
        assert_eq!(e.doc().line_ending, LineEnding::CrLf);
        assert_eq!(e.doc().to_bytes().0, bytes);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
