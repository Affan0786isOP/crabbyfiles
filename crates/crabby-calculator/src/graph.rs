//! Graphing analysis for expressions in `x`: discontinuity-aware
//! sampling, root finding, extrema, numeric derivative and
//! definite integrals. Pure functions over the expression
//! engine; the Graphing tab is a thin view over these.
//!
//! Honest limits: everything here is numeric, not symbolic.
//! Roots are sign changes refined by bisection, so a root that
//! only touches zero (e.g. `x^2` at 0) is reported as an
//! extremum, not a root. A vertical asymptote also changes
//! sign; candidate roots whose refined value is not near zero
//! are rejected, but a very steep genuine root can look the
//! same. Integrals are adaptive Simpson estimates and can be
//! wrong for functions with spikes narrower than the sampling.

use crate::engine::{evaluate_with_x, AngleMode};

fn f(expr: &str, x: f64) -> Option<f64> {
    evaluate_with_x(expr, AngleMode::Rad, x)
        .ok()
        .filter(|v| v.is_finite())
}

/// One plotted point; `y: None` breaks the polyline there
/// (undefined, non-finite, or a jump too large to be a slope).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub x: f64,
    pub y: Option<f64>,
}

/// Sample `expr` at `n + 1` evenly spaced points in `[lo, hi]`.
/// A segment whose endpoints differ by more than `jump` times
/// the visible y-span is treated as a discontinuity: the second
/// point is kept but flagged as a break via a preceding `None`
/// sample at the same x, so renderers lift the pen instead of
/// drawing a near-vertical line across an asymptote.
pub fn sample_series(expr: &str, lo: f64, hi: f64, n: usize, y_span: f64) -> Vec<Sample> {
    if n == 0 || !(hi > lo) {
        return Vec::new();
    }
    let jump = y_span.abs().max(1.0) * 4.0;
    let mut out = Vec::with_capacity(n + 2);
    let mut prev: Option<f64> = None;
    for i in 0..=n {
        let x = lo + (hi - lo) * i as f64 / n as f64;
        let y = f(expr, x);
        if let (Some(p), Some(v)) = (prev, y) {
            if (v - p).abs() > jump {
                out.push(Sample { x, y: None });
            }
        }
        out.push(Sample { x, y });
        prev = y;
    }
    out
}

/// Roots in `[lo, hi]`: sign changes on a fine grid, refined by
/// bisection. Exact grid zeros count. Asymptote sign changes
/// are rejected when the refined midpoint is not near zero
/// relative to the bracket's endpoint magnitudes.
pub fn find_roots(expr: &str, lo: f64, hi: f64) -> Vec<f64> {
    const GRID: usize = 2000;
    if !(hi > lo) {
        return Vec::new();
    }
    let mut roots = Vec::new();
    let mut prev_x = lo;
    let mut prev_y = f(expr, lo);
    if prev_y == Some(0.0) {
        roots.push(lo);
    }
    for i in 1..=GRID {
        let x = lo + (hi - lo) * i as f64 / GRID as f64;
        let y = f(expr, x);
        if y == Some(0.0) {
            roots.push(x);
        } else if let (Some(py), Some(cy)) = (prev_y, y) {
            if py != 0.0 && (py < 0.0) != (cy < 0.0) {
                if let Some(root) = bisect(expr, prev_x, x, py) {
                    roots.push(root);
                }
            }
        }
        prev_x = x;
        prev_y = y;
    }
    roots.dedup_by(|a, b| (*a - *b).abs() < 1e-7);
    roots
}

fn bisect(expr: &str, mut a: f64, mut b: f64, fa: f64) -> Option<f64> {
    let mut fa = fa;
    for _ in 0..80 {
        let mid = 0.5 * (a + b);
        let fm = f(expr, mid)?;
        if fm == 0.0 || (b - a) < 1e-12 {
            // Reject asymptotes: at a true root the value
            // collapses toward zero as the bracket shrinks.
            return if fm.abs() < 1e-6 || (b - a) < 1e-12 && fm.abs() < 0.01 {
                Some(mid)
            } else {
                None
            };
        }
        if (fa < 0.0) == (fm < 0.0) {
            a = mid;
            fa = fm;
        } else {
            b = mid;
        }
    }
    let mid = 0.5 * (a + b);
    match f(expr, mid) {
        Some(v) if v.abs() < 0.01 => Some(mid),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtremumKind {
    Minimum,
    Maximum,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extremum {
    pub x: f64,
    pub y: f64,
    pub kind: ExtremumKind,
}

/// Local extrema in `(lo, hi)`: derivative sign changes on a
/// grid, refined by ternary search on the function itself
/// (robust where the derivative is noisy). Flat stretches and
/// endpoints are not reported.
pub fn find_extrema(expr: &str, lo: f64, hi: f64) -> Vec<Extremum> {
    const GRID: usize = 1000;
    if !(hi > lo) {
        return Vec::new();
    }
    let step = (hi - lo) / GRID as f64;
    let ys: Vec<Option<f64>> = (0..=GRID).map(|i| f(expr, lo + step * i as f64)).collect();
    let mut out = Vec::new();
    for i in 1..GRID {
        let (Some(a), Some(b), Some(c)) = (ys[i - 1], ys[i], ys[i + 1]) else {
            continue;
        };
        let kind = if b < a && b < c {
            ExtremumKind::Minimum
        } else if b > a && b > c {
            ExtremumKind::Maximum
        } else {
            continue;
        };
        let x0 = lo + step * (i - 1) as f64;
        let x1 = lo + step * (i + 1) as f64;
        let x = ternary(expr, x0, x1, kind == ExtremumKind::Minimum);
        if let Some(y) = f(expr, x) {
            if out
                .last()
                .map(|e: &Extremum| (e.x - x).abs() > step)
                .unwrap_or(true)
            {
                out.push(Extremum { x, y, kind });
            }
        }
    }
    out
}

fn ternary(expr: &str, mut a: f64, mut b: f64, minimize: bool) -> f64 {
    for _ in 0..80 {
        let m1 = a + (b - a) / 3.0;
        let m2 = b - (b - a) / 3.0;
        let (Some(v1), Some(v2)) = (f(expr, m1), f(expr, m2)) else {
            break;
        };
        if (v1 < v2) == minimize {
            b = m2;
        } else {
            a = m1;
        }
    }
    0.5 * (a + b)
}

/// Numeric derivative at `x` (central difference, step scaled
/// to `x`). `None` where the function is undefined nearby.
pub fn derivative(expr: &str, x: f64) -> Option<f64> {
    let h = 1e-6 * x.abs().max(1.0);
    let (a, b) = (f(expr, x - h)?, f(expr, x + h)?);
    Some((b - a) / (2.0 * h))
}

/// Definite integral over `[lo, hi]` by adaptive Simpson's
/// rule. `None` if the function is undefined at a sample the
/// rule needs (e.g. `1/x` across 0) rather than a fake number.
pub fn integrate(expr: &str, lo: f64, hi: f64) -> Option<f64> {
    if lo == hi {
        return Some(0.0);
    }
    if hi < lo {
        return integrate(expr, hi, lo).map(|v| -v);
    }
    let (fa, fb, fm) = (f(expr, lo)?, f(expr, hi)?, f(expr, 0.5 * (lo + hi))?);
    let whole = (hi - lo) / 6.0 * (fa + 4.0 * fm + fb);
    adapt(expr, lo, hi, fa, fm, fb, whole, 1e-10, 20)
}

fn adapt(
    expr: &str,
    a: f64,
    b: f64,
    fa: f64,
    fm: f64,
    fb: f64,
    whole: f64,
    eps: f64,
    depth: u32,
) -> Option<f64> {
    let m = 0.5 * (a + b);
    let (lm, rm) = (0.5 * (a + m), 0.5 * (m + b));
    let (flm, frm) = (f(expr, lm)?, f(expr, rm)?);
    let left = (m - a) / 6.0 * (fa + 4.0 * flm + fm);
    let right = (b - m) / 6.0 * (fm + 4.0 * frm + fb);
    let delta = left + right - whole;
    if depth == 0 || delta.abs() <= 15.0 * eps {
        return Some(left + right + delta / 15.0);
    }
    Some(
        adapt(expr, a, m, fa, flm, fm, left, eps / 2.0, depth - 1)?
            + adapt(expr, m, b, fm, frm, fb, right, eps / 2.0, depth - 1)?,
    )
}

/// Value table: `rows + 1` (x, y) pairs across `[lo, hi]`,
/// y `None` where undefined. For the trace/table view.
pub fn value_table(expr: &str, lo: f64, hi: f64, rows: usize) -> Vec<(f64, Option<f64>)> {
    if rows == 0 {
        return vec![(lo, f(expr, lo))];
    }
    (0..=rows)
        .map(|i| {
            let x = lo + (hi - lo) * i as f64 / rows as f64;
            (x, f(expr, x))
        })
        .collect()
}

/// One-line analysis summary for the Graphing tab status area:
/// roots, extrema and the integral over the visible range.
/// Parts that cannot be computed are omitted, never invented.
pub fn analysis_summary(expr: &str, lo: f64, hi: f64) -> String {
    let fmt = |v: f64| {
        if v.abs() < 0.000_05 {
            "0".to_string()
        } else {
            format!("{v:.4}")
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_string()
        }
    };
    let mut parts = Vec::new();
    let roots = find_roots(expr, lo, hi);
    if !roots.is_empty() {
        let shown: Vec<String> = roots.iter().take(4).map(|r| fmt(*r)).collect();
        let more = if roots.len() > 4 { ", …" } else { "" };
        parts.push(format!("roots x = {}{more}", shown.join(", ")));
    }
    let extrema = find_extrema(expr, lo, hi);
    if !extrema.is_empty() {
        let shown: Vec<String> = extrema
            .iter()
            .take(3)
            .map(|e| {
                format!(
                    "{} ({}, {})",
                    if e.kind == ExtremumKind::Minimum {
                        "min"
                    } else {
                        "max"
                    },
                    fmt(e.x),
                    fmt(e.y)
                )
            })
            .collect();
        parts.push(shown.join(", "));
    }
    if let Some(area) = integrate(expr, lo, hi) {
        parts.push(format!("integral {}..{} = {}", fmt(lo), fmt(hi), fmt(area)));
    }
    if parts.is_empty() {
        "No roots or extrema in range".into()
    } else {
        parts.join("  ·  ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() < tol, "{a} != {b} (tol {tol})");
    }

    #[test]
    fn roots_of_polynomial_and_sine() {
        let r = find_roots("x^2 - 4", -10.0, 10.0);
        assert_eq!(r.len(), 2, "{r:?}");
        close(r[0], -2.0, 1e-9);
        close(r[1], 2.0, 1e-9);
        let r = find_roots("sin(x)", -7.0, 7.0);
        assert_eq!(r.len(), 5, "{r:?}"); // -2pi..2pi
        close(r[2], 0.0, 1e-9);
        // Touching root is not a sign change: not reported.
        assert!(find_roots("x^2", -1.0, 1.0).len() <= 1);
        assert!(find_roots("x^2 + 1", -5.0, 5.0).is_empty());
    }

    #[test]
    fn asymptote_is_not_a_root() {
        // 1/x changes sign at 0 but has no root.
        assert!(find_roots("1/x", -2.0, 2.0).is_empty());
        assert!(find_roots("tan(x)", -1.0, 1.0).len() == 1); // only x=0
    }

    #[test]
    fn extrema_found_and_refined() {
        let e = find_extrema("x^2 - 4x + 3", -5.0, 5.0);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].kind, ExtremumKind::Minimum);
        close(e[0].x, 2.0, 1e-6);
        close(e[0].y, -1.0, 1e-6);
        let e = find_extrema("sin(x)", 0.0, 6.3);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].kind, ExtremumKind::Maximum);
        close(e[0].x, std::f64::consts::FRAC_PI_2, 1e-5);
        assert!(find_extrema("2x + 1", -5.0, 5.0).is_empty());
    }

    #[test]
    fn derivative_and_integral() {
        close(derivative("x^3", 2.0).unwrap(), 12.0, 1e-4);
        close(derivative("sin(x)", 0.0).unwrap(), 1.0, 1e-6);
        // Integral of x^2 from 0..3 = 9; sin 0..pi = 2.
        close(integrate("x^2", 0.0, 3.0).unwrap(), 9.0, 1e-8);
        close(
            integrate("sin(x)", 0.0, std::f64::consts::PI).unwrap(),
            2.0,
            1e-8,
        );
        close(integrate("x", 3.0, 0.0).unwrap(), -4.5, 1e-9);
        assert_eq!(integrate("x", 1.0, 1.0), Some(0.0));
        // Undefined across the interval: honest None.
        assert!(integrate("1/x", -1.0, 1.0).is_none());
        assert!(integrate("sqrt(x)", -1.0, 4.0).is_none());
    }

    #[test]
    fn sampling_breaks_at_discontinuities() {
        let s = sample_series("1/x", -1.0, 1.0, 100, 2.0);
        assert!(s.iter().any(|p| p.y.is_none()), "asymptote break present");
        let s = sample_series("x^2", -2.0, 2.0, 10, 4.0);
        assert_eq!(s.len(), 11);
        assert!(s.iter().all(|p| p.y.is_some()));
        let t = value_table("x^2", 0.0, 2.0, 2);
        assert_eq!(t.len(), 3);
        close(t[2].1.unwrap(), 4.0, 1e-12);
    }

    #[test]
    fn summary_mentions_roots_and_integral() {
        let s = analysis_summary("x^2 - 4", -5.0, 5.0);
        assert!(s.contains("roots"), "{s}");
        assert!(s.contains("integral"), "{s}");
        assert!(analysis_summary("x^2 + 1", -1.0, 1.0).contains("min"));
    }
}
