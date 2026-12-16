//! Crabby's own JavaScript subset interpreter (pure Rust, no
//! external crate, no C engine, no webview).
//!
//! What is real: a lexer, recursive-descent/Pratt parser and
//! tree-walking evaluator for a practical ES5/ES6 subset --
//! `var`/`let`/`const`, functions and closures, arrow functions,
//! objects, arrays, template literals, `if`/`for`/`for-of`/
//! `while`/`do`/`switch`, `try`/`catch`/`throw`, ternary and the
//! usual operators with JS coercion rules, `console`, `Math`,
//! `JSON`, string/array/object methods, a synchronous `fetch`
//! returning a minimal `Promise`, timers drained after load, and
//! DOM hooks (`getElementById`, `querySelector(All)`,
//! `textContent`/`innerHTML`, attributes, `classList`, `style`,
//! `createElement`/`appendChild`, `document.title`/`write`,
//! `addEventListener` with `DOMContentLoaded`/`load` fired).
//! Scripts (inline and external `src=`) run in document order
//! against the parsed DOM; one script failing does not stop the
//! next, matching browser behavior.
//!
//! Honest limits, labeled in the page banner via
//! [`ScriptReport`]: this is not a spec-complete engine. No
//! classes, modules (`type=module` is skipped), regex literals,
//! generators, `async`/`await`, proxies, symbols, BigInt, or JIT.
//! `let`/`const` are function-scoped like `var` (no TDZ/block
//! scope). Scripts run after the full document is parsed, not
//! incrementally during parsing, so a head script can see body
//! elements. Element handles are child-index paths into the DOM
//! tree; heavy tree surgery can make a stale handle point at a
//! different node. Event listeners other than
//! `DOMContentLoaded`/`load` are stored but the shell does not
//! dispatch clicks/keys into the page yet. Execution is bounded
//! by a step budget and call-depth cap so a hostile or broken
//! page cannot hang the browser.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::engine::{
    collapse_ws, document_cookie, escape_html, fetch_subresource_from, parse_html, resolve_url,
    set_document_cookie, Document, Element, Node, Selector,
};

/// Hard execution bounds (labeled limit, see module docs).
pub const MAX_STEPS: u64 = 5_000_000;
pub const MAX_CALL_DEPTH: usize = 256;
pub const MAX_SCRIPTS: usize = 64;
pub const MAX_SCRIPT_BYTES: usize = 512 * 1024;
const MAX_STRING: usize = 1024 * 1024;
const MAX_ARRAY: usize = 1_000_000;

// ------------------------------------------------------------------ values

#[derive(Clone)]
pub enum Value {
    Undefined,
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Array(Rc<RefCell<Vec<Value>>>),
    Object(Rc<RefCell<Vec<(String, Value)>>>),
    Func(Rc<Func>),
    Native(Rc<NativeFn>),
    /// Element in the document tree, addressed by child-index path.
    Element(Vec<usize>),
    /// Detached element from `createElement` (index into the
    /// interpreter's detached store) until appended.
    Detached(usize),
    /// `element.style` proxy (writes merge into the style attr).
    Style(Vec<usize>),
    /// `element.classList` proxy.
    ClassList(Vec<usize>),
    Document,
    Window,
    Location,
    Promise(Rc<RefCell<PromiseState>>),
}

pub struct NativeFn {
    pub name: String,
    pub call: Rc<dyn Fn(&mut Interp, Value, &[Value]) -> Result<Value, Flow>>,
}

pub struct Func {
    pub name: String,
    pub params: Vec<String>,
    pub body: Rc<Vec<Stmt>>,
    pub expr_body: Option<Rc<Expr>>,
    pub env: EnvRef,
    pub this_capture: Option<Value>,
}

pub struct PromiseState {
    pub settled: Option<Result<Value, Value>>,
    pub waiters: Vec<(Option<Value>, Option<Value>, Rc<RefCell<PromiseState>>)>,
}

impl Value {
    pub fn obj(pairs: Vec<(String, Value)>) -> Value {
        Value::Object(Rc::new(RefCell::new(pairs)))
    }
    pub fn arr(items: Vec<Value>) -> Value {
        Value::Array(Rc::new(RefCell::new(items)))
    }
    pub fn native<F>(name: &str, f: F) -> Value
    where
        F: Fn(&mut Interp, Value, &[Value]) -> Result<Value, Flow> + 'static,
    {
        Value::Native(Rc::new(NativeFn {
            name: name.to_string(),
            call: Rc::new(f),
        }))
    }
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Undefined => "undefined",
            Value::Null
            | Value::Array(_)
            | Value::Object(_)
            | Value::Element(_)
            | Value::Detached(_)
            | Value::Style(_)
            | Value::ClassList(_)
            | Value::Document
            | Value::Window
            | Value::Location
            | Value::Promise(_) => "object",
            Value::Bool(_) => "boolean",
            Value::Num(_) => "number",
            Value::Str(_) => "string",
            Value::Func(_) | Value::Native(_) => "function",
        }
    }
    pub fn truthy(&self) -> bool {
        match self {
            Value::Undefined | Value::Null => false,
            Value::Bool(b) => *b,
            Value::Num(n) => *n != 0.0 && !n.is_nan(),
            Value::Str(s) => !s.is_empty(),
            _ => true,
        }
    }
    pub fn to_number(&self) -> f64 {
        match self {
            Value::Undefined => f64::NAN,
            Value::Null => 0.0,
            Value::Bool(b) => {
                if *b {
                    1.0
                } else {
                    0.0
                }
            }
            Value::Num(n) => *n,
            Value::Str(s) => parse_js_number(s),
            Value::Array(_) => parse_js_number(&self.to_js_string()),
            _ => f64::NAN,
        }
    }
    pub fn to_js_string(&self) -> String {
        match self {
            Value::Undefined => "undefined".into(),
            Value::Null => "null".into(),
            Value::Bool(b) => b.to_string(),
            Value::Num(n) => format_js_number(*n),
            Value::Str(s) => s.clone(),
            Value::Array(items) => items
                .borrow()
                .iter()
                .map(|v| match v {
                    Value::Undefined | Value::Null => String::new(),
                    other => other.to_js_string(),
                })
                .collect::<Vec<_>>()
                .join(","),
            Value::Object(_) | Value::Promise(_) => "[object Object]".into(),
            Value::Element(_) | Value::Detached(_) | Value::Style(_) | Value::ClassList(_) => {
                "[object HTMLElement]".into()
            }
            Value::Document => "[object HTMLDocument]".into(),
            Value::Window => "[object Window]".into(),
            Value::Location => "[object Location]".into(),
            Value::Func(f) => format!("function {}() {{ [crabby code] }}", f.name),
            Value::Native(f) => format!("function {}() {{ [native code] }}", f.name),
        }
    }
    fn strict_eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Undefined, Value::Undefined) | (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Num(a), Value::Num(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Array(a), Value::Array(b)) => Rc::ptr_eq(a, b),
            (Value::Object(a), Value::Object(b)) => Rc::ptr_eq(a, b),
            (Value::Func(a), Value::Func(b)) => Rc::ptr_eq(a, b),
            (Value::Native(a), Value::Native(b)) => Rc::ptr_eq(a, b),
            (Value::Element(a), Value::Element(b)) => a == b,
            (Value::Detached(a), Value::Detached(b)) => a == b,
            (Value::Document, Value::Document) | (Value::Window, Value::Window) => true,
            _ => false,
        }
    }
    fn loose_eq(&self, other: &Value) -> bool {
        if self.strict_eq(other) {
            return true;
        }
        match (self, other) {
            (Value::Null, Value::Undefined) | (Value::Undefined, Value::Null) => true,
            (Value::Bool(_), _) => Value::Num(self.to_number()).loose_eq(other),
            (_, Value::Bool(_)) => self.loose_eq(&Value::Num(other.to_number())),
            (Value::Num(_), Value::Str(_)) | (Value::Str(_), Value::Num(_)) => {
                self.to_number() == other.to_number()
            }
            (Value::Array(_), Value::Str(_))
            | (Value::Object(_), Value::Str(_))
            | (Value::Array(_), Value::Num(_))
            | (Value::Object(_), Value::Num(_)) => Value::Str(self.to_js_string()).loose_eq(other),
            (Value::Str(_), Value::Array(_))
            | (Value::Str(_), Value::Object(_))
            | (Value::Num(_), Value::Array(_))
            | (Value::Num(_), Value::Object(_)) => self.loose_eq(&Value::Str(other.to_js_string())),
            _ => false,
        }
    }
}

pub fn format_js_number(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if n == 0.0 {
        return "0".into();
    }
    if n.fract() == 0.0 && n.abs() < 1e21 {
        return format!("{}", n as i64);
    }
    let s = format!("{n}");
    s
}

fn parse_js_number(s: &str) -> f64 {
    let t = s.trim();
    if t.is_empty() {
        return 0.0;
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return i64::from_str_radix(hex, 16)
            .map(|v| v as f64)
            .unwrap_or(f64::NAN);
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

// ------------------------------------------------------------------ env

pub type EnvRef = Rc<Env>;

pub struct Env {
    vars: RefCell<Vec<(String, Value)>>,
    parent: Option<EnvRef>,
}

impl Env {
    fn root() -> EnvRef {
        Rc::new(Env {
            vars: RefCell::new(Vec::new()),
            parent: None,
        })
    }
    fn child(parent: &EnvRef) -> EnvRef {
        Rc::new(Env {
            vars: RefCell::new(Vec::new()),
            parent: Some(parent.clone()),
        })
    }
    fn lookup(&self, name: &str) -> Option<Value> {
        if let Some((_, v)) = self.vars.borrow().iter().find(|(k, _)| k == name) {
            return Some(v.clone());
        }
        self.parent.as_ref().and_then(|p| p.lookup(name))
    }
    fn declare(&self, name: &str, value: Value) {
        let mut vars = self.vars.borrow_mut();
        if let Some(slot) = vars.iter_mut().find(|(k, _)| k == name) {
            slot.1 = value;
        } else {
            vars.push((name.to_string(), value));
        }
    }
    /// Assign to the nearest scope that has the name, else create
    /// a global (sloppy-mode semantics, labeled subset choice).
    fn assign(&self, name: &str, value: Value) {
        {
            let mut vars = self.vars.borrow_mut();
            if let Some(slot) = vars.iter_mut().find(|(k, _)| k == name) {
                slot.1 = value;
                return;
            }
        }
        match &self.parent {
            Some(parent) => parent.assign(name, value),
            None => self.declare(name, value),
        }
    }
}

// ------------------------------------------------------------------ flow

pub enum Flow {
    Break,
    Continue,
    Return(Value),
    Throw(Value),
}

type JsResult<T> = Result<T, Flow>;

fn throw_error(name: &str, message: String) -> Flow {
    Flow::Throw(Value::obj(vec![
        ("name".into(), Value::Str(name.into())),
        ("message".into(), Value::Str(message)),
    ]))
}

fn type_error(message: String) -> Flow {
    throw_error("TypeError", message)
}

pub fn describe_thrown(value: &Value) -> String {
    if let Value::Object(pairs) = value {
        let pairs = pairs.borrow();
        let get = |k: &str| {
            pairs
                .iter()
                .find(|(name, _)| name == k)
                .map(|(_, v)| v.to_js_string())
        };
        if let (Some(name), Some(message)) = (get("name"), get("message")) {
            return format!("{name}: {message}");
        }
    }
    value.to_js_string()
}

// ------------------------------------------------------------------ lexer

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Punct(String),
    Eof,
}

fn lex(source: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = source.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit()))
        {
            let start = i;
            if c == '0' && matches!(chars.get(i + 1), Some('x' | 'X')) {
                i += 2;
                while i < chars.len() && chars[i].is_ascii_hexdigit() {
                    i += 1;
                }
                let text: String = chars[start..i].iter().collect();
                toks.push(Tok::Num(parse_js_number(&text)));
                continue;
            }
            while i < chars.len()
                && (chars[i].is_ascii_digit()
                    || chars[i] == '.'
                    || chars[i] == 'e'
                    || chars[i] == 'E'
                    || ((chars[i] == '+' || chars[i] == '-') && matches!(chars[i - 1], 'e' | 'E')))
            {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            toks.push(Tok::Num(
                text.parse::<f64>()
                    .map_err(|_| format!("bad number literal {text}"))?,
            ));
            continue;
        }
        if c == '"' || c == '\'' {
            let quote = c;
            i += 1;
            let mut out = String::new();
            loop {
                let Some(&ch) = chars.get(i) else {
                    return Err("unterminated string literal".into());
                };
                i += 1;
                if ch == quote {
                    break;
                }
                if ch == '\\' {
                    out.push(read_escape(&chars, &mut i)?);
                } else {
                    out.push(ch);
                }
            }
            toks.push(Tok::Str(out));
            continue;
        }
        if c == '`' {
            // Template literal, desugared at lex time into
            // ("lit" + (expr) + "lit") token splices.
            i += 1;
            toks.push(Tok::Punct("(".into()));
            let mut first = true;
            loop {
                let mut lit = String::new();
                loop {
                    let Some(&ch) = chars.get(i) else {
                        return Err("unterminated template literal".into());
                    };
                    if ch == '`' || (ch == '$' && chars.get(i + 1) == Some(&'{')) {
                        break;
                    }
                    i += 1;
                    if ch == '\\' {
                        lit.push(read_escape(&chars, &mut i)?);
                    } else {
                        lit.push(ch);
                    }
                }
                if !first {
                    toks.push(Tok::Punct("+".into()));
                }
                first = false;
                toks.push(Tok::Str(lit));
                if chars.get(i) == Some(&'`') {
                    i += 1;
                    break;
                }
                // ${ expr }
                i += 2;
                let expr_start = i;
                let mut depth = 1i32;
                while i < chars.len() && depth > 0 {
                    match chars[i] {
                        '{' => depth += 1,
                        '}' => depth -= 1,
                        '"' | '\'' | '`' => {
                            let q = chars[i];
                            i += 1;
                            while i < chars.len() && chars[i] != q {
                                if chars[i] == '\\' {
                                    i += 1;
                                }
                                i += 1;
                            }
                        }
                        _ => {}
                    }
                    if depth > 0 {
                        i += 1;
                    }
                }
                if depth != 0 {
                    return Err("unterminated template substitution".into());
                }
                let inner: String = chars[expr_start..i].iter().collect();
                i += 1; // closing }
                toks.push(Tok::Punct("+".into()));
                toks.push(Tok::Punct("(".into()));
                let inner_toks = lex(&inner)?;
                toks.extend(inner_toks.into_iter().filter(|t| *t != Tok::Eof));
                toks.push(Tok::Punct(")".into()));
                // Loop continues; the next literal (possibly
                // empty) is appended with a +.
                if chars.get(i) == Some(&'`') {
                    i += 1;
                    break;
                }
            }
            toks.push(Tok::Punct(")".into()));
            continue;
        }
        if c.is_alphabetic() || c == '_' || c == '$' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '$')
            {
                i += 1;
            }
            toks.push(Tok::Ident(chars[start..i].iter().collect()));
            continue;
        }
        let three: String = chars[i..(i + 3).min(chars.len())].iter().collect();
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        if ["===", "!==", "...", "**="].contains(&three.as_str()) {
            toks.push(Tok::Punct(three));
            i += 3;
            continue;
        }
        if [
            "==", "!=", "<=", ">=", "&&", "||", "++", "--", "+=", "-=", "*=", "/=", "%=", "=>",
            "**", "??", "?.", "<<", ">>",
        ]
        .contains(&two.as_str())
        {
            toks.push(Tok::Punct(two));
            i += 2;
            continue;
        }
        if "(){}[];,.:?+-*/%<>=!&|^~".contains(c) {
            toks.push(Tok::Punct(c.to_string()));
            i += 1;
            continue;
        }
        return Err(format!("unexpected character {c:?} in script"));
    }
    toks.push(Tok::Eof);
    Ok(toks)
}

fn read_escape(chars: &[char], i: &mut usize) -> Result<char, String> {
    let Some(&ch) = chars.get(*i) else {
        return Err("unterminated escape".into());
    };
    *i += 1;
    Ok(match ch {
        'n' => '\n',
        't' => '\t',
        'r' => '\r',
        'b' => '\u{0008}',
        'f' => '\u{000c}',
        'v' => '\u{000b}',
        '0' => '\0',
        'x' => {
            let hex: String = chars[*i..(*i + 2).min(chars.len())].iter().collect();
            *i += hex.len();
            u32::from_str_radix(&hex, 16)
                .ok()
                .and_then(char::from_u32)
                .unwrap_or('\u{fffd}')
        }
        'u' => {
            if chars.get(*i) == Some(&'{') {
                let start = *i + 1;
                let mut end = start;
                while end < chars.len() && chars[end] != '}' {
                    end += 1;
                }
                let hex: String = chars[start..end].iter().collect();
                *i = (end + 1).min(chars.len());
                u32::from_str_radix(&hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .unwrap_or('\u{fffd}')
            } else {
                let hex: String = chars[*i..(*i + 4).min(chars.len())].iter().collect();
                *i += hex.len();
                u32::from_str_radix(&hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .unwrap_or('\u{fffd}')
            }
        }
        '\n' => return read_escape(chars, i).or(Ok('\0')),
        other => other,
    })
}

// ------------------------------------------------------------------ AST

#[derive(Clone, Debug)]
pub enum Expr {
    Num(f64),
    Str(String),
    Bool(bool),
    Null,
    Undefined,
    This,
    Ident(String),
    Array(Vec<Option<Expr>>),
    Object(Vec<(String, Expr)>),
    Func {
        name: String,
        params: Vec<String>,
        body: Rc<Vec<Stmt>>,
        expr_body: Option<Rc<Expr>>,
        arrow: bool,
    },
    Unary(String, Box<Expr>),
    Update {
        op: String,
        prefix: bool,
        target: Box<Expr>,
    },
    Binary(String, Box<Expr>, Box<Expr>),
    Logical(String, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Assign {
        op: String,
        target: Box<Expr>,
        value: Box<Expr>,
    },
    Member(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    New(Box<Expr>, Vec<Expr>),
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Empty,
    Expr(Expr),
    Decl(Vec<(String, Option<Expr>)>),
    FuncDecl {
        name: String,
        params: Vec<String>,
        body: Rc<Vec<Stmt>>,
    },
    Block(Vec<Stmt>),
    If {
        cond: Expr,
        then: Box<Stmt>,
        otherwise: Option<Box<Stmt>>,
    },
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        update: Option<Expr>,
        body: Box<Stmt>,
    },
    ForOf {
        name: String,
        declare: bool,
        iter: Expr,
        body: Box<Stmt>,
        keys: bool, // for-in
    },
    While {
        cond: Expr,
        body: Box<Stmt>,
        do_first: bool,
    },
    Switch {
        value: Expr,
        cases: Vec<(Option<Expr>, Vec<Stmt>)>,
    },
    Try {
        body: Vec<Stmt>,
        catch_name: Option<String>,
        catch_body: Vec<Stmt>,
        finally_body: Vec<Stmt>,
    },
    Return(Option<Expr>),
    Throw(Expr),
    Break,
    Continue,
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

const KEYWORDS: &[&str] = &[
    "var",
    "let",
    "const",
    "function",
    "return",
    "if",
    "else",
    "for",
    "while",
    "do",
    "break",
    "continue",
    "switch",
    "case",
    "default",
    "try",
    "catch",
    "finally",
    "throw",
    "new",
    "typeof",
    "void",
    "delete",
    "in",
    "of",
    "instanceof",
    "true",
    "false",
    "null",
    "undefined",
    "this",
    "class",
    "extends",
    "async",
    "await",
    "yield",
    "static",
    "import",
    "export",
];

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos.min(self.toks.len() - 1)]
    }
    fn next(&mut self) -> Tok {
        let tok = self.peek().clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        tok
    }
    fn at_punct(&self, p: &str) -> bool {
        matches!(self.peek(), Tok::Punct(s) if s == p)
    }
    fn eat_punct(&mut self, p: &str) -> bool {
        if self.at_punct(p) {
            self.next();
            true
        } else {
            false
        }
    }
    fn expect_punct(&mut self, p: &str) -> Result<(), String> {
        if self.eat_punct(p) {
            Ok(())
        } else {
            Err(format!("expected '{p}', found {:?}", self.peek()))
        }
    }
    fn at_ident(&self, name: &str) -> bool {
        matches!(self.peek(), Tok::Ident(s) if s == name)
    }
    fn eat_ident(&mut self, name: &str) -> bool {
        if self.at_ident(name) {
            self.next();
            true
        } else {
            false
        }
    }
    fn expect_ident(&mut self) -> Result<String, String> {
        match self.next() {
            Tok::Ident(name) => Ok(name),
            other => Err(format!("expected identifier, found {other:?}")),
        }
    }
    fn semi(&mut self) {
        self.eat_punct(";");
    }

    fn parse_program(&mut self) -> Result<Vec<Stmt>, String> {
        let mut stmts = Vec::new();
        while *self.peek() != Tok::Eof {
            stmts.push(self.parse_stmt()?);
        }
        Ok(stmts)
    }

    fn parse_block_stmts(&mut self) -> Result<Vec<Stmt>, String> {
        self.expect_punct("{")?;
        let mut stmts = Vec::new();
        while !self.at_punct("}") {
            if *self.peek() == Tok::Eof {
                return Err("unterminated block".into());
            }
            stmts.push(self.parse_stmt()?);
        }
        self.expect_punct("}")?;
        Ok(stmts)
    }

    fn parse_params(&mut self) -> Result<Vec<String>, String> {
        self.expect_punct("(")?;
        let mut params = Vec::new();
        if !self.at_punct(")") {
            loop {
                self.eat_punct("...");
                params.push(self.expect_ident()?);
                if self.eat_punct("=") {
                    // Default values: parsed, not applied (subset).
                    let _ = self.parse_assign()?;
                }
                if !self.eat_punct(",") {
                    break;
                }
            }
        }
        self.expect_punct(")")?;
        Ok(params)
    }

    fn parse_decl_list(&mut self) -> Result<Vec<(String, Option<Expr>)>, String> {
        let mut decls = Vec::new();
        loop {
            // Destructuring is outside the subset: honest error.
            if self.at_punct("{") || self.at_punct("[") {
                return Err("destructuring declarations are not in the Crabby JS subset".into());
            }
            let name = self.expect_ident()?;
            let init = if self.eat_punct("=") {
                Some(self.parse_assign()?)
            } else {
                None
            };
            decls.push((name, init));
            if !self.eat_punct(",") {
                break;
            }
        }
        Ok(decls)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        if self.eat_punct(";") {
            return Ok(Stmt::Empty);
        }
        if self.at_punct("{") {
            return Ok(Stmt::Block(self.parse_block_stmts()?));
        }
        if self.at_ident("var") || self.at_ident("let") || self.at_ident("const") {
            self.next();
            let decls = self.parse_decl_list()?;
            self.semi();
            return Ok(Stmt::Decl(decls));
        }
        if self.eat_ident("function") {
            let name = self.expect_ident()?;
            let params = self.parse_params()?;
            let body = Rc::new(self.parse_block_stmts()?);
            return Ok(Stmt::FuncDecl { name, params, body });
        }
        if self.eat_ident("if") {
            self.expect_punct("(")?;
            let cond = self.parse_expr()?;
            self.expect_punct(")")?;
            let then = Box::new(self.parse_stmt()?);
            let otherwise = if self.eat_ident("else") {
                Some(Box::new(self.parse_stmt()?))
            } else {
                None
            };
            return Ok(Stmt::If {
                cond,
                then,
                otherwise,
            });
        }
        if self.eat_ident("for") {
            self.expect_punct("(")?;
            // for (decl x of/in iter) and for (x of/in iter)
            let save = self.pos;
            let declare = self.at_ident("var") || self.at_ident("let") || self.at_ident("const");
            if declare {
                self.next();
            }
            if let Tok::Ident(name) = self.peek().clone() {
                if !KEYWORDS.contains(&name.as_str()) {
                    let after = self.toks.get(self.pos + 1).cloned();
                    if matches!(&after, Some(Tok::Ident(k)) if k == "of" || k == "in") {
                        let keys = matches!(&after, Some(Tok::Ident(k)) if k == "in");
                        self.next();
                        self.next();
                        let iter = self.parse_expr()?;
                        self.expect_punct(")")?;
                        let body = Box::new(self.parse_stmt()?);
                        return Ok(Stmt::ForOf {
                            name,
                            declare,
                            iter,
                            body,
                            keys,
                        });
                    }
                }
            }
            self.pos = save;
            let init = if self.at_punct(";") {
                None
            } else if self.at_ident("var") || self.at_ident("let") || self.at_ident("const") {
                self.next();
                Some(Box::new(Stmt::Decl(self.parse_decl_list()?)))
            } else {
                Some(Box::new(Stmt::Expr(self.parse_expr()?)))
            };
            self.expect_punct(";")?;
            let cond = if self.at_punct(";") {
                None
            } else {
                Some(self.parse_expr()?)
            };
            self.expect_punct(";")?;
            let update = if self.at_punct(")") {
                None
            } else {
                Some(self.parse_expr()?)
            };
            self.expect_punct(")")?;
            let body = Box::new(self.parse_stmt()?);
            return Ok(Stmt::For {
                init,
                cond,
                update,
                body,
            });
        }
        if self.eat_ident("while") {
            self.expect_punct("(")?;
            let cond = self.parse_expr()?;
            self.expect_punct(")")?;
            let body = Box::new(self.parse_stmt()?);
            return Ok(Stmt::While {
                cond,
                body,
                do_first: false,
            });
        }
        if self.eat_ident("do") {
            let body = Box::new(self.parse_stmt()?);
            if !self.eat_ident("while") {
                return Err("expected 'while' after do block".into());
            }
            self.expect_punct("(")?;
            let cond = self.parse_expr()?;
            self.expect_punct(")")?;
            self.semi();
            return Ok(Stmt::While {
                cond,
                body,
                do_first: true,
            });
        }
        if self.eat_ident("switch") {
            self.expect_punct("(")?;
            let value = self.parse_expr()?;
            self.expect_punct(")")?;
            self.expect_punct("{")?;
            let mut cases: Vec<(Option<Expr>, Vec<Stmt>)> = Vec::new();
            while !self.at_punct("}") {
                let case = if self.eat_ident("case") {
                    let e = self.parse_expr()?;
                    self.expect_punct(":")?;
                    Some(e)
                } else if self.eat_ident("default") {
                    self.expect_punct(":")?;
                    None
                } else {
                    return Err("expected case/default in switch".into());
                };
                let mut body = Vec::new();
                while !self.at_punct("}") && !self.at_ident("case") && !self.at_ident("default") {
                    body.push(self.parse_stmt()?);
                }
                cases.push((case, body));
            }
            self.expect_punct("}")?;
            return Ok(Stmt::Switch { value, cases });
        }
        if self.eat_ident("try") {
            let body = self.parse_block_stmts()?;
            let mut catch_name = None;
            let mut catch_body = Vec::new();
            let mut finally_body = Vec::new();
            if self.eat_ident("catch") {
                if self.eat_punct("(") {
                    catch_name = Some(self.expect_ident()?);
                    self.expect_punct(")")?;
                }
                catch_body = self.parse_block_stmts()?;
            }
            if self.eat_ident("finally") {
                finally_body = self.parse_block_stmts()?;
            }
            return Ok(Stmt::Try {
                body,
                catch_name,
                catch_body,
                finally_body,
            });
        }
        if self.eat_ident("return") {
            if self.at_punct(";") || self.at_punct("}") || *self.peek() == Tok::Eof {
                self.semi();
                return Ok(Stmt::Return(None));
            }
            let value = self.parse_expr()?;
            self.semi();
            return Ok(Stmt::Return(Some(value)));
        }
        if self.eat_ident("throw") {
            let value = self.parse_expr()?;
            self.semi();
            return Ok(Stmt::Throw(value));
        }
        if self.eat_ident("break") {
            self.semi();
            return Ok(Stmt::Break);
        }
        if self.eat_ident("continue") {
            self.semi();
            return Ok(Stmt::Continue);
        }
        if self.at_ident("class") || self.at_ident("import") || self.at_ident("export") {
            return Err("classes/modules are not in the Crabby JS subset".into());
        }
        let expr = self.parse_expr()?;
        self.semi();
        Ok(Stmt::Expr(expr))
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        // Comma operator: keep the last value.
        let mut expr = self.parse_assign()?;
        while self.eat_punct(",") {
            let next = self.parse_assign()?;
            expr = Expr::Binary(",".into(), Box::new(expr), Box::new(next));
        }
        Ok(expr)
    }

    fn parse_assign(&mut self) -> Result<Expr, String> {
        // Arrow functions: ident => ... or (params) => ...
        if let Tok::Ident(name) = self.peek().clone() {
            if !KEYWORDS.contains(&name.as_str())
                && matches!(self.toks.get(self.pos + 1), Some(Tok::Punct(p)) if p == "=>")
            {
                self.next();
                self.next();
                return self.parse_arrow_body(vec![name]);
            }
        }
        if self.at_punct("(") {
            let save = self.pos;
            if let Ok(params) = self.parse_params() {
                if self.eat_punct("=>") {
                    return self.parse_arrow_body(params);
                }
            }
            self.pos = save;
        }
        let lhs = self.parse_ternary()?;
        for op in ["=", "+=", "-=", "*=", "/=", "%=", "**="] {
            if self.at_punct(op) {
                self.next();
                let value = self.parse_assign()?;
                return Ok(Expr::Assign {
                    op: op.to_string(),
                    target: Box::new(lhs),
                    value: Box::new(value),
                });
            }
        }
        Ok(lhs)
    }

    fn parse_arrow_body(&mut self, params: Vec<String>) -> Result<Expr, String> {
        if self.at_punct("{") {
            let body = Rc::new(self.parse_block_stmts()?);
            Ok(Expr::Func {
                name: String::new(),
                params,
                body,
                expr_body: None,
                arrow: true,
            })
        } else {
            let expr = self.parse_assign()?;
            Ok(Expr::Func {
                name: String::new(),
                params,
                body: Rc::new(Vec::new()),
                expr_body: Some(Rc::new(expr)),
                arrow: true,
            })
        }
    }

    fn parse_ternary(&mut self) -> Result<Expr, String> {
        let cond = self.parse_binary(0)?;
        if self.eat_punct("?") {
            let then = self.parse_assign()?;
            self.expect_punct(":")?;
            let otherwise = self.parse_assign()?;
            return Ok(Expr::Ternary(
                Box::new(cond),
                Box::new(then),
                Box::new(otherwise),
            ));
        }
        Ok(cond)
    }

    fn binary_op(&self) -> Option<(&'static str, u8)> {
        // (operator, precedence); higher binds tighter.
        match self.peek() {
            Tok::Punct(p) => Some(match p.as_str() {
                "??" => ("??", 1),
                "||" => ("||", 2),
                "&&" => ("&&", 3),
                "|" => ("|", 4),
                "^" => ("^", 5),
                "&" => ("&", 6),
                "==" => ("==", 7),
                "!=" => ("!=", 7),
                "===" => ("===", 7),
                "!==" => ("!==", 7),
                "<" => ("<", 8),
                "<=" => ("<=", 8),
                ">" => (">", 8),
                ">=" => (">=", 8),
                "<<" => ("<<", 9),
                ">>" => (">>", 9),
                "+" => ("+", 10),
                "-" => ("-", 10),
                "*" => ("*", 11),
                "/" => ("/", 11),
                "%" => ("%", 11),
                "**" => ("**", 12),
                _ => return None,
            }),
            Tok::Ident(name) => match name.as_str() {
                "in" => Some(("in", 8)),
                "instanceof" => Some(("instanceof", 8)),
                _ => None,
            },
            _ => None,
        }
    }

    fn parse_binary(&mut self, min_prec: u8) -> Result<Expr, String> {
        let mut lhs = self.parse_unary()?;
        loop {
            let Some((op, prec)) = self.binary_op() else {
                break;
            };
            if prec < min_prec {
                break;
            }
            self.next();
            let rhs = self.parse_binary(if op == "**" { prec } else { prec + 1 })?;
            lhs = if matches!(op, "&&" | "||" | "??") {
                Expr::Logical(op.into(), Box::new(lhs), Box::new(rhs))
            } else {
                Expr::Binary(op.into(), Box::new(lhs), Box::new(rhs))
            };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        for op in ["!", "-", "+", "~"] {
            if self.at_punct(op) {
                self.next();
                let inner = self.parse_unary()?;
                return Ok(Expr::Unary(op.into(), Box::new(inner)));
            }
        }
        for op in ["++", "--"] {
            if self.at_punct(op) {
                self.next();
                let target = self.parse_unary()?;
                return Ok(Expr::Update {
                    op: op.into(),
                    prefix: true,
                    target: Box::new(target),
                });
            }
        }
        for kw in ["typeof", "void", "delete"] {
            if self.at_ident(kw) {
                self.next();
                let inner = self.parse_unary()?;
                return Ok(Expr::Unary(kw.into(), Box::new(inner)));
            }
        }
        if self.eat_ident("new") {
            // Member-only callee: `new Error("x")` must not parse
            // as `new (Error("x"))`.
            let mut callee = self.parse_primary()?;
            loop {
                if self.eat_punct(".") {
                    let name = self.expect_ident()?;
                    callee = Expr::Member(Box::new(callee), name);
                } else if self.eat_punct("[") {
                    let index = self.parse_expr()?;
                    self.expect_punct("]")?;
                    callee = Expr::Index(Box::new(callee), Box::new(index));
                } else {
                    break;
                }
            }
            let args = if self.at_punct("(") {
                self.parse_args()?
            } else {
                Vec::new()
            };
            return Ok(Expr::New(Box::new(callee), args));
        }
        self.parse_postfix()
    }

    fn parse_args(&mut self) -> Result<Vec<Expr>, String> {
        self.expect_punct("(")?;
        let mut args = Vec::new();
        if !self.at_punct(")") {
            loop {
                self.eat_punct("..."); // spread: passed through
                args.push(self.parse_assign()?);
                if !self.eat_punct(",") {
                    break;
                }
                if self.at_punct(")") {
                    break;
                }
            }
        }
        self.expect_punct(")")?;
        Ok(args)
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.eat_punct(".") || self.eat_punct("?.") {
                let name = self.expect_ident()?;
                expr = Expr::Member(Box::new(expr), name);
            } else if self.eat_punct("[") {
                let index = self.parse_expr()?;
                self.expect_punct("]")?;
                expr = Expr::Index(Box::new(expr), Box::new(index));
            } else if self.at_punct("(") {
                let args = self.parse_args()?;
                expr = Expr::Call(Box::new(expr), args);
            } else if self.at_punct("++") || self.at_punct("--") {
                let op = match self.next() {
                    Tok::Punct(p) => p,
                    _ => unreachable!(),
                };
                expr = Expr::Update {
                    op,
                    prefix: false,
                    target: Box::new(expr),
                };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.next() {
            Tok::Num(n) => Ok(Expr::Num(n)),
            Tok::Str(s) => Ok(Expr::Str(s)),
            Tok::Ident(name) => match name.as_str() {
                "true" => Ok(Expr::Bool(true)),
                "false" => Ok(Expr::Bool(false)),
                "null" => Ok(Expr::Null),
                "undefined" => Ok(Expr::Undefined),
                "this" => Ok(Expr::This),
                "function" => {
                    let fname = if matches!(self.peek(), Tok::Ident(_)) {
                        self.expect_ident()?
                    } else {
                        String::new()
                    };
                    let params = self.parse_params()?;
                    let body = Rc::new(self.parse_block_stmts()?);
                    Ok(Expr::Func {
                        name: fname,
                        params,
                        body,
                        expr_body: None,
                        arrow: false,
                    })
                }
                "class" | "async" => Err("classes/async are not in the Crabby JS subset".into()),
                _ => Ok(Expr::Ident(name)),
            },
            Tok::Punct(p) if p == "(" => {
                let expr = self.parse_expr()?;
                self.expect_punct(")")?;
                Ok(expr)
            }
            Tok::Punct(p) if p == "[" => {
                let mut items = Vec::new();
                while !self.at_punct("]") {
                    if self.eat_punct(",") {
                        items.push(None);
                        continue;
                    }
                    self.eat_punct("...");
                    items.push(Some(self.parse_assign()?));
                    if !self.eat_punct(",") {
                        break;
                    }
                }
                self.expect_punct("]")?;
                Ok(Expr::Array(items))
            }
            Tok::Punct(p) if p == "{" => {
                let mut pairs = Vec::new();
                while !self.at_punct("}") {
                    self.eat_punct("...");
                    let key = match self.next() {
                        Tok::Ident(name) => name,
                        Tok::Str(s) => s,
                        Tok::Num(n) => format_js_number(n),
                        other => return Err(format!("bad object key {other:?}")),
                    };
                    if self.at_punct("(") {
                        // Method shorthand { name(args) { ... } }
                        let params = self.parse_params()?;
                        let body = Rc::new(self.parse_block_stmts()?);
                        pairs.push((
                            key.clone(),
                            Expr::Func {
                                name: key,
                                params,
                                body,
                                expr_body: None,
                                arrow: false,
                            },
                        ));
                    } else if self.eat_punct(":") {
                        let value = self.parse_assign()?;
                        pairs.push((key, value));
                    } else {
                        // Shorthand { name }
                        pairs.push((key.clone(), Expr::Ident(key)));
                    }
                    if !self.eat_punct(",") {
                        break;
                    }
                }
                self.expect_punct("}")?;
                Ok(Expr::Object(pairs))
            }
            other => Err(format!("unexpected token {other:?}")),
        }
    }
}

pub fn parse_script(source: &str) -> Result<Vec<Stmt>, String> {
    let toks = lex(source)?;
    Parser { toks, pos: 0 }.parse_program()
}

// ------------------------------------------------------------------ interp

struct Microtask {
    callback: Option<Value>,
    arg: Result<Value, Value>,
    target: Rc<RefCell<PromiseState>>,
}

pub struct Interp<'d> {
    pub doc: &'d mut Document,
    globals: EnvRef,
    pub console: Vec<String>,
    pub alerts: Vec<String>,
    pub navigation: Option<String>,
    steps: u64,
    depth: usize,
    this_stack: Vec<Value>,
    detached: Vec<Element>,
    /// (element path or None for document/window, event, handler)
    listeners: Vec<(Option<Vec<usize>>, String, Value)>,
    timers: Vec<Value>,
    microtasks: Vec<Microtask>,
    rng_state: u64,
}

impl<'d> Interp<'d> {
    pub fn new(doc: &'d mut Document) -> Interp<'d> {
        let mut interp = Interp {
            doc,
            globals: Env::root(),
            console: Vec::new(),
            alerts: Vec::new(),
            navigation: None,
            steps: 0,
            depth: 0,
            this_stack: vec![Value::Window],
            detached: Vec::new(),
            listeners: Vec::new(),
            timers: Vec::new(),
            microtasks: Vec::new(),
            rng_state: 0x9e37_79b9_7f4a_7c15,
        };
        interp.install_globals();
        interp
    }

    fn tick(&mut self) -> JsResult<()> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err(throw_error(
                "Error",
                "script step budget exceeded (Crabby JS subset limit)".into(),
            ));
        }
        Ok(())
    }

    pub fn listener_count(&self) -> usize {
        self.listeners.len()
    }

    /// Run one script source in the shared global scope.
    pub fn run_source(&mut self, source: &str) -> Result<(), String> {
        let stmts = parse_script(source).map_err(|e| format!("SyntaxError: {e}"))?;
        hoist(&stmts, &self.globals.clone());
        match self.exec_stmts(&stmts, &self.globals.clone()) {
            Ok(()) => Ok(()),
            Err(Flow::Throw(value)) => Err(describe_thrown(&value)),
            Err(Flow::Return(_)) => Ok(()),
            Err(Flow::Break) | Err(Flow::Continue) => {
                Err("SyntaxError: break/continue outside a loop".into())
            }
        }
    }

    /// Fire DOMContentLoaded/load, then drain microtasks and
    /// timers (each timer once, delay ignored -- labeled limit).
    pub fn finish_load(&mut self) -> Vec<String> {
        let mut errors = Vec::new();
        for event in ["DOMContentLoaded", "load"] {
            let handlers: Vec<Value> = self
                .listeners
                .iter()
                .filter(|(target, name, _)| target.is_none() && name == event)
                .map(|(_, _, handler)| handler.clone())
                .collect();
            for handler in handlers {
                if let Err(flow) = self.call_value(&handler, Value::Document, &[]) {
                    if let Flow::Throw(value) = flow {
                        errors.push(format!("{event} handler: {}", describe_thrown(&value)));
                    }
                }
            }
        }
        for _ in 0..100 {
            let mut progressed = false;
            while !self.microtasks.is_empty() {
                progressed = true;
                let task = self.microtasks.remove(0);
                self.run_microtask(task);
            }
            if !self.timers.is_empty() {
                progressed = true;
                let timers = std::mem::take(&mut self.timers);
                for timer in timers {
                    if let Err(Flow::Throw(value)) = self.call_value(&timer, Value::Window, &[]) {
                        errors.push(format!("timer: {}", describe_thrown(&value)));
                    }
                }
            }
            if !progressed {
                break;
            }
        }
        errors
    }

    fn run_microtask(&mut self, task: Microtask) {
        let result = match (&task.callback, &task.arg) {
            (Some(cb), Ok(value)) | (Some(cb), Err(value)) => {
                match self.call_value(cb, Value::Undefined, std::slice::from_ref(value)) {
                    Ok(returned) => Ok(returned),
                    Err(Flow::Throw(thrown)) => Err(thrown),
                    Err(_) => Ok(Value::Undefined),
                }
            }
            (None, arg) => arg.clone(),
        };
        settle_promise(self, &task.target, result);
    }

    // ---------------------------------------------------------- exec

    fn exec_stmts(&mut self, stmts: &[Stmt], env: &EnvRef) -> JsResult<()> {
        for stmt in stmts {
            self.exec_stmt(stmt, env)?;
        }
        Ok(())
    }

    fn exec_stmt(&mut self, stmt: &Stmt, env: &EnvRef) -> JsResult<()> {
        self.tick()?;
        match stmt {
            Stmt::Empty => Ok(()),
            Stmt::Expr(expr) => {
                self.eval(expr, env)?;
                Ok(())
            }
            Stmt::Decl(decls) => {
                for (name, init) in decls {
                    let value = match init {
                        Some(expr) => self.eval(expr, env)?,
                        None => Value::Undefined,
                    };
                    env.declare(name, value);
                }
                Ok(())
            }
            Stmt::FuncDecl { name, params, body } => {
                let func = Value::Func(Rc::new(Func {
                    name: name.clone(),
                    params: params.clone(),
                    body: body.clone(),
                    expr_body: None,
                    env: env.clone(),
                    this_capture: None,
                }));
                env.declare(name, func);
                Ok(())
            }
            Stmt::Block(stmts) => self.exec_stmts(stmts, env),
            Stmt::If {
                cond,
                then,
                otherwise,
            } => {
                if self.eval(cond, env)?.truthy() {
                    self.exec_stmt(then, env)
                } else if let Some(otherwise) = otherwise {
                    self.exec_stmt(otherwise, env)
                } else {
                    Ok(())
                }
            }
            Stmt::For {
                init,
                cond,
                update,
                body,
            } => {
                if let Some(init) = init {
                    self.exec_stmt(init, env)?;
                }
                loop {
                    self.tick()?;
                    if let Some(cond) = cond {
                        if !self.eval(cond, env)?.truthy() {
                            break;
                        }
                    }
                    match self.exec_stmt(body, env) {
                        Ok(()) | Err(Flow::Continue) => {}
                        Err(Flow::Break) => break,
                        Err(flow) => return Err(flow),
                    }
                    if let Some(update) = update {
                        self.eval(update, env)?;
                    }
                }
                Ok(())
            }
            Stmt::ForOf {
                name,
                declare,
                iter,
                body,
                keys,
            } => {
                let iterable = self.eval(iter, env)?;
                let items: Vec<Value> = if *keys {
                    match &iterable {
                        Value::Object(pairs) => pairs
                            .borrow()
                            .iter()
                            .map(|(k, _)| Value::Str(k.clone()))
                            .collect(),
                        Value::Array(items) => (0..items.borrow().len())
                            .map(|i| Value::Str(i.to_string()))
                            .collect(),
                        _ => Vec::new(),
                    }
                } else {
                    match &iterable {
                        Value::Array(items) => items.borrow().clone(),
                        Value::Str(s) => s.chars().map(|c| Value::Str(c.to_string())).collect(),
                        _ => {
                            return Err(type_error(format!(
                                "{} is not iterable in the Crabby JS subset",
                                iterable.to_js_string()
                            )))
                        }
                    }
                };
                for item in items {
                    self.tick()?;
                    if *declare {
                        env.declare(name, item);
                    } else {
                        env.assign(name, item);
                    }
                    match self.exec_stmt(body, env) {
                        Ok(()) | Err(Flow::Continue) => {}
                        Err(Flow::Break) => break,
                        Err(flow) => return Err(flow),
                    }
                }
                Ok(())
            }
            Stmt::While {
                cond,
                body,
                do_first,
            } => {
                let mut first = true;
                loop {
                    self.tick()?;
                    if !(*do_first && first) && !self.eval(cond, env)?.truthy() {
                        break;
                    }
                    first = false;
                    match self.exec_stmt(body, env) {
                        Ok(()) | Err(Flow::Continue) => {}
                        Err(Flow::Break) => break,
                        Err(flow) => return Err(flow),
                    }
                }
                Ok(())
            }
            Stmt::Switch { value, cases } => {
                let value = self.eval(value, env)?;
                let mut start: Option<usize> = None;
                let mut default: Option<usize> = None;
                for (i, (case, _)) in cases.iter().enumerate() {
                    match case {
                        Some(expr) => {
                            if self.eval(expr, env)?.strict_eq(&value) {
                                start = Some(i);
                                break;
                            }
                        }
                        None => default = Some(i),
                    }
                }
                if let Some(start) = start.or(default) {
                    for (_, body) in &cases[start..] {
                        match self.exec_stmts(body, env) {
                            Ok(()) => {}
                            Err(Flow::Break) => break,
                            Err(flow) => return Err(flow),
                        }
                    }
                }
                Ok(())
            }
            Stmt::Try {
                body,
                catch_name,
                catch_body,
                finally_body,
            } => {
                let result = self.exec_stmts(body, env);
                let result = match result {
                    Err(Flow::Throw(thrown)) if !catch_body.is_empty() || catch_name.is_some() => {
                        if let Some(name) = catch_name {
                            env.declare(name, thrown);
                        }
                        self.exec_stmts(catch_body, env)
                    }
                    other => other,
                };
                if !finally_body.is_empty() {
                    self.exec_stmts(finally_body, env)?;
                }
                result
            }
            Stmt::Return(value) => {
                let value = match value {
                    Some(expr) => self.eval(expr, env)?,
                    None => Value::Undefined,
                };
                Err(Flow::Return(value))
            }
            Stmt::Throw(expr) => Err(Flow::Throw(self.eval(expr, env)?)),
            Stmt::Break => Err(Flow::Break),
            Stmt::Continue => Err(Flow::Continue),
        }
    }

    // ---------------------------------------------------------- eval

    fn eval(&mut self, expr: &Expr, env: &EnvRef) -> JsResult<Value> {
        self.tick()?;
        match expr {
            Expr::Num(n) => Ok(Value::Num(*n)),
            Expr::Str(s) => Ok(Value::Str(s.clone())),
            Expr::Bool(b) => Ok(Value::Bool(*b)),
            Expr::Null => Ok(Value::Null),
            Expr::Undefined => Ok(Value::Undefined),
            Expr::This => Ok(self.this_stack.last().cloned().unwrap_or(Value::Window)),
            Expr::Ident(name) => match env.lookup(name) {
                Some(value) => Ok(value),
                None => Err(throw_error(
                    "ReferenceError",
                    format!("{name} is not defined"),
                )),
            },
            Expr::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(match item {
                        Some(expr) => self.eval(expr, env)?,
                        None => Value::Undefined,
                    });
                }
                Ok(Value::arr(out))
            }
            Expr::Object(pairs) => {
                let mut out: Vec<(String, Value)> = Vec::new();
                for (key, value_expr) in pairs {
                    let value = self.eval(value_expr, env)?;
                    if let Some(slot) = out.iter_mut().find(|(k, _)| k == key) {
                        slot.1 = value;
                    } else {
                        out.push((key.clone(), value));
                    }
                }
                Ok(Value::obj(out))
            }
            Expr::Func {
                name,
                params,
                body,
                expr_body,
                arrow,
            } => Ok(Value::Func(Rc::new(Func {
                name: name.clone(),
                params: params.clone(),
                body: body.clone(),
                expr_body: expr_body.clone(),
                env: env.clone(),
                this_capture: if *arrow {
                    Some(self.this_stack.last().cloned().unwrap_or(Value::Window))
                } else {
                    None
                },
            }))),
            Expr::Unary(op, inner) => self.eval_unary(op, inner, env),
            Expr::Update { op, prefix, target } => {
                let current = self.eval(target, env)?.to_number();
                let next = if op == "++" {
                    current + 1.0
                } else {
                    current - 1.0
                };
                self.assign_target(target, Value::Num(next), env)?;
                Ok(Value::Num(if *prefix { next } else { current }))
            }
            Expr::Logical(op, lhs, rhs) => {
                let left = self.eval(lhs, env)?;
                match op.as_str() {
                    "&&" => {
                        if left.truthy() {
                            self.eval(rhs, env)
                        } else {
                            Ok(left)
                        }
                    }
                    "||" => {
                        if left.truthy() {
                            Ok(left)
                        } else {
                            self.eval(rhs, env)
                        }
                    }
                    _ => {
                        // ??
                        if matches!(left, Value::Null | Value::Undefined) {
                            self.eval(rhs, env)
                        } else {
                            Ok(left)
                        }
                    }
                }
            }
            Expr::Binary(op, lhs, rhs) => {
                let left = self.eval(lhs, env)?;
                let right = self.eval(rhs, env)?;
                self.eval_binary(op, &left, &right)
            }
            Expr::Ternary(cond, then, otherwise) => {
                if self.eval(cond, env)?.truthy() {
                    self.eval(then, env)
                } else {
                    self.eval(otherwise, env)
                }
            }
            Expr::Assign { op, target, value } => {
                let value = self.eval(value, env)?;
                let value = if op == "=" {
                    value
                } else {
                    let current = self.eval(target, env)?;
                    let binary_op = &op[..op.len() - 1];
                    self.eval_binary(binary_op, &current, &value)?
                };
                self.assign_target(target, value.clone(), env)?;
                Ok(value)
            }
            Expr::Member(object, name) => {
                let object = self.eval(object, env)?;
                self.get_prop(&object, name)
            }
            Expr::Index(object, index) => {
                let object = self.eval(object, env)?;
                let index = self.eval(index, env)?;
                self.get_prop(&object, &index_key(&index))
            }
            Expr::Call(callee, arg_exprs) => {
                let (callee_value, this) = match &**callee {
                    Expr::Member(object, name) => {
                        let object = self.eval(object, env)?;
                        let method = self.get_prop(&object, name)?;
                        (method, object)
                    }
                    Expr::Index(object, index) => {
                        let object = self.eval(object, env)?;
                        let index = self.eval(index, env)?;
                        let method = self.get_prop(&object, &index_key(&index))?;
                        (method, object)
                    }
                    other => (self.eval(other, env)?, Value::Window),
                };
                let mut args = Vec::with_capacity(arg_exprs.len());
                for arg in arg_exprs {
                    args.push(self.eval(arg, env)?);
                }
                self.call_value(&callee_value, this, &args)
            }
            Expr::New(callee, arg_exprs) => {
                let callee_value = self.eval(callee, env)?;
                let mut args = Vec::with_capacity(arg_exprs.len());
                for arg in arg_exprs {
                    args.push(self.eval(arg, env)?);
                }
                self.construct(&callee_value, &args)
            }
        }
    }

    fn eval_unary(&mut self, op: &str, inner: &Expr, env: &EnvRef) -> JsResult<Value> {
        match op {
            "typeof" => {
                if let Expr::Ident(name) = inner {
                    return Ok(Value::Str(
                        env.lookup(name)
                            .map(|v| v.type_name())
                            .unwrap_or("undefined")
                            .into(),
                    ));
                }
                Ok(Value::Str(self.eval(inner, env)?.type_name().into()))
            }
            "void" => {
                self.eval(inner, env)?;
                Ok(Value::Undefined)
            }
            "delete" => {
                if let Expr::Member(object, name) = inner {
                    let object = self.eval(object, env)?;
                    if let Value::Object(pairs) = &object {
                        pairs.borrow_mut().retain(|(k, _)| k != name);
                    }
                }
                Ok(Value::Bool(true))
            }
            "!" => Ok(Value::Bool(!self.eval(inner, env)?.truthy())),
            "-" => Ok(Value::Num(-self.eval(inner, env)?.to_number())),
            "+" => Ok(Value::Num(self.eval(inner, env)?.to_number())),
            "~" => Ok(Value::Num(
                !(self.eval(inner, env)?.to_number() as i32) as f64,
            )),
            _ => Err(type_error(format!("unsupported unary operator {op}"))),
        }
    }

    fn eval_binary(&mut self, op: &str, left: &Value, right: &Value) -> JsResult<Value> {
        Ok(match op {
            "," => right.clone(),
            "+" => {
                if matches!(left, Value::Str(_))
                    || matches!(right, Value::Str(_))
                    || matches!(left, Value::Array(_) | Value::Object(_))
                    || matches!(right, Value::Array(_) | Value::Object(_))
                {
                    let mut s = left.to_js_string();
                    s.push_str(&right.to_js_string());
                    if s.len() > MAX_STRING {
                        return Err(throw_error(
                            "RangeError",
                            "string exceeds the Crabby JS subset cap".into(),
                        ));
                    }
                    Value::Str(s)
                } else {
                    Value::Num(left.to_number() + right.to_number())
                }
            }
            "-" => Value::Num(left.to_number() - right.to_number()),
            "*" => Value::Num(left.to_number() * right.to_number()),
            "/" => Value::Num(left.to_number() / right.to_number()),
            "%" => Value::Num(left.to_number() % right.to_number()),
            "**" => Value::Num(left.to_number().powf(right.to_number())),
            "==" => Value::Bool(left.loose_eq(right)),
            "!=" => Value::Bool(!left.loose_eq(right)),
            "===" => Value::Bool(left.strict_eq(right)),
            "!==" => Value::Bool(!left.strict_eq(right)),
            "<" | "<=" | ">" | ">=" => {
                let ord = if let (Value::Str(a), Value::Str(b)) = (left, right) {
                    a.partial_cmp(b)
                } else {
                    left.to_number().partial_cmp(&right.to_number())
                };
                Value::Bool(match (op, ord) {
                    ("<", Some(std::cmp::Ordering::Less)) => true,
                    ("<=", Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)) => true,
                    (">", Some(std::cmp::Ordering::Greater)) => true,
                    (">=", Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)) => true,
                    _ => false,
                })
            }
            "&" => Value::Num((left.to_number() as i32 & right.to_number() as i32) as f64),
            "|" => Value::Num((left.to_number() as i32 | right.to_number() as i32) as f64),
            "^" => Value::Num((left.to_number() as i32 ^ right.to_number() as i32) as f64),
            "<<" => {
                Value::Num(((left.to_number() as i32) << ((right.to_number() as u32) & 31)) as f64)
            }
            ">>" => {
                Value::Num(((left.to_number() as i32) >> ((right.to_number() as u32) & 31)) as f64)
            }
            "in" => {
                let key = left.to_js_string();
                Value::Bool(match right {
                    Value::Object(pairs) => pairs.borrow().iter().any(|(k, _)| *k == key),
                    Value::Array(items) => key
                        .parse::<usize>()
                        .map(|i| i < items.borrow().len())
                        .unwrap_or(false),
                    _ => false,
                })
            }
            "instanceof" => Value::Bool(instanceof(left, right)),
            _ => return Err(type_error(format!("unsupported operator {op}"))),
        })
    }

    fn assign_target(&mut self, target: &Expr, value: Value, env: &EnvRef) -> JsResult<()> {
        match target {
            Expr::Ident(name) => {
                env.assign(name, value);
                Ok(())
            }
            Expr::Member(object, name) => {
                let object = self.eval(object, env)?;
                self.set_prop(&object, name, value)
            }
            Expr::Index(object, index) => {
                let object = self.eval(object, env)?;
                let index = self.eval(index, env)?;
                self.set_prop(&object, &index_key(&index), value)
            }
            _ => Err(throw_error(
                "ReferenceError",
                "invalid assignment target".into(),
            )),
        }
    }

    pub fn call_value(&mut self, callee: &Value, this: Value, args: &[Value]) -> JsResult<Value> {
        self.tick()?;
        match callee {
            Value::Func(func) => {
                if self.depth >= MAX_CALL_DEPTH {
                    return Err(throw_error(
                        "RangeError",
                        "maximum call depth exceeded (Crabby JS subset limit)".into(),
                    ));
                }
                let func = func.clone();
                let env = Env::child(&func.env);
                for (i, param) in func.params.iter().enumerate() {
                    env.declare(param, args.get(i).cloned().unwrap_or(Value::Undefined));
                }
                env.declare("arguments", Value::arr(args.to_vec()));
                if !func.name.is_empty() {
                    env.declare(&func.name, Value::Func(func.clone()));
                }
                hoist(&func.body, &env);
                let this = func.this_capture.clone().unwrap_or(this);
                self.this_stack.push(this);
                self.depth += 1;
                let result = if let Some(expr) = &func.expr_body {
                    self.eval(expr, &env)
                } else {
                    match self.exec_stmts(&func.body, &env) {
                        Ok(()) => Ok(Value::Undefined),
                        Err(Flow::Return(value)) => Ok(value),
                        Err(flow) => Err(flow),
                    }
                };
                self.depth -= 1;
                self.this_stack.pop();
                result
            }
            Value::Native(native) => {
                let call = native.call.clone();
                call(self, this, args)
            }
            Value::Object(_) => {
                // Constructor objects (String/Array/Promise/...)
                // are also callable as conversion functions.
                if ctor_name(callee).is_some() {
                    self.construct(callee, args)
                } else {
                    Err(type_error(format!(
                        "{} is not a function",
                        callee.to_js_string()
                    )))
                }
            }
            other => Err(type_error(format!(
                "{} is not a function",
                other.to_js_string()
            ))),
        }
    }

    fn construct(&mut self, callee: &Value, args: &[Value]) -> JsResult<Value> {
        let Some(name) = ctor_name(callee) else {
            // `new SomeFunction()` in the subset: call it and use
            // its return value (or a fresh object).
            let fresh = Value::obj(Vec::new());
            let returned = self.call_value(callee, fresh.clone(), args)?;
            return Ok(match returned {
                Value::Object(_) | Value::Array(_) => returned,
                _ => fresh,
            });
        };
        let arg0 = args.first().cloned().unwrap_or(Value::Undefined);
        Ok(match name.as_str() {
            "String" => Value::Str(arg0.to_js_string()),
            "Number" => Value::Num(arg0.to_number()),
            "Boolean" => Value::Bool(arg0.truthy()),
            "Array" => {
                if args.len() == 1 {
                    if let Value::Num(n) = arg0 {
                        let len = (n.max(0.0) as usize).min(MAX_ARRAY);
                        return Ok(Value::arr(vec![Value::Undefined; len]));
                    }
                }
                Value::arr(args.to_vec())
            }
            "Object" => match arg0 {
                Value::Object(_) | Value::Array(_) => arg0,
                Value::Undefined | Value::Null => Value::obj(Vec::new()),
                other => Value::obj(vec![("value".into(), other)]),
            },
            "Promise" => {
                let state = Rc::new(RefCell::new(PromiseState {
                    settled: None,
                    waiters: Vec::new(),
                }));
                if matches!(arg0, Value::Func(_) | Value::Native(_)) {
                    let resolve_state = state.clone();
                    let resolve = Value::native("resolve", move |interp, _this, args| {
                        let value = args.first().cloned().unwrap_or(Value::Undefined);
                        settle_promise(interp, &resolve_state, Ok(value));
                        Ok(Value::Undefined)
                    });
                    let reject_state = state.clone();
                    let reject = Value::native("reject", move |interp, _this, args| {
                        let value = args.first().cloned().unwrap_or(Value::Undefined);
                        settle_promise(interp, &reject_state, Err(value));
                        Ok(Value::Undefined)
                    });
                    if let Err(Flow::Throw(thrown)) =
                        self.call_value(&arg0, Value::Undefined, &[resolve, reject])
                    {
                        settle_promise(self, &state, Err(thrown));
                    }
                }
                Value::Promise(state)
            }
            "Date" => {
                let millis = match &arg0 {
                    Value::Num(n) => *n,
                    Value::Str(_) => 0.0,
                    _ => std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as f64)
                        .unwrap_or(0.0),
                };
                date_object(millis)
            }
            "RegExp" => {
                // Labeled subset stub: literal substring matching
                // only (no regex engine yet); see module docs.
                let pattern = arg0.to_js_string();
                let test_pattern = pattern.clone();
                Value::obj(vec![
                    ("source".into(), Value::Str(pattern)),
                    (
                        "test".into(),
                        Value::native("test", move |_interp, _this, args| {
                            let text = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                            Ok(Value::Bool(text.contains(&test_pattern)))
                        }),
                    ),
                ])
            }
            "Error" | "TypeError" | "RangeError" | "ReferenceError" | "SyntaxError" => {
                Value::obj(vec![
                    ("name".into(), Value::Str(name.clone())),
                    ("message".into(), Value::Str(arg0.to_js_string())),
                ])
            }
            _ => Value::obj(Vec::new()),
        })
    }
}

fn ctor_name(value: &Value) -> Option<String> {
    if let Value::Object(pairs) = value {
        let pairs = pairs.borrow();
        if let Some((_, Value::Str(name))) = pairs.iter().find(|(k, _)| k == "__crabby_ctor") {
            return Some(name.clone());
        }
    }
    None
}

fn instanceof(left: &Value, right: &Value) -> bool {
    match ctor_name(right).as_deref() {
        Some("Array") => matches!(left, Value::Array(_)),
        Some("Object") => matches!(
            left,
            Value::Object(_)
                | Value::Array(_)
                | Value::Element(_)
                | Value::Func(_)
                | Value::Native(_)
        ),
        Some("String") => matches!(left, Value::Str(_)),
        Some("Number") => matches!(left, Value::Num(_)),
        Some("Boolean") => matches!(left, Value::Bool(_)),
        Some("Promise") => matches!(left, Value::Promise(_)),
        Some("Error") => matches!(left, Value::Object(_)),
        _ => false,
    }
}

fn index_key(value: &Value) -> String {
    match value {
        Value::Num(n) if n.fract() == 0.0 && *n >= 0.0 => format!("{}", *n as usize),
        other => other.to_js_string(),
    }
}

/// Hoist `var` names (as undefined) and function declarations in
/// a statement list, recursing into blocks/loops/try but not into
/// nested functions.
fn hoist(stmts: &[Stmt], env: &EnvRef) {
    for stmt in stmts {
        match stmt {
            Stmt::Decl(decls) => {
                for (name, _) in decls {
                    if env.lookup(name).is_none() {
                        env.declare(name, Value::Undefined);
                    }
                }
            }
            Stmt::FuncDecl { name, params, body } => {
                env.declare(
                    name,
                    Value::Func(Rc::new(Func {
                        name: name.clone(),
                        params: params.clone(),
                        body: body.clone(),
                        expr_body: None,
                        env: env.clone(),
                        this_capture: None,
                    })),
                );
            }
            Stmt::Block(inner) => hoist(inner, env),
            Stmt::If {
                then, otherwise, ..
            } => {
                hoist(std::slice::from_ref(then), env);
                if let Some(otherwise) = otherwise {
                    hoist(std::slice::from_ref(otherwise), env);
                }
            }
            Stmt::For { init, body, .. } => {
                if let Some(init) = init {
                    hoist(std::slice::from_ref(init), env);
                }
                hoist(std::slice::from_ref(body), env);
            }
            Stmt::ForOf { body, .. } | Stmt::While { body, .. } => {
                hoist(std::slice::from_ref(body), env)
            }
            Stmt::Switch { cases, .. } => {
                for (_, body) in cases {
                    hoist(body, env);
                }
            }
            Stmt::Try {
                body,
                catch_body,
                finally_body,
                ..
            } => {
                hoist(body, env);
                hoist(catch_body, env);
                hoist(finally_body, env);
            }
            _ => {}
        }
    }
}

fn settle_promise(
    interp: &mut Interp,
    state: &Rc<RefCell<PromiseState>>,
    result: Result<Value, Value>,
) {
    let waiters = {
        let mut state = state.borrow_mut();
        if state.settled.is_some() {
            return;
        }
        state.settled = Some(result.clone());
        std::mem::take(&mut state.waiters)
    };
    for (on_ok, on_err, target) in waiters {
        let callback = match &result {
            Ok(_) => on_ok,
            Err(_) => on_err,
        };
        interp.microtasks.push(Microtask {
            callback,
            arg: result.clone(),
            target,
        });
    }
}

fn resolved_promise(value: Value) -> Value {
    if matches!(value, Value::Promise(_)) {
        return value;
    }
    Value::Promise(Rc::new(RefCell::new(PromiseState {
        settled: Some(Ok(value)),
        waiters: Vec::new(),
    })))
}

fn rejected_promise(value: Value) -> Value {
    Value::Promise(Rc::new(RefCell::new(PromiseState {
        settled: Some(Err(value)),
        waiters: Vec::new(),
    })))
}

fn date_object(millis: f64) -> Value {
    let iso = iso_from_millis(millis);
    let iso2 = iso.clone();
    Value::obj(vec![
        (
            "getTime".into(),
            Value::native("getTime", move |_i, _t, _a| Ok(Value::Num(millis))),
        ),
        (
            "valueOf".into(),
            Value::native("valueOf", move |_i, _t, _a| Ok(Value::Num(millis))),
        ),
        (
            "toISOString".into(),
            Value::native("toISOString", move |_i, _t, _a| Ok(Value::Str(iso.clone()))),
        ),
        (
            "toString".into(),
            Value::native("toString", move |_i, _t, _a| Ok(Value::Str(iso2.clone()))),
        ),
    ])
}

/// UTC ISO-8601 from epoch millis (civil-from-days algorithm).
fn iso_from_millis(millis: f64) -> String {
    let total_secs = (millis / 1000.0).floor() as i64;
    let days = total_secs.div_euclid(86_400);
    let secs = total_secs.rem_euclid(86_400);
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{d:02}T{h:02}:{m:02}:{s:02}.000Z")
}

// ------------------------------------------------------------------ DOM

fn element_at<'a>(root: &'a Element, path: &[usize]) -> Option<&'a Element> {
    let mut current = root;
    for &index in path {
        match current.children.get(index) {
            Some(Node::Element(el)) => current = el,
            _ => return None,
        }
    }
    Some(current)
}

fn element_at_mut<'a>(root: &'a mut Element, path: &[usize]) -> Option<&'a mut Element> {
    let mut current = root;
    for &index in path {
        match current.children.get_mut(index) {
            Some(Node::Element(el)) => current = el,
            _ => return None,
        }
    }
    Some(current)
}

fn set_attr(el: &mut Element, name: &str, value: &str) {
    if let Some(slot) = el.attrs.iter_mut().find(|(k, _)| k == name) {
        slot.1 = value.to_string();
    } else {
        el.attrs.push((name.to_string(), value.to_string()));
    }
}

fn serialize_children(el: &Element) -> String {
    let mut out = String::new();
    for child in &el.children {
        match child {
            Node::Text(text) => out.push_str(&escape_html(text)),
            Node::Element(child) => {
                out.push('<');
                out.push_str(&child.tag);
                for (name, value) in &child.attrs {
                    out.push_str(&format!(" {name}=\"{}\"", escape_html(value)));
                }
                out.push('>');
                out.push_str(&serialize_children(child));
                out.push_str(&format!("</{}>", child.tag));
            }
        }
    }
    out
}

fn camel_to_kebab(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_uppercase() {
            out.push('-');
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

impl<'d> Interp<'d> {
    fn handle_element(&self, value: &Value) -> Option<Element> {
        match value {
            Value::Element(path) => element_at(&self.doc.root, path).cloned(),
            Value::Detached(index) => self.detached.get(*index).cloned(),
            _ => None,
        }
    }

    fn handle_element_mut(&mut self, value: &Value) -> Option<&mut Element> {
        match value {
            Value::Element(path) => {
                let path = path.clone();
                element_at_mut(&mut self.doc.root, &path)
            }
            Value::Detached(index) => self.detached.get_mut(*index),
            _ => None,
        }
    }

    /// All element paths matching a CSS selector (comma groups
    /// supported), optionally scoped under a subtree path.
    fn query_all(&self, scope: Option<&[usize]>, selector_text: &str) -> Vec<Vec<usize>> {
        let selectors: Vec<Selector> = selector_text
            .split(',')
            .filter_map(|part| crate::engine::parse_selector(part.trim()))
            .collect();
        if selectors.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        fn walk(
            el: &Element,
            path: &mut Vec<usize>,
            ancestors: &mut Vec<Element>,
            selectors: &[Selector],
            out: &mut Vec<Vec<usize>>,
        ) {
            for (index, child) in el.children.iter().enumerate() {
                if let Node::Element(child_el) = child {
                    path.push(index);
                    let mut chain: Vec<&Element> = ancestors.iter().collect();
                    chain.push(child_el);
                    if selectors.iter().any(|s| s.matches(&chain)) {
                        out.push(path.clone());
                    }
                    ancestors.push(child_el.clone());
                    walk(child_el, path, ancestors, selectors, out);
                    ancestors.pop();
                    path.pop();
                }
            }
        }
        let (root, mut path) = match scope {
            Some(scope) => match element_at(&self.doc.root, scope) {
                Some(el) => (el.clone(), scope.to_vec()),
                None => return Vec::new(),
            },
            None => (self.doc.root.clone(), Vec::new()),
        };
        walk(&root, &mut path, &mut Vec::new(), &selectors, &mut out);
        out
    }

    fn find_by_id(&self, id: &str) -> Option<Vec<usize>> {
        fn walk(el: &Element, path: &mut Vec<usize>, id: &str) -> Option<Vec<usize>> {
            for (index, child) in el.children.iter().enumerate() {
                if let Node::Element(child_el) = child {
                    path.push(index);
                    if child_el.attr("id") == Some(id) {
                        return Some(path.clone());
                    }
                    if let Some(found) = walk(child_el, path, id) {
                        return Some(found);
                    }
                    path.pop();
                }
            }
            None
        }
        walk(&self.doc.root, &mut Vec::new(), id)
    }

    fn body_path(&self) -> Option<Vec<usize>> {
        self.query_all(None, "body").into_iter().next()
    }

    // ---------------------------------------------------------- props

    pub fn get_prop(&mut self, object: &Value, name: &str) -> JsResult<Value> {
        match object {
            Value::Undefined | Value::Null => Err(type_error(format!(
                "cannot read properties of {} (reading '{name}')",
                object.to_js_string()
            ))),
            Value::Object(pairs) => {
                if let Some((_, value)) = pairs.borrow().iter().find(|(k, _)| k == name) {
                    return Ok(value.clone());
                }
                Ok(match name {
                    "hasOwnProperty" => {
                        let pairs = pairs.clone();
                        Value::native("hasOwnProperty", move |_i, _t, args| {
                            let key = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                            Ok(Value::Bool(pairs.borrow().iter().any(|(k, _)| *k == key)))
                        })
                    }
                    "toString" => Value::native("toString", |_i, _t, _a| {
                        Ok(Value::Str("[object Object]".into()))
                    }),
                    _ => Value::Undefined,
                })
            }
            Value::Array(items) => Ok(array_prop(items.clone(), name)),
            Value::Str(s) => Ok(string_prop(s.clone(), name)),
            Value::Num(n) => Ok(match name {
                "toFixed" => {
                    let n = *n;
                    Value::native("toFixed", move |_i, _t, args| {
                        let digits = args
                            .first()
                            .map(|v| v.to_number() as usize)
                            .unwrap_or(0)
                            .min(100);
                        Ok(Value::Str(format!("{n:.digits$}")))
                    })
                }
                "toString" => {
                    let n = *n;
                    Value::native("toString", move |_i, _t, args| {
                        let radix = args.first().map(|v| v.to_number() as u32).unwrap_or(10);
                        if radix == 10 {
                            Ok(Value::Str(format_js_number(n)))
                        } else {
                            Ok(Value::Str(format!("{:x}", n as i64)))
                        }
                    })
                }
                _ => Value::Undefined,
            }),
            Value::Bool(b) => Ok(match name {
                "toString" => {
                    let b = *b;
                    Value::native("toString", move |_i, _t, _a| Ok(Value::Str(b.to_string())))
                }
                _ => Value::Undefined,
            }),
            Value::Func(_) | Value::Native(_) => {
                let callee = object.clone();
                Ok(match name {
                    "call" => Value::native("call", move |interp, _t, args| {
                        let this = args.first().cloned().unwrap_or(Value::Undefined);
                        interp.call_value(&callee, this, &args[1.min(args.len())..])
                    }),
                    "apply" => Value::native("apply", move |interp, _t, args| {
                        let this = args.first().cloned().unwrap_or(Value::Undefined);
                        let list = match args.get(1) {
                            Some(Value::Array(items)) => items.borrow().clone(),
                            _ => Vec::new(),
                        };
                        interp.call_value(&callee, this, &list)
                    }),
                    "bind" => Value::native("bind", move |_i, _t, args| {
                        let this = args.first().cloned().unwrap_or(Value::Undefined);
                        let bound: Vec<Value> = args[1.min(args.len())..].to_vec();
                        let callee = callee.clone();
                        Ok(Value::native("bound", move |interp, _t2, more| {
                            let mut all = bound.clone();
                            all.extend_from_slice(more);
                            interp.call_value(&callee, this.clone(), &all)
                        }))
                    }),
                    "name" => Value::Str(match object {
                        Value::Func(f) => f.name.clone(),
                        Value::Native(f) => f.name.clone(),
                        _ => String::new(),
                    }),
                    _ => Value::Undefined,
                })
            }
            Value::Element(_) | Value::Detached(_) => self.element_prop(object, name),
            Value::Style(path) => {
                let el = element_at(&self.doc.root, path).cloned();
                let style = el
                    .as_ref()
                    .and_then(|el| el.attr("style"))
                    .unwrap_or("")
                    .to_string();
                let kebab = camel_to_kebab(name);
                let value = crate::engine::parse_declarations(&style)
                    .into_iter()
                    .find(|(k, _)| *k == kebab)
                    .map(|(_, v)| v)
                    .unwrap_or_default();
                Ok(Value::Str(value))
            }
            Value::ClassList(path) => Ok(class_list_prop(path.clone(), name)),
            Value::Document => Ok(self.document_prop(name)),
            Value::Window => Ok(match name {
                "window" | "self" | "globalThis" => Value::Window,
                "document" => Value::Document,
                "location" => Value::Location,
                _ => self.globals.lookup(name).unwrap_or(Value::Undefined),
            }),
            Value::Location => Ok(self.location_prop(name)),
            Value::Promise(state) => Ok(promise_prop(state.clone(), name)),
        }
    }

    pub fn set_prop(&mut self, object: &Value, name: &str, value: Value) -> JsResult<()> {
        match object {
            Value::Object(pairs) => {
                let mut pairs = pairs.borrow_mut();
                if let Some(slot) = pairs.iter_mut().find(|(k, _)| k == name) {
                    slot.1 = value;
                } else {
                    pairs.push((name.to_string(), value));
                }
                Ok(())
            }
            Value::Array(items) => {
                let mut items = items.borrow_mut();
                if name == "length" {
                    let len = (value.to_number().max(0.0) as usize).min(MAX_ARRAY);
                    items.resize(len, Value::Undefined);
                } else if let Ok(index) = name.parse::<usize>() {
                    if index >= MAX_ARRAY {
                        return Err(throw_error("RangeError", "array index too large".into()));
                    }
                    if index >= items.len() {
                        items.resize(index + 1, Value::Undefined);
                    }
                    items[index] = value;
                }
                Ok(())
            }
            Value::Element(_) | Value::Detached(_) => self.set_element_prop(object, name, value),
            Value::Style(path) => {
                let path = path.clone();
                if let Some(el) = element_at_mut(&mut self.doc.root, &path) {
                    let kebab = camel_to_kebab(name);
                    let mut decls =
                        crate::engine::parse_declarations(el.attr("style").unwrap_or(""));
                    decls.retain(|(k, _)| *k != kebab);
                    let text = value.to_js_string();
                    if !text.is_empty() {
                        decls.push((kebab, text));
                    }
                    let style = decls
                        .iter()
                        .map(|(k, v)| format!("{k}: {v}"))
                        .collect::<Vec<_>>()
                        .join("; ");
                    set_attr(el, "style", &style);
                }
                Ok(())
            }
            Value::Document => {
                if name == "cookie" {
                    // Real jar write; HttpOnly from script refused.
                    set_document_cookie(&self.doc.source_url.clone(), &value.to_js_string());
                }
                if name == "title" {
                    let title = value.to_js_string();
                    self.doc.title = title.clone();
                    if let Some(path) = self.query_all(None, "title").into_iter().next() {
                        if let Some(el) = element_at_mut(&mut self.doc.root, &path) {
                            el.children = vec![Node::Text(title)];
                        }
                    }
                }
                Ok(())
            }
            Value::Window => {
                if name == "location" {
                    self.navigation = Some(value.to_js_string());
                } else {
                    self.globals.declare(name, value);
                }
                Ok(())
            }
            Value::Location => {
                if name == "href" {
                    self.navigation = Some(value.to_js_string());
                }
                Ok(())
            }
            Value::Undefined | Value::Null => Err(type_error(format!(
                "cannot set properties of {} (setting '{name}')",
                object.to_js_string()
            ))),
            _ => Ok(()),
        }
    }

    fn location_prop(&self, name: &str) -> Value {
        let url = &self.doc.source_url;
        let parsed = crate::url::parse_absolute(url);
        let text = match name {
            "href" => url.clone(),
            "protocol" => parsed
                .as_ref()
                .map(|p| format!("{}:", p.scheme))
                .unwrap_or_default(),
            "host" | "hostname" => parsed.as_ref().map(|p| p.host.clone()).unwrap_or_default(),
            "pathname" => parsed.as_ref().map(|p| p.path.clone()).unwrap_or_default(),
            "search" => parsed
                .as_ref()
                .and_then(|p| p.query.clone())
                .map(|q| format!("?{q}"))
                .unwrap_or_default(),
            "origin" => parsed
                .as_ref()
                .map(|p| format!("{}://{}", p.scheme, p.host))
                .unwrap_or_default(),
            _ => return Value::Undefined,
        };
        Value::Str(text)
    }

    fn document_prop(&mut self, name: &str) -> Value {
        match name {
            "title" => Value::Str(self.doc.title.clone()),
            "URL" | "documentURI" => Value::Str(self.doc.source_url.clone()),
            "location" => Value::Location,
            "body" => self.body_path().map(Value::Element).unwrap_or(Value::Null),
            "head" => self
                .query_all(None, "head")
                .into_iter()
                .next()
                .map(Value::Element)
                .unwrap_or(Value::Null),
            "documentElement" => self
                .query_all(None, "html")
                .into_iter()
                .next()
                .map(Value::Element)
                .unwrap_or(Value::Null),
            "cookie" => Value::Str(document_cookie(&self.doc.source_url.clone())),
            "readyState" => Value::Str("complete".into()),
            "getElementById" => Value::native("getElementById", |interp, _t, args| {
                let id = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                Ok(interp
                    .find_by_id(&id)
                    .map(Value::Element)
                    .unwrap_or(Value::Null))
            }),
            "querySelector" => Value::native("querySelector", |interp, _t, args| {
                let selector = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                Ok(interp
                    .query_all(None, &selector)
                    .into_iter()
                    .next()
                    .map(Value::Element)
                    .unwrap_or(Value::Null))
            }),
            "querySelectorAll" => Value::native("querySelectorAll", |interp, _t, args| {
                let selector = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                let found = interp.query_all(None, &selector);
                Ok(Value::arr(found.into_iter().map(Value::Element).collect()))
            }),
            "getElementsByTagName" => Value::native("getElementsByTagName", |interp, _t, args| {
                let tag = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                let found = interp.query_all(None, &tag);
                Ok(Value::arr(found.into_iter().map(Value::Element).collect()))
            }),
            "getElementsByClassName" => {
                Value::native("getElementsByClassName", |interp, _t, args| {
                    let class = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                    let selector = class
                        .split_whitespace()
                        .map(|c| format!(".{c}"))
                        .collect::<Vec<_>>()
                        .join("");
                    let found = interp.query_all(None, &selector);
                    Ok(Value::arr(found.into_iter().map(Value::Element).collect()))
                })
            }
            "createElement" => Value::native("createElement", |interp, _t, args| {
                let tag = args
                    .first()
                    .map(|v| v.to_js_string().to_ascii_lowercase())
                    .unwrap_or_default();
                interp.detached.push(Element {
                    tag,
                    attrs: Vec::new(),
                    children: Vec::new(),
                });
                Ok(Value::Detached(interp.detached.len() - 1))
            }),
            "createTextNode" => Value::native("createTextNode", |interp, _t, args| {
                let text = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                interp.detached.push(Element {
                    tag: "#text".into(),
                    attrs: Vec::new(),
                    children: vec![Node::Text(text)],
                });
                Ok(Value::Detached(interp.detached.len() - 1))
            }),
            "write" | "writeln" => Value::native("write", |interp, _t, args| {
                let html = args
                    .iter()
                    .map(|v| v.to_js_string())
                    .collect::<Vec<_>>()
                    .join("");
                interp.append_html_to_body(&html);
                Ok(Value::Undefined)
            }),
            "addEventListener" => Value::native("addEventListener", |interp, _t, args| {
                if let (Some(event), Some(handler)) = (args.first(), args.get(1)) {
                    interp
                        .listeners
                        .push((None, event.to_js_string(), handler.clone()));
                }
                Ok(Value::Undefined)
            }),
            _ => Value::Undefined,
        }
    }

    fn append_html_to_body(&mut self, html: &str) {
        let fragment = parse_html(&format!("<body>{html}</body>"), &self.doc.base_url.clone());
        let nodes = fragment.body().children.clone();
        if let Some(path) = self.body_path() {
            if let Some(body) = element_at_mut(&mut self.doc.root, &path) {
                body.children.extend(nodes);
            }
        }
    }

    fn element_prop(&mut self, object: &Value, name: &str) -> JsResult<Value> {
        let Some(el) = self.handle_element(object) else {
            return Ok(Value::Undefined);
        };
        let path = match object {
            Value::Element(path) => Some(path.clone()),
            _ => None,
        };
        Ok(match name {
            "tagName" | "nodeName" => Value::Str(el.tag.to_ascii_uppercase()),
            "id" => Value::Str(el.attr("id").unwrap_or("").into()),
            "className" => Value::Str(el.attr("class").unwrap_or("").into()),
            "textContent" | "innerText" => Value::Str(el.text_content()),
            "innerHTML" => Value::Str(serialize_children(&el)),
            "outerHTML" => Value::Str(format!(
                "<{}>{}</{}>",
                el.tag,
                serialize_children(&el),
                el.tag
            )),
            "children" | "childNodes" => {
                let mut out = Vec::new();
                if let Some(path) = &path {
                    for (index, child) in el.children.iter().enumerate() {
                        if matches!(child, Node::Element(_)) {
                            let mut child_path = path.clone();
                            child_path.push(index);
                            out.push(Value::Element(child_path));
                        }
                    }
                }
                Value::arr(out)
            }
            "parentElement" | "parentNode" => match &path {
                Some(path) if path.len() > 1 => Value::Element(path[..path.len() - 1].to_vec()),
                _ => Value::Null,
            },
            "style" => match &path {
                Some(path) => Value::Style(path.clone()),
                None => Value::obj(Vec::new()),
            },
            "classList" => match &path {
                Some(path) => Value::ClassList(path.clone()),
                None => Value::obj(Vec::new()),
            },
            "value" => Value::Str(el.attr("value").unwrap_or("").into()),
            "href" => Value::Str(
                el.attr("href")
                    .and_then(|href| resolve_url(&self.doc.base_url, href))
                    .unwrap_or_default(),
            ),
            "src" => Value::Str(
                el.attr("src")
                    .and_then(|src| resolve_url(&self.doc.base_url, src))
                    .unwrap_or_default(),
            ),
            "getAttribute" => {
                let el = el.clone();
                Value::native("getAttribute", move |_i, _t, args| {
                    let key = args
                        .first()
                        .map(|v| v.to_js_string().to_ascii_lowercase())
                        .unwrap_or_default();
                    Ok(el
                        .attr(&key)
                        .map(|v| Value::Str(v.to_string()))
                        .unwrap_or(Value::Null))
                })
            }
            "hasAttribute" => {
                let el = el.clone();
                Value::native("hasAttribute", move |_i, _t, args| {
                    let key = args
                        .first()
                        .map(|v| v.to_js_string().to_ascii_lowercase())
                        .unwrap_or_default();
                    Ok(Value::Bool(el.attr(&key).is_some()))
                })
            }
            "setAttribute" => {
                let object = object.clone();
                Value::native("setAttribute", move |interp, _t, args| {
                    let key = args
                        .first()
                        .map(|v| v.to_js_string().to_ascii_lowercase())
                        .unwrap_or_default();
                    let value = args.get(1).map(|v| v.to_js_string()).unwrap_or_default();
                    if let Some(el) = interp.handle_element_mut(&object) {
                        set_attr(el, &key, &value);
                    }
                    Ok(Value::Undefined)
                })
            }
            "removeAttribute" => {
                let object = object.clone();
                Value::native("removeAttribute", move |interp, _t, args| {
                    let key = args
                        .first()
                        .map(|v| v.to_js_string().to_ascii_lowercase())
                        .unwrap_or_default();
                    if let Some(el) = interp.handle_element_mut(&object) {
                        el.attrs.retain(|(k, _)| *k != key);
                    }
                    Ok(Value::Undefined)
                })
            }
            "appendChild" => {
                let object = object.clone();
                Value::native("appendChild", move |interp, _t, args| {
                    let child = args.first().cloned().unwrap_or(Value::Undefined);
                    interp.append_child(&object, &child)
                })
            }
            "remove" => {
                let object = object.clone();
                Value::native("remove", move |interp, _t, _args| {
                    if let Value::Element(path) = &object {
                        if let Some((&index, parent)) = path.split_last() {
                            if let Some(parent_el) = element_at_mut(&mut interp.doc.root, parent) {
                                if index < parent_el.children.len() {
                                    parent_el.children.remove(index);
                                }
                            }
                        }
                    }
                    Ok(Value::Undefined)
                })
            }
            "querySelector" | "querySelectorAll" => {
                let all = name == "querySelectorAll";
                let scope = path.clone();
                Value::native(name, move |interp, _t, args| {
                    let selector = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                    let found = interp.query_all(scope.as_deref(), &selector);
                    if all {
                        Ok(Value::arr(found.into_iter().map(Value::Element).collect()))
                    } else {
                        Ok(found
                            .into_iter()
                            .next()
                            .map(Value::Element)
                            .unwrap_or(Value::Null))
                    }
                })
            }
            "addEventListener" => {
                let target = path.clone();
                Value::native("addEventListener", move |interp, _t, args| {
                    if let (Some(event), Some(handler)) = (args.first(), args.get(1)) {
                        interp.listeners.push((
                            target.clone(),
                            event.to_js_string(),
                            handler.clone(),
                        ));
                    }
                    Ok(Value::Undefined)
                })
            }
            "click" => {
                let target = path.clone();
                Value::native("click", move |interp, _t, _args| {
                    // Programmatic click dispatches stored handlers
                    // synchronously (real); shell mouse clicks do
                    // not reach the page yet (labeled limit).
                    let handlers: Vec<Value> = interp
                        .listeners
                        .iter()
                        .filter(|(t, event, _)| *t == target && event == "click")
                        .map(|(_, _, h)| h.clone())
                        .collect();
                    for handler in handlers {
                        interp.call_value(&handler, Value::Undefined, &[])?;
                    }
                    Ok(Value::Undefined)
                })
            }
            _ => Value::Undefined,
        })
    }

    fn append_child(&mut self, parent: &Value, child: &Value) -> JsResult<Value> {
        let Some(child_el) = self.handle_element(child) else {
            return Err(type_error("appendChild argument is not an element".into()));
        };
        let node = if child_el.tag == "#text" {
            child_el
                .children
                .first()
                .cloned()
                .unwrap_or(Node::Text(String::new()))
        } else {
            Node::Element(child_el)
        };
        match parent {
            Value::Element(path) => {
                let path = path.clone();
                if let Some(parent_el) = element_at_mut(&mut self.doc.root, &path) {
                    parent_el.children.push(node);
                    let mut child_path = path;
                    child_path.push(parent_el.children.len() - 1);
                    return Ok(Value::Element(child_path));
                }
                Err(type_error("appendChild parent is detached".into()))
            }
            Value::Detached(_) => {
                if let Some(parent_el) = self.handle_element_mut(parent) {
                    parent_el.children.push(node);
                }
                Ok(child.clone())
            }
            _ => Err(type_error("appendChild parent is not an element".into())),
        }
    }

    fn set_element_prop(&mut self, object: &Value, name: &str, value: Value) -> JsResult<()> {
        match name {
            "textContent" | "innerText" => {
                let text = value.to_js_string();
                if let Some(el) = self.handle_element_mut(object) {
                    el.children = if text.is_empty() {
                        Vec::new()
                    } else {
                        vec![Node::Text(text)]
                    };
                }
            }
            "innerHTML" => {
                let html = value.to_js_string();
                let fragment =
                    parse_html(&format!("<body>{html}</body>"), &self.doc.base_url.clone());
                let nodes = fragment.body().children.clone();
                if let Some(el) = self.handle_element_mut(object) {
                    el.children = nodes;
                }
            }
            "id" | "className" | "value" | "href" | "src" => {
                let attr = if name == "className" { "class" } else { name };
                let text = value.to_js_string();
                if let Some(el) = self.handle_element_mut(object) {
                    set_attr(el, attr, &text);
                }
            }
            _ => {
                // Expando properties on elements are dropped in
                // the subset (handles are paths, not objects).
            }
        }
        Ok(())
    }
}

fn class_list_prop(path: Vec<usize>, name: &str) -> Value {
    let op = name.to_string();
    Value::native(name, move |interp, _t, args| {
        let class = args.first().map(|v| v.to_js_string()).unwrap_or_default();
        let Some(el) = element_at_mut(&mut interp.doc.root, &path) else {
            return Ok(Value::Bool(false));
        };
        let mut classes: Vec<String> = el
            .attr("class")
            .unwrap_or("")
            .split_whitespace()
            .map(|s| s.to_string())
            .collect();
        let present = classes.contains(&class);
        match op.as_str() {
            "add" => {
                if !present && !class.is_empty() {
                    classes.push(class.clone());
                }
            }
            "remove" => classes.retain(|c| *c != class),
            "toggle" => {
                if present {
                    classes.retain(|c| *c != class);
                } else if !class.is_empty() {
                    classes.push(class.clone());
                }
            }
            "contains" => return Ok(Value::Bool(present)),
            _ => return Ok(Value::Undefined),
        }
        let joined = classes.join(" ");
        set_attr(el, "class", &joined);
        Ok(Value::Bool(classes.contains(&class)))
    })
}

fn promise_prop(state: Rc<RefCell<PromiseState>>, name: &str) -> Value {
    match name {
        "then" | "catch" | "finally" => {
            let kind = name.to_string();
            Value::native(name, move |interp, _t, args| {
                let target = Rc::new(RefCell::new(PromiseState {
                    settled: None,
                    waiters: Vec::new(),
                }));
                let on_ok = if kind == "catch" {
                    None
                } else {
                    args.first()
                        .cloned()
                        .filter(|v| matches!(v, Value::Func(_) | Value::Native(_)))
                };
                let on_err = if kind == "then" {
                    args.get(1)
                        .cloned()
                        .filter(|v| matches!(v, Value::Func(_) | Value::Native(_)))
                } else if kind == "catch" {
                    args.first()
                        .cloned()
                        .filter(|v| matches!(v, Value::Func(_) | Value::Native(_)))
                } else {
                    None
                };
                let settled = state.borrow().settled.clone();
                match settled {
                    Some(result) => {
                        let callback = match &result {
                            Ok(_) => on_ok,
                            Err(_) => on_err,
                        };
                        interp.microtasks.push(Microtask {
                            callback,
                            arg: result,
                            target: target.clone(),
                        });
                    }
                    None => {
                        state
                            .borrow_mut()
                            .waiters
                            .push((on_ok, on_err, target.clone()));
                    }
                }
                Ok(Value::Promise(target))
            })
        }
        _ => Value::Undefined,
    }
}

// ---------------------------------------------------------- array/string

fn array_prop(items: Rc<RefCell<Vec<Value>>>, name: &str) -> Value {
    if name == "length" {
        return Value::Num(items.borrow().len() as f64);
    }
    if let Ok(index) = name.parse::<usize>() {
        return items
            .borrow()
            .get(index)
            .cloned()
            .unwrap_or(Value::Undefined);
    }
    let method = name.to_string();
    Value::native(name, move |interp, _t, args| {
        let arg0 = args.first().cloned().unwrap_or(Value::Undefined);
        match method.as_str() {
            "push" => {
                let mut items = items.borrow_mut();
                if items.len() + args.len() > MAX_ARRAY {
                    return Err(throw_error("RangeError", "array cap exceeded".into()));
                }
                items.extend(args.iter().cloned());
                Ok(Value::Num(items.len() as f64))
            }
            "pop" => Ok(items.borrow_mut().pop().unwrap_or(Value::Undefined)),
            "shift" => {
                let mut items = items.borrow_mut();
                Ok(if items.is_empty() {
                    Value::Undefined
                } else {
                    items.remove(0)
                })
            }
            "unshift" => {
                let mut items = items.borrow_mut();
                for (i, arg) in args.iter().enumerate() {
                    items.insert(i, arg.clone());
                }
                Ok(Value::Num(items.len() as f64))
            }
            "join" => {
                let sep = if args.is_empty() {
                    ",".to_string()
                } else {
                    arg0.to_js_string()
                };
                Ok(Value::Str(
                    items
                        .borrow()
                        .iter()
                        .map(|v| match v {
                            Value::Undefined | Value::Null => String::new(),
                            other => other.to_js_string(),
                        })
                        .collect::<Vec<_>>()
                        .join(&sep),
                ))
            }
            "indexOf" | "includes" => {
                let found = items.borrow().iter().position(|v| v.strict_eq(&arg0));
                if method == "includes" {
                    Ok(Value::Bool(found.is_some()))
                } else {
                    Ok(Value::Num(found.map(|i| i as f64).unwrap_or(-1.0)))
                }
            }
            "slice" => {
                let items = items.borrow();
                let len = items.len() as i64;
                let norm = |v: &Value, default: i64| -> usize {
                    let n = v.to_number();
                    if n.is_nan() {
                        return default.max(0) as usize;
                    }
                    let n = n as i64;
                    if n < 0 {
                        (len + n).max(0) as usize
                    } else {
                        n.min(len) as usize
                    }
                };
                let start = norm(&arg0, 0);
                let end = args.get(1).map(|v| norm(v, len)).unwrap_or(len as usize);
                Ok(Value::arr(items[start.min(end)..end].to_vec()))
            }
            "concat" => {
                let mut out = items.borrow().clone();
                for arg in args {
                    match arg {
                        Value::Array(other) => out.extend(other.borrow().iter().cloned()),
                        other => out.push(other.clone()),
                    }
                }
                Ok(Value::arr(out))
            }
            "reverse" => {
                items.borrow_mut().reverse();
                Ok(Value::Array(items.clone()))
            }
            "sort" => {
                let mut snapshot = items.borrow().clone();
                if matches!(arg0, Value::Func(_) | Value::Native(_)) {
                    // Insertion sort with the JS comparator (arrays
                    // in pages are small; step budget bounds it).
                    for i in 1..snapshot.len() {
                        let mut j = i;
                        while j > 0 {
                            let cmp = interp.call_value(
                                &arg0,
                                Value::Undefined,
                                &[snapshot[j - 1].clone(), snapshot[j].clone()],
                            )?;
                            if cmp.to_number() > 0.0 {
                                snapshot.swap(j - 1, j);
                                j -= 1;
                            } else {
                                break;
                            }
                        }
                    }
                } else {
                    snapshot.sort_by(|a, b| a.to_js_string().cmp(&b.to_js_string()));
                }
                *items.borrow_mut() = snapshot;
                Ok(Value::Array(items.clone()))
            }
            "map" | "filter" | "forEach" | "find" | "findIndex" | "some" | "every" => {
                let snapshot = items.borrow().clone();
                let mut out = Vec::new();
                for (index, item) in snapshot.iter().enumerate() {
                    let result = interp.call_value(
                        &arg0,
                        Value::Undefined,
                        &[item.clone(), Value::Num(index as f64)],
                    )?;
                    match method.as_str() {
                        "map" => out.push(result),
                        "filter" => {
                            if result.truthy() {
                                out.push(item.clone());
                            }
                        }
                        "find" => {
                            if result.truthy() {
                                return Ok(item.clone());
                            }
                        }
                        "findIndex" => {
                            if result.truthy() {
                                return Ok(Value::Num(index as f64));
                            }
                        }
                        "some" => {
                            if result.truthy() {
                                return Ok(Value::Bool(true));
                            }
                        }
                        "every" => {
                            if !result.truthy() {
                                return Ok(Value::Bool(false));
                            }
                        }
                        _ => {}
                    }
                }
                Ok(match method.as_str() {
                    "map" | "filter" => Value::arr(out),
                    "find" => Value::Undefined,
                    "findIndex" => Value::Num(-1.0),
                    "some" => Value::Bool(false),
                    "every" => Value::Bool(true),
                    _ => Value::Undefined,
                })
            }
            "reduce" => {
                let snapshot = items.borrow().clone();
                let (mut acc, start) = if args.len() > 1 {
                    (args[1].clone(), 0)
                } else {
                    (snapshot.first().cloned().unwrap_or(Value::Undefined), 1)
                };
                for (index, item) in snapshot.iter().enumerate().skip(start) {
                    acc = interp.call_value(
                        &arg0,
                        Value::Undefined,
                        &[acc, item.clone(), Value::Num(index as f64)],
                    )?;
                }
                Ok(acc)
            }
            "flat" => {
                let mut out = Vec::new();
                for item in items.borrow().iter() {
                    match item {
                        Value::Array(inner) => out.extend(inner.borrow().iter().cloned()),
                        other => out.push(other.clone()),
                    }
                }
                Ok(Value::arr(out))
            }
            "fill" => {
                {
                    let mut borrowed = items.borrow_mut();
                    for slot in borrowed.iter_mut() {
                        *slot = arg0.clone();
                    }
                }
                Ok(Value::Array(items.clone()))
            }
            "splice" => {
                let mut items = items.borrow_mut();
                let start = (arg0.to_number().max(0.0) as usize).min(items.len());
                let count = args
                    .get(1)
                    .map(|v| v.to_number().max(0.0) as usize)
                    .unwrap_or(items.len() - start)
                    .min(items.len() - start);
                let removed: Vec<Value> = items.drain(start..start + count).collect();
                for (i, arg) in args.iter().skip(2).enumerate() {
                    items.insert(start + i, arg.clone());
                }
                Ok(Value::arr(removed))
            }
            "toString" => Ok(Value::Str(Value::Array(items.clone()).to_js_string())),
            _ => Ok(Value::Undefined),
        }
    })
}

fn string_prop(s: String, name: &str) -> Value {
    if name == "length" {
        return Value::Num(s.chars().count() as f64);
    }
    if let Ok(index) = name.parse::<usize>() {
        return s
            .chars()
            .nth(index)
            .map(|c| Value::Str(c.to_string()))
            .unwrap_or(Value::Undefined);
    }
    let method = name.to_string();
    Value::native(name, move |_interp, _t, args| {
        let chars: Vec<char> = s.chars().collect();
        let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Undefined);
        let num = |i: usize, default: i64| -> i64 {
            let n = arg(i).to_number();
            if n.is_nan() {
                default
            } else {
                n as i64
            }
        };
        let slice = |from: i64, to: i64| -> String {
            let len = chars.len() as i64;
            let from = if from < 0 {
                (len + from).max(0)
            } else {
                from.min(len)
            };
            let to = if to < 0 {
                (len + to).max(0)
            } else {
                to.min(len)
            };
            if to <= from {
                String::new()
            } else {
                chars[from as usize..to as usize].iter().collect()
            }
        };
        Ok(match method.as_str() {
            "charAt" => {
                let i = num(0, 0);
                Value::Str(
                    usize::try_from(i)
                        .ok()
                        .and_then(|i| chars.get(i))
                        .map(|c| c.to_string())
                        .unwrap_or_default(),
                )
            }
            "charCodeAt" => {
                let i = num(0, 0);
                Value::Num(
                    usize::try_from(i)
                        .ok()
                        .and_then(|i| chars.get(i))
                        .map(|c| *c as u32 as f64)
                        .unwrap_or(f64::NAN),
                )
            }
            "at" => {
                let i = num(0, 0);
                let index = if i < 0 { chars.len() as i64 + i } else { i };
                usize::try_from(index)
                    .ok()
                    .and_then(|i| chars.get(i))
                    .map(|c| Value::Str(c.to_string()))
                    .unwrap_or(Value::Undefined)
            }
            "indexOf" => Value::Num(
                s.find(&arg(0).to_js_string())
                    .map(|byte| s[..byte].chars().count() as f64)
                    .unwrap_or(-1.0),
            ),
            "lastIndexOf" => Value::Num(
                s.rfind(&arg(0).to_js_string())
                    .map(|byte| s[..byte].chars().count() as f64)
                    .unwrap_or(-1.0),
            ),
            "includes" => Value::Bool(s.contains(&arg(0).to_js_string())),
            "startsWith" => Value::Bool(s.starts_with(&arg(0).to_js_string())),
            "endsWith" => Value::Bool(s.ends_with(&arg(0).to_js_string())),
            "slice" => Value::Str(slice(num(0, 0), num(1, chars.len() as i64))),
            "substring" => {
                let a = num(0, 0).max(0);
                let b = num(1, chars.len() as i64).max(0);
                Value::Str(slice(a.min(b), a.max(b)))
            }
            "substr" => {
                let from = num(0, 0);
                let count = num(1, chars.len() as i64);
                Value::Str(slice(from, from + count))
            }
            "split" => {
                let sep = arg(0).to_js_string();
                if sep.is_empty() {
                    Value::arr(s.chars().map(|c| Value::Str(c.to_string())).collect())
                } else {
                    Value::arr(
                        s.split(&sep)
                            .map(|part| Value::Str(part.to_string()))
                            .collect(),
                    )
                }
            }
            "replace" => Value::Str(s.replacen(&arg(0).to_js_string(), &arg(1).to_js_string(), 1)),
            "replaceAll" => Value::Str(s.replace(&arg(0).to_js_string(), &arg(1).to_js_string())),
            "toUpperCase" => Value::Str(s.to_uppercase()),
            "toLowerCase" => Value::Str(s.to_lowercase()),
            "trim" => Value::Str(s.trim().to_string()),
            "trimStart" => Value::Str(s.trim_start().to_string()),
            "trimEnd" => Value::Str(s.trim_end().to_string()),
            "repeat" => {
                let count = num(0, 0).max(0) as usize;
                if s.len().saturating_mul(count) > MAX_STRING {
                    return Err(throw_error(
                        "RangeError",
                        "string exceeds the Crabby JS subset cap".into(),
                    ));
                }
                Value::Str(s.repeat(count))
            }
            "padStart" | "padEnd" => {
                let target = num(0, 0).max(0) as usize;
                let pad = {
                    let p = arg(1).to_js_string();
                    if p.is_empty() {
                        " ".to_string()
                    } else {
                        p
                    }
                };
                let current = chars.len();
                if current >= target {
                    Value::Str(s.clone())
                } else {
                    let fill: String = pad.chars().cycle().take(target - current).collect();
                    Value::Str(if method == "padStart" {
                        format!("{fill}{s}")
                    } else {
                        format!("{s}{fill}")
                    })
                }
            }
            "concat" => Value::Str(format!(
                "{s}{}",
                args.iter()
                    .map(|a| a.to_js_string())
                    .collect::<Vec<_>>()
                    .join("")
            )),
            "toString" | "valueOf" => Value::Str(s.clone()),
            _ => Value::Undefined,
        })
    })
}

// ---------------------------------------------------------- JSON

fn json_stringify(value: &Value, depth: usize) -> Option<String> {
    if depth > 64 {
        return None;
    }
    Some(match value {
        Value::Undefined | Value::Func(_) | Value::Native(_) => return None,
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Num(n) => {
            if n.is_finite() {
                format_js_number(*n)
            } else {
                "null".into()
            }
        }
        Value::Str(s) => json_escape(s),
        Value::Array(items) => {
            let parts: Vec<String> = items
                .borrow()
                .iter()
                .map(|v| json_stringify(v, depth + 1).unwrap_or_else(|| "null".into()))
                .collect();
            format!("[{}]", parts.join(","))
        }
        Value::Object(pairs) => {
            let parts: Vec<String> = pairs
                .borrow()
                .iter()
                .filter(|(k, _)| !k.starts_with("__crabby"))
                .filter_map(|(k, v)| {
                    json_stringify(v, depth + 1)
                        .map(|encoded| format!("{}:{encoded}", json_escape(k)))
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        _ => return None,
    })
}

fn json_escape(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_parse(text: &str) -> Result<Value, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut pos = 0usize;
    fn skip_ws(chars: &[char], pos: &mut usize) {
        while chars.get(*pos).is_some_and(|c| c.is_whitespace()) {
            *pos += 1;
        }
    }
    fn parse_value(chars: &[char], pos: &mut usize, depth: usize) -> Result<Value, String> {
        if depth > 128 {
            return Err("JSON nesting too deep".into());
        }
        skip_ws(chars, pos);
        match chars.get(*pos) {
            Some('{') => {
                *pos += 1;
                let mut pairs = Vec::new();
                skip_ws(chars, pos);
                if chars.get(*pos) == Some(&'}') {
                    *pos += 1;
                    return Ok(Value::obj(pairs));
                }
                loop {
                    let key = match parse_value(chars, pos, depth + 1)? {
                        Value::Str(s) => s,
                        _ => return Err("JSON object key is not a string".into()),
                    };
                    skip_ws(chars, pos);
                    if chars.get(*pos) != Some(&':') {
                        return Err("expected ':' in JSON object".into());
                    }
                    *pos += 1;
                    let value = parse_value(chars, pos, depth + 1)?;
                    pairs.push((key, value));
                    skip_ws(chars, pos);
                    match chars.get(*pos) {
                        Some(',') => *pos += 1,
                        Some('}') => {
                            *pos += 1;
                            break;
                        }
                        _ => return Err("expected ',' or '}' in JSON object".into()),
                    }
                }
                Ok(Value::obj(pairs))
            }
            Some('[') => {
                *pos += 1;
                let mut items = Vec::new();
                skip_ws(chars, pos);
                if chars.get(*pos) == Some(&']') {
                    *pos += 1;
                    return Ok(Value::arr(items));
                }
                loop {
                    items.push(parse_value(chars, pos, depth + 1)?);
                    skip_ws(chars, pos);
                    match chars.get(*pos) {
                        Some(',') => *pos += 1,
                        Some(']') => {
                            *pos += 1;
                            break;
                        }
                        _ => return Err("expected ',' or ']' in JSON array".into()),
                    }
                }
                Ok(Value::arr(items))
            }
            Some('"') => {
                *pos += 1;
                let mut out = String::new();
                loop {
                    let Some(&ch) = chars.get(*pos) else {
                        return Err("unterminated JSON string".into());
                    };
                    *pos += 1;
                    match ch {
                        '"' => break,
                        '\\' => out.push(read_escape(chars, pos)?),
                        c => out.push(c),
                    }
                }
                Ok(Value::Str(out))
            }
            Some(_) => {
                let start = *pos;
                while chars
                    .get(*pos)
                    .is_some_and(|c| !c.is_whitespace() && !matches!(c, ',' | ']' | '}'))
                {
                    *pos += 1;
                }
                let word: String = chars[start..*pos].iter().collect();
                match word.as_str() {
                    "true" => Ok(Value::Bool(true)),
                    "false" => Ok(Value::Bool(false)),
                    "null" => Ok(Value::Null),
                    _ => word
                        .parse::<f64>()
                        .map(Value::Num)
                        .map_err(|_| format!("bad JSON value {word}")),
                }
            }
            None => Err("unexpected end of JSON".into()),
        }
    }
    let value = parse_value(&chars, &mut pos, 0)?;
    skip_ws(&chars, &mut pos);
    if pos != chars.len() {
        return Err("trailing characters after JSON value".into());
    }
    Ok(value)
}

// ---------------------------------------------------------- globals

fn ctor_object(name: &str, props: Vec<(String, Value)>) -> Value {
    let mut pairs = vec![("__crabby_ctor".into(), Value::Str(name.into()))];
    pairs.extend(props);
    Value::obj(pairs)
}

impl<'d> Interp<'d> {
    fn install_globals(&mut self) {
        let g = &self.globals;
        let set = |name: &str, value: Value| g.declare(name, value);
        set("window", Value::Window);
        set("globalThis", Value::Window);
        set("document", Value::Document);
        set("location", Value::Location);
        set("undefined", Value::Undefined);
        set("NaN", Value::Num(f64::NAN));
        set("Infinity", Value::Num(f64::INFINITY));
        set("innerWidth", Value::Num(1280.0));
        set("innerHeight", Value::Num(800.0));
        set(
            "navigator",
            Value::obj(vec![
                (
                    "userAgent".into(),
                    Value::Str(
                        "Mozilla/5.0 (compatible; CrabbyBrowser/0.1; pure Rust JS subset)".into(),
                    ),
                ),
                ("language".into(), Value::Str("en".into())),
                ("platform".into(), Value::Str("Crabby".into())),
            ]),
        );
        set(
            "screen",
            Value::obj(vec![
                ("width".into(), Value::Num(1280.0)),
                ("height".into(), Value::Num(800.0)),
            ]),
        );
        set(
            "history",
            Value::obj(vec![
                (
                    "back".into(),
                    Value::native("back", |_i, _t, _a| Ok(Value::Undefined)),
                ),
                (
                    "forward".into(),
                    Value::native("forward", |_i, _t, _a| Ok(Value::Undefined)),
                ),
                ("length".into(), Value::Num(1.0)),
            ]),
        );

        let console_method = |level: &'static str| {
            Value::native(level, move |interp, _t, args| {
                let line = args
                    .iter()
                    .map(|a| a.to_js_string())
                    .collect::<Vec<_>>()
                    .join(" ");
                interp.console.push(format!("{level}: {line}"));
                Ok(Value::Undefined)
            })
        };
        set(
            "console",
            Value::obj(vec![
                ("log".into(), console_method("log")),
                ("info".into(), console_method("info")),
                ("warn".into(), console_method("warn")),
                ("error".into(), console_method("error")),
                ("debug".into(), console_method("debug")),
            ]),
        );

        let math_fn = |name: &'static str, f: fn(f64) -> f64| {
            (
                name.to_string(),
                Value::native(name, move |_i, _t, args| {
                    Ok(Value::Num(f(args
                        .first()
                        .map(|v| v.to_number())
                        .unwrap_or(f64::NAN))))
                }),
            )
        };
        set(
            "Math",
            Value::obj(vec![
                ("PI".into(), Value::Num(std::f64::consts::PI)),
                ("E".into(), Value::Num(std::f64::consts::E)),
                math_fn("floor", f64::floor),
                math_fn("ceil", f64::ceil),
                math_fn("round", f64::round),
                math_fn("abs", f64::abs),
                math_fn("sqrt", f64::sqrt),
                math_fn("trunc", f64::trunc),
                math_fn("sign", f64::signum),
                math_fn("log", f64::ln),
                math_fn("exp", f64::exp),
                (
                    "max".into(),
                    Value::native("max", |_i, _t, args| {
                        Ok(Value::Num(
                            args.iter()
                                .map(|a| a.to_number())
                                .fold(f64::NEG_INFINITY, f64::max),
                        ))
                    }),
                ),
                (
                    "min".into(),
                    Value::native("min", |_i, _t, args| {
                        Ok(Value::Num(
                            args.iter()
                                .map(|a| a.to_number())
                                .fold(f64::INFINITY, f64::min),
                        ))
                    }),
                ),
                (
                    "pow".into(),
                    Value::native("pow", |_i, _t, args| {
                        Ok(Value::Num(
                            args.first()
                                .map(|v| v.to_number())
                                .unwrap_or(f64::NAN)
                                .powf(args.get(1).map(|v| v.to_number()).unwrap_or(f64::NAN)),
                        ))
                    }),
                ),
                (
                    "random".into(),
                    Value::native("random", |interp, _t, _a| {
                        // xorshift64*: deterministic per page load
                        // (labeled subset choice, no entropy claim).
                        let mut x = interp.rng_state;
                        x ^= x >> 12;
                        x ^= x << 25;
                        x ^= x >> 27;
                        interp.rng_state = x;
                        let bits = x.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11;
                        Ok(Value::Num(bits as f64 / (1u64 << 53) as f64))
                    }),
                ),
            ]),
        );

        set(
            "JSON",
            Value::obj(vec![
                (
                    "stringify".into(),
                    Value::native("stringify", |_i, _t, args| {
                        Ok(args
                            .first()
                            .and_then(|v| json_stringify(v, 0))
                            .map(Value::Str)
                            .unwrap_or(Value::Undefined))
                    }),
                ),
                (
                    "parse".into(),
                    Value::native("parse", |_i, _t, args| {
                        let text = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                        json_parse(&text).map_err(|e| throw_error("SyntaxError", e))
                    }),
                ),
            ]),
        );

        set(
            "String",
            ctor_object(
                "String",
                vec![(
                    "fromCharCode".into(),
                    Value::native("fromCharCode", |_i, _t, args| {
                        Ok(Value::Str(
                            args.iter()
                                .filter_map(|a| char::from_u32(a.to_number() as u32))
                                .collect(),
                        ))
                    }),
                )],
            ),
        );
        set(
            "Number",
            ctor_object(
                "Number",
                vec![
                    (
                        "MAX_SAFE_INTEGER".into(),
                        Value::Num(9_007_199_254_740_991.0),
                    ),
                    (
                        "isInteger".into(),
                        Value::native("isInteger", |_i, _t, args| {
                            Ok(Value::Bool(matches!(
                                args.first(),
                                Some(Value::Num(n)) if n.fract() == 0.0 && n.is_finite()
                            )))
                        }),
                    ),
                    (
                        "isNaN".into(),
                        Value::native("isNaN", |_i, _t, args| {
                            Ok(Value::Bool(matches!(
                                args.first(),
                                Some(Value::Num(n)) if n.is_nan()
                            )))
                        }),
                    ),
                ],
            ),
        );
        set("Boolean", ctor_object("Boolean", Vec::new()));
        set(
            "Array",
            ctor_object(
                "Array",
                vec![
                    (
                        "isArray".into(),
                        Value::native("isArray", |_i, _t, args| {
                            Ok(Value::Bool(matches!(args.first(), Some(Value::Array(_)))))
                        }),
                    ),
                    (
                        "from".into(),
                        Value::native("from", |_i, _t, args| {
                            Ok(match args.first() {
                                Some(Value::Array(items)) => Value::arr(items.borrow().clone()),
                                Some(Value::Str(s)) => Value::arr(
                                    s.chars().map(|c| Value::Str(c.to_string())).collect(),
                                ),
                                _ => Value::arr(Vec::new()),
                            })
                        }),
                    ),
                ],
            ),
        );
        set(
            "Object",
            ctor_object(
                "Object",
                vec![
                    (
                        "keys".into(),
                        Value::native("keys", |_i, _t, args| {
                            Ok(Value::arr(
                                object_keys(args.first())
                                    .into_iter()
                                    .map(Value::Str)
                                    .collect(),
                            ))
                        }),
                    ),
                    (
                        "values".into(),
                        Value::native("values", |_i, _t, args| {
                            Ok(Value::arr(object_values(args.first())))
                        }),
                    ),
                    (
                        "entries".into(),
                        Value::native("entries", |_i, _t, args| {
                            let keys = object_keys(args.first());
                            let values = object_values(args.first());
                            Ok(Value::arr(
                                keys.into_iter()
                                    .zip(values)
                                    .map(|(k, v)| Value::arr(vec![Value::Str(k), v]))
                                    .collect(),
                            ))
                        }),
                    ),
                    (
                        "assign".into(),
                        Value::native("assign", |_i, _t, args| {
                            let target = args.first().cloned().unwrap_or(Value::Undefined);
                            if let Value::Object(pairs) = &target {
                                for source in &args[1.min(args.len())..] {
                                    if let Value::Object(source_pairs) = source {
                                        for (k, v) in source_pairs.borrow().iter() {
                                            let mut pairs = pairs.borrow_mut();
                                            if let Some(slot) =
                                                pairs.iter_mut().find(|(name, _)| name == k)
                                            {
                                                slot.1 = v.clone();
                                            } else {
                                                pairs.push((k.clone(), v.clone()));
                                            }
                                        }
                                    }
                                }
                            }
                            Ok(target)
                        }),
                    ),
                ],
            ),
        );
        set(
            "Promise",
            ctor_object(
                "Promise",
                vec![
                    (
                        "resolve".into(),
                        Value::native("resolve", |_i, _t, args| {
                            Ok(resolved_promise(
                                args.first().cloned().unwrap_or(Value::Undefined),
                            ))
                        }),
                    ),
                    (
                        "reject".into(),
                        Value::native("reject", |_i, _t, args| {
                            Ok(rejected_promise(
                                args.first().cloned().unwrap_or(Value::Undefined),
                            ))
                        }),
                    ),
                    (
                        "all".into(),
                        Value::native("all", |_i, _t, args| {
                            // Subset: resolves when every input is
                            // already settled (fetch is synchronous
                            // here, so this covers the common case);
                            // pending inputs leave it pending.
                            let items = match args.first() {
                                Some(Value::Array(items)) => items.borrow().clone(),
                                _ => Vec::new(),
                            };
                            let mut values = Vec::new();
                            for item in items {
                                match item {
                                    Value::Promise(state) => match &state.borrow().settled {
                                        Some(Ok(value)) => values.push(value.clone()),
                                        Some(Err(err)) => return Ok(rejected_promise(err.clone())),
                                        None => {
                                            return Ok(Value::Promise(Rc::new(RefCell::new(
                                                PromiseState {
                                                    settled: None,
                                                    waiters: Vec::new(),
                                                },
                                            ))))
                                        }
                                    },
                                    other => values.push(other),
                                }
                            }
                            Ok(resolved_promise(Value::arr(values)))
                        }),
                    ),
                ],
            ),
        );
        for name in [
            "Error",
            "TypeError",
            "RangeError",
            "ReferenceError",
            "SyntaxError",
        ] {
            set(name, ctor_object(name, Vec::new()));
        }
        set("Date", ctor_object("Date", Vec::new()));
        set("RegExp", ctor_object("RegExp", Vec::new()));

        set(
            "parseInt",
            Value::native("parseInt", |_i, _t, args| {
                let text = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                let radix = args.get(1).map(|v| v.to_number() as u32).unwrap_or(10);
                Ok(Value::Num(parse_int_js(&text, radix)))
            }),
        );
        set(
            "parseFloat",
            Value::native("parseFloat", |_i, _t, args| {
                let text = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                Ok(Value::Num(parse_float_js(&text)))
            }),
        );
        set(
            "isNaN",
            Value::native("isNaN", |_i, _t, args| {
                Ok(Value::Bool(
                    args.first().map(|v| v.to_number().is_nan()).unwrap_or(true),
                ))
            }),
        );
        set(
            "isFinite",
            Value::native("isFinite", |_i, _t, args| {
                Ok(Value::Bool(
                    args.first()
                        .map(|v| v.to_number().is_finite())
                        .unwrap_or(false),
                ))
            }),
        );
        set(
            "encodeURIComponent",
            Value::native("encodeURIComponent", |_i, _t, args| {
                let text = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                Ok(Value::Str(percent_encode(&text)))
            }),
        );
        set(
            "decodeURIComponent",
            Value::native("decodeURIComponent", |_i, _t, args| {
                let text = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                Ok(Value::Str(
                    String::from_utf8_lossy(&crate::engine::percent_decode_bytes(&text))
                        .into_owned(),
                ))
            }),
        );
        set(
            "alert",
            Value::native("alert", |interp, _t, args| {
                interp
                    .alerts
                    .push(args.first().map(|v| v.to_js_string()).unwrap_or_default());
                Ok(Value::Undefined)
            }),
        );
        for timer_name in ["setTimeout", "setInterval", "requestAnimationFrame"] {
            set(
                timer_name,
                Value::native(timer_name, |interp, _t, args| {
                    if let Some(callback) = args.first() {
                        if matches!(callback, Value::Func(_) | Value::Native(_)) {
                            interp.timers.push(callback.clone());
                        }
                    }
                    Ok(Value::Num(interp.timers.len() as f64))
                }),
            );
        }
        set(
            "clearTimeout",
            Value::native("clearTimeout", |_i, _t, _a| Ok(Value::Undefined)),
        );
        set(
            "addEventListener",
            Value::native("addEventListener", |interp, _t, args| {
                if let (Some(event), Some(handler)) = (args.first(), args.get(1)) {
                    interp
                        .listeners
                        .push((None, event.to_js_string(), handler.clone()));
                }
                Ok(Value::Undefined)
            }),
        );
        set(
            "fetch",
            Value::native("fetch", |interp, _t, args| {
                // Synchronous fetch (labeled): the engine fetch is
                // blocking, so the promise is already settled.
                let raw = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                let url =
                    resolve_url(&interp.doc.base_url.clone(), &raw).unwrap_or_else(|| raw.clone());
                match fetch_subresource_from(&url, &interp.doc.source_url.clone()) {
                    Ok(fetched) => {
                        let body = fetched.body.clone();
                        let body_json = fetched.body.clone();
                        Ok(resolved_promise(Value::obj(vec![
                            (
                                "ok".into(),
                                Value::Bool((200..300).contains(&fetched.status)),
                            ),
                            ("status".into(), Value::Num(fetched.status as f64)),
                            ("url".into(), Value::Str(fetched.final_url.clone())),
                            (
                                "text".into(),
                                Value::native("text", move |_i, _t, _a| {
                                    Ok(resolved_promise(Value::Str(body.clone())))
                                }),
                            ),
                            (
                                "json".into(),
                                Value::native("json", move |_i, _t, _a| {
                                    Ok(match json_parse(&body_json) {
                                        Ok(value) => resolved_promise(value),
                                        Err(e) => rejected_promise(Value::obj(vec![
                                            ("name".into(), Value::Str("SyntaxError".into())),
                                            ("message".into(), Value::Str(e)),
                                        ])),
                                    })
                                }),
                            ),
                        ])))
                    }
                    Err(e) => Ok(rejected_promise(Value::obj(vec![
                        ("name".into(), Value::Str("TypeError".into())),
                        ("message".into(), Value::Str(e.to_string())),
                    ]))),
                }
            }),
        );

        // In-memory storage (not persisted across loads; labeled).
        let storage: Rc<RefCell<HashMap<String, String>>> = Rc::new(RefCell::new(HashMap::new()));
        let make_storage = |storage: Rc<RefCell<HashMap<String, String>>>| {
            let get_store = storage.clone();
            let set_store = storage.clone();
            let remove_store = storage.clone();
            Value::obj(vec![
                (
                    "getItem".into(),
                    Value::native("getItem", move |_i, _t, args| {
                        let key = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                        Ok(get_store
                            .borrow()
                            .get(&key)
                            .map(|v| Value::Str(v.clone()))
                            .unwrap_or(Value::Null))
                    }),
                ),
                (
                    "setItem".into(),
                    Value::native("setItem", move |_i, _t, args| {
                        let key = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                        let value = args.get(1).map(|v| v.to_js_string()).unwrap_or_default();
                        set_store.borrow_mut().insert(key, value);
                        Ok(Value::Undefined)
                    }),
                ),
                (
                    "removeItem".into(),
                    Value::native("removeItem", move |_i, _t, args| {
                        let key = args.first().map(|v| v.to_js_string()).unwrap_or_default();
                        remove_store.borrow_mut().remove(&key);
                        Ok(Value::Undefined)
                    }),
                ),
            ])
        };
        set("localStorage", make_storage(storage.clone()));
        set("sessionStorage", make_storage(storage));
    }
}

fn object_keys(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Object(pairs)) => pairs
            .borrow()
            .iter()
            .map(|(k, _)| k.clone())
            .filter(|k| !k.starts_with("__crabby"))
            .collect(),
        Some(Value::Array(items)) => (0..items.borrow().len()).map(|i| i.to_string()).collect(),
        _ => Vec::new(),
    }
}

fn object_values(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Object(pairs)) => pairs
            .borrow()
            .iter()
            .filter(|(k, _)| !k.starts_with("__crabby"))
            .map(|(_, v)| v.clone())
            .collect(),
        Some(Value::Array(items)) => items.borrow().clone(),
        _ => Vec::new(),
    }
}

fn parse_int_js(text: &str, radix: u32) -> f64 {
    let text = text.trim_start();
    let (sign, rest) = match text.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, text.strip_prefix('+').unwrap_or(text)),
    };
    let (radix, rest) = if radix == 0 {
        if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            (16, hex)
        } else {
            (10, rest)
        }
    } else {
        (radix, rest)
    };
    let digits: String = rest.chars().take_while(|c| c.is_digit(radix)).collect();
    if digits.is_empty() {
        return f64::NAN;
    }
    i64::from_str_radix(&digits, radix)
        .map(|v| sign * v as f64)
        .unwrap_or(f64::NAN)
}

fn parse_float_js(text: &str) -> f64 {
    let text = text.trim_start();
    let mut end = 0;
    for (i, ch) in text.char_indices() {
        if ch.is_ascii_digit() || matches!(ch, '.' | 'e' | 'E' | '+' | '-') {
            end = i + ch.len_utf8();
        } else {
            break;
        }
    }
    text[..end].parse::<f64>().unwrap_or(f64::NAN)
}

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------- script runner

#[derive(Clone, Debug, Default)]
pub struct ScriptReport {
    pub ran: usize,
    pub failed: usize,
    /// Scripts skipped with a label (module, non-JS type, over caps).
    pub skipped: usize,
    pub console: Vec<String>,
    pub errors: Vec<String>,
    pub alerts: usize,
    pub listeners: usize,
    /// `location.href = ...` target, if a script asked to navigate.
    /// The shell decides whether to follow it.
    pub navigation: Option<String>,
}

impl ScriptReport {
    pub fn banner_note(&self) -> Option<String> {
        if self.ran == 0 && self.failed == 0 && self.skipped == 0 {
            return None;
        }
        let mut note = format!("{} script(s) ran in the Crabby JS subset", self.ran);
        if self.failed > 0 {
            note.push_str(&format!(", {} failed", self.failed));
            if let Some(first) = self.errors.first() {
                note.push_str(&format!(" (first: {})", collapse_ws(first)));
            }
        }
        if self.skipped > 0 {
            note.push_str(&format!(
                ", {} skipped (module/non-JS/over cap)",
                self.skipped
            ));
        }
        if self.alerts > 0 {
            note.push_str(&format!("; {} alert(s) recorded, not shown", self.alerts));
        }
        Some(note)
    }
}

struct ScriptTag {
    src: Option<String>,
    code: String,
    type_attr: String,
}

fn collect_scripts(el: &Element, out: &mut Vec<ScriptTag>) {
    if el.tag == "script" {
        out.push(ScriptTag {
            src: el.attr("src").map(|s| s.to_string()),
            code: el.text_content(),
            type_attr: el.attr("type").unwrap_or("").trim().to_ascii_lowercase(),
        });
    }
    for child in &el.children {
        if let Node::Element(child) = child {
            collect_scripts(child, out);
        }
    }
}

/// Run every script in the document (inline + external `src=`,
/// document order, shared globals), fire load events, drain
/// timers/microtasks, and refresh the document's notes/title/
/// stylesheets to reflect what scripts changed.
pub fn run_document_scripts(doc: &mut Document) -> ScriptReport {
    let mut scripts = Vec::new();
    collect_scripts(&doc.root.clone(), &mut scripts);
    let mut report = ScriptReport::default();
    if scripts.is_empty() {
        return report;
    }
    let style_count_before = doc.root.count_tag("style");
    let mut interp = Interp::new(doc);
    for script in scripts {
        if report.ran + report.failed >= MAX_SCRIPTS {
            report.skipped += 1;
            continue;
        }
        match script.type_attr.as_str() {
            ""
            | "text/javascript"
            | "application/javascript"
            | "text/ecmascript"
            | "application/ecmascript" => {}
            _ => {
                report.skipped += 1;
                continue;
            }
        }
        let code = match &script.src {
            Some(src) => {
                let Some(url) = resolve_url(&interp.doc.base_url.clone(), src) else {
                    report.failed += 1;
                    report
                        .errors
                        .push(format!("script src {src} is not a loadable URL"));
                    continue;
                };
                match fetch_subresource_from(&url, &interp.doc.source_url.clone()) {
                    Ok(fetched) if fetched.body.len() <= MAX_SCRIPT_BYTES => fetched.body,
                    Ok(_) => {
                        report.skipped += 1;
                        continue;
                    }
                    Err(e) => {
                        report.failed += 1;
                        report.errors.push(format!("script {url}: {e}"));
                        continue;
                    }
                }
            }
            None => script.code.clone(),
        };
        if code.len() > MAX_SCRIPT_BYTES {
            report.skipped += 1;
            continue;
        }
        if code.trim().is_empty() {
            continue;
        }
        match interp.run_source(&code) {
            Ok(()) => report.ran += 1,
            Err(error) => {
                report.failed += 1;
                report.errors.push(error);
            }
        }
    }
    let load_errors = interp.finish_load();
    report.errors.extend(load_errors);
    report.console = interp.console.clone();
    report.alerts = interp.alerts.len();
    report.listeners = interp.listener_count();
    report.navigation = interp.navigation.clone();
    drop(interp);

    // Reflect script effects: title element, new <style> blocks,
    // image count, and an honest banner note replacing the
    // parse-time "scripts not run" note.
    if let Some(title_el) = doc.root.find_first("title") {
        let title = collapse_ws(&title_el.text_content());
        if !title.is_empty() {
            doc.title = title;
        }
    }
    let style_count_after = doc.root.count_tag("style");
    if style_count_after > style_count_before {
        let mut sheets = Vec::new();
        crate::engine::collect_styles(&doc.root, &mut sheets);
        doc.stylesheets
            .extend(sheets.into_iter().skip(style_count_before));
    }
    doc.image_count = doc.root.count_tag("img");
    doc.notes.retain(|note| !note.contains("script(s)"));
    if let Some(note) = report.banner_note() {
        doc.notes.insert(0, note);
    }
    report
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn run(html: &str) -> (Document, ScriptReport) {
        let mut doc = parse_html(html, "https://example.com/page.html");
        let report = run_document_scripts(&mut doc);
        (doc, report)
    }

    fn page(script: &str) -> String {
        format!(
            "<html><head><title>T</title></head><body>\
             <h1 id=\"h\">before</h1><p class=\"note\">n</p>\
             <ul id=\"list\"></ul><script>{script}</script></body></html>"
        )
    }

    #[test]
    fn language_subset_core() {
        let (doc, report) = run(&page(
            r#"
            var total = 0;
            for (let i = 1; i <= 5; i++) { total += i; }
            function makeAdder(n) { return function (x) { return x + n; }; }
            const add10 = makeAdder(10);
            const items = [3, 1, 2].sort((a, b) => a - b).map(x => x * 2);
            let label = `sum=${total} add=${add10(5)} items=${items.join("/")}`;
            if (total === 15 && items[2] === 6) { label += " ok"; }
            document.getElementById("h").textContent = label;
            console.log("label is", label);
            "#,
        ));
        assert_eq!(report.ran, 1, "{:?}", report.errors);
        assert_eq!(report.failed, 0);
        assert!(doc.plain_text().contains("sum=15 add=15 items=2/4/6 ok"));
        assert!(report.console[0].contains("label is sum=15"));
    }

    #[test]
    fn dom_mutation_create_append_class_style() {
        let (doc, report) = run(&page(
            r##"
            const list = document.querySelector("#list");
            ["one", "two"].forEach(function (word) {
              const li = document.createElement("li");
              li.textContent = word;
              list.appendChild(li);
            });
            const note = document.querySelector(".note");
            note.classList.add("ready");
            note.style.color = "green";
            note.setAttribute("data-seen", "yes");
            document.title = "Changed Title";
            "##,
        ));
        assert_eq!(report.failed, 0, "{:?}", report.errors);
        assert_eq!(doc.title, "Changed Title");
        let text = doc.plain_text();
        assert!(text.contains("one") && text.contains("two"), "{text}");
        let layout =
            crate::engine::layout_document(&doc, 900.0, 1.0, &crate::engine::approx_measure);
        assert!(layout.text_runs().join(" ").contains("one"));
        assert!(doc.notes[0].contains("1 script(s) ran"), "{:?}", doc.notes);
    }

    #[test]
    fn errors_do_not_stop_later_scripts() {
        let html = "<body><p id=\"x\">a</p>\
            <script>trackEverything();</script>\
            <script>document.getElementById('x').textContent = 'recovered';</script></body>";
        let (doc, report) = run(html);
        assert_eq!(report.ran, 1);
        assert_eq!(report.failed, 1);
        assert!(report.errors[0].contains("trackEverything is not defined"));
        assert!(doc.plain_text().contains("recovered"));
        assert!(doc.notes[0].contains("1 failed"), "{:?}", doc.notes);
    }

    #[test]
    fn try_catch_objects_json_and_coercion() {
        let (doc, report) = run(&page(
            r#"
            let out = "";
            try { throw new Error("boom"); } catch (e) { out += e.message; }
            const data = JSON.parse('{"n": 41, "list": [1, 2]}');
            data.n += 1;
            out += " " + JSON.stringify(data);
            out += " " + ("5" + 1) + " " + ("5" - 1) + " " + (null == undefined);
            out += " " + typeof missingThing + " " + Object.keys(data).join(",");
            document.getElementById("h").textContent = out;
            "#,
        ));
        assert_eq!(report.failed, 0, "{:?}", report.errors);
        let text = doc.plain_text();
        assert!(
            text.contains("boom {\"n\":42,\"list\":[1,2]} 51 4 true undefined n,list"),
            "{text}"
        );
    }

    #[test]
    fn timers_promises_and_domcontentloaded() {
        let (doc, report) = run(&page(
            r#"
            const order = [];
            document.addEventListener("DOMContentLoaded", function () {
              order.push("dom");
            });
            setTimeout(function () { order.push("timer"); render(); }, 10);
            Promise.resolve(7).then(function (v) { order.push("promise" + v); });
            function render() {
              document.getElementById("h").textContent = order.join(",");
            }
            "#,
        ));
        assert_eq!(report.failed, 0, "{:?}", report.errors);
        assert!(
            doc.plain_text().contains("dom,promise7,timer"),
            "{}",
            doc.plain_text()
        );
    }

    #[test]
    fn inner_html_and_document_write() {
        let (doc, report) = run(&page(
            r#"
            document.getElementById("list").innerHTML = "<li>alpha</li><li>beta</li>";
            document.write("<p>written later</p>");
            "#,
        ));
        assert_eq!(report.failed, 0, "{:?}", report.errors);
        let text = doc.plain_text();
        assert!(
            text.contains("alpha") && text.contains("written later"),
            "{text}"
        );
    }

    #[test]
    fn module_and_non_js_scripts_are_skipped_labeled() {
        let html = "<body><p>x</p>\
            <script type=\"module\">import x from 'y';</script>\
            <script type=\"application/json\">{\"a\":1}</script></body>";
        let (_doc, report) = run(html);
        assert_eq!(report.ran, 0);
        assert_eq!(report.skipped, 2);
    }

    #[test]
    fn step_budget_stops_infinite_loop() {
        let (_doc, report) = run(&page("while (true) { }"));
        assert_eq!(report.failed, 1);
        assert!(
            report.errors[0].contains("step budget"),
            "{:?}",
            report.errors
        );
    }

    #[test]
    fn js_fixture_page_renders_via_script() {
        let html = include_str!("../tests/fixtures/js.html");
        let (doc, report) = run(html);
        assert_eq!(report.failed, 0, "{:?}", report.errors);
        assert_eq!(report.ran, 1);
        assert_eq!(doc.title, "Crabby JS Subset Demo (script ran)");
        let text = doc.plain_text();
        assert!(text.contains("Hello from the Crabby JS subset"), "{text}");
        assert!(text.contains("6. DOMContentLoaded handlers"), "{text}");
        assert!(!text.contains("has not run yet"), "{text}");
    }
}
