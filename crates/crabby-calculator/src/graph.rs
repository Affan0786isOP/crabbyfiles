//! Graphing analysis for expressions in `x`: discontinuity-aware
//! sampling, root finding, extrema, numeric derivative,
//! definite integrals and multi-function intersections. Pure functions over the expression
//! engine; the Graphing tab is a thin view over these.
//!
//! Honest limits: everything here is numeric, not symbolic.
//! Roots are sign changes refined by bisection, so a root that
//! only touches zero (e.g. `x^2` at 0) is reported as an
//! extremum, not a root. Intersections additionally report
//! tangential touches (local minima of the difference that
//! refine to zero), so two curves that kiss without crossing
//! are listed; a near-miss whose gap stays above the numeric
//! tolerance is not. A vertical asymptote also changes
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
    let jump = if y_span == 0.0 {
        4.0
    } else {
        y_span.abs() * 4.0
    };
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

// ---------- multi-function graphing ----------

/// Maximum simultaneous functions on the Graphing tab.
pub const MAX_GRAPH_FUNCTIONS: usize = 4;

/// One graphed function slot: an expression in `x` plus its
/// visibility. Colour is a view concern (theme tokens), keyed
/// by slot index, so it is not stored here.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphFunction {
    pub expr: String,
    pub visible: bool,
}

impl GraphFunction {
    pub fn new(expr: impl Into<String>) -> Self {
        Self {
            expr: expr.into(),
            visible: true,
        }
    }
    /// Slot label, e.g. `y1` for index 0.
    pub fn label(index: usize) -> String {
        format!("y{}", index + 1)
    }
}

/// Graphing-tab state: up to [`MAX_GRAPH_FUNCTIONS`] functions,
/// the selected slot (editing / trace / analysis follow it)
/// and the symmetric x range `[-range, range]`.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphState {
    pub functions: Vec<GraphFunction>,
    pub selected: usize,
    pub range: f64,
}

impl Default for GraphState {
    fn default() -> Self {
        Self::new()
    }
}

impl GraphState {
    pub fn new() -> Self {
        Self {
            functions: vec![GraphFunction::new("sin(x) + x/4")],
            selected: 0,
            range: 10.0,
        }
    }

    /// Seeded demo: three visible curves that intersect each
    /// other plus a fourth, hidden, asymptote example, so the
    /// legend / toggle / intersection UI is visible at once.
    pub fn demo() -> Self {
        Self {
            functions: vec![
                GraphFunction::new("sin(x) + x/4"),
                GraphFunction::new("cos(x)"),
                GraphFunction::new("x^2/8 - 2"),
                GraphFunction {
                    expr: "1/x".into(),
                    visible: false,
                },
            ],
            selected: 0,
            range: 10.0,
        }
    }

    pub fn selected_expr(&self) -> &str {
        self.functions
            .get(self.selected)
            .map(|f| f.expr.as_str())
            .unwrap_or("")
    }

    pub fn selected_expr_mut(&mut self) -> &mut String {
        let i = self.selected.min(self.functions.len().saturating_sub(1));
        &mut self.functions[i].expr
    }

    pub fn set_selected_expr(&mut self, expr: impl Into<String>) {
        *self.selected_expr_mut() = expr.into();
    }

    pub fn select(&mut self, index: usize) -> bool {
        if index < self.functions.len() {
            self.selected = index;
            true
        } else {
            false
        }
    }

    pub fn toggle_visible(&mut self, index: usize) -> Option<bool> {
        let f = self.functions.get_mut(index)?;
        f.visible = !f.visible;
        Some(f.visible)
    }

    /// Append a function and select it. `false` at the cap.
    pub fn add_function(&mut self, expr: impl Into<String>) -> bool {
        if self.functions.len() >= MAX_GRAPH_FUNCTIONS {
            return false;
        }
        self.functions.push(GraphFunction::new(expr));
        self.selected = self.functions.len() - 1;
        true
    }

    /// Remove the selected function. Keeps at least one slot.
    pub fn remove_selected(&mut self) -> bool {
        if self.functions.len() <= 1 {
            return false;
        }
        self.functions.remove(self.selected);
        self.selected = self.selected.min(self.functions.len() - 1);
        true
    }

    pub fn visible_count(&self) -> usize {
        self.functions
            .iter()
            .filter(|f| f.visible && !f.expr.trim().is_empty())
            .count()
    }
}

/// Sample every visible, non-empty function; hidden slots are
/// omitted entirely. Returns `(slot index, samples)` pairs so
/// the view can colour by slot.
pub fn sample_visible(
    functions: &[GraphFunction],
    lo: f64,
    hi: f64,
    n: usize,
    y_span: f64,
) -> Vec<(usize, Vec<Sample>)> {
    functions
        .iter()
        .enumerate()
        .filter(|(_, f)| f.visible && !f.expr.trim().is_empty())
        .map(|(i, f)| (i, sample_series(&f.expr, lo, hi, n, y_span)))
        .collect()
}

/// Trace readout for the selected function at `x`:
/// `(slot, y, numeric derivative)`. Derivative is `None`
/// where it cannot be estimated; the whole readout is `None`
/// where the selected function is undefined at `x`.
pub fn trace_selected(state: &GraphState, x: f64) -> Option<(usize, f64, Option<f64>)> {
    let expr = state.selected_expr();
    if expr.trim().is_empty() {
        return None;
    }
    let y = f(expr, x)?;
    Some((state.selected, y, derivative(expr, x)))
}

/// A numerically located intersection of two visible slots.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Intersection {
    pub x: f64,
    pub y: f64,
    pub first: usize,
    pub second: usize,
}

fn diff(a: &str, b: &str, x: f64) -> Option<f64> {
    Some(f(a, x)? - f(b, x)?)
}

/// Continuity guard for a candidate crossing at `x`: the
/// difference just either side must have collapsed well below
/// the bracket's initial magnitude. At a jump discontinuity or
/// asymptote it stays at (or grows beyond) that magnitude, so
/// the candidate is rejected instead of reported as a root.
fn collapsed(a: &str, b: &str, x: f64, initial_scale: f64) -> bool {
    let h = 1e-6 * (1.0 + x.abs());
    let limit = (0.25 * initial_scale).max(1e-6);
    match (diff(a, b, x - h), diff(a, b, x + h)) {
        (Some(l), Some(r)) => l.abs() <= limit && r.abs() <= limit,
        _ => false,
    }
}

fn bisect_diff(a: &str, b: &str, mut lo: f64, mut hi: f64, dlo: f64, dhi: f64) -> Option<f64> {
    let initial_scale = dlo.abs().max(dhi.abs());
    let mut dlo = dlo;
    for _ in 0..80 {
        let mid = 0.5 * (lo + hi);
        // Undefined inside the bracket: a pole / domain edge,
        // not a crossing we can honestly locate.
        let dm = diff(a, b, mid)?;
        if dm == 0.0 {
            return collapsed(a, b, mid, initial_scale).then_some(mid);
        }
        // Difference exploding as the bracket shrinks is an
        // asymptote signature; a genuine crossing collapses.
        if dm.abs() > 100.0 * initial_scale.max(1.0) {
            return None;
        }
        if (hi - lo) < 1e-11 * (1.0 + mid.abs()) {
            let ok =
                dm.abs() <= (1e-7 * initial_scale).max(1e-7) && collapsed(a, b, mid, initial_scale);
            return ok.then_some(mid);
        }
        if (dlo < 0.0) == (dm < 0.0) {
            lo = mid;
            dlo = dm;
        } else {
            hi = mid;
        }
    }
    let mid = 0.5 * (lo + hi);
    match diff(a, b, mid) {
        Some(dm)
            if dm.abs() <= (1e-7 * initial_scale).max(1e-7)
                && collapsed(a, b, mid, initial_scale) =>
        {
            Some(mid)
        }
        _ => None,
    }
}

/// Refine a candidate tangential touch: ternary search for
/// the minimum of `|a - b|` on `[lo, hi]` (the two grid cells
/// around a local minimum of the sampled difference). Returns
/// the touch point only when the refined gap collapses to
/// ~0 relative to the value there and the continuity guard
/// passes, so a near-miss (curves that approach but never
/// meet) and a pole/domain edge are rejected, not reported.
/// Undefined samples inside the bracket reject the candidate.
fn refine_tangent(
    a: &str,
    b: &str,
    bracket_lo: f64,
    bracket_hi: f64,
    scale: f64,
    sign: f64,
) -> Option<f64> {
    let (mut lo, mut hi) = (bracket_lo, bracket_hi);
    for _ in 0..70 {
        let m1 = lo + (hi - lo) / 3.0;
        let m2 = hi - (hi - lo) / 3.0;
        let v1 = diff(a, b, m1)?.abs();
        let v2 = diff(a, b, m2)?.abs();
        if v1 < v2 {
            hi = m2;
        } else {
            lo = m1;
        }
    }
    let mut x = 0.5 * (lo + hi);
    // A smooth touch is a double root: |difference| is flat
    // there, so ternary search alone locates x only to about
    // sqrt(eps) (~1e-8). The derivative of the difference
    // crosses zero linearly at the touch, so bisect on its
    // sign over the original bracket when the endpoint signs
    // bracket a minimum (difference above zero) or maximum
    // (below zero). Falls back to the ternary point when the
    // derivative does not bracket (kinks the central
    // difference cannot sign, domain edges, noise).
    let deriv = |x: f64| -> Option<f64> {
        let h = 1e-6 * (1.0 + x.abs());
        Some((diff(a, b, x + h)? - diff(a, b, x - h)?) / (2.0 * h))
    };
    if let (Some(dlo), Some(dhi)) = (deriv(bracket_lo), deriv(bracket_hi)) {
        if dlo * sign < 0.0 && dhi * sign > 0.0 {
            let (mut lo, mut hi) = (bracket_lo, bracket_hi);
            for _ in 0..70 {
                let mid = 0.5 * (lo + hi);
                match deriv(mid) {
                    Some(dm) if dm * sign < 0.0 => lo = mid,
                    Some(_) => hi = mid,
                    None => break,
                }
            }
            let cand = 0.5 * (lo + hi);
            // Keep whichever point actually closes the gap
            // further; derivative bisection can wander on a
            // noisy difference.
            if let (Some(g_cand), Some(g_x)) = (diff(a, b, cand), diff(a, b, x)) {
                if g_cand.abs() <= g_x.abs() {
                    x = cand;
                }
            }
        }
    }
    let gap = diff(a, b, x)?.abs();
    let y = f(a, x)?;
    // Absolute bound rejects near misses (x^2+1e-6); relative
    // bound rejects scaled near misses ((x^2+1)/1e12, whose
    // whole difference is ~1e-12) that an absolute-only or
    // y-scaled tolerance would report as a touch.
    if gap <= 1e-9
        && gap <= 1e-7 * scale
        && gap <= 1e-9 * (1.0 + y.abs())
        && collapsed(a, b, x, scale)
    {
        Some(x)
    } else {
        None
    }
}

/// Intersections of every pair of visible, non-empty functions
/// in `[lo, hi]`, sorted by x. Numeric only: sign changes of
/// the difference on a 1000-cell grid, refined by bisection
/// (x tolerance ~1e-11 relative), plus tangential touches
/// (same-sign local minima of `|f - g|`, ternary/derivative
/// refined, accepted only at `|f - g| <= 1e-9` and
/// `<= 1e-7` of the neighbouring magnitude; see
/// `refine_tangent`). Honest limits: coincident functions
/// (difference ~0 across the grid) are not listed as
/// infinitely many points, crossings/touches narrower than a
/// grid cell can be missed, a touch at a range endpoint is
/// only found when it is exact there, and sign changes at
/// asymptotes / jump discontinuities are rejected by the
/// magnitude + continuity guards rather than reported.
pub fn find_intersections(functions: &[GraphFunction], lo: f64, hi: f64) -> Vec<Intersection> {
    const GRID: usize = 1000;
    if !(hi > lo) {
        return Vec::new();
    }
    let visible: Vec<usize> = functions
        .iter()
        .enumerate()
        .filter(|(_, f)| f.visible && !f.expr.trim().is_empty())
        .map(|(i, _)| i)
        .collect();
    // Pre-sample each visible function once for all pairs.
    let sampled: Vec<Vec<Option<f64>>> = visible
        .iter()
        .map(|&i| {
            (0..=GRID)
                .map(|k| f(&functions[i].expr, lo + (hi - lo) * k as f64 / GRID as f64))
                .collect()
        })
        .collect();
    let mut out: Vec<Intersection> = Vec::new();
    for p in 0..visible.len() {
        for q in (p + 1)..visible.len() {
            let (i, j) = (visible[p], visible[q]);
            let (a, b) = (&functions[i].expr, &functions[j].expr);
            let ds: Vec<Option<f64>> = sampled[p]
                .iter()
                .zip(&sampled[q])
                .map(|(u, v)| match (u, v) {
                    (Some(u), Some(v)) => Some(u - v),
                    _ => None,
                })
                .collect();
            // Coincident on the grid: not a list of points.
            let finite = ds.iter().filter(|d| d.is_some()).count();
            let tiny = ds
                .iter()
                .filter(|d| matches!(d, Some(v) if v.abs() <= 1e-12))
                .count();
            if finite > 0 && tiny * 2 > finite {
                continue;
            }
            let push = |x: f64, out: &mut Vec<Intersection>| {
                if let Some(y) = f(a, x) {
                    if !out.iter().any(|e: &Intersection| {
                        e.first == i && e.second == j && (e.x - x).abs() < 1e-7
                    }) {
                        out.push(Intersection {
                            x,
                            y,
                            first: i,
                            second: j,
                        });
                    }
                }
            };
            for k in 0..=GRID {
                let x = lo + (hi - lo) * k as f64 / GRID as f64;
                if ds[k] == Some(0.0) {
                    // Exact grid crossing/touch: require finite
                    // neighbours that have collapsed toward it,
                    // so a pole sampled as 0 by one side cannot
                    // fake a point.
                    let scale = [k.checked_sub(1), (k + 1 <= GRID).then_some(k + 1)]
                        .into_iter()
                        .flatten()
                        .filter_map(|n| ds[n])
                        .map(f64::abs)
                        .fold(0.0, f64::max);
                    if scale > 0.0 && collapsed(a, b, x, scale) {
                        push(x, &mut out);
                    }
                }
                if k == GRID {
                    break;
                }
                if let (Some(d0), Some(d1)) = (ds[k], ds[k + 1]) {
                    if d0 != 0.0 && d1 != 0.0 && (d0 < 0.0) != (d1 < 0.0) {
                        let x1 = lo + (hi - lo) * (k + 1) as f64 / GRID as f64;
                        if let Some(root) = bisect_diff(a, b, x, x1, d0, d1) {
                            push(root, &mut out);
                        }
                    }
                }
            }
            // Tangential touches: interior grid points where
            // |difference| is a same-sign local minimum (the
            // curves approach, kiss and separate without a
            // sign change). Refined and gap-checked, so
            // near-misses stay unreported. A plateau of equal
            // minima (touch midway between two samples)
            // qualifies at both samples and dedups in `push`;
            // a flat constant difference never qualifies.
            for k in 1..GRID {
                let (Some(dm), Some(d0), Some(dp)) = (ds[k - 1], ds[k], ds[k + 1]) else {
                    continue;
                };
                if d0 == 0.0 || (dm < 0.0) != (d0 < 0.0) || (dp < 0.0) != (d0 < 0.0) {
                    continue;
                }
                let (am, a0, ap) = (dm.abs(), d0.abs(), dp.abs());
                if a0 > am || a0 > ap || (a0 == am && a0 == ap) {
                    continue;
                }
                let step = (hi - lo) / GRID as f64;
                let x = lo + step * k as f64;
                if let Some(touch) = refine_tangent(
                    a,
                    b,
                    x - step,
                    x + step,
                    am.max(ap),
                    if d0 < 0.0 { -1.0 } else { 1.0 },
                ) {
                    push(touch, &mut out);
                }
            }
        }
    }
    out.sort_by(|u, v| u.x.partial_cmp(&v.x).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// One-line intersection list for the Graphing tab, e.g.
/// `y1=y2 at (0.71, 0.76); y1=y3 at (-1.41, -1.75)`.
pub fn intersection_summary(points: &[Intersection]) -> String {
    if points.is_empty() {
        return "No intersections of visible functions in range".into();
    }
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
    let shown: Vec<String> = points
        .iter()
        .take(4)
        .map(|e| {
            format!(
                "{}={} at ({}, {})",
                GraphFunction::label(e.first),
                GraphFunction::label(e.second),
                fmt(e.x),
                fmt(e.y)
            )
        })
        .collect();
    let more = if points.len() > 4 {
        format!("; +{} more", points.len() - 4)
    } else {
        String::new()
    };
    format!("Intersections: {}{more}", shown.join("; "))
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
    fn funcs(exprs: &[&str]) -> Vec<GraphFunction> {
        exprs.iter().map(|e| GraphFunction::new(*e)).collect()
    }

    #[test]
    fn intersections_of_pairs() {
        // x^2 = 2x at x = 0 and x = 2.
        let pts = find_intersections(&funcs(&["x^2", "2x"]), -5.0, 5.0);
        assert_eq!(pts.len(), 2, "{pts:?}");
        close(pts[0].x, 0.0, 1e-9);
        close(pts[1].x, 2.0, 1e-9);
        close(pts[1].y, 4.0, 1e-9);
        assert_eq!((pts[0].first, pts[0].second), (0, 1));
        // sin = cos at pi/4 in [0, pi].
        let pts = find_intersections(&funcs(&["sin(x)", "cos(x)"]), 0.0, 3.2);
        assert_eq!(pts.len(), 1, "{pts:?}");
        close(pts[0].x, std::f64::consts::FRAC_PI_4, 1e-9);
        // Parallel lines never meet; coincident lines are not
        // reported as a flood of points.
        assert!(find_intersections(&funcs(&["x + 1", "x + 2"]), -5.0, 5.0).is_empty());
        assert!(find_intersections(&funcs(&["x + 1", "x + 1"]), -5.0, 5.0).is_empty());
        // Summary names the slots.
        let s = intersection_summary(&find_intersections(&funcs(&["x", "-x"]), -2.0, 2.0));
        assert!(s.contains("y1=y2 at (0, 0)"), "{s}");
    }

    #[test]
    fn asymptote_and_jump_are_not_intersections() {
        // 1/x crosses y=0 in sign only, at its pole.
        assert!(find_intersections(&funcs(&["1/x", "0"]), -2.0, 2.0).is_empty());
        // tan(x) = 0 only at x=0 in [-2, 2]; the poles at
        // +/-pi/2 are sign changes, not intersections.
        let pts = find_intersections(&funcs(&["tan(x)", "0"]), -2.0, 2.0);
        assert_eq!(pts.len(), 1, "{pts:?}");
        close(pts[0].x, 0.0, 1e-9);
        // floor(x) jumps over 0.5 at x=1 without equalling it.
        assert!(find_intersections(&funcs(&["floor(x)", "0.5"]), -2.0, 3.0).is_empty());
        // 1/x = x has genuine crossings at +/-1 despite the pole.
        let pts = find_intersections(&funcs(&["1/x", "x"]), -3.0, 3.0);
        assert_eq!(pts.len(), 2, "{pts:?}");
        close(pts[0].x, -1.0, 1e-9);
        close(pts[1].x, 1.0, 1e-9);
    }

    #[test]
    fn tangential_touches_are_found_off_grid() {
        // Ranges offset so no grid point lands on the touch:
        // the sign-change scan alone would miss both.
        let pts = find_intersections(&funcs(&["x^2", "0"]), -4.713, 5.287);
        assert_eq!(pts.len(), 1, "{pts:?}");
        close(pts[0].x, 0.0, 1e-9);
        close(pts[0].y, 0.0, 1e-9);
        let pts = find_intersections(&funcs(&["(x-1)^2", "0"]), -3.713, 6.287);
        assert_eq!(pts.len(), 1, "{pts:?}");
        close(pts[0].x, 1.0, 1e-9);
        // Touch from below, and a V-shaped (non-smooth) touch.
        let pts = find_intersections(&funcs(&["-(x+2)^2", "0"]), -6.713, 3.287);
        assert_eq!(pts.len(), 1, "{pts:?}");
        close(pts[0].x, -2.0, 1e-9);
        let pts = find_intersections(&funcs(&["abs(x-0.37)", "0"]), -4.713, 5.287);
        assert_eq!(pts.len(), 1, "{pts:?}");
        close(pts[0].x, 0.37, 1e-9);
        // A touch and a crossing in the same pair, each once:
        // (x-1)^2 (x+2) touches at x=1, crosses at x=-2.
        let pts = find_intersections(&funcs(&["(x-1)^2*(x+2)", "0"]), -4.713, 5.287);
        assert_eq!(pts.len(), 2, "{pts:?}");
        close(pts[0].x, -2.0, 1e-9);
        close(pts[1].x, 1.0, 1e-9);
    }

    #[test]
    fn near_misses_and_asymptotes_are_not_touches() {
        // Minimum 1e-6 above zero: a near miss, not a touch.
        assert!(find_intersections(&funcs(&["x^2+0.000001", "0"]), -4.713, 5.287).is_empty());
        // Scaled near miss: minimum 1e-12, but that is the
        // whole magnitude of the difference, not a collapse.
        assert!(
            find_intersections(&funcs(&["(x^2+1)/1000000000000", "0"]), -4.713, 5.287).is_empty()
        );
        // Pole with one sign both sides: |1/x^2| has no local
        // minimum near zero, and nothing is reported.
        assert!(find_intersections(&funcs(&["1/x^2", "0"]), -2.0, 2.0).is_empty());
        // Jump over the line without equalling it.
        assert!(find_intersections(&funcs(&["floor(x)", "0.5"]), -2.713, 3.287).is_empty());
    }

    #[test]
    fn tangential_touches_are_found_without_a_grid_point() {
        // (x-1.373)^2+1 kisses y=1 at x=1.373; on [-5,5] the
        // 1000-cell grid steps by 0.01, so no grid point lands
        // on the touch and there is no sign change. Previously
        // missed entirely.
        let pts = find_intersections(&funcs(&["(x-1.373)^2+1", "1"]), -5.0, 5.0);
        assert_eq!(pts.len(), 1, "{pts:?}");
        close(pts[0].x, 1.373, 1e-9);
        close(pts[0].y, 1.0, 1e-9);
        // Touch from below: -(x+2.313)^2 meets y=0.
        let pts = find_intersections(&funcs(&["-(x+2.313)^2", "0"]), -5.0, 5.0);
        assert_eq!(pts.len(), 1, "{pts:?}");
        close(pts[0].x, -2.313, 1e-9);
        close(pts[0].y, 0.0, 1e-9);
        // Cusp touch: abs(x-0.731) meets y=0 (V, not smooth).
        let pts = find_intersections(&funcs(&["abs(x-0.731)", "0"]), -3.0, 3.0);
        assert_eq!(pts.len(), 1, "{pts:?}");
        close(pts[0].x, 0.731, 1e-9);
        // sin(x) kisses y=1 at pi/2 without crossing.
        let pts = find_intersections(&funcs(&["sin(x)", "1"]), 0.0, 6.3);
        assert_eq!(pts.len(), 1, "{pts:?}");
        close(pts[0].x, std::f64::consts::FRAC_PI_2, 1e-9);
        close(pts[0].y, 1.0, 1e-9);
        // Steep scaled touch still collapses to zero gap.
        let pts = find_intersections(&funcs(&["1000*(x-1.373)^2+2", "2"]), -5.0, 5.0);
        assert_eq!(pts.len(), 1, "{pts:?}");
        close(pts[0].x, 1.373, 1e-7);
        // Touch midway between two grid samples (plateau of
        // equal minima) is reported once, not twice.
        let pts = find_intersections(&funcs(&["(x-1.375)^2+1", "1"]), -5.0, 5.0);
        assert_eq!(pts.len(), 1, "{pts:?}");
        close(pts[0].x, 1.375, 1e-9);
    }

    #[test]
    fn near_misses_are_not_tangential_intersections() {
        // Real gaps, however small on screen, are not touches:
        // the refined minimum gap stays well above tolerance.
        assert!(find_intersections(&funcs(&["(x-1.373)^2+1.01", "1"]), -5.0, 5.0).is_empty());
        assert!(find_intersections(&funcs(&["(x-1.373)^2+1.0001", "1"]), -5.0, 5.0).is_empty());
        assert!(find_intersections(&funcs(&["x^2+1", "0"]), -5.0, 5.0).is_empty());
        assert!(find_intersections(&funcs(&["sin(x)", "1.001"]), 0.0, 6.3).is_empty());
        // Curves that approach an asymptote of the other
        // without meeting: 1/x vs a large constant has a
        // genuine crossing, but exp-style approach does not
        // fake a touch. 2^-x approaches 0, never meets it.
        assert!(find_intersections(&funcs(&["2^(-x)", "0"]), -2.0, 10.0).is_empty());
    }

    #[test]
    fn hidden_functions_are_excluded_everywhere() {
        let mut fs = funcs(&["x", "-x", "x^2"]);
        fs[1].visible = false;
        let pts = find_intersections(&fs, -3.0, 3.0);
        // Only y1=y3 remains: x = x^2 at 0 and 1.
        assert_eq!(pts.len(), 2, "{pts:?}");
        assert!(pts.iter().all(|p| p.first == 0 && p.second == 2));
        let sampled = sample_visible(&fs, -1.0, 1.0, 10, 2.0);
        assert_eq!(
            sampled.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            vec![0, 2]
        );
        assert!(sampled.iter().all(|(_, s)| s.len() == 11));
    }

    #[test]
    fn graph_state_caps_at_four_and_traces_selected() {
        let mut st = GraphState::new();
        assert!(st.add_function("cos(x)"));
        assert!(st.add_function("x^2/8 - 2"));
        assert!(st.add_function("1/x"));
        assert!(!st.add_function("tan(x)"), "cap is {MAX_GRAPH_FUNCTIONS}");
        assert_eq!(st.functions.len(), MAX_GRAPH_FUNCTIONS);
        assert_eq!(st.selected, 3);
        // Trace follows the selected slot, not slot 0.
        let (slot, y, slope) = trace_selected(&st, 2.0).unwrap();
        assert_eq!(slot, 3);
        close(y, 0.5, 1e-12);
        close(slope.unwrap(), -0.25, 1e-6);
        assert!(st.select(1));
        let (slot, y, _) = trace_selected(&st, 0.0).unwrap();
        assert_eq!(slot, 1);
        close(y, 1.0, 1e-12);
        // Toggle + remove keep selection in bounds.
        assert_eq!(st.toggle_visible(1), Some(false));
        assert_eq!(st.visible_count(), 3);
        assert!(st.remove_selected());
        assert_eq!(st.functions.len(), 3);
        assert!(st.selected < 3);
        // Demo seeds the multi-graph screenshot state.
        let demo = GraphState::demo();
        assert_eq!(demo.functions.len(), 4);
        assert_eq!(demo.visible_count(), 3);
        assert!(!find_intersections(&demo.functions, -10.0, 10.0).is_empty());
    }
}
