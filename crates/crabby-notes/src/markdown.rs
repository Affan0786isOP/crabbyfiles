//! Markdown subset parser: source text -> structured blocks.
//!
//! Supported blocks: ATX headings (`#`..`######`), paragraphs,
//! bullet / ordered / checkbox list items (with indent depth),
//! fenced code, block quotes and horizontal rules. Supported
//! inline spans: `**bold**`, `*italic*` / `_italic_`, `` `code` ``,
//! `~~strike~~`, `[label](url)` and wiki links `[[Title]]` /
//! `[[Title|alias]]` (link target `note:Title`). Anything unrecognised degrades
//! to literal paragraph text, so no user content is ever dropped.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: Option<String>,
}

impl Span {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading {
        level: u8,
        spans: Vec<Span>,
    },
    Paragraph {
        spans: Vec<Span>,
    },
    Bullet {
        depth: usize,
        spans: Vec<Span>,
    },
    Ordered {
        depth: usize,
        number: u64,
        spans: Vec<Span>,
    },
    Checkbox {
        depth: usize,
        checked: bool,
        /// 0-based index among checkboxes in the document; the GUI
        /// and `Store::toggle_checkbox` address items by this.
        index: usize,
        spans: Vec<Span>,
    },
    Code {
        language: String,
        text: String,
    },
    Quote {
        spans: Vec<Span>,
    },
    Rule,
}

impl Block {
    /// Plain text of the block (markup stripped).
    pub fn plain_text(&self) -> String {
        fn join(spans: &[Span]) -> String {
            spans.iter().map(|s| s.text.as_str()).collect()
        }
        match self {
            Block::Heading { spans, .. }
            | Block::Paragraph { spans }
            | Block::Bullet { spans, .. }
            | Block::Ordered { spans, .. }
            | Block::Checkbox { spans, .. }
            | Block::Quote { spans } => join(spans),
            Block::Code { text, .. } => text.clone(),
            Block::Rule => String::new(),
        }
    }
}

/// Parse inline markup into spans. Delimiters without a closing
/// partner stay literal.
pub fn parse_inline(src: &str) -> Vec<Span> {
    let chars: Vec<char> = src.chars().collect();
    let mut spans: Vec<Span> = Vec::new();
    let mut buf = String::new();
    let mut i = 0usize;

    let flush = |spans: &mut Vec<Span>, buf: &mut String| {
        if !buf.is_empty() {
            spans.push(Span::plain(std::mem::take(buf)));
        }
    };
    // Find `delim` starting at or after `from`; returns its index.
    let find = |from: usize, delim: &[char]| -> Option<usize> {
        if delim.is_empty() || from + delim.len() > chars.len() {
            return None;
        }
        (from..=chars.len() - delim.len()).find(|&j| chars[j..j + delim.len()] == *delim)
    };
    let slice = |a: usize, b: usize| -> String { chars[a..b].iter().collect() };

    while i < chars.len() {
        let c = chars[i];
        // `code`
        if c == '`' {
            if let Some(end) = find(i + 1, &['`']) {
                if end > i + 1 {
                    flush(&mut spans, &mut buf);
                    spans.push(Span {
                        text: slice(i + 1, end),
                        code: true,
                        ..Span::default()
                    });
                    i = end + 1;
                    continue;
                }
            }
        }
        // **bold** / ~~strike~~
        if (c == '*' || c == '~') && chars.get(i + 1) == Some(&c) {
            if let Some(end) = find(i + 2, &[c, c]) {
                if end > i + 2 {
                    flush(&mut spans, &mut buf);
                    // Bold content may itself carry italic/code spans.
                    for mut inner in parse_inline(&slice(i + 2, end)) {
                        if c == '*' {
                            inner.bold = true;
                        } else {
                            inner.strike = true;
                        }
                        spans.push(inner);
                    }
                    i = end + 2;
                    continue;
                }
            }
        }
        // *italic* / _italic_
        if c == '*' || c == '_' {
            if let Some(end) = find(i + 1, &[c]) {
                if end > i + 1 {
                    flush(&mut spans, &mut buf);
                    for mut inner in parse_inline(&slice(i + 1, end)) {
                        inner.italic = true;
                        spans.push(inner);
                    }
                    i = end + 1;
                    continue;
                }
            }
        }
        // [[Title]] / [[Title|alias]] / [[Title#Heading]]
        if c == '[' && chars.get(i + 1) == Some(&'[') {
            if let Some(end) = find(i + 2, &[']', ']']) {
                if end > i + 2 {
                    let inner = slice(i + 2, end);
                    let (target_part, alias) = match inner.split_once('|') {
                        Some((t, a)) => (t, Some(a.trim().to_string())),
                        None => (inner.as_str(), None),
                    };
                    let target = target_part
                        .split('#')
                        .next()
                        .unwrap_or(target_part)
                        .trim()
                        .to_string();
                    if !target.is_empty() {
                        flush(&mut spans, &mut buf);
                        spans.push(Span {
                            text: alias
                                .filter(|a| !a.is_empty())
                                .unwrap_or_else(|| target.clone()),
                            link: Some(format!("note:{target}")),
                            ..Span::default()
                        });
                        i = end + 2;
                        continue;
                    }
                }
            }
        }
        // [label](url)
        if c == '[' {
            if let Some(close) = find(i + 1, &[']']) {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = find(close + 2, &[')']) {
                        flush(&mut spans, &mut buf);
                        spans.push(Span {
                            text: slice(i + 1, close),
                            link: Some(slice(close + 2, end)),
                            ..Span::default()
                        });
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        buf.push(c);
        i += 1;
    }
    flush(&mut spans, &mut buf);
    if spans.is_empty() {
        spans.push(Span::plain(""));
    }
    spans
}

fn indent_depth(line: &str) -> (usize, &str) {
    let mut spaces = 0usize;
    for ch in line.chars() {
        match ch {
            ' ' => spaces += 1,
            '\t' => spaces += 2,
            _ => break,
        }
    }
    let trimmed = line.trim_start_matches([' ', '\t']);
    ((spaces / 2).min(6), trimmed)
}

/// Parse a whole note body into blocks. Consecutive non-blank
/// plain lines merge into one paragraph; blank lines separate.
pub fn parse_markdown(src: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut checkbox_index = 0usize;
    let mut lines = src.lines().peekable();

    macro_rules! flush_para {
        () => {
            if !paragraph.is_empty() {
                let text = paragraph.join(" ");
                paragraph.clear();
                blocks.push(Block::Paragraph {
                    spans: parse_inline(text.trim()),
                });
            }
        };
    }

    while let Some(raw) = lines.next() {
        let line = raw.trim_end();
        let trimmed = line.trim();

        if trimmed.is_empty() {
            flush_para!();
            continue;
        }
        // Fenced code.
        if let Some(rest) = trimmed.strip_prefix("```") {
            flush_para!();
            let language = rest.trim().to_string();
            let mut code: Vec<String> = Vec::new();
            for inner in lines.by_ref() {
                if inner.trim().starts_with("```") {
                    break;
                }
                code.push(inner.to_string());
            }
            blocks.push(Block::Code {
                language,
                text: code.join("\n"),
            });
            continue;
        }
        // Heading.
        let hashes = trimmed.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(char::is_whitespace) {
            flush_para!();
            blocks.push(Block::Heading {
                level: hashes as u8,
                spans: parse_inline(trimmed[hashes..].trim()),
            });
            continue;
        }
        // Rule: ---, ***, ___ (3+ of the same char).
        if trimmed.len() >= 3
            && trimmed
                .chars()
                .all(|c| c == trimmed.chars().next().unwrap())
            && matches!(trimmed.chars().next(), Some('-' | '*' | '_'))
        {
            flush_para!();
            blocks.push(Block::Rule);
            continue;
        }
        // Quote.
        if let Some(rest) = trimmed.strip_prefix('>') {
            flush_para!();
            blocks.push(Block::Quote {
                spans: parse_inline(rest.trim()),
            });
            continue;
        }
        let (depth, item) = indent_depth(line);
        // Checkbox: - [ ] / - [x] (also * and + bullets).
        let bullet_rest = ["- ", "* ", "+ "].iter().find_map(|p| item.strip_prefix(p));
        if let Some(rest) = bullet_rest {
            flush_para!();
            let rest = rest.trim_start();
            let checkbox = if let Some(r) = rest.strip_prefix("[ ]") {
                Some((false, r))
            } else if let Some(r) = rest
                .strip_prefix("[x]")
                .or_else(|| rest.strip_prefix("[X]"))
            {
                Some((true, r))
            } else {
                None
            };
            if let Some((checked, text)) = checkbox {
                blocks.push(Block::Checkbox {
                    depth,
                    checked,
                    index: checkbox_index,
                    spans: parse_inline(text.trim()),
                });
                checkbox_index += 1;
            } else {
                blocks.push(Block::Bullet {
                    depth,
                    spans: parse_inline(rest),
                });
            }
            continue;
        }
        // Ordered: "1. text" / "2) text".
        let digits: String = item.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let after = &item[digits.len()..];
            if let Some(rest) = after
                .strip_prefix(". ")
                .or_else(|| after.strip_prefix(") "))
            {
                flush_para!();
                blocks.push(Block::Ordered {
                    depth,
                    number: digits.parse().unwrap_or(1),
                    spans: parse_inline(rest.trim()),
                });
                continue;
            }
        }
        paragraph.push(trimmed.to_string());
    }
    flush_para!();
    blocks
}

/// All checkbox states in document order.
pub fn checklist(src: &str) -> Vec<bool> {
    parse_markdown(src)
        .iter()
        .filter_map(|b| match b {
            Block::Checkbox { checked, .. } => Some(*checked),
            _ => None,
        })
        .collect()
}

/// Flip the `index`-th checkbox in the markdown source, preserving
/// the rest of the line byte-for-byte. Returns `None` when there is
/// no such checkbox.
pub fn toggle_checkbox_in_source(src: &str, index: usize) -> Option<String> {
    let mut seen = 0usize;
    let mut out: Vec<String> = Vec::new();
    let mut done = false;
    for line in src.lines() {
        if !done {
            let (_, item) = indent_depth(line);
            let is_box = [
                "- [ ]", "- [x]", "- [X]", "* [ ]", "* [x]", "* [X]", "+ [ ]", "+ [x]", "+ [X]",
            ]
            .iter()
            .any(|p| item.starts_with(p));
            if is_box {
                if seen == index {
                    // Flip the mark inside the first [ ]/[x] pair.
                    let pos = line.find('[')?;
                    let mark = line[pos + 1..].chars().next()?;
                    let flipped = if mark == ' ' { 'x' } else { ' ' };
                    let mut new_line = line.to_string();
                    new_line
                        .replace_range(pos + 1..pos + 1 + mark.len_utf8(), &flipped.to_string());
                    out.push(new_line);
                    done = true;
                    continue;
                }
                seen += 1;
            }
        }
        out.push(line.to_string());
    }
    if done {
        let mut joined = out.join("\n");
        if src.ends_with('\n') {
            joined.push('\n');
        }
        Some(joined)
    } else {
        None
    }
}

/// Plain-text rendering of a note body (search, excerpts, counts).
pub fn plain_text(src: &str) -> String {
    parse_markdown(src)
        .iter()
        .map(|b| b.plain_text())
        .filter(|t| !t.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn word_count(src: &str) -> usize {
    plain_text(src).split_whitespace().count()
}

/// First non-heading text, trimmed to `max_chars` with an ellipsis.
pub fn excerpt(src: &str, max_chars: usize) -> String {
    let text = parse_markdown(src)
        .iter()
        .filter(|b| !matches!(b, Block::Heading { .. } | Block::Rule))
        .map(|b| b.plain_text())
        .find(|t| !t.trim().is_empty())
        .unwrap_or_default();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max_chars {
        return text;
    }
    let cut: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wiki_links_render_as_note_links() {
        let spans = parse_inline("See [[Beta]] and [[Beta|the beta note]] plus [[Beta#Setup]].");
        let links: Vec<(&str, &str)> = spans
            .iter()
            .filter_map(|s| s.link.as_deref().map(|l| (s.text.as_str(), l)))
            .collect();
        assert_eq!(
            links,
            vec![
                ("Beta", "note:Beta"),
                ("the beta note", "note:Beta"),
                ("Beta", "note:Beta"),
            ]
        );
        // Unterminated stays literal; code span stays code.
        assert!(parse_inline("[[open").iter().all(|s| s.link.is_none()));
        assert!(parse_inline("`[[Beta]]`")[0].code);
    }

    #[test]
    fn headings_lists_and_checkboxes() {
        let blocks = parse_markdown(
            "# Title\n\nIntro line\nsecond line\n\n- one\n  - nested\n- [ ] todo\n- [x] done\n1. first\n2) second\n",
        );
        assert!(matches!(blocks[0], Block::Heading { level: 1, .. }));
        assert_eq!(blocks[1].plain_text(), "Intro line second line");
        assert!(matches!(blocks[2], Block::Bullet { depth: 0, .. }));
        assert!(matches!(blocks[3], Block::Bullet { depth: 1, .. }));
        assert!(matches!(
            blocks[4],
            Block::Checkbox {
                checked: false,
                index: 0,
                ..
            }
        ));
        assert!(matches!(
            blocks[5],
            Block::Checkbox {
                checked: true,
                index: 1,
                ..
            }
        ));
        assert!(matches!(blocks[6], Block::Ordered { number: 1, .. }));
        assert!(matches!(blocks[7], Block::Ordered { number: 2, .. }));
    }

    #[test]
    fn code_quote_rule_and_unclosed_fence() {
        let blocks = parse_markdown("> wise words\n\n---\n\n```rust\nfn main() {}\n");
        assert!(matches!(blocks[0], Block::Quote { .. }));
        assert_eq!(blocks[1], Block::Rule);
        assert_eq!(
            blocks[2],
            Block::Code {
                language: "rust".into(),
                text: "fn main() {}".into()
            }
        );
    }

    #[test]
    fn inline_spans() {
        let spans = parse_inline("a **bold** and `code` [site](https://example.com) ~~old~~ *it*");
        let find = |t: &str| spans.iter().find(|s| s.text == t).unwrap().clone();
        assert!(find("bold").bold);
        assert!(find("code").code);
        assert_eq!(find("site").link.as_deref(), Some("https://example.com"));
        assert!(find("old").strike);
        assert!(find("it").italic);
        // Unclosed delimiters stay literal, nothing is dropped.
        assert_eq!(
            parse_inline("a ** b")
                .iter()
                .map(|s| s.text.as_str())
                .collect::<String>(),
            "a ** b"
        );
    }

    #[test]
    fn toggle_checkbox_roundtrip() {
        let src = "# T\n\n- [ ] a\n- [x] b\ntext [ ] not a box\n";
        assert_eq!(checklist(src), vec![false, true]);
        let flipped = toggle_checkbox_in_source(src, 0).unwrap();
        assert!(flipped.contains("- [x] a"));
        assert_eq!(checklist(&flipped), vec![true, true]);
        let back = toggle_checkbox_in_source(&flipped, 1).unwrap();
        assert!(back.contains("- [ ] b"));
        assert!(toggle_checkbox_in_source(src, 9).is_none());
        assert!(toggle_checkbox_in_source("no boxes", 0).is_none());
    }

    #[test]
    fn excerpt_and_word_count() {
        let src = "# Head\n\nFirst **real** paragraph here.\n\n- item\n";
        assert_eq!(excerpt(src, 100), "First real paragraph here.");
        assert!(excerpt(src, 10).ends_with('…'));
        assert_eq!(word_count(src), 6); // Head First real paragraph here. item
    }
}
