//! Statistics, date arithmetic and everyday finance for Crabby
//! Calculator. Pure functions over plain data, deterministic and
//! unit-tested; the GUI tabs are thin views over these.
//!
//! Honest limits: dates are proleptic Gregorian calendar dates
//! (no time zones, no Julian cutover), statistics use the
//! type-7 (linear interpolation) quantile definition, and loan
//! maths assumes a fixed rate with equal monthly payments.

/// Parse a dataset typed by the user: numbers separated by
/// commas, semicolons, spaces or newlines. Empty input and
/// non-numeric tokens are errors naming the token.
pub fn parse_dataset(input: &str) -> Result<Vec<f64>, String> {
    let mut out = Vec::new();
    for tok in input.split(|c: char| c == ',' || c == ';' || c.is_whitespace()) {
        let tok = tok.trim();
        if tok.is_empty() {
            continue;
        }
        match tok.parse::<f64>() {
            Ok(v) if v.is_finite() => out.push(v),
            _ => return Err(format!("{tok:?} is not a number")),
        }
    }
    if out.is_empty() {
        return Err("enter at least one number".into());
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub count: usize,
    pub sum: f64,
    pub mean: f64,
    pub median: f64,
    /// Most frequent value(s); empty when every value is unique.
    pub modes: Vec<f64>,
    pub min: f64,
    pub max: f64,
    pub range: f64,
    pub variance_population: f64,
    /// None for a single value.
    pub variance_sample: Option<f64>,
    pub stdev_population: f64,
    pub stdev_sample: Option<f64>,
    pub q1: f64,
    pub q3: f64,
    pub iqr: f64,
}

/// Type-7 quantile of an ascending-sorted slice (p in 0..=1).
pub fn quantile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let pos = p.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let frac = pos - lo as f64;
    if lo + 1 >= sorted.len() {
        sorted[lo]
    } else {
        sorted[lo] + frac * (sorted[lo + 1] - sorted[lo])
    }
}

pub fn summarize(values: &[f64]) -> Option<Summary> {
    if values.is_empty() || values.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let count = values.len();
    let sum: f64 = values.iter().sum();
    let mean = sum / count as f64;
    let sq: f64 = values.iter().map(|v| (v - mean).powi(2)).sum();
    let variance_population = sq / count as f64;
    let variance_sample = if count > 1 {
        Some(sq / (count - 1) as f64)
    } else {
        None
    };
    // Modes: longest runs in the sorted data.
    let mut modes = Vec::new();
    let mut best = 1usize;
    let mut run = 1usize;
    for i in 1..=count {
        if i < count && sorted[i] == sorted[i - 1] {
            run += 1;
        } else {
            if run > best {
                best = run;
                modes = vec![sorted[i - 1]];
            } else if run == best && run > 1 {
                modes.push(sorted[i - 1]);
            }
            run = 1;
        }
    }
    if best <= 1 {
        modes.clear();
    }
    let q1 = quantile_sorted(&sorted, 0.25);
    let q3 = quantile_sorted(&sorted, 0.75);
    Some(Summary {
        count,
        sum,
        mean,
        median: quantile_sorted(&sorted, 0.5),
        modes,
        min: sorted[0],
        max: sorted[count - 1],
        range: sorted[count - 1] - sorted[0],
        variance_population,
        variance_sample,
        stdev_population: variance_population.sqrt(),
        stdev_sample: variance_sample.map(|v| v.sqrt()),
        q1,
        q3,
        iqr: q3 - q1,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Regression {
    pub slope: f64,
    pub intercept: f64,
    /// Pearson correlation, -1..=1.
    pub r: f64,
    pub r_squared: f64,
}

/// Ordinary least-squares line y = slope*x + intercept.
/// Needs at least two points with non-constant x.
pub fn linear_regression(xs: &[f64], ys: &[f64]) -> Option<Regression> {
    if xs.len() != ys.len() || xs.len() < 2 {
        return None;
    }
    let n = xs.len() as f64;
    let mx = xs.iter().sum::<f64>() / n;
    let my = ys.iter().sum::<f64>() / n;
    let sxx: f64 = xs.iter().map(|x| (x - mx).powi(2)).sum();
    let syy: f64 = ys.iter().map(|y| (y - my).powi(2)).sum();
    if sxx == 0.0 {
        return None;
    }
    let sxy: f64 = xs
        .iter()
        .zip(ys.iter())
        .map(|(x, y)| (x - mx) * (y - my))
        .sum();
    let slope = sxy / sxx;
    let r = if syy == 0.0 {
        0.0
    } else {
        (sxy / (sxx.sqrt() * syy.sqrt())).clamp(-1.0, 1.0)
    };
    Some(Regression {
        slope,
        intercept: my - slope * mx,
        r,
        r_squared: r * r,
    })
}

// ---------- dates ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: i64,
    pub month: u32, // 1..=12
    pub day: u32,   // 1..=31
}

pub fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

impl Date {
    pub fn new(year: i64, month: u32, day: u32) -> Option<Date> {
        let d = Date { year, month, day };
        if (1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month) {
            Some(d)
        } else {
            None
        }
    }

    /// Days since 1970-01-01 (Howard Hinnant's civil algorithm).
    pub fn to_days(self) -> i64 {
        let y = if self.month <= 2 {
            self.year - 1
        } else {
            self.year
        };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let mp = if self.month > 2 {
            self.month - 3
        } else {
            self.month + 9
        } as i64;
        let doy = (153 * mp + 2) / 5 + self.day as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    pub fn from_days(days: i64) -> Date {
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        Date {
            year: if month <= 2 { y + 1 } else { y },
            month,
            day,
        }
    }

    /// 0 = Sunday .. 6 = Saturday.
    pub fn weekday(self) -> u32 {
        (self.to_days() + 4).rem_euclid(7) as u32
    }

    pub fn weekday_name(self) -> &'static str {
        [
            "Sunday",
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
        ][self.weekday() as usize]
    }

    pub fn add_days(self, days: i64) -> Date {
        Date::from_days(self.to_days() + days)
    }

    /// Signed days from `self` to `other`.
    pub fn days_until(self, other: Date) -> i64 {
        other.to_days() - self.to_days()
    }

    pub fn label(self) -> String {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        format!(
            "{} {} {}",
            self.day,
            MONTHS[(self.month - 1) as usize],
            self.year
        )
    }
}

/// Whole years/months/days between two dates (age-style), for
/// `from <= to`. Returns None when `from > to`.
pub fn breakdown_between(from: Date, to: Date) -> Option<(i64, i64, i64)> {
    if from > to {
        return None;
    }
    let mut years = to.year - from.year;
    let mut months = to.month as i64 - from.month as i64;
    let mut days = to.day as i64 - from.day as i64;
    if days < 0 {
        months -= 1;
        // Days in the month before `to`.
        let (py, pm) = if to.month == 1 {
            (to.year - 1, 12)
        } else {
            (to.year, to.month - 1)
        };
        days += days_in_month(py, pm) as i64;
    }
    if months < 0 {
        years -= 1;
        months += 12;
    }
    Some((years, months, days))
}

// ---------- finance ----------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loan {
    pub monthly_payment: f64,
    pub total_paid: f64,
    pub total_interest: f64,
}

/// Fixed-rate loan with equal monthly payments.
/// `annual_rate_percent` is e.g. 6.5 for 6.5%.
pub fn loan(principal: f64, annual_rate_percent: f64, months: u32) -> Option<Loan> {
    if principal < 0.0 || months == 0 || annual_rate_percent < 0.0 {
        return None;
    }
    let r = annual_rate_percent / 100.0 / 12.0;
    let payment = if r == 0.0 {
        principal / months as f64
    } else {
        principal * r / (1.0 - (1.0 + r).powi(-(months as i32)))
    };
    let total = payment * months as f64;
    Some(Loan {
        monthly_payment: payment,
        total_paid: total,
        total_interest: total - principal,
    })
}

/// Future value with monthly compounding of a lump sum plus a
/// fixed monthly contribution.
pub fn compound_growth(
    principal: f64,
    monthly_contribution: f64,
    annual_rate_percent: f64,
    months: u32,
) -> f64 {
    let r = annual_rate_percent / 100.0 / 12.0;
    let mut balance = principal;
    for _ in 0..months {
        balance = balance * (1.0 + r) + monthly_contribution;
    }
    balance
}

// ---------- deeper statistics ----------

/// Shape of a distribution: Fisher skewness and excess
/// kurtosis (population moments; 0/0 for a normal curve).
/// `None` for empty, non-finite, or constant data.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub skewness: f64,
    pub excess_kurtosis: f64,
    /// Coefficient of variation (stdev / |mean|); None if mean 0.
    pub coefficient_of_variation: Option<f64>,
}

pub fn shape(values: &[f64]) -> Option<Shape> {
    let s = summarize(values)?;
    if s.stdev_population == 0.0 {
        return None;
    }
    let n = values.len() as f64;
    let m3: f64 = values.iter().map(|v| (v - s.mean).powi(3)).sum::<f64>() / n;
    let m4: f64 = values.iter().map(|v| (v - s.mean).powi(4)).sum::<f64>() / n;
    let sd = s.stdev_population;
    Some(Shape {
        skewness: m3 / sd.powi(3),
        excess_kurtosis: m4 / sd.powi(4) - 3.0,
        coefficient_of_variation: if s.mean != 0.0 {
            Some(sd / s.mean.abs())
        } else {
            None
        },
    })
}

/// Tukey outliers: values outside [q1 - 1.5*IQR, q3 + 1.5*IQR],
/// in input order. Empty for fewer than 4 values (quartiles
/// are not meaningful) or zero IQR.
pub fn outliers(values: &[f64]) -> Vec<f64> {
    if values.len() < 4 {
        return Vec::new();
    }
    let Some(s) = summarize(values) else {
        return Vec::new();
    };
    if s.iqr == 0.0 {
        return Vec::new();
    }
    let (lo, hi) = (s.q1 - 1.5 * s.iqr, s.q3 + 1.5 * s.iqr);
    values
        .iter()
        .copied()
        .filter(|v| *v < lo || *v > hi)
        .collect()
}

/// One histogram bin [lo, hi); the last bin includes hi.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bin {
    pub lo: f64,
    pub hi: f64,
    pub count: usize,
}

/// Histogram with Freedman-Diaconis bin width (2*IQR/n^(1/3)),
/// falling back to Sturges' rule when IQR is zero, capped at
/// 50 bins. Constant data yields a single bin.
pub fn histogram(values: &[f64]) -> Vec<Bin> {
    let Some(s) = summarize(values) else {
        return Vec::new();
    };
    if s.range == 0.0 {
        return vec![Bin {
            lo: s.min,
            hi: s.max,
            count: s.count,
        }];
    }
    let n = values.len() as f64;
    let width = if s.iqr > 0.0 {
        2.0 * s.iqr / n.cbrt()
    } else {
        s.range / (n.log2().ceil() + 1.0).max(1.0)
    };
    let bins = ((s.range / width).ceil() as usize).clamp(1, 50);
    let width = s.range / bins as f64;
    let mut out: Vec<Bin> = (0..bins)
        .map(|i| Bin {
            lo: s.min + width * i as f64,
            hi: s.min + width * (i + 1) as f64,
            count: 0,
        })
        .collect();
    for v in values {
        let idx = (((v - s.min) / width) as usize).min(bins - 1);
        out[idx].count += 1;
    }
    out
}

/// Percentile rank of `value` within `values`: percentage of
/// data below it, ties counting half. 0..=100.
pub fn percentile_rank(values: &[f64], value: f64) -> Option<f64> {
    if values.is_empty() || !value.is_finite() {
        return None;
    }
    let below = values.iter().filter(|v| **v < value).count() as f64;
    let ties = values.iter().filter(|v| **v == value).count() as f64;
    Some((below + 0.5 * ties) / values.len() as f64 * 100.0)
}

/// Z-score of `value` against a dataset (population stdev).
pub fn z_score(values: &[f64], value: f64) -> Option<f64> {
    let s = summarize(values)?;
    if s.stdev_population == 0.0 {
        return None;
    }
    Some((value - s.mean) / s.stdev_population)
}

/// Covariance (population and sample) of paired data.
pub fn covariance(xs: &[f64], ys: &[f64]) -> Option<(f64, Option<f64>)> {
    if xs.len() != ys.len() || xs.is_empty() {
        return None;
    }
    let n = xs.len() as f64;
    let (mx, my) = (xs.iter().sum::<f64>() / n, ys.iter().sum::<f64>() / n);
    let cov: f64 = xs
        .iter()
        .zip(ys.iter())
        .map(|(x, y)| (x - mx) * (y - my))
        .sum();
    Some((
        cov / n,
        if xs.len() > 1 {
            Some(cov / (n - 1.0))
        } else {
            None
        },
    ))
}

/// Standard normal CDF via the Abramowitz-Stegun erf
/// approximation (|error| < 1.5e-7). Labelled approximate
/// wherever shown; good for z-table work, not for tails
/// beyond about 6 sigma where it saturates to 0/1.
pub fn normal_cdf(z: f64) -> f64 {
    0.5 * (1.0 + erf(z / std::f64::consts::SQRT_2))
}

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

/// Binomial probability of exactly `k` successes in `n` trials
/// with success probability `p`. Log-space coefficient, so
/// large n does not overflow; `None` for invalid inputs.
pub fn binomial_pmf(n: u32, k: u32, p: f64) -> Option<f64> {
    if k > n || !(0.0..=1.0).contains(&p) {
        return None;
    }
    if p == 0.0 {
        return Some(if k == 0 { 1.0 } else { 0.0 });
    }
    if p == 1.0 {
        return Some(if k == n { 1.0 } else { 0.0 });
    }
    let small = k.min(n - k);
    let ln_coeff: f64 = (1..=small)
        .map(|i| ((n - small + i) as f64).ln() - (i as f64).ln())
        .sum();
    Some((ln_coeff + k as f64 * p.ln() + (n - k) as f64 * (1.0 - p).ln()).exp())
}

/// Binomial CDF: probability of at most `k` successes.
pub fn binomial_cdf(n: u32, k: u32, p: f64) -> Option<f64> {
    if !(0.0..=1.0).contains(&p) {
        return None;
    }
    if k >= n {
        return Some(1.0);
    }
    let mut total = 0.0;
    for i in 0..=k {
        total += binomial_pmf(n, i, p)?;
    }
    Some(total.min(1.0))
}

fn sorted_finite(values: &[f64]) -> Option<Vec<f64>> {
    if values.is_empty() || values.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(sorted)
}

/// Percentile value (type-7, same definition as quartiles):
/// `percentile(values, 90.0)` is the 90th percentile. `None`
/// for empty/non-finite data or p outside 0..=100.
pub fn percentile(values: &[f64], p: f64) -> Option<f64> {
    if !(0.0..=100.0).contains(&p) {
        return None;
    }
    let sorted = sorted_finite(values)?;
    Some(quantile_sorted(&sorted, p / 100.0))
}

/// Trimmed mean: mean after dropping `proportion` of values
/// from each tail (0.1 drops the lowest and highest 10%,
/// floor per tail). `None` unless 0 <= proportion < 0.5 and
/// at least one value remains.
pub fn trimmed_mean(values: &[f64], proportion: f64) -> Option<f64> {
    if !(0.0..0.5).contains(&proportion) {
        return None;
    }
    let sorted = sorted_finite(values)?;
    let trim = (sorted.len() as f64 * proportion).floor() as usize;
    let kept = &sorted[trim..sorted.len() - trim];
    if kept.is_empty() {
        return None;
    }
    Some(kept.iter().sum::<f64>() / kept.len() as f64)
}

/// Median absolute deviation (raw MAD, not scaled by 1.4826):
/// median of |value - median|. Robust spread companion to IQR.
pub fn median_absolute_deviation(values: &[f64]) -> Option<f64> {
    let sorted = sorted_finite(values)?;
    let median = quantile_sorted(&sorted, 0.5);
    let deviations: Vec<f64> = values.iter().map(|v| (v - median).abs()).collect();
    let deviations = sorted_finite(&deviations)?;
    Some(quantile_sorted(&deviations, 0.5))
}

/// Standard error of the mean: sample stdev / sqrt(count).
/// `None` for fewer than two values.
pub fn standard_error_mean(values: &[f64]) -> Option<f64> {
    let s = summarize(values)?;
    s.stdev_sample.map(|sd| sd / (s.count as f64).sqrt())
}

/// Weighted mean with non-negative weights and positive total
/// weight. Lengths must match; all inputs finite.
pub fn weighted_mean(values: &[f64], weights: &[f64]) -> Option<f64> {
    if values.is_empty()
        || values.len() != weights.len()
        || values.iter().any(|v| !v.is_finite())
        || weights.iter().any(|w| !w.is_finite() || *w < 0.0)
    {
        return None;
    }
    let total: f64 = weights.iter().sum();
    if total <= 0.0 {
        return None;
    }
    Some(
        values
            .iter()
            .zip(weights.iter())
            .map(|(v, w)| v * w)
            .sum::<f64>()
            / total,
    )
}

fn average_ranks(values: &[f64]) -> Vec<f64> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|&a, &b| {
        values[a]
            .partial_cmp(&values[b])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut ranks = vec![0.0; values.len()];
    let mut i = 0;
    while i < order.len() {
        let mut j = i + 1;
        while j < order.len() && values[order[j]] == values[order[i]] {
            j += 1;
        }
        // Average of the 1-based ranks i+1..=j for the tie group.
        let rank = (i + 1 + j) as f64 / 2.0;
        for &idx in &order[i..j] {
            ranks[idx] = rank;
        }
        i = j;
    }
    ranks
}

/// Spearman rank correlation (-1..=1), average ranks for ties.
/// `None` for mismatched/short/non-finite data or when either
/// side is constant (ranks have zero variance).
pub fn spearman_correlation(xs: &[f64], ys: &[f64]) -> Option<f64> {
    if xs.len() != ys.len() || xs.len() < 2 || xs.iter().chain(ys.iter()).any(|v| !v.is_finite()) {
        return None;
    }
    let (rx, ry) = (average_ranks(xs), average_ranks(ys));
    let reg = linear_regression(&rx, &ry)?;
    // linear_regression reports r = 0 for constant y; Spearman
    // is undefined there, so refuse instead.
    if ry.iter().all(|v| *v == ry[0]) {
        return None;
    }
    Some(reg.r)
}

/// Geometric mean; `None` unless every value is positive.
pub fn geometric_mean(values: &[f64]) -> Option<f64> {
    if values.is_empty() || values.iter().any(|v| *v <= 0.0 || !v.is_finite()) {
        return None;
    }
    Some((values.iter().map(|v| v.ln()).sum::<f64>() / values.len() as f64).exp())
}

/// Harmonic mean; `None` unless every value is positive.
pub fn harmonic_mean(values: &[f64]) -> Option<f64> {
    if values.is_empty() || values.iter().any(|v| *v <= 0.0 || !v.is_finite()) {
        return None;
    }
    Some(values.len() as f64 / values.iter().map(|v| 1.0 / v).sum::<f64>())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn dataset_parsing() {
        assert_eq!(
            parse_dataset("1, 2;3  4\n5").unwrap(),
            vec![1.0, 2.0, 3.0, 4.0, 5.0]
        );
        assert!(parse_dataset("").is_err());
        assert!(parse_dataset("1, two, 3").unwrap_err().contains("two"));
    }

    #[test]
    fn summary_statistics() {
        // Classic textbook set: mean 5, population stdev 2.
        let s = summarize(&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]).unwrap();
        assert_eq!(s.count, 8);
        close(s.mean, 5.0);
        close(s.median, 4.5);
        assert_eq!(s.modes, vec![4.0]);
        close(s.stdev_population, 2.0);
        close(s.variance_sample.unwrap(), 32.0 / 7.0);
        close(s.q1, 4.0);
        close(s.q3, 5.5);
        close(s.iqr, 1.5);
        close(s.range, 7.0);
        let single = summarize(&[3.0]).unwrap();
        assert_eq!(single.variance_sample, None);
        assert!(summarize(&[]).is_none());
        assert!(summarize(&[1.0, f64::NAN]).is_none());
        // No mode when all unique; two modes when tied.
        assert!(summarize(&[1.0, 2.0, 3.0]).unwrap().modes.is_empty());
        assert_eq!(
            summarize(&[1.0, 1.0, 2.0, 2.0]).unwrap().modes,
            vec![1.0, 2.0]
        );
    }

    #[test]
    fn regression_exact_and_noisy() {
        let r = linear_regression(&[1.0, 2.0, 3.0, 4.0], &[3.0, 5.0, 7.0, 9.0]).unwrap();
        close(r.slope, 2.0);
        close(r.intercept, 1.0);
        close(r.r, 1.0);
        assert!(linear_regression(&[1.0, 1.0], &[2.0, 3.0]).is_none());
        assert!(linear_regression(&[1.0], &[2.0]).is_none());
    }

    #[test]
    fn date_arithmetic() {
        let a = Date::new(2026, 12, 15).unwrap();
        assert_eq!(a.weekday_name(), "Tuesday");
        assert_eq!(a.add_days(17), Date::new(2027, 1, 1).unwrap());
        assert_eq!(a.days_until(Date::new(2027, 12, 15).unwrap()), 365);
        // Leap years.
        assert!(Date::new(2024, 2, 29).is_some());
        assert!(Date::new(2026, 2, 29).is_none());
        assert!(Date::new(2000, 2, 29).is_some());
        assert!(Date::new(1900, 2, 29).is_none());
        assert_eq!(
            Date::new(2024, 2, 28).unwrap().add_days(1),
            Date::new(2024, 2, 29).unwrap()
        );
        // Roundtrip across a wide range.
        for days in (-100_000..=100_000).step_by(997) {
            assert_eq!(Date::from_days(days).to_days(), days);
        }
        assert_eq!(
            breakdown_between(
                Date::new(2000, 1, 31).unwrap(),
                Date::new(2026, 12, 15).unwrap()
            ),
            Some((26, 10, 14))
        );
        assert_eq!(breakdown_between(a, Date::new(2020, 1, 1).unwrap()), None);
    }

    #[test]
    fn finance_math() {
        // $200k, 6% APR, 30 years -> $1,199.10/month (standard table).
        let l = loan(200_000.0, 6.0, 360).unwrap();
        assert!(
            (l.monthly_payment - 1199.10).abs() < 0.05,
            "{}",
            l.monthly_payment
        );
        assert!(l.total_interest > 230_000.0);
        let free = loan(1200.0, 0.0, 12).unwrap();
        close(free.monthly_payment, 100.0);
        close(free.total_interest, 0.0);
        assert!(loan(100.0, 5.0, 0).is_none());
        // No growth without rate/contribution; contribution adds up.
        close(compound_growth(1000.0, 0.0, 0.0, 12), 1000.0);
        close(compound_growth(0.0, 100.0, 0.0, 12), 1200.0);
        assert!(compound_growth(1000.0, 100.0, 12.0, 12) > 2350.0);
    }

    #[test]
    fn shape_outliers_histogram() {
        // Right-skewed data has positive skewness.
        let sh = shape(&[1.0, 1.0, 1.0, 2.0, 3.0, 10.0]).unwrap();
        assert!(sh.skewness > 1.0, "{}", sh.skewness);
        assert!(shape(&[5.0, 5.0, 5.0]).is_none());
        let sym = shape(&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]).unwrap();
        assert!(sym.coefficient_of_variation.unwrap() > 0.0);
        // Tukey: 100 is far outside the fence.
        let data = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 100.0];
        assert_eq!(outliers(&data), vec![100.0]);
        assert!(outliers(&[1.0, 2.0, 100.0]).is_empty());
        let bins = histogram(&data);
        assert_eq!(bins.iter().map(|b| b.count).sum::<usize>(), 8);
        assert!(bins.len() <= 50);
        assert_eq!(histogram(&[3.0, 3.0]).len(), 1);
        assert!(histogram(&[]).is_empty());
    }

    #[test]
    fn ranks_z_and_covariance() {
        let data = [10.0, 20.0, 30.0, 40.0];
        close(percentile_rank(&data, 30.0).unwrap(), 62.5);
        close(percentile_rank(&data, 5.0).unwrap(), 0.0);
        // mean 25, pop stdev ~11.18; z of 25 is 0.
        close(z_score(&data, 25.0).unwrap(), 0.0);
        assert!(z_score(&[2.0, 2.0], 2.0).is_none());
        let (pop, sample) = covariance(&[1.0, 2.0, 3.0], &[2.0, 4.0, 6.0]).unwrap();
        close(pop, 4.0 / 3.0);
        close(sample.unwrap(), 2.0);
        assert!(covariance(&[1.0], &[1.0, 2.0]).is_none());
    }

    #[test]
    fn normal_and_binomial() {
        close(normal_cdf(0.0), 0.5);
        assert!((normal_cdf(1.96) - 0.975).abs() < 0.001);
        assert!((normal_cdf(-1.0) - 0.1587).abs() < 0.001);
        // Fair coin, exactly 5 heads in 10: 252/1024.
        close(binomial_pmf(10, 5, 0.5).unwrap(), 252.0 / 1024.0);
        close(binomial_cdf(10, 10, 0.5).unwrap(), 1.0);
        assert!((binomial_cdf(10, 5, 0.5).unwrap() - 0.623).abs() < 0.001);
        assert!(binomial_pmf(10, 11, 0.5).is_none());
        assert!(binomial_pmf(10, 5, 1.5).is_none());
        // PMF sums to 1 even for larger n.
        let total: f64 = (0..=100).map(|k| binomial_pmf(100, k, 0.3).unwrap()).sum();
        assert!((total - 1.0).abs() < 1e-9, "{total}");
        close(geometric_mean(&[2.0, 8.0]).unwrap(), 4.0);
        assert!(harmonic_mean(&[0.0, 1.0]).is_none());
        close(harmonic_mean(&[2.0, 2.0]).unwrap(), 2.0);
        assert!(geometric_mean(&[1.0, -1.0]).is_none());
    }

    #[test]
    fn percentiles_trimmed_mad_sem_weighted_spearman() {
        let one_to_ten: Vec<f64> = (1..=10).map(|v| v as f64).collect();
        // Type-7: p90 position 8.1 -> 9.1, p10 -> 1.9.
        close(percentile(&one_to_ten, 90.0).unwrap(), 9.1);
        close(percentile(&one_to_ten, 10.0).unwrap(), 1.9);
        close(percentile(&one_to_ten, 50.0).unwrap(), 5.5);
        close(percentile(&one_to_ten, 0.0).unwrap(), 1.0);
        close(percentile(&one_to_ten, 100.0).unwrap(), 10.0);
        assert!(percentile(&one_to_ten, 100.1).is_none());
        assert!(percentile(&[], 50.0).is_none());
        assert!(percentile(&[1.0, f64::NAN], 50.0).is_none());

        // 10% trim of 11 values drops 1 and 100, mean of 2..=10.
        let mut with_outlier = one_to_ten.clone();
        with_outlier.push(100.0);
        close(trimmed_mean(&with_outlier, 0.1).unwrap(), 6.0);
        close(trimmed_mean(&with_outlier, 0.0).unwrap(), 155.0 / 11.0);
        assert!(trimmed_mean(&with_outlier, 0.5).is_none());
        assert!(trimmed_mean(&with_outlier, -0.1).is_none());

        // Textbook set: median 4.5, median |deviation| 0.5.
        close(
            median_absolute_deviation(&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]).unwrap(),
            0.5,
        );
        close(median_absolute_deviation(&[7.0]).unwrap(), 0.0);
        assert!(median_absolute_deviation(&[]).is_none());

        // Sample stdev sqrt(32/7) over sqrt(8) = sqrt(4/7).
        close(
            standard_error_mean(&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]).unwrap(),
            (4.0f64 / 7.0).sqrt(),
        );
        assert!(standard_error_mean(&[3.0]).is_none());

        close(weighted_mean(&[10.0, 20.0], &[3.0, 1.0]).unwrap(), 12.5);
        close(weighted_mean(&[10.0, 20.0], &[0.0, 2.0]).unwrap(), 20.0);
        assert!(weighted_mean(&[10.0], &[0.0]).is_none());
        assert!(weighted_mean(&[10.0, 20.0], &[1.0, -1.0]).is_none());
        assert!(weighted_mean(&[10.0], &[1.0, 1.0]).is_none());

        // Monotonic but nonlinear: Spearman 1 where Pearson < 1.
        close(
            spearman_correlation(&[1.0, 2.0, 3.0, 4.0], &[1.0, 4.0, 9.0, 16.0]).unwrap(),
            1.0,
        );
        close(
            spearman_correlation(&[1.0, 2.0, 3.0], &[3.0, 2.0, 1.0]).unwrap(),
            -1.0,
        );
        // Ties get average ranks: r = 4.5 / sqrt(4.5 * 5).
        close(
            spearman_correlation(&[1.0, 2.0, 2.0, 3.0], &[1.0, 2.0, 3.0, 4.0]).unwrap(),
            4.5 / 22.5f64.sqrt(),
        );
        assert!(spearman_correlation(&[1.0, 1.0], &[1.0, 2.0]).is_none());
        assert!(spearman_correlation(&[1.0, 2.0], &[2.0, 2.0]).is_none());
        assert!(spearman_correlation(&[1.0], &[1.0]).is_none());
    }
}
