//! Expression engine: tokenizer + recursive-descent parser +
//! evaluator for calculator expressions.
//!
//! Grammar (loosest to tightest):
//!   expr    := term (('+' | '-') term)*
//!   term    := unary (('*' | '/' | 'mod' | '%' | implicit) unary)*
//!   unary   := ('-' | '+') unary | power
//!   power   := postfix ('^' unary)?          // right-associative
//!   postfix := primary ('!' | '%')*         // factorial, percent
//!   primary := number | constant | func '(' expr ')' | '(' expr ')'
//!            | multifunc '(' expr (',' expr)* ')'
//!
//! Multi-argument functions: `min`/`max`/`gcd`/`lcm`/`hypot`/
//! `sum`/`mean`/`avg`/`product`/`median` (variadic),
//! `ncr`/`npr`/`atan2`/`logb`/`nthroot`/`pow` (exactly two) and
//! `clamp` (exactly three), `powmod` (exactly three) and
//! `modinv` (exactly two). Single-argument functions include
//! number theory (`isprime`/`nextprime`/`prevprime`, plus
//! `totient`/`mobius`/`divcount`/`divsum` by exact Pollard-rho
//! factorisation, `fib`, and Lehmer `primepi` capped at 1e9;
//! all exact for integer arguments in the exactly-representable
//! f64 range, refusing past it rather than rounding)
//! and
//! reciprocal trig/hyperbolic (`sec`/`csc`/`cot`, `sech`/`csch`/
//! `coth`) and their inverses, `log10`, `exp2`, `expm1`, `log1p`,
//! and angle conversion `deg` (radians to degrees) / `rad`
//! (degrees to radians), independent of the angle mode.
//! Constants: `pi`, `e`, `tau`, `phi`, `egamma` (Euler-Mascheroni),
//! `catalan`, `apery` (zeta(3)). Leap-6 functions: special
//! functions `digamma`/`psi`, `trigamma`, `lambertw`,
//! `besselj0`/`besselj1`/`besseli0`/`besseli1`, `zeta`, `dilog`,
//! `harmonic` (H_n), two/three-argument `beta`, `ibeta` (regularized
//! incomplete beta), `gammainc` (regularized lower incomplete
//! gamma P), `roundto`, `pctchange`, `lerp`, and variadic
//! statistics `variance`/`var`/`stdev`/`sd` (population), `mode`
//! (smallest mode), `range`, `geomean`, `harmmean`, `rms`.
//! Inside a multi-argument call a comma is the argument separator, so thousands grouping is not recognised
//! there (`min(1,234)` is the smaller of 1 and 234; write
//! `min(1234, 5)` for a grouped value). Everywhere else commas
//! keep grouping thousands (`1,234+1`, `sqrt(1,234)`).
//!
//! `%` is percent when it is not followed by an operand start
//! (`50%` = 0.5, `200+10%` = 200.1) and modulo when it is
//! (`10%3` = 1). The `mod` keyword is always modulo. Implicit
//! multiplication works before `(` and constants/functions
//! (`2pi`, `3(1+2)`, `2sin(30)`).
//!
//! Trig functions honour the angle mode; inverse trig returns in
//! the angle mode. All domain errors are typed, never NaN leaks:
//! a non-finite or NaN result is an error, not a display value,
//! including intermediate overflow (`min(10^400, 5)` is Overflow,
//! not 5) and out-of-range literals (`1e400`).

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AngleMode {
    Deg,
    Rad,
}

impl AngleMode {
    pub fn label(self) -> &'static str {
        match self {
            AngleMode::Deg => "DEG",
            AngleMode::Rad => "RAD",
        }
    }
    pub fn toggled(self) -> Self {
        match self {
            AngleMode::Deg => AngleMode::Rad,
            AngleMode::Rad => AngleMode::Deg,
        }
    }
    fn to_rad(self, v: f64) -> f64 {
        match self {
            AngleMode::Deg => v * std::f64::consts::PI / 180.0,
            AngleMode::Rad => v,
        }
    }
    fn from_rad(self, v: f64) -> f64 {
        match self {
            AngleMode::Deg => v * 180.0 / std::f64::consts::PI,
            AngleMode::Rad => v,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CalcError {
    Empty,
    UnexpectedChar(char, usize),
    UnexpectedEnd,
    UnbalancedParen,
    UnknownName(String),
    WrongArity(String),
    DivideByZero,
    Domain(String),
    Overflow,
}

impl fmt::Display for CalcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CalcError::Empty => write!(f, "empty expression"),
            CalcError::UnexpectedChar(c, at) => {
                write!(f, "unexpected character {c:?} at position {at}")
            }
            CalcError::UnexpectedEnd => write!(f, "expression ends unexpectedly"),
            CalcError::UnbalancedParen => write!(f, "unbalanced parenthesis"),
            CalcError::UnknownName(n) => write!(f, "unknown name {n:?}"),
            CalcError::WrongArity(what) => write!(f, "wrong number of arguments: {what}"),
            CalcError::DivideByZero => write!(f, "division by zero"),
            CalcError::Domain(what) => write!(f, "domain error: {what}"),
            CalcError::Overflow => write!(f, "result out of range"),
        }
    }
}

impl std::error::Error for CalcError {}

/// Every intermediate value must stay finite: overflow is a
/// typed error at the operation that produces it, so it cannot
/// be laundered back into range by an enclosing call.
fn checked(v: f64) -> Result<f64, CalcError> {
    if v.is_nan() {
        Err(CalcError::Domain("result is not a real number".into()))
    } else if v.is_infinite() {
        Err(CalcError::Overflow)
    } else {
        Ok(v)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    Bang,
    Comma,
    LParen,
    RParen,
}

fn tokenize(input: &str, allow_x: bool) -> Result<Vec<Tok>, CalcError> {
    let chars: Vec<char> = input.chars().collect();
    let mut toks: Vec<Tok> = Vec::new();
    // One entry per open parenthesis: true when it opens a
    // multi-argument call, where commas separate arguments
    // instead of grouping thousands inside a number.
    let mut paren_multi: Vec<bool> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' | '\n' => i += 1,
            ',' => {
                toks.push(Tok::Comma);
                i += 1;
            }
            '+' => {
                toks.push(Tok::Plus);
                i += 1;
            }
            '-' | '−' => {
                toks.push(Tok::Minus);
                i += 1;
            }
            '*' | '×' | 'x'
                if c != 'x'
                    || (!allow_x
                        && !matches!(chars.get(i + 1), Some(d) if d.is_ascii_alphabetic())) =>
            {
                // 'x' alone is multiply; 'exp' etc. lex as identifiers.
                if c == 'x'
                    && matches!(chars.get(i.wrapping_sub(1)), Some(d) if d.is_ascii_alphabetic())
                {
                    // part of an identifier handled below; unreachable in practice
                }
                toks.push(Tok::Star);
                i += 1;
            }
            '/' | '÷' => {
                toks.push(Tok::Slash);
                i += 1;
            }
            '%' => {
                toks.push(Tok::Percent);
                i += 1;
            }
            '^' => {
                toks.push(Tok::Caret);
                i += 1;
            }
            '!' => {
                toks.push(Tok::Bang);
                i += 1;
            }
            '(' => {
                let multi = matches!(
                    toks.last(),
                    Some(Tok::Ident(name)) if is_multi_arg_function(name)
                );
                paren_multi.push(multi);
                toks.push(Tok::LParen);
                i += 1;
            }
            ')' => {
                paren_multi.pop();
                toks.push(Tok::RParen);
                i += 1;
            }
            'π' => {
                toks.push(Tok::Ident("pi".into()));
                i += 1;
            }
            '√' => {
                toks.push(Tok::Ident("sqrt".into()));
                i += 1;
            }
            _ if c.is_ascii_digit() || c == '.' => {
                let start = i;
                let mut seen_dot = false;
                while i < chars.len() {
                    let d = chars[i];
                    if d.is_ascii_digit() {
                        i += 1;
                    } else if d == ','
                        && paren_multi.last() != Some(&true)
                        && matches!(chars.get(i + 1), Some(n) if n.is_ascii_digit())
                        && !seen_dot
                    {
                        i += 1; // thousands separator inside the number
                    } else if d == '.' && !seen_dot {
                        seen_dot = true;
                        i += 1;
                    } else if (d == 'e' || d == 'E')
                        && matches!(chars.get(i + 1), Some(n) if n.is_ascii_digit() || *n == '+' || *n == '-')
                        && i > start
                    {
                        // Scientific notation; only when digits follow.
                        let mut j = i + 1;
                        if matches!(chars.get(j), Some('+') | Some('-')) {
                            j += 1;
                        }
                        if matches!(chars.get(j), Some(n) if n.is_ascii_digit()) {
                            i = j;
                            while i < chars.len() && chars[i].is_ascii_digit() {
                                i += 1;
                            }
                        }
                        break;
                    } else {
                        break;
                    }
                }
                let text: String = chars[start..i].iter().filter(|c| **c != ',').collect();
                let value: f64 = text
                    .parse()
                    .map_err(|_| CalcError::UnexpectedChar(c, start))?;
                if !value.is_finite() {
                    return Err(CalcError::Overflow);
                }
                toks.push(Tok::Num(value));
            }
            _ if c.is_ascii_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let name: String = chars[start..i]
                    .iter()
                    .collect::<String>()
                    .to_ascii_lowercase();
                toks.push(Tok::Ident(name));
            }
            _ => return Err(CalcError::UnexpectedChar(c, i)),
        }
    }
    Ok(toks)
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    mode: AngleMode,
    /// Value of the variable `x` (graphing); None in normal use.
    var_x: Option<f64>,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn peek2(&self) -> Option<&Tok> {
        self.toks.get(self.pos + 1)
    }
    fn bump(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn expr(&mut self) -> Result<f64, CalcError> {
        let mut v = self.term()?;
        loop {
            match self.peek() {
                Some(Tok::Plus) => {
                    self.bump();
                    v = checked(v + self.term()?)?;
                }
                Some(Tok::Minus) => {
                    self.bump();
                    v = checked(v - self.term()?)?;
                }
                _ => return Ok(v),
            }
        }
    }

    fn term(&mut self) -> Result<f64, CalcError> {
        let mut v = self.unary()?;
        loop {
            match self.peek() {
                Some(Tok::Star) => {
                    self.bump();
                    v = checked(v * self.unary()?)?;
                }
                Some(Tok::Slash) => {
                    self.bump();
                    let d = self.unary()?;
                    if d == 0.0 {
                        return Err(CalcError::DivideByZero);
                    }
                    v = checked(v / d)?;
                }
                Some(Tok::Ident(name)) if name == "mod" => {
                    self.bump();
                    let d = self.unary()?;
                    if d == 0.0 {
                        return Err(CalcError::DivideByZero);
                    }
                    v = checked(v % d)?;
                }
                Some(Tok::Percent) if starts_operand(self.peek2()) => {
                    // Binary modulo: 10 % 3.
                    self.bump();
                    let d = self.unary()?;
                    if d == 0.0 {
                        return Err(CalcError::DivideByZero);
                    }
                    v = checked(v % d)?;
                }
                Some(Tok::LParen) | Some(Tok::Ident(_)) => {
                    // Implicit multiplication: 2(3+1), 2pi, 3sin(30).
                    v = checked(v * self.unary()?)?;
                }
                _ => return Ok(v),
            }
        }
    }

    fn unary(&mut self) -> Result<f64, CalcError> {
        match self.peek() {
            Some(Tok::Minus) => {
                self.bump();
                Ok(-self.unary()?)
            }
            Some(Tok::Plus) => {
                self.bump();
                self.unary()
            }
            _ => self.power(),
        }
    }

    fn power(&mut self) -> Result<f64, CalcError> {
        let base = self.postfix()?;
        if matches!(self.peek(), Some(Tok::Caret)) {
            self.bump();
            let exp = self.unary()?; // right-associative, allows 2^-3
            let v = base.powf(exp);
            if v.is_nan() {
                return Err(CalcError::Domain(format!(
                    "{base} raised to {exp} is not a real number"
                )));
            }
            checked(v)
        } else {
            Ok(base)
        }
    }

    fn postfix(&mut self) -> Result<f64, CalcError> {
        let mut v = self.primary()?;
        loop {
            match self.peek() {
                Some(Tok::Bang) => {
                    self.bump();
                    v = factorial(v)?;
                }
                Some(Tok::Percent) if !starts_operand(self.peek2()) => {
                    self.bump();
                    v /= 100.0;
                }
                _ => return Ok(v),
            }
        }
    }

    fn primary(&mut self) -> Result<f64, CalcError> {
        match self.bump() {
            None => Err(CalcError::UnexpectedEnd),
            Some(Tok::Num(n)) => Ok(n),
            Some(Tok::LParen) => {
                let v = self.expr()?;
                match self.bump() {
                    Some(Tok::RParen) => Ok(v),
                    _ => Err(CalcError::UnbalancedParen),
                }
            }
            Some(Tok::Ident(name)) => self.ident(&name),
            Some(tok) => Err(CalcError::UnexpectedChar(tok_char(&tok), self.pos)),
        }
    }

    fn ident(&mut self, name: &str) -> Result<f64, CalcError> {
        match name {
            "pi" => return Ok(std::f64::consts::PI),
            "e" => return Ok(std::f64::consts::E),
            "tau" => return Ok(std::f64::consts::TAU),
            "phi" => return Ok(std::f64::consts::GOLDEN_RATIO),
            "egamma" => return Ok(std::f64::consts::EULER_GAMMA),
            "catalan" => return Ok(0.915_965_594_177_219),
            "apery" => return Ok(1.202_056_903_159_594_2),
            "x" => {
                if let Some(v) = self.var_x {
                    return Ok(v);
                }
            }
            _ => {}
        }
        if is_multi_arg_function(name) {
            return self.multi_arg_call(name);
        }
        if !is_function(name) {
            return Err(CalcError::UnknownName(name.to_string()));
        }
        // Function argument: parenthesised, or a bare primary (sqrt 16).
        let arg = if matches!(self.peek(), Some(Tok::LParen)) {
            self.bump();
            let v = self.expr()?;
            match self.bump() {
                Some(Tok::RParen) => v,
                _ => return Err(CalcError::UnbalancedParen),
            }
        } else {
            self.postfix()?
        };
        apply_function(name, arg, self.mode)
    }
}

impl Parser {
    /// `name '(' expr (',' expr)* ')'` for multi-argument
    /// functions. Parentheses are required (a bare `min 2` has
    /// no separator to read), empty argument lists and trailing
    /// commas are arity/syntax errors, never silently dropped.
    fn multi_arg_call(&mut self, name: &str) -> Result<f64, CalcError> {
        if !matches!(self.peek(), Some(Tok::LParen)) {
            return Err(CalcError::WrongArity(format!(
                "{name} needs parenthesised arguments, e.g. {name}(a, b)"
            )));
        }
        self.bump();
        if matches!(self.peek(), Some(Tok::RParen)) {
            return Err(CalcError::WrongArity(format!(
                "{name} needs at least one argument"
            )));
        }
        let mut args = vec![self.expr()?];
        while matches!(self.peek(), Some(Tok::Comma)) {
            self.bump();
            if matches!(self.peek(), Some(Tok::RParen)) {
                return Err(CalcError::WrongArity(format!(
                    "{name} has a trailing comma with no argument after it"
                )));
            }
            if args.len() >= 64 {
                return Err(CalcError::WrongArity(format!(
                    "{name} takes at most 64 arguments"
                )));
            }
            args.push(self.expr()?);
        }
        match self.bump() {
            Some(Tok::RParen) => apply_multi_function(name, &args, self.mode),
            _ => Err(CalcError::UnbalancedParen),
        }
    }
}

fn starts_operand(tok: Option<&Tok>) -> bool {
    matches!(
        tok,
        Some(Tok::Num(_)) | Some(Tok::Ident(_)) | Some(Tok::LParen)
    )
}

fn tok_char(tok: &Tok) -> char {
    match tok {
        Tok::Plus => '+',
        Tok::Minus => '-',
        Tok::Star => '*',
        Tok::Slash => '/',
        Tok::Percent => '%',
        Tok::Caret => '^',
        Tok::Bang => '!',
        Tok::Comma => ',',
        Tok::LParen => '(',
        Tok::RParen => ')',
        Tok::Num(_) => '0',
        Tok::Ident(_) => 'a',
    }
}

/// Functions taking comma-separated arguments (see module docs).
pub fn is_multi_arg_function(name: &str) -> bool {
    matches!(
        name,
        "min"
            | "max"
            | "gcd"
            | "lcm"
            | "hypot"
            | "ncr"
            | "npr"
            | "atan2"
            | "logb"
            | "nthroot"
            | "pow"
            | "sum"
            | "mean"
            | "avg"
            | "product"
            | "median"
            | "clamp"
            | "mod"
            | "rem"
            | "powmod"
            | "modinv"
            | "beta"
            | "ibeta"
            | "gammainc"
            | "roundto"
            | "pctchange"
            | "lerp"
            | "variance"
            | "var"
            | "stdev"
            | "sd"
            | "mode"
            | "range"
            | "geomean"
            | "harmmean"
            | "rms"
            | "hurwitzzeta"
            | "legendrep"
            | "hermite"
            | "laguerre"
            | "bvncdf"
            | "kepler"
    )
}

pub fn is_function(name: &str) -> bool {
    is_multi_arg_function(name)
        || matches!(
            name,
            "sin"
                | "cos"
                | "tan"
                | "asin"
                | "acos"
                | "atan"
                | "sinh"
                | "cosh"
                | "tanh"
                | "ln"
                | "log"
                | "log2"
                | "sqrt"
                | "cbrt"
                | "abs"
                | "exp"
                | "floor"
                | "ceil"
                | "round"
                | "trunc"
                | "sign"
                | "frac"
                | "gamma"
                | "asinh"
                | "acosh"
                | "atanh"
                | "sec"
                | "csc"
                | "cot"
                | "asec"
                | "acsc"
                | "acot"
                | "sech"
                | "csch"
                | "coth"
                | "log10"
                | "exp2"
                | "expm1"
                | "log1p"
                | "deg"
                | "rad"
                | "erf"
                | "erfc"
                | "sinc"
                | "lgamma"
                | "isprime"
                | "nextprime"
                | "prevprime"
                | "totient"
                | "mobius"
                | "divcount"
                | "divsum"
                | "fib"
                | "primepi"
                | "digamma"
                | "psi"
                | "trigamma"
                | "lambertw"
                | "besselj0"
                | "besselj1"
                | "besseli0"
                | "besseli1"
                | "zeta"
                | "dilog"
                | "harmonic"
                | "airyai"
                | "airybi"
                | "airyaiprime"
                | "airybiprime"
                | "fresnelc"
                | "fresnels"
                | "expinte1"
                | "si"
                | "ci"
                | "dawson"
                | "eta"
                | "ellipk"
                | "ellipe"
        )
}

/// Map an `applied` module `Option` into the engine's typed
/// errors: `None` there means domain/overflow, never a value.
fn applied_fn(name: &str, x: f64, value: Option<f64>) -> Result<f64, CalcError> {
    value.ok_or_else(|| CalcError::Domain(format!("{name}({x}) is undefined there")))
}

fn apply_function(name: &str, x: f64, mode: AngleMode) -> Result<f64, CalcError> {
    let v = match name {
        "sin" => mode.to_rad(x).sin(),
        "cos" => mode.to_rad(x).cos(),
        "tan" => {
            let r = mode.to_rad(x);
            if r.cos().abs() < 1e-15 {
                return Err(CalcError::Domain("tan is undefined there".into()));
            }
            r.tan()
        }
        "asin" => {
            if !(-1.0..=1.0).contains(&x) {
                return Err(CalcError::Domain("asin needs a value in [-1, 1]".into()));
            }
            mode.from_rad(x.asin())
        }
        "acos" => {
            if !(-1.0..=1.0).contains(&x) {
                return Err(CalcError::Domain("acos needs a value in [-1, 1]".into()));
            }
            mode.from_rad(x.acos())
        }
        "atan" => mode.from_rad(x.atan()),
        "sinh" => x.sinh(),
        "cosh" => x.cosh(),
        "tanh" => x.tanh(),
        "ln" => {
            if x <= 0.0 {
                return Err(CalcError::Domain("ln needs a positive value".into()));
            }
            x.ln()
        }
        "log" => {
            if x <= 0.0 {
                return Err(CalcError::Domain("log needs a positive value".into()));
            }
            x.log10()
        }
        "log2" => {
            if x <= 0.0 {
                return Err(CalcError::Domain("log2 needs a positive value".into()));
            }
            x.log2()
        }
        "sqrt" => {
            if x < 0.0 {
                return Err(CalcError::Domain(
                    "sqrt of a negative number is not real".into(),
                ));
            }
            x.sqrt()
        }
        "cbrt" => x.cbrt(),
        "abs" => x.abs(),
        "exp" => x.exp(),
        "floor" => x.floor(),
        "ceil" => x.ceil(),
        "round" => x.round(),
        "trunc" => x.trunc(),
        "sign" => {
            if x > 0.0 {
                1.0
            } else if x < 0.0 {
                -1.0
            } else {
                0.0
            }
        }
        "frac" => x.fract(),
        "gamma" => return gamma(x),
        "asinh" => x.asinh(),
        "acosh" => {
            if x < 1.0 {
                return Err(CalcError::Domain("acosh needs a value >= 1".into()));
            }
            x.acosh()
        }
        "atanh" => {
            if !(-1.0 < x && x < 1.0) {
                return Err(CalcError::Domain("atanh needs a value in (-1, 1)".into()));
            }
            x.atanh()
        }
        "sec" => {
            let c = mode.to_rad(x).cos();
            if c.abs() < 1e-15 {
                return Err(CalcError::Domain("sec is undefined there".into()));
            }
            1.0 / c
        }
        "csc" => {
            let s = mode.to_rad(x).sin();
            if s.abs() < 1e-15 {
                return Err(CalcError::Domain("csc is undefined there".into()));
            }
            1.0 / s
        }
        "cot" => {
            let r = mode.to_rad(x);
            if r.sin().abs() < 1e-15 {
                return Err(CalcError::Domain("cot is undefined there".into()));
            }
            r.cos() / r.sin()
        }
        "asec" => {
            if x.abs() < 1.0 {
                return Err(CalcError::Domain("asec needs |x| >= 1".into()));
            }
            mode.from_rad((1.0 / x).acos())
        }
        "acsc" => {
            if x.abs() < 1.0 {
                return Err(CalcError::Domain("acsc needs |x| >= 1".into()));
            }
            mode.from_rad((1.0 / x).asin())
        }
        "acot" => {
            // Range (0, pi), matching atan2(1, x); acot(0) = pi/2.
            mode.from_rad(1.0f64.atan2(x))
        }
        "sech" => 1.0 / x.cosh(),
        "csch" => {
            if x == 0.0 {
                return Err(CalcError::Domain("csch(0) is undefined".into()));
            }
            1.0 / x.sinh()
        }
        "coth" => {
            if x == 0.0 {
                return Err(CalcError::Domain("coth(0) is undefined".into()));
            }
            // 1/tanh: cosh/sinh overflows to inf/inf = NaN
            // for |x| >~ 710, where coth is exactly +-1.
            1.0 / x.tanh()
        }
        "log10" => {
            if x <= 0.0 {
                return Err(CalcError::Domain("log10 needs a positive value".into()));
            }
            x.log10()
        }
        "exp2" => x.exp2(),
        "expm1" => x.exp_m1(),
        "log1p" => {
            if x <= -1.0 {
                return Err(CalcError::Domain("log1p needs a value > -1".into()));
            }
            x.ln_1p()
        }
        "erf" => erf(x),
        "erfc" => 1.0 - erf(x),
        // Normalised sinc: sin(pi x)/(pi x), sinc(0) = 1.
        "sinc" => {
            if x == 0.0 {
                1.0
            } else {
                let px = std::f64::consts::PI * x;
                px.sin() / px
            }
        }
        "lgamma" => return lgamma(x),
        "isprime" | "nextprime" | "prevprime" => return prime_function(name, x),
        "totient" | "mobius" | "divcount" | "divsum" | "fib" | "primepi" => {
            return number_theory_function(name, x)
        }
        "digamma" | "psi" => return applied_fn(name, x, crate::applied::digamma(x)),
        "trigamma" => return applied_fn(name, x, crate::applied::trigamma(x)),
        "lambertw" => return applied_fn(name, x, crate::applied::lambert_w(x)),
        "besselj0" => return applied_fn(name, x, crate::applied::bessel_j0(x)),
        "besselj1" => return applied_fn(name, x, crate::applied::bessel_j1(x)),
        "besseli0" => return applied_fn(name, x, crate::applied::bessel_i0(x)),
        "besseli1" => return applied_fn(name, x, crate::applied::bessel_i1(x)),
        "zeta" => return applied_fn(name, x, crate::applied::zeta(x)),
        "dilog" => return applied_fn(name, x, crate::applied::dilog(x)),
        "harmonic" => {
            if x.fract() != 0.0 || x < 0.0 || x > 10_000_000.0 {
                return Err(CalcError::Domain(
                    "harmonic needs an integer n in [0, 10000000]".into(),
                ));
            }
            return applied_fn(name, x, crate::applied::harmonic_number(x as u64, 1.0));
        }
        // Leap-19 special functions: the library returns None
        // outside each documented domain (Airy series |x| <= 12,
        // Fresnel |x| <= 20, elliptic parameter m in [0, 1)),
        // which is a typed domain error here, never an
        // extrapolated value.
        "airyai" => return applied_fn(name, x, crate::leap19::airy_ai(x)),
        "airybi" => return applied_fn(name, x, crate::leap19::airy_bi(x)),
        "airyaiprime" => return applied_fn(name, x, crate::leap19::airy_ai_prime(x)),
        "airybiprime" => return applied_fn(name, x, crate::leap19::airy_bi_prime(x)),
        "fresnelc" => return applied_fn(name, x, crate::leap19::fresnel_c(x)),
        "fresnels" => return applied_fn(name, x, crate::leap19::fresnel_s(x)),
        "expinte1" => return applied_fn(name, x, crate::leap19::expint_e1(x)),
        "si" => return applied_fn(name, x, crate::leap19::sine_integral(x)),
        "ci" => return applied_fn(name, x, crate::leap19::cosine_integral(x)),
        "dawson" => return applied_fn(name, x, crate::leap19::dawson_integral(x)),
        "eta" => return applied_fn(name, x, crate::leap19::dirichlet_eta(x)),
        "ellipk" => return applied_fn(name, x, crate::leap19::elliptic_k(x)),
        "ellipe" => return applied_fn(name, x, crate::leap19::elliptic_e(x)),
        "deg" => x * 180.0 / std::f64::consts::PI,
        "rad" => x * std::f64::consts::PI / 180.0,
        _ => return Err(CalcError::UnknownName(name.to_string())),
    };
    if v.is_nan() {
        Err(CalcError::Domain(format!(
            "{name}({x}) is not a real number"
        )))
    } else if v.is_infinite() {
        Err(CalcError::Overflow)
    } else {
        Ok(v)
    }
}

/// Integer-valued argument for gcd/lcm/ncr/npr, bounded to the
/// exactly-representable f64 integer range so the i64 maths
/// below is exact, never a rounded approximation.
fn int_arg(name: &str, v: f64) -> Result<i64, CalcError> {
    if v.fract() != 0.0 || v.abs() > 9_007_199_254_740_992.0 {
        return Err(CalcError::Domain(format!("{name} needs integer arguments")));
    }
    Ok(v as i64)
}

fn gcd2(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

/// Combinations/permutations by the multiplicative formula with
/// the division interleaved, so intermediate values stay near
/// the result instead of overflowing through n! first. A result
/// past the finite f64 range is Overflow, not infinity.
fn choose(name: &str, n: i64, r: i64, permute: bool) -> Result<f64, CalcError> {
    if n < 0 {
        return Err(CalcError::Domain(format!("{name} needs a non-negative n")));
    }
    // Standard combinatorial convention: choosing more than n
    // (or a negative count) ways is zero, not an error.
    if r < 0 || r > n {
        return Ok(0.0);
    }
    let terms = if permute { r } else { r.min(n - r) };
    if terms > 1_000_000 {
        return Err(CalcError::Overflow);
    }
    let mut acc = 1.0f64;
    for i in 1..=terms {
        let numerator = n - terms + i;
        acc *= numerator as f64;
        if !permute {
            acc /= i as f64;
        }
        if !acc.is_finite() {
            return Err(CalcError::Overflow);
        }
    }
    Ok(acc)
}

/// Neumaier-compensated sum with halving on overflow
/// (mirrors analysis): cancellation back into range is exact
/// where a naive sum overflows or loses small terms.
fn compensated_sum(values: &[f64]) -> f64 {
    let (mut sum, mut comp) = (0.0f64, 0.0f64);
    for v in values {
        let t = sum + v;
        if !t.is_finite() && sum.is_finite() && v.is_finite() {
            let halved: Vec<f64> = values.iter().map(|x| x / 2.0).collect();
            return compensated_sum(&halved) * 2.0;
        }
        if sum.abs() >= v.abs() {
            comp += (sum - t) + v;
        } else {
            comp += (v - t) + sum;
        }
        sum = t;
    }
    sum + comp
}

fn apply_multi_function(name: &str, args: &[f64], mode: AngleMode) -> Result<f64, CalcError> {
    let two = |name: &str| -> Result<(f64, f64), CalcError> {
        match args {
            [a, b] => Ok((*a, *b)),
            _ => Err(CalcError::WrongArity(format!(
                "{name} takes exactly 2 arguments, got {}",
                args.len()
            ))),
        }
    };
    let v = match name {
        "min" => args.iter().copied().fold(f64::INFINITY, f64::min),
        "max" => args.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        "hypot" => {
            if args.len() < 2 {
                return Err(CalcError::WrongArity(
                    "hypot takes at least 2 arguments".into(),
                ));
            }
            // f64::hypot is overflow-safe pairwise.
            args.iter().copied().fold(0.0, f64::hypot)
        }
        "gcd" | "lcm" => {
            if args.len() < 2 {
                return Err(CalcError::WrongArity(format!(
                    "{name} takes at least 2 arguments"
                )));
            }
            let mut acc: i128 = if name == "gcd" { 0 } else { 1 };
            for &a in args {
                let v = i128::from(int_arg(name, a)?.unsigned_abs());
                acc = if name == "gcd" {
                    gcd2(acc, v)
                } else if acc == 0 || v == 0 {
                    0
                } else {
                    // Divide before multiplying; refuse results
                    // past the exact-integer range instead of
                    // returning a rounded value as if exact.
                    (acc / gcd2(acc, v))
                        .checked_mul(v)
                        .filter(|r| *r <= 9_007_199_254_740_992)
                        .ok_or(CalcError::Overflow)?
                };
            }
            acc as f64
        }
        "ncr" | "npr" => {
            let (n, r) = two(name)?;
            return choose(name, int_arg(name, n)?, int_arg(name, r)?, name == "npr");
        }
        "atan2" => {
            let (y, x) = two(name)?;
            if y == 0.0 && x == 0.0 {
                return Err(CalcError::Domain("atan2(0, 0) is undefined".into()));
            }
            mode.from_rad(y.atan2(x))
        }
        "logb" => {
            let (x, base) = two(name)?;
            if x <= 0.0 || base <= 0.0 || base == 1.0 {
                return Err(CalcError::Domain(
                    "logb needs x > 0 and a base > 0 other than 1".into(),
                ));
            }
            x.ln() / base.ln()
        }
        "nthroot" => {
            let (x, n) = two(name)?;
            if n == 0.0 {
                return Err(CalcError::Domain("nthroot needs a non-zero index".into()));
            }
            if x < 0.0 {
                // Real only for odd integer indices.
                if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 && (n as i64) % 2 != 0 {
                    -((-x).powf(1.0 / n))
                } else {
                    return Err(CalcError::Domain(
                        "nthroot of a negative number needs an odd integer index".into(),
                    ));
                }
            } else {
                x.powf(1.0 / n)
            }
        }
        "pow" => {
            let (base, exp) = two(name)?;
            let v = base.powf(exp);
            if v.is_nan() {
                return Err(CalcError::Domain(format!(
                    "{base} raised to {exp} is not a real number"
                )));
            }
            v
        }
        "sum" | "mean" | "avg" => {
            // Neumaier-compensated summation: cancelling huge
            // terms do not swallow small ones
            // (sum(1e308,-1e308,1) is 1), and mean divides
            // first so mean(1e308,1e308) is 1e308.
            if name == "sum" {
                compensated_sum(args)
            } else {
                let n = args.len() as f64;
                compensated_sum(&args.iter().map(|a| a / n).collect::<Vec<_>>())
            }
        }
        "product" => {
            if args.contains(&0.0) {
                0.0
            } else {
                // Log-space magnitude: intermediate overflow /
                // underflow that cancels back into range
                // (product(1e308,10,1e-308) = 10) is computed.
                let sign = if args.iter().filter(|a| **a < 0.0).count() % 2 == 1 {
                    -1.0
                } else {
                    1.0
                };
                let ln_mag: f64 = args.iter().map(|a| a.abs().ln()).sum();
                if ln_mag > f64::MAX.ln() {
                    return Err(CalcError::Overflow);
                }
                sign * ln_mag.exp()
            }
        }
        "median" => {
            let mut sorted = args.to_vec();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let mid = sorted.len() / 2;
            if sorted.len() % 2 == 1 {
                sorted[mid]
            } else {
                // Halve before adding: median(1e308, 1e308)
                // must not overflow through the sum.
                sorted[mid - 1] / 2.0 + sorted[mid] / 2.0
            }
        }
        "clamp" => match args {
            [x, lo, hi] => {
                if lo > hi {
                    return Err(CalcError::Domain(
                        "clamp needs lower bound <= upper bound".into(),
                    ));
                }
                x.clamp(*lo, *hi)
            }
            _ => {
                return Err(CalcError::WrongArity(format!(
                    "clamp takes exactly 3 arguments, got {}",
                    args.len()
                )))
            }
        },
        "mod" | "rem" => {
            let (a, b) = two(name)?;
            if b == 0.0 {
                return Err(CalcError::DivideByZero);
            }
            // mod: Euclidean (sign of divisor); rem: truncated
            // (sign of dividend), matching Rust f64 semantics.
            if name == "mod" {
                a.rem_euclid(b)
            } else {
                a % b
            }
        }
        "powmod" => match args {
            [base, exp, modulus] => return powmod(*base, *exp, *modulus),
            _ => {
                return Err(CalcError::WrongArity(format!(
                    "powmod takes exactly 3 arguments, got {}",
                    args.len()
                )))
            }
        },
        "modinv" => {
            let (a, modulus) = two(name)?;
            return modinv(a, modulus);
        }
        "beta" => {
            let (a, b) = two(name)?;
            return crate::applied::beta_function(a, b)
                .ok_or_else(|| CalcError::Domain("beta needs positive arguments".into()));
        }
        "gammainc" => {
            let (a, x) = two(name)?;
            return crate::applied::regularized_gamma_p(a, x)
                .ok_or_else(|| CalcError::Domain("gammainc needs a > 0 and x >= 0".into()));
        }
        "ibeta" => match args {
            [x, a, b] => {
                return crate::applied::regularized_incomplete_beta(*x, *a, *b).ok_or_else(|| {
                    CalcError::Domain("ibeta needs x in [0, 1] and a, b > 0".into())
                });
            }
            _ => {
                return Err(CalcError::WrongArity(format!(
                    "ibeta takes exactly 3 arguments, got {}",
                    args.len()
                )))
            }
        },
        "roundto" => {
            let (x, places) = two(name)?;
            if places.fract() != 0.0 || !(-15.0..=15.0).contains(&places) {
                return Err(CalcError::Domain(
                    "roundto needs integer places in [-15, 15]".into(),
                ));
            }
            let factor = 10f64.powi(places as i32);
            (x * factor).round() / factor
        }
        "pctchange" => {
            let (old, new) = two(name)?;
            if old == 0.0 {
                return Err(CalcError::Domain("pctchange from zero is undefined".into()));
            }
            (new - old) / old.abs() * 100.0
        }
        "lerp" => match args {
            [a, b, t] => a * (1.0 - t) + b * t,
            _ => {
                return Err(CalcError::WrongArity(format!(
                    "lerp takes exactly 3 arguments, got {}",
                    args.len()
                )))
            }
        },
        "variance" | "var" | "stdev" | "sd" => {
            // Population variance/sd, scaled so stdev of huge
            // cancelling values stays finite when it should.
            let n = args.len() as f64;
            let mean = compensated_sum(&args.iter().map(|a| a / n).collect::<Vec<_>>());
            let scale = args.iter().map(|a| (a - mean).abs()).fold(0.0f64, f64::max);
            if scale == 0.0 {
                0.0
            } else {
                let scaled_var = compensated_sum(
                    &args
                        .iter()
                        .map(|a| ((a - mean) / scale).powi(2) / n)
                        .collect::<Vec<_>>(),
                );
                if name == "stdev" || name == "sd" {
                    scale * scaled_var.sqrt()
                } else {
                    scale * scale * scaled_var
                }
            }
        }
        "mode" => {
            let modes = crate::applied::mode_values(args)
                .ok_or_else(|| CalcError::Domain("mode needs values".into()))?;
            modes[0]
        }
        "range" => {
            let lo = args.iter().copied().fold(f64::INFINITY, f64::min);
            let hi = args.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            hi - lo
        }
        "geomean" => {
            if args.iter().any(|a| *a < 0.0) {
                return Err(CalcError::Domain(
                    "geomean needs non-negative values".into(),
                ));
            }
            if args.contains(&0.0) {
                0.0
            } else {
                let n = args.len() as f64;
                compensated_sum(&args.iter().map(|a| a.ln() / n).collect::<Vec<_>>()).exp()
            }
        }
        "harmmean" => {
            if args.contains(&0.0) {
                return Err(CalcError::Domain(
                    "harmmean is undefined when a value is zero".into(),
                ));
            }
            let recip_sum = compensated_sum(&args.iter().map(|a| 1.0 / a).collect::<Vec<_>>());
            if recip_sum == 0.0 {
                return Err(CalcError::Domain(
                    "harmmean is undefined when reciprocals cancel".into(),
                ));
            }
            args.len() as f64 / recip_sum
        }
        "rms" => {
            let scale = args.iter().map(|a| a.abs()).fold(0.0f64, f64::max);
            if scale == 0.0 {
                0.0
            } else {
                let n = args.len() as f64;
                scale
                    * compensated_sum(
                        &args
                            .iter()
                            .map(|a| (a / scale).powi(2) / n)
                            .collect::<Vec<_>>(),
                    )
                    .sqrt()
            }
        }
        // Leap-18/19/20 two/three-argument functions. Degree
        // arguments must be exact integers in range: answering
        // legendrep(2.5, x) about a rounded degree would be a
        // fabricated value, so it is a domain error.
        "hurwitzzeta" => {
            let (s_arg, a) = two(name)?;
            match crate::leap19::hurwitz_zeta(s_arg, a) {
                Some(v) => v,
                None => {
                    return Err(CalcError::Domain(
                        "hurwitzzeta needs s in (1, 200] and a in (0, 1e6]".into(),
                    ))
                }
            }
        }
        "legendrep" | "hermite" | "laguerre" => {
            let (n, x) = two(name)?;
            if n.fract() != 0.0 || !(0.0..=500.0).contains(&n) {
                return Err(CalcError::Domain(format!(
                    "{name} needs an integer degree in [0, 500]"
                )));
            }
            let value = match name {
                "legendrep" => crate::leap20::legendre_p(n as usize, x),
                "hermite" => crate::leap20::hermite_physicists(n as usize, x),
                _ => crate::leap20::laguerre_generalized(n as usize, 0.0, x),
            };
            match value {
                Some(v) => v,
                None => return Err(CalcError::Overflow),
            }
        }
        "bvncdf" => match args {
            [h, k, rho] => match crate::leap18::bivariate_normal_cdf(*h, *k, *rho) {
                Some(v) => v,
                None => {
                    return Err(CalcError::Domain(
                        "bvncdf needs finite h, k and |rho| < 1".into(),
                    ))
                }
            },
            _ => {
                return Err(CalcError::WrongArity(format!(
                    "bvncdf takes exactly 3 arguments, got {}",
                    args.len()
                )))
            }
        },
        "kepler" => {
            let (mean, ecc) = two(name)?;
            match crate::leap20::kepler_solve_elliptic(mean, ecc) {
                Some(v) => v,
                None => {
                    return Err(CalcError::Domain(
                        "kepler needs eccentricity in [0, 1)".into(),
                    ))
                }
            }
        }
        _ => return Err(CalcError::UnknownName(name.to_string())),
    };
    if v.is_nan() {
        Err(CalcError::Domain(format!(
            "{name}(...) is not a real number"
        )))
    } else if v.is_infinite() {
        Err(CalcError::Overflow)
    } else {
        Ok(v)
    }
}

/// Largest integer magnitude f64 represents exactly; number
/// theory below refuses anything past it rather than answering
/// about a rounded neighbour of the typed value.
const MAX_EXACT_INT: i64 = 9_007_199_254_740_992;

/// Deterministic Miller-Rabin for the exact-integer range:
/// testing the first twelve prime bases is proven correct far
/// past 2^53 (to ~3.18e23), so this is exact, not probable.
/// Products of two residues fit u128 with room to spare.
fn is_prime_u64(n: u64) -> bool {
    const BASES: [u64; 12] = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37];
    if n < 2 {
        return false;
    }
    for p in BASES {
        if n == p {
            return true;
        }
        if n % p == 0 {
            return false;
        }
    }
    // n - 1 = d * 2^r with d odd.
    let (mut d, mut r) = (n - 1, 0u32);
    while d % 2 == 0 {
        d /= 2;
        r += 1;
    }
    let mulmod = |a: u64, b: u64| ((a as u128 * b as u128) % n as u128) as u64;
    'bases: for a in BASES {
        let mut x = 1u64;
        let (mut base, mut e) = (a % n, d);
        while e > 0 {
            if e & 1 == 1 {
                x = mulmod(x, base);
            }
            base = mulmod(base, base);
            e >>= 1;
        }
        if x == 1 || x == n - 1 {
            continue;
        }
        for _ in 1..r {
            x = mulmod(x, x);
            if x == n - 1 {
                continue 'bases;
            }
        }
        return false;
    }
    true
}

/// `isprime(n)` is 1/0; `nextprime(n)`/`prevprime(n)` are the
/// nearest prime strictly above/below `n`. Arguments must be
/// exact integers; a search that would leave the exact range
/// (or run absurdly long — prime gaps here are under a few
/// hundred) is Overflow, never a rounded answer.
fn prime_function(name: &str, x: f64) -> Result<f64, CalcError> {
    let n = int_arg(name, x)?;
    match name {
        "isprime" => Ok(if n >= 2 && is_prime_u64(n as u64) {
            1.0
        } else {
            0.0
        }),
        "nextprime" => {
            let mut cand = n.saturating_add(1).max(2);
            if cand > 2 && cand % 2 == 0 {
                cand += 1;
            }
            for _ in 0..1_000_000 {
                if cand > MAX_EXACT_INT {
                    return Err(CalcError::Overflow);
                }
                if is_prime_u64(cand as u64) {
                    return Ok(cand as f64);
                }
                cand += if cand == 2 { 1 } else { 2 };
            }
            Err(CalcError::Overflow)
        }
        _ => {
            // prevprime
            if n <= 2 {
                return Err(CalcError::Domain(
                    "prevprime needs a value above 2 (no prime below it)".into(),
                ));
            }
            let mut cand = n - 1;
            if cand > 2 && cand % 2 == 0 {
                cand -= 1;
            }
            loop {
                if is_prime_u64(cand as u64) {
                    return Ok(cand as f64);
                }
                cand -= if cand == 3 { 1 } else { 2 };
            }
        }
    }
}

/// `powmod(base, exp, modulus)`: exact modular exponentiation
/// by squaring (the naive `base^exp mod modulus` overflows f64
/// long before the result does). Exponent must be a
/// non-negative exact integer, modulus positive; a negative
/// base is reduced into range first.
fn powmod(base: f64, exp: f64, modulus: f64) -> Result<f64, CalcError> {
    let base = int_arg("powmod", base)?;
    let exp = int_arg("powmod", exp)?;
    let modulus = int_arg("powmod", modulus)?;
    if exp < 0 {
        return Err(CalcError::Domain(
            "powmod needs a non-negative exponent".into(),
        ));
    }
    if modulus <= 0 {
        return Err(CalcError::Domain("powmod needs a positive modulus".into()));
    }
    let m = modulus as u128;
    let mut result: u128 = 1 % m;
    let mut b = base.rem_euclid(modulus) as u128;
    let mut e = exp as u64;
    while e > 0 {
        if e & 1 == 1 {
            result = result * b % m;
        }
        b = b * b % m;
        e >>= 1;
    }
    Ok(result as f64)
}

/// `modinv(a, modulus)`: the inverse of `a` modulo `modulus`
/// in `[0, modulus)`, by the extended Euclidean algorithm in
/// i128 so no intermediate rounds. No inverse exists when
/// gcd(a, modulus) != 1 — that is a domain error, not a guess.
/// Modulus 1 makes every residue 0, so the inverse is 0.
fn modinv(a: f64, modulus: f64) -> Result<f64, CalcError> {
    let a = int_arg("modinv", a)?;
    let modulus = int_arg("modinv", modulus)?;
    if modulus <= 0 {
        return Err(CalcError::Domain("modinv needs a positive modulus".into()));
    }
    if modulus == 1 {
        return Ok(0.0);
    }
    let (mut old_r, mut r) = (a.rem_euclid(modulus) as i128, modulus as i128);
    let (mut old_s, mut s) = (1i128, 0i128);
    while r != 0 {
        let q = old_r / r;
        (old_r, r) = (r, old_r - q * r);
        (old_s, s) = (s, old_s - q * s);
    }
    if old_r != 1 {
        return Err(CalcError::Domain(format!(
            "{a} has no inverse modulo {modulus} (not coprime)"
        )));
    }
    Ok(old_s.rem_euclid(modulus as i128) as f64)
}

/// Trial-division primes for the front of factorisation; past
/// these, Miller-Rabin + Pollard rho take over.
const SMALL_PRIMES: [u64; 25] = [
    2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47, 53, 59, 61, 67, 71, 73, 79, 83, 89, 97,
];

fn mulmod_u64(a: u64, b: u64, m: u64) -> u64 {
    ((a as u128 * b as u128) % m as u128) as u64
}

fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

/// One Pollard-rho (Brent) factor of composite `n`, or `None`
/// if the bounded search gave up (the caller then refuses
/// honestly instead of looping forever). Polynomial constants
/// are tried deterministically (c = 1, 2, ...), so results are
/// reproducible run to run — no RNG state in the engine.
fn pollard_rho(n: u64) -> Option<u64> {
    if n % 2 == 0 {
        return Some(2);
    }
    for c in 1..=64u64 {
        let f = |v: u64| (mulmod_u64(v, v, n) + c) % n;
        let (mut y, mut r, mut q) = (2u64, 1u64, 1u64);
        let (mut x, mut ys) = (0u64, 0u64);
        let mut g = 1u64;
        // Brent cycle search; expected O(n^1/4) steps, capped
        // far past that for the exact-integer range.
        let mut steps = 0u64;
        while g == 1 && steps < 4_000_000 {
            x = y;
            for _ in 0..r {
                y = f(y);
            }
            let mut k = 0u64;
            while k < r && g == 1 {
                ys = y;
                for _ in 0..128.min(r - k) {
                    y = f(y);
                    q = mulmod_u64(q, x.abs_diff(y), n);
                    steps += 1;
                }
                g = gcd_u64(q, n);
                k += 128;
            }
            r = r.saturating_mul(2);
        }
        if g == n {
            // Batch collapsed to n; rewalk singly from ys.
            g = 1;
            let mut guard = 0u64;
            while g == 1 && guard < 4_000_000 {
                ys = f(ys);
                g = gcd_u64(x.abs_diff(ys), n);
                guard += 1;
            }
        }
        if g > 1 && g < n {
            return Some(g);
        }
    }
    None
}

fn factor_rec(n: u64, out: &mut Vec<u64>) -> Option<()> {
    if n == 1 {
        return Some(());
    }
    if is_prime_u64(n) {
        out.push(n);
        return Some(());
    }
    let d = pollard_rho(n)?;
    factor_rec(d, out)?;
    factor_rec(n / d, out)
}

/// Prime factorisation of `n` as sorted `(prime, exponent)`
/// pairs. `None` for `n < 2` (0 and 1 have no prime factors;
/// callers that need a convention state it themselves) or if
/// the bounded Pollard-rho search ever gave up — within the
/// exact-integer range that is not expected, and refusing is
/// honest where a partial factorisation would be a lie.
pub fn prime_factorization(n: u64) -> Option<Vec<(u64, u32)>> {
    if n < 2 {
        return None;
    }
    let mut rest = n;
    let mut flat: Vec<u64> = Vec::new();
    for p in SMALL_PRIMES {
        while rest % p == 0 {
            flat.push(p);
            rest /= p;
        }
        if rest == 1 {
            break;
        }
    }
    if rest > 1 {
        factor_rec(rest, &mut flat)?;
    }
    flat.sort_unstable();
    let mut out: Vec<(u64, u32)> = Vec::new();
    for p in flat {
        match out.last_mut() {
            Some((q, e)) if *q == p => *e += 1,
            _ => out.push((p, 1)),
        }
    }
    Some(out)
}

/// Largest argument `primepi` accepts. Lehmer counting at
/// this cap takes well under a second in release builds (a
/// few seconds in debug); past it the honest answer is
/// Overflow, not a frozen window.
pub const MAX_PRIMEPI_N: i64 = 1_000_000_000;

/// pi(n): count of primes <= n, by Lehmer's algorithm.
/// `None` for n < 0 or n > [`MAX_PRIMEPI_N`].
pub fn prime_pi(n: i64) -> Option<i64> {
    if !(0..=MAX_PRIMEPI_N).contains(&n) {
        return None;
    }
    if n < 2 {
        return Some(0);
    }
    let n = n as usize;
    // Sieve to n^(2/3) (at least sqrt(n)): Lehmer needs pi()
    // table values and the prime list up to sqrt(n).
    let lim = ((n as f64).powf(2.0 / 3.0) as usize + 10).max((n as f64).sqrt() as usize + 1);
    let mut is_composite = vec![false; lim + 1];
    let mut pi_small = vec![0i64; lim + 1];
    let mut primes: Vec<i64> = Vec::new();
    for i in 2..=lim {
        if !is_composite[i] {
            primes.push(i as i64);
            if i <= lim / i {
                let mut j = i * i;
                while j <= lim {
                    is_composite[j] = true;
                    j += i;
                }
            }
        }
        pi_small[i] = primes.len() as i64;
    }
    pi_small[0] = 0;
    if lim >= 1 {
        pi_small[1] = 0;
    }
    // phi(x, s): count of integers <= x coprime to the first
    // s primes. Small-s periodicity (product of first 6 primes
    // is 30030) keeps the recursion shallow.
    fn phi(x: i64, s: usize, primes: &[i64]) -> i64 {
        if s == 0 {
            return x;
        }
        if s <= 6 {
            const FIRST: [i64; 6] = [2, 3, 5, 7, 11, 13];
            let period: i64 = FIRST[..s].iter().product();
            let per_period: i64 = FIRST[..s].iter().map(|p| p - 1).product();
            let full = x / period;
            let rem = x % period;
            let mut count = full * per_period;
            for v in 1..=rem {
                if FIRST[..s].iter().all(|p| v % p != 0) {
                    count += 1;
                }
            }
            return count;
        }
        if primes[s - 1] >= x {
            return 1;
        }
        phi(x, s - 1, primes) - phi(x / primes[s - 1], s - 1, primes)
    }
    fn lehmer(x: i64, pi_small: &[i64], primes: &[i64]) -> i64 {
        if x < pi_small.len() as i64 {
            return pi_small[x as usize];
        }
        let a = lehmer((x as f64).powf(0.25) as i64, pi_small, primes) as usize;
        let b = lehmer((x as f64).sqrt() as i64, pi_small, primes) as usize;
        let c = lehmer((x as f64).cbrt() as i64, pi_small, primes) as usize;
        let mut sum = phi(x, a, primes) + ((b + a - 2) * (b - a + 1) / 2) as i64;
        for i in a..b {
            let w = x / primes[i];
            sum -= lehmer(w, pi_small, primes);
            if i < c {
                let bi = lehmer((w as f64).sqrt() as i64, pi_small, primes) as usize;
                for j in i..bi {
                    sum -= lehmer(w / primes[j], pi_small, primes) - j as i64;
                }
            }
        }
        sum
    }
    Some(lehmer(n as i64, &pi_small, &primes))
}

/// Number-theory functions of one exact-integer argument:
/// `totient` (Euler phi), `mobius` (mu: 0 if a squared prime
/// divides n, else (-1)^k), `divcount` (tau, number of
/// divisors), `divsum` (sigma, sum of divisors), `fib`
/// (Fibonacci, exact only while it fits the exact-integer
/// range), `primepi` (pi(n), capped by [`MAX_PRIMEPI_N`]).
/// Negative arguments are domain errors except `mobius`,
/// which follows the usual convention mu(-n) = mu(n) is NOT
/// standard, so it refuses too — one rule for all six.
fn number_theory_function(name: &str, x: f64) -> Result<f64, CalcError> {
    let n = int_arg(name, x)?;
    match name {
        "fib" => {
            if n < 0 {
                return Err(CalcError::Domain("fib needs a non-negative integer".into()));
            }
            // Fast doubling in u128; refuse past the exact
            // range (fib(79) is the first past 2^53).
            fn pair(k: u64) -> (u128, u128) {
                if k == 0 {
                    return (0, 1);
                }
                let (a, b) = pair(k / 2);
                let c = a * (2 * b - a);
                let d = a * a + b * b;
                if k % 2 == 0 {
                    (c, d)
                } else {
                    (d, c + d)
                }
            }
            if n > 90 {
                return Err(CalcError::Overflow);
            }
            let (f, _) = pair(n as u64);
            if f > MAX_EXACT_INT as u128 {
                return Err(CalcError::Overflow);
            }
            Ok(f as f64)
        }
        "primepi" => prime_pi(n).map(|v| v as f64).ok_or_else(|| {
            if n < 0 {
                CalcError::Domain("primepi needs a non-negative integer".into())
            } else {
                CalcError::Overflow
            }
        }),
        _ => {
            if n < 1 {
                return Err(CalcError::Domain(format!(
                    "{name} needs a positive integer"
                )));
            }
            if n == 1 {
                // totient(1)=1, mobius(1)=1, divcount(1)=1,
                // divsum(1)=1 by the empty-product convention.
                return Ok(1.0);
            }
            let factors = prime_factorization(n as u64).ok_or(CalcError::Overflow)?;
            let value: i128 = match name {
                "totient" => {
                    let mut acc = n as i128;
                    for (p, _) in &factors {
                        acc = acc / *p as i128 * (*p as i128 - 1);
                    }
                    acc
                }
                "mobius" => {
                    if factors.iter().any(|(_, e)| *e > 1) {
                        0
                    } else if factors.len() % 2 == 0 {
                        1
                    } else {
                        -1
                    }
                }
                "divcount" => factors.iter().map(|(_, e)| *e as i128 + 1).product(),
                // divsum: product of (p^(e+1)-1)/(p-1), exact
                // in i128; the true sigma can pass 2^53 for
                // highly abundant n near the cap, which is
                // Overflow rather than a rounded answer.
                _ => {
                    let mut acc: i128 = 1;
                    for (p, e) in &factors {
                        let mut term: i128 = 1;
                        let mut pow: i128 = 1;
                        for _ in 0..*e {
                            pow *= *p as i128;
                            term += pow;
                        }
                        acc *= term;
                    }
                    acc
                }
            };
            if value > MAX_EXACT_INT as i128 {
                return Err(CalcError::Overflow);
            }
            Ok(value as f64)
        }
    }
}

/// Error function, Abramowitz-Stegun 7.1.26
/// (|error| <= 1.5e-7), odd extension for negatives.
fn erf(x: f64) -> f64 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let x = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let y = 1.0
        - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t
            * (-x * x).exp();
    sign * y
}

/// Log-gamma for x > 0 (Lanczos, same coefficients as
/// [`gamma`]); non-positive is a domain error rather than the
/// complex branch. Lets factorials past f64 range stay
/// representable in log space.
pub fn lgamma(x: f64) -> Result<f64, CalcError> {
    if x <= 0.0 {
        return Err(CalcError::Domain("lgamma needs a positive value".into()));
    }
    const C: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    let z = x - 1.0;
    let mut acc = C[0];
    for (i, c) in C.iter().enumerate().skip(1) {
        acc += c / (z + i as f64);
    }
    let t = z + 7.5;
    let v = 0.5 * (2.0 * std::f64::consts::PI).ln() + (z + 0.5) * t.ln() - t + acc.ln();
    if v.is_finite() {
        Ok(v)
    } else {
        Err(CalcError::Overflow)
    }
}

/// Gamma function via the Lanczos approximation (g = 7,
/// 9 coefficients; reflection for x < 0.5). Poles at
/// non-positive integers are a domain error.
pub fn gamma(x: f64) -> Result<f64, CalcError> {
    if x <= 0.0 && x.fract() == 0.0 {
        return Err(CalcError::Domain(
            "gamma has poles at non-positive integers".into(),
        ));
    }
    // Magnitude in log space (reflection for x < 0.5), so
    // finite boundary values (gamma(171.5), gamma(-170.5))
    // are computed instead of rejected by a threshold, and
    // only a truly out-of-range magnitude is Overflow.
    let (ln_mag, sign) = if x < 0.5 {
        let s = (std::f64::consts::PI * x).sin();
        (
            std::f64::consts::PI.ln() - s.abs().ln() - lgamma(1.0 - x)?,
            if s < 0.0 { -1.0 } else { 1.0 },
        )
    } else {
        (lgamma(x)?, 1.0)
    };
    if ln_mag > f64::MAX.ln() {
        return Err(CalcError::Overflow);
    }
    let v = sign * ln_mag.exp();
    if v.is_nan() {
        Err(CalcError::Domain("gamma is not real there".into()))
    } else if v.is_infinite() {
        Err(CalcError::Overflow)
    } else {
        Ok(v)
    }
}

/// Factorial: exact product for non-negative integers up to 170,
/// gamma(v + 1) for other values (so 0.5! = sqrt(pi) / 2).
/// Negative integers are poles and a domain error.
pub fn factorial(v: f64) -> Result<f64, CalcError> {
    if v < 0.0 && v.fract() == 0.0 {
        return Err(CalcError::Domain(
            "factorial of a negative integer is undefined".into(),
        ));
    }
    if v >= 0.0 && v.fract() == 0.0 && v <= 170.0 {
        let mut acc = 1.0f64;
        let mut n = 2.0;
        while n <= v {
            acc *= n;
            n += 1.0;
        }
        Ok(acc)
    } else {
        gamma(v + 1.0)
    }
}

/// Evaluate a complete expression. Trailing garbage is an error.
pub fn evaluate(input: &str, mode: AngleMode) -> Result<f64, CalcError> {
    evaluate_inner(input, mode, None)
}

/// Evaluate an expression in the variable `x` (graphing tab):
/// `x` is the variable, implicit multiplication works (`2x`,
/// `3(x+1)`), and `exp` still lexes as the function.
pub fn evaluate_with_x(input: &str, mode: AngleMode, x: f64) -> Result<f64, CalcError> {
    evaluate_inner(input, mode, Some(x))
}

fn evaluate_inner(input: &str, mode: AngleMode, var_x: Option<f64>) -> Result<f64, CalcError> {
    let toks = tokenize(input, var_x.is_some())?;
    if toks.is_empty() {
        return Err(CalcError::Empty);
    }
    let mut parser = Parser {
        toks,
        pos: 0,
        mode,
        var_x,
    };
    let v = parser.expr()?;
    if parser.pos != parser.toks.len() {
        return Err(match parser.peek() {
            Some(Tok::RParen) => CalcError::UnbalancedParen,
            Some(t) => CalcError::UnexpectedChar(tok_char(t), parser.pos),
            None => CalcError::UnexpectedEnd,
        });
    }
    if v.is_nan() {
        Err(CalcError::Domain("result is not a real number".into()))
    } else if v.is_infinite() {
        Err(CalcError::Overflow)
    } else {
        Ok(v)
    }
}

/// Display formatting: thousands separators, float-noise trimmed,
/// scientific notation outside [1e-9, 1e16).
pub fn format_number(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    if !v.is_finite() {
        return "Error".into();
    }
    let a = v.abs();
    if a >= 1e16 || a < 1e-9 {
        let s = format!("{v:.10e}");
        // Trim mantissa zeros: 1.5000000000e16 -> 1.5e16
        if let Some((mant, exp)) = s.split_once('e') {
            let mant = mant.trim_end_matches('0').trim_end_matches('.');
            return format!("{mant}e{exp}");
        }
        return s;
    }
    if v.fract() == 0.0 {
        return group_integer(&format!("{}", v as i64));
    }
    // ~12 significant digits: hides binary float noise
    // (0.1+0.2 -> 0.3) without 15-digit history entries.
    let int_digits = a.log10().floor().max(0.0) as usize + 1;
    let decimals = 12usize.saturating_sub(int_digits);
    let s = format!("{v:.decimals$}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    let (sign, rest) = match s.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", s),
    };
    match rest.split_once('.') {
        Some((int, frac)) => format!("{sign}{}.{frac}", group_integer(int)),
        None => format!("{sign}{}", group_integer(rest)),
    }
}

fn group_integer(digits: &str) -> String {
    let (sign, digits) = match digits.strip_prefix('-') {
        Some(d) => ("-", d),
        None => ("", digits),
    };
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    format!("{sign}{out}")
}

/// Plain (ungrouped, re-parseable) form used when chaining results
/// back into the expression line.
pub fn plain_number(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    // Shortest round-trip form: chaining a result or recalling
    // memory preserves the full f64, never a 12-decimal-place
    // truncation that drifts from the history value.
    let a = v.abs();
    if a >= 1e16 || a < 1e-4 {
        format!("{v:e}")
    } else {
        format!("{v}")
    }
}

/// Pretty display form of an ASCII expression: × ÷ − with spaces
/// around binary operators. Display only; storage stays ASCII.
pub fn prettify(expr: &str) -> String {
    let mut out = String::with_capacity(expr.len() + 8);
    let chars: Vec<char> = expr.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '*' => out.push_str(" × "),
            '/' => out.push_str(" ÷ "),
            '+' => {
                // Exponent sign hugs (1e+16 is one number).
                if i > 0 && matches!(chars[i - 1], 'e' | 'E') {
                    out.push('+');
                } else {
                    out.push_str(" + ");
                }
            }
            '-' => {
                // Unary minus (start, after '(' / ',' / operator,
                // or exponent sign) hugs.
                let prev = chars[..i].iter().rev().find(|p| **p != ' ');
                match prev {
                    None | Some('(') | Some(',') | Some('+') | Some('-') | Some('*')
                    | Some('/') | Some('^') | Some('e') | Some('E') => out.push('-'),
                    _ => out.push_str(" - "),
                }
            }
            '^' => out.push('^'),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(s: &str) -> f64 {
        evaluate(s, AngleMode::Deg).unwrap()
    }
    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn arithmetic_and_precedence() {
        close(ev("2+3*4"), 14.0);
        close(ev("(2+3)*4"), 20.0);
        close(ev("2^3^2"), 512.0); // right-associative
        close(ev("-2^2"), -4.0);
        close(ev("2^-2"), 0.25);
        close(ev("10 mod 3"), 1.0);
        close(ev("10%3"), 1.0);
        close(ev("50%"), 0.5);
        close(ev("200+10%"), 200.1);
        close(ev("5!"), 120.0);
        close(ev("3!+1"), 7.0);
        close(ev("1,234+1"), 1235.0);
        close(ev("1.5e3"), 1500.0);
    }

    #[test]
    fn implicit_multiplication_and_constants() {
        close(ev("2pi"), 2.0 * std::f64::consts::PI);
        close(ev("3(1+2)"), 9.0);
        close(ev("(1+1)(2+2)"), 8.0);
        close(ev("2e"), 2.0 * std::f64::consts::E);
        close(ev("tau/2"), std::f64::consts::PI);
    }

    #[test]
    fn functions_and_angle_modes() {
        close(ev("sin(30)"), 0.5);
        close(ev("cos(60)"), 0.5);
        close(ev("asin(0.5)"), 30.0);
        close(evaluate("sin(pi/2)", AngleMode::Rad).unwrap(), 1.0);
        close(
            evaluate("asin(1)", AngleMode::Rad).unwrap(),
            std::f64::consts::FRAC_PI_2,
        );
        close(ev("sqrt(144)"), 12.0);
        close(ev("sqrt 16"), 4.0);
        close(ev("log(1000)"), 3.0);
        close(ev("ln(e)"), 1.0);
        close(ev("abs(-7)"), 7.0);
        close(ev("2sin(30)"), 1.0);
    }

    #[test]
    fn errors_are_typed() {
        assert_eq!(evaluate("", AngleMode::Deg), Err(CalcError::Empty));
        assert_eq!(
            evaluate("1/0", AngleMode::Deg),
            Err(CalcError::DivideByZero)
        );
        assert_eq!(
            evaluate("5 mod 0", AngleMode::Deg),
            Err(CalcError::DivideByZero)
        );
        assert!(matches!(
            evaluate("sqrt(-1)", AngleMode::Deg),
            Err(CalcError::Domain(_))
        ));
        assert!(matches!(
            evaluate("ln(0)", AngleMode::Deg),
            Err(CalcError::Domain(_))
        ));
        assert!(matches!(
            evaluate("(-8)^(1/3)", AngleMode::Deg),
            Err(CalcError::Domain(_))
        ));
        assert_eq!(
            evaluate("(1+2", AngleMode::Deg),
            Err(CalcError::UnbalancedParen)
        );
        assert_eq!(
            evaluate("1+2)", AngleMode::Deg),
            Err(CalcError::UnbalancedParen)
        );
        assert!(matches!(
            evaluate("foo(1)", AngleMode::Deg),
            Err(CalcError::UnknownName(_))
        ));
        assert_eq!(evaluate("171!", AngleMode::Deg), Err(CalcError::Overflow));
        // Non-integer factorial is gamma-based now, not an error.
        assert!(evaluate("2.5!", AngleMode::Deg).unwrap() > 3.0);
        assert!(evaluate("1+", AngleMode::Deg).is_err());
        assert!(evaluate("10^400", AngleMode::Deg).is_err());
    }

    #[test]
    fn formatting() {
        assert_eq!(format_number(0.0), "0");
        assert_eq!(format_number(1234567.0), "1,234,567");
        assert_eq!(format_number(-1234.5), "-1,234.5");
        assert_eq!(format_number(0.1 + 0.2), "0.3");
        assert_eq!(format_number(1.0 / 3.0), "0.33333333333");
        assert_eq!(format_number(1414.213_562_373_095), "1,414.21356237");
        assert_eq!(format_number(1.5e16), "1.5e16");
        assert_eq!(format_number(2.5e-10), "2.5e-10");
        assert_eq!(plain_number(1234.50), "1234.5");
        assert_eq!(prettify("12+7*(3-1)"), "12 + 7 × (3 - 1)");
        assert_eq!(prettify("-5+3"), "-5 + 3");
        // plain_number round-trips through the parser.
        for v in [0.0, -42.25, 1e17, std::f64::consts::PI] {
            close(ev(&plain_number(v)), v);
        }
    }
    #[test]
    fn gamma_factorial_and_new_functions() {
        close(ev("5!"), 120.0);
        close(ev("0!"), 1.0);
        // 0.5! = sqrt(pi)/2; gamma(0.5) = sqrt(pi).
        assert!((ev("0.5!") - std::f64::consts::PI.sqrt() / 2.0).abs() < 1e-12);
        assert!((ev("gamma(0.5)") - std::f64::consts::PI.sqrt()).abs() < 1e-12);
        close(ev("gamma(5)"), 24.0);
        assert!(evaluate("(-1)!", AngleMode::Deg).is_err());
        assert!(evaluate("gamma(0)", AngleMode::Deg).is_err());
        assert!(evaluate("171!", AngleMode::Deg).is_err());
        close(ev("phi*2"), 3.236_067_977_499_79);
        close(ev("trunc(-1.7)"), -1.0);
        close(ev("sign(-42)"), -1.0);
        assert!((ev("frac(1.25)") - 0.25).abs() < 1e-12);
        assert!((ev("asinh(sinh(2))") - 2.0).abs() < 1e-12);
        assert!(evaluate("acosh(0)", AngleMode::Deg).is_err());
        assert!(evaluate("atanh(1)", AngleMode::Deg).is_err());
    }

    #[test]
    fn multi_arg_functions() {
        close(ev("min(3,1,2)"), 1.0);
        close(ev("max(3,1+4,2)"), 5.0);
        close(ev("min(7)"), 7.0);
        close(ev("2*max(3,4)+1"), 9.0);
        close(ev("max(min(9,5),2)"), 5.0);
        close(ev("gcd(48,36)"), 12.0);
        close(ev("gcd(48,36,30)"), 6.0);
        close(ev("gcd(-48,36)"), 12.0);
        close(ev("gcd(0,5)"), 5.0);
        close(ev("gcd(0,0)"), 0.0);
        close(ev("lcm(4,6)"), 12.0);
        close(ev("lcm(4,6,8)"), 24.0);
        close(ev("lcm(0,5)"), 0.0);
        close(ev("ncr(10,3)"), 120.0);
        close(ev("ncr(52,5)"), 2_598_960.0);
        close(ev("ncr(5,0)"), 1.0);
        close(ev("ncr(5,7)"), 0.0);
        close(ev("npr(10,3)"), 720.0);
        close(ev("npr(5,5)"), 120.0);
        close(ev("hypot(3,4)"), 5.0);
        close(ev("hypot(2,3,6)"), 7.0);
        close(ev("atan2(1,1)"), 45.0);
        close(ev("atan2(1,-1)"), 135.0);
        close(
            evaluate("atan2(1,0)", AngleMode::Rad).unwrap(),
            std::f64::consts::FRAC_PI_2,
        );
        close(ev("logb(8,2)"), 3.0);
        close(ev("logb(1000,10)"), 3.0);
        close(ev("nthroot(27,3)"), 3.0);
        close(ev("nthroot(-27,3)"), -3.0);
        close(ev("nthroot(16,2)"), 4.0);
        close(ev("pow(2,10)"), 1024.0);
        close(ev("2min(3,4)"), 6.0);
        close(ev("min(50%,1)"), 0.5);
        close(ev("max(10%3,0)"), 1.0);
        close(ev("ncr(5!,2)"), 7140.0);
        // Graphing variable inside multi-arg calls.
        close(
            evaluate_with_x("min(x,0)+max(x,0)", AngleMode::Rad, -3.0).unwrap(),
            -3.0,
        );
    }

    #[test]
    fn comma_separator_vs_thousands() {
        // Thousands grouping still works outside multi-arg calls
        // and inside single-argument calls / plain parentheses.
        close(ev("1,234+1"), 1235.0);
        close(ev("sqrt(1,234)"), 1234f64.sqrt());
        close(ev("min((1,234),5)"), 5.0);
        close(ev("max(sqrt(1,234),40)"), 40.0);
        close(ev("min(sqrt(1,234),40)"), 1234f64.sqrt());
        // Inside a multi-arg call the comma separates, even when
        // the next argument has three digits.
        close(ev("min(1,234)"), 1.0);
        close(ev("max(1234,567)"), 1234.0);
        close(ev("min(2,300)"), 2.0);
        // Grouping outside multi-arg calls is the pre-existing
        // behaviour, even with a short final group.
        close(ev("2,3"), 23.0);
        // A comma that neither groups nor separates is an
        // error, not silently skipped.
        assert!(evaluate("2,+3", AngleMode::Deg).is_err());
        assert!(evaluate("min(2,3),4", AngleMode::Deg).is_err());
    }

    #[test]
    fn multi_arg_errors_are_typed() {
        for expr in [
            "min()",
            "min 2",
            "atan2(1)",
            "atan2(1,2,3)",
            "logb(8)",
            "hypot(3)",
            "gcd(6)",
            "min(1,)",
            "min(,1)",
        ] {
            assert!(
                matches!(
                    evaluate(expr, AngleMode::Deg),
                    Err(CalcError::WrongArity(_)) | Err(CalcError::UnexpectedChar(',', _))
                ),
                "{expr}: {:?}",
                evaluate(expr, AngleMode::Deg)
            );
        }
        for expr in [
            "gcd(1.5,3)",
            "lcm(2.5,5)",
            "ncr(-1,2)",
            "ncr(5,1.5)",
            "atan2(0,0)",
            "logb(8,1)",
            "logb(-8,2)",
            "logb(8,-2)",
            "nthroot(-16,2)",
            "nthroot(16,0)",
            "pow(-8,1/3)",
        ] {
            assert!(
                matches!(evaluate(expr, AngleMode::Deg), Err(CalcError::Domain(_))),
                "{expr}: {:?}",
                evaluate(expr, AngleMode::Deg)
            );
        }
        // Overflow is reported, not infinity.
        assert_eq!(
            evaluate("ncr(10000,5000)", AngleMode::Deg),
            Err(CalcError::Overflow)
        );
        assert_eq!(
            evaluate("npr(171,171)", AngleMode::Deg),
            Err(CalcError::Overflow)
        );
        assert_eq!(
            evaluate("lcm(9007199254740992,3)", AngleMode::Deg),
            Err(CalcError::Overflow)
        );
        assert_eq!(
            evaluate("pow(10,400)", AngleMode::Deg),
            Err(CalcError::Overflow)
        );
    }

    #[test]
    fn reciprocal_trig_and_hyperbolic() {
        close(ev("sec(60)"), 2.0);
        close(ev("csc(30)"), 2.0);
        close(ev("cot(45)"), 1.0);
        close(ev("asec(2)"), 60.0);
        close(ev("acsc(2)"), 30.0);
        close(ev("acot(1)"), 45.0);
        close(ev("acot(0)"), 90.0);
        close(ev("acot(-1)"), 135.0);
        close(
            evaluate("asec(2)", AngleMode::Rad).unwrap(),
            std::f64::consts::FRAC_PI_3,
        );
        close(ev("sech(0)"), 1.0);
        assert!((ev("csch(1)") - 1.0 / 1.0f64.sinh()).abs() < 1e-12);
        assert!((ev("coth(1)") - 1.0 / 1.0f64.tanh()).abs() < 1e-12);
        for expr in [
            "sec(90)",
            "csc(0)",
            "cot(0)",
            "cot(180)",
            "asec(0.5)",
            "acsc(0)",
            "csch(0)",
            "coth(0)",
        ] {
            assert!(
                matches!(evaluate(expr, AngleMode::Deg), Err(CalcError::Domain(_))),
                "{expr}: {:?}",
                evaluate(expr, AngleMode::Deg)
            );
        }
    }

    #[test]
    fn aliases_conversions_and_constant() {
        close(ev("log10(1000)"), 3.0);
        close(ev("exp2(10)"), 1024.0);
        assert!((ev("expm1(1)") - (std::f64::consts::E - 1.0)).abs() < 1e-12);
        assert!((ev("log1p(e-1)") - 1.0).abs() < 1e-12);
        // Small-argument precision the naive forms lose.
        assert!((ev("expm1(1e-12)") - 1e-12).abs() < 1e-24);
        assert!((ev("log1p(1e-12)") - 1e-12).abs() < 1e-24);
        close(ev("deg(pi)"), 180.0);
        close(ev("rad(180)"), std::f64::consts::PI);
        // Conversion ignores the angle mode by definition.
        close(evaluate("deg(pi)", AngleMode::Rad).unwrap(), 180.0);
        assert!((ev("egamma") - 0.577_215_664_901_532_9).abs() < 1e-15);
        assert!(matches!(
            evaluate("log1p(-1)", AngleMode::Deg),
            Err(CalcError::Domain(_))
        ));
        assert!(matches!(
            evaluate("log10(0)", AngleMode::Deg),
            Err(CalcError::Domain(_))
        ));
    }

    #[test]
    fn aggregate_multi_arg_functions() {
        close(ev("sum(1,2,3,4)"), 10.0);
        close(ev("sum(7)"), 7.0);
        close(ev("mean(2,4,9)"), 5.0);
        close(ev("avg(2,4,9)"), 5.0);
        close(ev("product(2,3,4)"), 24.0);
        close(ev("median(9,1,5)"), 5.0);
        close(ev("median(4,1,3,2)"), 2.5);
        close(ev("median(7)"), 7.0);
        close(ev("clamp(15,0,10)"), 10.0);
        close(ev("clamp(-3,0,10)"), 0.0);
        close(ev("clamp(5,0,10)"), 5.0);
        close(ev("2sum(1,2)"), 6.0);
        // Overflow-safe aggregates: cancellation and huge means.
        close(ev("sum(1e308,1e308,-1e308)"), 1e308);
        close(ev("mean(1e308,1e308)"), 1e308);
        close(ev("median(1e308,1e308)"), 1e308);
        close(ev("product(1e308,10,0)"), 0.0);
        assert_eq!(
            evaluate("sum(1e308,1e308)", AngleMode::Deg),
            Err(CalcError::Overflow)
        );
        assert_eq!(
            evaluate("product(1e308,10)", AngleMode::Deg),
            Err(CalcError::Overflow)
        );
        assert!(matches!(
            evaluate("clamp(1,10,0)", AngleMode::Deg),
            Err(CalcError::Domain(_))
        ));
        assert!(matches!(
            evaluate("clamp(1,2)", AngleMode::Deg),
            Err(CalcError::WrongArity(_))
        ));
        assert!(matches!(
            evaluate("sum()", AngleMode::Deg),
            Err(CalcError::WrongArity(_))
        ));
    }

    #[test]
    fn intermediate_overflow_is_not_laundered() {
        for expr in [
            "min(10^400,5)",
            "min(exp(1000),5)",
            "min(1e400,5)",
            "1e308*10/10",
            "1e308+1e308-1e308",
            "pow(0,-1)",
            "0^-1",
            "sqrt(exp(1000))",
        ] {
            assert_eq!(
                evaluate(expr, AngleMode::Deg),
                Err(CalcError::Overflow),
                "{expr}"
            );
        }
    }

    #[test]
    fn evaluate_with_variable_x() {
        let f = |s: &str, x: f64| evaluate_with_x(s, AngleMode::Rad, x).unwrap();
        close(f("x^2+2x+1", 3.0), 16.0);
        close(f("3(x-1)", 4.0), 9.0);
        close(f("exp(x)", 0.0), 1.0);
        close(f("sin(x)", 0.0), 0.0);
        assert!(evaluate_with_x("1/x", AngleMode::Rad, 0.0).is_err());
        // Without a variable, x stays multiplication / unknown.
        close(ev("2x3"), 6.0);
    }
    #[test]
    fn erf_sinc_lgamma_mod_rem() {
        let ev = |e: &str| evaluate(e, AngleMode::Rad).unwrap();
        assert!((ev("erf(1)") - 0.8427007929497149).abs() < 2e-7);
        assert!((ev("erfc(0)") - 1.0).abs() < 2e-7);
        assert!((ev("erf(-1)") + ev("erf(1)")).abs() < 1e-12);
        assert_eq!(ev("sinc(0)"), 1.0);
        assert!(ev("sinc(1)").abs() < 1e-15);
        assert!((ev("lgamma(5)") - 24.0f64.ln()).abs() < 1e-12);
        assert!(evaluate("lgamma(0)", AngleMode::Rad).is_err());
        assert_eq!(ev("mod(-7, 3)"), 2.0);
        assert_eq!(ev("rem(-7, 3)"), -1.0);
        assert!(evaluate("mod(7, 0)", AngleMode::Rad).is_err());
    }
    #[test]
    fn audit_boundary_fixes() {
        close(ev("coth(1000)"), 1.0);
        close(ev("coth(-1000)"), -1.0);
        assert!(ev("gamma(171.5)").is_finite());
        assert!(ev("170.5!").is_finite());
        let g = ev("gamma(-170.5)");
        assert!(g != 0.0 && g.abs() < 1e-300, "{g}");
        close(ev("product(1e308,10,1e-308)"), 10.0);
        close(ev("sum(1e308,-1e308,1)"), 1.0);
        close(ev("mean(1e308,1e308)"), 1e308);
        // plain_number round-trips exactly.
        for v in [std::f64::consts::PI, 1.2345e-9, 1e20, -42.5, 1e-300] {
            assert_eq!(plain_number(v).parse::<f64>().unwrap(), v);
        }
        assert_eq!(prettify("1.5e-5"), "1.5e-5");
        assert_eq!(prettify("min(2,-3)"), "min(2,-3)");
    }

    #[test]
    fn number_theory_functions() {
        let ev = |s: &str| evaluate(s, AngleMode::Deg).unwrap();
        assert_eq!(ev("isprime(2)"), 1.0);
        assert_eq!(ev("isprime(1)"), 0.0);
        assert_eq!(ev("isprime(0)"), 0.0);
        assert_eq!(ev("isprime(-7)"), 0.0);
        assert_eq!(ev("isprime(561)"), 0.0); // Carmichael number
        assert_eq!(ev("isprime(41041)"), 0.0); // Carmichael number
        assert_eq!(ev("isprime(999999937)"), 1.0);
        // Largest prime below 2^53 is 9007199254740881.
        assert_eq!(ev("isprime(9007199254740881)"), 1.0);
        assert_eq!(ev("isprime(9007199254740991)"), 0.0);
        assert_eq!(ev("nextprime(100)"), 101.0);
        assert_eq!(ev("nextprime(101)"), 103.0); // strictly above
        assert_eq!(ev("nextprime(-5)"), 2.0);
        assert_eq!(ev("nextprime(2)"), 3.0);
        assert_eq!(ev("prevprime(100)"), 97.0);
        assert_eq!(ev("prevprime(101)"), 97.0); // strictly below
        assert_eq!(ev("prevprime(3)"), 2.0);
        assert!(evaluate("prevprime(2)", AngleMode::Deg).is_err());
        assert!(evaluate("isprime(2.5)", AngleMode::Deg).is_err());
        assert!(evaluate("isprime(9007199254740994)", AngleMode::Deg).is_err());
        // powmod: Fermat little theorem and negative base.
        assert_eq!(ev("powmod(2, 10, 1000)"), 24.0);
        assert_eq!(ev("powmod(123456, 1000002, 1000003)"), 1.0);
        assert_eq!(ev("powmod(-3, 3, 7)"), 1.0); // -27 mod 7
        assert_eq!(ev("powmod(5, 0, 7)"), 1.0);
        assert_eq!(ev("powmod(5, 3, 1)"), 0.0);
        assert!(evaluate("powmod(2, -1, 7)", AngleMode::Deg).is_err());
        assert!(evaluate("powmod(2, 3, 0)", AngleMode::Deg).is_err());
        assert!(evaluate("powmod(2, 3)", AngleMode::Deg).is_err());
        // modinv round-trips and refuses non-coprime pairs.
        assert_eq!(ev("modinv(3, 7)"), 5.0);
        assert_eq!(ev("modinv(-3, 7)"), 2.0);
        assert_eq!(
            ev("modinv(1234567, 1000000007) * 1234567 mod 1000000007"),
            1.0
        );
        assert_eq!(ev("modinv(5, 1)"), 0.0);
        assert!(evaluate("modinv(6, 9)", AngleMode::Deg).is_err());
        assert!(evaluate("modinv(3, -7)", AngleMode::Deg).is_err());
        assert!(is_function("isprime") && is_multi_arg_function("powmod"));
    }

    #[test]
    fn factorisation_and_number_theory() {
        assert_eq!(prime_factorization(1), None);
        assert_eq!(prime_factorization(0), None);
        assert_eq!(prime_factorization(360), Some(vec![(2, 3), (3, 2), (5, 1)]));
        assert_eq!(prime_factorization(97), Some(vec![(97, 1)]));
        // Product of two ~1e6 primes: Pollard rho, not trial
        // division to sqrt.
        assert_eq!(
            prime_factorization(999_983 * 999_979),
            Some(vec![(999_979, 1), (999_983, 1)])
        );
        // Semiprime near the exact-integer cap.
        let big = 999_999_937u64 * 1_000_003; // both prime
        assert_eq!(
            prime_factorization(big),
            Some(vec![(1_000_003, 1), (999_999_937, 1)])
        );
        assert_eq!(ev("totient(1)"), 1.0);
        assert_eq!(ev("totient(36)"), 12.0);
        assert_eq!(ev("totient(97)"), 96.0);
        assert_eq!(ev("mobius(1)"), 1.0);
        assert_eq!(ev("mobius(30)"), -1.0); // 2*3*5, three primes
        assert_eq!(ev("mobius(6)"), 1.0);
        assert_eq!(ev("mobius(12)"), 0.0); // squared prime divides
        assert_eq!(ev("divcount(360)"), 24.0);
        assert_eq!(ev("divcount(1)"), 1.0);
        assert_eq!(ev("divsum(28)"), 56.0); // perfect number
        assert_eq!(ev("divsum(1)"), 1.0);
        // Hostile arguments refuse, never panic or round.
        for bad in [
            "totient(0)",
            "totient(-5)",
            "mobius(2.5)",
            "divcount(9007199254740994)",
            "divsum(0)",
        ] {
            assert!(evaluate(bad, AngleMode::Deg).is_err(), "{bad}");
        }
        assert!(is_function("totient") && is_function("primepi"));
    }

    #[test]
    fn fib_and_primepi() {
        assert_eq!(ev("fib(0)"), 0.0);
        assert_eq!(ev("fib(1)"), 1.0);
        assert_eq!(ev("fib(10)"), 55.0);
        assert_eq!(ev("fib(78)"), 8_944_394_323_791_464.0);
        // fib(79) passes 2^53: Overflow, not a rounded value.
        assert!(evaluate("fib(79)", AngleMode::Deg).is_err());
        assert!(evaluate("fib(-1)", AngleMode::Deg).is_err());
        assert!(evaluate("fib(1e9)", AngleMode::Deg).is_err());
        assert_eq!(ev("primepi(0)"), 0.0);
        assert_eq!(ev("primepi(1)"), 0.0);
        assert_eq!(ev("primepi(2)"), 1.0);
        assert_eq!(ev("primepi(100)"), 25.0);
        assert_eq!(ev("primepi(1000)"), 168.0);
        assert_eq!(prime_pi(1_000_000), Some(78_498));
        assert_eq!(prime_pi(100_000_000), Some(5_761_455));
        assert_eq!(prime_pi(-1), None);
        assert_eq!(prime_pi(MAX_PRIMEPI_N + 1), None);
        assert!(evaluate("primepi(-3)", AngleMode::Deg).is_err());
        assert!(evaluate("primepi(2.5)", AngleMode::Deg).is_err());
    }

    #[test]
    fn leap6_special_functions_and_stats() {
        let close = |expr: &str, want: f64| {
            let got = ev(expr);
            assert!((got - want).abs() < 1e-10, "{expr} = {got}, want {want}");
        };
        close("digamma(1)", -0.5772156649015329);
        close("psi(1)", -0.5772156649015329);
        close("trigamma(1)", std::f64::consts::PI.powi(2) / 6.0);
        close("lambertw(e)", 1.0);
        close("besselj0(0)", 1.0);
        close("besselj1(1)", 0.4400505857449335);
        close("besseli0(0)", 1.0);
        close("zeta(2)", std::f64::consts::PI.powi(2) / 6.0);
        close("zeta(3)", 1.2020569031595942);
        close("apery", 1.2020569031595942);
        close("catalan", 0.915965594177219);
        close("dilog(1)", std::f64::consts::PI.powi(2) / 6.0);
        close("harmonic(4)", 25.0 / 12.0);
        close("beta(2,3)", 1.0 / 12.0);
        close("ibeta(0.5,2,2)", 0.5);
        close("gammainc(1,2)", 1.0 - (-2.0f64).exp());
        close("roundto(3.14159,2)", 3.14);
        close("roundto(1234.5,-2)", 1200.0);
        close("pctchange(80,100)", 25.0);
        close("lerp(0,10,0.25)", 2.5);
        // Population variance/sd of 2,4,4,4,5,5,7,9 is 4/2.
        close("variance(2,4,4,4,5,5,7,9)", 4.0);
        close("stdev(2,4,4,4,5,5,7,9)", 2.0);
        close("mode(1,2,2,3,3)", 2.0); // smallest mode
        close("range(3,9,4)", 6.0);
        close("geomean(2,8)", 4.0);
        close("harmmean(2,2)", 2.0);
        close("rms(3,4)", 12.5f64.sqrt());
        // Huge cancelling values: stdev stays finite, variance
        // honestly overflows.
        assert!(ev("stdev(1e308,-1e308)").is_finite());
        assert!(evaluate("variance(1e308,-1e308)", AngleMode::Deg).is_err());
        for bad in [
            "digamma(0)",
            "lambertw(-1)",
            "zeta(1)",
            "beta(-1,2)",
            "ibeta(2,1,1)",
            "gammainc(0,1)",
            "roundto(1.5,99)",
            "pctchange(0,5)",
            "geomean(-2,8)",
            "harmmean(0,2)",
            "harmonic(2.5)",
            "harmonic(-1)",
        ] {
            assert!(evaluate(bad, AngleMode::Deg).is_err(), "{bad}");
        }
        assert!(is_function("digamma") && is_multi_arg_function("beta"));
        assert!(is_multi_arg_function("variance"));
    }
    #[test]
    fn leap18_19_20_engine_functions() {
        let ev = |e: &str| evaluate(e, AngleMode::Rad).unwrap();
        assert!((ev("airyai(0)") - 0.355_028_053_887_817).abs() < 1e-12);
        assert!((ev("ellipk(0)") - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        assert!((ev("ellipe(1)") - 1.0).abs() < 1e-12);
        assert!((ev("fresnelc(0)")).abs() < 1e-15);
        assert!((ev("si(0)")).abs() < 1e-15);
        assert!((ev("dawson(0)")).abs() < 1e-15);
        // eta(1) = ln 2; hurwitzzeta(2, 1) = pi^2/6.
        assert!((ev("eta(1)") - std::f64::consts::LN_2).abs() < 1e-12);
        assert!((ev("hurwitzzeta(2,1)") - std::f64::consts::PI.powi(2) / 6.0).abs() < 1e-10);
        // P2(x) = (3x^2 - 1)/2; H2(x) = 4x^2 - 2; L1(x) = 1 - x.
        assert!((ev("legendrep(2,0.5)") - (-0.125)).abs() < 1e-12);
        assert!((ev("hermite(2,1)") - 2.0).abs() < 1e-12);
        assert!((ev("laguerre(1,3)") - (-2.0)).abs() < 1e-12);
        assert!((ev("bvncdf(0,0,0)") - 0.25).abs() < 1e-6);
        assert_eq!(ev("kepler(0,0.5)"), 0.0);
        // Implicit multiplication and graphing x still work.
        assert!((ev("2airyai(0)") - 2.0 * 0.355_028_053_887_817).abs() < 1e-12);
        for bad in [
            "airyai(100)",
            "fresnelc(100)",
            "expinte1(0)",
            "expinte1(-1)",
            "ci(0)",
            "eta(0)",
            "ellipk(1)",
            "ellipk(-0.5)",
            "hurwitzzeta(1,1)",
            "hurwitzzeta(2,0)",
            "legendrep(2.5,0.5)",
            "legendrep(-1,0.5)",
            "legendrep(501,0.5)",
            "hermite(2)",
            "bvncdf(0,0,1)",
            "bvncdf(0,0)",
            "kepler(1,1)",
            "kepler(1,-0.5)",
        ] {
            assert!(evaluate(bad, AngleMode::Rad).is_err(), "{bad}");
        }
        assert!(is_function("airyai") && is_multi_arg_function("legendrep"));
        assert!(is_multi_arg_function("bvncdf") && is_function("kepler"));
    }
}
