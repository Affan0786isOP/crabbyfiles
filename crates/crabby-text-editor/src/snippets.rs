//! Snippets: VS Code-compatible body syntax, built-in library,
//! expansion with tabstops.
//!
//! Supported body syntax (the subset VS Code documents):
//! - `$1`, `${1}` tabstops; `$0` is the final stop (visited last)
//! - `${1:placeholder}` defaults; the same index repeated mirrors
//! - `${1|one,two|}` choices (first choice is inserted; the view
//!   may offer the list — the model records all options)
//! - `$VAR`, `${VAR}`, `${VAR:default}` variables from a context
//!   (TM_FILENAME, TM_SELECTED_TEXT, CURRENT_YEAR, …)
//! - transforms `${VAR/regex/format/flags}` and
//!   `${1/regex/format/flags}` (TextMate/VS Code style): the
//!   regex is applied to the variable's value, or to the
//!   tabstop's initial placeholder/choice value, with capture
//!   references (`$1`, `${1}`), case modifiers
//!   (`${1:/upcase}`, `/downcase`, `/capitalize`, `/camelcase`,
//!   `/pascalcase`, `/snakecase`, `/kebabcase`) and conditionals
//!   (`${1:+if}`, `${1:?if:else}`, `${1:else}`) in the format.
//!   The regex engine is our own bounded Pike VM — see
//!   [`crate::snippet_regex`] for the supported subset and its
//!   honest limits (no lookahead/backreferences, size/step caps).
//! - `\$`, `\\`, `\}` escapes
//!
//! Honest scope: expansion is one-shot, so a tabstop transform is
//! evaluated once against the placeholder's initial value; it is
//! not re-evaluated live as the user types over the placeholder
//! (the tabstop session has no live mirroring either — a repeated
//! `$1` mirror inserts empty). A malformed or unsupported
//! construct — including a transform whose regex/format/flags do
//! not parse — is inserted literally rather than silently
//! mangled, and [`expand`] reports it in `warnings`.

use crate::snippet_regex::apply_transform;
use crate::{Document, Language};

/// Cap on nested `${…}` expansion (placeholder defaults inside
/// defaults …). Past it the construct is kept literal with a
/// warning instead of recursing without bound on a hostile body.
const MAX_EXPAND_DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snippet {
    pub name: &'static str,
    pub prefix: &'static str,
    pub body: &'static str,
    pub description: &'static str,
}

/// One tabstop occurrence in expanded text (byte range).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabStop {
    pub index: usize,
    pub start: usize,
    pub end: usize,
    pub choices: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expanded {
    pub text: String,
    /// Tabstops in visit order: 1, 2, …, then 0 last. Mirrored
    /// occurrences share an index and appear consecutively.
    pub tabstops: Vec<TabStop>,
    pub warnings: Vec<String>,
}

/// Variable lookup for expansion; unknown variables expand to
/// their default or empty (VS Code behaviour), never an error.
pub struct SnippetContext {
    pub vars: Vec<(String, String)>,
}

impl SnippetContext {
    pub fn new() -> SnippetContext {
        SnippetContext { vars: Vec::new() }
    }

    pub fn set(&mut self, name: &str, value: impl Into<String>) {
        self.vars.push((name.to_string(), value.into()));
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.vars
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// Context derived from a document: file name/base, selected
    /// text, line number. Date variables are the caller's to set
    /// (the library stays clock-free and deterministic in tests).
    pub fn for_doc(doc: &Document) -> SnippetContext {
        let mut ctx = SnippetContext::new();
        let title = doc.title();
        ctx.set("TM_FILENAME", title.clone());
        let base = title.rsplit_once('.').map(|(b, _)| b).unwrap_or(&title);
        ctx.set("TM_FILENAME_BASE", base.to_string());
        if let Some(path) = &doc.path {
            ctx.set("TM_FILEPATH", path.to_string_lossy().into_owned());
            if let Some(dir) = path.parent() {
                ctx.set("TM_DIRECTORY", dir.to_string_lossy().into_owned());
            }
        }
        ctx.set("TM_SELECTED_TEXT", doc.selected_text().to_string());
        ctx.set(
            "TM_LINE_NUMBER",
            (doc.line_col(doc.cursor).0 + 1).to_string(),
        );
        ctx.set("TM_CURRENT_LINE", {
            let (line, _) = doc.line_col(doc.cursor);
            doc.line_text(line).to_string()
        });
        ctx
    }
}

impl Default for SnippetContext {
    fn default() -> Self {
        Self::new()
    }
}

/// Expand a snippet body. Never fails; malformed constructs are
/// kept literal and noted in `warnings`.
pub fn expand(body: &str, ctx: &SnippetContext) -> Expanded {
    // A tabstop transform may precede the placeholder that gives
    // it a value (`set${1/(.*)/${1:/capitalize}/}` before
    // `${1:count}`), so initial placeholder values are collected
    // from the whole body first.
    let mut values: Vec<(usize, String)> = Vec::new();
    collect_placeholder_values(body, ctx, &mut values, 0);
    expand_inner(body, ctx, &values, 0)
}

fn expand_inner(
    body: &str,
    ctx: &SnippetContext,
    values: &[(usize, String)],
    depth: usize,
) -> Expanded {
    let mut text = String::new();
    let mut stops: Vec<TabStop> = Vec::new();
    let mut warnings = Vec::new();
    let chars: Vec<char> = body.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' if matches!(chars.get(i + 1), Some('$' | '\\' | '}')) => {
                text.push(chars[i + 1]);
                i += 2;
            }
            '$' => match parse_dollar(&chars, i, ctx, values, depth, &mut warnings) {
                Some((insert, stop, next)) => {
                    if let Some((index, choices)) = stop {
                        stops.push(TabStop {
                            index,
                            start: text.len(),
                            end: text.len() + insert.len(),
                            choices,
                        });
                    }
                    text.push_str(&insert);
                    i = next;
                }
                None => {
                    text.push('$');
                    i += 1;
                }
            },
            c => {
                text.push(c);
                i += 1;
            }
        }
    }
    // Visit order: ascending index, 0 last; stable within an index
    // so mirrors stay in document order.
    stops.sort_by_key(|s| if s.index == 0 { usize::MAX } else { s.index });
    Expanded {
        text,
        tabstops: stops,
        warnings,
    }
}

/// Parse a `$…` construct at `chars[i] == '$'`.
/// Returns (inserted text, Option<(tabstop index, choices)>, next i).
#[allow(clippy::type_complexity)]
fn parse_dollar(
    chars: &[char],
    i: usize,
    ctx: &SnippetContext,
    values: &[(usize, String)],
    depth: usize,
    warnings: &mut Vec<String>,
) -> Option<(String, Option<(usize, Vec<String>)>, usize)> {
    let next = *chars.get(i + 1)?;
    if next.is_ascii_digit() {
        let mut j = i + 1;
        let mut n = 0usize;
        while let Some(c) = chars.get(j).filter(|c| c.is_ascii_digit()) {
            n = n * 10 + (*c as usize - '0' as usize);
            j += 1;
        }
        return Some((String::new(), Some((n, Vec::new())), j));
    }
    if next.is_ascii_alphabetic() || next == '_' {
        let mut j = i + 1;
        while chars
            .get(j)
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
        {
            j += 1;
        }
        let name: String = chars[i + 1..j].iter().collect();
        return Some((ctx.get(&name).unwrap_or("").to_string(), None, j));
    }
    if next != '{' {
        return None;
    }
    // ${…}: find the matching close, honouring nested ${} in
    // defaults/transform formats and \} escapes.
    let Some(j) = find_construct_end(chars, i) else {
        warnings.push("unclosed ${ in snippet body".to_string());
        return None;
    };
    let inner: String = chars[i + 2..j].iter().collect();
    let after = j + 1;
    // ${1}, ${1:default}, ${1|a,b|}
    let digit_len = inner.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len > 0 {
        let index: usize = inner[..digit_len].parse().ok()?;
        let rest = &inner[digit_len..];
        if rest.is_empty() {
            return Some((String::new(), Some((index, Vec::new())), after));
        }
        if let Some(default) = rest.strip_prefix(':') {
            // Defaults may themselves contain tabstops/variables;
            // expand recursively — the outer stop covers the whole
            // default (inner stops are not separately visited).
            if depth >= MAX_EXPAND_DEPTH {
                warnings.push(format!("snippet construct ${{{inner}}} nested too deeply"));
                return Some((format!("${{{inner}}}"), None, after));
            }
            let sub = expand_inner(default, ctx, values, depth + 1);
            warnings.extend(sub.warnings);
            return Some((sub.text, Some((index, Vec::new())), after));
        }
        if rest.starts_with('/') {
            // ${1/regex/format/flags}: transform of the tabstop's
            // initial placeholder/choice value (empty if none).
            let source = values
                .iter()
                .find(|(n, _)| *n == index)
                .map(|(_, v)| v.as_str())
                .unwrap_or("");
            return Some(transform_result(&inner, rest, source, after, warnings));
        }
        if rest.starts_with('|') && rest.ends_with('|') && rest.len() >= 2 {
            let choices: Vec<String> = rest[1..rest.len() - 1]
                .split(',')
                .map(|s| s.replace("\\,", ",").replace("\\|", "|"))
                .collect();
            let first = choices.first().cloned().unwrap_or_default();
            return Some((first, Some((index, choices)), after));
        }
        warnings.push(format!("unsupported snippet construct ${{{inner}}}"));
        return Some((format!("${{{inner}}}"), None, after));
    }
    // ${VAR}, ${VAR:default}
    let name_len = inner
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    if name_len > 0 {
        let name = &inner[..name_len];
        let rest = &inner[name_len..];
        if rest.is_empty() {
            return Some((ctx.get(name).unwrap_or("").to_string(), None, after));
        }
        if let Some(default) = rest.strip_prefix(':') {
            let value = ctx.get(name).map(|v| v.to_string()).unwrap_or_else(|| {
                if depth >= MAX_EXPAND_DEPTH {
                    warnings.push(format!("snippet construct ${{{inner}}} nested too deeply"));
                    return format!("${{{inner}}}");
                }
                let sub = expand_inner(default, ctx, values, depth + 1);
                warnings.extend(sub.warnings);
                sub.text
            });
            return Some((value, None, after));
        }
        if rest.starts_with('/') {
            // ${VAR/regex/format/flags}: transform of the
            // variable's value (empty for an unknown variable,
            // matching plain ${VAR} expansion).
            let source = ctx.get(name).unwrap_or("");
            return Some(transform_result(&inner, rest, source, after, warnings));
        }
        warnings.push(format!("unsupported snippet construct ${{{inner}}}"));
        return Some((format!("${{{inner}}}"), None, after));
    }
    warnings.push(format!("unsupported snippet construct ${{{inner}}}"));
    Some((format!("${{{inner}}}"), None, after))
}

/// Index of the `}` closing the `${` at `chars[i]`, honouring
/// nested `${…}` and `\}`-style escapes. `None` if unclosed.
fn find_construct_end(chars: &[char], i: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut j = i + 2;
    while j < chars.len() {
        match chars[j] {
            '\\' => j += 1,
            '$' if chars.get(j + 1) == Some(&'{') => {
                depth += 1;
                j += 1;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// Collect each tabstop's initial value — its first
/// `${n:placeholder}` default (expanded) or `${n|choice,…|}`
/// first choice — from a body, recursing into placeholder
/// defaults. Transform formats are not scanned: their `${1…}`
/// are capture references, not placeholders. Placeholders inside
/// a variable default are not collected (whether that default is
/// used depends on the variable), so a transform of such a
/// tabstop sees an empty initial value.
fn collect_placeholder_values(
    body: &str,
    ctx: &SnippetContext,
    values: &mut Vec<(usize, String)>,
    depth: usize,
) {
    if depth > MAX_EXPAND_DEPTH {
        return;
    }
    let chars: Vec<char> = body.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '$' if chars.get(i + 1) == Some(&'{') => {
                let Some(end) = find_construct_end(&chars, i) else {
                    return;
                };
                let inner: String = chars[i + 2..end].iter().collect();
                let digit_len = inner.bytes().take_while(|b| b.is_ascii_digit()).count();
                if digit_len > 0 {
                    let index: usize = inner[..digit_len].parse().unwrap_or(0);
                    let rest = &inner[digit_len..];
                    if let Some(default) = rest.strip_prefix(':') {
                        collect_placeholder_values(default, ctx, values, depth + 1);
                        if !values.iter().any(|(n, _)| *n == index) {
                            let value = expand_inner(default, ctx, values, depth + 1).text;
                            values.push((index, value));
                        }
                    } else if rest.starts_with('|')
                        && rest.ends_with('|')
                        && rest.len() >= 2
                        && !values.iter().any(|(n, _)| *n == index)
                    {
                        let first = rest[1..rest.len() - 1]
                            .split(',')
                            .next()
                            .unwrap_or("")
                            .replace("\\,", ",")
                            .replace("\\|", "|");
                        values.push((index, first));
                    }
                }
                i = end + 1;
            }
            _ => i += 1,
        }
    }
}

/// Evaluate a transform whose `rest` is `/regex/format/flags`
/// against `source`. On any error the whole construct is kept
/// literal and a warning names the problem — never a mangled
/// half-transform.
#[allow(clippy::type_complexity)]
fn transform_result(
    inner: &str,
    rest: &str,
    source: &str,
    after: usize,
    warnings: &mut Vec<String>,
) -> (String, Option<(usize, Vec<String>)>, usize) {
    match eval_transform(rest, source) {
        Ok(text) => (text, None, after),
        Err(e) => {
            warnings.push(format!("snippet transform ${{{inner}}} not applied: {e}"));
            (format!("${{{inner}}}"), None, after)
        }
    }
}

/// Split `/regex/format/flags` and apply it. The regex segment
/// ends at the first unescaped `/` outside a character class
/// (so `[/]` works, `\/` is a literal slash); the format segment
/// ends at the first unescaped `/` outside a nested `${…}`
/// reference (so `${1:/upcase}` and `${1:+a/b}` work, and a
/// literal slash in format text is written `\/`). The trailing
/// slash before the flags is required, as in VS Code.
fn eval_transform(rest: &str, source: &str) -> Result<String, String> {
    let chars: Vec<char> = rest.chars().collect();
    // rest[0] is the opening '/'.
    let mut segments: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut i = 1;
    let mut in_class = false;
    let mut brace_depth = 0usize;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' if i + 1 < chars.len() => {
                current.push(c);
                current.push(chars[i + 1]);
                i += 2;
            }
            '[' if segments.is_empty() => {
                in_class = true;
                current.push(c);
                i += 1;
            }
            ']' if segments.is_empty() => {
                in_class = false;
                current.push(c);
                i += 1;
            }
            '$' if segments.len() == 1 && chars.get(i + 1) == Some(&'{') => {
                brace_depth += 1;
                current.push('$');
                current.push('{');
                i += 2;
            }
            '}' if segments.len() == 1 && brace_depth > 0 => {
                brace_depth -= 1;
                current.push(c);
                i += 1;
            }
            '/' if !in_class && brace_depth == 0 => {
                segments.push(std::mem::take(&mut current));
                i += 1;
            }
            _ => {
                current.push(c);
                i += 1;
            }
        }
    }
    segments.push(current);
    if segments.len() != 3 {
        return Err("malformed transform, expected ${name/regex/format/flags}".to_string());
    }
    let (regex, format, flags) = (&segments[0], &segments[1], &segments[2]);
    apply_transform(regex, format, flags, source).map_err(|e| e.to_string())
}

/// A live tabstop session after expansion into a document: Tab
/// walks the stops, selecting each. Ranges are as-inserted; if the
/// user types over a stop the later ranges can drift — the session
/// clamps to the document and `finish` is always safe (documented
/// limitation, same class as fold line keys).
#[derive(Clone, Debug)]
pub struct TabStopSession {
    stops: Vec<TabStop>,
    current: usize,
}

impl TabStopSession {
    pub fn new(expanded: &Expanded, insert_offset: usize) -> TabStopSession {
        let stops = expanded
            .tabstops
            .iter()
            .map(|s| TabStop {
                index: s.index,
                start: s.start + insert_offset,
                end: s.end + insert_offset,
                choices: s.choices.clone(),
            })
            .collect();
        TabStopSession { stops, current: 0 }
    }

    pub fn is_empty(&self) -> bool {
        self.stops.is_empty()
    }

    pub fn remaining(&self) -> usize {
        self.stops.len().saturating_sub(self.current)
    }

    /// Select the current stop in the doc; returns its index.
    pub fn select_current(&self, doc: &mut Document) -> Option<usize> {
        let stop = self.stops.get(self.current)?;
        let len = doc.text.len();
        doc.anchor = stop.start.min(len);
        doc.cursor = stop.end.min(len);
        Some(stop.index)
    }

    /// Advance (Tab). Returns false when the session is finished
    /// (past the final $0, or no stops at all).
    pub fn advance(&mut self, doc: &mut Document) -> bool {
        if self.current + 1 >= self.stops.len() {
            self.current = self.stops.len();
            return false;
        }
        self.current += 1;
        self.select_current(doc);
        true
    }

    pub fn retreat(&mut self, doc: &mut Document) -> bool {
        if self.current == 0 {
            return false;
        }
        self.current -= 1;
        self.select_current(doc);
        true
    }
}

impl Document {
    /// Expand `snippet` at the cursor (replacing any selection),
    /// select the first tabstop, and return the session for Tab
    /// navigation. One undo step (via `insert`).
    pub fn expand_snippet(&mut self, snippet: &Snippet) -> TabStopSession {
        let ctx = SnippetContext::for_doc(self);
        let expanded = expand(snippet.body, &ctx);
        let (insert_at, _) = self.selection();
        self.insert(&expanded.text);
        let session = TabStopSession::new(&expanded, insert_at);
        if session.is_empty() {
            // No stops: caret stays after the inserted text.
        } else {
            session.select_current(self);
        }
        session
    }
}

/// Built-in snippets for a language (prefix = typed trigger).
pub fn builtin_snippets(lang: Language) -> Vec<Snippet> {
    let common = [Snippet {
        name: "TODO comment",
        prefix: "todo",
        body: "TODO: $0",
        description: "TODO marker",
    }];
    let specific: &[Snippet] = match lang {
        Language::Rust => &[
            Snippet {
                name: "Function",
                prefix: "fn",
                body: "fn ${1:name}(${2}) -> ${3:()} {\n    $0\n}",
                description: "fn with return type",
            },
            Snippet {
                name: "Impl block",
                prefix: "impl",
                body: "impl ${1:Type} {\n    $0\n}",
                description: "impl block",
            },
            Snippet {
                name: "Struct",
                prefix: "struct",
                body: "struct ${1:Name} {\n    ${2:field}: ${3:Type},\n}",
                description: "struct definition",
            },
            Snippet {
                name: "Enum",
                prefix: "enum",
                body: "enum ${1:Name} {\n    ${2:Variant},\n}",
                description: "enum definition",
            },
            Snippet {
                name: "Match",
                prefix: "match",
                body: "match ${1:value} {\n    ${2:pattern} => $0,\n    _ => {}\n}",
                description: "match expression",
            },
            Snippet {
                name: "For loop",
                prefix: "for",
                body: "for ${1:item} in ${2:iter} {\n    $0\n}",
                description: "for loop",
            },
            Snippet {
                name: "Test",
                prefix: "test",
                body: "#[test]\nfn ${1:name}() {\n    $0\n}",
                description: "unit test",
            },
            Snippet {
                name: "println!",
                prefix: "println",
                body: "println!(\"${1:{:?}}\", $0);",
                description: "println! macro",
            },
            Snippet {
                name: "Main",
                prefix: "main",
                body: "fn main() {\n    $0\n}",
                description: "fn main",
            },
            Snippet {
                name: "Derive",
                prefix: "derive",
                body: "#[derive(${1|Debug,Clone,Debug, Clone,PartialEq|})]",
                description: "derive attribute",
            },
        ],
        Language::Python => &[
            Snippet {
                name: "Function",
                prefix: "def",
                body: "def ${1:name}(${2:args}):\n    $0",
                description: "function definition",
            },
            Snippet {
                name: "Class",
                prefix: "class",
                body: "class ${1:Name}:\n    def __init__(self${2}):\n        $0",
                description: "class with __init__",
            },
            Snippet {
                name: "Main guard",
                prefix: "ifmain",
                body: "if __name__ == \"__main__\":\n    $0",
                description: "__main__ guard",
            },
            Snippet {
                name: "For loop",
                prefix: "for",
                body: "for ${1:item} in ${2:iterable}:\n    $0",
                description: "for loop",
            },
            Snippet {
                name: "With",
                prefix: "with",
                body: "with open(${1:path}) as ${2:f}:\n    $0",
                description: "with open",
            },
        ],
        Language::JavaScript | Language::TypeScript => &[
            Snippet {
                name: "Function",
                prefix: "function",
                body: "function ${1:name}(${2}) {\n    $0\n}",
                description: "function declaration",
            },
            Snippet {
                name: "Arrow function",
                prefix: "arrow",
                body: "const ${1:name} = (${2}) => {\n    $0\n};",
                description: "const arrow function",
            },
            Snippet {
                name: "console.log",
                prefix: "log",
                body: "console.log($0);",
                description: "console.log",
            },
            Snippet {
                name: "React useState",
                prefix: "usestate",
                body:
                    "const [${1:value}, set${1/(.*)/${1:/capitalize}/}] = useState(${2:initial});$0",
                description: "useState, setter name derived by transform",
            },
            Snippet {
                name: "For of",
                prefix: "forof",
                body: "for (const ${1:item} of ${2:items}) {\n    $0\n}",
                description: "for…of loop",
            },
        ],
        Language::Markdown => &[
            Snippet {
                name: "Link",
                prefix: "link",
                body: "[${1:text}](${2:https://})$0",
                description: "Markdown link",
            },
            Snippet {
                name: "Code fence",
                prefix: "code",
                body: "```${1:rust}\n$0\n```",
                description: "fenced code block",
            },
            Snippet {
                name: "Table",
                prefix: "table",
                body: "| ${1:Column} | ${2:Column} |\n| --- | --- |\n| $0 |  |",
                description: "table skeleton",
            },
        ],
        Language::Shell => &[
            Snippet {
                name: "If",
                prefix: "if",
                body: "if [ ${1:condition} ]; then\n    $0\nfi",
                description: "if statement",
            },
            Snippet {
                name: "For",
                prefix: "for",
                body: "for ${1:item} in ${2:\"$@\"}; do\n    $0\ndone",
                description: "for loop",
            },
            Snippet {
                name: "Function",
                prefix: "func",
                body: "${1:name}() {\n    $0\n}",
                description: "shell function",
            },
        ],
        Language::Go => &[
            Snippet {
                name: "Function",
                prefix: "func",
                body: "func ${1:name}(${2}) ${3:error} {\n    $0\n}",
                description: "function",
            },
            Snippet {
                name: "If err",
                prefix: "iferr",
                body: "if err != nil {\n    return $0\n}",
                description: "error check",
            },
            Snippet {
                name: "Main",
                prefix: "main",
                body: "func main() {\n    $0\n}",
                description: "func main",
            },
        ],
        _ => &[],
    };
    let mut out: Vec<Snippet> = specific.to_vec();
    out.extend(common);
    out
}

/// Snippets whose prefix starts with `typed` (completion list),
/// exact prefix first.
pub fn completions(lang: Language, typed: &str) -> Vec<Snippet> {
    let mut out: Vec<Snippet> = builtin_snippets(lang)
        .into_iter()
        .filter(|s| s.prefix.starts_with(typed))
        .collect();
    out.sort_by_key(|s| s.prefix != typed);
    out
}

/// Exact-prefix snippet, if any.
pub fn by_prefix(lang: Language, prefix: &str) -> Option<Snippet> {
    builtin_snippets(lang)
        .into_iter()
        .find(|s| s.prefix == prefix)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn tabstops_defaults_and_final() {
        let e = expand("fn ${1:name}($2) {\n    $0\n}", &SnippetContext::new());
        assert_eq!(e.text, "fn name() {\n    \n}");
        let idx: Vec<usize> = e.tabstops.iter().map(|s| s.index).collect();
        assert_eq!(idx, vec![1, 2, 0]);
        assert_eq!(&e.text[e.tabstops[0].start..e.tabstops[0].end], "name");
        assert!(e.warnings.is_empty());
    }

    #[test]
    fn mirrors_choices_variables_escapes() {
        let mut ctx = SnippetContext::new();
        ctx.set("TM_FILENAME_BASE", "editor");
        let e = expand(
            "struct ${1:Name}; impl $1 {} // $TM_FILENAME_BASE \\$1",
            &ctx,
        );
        assert_eq!(e.text, "struct Name; impl  {} // editor $1");
        assert_eq!(e.tabstops.len(), 2);
        assert!(e.tabstops.iter().all(|s| s.index == 1));

        let e = expand("${1|red,green,blue|}", &SnippetContext::new());
        assert_eq!(e.text, "red");
        assert_eq!(e.tabstops[0].choices, vec!["red", "green", "blue"]);

        let e = expand(
            "${MISSING:fallback} ${ALSO_MISSING}",
            &SnippetContext::new(),
        );
        assert_eq!(e.text, "fallback ");
    }

    #[test]
    fn unsupported_constructs_kept_literal_with_warning() {
        // Lookahead is outside the regex subset: literal + warning.
        let e = expand("${TM_FILENAME/(?=x).*/$0/}", &SnippetContext::new());
        assert_eq!(e.text, "${TM_FILENAME/(?=x).*/$0/}");
        assert_eq!(e.warnings.len(), 1);
        assert!(e.warnings[0].contains("lookahead"), "{}", e.warnings[0]);
        let e = expand("open ${1:never closed", &SnippetContext::new());
        assert!(e.text.contains("${"));
        assert!(!e.warnings.is_empty());
    }

    #[test]
    fn variable_transforms() {
        let mut ctx = SnippetContext::new();
        ctx.set("TM_FILENAME", "example-123.456-TEST.js");
        // VS Code documentation examples.
        let e = expand("${TM_FILENAME/[\\.-]/_/g}", &ctx);
        assert_eq!(e.text, "example_123_456_TEST_js");
        let e = expand("${TM_FILENAME/(.*)/${1:/upcase}/}", &ctx);
        assert_eq!(e.text, "EXAMPLE-123.456-TEST.JS");
        let e = expand("${TM_FILENAME/(.*)\\..+$/$1/}", &ctx);
        assert_eq!(e.text, "example-123.456-TEST");
        assert!(e.warnings.is_empty(), "{:?}", e.warnings);
        // Capture refs reorder, case modifiers apply per group.
        ctx.set("TM_FILENAME_BASE", "myComponent");
        let e = expand(
            "${TM_FILENAME_BASE/(.*)/${1:/pascalcase}/} ${TM_FILENAME_BASE/(.*)/${1:/snakecase}/}",
            &ctx,
        );
        assert_eq!(e.text, "MyComponent my_component");
        // Unknown variable transforms the empty string; no match
        // leaves the value unchanged (replace semantics).
        let e = expand("${MISSING/(.*)/[${1:/capitalize}]/}", &ctx);
        assert_eq!(e.text, "[]");
        ctx.set("TM_FILENAME", "Makefile");
        let e = expand("${TM_FILENAME/(.*)\\..+$/$1/}", &ctx);
        assert_eq!(e.text, "Makefile");
        // Escaped slash in regex and format; slash in a class.
        ctx.set("TM_DIRECTORY", "src/components");
        let e = expand(r"${TM_DIRECTORY/\//::/g}", &ctx);
        assert_eq!(e.text, "src::components");
        let e = expand("${TM_DIRECTORY/[/]/_/g}", &ctx);
        assert_eq!(e.text, "src_components");
        let e = expand(r"${TM_DIRECTORY/(.*)/a\/b/}", &ctx);
        assert_eq!(e.text, "a/b");
    }

    #[test]
    fn tabstop_transforms_use_initial_value() {
        // Transform after and before its placeholder definition.
        let e = expand(
            "const [${1:count}, set${1/(.*)/${1:/capitalize}/}] = useState(0);",
            &SnippetContext::new(),
        );
        assert_eq!(e.text, "const [count, setCount] = useState(0);");
        assert_eq!(e.tabstops.len(), 1);
        assert_eq!(e.tabstops[0].index, 1);
        let e = expand("${1/(.*)/${1:/upcase}/} ${1:foo}", &SnippetContext::new());
        assert_eq!(e.text, "FOO foo");
        // Choice first value feeds the transform.
        let e = expand(
            "${1|red,green|} ${1/(.*)/${1:/upcase}/}",
            &SnippetContext::new(),
        );
        assert_eq!(e.text, "red RED");
        // No placeholder anywhere: initial value is empty.
        let e = expand("set${1/(.*)/${1:/capitalize}/}", &SnippetContext::new());
        assert_eq!(e.text, "set");
        assert!(e.warnings.is_empty(), "{:?}", e.warnings);
        // Nested placeholder default.
        let e = expand(
            "${1:${2:inner}} ${2/(.*)/${1:/upcase}/}",
            &SnippetContext::new(),
        );
        assert_eq!(e.text, "inner INNER");
    }

    #[test]
    fn transform_errors_kept_literal_with_warning() {
        for (body, needle) in [
            // Missing trailing slash/flags segment.
            ("${TM_FILENAME/(.*)/$1}", "malformed transform"),
            ("${TM_FILENAME/(.*)}", "malformed transform"),
            // Extra segment.
            ("${TM_FILENAME/a/b/c/d}", "malformed transform"),
            // Unknown flag, bad regex, bad case modifier.
            ("${TM_FILENAME/a/b/y}", "flag 'y'"),
            ("${TM_FILENAME/(a/$1/}", "unclosed group"),
            ("${TM_FILENAME/(.*)/${1:/shout}/}", "case modifier"),
            ("${1/(a\\1)/$1/}", "backreference"),
        ] {
            let e = expand(body, &SnippetContext::new());
            assert_eq!(e.text, body, "{body}");
            assert_eq!(e.warnings.len(), 1, "{body}: {:?}", e.warnings);
            assert!(e.warnings[0].contains(needle), "{body}: {}", e.warnings[0]);
        }
    }

    #[test]
    fn deeply_nested_defaults_do_not_overflow() {
        let mut body = String::from("x");
        for _ in 0..200 {
            body = format!("${{1:{body}}}");
        }
        let e = expand(&body, &SnippetContext::new());
        assert!(!e.warnings.is_empty());
    }

    #[test]
    fn expand_into_document_and_tab_through() {
        let mut d = Document::from_path(PathBuf::from("main.rs"), "fn main() {\n    \n}\n".into());
        let at = d.offset_of(1, 4);
        d.move_to(at, false);
        let snip = by_prefix(Language::Rust, "for").unwrap();
        let mut session = d.expand_snippet(&snip);
        assert!(d.text.contains("for item in iter {"));
        assert_eq!(d.selected_text(), "item");
        assert!(session.advance(&mut d));
        assert_eq!(d.selected_text(), "iter");
        assert!(session.advance(&mut d)); // $0
        assert_eq!(d.selected_text(), "");
        assert!(!session.advance(&mut d)); // finished
        assert!(session.retreat(&mut d));
        // One undo removes the whole expansion.
        assert!(d.undo());
        assert_eq!(d.text, "fn main() {\n    \n}\n");
    }

    #[test]
    fn builtin_library_and_completion() {
        assert!(by_prefix(Language::Rust, "impl").is_some());
        assert!(by_prefix(Language::Python, "ifmain").is_some());
        assert!(by_prefix(Language::Plain, "todo").is_some());
        let c = completions(Language::Rust, "f");
        assert!(c.iter().any(|s| s.prefix == "fn"));
        assert!(c.iter().any(|s| s.prefix == "for"));
        // Every builtin body expands without warnings.
        for lang in [
            Language::Rust,
            Language::Python,
            Language::JavaScript,
            Language::Markdown,
            Language::Shell,
            Language::Go,
        ] {
            for s in builtin_snippets(lang) {
                let e = expand(s.body, &SnippetContext::new());
                assert!(
                    e.warnings.is_empty(),
                    "{} {}: {:?}",
                    lang.name(),
                    s.prefix,
                    e.warnings
                );
            }
        }
    }
}
