//! Own backtracking regular-expression engine (pure Rust, no
//! external crate) for the Crabby JS subset.
//!
//! Supported subset (labeled in `JS_ARCHITECTURE.md`): literals,
//! `.`, character classes (`[a-z]`, `[^...]`, escapes inside),
//! `\d \D \w \W \s \S`, `\b \B`, anchors `^ $`, greedy and lazy
//! quantifiers (`* + ? {n} {n,} {n,m}`), capturing and
//! non-capturing groups, alternation `|`, backreferences `\1`..`\9`,
//! and flags `i` (case-insensitive), `m` (multiline anchors),
//! `s` (dot matches newline). Flags `g`/`y` are state on the JS
//! `RegExp` object (`lastIndex`), handled by the caller in `js.rs`.
//! Lookahead/lookbehind, named groups, unicode property escapes
//! (`\p{...}`) and the `u`/`v` flags are rejected with a
//! SyntaxError-shaped message instead of being silently mis-matched.
//!
//! Matching is over Unicode scalar values (`char`s); reported
//! indices are char indices, which equal JS UTF-16 indices for
//! BMP text (astral characters count once here, twice in JS --
//! labeled subset difference).
//!
//! A step budget bounds backtracking so a hostile pattern such as
//! `(a+)+$` on a long non-matching string errors out instead of
//! hanging the browser (ReDoS guard).

/// Hard backtracking budget per search (labeled limit).
pub const MAX_REGEX_STEPS: u64 = 2_000_000;
/// Pattern length cap (chars).
pub const MAX_PATTERN_CHARS: usize = 4_096;
/// Capture-group cap.
pub const MAX_GROUPS: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    /// Char index of match start.
    pub start: usize,
    /// Char index one past match end.
    pub end: usize,
    /// Capture groups 1..=n as (start, end) char ranges, `None`
    /// when the group did not participate.
    pub groups: Vec<Option<(usize, usize)>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub ignore_case: bool,
    pub multiline: bool,
    pub dot_all: bool,
    pub global: bool,
    pub sticky: bool,
}

impl Flags {
    pub fn parse(text: &str) -> Result<Flags, String> {
        let mut flags = Flags::default();
        for ch in text.chars() {
            let slot = match ch {
                'i' => &mut flags.ignore_case,
                'm' => &mut flags.multiline,
                's' => &mut flags.dot_all,
                'g' => &mut flags.global,
                'y' => &mut flags.sticky,
                'u' | 'v' => {
                    return Err(format!("RegExp flag '{ch}' is not in the Crabby JS subset"))
                }
                'd' => {
                    return Err(
                        "RegExp flag 'd' (match indices) is not in the Crabby JS subset".into(),
                    )
                }
                other => return Err(format!("invalid RegExp flag '{other}'")),
            };
            if *slot {
                return Err(format!("duplicate RegExp flag '{ch}'"));
            }
            *slot = true;
        }
        Ok(flags)
    }

    pub fn to_string_canonical(&self) -> String {
        // JS orders flags d g i m s u v y.
        let mut out = String::new();
        if self.global {
            out.push('g');
        }
        if self.ignore_case {
            out.push('i');
        }
        if self.multiline {
            out.push('m');
        }
        if self.dot_all {
            out.push('s');
        }
        if self.sticky {
            out.push('y');
        }
        out
    }
}

#[derive(Clone, Debug)]
enum Node {
    Empty,
    Char(char),
    AnyChar,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
        kinds: Vec<ClassKind>,
    },
    StartText,
    EndText,
    WordBoundary(bool),
    Group(usize, Box<Node>),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat {
        node: Box<Node>,
        min: u32,
        max: Option<u32>,
        greedy: bool,
    },
    Backref(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClassKind {
    Digit,
    NotDigit,
    Word,
    NotWord,
    Space,
    NotSpace,
}

impl ClassKind {
    fn matches(&self, ch: char) -> bool {
        match self {
            ClassKind::Digit => ch.is_ascii_digit(),
            ClassKind::NotDigit => !ch.is_ascii_digit(),
            ClassKind::Word => ch.is_alphanumeric() || ch == '_',
            ClassKind::NotWord => !(ch.is_alphanumeric() || ch == '_'),
            ClassKind::Space => ch.is_whitespace(),
            ClassKind::NotSpace => !ch.is_whitespace(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Regex {
    pub source: String,
    pub flags: Flags,
    root: Node,
    group_count: usize,
}

struct PatternParser {
    chars: Vec<char>,
    pos: usize,
    groups: usize,
}

impl PatternParser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }
    fn next(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }
    fn eat(&mut self, ch: char) -> bool {
        if self.peek() == Some(ch) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse_alt(&mut self) -> Result<Node, String> {
        let mut branches = vec![self.parse_concat()?];
        while self.eat('|') {
            branches.push(self.parse_concat()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap())
        } else {
            Ok(Node::Alt(branches))
        }
    }

    fn parse_concat(&mut self) -> Result<Node, String> {
        let mut nodes = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == '|' || ch == ')' {
                break;
            }
            let atom = self.parse_atom()?;
            nodes.push(self.parse_quantifier(atom)?);
        }
        match nodes.len() {
            0 => Ok(Node::Empty),
            1 => Ok(nodes.pop().unwrap()),
            _ => Ok(Node::Concat(nodes)),
        }
    }

    fn parse_quantifier(&mut self, atom: Node) -> Result<Node, String> {
        let (min, max) = match self.peek() {
            Some('*') => {
                self.pos += 1;
                (0, None)
            }
            Some('+') => {
                self.pos += 1;
                (1, None)
            }
            Some('?') => {
                self.pos += 1;
                (0, Some(1))
            }
            Some('{') => {
                // Only a quantifier if it parses as {n}, {n,} or
                // {n,m}; otherwise `{` is a literal in JS (Annex B).
                let save = self.pos;
                match self.try_parse_brace_quantifier() {
                    Some(pair) => pair,
                    None => {
                        self.pos = save;
                        return Ok(atom);
                    }
                }
            }
            _ => return Ok(atom),
        };
        if matches!(
            atom,
            Node::StartText | Node::EndText | Node::WordBoundary(_)
        ) {
            return Err("quantifier on a zero-width assertion".into());
        }
        let greedy = !self.eat('?');
        Ok(Node::Repeat {
            node: Box::new(atom),
            min,
            max,
            greedy,
        })
    }

    fn try_parse_brace_quantifier(&mut self) -> Option<(u32, Option<u32>)> {
        // self.pos at '{'
        let mut i = self.pos + 1;
        let read_num = |chars: &[char], i: &mut usize| -> Option<u32> {
            let start = *i;
            let mut value: u64 = 0;
            while let Some(ch) = chars.get(*i) {
                let Some(digit) = ch.to_digit(10) else { break };
                value = value.saturating_mul(10).saturating_add(digit as u64);
                if value > 100_000 {
                    return None;
                }
                *i += 1;
            }
            if *i == start {
                None
            } else {
                Some(value as u32)
            }
        };
        let min = read_num(&self.chars, &mut i)?;
        let max = if self.chars.get(i) == Some(&',') {
            i += 1;
            if self.chars.get(i) == Some(&'}') {
                None
            } else {
                Some(read_num(&self.chars, &mut i)?)
            }
        } else {
            Some(min)
        };
        if self.chars.get(i) != Some(&'}') {
            return None;
        }
        if let Some(max) = max {
            if max < min {
                // JS: SyntaxError, surfaced by caller as parse
                // failure of the whole pattern. Returning the pair
                // and letting compile() reject keeps one path.
                self.pos = i + 1;
                return Some((min, Some(max)));
            }
        }
        self.pos = i + 1;
        Some((min, max))
    }

    fn parse_atom(&mut self) -> Result<Node, String> {
        let ch = self.next().ok_or("unexpected end of pattern")?;
        Ok(match ch {
            '.' => Node::AnyChar,
            '^' => Node::StartText,
            '$' => Node::EndText,
            '(' => {
                let capture = if self.eat('?') {
                    match self.next() {
                        Some(':') => None,
                        Some('=') | Some('!') => {
                            return Err("lookahead is not in the Crabby JS regex subset".into())
                        }
                        Some('<') => {
                            return Err(
                                "lookbehind/named groups are not in the Crabby JS regex subset"
                                    .into(),
                            )
                        }
                        other => {
                            return Err(format!(
                                "unsupported group syntax (?{}",
                                other.map(|c| c.to_string()).unwrap_or_default()
                            ))
                        }
                    }
                } else {
                    self.groups += 1;
                    if self.groups > MAX_GROUPS {
                        return Err("too many capture groups in pattern".into());
                    }
                    Some(self.groups)
                };
                let inner = self.parse_alt()?;
                if !self.eat(')') {
                    return Err("unterminated group in pattern".into());
                }
                match capture {
                    Some(index) => Node::Group(index, Box::new(inner)),
                    None => inner,
                }
            }
            '[' => self.parse_class()?,
            '\\' => self.parse_escape()?,
            '*' | '+' | '?' => {
                return Err(format!("quantifier '{ch}' has nothing to repeat"));
            }
            other => Node::Char(other),
        })
    }

    fn parse_escape(&mut self) -> Result<Node, String> {
        let ch = self.next().ok_or("trailing backslash in pattern")?;
        Ok(match ch {
            'd' => class_node(ClassKind::Digit),
            'D' => class_node(ClassKind::NotDigit),
            'w' => class_node(ClassKind::Word),
            'W' => class_node(ClassKind::NotWord),
            's' => class_node(ClassKind::Space),
            'S' => class_node(ClassKind::NotSpace),
            'b' => Node::WordBoundary(true),
            'B' => Node::WordBoundary(false),
            'n' => Node::Char('\n'),
            'r' => Node::Char('\r'),
            't' => Node::Char('\t'),
            'f' => Node::Char('\u{000c}'),
            'v' => Node::Char('\u{000b}'),
            '0' => Node::Char('\0'),
            'x' => Node::Char(self.read_hex(2)?),
            'u' => {
                if self.eat('{') {
                    let mut value: u32 = 0;
                    let mut digits = 0;
                    while let Some(ch) = self.peek() {
                        if ch == '}' {
                            break;
                        }
                        let digit = ch.to_digit(16).ok_or("bad \\u{...} escape in pattern")?;
                        value = value.saturating_mul(16).saturating_add(digit);
                        digits += 1;
                        self.pos += 1;
                    }
                    if digits == 0 || !self.eat('}') {
                        return Err("bad \\u{...} escape in pattern".into());
                    }
                    Node::Char(char::from_u32(value).ok_or("bad \\u{...} code point")?)
                } else {
                    Node::Char(self.read_hex(4)?)
                }
            }
            'p' | 'P' => {
                return Err(
                    "unicode property escapes (\\p{...}) are not in the Crabby JS regex subset"
                        .into(),
                )
            }
            '1'..='9' => Node::Backref(ch as usize - '0' as usize),
            other => Node::Char(other),
        })
    }

    fn read_hex(&mut self, count: usize) -> Result<char, String> {
        let mut value: u32 = 0;
        for _ in 0..count {
            let ch = self.next().ok_or("bad hex escape in pattern")?;
            let digit = ch.to_digit(16).ok_or("bad hex escape in pattern")?;
            value = value * 16 + digit;
        }
        char::from_u32(value).ok_or_else(|| "bad hex escape code point".into())
    }

    fn parse_class(&mut self) -> Result<Node, String> {
        let negated = self.eat('^');
        let mut ranges: Vec<(char, char)> = Vec::new();
        let mut kinds: Vec<ClassKind> = Vec::new();
        let mut first = true;
        loop {
            let Some(ch) = self.peek() else {
                return Err("unterminated character class in pattern".into());
            };
            if ch == ']' && !first {
                self.pos += 1;
                break;
            }
            first = false;
            // One class item: either a kind escape or a char
            // (possibly the low end of a range).
            let low = if ch == '\\' {
                self.pos += 1;
                match self.parse_escape()? {
                    Node::Class { kinds: ks, .. } => {
                        kinds.extend(ks);
                        continue;
                    }
                    Node::Char(c) => c,
                    Node::WordBoundary(_) => '\u{0008}', // [\b] is backspace in JS
                    _ => return Err("unsupported escape in character class".into()),
                }
            } else {
                self.pos += 1;
                ch
            };
            if self.peek() == Some('-') && self.chars.get(self.pos + 1).is_some_and(|&c| c != ']') {
                self.pos += 1; // '-'
                let high_ch = self.next().ok_or("unterminated character class")?;
                let high = if high_ch == '\\' {
                    match self.parse_escape()? {
                        Node::Char(c) => c,
                        _ => return Err("bad range end in character class".into()),
                    }
                } else {
                    high_ch
                };
                if high < low {
                    return Err("character class range out of order".into());
                }
                ranges.push((low, high));
            } else {
                ranges.push((low, low));
            }
        }
        Ok(Node::Class {
            negated,
            ranges,
            kinds,
        })
    }
}

fn class_node(kind: ClassKind) -> Node {
    Node::Class {
        negated: false,
        ranges: Vec::new(),
        kinds: vec![kind],
    }
}

impl Regex {
    pub fn compile(source: &str, flags_text: &str) -> Result<Regex, String> {
        let flags = Flags::parse(flags_text)?;
        if source.chars().count() > MAX_PATTERN_CHARS {
            return Err("pattern exceeds the Crabby JS regex subset cap".into());
        }
        let mut parser = PatternParser {
            chars: source.chars().collect(),
            pos: 0,
            groups: 0,
        };
        let root = parser.parse_alt()?;
        if parser.pos != parser.chars.len() {
            return Err(format!(
                "unexpected '{}' in pattern",
                parser.chars[parser.pos]
            ));
        }
        validate(&root, parser.groups)?;
        Ok(Regex {
            source: if source.is_empty() {
                "(?:)".into()
            } else {
                source.to_string()
            },
            flags,
            root,
            group_count: parser.groups,
        })
    }

    pub fn group_count(&self) -> usize {
        self.group_count
    }

    /// Leftmost match at or after char index `from`. With the
    /// sticky flag the match must start exactly at `from`.
    /// Returns `Err` only when the step budget is exhausted.
    pub fn find_from(&self, text: &str, from: usize) -> Result<Option<Match>, String> {
        let chars: Vec<char> = text.chars().collect();
        self.find_in_chars(&chars, from)
    }

    pub fn find_in_chars(&self, chars: &[char], from: usize) -> Result<Option<Match>, String> {
        let mut steps: u64 = 0;
        let start_limit = if self.flags.sticky {
            from.min(chars.len())
        } else {
            chars.len()
        };
        let mut start = from.min(chars.len());
        loop {
            let mut captures: Vec<Option<(usize, usize)>> = vec![None; self.group_count + 1];
            let matched_end = std::rc::Rc::new(std::cell::Cell::new(None));
            let sink = matched_end.clone();
            let matcher = Matcher {
                text: chars,
                flags: self.flags,
            };
            let ok = matcher.run(
                &self.root,
                start,
                &mut captures,
                &mut steps,
                std::rc::Rc::new(move |end, _caps, _steps| {
                    sink.set(Some(end));
                    Ok(true)
                }),
            )?;
            let matched_end = matched_end.get();
            if ok {
                let end = matched_end.unwrap_or(start);
                return Ok(Some(Match {
                    start,
                    end,
                    groups: captures[1..].to_vec(),
                }));
            }
            if start >= start_limit {
                return Ok(None);
            }
            start += 1;
        }
    }

    pub fn is_match(&self, text: &str) -> bool {
        matches!(self.find_from(text, 0), Ok(Some(_)))
    }
}

fn validate(node: &Node, groups: usize) -> Result<(), String> {
    match node {
        Node::Backref(index) => {
            if *index > groups {
                Err(format!("backreference \\{index} has no matching group"))
            } else {
                Ok(())
            }
        }
        Node::Group(_, inner) => validate(inner, groups),
        Node::Concat(nodes) | Node::Alt(nodes) => {
            for node in nodes {
                validate(node, groups)?;
            }
            Ok(())
        }
        Node::Repeat { node, min, max, .. } => {
            if let Some(max) = max {
                if max < min {
                    return Err("quantifier {n,m} with m < n".into());
                }
            }
            validate(node, groups)
        }
        _ => Ok(()),
    }
}

fn chars_equal(a: char, b: char, ignore_case: bool) -> bool {
    if a == b {
        return true;
    }
    if !ignore_case {
        return false;
    }
    a.to_lowercase().eq(b.to_lowercase())
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// Continuation: given the position after this node and the
/// captures so far, try to match the rest of the pattern.
/// Returning `Ok(false)` asks the caller to backtrack.
type Cont<'a> = std::rc::Rc<
    dyn Fn(usize, &mut Vec<Option<(usize, usize)>>, &mut u64) -> Result<bool, String> + 'a,
>;

struct Matcher<'a> {
    text: &'a [char],
    flags: Flags,
}

impl<'a> Matcher<'a> {
    fn run(
        &self,
        node: &'a Node,
        pos: usize,
        captures: &mut Vec<Option<(usize, usize)>>,
        steps: &mut u64,
        cont: Cont<'a>,
    ) -> Result<bool, String> {
        *steps += 1;
        if *steps > MAX_REGEX_STEPS {
            return Err("regex step budget exceeded (Crabby JS subset ReDoS guard)".into());
        }
        let text = self.text;
        let flags = self.flags;
        Ok(match node {
            Node::Empty => cont(pos, captures, steps)?,
            Node::Char(expected) => {
                pos < text.len()
                    && chars_equal(text[pos], *expected, flags.ignore_case)
                    && cont(pos + 1, captures, steps)?
            }
            Node::AnyChar => {
                pos < text.len()
                    && (flags.dot_all || text[pos] != '\n')
                    && cont(pos + 1, captures, steps)?
            }
            Node::Class {
                negated,
                ranges,
                kinds,
            } => {
                if pos >= text.len() {
                    return Ok(false);
                }
                let ch = text[pos];
                let mut inside = kinds.iter().any(|kind| kind.matches(ch));
                if !inside {
                    inside = ranges.iter().any(|(lo, hi)| {
                        (*lo <= ch && ch <= *hi)
                            || (flags.ignore_case
                                && ch
                                    .to_lowercase()
                                    .next()
                                    .is_some_and(|lower| *lo <= lower && lower <= *hi))
                            || (flags.ignore_case
                                && ch
                                    .to_uppercase()
                                    .next()
                                    .is_some_and(|upper| *lo <= upper && upper <= *hi))
                    });
                }
                (inside != *negated) && cont(pos + 1, captures, steps)?
            }
            Node::StartText => {
                (pos == 0 || (flags.multiline && text[pos - 1] == '\n'))
                    && cont(pos, captures, steps)?
            }
            Node::EndText => {
                let at_end = pos == text.len()
                    || (pos + 1 == text.len() && text[pos] == '\n' && !flags.multiline);
                let at_line_end = flags.multiline && pos < text.len() && text[pos] == '\n';
                (at_end || at_line_end) && cont(pos, captures, steps)?
            }
            Node::WordBoundary(want) => {
                let before = pos > 0 && is_word(text[pos - 1]);
                let after = pos < text.len() && is_word(text[pos]);
                ((before != after) == *want) && cont(pos, captures, steps)?
            }
            Node::Group(index, inner) => {
                let saved = captures[*index];
                let index = *index;
                let start = pos;
                let outer = cont.clone();
                let inner_cont: Cont<'a> = std::rc::Rc::new(move |end, caps, steps| {
                    let previous = caps[index];
                    caps[index] = Some((start, end));
                    let matched = outer(end, caps, steps)?;
                    if !matched {
                        caps[index] = previous;
                    }
                    Ok(matched)
                });
                let result = self.run(inner, pos, captures, steps, inner_cont)?;
                if !result {
                    captures[index] = saved;
                }
                result
            }
            Node::Concat(nodes) => self.run_concat(nodes, 0, pos, captures, steps, cont)?,
            Node::Alt(branches) => {
                let mut result = false;
                for branch in branches {
                    let saved = captures.clone();
                    if self.run(branch, pos, captures, steps, cont.clone())? {
                        result = true;
                        break;
                    }
                    *captures = saved;
                }
                result
            }
            Node::Repeat {
                node,
                min,
                max,
                greedy,
            } => self.run_repeat(node, *min, *max, *greedy, 0, pos, captures, steps, cont)?,
            Node::Backref(index) => match captures[*index] {
                Some((start, end)) => {
                    let len = end - start;
                    if pos + len > text.len() {
                        return Ok(false);
                    }
                    let equal = (0..len)
                        .all(|i| chars_equal(text[pos + i], text[start + i], flags.ignore_case));
                    equal && cont(pos + len, captures, steps)?
                }
                // Unmatched group backreference matches empty (JS).
                None => cont(pos, captures, steps)?,
            },
        })
    }

    fn run_concat(
        &self,
        nodes: &'a [Node],
        index: usize,
        pos: usize,
        captures: &mut Vec<Option<(usize, usize)>>,
        steps: &mut u64,
        cont: Cont<'a>,
    ) -> Result<bool, String> {
        if index >= nodes.len() {
            return cont(pos, captures, steps);
        }
        // Rebuild a matcher view inside the continuation: it only
        // needs text+flags, both Copy-sized references.
        let text = self.text;
        let flags = self.flags;
        let rest: Cont<'a> = std::rc::Rc::new(move |end, caps, steps| {
            Matcher { text, flags }.run_concat(nodes, index + 1, end, caps, steps, cont.clone())
        });
        self.run(&nodes[index], pos, captures, steps, rest)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_repeat(
        &self,
        node: &'a Node,
        min: u32,
        max: Option<u32>,
        greedy: bool,
        count: u32,
        pos: usize,
        captures: &mut Vec<Option<(usize, usize)>>,
        steps: &mut u64,
        cont: Cont<'a>,
    ) -> Result<bool, String> {
        *steps += 1;
        if *steps > MAX_REGEX_STEPS {
            return Err("regex step budget exceeded (Crabby JS subset ReDoS guard)".into());
        }
        let can_more = max.is_none_or(|max| count < max);
        let text = self.text;
        let flags = self.flags;
        let try_more =
            |captures: &mut Vec<Option<(usize, usize)>>, steps: &mut u64| -> Result<bool, String> {
                if !can_more {
                    return Ok(false);
                }
                let outer = cont.clone();
                let again: Cont<'a> = std::rc::Rc::new(move |end, caps, steps| {
                    if end == pos {
                        // Zero-width iteration: further iterations
                        // cannot change anything; JS counts it toward
                        // `min` and then proceeds.
                        return outer(end, caps, steps);
                    }
                    Matcher { text, flags }.run_repeat(
                        node,
                        min,
                        max,
                        greedy,
                        count + 1,
                        end,
                        caps,
                        steps,
                        outer.clone(),
                    )
                });
                Matcher { text, flags }.run(node, pos, captures, steps, again)
            };
        if count < min {
            return try_more(captures, steps);
        }
        if greedy {
            let saved = captures.clone();
            if try_more(captures, steps)? {
                return Ok(true);
            }
            *captures = saved;
            cont(pos, captures, steps)
        } else {
            let saved = captures.clone();
            if cont(pos, captures, steps)? {
                return Ok(true);
            }
            *captures = saved;
            try_more(captures, steps)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(pattern: &str, flags: &str, text: &str) -> Option<Match> {
        Regex::compile(pattern, flags)
            .unwrap()
            .find_from(text, 0)
            .unwrap()
    }

    fn slice(text: &str, range: (usize, usize)) -> String {
        text.chars().skip(range.0).take(range.1 - range.0).collect()
    }

    #[test]
    fn literals_classes_and_quantifiers() {
        let m = find(r"\d{2,4}", "", "abc12345").unwrap();
        assert_eq!(slice("abc12345", (m.start, m.end)), "1234");
        let m = find(r"[a-c]+", "", "xyzabcab").unwrap();
        assert_eq!(slice("xyzabcab", (m.start, m.end)), "abcab");
        let m = find(r"[^0-9]+", "", "123abc456").unwrap();
        assert_eq!(slice("123abc456", (m.start, m.end)), "abc");
        let m = find(r"colou?r", "", "color").unwrap();
        assert_eq!(m.end - m.start, 5);
        assert!(find(r"^a+$", "", "aaa").is_some());
        assert!(find(r"^a+$", "", "aaab").is_none());
    }

    #[test]
    fn groups_alternation_backrefs_lazy() {
        let m = find(r"(\w+)@(\w+)\.com", "", "mail me at bob@example.com!").unwrap();
        assert_eq!(
            slice("mail me at bob@example.com!", m.groups[0].unwrap()),
            "bob"
        );
        assert_eq!(
            slice("mail me at bob@example.com!", m.groups[1].unwrap()),
            "example"
        );
        let m = find(r"(cat|dog)s?", "", "hot dogs").unwrap();
        assert_eq!(slice("hot dogs", (m.start, m.end)), "dogs");
        let m = find(r"<(.+?)>", "", "<a><b>").unwrap();
        assert_eq!(slice("<a><b>", (m.start, m.end)), "<a>");
        let m = find(r"(\w)\1", "", "hello").unwrap();
        assert_eq!(slice("hello", (m.start, m.end)), "ll");
        let m = find(r"(?:ab)+", "", "xababab").unwrap();
        assert_eq!(slice("xababab", (m.start, m.end)), "ababab");
        assert_eq!(m.groups.len(), 0);
    }

    #[test]
    fn flags_boundaries_and_dot() {
        assert!(find("hello", "i", "say HELLO").is_some());
        assert!(find(r"\bcat\b", "", "concatenate").is_none());
        assert!(find(r"\bcat\b", "", "a cat!").is_some());
        assert!(find("a.b", "", "a\nb").is_none());
        assert!(find("a.b", "s", "a\nb").is_some());
        let m = find("^b", "m", "a\nb").unwrap();
        assert_eq!(m.start, 2);
        let re = Regex::compile("a+", "y").unwrap();
        assert!(re.find_from("baaa", 1).unwrap().is_some());
        assert!(re.find_from("baaa", 0).unwrap().is_none());
    }

    #[test]
    fn unsupported_and_invalid_patterns_error() {
        assert!(Regex::compile("(?=a)b", "").is_err());
        assert!(Regex::compile(r"\p{L}+", "").is_err());
        assert!(Regex::compile("a", "u").is_err());
        assert!(Regex::compile("(a", "").is_err());
        assert!(Regex::compile("[z-a]", "").is_err());
        assert!(Regex::compile("a{3,2}", "").is_err());
        assert!(Regex::compile("*a", "").is_err());
        assert!(Regex::compile(r"\2", "").is_err());
    }

    #[test]
    fn catastrophic_pattern_hits_step_budget() {
        let re = Regex::compile(r"(a+)+$", "").unwrap();
        let text = format!("{}b", "a".repeat(40));
        assert!(re.find_from(&text, 0).is_err());
    }

    #[test]
    fn empty_match_and_brace_literal() {
        let m = find("a*", "", "bbb").unwrap();
        assert_eq!((m.start, m.end), (0, 0));
        let m = find("a{", "", "a{").unwrap();
        assert_eq!(m.end, 2);
        let re = Regex::compile("", "").unwrap();
        assert_eq!(re.source, "(?:)");
    }
}
