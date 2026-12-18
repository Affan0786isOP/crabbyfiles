//! Mail Leap-4 (continued): Sieve filtering (RFC 5228) and
//! ManageSieve framing (RFC 5804).
//!
//! Sieve was a named gap ("PGP/Sieve" in `GAPS.md`): local rules
//! existed, but there was no server-side filter language at all.
//! This module is the honest, offline-testable core:
//!
//! - a bounded lexer/parser for the RFC 5228 core plus the
//!   `fileinto`, `reject`, `imap4flags`, `copy`, `vacation`, and
//!   `body` extensions (`require`/`if`/`elsif`/`else`/`stop`,
//!   `keep`/`discard`/`fileinto`/`redirect`/`reject`/flag actions,
//!   `header`/`address`/`envelope`/`exists`/`size`/`body` tests
//!   with `:contains`/`:is`/`:matches`, `allof`/`anyof`/`not`);
//! - a validator that reports missing `require`s, unknown
//!   capabilities, and unsupported constructs; `:regex` is
//!   implemented locally since Leap-5 ([`crate::regex`]:
//!   POSIX-ERE subset, bounded backtracking, compile-checked
//!   at validation time, never approximated as a substring);
//! - a local evaluator against a [`Message`] with RFC implicit-
//!   keep semantics, so a script can be previewed before upload;
//! - generation of a Sieve script from local [`Rule`]s, with an
//!   explicit list of everything that could not be mapped
//!   (server Sieve has no unread/flagged/date tests in the core);
//! - ManageSieve wire framing: capability parsing, command
//!   builders (literal `PUTSCRIPT`/`CHECKSCRIPT`, SASL PLAIN),
//!   and response / `LISTSCRIPTS` parsing.
//!
//! Honest limits: no transport is wired here and nothing has run
//! against a real ManageSieve server (port 4190 interop, STARTTLS
//! upgrade, and server-side execution are owed). `vacation`
//! actions are modelled and reported by the evaluator; this crate
//! does not send vacation replies. Envelope addresses come from
//! the caller, never guessed from headers.

use crate::{base64_encode, Condition, MatchMode, Message, Rule, RuleAction};

pub const MAX_SIEVE_SCRIPT_BYTES: usize = 256 * 1024;
pub const MAX_SIEVE_TOKENS: usize = 20_000;
pub const MAX_SIEVE_NESTING: usize = 16;
pub const MAX_SIEVE_STRING: usize = 8192;
pub const MAX_SIEVE_COMMANDS: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SieveError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for SieveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "sieve line {}: {}", self.line, self.message)
    }
}
impl std::error::Error for SieveError {}

fn err(line: usize, message: impl Into<String>) -> SieveError {
    SieveError {
        line,
        message: message.into(),
    }
}

// ---------------- AST ----------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchType {
    Contains,
    Is,
    Matches,
    /// POSIX-ERE-style pattern (Leap-5, [`crate::regex`]);
    /// unanchored search, never approximated as a substring.
    Regex,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Comparator {
    AsciiCasemap,
    Octet,
    Unknown(String),
}

impl Default for Comparator {
    fn default() -> Self {
        Comparator::AsciiCasemap
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressPart {
    All,
    LocalPart,
    Domain,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SieveTest {
    True,
    False,
    AllOf(Vec<SieveTest>),
    AnyOf(Vec<SieveTest>),
    Not(Box<SieveTest>),
    Header {
        names: Vec<String>,
        keys: Vec<String>,
        match_type: MatchType,
        comparator: Comparator,
    },
    Address {
        names: Vec<String>,
        keys: Vec<String>,
        match_type: MatchType,
        comparator: Comparator,
        part: AddressPart,
    },
    Envelope {
        names: Vec<String>,
        keys: Vec<String>,
        match_type: MatchType,
        comparator: Comparator,
        part: AddressPart,
    },
    Exists(Vec<String>),
    Size {
        over: bool,
        bytes: u64,
    },
    Body {
        keys: Vec<String>,
        match_type: MatchType,
        comparator: Comparator,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SieveAction {
    Keep {
        flags: Vec<String>,
    },
    Discard,
    FileInto {
        folder: String,
        flags: Vec<String>,
        copy: bool,
    },
    Redirect {
        address: String,
        copy: bool,
    },
    Reject {
        reason: String,
    },
    SetFlag(Vec<String>),
    AddFlag(Vec<String>),
    RemoveFlag(Vec<String>),
    /// Modelled/reported only; sending is a server/host concern.
    Vacation {
        days: Option<u32>,
        subject: Option<String>,
        message: String,
    },
}

impl SieveAction {
    /// RFC 5228 section 2.10.2: these cancel the implicit keep
    /// (unless `:copy`, which keeps the original delivery too).
    pub fn cancels_implicit_keep(&self) -> bool {
        match self {
            SieveAction::Discard | SieveAction::Reject { .. } => true,
            SieveAction::FileInto { copy, .. } | SieveAction::Redirect { copy, .. } => !copy,
            _ => false,
        }
    }
    pub fn describe(&self) -> String {
        match self {
            SieveAction::Keep { flags } => {
                if flags.is_empty() {
                    "keep".into()
                } else {
                    format!("keep with flags {}", flags.join(" "))
                }
            }
            SieveAction::Discard => "discard".into(),
            SieveAction::FileInto { folder, copy, .. } => {
                format!("file into {folder:?}{}", if *copy { " (copy)" } else { "" })
            }
            SieveAction::Redirect { address, copy } => {
                format!(
                    "redirect to {address}{}",
                    if *copy { " (copy)" } else { "" }
                )
            }
            SieveAction::Reject { reason } => format!("reject: {reason}"),
            SieveAction::SetFlag(f) => format!("set flags {}", f.join(" ")),
            SieveAction::AddFlag(f) => format!("add flags {}", f.join(" ")),
            SieveAction::RemoveFlag(f) => format!("remove flags {}", f.join(" ")),
            SieveAction::Vacation { days, .. } => {
                format!("vacation reply (every {} days)", days.unwrap_or(7))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SieveCommand {
    Require(Vec<String>),
    If {
        branches: Vec<(SieveTest, Vec<SieveCommand>)>,
        else_block: Option<Vec<SieveCommand>>,
    },
    Action(SieveAction),
    Stop,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SieveScript {
    pub requires: Vec<String>,
    pub commands: Vec<SieveCommand>,
}

// ---------------- lexer ----------------

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Str(String),
    Number(u64),
    Tag(String),
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Semicolon,
}

#[derive(Clone, Debug)]
struct Lexed {
    tok: Tok,
    line: usize,
}

fn lex(input: &str) -> Result<Vec<Lexed>, SieveError> {
    if input.len() > MAX_SIEVE_SCRIPT_BYTES {
        return Err(err(1, "script exceeds 256 KiB bound"));
    }
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut out: Vec<Lexed> = Vec::new();
    let push = |out: &mut Vec<Lexed>, tok: Tok, line: usize| -> Result<(), SieveError> {
        if out.len() >= MAX_SIEVE_TOKENS {
            return Err(err(line, "script exceeds token bound"));
        }
        out.push(Lexed { tok, line });
        Ok(())
    };
    while i < bytes.len() {
        let c = bytes[i] as char;
        match c {
            '\n' => {
                line += 1;
                i += 1;
            }
            ' ' | '\t' | '\r' => i += 1,
            '#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            '/' if input[i..].starts_with("/*") => {
                let start = line;
                i += 2;
                let mut closed = false;
                while i < bytes.len() {
                    if input[i..].starts_with("*/") {
                        i += 2;
                        closed = true;
                        break;
                    }
                    if bytes[i] == b'\n' {
                        line += 1;
                    }
                    i += 1;
                }
                if !closed {
                    return Err(err(start, "unterminated /* comment"));
                }
            }
            '{' => {
                push(&mut out, Tok::LBrace, line)?;
                i += 1;
            }
            '}' => {
                push(&mut out, Tok::RBrace, line)?;
                i += 1;
            }
            '(' => {
                push(&mut out, Tok::LParen, line)?;
                i += 1;
            }
            ')' => {
                push(&mut out, Tok::RParen, line)?;
                i += 1;
            }
            '[' => {
                push(&mut out, Tok::LBracket, line)?;
                i += 1;
            }
            ']' => {
                push(&mut out, Tok::RBracket, line)?;
                i += 1;
            }
            ',' => {
                push(&mut out, Tok::Comma, line)?;
                i += 1;
            }
            ';' => {
                push(&mut out, Tok::Semicolon, line)?;
                i += 1;
            }
            '"' => {
                let start = line;
                i += 1;
                let mut s = String::new();
                let mut closed = false;
                while i < bytes.len() {
                    match bytes[i] {
                        b'"' => {
                            i += 1;
                            closed = true;
                            break;
                        }
                        b'\\' if i + 1 < bytes.len() => {
                            // RFC 5228: only \" and \\ are escapes;
                            // anything else keeps the escaped char
                            // verbatim (e.g. "\Seen" flag names).
                            let n = bytes[i + 1] as char;
                            if n == '"' || n == '\\' {
                                s.push(n);
                            } else {
                                s.push('\\');
                                s.push(n);
                            }
                            i += 2;
                        }
                        b'\n' => return Err(err(start, "newline in quoted string")),
                        _ => {
                            let ch_len = utf8_len(bytes[i]);
                            let end = (i + ch_len).min(bytes.len());
                            s.push_str(&input[i..end]);
                            i = end;
                        }
                    }
                    if s.len() > MAX_SIEVE_STRING {
                        return Err(err(start, "string exceeds bound"));
                    }
                }
                if !closed {
                    return Err(err(start, "unterminated quoted string"));
                }
                push(&mut out, Tok::Str(s), start)?;
            }
            ':' => {
                let start = i;
                i += 1;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_')
                {
                    i += 1;
                }
                if i == start + 1 {
                    return Err(err(line, "bare ':' is not a tag"));
                }
                push(
                    &mut out,
                    Tok::Tag(input[start + 1..i].to_ascii_lowercase()),
                    line,
                )?;
            }
            _ if c.is_ascii_digit() => {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let mut value: u64 = input[start..i]
                    .parse()
                    .map_err(|_| err(line, "number out of range"))?;
                if i < bytes.len() && matches!(bytes[i], b'K' | b'M' | b'G' | b'k' | b'm' | b'g') {
                    let mult = match bytes[i].to_ascii_uppercase() {
                        b'K' => 1024u64,
                        b'M' => 1024 * 1024,
                        _ => 1024 * 1024 * 1024,
                    };
                    value = value
                        .checked_mul(mult)
                        .ok_or_else(|| err(line, "number out of range"))?;
                    i += 1;
                }
                push(&mut out, Tok::Number(value), line)?;
            }
            _ if c.is_ascii_alphabetic() || c == '_' => {
                // Multi-line `text:` literal (RFC 5228 section 2.4.2).
                if input[i..].len() >= 5
                    && input[i..i + 5].eq_ignore_ascii_case("text:")
                    && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
                {
                    let start = line;
                    // Skip to end of the `text:` line.
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                        line += 1;
                    }
                    let mut s = String::new();
                    let mut closed = false;
                    while i < bytes.len() {
                        let line_start = i;
                        while i < bytes.len() && bytes[i] != b'\n' {
                            i += 1;
                        }
                        let raw = input[line_start..i].trim_end_matches('\r');
                        if i < bytes.len() {
                            i += 1;
                            line += 1;
                        }
                        if raw == "." {
                            closed = true;
                            break;
                        }
                        // A leading ".." is an escaped leading dot.
                        let content = raw.strip_prefix("..").map(|r| format!(".{r}"));
                        s.push_str(content.as_deref().unwrap_or(raw));
                        s.push('\n');
                        if s.len() > MAX_SIEVE_STRING {
                            return Err(err(start, "text: literal exceeds bound"));
                        }
                    }
                    if !closed {
                        return Err(err(start, "unterminated text: literal"));
                    }
                    push(&mut out, Tok::Str(s), start)?;
                    continue;
                }
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
                {
                    i += 1;
                }
                push(
                    &mut out,
                    Tok::Ident(input[start..i].to_ascii_lowercase()),
                    line,
                )?;
            }
            _ => return Err(err(line, format!("unexpected character {c:?}"))),
        }
    }
    Ok(out)
}

fn utf8_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first >> 5 == 0b110 {
        2
    } else if first >> 4 == 0b1110 {
        3
    } else {
        4
    }
}

// ---------------- parser ----------------

struct Parser {
    toks: Vec<Lexed>,
    pos: usize,
    commands: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Lexed> {
        self.toks.get(self.pos)
    }
    fn next(&mut self) -> Option<Lexed> {
        let t = self.toks.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }
    fn line(&self) -> usize {
        self.peek()
            .map(|t| t.line)
            .unwrap_or_else(|| self.toks.last().map(|t| t.line).unwrap_or(1))
    }
    fn expect(&mut self, tok: &Tok, what: &str) -> Result<(), SieveError> {
        match self.next() {
            Some(t) if &t.tok == tok => Ok(()),
            Some(t) => Err(err(t.line, format!("expected {what}, found {:?}", t.tok))),
            None => Err(err(
                self.line(),
                format!("expected {what}, found end of script"),
            )),
        }
    }
    fn ident(&mut self) -> Result<(String, usize), SieveError> {
        match self.next() {
            Some(Lexed {
                tok: Tok::Ident(s),
                line,
            }) => Ok((s, line)),
            Some(t) => Err(err(
                t.line,
                format!("expected identifier, found {:?}", t.tok),
            )),
            None => Err(err(self.line(), "expected identifier, found end of script")),
        }
    }
    /// A string or `[ "a", "b" ]` string list.
    fn string_list(&mut self) -> Result<Vec<String>, SieveError> {
        match self.next() {
            Some(Lexed {
                tok: Tok::Str(s), ..
            }) => Ok(vec![s]),
            Some(Lexed {
                tok: Tok::LBracket,
                line,
            }) => {
                let mut out = Vec::new();
                loop {
                    match self.next() {
                        Some(Lexed {
                            tok: Tok::Str(s), ..
                        }) => out.push(s),
                        Some(t) => {
                            return Err(err(t.line, "expected string in list"));
                        }
                        None => return Err(err(line, "unterminated string list")),
                    }
                    if out.len() > 256 {
                        return Err(err(line, "string list exceeds bound"));
                    }
                    match self.next() {
                        Some(Lexed {
                            tok: Tok::Comma, ..
                        }) => continue,
                        Some(Lexed {
                            tok: Tok::RBracket, ..
                        }) => break,
                        Some(t) => return Err(err(t.line, "expected ',' or ']' in string list")),
                        None => return Err(err(line, "unterminated string list")),
                    }
                }
                Ok(out)
            }
            Some(t) => Err(err(t.line, "expected string or string list")),
            None => Err(err(self.line(), "expected string, found end of script")),
        }
    }
    fn one_string(&mut self, what: &str) -> Result<String, SieveError> {
        let mut list = self.string_list()?;
        if list.len() != 1 {
            return Err(err(self.line(), format!("{what} takes exactly one string")));
        }
        Ok(list.remove(0))
    }
}

struct TestArgs {
    match_type: MatchType,
    comparator: Comparator,
    part: AddressPart,
}

/// Consume leading `:tag` arguments shared by string tests.
/// Returns remaining positional handling to the caller; unknown
/// tags are a parse error (never silently ignored).
fn parse_test_tags(p: &mut Parser) -> Result<TestArgs, SieveError> {
    let mut args = TestArgs {
        match_type: MatchType::Is,
        comparator: Comparator::default(),
        part: AddressPart::All,
    };
    loop {
        let Some(Lexed {
            tok: Tok::Tag(tag),
            line,
        }) = p.peek().cloned()
        else {
            break;
        };
        p.next();
        match tag.as_str() {
            "contains" => args.match_type = MatchType::Contains,
            "is" => args.match_type = MatchType::Is,
            "matches" => args.match_type = MatchType::Matches,
            "regex" => args.match_type = MatchType::Regex,
            "comparator" => {
                let name = p.one_string(":comparator")?;
                args.comparator = match name.to_ascii_lowercase().as_str() {
                    "i;ascii-casemap" => Comparator::AsciiCasemap,
                    "i;octet" => Comparator::Octet,
                    other => Comparator::Unknown(other.to_string()),
                };
            }
            "all" => args.part = AddressPart::All,
            "localpart" => args.part = AddressPart::LocalPart,
            "domain" => args.part = AddressPart::Domain,
            // body extension transforms: accepted, modelled as raw
            // text search (our body is already extracted text).
            "raw" | "text" => {}
            other => return Err(err(line, format!("unknown test tag :{other}"))),
        }
    }
    Ok(args)
}

fn parse_test(p: &mut Parser, depth: usize) -> Result<SieveTest, SieveError> {
    if depth > MAX_SIEVE_NESTING {
        return Err(err(p.line(), "test nesting exceeds bound"));
    }
    let (name, line) = p.ident()?;
    match name.as_str() {
        "true" => Ok(SieveTest::True),
        "false" => Ok(SieveTest::False),
        "allof" | "anyof" => {
            p.expect(&Tok::LParen, "'('")?;
            let mut tests = Vec::new();
            loop {
                tests.push(parse_test(p, depth + 1)?);
                if tests.len() > 128 {
                    return Err(err(line, "test list exceeds bound"));
                }
                match p.next() {
                    Some(Lexed {
                        tok: Tok::Comma, ..
                    }) => continue,
                    Some(Lexed {
                        tok: Tok::RParen, ..
                    }) => break,
                    Some(t) => return Err(err(t.line, "expected ',' or ')' in test list")),
                    None => return Err(err(line, "unterminated test list")),
                }
            }
            if name == "allof" {
                Ok(SieveTest::AllOf(tests))
            } else {
                Ok(SieveTest::AnyOf(tests))
            }
        }
        "not" => Ok(SieveTest::Not(Box::new(parse_test(p, depth + 1)?))),
        "header" => {
            let a = parse_test_tags(p)?;
            let names = p.string_list()?;
            let keys = p.string_list()?;
            Ok(SieveTest::Header {
                names,
                keys,
                match_type: a.match_type,
                comparator: a.comparator,
            })
        }
        "address" | "envelope" => {
            let a = parse_test_tags(p)?;
            let names = p.string_list()?;
            let keys = p.string_list()?;
            if name == "address" {
                Ok(SieveTest::Address {
                    names,
                    keys,
                    match_type: a.match_type,
                    comparator: a.comparator,
                    part: a.part,
                })
            } else {
                Ok(SieveTest::Envelope {
                    names,
                    keys,
                    match_type: a.match_type,
                    comparator: a.comparator,
                    part: a.part,
                })
            }
        }
        "exists" => Ok(SieveTest::Exists(p.string_list()?)),
        "size" => {
            let over = match p.next() {
                Some(Lexed {
                    tok: Tok::Tag(t),
                    line: l,
                }) => match t.as_str() {
                    "over" => true,
                    "under" => false,
                    _ => return Err(err(l, "size takes :over or :under")),
                },
                Some(t) => return Err(err(t.line, "size takes :over or :under")),
                None => return Err(err(line, "size takes :over or :under")),
            };
            match p.next() {
                Some(Lexed {
                    tok: Tok::Number(n),
                    ..
                }) => Ok(SieveTest::Size { over, bytes: n }),
                Some(t) => Err(err(t.line, "size takes a number")),
                None => Err(err(line, "size takes a number")),
            }
        }
        "body" => {
            let a = parse_test_tags(p)?;
            let keys = p.string_list()?;
            Ok(SieveTest::Body {
                keys,
                match_type: a.match_type,
                comparator: a.comparator,
            })
        }
        other => Err(err(
            line,
            format!("unknown or unsupported test {other:?} (supported: header/address/envelope/exists/size/body/allof/anyof/not/true/false)"),
        )),
    }
}

fn parse_block(p: &mut Parser, depth: usize) -> Result<Vec<SieveCommand>, SieveError> {
    if depth > MAX_SIEVE_NESTING {
        return Err(err(p.line(), "block nesting exceeds bound"));
    }
    p.expect(&Tok::LBrace, "'{'")?;
    let mut cmds = Vec::new();
    loop {
        match p.peek() {
            Some(Lexed {
                tok: Tok::RBrace, ..
            }) => {
                p.next();
                break;
            }
            None => return Err(err(p.line(), "unterminated block")),
            _ => cmds.push(parse_command(p, depth + 1)?),
        }
    }
    Ok(cmds)
}

/// Optional `:flags "..."` / `:copy` tags before an action's
/// positional argument. Returns (flags, copy).
fn parse_action_tags(p: &mut Parser) -> Result<(Vec<String>, bool), SieveError> {
    let mut flags = Vec::new();
    let mut copy = false;
    loop {
        let Some(Lexed {
            tok: Tok::Tag(tag),
            line,
        }) = p.peek().cloned()
        else {
            break;
        };
        p.next();
        match tag.as_str() {
            "flags" => {
                let raw = p.one_string(":flags")?;
                flags = raw.split_whitespace().map(|s| s.to_string()).collect();
            }
            "copy" => copy = true,
            other => return Err(err(line, format!("unknown action tag :{other}"))),
        }
    }
    Ok((flags, copy))
}

fn parse_command(p: &mut Parser, depth: usize) -> Result<SieveCommand, SieveError> {
    p.commands += 1;
    if p.commands > MAX_SIEVE_COMMANDS {
        return Err(err(p.line(), "script exceeds command bound"));
    }
    let (name, line) = p.ident()?;
    match name.as_str() {
        "require" => {
            let caps = p.string_list()?;
            p.expect(&Tok::Semicolon, "';'")?;
            Ok(SieveCommand::Require(caps))
        }
        "if" => {
            let mut branches = Vec::new();
            let test = parse_test(p, depth)?;
            branches.push((test, parse_block(p, depth)?));
            let mut else_block = None;
            loop {
                let is_elsif = matches!(
                    p.peek(),
                    Some(Lexed { tok: Tok::Ident(s), .. }) if s == "elsif"
                );
                let is_else = matches!(
                    p.peek(),
                    Some(Lexed { tok: Tok::Ident(s), .. }) if s == "else"
                );
                if is_elsif {
                    p.next();
                    let t = parse_test(p, depth)?;
                    branches.push((t, parse_block(p, depth)?));
                    if branches.len() > 64 {
                        return Err(err(line, "too many elsif branches"));
                    }
                } else if is_else {
                    p.next();
                    else_block = Some(parse_block(p, depth)?);
                    break;
                } else {
                    break;
                }
            }
            Ok(SieveCommand::If {
                branches,
                else_block,
            })
        }
        "stop" => {
            p.expect(&Tok::Semicolon, "';'")?;
            Ok(SieveCommand::Stop)
        }
        "keep" => {
            let (flags, _) = parse_action_tags(p)?;
            p.expect(&Tok::Semicolon, "';'")?;
            Ok(SieveCommand::Action(SieveAction::Keep { flags }))
        }
        "discard" => {
            p.expect(&Tok::Semicolon, "';'")?;
            Ok(SieveCommand::Action(SieveAction::Discard))
        }
        "fileinto" => {
            let (flags, copy) = parse_action_tags(p)?;
            let folder = p.one_string("fileinto")?;
            p.expect(&Tok::Semicolon, "';'")?;
            Ok(SieveCommand::Action(SieveAction::FileInto {
                folder,
                flags,
                copy,
            }))
        }
        "redirect" => {
            let (_, copy) = parse_action_tags(p)?;
            let address = p.one_string("redirect")?;
            p.expect(&Tok::Semicolon, "';'")?;
            Ok(SieveCommand::Action(SieveAction::Redirect {
                address,
                copy,
            }))
        }
        "reject" | "ereject" => {
            let reason = p.one_string("reject")?;
            p.expect(&Tok::Semicolon, "';'")?;
            Ok(SieveCommand::Action(SieveAction::Reject { reason }))
        }
        "setflag" | "addflag" | "removeflag" => {
            // Optional variable-name string (variables extension)
            // is not modelled; a single string is the flag list.
            let raw = p.one_string(&name)?;
            p.expect(&Tok::Semicolon, "';'")?;
            let flags: Vec<String> = raw.split_whitespace().map(|s| s.to_string()).collect();
            Ok(SieveCommand::Action(match name.as_str() {
                "setflag" => SieveAction::SetFlag(flags),
                "addflag" => SieveAction::AddFlag(flags),
                _ => SieveAction::RemoveFlag(flags),
            }))
        }
        "vacation" => {
            let mut days = None;
            let mut subject = None;
            loop {
                let Some(Lexed {
                    tok: Tok::Tag(tag),
                    line: l,
                }) = p.peek().cloned()
                else {
                    break;
                };
                p.next();
                match tag.as_str() {
                    "days" => match p.next() {
                        Some(Lexed {
                            tok: Tok::Number(n),
                            ..
                        }) => days = Some(n.min(u32::MAX as u64) as u32),
                        Some(t) => return Err(err(t.line, ":days takes a number")),
                        None => return Err(err(l, ":days takes a number")),
                    },
                    "subject" => subject = Some(p.one_string(":subject")?),
                    "from" | "addresses" | "mime" | "handle" => {
                        // Accepted for compatibility, not modelled.
                        if tag != "mime" {
                            let _ = p.string_list()?;
                        }
                    }
                    other => return Err(err(l, format!("unknown vacation tag :{other}"))),
                }
            }
            let message = p.one_string("vacation")?;
            p.expect(&Tok::Semicolon, "';'")?;
            Ok(SieveCommand::Action(SieveAction::Vacation {
                days,
                subject,
                message,
            }))
        }
        other => Err(err(
            line,
            format!("unknown or unsupported command {other:?}"),
        )),
    }
}

/// Parse a Sieve script. Bounded; errors carry a 1-based line.
pub fn parse_sieve(input: &str) -> Result<SieveScript, SieveError> {
    let toks = lex(input)?;
    let mut p = Parser {
        toks,
        pos: 0,
        commands: 0,
    };
    let mut script = SieveScript::default();
    while p.peek().is_some() {
        let cmd = parse_command(&mut p, 0)?;
        if let SieveCommand::Require(caps) = &cmd {
            for c in caps {
                let c = c.to_ascii_lowercase();
                if !script.requires.contains(&c) {
                    script.requires.push(c);
                }
            }
        }
        script.commands.push(cmd);
    }
    Ok(script)
}

// ---------------- validation ----------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SieveSeverity {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SieveDiagnostic {
    pub severity: SieveSeverity,
    pub message: String,
}

const KNOWN_CAPABILITIES: &[&str] = &[
    "fileinto",
    "reject",
    "ereject",
    "imap4flags",
    "copy",
    "vacation",
    "body",
    "envelope",
    "comparator-i;ascii-casemap",
    "comparator-i;octet",
    "regex",
    "variables",
    "relational",
    "date",
    "subaddress",
    "spamtest",
    "virustest",
    "include",
    "mailbox",
    "special-use",
    "duplicate",
    "editheader",
    "ihave",
    "mime",
    "foreverypart",
];

fn diag(severity: SieveSeverity, message: impl Into<String>) -> SieveDiagnostic {
    SieveDiagnostic {
        severity,
        message: message.into(),
    }
}

/// Static checks a server would apply at `PUTSCRIPT` time, plus
/// honest unsupported-feature reports. Empty means uploadable as
/// far as this client can tell (server still decides).
pub fn validate_sieve(script: &SieveScript) -> Vec<SieveDiagnostic> {
    let mut out = Vec::new();
    for cap in &script.requires {
        if !KNOWN_CAPABILITIES.contains(&cap.as_str()) {
            out.push(diag(
                SieveSeverity::Warning,
                format!("unknown capability {cap:?} in require; server may refuse the script"),
            ));
        }
    }
    // require must precede every non-require command (RFC 5228 3.2).
    let mut seen_other = false;
    for cmd in &script.commands {
        match cmd {
            SieveCommand::Require(_) if seen_other => out.push(diag(
                SieveSeverity::Error,
                "require after other commands; move it to the top",
            )),
            SieveCommand::Require(_) => {}
            _ => seen_other = true,
        }
    }
    fn need(out: &mut Vec<SieveDiagnostic>, script: &SieveScript, cap: &str, what: &str) {
        if !script.requires.iter().any(|r| r == cap) {
            out.push(diag(
                SieveSeverity::Error,
                format!("{what} needs require {cap:?}"),
            ));
        }
    }
    fn walk_test(out: &mut Vec<SieveDiagnostic>, script: &SieveScript, t: &SieveTest) {
        match t {
            SieveTest::AllOf(ts) | SieveTest::AnyOf(ts) => {
                ts.iter().for_each(|t| walk_test(out, script, t))
            }
            SieveTest::Not(t) => walk_test(out, script, t),
            SieveTest::Header {
                match_type,
                comparator,
                keys,
                names,
            }
            | SieveTest::Address {
                match_type,
                comparator,
                keys,
                names,
                ..
            }
            | SieveTest::Envelope {
                match_type,
                comparator,
                keys,
                names,
                ..
            } => {
                check_match(out, script, *match_type, comparator, keys);
                if names.is_empty() || keys.is_empty() {
                    out.push(diag(SieveSeverity::Error, "test with empty name/key list"));
                }
            }
            SieveTest::Body {
                match_type,
                comparator,
                keys,
            } => {
                need(out, script, "body", "body test");
                check_match(out, script, *match_type, comparator, keys);
                if keys.is_empty() {
                    out.push(diag(SieveSeverity::Error, "body test with no keys"));
                }
            }
            SieveTest::Exists(names) => {
                if names.is_empty() {
                    out.push(diag(SieveSeverity::Error, "exists with no header names"));
                }
            }
            _ => {}
        }
    }
    fn check_match(
        out: &mut Vec<SieveDiagnostic>,
        script: &SieveScript,
        mt: MatchType,
        comparator: &Comparator,
        keys: &[String],
    ) {
        if mt == MatchType::Regex {
            // Leap-5: :regex is implemented locally
            // (crate::regex); it still needs the capability
            // declared, and every pattern must compile here so
            // a broken pattern is caught before upload.
            need(out, script, "regex", ":regex match type");
            let case_insensitive = !matches!(comparator, Comparator::Octet);
            for key in keys {
                if let Err(e) = crate::regex::Regex::compile(key, case_insensitive) {
                    out.push(diag(
                        SieveSeverity::Error,
                        format!(":regex pattern {key:?} does not compile: {e}"),
                    ));
                }
            }
        }
        if let Comparator::Unknown(name) = comparator {
            out.push(diag(
                SieveSeverity::Error,
                format!("unsupported comparator {name:?} (i;ascii-casemap and i;octet only)"),
            ));
        }
    }
    fn walk_cmds(out: &mut Vec<SieveDiagnostic>, script: &SieveScript, cmds: &[SieveCommand]) {
        for cmd in cmds {
            match cmd {
                SieveCommand::Require(_) | SieveCommand::Stop => {}
                SieveCommand::If {
                    branches,
                    else_block,
                } => {
                    for (t, block) in branches {
                        walk_test(out, script, t);
                        walk_cmds(out, script, block);
                    }
                    if let Some(block) = else_block {
                        walk_cmds(out, script, block);
                    }
                }
                SieveCommand::Action(action) => match action {
                    SieveAction::Keep { flags } => {
                        if !flags.is_empty() {
                            need(out, script, "imap4flags", "keep :flags");
                        }
                    }
                    SieveAction::Discard => {}
                    SieveAction::FileInto {
                        folder,
                        flags,
                        copy,
                    } => {
                        need(out, script, "fileinto", "fileinto");
                        if !flags.is_empty() {
                            need(out, script, "imap4flags", "fileinto :flags");
                        }
                        if *copy {
                            need(out, script, "copy", ":copy");
                        }
                        if folder.trim().is_empty() {
                            out.push(diag(SieveSeverity::Error, "fileinto with empty folder"));
                        }
                    }
                    SieveAction::Redirect { address, copy } => {
                        if *copy {
                            need(out, script, "copy", ":copy");
                        }
                        if !crate::is_valid_email(address) {
                            out.push(diag(
                                SieveSeverity::Error,
                                format!("redirect address {address:?} is not a valid email"),
                            ));
                        }
                    }
                    SieveAction::Reject { .. } => {
                        if !script
                            .requires
                            .iter()
                            .any(|r| r == "reject" || r == "ereject")
                        {
                            out.push(diag(
                                SieveSeverity::Error,
                                "reject needs require \"reject\"",
                            ));
                        }
                    }
                    SieveAction::SetFlag(_)
                    | SieveAction::AddFlag(_)
                    | SieveAction::RemoveFlag(_) => {
                        need(out, script, "imap4flags", "flag actions");
                    }
                    SieveAction::Vacation { days, message, .. } => {
                        need(out, script, "vacation", "vacation");
                        if let Some(d) = days {
                            if *d == 0 || *d > 365 {
                                out.push(diag(
                                    SieveSeverity::Error,
                                    "vacation :days must be 1..=365",
                                ));
                            }
                        }
                        if message.trim().is_empty() {
                            out.push(diag(SieveSeverity::Error, "vacation with empty message"));
                        }
                    }
                },
            }
        }
    }
    walk_cmds(&mut out, script, &script.commands);
    out
}

// ---------------- evaluator (local preview) ----------------

/// Caller-supplied facts the message model does not carry.
/// Envelope addresses are never guessed from headers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SieveContext {
    pub envelope_from: Option<String>,
    pub envelope_to: Vec<String>,
    /// Raw message size for the `size` test; `None` estimates
    /// from subject + body + attachment metadata.
    pub size_bytes: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SieveOutcome {
    pub actions: Vec<SieveAction>,
    /// True when delivery to INBOX still happens implicitly
    /// (no explicit keep, nothing cancelled it).
    pub implicit_keep: bool,
    pub stopped: bool,
    pub diagnostics: Vec<String>,
}

impl SieveOutcome {
    pub fn describe(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.actions.iter().map(|a| a.describe()).collect();
        if self.implicit_keep {
            lines.push("implicit keep (deliver to INBOX)".into());
        }
        lines
    }
}

fn fold(s: &str, comparator: &Comparator) -> String {
    match comparator {
        Comparator::Octet | Comparator::Unknown(_) => s.to_string(),
        Comparator::AsciiCasemap => s.to_ascii_lowercase(),
    }
}

/// Sieve `:matches` glob: `*` any run, `?` one char, `\` escapes.
pub fn sieve_matches(pattern: &str, value: &str, comparator: &Comparator) -> bool {
    let pat: Vec<char> = fold(pattern, comparator).chars().collect();
    let val: Vec<char> = fold(value, comparator).chars().collect();
    // Iterative glob with backtracking on the last '*'.
    let (mut p, mut v) = (0usize, 0usize);
    let (mut star, mut star_v): (Option<usize>, usize) = (None, 0);
    while v < val.len() {
        if p < pat.len() {
            match pat[p] {
                '*' => {
                    star = Some(p);
                    star_v = v;
                    p += 1;
                    continue;
                }
                '?' => {
                    p += 1;
                    v += 1;
                    continue;
                }
                '\\' if p + 1 < pat.len() => {
                    if pat[p + 1] == val[v] {
                        p += 2;
                        v += 1;
                        continue;
                    }
                }
                c if c == val[v] => {
                    p += 1;
                    v += 1;
                    continue;
                }
                _ => {}
            }
        }
        match star {
            Some(s) => {
                p = s + 1;
                star_v += 1;
                v = star_v;
            }
            None => return false,
        }
    }
    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }
    p == pat.len()
}

fn key_matches(
    values: &[String],
    keys: &[String],
    mt: MatchType,
    comparator: &Comparator,
    diagnostics: &mut Vec<String>,
) -> bool {
    if mt == MatchType::Regex {
        // Leap-5: real local evaluation via crate::regex.
        // A pattern that does not compile, a value past the
        // preview bound, or a step-budget exhaustion is a
        // diagnostic plus false for that key — never a
        // substring approximation.
        let case_insensitive = !matches!(comparator, Comparator::Octet);
        let mut matched = false;
        for key in keys {
            match crate::regex::Regex::compile(key, case_insensitive) {
                Ok(regex) => {
                    for value in values {
                        match regex.is_match(value) {
                            Ok(true) => matched = true,
                            Ok(false) => {}
                            Err(e) => diagnostics
                                .push(format!(":regex preview limit: {e}; key treated as false")),
                        }
                    }
                }
                Err(e) => diagnostics.push(format!(
                    ":regex pattern {key:?} does not compile: {e}; key treated as false"
                )),
            }
        }
        return matched;
    }
    values.iter().any(|value| {
        keys.iter().any(|key| match mt {
            MatchType::Contains => fold(value, comparator).contains(&fold(key, comparator)),
            MatchType::Is => fold(value, comparator) == fold(key, comparator),
            MatchType::Matches => sieve_matches(key, value, comparator),
            MatchType::Regex => false,
        })
    })
}

/// Header values this client actually holds. Unknown headers are
/// absent (so `exists` is honestly false), never fabricated.
fn header_values(msg: &Message, name: &str) -> Vec<String> {
    let addr = |a: &crate::Address| match &a.name {
        Some(n) => format!("{n} <{}>", a.email),
        None => a.email.clone(),
    };
    match name.to_ascii_lowercase().as_str() {
        "subject" => vec![msg.subject.clone()],
        "from" => vec![addr(&msg.from)],
        "to" => msg.to.iter().map(addr).collect(),
        "cc" => msg.cc.iter().map(addr).collect(),
        "bcc" => msg.bcc.iter().map(addr).collect(),
        "message-id" => msg
            .message_id_header
            .iter()
            .map(|id| format!("<{id}>"))
            .collect(),
        "list-id" => msg.list_id.iter().cloned().collect(),
        "list-unsubscribe" => msg.list_unsubscribe.iter().cloned().collect(),
        "content-type" => vec![if msg.attachments.is_empty() {
            "text/plain".to_string()
        } else {
            "multipart/mixed".to_string()
        }],
        _ => Vec::new(),
    }
}

fn address_values(msg: &Message, name: &str, part: AddressPart) -> Vec<String> {
    let emails: Vec<String> = match name.to_ascii_lowercase().as_str() {
        "from" => vec![msg.from.email.clone()],
        "to" => msg.to.iter().map(|a| a.email.clone()).collect(),
        "cc" => msg.cc.iter().map(|a| a.email.clone()).collect(),
        "bcc" => msg.bcc.iter().map(|a| a.email.clone()).collect(),
        _ => Vec::new(),
    };
    emails
        .iter()
        .map(|e| match part {
            AddressPart::All => e.clone(),
            AddressPart::LocalPart => e.split('@').next().unwrap_or("").to_string(),
            AddressPart::Domain => e.rsplit('@').next().unwrap_or("").to_string(),
        })
        .collect()
}

fn eval_test(
    t: &SieveTest,
    msg: &Message,
    ctx: &SieveContext,
    diagnostics: &mut Vec<String>,
) -> bool {
    match t {
        SieveTest::True => true,
        SieveTest::False => false,
        SieveTest::AllOf(ts) => ts.iter().all(|t| eval_test(t, msg, ctx, diagnostics)),
        SieveTest::AnyOf(ts) => ts.iter().any(|t| eval_test(t, msg, ctx, diagnostics)),
        SieveTest::Not(t) => !eval_test(t, msg, ctx, diagnostics),
        SieveTest::Header {
            names,
            keys,
            match_type,
            comparator,
        } => names.iter().any(|n| {
            key_matches(
                &header_values(msg, n),
                keys,
                *match_type,
                comparator,
                diagnostics,
            )
        }),
        SieveTest::Address {
            names,
            keys,
            match_type,
            comparator,
            part,
        } => names.iter().any(|n| {
            key_matches(
                &address_values(msg, n, *part),
                keys,
                *match_type,
                comparator,
                diagnostics,
            )
        }),
        SieveTest::Envelope {
            names,
            keys,
            match_type,
            comparator,
            part,
        } => names.iter().any(|n| {
            let raw: Vec<String> = match n.to_ascii_lowercase().as_str() {
                "from" => ctx.envelope_from.iter().cloned().collect(),
                "to" => ctx.envelope_to.clone(),
                _ => Vec::new(),
            };
            let values: Vec<String> = raw
                .iter()
                .map(|e| match part {
                    AddressPart::All => e.clone(),
                    AddressPart::LocalPart => e.split('@').next().unwrap_or("").to_string(),
                    AddressPart::Domain => e.rsplit('@').next().unwrap_or("").to_string(),
                })
                .collect();
            key_matches(&values, keys, *match_type, comparator, diagnostics)
        }),
        SieveTest::Exists(names) => names.iter().all(|n| !header_values(msg, n).is_empty()),
        SieveTest::Size { over, bytes } => {
            let size = ctx.size_bytes.unwrap_or_else(|| {
                (msg.subject.len()
                    + msg.body_text.len()
                    + msg
                        .attachments
                        .iter()
                        .map(|a| a.size_bytes as usize)
                        .sum::<usize>()) as u64
            });
            if *over {
                size > *bytes
            } else {
                size < *bytes
            }
        }
        SieveTest::Body {
            keys,
            match_type,
            comparator,
        } => key_matches(
            &[msg.body_text.clone()],
            keys,
            *match_type,
            comparator,
            diagnostics,
        ),
    }
}

/// Preview what a script would do to one message, locally.
/// This never sends, files, or deletes anything.
pub fn evaluate_sieve(script: &SieveScript, msg: &Message, ctx: &SieveContext) -> SieveOutcome {
    fn run(
        cmds: &[SieveCommand],
        msg: &Message,
        ctx: &SieveContext,
        out: &mut SieveOutcome,
        cancelled: &mut bool,
        explicit_keep: &mut bool,
    ) {
        for cmd in cmds {
            if out.stopped {
                return;
            }
            match cmd {
                SieveCommand::Require(_) => {}
                SieveCommand::Stop => out.stopped = true,
                SieveCommand::Action(action) => {
                    if matches!(action, SieveAction::Keep { .. }) {
                        *explicit_keep = true;
                    }
                    if action.cancels_implicit_keep() {
                        *cancelled = true;
                    }
                    if matches!(action, SieveAction::Vacation { .. }) {
                        out.diagnostics.push(
                            "vacation modelled only; this client does not send replies".into(),
                        );
                    }
                    out.actions.push(action.clone());
                }
                SieveCommand::If {
                    branches,
                    else_block,
                } => {
                    let mut taken = false;
                    for (test, block) in branches {
                        if eval_test(test, msg, ctx, &mut out.diagnostics) {
                            run(block, msg, ctx, out, cancelled, explicit_keep);
                            taken = true;
                            break;
                        }
                    }
                    if !taken {
                        if let Some(block) = else_block {
                            run(block, msg, ctx, out, cancelled, explicit_keep);
                        }
                    }
                }
            }
        }
    }
    let mut out = SieveOutcome::default();
    let (mut cancelled, mut explicit_keep) = (false, false);
    run(
        &script.commands,
        msg,
        ctx,
        &mut out,
        &mut cancelled,
        &mut explicit_keep,
    );
    out.implicit_keep = !cancelled && !explicit_keep;
    out
}

// ---------------- vacation reply planning (Leap-5) ----------------

/// Why a vacation reply must NOT be sent for a message.
/// Planning only: this crate still sends no vacation replies;
/// the planner produces the draft a host/server would send,
/// with the RFC 5230 suppression rules applied, so the
/// decision is testable offline instead of folklore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VacationSuppression {
    /// List mail (`List-Id` / `List-Unsubscribe` present):
    /// never auto-reply to a list.
    ListMail,
    /// Sender looks automated (noreply / mailer-daemon / …).
    AutomatedSender(String),
    /// The sender is one of the account's own addresses.
    OwnAddress,
    /// A reply already went to this sender inside the
    /// `:days` window (RFC 5230 default 7 days).
    AlreadyReplied { days: u32, last_reply_unix: i64 },
    /// The vacation message text is empty.
    EmptyMessage,
    /// No usable sender address.
    NoSender,
}

impl std::fmt::Display for VacationSuppression {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VacationSuppression::ListMail => write!(f, "list mail; vacation reply suppressed"),
            VacationSuppression::AutomatedSender(from) => {
                write!(f, "automated sender {from}; vacation reply suppressed")
            }
            VacationSuppression::OwnAddress => {
                write!(f, "own address; vacation reply suppressed")
            }
            VacationSuppression::AlreadyReplied {
                days,
                last_reply_unix,
            } => write!(
                f,
                "already replied at {last_reply_unix}, inside the {days}-day window"
            ),
            VacationSuppression::EmptyMessage => write!(f, "vacation message is empty"),
            VacationSuppression::NoSender => write!(f, "message has no sender address"),
        }
    }
}

/// A vacation reply ready to hand to the normal send path.
/// Nothing here sends: the caller queues it like any draft,
/// and records the send time per sender for the `:days`
/// suppression window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VacationReplyDraft {
    pub to: String,
    pub subject: String,
    pub body: String,
    /// `In-Reply-To` / `References` values (angle brackets
    /// included), when the original carried a Message-ID.
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// Extra headers the send path must include verbatim
    /// (`Auto-Submitted: auto-replied`, RFC 3834/5230).
    pub headers: Vec<(String, String)>,
}

/// Local-parts that mark an automated sender for vacation
/// suppression (RFC 5230 section 4.5 guidance, conservative
/// set; matching is on the exact local-part, ASCII-folded,
/// with `.`/`-`/`_` separators normalised away).
const AUTOMATED_LOCAL_PARTS: &[&str] = &[
    "noreply",
    "no-reply",
    "donotreply",
    "do-not-reply",
    "mailer-daemon",
    "postmaster",
    "bounce",
    "bounces",
    "notifications",
    "notification",
    "automated",
    "auto-reply",
    "autoreply",
];

/// Plan a vacation reply for `msg` from a `vacation` action's
/// fields. `own_addresses` are the account's addresses;
/// `last_reply_unix` is when a vacation reply last went to
/// this sender (caller-owned state, never guessed). Honest
/// limit: the message model does not carry the incoming
/// `Auto-Submitted` header, so auto-reply-to-auto-reply loops
/// through that header cannot be detected here — list and
/// automated-sender suppression plus the `:days` window are
/// what this planner can prove.
pub fn plan_vacation_reply(
    days: Option<u32>,
    subject: Option<&str>,
    message: &str,
    msg: &Message,
    own_addresses: &[&str],
    last_reply_unix: Option<i64>,
    now_unix: i64,
) -> Result<VacationReplyDraft, VacationSuppression> {
    if message.trim().is_empty() {
        return Err(VacationSuppression::EmptyMessage);
    }
    let from = msg.from.email.trim();
    if from.is_empty() || !from.contains('@') {
        return Err(VacationSuppression::NoSender);
    }
    if msg.list_id.is_some() || msg.list_unsubscribe.is_some() {
        return Err(VacationSuppression::ListMail);
    }
    if own_addresses
        .iter()
        .any(|own| own.trim().eq_ignore_ascii_case(from))
    {
        return Err(VacationSuppression::OwnAddress);
    }
    let local = from.split('@').next().unwrap_or("").to_ascii_lowercase();
    // Strip a subaddress tag (noreply+tag@) before matching.
    let local_base = local.split('+').next().unwrap_or("");
    if AUTOMATED_LOCAL_PARTS.contains(&local_base) {
        return Err(VacationSuppression::AutomatedSender(from.to_string()));
    }
    let days = days.unwrap_or(7).clamp(1, 365);
    if let Some(last) = last_reply_unix {
        if now_unix.saturating_sub(last) < i64::from(days) * 86_400 {
            return Err(VacationSuppression::AlreadyReplied {
                days,
                last_reply_unix: last,
            });
        }
    }
    let subject = match subject {
        Some(s) if !s.trim().is_empty() => s.trim().to_string(),
        _ => {
            let original = msg.subject.trim();
            if original.is_empty() {
                "Re: (no subject)".to_string()
            } else if original.len() >= 3 && original[..3].eq_ignore_ascii_case("re:") {
                original.to_string()
            } else {
                format!("Re: {original}")
            }
        }
    };
    let in_reply_to = msg
        .message_id_header
        .as_ref()
        .map(|id| format!("<{}>", id.trim().trim_matches(['<', '>'])));
    let mut references: Vec<String> = msg
        .references
        .iter()
        .map(|id| format!("<{}>", id.trim().trim_matches(['<', '>'])))
        .collect();
    if let Some(id) = &in_reply_to {
        if !references.contains(id) {
            references.push(id.clone());
        }
    }
    Ok(VacationReplyDraft {
        to: from.to_string(),
        subject,
        body: message.trim().to_string(),
        in_reply_to,
        references,
        headers: vec![("Auto-Submitted".into(), "auto-replied".into())],
    })
}

// ---------------- generation from local rules ----------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GeneratedSieve {
    pub script: String,
    /// Everything that could not be expressed server-side, named
    /// per rule. Non-empty means the script is NOT equivalent to
    /// the local rules; the caller must surface this.
    pub unmapped: Vec<String>,
}

fn sieve_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn condition_test(c: &Condition) -> Option<String> {
    match c {
        Condition::FromContains(n) => Some(format!("header :contains \"From\" {}", sieve_quote(n))),
        Condition::ToContains(n) => Some(format!(
            "header :contains [\"To\", \"Cc\"] {}",
            sieve_quote(n)
        )),
        Condition::SubjectContains(n) => {
            Some(format!("header :contains \"Subject\" {}", sieve_quote(n)))
        }
        Condition::BodyContains(n) => Some(format!("body :contains {}", sieve_quote(n))),
        Condition::FromDomain(n) => Some(format!(
            "address :domain :is \"From\" {}",
            sieve_quote(n.trim().trim_start_matches('@'))
        )),
        Condition::AttachmentNameContains(n) => Some(format!(
            "header :contains \"Content-Disposition\" {}",
            sieve_quote(n)
        )),
        // No core Sieve equivalent: attachment presence, local
        // read/flagged state, labels, and dates are client state
        // (or need extensions we do not generate). Reported.
        Condition::HasAttachment
        | Condition::IsUnread
        | Condition::IsFlagged
        | Condition::LabelContains(_)
        | Condition::DateBefore(_)
        | Condition::DateAfter(_) => None,
    }
}

fn label_keyword(label: &str) -> String {
    let mut kw = String::from("$");
    for c in label.chars() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            kw.push(c);
        } else if c == ' ' {
            kw.push('_');
        }
    }
    if kw.len() == 1 {
        kw.push_str("label");
    }
    kw
}

/// Generate a Sieve script from local rules. `folder_name`
/// resolves a local folder id to its server (IMAP) name; an
/// unresolvable move is reported, never guessed.
pub fn rules_to_sieve(
    rules: &[Rule],
    folder_name: impl Fn(&str) -> Option<String>,
) -> GeneratedSieve {
    let mut requires: Vec<&str> = Vec::new();
    let mut body = String::new();
    let mut unmapped = Vec::new();
    let need = |cap: &'static str, requires: &mut Vec<&'static str>| {
        if !requires.contains(&cap) {
            requires.push(cap);
        }
    };
    for rule in rules {
        if !rule.enabled {
            unmapped.push(format!("rule {:?}: disabled, skipped", rule.name));
            continue;
        }
        let mut tests: Vec<String> = Vec::new();
        let mut rule_unmapped = false;
        for cond in &rule.conditions {
            match condition_test(cond) {
                Some(t) => {
                    if matches!(cond, Condition::BodyContains(_)) {
                        need("body", &mut requires);
                    }
                    tests.push(t);
                }
                None => {
                    unmapped.push(format!(
                        "rule {:?}: condition {:?} has no generated Sieve equivalent",
                        rule.name,
                        cond.describe()
                    ));
                    rule_unmapped = true;
                }
            }
        }
        // In All mode dropping a condition would widen matching,
        // so the whole rule is skipped. In Any mode dropping one
        // narrows it; still reported above, rule kept.
        if tests.is_empty() || (rule_unmapped && rule.mode == MatchMode::All) {
            if !tests.is_empty() {
                unmapped.push(format!(
                    "rule {:?}: skipped whole (all-conditions rule with unmappable part)",
                    rule.name
                ));
            }
            continue;
        }
        let test_expr = if tests.len() == 1 {
            tests.remove(0)
        } else {
            let joiner = match rule.mode {
                MatchMode::All => "allof",
                MatchMode::Any => "anyof",
            };
            format!("{joiner}({})", tests.join(", "))
        };
        let mut actions: Vec<String> = Vec::new();
        for action in &rule.actions {
            match action {
                RuleAction::MoveToFolder(fid) => match folder_name(fid) {
                    Some(name) => {
                        need("fileinto", &mut requires);
                        actions.push(format!("fileinto {};", sieve_quote(&name)));
                    }
                    None => unmapped.push(format!(
                        "rule {:?}: folder {fid:?} has no known server name",
                        rule.name
                    )),
                },
                RuleAction::MoveToTrash => {
                    need("fileinto", &mut requires);
                    actions.push("fileinto \"Trash\";".into());
                }
                RuleAction::MoveToArchive => {
                    need("fileinto", &mut requires);
                    actions.push("fileinto \"Archive\";".into());
                }
                RuleAction::MarkRead => {
                    need("imap4flags", &mut requires);
                    actions.push("addflag \"\\\\Seen\";".into());
                }
                RuleAction::MarkUnread => {
                    need("imap4flags", &mut requires);
                    actions.push("removeflag \"\\\\Seen\";".into());
                }
                RuleAction::Flag => {
                    need("imap4flags", &mut requires);
                    actions.push("addflag \"\\\\Flagged\";".into());
                }
                RuleAction::Unflag => {
                    need("imap4flags", &mut requires);
                    actions.push("removeflag \"\\\\Flagged\";".into());
                }
                RuleAction::AddLabel(label) => {
                    need("imap4flags", &mut requires);
                    actions.push(format!("addflag {};", sieve_quote(&label_keyword(label))));
                }
            }
        }
        if actions.is_empty() {
            unmapped.push(format!(
                "rule {:?}: no mappable actions, skipped",
                rule.name
            ));
            continue;
        }
        if rule.stop_processing {
            actions.push("stop;".into());
        }
        body.push_str(&format!(
            "# {}\nif {test_expr} {{\n",
            rule.name.replace(['\n', '\r'], " ")
        ));
        for a in &actions {
            body.push_str(&format!("    {a}\n"));
        }
        body.push_str("}\n");
    }
    let mut script = String::from("# Generated by Crabby Mail from local rules.\n");
    if !requires.is_empty() {
        requires.sort_unstable();
        let list: Vec<String> = requires.iter().map(|r| sieve_quote(r)).collect();
        script.push_str(&format!("require [{}];\n", list.join(", ")));
    }
    script.push_str(&body);
    GeneratedSieve { script, unmapped }
}

// ---------------- ManageSieve (RFC 5804) framing ----------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManageSieveCaps {
    pub implementation: Option<String>,
    pub sasl: Vec<String>,
    pub sieve_capabilities: Vec<String>,
    pub starttls: bool,
    pub version: Option<String>,
    pub notify: Vec<String>,
    pub owner: Option<String>,
}

fn unquote(s: &str) -> Option<String> {
    let s = s.trim();
    let inner = s.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(n) => out.push(n),
                None => return None,
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// Parse the greeting / `CAPABILITY` reply lines. Unknown
/// capabilities are ignored (RFC 5804 section 2.4), not errors.
pub fn parse_managesieve_capabilities(text: &str) -> ManageSieveCaps {
    let mut caps = ManageSieveCaps::default();
    for line in text.lines() {
        let line = line.trim();
        // Split `"NAME" "value"` honouring the first quoted token.
        let Some(rest) = line.strip_prefix('"') else {
            continue;
        };
        let Some(end) = rest.find('"') else { continue };
        let name = rest[..end].to_ascii_uppercase();
        let value = unquote(rest[end + 1..].trim());
        match name.as_str() {
            "IMPLEMENTATION" => caps.implementation = value,
            "SASL" => {
                caps.sasl = value
                    .unwrap_or_default()
                    .split_whitespace()
                    .map(|s| s.to_ascii_uppercase())
                    .collect()
            }
            "SIEVE" => {
                caps.sieve_capabilities = value
                    .unwrap_or_default()
                    .split_whitespace()
                    .map(|s| s.to_ascii_lowercase())
                    .collect()
            }
            "STARTTLS" => caps.starttls = true,
            "VERSION" => caps.version = value,
            "NOTIFY" => {
                caps.notify = value
                    .unwrap_or_default()
                    .split_whitespace()
                    .map(|s| s.to_string())
                    .collect()
            }
            "OWNER" => caps.owner = value,
            _ => {}
        }
    }
    caps
}

/// RFC 5804 script names: no controls, quotes, backslash, or
/// path separators; bounded. Refusing beats escaping a name the
/// server would interpret differently.
pub fn validate_script_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.chars().count() > 128 {
        return Err("script name must be 1..=128 characters".into());
    }
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, '"' | '\\' | '/' | '\0'))
    {
        return Err("script name contains a forbidden character".into());
    }
    Ok(())
}

fn quoted_arg(name: &str) -> Result<String, String> {
    validate_script_name(name)?;
    Ok(sieve_quote(name))
}

pub fn managesieve_capability_command() -> String {
    "CAPABILITY\r\n".into()
}
pub fn managesieve_starttls_command() -> String {
    "STARTTLS\r\n".into()
}
pub fn managesieve_logout_command() -> String {
    "LOGOUT\r\n".into()
}
pub fn managesieve_noop_command() -> String {
    "NOOP\r\n".into()
}
pub fn managesieve_listscripts_command() -> String {
    "LISTSCRIPTS\r\n".into()
}

/// SASL PLAIN initial response. The caller owns the credential
/// and the TLS channel; this only frames it. Never log the result.
pub fn managesieve_authenticate_plain_command(username: &str, password: &str) -> String {
    let mut raw = Vec::with_capacity(username.len() + password.len() + 2);
    raw.push(0);
    raw.extend_from_slice(username.as_bytes());
    raw.push(0);
    raw.extend_from_slice(password.as_bytes());
    format!("AUTHENTICATE \"PLAIN\" \"{}\"\r\n", base64_encode(&raw))
}

/// `PUTSCRIPT "name" {n+}` + literal. The non-synchronizing
/// literal form is what RFC 5804 examples use; the byte count is
/// exact (UTF-8 bytes, not chars).
pub fn managesieve_putscript_command(name: &str, script: &str) -> Result<String, String> {
    if script.len() > MAX_SIEVE_SCRIPT_BYTES {
        return Err("script exceeds 256 KiB bound".into());
    }
    Ok(format!(
        "PUTSCRIPT {} {{{}+}}\r\n{}",
        quoted_arg(name)?,
        script.len(),
        script
    ))
}

pub fn managesieve_checkscript_command(script: &str) -> Result<String, String> {
    if script.len() > MAX_SIEVE_SCRIPT_BYTES {
        return Err("script exceeds 256 KiB bound".into());
    }
    Ok(format!("CHECKSCRIPT {{{}+}}\r\n{}", script.len(), script))
}

pub fn managesieve_getscript_command(name: &str) -> Result<String, String> {
    Ok(format!("GETSCRIPT {}\r\n", quoted_arg(name)?))
}
pub fn managesieve_setactive_command(name: &str) -> Result<String, String> {
    // Empty name deactivates all scripts (RFC 5804 section 2.8).
    if name.is_empty() {
        return Ok("SETACTIVE \"\"\r\n".into());
    }
    Ok(format!("SETACTIVE {}\r\n", quoted_arg(name)?))
}
pub fn managesieve_deletescript_command(name: &str) -> Result<String, String> {
    Ok(format!("DELETESCRIPT {}\r\n", quoted_arg(name)?))
}
pub fn managesieve_renamescript_command(old: &str, new: &str) -> Result<String, String> {
    Ok(format!(
        "RENAMESCRIPT {} {}\r\n",
        quoted_arg(old)?,
        quoted_arg(new)?
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManageSieveStatus {
    Ok,
    No,
    Bye,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManageSieveResponse {
    pub status: ManageSieveStatus,
    /// Parenthesized response code, e.g. `QUOTA/MAXSIZE`,
    /// `NONEXISTENT`, `ALREADYEXISTS`, `ACTIVE`, `TRYLATER`.
    pub code: Option<String>,
    pub message: String,
}

/// Parse a final `OK`/`NO`/`BYE` line (with optional code).
pub fn parse_managesieve_response(line: &str) -> Option<ManageSieveResponse> {
    let line = line.trim();
    let (status, rest) = if let Some(r) = strip_word(line, "OK") {
        (ManageSieveStatus::Ok, r)
    } else if let Some(r) = strip_word(line, "NO") {
        (ManageSieveStatus::No, r)
    } else if let Some(r) = strip_word(line, "BYE") {
        (ManageSieveStatus::Bye, r)
    } else {
        return None;
    };
    let rest = rest.trim();
    let (code, message) = if let Some(after) = rest.strip_prefix('(') {
        match after.find(')') {
            Some(end) => (
                Some(after[..end].trim().to_ascii_uppercase()),
                after[end + 1..].trim().to_string(),
            ),
            None => (None, rest.to_string()),
        }
    } else {
        (None, rest.to_string())
    };
    Some(ManageSieveResponse {
        status,
        code,
        message: unquote(&message).unwrap_or(message),
    })
}

fn strip_word<'a>(line: &'a str, word: &str) -> Option<&'a str> {
    let head = line.get(..word.len())?;
    if !head.eq_ignore_ascii_case(word) {
        return None;
    }
    let rest = &line[word.len()..];
    if rest.is_empty() || rest.starts_with([' ', '\t', '(']) {
        Some(rest)
    } else {
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManageSieveScriptInfo {
    pub name: String,
    pub active: bool,
}

/// Parse `LISTSCRIPTS` reply lines (`"name"` / `"name" ACTIVE`),
/// stopping at the final OK/NO/BYE line.
pub fn parse_managesieve_listscripts(text: &str) -> Vec<ManageSieveScriptInfo> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if parse_managesieve_response(line).is_some() {
            break;
        }
        let Some(rest) = line.strip_prefix('"') else {
            continue;
        };
        // Find the closing quote honouring backslash escapes.
        let mut name = String::new();
        let mut chars = rest.chars();
        let mut closed = false;
        let mut tail = String::new();
        while let Some(c) = chars.next() {
            if closed {
                tail.push(c);
            } else if c == '\\' {
                if let Some(n) = chars.next() {
                    name.push(n);
                }
            } else if c == '"' {
                closed = true;
            } else {
                name.push(c);
            }
        }
        if closed && !name.is_empty() && out.len() < 1024 {
            out.push(ManageSieveScriptInfo {
                name,
                active: tail.trim().eq_ignore_ascii_case("ACTIVE"),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Address, Flags};

    fn msg(from: &str, subject: &str) -> Message {
        Message {
            id: "m1".into(),
            account_id: "a".into(),
            folder_id: "inbox".into(),
            message_id_header: Some("id@example.com".into()),
            in_reply_to: None,
            references: vec![],
            from: Address::new(Some("Sender"), from),
            to: vec![Address::new(None, "me@example.com")],
            cc: vec![],
            bcc: vec![],
            subject: subject.into(),
            date_unix: 1_700_000_000,
            body_text: "hello invoice attached".into(),
            body_html: None,
            flags: Flags::default(),
            attachments: vec![],
            labels: vec![],
            modseq: None,
            list_unsubscribe: None,
            list_unsubscribe_post: false,
            list_id: Some("<list.example.com>".into()),
        }
    }

    fn eval(script: &str, m: &Message) -> SieveOutcome {
        let parsed = parse_sieve(script).expect("parse");
        evaluate_sieve(&parsed, m, &SieveContext::default())
    }

    #[test]
    fn parse_require_if_fileinto_and_implicit_keep_cancelled() {
        let out = eval(
            "require [\"fileinto\"];\nif header :contains \"Subject\" \"invoice\" { fileinto \"Billing\"; }",
            &msg("a@b.com", "Your Invoice"),
        );
        assert_eq!(out.actions.len(), 1);
        assert!(!out.implicit_keep);
        // Non-matching mail keeps implicitly.
        let out = eval(
            "require [\"fileinto\"];\nif header :contains \"Subject\" \"invoice\" { fileinto \"Billing\"; }",
            &msg("a@b.com", "hello"),
        );
        assert!(out.actions.is_empty() && out.implicit_keep);
    }

    #[test]
    fn elsif_else_stop_and_copy_keeps_implicit() {
        let script = r#"
            require ["fileinto", "copy"];
            if address :domain :is "From" "spam.example" { discard; }
            elsif header :matches "Subject" "*sale*" { fileinto :copy "Promos"; stop; }
            else { keep; }
            fileinto "Never";
        "#;
        let out = eval(script, &msg("x@spam.example", "hi"));
        // No stop in the discard branch: the unconditional
        // fileinto after the if still runs (RFC 5228 control flow).
        assert_eq!(out.actions.len(), 2);
        assert_eq!(out.actions[0], SieveAction::Discard);
        assert!(!out.implicit_keep);
        let out = eval(script, &msg("x@ok.example", "Big SALE today"));
        assert_eq!(out.actions.len(), 1, "stop prevents later fileinto");
        assert!(out.implicit_keep, ":copy keeps implicit delivery");
        assert!(out.stopped);
        let out = eval(script, &msg("x@ok.example", "plain"));
        // else keep, then unconditional fileinto still runs.
        assert_eq!(out.actions.len(), 2);
        assert!(!out.implicit_keep);
    }

    #[test]
    fn allof_anyof_not_exists_size_body_envelope() {
        let script = r#"
            require ["body", "fileinto"];
            if allof (exists "List-Id", not header :contains "Subject" "urgent",
                      size :under 1M, body :contains "invoice",
                      envelope :domain :is "From" "b.com") {
                fileinto "Lists";
            }
        "#;
        let parsed = parse_sieve(script).unwrap();
        let ctx = SieveContext {
            envelope_from: Some("bounce@b.com".into()),
            envelope_to: vec!["me@example.com".into()],
            size_bytes: Some(500),
        };
        let out = evaluate_sieve(&parsed, &msg("a@b.com", "news"), &ctx);
        assert_eq!(out.actions.len(), 1);
        // Without envelope facts the envelope test is honestly false.
        let out = evaluate_sieve(&parsed, &msg("a@b.com", "news"), &SieveContext::default());
        assert!(out.actions.is_empty() && out.implicit_keep);
        // anyof + size suffix arithmetic.
        let out = eval(
            "if anyof (size :over 1K, header :is \"Subject\" \"x\") { discard; }",
            &msg("a@b.com", "x"),
        );
        assert_eq!(out.actions, vec![SieveAction::Discard]);
    }

    #[test]
    fn matches_glob_and_comparators() {
        assert!(sieve_matches(
            "*@*.example",
            "a@b.example",
            &Comparator::AsciiCasemap
        ));
        assert!(sieve_matches("a?c", "abc", &Comparator::AsciiCasemap));
        assert!(!sieve_matches("a?c", "ac", &Comparator::AsciiCasemap));
        assert!(sieve_matches("100\\%", "100%", &Comparator::AsciiCasemap));
        assert!(sieve_matches("SALE", "sale", &Comparator::AsciiCasemap));
        assert!(!sieve_matches("SALE", "sale", &Comparator::Octet));
        assert!(!sieve_matches(
            "*a*a*a*b",
            "aaaaaaaaaaaaaaaaaaaa",
            &Comparator::AsciiCasemap
        ));
    }

    #[test]
    fn flags_and_vacation_modelled_not_sent() {
        let script = r#"
            require ["imap4flags", "vacation"];
            addflag "\\Seen $Work";
            vacation :days 3 :subject "Away" "Back soon.";
            keep :flags "\\Flagged";
        "#;
        let parsed = parse_sieve(script).unwrap();
        assert!(validate_sieve(&parsed).is_empty());
        let out = evaluate_sieve(&parsed, &msg("a@b.com", "hi"), &SieveContext::default());
        assert_eq!(out.actions.len(), 3);
        assert!(out.diagnostics.iter().any(|d| d.contains("does not send")));
        assert!(!out.implicit_keep, "explicit keep");
    }

    #[test]
    fn text_literal_and_comments() {
        let script = "require \"reject\"; # comment\n/* block\n comment */\nif true { reject text:\nNo thanks.\n..dot line\n.\n; }";
        let parsed = parse_sieve(script).unwrap();
        let out = evaluate_sieve(&parsed, &msg("a@b.com", "hi"), &SieveContext::default());
        match &out.actions[0] {
            SieveAction::Reject { reason } => {
                assert!(reason.contains("No thanks."));
                assert!(reason.contains(".dot line"));
            }
            other => panic!("expected reject, got {other:?}"),
        }
    }

    #[test]
    fn parse_errors_carry_lines_and_bounds() {
        assert_eq!(
            parse_sieve("if header \"Subject\" { keep; }")
                .unwrap_err()
                .line,
            1
        );
        assert!(parse_sieve("frobnicate;").is_err());
        assert!(parse_sieve("if unknowntest \"x\" { keep; }").is_err());
        assert!(parse_sieve("keep").is_err(), "missing semicolon");
        assert!(parse_sieve("/* never closed").is_err());
        assert!(parse_sieve(&"keep;".repeat(MAX_SIEVE_COMMANDS + 1)).is_err());
        let deep = format!("{}true{} {{ keep; }}", "if not ".repeat(40), "");
        assert!(parse_sieve(&deep).is_err(), "nesting bound");
    }

    #[test]
    fn validation_missing_require_regex_and_late_require() {
        let parsed = parse_sieve("fileinto \"X\";").unwrap();
        let diags = validate_sieve(&parsed);
        assert!(diags.iter().any(|d| d.message.contains("fileinto")));
        let parsed = parse_sieve("keep; require \"fileinto\";").unwrap();
        assert!(validate_sieve(&parsed)
            .iter()
            .any(|d| d.message.contains("require after")));
        // Leap-5: :regex without require "regex" is a
        // validation error, but the local evaluator really
        // evaluates it (no substring approximation).
        let parsed = parse_sieve("if header :regex \"Subject\" \"a.*\" { discard; }").unwrap();
        assert!(validate_sieve(&parsed)
            .iter()
            .any(|d| d.message.contains(":regex")));
        let out = evaluate_sieve(&parsed, &msg("a@b.com", "abc"), &SieveContext::default());
        assert_eq!(out.actions.len(), 1, "regex evaluated for real");
        let out = evaluate_sieve(&parsed, &msg("a@b.com", "xyz"), &SieveContext::default());
        assert!(out.actions.is_empty(), "a.* does not match xyz anywhere");
        let parsed = parse_sieve("require \"made-up-cap\"; keep;").unwrap();
        assert!(validate_sieve(&parsed)
            .iter()
            .any(|d| d.severity == SieveSeverity::Warning));
        let parsed = parse_sieve("redirect \"not an address\";").unwrap();
        assert!(!validate_sieve(&parsed).is_empty());
    }

    #[test]
    fn regex_match_type_validates_and_evaluates() {
        // Leap-5: anchored pattern, default ASCII-casemap.
        let script = "require [\"regex\", \"fileinto\"];\nif header :regex \"Subject\" \"^invoice #[0-9]+$\" { fileinto \"Billing\"; }";
        let parsed = parse_sieve(script).unwrap();
        let diags = validate_sieve(&parsed);
        assert!(
            diags.iter().all(|d| d.severity != SieveSeverity::Error),
            "{diags:?}"
        );
        let hit = evaluate_sieve(
            &parsed,
            &msg("billing@example.com", "Invoice #4242"),
            &SieveContext::default(),
        );
        assert_eq!(hit.actions.len(), 1);
        let miss = evaluate_sieve(
            &parsed,
            &msg("billing@example.com", "Re: Invoice #4242"),
            &SieveContext::default(),
        );
        assert!(miss.actions.is_empty());
        // A pattern that does not compile is a validation
        // error and an evaluator diagnostic, never a match.
        let bad = parse_sieve(
            "require \"regex\";\nif header :regex \"Subject\" \"(unclosed\" { discard; }",
        )
        .unwrap();
        assert!(validate_sieve(&bad)
            .iter()
            .any(|d| d.severity == SieveSeverity::Error && d.message.contains("does not compile")));
        let out = evaluate_sieve(&bad, &msg("a@b.com", "x"), &SieveContext::default());
        assert!(out.actions.is_empty());
        assert!(out
            .diagnostics
            .iter()
            .any(|d| d.contains("does not compile")));
        // i;octet makes :regex case-sensitive.
        let octet = parse_sieve(
            "require [\"regex\", \"comparator-i;octet\"];\nif header :regex :comparator \"i;octet\" \"Subject\" \"^Invoice\" { discard; }",
        )
        .unwrap();
        assert!(
            evaluate_sieve(&octet, &msg("a@b.com", "invoice"), &SieveContext::default())
                .actions
                .is_empty()
        );
        assert_eq!(
            evaluate_sieve(&octet, &msg("a@b.com", "Invoice"), &SieveContext::default())
                .actions
                .len(),
            1
        );
    }

    #[test]
    fn vacation_reply_planning_suppresses_and_drafts() {
        let now = 1_800_000_000i64;
        let mut m = msg("alice@example.com", "Lunch tomorrow?");
        m.list_id = None; // fixture carries one; not list mail here
        let draft = plan_vacation_reply(
            Some(7),
            None,
            "Away until Monday.",
            &m,
            &["me@example.com"],
            None,
            now,
        )
        .unwrap();
        assert_eq!(draft.to, "alice@example.com");
        assert_eq!(draft.subject, "Re: Lunch tomorrow?");
        assert_eq!(draft.in_reply_to.as_deref(), Some("<id@example.com>"));
        assert_eq!(draft.references, vec!["<id@example.com>".to_string()]);
        assert_eq!(
            draft.headers,
            vec![("Auto-Submitted".to_string(), "auto-replied".to_string())]
        );
        // Explicit subject wins; Re: is not doubled.
        m.subject = "Re: Lunch tomorrow?".into();
        let draft = plan_vacation_reply(None, None, "Away.", &m, &[], None, now).unwrap();
        assert_eq!(draft.subject, "Re: Lunch tomorrow?");
        // Suppression: list mail, automated sender, own
        // address, inside the :days window, empty message.
        m.list_id = Some("News <news.example.com>".into());
        assert_eq!(
            plan_vacation_reply(None, None, "Away.", &m, &[], None, now),
            Err(VacationSuppression::ListMail)
        );
        m.list_id = None;
        m.from = Address::new(None, "no-reply+tag@example.com");
        assert!(matches!(
            plan_vacation_reply(None, None, "Away.", &m, &[], None, now),
            Err(VacationSuppression::AutomatedSender(_))
        ));
        m.from = Address::new(None, "me@example.com");
        assert_eq!(
            plan_vacation_reply(None, None, "Away.", &m, &["ME@example.com"], None, now),
            Err(VacationSuppression::OwnAddress)
        );
        m.from = Address::new(None, "alice@example.com");
        assert!(matches!(
            plan_vacation_reply(Some(7), None, "Away.", &m, &[], Some(now - 86_400), now),
            Err(VacationSuppression::AlreadyReplied { days: 7, .. })
        ));
        // Outside the window it drafts again.
        assert!(
            plan_vacation_reply(Some(7), None, "Away.", &m, &[], Some(now - 8 * 86_400), now)
                .is_ok()
        );
        assert_eq!(
            plan_vacation_reply(None, None, "  ", &m, &[], None, now),
            Err(VacationSuppression::EmptyMessage)
        );
    }

    #[test]
    fn rules_generation_maps_and_reports_unmappable() {
        let rules = vec![
            Rule {
                id: "r1".into(),
                name: "Billing".into(),
                enabled: true,
                mode: MatchMode::All,
                conditions: vec![
                    Condition::FromDomain("billing.example".into()),
                    Condition::SubjectContains("invoice \"due\"".into()),
                ],
                actions: vec![
                    RuleAction::MoveToFolder("f-billing".into()),
                    RuleAction::MarkRead,
                    RuleAction::AddLabel("Work Stuff".into()),
                ],
                stop_processing: true,
            },
            Rule {
                id: "r2".into(),
                name: "Unread sweep".into(),
                enabled: true,
                mode: MatchMode::All,
                conditions: vec![Condition::IsUnread],
                actions: vec![RuleAction::MoveToArchive],
                stop_processing: false,
            },
            Rule {
                id: "r3".into(),
                name: "Off".into(),
                enabled: false,
                mode: MatchMode::Any,
                conditions: vec![Condition::SubjectContains("x".into())],
                actions: vec![RuleAction::Flag],
                stop_processing: false,
            },
        ];
        let gen = rules_to_sieve(&rules, |fid| {
            (fid == "f-billing").then(|| "INBOX.Billing".to_string())
        });
        assert!(gen
            .script
            .contains("require [\"fileinto\", \"imap4flags\"];"));
        assert!(gen.script.contains("fileinto \"INBOX.Billing\";"));
        assert!(gen.script.contains("addflag \"\\\\Seen\";"));
        assert!(gen.script.contains("$Work_Stuff"));
        assert!(gen.script.contains("invoice \\\"due\\\""), "quoted escape");
        assert!(gen.unmapped.iter().any(|u| u.contains("Unread sweep")));
        assert!(gen.unmapped.iter().any(|u| u.contains("disabled")));
        // Generated script parses, validates, and evaluates.
        let parsed = parse_sieve(&gen.script).expect("generated parses");
        assert!(
            validate_sieve(&parsed).is_empty(),
            "{:?}",
            validate_sieve(&parsed)
        );
        let out = evaluate_sieve(
            &parsed,
            &msg("pay@billing.example", "invoice \"due\" now"),
            &SieveContext::default(),
        );
        assert!(out.stopped && !out.implicit_keep);
        assert_eq!(out.actions.len(), 3);
    }

    #[test]
    fn managesieve_capabilities_and_commands() {
        let caps = parse_managesieve_capabilities(
            "\"IMPLEMENTATION\" \"Cyrus timsieved v3\"\r\n\"SASL\" \"PLAIN LOGIN\"\r\n\"SIEVE\" \"fileinto reject imap4flags\"\r\n\"STARTTLS\"\r\n\"VERSION\" \"1.0\"\r\nOK\r\n",
        );
        assert_eq!(caps.implementation.as_deref(), Some("Cyrus timsieved v3"));
        assert_eq!(caps.sasl, vec!["PLAIN", "LOGIN"]);
        assert!(caps.sieve_capabilities.contains(&"fileinto".to_string()));
        assert!(caps.starttls);
        let put = managesieve_putscript_command("main", "keep;\n").unwrap();
        assert_eq!(put, "PUTSCRIPT \"main\" {6+}\r\nkeep;\n");
        // Byte count, not char count.
        let put = managesieve_putscript_command("s", "# café\n").unwrap();
        assert!(put.contains("{8+}"), "{put:?}");
        assert!(managesieve_putscript_command("bad/name", "keep;").is_err());
        assert!(managesieve_putscript_command("bad\"name", "keep;").is_err());
        assert_eq!(
            managesieve_setactive_command("").unwrap(),
            "SETACTIVE \"\"\r\n"
        );
        let auth = managesieve_authenticate_plain_command("user", "pass");
        assert!(auth.starts_with("AUTHENTICATE \"PLAIN\" \""));
        assert!(!auth.contains("pass"), "password only base64-framed");
    }

    #[test]
    fn managesieve_responses_and_listscripts() {
        let ok = parse_managesieve_response("OK \"Done\"").unwrap();
        assert_eq!(ok.status, ManageSieveStatus::Ok);
        assert_eq!(ok.message, "Done");
        let no = parse_managesieve_response("NO (QUOTA/MAXSIZE) \"Script too large\"").unwrap();
        assert_eq!(no.code.as_deref(), Some("QUOTA/MAXSIZE"));
        let bye = parse_managesieve_response("BYE (TRYLATER) closing").unwrap();
        assert_eq!(bye.status, ManageSieveStatus::Bye);
        assert!(parse_managesieve_response("\"main\" ACTIVE").is_none());
        assert!(parse_managesieve_response("OKAY").is_none());
        let list = parse_managesieve_listscripts(
            "\"main\" ACTIVE\r\n\"old rules\"\r\nOK\r\n\"ignored\"\r\n",
        );
        assert_eq!(list.len(), 2);
        assert!(list[0].active && !list[1].active);
        assert_eq!(list[1].name, "old rules");
    }
}
