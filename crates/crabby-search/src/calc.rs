//! Small arithmetic evaluator for the calculator provider:
//! `+ - * / % ^`, parentheses, unary minus, postfix `%`
//! (percent), constants `pi`/`e`, and `sqrt/abs/round/floor/
//! ceil/ln/log10/sin/cos/tan`. No variables, no units — the
//! full Crabby Calculator owns those; this is the overlay's
//! quick-answer path. Pure Rust, zero dependencies.

/// Evaluate `expr`; `None` if it is not a well-formed
/// arithmetic expression (so plain search text never becomes a
/// bogus calculator result).
pub fn evaluate(expr: &str) -> Option<f64> {
    let s = expr.trim().trim_start_matches('=').trim();
    if s.is_empty() || !s.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    // Only arithmetic characters / known names may appear.
    let mut p = Parser {
        chars: s.chars().collect(),
        pos: 0,
    };
    let v = p.expr()?;
    p.ws();
    if p.pos != p.chars.len() || !v.is_finite() {
        return None;
    }
    Some(v)
}

/// True when the query looks like arithmetic worth offering as
/// a calculator result (contains an operator or a function, so
/// a bare number stays a search).
pub fn looks_like_math(query: &str) -> bool {
    let q = query.trim();
    if q.starts_with('=') {
        return evaluate(q).is_some();
    }
    let has_op = q.chars().any(|c| "+-*/^%()".contains(c));
    let has_fn = ["sqrt", "abs", "round", "floor", "ceil", "ln", "log10", "sin", "cos", "tan"]
        .iter()
        .any(|f| q.to_ascii_lowercase().contains(f));
    (has_op || has_fn) && evaluate(q).is_some()
}

/// Format a result the way the overlay shows/copies it.
pub fn format_result(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let mut s = format!("{v:.10}");
    while s.contains('.') && s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }
    fn peek(&mut self) -> Option<char> {
        self.ws();
        self.chars.get(self.pos).copied()
    }
    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        loop {
            if self.eat('+') {
                v += self.term()?;
            } else if self.eat('-') {
                v -= self.term()?;
            } else {
                return Some(v);
            }
        }
    }
    fn term(&mut self) -> Option<f64> {
        let mut v = self.factor()?;
        loop {
            if self.eat('*') || self.eat('x') && self.prev_is_value() {
                v *= self.factor()?;
            } else if self.eat('/') {
                let d = self.factor()?;
                if d == 0.0 {
                    return None;
                }
                v /= d;
            } else if self.peek() == Some('%') {
                // Ambiguous: binary modulo vs postfix percent.
                // `a % b` (space after) is modulo; `a%` at end or
                // before an operator is percent, handled in atom.
                let save = self.pos;
                self.pos += 1;
                let spaced = self.chars.get(self.pos).is_some_and(|c| c.is_whitespace());
                if spaced {
                    let d = self.factor()?;
                    if d == 0.0 {
                        return None;
                    }
                    v %= d;
                } else {
                    self.pos = save;
                    return Some(v);
                }
            } else {
                return Some(v);
            }
        }
    }
    fn prev_is_value(&self) -> bool {
        // `2x3` multiplies; a leading `x` never reaches here
        // because factor() would have failed first.
        self.pos >= 2
    }
    fn factor(&mut self) -> Option<f64> {
        let base = self.unary()?;
        if self.eat('^') {
            let exp = self.factor()?; // right-associative
            Some(base.powf(exp))
        } else {
            Some(base)
        }
    }
    fn unary(&mut self) -> Option<f64> {
        if self.eat('-') {
            Some(-self.unary()?)
        } else if self.eat('+') {
            self.unary()
        } else {
            self.atom()
        }
    }
    fn atom(&mut self) -> Option<f64> {
        let mut v = match self.peek()? {
            '(' => {
                self.pos += 1;
                let v = self.expr()?;
                if !self.eat(')') {
                    return None;
                }
                v
            }
            c if c.is_ascii_digit() || c == '.' => {
                let start = self.pos;
                let mut seen_dot = false;
                while self.pos < self.chars.len() {
                    let c = self.chars[self.pos];
                    if c.is_ascii_digit() || c == '_' || c == ',' {
                        self.pos += 1;
                    } else if c == '.' && !seen_dot {
                        seen_dot = true;
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                let text: String = self.chars[start..self.pos]
                    .iter()
                    .filter(|c| **c != '_' && **c != ',')
                    .collect();
                text.parse::<f64>().ok()?
            }
            c if c.is_ascii_alphabetic() => {
                let start = self.pos;
                while self.pos < self.chars.len()
                    && (self.chars[self.pos].is_ascii_alphanumeric())
                {
                    self.pos += 1;
                }
                let name: String = self.chars[start..self.pos].iter().collect();
                match name.to_ascii_lowercase().as_str() {
                    "pi" => std::f64::consts::PI,
                    "e" => std::f64::consts::E,
                    "sqrt" | "abs" | "round" | "floor" | "ceil" | "ln" | "log10" | "sin"
                    | "cos" | "tan" => {
                        if !self.eat('(') {
                            return None;
                        }
                        let arg = self.expr()?;
                        if !self.eat(')') {
                            return None;
                        }
                        match name.to_ascii_lowercase().as_str() {
                            "sqrt" => arg.sqrt(),
                            "abs" => arg.abs(),
                            "round" => arg.round(),
                            "floor" => arg.floor(),
                            "ceil" => arg.ceil(),
                            "ln" => arg.ln(),
                            "log10" => arg.log10(),
                            "sin" => arg.sin(),
                            "cos" => arg.cos(),
                            _ => arg.tan(),
                        }
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        // Postfix percent: `50%` = 0.5 (not followed by a value).
        if self.peek() == Some('%') {
            let save = self.pos;
            self.pos += 1;
            let next_is_value = matches!(self.peek(), Some(c) if c.is_ascii_digit() || c == '(');
            let spaced_mod = self.chars.get(save + 1).is_some_and(|c| c.is_whitespace());
            if next_is_value && spaced_mod {
                self.pos = save; // leave for term() modulo
            } else if !spaced_mod || !next_is_value {
                v /= 100.0;
            } else {
                self.pos = save;
            }
        }
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic() {
        assert_eq!(evaluate("2+3*4"), Some(14.0));
        assert_eq!(evaluate("(2+3)*4"), Some(20.0));
        assert_eq!(evaluate("2^10"), Some(1024.0));
        assert_eq!(evaluate("128*46"), Some(5888.0));
        assert_eq!(evaluate("-5+3"), Some(-2.0));
        assert_eq!(evaluate("sqrt(144)"), Some(12.0));
        assert_eq!(evaluate("50%"), Some(0.5));
        assert_eq!(evaluate("10 % 3"), Some(1.0));
        assert_eq!(evaluate("1,000+1"), Some(1001.0));
        assert_eq!(evaluate("= 6*7"), Some(42.0));
    }

    #[test]
    fn rejects_non_math() {
        assert_eq!(evaluate("terminal"), None);
        assert_eq!(evaluate("2+"), None);
        assert_eq!(evaluate("1/0"), None);
        assert_eq!(evaluate(""), None);
        assert!(!looks_like_math("2026"));
        assert!(!looks_like_math("crabby files"));
        assert!(looks_like_math("12*9"));
        assert!(looks_like_math("=12"));
    }

    #[test]
    fn formatting() {
        assert_eq!(format_result(5888.0), "5888");
        assert_eq!(format_result(0.5), "0.5");
        assert_eq!(format_result(1.0 / 3.0), "0.3333333333");
    }
}
