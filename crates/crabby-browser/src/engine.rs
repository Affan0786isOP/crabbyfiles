//! Crabby's minimal pure-Rust web engine slice (P2).
//!
//! Real today, deliberately small and labeled as such in the UI:
//!
//! * Fetch: `file://`, `data:text/html|text/plain`, `http://`
//!   (own HTTP/1.1 client, redirects, chunked bodies) and
//!   `https://` over the existing foundation TLS 1.3 client
//!   (system roots, hostname verification, no downgrade).
//! * HTML: tokenizer + DOM tree with entity decoding, void and
//!   raw-text elements, implied end tags (`p`/`li`/`tr`/`td`...),
//!   and mismatched-tag recovery. Not the full HTML5 tree
//!   construction algorithm.
//! * CSS: `<style>` + inline `style=`, selectors `tag`, `.class`,
//!   `#id`, `tag.class`, descendant and comma groups; cascade by
//!   specificity then order; inherited text properties; box model
//!   (margin/padding/width/max-width/border/background), block
//!   layout and inline flow with word wrap, lists, tables
//!   (equal-width columns), `pre`, headings, links.
//! * Links resolve against the document base and are hit-testable.
//! * Reader fallback extracts paragraphs from the parsed DOM.
//!
//! External stylesheets and scripts are fetched as subresources
//! ([`Document::load_external_stylesheets`], [`fetch_subresource`])
//! and `gzip`/`deflate` content-encoding is decoded by the own
//! inflate in [`crate::gzip`]. JavaScript runs in the own subset
//! interpreter in [`crate::js`].
//!
//! Cookies and the HTTP cache live in [`crate::netstate`] and are
//! wired into fetch: `Set-Cookie` is stored (including on
//! redirects), matching cookies are sent, fresh cache entries are
//! served without a network round trip and stale ones revalidate
//! with ETag/Last-Modified. Forms ([`crate::forms`]) submit real
//! GET/POST requests through the same path.
//!
//! Honest limits (surfaced in `Document::notes`, shown in the UI):
//! images/fonts are not fetched, no flex/grid/floats/positioning,
//! synchronous fetch, form controls are modeled but not yet
//! rendered as editable widgets by the shell.
//! Nothing here uses a webview, C library, or external crate.

use std::fmt;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use crate::url::parse_absolute;

pub const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_REDIRECTS: usize = 5;
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(12);

// ------------------------------------------------------------------ color

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CssColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl CssColor {
    pub const BLACK: CssColor = CssColor::rgb(0, 0, 0);
    pub const WHITE: CssColor = CssColor::rgb(255, 255, 255);
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        CssColor { r, g, b, a: 255 }
    }
    pub fn parse(s: &str) -> Option<CssColor> {
        let s = s.trim().to_ascii_lowercase();
        if s == "transparent" {
            return Some(CssColor {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            });
        }
        if let Some(hex) = s.strip_prefix('#') {
            let v = |a: u8, b: u8| -> Option<u8> {
                u8::from_str_radix(std::str::from_utf8(&[a, b]).ok()?, 16).ok()
            };
            let h = hex.as_bytes();
            return match h.len() {
                3 => Some(CssColor::rgb(
                    v(h[0], h[0])?,
                    v(h[1], h[1])?,
                    v(h[2], h[2])?,
                )),
                4 => Some(CssColor {
                    r: v(h[0], h[0])?,
                    g: v(h[1], h[1])?,
                    b: v(h[2], h[2])?,
                    a: v(h[3], h[3])?,
                }),
                6 => Some(CssColor::rgb(
                    v(h[0], h[1])?,
                    v(h[2], h[3])?,
                    v(h[4], h[5])?,
                )),
                8 => Some(CssColor {
                    r: v(h[0], h[1])?,
                    g: v(h[2], h[3])?,
                    b: v(h[4], h[5])?,
                    a: v(h[6], h[7])?,
                }),
                _ => None,
            };
        }
        if let Some(inner) = s
            .strip_prefix("rgb(")
            .or_else(|| s.strip_prefix("rgba("))
            .and_then(|x| x.strip_suffix(')'))
        {
            let parts: Vec<&str> = inner.split([',', '/']).map(|p| p.trim()).collect();
            if parts.len() < 3 {
                return None;
            }
            let chan = |p: &str| -> Option<u8> {
                if let Some(pct) = p.strip_suffix('%') {
                    Some((pct.parse::<f32>().ok()? * 2.55).round().clamp(0.0, 255.0) as u8)
                } else {
                    Some(p.parse::<f32>().ok()?.round().clamp(0.0, 255.0) as u8)
                }
            };
            let a = if parts.len() > 3 {
                let p = parts[3];
                if let Some(pct) = p.strip_suffix('%') {
                    (pct.parse::<f32>().ok()? * 2.55).round().clamp(0.0, 255.0) as u8
                } else {
                    (p.parse::<f32>().ok()? * 255.0).round().clamp(0.0, 255.0) as u8
                }
            } else {
                255
            };
            return Some(CssColor {
                r: chan(parts[0])?,
                g: chan(parts[1])?,
                b: chan(parts[2])?,
                a,
            });
        }
        Some(match s.as_str() {
            "black" => CssColor::rgb(0, 0, 0),
            "white" => CssColor::rgb(255, 255, 255),
            "red" => CssColor::rgb(255, 0, 0),
            "green" => CssColor::rgb(0, 128, 0),
            "blue" => CssColor::rgb(0, 0, 255),
            "navy" => CssColor::rgb(0, 0, 128),
            "teal" => CssColor::rgb(0, 128, 128),
            "gray" | "grey" => CssColor::rgb(128, 128, 128),
            "silver" => CssColor::rgb(192, 192, 192),
            "maroon" => CssColor::rgb(128, 0, 0),
            "purple" => CssColor::rgb(128, 0, 128),
            "orange" => CssColor::rgb(255, 165, 0),
            "yellow" => CssColor::rgb(255, 255, 0),
            "lime" => CssColor::rgb(0, 255, 0),
            "aqua" | "cyan" => CssColor::rgb(0, 255, 255),
            "fuchsia" | "magenta" => CssColor::rgb(255, 0, 255),
            "olive" => CssColor::rgb(128, 128, 0),
            "brown" => CssColor::rgb(165, 42, 42),
            "pink" => CssColor::rgb(255, 192, 203),
            "gold" => CssColor::rgb(255, 215, 0),
            "coral" => CssColor::rgb(255, 127, 80),
            "salmon" => CssColor::rgb(250, 128, 114),
            "khaki" => CssColor::rgb(240, 230, 140),
            "beige" => CssColor::rgb(245, 245, 220),
            "ivory" => CssColor::rgb(255, 255, 240),
            "lavender" => CssColor::rgb(230, 230, 250),
            "skyblue" => CssColor::rgb(135, 206, 235),
            "steelblue" => CssColor::rgb(70, 130, 180),
            "seagreen" => CssColor::rgb(46, 139, 87),
            "darkblue" => CssColor::rgb(0, 0, 139),
            "darkgreen" => CssColor::rgb(0, 100, 0),
            "darkgray" | "darkgrey" => CssColor::rgb(169, 169, 169),
            "lightgray" | "lightgrey" => CssColor::rgb(211, 211, 211),
            "lightblue" => CssColor::rgb(173, 216, 230),
            "whitesmoke" => CssColor::rgb(245, 245, 245),
            "rebeccapurple" => CssColor::rgb(102, 51, 153),
            _ => return None,
        })
    }
}

// ------------------------------------------------------------------ DOM

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Element(Element),
    Text(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    pub fn has_class(&self, class: &str) -> bool {
        self.attr("class")
            .map(|c| c.split_whitespace().any(|x| x == class))
            .unwrap_or(false)
    }
    pub fn text_content(&self) -> String {
        let mut out = String::new();
        collect_text(self, &mut out);
        out
    }
    pub(crate) fn find_first<'a>(&'a self, tag: &str) -> Option<&'a Element> {
        if self.tag == tag {
            return Some(self);
        }
        for child in &self.children {
            if let Node::Element(el) = child {
                if let Some(found) = el.find_first(tag) {
                    return Some(found);
                }
            }
        }
        None
    }
    pub(crate) fn count_tag(&self, tag: &str) -> usize {
        let mut n = usize::from(self.tag == tag);
        for child in &self.children {
            if let Node::Element(el) = child {
                n += el.count_tag(tag);
            }
        }
        n
    }
}

fn collect_text(el: &Element, out: &mut String) {
    for child in &el.children {
        match child {
            Node::Text(t) => out.push_str(t),
            Node::Element(e) => {
                if !matches!(e.tag.as_str(), "script" | "style") {
                    collect_text(e, out);
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Document {
    pub root: Element,
    pub title: String,
    /// URL relative links resolve against (`<base href>` wins).
    pub base_url: String,
    pub source_url: String,
    pub stylesheets: Vec<StyleSheet>,
    /// Honest engine-limit notes for this page (scripts ignored...).
    pub notes: Vec<String>,
    pub script_count: usize,
    pub image_count: usize,
}

impl Document {
    pub fn body(&self) -> &Element {
        self.root.find_first("body").unwrap_or(&self.root)
    }
    pub fn plain_text(&self) -> String {
        collapse_ws(&self.body().text_content())
    }
    /// (link text, resolved URL) for every anchor with an href.
    pub fn links(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        collect_links(self.body(), &self.base_url, &mut out);
        out
    }
    /// Reader fallback: paragraphs from the DOM, chrome subtrees
    /// (nav/header/footer/aside/form) dropped.
    pub fn reader_paragraphs(&self) -> Vec<String> {
        let mut out = Vec::new();
        collect_reader(self, &[self.body()], &ComputedStyle::default(), &mut out);
        if out.is_empty() {
            let text = self.plain_text();
            if !text.is_empty() {
                out.push(text);
            }
        }
        out
    }
    /// Fetch `<link rel=stylesheet>` subresources and rebuild the
    /// stylesheet list in document order (external and `<style>`
    /// interleaved as authored). Caps: 16 sheets, 512 KiB each.
    /// Returns (loaded, failed). Call before running scripts.
    pub fn load_external_stylesheets(&mut self) -> (usize, usize) {
        enum SheetSource {
            Inline(String),
            External(String),
        }
        fn walk(el: &Element, base: &str, out: &mut Vec<SheetSource>) {
            if el.tag == "style" {
                out.push(SheetSource::Inline(el.text_content()));
            } else if el.tag == "link"
                && el
                    .attr("rel")
                    .map(|r| r.to_ascii_lowercase().contains("stylesheet"))
                    .unwrap_or(false)
            {
                if let Some(href) = el.attr("href") {
                    if let Some(url) = resolve_url(base, href) {
                        out.push(SheetSource::External(url));
                    }
                }
            }
            for child in &el.children {
                if let Node::Element(e) = child {
                    walk(e, base, out);
                }
            }
        }
        let mut sources = Vec::new();
        walk(&self.root.clone(), &self.base_url.clone(), &mut sources);
        if !sources
            .iter()
            .any(|s| matches!(s, SheetSource::External(_)))
        {
            return (0, 0);
        }
        let mut sheets = Vec::new();
        let (mut loaded, mut failed) = (0usize, 0usize);
        for source in sources {
            match source {
                SheetSource::Inline(css) => sheets.push(parse_css(&css)),
                SheetSource::External(url) => {
                    if loaded + failed >= 16 {
                        failed += 1;
                        continue;
                    }
                    match fetch_subresource_from(&url, &self.source_url.clone()) {
                        Ok(fetched) if fetched.body.len() <= 512 * 1024 => {
                            sheets.push(parse_css(&fetched.body));
                            loaded += 1;
                        }
                        _ => failed += 1,
                    }
                }
            }
        }
        self.stylesheets = sheets;
        self.notes
            .retain(|note| !note.contains("external stylesheet"));
        if loaded > 0 {
            self.notes
                .push(format!("{loaded} external stylesheet(s) loaded"));
        }
        if failed > 0 {
            self.notes.push(format!(
                "{failed} external stylesheet(s) could not be loaded"
            ));
        }
        (loaded, failed)
    }

    pub fn from_plain_text(text: &str, source_url: &str) -> Document {
        let html = format!(
            "<html><head><title>{}</title></head><body><pre>{}</pre></body></html>",
            escape_html(source_url),
            escape_html(text)
        );
        parse_html(&html, source_url)
    }
}

fn collect_links(el: &Element, base: &str, out: &mut Vec<(String, String)>) {
    if el.tag == "a" {
        if let Some(href) = el.attr("href") {
            if let Some(url) = resolve_url(base, href) {
                out.push((collapse_ws(&el.text_content()), url));
            }
        }
    }
    for child in &el.children {
        if let Node::Element(e) = child {
            collect_links(e, base, out);
        }
    }
}

fn collect_reader(
    doc: &Document,
    path: &[&Element],
    parent: &ComputedStyle,
    out: &mut Vec<String>,
) {
    let el = path.last().unwrap();
    let style = computed_style(doc, path, parent);
    if style.display == Display::None {
        return;
    }
    if matches!(
        el.tag.as_str(),
        "script" | "style" | "nav" | "header" | "footer" | "aside" | "form" | "noscript"
    ) {
        return;
    }
    if matches!(
        el.tag.as_str(),
        "p" | "h1" | "h2" | "h3" | "h4" | "li" | "blockquote" | "pre"
    ) {
        let text = collapse_ws(&el.text_content());
        if text.chars().count() >= 2 {
            out.push(text);
        }
        return;
    }
    for child in &el.children {
        if let Node::Element(e) = child {
            let mut child_path: Vec<&Element> = path.to_vec();
            child_path.push(e);
            collect_reader(doc, &child_path, &style, out);
        }
    }
}

pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Decode HTML entities: common named, decimal and hex numeric.
/// Unknown entities are left as typed.
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let Some(semi) = tail.find(';').filter(|&i| i <= 12) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let name = &tail[1..semi];
        let decoded: Option<String> =
            if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
                u32::from_str_radix(hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string())
            } else if let Some(dec) = name.strip_prefix('#') {
                dec.parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string())
            } else {
                Some(
                    match name {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" => "'",
                        "nbsp" => "\u{00a0}",
                        "copy" => "\u{00a9}",
                        "reg" => "\u{00ae}",
                        "trade" => "\u{2122}",
                        "hellip" => "\u{2026}",
                        "mdash" => "\u{2014}",
                        "ndash" => "\u{2013}",
                        "lsquo" => "\u{2018}",
                        "rsquo" => "\u{2019}",
                        "ldquo" => "\u{201c}",
                        "rdquo" => "\u{201d}",
                        "laquo" => "\u{00ab}",
                        "raquo" => "\u{00bb}",
                        "middot" => "\u{00b7}",
                        "bull" => "\u{2022}",
                        "deg" => "\u{00b0}",
                        "plusmn" => "\u{00b1}",
                        "times" => "\u{00d7}",
                        "divide" => "\u{00f7}",
                        "frac12" => "\u{00bd}",
                        "eacute" => "\u{00e9}",
                        "egrave" => "\u{00e8}",
                        "agrave" => "\u{00e0}",
                        "ccedil" => "\u{00e7}",
                        "uuml" => "\u{00fc}",
                        "ouml" => "\u{00f6}",
                        "auml" => "\u{00e4}",
                        "szlig" => "\u{00df}",
                        "euro" => "\u{20ac}",
                        "pound" => "\u{00a3}",
                        "yen" => "\u{00a5}",
                        "cent" => "\u{00a2}",
                        "sect" => "\u{00a7}",
                        "para" => "\u{00b6}",
                        "larr" => "\u{2190}",
                        "rarr" => "\u{2192}",
                        "uarr" => "\u{2191}",
                        "darr" => "\u{2193}",
                        "harr" => "\u{2194}",
                        "check" => "\u{2713}",
                        "cross" => "\u{2717}",
                        "star" => "\u{2605}",
                        _ => "",
                    }
                    .to_string(),
                )
                .filter(|v| !v.is_empty())
            };
        match decoded {
            Some(text) => {
                out.push_str(&text);
                rest = &tail[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

const VOID_TAGS: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
const RAW_TEXT_TAGS: [&str; 4] = ["script", "style", "title", "textarea"];

/// Opening `tag` implicitly closes an open element of these kinds.
fn implied_close(tag: &str) -> &'static [&'static str] {
    match tag {
        "p" | "div" | "section" | "article" | "main" | "header" | "footer" | "nav" | "aside"
        | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "table" | "blockquote"
        | "pre" | "form" | "hr" | "figure" => &["p"],
        "li" => &["li", "p"],
        "tr" => &["tr", "td", "th"],
        "td" | "th" => &["td", "th"],
        "dt" | "dd" => &["dt", "dd", "p"],
        "option" => &["option"],
        "body" => &["head"],
        _ => &[],
    }
}

/// Tokenize + build a DOM. Recovery: unmatched end tags are
/// ignored, an end tag closes everything opened inside it, EOF
/// closes the rest. Depth is capped so hostile markup cannot
/// blow the stack in later recursive walks.
pub fn parse_html(html: &str, source_url: &str) -> Document {
    const MAX_DEPTH: usize = 256;
    let bytes = html.as_bytes();
    let mut stack: Vec<Element> = vec![Element {
        tag: "#document".into(),
        attrs: Vec::new(),
        children: Vec::new(),
    }];
    let mut i = 0usize;
    let push_text = |stack: &mut Vec<Element>, raw: &str| {
        if raw.is_empty() {
            return;
        }
        let text = decode_entities(raw);
        if let Some(top) = stack.last_mut() {
            if let Some(Node::Text(prev)) = top.children.last_mut() {
                prev.push_str(&text);
            } else {
                top.children.push(Node::Text(text));
            }
        }
    };
    while i < bytes.len() {
        if bytes[i] != b'<' {
            let start = i;
            while i < bytes.len() && bytes[i] != b'<' {
                i += 1;
            }
            push_text(&mut stack, &html[start..i]);
            continue;
        }
        // Comment / doctype / processing instruction.
        if html[i..].starts_with("<!--") {
            i = html[i..]
                .find("-->")
                .map(|p| i + p + 3)
                .unwrap_or(bytes.len());
            continue;
        }
        if html[i..].starts_with("<!") || html[i..].starts_with("<?") {
            i = html[i..]
                .find('>')
                .map(|p| i + p + 1)
                .unwrap_or(bytes.len());
            continue;
        }
        // A '<' not starting a tag name is literal text.
        let next = bytes.get(i + 1).copied().unwrap_or(b' ');
        if !(next.is_ascii_alphabetic() || next == b'/') {
            push_text(&mut stack, "<");
            i += 1;
            continue;
        }
        let Some(gt) = find_tag_end(html, i) else {
            push_text(&mut stack, &html[i..]);
            break;
        };
        let inside = &html[i + 1..gt];
        i = gt + 1;
        if let Some(end_name) = inside.strip_prefix('/') {
            let name = end_name
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            // Close up to and including the matching open element.
            if let Some(pos) = stack.iter().rposition(|el| el.tag == name) {
                if pos > 0 {
                    while stack.len() > pos {
                        let done = stack.pop().unwrap();
                        stack.last_mut().unwrap().children.push(Node::Element(done));
                    }
                }
            }
            continue;
        }
        let self_closing = inside.trim_end().ends_with('/');
        let inside = inside.trim_end().strip_suffix('/').unwrap_or(inside);
        let (tag, attrs) = parse_tag(inside);
        if tag.is_empty() {
            continue;
        }
        for close in implied_close(&tag) {
            if stack.last().map(|el| el.tag.as_str()) == Some(close) {
                let done = stack.pop().unwrap();
                stack.last_mut().unwrap().children.push(Node::Element(done));
            }
        }
        let element = Element {
            tag: tag.clone(),
            attrs,
            children: Vec::new(),
        };
        if VOID_TAGS.contains(&tag.as_str()) || self_closing || stack.len() >= MAX_DEPTH {
            stack
                .last_mut()
                .unwrap()
                .children
                .push(Node::Element(element));
            continue;
        }
        if RAW_TEXT_TAGS.contains(&tag.as_str()) {
            let close = format!("</{tag}");
            let lower = html[i..].to_ascii_lowercase();
            let end = lower.find(&close).unwrap_or(bytes.len() - i);
            let raw = &html[i..i + end];
            let mut element = element;
            let text = if tag == "title" || tag == "textarea" {
                decode_entities(raw)
            } else {
                raw.to_string()
            };
            if !text.is_empty() {
                element.children.push(Node::Text(text));
            }
            stack
                .last_mut()
                .unwrap()
                .children
                .push(Node::Element(element));
            // Skip past the end tag.
            i += end;
            if i < bytes.len() {
                i = html[i..]
                    .find('>')
                    .map(|p| i + p + 1)
                    .unwrap_or(bytes.len());
            }
            continue;
        }
        stack.push(element);
    }
    while stack.len() > 1 {
        let done = stack.pop().unwrap();
        stack.last_mut().unwrap().children.push(Node::Element(done));
    }
    let root = stack.pop().unwrap();

    let title = root
        .find_first("title")
        .map(|t| collapse_ws(&t.text_content()))
        .unwrap_or_default();
    let base_url = root
        .find_first("base")
        .and_then(|b| b.attr("href"))
        .and_then(|href| resolve_url(source_url, href))
        .unwrap_or_else(|| source_url.to_string());
    let mut stylesheets = Vec::new();
    collect_styles(&root, &mut stylesheets);
    let script_count = root.count_tag("script");
    let image_count = root.count_tag("img");
    let external_css = count_external_css(&root);
    let mut notes = Vec::new();
    if script_count > 0 {
        notes.push(format!(
            "{script_count} script(s) present: not run yet (the JS subset runs on load)"
        ));
    }
    if external_css > 0 {
        notes.push(format!(
            "{external_css} external stylesheet(s) not fetched yet"
        ));
    }
    if image_count > 0 {
        notes.push(format!(
            "{image_count} image(s) shown as alt-text placeholders: images are not fetched yet"
        ));
    }
    if root.count_tag("form") > 0 {
        notes.push(
            "form controls are modeled for submission; editable form widgets are not rendered yet"
                .into(),
        );
    }
    Document {
        root,
        title,
        base_url,
        source_url: source_url.to_string(),
        stylesheets,
        notes,
        script_count,
        image_count,
    }
}

pub(crate) fn collect_styles(el: &Element, out: &mut Vec<StyleSheet>) {
    if el.tag == "style" {
        out.push(parse_css(&el.text_content()));
    }
    for child in &el.children {
        if let Node::Element(e) = child {
            collect_styles(e, out);
        }
    }
}

fn count_external_css(el: &Element) -> usize {
    let mut n = usize::from(
        el.tag == "link"
            && el
                .attr("rel")
                .map(|r| r.to_ascii_lowercase().contains("stylesheet"))
                .unwrap_or(false),
    );
    for child in &el.children {
        if let Node::Element(e) = child {
            n += count_external_css(e);
        }
    }
    n
}

/// Index of the '>' ending the tag at `start`, skipping quoted
/// attribute values.
fn find_tag_end(html: &str, start: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = start + 1;
    while i < bytes.len() {
        match (quote, bytes[i]) {
            (Some(q), b) if b == q => quote = None,
            (None, b'"' | b'\'') => quote = Some(bytes[i]),
            (None, b'>') => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

fn parse_tag(inside: &str) -> (String, Vec<(String, String)>) {
    let bytes = inside.as_bytes();
    let mut i = 0;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let tag = inside[..i].to_ascii_lowercase();
    let mut attrs: Vec<(String, String)> = Vec::new();
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let name = inside[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let value_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = inside[value_start..i].to_string();
                i = (i + 1).min(bytes.len());
            } else {
                let value_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                value = inside[value_start..i].to_string();
            }
        }
        if !name.is_empty() && !attrs.iter().any(|(k, _)| *k == name) {
            attrs.push((name, decode_entities(&value)));
        }
    }
    (tag, attrs)
}

// ------------------------------------------------------------------ CSS

#[derive(Clone, Debug, PartialEq)]
pub struct Selector {
    /// Descendant chain, outermost first. Each part may carry a
    /// tag, classes and/or an id.
    pub parts: Vec<SimpleSelector>,
    pub specificity: (u32, u32, u32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SimpleSelector {
    pub tag: Option<String>,
    pub classes: Vec<String>,
    pub id: Option<String>,
}

impl SimpleSelector {
    pub(crate) fn matches(&self, el: &Element) -> bool {
        if let Some(tag) = &self.tag {
            if tag != "*" && *tag != el.tag {
                return false;
            }
        }
        if let Some(id) = &self.id {
            if el.attr("id") != Some(id.as_str()) {
                return false;
            }
        }
        self.classes.iter().all(|c| el.has_class(c))
    }
}

impl Selector {
    pub(crate) fn matches(&self, path: &[&Element]) -> bool {
        // Last part must match the element itself; earlier parts
        // must match ancestors in order (descendant combinator).
        let Some((last, ancestors)) = self.parts.split_last() else {
            return false;
        };
        let Some(el) = path.last() else { return false };
        if !last.matches(el) {
            return false;
        }
        let mut idx = 0;
        for part in ancestors {
            let mut found = false;
            while idx + 1 < path.len() {
                idx += 1;
                if part.matches(path[idx - 1]) {
                    found = true;
                    break;
                }
            }
            if !found {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleSheet {
    pub rules: Vec<(Selector, Vec<(String, String)>)>,
}

pub fn parse_css(css: &str) -> StyleSheet {
    // Strip comments, then read `selectors { declarations }`.
    let mut cleaned = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        cleaned.push_str(&rest[..start]);
        rest = match rest[start..].find("*/") {
            Some(end) => &rest[start + end + 2..],
            None => "",
        };
    }
    cleaned.push_str(rest);
    let mut sheet = StyleSheet::default();
    let mut rest = cleaned.as_str();
    while let Some(open) = rest.find('{') {
        let selector_text = rest[..open].trim();
        let Some(close_rel) = rest[open..].find('}') else {
            break;
        };
        let decl_text = &rest[open + 1..open + close_rel];
        rest = &rest[open + close_rel + 1..];
        // At-rules (@media/@font-face/...) are skipped whole: the
        // inner rules of a media block are not applied (labeled
        // limit). Nested braces make this approximate by design.
        if selector_text.starts_with('@') || selector_text.is_empty() {
            continue;
        }
        let decls = parse_declarations(decl_text);
        if decls.is_empty() {
            continue;
        }
        for one in selector_text.split(',') {
            if let Some(selector) = parse_selector(one.trim()) {
                sheet.rules.push((selector, decls.clone()));
            }
        }
    }
    sheet
}

pub(crate) fn parse_selector(text: &str) -> Option<Selector> {
    // Pseudo-classes/elements and attribute/child/sibling
    // combinators are unsupported: such selectors simply do not
    // match (the rule is dropped, page still renders).
    if text.is_empty() || text.contains([':', '[', '>', '+', '~']) {
        return None;
    }
    let mut parts = Vec::new();
    let mut specificity = (0u32, 0u32, 0u32);
    for part in text.split_whitespace() {
        let mut simple = SimpleSelector {
            tag: None,
            classes: Vec::new(),
            id: None,
        };
        let mut rest = part;
        if !rest.starts_with(['.', '#']) {
            let end = rest.find(['.', '#']).unwrap_or(rest.len());
            let tag = rest[..end].to_ascii_lowercase();
            if !tag.is_empty() && tag != "*" {
                specificity.2 += 1;
            }
            simple.tag = Some(tag);
            rest = &rest[end..];
        }
        while !rest.is_empty() {
            let kind = rest.as_bytes()[0];
            let end = rest[1..]
                .find(['.', '#'])
                .map(|p| p + 1)
                .unwrap_or(rest.len());
            let name = &rest[1..end];
            if name.is_empty() {
                return None;
            }
            match kind {
                b'.' => {
                    specificity.1 += 1;
                    simple.classes.push(name.to_string());
                }
                b'#' => {
                    specificity.0 += 1;
                    simple.id = Some(name.to_string());
                }
                _ => return None,
            }
            rest = &rest[end..];
        }
        parts.push(simple);
    }
    if parts.is_empty() {
        None
    } else {
        Some(Selector { parts, specificity })
    }
}

pub fn parse_declarations(text: &str) -> Vec<(String, String)> {
    text.split(';')
        .filter_map(|decl| {
            let (name, value) = decl.split_once(':')?;
            let name = name.trim().to_ascii_lowercase();
            let value = value
                .trim()
                .strip_suffix("!important")
                .unwrap_or(value.trim())
                .trim()
                .to_string();
            if name.is_empty() || value.is_empty() {
                None
            } else {
                Some((name, value))
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    Block,
    Inline,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug)]
pub struct ComputedStyle {
    pub color: CssColor,
    pub background: Option<CssColor>,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub align: Align,
    pub display: Display,
    /// top, right, bottom, left (px, pre-zoom)
    pub margin: [f32; 4],
    pub margin_auto_lr: bool,
    pub padding: [f32; 4],
    pub width: Option<f32>,
    pub width_pct: Option<f32>,
    pub max_width: Option<f32>,
    pub line_height: f32,
    pub border_width: f32,
    pub border_color: Option<CssColor>,
    pub monospace: bool,
}

impl Default for ComputedStyle {
    fn default() -> Self {
        ComputedStyle {
            color: CssColor::BLACK,
            background: None,
            font_size: 16.0,
            bold: false,
            italic: false,
            underline: false,
            align: Align::Left,
            display: Display::Inline,
            margin: [0.0; 4],
            margin_auto_lr: false,
            padding: [0.0; 4],
            width: None,
            width_pct: None,
            max_width: None,
            line_height: 1.35,
            border_width: 0.0,
            border_color: None,
            monospace: false,
        }
    }
}

const BLOCK_TAGS: [&str; 38] = [
    "html",
    "body",
    "div",
    "section",
    "article",
    "main",
    "header",
    "footer",
    "nav",
    "aside",
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "blockquote",
    "pre",
    "form",
    "fieldset",
    "figure",
    "figcaption",
    "address",
    "details",
    "summary",
    "hr",
];
const NONE_TAGS: [&str; 12] = [
    "head", "title", "meta", "link", "script", "style", "noscript", "template", "base", "source",
    "track", "param",
];

fn ua_style(el: &Element, parent: &ComputedStyle) -> ComputedStyle {
    let mut s = ComputedStyle {
        color: parent.color,
        font_size: parent.font_size,
        bold: parent.bold,
        italic: parent.italic,
        align: parent.align,
        line_height: parent.line_height,
        monospace: parent.monospace,
        ..ComputedStyle::default()
    };
    let tag = el.tag.as_str();
    if NONE_TAGS.contains(&tag) || el.attr("hidden").is_some() {
        s.display = Display::None;
        return s;
    }
    if BLOCK_TAGS.contains(&tag) {
        s.display = Display::Block;
    }
    match tag {
        "body" => s.margin = [8.0; 4],
        "h1" => {
            s.font_size = 32.0;
            s.bold = true;
            s.margin = [18.0, 0.0, 12.0, 0.0];
        }
        "h2" => {
            s.font_size = 25.0;
            s.bold = true;
            s.margin = [16.0, 0.0, 10.0, 0.0];
        }
        "h3" => {
            s.font_size = 20.0;
            s.bold = true;
            s.margin = [14.0, 0.0, 8.0, 0.0];
        }
        "h4" | "h5" | "h6" => {
            s.font_size = 16.0;
            s.bold = true;
            s.margin = [12.0, 0.0, 6.0, 0.0];
        }
        "p" => s.margin = [0.0, 0.0, 12.0, 0.0],
        "ul" | "ol" => {
            s.margin = [0.0, 0.0, 12.0, 0.0];
            s.padding = [0.0, 0.0, 0.0, 28.0];
        }
        "li" => s.margin = [0.0, 0.0, 4.0, 0.0],
        "blockquote" => {
            s.margin = [8.0, 24.0, 12.0, 24.0];
            s.italic = true;
        }
        "pre" => {
            s.monospace = true;
            s.font_size = 13.5;
            s.margin = [0.0, 0.0, 12.0, 0.0];
            s.padding = [10.0; 4];
            s.background = Some(CssColor::rgb(0xf2, 0xf2, 0xf2));
        }
        "code" | "kbd" | "samp" => {
            s.monospace = true;
            s.font_size = (parent.font_size * 0.92).max(11.0);
        }
        "b" | "strong" => s.bold = true,
        "i" | "em" | "cite" => s.italic = true,
        "u" | "ins" => s.underline = true,
        "a" => {
            s.color = CssColor::rgb(0x0b, 0x53, 0x94);
            s.underline = true;
        }
        "small" => s.font_size = (parent.font_size * 0.85).max(10.0),
        "td" => s.padding = [5.0, 8.0, 5.0, 8.0],
        "th" => {
            s.bold = true;
            s.padding = [5.0, 8.0, 5.0, 8.0];
        }
        "hr" => s.margin = [14.0, 0.0, 14.0, 0.0],
        "figure" => s.margin = [8.0, 0.0, 12.0, 0.0],
        _ => {}
    }
    // Presentational attributes (pre-CSS pages).
    if let Some(bg) = el.attr("bgcolor").and_then(CssColor::parse) {
        s.background = Some(bg);
    }
    if tag == "font" {
        if let Some(c) = el.attr("color").and_then(CssColor::parse) {
            s.color = c;
        }
    }
    if let Some(align) = el.attr("align") {
        s.align = parse_align(align).unwrap_or(s.align);
    }
    s
}

fn parse_align(v: &str) -> Option<Align> {
    match v.trim().to_ascii_lowercase().as_str() {
        "center" => Some(Align::Center),
        "right" | "end" => Some(Align::Right),
        "left" | "start" | "justify" => Some(Align::Left),
        _ => None,
    }
}

/// CSS length to px. `em`/`rem` relative to 16px root (approx),
/// `%` handled by callers that know the containing width.
fn parse_length(v: &str, font_size: f32) -> Option<f32> {
    let v = v.trim().to_ascii_lowercase();
    if v == "0" {
        return Some(0.0);
    }
    for (suffix, factor) in [
        ("px", 1.0),
        ("pt", 96.0 / 72.0),
        ("rem", 16.0),
        ("em", font_size),
        ("vw", 12.0),
    ] {
        if let Some(num) = v.strip_suffix(suffix) {
            return num.trim().parse::<f32>().ok().map(|n| n * factor);
        }
    }
    v.parse::<f32>().ok()
}

fn apply_declarations(style: &mut ComputedStyle, decls: &[(String, String)]) {
    for (name, value) in decls {
        let v = value.as_str();
        match name.as_str() {
            "color" => {
                if let Some(c) = CssColor::parse(v) {
                    style.color = c;
                }
            }
            "background-color" => {
                style.background = CssColor::parse(v).filter(|c| c.a > 0);
            }
            "background" => {
                // Whole value first (rgb() may contain spaces),
                // then first color token; images/gradients ignored.
                if let Some(c) = CssColor::parse(v) {
                    if c.a > 0 {
                        style.background = Some(c);
                    }
                }
                for token in v.split_whitespace() {
                    if let Some(c) = CssColor::parse(token) {
                        if c.a > 0 {
                            style.background = Some(c);
                        }
                        break;
                    }
                }
            }
            "font-size" => {
                let size = match v.trim().to_ascii_lowercase().as_str() {
                    "xx-small" => Some(9.0),
                    "x-small" => Some(10.0),
                    "small" => Some(13.0),
                    "medium" => Some(16.0),
                    "large" => Some(18.0),
                    "x-large" => Some(24.0),
                    "xx-large" => Some(32.0),
                    other => parse_length(other, style.font_size),
                };
                if let Some(size) = size {
                    style.font_size = size.clamp(8.0, 96.0);
                }
            }
            "font-weight" => {
                let lower = v.trim().to_ascii_lowercase();
                style.bold = matches!(lower.as_str(), "bold" | "bolder")
                    || lower.parse::<u32>().map(|w| w >= 600).unwrap_or(false);
            }
            "font-style" => {
                style.italic = matches!(v.trim(), "italic" | "oblique");
            }
            "font-family" => {
                let lower = v.to_ascii_lowercase();
                style.monospace = lower.contains("mono")
                    || lower.contains("courier")
                    || lower.contains("consolas");
            }
            "text-align" => {
                if let Some(a) = parse_align(v) {
                    style.align = a;
                }
            }
            "text-decoration" | "text-decoration-line" => {
                style.underline = v.contains("underline");
            }
            "display" => {
                style.display = match v.trim().to_ascii_lowercase().as_str() {
                    "none" => Display::None,
                    "inline" | "inline-block" | "inline-flex" => Display::Inline,
                    // flex/grid/table/etc. lay out as block flow:
                    // content stays readable, geometry differs.
                    _ => Display::Block,
                };
            }
            "visibility" => {
                if v.trim() == "hidden" {
                    style.display = Display::None;
                }
            }
            "margin" => apply_box(
                &mut style.margin,
                &mut style.margin_auto_lr,
                v,
                style.font_size,
            ),
            "padding" => {
                let mut auto = false;
                apply_box(&mut style.padding, &mut auto, v, style.font_size);
            }
            "margin-top" => set_side(&mut style.margin[0], v, style.font_size),
            "margin-right" => set_side(&mut style.margin[1], v, style.font_size),
            "margin-bottom" => set_side(&mut style.margin[2], v, style.font_size),
            "margin-left" => set_side(&mut style.margin[3], v, style.font_size),
            "padding-top" => set_side(&mut style.padding[0], v, style.font_size),
            "padding-right" => set_side(&mut style.padding[1], v, style.font_size),
            "padding-bottom" => set_side(&mut style.padding[2], v, style.font_size),
            "padding-left" => set_side(&mut style.padding[3], v, style.font_size),
            "width" => {
                if let Some(pct) = v.trim().strip_suffix('%') {
                    style.width_pct = pct.parse::<f32>().ok();
                    style.width = None;
                } else {
                    style.width = parse_length(v, style.font_size);
                    style.width_pct = None;
                }
            }
            "max-width" => style.max_width = parse_length(v, style.font_size),
            "line-height" => {
                let t = v.trim();
                if let Ok(n) = t.parse::<f32>() {
                    style.line_height = n.clamp(0.8, 3.0);
                } else if let Some(px) = parse_length(t, style.font_size) {
                    if style.font_size > 0.0 {
                        style.line_height = (px / style.font_size).clamp(0.8, 3.0);
                    }
                }
            }
            "border" | "border-top" | "border-bottom" => {
                for token in v.split_whitespace() {
                    if let Some(w) = parse_length(token, style.font_size) {
                        if w > 0.0 && w < 40.0 {
                            style.border_width = w;
                        }
                    } else if let Some(c) = CssColor::parse(token) {
                        style.border_color = Some(c);
                    }
                }
                if v.trim() == "none" || v.trim() == "0" {
                    style.border_width = 0.0;
                }
            }
            "border-width" => {
                if let Some(w) = parse_length(v, style.font_size) {
                    style.border_width = w.clamp(0.0, 40.0);
                }
            }
            "border-color" => style.border_color = CssColor::parse(v),
            _ => {}
        }
    }
}

fn set_side(side: &mut f32, v: &str, font_size: f32) {
    if let Some(px) = parse_length(v, font_size) {
        *side = px.clamp(-200.0, 400.0);
    }
}

fn apply_box(box4: &mut [f32; 4], auto_lr: &mut bool, v: &str, font_size: f32) {
    let parts: Vec<&str> = v.split_whitespace().collect();
    let vals: Vec<f32> = parts
        .iter()
        .map(|p| {
            parse_length(p, font_size)
                .unwrap_or(0.0)
                .clamp(-200.0, 400.0)
        })
        .collect();
    *auto_lr = parts.iter().any(|p| *p == "auto");
    *box4 = match vals.len() {
        1 => [vals[0]; 4],
        2 => [vals[0], vals[1], vals[0], vals[1]],
        3 => [vals[0], vals[1], vals[2], vals[1]],
        4.. => [vals[0], vals[1], vals[2], vals[3]],
        _ => *box4,
    };
    if *auto_lr {
        box4[1] = 0.0;
        box4[3] = 0.0;
    }
}

fn computed_style(doc: &Document, path: &[&Element], parent: &ComputedStyle) -> ComputedStyle {
    let el = path.last().unwrap();
    let mut style = ua_style(el, parent);
    let mut matched: Vec<((u32, u32, u32), usize, &Vec<(String, String)>)> = Vec::new();
    let mut order = 0usize;
    for sheet in &doc.stylesheets {
        for (selector, decls) in &sheet.rules {
            if selector.matches(path) {
                matched.push((selector.specificity, order, decls));
            }
            order += 1;
        }
    }
    matched.sort_by_key(|(spec, ord, _)| (*spec, *ord));
    for (_, _, decls) in matched {
        apply_declarations(&mut style, decls);
    }
    if let Some(inline) = el.attr("style") {
        apply_declarations(&mut style, &parse_declarations(inline));
    }
    style
}

// ------------------------------------------------------------------ layout

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Fill {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: CssColor,
    },
    Text {
        x: f32,
        /// Baseline.
        y: f32,
        text: String,
        size: f32,
        color: CssColor,
        bold: bool,
        italic: bool,
        underline: bool,
        monospace: bool,
        link: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinkHit {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub url: String,
}

impl LinkHit {
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub items: Vec<Paint>,
    pub links: Vec<LinkHit>,
    pub height: f32,
    /// Body background if the page set one.
    pub background: Option<CssColor>,
}

impl Layout {
    pub fn link_at(&self, x: f32, y: f32) -> Option<&str> {
        self.links
            .iter()
            .rev()
            .find(|l| l.contains(x, y))
            .map(|l| l.url.as_str())
    }
    pub fn text_runs(&self) -> Vec<&str> {
        self.items
            .iter()
            .filter_map(|p| match p {
                Paint::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }
}

/// Measure callback: (text, font size px, bold) -> width px.
/// The GUI passes real font metrics; tests pass an approximation.
pub type Measure<'a> = &'a dyn Fn(&str, f32, bool) -> f32;

pub fn approx_measure(text: &str, size: f32, bold: bool) -> f32 {
    text.chars().count() as f32 * size * if bold { 0.58 } else { 0.54 }
}

struct InlineWord {
    text: String,
    style: ComputedStyle,
    link: Option<String>,
    /// Atomic placeholder box (image/button/input) width, if any.
    box_w: Option<f32>,
}

struct Ctx<'a> {
    doc: &'a Document,
    measure: Measure<'a>,
    zoom: f32,
    items: Vec<Paint>,
    links: Vec<LinkHit>,
}

/// Lay the document out at `viewport_width` CSS px. Coordinates in
/// the returned display list are already zoom-scaled.
pub fn layout_document(doc: &Document, viewport_width: f32, zoom: f32, measure: Measure) -> Layout {
    let zoom = zoom.clamp(0.25, 5.0);
    let mut ctx = Ctx {
        doc,
        measure,
        zoom,
        items: Vec::new(),
        links: Vec::new(),
    };
    let body = doc.body();
    let root_style = ComputedStyle::default();
    let path: Vec<&Element> = vec![body];
    let body_style = computed_style(doc, &path, &root_style);
    let background = body_style.background.or_else(|| {
        doc.root
            .find_first("html")
            .and_then(|html| computed_style(doc, &[html], &root_style).background)
    });
    let width = (viewport_width / zoom).max(80.0);
    let height = ctx.layout_block(body, &path, &root_style, 0.0, 0.0, width, None);
    Layout {
        items: ctx.items,
        links: ctx.links,
        height: height * zoom,
        background,
    }
}

impl Ctx<'_> {
    fn scaled_style(&self, style: &ComputedStyle) -> ComputedStyle {
        // Font sizes stay in CSS px here; zoom is applied when
        // emitting paint items / measuring, via self.zoom in
        // emit helpers. Layout math is unzoomed.
        style.clone()
    }

    /// Lay out a block element. Returns its margin-box height.
    /// `marker` is a list bullet/number drawn in the left padding.
    fn layout_block(
        &mut self,
        el: &Element,
        path: &[&Element],
        parent: &ComputedStyle,
        x: f32,
        y: f32,
        avail_w: f32,
        marker: Option<&str>,
    ) -> f32 {
        let style = self.scaled_style(&computed_style(self.doc, path, parent));
        if style.display == Display::None {
            return 0.0;
        }
        if el.tag == "hr" {
            let line_y = y + style.margin[0] + 1.0;
            self.fill(x, line_y, avail_w, 1.5, CssColor::rgb(0xbb, 0xbb, 0xbb));
            return style.margin[0] + style.margin[2] + 3.0;
        }
        let mut content_w = avail_w
            - style.margin[1]
            - style.margin[3]
            - style.padding[1]
            - style.padding[3]
            - style.border_width * 2.0;
        if let Some(w) = style.width {
            content_w = content_w.min(w);
        }
        if let Some(pct) = style.width_pct {
            content_w = content_w.min(avail_w * pct / 100.0);
        }
        if let Some(max) = style.max_width {
            content_w = content_w.min(max);
        }
        content_w = content_w.max(20.0);
        let box_w = content_w + style.padding[1] + style.padding[3] + style.border_width * 2.0;
        let box_x = if style.margin_auto_lr && box_w < avail_w {
            x + (avail_w - box_w) / 2.0
        } else {
            x + style.margin[3]
        };
        let box_y = y + style.margin[0];
        let content_x = box_x + style.border_width + style.padding[3];
        let content_y = box_y + style.border_width + style.padding[0];

        let insert_at = self.items.len();
        if let Some(marker) = marker {
            let size = style.font_size;
            self.text(
                content_x - 22.0,
                content_y + size,
                marker.to_string(),
                &style,
                None,
            );
        }
        let content_h = if el.tag == "table" {
            self.layout_table(el, path, &style, content_x, content_y, content_w)
        } else if el.tag == "pre" {
            self.layout_pre(el, &style, content_x, content_y, content_w)
        } else {
            self.layout_children(el, path, &style, content_x, content_y, content_w)
        };
        let box_h = content_h + style.padding[0] + style.padding[2] + style.border_width * 2.0;
        if let Some(bg) = style.background {
            self.items.insert(
                insert_at,
                Paint::Fill {
                    x: box_x * self.zoom,
                    y: box_y * self.zoom,
                    w: box_w * self.zoom,
                    h: box_h * self.zoom,
                    color: bg,
                },
            );
        }
        if style.border_width > 0.0 {
            let color = style
                .border_color
                .unwrap_or(CssColor::rgb(0x99, 0x99, 0x99));
            let bw = style.border_width;
            for (fx, fy, fw, fh) in [
                (box_x, box_y, box_w, bw),
                (box_x, box_y + box_h - bw, box_w, bw),
                (box_x, box_y, bw, box_h),
                (box_x + box_w - bw, box_y, bw, box_h),
            ] {
                self.fill(fx, fy, fw, fh, color);
            }
        }
        if el.tag == "blockquote" {
            self.fill(
                box_x - 12.0,
                box_y,
                3.0,
                box_h,
                CssColor::rgb(0xf0, 0x64, 0x23),
            );
        }
        style.margin[0] + box_h + style.margin[2]
    }

    fn layout_children(
        &mut self,
        el: &Element,
        path: &[&Element],
        style: &ComputedStyle,
        x: f32,
        y: f32,
        w: f32,
    ) -> f32 {
        let mut cursor = y;
        let mut inline: Vec<InlineWord> = Vec::new();
        let mut list_index = 0usize;
        for child in &el.children {
            match child {
                Node::Text(text) => {
                    self.collect_inline_text(text, style, None, &mut inline);
                }
                Node::Element(child_el) => {
                    let mut child_path: Vec<&Element> = path.to_vec();
                    child_path.push(child_el);
                    let child_style = computed_style(self.doc, &child_path, style);
                    if child_style.display == Display::None {
                        continue;
                    }
                    if child_style.display == Display::Block
                        || child_el.tag == "img"
                        || child_el.tag == "table"
                    {
                        if !inline.is_empty() {
                            cursor += self.layout_inline(&inline, style, x, cursor, w);
                            inline.clear();
                        }
                        if child_el.tag == "img" {
                            let mut words = Vec::new();
                            self.collect_inline_element(
                                child_el,
                                &child_path,
                                style,
                                None,
                                &mut words,
                            );
                            cursor += self.layout_inline(&words, style, x, cursor, w);
                            continue;
                        }
                        let marker = if child_el.tag == "li" {
                            list_index += 1;
                            if el.tag == "ol" {
                                Some(format!("{list_index}."))
                            } else {
                                Some("\u{2022}".to_string())
                            }
                        } else {
                            None
                        };
                        cursor += self.layout_block(
                            child_el,
                            &child_path,
                            style,
                            x,
                            cursor,
                            w,
                            marker.as_deref(),
                        );
                    } else {
                        self.collect_inline_element(
                            child_el,
                            &child_path,
                            style,
                            None,
                            &mut inline,
                        );
                    }
                }
            }
        }
        if !inline.is_empty() {
            cursor += self.layout_inline(&inline, style, x, cursor, w);
        }
        cursor - y
    }

    fn layout_table(
        &mut self,
        el: &Element,
        path: &[&Element],
        style: &ComputedStyle,
        x: f32,
        y: f32,
        w: f32,
    ) -> f32 {
        let mut rows: Vec<&Element> = Vec::new();
        collect_rows(el, &mut rows);
        if rows.is_empty() {
            return self.layout_children(el, path, style, x, y, w);
        }
        let cols = rows
            .iter()
            .map(|r| {
                r.children
                    .iter()
                    .filter(|c| matches!(c, Node::Element(e) if e.tag == "td" || e.tag == "th"))
                    .count()
            })
            .max()
            .unwrap_or(1)
            .max(1);
        let col_w = w / cols as f32;
        let mut cursor = y;
        for row in rows {
            let mut row_path: Vec<&Element> = path.to_vec();
            row_path.push(row);
            let mut cell_x = x;
            let mut row_h = 0.0f32;
            for child in &row.children {
                let Node::Element(cell) = child else { continue };
                if cell.tag != "td" && cell.tag != "th" {
                    continue;
                }
                let mut cell_path = row_path.clone();
                cell_path.push(cell);
                let h = self.layout_block(cell, &cell_path, style, cell_x, cursor, col_w, None);
                row_h = row_h.max(h);
                cell_x += col_w;
            }
            // Row separator.
            self.fill(
                x,
                cursor + row_h - 1.0,
                w,
                1.0,
                CssColor::rgb(0xdd, 0xdd, 0xdd),
            );
            cursor += row_h.max(4.0);
        }
        cursor - y
    }

    fn layout_pre(&mut self, el: &Element, style: &ComputedStyle, x: f32, y: f32, w: f32) -> f32 {
        let text = el.text_content();
        let line_h = style.font_size * style.line_height;
        let mut cursor = y;
        for line in text.trim_end_matches('\n').split('\n') {
            let mut shown = line.replace('\t', "    ");
            // Hard-clip very long lines instead of overflowing.
            while !shown.is_empty()
                && (self.measure)(&shown, style.font_size * self.zoom, style.bold) > w * self.zoom
            {
                shown.pop();
            }
            if !shown.is_empty() {
                self.text(x, cursor + style.font_size, shown, style, None);
            }
            cursor += line_h;
        }
        cursor - y
    }

    fn collect_inline_text(
        &self,
        text: &str,
        style: &ComputedStyle,
        link: Option<&str>,
        out: &mut Vec<InlineWord>,
    ) {
        for word in text.split_whitespace() {
            out.push(InlineWord {
                text: word.to_string(),
                style: style.clone(),
                link: link.map(|l| l.to_string()),
                box_w: None,
            });
        }
    }

    fn collect_inline_element(
        &self,
        el: &Element,
        path: &[&Element],
        parent: &ComputedStyle,
        link: Option<&str>,
        out: &mut Vec<InlineWord>,
    ) {
        let style = computed_style(self.doc, path, parent);
        if style.display == Display::None {
            return;
        }
        match el.tag.as_str() {
            "br" => out.push(InlineWord {
                text: "\n".into(),
                style,
                link: None,
                box_w: None,
            }),
            "img" => {
                let alt = el.attr("alt").unwrap_or("").trim();
                let label = if alt.is_empty() {
                    "[Image]".to_string()
                } else {
                    format!("[Image: {}]", collapse_ws(alt))
                };
                out.push(InlineWord {
                    text: label,
                    style,
                    link: link.map(|l| l.to_string()),
                    box_w: Some(0.0), // sized during layout
                });
            }
            "input" | "button" | "select" | "textarea" => {
                let label = el
                    .attr("value")
                    .or_else(|| el.attr("placeholder"))
                    .map(|v| v.to_string())
                    .filter(|v| !v.trim().is_empty())
                    .unwrap_or_else(|| {
                        let t = collapse_ws(&el.text_content());
                        if t.is_empty() {
                            format!("[{}]", el.tag)
                        } else {
                            format!("[{t}]")
                        }
                    });
                out.push(InlineWord {
                    text: label,
                    style,
                    link: None,
                    box_w: Some(0.0),
                });
            }
            _ => {
                let own_link;
                let link = if el.tag == "a" {
                    match el
                        .attr("href")
                        .and_then(|h| resolve_url(&self.doc.base_url, h))
                    {
                        Some(url) => {
                            own_link = url;
                            Some(own_link.as_str())
                        }
                        None => link,
                    }
                } else {
                    link
                };
                for child in &el.children {
                    match child {
                        Node::Text(text) => self.collect_inline_text(text, &style, link, out),
                        Node::Element(child_el) => {
                            let mut child_path: Vec<&Element> = path.to_vec();
                            child_path.push(child_el);
                            // Block children inside inline context
                            // flatten to their text (approximation).
                            self.collect_inline_element(child_el, &child_path, &style, link, out);
                        }
                    }
                }
            }
        }
    }

    /// Word-wrap inline words; returns height consumed.
    fn layout_inline(
        &mut self,
        words: &[InlineWord],
        block_style: &ComputedStyle,
        x: f32,
        y: f32,
        w: f32,
    ) -> f32 {
        // Split into lines of (word index, x offset, width).
        struct Placed {
            idx: usize,
            dx: f32,
            width: f32,
        }
        let mut lines: Vec<Vec<Placed>> = Vec::new();
        let mut line: Vec<Placed> = Vec::new();
        let mut line_w = 0.0f32;
        let space_w = |style: &ComputedStyle| {
            (self.measure)(" ", style.font_size * self.zoom, style.bold) / self.zoom
        };
        for (idx, word) in words.iter().enumerate() {
            if word.text == "\n" {
                lines.push(std::mem::take(&mut line));
                line_w = 0.0;
                continue;
            }
            let mut width = (self.measure)(
                &word.text,
                word.style.font_size * self.zoom,
                word.style.bold,
            ) / self.zoom;
            if word.box_w.is_some() {
                width += 16.0;
            }
            let gap = if line.is_empty() {
                0.0
            } else {
                space_w(&word.style)
            };
            if !line.is_empty() && line_w + gap + width > w {
                lines.push(std::mem::take(&mut line));
                line_w = 0.0;
            }
            let dx = if line.is_empty() {
                0.0
            } else {
                line_w + space_w(&word.style)
            };
            line_w = dx + width;
            line.push(Placed { idx, dx, width });
        }
        if !line.is_empty() || lines.is_empty() {
            lines.push(line);
        }
        let mut cursor = y;
        for line in &lines {
            if line.is_empty() {
                cursor += block_style.font_size * block_style.line_height * 0.6;
                continue;
            }
            let max_size = line
                .iter()
                .map(|p| words[p.idx].style.font_size)
                .fold(0.0f32, f32::max);
            let line_h = max_size * block_style.line_height.max(1.15);
            let total_w = line.last().map(|p| p.dx + p.width).unwrap_or(0.0);
            let align_dx = match block_style.align {
                Align::Left => 0.0,
                Align::Center => ((w - total_w) / 2.0).max(0.0),
                Align::Right => (w - total_w).max(0.0),
            };
            for placed in line {
                let word = &words[placed.idx];
                let wx = x + align_dx + placed.dx;
                let baseline = cursor + max_size;
                if word.box_w.is_some() {
                    // Placeholder box for image/form control.
                    self.fill(
                        wx,
                        cursor + 2.0,
                        placed.width,
                        line_h - 4.0,
                        CssColor::rgb(0xe8, 0xe4, 0xda),
                    );
                    self.fill(
                        wx,
                        cursor + 2.0,
                        placed.width,
                        1.0,
                        CssColor::rgb(0xc9, 0xc2, 0xb2),
                    );
                    self.fill(
                        wx,
                        cursor + line_h - 3.0,
                        placed.width,
                        1.0,
                        CssColor::rgb(0xc9, 0xc2, 0xb2),
                    );
                    let mut label_style = word.style.clone();
                    label_style.color = CssColor::rgb(0x5a, 0x54, 0x48);
                    label_style.underline = false;
                    self.text(wx + 8.0, baseline, word.text.clone(), &label_style, None);
                } else {
                    self.text(
                        wx,
                        baseline,
                        word.text.clone(),
                        &word.style,
                        word.link.clone(),
                    );
                }
                if let Some(url) = &word.link {
                    self.links.push(LinkHit {
                        x: wx * self.zoom,
                        y: cursor * self.zoom,
                        w: placed.width * self.zoom,
                        h: line_h * self.zoom,
                        url: url.clone(),
                    });
                }
            }
            cursor += line_h;
        }
        cursor - y
    }

    fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, color: CssColor) {
        if w <= 0.0 || h <= 0.0 || color.a == 0 {
            return;
        }
        self.items.push(Paint::Fill {
            x: x * self.zoom,
            y: y * self.zoom,
            w: w * self.zoom,
            h: h * self.zoom,
            color,
        });
    }

    fn text(
        &mut self,
        x: f32,
        baseline: f32,
        text: String,
        style: &ComputedStyle,
        link: Option<String>,
    ) {
        self.items.push(Paint::Text {
            x: x * self.zoom,
            y: baseline * self.zoom,
            text,
            size: style.font_size * self.zoom,
            color: style.color,
            bold: style.bold,
            italic: style.italic,
            underline: style.underline,
            monospace: style.monospace,
            link,
        });
    }
}

fn collect_rows<'a>(el: &'a Element, out: &mut Vec<&'a Element>) {
    for child in &el.children {
        if let Node::Element(e) = child {
            if e.tag == "tr" {
                out.push(e);
            } else if matches!(e.tag.as_str(), "thead" | "tbody" | "tfoot") {
                collect_rows(e, out);
            }
        }
    }
}

// ------------------------------------------------------------------ URLs

/// Schemes a page link must never navigate to.
pub fn is_blocked_link(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("javascript:") || lower.starts_with("vbscript:") || lower.starts_with("data:")
}

/// Resolve `href` against `base`. Returns None for fragment-only
/// links to the same document handled by caller? No: fragment
/// links resolve to base+fragment so the UI can note them.
/// mailto/tel/javascript etc. return None (not navigable here).
pub fn resolve_url(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() {
        return Some(base.to_string());
    }
    let lower = href.to_ascii_lowercase();
    for scheme in [
        "javascript:",
        "vbscript:",
        "mailto:",
        "tel:",
        "sms:",
        "about:",
    ] {
        if lower.starts_with(scheme) {
            return None;
        }
    }
    if lower.starts_with("data:") || lower.starts_with("crabby://") {
        return Some(href.to_string());
    }
    if href.contains("://") {
        return parse_absolute(href).map(|u| u.display());
    }
    if let Some(rest) = href.strip_prefix("//") {
        let scheme = base.split("://").next().unwrap_or("https");
        return parse_absolute(&format!("{scheme}://{rest}")).map(|u| u.display());
    }
    // Split base into origin + path.
    let (origin, base_path) = match parse_absolute(base) {
        Some(u) => {
            let mut path = u.path.clone();
            if let Some(q) = &u.query {
                path.push('?');
                path.push_str(q);
            }
            (u.origin(), path)
        }
        None if base.starts_with("data:") => return None,
        None => return Some(href.to_string()),
    };
    if let Some(frag) = href.strip_prefix('#') {
        let path = base_path.split('#').next().unwrap_or("/");
        return Some(format!("{origin}{path}#{frag}"));
    }
    if href.starts_with('?') {
        let path = base_path.split(['?', '#']).next().unwrap_or("/");
        return Some(format!("{origin}{path}{href}"));
    }
    if href.starts_with('/') {
        return parse_absolute(&format!("{origin}{href}")).map(|u| u.display());
    }
    let dir = {
        let path = base_path.split(['?', '#']).next().unwrap_or("/");
        match path.rfind('/') {
            Some(i) => &path[..=i],
            None => "/",
        }
    };
    parse_absolute(&format!("{origin}{dir}{href}")).map(|u| u.display())
}

pub fn percent_decode_bytes(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) =
                u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::new();
    for chunk in clean.chunks(4) {
        if chunk.len() < 2 {
            return None;
        }
        let mut n = 0u32;
        let mut pad = 0;
        for (i, &b) in chunk.iter().enumerate() {
            if b == b'=' {
                pad += 1;
            } else {
                n |= val(b)? << (18 - 6 * i);
            }
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 && pad < 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 && pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

// ------------------------------------------------------------------ fetch

#[derive(Clone, Debug)]
pub struct Fetched {
    pub final_url: String,
    pub status: u16,
    pub content_type: String,
    pub body: String,
    pub is_html: bool,
    pub truncated: bool,
    /// Served from the HTTP cache (fresh, or revalidated by 304).
    pub from_cache: bool,
}

#[derive(Debug)]
pub enum FetchError {
    Unsupported(String),
    Io(String),
    Tls(String),
    Http { status: u16, reason: String },
    TooLarge,
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FetchError::Unsupported(m) => write!(f, "{m}"),
            FetchError::Io(m) => write!(f, "could not load page: {m}"),
            FetchError::Tls(m) => write!(f, "secure connection failed: {m}"),
            FetchError::Http { status, reason } => {
                write!(f, "server returned {status} {reason}")
            }
            FetchError::TooLarge => write!(f, "page is larger than the 2 MiB engine limit"),
        }
    }
}
impl std::error::Error for FetchError {}

type FetchResult<T> = Result<T, FetchError>;

fn io_err(e: std::io::Error) -> FetchError {
    FetchError::Io(e.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FetchKind {
    Document,
    /// Stylesheet/script/fetch() subresource: text payloads only.
    Subresource,
}

/// Process-wide cookie jar + HTTP cache. In-memory by default;
/// the shell may call [`open_net_state`] to persist under a
/// profile directory. Nothing touches disk before that.
fn net_state() -> &'static std::sync::Mutex<crate::netstate::NetState> {
    static STATE: std::sync::OnceLock<std::sync::Mutex<crate::netstate::NetState>> =
        std::sync::OnceLock::new();
    STATE.get_or_init(|| std::sync::Mutex::new(crate::netstate::NetState::new()))
}

fn lock_net() -> std::sync::MutexGuard<'static, crate::netstate::NetState> {
    net_state().lock().unwrap_or_else(|e| e.into_inner())
}

/// Open persistent cookie/cache storage under `dir`
/// (`cookies.txt` + `cache/`), replacing the in-memory state.
pub fn open_net_state(dir: &std::path::Path) -> std::io::Result<()> {
    let state = crate::netstate::NetState::open(dir)?;
    *lock_net() = state;
    Ok(())
}

pub fn set_block_third_party_cookies(block: bool) {
    lock_net().block_third_party_cookies = block;
}

pub fn cookie_count() -> usize {
    lock_net().cookies.len()
}

pub fn cache_bytes() -> u64 {
    lock_net().cache.bytes()
}

pub fn clear_cookies() -> usize {
    let mut state = lock_net();
    let n = state.cookies.clear();
    state.save_cookies();
    n
}

pub fn clear_cache() -> u64 {
    lock_net().cache.clear()
}

/// `document.cookie` getter for a document URL.
pub fn document_cookie(url: &str) -> String {
    lock_net()
        .cookies
        .document_cookie(url, crate::netstate::now_unix())
}

/// `document.cookie = "..."` write. HttpOnly is refused.
pub fn set_document_cookie(url: &str, value: &str) -> bool {
    let mut state = lock_net();
    let stored = state
        .cookies
        .store_from_script(url, value, crate::netstate::now_unix());
    if stored {
        state.save_cookies();
    }
    stored
}

/// Who a request is for, for cookie SameSite/third-party rules.
#[derive(Clone, Debug)]
struct RequestContext {
    top_level_host: Option<String>,
    top_level_navigation: bool,
}

impl RequestContext {
    fn navigation() -> Self {
        RequestContext {
            top_level_host: None,
            top_level_navigation: true,
        }
    }
    fn subresource(top_level_url: Option<&str>) -> Self {
        RequestContext {
            top_level_host: top_level_url
                .and_then(|u| parse_absolute(u))
                .map(|u| u.host),
            top_level_navigation: false,
        }
    }
}

/// One HTTP request to send (form submissions carry a body).
#[derive(Clone, Debug)]
pub struct HttpRequest {
    pub method: String,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

impl HttpRequest {
    pub fn get() -> Self {
        HttpRequest {
            method: "GET".into(),
            content_type: None,
            body: Vec::new(),
        }
    }
    pub fn post(content_type: &str, body: Vec<u8>) -> Self {
        HttpRequest {
            method: "POST".into(),
            content_type: Some(content_type.to_string()),
            body,
        }
    }
    fn is_get(&self) -> bool {
        self.method.eq_ignore_ascii_case("GET")
    }
}

/// Fetch one document. Synchronous (labeled limit); callers run it
/// on navigation. Supports file/data/http/https only.
pub fn fetch(url: &str) -> FetchResult<Fetched> {
    fetch_kind(
        url,
        FetchKind::Document,
        &HttpRequest::get(),
        &RequestContext::navigation(),
    )
}

/// Top-level navigation initiated from another page (link
/// click): SameSite=Strict cookies are withheld cross-site,
/// Lax cookies are sent on the GET, as in real browsers.
pub fn fetch_from(url: &str, initiator_url: &str) -> FetchResult<Fetched> {
    let ctx = RequestContext {
        top_level_host: parse_absolute(initiator_url).map(|u| u.host),
        top_level_navigation: true,
    };
    fetch_kind(url, FetchKind::Document, &HttpRequest::get(), &ctx)
}

/// Fetch a document with an explicit method/body (form POST).
/// Only http/https carry a body; file/data refuse non-GET.
pub fn fetch_request(url: &str, request: &HttpRequest) -> FetchResult<Fetched> {
    fetch_kind(
        url,
        FetchKind::Document,
        request,
        &RequestContext::navigation(),
    )
}

/// Fetch a text subresource (external CSS/JS, JS `fetch()`).
/// Same transports and caps as [`fetch`], but CSS/JS/JSON/plain
/// text content types are accepted and binary is refused.
pub fn fetch_subresource(url: &str) -> FetchResult<Fetched> {
    fetch_kind(
        url,
        FetchKind::Subresource,
        &HttpRequest::get(),
        &RequestContext::subresource(None),
    )
}

/// Subresource fetch that knows its top-level document, so
/// third-party cookie rules can apply.
pub fn fetch_subresource_from(url: &str, top_level_url: &str) -> FetchResult<Fetched> {
    fetch_kind(
        url,
        FetchKind::Subresource,
        &HttpRequest::get(),
        &RequestContext::subresource(Some(top_level_url)),
    )
}

fn fetch_kind(
    url: &str,
    kind: FetchKind,
    request: &HttpRequest,
    ctx: &RequestContext,
) -> FetchResult<Fetched> {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("data:") {
        if !request.is_get() {
            return Err(FetchError::Unsupported(
                "only GET can load a data: URL".into(),
            ));
        }
        return fetch_data(url, kind);
    }
    let parsed = parse_absolute(url)
        .ok_or_else(|| FetchError::Unsupported(format!("not a valid URL: {url}")))?;
    match parsed.scheme.as_str() {
        "file" => {
            if !request.is_get() {
                return Err(FetchError::Unsupported(
                    "only GET can load a file: URL".into(),
                ));
            }
            fetch_file(&parsed, kind)
        }
        "http" | "https" => fetch_http(&parsed.display(), kind, request, ctx),
        other => Err(FetchError::Unsupported(format!(
            "scheme {other}:// cannot be loaded by the engine yet"
        ))),
    }
}

fn fetch_data(url: &str, kind: FetchKind) -> FetchResult<Fetched> {
    let rest = &url[5..];
    let (meta, data) = rest
        .split_once(',')
        .ok_or_else(|| FetchError::Unsupported("malformed data URL (no comma)".into()))?;
    let meta_lower = meta.to_ascii_lowercase();
    let mime = meta_lower.split(';').next().unwrap_or("").trim();
    let is_html = match mime {
        "" | "text/plain" => false,
        "text/html" | "application/xhtml+xml" => true,
        other
            if kind == FetchKind::Subresource
                && (other.starts_with("text/")
                    || matches!(
                        other,
                        "application/javascript" | "application/ecmascript" | "application/json"
                    )) =>
        {
            false
        }
        other => {
            return Err(FetchError::Unsupported(format!(
                "data:{other} cannot be rendered; only text/html and text/plain data URLs"
            )))
        }
    };
    let bytes = if meta_lower.ends_with(";base64") {
        base64_decode(data)
            .ok_or_else(|| FetchError::Unsupported("invalid base64 in data URL".into()))?
    } else {
        percent_decode_bytes(data)
    };
    if bytes.len() > MAX_BODY_BYTES {
        return Err(FetchError::TooLarge);
    }
    Ok(Fetched {
        final_url: url.to_string(),
        status: 200,
        content_type: if mime.is_empty() {
            "text/plain".into()
        } else {
            mime.to_string()
        },
        body: decode_body(&bytes, charset_of(&meta_lower)),
        is_html,
        truncated: false,
        from_cache: false,
    })
}

fn fetch_file(parsed: &crate::url::ParsedUrl, kind: FetchKind) -> FetchResult<Fetched> {
    if !parsed.host.is_empty() && parsed.host != "localhost" {
        return Err(FetchError::Unsupported(
            "file:// URLs with a remote host are not loaded".into(),
        ));
    }
    let path = String::from_utf8_lossy(&percent_decode_bytes(&parsed.path)).into_owned();
    // file:///C:/path parses to path "/C:/path"; the filesystem
    // path is "C:/path".
    let path = if path.len() >= 3
        && path.as_bytes()[0] == b'/'
        && path.as_bytes()[1].is_ascii_alphabetic()
        && path.as_bytes()[2] == b':'
    {
        path[1..].to_string()
    } else {
        path
    };
    let meta = std::fs::metadata(&path).map_err(io_err)?;
    if meta.is_dir() {
        // Directory listing as a simple link page (real, labeled).
        let mut items = String::new();
        let mut entries: Vec<_> = std::fs::read_dir(&path)
            .map_err(io_err)?
            .filter_map(|e| e.ok())
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries.iter().take(500) {
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            items.push_str(&format!(
                "<li><a href=\"{}\">{}{}</a></li>",
                escape_html(&name.replace(' ', "%20")),
                escape_html(&name),
                if is_dir { "/" } else { "" }
            ));
        }
        return Ok(Fetched {
            final_url: parsed.display(),
            status: 200,
            content_type: "text/html".into(),
            body: format!(
                "<html><head><title>Index of {}</title></head><body>\
                 <h1>Index of {}</h1><p>Local directory listing generated by Crabby Browser.</p>\
                 <ul>{}</ul></body></html>",
                escape_html(&path),
                escape_html(&path),
                items
            ),
            is_html: true,
            truncated: entries.len() > 500,
            from_cache: false,
        });
    }
    let bytes = std::fs::read(&path).map_err(io_err)?;
    let truncated = bytes.len() > MAX_BODY_BYTES;
    let bytes = &bytes[..bytes.len().min(MAX_BODY_BYTES)];
    let lower_path = path.to_ascii_lowercase();
    let is_html = lower_path.ends_with(".html")
        || lower_path.ends_with(".htm")
        || lower_path.ends_with(".xhtml")
        || sniff_html(bytes);
    if kind == FetchKind::Subresource && bytes.contains(&0) {
        return Err(FetchError::Unsupported(format!(
            "{path} is not a text subresource"
        )));
    }
    if kind == FetchKind::Document
        && !is_html
        && !lower_path.ends_with(".txt")
        && !lower_path.ends_with(".md")
        && bytes.contains(&0)
    {
        return Err(FetchError::Unsupported(format!(
            "{path} does not look like HTML or text; the engine cannot render it yet"
        )));
    }
    Ok(Fetched {
        final_url: parsed.display(),
        status: 200,
        content_type: if is_html && kind == FetchKind::Document {
            "text/html"
        } else {
            "text/plain"
        }
        .into(),
        body: decode_body(bytes, None),
        is_html: is_html && kind == FetchKind::Document,
        truncated,
        from_cache: false,
    })
}

fn sniff_html(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    let head = head.trim_start();
    head.starts_with("<!doctype html")
        || head.starts_with("<html")
        || head.starts_with("<head")
        || head.starts_with("<body")
}

fn charset_of(content_type: &str) -> Option<String> {
    content_type
        .split(';')
        .filter_map(|p| p.trim().strip_prefix("charset="))
        .next()
        .map(|c| c.trim_matches('"').to_ascii_lowercase())
}

/// UTF-8, or windows-1252/latin-1 mapping for legacy pages.
/// Other charsets decode lossy (labeled limit in README).
pub fn decode_body(bytes: &[u8], charset: Option<String>) -> String {
    let charset = charset.unwrap_or_default();
    if charset.contains("1252") || charset.contains("latin") || charset.contains("iso-8859") {
        return bytes
            .iter()
            .map(|&b| match b {
                0x80 => '\u{20ac}',
                0x82 => '\u{201a}',
                0x83 => '\u{0192}',
                0x84 => '\u{201e}',
                0x85 => '\u{2026}',
                0x86 => '\u{2020}',
                0x87 => '\u{2021}',
                0x88 => '\u{02c6}',
                0x89 => '\u{2030}',
                0x8a => '\u{0160}',
                0x8b => '\u{2039}',
                0x8c => '\u{0152}',
                0x8e => '\u{017d}',
                0x91 => '\u{2018}',
                0x92 => '\u{2019}',
                0x93 => '\u{201c}',
                0x94 => '\u{201d}',
                0x95 => '\u{2022}',
                0x96 => '\u{2013}',
                0x97 => '\u{2014}',
                0x98 => '\u{02dc}',
                0x99 => '\u{2122}',
                0x9a => '\u{0161}',
                0x9b => '\u{203a}',
                0x9c => '\u{0153}',
                0x9e => '\u{017e}',
                0x9f => '\u{0178}',
                _ => b as char,
            })
            .collect();
    }
    // Honor a <meta charset=...> in the first kilobyte.
    if charset.is_empty() {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).to_ascii_lowercase();
        if let Some(pos) = head.find("charset") {
            let tail = &head[pos..];
            if tail.contains("1252") || tail.contains("latin") || tail.contains("iso-8859") {
                return decode_body(bytes, Some("windows-1252".into()));
            }
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// HTTP proxy from the environment (`HTTPS_PROXY`/`HTTP_PROXY`/
/// `ALL_PROXY`, `NO_PROXY` honored). Credentials are held only as
/// a ready-to-send Basic value and never logged or displayed.
#[derive(Clone)]
struct Proxy {
    host: String,
    port: u16,
    authorization: Option<String>,
}

impl fmt::Debug for Proxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Proxy({}:{}, auth={})",
            self.host,
            self.port,
            self.authorization.is_some()
        )
    }
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0] as u32,
            *chunk.get(1).unwrap_or(&0) as u32,
            *chunk.get(2).unwrap_or(&0) as u32,
        ];
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn parse_proxy(raw: &str) -> Option<Proxy> {
    let rest = raw
        .strip_prefix("http://")
        .or_else(|| raw.strip_prefix("https://"))
        .unwrap_or(raw);
    let authority = rest.split('/').next().unwrap_or("");
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((user, hp)) => (Some(user), hp),
        None => (None, authority),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().ok()?),
        None => (hostport.to_string(), 3128),
    };
    if host.is_empty() {
        return None;
    }
    let authorization = userinfo.map(|user| {
        let decoded = String::from_utf8_lossy(&percent_decode_bytes(user)).into_owned();
        format!("Basic {}", base64_encode(decoded.as_bytes()))
    });
    Some(Proxy {
        host,
        port,
        authorization,
    })
}

fn proxy_from_env(scheme: &str, host: &str) -> Option<Proxy> {
    if host == "localhost" || host == "127.0.0.1" || host == "::1" {
        return None;
    }
    if let Ok(no_proxy) = std::env::var("NO_PROXY").or_else(|_| std::env::var("no_proxy")) {
        for entry in no_proxy.split(',') {
            let entry = entry.trim().trim_start_matches('.');
            if !entry.is_empty() && (host == entry || host.ends_with(&format!(".{entry}"))) {
                return None;
            }
        }
    }
    for name in [
        format!("{}_proxy", scheme),
        format!("{}_PROXY", scheme.to_ascii_uppercase()),
        "all_proxy".to_string(),
        "ALL_PROXY".to_string(),
    ] {
        if let Ok(value) = std::env::var(&name) {
            if !value.trim().is_empty() {
                return parse_proxy(value.trim());
            }
        }
    }
    None
}

fn tcp_connect(host: &str, port: u16) -> FetchResult<TcpStream> {
    let mut last_err: Option<std::io::Error> = None;
    for addr in (host, port).to_socket_addrs().map_err(io_err)? {
        match TcpStream::connect_timeout(&addr, FETCH_TIMEOUT) {
            Ok(stream) => {
                stream
                    .set_read_timeout(Some(FETCH_TIMEOUT))
                    .map_err(io_err)?;
                stream
                    .set_write_timeout(Some(FETCH_TIMEOUT))
                    .map_err(io_err)?;
                return Ok(stream);
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(io_err(last_err.unwrap_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, "host did not resolve")
    })))
}

/// Open a CONNECT tunnel through `proxy` to host:port.
fn proxy_tunnel(proxy: &Proxy, host: &str, port: u16) -> FetchResult<TcpStream> {
    let mut stream = tcp_connect(&proxy.host, proxy.port)?;
    let mut request = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n");
    if let Some(auth) = &proxy.authorization {
        request.push_str(&format!("Proxy-Authorization: {auth}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).map_err(io_err)?;
    // Byte-wise header read so no TLS bytes are swallowed.
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).map_err(io_err)? == 0 || head.len() > 16384 {
            return Err(FetchError::Io("proxy closed during CONNECT".into()));
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head);
    if !head.contains(" 200 ") && !head.contains(" 200\r") {
        let status = head.lines().next().unwrap_or("").to_string();
        return Err(FetchError::Io(format!("proxy refused CONNECT: {status}")));
    }
    Ok(stream)
}

fn fetch_http(
    url: &str,
    kind: FetchKind,
    request: &HttpRequest,
    ctx: &RequestContext,
) -> FetchResult<Fetched> {
    let scheme = url.split("://").next().unwrap_or("http");
    let host = parse_absolute(url).map(|u| u.host).unwrap_or_default();
    let proxy = proxy_from_env(scheme, &host);
    fetch_http_via_ctx(url, 0, proxy.as_ref(), kind, request, ctx)
}

/// Test-facing wrapper (proxy tests): plain navigation GET.
#[cfg(test)]
fn fetch_http_via(
    url: &str,
    redirects: usize,
    proxy: Option<&Proxy>,
    kind: FetchKind,
) -> FetchResult<Fetched> {
    fetch_http_via_ctx(
        url,
        redirects,
        proxy,
        kind,
        &HttpRequest::get(),
        &RequestContext::navigation(),
    )
}

/// Build a `Fetched` from response parts. `body` must already be
/// content-encoding-decoded.
fn fetched_from_parts(
    url: &str,
    status: u16,
    headers: &[(String, String)],
    body: &[u8],
    kind: FetchKind,
    from_cache: bool,
) -> FetchResult<Fetched> {
    let content_type = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.to_ascii_lowercase())
        .unwrap_or_default();
    let mime = content_type.split(';').next().unwrap_or("").trim();
    let is_html = match mime {
        "text/html" | "application/xhtml+xml" => kind == FetchKind::Document,
        "text/plain" => false,
        "" => kind == FetchKind::Document && sniff_html(body),
        other
            if kind == FetchKind::Subresource
                && (other.starts_with("text/")
                    || matches!(
                        other,
                        "application/javascript" | "application/ecmascript" | "application/json"
                    )) =>
        {
            false
        }
        other => {
            return Err(FetchError::Unsupported(format!(
                "content type {other} cannot be rendered by the engine slice yet"
            )))
        }
    };
    let truncated = body.len() > MAX_BODY_BYTES;
    let body_bytes = &body[..body.len().min(MAX_BODY_BYTES)];
    Ok(Fetched {
        final_url: url.to_string(),
        status,
        content_type: if mime.is_empty() {
            "text/html".into()
        } else {
            mime.to_string()
        },
        body: decode_body(body_bytes, charset_of(&content_type)),
        is_html,
        truncated,
        from_cache,
    })
}

fn fetch_http_via_ctx(
    url: &str,
    redirects: usize,
    proxy: Option<&Proxy>,
    kind: FetchKind,
    request: &HttpRequest,
    ctx: &RequestContext,
) -> FetchResult<Fetched> {
    if redirects > MAX_REDIRECTS {
        return Err(FetchError::Unsupported("too many redirects".into()));
    }
    let parsed = parse_absolute(url)
        .ok_or_else(|| FetchError::Unsupported(format!("not a valid URL: {url}")))?;
    let secure = parsed.scheme == "https";
    let port = parsed.port.unwrap_or(if secure { 443 } else { 80 });
    let now = crate::netstate::now_unix();

    // HTTP cache: fresh GET entries never touch the network;
    // stale ones revalidate with their validators.
    let mut stale_entry: Option<crate::netstate::CacheEntry> = None;
    if request.is_get() {
        let lookup = lock_net().cache.lookup(url, now);
        match lookup {
            crate::netstate::CacheLookup::Fresh(entry) => {
                return fetched_from_parts(
                    url,
                    entry.status,
                    &entry.headers,
                    &entry.body,
                    kind,
                    true,
                );
            }
            crate::netstate::CacheLookup::Stale(entry) => stale_entry = Some(entry),
            crate::netstate::CacheLookup::Miss => {}
        }
    }

    let mut path = parsed.path.clone();
    if let Some(q) = &parsed.query {
        path.push('?');
        path.push_str(q);
    }
    let host_header = match parsed.port {
        Some(p) => format!("{}:{p}", parsed.host),
        None => parsed.host.clone(),
    };
    let target = if !secure && proxy.is_some() {
        url.to_string() // absolute-form for HTTP proxies
    } else {
        path.clone()
    };
    let proxy_auth = match (secure, proxy) {
        (false, Some(p)) => p
            .authorization
            .as_ref()
            .map(|a| format!("Proxy-Authorization: {a}\r\n"))
            .unwrap_or_default(),
        _ => String::new(),
    };
    let accept = match kind {
        FetchKind::Document => "text/html,application/xhtml+xml,text/plain;q=0.9,*/*;q=0.1",
        FetchKind::Subresource => "text/css,text/javascript,application/javascript,application/json,text/plain;q=0.9,*/*;q=0.1",
    };
    let cookie_header = {
        let state = lock_net();
        let cookie_ctx = state.context(
            ctx.top_level_host.clone(),
            ctx.top_level_navigation,
            request.is_get(),
        );
        state.cookies.cookie_header(url, &cookie_ctx, now)
    };
    let mut head = format!(
        "{} {target} HTTP/1.1\r\nHost: {host_header}\r\n{proxy_auth}\
         User-Agent: CrabbyBrowser/0.1 (pure Rust engine; JS subset)\r\n\
         Accept: {accept}\r\n\
         Accept-Encoding: gzip, deflate\r\nAccept-Language: en\r\n",
        request.method.to_ascii_uppercase()
    );
    if let Some(cookie) = &cookie_header {
        head.push_str(&format!("Cookie: {cookie}\r\n"));
    }
    if let Some(stale) = &stale_entry {
        if let Some(etag) = &stale.etag {
            head.push_str(&format!("If-None-Match: {etag}\r\n"));
        }
        if let Some(lm) = &stale.last_modified {
            head.push_str(&format!("If-Modified-Since: {lm}\r\n"));
        }
    }
    if !request.is_get() || !request.body.is_empty() {
        if let Some(ct) = &request.content_type {
            head.push_str(&format!("Content-Type: {ct}\r\n"));
        }
        head.push_str(&format!("Content-Length: {}\r\n", request.body.len()));
    }
    head.push_str("Connection: close\r\n\r\n");
    let mut wire = head.into_bytes();
    wire.extend_from_slice(&request.body);

    let raw = if secure {
        // Existing foundation TLS 1.3 client: system roots,
        // hostname verification, ALPN http/1.1. No downgrade.
        let roots = foundation::tls_client::RootStore::system_cached()
            .map_err(|e| FetchError::Tls(e.to_string()))?;
        let mut config = foundation::tls_client::TlsConnectConfig::new(roots);
        config.timeout = Some(FETCH_TIMEOUT);
        let mut stream = match proxy {
            Some(proxy) => {
                let tcp = proxy_tunnel(proxy, &parsed.host, port)?;
                foundation::tls_client::TlsStream::connect_over(tcp, &parsed.host, &config)
                    .map_err(|e| FetchError::Tls(e.to_string()))?
            }
            None => foundation::tls_client::TlsStream::connect(&parsed.host, port, &config)
                .map_err(|e| FetchError::Tls(e.to_string()))?,
        };
        stream.write_all(&wire).map_err(io_err)?;
        read_capped(&mut stream)?
    } else {
        let (connect_host, connect_port) = match proxy {
            Some(p) => (p.host.as_str(), p.port),
            None => (parsed.host.as_str(), port),
        };
        let mut stream = tcp_connect(connect_host, connect_port)?;
        stream.write_all(&wire).map_err(io_err)?;
        read_capped(&mut stream)?
    };
    let response = parse_http_response(&raw)?;

    // Cookies are stored from every response, redirects included,
    // before any status handling (a login 302 sets the session).
    {
        let mut state = lock_net();
        let cookie_ctx = state.context(
            ctx.top_level_host.clone(),
            ctx.top_level_navigation,
            request.is_get(),
        );
        let mut stored_any = false;
        for (name, value) in &response.headers {
            if name.eq_ignore_ascii_case("set-cookie") {
                stored_any |= state
                    .cookies
                    .store_from_header(url, value, &cookie_ctx, now);
            }
        }
        if stored_any {
            state.save_cookies();
        }
    }

    if response.status == 304 {
        if let Some(entry) = lock_net().cache.revalidated(url, &response.headers, now) {
            return fetched_from_parts(url, entry.status, &entry.headers, &entry.body, kind, true);
        }
        return Err(FetchError::Http {
            status: 304,
            reason: "Not Modified (no cached entry to reuse)".into(),
        });
    }

    if matches!(response.status, 301 | 302 | 303 | 307 | 308) {
        if let Some(location) = response.header("location") {
            let next = resolve_url(url, location)
                .ok_or_else(|| FetchError::Unsupported("bad redirect location".into()))?;
            if is_blocked_link(&next) {
                return Err(FetchError::Unsupported(
                    "redirect to a blocked scheme was refused".into(),
                ));
            }
            // 303 always becomes GET; 301/302 turn POST into GET
            // (browser behavior); 307/308 preserve method + body.
            let next_request = if response.status == 303
                || (matches!(response.status, 301 | 302) && !request.is_get())
            {
                HttpRequest::get()
            } else {
                request.clone()
            };
            return fetch_http_via_ctx(&next, redirects + 1, proxy, kind, &next_request, ctx);
        }
    }
    if !(200..300).contains(&response.status) {
        return Err(FetchError::Http {
            status: response.status,
            reason: response.reason,
        });
    }
    // Content-Encoding: gzip/deflate decoded by the own inflate
    // (stacked encodings unwound in reverse order, output capped).
    let mut response_body = response.body.clone();
    if let Some(enc) = response.header("content-encoding") {
        let encodings: Vec<&str> = enc.split(',').map(|e| e.trim()).collect();
        for encoding in encodings.iter().rev() {
            response_body =
                crate::gzip::decode_content_encoding(encoding, &response_body, 8 * 1024 * 1024)
                    .map_err(FetchError::Unsupported)?;
        }
    }
    if request.is_get() {
        // Store the decoded body; netstate strips Set-Cookie and
        // Content-Encoding so a cache hit never replays either.
        lock_net().cache.store(
            url,
            response.status,
            &response.headers,
            &response_body,
            now,
            false,
        );
    } else {
        // Successful unsafe method invalidates the target URI
        // (RFC 9111 4.4).
        lock_net().cache.invalidate(url);
    }
    fetched_from_parts(
        url,
        response.status,
        &response.headers,
        &response_body,
        kind,
        false,
    )
}

fn read_capped(stream: &mut dyn Read) -> FetchResult<Vec<u8>> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 16384];
    loop {
        // Stop as soon as the response is complete per its
        // framing, instead of waiting for EOF: keep-alive servers
        // may hold the socket open despite Connection: close.
        if response_complete(&raw) {
            break;
        }
        let n = stream.read(&mut buf).map_err(io_err)?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        if raw.len() > MAX_BODY_BYTES + 256 * 1024 {
            break;
        }
    }
    Ok(raw)
}

/// Is `raw` a complete HTTP response (headers plus a body that
/// satisfies Content-Length or the chunked terminator)?
fn response_complete(raw: &[u8]) -> bool {
    let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&raw[..split]).to_ascii_lowercase();
    let body_len = raw.len() - (split + 4);
    if head.contains("transfer-encoding:") && head.contains("chunked") {
        // Terminal chunk, with or without trailers.
        let body = &raw[split + 4..];
        return body.ends_with(b"\r\n0\r\n\r\n")
            || body.starts_with(b"0\r\n\r\n")
            || body.windows(5).any(|w| w == b"\r\n0\r\n") && body.ends_with(b"\r\n\r\n");
    }
    for line in head.lines() {
        if let Some(value) = line.strip_prefix("content-length:") {
            if let Ok(len) = value.trim().parse::<usize>() {
                return body_len >= len;
            }
        }
    }
    // No framing headers: only EOF completes the response,
    // except bodyless statuses.
    let status: u16 = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    status == 204 || status == 304 || (100..200).contains(&status)
}

#[derive(Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

pub fn parse_http_response(raw: &[u8]) -> FetchResult<HttpResponse> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| FetchError::Io("malformed HTTP response (no header end)".into()))?;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.lines();
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.splitn(3, ' ');
    let _version = parts.next();
    let status: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| FetchError::Io(format!("bad HTTP status line: {status_line:?}")))?;
    let reason = parts.next().unwrap_or("").to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_string(), value.trim().to_string()))
        })
        .collect();
    let mut body = raw[split + 4..].to_vec();
    let header = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    };
    if header("transfer-encoding")
        .map(|v| v.to_ascii_lowercase().contains("chunked"))
        .unwrap_or(false)
    {
        body = decode_chunked(&body)?;
    } else if let Some(len) = header("content-length").and_then(|v| v.parse::<usize>().ok()) {
        body.truncate(len);
    }
    Ok(HttpResponse {
        status,
        reason,
        headers,
        body,
    })
}

pub fn decode_chunked(data: &[u8]) -> FetchResult<Vec<u8>> {
    let mut out = Vec::new();
    let mut pos = 0;
    loop {
        let line_end = data[pos..]
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| FetchError::Io("truncated chunk header".into()))?;
        let line = String::from_utf8_lossy(&data[pos..pos + line_end]).into_owned();
        let size = usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| FetchError::Io(format!("bad chunk size: {line}")))?;
        pos += line_end + 2;
        if size == 0 {
            break;
        }
        if pos + size > data.len() {
            return Err(FetchError::Io("truncated chunk body".into()));
        }
        out.extend_from_slice(&data[pos..pos + size]);
        pos += size + 2; // body + CRLF
        if pos > data.len() {
            break;
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    const ARTICLE: &str = include_str!("../tests/fixtures/article.html");
    const MALFORMED: &str = include_str!("../tests/fixtures/malformed.html");

    /// Accept with a deadline. The HTTPS tests' client may error
    /// before connecting (no system CA bundle on Windows / in the
    /// Nix sandbox), so a blocking accept() + join() would hang
    /// the whole suite there.
    fn accept_timeout(listener: &TcpListener) -> Option<TcpStream> {
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    return Some(stream);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if std::time::Instant::now() >= deadline {
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return None,
            }
        }
    }

    fn laid_out(html: &str, base: &str) -> (Document, Layout) {
        let doc = parse_html(html, base);
        let layout = layout_document(&doc, 900.0, 1.0, &approx_measure);
        (doc, layout)
    }

    #[test]
    fn parses_dom_title_entities_and_notes() {
        let doc = parse_html(ARTICLE, "https://example.com/news/tide.html");
        assert_eq!(doc.title, "Tide Pools & Crabs");
        assert_eq!(doc.script_count, 1);
        assert_eq!(doc.image_count, 1);
        assert!(doc.notes.iter().any(|n| n.contains("script")));
        assert!(doc.notes.iter().any(|n| n.contains("stylesheet")));
        assert!(doc.notes.iter().any(|n| n.contains("image")));
        assert!(doc.plain_text().contains("determined tenant"));
        assert!(!doc.plain_text().contains("trackEverything"));
    }

    #[test]
    fn malformed_html_recovers() {
        let (doc, layout) = laid_out(MALFORMED, "file:///tmp/malformed.html");
        assert_eq!(doc.title, "Broken <Page>");
        let text = layout.text_runs().join(" ");
        assert!(text.contains("Still renders"), "{text}");
        assert!(text.contains("First paragraph"), "{text}");
        assert!(text.contains("three"), "{text}");
        assert!(text.contains("unclosed"), "{text}");
        assert_eq!(
            doc.links(),
            vec![(
                "bare-attribute link".to_string(),
                "file:///tmp/next.html".to_string()
            )]
        );
    }

    #[test]
    fn css_cascade_specificity_and_display_none() {
        let html = r#"<html><head><style>
            p { color: red; font-size: 14px; }
            .big { font-size: 22px; }
            #hero { color: blue; }
            div p { color: green; }
            .gone { display: none; }
            </style></head><body><div>
            <p id="hero" class="big">Hero text</p>
            <p class="gone">Invisible text</p>
            </div></body></html>"#;
        let (_doc, layout) = laid_out(html, "https://example.com/");
        let hero = layout
            .items
            .iter()
            .find_map(|p| match p {
                Paint::Text {
                    text, size, color, ..
                } if text == "Hero" => Some((*size, *color)),
                _ => None,
            })
            .expect("hero run");
        assert_eq!(hero.0, 22.0, "class beats tag for font-size");
        assert_eq!(hero.1, CssColor::rgb(0, 0, 255), "id beats descendant");
        assert!(!layout.text_runs().join(" ").contains("Invisible"));
    }

    #[test]
    fn layout_wraps_links_and_boxes() {
        let (doc, layout) = laid_out(ARTICLE, "https://example.com/news/tide.html");
        assert!(layout.height > 400.0, "height {}", layout.height);
        assert_eq!(layout.background, Some(CssColor::rgb(0xfd, 0xfa, 0xf3)));
        // Card background + note background + image placeholder.
        let fills = layout
            .items
            .iter()
            .filter(|p| matches!(p, Paint::Fill { .. }))
            .count();
        assert!(fills >= 3, "fills {fills}");
        let text = layout.text_runs().join(" ");
        assert!(text.contains("[Image:"), "{text}");
        assert!(!text.contains("You should not see"), "{text}");
        // Relative and absolute links resolve and hit-test.
        let urls: Vec<&str> = layout.links.iter().map(|l| l.url.as_str()).collect();
        assert!(
            urls.contains(&"https://example.com/news/guide.html"),
            "{urls:?}"
        );
        assert!(urls.contains(&"https://example.com/report"), "{urls:?}");
        assert!(urls.contains(&"https://example.com/about"), "{urls:?}");
        let hit = layout.links.first().unwrap();
        assert_eq!(
            layout.link_at(hit.x + 1.0, hit.y + 1.0),
            Some(hit.url.as_str())
        );
        assert_eq!(layout.link_at(-5.0, -5.0), None);
        // Reader fallback drops nav, keeps article paragraphs.
        let reader = doc.reader_paragraphs().join("\n");
        assert!(reader.contains("quiet winter"), "{reader}");
        assert!(!reader.contains("Home About"), "{reader}");
        assert!(!reader.contains("You should not see"), "{reader}");
        // #note background: rgb() with spaces in `background:` shorthand.
        assert!(layout.items.iter().any(|p| matches!(
            p,
            Paint::Fill { color, .. } if *color == CssColor::rgb(255, 243, 214)
        )));
    }

    #[test]
    fn inline_style_and_colors() {
        assert_eq!(CssColor::parse("#f60"), Some(CssColor::rgb(255, 102, 0)));
        assert_eq!(
            CssColor::parse("rgba(10, 20, 30, 0.5)"),
            Some(CssColor {
                r: 10,
                g: 20,
                b: 30,
                a: 128
            })
        );
        assert_eq!(CssColor::parse("navy"), Some(CssColor::rgb(0, 0, 128)));
        assert_eq!(CssColor::parse("not-a-color"), None);
        let (_d, layout) = laid_out(
            r#"<body><p style="color: #123456; font-size: 20px; text-align: center">Centered</p></body>"#,
            "https://example.com/",
        );
        let run = layout.items.iter().find_map(|p| match p {
            Paint::Text {
                text,
                x,
                size,
                color,
                ..
            } if text == "Centered" => Some((*x, *size, *color)),
            _ => None,
        });
        let (x, size, color) = run.expect("centered run");
        assert_eq!(size, 20.0);
        assert_eq!(color, CssColor::rgb(0x12, 0x34, 0x56));
        assert!(x > 300.0, "centered x {x}");
    }

    #[test]
    fn resolve_url_cases() {
        let base = "https://example.com/a/b/page.html?q=1";
        assert_eq!(
            resolve_url(base, "next.html").as_deref(),
            Some("https://example.com/a/b/next.html")
        );
        assert_eq!(
            resolve_url(base, "../up.html").as_deref(),
            Some("https://example.com/a/up.html")
        );
        assert_eq!(
            resolve_url(base, "/root").as_deref(),
            Some("https://example.com/root")
        );
        assert_eq!(
            resolve_url(base, "//cdn.example.com/x").as_deref(),
            Some("https://cdn.example.com/x")
        );
        assert_eq!(
            resolve_url(base, "#frag").as_deref(),
            Some("https://example.com/a/b/page.html?q=1#frag")
        );
        assert_eq!(resolve_url(base, "javascript:alert(1)"), None);
        assert_eq!(resolve_url(base, "mailto:a@example.com"), None);
        assert!(is_blocked_link("data:text/html,hi"));
        assert!(!is_blocked_link("https://example.com/"));
    }

    #[test]
    fn entities_decode() {
        assert_eq!(
            decode_entities("a &amp; b &#65; &#x42; &mdash; &unknown;"),
            "a & b A B \u{2014} &unknown;"
        );
    }

    #[test]
    fn data_urls_html_plain_base64_and_refusals() {
        let html = fetch("data:text/html,%3Ch1%3EHi%3C/h1%3E").unwrap();
        assert!(html.is_html);
        assert_eq!(html.body, "<h1>Hi</h1>");
        let plain = fetch("data:,hello%20world").unwrap();
        assert!(!plain.is_html);
        assert_eq!(plain.body, "hello world");
        let b64 = fetch("data:text/html;base64,PGgxPkJhc2U2NDwvaDE+").unwrap();
        assert_eq!(b64.body, "<h1>Base64</h1>");
        assert!(fetch("data:image/png;base64,iVBORw==").is_err());
        assert!(fetch("data:text/html").is_err());
    }

    #[test]
    fn file_urls_and_directory_listing() {
        let dir = std::env::temp_dir().join(format!("crabby-engine-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("page.html");
        std::fs::write(&file, "<h1>Local page</h1>").unwrap();
        let fetched = fetch(&format!("file://{}", file.display())).unwrap();
        assert!(fetched.is_html);
        assert!(fetched.body.contains("Local page"));
        let listing = fetch(&format!("file://{}/", dir.display())).unwrap();
        assert!(listing.body.contains("page.html"), "{}", listing.body);
        assert!(fetch("file:///definitely/not/here.html").is_err());
        assert!(fetch("file://evil.example/etc/passwd").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn http_response_and_chunked_parsing() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
                    Transfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let resp = parse_http_response(raw).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"hello world");
        assert_eq!(
            resp.header("content-type"),
            Some("text/html; charset=utf-8")
        );
    }

    #[test]
    fn http_fetch_against_local_server_with_redirect() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap();
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                if request.contains("/old") {
                    stream
                        .write_all(
                            b"HTTP/1.1 302 Found\r\nLocation: /new\r\nContent-Length: 0\r\n\r\n",
                        )
                        .unwrap();
                } else {
                    let body = "<html><head><title>Local</title></head>\
                                <body><h1>Served</h1></body></html>";
                    stream
                        .write_all(
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\
                                 Content-Length: {}\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .unwrap();
                }
            }
        });
        let fetched = fetch(&format!("http://127.0.0.1:{port}/old")).unwrap();
        assert_eq!(fetched.final_url, format!("http://127.0.0.1:{port}/new"));
        assert!(fetched.body.contains("Served"));
        server.join().unwrap();
    }

    #[test]
    fn https_to_plain_http_server_fails_without_downgrade() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            if let Some(mut stream) = accept_timeout(&listener) {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi");
            }
        });
        let err = fetch(&format!("https://127.0.0.1:{port}/")).unwrap_err();
        assert!(matches!(err, FetchError::Tls(_)), "{err}");
        server.join().unwrap();
    }

    #[test]
    fn http_via_proxy_uses_absolute_form_and_auth() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            assert!(
                request.starts_with("GET http://example.com/page HTTP/1.1"),
                "{request}"
            );
            assert!(request.contains("Proxy-Authorization: Basic "), "{request}");
            let body = "<h1>Via proxy</h1>";
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\
                         Content-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .unwrap();
        });
        let proxy = parse_proxy(&format!("http://user:pass@127.0.0.1:{port}")).unwrap();
        assert!(!format!("{proxy:?}").contains("pass"));
        let fetched = fetch_http_via(
            "http://example.com/page",
            0,
            Some(&proxy),
            FetchKind::Document,
        )
        .unwrap();
        assert!(fetched.body.contains("Via proxy"));
        server.join().unwrap();
    }

    #[test]
    fn https_via_proxy_connect_tunnel_then_tls() {
        // Proxy accepts CONNECT, then speaks plaintext: TLS must
        // fail (proves tunnel + no downgrade), not succeed.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            // Client may error before connecting (no CA bundle);
            // then there is no CONNECT to assert on.
            let Some(mut stream) = accept_timeout(&listener) else {
                return;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            assert!(
                request.starts_with("CONNECT example.com:443 HTTP/1.1"),
                "{request}"
            );
            stream
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .unwrap();
            let _ = stream.read(&mut buf); // ClientHello
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi");
        });
        let proxy = parse_proxy(&format!("http://127.0.0.1:{port}")).unwrap();
        let err = fetch_http_via("https://example.com/", 0, Some(&proxy), FetchKind::Document)
            .unwrap_err();
        assert!(matches!(err, FetchError::Tls(_)), "{err}");
        server.join().unwrap();
    }

    #[test]
    fn http_gzip_body_is_decoded() {
        // gzip.compress of the body below (Python, mtime=0).
        fn unhex(s: &str) -> Vec<u8> {
            (0..s.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
                .collect()
        }
        let gz = unhex("1f8b0800000000000203b3c928c9cdb1b3c9484d4cb1b329c92cc949b573afca2cb0d187b06df4213249f9299540558660c982d41485e4a2c4248582c4f454a00a43a03288027db069006a89d6ae54000000");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            assert!(
                request.contains("Accept-Encoding: gzip, deflate"),
                "{request}"
            );
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\
                 Content-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
                gz.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&gz).unwrap();
        });
        let fetched = fetch(&format!("http://127.0.0.1:{port}/")).unwrap();
        assert!(
            fetched.body.contains("Gzipped crab page"),
            "{}",
            fetched.body
        );
        server.join().unwrap();
    }

    #[test]
    fn external_stylesheet_and_script_load_in_order() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap();
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                let (mime, body) = if request.contains("/site.css") {
                    ("text/css", "h1 { color: rgb(1, 2, 3); }")
                } else {
                    (
                        "text/javascript",
                        "document.getElementById('h').textContent = 'external script ran';",
                    )
                };
                stream
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\n\
                             Content-Length: {}\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .unwrap();
            }
        });
        let html = format!(
            "<html><head><link rel=\"stylesheet\" href=\"/site.css\"></head>\
             <body><h1 id=\"h\">before</h1>\
             <script src=\"/app.js\"></script></body></html>"
        );
        let mut doc = parse_html(&html, &format!("http://127.0.0.1:{port}/index.html"));
        assert_eq!(doc.load_external_stylesheets(), (1, 0));
        assert!(doc
            .notes
            .iter()
            .any(|n| n.contains("external stylesheet(s) loaded")));
        let report = crate::js::run_document_scripts(&mut doc);
        assert_eq!(report.ran, 1, "{:?}", report.errors);
        assert!(doc.plain_text().contains("external script ran"));
        let layout = layout_document(&doc, 900.0, 1.0, &approx_measure);
        assert!(layout.items.iter().any(|p| matches!(
            p,
            Paint::Text { color, .. } if *color == CssColor::rgb(1, 2, 3)
        )));
        server.join().unwrap();
    }

    #[test]
    fn windows_1252_body_decodes() {
        let bytes = [b'c', b'a', b'f', 0xe9, b' ', 0x93, b'x', 0x94];
        assert_eq!(
            decode_body(&bytes, Some("windows-1252".into())),
            "caf\u{e9} \u{201c}x\u{201d}"
        );
    }
    /// Read one HTTP request (headers + Content-Length body).
    fn read_request(stream: &mut TcpStream) -> String {
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&buf[..n]);
            if let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&raw[..split]).into_owned();
                let len = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                if raw.len() >= split + 4 + len {
                    break;
                }
            }
        }
        String::from_utf8_lossy(&raw).into_owned()
    }

    #[test]
    fn cookies_stored_sent_and_cache_hit_against_local_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            // Request 1: /set plants a cookie and is cacheable.
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_request(&mut stream);
            assert!(req.contains("GET /set "), "{req}");
            let body = "<html><body>planted</body></html>";
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\
                         Set-Cookie: crabby_sid=abc123; Path=/; HttpOnly\r\n\
                         Cache-Control: max-age=60\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .unwrap();
            // Request 2: /echo must carry the cookie. (The repeat
            // /set fetch in between is a cache hit: no request.)
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_request(&mut stream);
            assert!(req.contains("GET /echo "), "{req}");
            assert!(req.contains("Cookie: "), "{req}");
            assert!(req.contains("crabby_sid=abc123"), "{req}");
            let body = "<html><body>echo</body></html>";
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\
                         Content-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .unwrap();
        });
        let first = fetch(&format!("http://127.0.0.1:{port}/set")).unwrap();
        assert!(!first.from_cache);
        let second = fetch(&format!("http://127.0.0.1:{port}/set")).unwrap();
        assert!(second.from_cache, "fresh entry must not refetch");
        assert!(second.body.contains("planted"));
        let echo = fetch(&format!("http://127.0.0.1:{port}/echo")).unwrap();
        assert!(echo.body.contains("echo"));
        server.join().unwrap();
    }

    #[test]
    fn cache_revalidates_with_etag_and_304() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_request(&mut stream);
            let body = "<html><body>versioned</body></html>";
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\
                         Cache-Control: max-age=0\r\nETag: \"v42\"\r\n\
                         Content-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .unwrap();
            // Revalidation: conditional request, 304 refresh.
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_request(&mut stream);
            assert!(req.contains("If-None-Match: \"v42\""), "{req}");
            stream
                .write_all(
                    b"HTTP/1.1 304 Not Modified\r\nCache-Control: max-age=60\r\n\
                      ETag: \"v42\"\r\nContent-Length: 0\r\n\r\n",
                )
                .unwrap();
        });
        let url = format!("http://127.0.0.1:{port}/page");
        assert!(!fetch(&url).unwrap().from_cache);
        let revalidated = fetch(&url).unwrap();
        assert!(revalidated.from_cache);
        assert!(revalidated.body.contains("versioned"));
        // Now fresh again: no third request reaches the server.
        assert!(fetch(&url).unwrap().from_cache);
        server.join().unwrap();
    }

    #[test]
    fn form_post_then_303_redirect_with_cookie() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_request(&mut stream);
            assert!(req.starts_with("POST /login HTTP/1.1"), "{req}");
            assert!(
                req.contains("Content-Type: application/x-www-form-urlencoded"),
                "{req}"
            );
            assert!(
                req.contains("user=a%40example.com&pass=secret+word"),
                "{req}"
            );
            stream
                .write_all(
                    b"HTTP/1.1 303 See Other\r\nLocation: /home\r\n\
                      Set-Cookie: crabby_session=xyz; Path=/; HttpOnly\r\n\
                      Content-Length: 0\r\n\r\n",
                )
                .unwrap();
            // 303 turns the follow-up into a GET carrying the
            // session cookie set by the redirect response.
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_request(&mut stream);
            assert!(req.starts_with("GET /home HTTP/1.1"), "{req}");
            assert!(req.contains("crabby_session=xyz"), "{req}");
            let body = "<html><head><title>Home</title></head><body>Welcome</body></html>";
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\
                         Content-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .unwrap();
        });
        let html = format!(
            "<form action=\"http://127.0.0.1:{port}/login\" method=\"post\">\
             <input type=\"email\" name=\"user\">\
             <input type=\"password\" name=\"pass\">\
             <input type=\"submit\" value=\"Sign in\"></form>"
        );
        let doc = parse_html(&html, &format!("http://127.0.0.1:{port}/"));
        let mut form = doc.forms().into_iter().next().unwrap();
        assert!(form.set_value("user", "a@example.com"));
        assert!(form.set_value("pass", "secret word"));
        let fetched = crate::forms::submit_form(&form, None).unwrap();
        assert_eq!(fetched.final_url, format!("http://127.0.0.1:{port}/home"));
        assert!(fetched.body.contains("Welcome"));
        server.join().unwrap();
    }

    #[test]
    fn document_cookie_roundtrip_through_js() {
        let html = "<html><body><p id=\"out\">unset</p><script>\
            document.cookie = 'crabby_js_pref=dark; Path=/';\
            document.getElementById('out').textContent = document.cookie;\
            </script></body></html>";
        let mut doc = parse_html(html, "https://cookies.example.com/");
        let report = crate::js::run_document_scripts(&mut doc);
        assert_eq!(report.errors.len(), 0, "{:?}", report.errors);
        assert!(
            doc.plain_text().contains("crabby_js_pref=dark"),
            "{}",
            doc.plain_text()
        );
        assert!(document_cookie("https://cookies.example.com/").contains("crabby_js_pref=dark"));
    }
}
