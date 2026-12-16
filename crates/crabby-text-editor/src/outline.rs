//! Document outline (symbol list) and minimap density model.
//!
//! Lexical, not a parser — same honesty rule as the highlighter:
//! declarations are recognised by line shape per language family,
//! so a `fn` inside a string or comment can appear. That is the
//! standard trade for a Notepad-class editor and it is labelled as
//! such in the UI ("Outline" from line shapes, click to jump).
//!
//! The minimap model buckets lines into at most `max_rows` rows so
//! the strip can render a whole file at any size; each row carries
//! the longest line, the shallowest indent and a coarse kind for
//! colouring. Pure logic, unit-tested headlessly.

use crate::{Document, Language};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolKind {
    Function,
    Struct,
    Class,
    Enum,
    Trait,
    Impl,
    Module,
    Constant,
    Heading,
    Section,
    Selector,
}

impl SymbolKind {
    /// Short badge shown in the outline sidebar.
    pub fn badge(self) -> &'static str {
        match self {
            SymbolKind::Function => "fn",
            SymbolKind::Struct => "st",
            SymbolKind::Class => "cl",
            SymbolKind::Enum => "en",
            SymbolKind::Trait => "tr",
            SymbolKind::Impl => "im",
            SymbolKind::Module => "mod",
            SymbolKind::Constant => "const",
            SymbolKind::Heading => "#",
            SymbolKind::Section => "§",
            SymbolKind::Selector => "css",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineItem {
    pub name: String,
    pub kind: SymbolKind,
    /// 0-based line.
    pub line: usize,
    /// Nesting depth for indentation (indent/4 or heading level-1).
    pub depth: usize,
}

fn indent_depth(line: &str) -> usize {
    let mut cols = 0usize;
    for ch in line.chars() {
        match ch {
            ' ' => cols += 1,
            '\t' => cols += 4,
            _ => break,
        }
    }
    (cols / 4).min(6)
}

/// First identifier-ish token in `s` (letters, digits, `_`, `-`, `.`, `:`).
fn first_ident(s: &str) -> Option<String> {
    let s = s.trim_start();
    let mut out = String::new();
    for ch in s.chars() {
        if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | ':') {
            out.push(ch);
        } else {
            break;
        }
    }
    let out = out.trim_matches(|c| c == '.' || c == ':').to_string();
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Strip leading visibility/qualifier keywords, repeatedly.
fn strip_qualifiers<'a>(mut s: &'a str, quals: &[&str]) -> &'a str {
    loop {
        s = s.trim_start();
        let mut stripped = false;
        for q in quals {
            if let Some(rest) = s.strip_prefix(q) {
                // Qualifier must be a whole word: followed by space
                // or a parenthesised scope like `pub(crate)`.
                if rest.starts_with('(') {
                    if let Some(close) = rest.find(')') {
                        s = &rest[close + 1..];
                        stripped = true;
                        break;
                    }
                }
                if rest.starts_with(|c: char| c.is_whitespace()) {
                    s = rest.trim_start();
                    stripped = true;
                    break;
                }
            }
        }
        if !stripped {
            return s;
        }
    }
}

fn kw<'a>(s: &'a str, word: &str) -> Option<&'a str> {
    let rest = s.strip_prefix(word)?;
    if rest.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
        None
    } else {
        Some(rest.trim_start())
    }
}

fn outline_line(lang: Language, raw: &str) -> Option<(String, SymbolKind, usize)> {
    let depth = indent_depth(raw);
    let s = raw.trim_start();
    if s.is_empty() {
        return None;
    }
    match lang {
        Language::Markdown => {
            let hashes = s.chars().take_while(|&c| c == '#').count();
            if (1..=6).contains(&hashes) && s[hashes..].starts_with(' ') {
                let name = s[hashes..].trim().trim_end_matches('#').trim().to_string();
                if !name.is_empty() {
                    return Some((name, SymbolKind::Heading, hashes - 1));
                }
            }
            None
        }
        Language::Rust => {
            let s = strip_qualifiers(
                s,
                &["pub", "async", "unsafe", "default", "extern \"C\"", "const"],
            );
            // `const NAME:` was eaten above only when followed by a
            // non-ident char check fails for `const fn`; handle consts
            // from the original line instead.
            if let Some(rest) = kw(raw.trim_start(), "const") {
                if kw(rest, "fn").is_none() {
                    if let Some(name) = first_ident(rest) {
                        if name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                            return Some((name, SymbolKind::Constant, depth));
                        }
                    }
                }
            }
            for (word, kind) in [
                ("fn", SymbolKind::Function),
                ("struct", SymbolKind::Struct),
                ("enum", SymbolKind::Enum),
                ("trait", SymbolKind::Trait),
                ("mod", SymbolKind::Module),
                ("type", SymbolKind::Struct),
                ("union", SymbolKind::Struct),
            ] {
                if let Some(rest) = kw(s, word) {
                    if let Some(name) = first_ident(rest) {
                        return Some((name, kind, depth));
                    }
                }
            }
            if let Some(rest) = kw(s, "impl") {
                // `impl Foo`, `impl<T> Trait for Foo`, `impl Trait for Foo`
                let rest = rest.trim_start_matches('<');
                let name = match rest.rsplit_once(" for ") {
                    Some((_, target)) => first_ident(target),
                    None => first_ident(rest.trim_start_matches(|c: char| c != '>' && c != ' '))
                        .or_else(|| first_ident(rest)),
                };
                if let Some(name) = name {
                    return Some((format!("impl {name}"), SymbolKind::Impl, depth));
                }
            }
            if let Some(rest) = s.strip_prefix("macro_rules!") {
                if let Some(name) = first_ident(rest) {
                    return Some((format!("{name}!"), SymbolKind::Function, depth));
                }
            }
            None
        }
        Language::Python => {
            let s = strip_qualifiers(s, &["async"]);
            for (word, kind) in [("def", SymbolKind::Function), ("class", SymbolKind::Class)] {
                if let Some(rest) = kw(s, word) {
                    if let Some(name) = first_ident(rest) {
                        return Some((name, kind, depth));
                    }
                }
            }
            None
        }
        Language::JavaScript | Language::TypeScript => {
            let s = strip_qualifiers(s, &["export", "default", "async", "declare", "abstract"]);
            for (word, kind) in [
                ("function", SymbolKind::Function),
                ("class", SymbolKind::Class),
                ("interface", SymbolKind::Trait),
                ("enum", SymbolKind::Enum),
                ("namespace", SymbolKind::Module),
            ] {
                if let Some(rest) = kw(s, word) {
                    if let Some(name) = first_ident(rest.trim_start_matches('*')) {
                        return Some((name, kind, depth));
                    }
                }
            }
            // const name = (...) => … / const name = function …
            for word in ["const", "let", "var"] {
                if let Some(rest) = kw(s, word) {
                    if let Some(name) = first_ident(rest) {
                        let tail = &rest[name.len()..];
                        if tail.contains("=>") || tail.contains("function") {
                            return Some((name, SymbolKind::Function, depth));
                        }
                    }
                }
            }
            None
        }
        Language::Go => {
            if let Some(rest) = kw(s, "func") {
                // func Name(…  or  func (r Recv) Name(…
                let rest = if rest.starts_with('(') {
                    rest.find(')')
                        .map(|i| rest[i + 1..].trim_start())
                        .unwrap_or(rest)
                } else {
                    rest
                };
                if let Some(name) = first_ident(rest) {
                    return Some((name, SymbolKind::Function, depth));
                }
            }
            if let Some(rest) = kw(s, "type") {
                if let Some(name) = first_ident(rest) {
                    let kind = if rest.contains("interface") {
                        SymbolKind::Trait
                    } else {
                        SymbolKind::Struct
                    };
                    return Some((name, kind, depth));
                }
            }
            None
        }
        Language::C | Language::Cpp => {
            let s = strip_qualifiers(s, &["static", "inline", "virtual", "constexpr", "template"]);
            for (word, kind) in [
                ("class", SymbolKind::Class),
                ("struct", SymbolKind::Struct),
                ("enum", SymbolKind::Enum),
                ("namespace", SymbolKind::Module),
                ("union", SymbolKind::Struct),
            ] {
                if let Some(rest) = kw(s, word) {
                    if let Some(name) = first_ident(rest) {
                        return Some((name, kind, depth));
                    }
                }
            }
            None
        }
        Language::Shell => {
            let s = strip_qualifiers(s, &["function"]);
            if let Some(name) = first_ident(s) {
                let tail = s[name.len()..].trim_start();
                if tail.starts_with("()") {
                    return Some((name, SymbolKind::Function, depth));
                }
            }
            None
        }
        Language::Toml => {
            if s.starts_with('[') {
                let name = s.trim_matches(|c| c == '[' || c == ']').trim().to_string();
                if !name.is_empty() {
                    return Some((name, SymbolKind::Section, 0));
                }
            }
            None
        }
        Language::Yaml => {
            if depth == 0 {
                if let Some((key, _)) = s.split_once(':') {
                    let key = key.trim();
                    if !key.is_empty()
                        && key
                            .chars()
                            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' '))
                    {
                        return Some((key.to_string(), SymbolKind::Section, 0));
                    }
                }
            }
            None
        }
        Language::Json => {
            if depth <= 1 {
                if let Some(rest) = s.strip_prefix('"') {
                    if let Some((key, tail)) = rest.split_once('"') {
                        if tail.trim_start().starts_with(':') && !key.is_empty() {
                            return Some((key.to_string(), SymbolKind::Section, depth));
                        }
                    }
                }
            }
            None
        }
        Language::Css => {
            if depth == 0 && s.ends_with('{') && !s.starts_with('@') {
                let name = s.trim_end_matches('{').trim().to_string();
                if !name.is_empty() {
                    return Some((name, SymbolKind::Selector, 0));
                }
            }
            None
        }
        Language::Html | Language::Plain => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MinimapKind {
    Blank,
    Comment,
    Heading,
    Code,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MinimapRow {
    pub first_line: usize,
    pub last_line: usize,
    /// Longest line in the bucket, chars, capped for scaling.
    pub max_len: usize,
    /// Shallowest indent (chars) among non-blank lines in the bucket.
    pub indent: usize,
    pub kind: MinimapKind,
}

impl Document {
    /// Lexical outline of the document (see module docs).
    pub fn outline(&self) -> Vec<OutlineItem> {
        let lang = self.language();
        let mut out = Vec::new();
        for (line, raw) in self.text.lines().enumerate() {
            if let Some((name, kind, depth)) = outline_line(lang, raw) {
                out.push(OutlineItem {
                    name,
                    kind,
                    line,
                    depth,
                });
            }
        }
        out
    }

    /// Index of the outline item governing `line` (last item at or
    /// above it), for highlighting the current symbol.
    pub fn outline_index_at(&self, items: &[OutlineItem], line: usize) -> Option<usize> {
        items.iter().rposition(|it| it.line <= line)
    }

    /// Bucket the document into at most `max_rows` minimap rows.
    pub fn minimap_rows(&self, max_rows: usize) -> Vec<MinimapRow> {
        let lines: Vec<&str> = self.text.lines().collect();
        if lines.is_empty() {
            // An empty document is one blank line on screen; the
            // bucket loop below must not slice past the empty vec
            // (this panicked the headless render of a fresh tab).
            return vec![MinimapRow {
                first_line: 0,
                last_line: 0,
                max_len: 0,
                indent: 0,
                kind: MinimapKind::Blank,
            }];
        }
        let total = lines.len();
        let max_rows = max_rows.max(1);
        let bucket = total.div_ceil(max_rows).max(1);
        let comment_prefix = self.language().line_comment();
        let mut rows = Vec::new();
        let mut start = 0usize;
        while start < total {
            let end = (start + bucket).min(total);
            let mut max_len = 0usize;
            let mut indent = usize::MAX;
            let mut kind = MinimapKind::Blank;
            for raw in &lines[start..end] {
                let trimmed = raw.trim_start();
                if trimmed.is_empty() {
                    continue;
                }
                max_len = max_len.max(raw.chars().count().min(120));
                indent = indent.min(raw.len() - trimmed.len());
                let line_kind = if trimmed.starts_with('#') && self.language() == Language::Markdown
                {
                    MinimapKind::Heading
                } else if comment_prefix.is_some_and(|p| trimmed.starts_with(p))
                    || trimmed.starts_with("/*")
                    || trimmed.starts_with('*')
                {
                    MinimapKind::Comment
                } else {
                    MinimapKind::Code
                };
                // Code wins over comment/heading inside a bucket so
                // dense code reads as code; heading wins over blank.
                kind = match (kind, line_kind) {
                    (MinimapKind::Code, _) => MinimapKind::Code,
                    (_, MinimapKind::Code) => MinimapKind::Code,
                    (MinimapKind::Heading, _) => MinimapKind::Heading,
                    (_, k) => k,
                };
            }
            rows.push(MinimapRow {
                first_line: start,
                last_line: end - 1,
                max_len,
                indent: if indent == usize::MAX {
                    0
                } else {
                    indent.min(40)
                },
                kind,
            });
            start = end;
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn doc(path: &str, text: &str) -> Document {
        Document::from_path(PathBuf::from(path), text.to_string())
    }

    #[test]
    fn rust_outline_finds_declarations_with_depth() {
        let d = doc(
            "a.rs",
            "use std::fmt;\n\npub struct Editor {\n    tabs: usize,\n}\n\nimpl Editor {\n    pub fn open(&mut self) {}\n    async fn load(&self) {}\n}\n\npub(crate) enum Mode { A }\nconst MAX_TABS: usize = 9;\nfn main() {}\n",
        );
        let items = d.outline();
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Editor",
                "impl Editor",
                "open",
                "load",
                "Mode",
                "MAX_TABS",
                "main"
            ]
        );
        assert_eq!(items[2].depth, 1);
        assert_eq!(items[0].kind, SymbolKind::Struct);
        assert_eq!(items[5].kind, SymbolKind::Constant);
        assert_eq!(d.outline_index_at(&items, 8), Some(3));
        assert_eq!(d.outline_index_at(&items, 0), None);
    }

    #[test]
    fn markdown_python_js_outlines() {
        let md = doc("a.md", "# Title\n\ntext\n## Section\n### Deep\n");
        let items = md.outline();
        assert_eq!(items.len(), 3);
        assert_eq!((items[2].name.as_str(), items[2].depth), ("Deep", 2));

        let py = doc(
            "a.py",
            "class App:\n    def run(self):\n        pass\nasync def fetch():\n    pass\n",
        );
        let names: Vec<String> = py.outline().into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["App", "run", "fetch"]);

        let js = doc(
            "a.ts",
            "export function go() {}\nconst run = () => {};\ninterface Shape {}\n",
        );
        let names: Vec<String> = js.outline().into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["go", "run", "Shape"]);
    }

    #[test]
    fn minimap_buckets_and_kinds() {
        let text = (0..100)
            .map(|i| {
                if i % 10 == 0 {
                    "// comment".to_string()
                } else {
                    format!("let x{i} = {i};")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let d = doc("a.rs", &text);
        let rows = d.minimap_rows(10);
        assert_eq!(rows.len(), 10);
        assert_eq!(rows[0].first_line, 0);
        assert_eq!(rows[9].last_line, 99);
        assert_eq!(rows[0].kind, MinimapKind::Code); // code wins in bucket
        assert!(rows.iter().all(|r| r.max_len > 0 && r.max_len <= 120));

        let small = doc("a.md", "# Hi\n\nbody\n");
        let rows = small.minimap_rows(50);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].kind, MinimapKind::Heading);
        assert_eq!(rows[1].kind, MinimapKind::Blank);
    }

    #[test]
    fn minimap_empty_document_is_one_blank_row() {
        // Regression: a fresh Untitled tab panicked the headless
        // screenshot render (range end 1 on an empty line vec).
        let empty = doc("untitled.txt", "");
        let rows = empty.minimap_rows(200);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].first_line, rows[0].last_line), (0, 0));
        assert_eq!(rows[0].kind, MinimapKind::Blank);
        assert_eq!(rows[0].max_len, 0);
    }
}
