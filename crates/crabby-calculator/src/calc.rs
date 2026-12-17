//! Keypad state machine. The calculator keeps one ASCII
//! expression string; keypad presses edit it token-wise, the
//! display shows a prettified form plus a live preview result,
//! and Equals evaluates through [`crate::engine`], records the
//! calculation on the history tape and seeds the next expression
//! with the result so operations chain.
//!
//! Function keys: pressed at the start of an operand they insert
//! `name(`; pressed after a complete operand they wrap the whole
//! current expression (`2+3` then `sqrt` -> `sqrt(2+3)`), which
//! matches how the value on screen is being transformed.
//! Multi-argument function keys (`min`, `hypot`, ...) follow the
//! same rule but leave the call open for the next argument:
//! `2+3` then `min` -> `min(2+3,`. The comma key only acts while
//! the innermost open parenthesis is a multi-argument call, so
//! it can never be mistaken for thousands grouping.

use crate::engine::{
    evaluate, format_number, is_multi_arg_function, plain_number, prettify, AngleMode, CalcError,
};

#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    pub expression: String,
    pub result: f64,
}

impl HistoryEntry {
    pub fn pretty_expression(&self) -> String {
        prettify(&self.expression)
    }
    pub fn pretty_result(&self) -> String {
        format_number(self.result)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Digit(u8),
    Dot,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    LParen,
    RParen,
    Percent,
    Factorial,
    Negate,
    Reciprocal,
    Square,
    Func(&'static str),
    /// Multi-argument function (`min`, `gcd`, `atan2`, ...):
    /// wraps the current expression as the first argument and
    /// appends the separator, or inserts an open call.
    MultiFunc(&'static str),
    /// Argument separator; only acts inside a multi-argument
    /// call (see [`Calculator::comma_available`]).
    Comma,
    Constant(&'static str),
    Equals,
    Clear,
    ClearEntry,
    Backspace,
    MemoryClear,
    MemoryRecall,
    MemoryAdd,
    MemorySub,
    MemoryStore,
    ToggleAngle,
}

pub const HISTORY_CAP: usize = 200;

#[derive(Clone, Debug)]
pub struct Calculator {
    expr: String,
    just_evaluated: bool,
    error: Option<String>,
    pub angle: AngleMode,
    pub history: Vec<HistoryEntry>,
    memory: f64,
    memory_set: bool,
}

impl Default for Calculator {
    fn default() -> Self {
        Self::new()
    }
}

impl Calculator {
    pub fn new() -> Self {
        Self {
            expr: String::new(),
            just_evaluated: false,
            error: None,
            angle: AngleMode::Deg,
            history: Vec::new(),
            memory: 0.0,
            memory_set: false,
        }
    }

    /// Seeded state for `--demo` / screenshot QA. Every entry is a
    /// real evaluated expression, and the UI labels demo mode.
    pub fn demo() -> Self {
        let mut c = Self::new();
        for e in ["48*15+120", "sqrt(2)*1000", "sin(30)+cos(60)", "15%*240"] {
            c.expr = e.to_string();
            c.press(Key::Equals);
        }
        c.memory = 42.0;
        c.memory_set = true;
        c.expr = "128*(45+17)-sqrt(144)".to_string();
        c.just_evaluated = false;
        c
    }

    pub fn expression(&self) -> &str {
        &self.expr
    }
    pub fn pretty_expression(&self) -> String {
        if self.expr.is_empty() {
            "0".into()
        } else {
            prettify(&self.expr)
        }
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn memory(&self) -> Option<f64> {
        self.memory_set.then_some(self.memory)
    }

    /// True when the comma key would insert an argument
    /// separator: the expression ends with an operand and the
    /// innermost open parenthesis belongs to a multi-argument
    /// function. Inside a nested single-argument call
    /// (`min(sqrt(4`), or outside any call, it is false, so the
    /// keypad comma never doubles as thousands grouping.
    pub fn comma_available(&self) -> bool {
        self.ends_with_operand() && innermost_open_is_multi_arg(&self.expr)
    }

    /// Live value of the current expression, if it evaluates.
    pub fn current_value(&self) -> Option<f64> {
        if self.expr.is_empty() {
            return Some(0.0);
        }
        evaluate(&self.expr, self.angle).ok()
    }

    /// Big display line: error, live preview, or 0.
    pub fn display(&self) -> String {
        if let Some(e) = &self.error {
            return e.clone();
        }
        match self.current_value() {
            Some(v) => format_number(v),
            None => "…".into(),
        }
    }

    /// Replace the expression (paste, history click, agent API).
    pub fn set_expression(&mut self, expr: &str) {
        self.expr = sanitize(expr);
        self.just_evaluated = false;
        self.error = None;
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    pub fn set_memory(&mut self, value: Option<f64>) {
        match value {
            Some(v) => {
                self.memory = v;
                self.memory_set = true;
            }
            None => {
                self.memory = 0.0;
                self.memory_set = false;
            }
        }
    }

    fn ends_with_operand(&self) -> bool {
        matches!(
            self.expr.chars().last(),
            Some(c) if c.is_ascii_digit() || c == '.' || c == ')' || c == '!' || c == '%'
        ) || ["pi", "tau", "phi", "egamma"]
            .iter()
            .any(|k| self.expr.ends_with(k))
            || (self.expr.ends_with('e')
                && !self.expr.ends_with("exp")
                && self
                    .expr
                    .chars()
                    .nth_back(1)
                    .map(|c| !c.is_ascii_alphabetic())
                    .unwrap_or(true))
    }

    fn start_fresh_if_evaluated(&mut self) {
        if self.just_evaluated {
            self.expr.clear();
            self.just_evaluated = false;
        }
        self.error = None;
    }

    pub fn press(&mut self, key: Key) {
        match key {
            Key::Digit(d) => {
                self.start_fresh_if_evaluated();
                // A lone leading zero is replaced, not extended.
                if self.current_number_token() == Some("0") {
                    self.expr.pop();
                }
                self.expr.push((b'0' + d.min(9)) as char);
            }
            Key::Dot => {
                self.start_fresh_if_evaluated();
                match self.current_number_token() {
                    Some(tok) if tok.contains('.') => {}
                    Some(_) => self.expr.push('.'),
                    None => self.expr.push_str("0."),
                }
            }
            Key::Add => self.binary_op('+'),
            Key::Sub => self.binary_op('-'),
            Key::Mul => self.binary_op('*'),
            Key::Div => self.binary_op('/'),
            Key::Pow => self.binary_op('^'),
            Key::Mod => {
                self.error = None;
                self.just_evaluated = false;
                if self.ends_with_operand() {
                    self.expr.push_str(" mod ");
                }
            }
            Key::LParen => {
                self.start_fresh_if_evaluated();
                self.expr.push('(');
            }
            Key::RParen => {
                self.error = None;
                let open = self.expr.matches('(').count();
                let close = self.expr.matches(')').count();
                if open > close && self.ends_with_operand() {
                    self.expr.push(')');
                    self.just_evaluated = false;
                }
            }
            Key::Percent => {
                self.error = None;
                if self.ends_with_operand() {
                    self.expr.push('%');
                    self.just_evaluated = false;
                }
            }
            Key::Factorial => {
                self.error = None;
                if self.ends_with_operand() {
                    self.expr.push('!');
                    self.just_evaluated = false;
                }
            }
            Key::Negate => {
                self.error = None;
                if self.expr.is_empty() {
                    self.expr.push('-');
                } else if let Some(rest) = self
                    .expr
                    .strip_prefix("-(")
                    .and_then(|r| r.strip_suffix(')'))
                {
                    self.expr = rest.to_string();
                } else if is_single_number(&self.expr) {
                    if let Some(rest) = self.expr.strip_prefix('-') {
                        self.expr = rest.to_string();
                    } else {
                        self.expr = format!("-{}", self.expr);
                    }
                } else {
                    self.expr = format!("-({})", self.expr);
                }
                self.just_evaluated = false;
            }
            Key::Reciprocal => {
                self.error = None;
                if !self.expr.is_empty() {
                    self.expr = format!("1/({})", self.expr);
                    self.just_evaluated = false;
                }
            }
            Key::Square => {
                self.error = None;
                if self.ends_with_operand() {
                    // Wrap so (2+3)² squares the sum, not the last term:
                    // only needed when the tail is not a single primary.
                    if is_single_primary(&self.expr) {
                        self.expr.push_str("^2");
                    } else {
                        self.expr = format!("({})^2", self.expr);
                    }
                    self.just_evaluated = false;
                }
            }
            Key::Func(name) => {
                self.error = None;
                if self.ends_with_operand() && !self.just_evaluated {
                    self.expr = format!("{name}({})", self.expr);
                } else if self.just_evaluated && !self.expr.is_empty() {
                    self.expr = format!("{name}({})", self.expr);
                    self.just_evaluated = false;
                } else {
                    self.expr.push_str(name);
                    self.expr.push('(');
                }
            }
            Key::MultiFunc(name) => {
                self.error = None;
                if self.ends_with_operand() && !self.expr.is_empty() {
                    // Current value becomes the first argument;
                    // the trailing comma readies the next one.
                    // Covers the just-evaluated result too.
                    self.expr = format!("{name}({},", self.expr);
                } else {
                    self.expr.push_str(name);
                    self.expr.push('(');
                }
                self.just_evaluated = false;
            }
            Key::Comma => {
                self.error = None;
                if self.comma_available() {
                    self.expr.push(',');
                    self.just_evaluated = false;
                }
            }
            Key::Constant(name) => {
                self.start_fresh_if_evaluated();
                self.expr.push_str(name);
            }
            Key::Equals => self.equals(),
            Key::Clear => {
                self.expr.clear();
                self.error = None;
                self.just_evaluated = false;
            }
            Key::ClearEntry => {
                self.error = None;
                self.just_evaluated = false;
                if let Some(tok) = self.current_number_token() {
                    let n = tok.len();
                    self.expr.truncate(self.expr.len() - n);
                } else {
                    self.expr.clear();
                }
            }
            Key::Backspace => {
                self.error = None;
                self.just_evaluated = false;
                self.backspace_token();
            }
            Key::MemoryClear => self.set_memory(None),
            Key::MemoryRecall => {
                if self.memory_set {
                    self.start_fresh_if_evaluated();
                    self.expr.push_str(&plain_number(self.memory));
                }
            }
            Key::MemoryStore => {
                if let Some(v) = self.current_value() {
                    self.set_memory(Some(v));
                }
            }
            Key::MemoryAdd => {
                if let Some(v) = self.current_value() {
                    self.set_memory(Some(self.memory + v));
                }
            }
            Key::MemorySub => {
                if let Some(v) = self.current_value() {
                    self.set_memory(Some(self.memory - v));
                }
            }
            Key::ToggleAngle => {
                self.angle = self.angle.toggled();
            }
        }
    }

    fn binary_op(&mut self, op: char) {
        self.error = None;
        if self.expr.is_empty() {
            if op == '-' {
                self.expr.push('-');
            }
            return;
        }
        self.just_evaluated = false;
        // Replace a trailing binary operator instead of stacking.
        let trimmed = self.expr.trim_end();
        if matches!(trimmed.chars().last(), Some('+' | '*' | '/' | '^'))
            || (trimmed.ends_with('-') && trimmed.len() > 1)
        {
            self.expr = trimmed[..trimmed.len() - 1].to_string();
            self.expr.push(op);
            return;
        }
        if trimmed.ends_with("mod") {
            self.expr = trimmed[..trimmed.len() - 3].trim_end().to_string();
            self.expr.push(op);
            return;
        }
        if self.ends_with_operand() || self.expr.ends_with('(') && op == '-' {
            self.expr.push(op);
        }
    }

    fn equals(&mut self) {
        if self.expr.is_empty() {
            return;
        }
        // Auto-close open parentheses, like most calculators.
        let open = self.expr.matches('(').count();
        let close = self.expr.matches(')').count();
        let mut full = self.expr.clone();
        for _ in close..open {
            full.push(')');
        }
        match evaluate(&full, self.angle) {
            Ok(v) => {
                self.history.push(HistoryEntry {
                    expression: full,
                    result: v,
                });
                if self.history.len() > HISTORY_CAP {
                    self.history.remove(0);
                }
                self.expr = plain_number(v);
                self.just_evaluated = true;
                self.error = None;
            }
            Err(e) => {
                self.error = Some(error_label(&e));
            }
        }
    }

    /// The number token currently being typed, if the expression
    /// ends with one.
    fn current_number_token(&self) -> Option<&str> {
        let bytes = self.expr.as_bytes();
        let mut i = bytes.len();
        while i > 0 && (bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'.') {
            i -= 1;
        }
        if i == bytes.len() {
            None
        } else {
            Some(&self.expr[i..])
        }
    }

    fn backspace_token(&mut self) {
        if self.expr.is_empty() {
            return;
        }
        // Whole-token removal for function names and ` mod `.
        for name in [
            "asec(", "acsc(", "acot(", "sech(", "csch(", "coth(", "log10(", "exp2(", "expm1(",
            "log1p(", "asin(", "acos(", "atan(", "sinh(", "cosh(", "tanh(", "sqrt(", "cbrt(",
            "log2(", "sec(", "csc(", "cot(", "deg(", "rad(", "sin(", "cos(", "tan(", "log(",
            "abs(", "exp(", "ln(", "nthroot(", "atan2(", "logb(", "hypot(", "clamp(", "median(",
            "product(", "mean(", "sum(", "avg(", "min(", "max(", "gcd(", "lcm(", "ncr(", "npr(",
            "pow(", "egamma", "phi", "pi", "tau",
        ] {
            if self.expr.ends_with(name) {
                self.expr.truncate(self.expr.len() - name.len());
                return;
            }
        }
        if self.expr.ends_with(" mod ") {
            self.expr.truncate(self.expr.len() - 5);
            return;
        }
        self.expr.pop();
    }

    /// Type a character (keyboard/paste path). Returns whether it
    /// was accepted into the expression.
    pub fn type_char(&mut self, c: char) -> bool {
        match c {
            '0'..='9' => self.press(Key::Digit(c as u8 - b'0')),
            '.' => self.press(Key::Dot),
            '+' => self.press(Key::Add),
            '-' | '−' => self.press(Key::Sub),
            '*' | '×' => self.press(Key::Mul),
            '/' | '÷' => self.press(Key::Div),
            '^' => self.press(Key::Pow),
            '(' => self.press(Key::LParen),
            ')' => self.press(Key::RParen),
            '%' => self.press(Key::Percent),
            ',' => {
                // Argument separator for multi-argument
                // functions (min(2,3)); the engine decides
                // whether a comma separates or groups thousands.
                self.error = None;
                self.just_evaluated = false;
                if self.ends_with_operand() {
                    self.expr.push(',');
                }
            }
            '!' => self.press(Key::Factorial),
            '=' | '\n' => self.press(Key::Equals),
            'a'..='z' | 'A'..='Z' => {
                self.start_fresh_if_evaluated();
                self.expr.push(c.to_ascii_lowercase());
            }
            ' ' => {}
            _ => return false,
        }
        true
    }
}

/// Whether the innermost unclosed `(` in `expr` directly
/// follows a multi-argument function name. Plain parentheses
/// and single-argument calls return false.
fn innermost_open_is_multi_arg(expr: &str) -> bool {
    let bytes = expr.as_bytes();
    let mut stack: Vec<bool> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => {
                // Identifier immediately before the paren, if any.
                let mut j = i;
                while j > 0 && (bytes[j - 1].is_ascii_alphanumeric() || bytes[j - 1] == b'_') {
                    j -= 1;
                }
                stack.push(j < i && is_multi_arg_function(&expr[j..i]));
            }
            b')' => {
                stack.pop();
            }
            _ => {}
        }
        i += 1;
    }
    stack.last().copied().unwrap_or(false)
}

fn is_single_number(expr: &str) -> bool {
    let s = expr.strip_prefix('-').unwrap_or(expr);
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || c == '.')
}

fn is_single_primary(expr: &str) -> bool {
    if is_single_number(expr) {
        return true;
    }
    // Fully parenthesised, or a single function call / constant.
    if expr.starts_with('(') && expr.ends_with(')') {
        let mut depth = 0i32;
        for (i, c) in expr.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 && i != expr.len() - 1 {
                        return false;
                    }
                }
                _ => {}
            }
        }
        return depth == 0;
    }
    matches!(expr, "pi" | "e" | "tau")
}

pub fn error_label(e: &CalcError) -> String {
    match e {
        CalcError::DivideByZero => "Cannot divide by zero".into(),
        CalcError::Overflow => "Result out of range".into(),
        CalcError::Domain(what) => format!("Domain error: {what}"),
        CalcError::UnbalancedParen => "Unbalanced parenthesis".into(),
        CalcError::UnknownName(n) => format!("Unknown name: {n}"),
        CalcError::WrongArity(what) => format!("Wrong arguments: {what}"),
        CalcError::Empty => "Nothing to calculate".into(),
        CalcError::UnexpectedEnd => "Incomplete expression".into(),
        CalcError::UnexpectedChar(c, _) => format!("Unexpected character: {c}"),
    }
}

/// Keep only characters the engine understands (paste path).
pub fn sanitize(input: &str) -> String {
    input
        .chars()
        .filter(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    '.' | '+' | '-' | '*' | '/' | '^' | '(' | ')' | '%' | '!' | ' ' | ','
                )
        })
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_str(c: &mut Calculator, s: &str) {
        for ch in s.chars() {
            c.type_char(ch);
        }
    }

    #[test]
    fn keypad_flow_and_chaining() {
        let mut c = Calculator::new();
        type_str(&mut c, "12+7");
        assert_eq!(c.display(), "19");
        c.press(Key::Equals);
        assert_eq!(c.display(), "19");
        assert_eq!(c.history.len(), 1);
        assert_eq!(c.history[0].expression, "12+7");
        // Operator chains from the result.
        type_str(&mut c, "*2=");
        assert_eq!(c.display(), "38");
        // Digit after equals starts fresh.
        type_str(&mut c, "5");
        assert_eq!(c.expression(), "5");
    }

    #[test]
    fn editing_rules() {
        let mut c = Calculator::new();
        type_str(&mut c, "007");
        assert_eq!(c.expression(), "7");
        type_str(&mut c, "..5");
        assert_eq!(c.expression(), "7.5");
        c.press(Key::Backspace);
        assert_eq!(c.expression(), "7.");
        c.press(Key::ClearEntry);
        assert_eq!(c.expression(), "");
        type_str(&mut c, "12+34");
        c.press(Key::ClearEntry);
        assert_eq!(c.expression(), "12+");
        // Operator replacement.
        type_str(&mut c, "*");
        assert_eq!(c.expression(), "12*");
        c.press(Key::Clear);
        assert_eq!(c.expression(), "");
        assert_eq!(c.display(), "0");
    }

    #[test]
    fn scientific_wrapping() {
        let mut c = Calculator::new();
        type_str(&mut c, "2+3");
        c.press(Key::Square);
        assert_eq!(c.expression(), "(2+3)^2");
        c.press(Key::Equals);
        assert_eq!(c.display(), "25");
        c.press(Key::Clear);
        type_str(&mut c, "9+7");
        c.press(Key::Func("sqrt"));
        assert_eq!(c.expression(), "sqrt(9+7)");
        assert_eq!(c.display(), "4");
        // Function at operand start inserts an open call; equals
        // auto-closes the parenthesis.
        c.press(Key::Clear);
        c.press(Key::Func("sin"));
        type_str(&mut c, "30");
        c.press(Key::Equals);
        assert_eq!(c.history.last().unwrap().expression, "sin(30)");
        assert_eq!(c.display(), "0.5");
    }

    #[test]
    fn negate_percent_reciprocal() {
        let mut c = Calculator::new();
        type_str(&mut c, "50");
        c.press(Key::Percent);
        assert_eq!(c.display(), "0.5");
        c.press(Key::Clear);
        type_str(&mut c, "5");
        c.press(Key::Negate);
        assert_eq!(c.expression(), "-5");
        c.press(Key::Negate);
        assert_eq!(c.expression(), "5");
        c.press(Key::Reciprocal);
        assert_eq!(c.expression(), "1/(5)");
        assert_eq!(c.display(), "0.2");
    }

    #[test]
    fn memory_and_angle() {
        let mut c = Calculator::new();
        type_str(&mut c, "40+2");
        c.press(Key::MemoryStore);
        assert_eq!(c.memory(), Some(42.0));
        c.press(Key::Clear);
        type_str(&mut c, "8");
        c.press(Key::MemoryAdd);
        assert_eq!(c.memory(), Some(50.0));
        c.press(Key::Clear);
        c.press(Key::MemoryRecall);
        assert_eq!(c.expression(), "50");
        c.press(Key::MemoryClear);
        assert_eq!(c.memory(), None);
        assert_eq!(c.angle, AngleMode::Deg);
        c.press(Key::ToggleAngle);
        assert_eq!(c.angle, AngleMode::Rad);
    }

    #[test]
    fn errors_surface_and_recover() {
        let mut c = Calculator::new();
        type_str(&mut c, "1/0=");
        assert_eq!(c.error(), Some("Cannot divide by zero"));
        assert_eq!(c.history.len(), 0);
        // Typing a digit clears the error and starts over.
        type_str(&mut c, "9");
        assert_eq!(c.error(), None);
    }

    #[test]
    fn multi_arg_typing_paste_and_backspace() {
        let mut c = Calculator::new();
        type_str(&mut c, "min(9,4)+max(1,2)=");
        assert_eq!(c.display(), "6");
        assert_eq!(c.history.last().unwrap().expression, "min(9,4)+max(1,2)");
        // Paste path keeps the separator comma.
        c.set_expression("gcd(48, 36)");
        assert_eq!(c.display(), "12");
        // Backspace removes a multi-arg function name whole.
        c.clear_history();
        c.press(Key::Clear);
        type_str(&mut c, "nthroot(");
        c.press(Key::Backspace);
        assert_eq!(c.expression(), "");
    }

    #[test]
    fn multi_arg_keys_wrap_insert_and_separate() {
        let mut c = Calculator::new();
        // At an operand start the key inserts an open call; the
        // comma key separates arguments, equals auto-closes.
        c.press(Key::MultiFunc("hypot"));
        type_str(&mut c, "3");
        assert!(c.comma_available());
        c.press(Key::Comma);
        type_str(&mut c, "4");
        c.press(Key::Equals);
        assert_eq!(c.history.last().unwrap().expression, "hypot(3,4)");
        assert_eq!(c.display(), "5");
        // After equals, the result becomes the first argument.
        c.press(Key::MultiFunc("min"));
        assert_eq!(c.expression(), "min(5,");
        type_str(&mut c, "9");
        c.press(Key::Comma);
        type_str(&mut c, "2=");
        assert_eq!(c.display(), "2");
        // After a complete expression it wraps as first argument.
        c.press(Key::Clear);
        type_str(&mut c, "48+12");
        c.press(Key::MultiFunc("gcd"));
        assert_eq!(c.expression(), "gcd(48+12,");
        type_str(&mut c, "45=");
        assert_eq!(c.display(), "15");
        // Nested: comma belongs to the innermost multi-arg call,
        // and is inert inside a nested single-argument call.
        c.press(Key::Clear);
        c.press(Key::MultiFunc("max"));
        c.press(Key::Func("sqrt"));
        type_str(&mut c, "16");
        assert!(!c.comma_available(), "inside sqrt( the comma is inert");
        c.press(Key::Comma);
        assert_eq!(c.expression(), "max(sqrt(16");
        c.press(Key::RParen);
        assert!(c.comma_available());
        c.press(Key::Comma);
        type_str(&mut c, "3=");
        assert_eq!(c.display(), "4");
        // Outside any call the comma key does nothing (typed
        // commas still group thousands through type_char).
        c.press(Key::Clear);
        type_str(&mut c, "1234");
        assert!(!c.comma_available());
        c.press(Key::Comma);
        assert_eq!(c.expression(), "1234");
        // After an operator the key inserts an open call inline.
        c.press(Key::Clear);
        type_str(&mut c, "1+");
        c.press(Key::MultiFunc("ncr"));
        type_str(&mut c, "5");
        c.press(Key::Comma);
        type_str(&mut c, "2=");
        assert_eq!(c.display(), "11");
    }

    #[test]
    fn new_function_tokens_edit_whole() {
        let mut c = Calculator::new();
        type_str(&mut c, "clamp(15,0,10)=");
        assert_eq!(c.display(), "10");
        c.press(Key::Clear);
        type_str(&mut c, "sec(");
        c.press(Key::Backspace);
        assert_eq!(c.expression(), "");
        type_str(&mut c, "egamma");
        c.press(Key::Backspace);
        assert_eq!(c.expression(), "");
        // phi/egamma count as operands for postfix keys.
        type_str(&mut c, "phi");
        c.press(Key::Factorial);
        assert_eq!(c.expression(), "phi!");
    }

    #[test]
    fn demo_is_real_evaluated_state() {
        let c = Calculator::demo();
        assert_eq!(c.history.len(), 4);
        assert_eq!(c.memory(), Some(42.0));
        assert_eq!(c.display(), "7,924");
    }
}
