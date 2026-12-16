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
//!
//! `%` is percent when it is not followed by an operand start
//! (`50%` = 0.5, `200+10%` = 200.1) and modulo when it is
//! (`10%3` = 1). The `mod` keyword is always modulo. Implicit
//! multiplication works before `(` and constants/functions
//! (`2pi`, `3(1+2)`, `2sin(30)`).
//!
//! Trig functions honour the angle mode; inverse trig returns in
//! the angle mode. All domain errors are typed, never NaN leaks:
//! a non-finite or NaN result is an error, not a display value.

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
            CalcError::DivideByZero => write!(f, "division by zero"),
            CalcError::Domain(what) => write!(f, "domain error: {what}"),
            CalcError::Overflow => write!(f, "result out of range"),
        }
    }
}

impl std::error::Error for CalcError {}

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
    LParen,
    RParen,
}

fn tokenize(input: &str, allow_x: bool) -> Result<Vec<Tok>, CalcError> {
    let chars: Vec<char> = input.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' | '\n' | ',' => i += 1, // commas: thousands separators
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
                toks.push(Tok::LParen);
                i += 1;
            }
            ')' => {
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
                    v += self.term()?;
                }
                Some(Tok::Minus) => {
                    self.bump();
                    v -= self.term()?;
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
                    v *= self.unary()?;
                }
                Some(Tok::Slash) => {
                    self.bump();
                    let d = self.unary()?;
                    if d == 0.0 {
                        return Err(CalcError::DivideByZero);
                    }
                    v /= d;
                }
                Some(Tok::Ident(name)) if name == "mod" => {
                    self.bump();
                    let d = self.unary()?;
                    if d == 0.0 {
                        return Err(CalcError::DivideByZero);
                    }
                    v %= d;
                }
                Some(Tok::Percent) if starts_operand(self.peek2()) => {
                    // Binary modulo: 10 % 3.
                    self.bump();
                    let d = self.unary()?;
                    if d == 0.0 {
                        return Err(CalcError::DivideByZero);
                    }
                    v %= d;
                }
                Some(Tok::LParen) | Some(Tok::Ident(_)) => {
                    // Implicit multiplication: 2(3+1), 2pi, 3sin(30).
                    v *= self.unary()?;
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
            Ok(v)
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
            "x" => {
                if let Some(v) = self.var_x {
                    return Ok(v);
                }
            }
            _ => {}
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
        Tok::LParen => '(',
        Tok::RParen => ')',
        Tok::Num(_) => '0',
        Tok::Ident(_) => 'a',
    }
}

pub fn is_function(name: &str) -> bool {
    matches!(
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
    )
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
        _ => return Err(CalcError::UnknownName(name.to_string())),
    };
    if v.is_nan() {
        Err(CalcError::Domain(format!(
            "{name}({x}) is not a real number"
        )))
    } else {
        Ok(v)
    }
}

/// Gamma function via the Lanczos approximation (g = 7,
/// 9 coefficients; reflection for x < 0.5). Poles at
/// non-positive integers are a domain error.
pub fn gamma(x: f64) -> Result<f64, CalcError> {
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
    if x <= 0.0 && x.fract() == 0.0 {
        return Err(CalcError::Domain(
            "gamma has poles at non-positive integers".into(),
        ));
    }
    if x > 171.0 {
        return Err(CalcError::Overflow);
    }
    let v = if x < 0.5 {
        // Reflection: Gamma(x) = pi / (sin(pi x) Gamma(1 - x)).
        let g = gamma(1.0 - x)?;
        std::f64::consts::PI / ((std::f64::consts::PI * x).sin() * g)
    } else {
        let z = x - 1.0;
        let mut acc = C[0];
        for (i, c) in C.iter().enumerate().skip(1) {
            acc += c / (z + i as f64);
        }
        let t = z + 7.5;
        (2.0 * std::f64::consts::PI).sqrt() * t.powf(z + 0.5) * (-t).exp() * acc
    };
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
    if v > 170.0 {
        return Err(CalcError::Overflow);
    }
    if v >= 0.0 && v.fract() == 0.0 {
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
    let a = v.abs();
    if a >= 1e16 || a < 1e-9 {
        return format!("{v:.12e}");
    }
    let s = format!("{v:.12}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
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
            '+' => out.push_str(" + "),
            '-' => {
                // Unary minus (start, or after '(' / operator) hugs.
                let prev = chars[..i].iter().rev().find(|p| **p != ' ');
                match prev {
                    None | Some('(') | Some('+') | Some('-') | Some('*') | Some('/')
                    | Some('^') => out.push('-'),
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
}
