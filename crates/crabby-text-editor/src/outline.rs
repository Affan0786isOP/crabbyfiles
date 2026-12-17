//! Document outline (symbol list) and minimap density model.
//!
//! Lexical, not a parser — same honesty rule as the highlighter:
//! declarations are recognised by line shape per language family,
//! so a `fn` inside a string can appear (comment lines are
//! skipped). That is the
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
    // Comment lines never declare symbols (a `fn` mentioned in a
    // doc comment is prose). Markdown headings start with '#'
    // too, so that family is exempt.
    if lang != Language::Markdown
        && (s.starts_with("//")
            || s.starts_with("/*")
            || s.starts_with('*')
            || s.starts_with("<!--")
            || (s.starts_with('#')
                && matches!(
                    lang,
                    Language::Python | Language::Shell | Language::Toml | Language::Yaml
                )))
    {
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
            if let Some(rest) = kw(s, "static") {
                let rest = kw(rest, "mut").unwrap_or(rest);
                if let Some(name) = first_ident(rest) {
                    if name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                        return Some((name, SymbolKind::Constant, depth));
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
            if depth == 0 {
                if let Some(name) = first_ident(s) {
                    let tail = s[name.len()..].trim_start();
                    if tail.starts_with('=')
                        && !tail.starts_with("==")
                        && name.len() > 1
                        && name
                            .chars()
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                    {
                        return Some((name, SymbolKind::Constant, 0));
                    }
                }
            }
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
            if let Some(rest) = kw(s, "type") {
                if let Some(name) = first_ident(rest) {
                    return Some((name, SymbolKind::Struct, depth));
                }
            }
            // Class/object methods: `name(args) {`, `async name()`,
            // `get name()`, `static name()`, `constructor()`.
            {
                let m = strip_qualifiers(
                    s,
                    &[
                        "public",
                        "private",
                        "protected",
                        "static",
                        "async",
                        "get",
                        "set",
                        "readonly",
                    ],
                );
                let m = m.strip_prefix('*').unwrap_or(m);
                if let Some(name) = first_ident(m) {
                    let tail = m[name.len()..].trim_start();
                    const NOT_METHOD: &[&str] = &[
                        "if", "for", "while", "switch", "catch", "return", "function", "class",
                        "new", "typeof", "else", "do",
                    ];
                    if tail.starts_with('(')
                        && (s.trim_end().ends_with('{') || s.trim_end().ends_with("){"))
                        && !NOT_METHOD.contains(&name.as_str())
                        && depth >= 1
                    {
                        return Some((name, SymbolKind::Function, depth));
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
            for word in ["const", "var"] {
                if let Some(rest) = kw(s, word) {
                    if let Some(name) = first_ident(rest) {
                        return Some((name, SymbolKind::Constant, depth));
                    }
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
            let s = strip_qualifiers(
                s,
                &[
                    "static",
                    "inline",
                    "virtual",
                    "constexpr",
                    "explicit",
                    "friend",
                    "extern",
                ],
            );
            for (word, kind) in [
                ("class", SymbolKind::Class),
                ("struct", SymbolKind::Struct),
                ("enum", SymbolKind::Enum),
                ("namespace", SymbolKind::Module),
                ("union", SymbolKind::Struct),
            ] {
                if let Some(rest) = kw(s, word) {
                    // `enum class Name` / `enum struct Name`.
                    let rest = kw(rest, "class")
                        .or_else(|| kw(rest, "struct"))
                        .unwrap_or(rest);
                    if let Some(name) = first_ident(rest) {
                        return Some((name, kind, depth));
                    }
                }
            }
            // Function definition/declaration: `ret name(args) {`,
            // `ret name(args);`, `Foo::bar(args) const {`,
            // `~Foo() {`. The name is the identifier (possibly
            // `Class::name`) immediately before the first '(';
            // control keywords and calls (no return type / no
            // trailing brace or semicolon shape) are excluded.
            {
                let t = s.trim_end();
                if (t.ends_with('{') || t.ends_with(';') || t.ends_with('}'))
                    && t.contains('(')
                    && !t.starts_with('#')
                {
                    if let Some(open) = t.find('(') {
                        let head = t[..open].trim_end();
                        let name_start = head
                            .rfind(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | ':' | '~')))
                            .map(|i| i + 1)
                            .unwrap_or(0);
                        let name = &head[name_start..];
                        let bare = name.rsplit("::").next().unwrap_or(name);
                        const NOT_FN: &[&str] = &[
                            "if",
                            "for",
                            "while",
                            "switch",
                            "catch",
                            "return",
                            "sizeof",
                            "else",
                            "do",
                            "new",
                            "delete",
                            "static_cast",
                            "reinterpret_cast",
                            "const_cast",
                            "dynamic_cast",
                        ];
                        // A definition needs a return type (or a
                        // qualified/destructor name) before the
                        // name, so plain calls `foo(x);` at any
                        // depth do not outline.
                        let has_prefix =
                            name_start > 0 || name.contains("::") || name.starts_with('~');
                        if has_prefix
                            && !bare.is_empty()
                            && bare
                                .trim_start_matches('~')
                                .chars()
                                .next()
                                .is_some_and(|c| c.is_alphabetic() || c == '_')
                            && !NOT_FN.contains(&bare.trim_start_matches('~'))
                        {
                            return Some((name.to_string(), SymbolKind::Function, depth));
                        }
                    }
                }
            }
            None
        }
        Language::Shell => {
            let had_function_kw = kw(s, "function").is_some();
            let s = strip_qualifiers(s, &["function"]);
            if let Some(name) = first_ident(s) {
                let tail = s[name.len()..].trim_start();
                if tail.starts_with("()")
                    || tail.starts_with("( )")
                    || (had_function_kw && tail.starts_with('{'))
                {
                    return Some((name, SymbolKind::Function, depth));
                }
            }
            None
        }
        Language::Toml => {
            if s.starts_with('[') {
                let name = s
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .trim()
                    .to_string();
                if !name.is_empty() {
                    let depth = name.matches('.').count().min(6);
                    return Some((name, SymbolKind::Section, depth));
                }
            }
            None
        }
        Language::Yaml => {
            if depth <= 2 && !s.starts_with('-') {
                if let Some((key, value)) = s.split_once(':') {
                    // Nested leaf keys (`host: localhost`) are
                    // values, not sections; only mapping parents
                    // (empty value) outline below the top level.
                    if raw.starts_with(char::is_whitespace) && !value.trim().is_empty() {
                        return None;
                    }
                    let key = key.trim();
                    if !key.is_empty()
                        && key
                            .chars()
                            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' '))
                    {
                        let depth = if raw.starts_with(char::is_whitespace) {
                            depth.max(1)
                        } else {
                            depth
                        };
                        return Some((key.to_string(), SymbolKind::Section, depth));
                    }
                }
            }
            None
        }
        Language::Json => {
            if depth <= 3 {
                if let Some(rest) = s.strip_prefix('"') {
                    if let Some((key, tail)) = rest.split_once('"') {
                        if tail.trim_start().starts_with(':') && !key.is_empty() {
                            let depth = if raw.starts_with(char::is_whitespace) {
                                depth.max(1)
                            } else {
                                depth
                            };
                            return Some((key.to_string(), SymbolKind::Section, depth));
                        }
                    }
                }
            }
            None
        }
        Language::Css => {
            if s.ends_with('{') {
                let name = s.trim_end_matches('{').trim().to_string();
                // Declarations (`color: red;`) never end with '{';
                // a selector/at-rule line does. Nested (SCSS)
                // selectors keep their indent depth.
                if !name.is_empty() && !name.contains(';') {
                    let depth = if raw.starts_with(char::is_whitespace) {
                        depth.max(1)
                    } else {
                        depth
                    };
                    return Some((name, SymbolKind::Selector, depth));
                }
            }
            None
        }
        Language::Html => {
            let lower = s.to_ascii_lowercase();
            for lvl in 1..=6usize {
                let open = format!("<h{lvl}");
                if lower.starts_with(&open) {
                    if let Some(gt) = s.find('>') {
                        let text = s[gt + 1..]
                            .split('<')
                            .next()
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if !text.is_empty() {
                            return Some((text, SymbolKind::Heading, lvl - 1));
                        }
                    }
                }
            }
            for tag in [
                "main", "section", "article", "nav", "header", "footer", "form", "aside",
            ] {
                if lower.starts_with(&format!("<{tag}"))
                    && (lower.contains(" id=\"") || lower.contains(" id='"))
                {
                    if let Some(pos) = lower.find("id=") {
                        let rest = &s[pos + 3..];
                        let quote = rest.chars().next().unwrap_or('"');
                        if let Some(id) = rest[1..].split(quote).next() {
                            if !id.is_empty() {
                                return Some((format!("{tag}#{id}"), SymbolKind::Section, depth));
                            }
                        }
                    }
                }
            }
            None
        }
        Language::Plain => None,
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
        let mut fence: Option<&str> = None;
        for (line, raw) in self.text.lines().enumerate() {
            if lang == Language::Markdown {
                let t = raw.trim_start();
                match fence {
                    Some(f) => {
                        if t.starts_with(f) {
                            fence = None;
                        }
                        continue;
                    }
                    None => {
                        if t.starts_with("```") || t.starts_with("~~~") {
                            fence = Some(if t.starts_with("```") { "```" } else { "~~~" });
                            continue;
                        }
                    }
                }
            }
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
    fn c_cpp_outline_functions_and_types() {
        let d = doc(
            "a.cpp",
            "#include <vector>\nnamespace app {\nenum class Mode { A };\nclass Editor {\npublic:\n    void open(const char* path) {\n    }\n    ~Editor() {}\n};\nint compute(int x) {\n    if (x) {\n    }\n    return x;\n}\nvoid helper();\n}\n",
        );
        let names: Vec<String> = d.outline().into_iter().map(|i| i.name).collect();
        assert_eq!(
            names,
            ["app", "Mode", "Editor", "open", "~Editor", "compute", "helper"]
        );
    }

    #[test]
    fn outline_depth_across_languages() {
        // Rust static, Python constant, JS type alias + method,
        // Go const/var, shell function forms; comment mentions
        // never outline.
        let rs = doc(
            "a.rs",
            "// fn ghost() {}\nstatic MAX: usize = 9;\nstatic mut COUNT: usize = 0;\n",
        );
        let names: Vec<String> = rs.outline().into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["MAX", "COUNT"]);

        let py = doc("a.py", "# def ghost():\nMAX_SIZE = 10\nx = 1\n");
        let names: Vec<String> = py.outline().into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["MAX_SIZE"]);

        let ts = doc(
            "a.ts",
            "type Shape = { x: number };\nclass App {\n    async run() {\n    }\n    get title() {\n        return '';\n    }\n}\n",
        );
        let names: Vec<String> = ts.outline().into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["Shape", "App", "run", "title"]);

        let go = doc(
            "a.go",
            "package main\nconst Limit = 3\nvar cache = map[string]int{}\n",
        );
        let names: Vec<String> = go.outline().into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["Limit", "cache"]);

        let sh = doc("a.sh", "function build {\n}\ntest_it() {\n}\n");
        let names: Vec<String> = sh.outline().into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["build", "test_it"]);
    }

    #[test]
    fn outline_sections_and_landmarks() {
        let css = doc(
            "a.css",
            "@media (min-width: 600px) {\n  .card:hover {\n    color: red;\n  }\n}\n",
        );
        let items = css.outline();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "@media (min-width: 600px)");
        assert_eq!((items[1].name.as_str(), items[1].depth), (".card:hover", 1));

        let html = doc(
            "a.html",
            "<main id=\"app\">\n<h1>Title</h1>\n<section id='news'>\n<h2>News</h2>\n</section>\n</main>\n",
        );
        let names: Vec<String> = html.outline().into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["main#app", "Title", "section#news", "News"]);

        let toml = doc(
            "a.toml",
            "[package]\nname = \"x\"\n[[bin]]\nname = \"y\"\n[deps.serde]\n",
        );
        let items = toml.outline();
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["package", "bin", "deps.serde"]);
        assert_eq!(items[2].depth, 1);

        let yaml = doc(
            "a.yaml",
            "server:\n  host: localhost\n  tls:\n    enabled: true\n",
        );
        let names: Vec<String> = yaml.outline().into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["server", "tls"]);

        // Fenced markdown headings are code, not outline.
        let md = doc("a.md", "# Real\n```\n# ghost\n```\n");
        let names: Vec<String> = md.outline().into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["Real"]);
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
