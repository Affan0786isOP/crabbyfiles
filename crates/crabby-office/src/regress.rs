//! Multiple regression and matrix functions (Swoop-D).
//!
//! GAPS.md owed `LINEST` after Leap-25 landed the spill model
//! and single-variable `TREND`. This module is the pure numeric
//! layer behind `LINEST` / `LOGEST` / `GROWTH`, multi-variable
//! `TREND`, and the matrix family `MMULT` / `MINVERSE` /
//! `MDETERM`: deterministic value-in / value-out over
//! [`ArrayGrid`]s, dispatched from `sheet.rs` exactly like the
//! Leap-25 spill functions. All seven names are pre-2007 Excel
//! functions, so `.xlsx` export writes them bare and `.ods`
//! writes plain OpenFormula names (no `_xlfn.` /
//! `COM.MICROSOFT.` spelling needed).
//!
//! Semantics follow Excel where the model can honestly match:
//! - `known_y` is one row or one column; each column of
//!   `known_x` is one variable (each row, when `known_y` is a
//!   row). Omitted `known_x` is `{1,2,3,...}`. A data-point
//!   count mismatch is `#REF!`; text/blank/logical data is
//!   `#VALUE!` (Excel does not silently drop pairs here);
//!   errors in the data propagate.
//! - `const = FALSE` forces the intercept to zero (`LINEST` /
//!   `TREND`) or one (`LOGEST` / `GROWTH`, i.e. zero in log
//!   space).
//! - Collinear variables are dropped the way Excel drops
//!   them: the redundant coefficient and its standard error
//!   report as 0, and degrees of freedom count only the
//!   variables that stayed in the model. The intercept column
//!   is never the one dropped when a variable is collinear
//!   with it (a constant x column drops, not the intercept).
//! - `LINEST(..., stats = TRUE)` returns Excel's five-row
//!   block: coefficients `m_n ... m_1, b`; standard errors in
//!   the same order; `R^2`, standard error of y; `F`,
//!   residual degrees of freedom; regression and residual
//!   sums of squares. Cells Excel pads with `#N/A` pad with
//!   `#N/A` here too. `LOGEST` stats describe the log-space
//!   model, as in Excel, while its first row exponentiates
//!   the coefficients.
//! - A perfect fit has residual sum of squares 0, so the
//!   standard errors are 0 and `F` is `#DIV/0!` rather than
//!   an invented infinity; zero residual degrees of freedom
//!   likewise makes the standard-error / `F` cells
//!   `#DIV/0!` while coefficients still report.
//! - `LOGEST` / `GROWTH` with a non-positive `known_y` value
//!   is `#NUM!`, as in Excel.
//! - `MMULT` dimension mismatch and non-numeric entries are
//!   `#VALUE!`; `MINVERSE` of a singular or non-square matrix
//!   is `#NUM!` / `#VALUE!`; `MDETERM` of a singular matrix
//!   is 0 (within floating-point noise), non-square `#VALUE!`.
//!
//! The solver is normal equations with Gauss-Jordan partial
//! pivoting on the (small) Gram matrix. That is the same
//! approach classic spreadsheet implementations take; for
//! badly scaled data it is less stable than QR, which is an
//! honest limit worth naming rather than hiding.

use crate::sheet::CellValue;
use crate::spill::ArrayGrid;

/// Most variables one regression accepts (Excel's LINEST cap
/// is far above anything a sheet model should solve densely;
/// the Gram matrix is (k+1)^2, so this bounds the work).
pub const MAX_REGRESS_VARS: usize = 64;

fn num(v: &CellValue) -> Result<f64, String> {
    match v {
        CellValue::Number(n) if n.is_finite() => Ok(*n),
        CellValue::Error(e) => Err(e.clone()),
        _ => Err("#VALUE!".into()),
    }
}

/// Extract `(y, x_rows, y_was_row)`: `y` one value per data
/// point, `x_rows[i]` the variable values for point `i`.
fn extract(
    known_y: &ArrayGrid,
    known_x: Option<&ArrayGrid>,
) -> Result<(Vec<f64>, Vec<Vec<f64>>, bool), String> {
    if known_y.height() > 1 && known_y.width() > 1 {
        return Err("#REF!".into());
    }
    let y_was_row = known_y.height() == 1 && known_y.width() > 1;
    let mut y = Vec::with_capacity(known_y.flatten().len());
    for v in known_y.flatten() {
        y.push(num(&v)?);
    }
    if y.is_empty() {
        return Err("#REF!".into());
    }
    let x_rows: Vec<Vec<f64>> = match known_x {
        None => (1..=y.len()).map(|i| vec![i as f64]).collect(),
        Some(g) => {
            // Variables run across columns for column y, across
            // rows for row y (Excel transposes with the y).
            let (points, vars) = if y_was_row {
                (g.width(), g.height())
            } else {
                (g.height(), g.width())
            };
            if points != y.len() {
                return Err("#REF!".into());
            }
            if vars == 0 || vars > MAX_REGRESS_VARS {
                return Err("#VALUE!".into());
            }
            let mut rows = vec![vec![0.0; vars]; points];
            for i in 0..points {
                for j in 0..vars {
                    let v = if y_was_row { g.get(j, i) } else { g.get(i, j) };
                    rows[i][j] = num(v)?;
                }
            }
            rows
        }
    };
    Ok((y, x_rows, y_was_row))
}

/// One fitted model. Coefficients are in variable order
/// `m_1 .. m_k` (the LINEST display order reverses them).
struct Fit {
    coef: Vec<f64>,
    intercept: f64,
    se_coef: Vec<f64>,
    se_intercept: f64,
    r2: f64,
    se_y: Option<f64>,
    f_stat: Option<f64>,
    df: i64,
    ss_reg: f64,
    ss_resid: f64,
}

/// Solve `a * x = b` and also return `a^-1`, by Gauss-Jordan
/// with partial pivoting. `None` when a pivot is negligible
/// relative to the matrix scale (singular / collinear); the
/// caller decides which column that condemns.
fn solve_and_invert(a: &[Vec<f64>], b: &[f64]) -> Option<(Vec<f64>, Vec<Vec<f64>>)> {
    let n = a.len();
    let scale = a
        .iter()
        .flat_map(|r| r.iter())
        .map(|v| v.abs())
        .fold(0.0f64, f64::max);
    if scale == 0.0 || !scale.is_finite() {
        return None;
    }
    // Augmented [a | b | I].
    let mut m: Vec<Vec<f64>> = (0..n)
        .map(|i| {
            let mut row = a[i].clone();
            row.push(b[i]);
            row.extend((0..n).map(|j| if i == j { 1.0 } else { 0.0 }));
            row
        })
        .collect();
    for col in 0..n {
        let pivot = (col..n)
            .max_by(|&r1, &r2| {
                m[r1][col]
                    .abs()
                    .partial_cmp(&m[r2][col].abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap();
        if m[pivot][col].abs() <= scale * 1e-12 {
            return None;
        }
        m.swap(col, pivot);
        let d = m[col][col];
        for v in &mut m[col] {
            *v /= d;
        }
        let prow = m[col].clone();
        for r in 0..n {
            if r != col && m[r][col] != 0.0 {
                let f = m[r][col];
                for c in 0..m[r].len() {
                    m[r][c] -= f * prow[c];
                }
            }
        }
    }
    let x: Vec<f64> = m.iter().map(|r| r[n]).collect();
    let inv: Vec<Vec<f64>> = m.iter().map(|r| r[n + 1..].to_vec()).collect();
    if x.iter().chain(inv.iter().flatten()).any(|v| !v.is_finite()) {
        return None;
    }
    Some((x, inv))
}

/// Least-squares fit of `y` on `x_rows` (+ intercept column
/// when `const_`). Collinear variable columns drop out one at
/// a time (last variable first, Excel-style) with coefficient
/// and standard error 0; if even the reduced model is
/// singular (e.g. all-zero data with no intercept) the fit is
/// `#NUM!`.
fn fit(y: &[f64], x_rows: &[Vec<f64>], const_: bool) -> Result<Fit, String> {
    let n = y.len();
    let k = x_rows.first().map_or(0, |r| r.len());
    if k == 0 || k > MAX_REGRESS_VARS || x_rows.len() != n {
        return Err("#VALUE!".into());
    }
    // Active design columns: variable indexes, plus the
    // intercept as column `k` when const_. Dropping prefers
    // the highest variable index and never drops the
    // intercept while a variable can go instead.
    let mut active: Vec<usize> = (0..k).collect();
    if const_ {
        active.push(k);
    }
    let design = |active: &[usize]| -> Vec<Vec<f64>> {
        x_rows
            .iter()
            .map(|row| {
                active
                    .iter()
                    .map(|&c| if c == k { 1.0 } else { row[c] })
                    .collect()
            })
            .collect()
    };
    let (beta, gram_inv, active) = loop {
        let d = design(&active);
        let p = active.len();
        let mut gram = vec![vec![0.0; p]; p];
        let mut rhs = vec![0.0; p];
        for (i, row) in d.iter().enumerate() {
            for a in 0..p {
                rhs[a] += row[a] * y[i];
                for bcol in 0..p {
                    gram[a][bcol] += row[a] * row[bcol];
                }
            }
        }
        match solve_and_invert(&gram, &rhs) {
            Some((beta, inv)) => break (beta, inv, active),
            None => {
                // Drop the last active variable; the intercept
                // (index k, always last when present) goes only
                // when nothing else remains.
                let drop_pos = active.iter().rposition(|&c| c != k).or_else(|| {
                    if active.len() > 1 {
                        Some(active.len() - 1)
                    } else {
                        None
                    }
                });
                match drop_pos {
                    Some(pos) => {
                        active.remove(pos);
                    }
                    None => return Err("#NUM!".into()),
                }
            }
        }
    };
    let mut coef = vec![0.0; k];
    let mut intercept = 0.0;
    for (pos, &c) in active.iter().enumerate() {
        if c == k {
            intercept = beta[pos];
        } else {
            coef[c] = beta[pos];
        }
    }
    let predict =
        |row: &[f64]| -> f64 { intercept + row.iter().zip(&coef).map(|(x, m)| x * m).sum::<f64>() };
    let mut ss_resid: f64 = y
        .iter()
        .zip(x_rows)
        .map(|(yi, row)| (yi - predict(row)).powi(2))
        .sum();
    // Snap floating-point noise on a perfect fit to exactly
    // zero, so standard errors report 0 and F is #DIV/0!
    // deterministically instead of a meaningless 1e30.
    let y_scale: f64 = y.iter().map(|yi| yi.powi(2)).sum();
    if ss_resid <= y_scale.max(1.0) * 1e-18 {
        ss_resid = 0.0;
    }
    let ss_total: f64 = if const_ {
        let mean = y.iter().sum::<f64>() / n as f64;
        y.iter().map(|yi| (yi - mean).powi(2)).sum()
    } else {
        y.iter().map(|yi| yi.powi(2)).sum()
    };
    // With an intercept (or through the origin) the residual
    // is orthogonal to the fit, so ss_reg = ss_total -
    // ss_resid; clamp fp noise at zero.
    let ss_reg = (ss_total - ss_resid).max(0.0);
    let rank = active.len() as i64;
    let df = n as i64 - rank;
    let r2 = if ss_total > 0.0 {
        (ss_reg / ss_total).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (se_y, f_stat, se_beta): (Option<f64>, Option<f64>, Vec<f64>) = if df > 0 {
        let mse = ss_resid / df as f64;
        let se_y = mse.sqrt();
        let reg_df = rank - i64::from(const_);
        let f = if mse > 0.0 && reg_df > 0 {
            Some((ss_reg / reg_df as f64) / mse)
        } else {
            None
        };
        let se: Vec<f64> = (0..active.len())
            .map(|i| (mse * gram_inv[i][i].max(0.0)).sqrt())
            .collect();
        (Some(se_y), f, se)
    } else {
        (None, None, vec![f64::NAN; active.len()])
    };
    let mut se_coef = vec![0.0; k];
    let mut se_intercept = 0.0;
    for (pos, &c) in active.iter().enumerate() {
        if c == k {
            se_intercept = se_beta[pos];
        } else {
            se_coef[c] = se_beta[pos];
        }
    }
    if !const_ {
        se_intercept = 0.0;
    }
    Ok(Fit {
        coef,
        intercept,
        se_coef,
        se_intercept,
        r2,
        se_y,
        f_stat,
        df,
        ss_reg,
        ss_resid,
    })
}

fn cell(v: f64) -> CellValue {
    if v.is_finite() {
        CellValue::Number(v)
    } else {
        CellValue::Error("#NUM!".into())
    }
}

fn opt_cell(v: Option<f64>) -> CellValue {
    match v {
        Some(x) => cell(x),
        None => CellValue::Error("#DIV/0!".into()),
    }
}

/// The LINEST/LOGEST result block. `exp_first_row`
/// exponentiates coefficients + intercept (LOGEST); standard
/// errors and the remaining stats stay in model (log) space,
/// matching Excel.
fn linest_block(f: &Fit, stats: bool, exp_first_row: bool) -> Result<ArrayGrid, String> {
    let k = f.coef.len();
    let first: Vec<CellValue> = f
        .coef
        .iter()
        .rev()
        .chain(std::iter::once(&f.intercept))
        .map(|&v| cell(if exp_first_row { v.exp() } else { v }))
        .collect();
    if !stats {
        return ArrayGrid::new(vec![first]);
    }
    let na = || CellValue::Error("#N/A".into());
    let pad = |mut row: Vec<CellValue>| {
        while row.len() < k + 1 {
            row.push(na());
        }
        row
    };
    let se_row: Vec<CellValue> = f
        .se_coef
        .iter()
        .rev()
        .chain(std::iter::once(&f.se_intercept))
        .map(|&v| {
            if v.is_nan() {
                CellValue::Error("#DIV/0!".into())
            } else {
                cell(v)
            }
        })
        .collect();
    ArrayGrid::new(vec![
        first,
        se_row,
        pad(vec![cell(f.r2), opt_cell(f.se_y)]),
        pad(vec![opt_cell(f.f_stat), cell(f.df as f64)]),
        pad(vec![cell(f.ss_reg), cell(f.ss_resid)]),
    ])
}

/// `LINEST(known_y, [known_x], [const], [stats])`.
pub fn linest(
    known_y: &ArrayGrid,
    known_x: Option<&ArrayGrid>,
    const_: bool,
    stats: bool,
) -> Result<ArrayGrid, String> {
    let (y, x_rows, _) = extract(known_y, known_x)?;
    linest_block(&fit(&y, &x_rows, const_)?, stats, false)
}

/// `LOGEST(known_y, [known_x], [const], [stats])`: exponential
/// fit `y = b * m_1^x1 * ...`; non-positive y is `#NUM!`.
pub fn logest(
    known_y: &ArrayGrid,
    known_x: Option<&ArrayGrid>,
    const_: bool,
    stats: bool,
) -> Result<ArrayGrid, String> {
    let (y, x_rows, _) = extract(known_y, known_x)?;
    if y.iter().any(|&v| v <= 0.0) {
        return Err("#NUM!".into());
    }
    let ly: Vec<f64> = y.iter().map(|v| v.ln()).collect();
    linest_block(&fit(&ly, &x_rows, const_)?, stats, true)
}

/// Shared TREND/GROWTH prediction. `log_space` fits and
/// predicts in ln(y) and exponentiates (GROWTH).
fn predict(
    known_y: &ArrayGrid,
    known_x: Option<&ArrayGrid>,
    new_x: Option<&ArrayGrid>,
    const_: bool,
    log_space: bool,
) -> Result<ArrayGrid, String> {
    let (y, x_rows, y_was_row) = extract(known_y, known_x)?;
    let vars = x_rows.first().map_or(0, |r| r.len());
    let fit_y: Vec<f64> = if log_space {
        if y.iter().any(|&v| v <= 0.0) {
            return Err("#NUM!".into());
        }
        y.iter().map(|v| v.ln()).collect()
    } else {
        y
    };
    let f = fit(&fit_y, &x_rows, const_)?;
    // Prediction points: new_x rows (columns when y was a
    // row), or the known x points when new_x is omitted.
    let (points, out_row): (Vec<Vec<f64>>, bool) = match new_x {
        None => (x_rows.clone(), y_was_row),
        Some(g) => {
            let (count, gvars) = if y_was_row {
                (g.width(), g.height())
            } else {
                (g.height(), g.width())
            };
            // A single-column new_x against a multi-variable
            // model is a shape error, not a broadcast (Excel
            // #REF!); a one-variable model takes any 1-wide or
            // 1-tall list in the y direction.
            if gvars != vars {
                return Err("#REF!".into());
            }
            let mut pts = vec![vec![0.0; vars]; count];
            for i in 0..count {
                for j in 0..vars {
                    pts[i][j] = num(if y_was_row { g.get(j, i) } else { g.get(i, j) })?;
                }
            }
            (pts, y_was_row)
        }
    };
    if points.is_empty() {
        return Err("#CALC!".into());
    }
    let values: Vec<CellValue> = points
        .iter()
        .map(|row| {
            let v = f.intercept + row.iter().zip(&f.coef).map(|(x, m)| x * m).sum::<f64>();
            cell(if log_space { v.exp() } else { v })
        })
        .collect();
    if out_row {
        ArrayGrid::new(vec![values])
    } else {
        ArrayGrid::new(values.into_iter().map(|v| vec![v]).collect())
    }
}

/// `TREND(known_y, [known_x], [new_x], [const])`, now with
/// multi-variable known_x (Leap-25 was single-variable).
pub fn trend(
    known_y: &ArrayGrid,
    known_x: Option<&ArrayGrid>,
    new_x: Option<&ArrayGrid>,
    const_: bool,
) -> Result<ArrayGrid, String> {
    predict(known_y, known_x, new_x, const_, false)
}

/// `GROWTH(known_y, [known_x], [new_x], [const])`.
pub fn growth(
    known_y: &ArrayGrid,
    known_x: Option<&ArrayGrid>,
    new_x: Option<&ArrayGrid>,
    const_: bool,
) -> Result<ArrayGrid, String> {
    predict(known_y, known_x, new_x, const_, true)
}

fn matrix(g: &ArrayGrid) -> Result<Vec<Vec<f64>>, String> {
    let mut out = Vec::with_capacity(g.height());
    for row in &g.rows {
        let mut line = Vec::with_capacity(row.len());
        for v in row {
            line.push(num(v)?);
        }
        out.push(line);
    }
    Ok(out)
}

/// `MMULT(array1, array2)`.
pub fn mmult(a: &ArrayGrid, b: &ArrayGrid) -> Result<ArrayGrid, String> {
    if a.width() != b.height() {
        return Err("#VALUE!".into());
    }
    let (a, b) = (matrix(a)?, matrix(b)?);
    let mut rows = Vec::with_capacity(a.len());
    for row in &a {
        let mut line = Vec::with_capacity(b[0].len());
        for col in 0..b[0].len() {
            let v: f64 = row.iter().zip(&b).map(|(x, brow)| x * brow[col]).sum();
            line.push(cell(v));
        }
        rows.push(line);
    }
    ArrayGrid::new(rows)
}

/// `MINVERSE(array)`: square, non-singular.
pub fn minverse(g: &ArrayGrid) -> Result<ArrayGrid, String> {
    if g.height() != g.width() {
        return Err("#VALUE!".into());
    }
    let a = matrix(g)?;
    let zeros = vec![0.0; a.len()];
    let (_, inv) = solve_and_invert(&a, &zeros).ok_or_else(|| "#NUM!".to_string())?;
    ArrayGrid::new(
        inv.into_iter()
            .map(|row| row.into_iter().map(cell).collect())
            .collect(),
    )
}

/// `MDETERM(array)`: 1x1 spill; LU with partial pivoting,
/// singular matrices report 0 rather than fp noise.
pub fn mdeterm(g: &ArrayGrid) -> Result<ArrayGrid, String> {
    if g.height() != g.width() {
        return Err("#VALUE!".into());
    }
    let mut a = matrix(g)?;
    let n = a.len();
    let scale = a
        .iter()
        .flat_map(|r| r.iter())
        .map(|v| v.abs())
        .fold(0.0f64, f64::max);
    if scale == 0.0 {
        return Ok(ArrayGrid::scalar(CellValue::Number(0.0)));
    }
    let mut det = 1.0;
    for col in 0..n {
        let pivot = (col..n)
            .max_by(|&r1, &r2| {
                a[r1][col]
                    .abs()
                    .partial_cmp(&a[r2][col].abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap();
        if a[pivot][col].abs() <= scale * 1e-12 {
            return Ok(ArrayGrid::scalar(CellValue::Number(0.0)));
        }
        if pivot != col {
            a.swap(col, pivot);
            det = -det;
        }
        det *= a[col][col];
        let d = a[col][col];
        for r in col + 1..n {
            let f = a[r][col] / d;
            for c in col..n {
                a[r][c] -= f * a[col][c];
            }
        }
    }
    Ok(ArrayGrid::scalar(cell(det)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nums(rows: Vec<Vec<f64>>) -> ArrayGrid {
        ArrayGrid::new(
            rows.into_iter()
                .map(|r| r.into_iter().map(CellValue::Number).collect())
                .collect(),
        )
        .unwrap()
    }
    fn col(vals: &[f64]) -> ArrayGrid {
        nums(vals.iter().map(|&v| vec![v]).collect())
    }
    fn val(g: &ArrayGrid, r: usize, c: usize) -> f64 {
        match g.get(r, c) {
            CellValue::Number(n) => *n,
            other => panic!("expected number at {r},{c}, got {other:?}"),
        }
    }
    fn approx(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn linest_single_variable_stats_block() {
        // x=1..5, y=2,4,5,4,5: slope 0.6, intercept 2.2,
        // ss_reg 3.6, ss_resid 2.4, r2 0.6, df 3, F 4.5.
        let y = col(&[2.0, 4.0, 5.0, 4.0, 5.0]);
        let x = col(&[1.0, 2.0, 3.0, 4.0, 5.0]);
        let out = linest(&y, Some(&x), true, true).unwrap();
        assert_eq!((out.height(), out.width()), (5, 2));
        approx(val(&out, 0, 0), 0.6);
        approx(val(&out, 0, 1), 2.2);
        approx(val(&out, 1, 0), 0.282842712474619);
        approx(val(&out, 1, 1), 0.938083151964686);
        approx(val(&out, 2, 0), 0.6);
        approx(val(&out, 2, 1), 0.894427190999916);
        approx(val(&out, 3, 0), 4.5);
        approx(val(&out, 3, 1), 3.0);
        approx(val(&out, 4, 0), 3.6);
        approx(val(&out, 4, 1), 2.4);
        // No stats: one row.
        let plain = linest(&y, Some(&x), true, false).unwrap();
        assert_eq!((plain.height(), plain.width()), (1, 2));
        // Omitted known_x is 1..n, same fit.
        approx(val(&linest(&y, None, true, false).unwrap(), 0, 0), 0.6);
    }

    #[test]
    fn linest_multiple_variables_reversed_order() {
        // y = 2*x1 + 3*x2 + 1 exactly.
        let x = nums(vec![
            vec![1.0, 0.0],
            vec![0.0, 1.0],
            vec![1.0, 1.0],
            vec![2.0, 1.0],
            vec![1.0, 2.0],
        ]);
        let y = col(&[3.0, 4.0, 6.0, 8.0, 9.0]);
        let out = linest(&y, Some(&x), true, true).unwrap();
        assert_eq!((out.height(), out.width()), (5, 3));
        // m2, m1, b.
        approx(val(&out, 0, 0), 3.0);
        approx(val(&out, 0, 1), 2.0);
        approx(val(&out, 0, 2), 1.0);
        // Perfect fit: r2 1, se 0, F #DIV/0!, #N/A padding.
        approx(val(&out, 2, 0), 1.0);
        approx(val(&out, 2, 1), 0.0);
        assert_eq!(out.get(3, 0), &CellValue::Error("#DIV/0!".into()));
        assert_eq!(out.get(2, 2), &CellValue::Error("#N/A".into()));
        approx(val(&out, 3, 1), 2.0);
    }

    #[test]
    fn linest_const_false_and_collinear_drop() {
        // Through the origin: y = 2x.
        let y = col(&[2.0, 4.0, 6.0]);
        let x = col(&[1.0, 2.0, 3.0]);
        let out = linest(&y, Some(&x), false, false).unwrap();
        approx(val(&out, 0, 0), 2.0);
        approx(val(&out, 0, 1), 0.0);
        // x2 = 2*x1 exactly: x2 drops, coefficient 0, df
        // counts only x1 + intercept.
        let x2 = nums(vec![
            vec![1.0, 2.0],
            vec![2.0, 4.0],
            vec![3.0, 6.0],
            vec![4.0, 8.0],
        ]);
        let y2 = col(&[3.0, 5.0, 7.0, 9.0]); // y = 2*x1 + 1
        let out = linest(&y2, Some(&x2), true, true).unwrap();
        approx(val(&out, 0, 0), 0.0); // m2 dropped
        approx(val(&out, 0, 1), 2.0); // m1
        approx(val(&out, 0, 2), 1.0); // b
        approx(val(&out, 1, 0), 0.0); // se of dropped var
        approx(val(&out, 3, 1), 2.0); // df = 4 - 2
    }

    #[test]
    fn linest_shape_and_data_errors() {
        let y = col(&[1.0, 2.0, 3.0]);
        assert_eq!(
            linest(&y, Some(&col(&[1.0, 2.0])), true, false),
            Err("#REF!".into())
        );
        let text_y = ArrayGrid::new(vec![
            vec![CellValue::Number(1.0)],
            vec![CellValue::Text("x".into())],
        ])
        .unwrap();
        assert_eq!(linest(&text_y, None, true, false), Err("#VALUE!".into()));
        let err_y = ArrayGrid::new(vec![
            vec![CellValue::Number(1.0)],
            vec![CellValue::Error("#DIV/0!".into())],
        ])
        .unwrap();
        assert_eq!(linest(&err_y, None, true, false), Err("#DIV/0!".into()));
        // Row-oriented y transposes x.
        let y_row = nums(vec![vec![3.0, 5.0, 7.0]]);
        let x_rows = nums(vec![vec![1.0, 2.0, 3.0]]);
        let out = linest(&y_row, Some(&x_rows), true, false).unwrap();
        approx(val(&out, 0, 0), 2.0);
        approx(val(&out, 0, 1), 1.0);
    }

    #[test]
    fn logest_and_growth_exponential() {
        // y = 2 * 3^x for x = 0..3.
        let x = col(&[0.0, 1.0, 2.0, 3.0]);
        let y = col(&[2.0, 6.0, 18.0, 54.0]);
        let out = logest(&y, Some(&x), true, false).unwrap();
        approx(val(&out, 0, 0), 3.0);
        approx(val(&out, 0, 1), 2.0);
        let g = growth(&y, Some(&x), Some(&col(&[4.0, 5.0])), true).unwrap();
        approx(val(&g, 0, 0), 162.0);
        approx(val(&g, 1, 0), 486.0);
        assert_eq!(
            logest(&col(&[1.0, 0.0]), None, true, false),
            Err("#NUM!".into())
        );
        // const FALSE: b forced to 1.
        let y2 = col(&[3.0, 9.0, 27.0]);
        let out = logest(&y2, Some(&col(&[1.0, 2.0, 3.0])), false, false).unwrap();
        approx(val(&out, 0, 0), 3.0);
        approx(val(&out, 0, 1), 1.0);
    }

    #[test]
    fn trend_multi_variable_and_const() {
        let x = nums(vec![
            vec![1.0, 0.0],
            vec![0.0, 1.0],
            vec![1.0, 1.0],
            vec![2.0, 1.0],
        ]);
        let y = col(&[3.0, 4.0, 6.0, 8.0]); // 2*x1 + 3*x2 + 1
        let out = trend(&y, Some(&x), Some(&nums(vec![vec![3.0, 3.0]])), true).unwrap();
        approx(val(&out, 0, 0), 16.0);
        // Omitted new_x predicts at known points.
        let fitted = trend(&y, Some(&x), None, true).unwrap();
        approx(val(&fitted, 3, 0), 8.0);
        // Wrong new_x width is #REF!.
        assert_eq!(
            trend(&y, Some(&x), Some(&col(&[1.0])), true),
            Err("#REF!".into())
        );
        // Single-variable behaviour preserved (Leap-25 test
        // data: y = 2x + 1).
        let out = trend(
            &col(&[3.0, 5.0, 7.0]),
            Some(&col(&[1.0, 2.0, 3.0])),
            Some(&col(&[4.0, 5.0])),
            true,
        )
        .unwrap();
        approx(val(&out, 0, 0), 9.0);
        approx(val(&out, 1, 0), 11.0);
    }

    #[test]
    fn matrix_family() {
        let a = nums(vec![vec![1.0, 2.0], vec![3.0, 4.0]]);
        let b = nums(vec![vec![5.0, 6.0], vec![7.0, 8.0]]);
        let p = mmult(&a, &b).unwrap();
        approx(val(&p, 0, 0), 19.0);
        approx(val(&p, 0, 1), 22.0);
        approx(val(&p, 1, 0), 43.0);
        approx(val(&p, 1, 1), 50.0);
        assert_eq!(
            mmult(&a, &nums(vec![vec![1.0, 2.0, 3.0]])),
            Err("#VALUE!".into())
        );
        let inv = minverse(&a).unwrap();
        approx(val(&inv, 0, 0), -2.0);
        approx(val(&inv, 0, 1), 1.0);
        approx(val(&inv, 1, 0), 1.5);
        approx(val(&inv, 1, 1), -0.5);
        // A * A^-1 = I.
        let ident = mmult(&a, &inv).unwrap();
        approx(val(&ident, 0, 0), 1.0);
        approx(val(&ident, 0, 1), 0.0);
        let singular = nums(vec![vec![1.0, 2.0], vec![2.0, 4.0]]);
        assert_eq!(minverse(&singular), Err("#NUM!".into()));
        approx(val(&mdeterm(&a).unwrap(), 0, 0), -2.0);
        approx(val(&mdeterm(&singular).unwrap(), 0, 0), 0.0);
        assert_eq!(
            mdeterm(&nums(vec![vec![1.0, 2.0, 3.0], vec![4.0, 5.0, 6.0]])),
            Err("#VALUE!".into())
        );
        let text_m = ArrayGrid::new(vec![vec![CellValue::Text("x".into())]]).unwrap();
        assert_eq!(mmult(&text_m, &text_m), Err("#VALUE!".into()));
    }
}
