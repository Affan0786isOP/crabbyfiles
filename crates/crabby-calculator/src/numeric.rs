//! Exact and bounded numerics (Leap-4): interval arithmetic
//! with directed-rounding bounds, exact rational arithmetic,
//! complex arithmetic, small dense matrices, polynomial
//! evaluation/fitting, and safeguarded root finding. Leap-5 adds applied
//! numerics: QR/Cholesky/symmetric-eigen factorisations,
//! polynomial arithmetic and real-root isolation,
//! interpolation, one-dimensional optimisation, and
//! FFT-based convolution.
//!
//! Everything here is pure `std`, allocation-bounded, and
//! hostile-input safe: non-finite values, overflow, singular
//! systems and oversized inputs produce `None`/`Err`, never a
//! panic. Caps are explicit constants so callers (GUI, agent
//! facade) can state the limits honestly.

use crate::engine::{evaluate_with_x, AngleMode};

/// Largest matrix dimension (rows or columns) accepted.
pub const MAX_MATRIX_DIM: usize = 32;
/// Largest polynomial degree accepted for evaluation/fitting.
pub const MAX_POLY_DEGREE: usize = 64;
/// Largest degree for least-squares polynomial regression.
pub const MAX_REGRESSION_DEGREE: usize = 10;
/// Largest dataset accepted by polynomial regression.
pub const MAX_REGRESSION_POINTS: usize = 10_000;
/// Iteration cap for safeguarded root finding.
pub const MAX_ROOT_ITERATIONS: usize = 200;
/// Largest |exponent| for exact rational / interval powers.
pub const MAX_POWER_EXPONENT: i32 = 64;
/// Longest rational literal accepted by [`Rational::parse`].
pub const MAX_RATIONAL_LITERAL_BYTES: usize = 128;

// ---------- directed rounding helpers ----------

/// Next representable f64 strictly above `v` (toward +inf).
/// `next_up(inf) = inf`, `next_up(NaN) = NaN`.
pub fn next_up(v: f64) -> f64 {
    if v.is_nan() || v == f64::INFINITY {
        return v;
    }
    if v == 0.0 {
        return f64::from_bits(1); // smallest positive subnormal
    }
    let bits = v.to_bits();
    // Sign-magnitude layout: for positive floats the next value
    // up is bits+1; for negative floats it is bits-1.
    if v > 0.0 {
        f64::from_bits(bits + 1)
    } else {
        f64::from_bits(bits - 1)
    }
}

/// Next representable f64 strictly below `v` (toward -inf).
pub fn next_down(v: f64) -> f64 {
    -next_up(-v)
}

fn widen_down(v: f64, steps: u32) -> f64 {
    let mut v = v;
    for _ in 0..steps {
        v = next_down(v);
    }
    v
}

fn widen_up(v: f64, steps: u32) -> f64 {
    let mut v = v;
    for _ in 0..steps {
        v = next_up(v);
    }
    v
}

// ---------- interval arithmetic ----------

/// A closed interval `[lo, hi]` with `lo <= hi`, both finite.
///
/// Arithmetic widens each result outward by one ulp on each
/// side (directed rounding), so the true real-valued result
/// of an operation on any points in the operands is contained
/// in the returned interval, up to the correctly-rounded
/// assumption for the underlying f64 operation. Monotonic
/// transcendentals (`exp`, `ln`, `sqrt`) widen by two ulps
/// because libm results are not guaranteed correctly rounded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Interval {
    pub lo: f64,
    pub hi: f64,
}

impl Interval {
    /// `None` unless both bounds are finite and `lo <= hi`.
    pub fn new(lo: f64, hi: f64) -> Option<Interval> {
        (lo.is_finite() && hi.is_finite() && lo <= hi).then_some(Interval { lo, hi })
    }

    /// Degenerate interval `[v, v]`; `None` if `v` non-finite.
    pub fn point(v: f64) -> Option<Interval> {
        Interval::new(v, v)
    }

    /// Interval of radius `radius` around `center` (a
    /// measurement with an error bound). Bounds are widened
    /// outward so the stated radius is honoured exactly.
    pub fn around(center: f64, radius: f64) -> Option<Interval> {
        if !center.is_finite() || !radius.is_finite() || radius < 0.0 {
            return None;
        }
        Interval::new(next_down(center - radius), next_up(center + radius))
    }

    pub fn width(self) -> f64 {
        self.hi - self.lo
    }

    /// Overflow-safe midpoint.
    pub fn mid(self) -> f64 {
        self.lo / 2.0 + self.hi / 2.0
    }

    pub fn contains(self, v: f64) -> bool {
        v.is_finite() && self.lo <= v && v <= self.hi
    }

    pub fn contains_zero(self) -> bool {
        self.lo <= 0.0 && 0.0 <= self.hi
    }

    /// Smallest interval containing both operands.
    pub fn hull(self, other: Interval) -> Interval {
        Interval {
            lo: self.lo.min(other.lo),
            hi: self.hi.max(other.hi),
        }
    }

    /// Intersection, or `None` when disjoint.
    pub fn intersect(self, other: Interval) -> Option<Interval> {
        Interval::new(self.lo.max(other.lo), self.hi.min(other.hi))
    }

    fn bounded(lo: f64, hi: f64) -> Option<Interval> {
        // Overflow to +/-inf is an honest failure, not a bound
        // we can state with finite endpoints.
        Interval::new(next_down(lo), next_up(hi))
    }

    pub fn add(self, other: Interval) -> Option<Interval> {
        Interval::bounded(self.lo + other.lo, self.hi + other.hi)
    }

    pub fn sub(self, other: Interval) -> Option<Interval> {
        Interval::bounded(self.lo - other.hi, self.hi - other.lo)
    }

    pub fn neg(self) -> Interval {
        Interval {
            lo: -self.hi,
            hi: -self.lo,
        }
    }

    pub fn mul(self, other: Interval) -> Option<Interval> {
        let products = [
            self.lo * other.lo,
            self.lo * other.hi,
            self.hi * other.lo,
            self.hi * other.hi,
        ];
        if products.iter().any(|p| p.is_nan()) {
            return None;
        }
        let lo = products.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = products.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        Interval::bounded(lo, hi)
    }

    /// `None` when the divisor contains zero (the quotient is
    /// then unbounded / two rays, not one finite interval).
    pub fn div(self, other: Interval) -> Option<Interval> {
        if other.contains_zero() {
            return None;
        }
        self.mul(other.reciprocal()?)
    }

    pub fn reciprocal(self) -> Option<Interval> {
        if self.contains_zero() {
            return None;
        }
        Interval::bounded(1.0 / self.hi, 1.0 / self.lo)
    }

    pub fn abs(self) -> Interval {
        if self.contains_zero() {
            Interval {
                lo: 0.0,
                hi: self.lo.abs().max(self.hi.abs()),
            }
        } else {
            Interval {
                lo: self.lo.abs().min(self.hi.abs()),
                hi: self.lo.abs().max(self.hi.abs()),
            }
        }
    }

    /// Integer power. Negative exponents go through the
    /// reciprocal, so a zero-containing base fails honestly.
    pub fn pow_int(self, n: i32) -> Option<Interval> {
        if n.unsigned_abs() > MAX_POWER_EXPONENT as u32 {
            return None;
        }
        if n == 0 {
            return Interval::point(1.0);
        }
        if n < 0 {
            return self.pow_int(-n)?.reciprocal();
        }
        let (lo, hi) = if n % 2 == 1 {
            (self.lo.powi(n), self.hi.powi(n))
        } else if self.contains_zero() {
            (0.0, self.lo.powi(n).max(self.hi.powi(n)))
        } else {
            let a = self.lo.powi(n);
            let b = self.hi.powi(n);
            (a.min(b), a.max(b))
        };
        Interval::bounded(lo, hi)
    }

    /// `None` when any part of the interval is negative.
    pub fn sqrt(self) -> Option<Interval> {
        if self.lo < 0.0 {
            return None;
        }
        Interval::new(widen_down(self.lo.sqrt(), 2), widen_up(self.hi.sqrt(), 2))
    }

    pub fn exp(self) -> Option<Interval> {
        Interval::new(widen_down(self.lo.exp(), 2), widen_up(self.hi.exp(), 2))
    }

    /// `None` unless the whole interval is positive.
    pub fn ln(self) -> Option<Interval> {
        if self.lo <= 0.0 {
            return None;
        }
        Interval::new(widen_down(self.lo.ln(), 2), widen_up(self.hi.ln(), 2))
    }

    /// Evaluate `expr` (in `x`) over this interval by sampling
    /// is NOT sound, so this is deliberately absent; see
    /// [`Interval::sin`] for the one periodic case we bound.
    pub fn sin(self) -> Option<Interval> {
        // Width >= one full period covers the whole range.
        if self.width() >= std::f64::consts::TAU {
            return Interval::new(-1.0, 1.0);
        }
        let mut lo = self.lo.sin().min(self.hi.sin());
        let mut hi = self.lo.sin().max(self.hi.sin());
        // Interior extrema at pi/2 + k*pi.
        let start = ((self.lo - std::f64::consts::FRAC_PI_2) / std::f64::consts::PI).ceil();
        let end = ((self.hi - std::f64::consts::FRAC_PI_2) / std::f64::consts::PI).floor();
        if start <= end {
            // At least one extremum inside; parity decides which.
            // Two or more cover both.
            if end - start >= 1.0 {
                lo = -1.0;
                hi = 1.0;
            } else if (start as i64).rem_euclid(2) == 0 {
                hi = 1.0;
            } else {
                lo = -1.0;
            }
        }
        Interval::new(widen_down(lo.max(-1.0), 2), widen_up(hi.min(1.0), 2)).map(|i| Interval {
            lo: i.lo.max(-1.0),
            hi: i.hi.min(1.0),
        })
    }
}

// ---------- exact rational arithmetic ----------

fn gcd_i128(mut a: i128, mut b: i128) -> i128 {
    a = a.unsigned_abs() as i128;
    b = b.unsigned_abs() as i128;
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

/// An exact rational `num / den`, always normalised:
/// `den > 0`, `gcd(|num|, den) = 1`, zero is `0/1`.
///
/// Backed by `i128`; every operation is checked and returns
/// `None` on overflow rather than wrapping. Cross-cancelling
/// before multiplying keeps intermediate values small, so
/// overflow only happens when the reduced result itself is
/// near the `i128` range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rational {
    num: i128,
    den: i128,
}

impl Rational {
    pub fn new(num: i128, den: i128) -> Option<Rational> {
        if den == 0 {
            return None;
        }
        if num == 0 {
            return Some(Rational { num: 0, den: 1 });
        }
        let g = gcd_i128(num, den);
        let (mut n, mut d) = (num / g, den / g);
        if d < 0 {
            n = n.checked_neg()?;
            d = d.checked_neg()?;
        }
        Some(Rational { num: n, den: d })
    }

    pub fn from_int(v: i128) -> Rational {
        Rational { num: v, den: 1 }
    }

    pub fn numerator(self) -> i128 {
        self.num
    }

    pub fn denominator(self) -> i128 {
        self.den
    }

    pub fn is_integer(self) -> bool {
        self.den == 1
    }

    pub fn is_zero(self) -> bool {
        self.num == 0
    }

    /// Parse `"p/q"`, an integer, or a finite decimal with an
    /// optional exponent (`"-1.25"`, `"3e-2"`, `".5"`). The
    /// decimal form is exact: `0.1` parses to `1/10`, not to
    /// the binary approximation. Input is length-capped and
    /// digit-capped; anything else returns `None`.
    pub fn parse(text: &str) -> Option<Rational> {
        let text = text.trim();
        if text.is_empty() || text.len() > MAX_RATIONAL_LITERAL_BYTES {
            return None;
        }
        if let Some((p, q)) = text.split_once('/') {
            let num: i128 = p.trim().parse().ok()?;
            let den: i128 = q.trim().parse().ok()?;
            return Rational::new(num, den);
        }
        let (mantissa, exp) = match text.split_once(['e', 'E']) {
            Some((m, e)) => (m, e.parse::<i32>().ok()?),
            None => (text, 0),
        };
        if exp.abs() > 36 {
            return None;
        }
        let (sign, digits_part) = match mantissa.strip_prefix('-') {
            Some(rest) => (-1i128, rest),
            None => (1i128, mantissa.strip_prefix('+').unwrap_or(mantissa)),
        };
        let (int_part, frac_part) = match digits_part.split_once('.') {
            Some((i, f)) => (i, f),
            None => (digits_part, ""),
        };
        if int_part.is_empty() && frac_part.is_empty() {
            return None;
        }
        if !int_part.bytes().all(|b| b.is_ascii_digit())
            || !frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let digits = format!("{int_part}{frac_part}");
        if digits.len() > 38 {
            return None;
        }
        let mut num: i128 = digits.parse().ok()?;
        num = num.checked_mul(sign)?;
        // value = num * 10^(exp - frac_len)
        let scale = exp - frac_part.len() as i32;
        if scale >= 0 {
            let mul = 10i128.checked_pow(scale as u32)?;
            Rational::new(num.checked_mul(mul)?, 1)
        } else {
            let den = 10i128.checked_pow((-scale) as u32)?;
            Rational::new(num, den)
        }
    }

    /// Nearest f64 (may overflow to infinity for huge values
    /// near the i128 range; that is reported, not hidden).
    pub fn to_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }

    pub fn neg(self) -> Option<Rational> {
        Some(Rational {
            num: self.num.checked_neg()?,
            den: self.den,
        })
    }

    pub fn abs(self) -> Option<Rational> {
        Some(Rational {
            num: self.num.checked_abs()?,
            den: self.den,
        })
    }

    pub fn reciprocal(self) -> Option<Rational> {
        Rational::new(self.den, self.num)
    }

    pub fn add(self, other: Rational) -> Option<Rational> {
        // Add over the lcm of the denominators.
        let g = gcd_i128(self.den, other.den);
        let (d1, d2) = (self.den / g, other.den / g);
        let num = self
            .num
            .checked_mul(d2)?
            .checked_add(other.num.checked_mul(d1)?)?;
        let den = d1.checked_mul(other.den)?;
        Rational::new(num, den)
    }

    pub fn sub(self, other: Rational) -> Option<Rational> {
        self.add(other.neg()?)
    }

    pub fn mul(self, other: Rational) -> Option<Rational> {
        // Cross-cancel first: num1 with den2, num2 with den1.
        let g1 = gcd_i128(self.num, other.den);
        let g2 = gcd_i128(other.num, self.den);
        let num = (self.num / g1).checked_mul(other.num / g2)?;
        let den = (self.den / g2).checked_mul(other.den / g1)?;
        Rational::new(num, den)
    }

    pub fn div(self, other: Rational) -> Option<Rational> {
        self.mul(other.reciprocal()?)
    }

    pub fn pow_int(self, n: i32) -> Option<Rational> {
        if n.unsigned_abs() > MAX_POWER_EXPONENT as u32 {
            return None;
        }
        if n < 0 {
            return self.reciprocal()?.pow_int(-n);
        }
        Rational::new(
            self.num.checked_pow(n as u32)?,
            self.den.checked_pow(n as u32)?,
        )
    }

    /// Floor (greatest integer <= self). `None` only for the
    /// unrepresentable `i128::MIN`-adjacent corner, which the
    /// normal form cannot actually produce; kept checked.
    pub fn floor(self) -> Option<i128> {
        let q = self.num.div_euclid(self.den);
        Some(q)
    }

    pub fn ceil(self) -> Option<i128> {
        let q = self.num.div_euclid(self.den);
        if self.num.rem_euclid(self.den) == 0 {
            Some(q)
        } else {
            q.checked_add(1)
        }
    }

    /// Mediant `(a+c)/(b+d)` — lies strictly between two
    /// distinct rationals; the Farey/Stern-Brocot step.
    pub fn mediant(self, other: Rational) -> Option<Rational> {
        Rational::new(
            self.num.checked_add(other.num)?,
            self.den.checked_add(other.den)?,
        )
    }

    /// Decimal expansion to `places` digits after the point,
    /// truncated (not rounded), computed exactly by long
    /// division. `places` is capped at 200.
    pub fn to_decimal_string(self, places: usize) -> Option<String> {
        if places > 200 {
            return None;
        }
        let sign = if self.num < 0 { "-" } else { "" };
        let n = self.num.checked_abs()?;
        let int_part = n / self.den;
        let mut rem = n % self.den;
        if places == 0 {
            return Some(format!("{sign}{int_part}"));
        }
        let mut frac = String::with_capacity(places);
        for _ in 0..places {
            rem = rem.checked_mul(10)?;
            frac.push(char::from_digit((rem / self.den) as u32, 10)?);
            rem %= self.den;
        }
        Some(format!("{sign}{int_part}.{frac}"))
    }
}

impl PartialOrd for Rational {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Rational {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // Compare a/b with c/d via a*d vs c*b, cancelling the
        // shared denominator factor first to delay overflow.
        // Denominators are positive. If the products still
        // overflow i128, fall back to comparing via f64 with
        // a tie-break on the exact cross difference sign of
        // the reduced fractions (documented approximation in
        // an unreachable-for-normalised-small-values corner).
        let g = gcd_i128(self.den, other.den);
        let lhs = self.num.checked_mul(other.den / g);
        let rhs = other.num.checked_mul(self.den / g);
        match (lhs, rhs) {
            (Some(l), Some(r)) => l.cmp(&r),
            _ => self
                .to_f64()
                .partial_cmp(&other.to_f64())
                .unwrap_or(std::cmp::Ordering::Equal),
        }
    }
}

impl std::fmt::Display for Rational {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.den == 1 {
            write!(f, "{}", self.num)
        } else {
            write!(f, "{}/{}", self.num, self.den)
        }
    }
}

// ---------- complex arithmetic ----------

/// A complex number with finite parts. Operations return
/// `None` when the result would be non-finite, instead of
/// silently propagating inf/NaN.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Complex {
    pub re: f64,
    pub im: f64,
}

impl Complex {
    pub fn new(re: f64, im: f64) -> Option<Complex> {
        (re.is_finite() && im.is_finite()).then_some(Complex { re, im })
    }

    pub fn from_polar(r: f64, theta: f64) -> Option<Complex> {
        if !r.is_finite() || !theta.is_finite() || r < 0.0 {
            return None;
        }
        Complex::new(r * theta.cos(), r * theta.sin())
    }

    fn finite(re: f64, im: f64) -> Option<Complex> {
        Complex::new(re, im)
    }

    pub fn add(self, o: Complex) -> Option<Complex> {
        Complex::finite(self.re + o.re, self.im + o.im)
    }

    pub fn sub(self, o: Complex) -> Option<Complex> {
        Complex::finite(self.re - o.re, self.im - o.im)
    }

    pub fn mul(self, o: Complex) -> Option<Complex> {
        Complex::finite(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }

    /// Division via Smith's algorithm (scales by the larger
    /// denominator component) to avoid spurious overflow.
    pub fn div(self, o: Complex) -> Option<Complex> {
        if o.re == 0.0 && o.im == 0.0 {
            return None;
        }
        let (re, im) = if o.re.abs() >= o.im.abs() {
            let r = o.im / o.re;
            let d = o.re + o.im * r;
            ((self.re + self.im * r) / d, (self.im - self.re * r) / d)
        } else {
            let r = o.re / o.im;
            let d = o.im + o.re * r;
            ((self.re * r + self.im) / d, (self.im * r - self.re) / d)
        };
        Complex::finite(re, im)
    }

    pub fn conj(self) -> Complex {
        Complex {
            re: self.re,
            im: -self.im,
        }
    }

    /// Modulus via `hypot` (no spurious overflow).
    pub fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }

    /// Principal argument in (-pi, pi].
    pub fn arg(self) -> f64 {
        self.im.atan2(self.re)
    }

    pub fn pow_int(self, n: i32) -> Option<Complex> {
        if n.unsigned_abs() > MAX_POWER_EXPONENT as u32 {
            return None;
        }
        if n == 0 {
            return Complex::new(1.0, 0.0);
        }
        if n < 0 {
            return Complex::new(1.0, 0.0)?.div(self.pow_int(-n)?);
        }
        // Binary exponentiation.
        let mut result = Complex::new(1.0, 0.0)?;
        let mut base = self;
        let mut e = n as u32;
        while e > 0 {
            if e & 1 == 1 {
                result = result.mul(base)?;
            }
            e >>= 1;
            if e > 0 {
                base = base.mul(base)?;
            }
        }
        Some(result)
    }

    pub fn exp(self) -> Option<Complex> {
        let r = self.re.exp();
        Complex::finite(r * self.im.cos(), r * self.im.sin())
    }

    /// Principal logarithm; `None` at zero.
    pub fn ln(self) -> Option<Complex> {
        let r = self.abs();
        if r == 0.0 {
            return None;
        }
        Complex::finite(r.ln(), self.arg())
    }

    /// Principal square root.
    pub fn sqrt(self) -> Option<Complex> {
        let r = self.abs().sqrt();
        let half = self.arg() / 2.0;
        Complex::finite(r * half.cos(), r * half.sin())
    }

    /// The `n` distinct n-th roots, principal root first.
    /// `n` capped at 360 (a full turn of roots is plenty for
    /// a calculator display).
    pub fn nth_roots(self, n: u32) -> Option<Vec<Complex>> {
        if n == 0 || n > 360 {
            return None;
        }
        let r = self.abs().powf(1.0 / n as f64);
        let base = self.arg() / n as f64;
        let step = std::f64::consts::TAU / n as f64;
        let mut roots = Vec::with_capacity(n as usize);
        for k in 0..n {
            roots.push(Complex::from_polar(r, base + step * k as f64)?);
        }
        Some(roots)
    }
}

impl std::fmt::Display for Complex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.im == 0.0 {
            write!(f, "{}", self.re)
        } else if self.re == 0.0 {
            write!(f, "{}i", self.im)
        } else if self.im < 0.0 {
            write!(f, "{} - {}i", self.re, -self.im)
        } else {
            write!(f, "{} + {}i", self.re, self.im)
        }
    }
}

// ---------- small dense matrices ----------

/// Row-major dense matrix. Construction validates shape,
/// finiteness and the dimension cap, so every operation can
/// assume a rectangular finite matrix.
#[derive(Clone, Debug, PartialEq)]
pub struct Matrix {
    rows: usize,
    cols: usize,
    data: Vec<f64>,
}

impl Matrix {
    pub fn from_rows(rows: &[&[f64]]) -> Option<Matrix> {
        if rows.is_empty() || rows.len() > MAX_MATRIX_DIM {
            return None;
        }
        let cols = rows[0].len();
        if cols == 0 || cols > MAX_MATRIX_DIM {
            return None;
        }
        let mut data = Vec::with_capacity(rows.len() * cols);
        for row in rows {
            if row.len() != cols || row.iter().any(|v| !v.is_finite()) {
                return None;
            }
            data.extend_from_slice(row);
        }
        Some(Matrix {
            rows: rows.len(),
            cols,
            data,
        })
    }

    pub fn identity(n: usize) -> Option<Matrix> {
        if n == 0 || n > MAX_MATRIX_DIM {
            return None;
        }
        let mut data = vec![0.0; n * n];
        for i in 0..n {
            data[i * n + i] = 1.0;
        }
        Some(Matrix {
            rows: n,
            cols: n,
            data,
        })
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn get(&self, r: usize, c: usize) -> Option<f64> {
        (r < self.rows && c < self.cols).then(|| self.data[r * self.cols + c])
    }

    pub fn transpose(&self) -> Matrix {
        let mut data = vec![0.0; self.data.len()];
        for r in 0..self.rows {
            for c in 0..self.cols {
                data[c * self.rows + r] = self.data[r * self.cols + c];
            }
        }
        Matrix {
            rows: self.cols,
            cols: self.rows,
            data,
        }
    }

    pub fn add(&self, other: &Matrix) -> Option<Matrix> {
        if self.rows != other.rows || self.cols != other.cols {
            return None;
        }
        let data: Vec<f64> = self
            .data
            .iter()
            .zip(&other.data)
            .map(|(a, b)| a + b)
            .collect();
        data.iter().all(|v| v.is_finite()).then_some(Matrix {
            rows: self.rows,
            cols: self.cols,
            data,
        })
    }

    pub fn mul(&self, other: &Matrix) -> Option<Matrix> {
        if self.cols != other.rows {
            return None;
        }
        let mut data = vec![0.0; self.rows * other.cols];
        for r in 0..self.rows {
            for k in 0..self.cols {
                let a = self.data[r * self.cols + k];
                if a == 0.0 {
                    continue;
                }
                for c in 0..other.cols {
                    data[r * other.cols + c] += a * other.data[k * other.cols + c];
                }
            }
        }
        data.iter().all(|v| v.is_finite()).then_some(Matrix {
            rows: self.rows,
            cols: other.cols,
            data,
        })
    }

    pub fn mul_vec(&self, v: &[f64]) -> Option<Vec<f64>> {
        if v.len() != self.cols || v.iter().any(|x| !x.is_finite()) {
            return None;
        }
        let mut out = vec![0.0; self.rows];
        for r in 0..self.rows {
            let mut sum = 0.0;
            for c in 0..self.cols {
                sum += self.data[r * self.cols + c] * v[c];
            }
            if !sum.is_finite() {
                return None;
            }
            out[r] = sum;
        }
        Some(out)
    }

    pub fn trace(&self) -> Option<f64> {
        if self.rows != self.cols {
            return None;
        }
        let t: f64 = (0..self.rows).map(|i| self.data[i * self.cols + i]).sum();
        t.is_finite().then_some(t)
    }

    /// Gaussian elimination with partial pivoting on an
    /// augmented copy. Returns (reduced matrix, pivot row
    /// swaps parity, rank). A pivot is treated as zero when
    /// it is negligible relative to the matrix scale, which
    /// is what makes near-singular systems fail honestly
    /// instead of returning garbage amplified by 1e-300.
    fn eliminate(&self, rhs_cols: usize, rhs: &[f64]) -> Option<(Vec<f64>, f64, usize)> {
        let n = self.rows;
        let width = self.cols + rhs_cols;
        let mut a = vec![0.0; n * width];
        for r in 0..n {
            a[r * width..r * width + self.cols]
                .copy_from_slice(&self.data[r * self.cols..(r + 1) * self.cols]);
            a[r * width + self.cols..(r + 1) * width]
                .copy_from_slice(&rhs[r * rhs_cols..(r + 1) * rhs_cols]);
        }
        let scale = self.data.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        if scale == 0.0 {
            return Some((a, 1.0, 0));
        }
        let tol = scale * f64::EPSILON * (n.max(self.cols) as f64) * 4.0;
        let mut sign = 1.0;
        let mut rank = 0usize;
        for col in 0..self.cols {
            if rank >= n {
                break;
            }
            // Partial pivot: largest magnitude in this column.
            let mut pivot = rank;
            for r in rank + 1..n {
                if a[r * width + col].abs() > a[pivot * width + col].abs() {
                    pivot = r;
                }
            }
            if a[pivot * width + col].abs() <= tol {
                continue;
            }
            if pivot != rank {
                for c in 0..width {
                    a.swap(rank * width + c, pivot * width + c);
                }
                sign = -sign;
            }
            let piv = a[rank * width + col];
            for r in rank + 1..n {
                let factor = a[r * width + col] / piv;
                if factor == 0.0 {
                    continue;
                }
                for c in col..width {
                    a[r * width + c] -= factor * a[rank * width + c];
                }
            }
            rank += 1;
        }
        a.iter().all(|v| v.is_finite()).then_some((a, sign, rank))
    }

    /// Rank under the same relative pivot tolerance as solve.
    pub fn rank(&self) -> usize {
        self.eliminate(0, &[]).map(|(_, _, r)| r).unwrap_or(0)
    }

    /// Determinant via elimination: sign times the product
    /// of the pivots. `None` if non-square or non-finite.
    pub fn determinant(&self) -> Option<f64> {
        if self.rows != self.cols {
            return None;
        }
        let (a, sign, rank) = self.eliminate(0, &[])?;
        if rank < self.rows {
            return Some(0.0);
        }
        let width = self.cols;
        let mut det = sign;
        for i in 0..self.rows {
            det *= a[i * width + i];
            if !det.is_finite() {
                return None;
            }
        }
        Some(det)
    }

    /// Solve `A x = b` by Gaussian elimination with partial
    /// pivoting and back-substitution. `None` when A is
    /// non-square, singular (within tolerance), or the
    /// solution is non-finite.
    pub fn solve(&self, b: &[f64]) -> Option<Vec<f64>> {
        if self.rows != self.cols || b.len() != self.rows {
            return None;
        }
        if b.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let n = self.rows;
        let (a, _, rank) = self.eliminate(1, b)?;
        if rank < n {
            return None;
        }
        let width = n + 1;
        let mut x = vec![0.0; n];
        for i in (0..n).rev() {
            let mut sum = a[i * width + n];
            for c in i + 1..n {
                sum -= a[i * width + c] * x[c];
            }
            x[i] = sum / a[i * width + i];
            if !x[i].is_finite() {
                return None;
            }
        }
        Some(x)
    }

    /// Inverse via solving against each identity column.
    /// `None` when singular/non-square.
    pub fn inverse(&self) -> Option<Matrix> {
        if self.rows != self.cols {
            return None;
        }
        let n = self.rows;
        let mut data = vec![0.0; n * n];
        for col in 0..n {
            let mut e = vec![0.0; n];
            e[col] = 1.0;
            let x = self.solve(&e)?;
            for r in 0..n {
                data[r * n + col] = x[r];
            }
        }
        Some(Matrix {
            rows: n,
            cols: n,
            data,
        })
    }

    /// Infinity-norm condition estimate `||A|| * ||A^-1||`.
    /// Large values warn that solve/inverse results lose
    /// roughly `log10(cond)` decimal digits.
    pub fn condition_inf(&self) -> Option<f64> {
        let inv = self.inverse()?;
        let norm = |m: &Matrix| {
            (0..m.rows)
                .map(|r| {
                    (0..m.cols)
                        .map(|c| m.data[r * m.cols + c].abs())
                        .sum::<f64>()
                })
                .fold(0.0f64, f64::max)
        };
        let cond = norm(self) * norm(&inv);
        cond.is_finite().then_some(cond)
    }
}

// ---------- polynomials ----------

fn check_coeffs(coeffs: &[f64]) -> Option<()> {
    if coeffs.is_empty() || coeffs.len() > MAX_POLY_DEGREE + 1 {
        return None;
    }
    coeffs.iter().all(|c| c.is_finite()).then_some(())
}

/// Evaluate a polynomial with coefficients in ascending
/// order (`coeffs[i]` multiplies `x^i`) by Horner's rule.
pub fn poly_eval(coeffs: &[f64], x: f64) -> Option<f64> {
    check_coeffs(coeffs)?;
    if !x.is_finite() {
        return None;
    }
    let mut acc = 0.0;
    for c in coeffs.iter().rev() {
        acc = acc * x + c;
        if !acc.is_finite() {
            return None;
        }
    }
    Some(acc)
}

/// Derivative coefficients (ascending order). The derivative
/// of a constant is `[0]`.
pub fn poly_derivative(coeffs: &[f64]) -> Option<Vec<f64>> {
    check_coeffs(coeffs)?;
    if coeffs.len() == 1 {
        return Some(vec![0.0]);
    }
    let out: Vec<f64> = coeffs
        .iter()
        .enumerate()
        .skip(1)
        .map(|(i, c)| c * i as f64)
        .collect();
    out.iter().all(|c| c.is_finite()).then_some(out)
}

/// Antiderivative coefficients with zero constant term.
pub fn poly_integral(coeffs: &[f64]) -> Option<Vec<f64>> {
    check_coeffs(coeffs)?;
    if coeffs.len() > MAX_POLY_DEGREE {
        return None;
    }
    let mut out = vec![0.0];
    out.extend(coeffs.iter().enumerate().map(|(i, c)| c / (i + 1) as f64));
    Some(out)
}

/// Result of a least-squares polynomial fit.
#[derive(Clone, Debug, PartialEq)]
pub struct PolyFit {
    /// Coefficients in ascending order.
    pub coeffs: Vec<f64>,
    /// Coefficient of determination; 1.0 for an exact fit,
    /// and also 1.0 when all y are equal and fit exactly.
    pub r_squared: f64,
    /// Root-mean-square residual.
    pub rmse: f64,
    /// Largest absolute residual.
    pub max_abs_residual: f64,
}

/// Least-squares polynomial regression of the given degree.
///
/// The fit is done in a centred/scaled variable
/// `u = (x - mean) / scale` so the normal equations stay
/// conditioned for large-offset x (years, timestamps), then
/// coefficients are converted back to the original x basis.
/// `None` on mismatched/short/non-finite data, degree above
/// [`MAX_REGRESSION_DEGREE`], fewer points than parameters,
/// or a singular system (e.g. all x equal with degree > 0).
pub fn polynomial_regression(xs: &[f64], ys: &[f64], degree: usize) -> Option<PolyFit> {
    if xs.len() != ys.len()
        || xs.len() > MAX_REGRESSION_POINTS
        || degree > MAX_REGRESSION_DEGREE
        || xs.len() < degree + 1
    {
        return None;
    }
    if xs.iter().chain(ys).any(|v| !v.is_finite()) {
        return None;
    }
    let n = xs.len() as f64;
    let mean_x = xs.iter().sum::<f64>() / n;
    let scale = xs.iter().fold(0.0f64, |m, x| m.max((x - mean_x).abs()));
    if degree > 0 && scale == 0.0 {
        return None;
    }
    let scale = if scale == 0.0 { 1.0 } else { scale };
    let p = degree + 1;
    // Normal equations in u.
    let mut ata = vec![vec![0.0; p]; p];
    let mut aty = vec![0.0; p];
    for (x, y) in xs.iter().zip(ys) {
        let u = (x - mean_x) / scale;
        let mut powers = vec![1.0; 2 * degree + 1];
        for i in 1..powers.len() {
            powers[i] = powers[i - 1] * u;
        }
        for i in 0..p {
            aty[i] += powers[i] * y;
            for j in 0..p {
                ata[i][j] += powers[i + j];
            }
        }
    }
    let ata_refs: Vec<&[f64]> = ata.iter().map(|r| r.as_slice()).collect();
    let u_coeffs = Matrix::from_rows(&ata_refs)?.solve(&aty)?;
    // Convert sum_k c_k ((x-m)/s)^k back to ascending x basis
    // by repeated polynomial multiplication by (x-m)/s.
    let mut coeffs = vec![0.0; p];
    let mut basis = vec![1.0]; // ((x-m)/s)^0
    for (k, c) in u_coeffs.iter().enumerate() {
        for (i, b) in basis.iter().enumerate() {
            coeffs[i] += c * b;
        }
        if k < degree {
            // basis *= (x - m)/s
            let mut next = vec![0.0; basis.len() + 1];
            for (i, b) in basis.iter().enumerate() {
                next[i] += b * (-mean_x / scale);
                next[i + 1] += b / scale;
            }
            basis = next;
        }
    }
    if coeffs.iter().any(|c| !c.is_finite()) {
        return None;
    }
    let mean_y = ys.iter().sum::<f64>() / n;
    let (mut ss_res, mut ss_tot, mut max_abs) = (0.0, 0.0, 0.0f64);
    for (x, y) in xs.iter().zip(ys) {
        let pred = poly_eval(&coeffs, *x)?;
        let res = y - pred;
        ss_res += res * res;
        ss_tot += (y - mean_y) * (y - mean_y);
        max_abs = max_abs.max(res.abs());
    }
    if !ss_res.is_finite() || !ss_tot.is_finite() {
        return None;
    }
    let r_squared = if ss_tot == 0.0 {
        if ss_res == 0.0 {
            1.0
        } else {
            0.0
        }
    } else {
        1.0 - ss_res / ss_tot
    };
    Some(PolyFit {
        coeffs,
        r_squared,
        rmse: (ss_res / n).sqrt(),
        max_abs_residual: max_abs,
    })
}

// ---------- safeguarded root finding & quadrature ----------

/// A located root with its residual and iteration count, so
/// callers can judge quality instead of trusting blindly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RootResult {
    pub root: f64,
    pub residual: f64,
    pub iterations: usize,
}

fn eval_expr(expr: &str, x: f64) -> Option<f64> {
    evaluate_with_x(expr, AngleMode::Rad, x)
        .ok()
        .filter(|v| v.is_finite())
}

fn check_bracket(expr: &str, lo: f64, hi: f64) -> Option<(f64, f64)> {
    if expr.is_empty() || expr.len() > 4096 || !lo.is_finite() || !hi.is_finite() || lo >= hi {
        return None;
    }
    let flo = eval_expr(expr, lo)?;
    let fhi = eval_expr(expr, hi)?;
    Some((flo, fhi))
}

/// Bisection on a sign-changing bracket. Guaranteed to keep
/// the root bracketed; stops when the bracket is within
/// `tol` (absolute, or relative for large roots) or f(mid)
/// is exactly zero. `None` when the bracket does not straddle
/// a sign change or evaluation fails inside it.
pub fn bisect_root(expr: &str, lo: f64, hi: f64, tol: f64) -> Option<RootResult> {
    if !tol.is_finite() || tol <= 0.0 {
        return None;
    }
    let (mut flo, fhi) = check_bracket(expr, lo, hi)?;
    if flo == 0.0 {
        return Some(RootResult {
            root: lo,
            residual: 0.0,
            iterations: 0,
        });
    }
    if fhi == 0.0 {
        return Some(RootResult {
            root: hi,
            residual: 0.0,
            iterations: 0,
        });
    }
    if (flo < 0.0) == (fhi < 0.0) {
        return None;
    }
    let (mut a, mut b) = (lo, hi);
    for i in 1..=MAX_ROOT_ITERATIONS {
        let mid = a / 2.0 + b / 2.0;
        if mid == a || mid == b {
            // Bracket exhausted at f64 resolution.
            let root = if flo.abs() < fhi.abs() { a } else { b };
            return Some(RootResult {
                root,
                residual: eval_expr(expr, root)?,
                iterations: i,
            });
        }
        let fm = eval_expr(expr, mid)?;
        if fm == 0.0 || (b - a) / 2.0 <= tol.max(mid.abs() * f64::EPSILON * 4.0) {
            return Some(RootResult {
                root: mid,
                residual: fm,
                iterations: i,
            });
        }
        if (fm < 0.0) == (flo < 0.0) {
            a = mid;
            flo = fm;
        } else {
            b = mid;
        }
    }
    let mid = a / 2.0 + b / 2.0;
    Some(RootResult {
        root: mid,
        residual: eval_expr(expr, mid)?,
        iterations: MAX_ROOT_ITERATIONS,
    })
}

/// Illinois false-position: secant-speed convergence while
/// keeping a sign-changing bracket (the retained endpoint's
/// function value is halved to break one-sided stagnation).
/// Same bracket contract as [`bisect_root`].
pub fn illinois_root(expr: &str, lo: f64, hi: f64, tol: f64) -> Option<RootResult> {
    if !tol.is_finite() || tol <= 0.0 {
        return None;
    }
    let (mut flo, mut fhi) = check_bracket(expr, lo, hi)?;
    if flo == 0.0 {
        return Some(RootResult {
            root: lo,
            residual: 0.0,
            iterations: 0,
        });
    }
    if fhi == 0.0 {
        return Some(RootResult {
            root: hi,
            residual: 0.0,
            iterations: 0,
        });
    }
    if (flo < 0.0) == (fhi < 0.0) {
        return None;
    }
    let (mut a, mut b) = (lo, hi);
    let mut side = 0i32;
    for i in 1..=MAX_ROOT_ITERATIONS {
        // False-position intercept; fall back to midpoint if
        // it lands outside the bracket (rounding).
        let mut x = (a * fhi - b * flo) / (fhi - flo);
        if !x.is_finite() || x <= a.min(b) || x >= a.max(b) {
            x = a / 2.0 + b / 2.0;
        }
        let fx = eval_expr(expr, x)?;
        if fx == 0.0 || (b - a).abs() <= tol.max(x.abs() * f64::EPSILON * 4.0) {
            return Some(RootResult {
                root: x,
                residual: fx,
                iterations: i,
            });
        }
        if (fx < 0.0) == (fhi < 0.0) {
            b = x;
            fhi = fx;
            if side == 1 {
                flo *= 0.5;
            }
            side = 1;
        } else if (fx < 0.0) == (flo < 0.0) {
            a = x;
            flo = fx;
            if side == -1 {
                fhi *= 0.5;
            }
            side = -1;
        } else {
            return Some(RootResult {
                root: x,
                residual: fx,
                iterations: i,
            });
        }
    }
    let mid = a / 2.0 + b / 2.0;
    Some(RootResult {
        root: mid,
        residual: eval_expr(expr, mid)?,
        iterations: MAX_ROOT_ITERATIONS,
    })
}

/// Newton iteration with a numerical derivative, safeguarded
/// by a sign-changing bracket: any Newton step that leaves
/// the bracket (or a near-zero derivative) falls back to
/// bisection, so it cannot diverge the way raw Newton can.
pub fn newton_root_bracketed(expr: &str, lo: f64, hi: f64, tol: f64) -> Option<RootResult> {
    if !tol.is_finite() || tol <= 0.0 {
        return None;
    }
    let (mut flo, mut fhi) = check_bracket(expr, lo, hi)?;
    if flo == 0.0 {
        return Some(RootResult {
            root: lo,
            residual: 0.0,
            iterations: 0,
        });
    }
    if fhi == 0.0 {
        return Some(RootResult {
            root: hi,
            residual: 0.0,
            iterations: 0,
        });
    }
    if (flo < 0.0) == (fhi < 0.0) {
        return None;
    }
    let (mut a, mut b) = (lo, hi);
    let mut x = a / 2.0 + b / 2.0;
    for i in 1..=MAX_ROOT_ITERATIONS {
        let fx = eval_expr(expr, x)?;
        if fx == 0.0 {
            return Some(RootResult {
                root: x,
                residual: fx,
                iterations: i,
            });
        }
        if (fx < 0.0) == (flo < 0.0) {
            a = x;
            flo = fx;
        } else {
            b = x;
            fhi = fx;
        }
        if (b - a) <= tol.max(x.abs() * f64::EPSILON * 4.0) {
            return Some(RootResult {
                root: x,
                residual: fx,
                iterations: i,
            });
        }
        // Central-difference derivative, step scaled to x.
        let h = (x.abs().max(1.0)) * 1e-6;
        let deriv = match (eval_expr(expr, x + h), eval_expr(expr, x - h)) {
            (Some(fp), Some(fm)) => (fp - fm) / (2.0 * h),
            _ => f64::NAN,
        };
        let newton = if deriv.is_finite() && deriv != 0.0 {
            x - fx / deriv
        } else {
            f64::NAN
        };
        x = if newton.is_finite() && newton > a && newton < b {
            newton
        } else {
            a / 2.0 + b / 2.0
        };
        let _ = fhi;
    }
    Some(RootResult {
        root: x,
        residual: eval_expr(expr, x)?,
        iterations: MAX_ROOT_ITERATIONS,
    })
}

/// Composite Simpson integral with a Richardson error
/// estimate (comparing `n` and `2n` panels). Distinct from
/// the graph module's adaptive Simpson: fixed panel count,
/// explicit error estimate, honest `None` if the integrand
/// is non-finite anywhere on the grid. `panels` must be even
/// and is capped at 100_000.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quadrature {
    pub value: f64,
    pub error_estimate: f64,
    pub panels: usize,
}

fn simpson(expr: &str, lo: f64, hi: f64, panels: usize) -> Option<f64> {
    let h = (hi - lo) / panels as f64;
    let mut sum = eval_expr(expr, lo)? + eval_expr(expr, hi)?;
    for i in 1..panels {
        let coeff = if i % 2 == 1 { 4.0 } else { 2.0 };
        sum += coeff * eval_expr(expr, lo + h * i as f64)?;
        if !sum.is_finite() {
            return None;
        }
    }
    let value = sum * h / 3.0;
    value.is_finite().then_some(value)
}

pub fn simpson_integral(expr: &str, lo: f64, hi: f64, panels: usize) -> Option<Quadrature> {
    if expr.is_empty()
        || expr.len() > 4096
        || !lo.is_finite()
        || !hi.is_finite()
        || lo == hi
        || panels < 2
        || panels % 2 == 1
        || panels > 100_000
    {
        return None;
    }
    let coarse = simpson(expr, lo, hi, panels)?;
    let fine = simpson(expr, lo, hi, panels * 2)?;
    // Simpson is 4th order: error(fine) ~= (fine-coarse)/15.
    let error = (fine - coarse) / 15.0;
    Some(Quadrature {
        value: fine + error,
        error_estimate: error.abs(),
        panels: panels * 2,
    })
}

/// Composite trapezoid integral with Richardson error
/// estimate (2nd order: error ~= (fine-coarse)/3). Useful
/// for periodic integrands where trapezoid excels.
pub fn trapezoid_integral(expr: &str, lo: f64, hi: f64, panels: usize) -> Option<Quadrature> {
    if expr.is_empty()
        || expr.len() > 4096
        || !lo.is_finite()
        || !hi.is_finite()
        || lo == hi
        || panels == 0
        || panels > 100_000
    {
        return None;
    }
    let trap = |n: usize| -> Option<f64> {
        let h = (hi - lo) / n as f64;
        let mut sum = (eval_expr(expr, lo)? + eval_expr(expr, hi)?) / 2.0;
        for i in 1..n {
            sum += eval_expr(expr, lo + h * i as f64)?;
            if !sum.is_finite() {
                return None;
            }
        }
        let v = sum * h;
        v.is_finite().then_some(v)
    };
    let coarse = trap(panels)?;
    let fine = trap(panels * 2)?;
    let error = (fine - coarse) / 3.0;
    Some(Quadrature {
        value: fine + error,
        error_estimate: error.abs(),
        panels: panels * 2,
    })
}

// ---------- Leap-5: applied numerics depth ----------
//
// Matrix factorisations (QR, Cholesky, symmetric eigen),
// polynomial arithmetic and real-root isolation,
// interpolation (Newton, barycentric, natural cubic spline),
// one-dimensional optimisation (golden section, Brent), and
// FFT-based convolution. Same contract as the rest of this
// module: caps are explicit, non-finite / singular /
// rank-deficient / oversized inputs return `None`, never a
// panic or a silently wrong number.

/// Largest interpolation dataset accepted.
pub const MAX_INTERPOLATION_POINTS: usize = 1_000;
/// Largest FFT length accepted (must be a power of two).
pub const MAX_FFT_LEN: usize = 65_536;
/// Largest naive DFT length accepted.
pub const MAX_DFT_LEN: usize = 1_024;
/// Iteration cap for optimisation searches.
pub const MAX_OPTIMIZE_ITERATIONS: usize = 500;

/// Least-squares result: solution, residual norm `||Ax-b||`,
/// and the numerical rank that was verified full.
#[derive(Clone, Debug, PartialEq)]
pub struct LeastSquares {
    pub x: Vec<f64>,
    pub residual_norm: f64,
    pub rank: usize,
}

/// Symmetric eigendecomposition: eigenvalues sorted
/// descending, eigenvectors as the columns of `vectors`
/// (orthonormal; sign normalised so each column's largest
/// component is positive).
#[derive(Clone, Debug, PartialEq)]
pub struct EigenDecomposition {
    pub values: Vec<f64>,
    pub vectors: Matrix,
}

impl Matrix {
    pub fn sub(&self, other: &Matrix) -> Option<Matrix> {
        if self.rows != other.rows || self.cols != other.cols {
            return None;
        }
        let data: Vec<f64> = self
            .data
            .iter()
            .zip(&other.data)
            .map(|(a, b)| a - b)
            .collect();
        data.iter().all(|v| v.is_finite()).then_some(Matrix {
            rows: self.rows,
            cols: self.cols,
            data,
        })
    }

    pub fn scale(&self, factor: f64) -> Option<Matrix> {
        if !factor.is_finite() {
            return None;
        }
        let data: Vec<f64> = self.data.iter().map(|v| v * factor).collect();
        data.iter().all(|v| v.is_finite()).then_some(Matrix {
            rows: self.rows,
            cols: self.cols,
            data,
        })
    }

    /// Frobenius norm, overflow-safe via `hypot` folding
    /// (entries near 1e308 give a finite norm when the true
    /// norm is representable, `None` only past that).
    pub fn norm_frobenius(&self) -> Option<f64> {
        let n = self.data.iter().copied().fold(0.0, f64::hypot);
        n.is_finite().then_some(n)
    }

    /// Maximum absolute column sum.
    pub fn norm_one(&self) -> Option<f64> {
        let mut best = 0.0f64;
        for c in 0..self.cols {
            let s: f64 = (0..self.rows)
                .map(|r| self.data[r * self.cols + c].abs())
                .sum();
            if !s.is_finite() {
                return None;
            }
            best = best.max(s);
        }
        Some(best)
    }

    /// Maximum absolute row sum.
    pub fn norm_inf(&self) -> Option<f64> {
        let mut best = 0.0f64;
        for r in 0..self.rows {
            let s: f64 = (0..self.cols)
                .map(|c| self.data[r * self.cols + c].abs())
                .sum();
            if !s.is_finite() {
                return None;
            }
            best = best.max(s);
        }
        Some(best)
    }

    /// Symmetry within a relative tolerance (exact equality
    /// is too strict for matrices built by arithmetic).
    pub fn is_symmetric(&self) -> bool {
        if self.rows != self.cols {
            return false;
        }
        let scale = self.data.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        let tol = scale * 1e-10;
        (0..self.rows).all(|r| {
            (r + 1..self.cols)
                .all(|c| (self.data[r * self.cols + c] - self.data[c * self.cols + r]).abs() <= tol)
        })
    }

    /// Cholesky factor `L` with `A = L L^T`. `None` unless
    /// `A` is symmetric positive definite: a non-positive
    /// pivot (indefinite or merely semidefinite input) fails
    /// honestly instead of taking `sqrt` of a negative.
    pub fn cholesky(&self) -> Option<Matrix> {
        if self.rows != self.cols || !self.is_symmetric() {
            return None;
        }
        let n = self.rows;
        let scale = self.data.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        if scale == 0.0 {
            return None; // zero matrix is semidefinite, not PD
        }
        let tol = scale * f64::EPSILON * n as f64 * 4.0;
        let mut l = vec![0.0; n * n];
        for i in 0..n {
            for j in 0..=i {
                let mut sum = self.data[i * n + j];
                for k in 0..j {
                    sum -= l[i * n + k] * l[j * n + k];
                }
                if i == j {
                    if !sum.is_finite() || sum <= tol {
                        return None;
                    }
                    l[i * n + i] = sum.sqrt();
                } else {
                    l[i * n + j] = sum / l[j * n + j];
                    if !l[i * n + j].is_finite() {
                        return None;
                    }
                }
            }
        }
        Some(Matrix {
            rows: n,
            cols: n,
            data: l,
        })
    }

    /// Solve `A x = b` for symmetric positive definite `A`
    /// via Cholesky forward/back substitution (about twice
    /// as fast and more stable than general elimination when
    /// it applies; `None` when it does not).
    pub fn cholesky_solve(&self, b: &[f64]) -> Option<Vec<f64>> {
        if b.len() != self.rows || b.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let l = self.cholesky()?;
        let n = self.rows;
        // Forward: L y = b.
        let mut y = vec![0.0; n];
        for i in 0..n {
            let mut sum = b[i];
            for k in 0..i {
                sum -= l.data[i * n + k] * y[k];
            }
            y[i] = sum / l.data[i * n + i];
            if !y[i].is_finite() {
                return None;
            }
        }
        // Back: L^T x = y.
        let mut x = vec![0.0; n];
        for i in (0..n).rev() {
            let mut sum = y[i];
            for k in i + 1..n {
                sum -= l.data[k * n + i] * x[k];
            }
            x[i] = sum / l.data[i * n + i];
            if !x[i].is_finite() {
                return None;
            }
        }
        Some(x)
    }

    /// Householder QR: `A = Q R` with `Q` orthogonal
    /// (m x m) and `R` upper trapezoidal (m x n). Requires
    /// `rows >= cols`; wide matrices are refused rather than
    /// silently transposed into a different problem.
    pub fn qr(&self) -> Option<(Matrix, Matrix)> {
        let (m, n) = (self.rows, self.cols);
        if m < n {
            return None;
        }
        let mut r = self.data.clone();
        let mut q = vec![0.0; m * m];
        for i in 0..m {
            q[i * m + i] = 1.0;
        }
        for k in 0..n {
            // Reflector for the column segment R[k..m][k].
            let norm = (k..m).map(|i| r[i * n + k]).fold(0.0, f64::hypot);
            if norm == 0.0 {
                continue; // already zero below the diagonal
            }
            let alpha = if r[k * n + k] >= 0.0 { -norm } else { norm };
            let mut v: Vec<f64> = (k..m).map(|i| r[i * n + k]).collect();
            v[0] -= alpha;
            let vnorm = v.iter().copied().fold(0.0, f64::hypot);
            if vnorm == 0.0 || !vnorm.is_finite() {
                continue;
            }
            for x in &mut v {
                *x /= vnorm;
            }
            // R[k..][k..] -= 2 v (v^T R[k..][k..])
            for c in k..n {
                let dot: f64 = (0..m - k).map(|i| v[i] * r[(k + i) * n + c]).sum();
                for i in 0..m - k {
                    r[(k + i) * n + c] -= 2.0 * v[i] * dot;
                }
            }
            // Q[:, k..] -= 2 (Q[:, k..] v) v^T  (builds
            // Q = H_0 H_1 ... so that A = Q R).
            for row in 0..m {
                let dot: f64 = (0..m - k).map(|i| q[row * m + k + i] * v[i]).sum();
                for i in 0..m - k {
                    q[row * m + k + i] -= 2.0 * dot * v[i];
                }
            }
            // Exact zeros below the diagonal (rounding dust
            // there would break triangular solves).
            r[k * n + k] = alpha;
            for i in k + 1..m {
                r[i * n + k] = 0.0;
            }
        }
        if r.iter().chain(&q).any(|v| !v.is_finite()) {
            return None;
        }
        Some((
            Matrix {
                rows: m,
                cols: m,
                data: q,
            },
            Matrix {
                rows: m,
                cols: n,
                data: r,
            },
        ))
    }

    /// Least-squares solution of `A x ~= b` (rows >= cols)
    /// via Householder QR — no normal equations, so the
    /// condition number is not squared. `None` when `A` is
    /// rank-deficient within a relative pivot tolerance:
    /// returning one arbitrary minimiser would hide that the
    /// problem has infinitely many.
    pub fn least_squares(&self, b: &[f64]) -> Option<LeastSquares> {
        if b.len() != self.rows || b.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let (m, n) = (self.rows, self.cols);
        let (q, r) = self.qr()?;
        let diag_scale = (0..n).map(|i| r.data[i * n + i].abs()).fold(0.0, f64::max);
        if diag_scale == 0.0 {
            return None;
        }
        let tol = diag_scale * f64::EPSILON * m.max(n) as f64 * 8.0;
        if (0..n).any(|i| r.data[i * n + i].abs() <= tol) {
            return None; // rank deficient
        }
        // y = Q^T b, then back-substitute R[0..n] x = y[0..n].
        let y: Vec<f64> = (0..m)
            .map(|c| (0..m).map(|row| q.data[row * m + c] * b[row]).sum())
            .collect();
        if y.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let mut x = vec![0.0; n];
        for i in (0..n).rev() {
            let mut sum = y[i];
            for c in i + 1..n {
                sum -= r.data[i * n + c] * x[c];
            }
            x[i] = sum / r.data[i * n + i];
            if !x[i].is_finite() {
                return None;
            }
        }
        let fitted = self.mul_vec(&x)?;
        let residual_norm = fitted
            .iter()
            .zip(b)
            .map(|(f, b)| f - b)
            .fold(0.0, f64::hypot);
        residual_norm.is_finite().then_some(LeastSquares {
            x,
            residual_norm,
            rank: n,
        })
    }

    /// Eigendecomposition of a symmetric matrix by cyclic
    /// Jacobi rotations. `None` for non-square or
    /// non-symmetric input, or if the sweeps fail to
    /// converge (they do not for finite symmetric input at
    /// these sizes, but the cap is honest).
    pub fn symmetric_eigen(&self) -> Option<EigenDecomposition> {
        if self.rows != self.cols || !self.is_symmetric() {
            return None;
        }
        let n = self.rows;
        // Symmetrise exactly: is_symmetric allowed a relative
        // tolerance, and Jacobi assumes exact symmetry.
        let mut a = self.data.clone();
        for r in 0..n {
            for c in r + 1..n {
                let avg = (a[r * n + c] + a[c * n + r]) / 2.0;
                a[r * n + c] = avg;
                a[c * n + r] = avg;
            }
        }
        let mut v = vec![0.0; n * n];
        for i in 0..n {
            v[i * n + i] = 1.0;
        }
        let scale = a.iter().fold(0.0f64, |m, x| m.max(x.abs()));
        if scale == 0.0 {
            return Some(EigenDecomposition {
                values: vec![0.0; n],
                vectors: Matrix {
                    rows: n,
                    cols: n,
                    data: v,
                },
            });
        }
        let tol = scale * 1e-15;
        let mut converged = false;
        for _sweep in 0..100 {
            let off: f64 = (0..n)
                .flat_map(|r| (r + 1..n).map(move |c| (r, c)))
                .map(|(r, c)| a[r * n + c])
                .fold(0.0, f64::hypot);
            if off <= tol {
                converged = true;
                break;
            }
            for p in 0..n {
                for q in p + 1..n {
                    let apq = a[p * n + q];
                    if apq.abs() <= tol * 0.01 {
                        continue;
                    }
                    // Stable Jacobi rotation (Golub & Van Loan).
                    let tau = (a[q * n + q] - a[p * n + p]) / (2.0 * apq);
                    let t = tau.signum() / (tau.abs() + (1.0 + tau * tau).sqrt());
                    let c = 1.0 / (1.0 + t * t).sqrt();
                    let s = t * c;
                    for k in 0..n {
                        let (akp, akq) = (a[k * n + p], a[k * n + q]);
                        a[k * n + p] = c * akp - s * akq;
                        a[k * n + q] = s * akp + c * akq;
                    }
                    for k in 0..n {
                        let (apk, aqk) = (a[p * n + k], a[q * n + k]);
                        a[p * n + k] = c * apk - s * aqk;
                        a[q * n + k] = s * apk + c * aqk;
                    }
                    for k in 0..n {
                        let (vkp, vkq) = (v[k * n + p], v[k * n + q]);
                        v[k * n + p] = c * vkp - s * vkq;
                        v[k * n + q] = s * vkp + c * vkq;
                    }
                }
            }
            if a.iter().chain(&v).any(|x| !x.is_finite()) {
                return None;
            }
        }
        if !converged {
            // One last check: the final sweep may have landed it.
            let off: f64 = (0..n)
                .flat_map(|r| (r + 1..n).map(move |c| (r, c)))
                .map(|(r, c)| a[r * n + c])
                .fold(0.0, f64::hypot);
            if off > scale * 1e-12 {
                return None;
            }
        }
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|&i, &j| {
            a[j * n + j]
                .partial_cmp(&a[i * n + i])
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let values: Vec<f64> = order.iter().map(|&i| a[i * n + i]).collect();
        let mut vectors = vec![0.0; n * n];
        for (new_col, &old_col) in order.iter().enumerate() {
            // Sign-normalise: largest component positive.
            let pivot = (0..n)
                .max_by(|&r1, &r2| {
                    v[r1 * n + old_col]
                        .abs()
                        .partial_cmp(&v[r2 * n + old_col].abs())
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .unwrap_or(0);
            let sign = if v[pivot * n + old_col] < 0.0 {
                -1.0
            } else {
                1.0
            };
            for r in 0..n {
                vectors[r * n + new_col] = sign * v[r * n + old_col];
            }
        }
        values
            .iter()
            .all(|x| x.is_finite())
            .then_some(EigenDecomposition {
                values,
                vectors: Matrix {
                    rows: n,
                    cols: n,
                    data: vectors,
                },
            })
    }
}

// ---------- polynomial arithmetic & real roots ----------

fn poly_trim(coeffs: &[f64]) -> Vec<f64> {
    let mut end = coeffs.len();
    while end > 1 && coeffs[end - 1] == 0.0 {
        end -= 1;
    }
    coeffs[..end].to_vec()
}

/// Sum of two ascending-coefficient polynomials.
pub fn poly_add(a: &[f64], b: &[f64]) -> Option<Vec<f64>> {
    check_coeffs(a)?;
    check_coeffs(b)?;
    let mut out = vec![0.0; a.len().max(b.len())];
    for (i, c) in a.iter().enumerate() {
        out[i] += c;
    }
    for (i, c) in b.iter().enumerate() {
        out[i] += c;
    }
    out.iter().all(|c| c.is_finite()).then(|| poly_trim(&out))
}

/// Product of two polynomials; `None` past the degree cap
/// or on coefficient overflow.
pub fn poly_mul(a: &[f64], b: &[f64]) -> Option<Vec<f64>> {
    check_coeffs(a)?;
    check_coeffs(b)?;
    if a.len() + b.len() - 2 > MAX_POLY_DEGREE {
        return None;
    }
    let mut out = vec![0.0; a.len() + b.len() - 1];
    for (i, x) in a.iter().enumerate() {
        for (j, y) in b.iter().enumerate() {
            out[i + j] += x * y;
            if !out[i + j].is_finite() {
                return None;
            }
        }
    }
    Some(poly_trim(&out))
}

/// Polynomial long division: `(quotient, remainder)` with
/// `a = quotient * b + remainder`, `deg remainder < deg b`.
/// `None` when `b` is the zero polynomial.
pub fn poly_divmod(a: &[f64], b: &[f64]) -> Option<(Vec<f64>, Vec<f64>)> {
    check_coeffs(a)?;
    check_coeffs(b)?;
    let b = poly_trim(b);
    if b.len() == 1 && b[0] == 0.0 {
        return None;
    }
    let mut rem = poly_trim(a);
    if rem.len() < b.len() {
        return Some((vec![0.0], rem));
    }
    let mut quot = vec![0.0; rem.len() - b.len() + 1];
    let lead = b[b.len() - 1];
    while rem.len() >= b.len() && !(rem.len() == 1 && rem[0] == 0.0) {
        let shift = rem.len() - b.len();
        let factor = rem[rem.len() - 1] / lead;
        if !factor.is_finite() {
            return None;
        }
        quot[shift] = factor;
        for i in 0..b.len() {
            rem[shift + i] -= factor * b[i];
        }
        rem = poly_trim(&rem);
        // Rounding dust in the eliminated leading term can
        // keep the length from shrinking; force progress.
        if rem.len() >= b.len() && rem[rem.len() - 1].abs() <= f64::EPSILON * lead.abs() {
            rem.pop();
            if rem.is_empty() {
                rem = vec![0.0];
            }
        }
    }
    if quot.iter().chain(&rem).any(|c| !c.is_finite()) {
        return None;
    }
    Some((poly_trim(&quot), poly_trim(&rem)))
}

/// Composition `outer(inner(x))`, degree-capped.
pub fn poly_compose(outer: &[f64], inner: &[f64]) -> Option<Vec<f64>> {
    check_coeffs(outer)?;
    check_coeffs(inner)?;
    let outer = poly_trim(outer);
    let inner = poly_trim(inner);
    if (outer.len() - 1) * (inner.len() - 1).max(1) > MAX_POLY_DEGREE && outer.len() > 1 {
        return None;
    }
    // Horner in polynomial arithmetic.
    let mut acc = vec![*outer.last()?];
    for c in outer.iter().rev().skip(1) {
        acc = poly_mul(&acc, &inner)?;
        acc[0] += c;
        if !acc[0].is_finite() {
            return None;
        }
    }
    Some(poly_trim(&acc))
}

fn poly_term_scale(coeffs: &[f64], x: f64) -> f64 {
    let ax = x.abs().max(1.0);
    coeffs
        .iter()
        .enumerate()
        .map(|(i, c)| c.abs() * ax.powi(i as i32))
        .sum()
}

fn poly_bisect(coeffs: &[f64], mut lo: f64, mut hi: f64, mut flo: f64) -> f64 {
    for _ in 0..200 {
        let mid = lo / 2.0 + hi / 2.0;
        if mid == lo || mid == hi {
            break;
        }
        let fm = match poly_eval(coeffs, mid) {
            Some(v) => v,
            None => break,
        };
        if fm == 0.0 {
            return mid;
        }
        if (fm < 0.0) == (flo < 0.0) {
            lo = mid;
            flo = fm;
        } else {
            hi = mid;
        }
    }
    lo / 2.0 + hi / 2.0
}

fn poly_roots_rec(coeffs: &[f64]) -> Vec<f64> {
    let coeffs = poly_trim(coeffs);
    match coeffs.len() {
        0 | 1 => Vec::new(), // constant (zero poly: every x; report none)
        2 => {
            let r = -coeffs[0] / coeffs[1];
            if r.is_finite() {
                vec![r]
            } else {
                Vec::new()
            }
        }
        3 => {
            let (c, b, a) = (coeffs[0], coeffs[1], coeffs[2]);
            let disc = b * b - 4.0 * a * c;
            if disc < 0.0 {
                // Tolerate rounding dust on a double root.
                if disc >= -1e-12 * (b * b + (4.0 * a * c).abs()) {
                    vec![-b / (2.0 * a)]
                } else {
                    Vec::new()
                }
            } else if disc == 0.0 {
                vec![-b / (2.0 * a)]
            } else {
                // Cancellation-safe form.
                let q = -0.5 * (b + b.signum() * disc.sqrt());
                let mut roots = vec![q / a, c / q];
                roots.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
                roots
            }
        }
        _ => {
            // Roots of the derivative partition the line into
            // monotonic segments; each segment holds at most
            // one root, found by sign change / bisection.
            // Tangential (even-multiplicity) roots sit exactly
            // at critical points and are caught by value.
            let deriv = match poly_derivative(&coeffs) {
                Some(d) => d,
                None => return Vec::new(),
            };
            let crits = poly_roots_rec(&deriv);
            // Cauchy bound: every root has |x| <= bound.
            let lead = coeffs[coeffs.len() - 1].abs();
            let bound = 1.0
                + coeffs[..coeffs.len() - 1]
                    .iter()
                    .map(|c| (c / lead).abs())
                    .fold(0.0, f64::max);
            if !bound.is_finite() {
                return Vec::new();
            }
            let mut points = vec![-bound];
            points.extend(crits.iter().copied().filter(|c| c.abs() < bound));
            points.push(bound);
            // Tangential roots at critical points first (see
            // below): segment sign changes within rounding
            // distance of one are the same root seen through
            // an approximate critical point, not neighbours.
            let mut tangential = Vec::new();
            for &c in &crits {
                if let Some(fc) = poly_eval(&coeffs, c) {
                    if fc.abs() <= 1e-10 * poly_term_scale(&coeffs, c) {
                        tangential.push(c);
                    }
                }
            }
            let mut roots = Vec::new();
            for w in points.windows(2) {
                let (lo, hi) = (w[0], w[1]);
                let (flo, fhi) = match (poly_eval(&coeffs, lo), poly_eval(&coeffs, hi)) {
                    (Some(a), Some(b)) => (a, b),
                    _ => continue,
                };
                if flo == 0.0 {
                    roots.push(lo);
                } else if (flo < 0.0) != (fhi < 0.0) && fhi != 0.0 {
                    roots.push(poly_bisect(&coeffs, lo, hi, flo));
                }
            }
            roots.retain(|r| {
                !tangential
                    .iter()
                    .any(|c| (r - c).abs() <= 1e-6 * (1.0 + c.abs()))
            });
            roots.extend(tangential);
            roots.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
            roots.dedup_by(|a, b| (*a - *b).abs() <= 1e-9 * (1.0 + a.abs().max(b.abs())));
            roots
        }
    }
}

/// Distinct real roots of a polynomial (ascending
/// coefficients), sorted ascending. Derivative-partition
/// isolation: no grid, so narrow root pairs are not missed
/// the way sampling misses them; even-multiplicity roots
/// are reported once. `None` on hostile coefficients; a
/// constant polynomial (including zero) has no isolated
/// roots and returns an empty vec.
pub fn poly_real_roots(coeffs: &[f64]) -> Option<Vec<f64>> {
    check_coeffs(coeffs)?;
    let trimmed = poly_trim(coeffs);
    // Normalise by the largest coefficient so evaluation
    // near the Cauchy bound cannot overflow spuriously.
    let scale = trimmed.iter().fold(0.0f64, |m, c| m.max(c.abs()));
    if scale == 0.0 {
        return Some(Vec::new());
    }
    let normed: Vec<f64> = trimmed.iter().map(|c| c / scale).collect();
    let roots = poly_roots_rec(&normed);
    roots.iter().all(|r| r.is_finite()).then_some(roots)
}

// ---------- interpolation ----------

fn check_nodes(xs: &[f64], ys: &[f64]) -> Option<()> {
    if xs.len() != ys.len() || xs.len() < 2 || xs.len() > MAX_INTERPOLATION_POINTS {
        return None;
    }
    if xs.iter().chain(ys).any(|v| !v.is_finite()) {
        return None;
    }
    // Strictly increasing nodes: duplicates make divided
    // differences divide by zero, and unsorted input is a
    // caller bug we refuse to guess at.
    xs.windows(2).all(|w| w[1] > w[0]).then_some(())
}

/// Newton divided-difference coefficients for the nodes.
/// Evaluating with [`interpolate_newton`] extrapolates
/// outside the node range (that is what the polynomial
/// does); callers who must not extrapolate should range
/// check, or use [`CubicSpline`], which refuses.
pub fn newton_coefficients(xs: &[f64], ys: &[f64]) -> Option<Vec<f64>> {
    check_nodes(xs, ys)?;
    let mut coef = ys.to_vec();
    for j in 1..xs.len() {
        for i in (j..xs.len()).rev() {
            coef[i] = (coef[i] - coef[i - 1]) / (xs[i] - xs[i - j]);
            if !coef[i].is_finite() {
                return None;
            }
        }
    }
    Some(coef)
}

pub fn interpolate_newton(xs: &[f64], ys: &[f64], x: f64) -> Option<f64> {
    if !x.is_finite() {
        return None;
    }
    let coef = newton_coefficients(xs, ys)?;
    let mut acc = *coef.last()?;
    for i in (0..coef.len() - 1).rev() {
        acc = acc * (x - xs[i]) + coef[i];
        if !acc.is_finite() {
            return None;
        }
    }
    Some(acc)
}

/// Barycentric weights for Lagrange interpolation (the
/// numerically stable form for arbitrary nodes).
pub fn barycentric_weights(xs: &[f64]) -> Option<Vec<f64>> {
    if xs.len() < 2 || xs.len() > MAX_INTERPOLATION_POINTS {
        return None;
    }
    if xs.iter().any(|v| !v.is_finite()) || xs.windows(2).any(|w| w[1] <= w[0]) {
        return None;
    }
    let mut weights = vec![1.0; xs.len()];
    for i in 0..xs.len() {
        let mut prod = 1.0;
        for j in 0..xs.len() {
            if i != j {
                prod *= xs[i] - xs[j];
                if prod == 0.0 || !prod.is_finite() {
                    return None;
                }
            }
        }
        weights[i] = 1.0 / prod;
        if !weights[i].is_finite() {
            return None;
        }
    }
    Some(weights)
}

pub fn interpolate_barycentric(xs: &[f64], ys: &[f64], x: f64) -> Option<f64> {
    if !x.is_finite() {
        return None;
    }
    check_nodes(xs, ys)?;
    // Exact node hit: return the value, do not divide by 0.
    if let Some(i) = xs.iter().position(|&node| node == x) {
        return Some(ys[i]);
    }
    let weights = barycentric_weights(xs)?;
    let (mut num, mut den) = (0.0, 0.0);
    for i in 0..xs.len() {
        let term = weights[i] / (x - xs[i]);
        num += term * ys[i];
        den += term;
    }
    let value = num / den;
    value.is_finite().then_some(value)
}

/// Natural cubic spline (zero second derivative at the
/// ends). Unlike the polynomial interpolants it refuses to
/// extrapolate: evaluation outside the node range is
/// `None`, because a spline extension is invention.
#[derive(Clone, Debug, PartialEq)]
pub struct CubicSpline {
    xs: Vec<f64>,
    ys: Vec<f64>,
    second: Vec<f64>,
}

impl CubicSpline {
    pub fn new(xs: &[f64], ys: &[f64]) -> Option<CubicSpline> {
        check_nodes(xs, ys)?;
        let n = xs.len();
        let h: Vec<f64> = xs.windows(2).map(|w| w[1] - w[0]).collect();
        // Tridiagonal system for interior second derivatives,
        // solved with the Thomas algorithm (diagonally
        // dominant by construction, no pivoting needed).
        let mut second = vec![0.0; n];
        if n > 2 {
            let m = n - 2;
            let (mut a, mut b, mut c, mut d) =
                (vec![0.0; m], vec![0.0; m], vec![0.0; m], vec![0.0; m]);
            for i in 0..m {
                a[i] = h[i];
                b[i] = 2.0 * (h[i] + h[i + 1]);
                c[i] = h[i + 1];
                d[i] = 6.0 * ((ys[i + 2] - ys[i + 1]) / h[i + 1] - (ys[i + 1] - ys[i]) / h[i]);
                if !d[i].is_finite() {
                    return None;
                }
            }
            for i in 1..m {
                let factor = a[i] / b[i - 1];
                b[i] -= factor * c[i - 1];
                d[i] -= factor * d[i - 1];
                if b[i] == 0.0 || !b[i].is_finite() || !d[i].is_finite() {
                    return None;
                }
            }
            let mut interior = vec![0.0; m];
            for i in (0..m).rev() {
                let next = if i + 1 < m { interior[i + 1] } else { 0.0 };
                interior[i] = (d[i] - c[i] * next) / b[i];
                if !interior[i].is_finite() {
                    return None;
                }
            }
            second[1..n - 1].copy_from_slice(&interior);
        }
        Some(CubicSpline {
            xs: xs.to_vec(),
            ys: ys.to_vec(),
            second,
        })
    }

    fn segment(&self, x: f64) -> Option<usize> {
        if !x.is_finite() || x < self.xs[0] || x > self.xs[self.xs.len() - 1] {
            return None;
        }
        let idx = self.xs.partition_point(|&node| node <= x);
        Some(idx.saturating_sub(1).min(self.xs.len() - 2))
    }

    pub fn eval(&self, x: f64) -> Option<f64> {
        let i = self.segment(x)?;
        let h = self.xs[i + 1] - self.xs[i];
        let (a, b) = ((self.xs[i + 1] - x) / h, (x - self.xs[i]) / h);
        let value = a * self.ys[i]
            + b * self.ys[i + 1]
            + ((a * a * a - a) * self.second[i] + (b * b * b - b) * self.second[i + 1]) * h * h
                / 6.0;
        value.is_finite().then_some(value)
    }

    pub fn derivative(&self, x: f64) -> Option<f64> {
        let i = self.segment(x)?;
        let h = self.xs[i + 1] - self.xs[i];
        let (a, b) = ((self.xs[i + 1] - x) / h, (x - self.xs[i]) / h);
        let value = (self.ys[i + 1] - self.ys[i]) / h
            + ((3.0 * b * b - 1.0) * self.second[i + 1] - (3.0 * a * a - 1.0) * self.second[i]) * h
                / 6.0;
        value.is_finite().then_some(value)
    }

    /// Exact integral of the spline over `[lo, hi]`, which
    /// must lie inside the node range.
    pub fn integral(&self, lo: f64, hi: f64) -> Option<f64> {
        if !lo.is_finite() || !hi.is_finite() || lo > hi {
            return None;
        }
        self.segment(lo)?;
        self.segment(hi)?;
        // Antiderivative within segment i at point x.
        let anti = |i: usize, x: f64| -> f64 {
            let h = self.xs[i + 1] - self.xs[i];
            let (a, b) = ((self.xs[i + 1] - x) / h, (x - self.xs[i]) / h);
            h * (self.ys[i] * (1.0 - a * a) / 2.0
                + self.ys[i + 1] * b * b / 2.0
                + h * h / 6.0
                    * (self.second[i] * (a * a / 2.0 - a.powi(4) / 4.0)
                        + self.second[i + 1] * (b.powi(4) / 4.0 - b * b / 2.0)))
        };
        let (first, last) = (self.segment(lo)?, self.segment(hi)?);
        let mut total = 0.0;
        for i in first..=last {
            let seg_lo = if i == first { lo } else { self.xs[i] };
            let seg_hi = if i == last { hi } else { self.xs[i + 1] };
            total += anti(i, seg_hi) - anti(i, seg_lo);
            if !total.is_finite() {
                return None;
            }
        }
        Some(total)
    }
}

// ---------- one-dimensional optimisation ----------

/// A located optimum with its value and iteration count.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Optimum {
    pub x: f64,
    pub fx: f64,
    pub iterations: usize,
}

fn check_optimize(expr: &str, lo: f64, hi: f64, tol: f64) -> Option<()> {
    if expr.is_empty()
        || expr.len() > 4096
        || !lo.is_finite()
        || !hi.is_finite()
        || lo >= hi
        || !tol.is_finite()
        || tol <= 0.0
    {
        return None;
    }
    Some(())
}

/// Reject an "optimum" that is really a pole: neighbours on
/// both sides with opposite signs and magnitudes dwarfing
/// the endpoint scale mean the search slid into a
/// discontinuity (e.g. minimising `1/x` across 0), where
/// reporting a huge finite value would be a lie.
fn optimum_is_pole(expr: &str, x: f64, lo: f64, hi: f64) -> bool {
    let endpoint_scale = [lo, hi]
        .iter()
        .filter_map(|&e| eval_expr(expr, e))
        .map(|v| v.abs())
        .fold(1.0f64, f64::max);
    let h = 1e-6 * (1.0 + x.abs());
    if x - h <= lo || x + h >= hi {
        return false;
    }
    match (eval_expr(expr, x - h), eval_expr(expr, x + h)) {
        (Some(left), Some(right)) => {
            (left < 0.0) != (right < 0.0)
                && left.abs() > 100.0 * endpoint_scale
                && right.abs() > 100.0 * endpoint_scale
        }
        _ => true,
    }
}

/// Golden-section minimisation of an expression in `x` on
/// `[lo, hi]`. Assumes unimodality on the interval (with
/// several local minima it finds one of them); endpoints
/// are honoured, so a monotone function minimises at the
/// correct end. `None` if evaluation fails anywhere probed.
pub fn golden_minimize(expr: &str, lo: f64, hi: f64, tol: f64) -> Option<Optimum> {
    check_optimize(expr, lo, hi, tol)?;
    golden_minimize_sign(expr, lo, hi, tol, 1.0)
}

pub fn golden_maximize(expr: &str, lo: f64, hi: f64, tol: f64) -> Option<Optimum> {
    check_optimize(expr, lo, hi, tol)?;
    golden_minimize_sign(expr, lo, hi, tol, -1.0)
}

fn golden_minimize_sign(expr: &str, lo: f64, hi: f64, tol: f64, sign: f64) -> Option<Optimum> {
    let f = |x: f64| eval_expr(expr, x).map(|v| sign * v);
    let inv_phi = (5.0f64.sqrt() - 1.0) / 2.0;
    let (mut a, mut b) = (lo, hi);
    let mut c = b - inv_phi * (b - a);
    let mut d = a + inv_phi * (b - a);
    let (mut fc, mut fd) = (f(c)?, f(d)?);
    // Track the best probed point too: on a discontinuous
    // function the bracket can walk away from a pole it
    // probed, and reporting a tame endpoint would hide it.
    let mut probed = if fc <= fd { (c, fc) } else { (d, fd) };
    let mut iterations = 0;
    while (b - a) > tol.max(a.abs().max(b.abs()) * f64::EPSILON * 4.0)
        && iterations < MAX_OPTIMIZE_ITERATIONS
    {
        iterations += 1;
        if fc <= fd {
            b = d;
            d = c;
            fd = fc;
            c = b - inv_phi * (b - a);
            fc = f(c)?;
            if fc < probed.1 {
                probed = (c, fc);
            }
        } else {
            a = c;
            c = d;
            fc = fd;
            d = a + inv_phi * (b - a);
            fd = f(d)?;
            if fd < probed.1 {
                probed = (d, fd);
            }
        }
    }
    // Compare the bracket midpoint against both endpoints so
    // monotone functions report the true end, not near it.
    let mid = a / 2.0 + b / 2.0;
    let mut best = (mid, f(mid)?);
    if probed.1 < best.1 {
        best = probed;
    }
    for x in [lo, hi] {
        let fx = f(x)?;
        if fx < best.1 {
            best = (x, fx);
        }
    }
    if optimum_is_pole(expr, best.0, lo, hi) {
        return None;
    }
    Some(Optimum {
        x: best.0,
        fx: sign * best.1,
        iterations,
    })
}

/// Brent minimisation: inverse parabolic interpolation with
/// golden-section fallback, converging superlinearly on
/// smooth functions while never leaving `[lo, hi]`. Same
/// unimodality caveat as [`golden_minimize`].
pub fn brent_minimize(expr: &str, lo: f64, hi: f64, tol: f64) -> Option<Optimum> {
    check_optimize(expr, lo, hi, tol)?;
    brent_minimize_sign(expr, lo, hi, tol, 1.0)
}

pub fn brent_maximize(expr: &str, lo: f64, hi: f64, tol: f64) -> Option<Optimum> {
    check_optimize(expr, lo, hi, tol)?;
    brent_minimize_sign(expr, lo, hi, tol, -1.0)
}

fn brent_minimize_sign(expr: &str, lo: f64, hi: f64, tol: f64, sign: f64) -> Option<Optimum> {
    let f = |x: f64| eval_expr(expr, x).map(|v| sign * v);
    let inv_phi2 = (3.0 - 5.0f64.sqrt()) / 2.0; // 1 - 1/phi
    let (mut a, mut b) = (lo, hi);
    let mut x = a + inv_phi2 * (b - a);
    let (mut w, mut v) = (x, x);
    let (mut fx, mut fw, mut fv) = (f(x)?, f(x)?, f(x)?);
    let (mut d, mut e) = (0.0f64, 0.0f64);
    let mut iterations = 0;
    for _ in 0..MAX_OPTIMIZE_ITERATIONS {
        iterations += 1;
        let mid = a / 2.0 + b / 2.0;
        let tol1 = tol.max(x.abs() * f64::EPSILON * 4.0);
        if (x - mid).abs() <= 2.0 * tol1 - (b - a) / 2.0 {
            break;
        }
        let mut parabolic = false;
        if e.abs() > tol1 {
            // Inverse parabolic step through (v,fv),(w,fw),(x,fx).
            let r = (x - w) * (fx - fv);
            let mut q = (x - v) * (fx - fw);
            let mut p = (x - v) * q - (x - w) * r;
            q = 2.0 * (q - r);
            if q > 0.0 {
                p = -p;
            }
            q = q.abs();
            let etemp = e;
            e = d;
            if p.abs() < (0.5 * q * etemp).abs() && p > q * (a - x) && p < q * (b - x) && q != 0.0 {
                d = p / q;
                parabolic = true;
                if (x + d - a) < 2.0 * tol1 || (b - x - d) < 2.0 * tol1 {
                    d = if mid >= x { tol1 } else { -tol1 };
                }
            }
        }
        if !parabolic {
            e = if x >= mid { a - x } else { b - x };
            d = inv_phi2 * e;
        }
        let u = if d.abs() >= tol1 {
            x + d
        } else if d > 0.0 {
            x + tol1
        } else {
            x - tol1
        };
        if u <= a.min(b) || u >= a.max(b) || !u.is_finite() {
            break;
        }
        let fu = f(u)?;
        if fu <= fx {
            if u >= x {
                a = x;
            } else {
                b = x;
            }
            v = w;
            fv = fw;
            w = x;
            fw = fx;
            x = u;
            fx = fu;
        } else {
            if u < x {
                a = u;
            } else {
                b = u;
            }
            if fu <= fw || w == x {
                v = w;
                fv = fw;
                w = u;
                fw = fu;
            } else if fu <= fv || v == x || v == w {
                v = u;
                fv = fu;
            }
        }
    }
    let mut best = (x, fx);
    for end in [lo, hi] {
        let fe = f(end)?;
        if fe < best.1 {
            best = (end, fe);
        }
    }
    if optimum_is_pole(expr, best.0, lo, hi) {
        return None;
    }
    Some(Optimum {
        x: best.0,
        fx: sign * best.1,
        iterations,
    })
}

// ---------- FFT / convolution ----------

fn check_complex_slice(values: &[Complex]) -> Option<()> {
    values
        .iter()
        .all(|z| z.re.is_finite() && z.im.is_finite())
        .then_some(())
}

/// Naive DFT for arbitrary lengths (capped); the reference
/// the FFT is tested against, and the honest route for
/// non-power-of-two lengths.
pub fn dft(values: &[Complex], inverse: bool) -> Option<Vec<Complex>> {
    if values.is_empty() || values.len() > MAX_DFT_LEN {
        return None;
    }
    check_complex_slice(values)?;
    let n = values.len();
    let sign = if inverse { 1.0 } else { -1.0 };
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        let (mut re, mut im) = (0.0, 0.0);
        for (j, z) in values.iter().enumerate() {
            let angle = sign * std::f64::consts::TAU * (k * j) as f64 / n as f64;
            let (c, s) = (angle.cos(), angle.sin());
            re += z.re * c - z.im * s;
            im += z.re * s + z.im * c;
        }
        if inverse {
            re /= n as f64;
            im /= n as f64;
        }
        out.push(Complex::new(re, im)?);
    }
    Some(out)
}

/// Iterative radix-2 FFT. Length must be a power of two up
/// to [`MAX_FFT_LEN`]; anything else is `None` (use
/// [`dft`], or zero-pad deliberately — padding changes bin
/// spacing, so we do not do it silently).
pub fn fft(values: &[Complex], inverse: bool) -> Option<Vec<Complex>> {
    let n = values.len();
    if n == 0 || n > MAX_FFT_LEN || !n.is_power_of_two() {
        return None;
    }
    check_complex_slice(values)?;
    let mut a = values.to_vec();
    // Bit-reversal permutation.
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = (i as u32).reverse_bits() >> (32 - bits);
        let j = j as usize;
        if j > i {
            a.swap(i, j);
        }
    }
    let sign = if inverse { 1.0 } else { -1.0 };
    let mut len = 2;
    while len <= n {
        let angle = sign * std::f64::consts::TAU / len as f64;
        let wlen = Complex::new(angle.cos(), angle.sin())?;
        for chunk in a.chunks_mut(len) {
            let mut w = Complex::new(1.0, 0.0)?;
            for i in 0..len / 2 {
                let u = chunk[i];
                let v = chunk[i + len / 2].mul(w)?;
                chunk[i] = u.add(v)?;
                chunk[i + len / 2] = u.sub(v)?;
                w = w.mul(wlen)?;
            }
        }
        len *= 2;
    }
    if inverse {
        for z in &mut a {
            z.re /= n as f64;
            z.im /= n as f64;
        }
    }
    check_complex_slice(&a)?;
    Some(a)
}

/// Linear convolution of two real sequences via zero-padded
/// FFT. `None` on empty/non-finite input or when the padded
/// length would exceed [`MAX_FFT_LEN`].
pub fn convolution(a: &[f64], b: &[f64]) -> Option<Vec<f64>> {
    if a.is_empty() || b.is_empty() {
        return None;
    }
    if a.iter().chain(b).any(|v| !v.is_finite()) {
        return None;
    }
    let need = a.len().checked_add(b.len())?.checked_sub(1)?;
    let n = need.next_power_of_two();
    if n > MAX_FFT_LEN {
        return None;
    }
    let pad = |seq: &[f64]| -> Vec<Complex> {
        let mut v: Vec<Complex> = seq.iter().map(|&re| Complex { re, im: 0.0 }).collect();
        v.resize(n, Complex { re: 0.0, im: 0.0 });
        v
    };
    let fa = fft(&pad(a), false)?;
    let fb = fft(&pad(b), false)?;
    let product: Vec<Complex> = fa
        .iter()
        .zip(&fb)
        .map(|(x, y)| x.mul(*y))
        .collect::<Option<_>>()?;
    let back = fft(&product, true)?;
    let out: Vec<f64> = back[..need].iter().map(|z| z.re).collect();
    out.iter().all(|v| v.is_finite()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iv(lo: f64, hi: f64) -> Interval {
        Interval::new(lo, hi).unwrap()
    }

    #[test]
    fn directed_rounding_steps() {
        assert!(next_up(1.0) > 1.0);
        assert!(next_down(1.0) < 1.0);
        assert_eq!(next_up(next_down(1.0)), 1.0);
        assert!(next_up(0.0) > 0.0 && next_up(0.0) < 1e-300);
        assert!(next_down(0.0) < 0.0);
        assert_eq!(next_up(f64::INFINITY), f64::INFINITY);
        assert!(next_up(f64::NAN).is_nan());
        assert!(next_up(-1.0) > -1.0 && next_up(-1.0) < 0.0);
        assert_eq!(next_down(-1.0), -next_up(1.0));
    }

    #[test]
    fn interval_construction_rejects_hostile() {
        assert!(Interval::new(2.0, 1.0).is_none());
        assert!(Interval::new(f64::NAN, 1.0).is_none());
        assert!(Interval::new(0.0, f64::INFINITY).is_none());
        assert!(Interval::around(1.0, -0.5).is_none());
        assert!(Interval::around(f64::NAN, 1.0).is_none());
        let a = Interval::around(10.0, 0.5).unwrap();
        assert!(a.lo <= 9.5 && a.hi >= 10.5 && a.contains(10.0));
    }

    #[test]
    fn interval_arithmetic_contains_truth() {
        // (1..2) + (3..4) contains [4,6]; (1..2)*( -3..4)
        // contains [-6, 8]; division by zero-containing fails.
        let s = iv(1.0, 2.0).add(iv(3.0, 4.0)).unwrap();
        assert!(s.lo <= 4.0 && s.hi >= 6.0);
        let d = iv(1.0, 2.0).sub(iv(3.0, 4.0)).unwrap();
        assert!(d.lo <= -3.0 && d.hi >= -1.0);
        let m = iv(1.0, 2.0).mul(iv(-3.0, 4.0)).unwrap();
        assert!(m.lo <= -6.0 && m.hi >= 8.0);
        let q = iv(1.0, 2.0).div(iv(2.0, 4.0)).unwrap();
        assert!(q.lo <= 0.25 && q.hi >= 1.0);
        assert!(iv(1.0, 2.0).div(iv(-1.0, 1.0)).is_none());
        assert!(iv(-1.0, 1.0).reciprocal().is_none());
        // Overflow is an honest failure.
        assert!(iv(1e308, 1.7e308).add(iv(1e308, 1.7e308)).is_none());
        assert!(iv(1e200, 1e200).mul(iv(1e200, 1e200)).is_none());
        // 0.1 + 0.2 interval contains the exact 0.3 even
        // though f64 0.1+0.2 != 0.3.
        let exact = iv(0.1, 0.1).add(iv(0.2, 0.2)).unwrap();
        assert!(exact.lo <= 0.3 && exact.hi >= 0.3 && exact.contains(0.3));
    }

    #[test]
    fn interval_pow_sqrt_exp_ln_sin() {
        let sq = iv(-2.0, 3.0).pow_int(2).unwrap();
        assert!(sq.lo <= 0.0 && sq.hi >= 9.0);
        let cube = iv(-2.0, 3.0).pow_int(3).unwrap();
        assert!(cube.lo <= -8.0 && cube.hi >= 27.0);
        let inv = iv(2.0, 4.0).pow_int(-1).unwrap();
        assert!(inv.lo <= 0.25 && inv.hi >= 0.5);
        assert!(iv(-1.0, 1.0).pow_int(-2).is_none());
        assert!(iv(1.0, 2.0).pow_int(1000).is_none());
        assert_eq!(iv(5.0, 6.0).pow_int(0), Interval::point(1.0));
        let r = iv(4.0, 9.0).sqrt().unwrap();
        assert!(r.lo <= 2.0 && r.hi >= 3.0);
        assert!(iv(-1.0, 9.0).sqrt().is_none());
        let e = iv(0.0, 1.0).exp().unwrap();
        assert!(e.lo <= 1.0 && e.hi >= std::f64::consts::E);
        assert!(iv(700.0, 800.0).exp().is_none());
        let l = iv(1.0, std::f64::consts::E).ln().unwrap();
        assert!(l.lo <= 0.0 && l.hi >= 1.0);
        assert!(iv(0.0, 1.0).ln().is_none());
        // sin over a range containing pi/2 reaches 1.
        let s = iv(0.0, std::f64::consts::PI).sin().unwrap();
        assert!(s.hi >= 1.0 - 1e-12 && s.lo <= 0.0);
        let full = iv(0.0, 100.0).sin().unwrap();
        assert_eq!((full.lo, full.hi), (-1.0, 1.0));
        let neg = iv(std::f64::consts::PI, std::f64::consts::TAU)
            .sin()
            .unwrap();
        assert!(neg.lo <= -1.0 + 1e-12);
    }

    #[test]
    fn interval_hull_intersect_abs() {
        assert_eq!(iv(1.0, 2.0).hull(iv(5.0, 6.0)), iv(1.0, 6.0));
        assert_eq!(iv(1.0, 3.0).intersect(iv(2.0, 4.0)), Some(iv(2.0, 3.0)));
        assert!(iv(1.0, 2.0).intersect(iv(3.0, 4.0)).is_none());
        assert_eq!(iv(-3.0, 1.0).abs(), iv(0.0, 3.0));
        assert_eq!(iv(-3.0, -1.0).abs(), iv(1.0, 3.0));
        assert_eq!(iv(1.0, 2.0).neg(), iv(-2.0, -1.0));
        assert!((iv(1.0, 3.0).mid() - 2.0).abs() < 1e-15);
        assert_eq!(iv(1.0, 3.0).width(), 2.0);
    }

    fn rat(n: i128, d: i128) -> Rational {
        Rational::new(n, d).unwrap()
    }

    #[test]
    fn rational_normalisation_and_parse() {
        assert_eq!(rat(6, -8).to_string(), "-3/4");
        assert_eq!(rat(0, 99).to_string(), "0");
        assert!(Rational::new(1, 0).is_none());
        assert_eq!(Rational::parse("22/7"), Some(rat(22, 7)));
        assert_eq!(Rational::parse("-1.25"), Some(rat(-5, 4)));
        assert_eq!(Rational::parse("0.1"), Some(rat(1, 10)));
        assert_eq!(Rational::parse("3e-2"), Some(rat(3, 100)));
        assert_eq!(Rational::parse(".5"), Some(rat(1, 2)));
        assert_eq!(Rational::parse("42"), Some(rat(42, 1)));
        assert!(Rational::parse("").is_none());
        assert!(Rational::parse("1/0").is_none());
        assert!(Rational::parse("abc").is_none());
        assert!(Rational::parse("1.2.3").is_none());
        assert!(Rational::parse(&"9".repeat(200)).is_none());
        assert!(Rational::parse("1e999").is_none());
        assert!(Rational::parse("--1").is_none());
    }

    #[test]
    fn rational_arithmetic_exact() {
        // The classic: 1/10 + 2/10 = 3/10 exactly.
        assert_eq!(rat(1, 10).add(rat(2, 10)), Some(rat(3, 10)));
        assert_eq!(rat(1, 2).sub(rat(3, 4)), Some(rat(-1, 4)));
        assert_eq!(rat(2, 3).mul(rat(9, 4)), Some(rat(3, 2)));
        assert_eq!(rat(2, 3).div(rat(4, 9)), Some(rat(3, 2)));
        assert!(rat(1, 2).div(rat(0, 1)).is_none());
        assert_eq!(rat(2, 3).pow_int(3), Some(rat(8, 27)));
        assert_eq!(rat(2, 3).pow_int(-2), Some(rat(9, 4)));
        assert_eq!(rat(5, 7).pow_int(0), Some(rat(1, 1)));
        assert!(rat(10, 1).pow_int(64).is_none()); // overflow
        assert!(rat(2, 1).pow_int(1000).is_none()); // cap
                                                    // Cross-cancellation saves big-but-reducible products.
        let big = rat(1i128 << 100, 3);
        assert_eq!(big.mul(rat(3, 1i128 << 100)), Some(rat(1, 1)));
    }

    #[test]
    fn rational_order_floor_decimal_mediant() {
        assert!(rat(1, 3) < rat(1, 2));
        assert!(rat(-7, 2) < rat(-3, 1));
        assert_eq!(rat(7, 2).floor(), Some(3));
        assert_eq!(rat(-7, 2).floor(), Some(-4));
        assert_eq!(rat(-7, 2).ceil(), Some(-3));
        assert_eq!(rat(6, 3).ceil(), Some(2));
        assert_eq!(rat(1, 7).to_decimal_string(6).unwrap(), "0.142857");
        assert_eq!(rat(-22, 7).to_decimal_string(4).unwrap(), "-3.1428");
        assert!(rat(1, 7).to_decimal_string(201).is_none());
        let m = rat(1, 3).mediant(rat(1, 2)).unwrap();
        assert_eq!(m, rat(2, 5));
        assert!(rat(1, 3) < m && m < rat(1, 2));
        assert!((rat(1, 3).to_f64() - 1.0 / 3.0).abs() < 1e-16);
    }

    #[test]
    fn complex_arithmetic() {
        let a = Complex::new(3.0, 4.0).unwrap();
        let b = Complex::new(1.0, -2.0).unwrap();
        assert_eq!(a.abs(), 5.0);
        assert_eq!(a.add(b), Complex::new(4.0, 2.0));
        assert_eq!(a.mul(b), Complex::new(11.0, -2.0));
        let q = a.div(b).unwrap();
        assert!((q.re + 1.0).abs() < 1e-12 && (q.im - 2.0).abs() < 1e-12);
        assert!(a.div(Complex::new(0.0, 0.0).unwrap()).is_none());
        assert!(Complex::new(f64::NAN, 0.0).is_none());
        assert!(Complex::new(1e308, 1e308)
            .unwrap()
            .mul(Complex::new(1e308, 0.0).unwrap())
            .is_none());
        let i = Complex::new(0.0, 1.0).unwrap();
        assert_eq!(i.pow_int(2), Complex::new(-1.0, 0.0));
        assert_eq!(i.pow_int(4), Complex::new(1.0, 0.0));
        assert_eq!(i.pow_int(-1), Complex::new(0.0, -1.0));
        assert!(i.pow_int(1000).is_none());
    }

    #[test]
    fn complex_transcendentals_and_roots() {
        // e^(i pi) = -1
        let e = Complex::new(0.0, std::f64::consts::PI)
            .unwrap()
            .exp()
            .unwrap();
        assert!((e.re + 1.0).abs() < 1e-12 && e.im.abs() < 1e-12);
        let l = Complex::new(-1.0, 0.0).unwrap().ln().unwrap();
        assert!(l.re.abs() < 1e-12 && (l.im - std::f64::consts::PI).abs() < 1e-12);
        assert!(Complex::new(0.0, 0.0).unwrap().ln().is_none());
        let s = Complex::new(-4.0, 0.0).unwrap().sqrt().unwrap();
        assert!(s.re.abs() < 1e-12 && (s.im - 2.0).abs() < 1e-12);
        let roots = Complex::new(1.0, 0.0).unwrap().nth_roots(4).unwrap();
        assert_eq!(roots.len(), 4);
        for r in &roots {
            let p = r.pow_int(4).unwrap();
            assert!((p.re - 1.0).abs() < 1e-9 && p.im.abs() < 1e-9);
        }
        assert!(Complex::new(1.0, 0.0).unwrap().nth_roots(0).is_none());
        assert!(Complex::new(1.0, 0.0).unwrap().nth_roots(10_000).is_none());
        assert_eq!(Complex::new(3.0, -4.0).unwrap().to_string(), "3 - 4i");
    }

    fn mat(rows: &[&[f64]]) -> Matrix {
        Matrix::from_rows(rows).unwrap()
    }

    #[test]
    fn matrix_construction_rejects_hostile() {
        assert!(Matrix::from_rows(&[]).is_none());
        assert!(Matrix::from_rows(&[&[1.0], &[1.0, 2.0]]).is_none());
        assert!(Matrix::from_rows(&[&[f64::NAN]]).is_none());
        assert!(Matrix::from_rows(&[&[f64::INFINITY]]).is_none());
        let wide = vec![1.0; MAX_MATRIX_DIM + 1];
        assert!(Matrix::from_rows(&[&wide]).is_none());
        assert!(Matrix::identity(0).is_none());
    }

    #[test]
    fn matrix_ops() {
        let a = mat(&[&[1.0, 2.0], &[3.0, 4.0]]);
        let b = mat(&[&[5.0, 6.0], &[7.0, 8.0]]);
        let p = a.mul(&b).unwrap();
        assert_eq!(p.get(0, 0), Some(19.0));
        assert_eq!(p.get(1, 1), Some(50.0));
        assert!(a.mul(&mat(&[&[1.0]])).is_none());
        assert_eq!(a.transpose().get(0, 1), Some(3.0));
        assert_eq!(a.add(&b).unwrap().get(1, 1), Some(12.0));
        assert_eq!(a.trace(), Some(5.0));
        assert_eq!(a.mul_vec(&[1.0, 1.0]), Some(vec![3.0, 7.0]));
        assert!(a.mul_vec(&[f64::NAN, 1.0]).is_none());
        assert_eq!(a.determinant(), Some(-2.0));
        assert_eq!(mat(&[&[2.0, 0.0], &[0.0, 3.0]]).determinant(), Some(6.0));
        // Row swap flips the sign.
        assert_eq!(mat(&[&[0.0, 1.0], &[1.0, 0.0]]).determinant(), Some(-1.0));
        assert_eq!(mat(&[&[1.0, 2.0], &[2.0, 4.0]]).determinant(), Some(0.0));
    }

    #[test]
    fn matrix_solve_inverse_rank_condition() {
        let a = mat(&[&[2.0, 1.0], &[1.0, 3.0]]);
        let x = a.solve(&[5.0, 10.0]).unwrap();
        assert!((x[0] - 1.0).abs() < 1e-12 && (x[1] - 3.0).abs() < 1e-12);
        let inv = a.inverse().unwrap();
        let prod = a.mul(&inv).unwrap();
        assert!((prod.get(0, 0).unwrap() - 1.0).abs() < 1e-12);
        assert!(prod.get(0, 1).unwrap().abs() < 1e-12);
        // Singular / near-singular systems fail honestly.
        let sing = mat(&[&[1.0, 2.0], &[2.0, 4.0]]);
        assert!(sing.solve(&[1.0, 2.0]).is_none());
        assert!(sing.inverse().is_none());
        assert_eq!(sing.rank(), 1);
        assert_eq!(a.rank(), 2);
        let cond = Matrix::identity(3).unwrap().condition_inf().unwrap();
        assert!((cond - 1.0).abs() < 1e-12);
        assert!(a.solve(&[1.0]).is_none());
        assert!(a.solve(&[f64::NAN, 1.0]).is_none());
        // 3x3 with known solution x = (1, -2, 3).
        let a3 = mat(&[&[3.0, 2.0, -1.0], &[2.0, -2.0, 4.0], &[-1.0, 0.5, -1.0]]);
        let x3 = a3.solve(&[-4.0, 18.0, -5.0]).unwrap();
        assert!((x3[0] - 1.0).abs() < 1e-9);
        assert!((x3[1] + 2.0).abs() < 1e-9);
        assert!((x3[2] - 3.0).abs() < 1e-9);
    }

    #[test]
    fn polynomial_eval_derivative_integral() {
        // 1 + 2x + 3x^2 at x=2 is 17.
        assert_eq!(poly_eval(&[1.0, 2.0, 3.0], 2.0), Some(17.0));
        assert_eq!(poly_derivative(&[1.0, 2.0, 3.0]), Some(vec![2.0, 6.0]));
        assert_eq!(poly_derivative(&[5.0]), Some(vec![0.0]));
        assert_eq!(poly_integral(&[2.0, 6.0]), Some(vec![0.0, 2.0, 3.0]));
        assert!(poly_eval(&[], 1.0).is_none());
        assert!(poly_eval(&[1.0], f64::NAN).is_none());
        assert!(poly_eval(&[1e308, 1e308], 10.0).is_none());
        assert!(poly_eval(&vec![1.0; MAX_POLY_DEGREE + 2], 1.0).is_none());
    }

    #[test]
    fn polynomial_regression_exact_and_noisy() {
        // y = 1 + 2x + 3x^2 exactly.
        let xs: Vec<f64> = (0..8).map(|i| i as f64).collect();
        let ys: Vec<f64> = xs.iter().map(|x| 1.0 + 2.0 * x + 3.0 * x * x).collect();
        let fit = polynomial_regression(&xs, &ys, 2).unwrap();
        assert!((fit.coeffs[0] - 1.0).abs() < 1e-6);
        assert!((fit.coeffs[1] - 2.0).abs() < 1e-6);
        assert!((fit.coeffs[2] - 3.0).abs() < 1e-6);
        assert!(fit.r_squared > 0.999999);
        assert!(fit.rmse < 1e-6);
        // Linear fit through noisy data: slope near 2.
        let fit1 = polynomial_regression(&[0.0, 1.0, 2.0, 3.0, 4.0], &[1.1, 2.9, 5.2, 6.8, 9.1], 1)
            .unwrap();
        assert!((fit1.coeffs[1] - 2.0).abs() < 0.1);
        assert!(fit1.r_squared > 0.98 && fit1.r_squared <= 1.0);
        // Large-offset x (years) stays conditioned.
        let years: Vec<f64> = (2020..2030).map(|y| y as f64).collect();
        let vals: Vec<f64> = years.iter().map(|y| 3.0 * (y - 2020.0) + 7.0).collect();
        let fit_y = polynomial_regression(&years, &vals, 1).unwrap();
        assert!((fit_y.coeffs[1] - 3.0).abs() < 1e-6);
        // Constant fit.
        let fit0 = polynomial_regression(&[1.0, 2.0, 3.0], &[4.0, 4.0, 4.0], 0).unwrap();
        assert!((fit0.coeffs[0] - 4.0).abs() < 1e-12);
        assert_eq!(fit0.r_squared, 1.0);
    }

    #[test]
    fn polynomial_regression_rejects_hostile() {
        assert!(polynomial_regression(&[1.0], &[1.0, 2.0], 1).is_none());
        assert!(polynomial_regression(&[1.0, 2.0], &[1.0, 2.0], 5).is_none());
        assert!(polynomial_regression(&[1.0, 2.0], &[1.0, f64::NAN], 1).is_none());
        // All x equal, degree > 0: singular.
        assert!(polynomial_regression(&[2.0, 2.0, 2.0], &[1.0, 2.0, 3.0], 1).is_none());
        assert!(polynomial_regression(&[], &[], 0).is_none());
    }

    #[test]
    fn root_finding_methods_agree() {
        for solver in [bisect_root, illinois_root, newton_root_bracketed] {
            let r = solver("x^2 - 2", 0.0, 2.0, 1e-12).unwrap();
            assert!((r.root - 2.0f64.sqrt()).abs() < 1e-9, "{r:?}");
            assert!(r.residual.abs() < 1e-6);
            assert!(r.iterations <= MAX_ROOT_ITERATIONS);
        }
        // Illinois / Newton converge in far fewer steps than
        // bisection on a smooth problem.
        let b = bisect_root("x^2 - 2", 0.0, 2.0, 1e-12).unwrap();
        let i = illinois_root("x^2 - 2", 0.0, 2.0, 1e-12).unwrap();
        assert!(i.iterations < b.iterations);
        // cos(x) = x (Dottie number).
        let d = newton_root_bracketed("cos(x) - x", 0.0, 1.0, 1e-13).unwrap();
        assert!((d.root - 0.7390851332151607).abs() < 1e-9);
        // Endpoint root.
        let e = bisect_root("x - 1", 1.0, 5.0, 1e-9).unwrap();
        assert_eq!(e.root, 1.0);
    }

    #[test]
    fn root_finding_rejects_hostile() {
        // No sign change.
        assert!(bisect_root("x^2 + 1", -1.0, 1.0, 1e-9).is_none());
        assert!(illinois_root("x^2 + 1", -1.0, 1.0, 1e-9).is_none());
        assert!(newton_root_bracketed("x^2 + 1", -1.0, 1.0, 1e-9).is_none());
        // Bad bracket / tolerance / expression.
        assert!(bisect_root("x", 2.0, 1.0, 1e-9).is_none());
        assert!(bisect_root("x", 0.0, 1.0, 0.0).is_none());
        assert!(bisect_root("x", 0.0, f64::INFINITY, 1e-9).is_none());
        assert!(bisect_root("not a function!!", 0.0, 1.0, 1e-9).is_none());
        assert!(bisect_root("", 0.0, 1.0, 1e-9).is_none());
        // Singularity inside the bracket: 1/x straddles but
        // evaluation blows up near 0; must not panic and any
        // returned root must be near the pole, residual large
        // or evaluation failure -> None. Either is honest.
        if let Some(r) = bisect_root("1/x", -1.0, 1.0, 1e-12) {
            assert!(r.root.abs() < 1e-6);
        }
    }

    #[test]
    fn quadrature_with_error_estimates() {
        // Integral of sin over [0, pi] is 2.
        let s = simpson_integral("sin(x)", 0.0, std::f64::consts::PI, 100).unwrap();
        assert!((s.value - 2.0).abs() < 1e-8);
        assert!(s.error_estimate < 1e-6);
        assert_eq!(s.panels, 200);
        // Integral of x^2 over [0,1] is 1/3; Simpson is exact
        // for quadratics, error estimate ~0.
        let q = simpson_integral("x^2", 0.0, 1.0, 10).unwrap();
        assert!((q.value - 1.0 / 3.0).abs() < 1e-12);
        assert!(q.error_estimate < 1e-12);
        // Reversed limits negate.
        let r = simpson_integral("x^2", 1.0, 0.0, 10).unwrap();
        assert!((r.value + 1.0 / 3.0).abs() < 1e-12);
        // Trapezoid on a periodic integrand over a full period.
        let t = trapezoid_integral("sin(x)", 0.0, std::f64::consts::TAU, 64).unwrap();
        assert!(t.value.abs() < 1e-9);
        // Hostile inputs.
        assert!(simpson_integral("x", 0.0, 1.0, 3).is_none()); // odd
        assert!(simpson_integral("x", 0.0, 1.0, 0).is_none());
        assert!(simpson_integral("x", 0.0, 1.0, 1_000_000).is_none());
        assert!(simpson_integral("1/x", -1.0, 1.0, 100).is_none());
        assert!(trapezoid_integral("x", 1.0, 1.0, 10).is_none());
        assert!(trapezoid_integral("x", 0.0, f64::NAN, 10).is_none());
    }

    #[test]
    fn matrix_norms_sub_scale_symmetry() {
        let a = mat(&[&[1.0, 2.0], &[3.0, 4.0]]);
        assert!((a.norm_frobenius().unwrap() - 30.0f64.sqrt()).abs() < 1e-12);
        assert_eq!(a.norm_one(), Some(6.0));
        assert_eq!(a.norm_inf(), Some(7.0));
        assert!(!a.is_symmetric());
        assert!(mat(&[&[2.0, 1.0], &[1.0, 2.0]]).is_symmetric());
        assert_eq!(a.sub(&a).unwrap().norm_frobenius(), Some(0.0));
        assert!(a.sub(&mat(&[&[1.0]])).is_none());
        assert_eq!(a.scale(2.0).unwrap().get(1, 1), Some(8.0));
        assert!(a.scale(f64::INFINITY).is_none());
        assert!(a.scale(1e308).is_none()); // overflow refused
                                           // Frobenius stays finite where sum-of-squares overflows.
        let big = mat(&[&[1e308, 1e308]]);
        assert!(big.norm_frobenius().unwrap().is_finite());
    }

    #[test]
    fn cholesky_factor_and_solve() {
        let a = mat(&[&[4.0, 2.0], &[2.0, 3.0]]);
        let l = a.cholesky().unwrap();
        let rebuilt = l.mul(&l.transpose()).unwrap();
        for r in 0..2 {
            for c in 0..2 {
                assert!((rebuilt.get(r, c).unwrap() - a.get(r, c).unwrap()).abs() < 1e-12);
            }
        }
        let x = a.cholesky_solve(&[6.0, 5.0]).unwrap();
        assert!((x[0] - 1.0).abs() < 1e-12 && (x[1] - 1.0).abs() < 1e-12);
        // Indefinite, semidefinite, asymmetric, zero: refused.
        assert!(mat(&[&[1.0, 2.0], &[2.0, 1.0]]).cholesky().is_none());
        assert!(mat(&[&[1.0, 1.0], &[1.0, 1.0]]).cholesky().is_none());
        assert!(mat(&[&[4.0, 2.0], &[0.0, 3.0]]).cholesky().is_none());
        assert!(mat(&[&[0.0]]).cholesky().is_none());
        assert!(a.cholesky_solve(&[1.0]).is_none());
        assert!(a.cholesky_solve(&[f64::NAN, 1.0]).is_none());
    }

    #[test]
    fn qr_and_least_squares() {
        let a = mat(&[&[1.0, 1.0], &[1.0, 2.0], &[1.0, 3.0], &[1.0, 4.0]]);
        let (q, r) = a.qr().unwrap();
        // Q orthonormal, R upper trapezoidal, A = Q R.
        let qtq = q.transpose().mul(&q).unwrap();
        for i in 0..4 {
            for j in 0..4 {
                let want = if i == j { 1.0 } else { 0.0 };
                assert!((qtq.get(i, j).unwrap() - want).abs() < 1e-12);
            }
        }
        assert_eq!(r.get(2, 0), Some(0.0));
        assert_eq!(r.get(3, 1), Some(0.0));
        let qr_prod = q.mul(&r).unwrap();
        for i in 0..4 {
            for j in 0..2 {
                assert!((qr_prod.get(i, j).unwrap() - a.get(i, j).unwrap()).abs() < 1e-12);
            }
        }
        // Fit y = 1 + 2x exactly, then with noise.
        let exact = a.least_squares(&[3.0, 5.0, 7.0, 9.0]).unwrap();
        assert!((exact.x[0] - 1.0).abs() < 1e-12 && (exact.x[1] - 2.0).abs() < 1e-12);
        assert!(exact.residual_norm < 1e-12);
        assert_eq!(exact.rank, 2);
        let noisy = a.least_squares(&[3.1, 4.9, 7.2, 8.8]).unwrap();
        assert!(noisy.residual_norm > 0.0 && noisy.residual_norm < 0.5);
        // Residual is orthogonal to the column space (normal eqs).
        let fitted = a.mul_vec(&noisy.x).unwrap();
        let resid: Vec<f64> = fitted
            .iter()
            .zip([3.1, 4.9, 7.2, 8.8])
            .map(|(f, b)| b - f)
            .collect();
        assert!(resid.iter().sum::<f64>().abs() < 1e-9);
        let weighted: f64 = resid
            .iter()
            .enumerate()
            .map(|(i, r)| (i as f64 + 1.0) * r)
            .sum();
        assert!(weighted.abs() < 1e-9);
        // Rank-deficient and wide matrices refused.
        let deficient = mat(&[&[1.0, 2.0], &[2.0, 4.0], &[3.0, 6.0]]);
        assert!(deficient.least_squares(&[1.0, 2.0, 3.0]).is_none());
        assert!(mat(&[&[1.0, 2.0, 3.0]]).qr().is_none());
        assert!(a.least_squares(&[1.0]).is_none());
        assert!(a.least_squares(&[1.0, 2.0, 3.0, f64::INFINITY]).is_none());
    }

    #[test]
    fn symmetric_eigen_jacobi() {
        let a = mat(&[&[2.0, 1.0], &[1.0, 2.0]]);
        let eig = a.symmetric_eigen().unwrap();
        assert!((eig.values[0] - 3.0).abs() < 1e-12);
        assert!((eig.values[1] - 1.0).abs() < 1e-12);
        // A v = lambda v for each column; vectors orthonormal.
        for col in 0..2 {
            let vec: Vec<f64> = (0..2).map(|r| eig.vectors.get(r, col).unwrap()).collect();
            let av = a.mul_vec(&vec).unwrap();
            for r in 0..2 {
                assert!((av[r] - eig.values[col] * vec[r]).abs() < 1e-12);
            }
            assert!((vec.iter().map(|v| v * v).sum::<f64>() - 1.0).abs() < 1e-12);
        }
        // 3x3 with known spectrum: diag-dominant tridiagonal
        // 2,-1 has eigenvalues 2-2cos(k pi/4) = 2-sqrt2, 2, 2+sqrt2.
        let t = mat(&[&[2.0, -1.0, 0.0], &[-1.0, 2.0, -1.0], &[0.0, -1.0, 2.0]]);
        let eig = t.symmetric_eigen().unwrap();
        let s = 2.0f64.sqrt();
        assert!((eig.values[0] - (2.0 + s)).abs() < 1e-12);
        assert!((eig.values[1] - 2.0).abs() < 1e-12);
        assert!((eig.values[2] - (2.0 - s)).abs() < 1e-12);
        // Trace = sum of eigenvalues; det = product.
        assert!((eig.values.iter().sum::<f64>() - t.trace().unwrap()).abs() < 1e-12);
        // Repeated eigenvalues and zero matrix.
        let eig = Matrix::identity(3).unwrap().symmetric_eigen().unwrap();
        assert!(eig.values.iter().all(|v| (v - 1.0).abs() < 1e-12));
        let eig = mat(&[&[0.0, 0.0], &[0.0, 0.0]]).symmetric_eigen().unwrap();
        assert_eq!(eig.values, vec![0.0, 0.0]);
        // Non-symmetric refused.
        assert!(mat(&[&[1.0, 2.0], &[0.0, 1.0]]).symmetric_eigen().is_none());
        assert!(mat(&[&[1.0, 2.0, 3.0], &[4.0, 5.0, 6.0]])
            .symmetric_eigen()
            .is_none());
    }

    #[test]
    fn polynomial_arithmetic() {
        // (1 + x)(1 - x) = 1 - x^2
        assert_eq!(
            poly_mul(&[1.0, 1.0], &[1.0, -1.0]).unwrap(),
            vec![1.0, 0.0, -1.0]
        );
        assert_eq!(poly_add(&[1.0, 2.0], &[3.0]).unwrap(), vec![4.0, 2.0]);
        // (x^2 - 1) / (x - 1) = x + 1 remainder 0
        let (q, r) = poly_divmod(&[-1.0, 0.0, 1.0], &[-1.0, 1.0]).unwrap();
        assert_eq!(q, vec![1.0, 1.0]);
        assert_eq!(r, vec![0.0]);
        // (x^2 + 1) / (x + 1) = x - 1 remainder 2
        let (q, r) = poly_divmod(&[1.0, 0.0, 1.0], &[1.0, 1.0]).unwrap();
        assert_eq!(q, vec![-1.0, 1.0]);
        assert_eq!(r, vec![2.0]);
        // Identity a = q b + r on a non-trivial case.
        let a = [3.0, -2.0, 0.0, 5.0, 1.0];
        let b = [1.0, 2.0, 1.0];
        let (q, r) = poly_divmod(&a, &b).unwrap();
        let rebuilt = poly_add(&poly_mul(&q, &b).unwrap(), &r).unwrap();
        for (got, want) in rebuilt.iter().zip(a.iter()) {
            assert!((got - want).abs() < 1e-9);
        }
        assert!(poly_divmod(&a, &[0.0]).is_none());
        // Compose: (x^2) o (x + 1) = x^2 + 2x + 1
        assert_eq!(
            poly_compose(&[0.0, 0.0, 1.0], &[1.0, 1.0]).unwrap(),
            vec![1.0, 2.0, 1.0]
        );
        assert!(poly_mul(&[f64::NAN], &[1.0]).is_none());
        assert!(poly_mul(&vec![1.0; 40], &vec![1.0; 40]).is_none()); // degree cap
    }

    #[test]
    fn polynomial_real_roots_isolation() {
        // (x-1)(x-2)(x-3) = x^3 - 6x^2 + 11x - 6
        let roots = poly_real_roots(&[-6.0, 11.0, -6.0, 1.0]).unwrap();
        assert_eq!(roots.len(), 3);
        for (got, want) in roots.iter().zip([1.0, 2.0, 3.0]) {
            assert!((got - want).abs() < 1e-9, "{got} vs {want}");
        }
        // Double root reported once, plus a simple root:
        // (x-1)^2 (x+2) = x^3 - 3x + 2... expand: (x^2-2x+1)(x+2)
        // = x^3 + 0x^2 - 3x + 2
        let roots = poly_real_roots(&[2.0, -3.0, 0.0, 1.0]).unwrap();
        assert_eq!(roots.len(), 2, "{roots:?}");
        assert!((roots[0] + 2.0).abs() < 1e-9 && (roots[1] - 1.0).abs() < 1e-9);
        // No real roots; near miss is not a root.
        assert!(poly_real_roots(&[1.0, 0.0, 1.0]).unwrap().is_empty());
        assert!(poly_real_roots(&[1e-6, 0.0, 1.0]).unwrap().is_empty());
        // x^4 - 5x^2 + 4 = (x^2-1)(x^2-4): four roots.
        let roots = poly_real_roots(&[4.0, 0.0, -5.0, 0.0, 1.0]).unwrap();
        assert_eq!(roots.len(), 4);
        for (got, want) in roots.iter().zip([-2.0, -1.0, 1.0, 2.0]) {
            assert!((got - want).abs() < 1e-9);
        }
        // Large coefficients normalised away.
        let roots = poly_real_roots(&[-6e200, 11e200, -6e200, 1e200]).unwrap();
        assert_eq!(roots.len(), 3);
        // Constant / zero / hostile.
        assert!(poly_real_roots(&[5.0]).unwrap().is_empty());
        assert!(poly_real_roots(&[0.0]).unwrap().is_empty());
        assert!(poly_real_roots(&[f64::INFINITY, 1.0]).is_none());
        assert!(poly_real_roots(&[]).is_none());
        // Root residual check on a quintic with irrational roots.
        let coeffs = [-1.0, -1.0, 0.0, 0.0, 0.0, 1.0]; // x^5 - x - 1
        let roots = poly_real_roots(&coeffs).unwrap();
        assert_eq!(roots.len(), 1);
        assert!(poly_eval(&coeffs, roots[0]).unwrap().abs() < 1e-9);
    }

    #[test]
    fn interpolation_newton_barycentric_spline() {
        let xs = [0.0, 1.0, 2.0, 3.0];
        let ys = [1.0, 3.0, 7.0, 13.0]; // x^2 + x + 1
        for x in [0.5, 1.5, 2.25] {
            let want = x * x + x + 1.0;
            assert!((interpolate_newton(&xs, &ys, x).unwrap() - want).abs() < 1e-12);
            assert!((interpolate_barycentric(&xs, &ys, x).unwrap() - want).abs() < 1e-12);
        }
        assert_eq!(interpolate_barycentric(&xs, &ys, 2.0), Some(7.0));
        // Hostile nodes.
        assert!(interpolate_newton(&[0.0, 0.0], &[1.0, 2.0], 0.5).is_none());
        assert!(interpolate_newton(&[1.0, 0.0], &[1.0, 2.0], 0.5).is_none());
        assert!(interpolate_newton(&xs, &[1.0], 0.5).is_none());
        assert!(interpolate_barycentric(&xs, &ys, f64::NAN).is_none());

        // Natural spline through sin samples: nodes exact,
        // interior close, extrapolation refused.
        let n = 17;
        let xs: Vec<f64> = (0..n)
            .map(|i| i as f64 * std::f64::consts::PI / 8.0)
            .collect();
        let ys: Vec<f64> = xs.iter().map(|x| x.sin()).collect();
        let spline = CubicSpline::new(&xs, &ys).unwrap();
        for (x, y) in xs.iter().zip(&ys) {
            assert!((spline.eval(*x).unwrap() - y).abs() < 1e-12);
        }
        assert!((spline.eval(1.0).unwrap() - 1.0f64.sin()).abs() < 1e-4);
        assert!((spline.derivative(0.0).unwrap() - 1.0).abs() < 0.05);
        // Integral of sin over [0, 2pi] is 0; over [0, pi] is 2.
        assert!(spline.integral(0.0, std::f64::consts::TAU).unwrap().abs() < 1e-3);
        assert!((spline.integral(0.0, std::f64::consts::PI).unwrap() - 2.0).abs() < 1e-3);
        assert!(spline.eval(-0.1).is_none());
        assert!(spline.eval(7.0).is_none());
        assert!(spline.integral(0.0, 7.0).is_none());
        assert!(spline.integral(2.0, 1.0).is_none());
        // Two-point spline is the straight line.
        let line = CubicSpline::new(&[0.0, 2.0], &[1.0, 5.0]).unwrap();
        assert_eq!(line.eval(1.0), Some(3.0));
        assert_eq!(line.derivative(1.0), Some(2.0));
        assert_eq!(line.integral(0.0, 2.0), Some(6.0));
        assert!(CubicSpline::new(&[0.0, 0.0], &[1.0, 2.0]).is_none());
    }

    #[test]
    fn optimisation_golden_and_brent() {
        // (x-2)^2 + 1: minimum 1 at x=2.
        for opt in [
            golden_minimize("(x-2)^2 + 1", -5.0, 5.0, 1e-12).unwrap(),
            brent_minimize("(x-2)^2 + 1", -5.0, 5.0, 1e-12).unwrap(),
        ] {
            assert!((opt.x - 2.0).abs() < 1e-6, "{opt:?}");
            assert!((opt.fx - 1.0).abs() < 1e-9);
        }
        // Brent converges in far fewer iterations on smooth f.
        let g = golden_minimize("cos(x)", 0.0, 6.0, 1e-12).unwrap();
        let b = brent_minimize("cos(x)", 0.0, 6.0, 1e-12).unwrap();
        assert!((g.x - std::f64::consts::PI).abs() < 1e-6);
        assert!((b.x - std::f64::consts::PI).abs() < 1e-8);
        assert!(
            b.iterations < g.iterations,
            "{} vs {}",
            b.iterations,
            g.iterations
        );
        // Maximise, and monotone endpoints.
        let m = brent_maximize("-(x-1)^2", -3.0, 4.0, 1e-12).unwrap();
        assert!((m.x - 1.0).abs() < 1e-6 && m.fx.abs() < 1e-9);
        let m = golden_maximize("x", 0.0, 3.0, 1e-12).unwrap();
        assert_eq!(m.x, 3.0);
        let m = brent_minimize("x", 0.0, 3.0, 1e-12).unwrap();
        assert_eq!(m.x, 0.0);
        // Hostile.
        assert!(golden_minimize("x", 1.0, 1.0, 1e-9).is_none());
        assert!(brent_minimize("x", 0.0, 1.0, 0.0).is_none());
        assert!(brent_minimize("1/x", -1.0, 1.0, 1e-9).is_none()); // pole, not a minimum
        assert!(golden_minimize("1/x", -1.0, 1.0, 1e-9).is_none());
        assert!(golden_minimize("", 0.0, 1.0, 1e-9).is_none());
    }

    #[test]
    fn fft_dft_convolution() {
        let z = |re: f64, im: f64| Complex { re, im };
        // FFT agrees with naive DFT on a non-trivial signal.
        let signal: Vec<Complex> = (0..16)
            .map(|i| z((i as f64 * 0.7).sin(), (i as f64 * 1.3).cos() * 0.5))
            .collect();
        let fast = fft(&signal, false).unwrap();
        let slow = dft(&signal, false).unwrap();
        for (f, s) in fast.iter().zip(&slow) {
            assert!((f.re - s.re).abs() < 1e-10 && (f.im - s.im).abs() < 1e-10);
        }
        // Round trip.
        let back = fft(&fast, true).unwrap();
        for (got, want) in back.iter().zip(&signal) {
            assert!((got.re - want.re).abs() < 1e-12 && (got.im - want.im).abs() < 1e-12);
        }
        // Delta -> flat spectrum; constant -> single DC bin.
        let delta = fft(&[z(1.0, 0.0), z(0.0, 0.0), z(0.0, 0.0), z(0.0, 0.0)], false).unwrap();
        assert!(delta
            .iter()
            .all(|v| (v.re - 1.0).abs() < 1e-12 && v.im.abs() < 1e-12));
        let dc = fft(&[z(1.0, 0.0); 4], false).unwrap();
        assert!((dc[0].re - 4.0).abs() < 1e-12);
        assert!(dc[1..].iter().all(|v| v.abs() < 1e-12));
        // Hostile lengths / values.
        assert!(fft(&[z(1.0, 0.0); 3], false).is_none());
        assert!(fft(&[], false).is_none());
        assert!(fft(&[z(f64::NAN, 0.0), z(0.0, 0.0)], false).is_none());
        assert!(dft(&vec![z(0.0, 0.0); MAX_DFT_LEN + 1], false).is_none());
        // Convolution: [1,2,3] * [1,1] = [1,3,5,3].
        let conv = convolution(&[1.0, 2.0, 3.0], &[1.0, 1.0]).unwrap();
        assert_eq!(conv.len(), 4);
        for (got, want) in conv.iter().zip([1.0, 3.0, 5.0, 3.0]) {
            assert!((got - want).abs() < 1e-9);
        }
        // Polynomial product via convolution agrees with poly_mul.
        let conv = convolution(&[1.0, -2.0, 3.0], &[4.0, 5.0]).unwrap();
        let poly = poly_mul(&[1.0, -2.0, 3.0], &[4.0, 5.0]).unwrap();
        for (got, want) in conv.iter().zip(&poly) {
            assert!((got - want).abs() < 1e-9);
        }
        assert!(convolution(&[], &[1.0]).is_none());
        assert!(convolution(&[f64::INFINITY], &[1.0]).is_none());
        assert!(convolution(&vec![1.0; 40_000], &vec![1.0; 40_000]).is_none());
    }
}
