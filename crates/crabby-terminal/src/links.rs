//! Link detection in terminal output: URLs, file paths with
//! line/column (compiler errors), and e-mail addresses, plus
//! OSC 8 explicit hyperlinks.
//!
//! Pure scanning over one rendered line (cell columns, like
//! `search.rs`), so it is unit-tested without a PTY. Honest scope:
//! single-line links only — a URL wrapped across rows is detected
//! as its first row's fragment (the grid does not track soft-wrap
//! joins here; OSC 8 links from the program are exact).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkKind {
    Url,
    /// Local path, optionally with :line[:col] (rustc/gcc style).
    FilePath,
    Email,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// Cell column where the link starts.
    pub col: usize,
    /// Length in cells.
    pub len: usize,
    pub kind: LinkKind,
    /// The target: URL as-is, path without the :line:col suffix,
    /// or the e-mail address.
    pub target: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

const URL_SCHEMES: &[&str] = &[
    "https://", "http://", "ftp://", "file://", "ssh://", "git://",
];

/// Characters that can appear inside a URL/path token. Trailing
/// sentence punctuation is trimmed separately.
fn is_token_char(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(
            c,
            '-' | '.'
                | '_'
                | '~'
                | ':'
                | '/'
                | '?'
                | '#'
                | '@'
                | '!'
                | '$'
                | '&'
                | '\''
                | '('
                | ')'
                | '*'
                | '+'
                | ','
                | ';'
                | '='
                | '%'
                | '\\'
        )
}

/// Trim trailing punctuation that belongs to the sentence, not the
/// link: `see https://x.dev/a.` / `(https://x.dev/a)` / quoted.
fn trim_token(token: &str) -> &str {
    let mut t = token;
    loop {
        let Some(last) = t.chars().last() else { break };
        let strip = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' => true,
            // Unbalanced closing bracket belongs to the prose.
            ')' => t.matches('(').count() < t.matches(')').count(),
            ']' => t.matches('[').count() < t.matches(']').count(),
            _ => false,
        };
        if !strip {
            break;
        }
        t = &t[..t.len() - last.len_utf8()];
    }
    t
}

/// All links in one rendered line, left to right, non-overlapping.
pub fn find_links(line: &str) -> Vec<Link> {
    let chars: Vec<char> = line.chars().collect();
    let mut out: Vec<Link> = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        // Token start: previous char is a boundary.
        let boundary = i == 0 || !is_token_char(chars[i - 1]);
        if boundary && is_token_char(chars[i]) {
            let mut j = i;
            while j < chars.len() && is_token_char(chars[j]) {
                j += 1;
            }
            let raw: String = chars[i..j].iter().collect();
            // Leading brackets/quotes belong to the prose:
            // `(https://x.dev)` / `'src/main.rs:1'`.
            let lead = raw
                .chars()
                .take_while(|c| matches!(c, '(' | '[' | '{' | '\'' | '"'))
                .count();
            let token = trim_token(
                &raw[raw
                    .char_indices()
                    .nth(lead)
                    .map(|(i, _)| i)
                    .unwrap_or(raw.len())..],
            );
            if let Some(link) = classify(i + lead, token) {
                i += link.len;
                out.push(link);
                continue;
            }
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

fn classify(col: usize, token: &str) -> Option<Link> {
    if token.len() < 4 {
        return None;
    }
    let lower = token.to_ascii_lowercase();
    // URL (explicit scheme, or bare www.)
    if URL_SCHEMES.iter().any(|s| lower.starts_with(s)) {
        let after_scheme = token.split("://").nth(1).unwrap_or("");
        if after_scheme.is_empty() || !after_scheme.contains(|c: char| c.is_alphanumeric()) {
            return None;
        }
        return Some(Link {
            col,
            len: token.chars().count(),
            kind: LinkKind::Url,
            target: token.to_string(),
            line: None,
            column: None,
        });
    }
    if lower.starts_with("www.") && token[4..].contains('.') {
        return Some(Link {
            col,
            len: token.chars().count(),
            kind: LinkKind::Url,
            target: format!("https://{token}"),
            line: None,
            column: None,
        });
    }
    // E-mail: one @, dotted domain, no slash.
    if token.matches('@').count() == 1 && !token.contains('/') && !token.contains('\\') {
        let (user, domain) = token.split_once('@').unwrap();
        if !user.is_empty()
            && domain.contains('.')
            && domain
                .rsplit('.')
                .next()
                .is_some_and(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_alphabetic()))
        {
            return Some(Link {
                col,
                len: token.chars().count(),
                kind: LinkKind::Email,
                target: token.to_string(),
                line: None,
                column: None,
            });
        }
    }
    // File path: absolute, ~/…, ./…, ../…, Windows drive, or a
    // relative path containing a slash and a file extension, each
    // optionally suffixed with :line[:col].
    let (path, line_no, column) = split_line_col(token);
    if is_path(path) {
        return Some(Link {
            col,
            len: token.chars().count(),
            kind: LinkKind::FilePath,
            target: path.to_string(),
            line: line_no,
            column,
        });
    }
    None
}

/// Split `path:line:col` / `path:line` suffixes. A Windows drive
/// colon (`C:\…`) is not a line suffix.
fn split_line_col(token: &str) -> (&str, Option<usize>, Option<usize>) {
    let mut parts: Vec<&str> = token.rsplitn(3, ':').collect();
    parts.reverse();
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match parts.len() {
        3 if numeric(parts[1]) && numeric(parts[2]) && !parts[0].is_empty() => (
            // Rejoin: the path itself may contain the first colon
            // only via rsplitn(3) semantics when there were >2.
            &token[..token.len() - parts[1].len() - parts[2].len() - 2],
            parts[1].parse().ok(),
            parts[2].parse().ok(),
        ),
        _ => {
            if let Some((path, tail)) = token.rsplit_once(':') {
                if numeric(tail) && !path.is_empty() && path.len() > 1 {
                    return (path, tail.parse().ok(), None);
                }
            }
            (token, None, None)
        }
    }
}

fn is_path(path: &str) -> bool {
    if path.len() < 3 {
        return false;
    }
    // Windows drive: C:\… or C:/…
    let b = path.as_bytes();
    if b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
    {
        return true;
    }
    if path.starts_with('/')
        || path.starts_with("~/")
        || path.starts_with("./")
        || path.starts_with("../")
    {
        // Avoid matching lone slashes / flag-like fragments: need
        // at least one more path-ish character beyond the prefix.
        return path.chars().filter(|c| c.is_alphanumeric()).count() >= 2;
    }
    // Relative path with a directory and an extension: src/main.rs
    if path.contains('/') {
        let last = path.rsplit('/').next().unwrap_or("");
        if let Some((stem, ext)) = last.rsplit_once('.') {
            return !stem.is_empty()
                && (1..=10).contains(&ext.len())
                && ext.chars().all(|c| c.is_alphanumeric());
        }
    }
    false
}

/// The link under cell column `col`, if any.
pub fn link_at(links: &[Link], col: usize) -> Option<&Link> {
    links.iter().find(|l| col >= l.col && col < l.col + l.len)
}

// ------------------------------------------------------------------
// OSC 8 explicit hyperlinks: ESC ] 8 ; params ; URI ST … ESC ] 8 ; ; ST
// ------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Osc8 {
    pub params: String,
    /// Empty URI closes the current hyperlink.
    pub uri: String,
}

impl Osc8 {
    pub fn is_close(&self) -> bool {
        self.uri.is_empty()
    }
    /// `id=` parameter, used by programs to join wrapped links.
    pub fn id(&self) -> Option<&str> {
        self.params.split(':').find_map(|kv| kv.strip_prefix("id="))
    }
}

/// Parse the payload after `ESC ]` (without terminator): returns
/// Some for `8;params;uri`. Other OSC payloads return None.
pub fn parse_osc8(payload: &str) -> Option<Osc8> {
    let rest = payload.strip_prefix("8;")?;
    let (params, uri) = rest.split_once(';')?;
    Some(Osc8 {
        params: params.to_string(),
        uri: uri.to_string(),
    })
}

/// Whether a URI is safe to hand to the OS opener from a terminal
/// click. Programs can emit OSC 8 with any URI; only web/mail and
/// file schemes are openable — `javascript:`, custom app schemes
/// and friends are refused (same stance as Windows Terminal).
pub fn is_openable_uri(uri: &str) -> bool {
    let lower = uri.to_ascii_lowercase();
    ["https://", "http://", "mailto:", "file://"]
        .iter()
        .any(|s| lower.starts_with(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_with_sentence_punctuation() {
        let links = find_links("see https://crabbyfiles.com/docs, or (http://x.dev/a_(b)).");
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].target, "https://crabbyfiles.com/docs");
        assert_eq!(links[0].col, 4);
        assert_eq!(links[1].target, "http://x.dev/a_(b)");
        let links = find_links("visit www.example.com today");
        assert_eq!(links[0].target, "https://www.example.com");
        assert!(find_links("no links here, just words.").is_empty());
        assert!(find_links("https:// alone").is_empty());
    }

    #[test]
    fn compiler_paths_with_line_col() {
        let links = find_links("error at crates/app/src/main.rs:142:9: mismatched types");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, LinkKind::FilePath);
        assert_eq!(links[0].target, "crates/app/src/main.rs");
        assert_eq!(links[0].line, Some(142));
        assert_eq!(links[0].column, Some(9));

        let links = find_links(r"  at C:\Users\roshan\project\main.rs:7");
        assert_eq!(links[0].target, r"C:\Users\roshan\project\main.rs");
        assert_eq!(links[0].line, Some(7));

        let links = find_links("opened /home/roshan/notes.md and ~/todo.txt");
        assert_eq!(links.len(), 2);
        assert_eq!(links[1].target, "~/todo.txt");

        // Not paths: flags, ratios, versions, plain words with dots.
        assert!(find_links("ratio 16/9 version 1.2.3 file.txt").is_empty());
    }

    #[test]
    fn emails_and_link_at() {
        let line = "mail hello@crabbyfiles.com please";
        let links = find_links(line);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, LinkKind::Email);
        assert_eq!(link_at(&links, 6).unwrap().target, "hello@crabbyfiles.com");
        assert!(link_at(&links, 0).is_none());
        assert!(link_at(&links, 40).is_none());
        // git ssh remote is not an e-mail (contains slash after @… actually colon form)
        assert!(find_links("user@localhost").is_empty());
    }

    #[test]
    fn osc8_parse_and_safety() {
        let o = parse_osc8("8;id=42;https://example.com").unwrap();
        assert_eq!(o.uri, "https://example.com");
        assert_eq!(o.id(), Some("42"));
        assert!(!o.is_close());
        let close = parse_osc8("8;;").unwrap();
        assert!(close.is_close());
        assert!(parse_osc8("0;window title").is_none());
        assert!(is_openable_uri("https://example.com"));
        assert!(is_openable_uri("mailto:a@b.dev"));
        assert!(!is_openable_uri("javascript:alert(1)"));
        assert!(!is_openable_uri("ms-msdt:/id"));
    }
}
