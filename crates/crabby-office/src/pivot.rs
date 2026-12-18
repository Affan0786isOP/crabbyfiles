//! Pivot tables for Sheets (Leap-19).
//!
//! `GAPS.md` listed "no pivot tables" under Sheets. This is
//! the aggregation engine: given a header row plus data rows
//! of [`CellValue`]s (exactly what the sheet model evaluates
//! to, formulas included), a [`PivotSpec`] groups by one or
//! more row fields, optionally cross-tabulates one column
//! field, filters rows, and aggregates a value field with
//! sum/count/average/min/max/median/stddev/distinct/product.
//! Row/column/grand totals, percent-of-grand-total, value
//! sorting and top-N (with the remainder folded into an
//! honest "(other)" row, never silently dropped) are part of
//! the model, as are text and CSV renderings.
//!
//! Discipline, matching the rest of the crate:
//! - Errors are named, never guessed: an out-of-range field,
//!   a row field reused as the column field, or a spec with
//!   no row fields refuses instead of producing a table that
//!   looks plausible and means nothing.
//! - Non-numeric values in the value field are counted and
//!   reported (`ignored_non_numeric`), not coerced to zero:
//!   a sum that quietly treated "n/a" as 0 would be a lie.
//!   `Count` counts rows; `CountNumbers` counts numeric
//!   cells, as in Excel.
//! - Blank group keys render as `(blank)` and sort last, as
//!   in Excel; error cells group under their error code.
//! - Caps bound the work: rows, groups and columns are
//!   refused past fixed limits rather than allocating without
//!   bound on a hostile sheet.
//!
//! Not here (stated in GAPS.md): the in-window pivot builder
//! GUI, XLSX/ODS pivotTable parts on export/import, calculated
//! fields, and date grouping. The engine is what those would
//! sit on.

use std::collections::BTreeMap;

use crate::sheet::{format_number, CellAddr, CellValue, Sheet};

/// Most data rows one pivot will aggregate.
pub const MAX_PIVOT_ROWS: usize = 100_000;
/// Most row groups (after top-N folding, before it the cap
/// still applies to distinct keys so memory stays bounded).
pub const MAX_PIVOT_GROUPS: usize = 10_000;
/// Most column groups.
pub const MAX_PIVOT_COLS: usize = 256;
/// Label for blank group keys, as in Excel.
pub const BLANK_LABEL: &str = "(blank)";
/// Label for the folded remainder under top-N.
pub const OTHER_LABEL: &str = "(other)";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PivotAgg {
    Sum,
    Count,
    CountNumbers,
    Average,
    Min,
    Max,
    Median,
    /// Sample standard deviation (n-1), Excel STDEV.S.
    StdDev,
    DistinctCount,
    Product,
}

impl PivotAgg {
    pub fn label(self) -> &'static str {
        match self {
            PivotAgg::Sum => "Sum",
            PivotAgg::Count => "Count",
            PivotAgg::CountNumbers => "Count Numbers",
            PivotAgg::Average => "Average",
            PivotAgg::Min => "Min",
            PivotAgg::Max => "Max",
            PivotAgg::Median => "Median",
            PivotAgg::StdDev => "StdDev",
            PivotAgg::DistinctCount => "Distinct Count",
            PivotAgg::Product => "Product",
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "sum" => Some(Self::Sum),
            "count" => Some(Self::Count),
            "countnumbers" | "count-numbers" | "count_numbers" | "count numbers" => {
                Some(Self::CountNumbers)
            }
            "average" | "avg" | "mean" => Some(Self::Average),
            "min" => Some(Self::Min),
            "max" => Some(Self::Max),
            "median" => Some(Self::Median),
            "stddev" | "stdev" => Some(Self::StdDev),
            "distinct" | "distinctcount" | "distinct-count" | "distinct count" => {
                Some(Self::DistinctCount)
            }
            "product" => Some(Self::Product),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PivotSort {
    /// Group label ascending (numeric-aware), blank last.
    LabelAsc,
    /// Row total descending, label as tie-break.
    ValueDesc,
    ValueAsc,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PivotSpec {
    /// Field indexes (0-based into each row) forming the
    /// row group key, outermost first.
    pub row_fields: Vec<usize>,
    /// Optional cross-tab field.
    pub col_field: Option<usize>,
    pub value_field: usize,
    pub agg: PivotAgg,
    /// `(field, allowed labels)`; a row must match every
    /// filter. Labels compare against the display label, so
    /// `(blank)` selects blanks.
    pub filters: Vec<(usize, Vec<String>)>,
    pub sort: PivotSort,
    /// Keep only the top N row groups by row total; the rest
    /// fold into one `(other)` group. `None` = keep all.
    pub top_n: Option<usize>,
    pub show_grand_total: bool,
    /// Also expose each cell as a fraction of the grand
    /// total via [`PivotTable::percent_of_grand`].
    pub percent_of_total: bool,
}

impl PivotSpec {
    pub fn new(row_fields: Vec<usize>, value_field: usize, agg: PivotAgg) -> Self {
        Self {
            row_fields,
            col_field: None,
            value_field,
            agg,
            filters: Vec::new(),
            sort: PivotSort::LabelAsc,
            top_n: None,
            show_grand_total: true,
            percent_of_total: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PivotError {
    NoRowFields,
    FieldOutOfRange { field: usize, width: usize },
    DuplicateRowField(usize),
    ColFieldAlsoRowField(usize),
    TooManyRows(usize),
    TooManyGroups(usize),
    TooManyCols(usize),
    TopNZero,
}

impl std::fmt::Display for PivotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoRowFields => write!(f, "pivot needs at least one row field"),
            Self::FieldOutOfRange { field, width } => {
                write!(f, "pivot field {field} is outside the {width}-column data")
            }
            Self::DuplicateRowField(field) => {
                write!(f, "pivot row field {field} is listed twice")
            }
            Self::ColFieldAlsoRowField(field) => {
                write!(
                    f,
                    "pivot field {field} cannot be both a row and column field"
                )
            }
            Self::TooManyRows(n) => write!(f, "{n} rows exceeds the {MAX_PIVOT_ROWS} cap"),
            Self::TooManyGroups(n) => {
                write!(f, "{n} row groups exceeds the {MAX_PIVOT_GROUPS} cap")
            }
            Self::TooManyCols(n) => write!(f, "{n} column groups exceeds the {MAX_PIVOT_COLS} cap"),
            Self::TopNZero => write!(f, "top-N must be at least 1"),
        }
    }
}
impl std::error::Error for PivotError {}

/// One aggregated cell. `None` means "no numeric input" for
/// numeric aggregates (Excel shows blank), distinct from a
/// genuine zero.
pub type PivotCell = Option<f64>;

#[derive(Clone, Debug, PartialEq)]
pub struct PivotRow {
    /// Group key labels, one per row field.
    pub key: Vec<String>,
    pub cells: Vec<PivotCell>,
    pub total: PivotCell,
    /// Source rows folded into this group.
    pub source_rows: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PivotTable {
    pub row_field_names: Vec<String>,
    pub col_field_name: Option<String>,
    pub value_field_name: String,
    pub agg: PivotAgg,
    /// Column group labels; empty when there is no col field
    /// (each row then has exactly one cell).
    pub col_labels: Vec<String>,
    pub rows: Vec<PivotRow>,
    pub col_totals: Vec<PivotCell>,
    pub grand_total: PivotCell,
    pub show_grand_total: bool,
    pub percent_of_total: bool,
    /// Rows that passed the filters and were aggregated.
    pub included_rows: usize,
    /// Rows the filters excluded.
    pub filtered_out_rows: usize,
    /// Value cells that were non-numeric (text/bool/error/
    /// blank) among included rows. Reported, never coerced.
    pub ignored_non_numeric: usize,
    /// Groups folded into `(other)` by top-N (0 = no folding).
    pub folded_groups: usize,
}

impl PivotTable {
    fn col_count(&self) -> usize {
        if self.col_labels.is_empty() {
            1
        } else {
            self.col_labels.len()
        }
    }
    /// Cell as a fraction of the grand total, when both are
    /// numeric and the grand total is non-zero.
    pub fn percent_of_grand(&self, row: usize, col: usize) -> Option<f64> {
        let cell = self.rows.get(row)?.cells.get(col).copied().flatten()?;
        let grand = self.grand_total?;
        if grand == 0.0 {
            return None;
        }
        Some(cell / grand)
    }
    pub fn summary(&self) -> String {
        format!(
            "{} of {} by {}: {} row group(s), {} column group(s), {} row(s) included, {} filtered out, {} non-numeric value(s) ignored{}",
            self.agg.label(),
            self.value_field_name,
            self.row_field_names.join(", "),
            self.rows.len(),
            self.col_count(),
            self.included_rows,
            self.filtered_out_rows,
            self.ignored_non_numeric,
            if self.folded_groups > 0 {
                format!(", {} group(s) folded into {OTHER_LABEL}", self.folded_groups)
            } else {
                String::new()
            }
        )
    }
    fn header_cells(&self) -> Vec<String> {
        let mut head = self.row_field_names.clone();
        if self.col_labels.is_empty() {
            head.push(format!("{} of {}", self.agg.label(), self.value_field_name));
        } else {
            head.extend(self.col_labels.iter().cloned());
            if self.show_grand_total {
                head.push("Grand Total".into());
            }
        }
        head
    }
    fn row_cells(&self, row: &PivotRow) -> Vec<String> {
        let mut cells = row.key.clone();
        for (i, cell) in row.cells.iter().enumerate() {
            cells.push(match cell {
                Some(v) if self.percent_of_total => match self.percent_of_grand(
                    self.rows
                        .iter()
                        .position(|r| std::ptr::eq(r, row))
                        .unwrap_or(0),
                    i,
                ) {
                    Some(p) => format!("{:.1}%", p * 100.0),
                    None => format_number(*v),
                },
                Some(v) => format_number(*v),
                None => String::new(),
            });
        }
        if !self.col_labels.is_empty() && self.show_grand_total {
            cells.push(row.total.map(format_number).unwrap_or_default());
        }
        cells
    }
    /// Aligned plain-text table for CLI/inspector display.
    pub fn render_text(&self) -> String {
        let mut table: Vec<Vec<String>> = vec![self.header_cells()];
        for row in &self.rows {
            table.push(self.row_cells(row));
        }
        if self.show_grand_total {
            let mut total = vec!["Grand Total".to_string()];
            total.extend(std::iter::repeat_n(
                String::new(),
                self.row_field_names.len() - 1,
            ));
            if self.col_labels.is_empty() {
                total.push(self.grand_total.map(format_number).unwrap_or_default());
            } else {
                total.extend(
                    self.col_totals
                        .iter()
                        .map(|c| c.map(format_number).unwrap_or_default()),
                );
                total.push(self.grand_total.map(format_number).unwrap_or_default());
            }
            table.push(total);
        }
        let widths: Vec<usize> = (0..table[0].len())
            .map(|c| {
                table
                    .iter()
                    .map(|r| r.get(c).map(|s| s.chars().count()).unwrap_or(0))
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let mut out = String::new();
        for row in &table {
            let line: Vec<String> = row
                .iter()
                .enumerate()
                .map(|(c, s)| format!("{s:<width$}", width = widths[c]))
                .collect();
            out.push_str(line.join(" | ").trim_end());
            out.push('\n');
        }
        out
    }
    /// CSV with RFC-4180-style quoting where needed.
    pub fn to_csv(&self) -> String {
        fn esc(s: &str) -> String {
            if s.contains([',', '"', '\n', '\r']) {
                format!("\"{}\"", s.replace('"', "\"\""))
            } else {
                s.to_string()
            }
        }
        let mut out = String::new();
        let mut push = |cells: Vec<String>| {
            out.push_str(&cells.iter().map(|c| esc(c)).collect::<Vec<_>>().join(","));
            out.push('\n');
        };
        push(self.header_cells());
        for row in &self.rows {
            push(self.row_cells(row));
        }
        if self.show_grand_total {
            let mut total = vec!["Grand Total".to_string()];
            total.extend(std::iter::repeat_n(
                String::new(),
                self.row_field_names.len() - 1,
            ));
            if self.col_labels.is_empty() {
                total.push(self.grand_total.map(format_number).unwrap_or_default());
            } else {
                total.extend(
                    self.col_totals
                        .iter()
                        .map(|c| c.map(format_number).unwrap_or_default()),
                );
                total.push(self.grand_total.map(format_number).unwrap_or_default());
            }
            push(total);
        }
        out
    }
}

/// Display label a value groups under.
fn label_of(value: &CellValue) -> String {
    match value {
        CellValue::Empty => BLANK_LABEL.to_string(),
        CellValue::Text(s) if s.trim().is_empty() => BLANK_LABEL.to_string(),
        other => other.display(),
    }
}

/// Numeric-aware label ordering: numbers before text, numbers
/// by value, text case-insensitively, blank always last.
fn label_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    match (a == BLANK_LABEL, b == BLANK_LABEL) {
        (true, true) => return Equal,
        (true, false) => return Greater,
        (false, true) => return Less,
        (false, false) => {}
    }
    match (a.parse::<f64>(), b.parse::<f64>()) {
        (Ok(x), Ok(y)) => x.partial_cmp(&y).unwrap_or(Equal),
        (Ok(_), Err(_)) => Less,
        (Err(_), Ok(_)) => Greater,
        (Err(_), Err(_)) => a
            .to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then_with(|| a.cmp(b)),
    }
}

fn key_cmp(a: &[String], b: &[String]) -> std::cmp::Ordering {
    for (x, y) in a.iter().zip(b.iter()) {
        let ord = label_cmp(x, y);
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

/// Accumulator for one (row group, column group) bucket.
#[derive(Default)]
struct Bucket {
    rows: usize,
    numbers: Vec<f64>,
    distinct: std::collections::BTreeSet<String>,
}

impl Bucket {
    fn add(&mut self, value: &CellValue) {
        self.rows += 1;
        if let CellValue::Number(n) = value {
            if n.is_finite() {
                self.numbers.push(*n);
            }
        }
        self.distinct.insert(label_of(value));
    }
    fn merge(&mut self, other: Bucket) {
        self.rows += other.rows;
        self.numbers.extend(other.numbers);
        self.distinct.extend(other.distinct);
    }
    fn aggregate(&self, agg: PivotAgg) -> PivotCell {
        match agg {
            PivotAgg::Count => Some(self.rows as f64),
            PivotAgg::CountNumbers => Some(self.numbers.len() as f64),
            PivotAgg::DistinctCount => Some(self.distinct.len() as f64),
            _ => {
                if self.numbers.is_empty() {
                    return None;
                }
                let nums = &self.numbers;
                Some(match agg {
                    PivotAgg::Sum => nums.iter().sum(),
                    PivotAgg::Average => nums.iter().sum::<f64>() / nums.len() as f64,
                    PivotAgg::Min => nums.iter().copied().fold(f64::INFINITY, f64::min),
                    PivotAgg::Max => nums.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                    PivotAgg::Product => nums.iter().product(),
                    PivotAgg::Median => {
                        let mut sorted = nums.clone();
                        sorted
                            .sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                        let mid = sorted.len() / 2;
                        if sorted.len() % 2 == 1 {
                            sorted[mid]
                        } else {
                            (sorted[mid - 1] + sorted[mid]) / 2.0
                        }
                    }
                    PivotAgg::StdDev => {
                        if nums.len() < 2 {
                            return None;
                        }
                        let mean = nums.iter().sum::<f64>() / nums.len() as f64;
                        let var = nums.iter().map(|n| (n - mean) * (n - mean)).sum::<f64>()
                            / (nums.len() - 1) as f64;
                        var.sqrt()
                    }
                    _ => unreachable!("count aggregates handled above"),
                })
            }
        }
    }
}

/// Build a pivot table from headers + data rows. Rows shorter
/// than the header width read missing fields as blank; rows
/// longer than the headers are truncated to the header width
/// for field validation (extra cells are not addressable).
pub fn build_pivot(
    headers: &[String],
    rows: &[Vec<CellValue>],
    spec: &PivotSpec,
) -> Result<PivotTable, PivotError> {
    if spec.row_fields.is_empty() {
        return Err(PivotError::NoRowFields);
    }
    if spec.top_n == Some(0) {
        return Err(PivotError::TopNZero);
    }
    if rows.len() > MAX_PIVOT_ROWS {
        return Err(PivotError::TooManyRows(rows.len()));
    }
    let width = headers.len();
    let check = |field: usize| -> Result<(), PivotError> {
        if field >= width {
            Err(PivotError::FieldOutOfRange { field, width })
        } else {
            Ok(())
        }
    };
    let mut seen = std::collections::BTreeSet::new();
    for field in &spec.row_fields {
        check(*field)?;
        if !seen.insert(*field) {
            return Err(PivotError::DuplicateRowField(*field));
        }
    }
    if let Some(col) = spec.col_field {
        check(col)?;
        if seen.contains(&col) {
            return Err(PivotError::ColFieldAlsoRowField(col));
        }
    }
    check(spec.value_field)?;
    for (field, _) in &spec.filters {
        check(*field)?;
    }

    let cell = |row: &[CellValue], field: usize| -> CellValue {
        row.get(field).cloned().unwrap_or(CellValue::Empty)
    };
    // (row key, col label) -> bucket; BTreeMap keeps memory
    // deterministic, final ordering applied explicitly.
    let mut buckets: BTreeMap<(Vec<String>, String), Bucket> = BTreeMap::new();
    let mut col_labels_set: std::collections::BTreeSet<String> = Default::default();
    let mut included = 0usize;
    let mut filtered_out = 0usize;
    let mut ignored_non_numeric = 0usize;
    for row in rows {
        let passes = spec
            .filters
            .iter()
            .all(|(field, allowed)| allowed.contains(&label_of(&cell(row, *field))));
        if !passes {
            filtered_out += 1;
            continue;
        }
        included += 1;
        let key: Vec<String> = spec
            .row_fields
            .iter()
            .map(|f| label_of(&cell(row, *f)))
            .collect();
        let col_label = spec
            .col_field
            .map(|f| label_of(&cell(row, f)))
            .unwrap_or_default();
        if spec.col_field.is_some() {
            col_labels_set.insert(col_label.clone());
            if col_labels_set.len() > MAX_PIVOT_COLS {
                return Err(PivotError::TooManyCols(col_labels_set.len()));
            }
        }
        let value = cell(row, spec.value_field);
        if !matches!(value, CellValue::Number(n) if n.is_finite()) {
            ignored_non_numeric += 1;
        }
        buckets.entry((key, col_label)).or_default().add(&value);
    }
    let distinct_keys: std::collections::BTreeSet<&Vec<String>> =
        buckets.keys().map(|(k, _)| k).collect();
    if distinct_keys.len() > MAX_PIVOT_GROUPS {
        return Err(PivotError::TooManyGroups(distinct_keys.len()));
    }
    let mut col_labels: Vec<String> = col_labels_set.into_iter().collect();
    col_labels.sort_by(|a, b| label_cmp(a, b));
    let col_index: BTreeMap<&str, usize> = col_labels
        .iter()
        .enumerate()
        .map(|(i, l)| (l.as_str(), i))
        .collect();
    let ncols = if spec.col_field.is_some() {
        col_labels.len()
    } else {
        1
    };

    // Assemble per-row-group buckets (one per column) plus a
    // row-total bucket merged from the same source values, so
    // averages/medians in totals are true aggregates of the
    // underlying rows, not averages of averages.
    struct Group {
        key: Vec<String>,
        per_col: Vec<Bucket>,
        total: Bucket,
    }
    let mut groups: BTreeMap<Vec<String>, Group> = BTreeMap::new();
    for ((key, col_label), bucket) in buckets {
        let idx = if spec.col_field.is_some() {
            col_index[col_label.as_str()]
        } else {
            0
        };
        let group = groups.entry(key.clone()).or_insert_with(|| Group {
            key,
            per_col: (0..ncols).map(|_| Bucket::default()).collect(),
            total: Bucket::default(),
        });
        // Merge a copy into the total, the original into its
        // column. Bucket is not Clone (numbers Vec); rebuild.
        let copy = Bucket {
            rows: bucket.rows,
            numbers: bucket.numbers.clone(),
            distinct: bucket.distinct.clone(),
        };
        group.total.merge(copy);
        group.per_col[idx].merge(bucket);
    }
    let mut group_list: Vec<Group> = groups.into_values().collect();

    // Top-N folding happens before display sorting, ranked by
    // row total (blank totals rank last).
    let mut folded_groups = 0usize;
    if let Some(top_n) = spec.top_n {
        if group_list.len() > top_n {
            group_list.sort_by(|a, b| {
                let ta = a.total.aggregate(spec.agg);
                let tb = b.total.aggregate(spec.agg);
                match (ta, tb) {
                    (Some(x), Some(y)) => y
                        .partial_cmp(&x)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| key_cmp(&a.key, &b.key)),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => key_cmp(&a.key, &b.key),
                }
            });
            let rest: Vec<Group> = group_list.drain(top_n..).collect();
            folded_groups = rest.len();
            let mut other = Group {
                key: {
                    let mut k = vec![OTHER_LABEL.to_string()];
                    k.extend(std::iter::repeat_n(
                        String::new(),
                        spec.row_fields.len() - 1,
                    ));
                    k
                },
                per_col: (0..ncols).map(|_| Bucket::default()).collect(),
                total: Bucket::default(),
            };
            for group in rest {
                for (i, bucket) in group.per_col.into_iter().enumerate() {
                    other.per_col[i].merge(bucket);
                }
                other.total.merge(group.total);
            }
            group_list.push(other);
        }
    }

    match spec.sort {
        PivotSort::LabelAsc => group_list.sort_by(|a, b| {
            // (other) always sinks to the bottom.
            let ao = a.key.first().is_some_and(|k| k == OTHER_LABEL);
            let bo = b.key.first().is_some_and(|k| k == OTHER_LABEL);
            ao.cmp(&bo).then_with(|| key_cmp(&a.key, &b.key))
        }),
        PivotSort::ValueDesc | PivotSort::ValueAsc => {
            let desc = spec.sort == PivotSort::ValueDesc;
            group_list.sort_by(|a, b| {
                let ao = a.key.first().is_some_and(|k| k == OTHER_LABEL);
                let bo = b.key.first().is_some_and(|k| k == OTHER_LABEL);
                if ao != bo {
                    return ao.cmp(&bo);
                }
                let ta = a.total.aggregate(spec.agg);
                let tb = b.total.aggregate(spec.agg);
                let ord = match (ta, tb) {
                    (Some(x), Some(y)) => if desc {
                        y.partial_cmp(&x)
                    } else {
                        x.partial_cmp(&y)
                    }
                    .unwrap_or(std::cmp::Ordering::Equal),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                };
                ord.then_with(|| key_cmp(&a.key, &b.key))
            });
        }
    }

    // Column totals + grand total from merged buckets (again
    // true aggregates, not sums of displayed cells, so
    // average/median/distinct totals are correct).
    let mut col_buckets: Vec<Bucket> = (0..ncols).map(|_| Bucket::default()).collect();
    let mut grand_bucket = Bucket::default();
    for group in &group_list {
        for (i, bucket) in group.per_col.iter().enumerate() {
            col_buckets[i].merge(Bucket {
                rows: bucket.rows,
                numbers: bucket.numbers.clone(),
                distinct: bucket.distinct.clone(),
            });
        }
        grand_bucket.merge(Bucket {
            rows: group.total.rows,
            numbers: group.total.numbers.clone(),
            distinct: group.total.distinct.clone(),
        });
    }
    let rows_out: Vec<PivotRow> = group_list
        .into_iter()
        .map(|group| PivotRow {
            source_rows: group.total.rows,
            cells: group
                .per_col
                .iter()
                .map(|b| b.aggregate(spec.agg))
                .collect(),
            total: group.total.aggregate(spec.agg),
            key: group.key,
        })
        .collect();

    Ok(PivotTable {
        row_field_names: spec
            .row_fields
            .iter()
            .map(|f| headers[*f].clone())
            .collect(),
        col_field_name: spec.col_field.map(|f| headers[f].clone()),
        value_field_name: headers[spec.value_field].clone(),
        agg: spec.agg,
        col_labels: if spec.col_field.is_some() {
            col_labels
        } else {
            Vec::new()
        },
        rows: rows_out,
        col_totals: col_buckets.iter().map(|b| b.aggregate(spec.agg)).collect(),
        grand_total: grand_bucket.aggregate(spec.agg),
        show_grand_total: spec.show_grand_total,
        percent_of_total: spec.percent_of_total,
        included_rows: included,
        filtered_out_rows: filtered_out,
        ignored_non_numeric,
        folded_groups,
    })
}

/// Pivot directly over a sheet rectangle: `header_row` holds
/// field names between `first_col..=last_col`, data runs from
/// the next row to `last_row`. Formula cells contribute their
/// evaluated values, as a pivot over a live sheet should.
pub fn pivot_from_sheet(
    sheet: &Sheet,
    header_row: u32,
    first_col: u32,
    last_col: u32,
    last_row: u32,
    spec: &PivotSpec,
) -> Result<PivotTable, PivotError> {
    let headers: Vec<String> = (first_col..=last_col)
        .map(|col| {
            let label = sheet.display(CellAddr::new(col, header_row));
            if label.trim().is_empty() {
                CellAddr::col_letters(col)
            } else {
                label
            }
        })
        .collect();
    let mut rows = Vec::new();
    for row in (header_row + 1)..=last_row {
        rows.push(
            (first_col..=last_col)
                .map(|col| sheet.value(CellAddr::new(col, row)))
                .collect(),
        );
    }
    build_pivot(&headers, &rows, spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers() -> Vec<String> {
        vec![
            "Region".into(),
            "Product".into(),
            "Quarter".into(),
            "Sales".into(),
        ]
    }
    fn row(region: &str, product: &str, quarter: &str, sales: f64) -> Vec<CellValue> {
        vec![
            CellValue::Text(region.into()),
            CellValue::Text(product.into()),
            CellValue::Text(quarter.into()),
            CellValue::Number(sales),
        ]
    }
    fn sample() -> Vec<Vec<CellValue>> {
        vec![
            row("East", "Widget", "Q1", 100.0),
            row("East", "Gadget", "Q1", 50.0),
            row("West", "Widget", "Q1", 200.0),
            row("East", "Widget", "Q2", 300.0),
            row("West", "Widget", "Q2", 100.0),
        ]
    }

    #[test]
    fn sum_by_one_field_with_grand_total() {
        let spec = PivotSpec::new(vec![0], 3, PivotAgg::Sum);
        let table = build_pivot(&headers(), &sample(), &spec).unwrap();
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[0].key, vec!["East"]);
        assert_eq!(table.rows[0].cells, vec![Some(450.0)]);
        assert_eq!(table.rows[1].cells, vec![Some(300.0)]);
        assert_eq!(table.grand_total, Some(750.0));
        assert_eq!(table.included_rows, 5);
        assert!(table.render_text().contains("Grand Total"));
        assert!(table.to_csv().contains("East,450"));
    }

    #[test]
    fn cross_tab_with_column_totals() {
        let mut spec = PivotSpec::new(vec![0], 3, PivotAgg::Sum);
        spec.col_field = Some(2);
        let table = build_pivot(&headers(), &sample(), &spec).unwrap();
        assert_eq!(table.col_labels, vec!["Q1", "Q2"]);
        assert_eq!(table.rows[0].cells, vec![Some(150.0), Some(300.0)]);
        assert_eq!(table.rows[0].total, Some(450.0));
        assert_eq!(table.col_totals, vec![Some(350.0), Some(400.0)]);
        assert_eq!(table.grand_total, Some(750.0));
    }

    #[test]
    fn multi_field_row_keys() {
        let spec = PivotSpec::new(vec![0, 1], 3, PivotAgg::Sum);
        let table = build_pivot(&headers(), &sample(), &spec).unwrap();
        assert_eq!(table.rows.len(), 3);
        assert_eq!(table.rows[0].key, vec!["East", "Gadget"]);
        assert_eq!(table.rows[1].key, vec!["East", "Widget"]);
        assert_eq!(table.rows[1].cells, vec![Some(400.0)]);
        assert_eq!(table.rows[1].source_rows, 2);
    }

    #[test]
    fn average_total_is_not_average_of_averages() {
        // East: 100,50,300 (avg 150); West: 200,100 (avg 150).
        // Grand average must be 750/5=150 here; craft uneven:
        let rows = vec![
            row("East", "W", "Q1", 10.0),
            row("West", "W", "Q1", 100.0),
            row("West", "W", "Q1", 100.0),
            row("West", "W", "Q1", 100.0),
        ];
        let spec = PivotSpec::new(vec![0], 3, PivotAgg::Average);
        let table = build_pivot(&headers(), &rows, &spec).unwrap();
        assert_eq!(table.grand_total, Some(310.0 / 4.0));
    }

    #[test]
    fn filters_and_non_numeric_reporting() {
        let mut rows = sample();
        rows.push(vec![
            CellValue::Text("East".into()),
            CellValue::Text("Widget".into()),
            CellValue::Text("Q1".into()),
            CellValue::Text("n/a".into()),
        ]);
        let mut spec = PivotSpec::new(vec![0], 3, PivotAgg::Sum);
        spec.filters = vec![(2, vec!["Q1".into()])];
        let table = build_pivot(&headers(), &rows, &spec).unwrap();
        assert_eq!(table.included_rows, 4);
        assert_eq!(table.filtered_out_rows, 2);
        assert_eq!(table.ignored_non_numeric, 1);
        assert_eq!(table.rows[0].cells, vec![Some(150.0)]);
    }

    #[test]
    fn count_vs_count_numbers_and_distinct() {
        let rows = vec![
            row("East", "Widget", "Q1", 10.0),
            row("East", "Widget", "Q1", 10.0),
            vec![
                CellValue::Text("East".into()),
                CellValue::Text("Gadget".into()),
                CellValue::Text("Q1".into()),
                CellValue::Empty,
            ],
        ];
        let count = build_pivot(
            &headers(),
            &rows,
            &PivotSpec::new(vec![0], 3, PivotAgg::Count),
        )
        .unwrap();
        assert_eq!(count.rows[0].cells, vec![Some(3.0)]);
        let nums = build_pivot(
            &headers(),
            &rows,
            &PivotSpec::new(vec![0], 3, PivotAgg::CountNumbers),
        )
        .unwrap();
        assert_eq!(nums.rows[0].cells, vec![Some(2.0)]);
        let distinct = build_pivot(
            &headers(),
            &rows,
            &PivotSpec::new(vec![0], 1, PivotAgg::DistinctCount),
        )
        .unwrap();
        assert_eq!(distinct.rows[0].cells, vec![Some(2.0)]);
    }

    #[test]
    fn median_stddev_min_max_product() {
        let rows: Vec<_> = [1.0, 2.0, 3.0, 4.0]
            .iter()
            .map(|n| row("East", "W", "Q1", *n))
            .collect();
        let get = |agg| {
            build_pivot(&headers(), &rows, &PivotSpec::new(vec![0], 3, agg))
                .unwrap()
                .rows[0]
                .cells[0]
        };
        assert_eq!(get(PivotAgg::Median), Some(2.5));
        assert_eq!(get(PivotAgg::Min), Some(1.0));
        assert_eq!(get(PivotAgg::Max), Some(4.0));
        assert_eq!(get(PivotAgg::Product), Some(24.0));
        let sd = get(PivotAgg::StdDev).unwrap();
        assert!((sd - 1.2909944487358056).abs() < 1e-12);
    }

    #[test]
    fn blank_keys_sort_last_and_label_blank() {
        let rows = vec![
            row("", "W", "Q1", 5.0),
            row("East", "W", "Q1", 7.0),
            vec![
                CellValue::Empty,
                CellValue::Text("W".into()),
                CellValue::Text("Q1".into()),
                CellValue::Number(1.0),
            ],
        ];
        let table = build_pivot(
            &headers(),
            &rows,
            &PivotSpec::new(vec![0], 3, PivotAgg::Sum),
        )
        .unwrap();
        assert_eq!(table.rows[0].key, vec!["East"]);
        assert_eq!(table.rows[1].key, vec![BLANK_LABEL]);
        assert_eq!(table.rows[1].cells, vec![Some(6.0)]);
    }

    #[test]
    fn top_n_folds_remainder_into_other() {
        let rows = vec![
            row("A", "W", "Q1", 100.0),
            row("B", "W", "Q1", 50.0),
            row("C", "W", "Q1", 30.0),
            row("D", "W", "Q1", 20.0),
        ];
        let mut spec = PivotSpec::new(vec![0], 3, PivotAgg::Sum);
        spec.top_n = Some(2);
        let table = build_pivot(&headers(), &rows, &spec).unwrap();
        assert_eq!(table.rows.len(), 3);
        assert_eq!(table.folded_groups, 2);
        assert_eq!(table.rows[2].key, vec![OTHER_LABEL]);
        assert_eq!(table.rows[2].cells, vec![Some(50.0)]);
        assert_eq!(table.grand_total, Some(200.0));
    }

    #[test]
    fn value_sort_and_percent_of_total() {
        let mut spec = PivotSpec::new(vec![0], 3, PivotAgg::Sum);
        spec.sort = PivotSort::ValueDesc;
        spec.percent_of_total = true;
        let table = build_pivot(&headers(), &sample(), &spec).unwrap();
        assert_eq!(table.rows[0].key, vec!["East"]);
        assert_eq!(table.percent_of_grand(0, 0), Some(0.6));
        assert!(table.render_text().contains("60.0%"));
    }

    #[test]
    fn spec_errors_are_named() {
        assert_eq!(
            build_pivot(
                &headers(),
                &sample(),
                &PivotSpec::new(vec![], 3, PivotAgg::Sum)
            ),
            Err(PivotError::NoRowFields)
        );
        assert!(matches!(
            build_pivot(
                &headers(),
                &sample(),
                &PivotSpec::new(vec![9], 3, PivotAgg::Sum)
            ),
            Err(PivotError::FieldOutOfRange { .. })
        ));
        assert_eq!(
            build_pivot(
                &headers(),
                &sample(),
                &PivotSpec::new(vec![0, 0], 3, PivotAgg::Sum)
            ),
            Err(PivotError::DuplicateRowField(0))
        );
        let mut spec = PivotSpec::new(vec![0], 3, PivotAgg::Sum);
        spec.col_field = Some(0);
        assert_eq!(
            build_pivot(&headers(), &sample(), &spec),
            Err(PivotError::ColFieldAlsoRowField(0))
        );
        let mut spec = PivotSpec::new(vec![0], 3, PivotAgg::Sum);
        spec.top_n = Some(0);
        assert_eq!(
            build_pivot(&headers(), &sample(), &spec),
            Err(PivotError::TopNZero)
        );
    }

    #[test]
    fn numeric_keys_sort_by_value() {
        let rows = vec![
            row("10", "W", "Q1", 1.0),
            row("2", "W", "Q1", 1.0),
            row("1", "W", "Q1", 1.0),
        ];
        let table = build_pivot(
            &headers(),
            &rows,
            &PivotSpec::new(vec![0], 3, PivotAgg::Sum),
        )
        .unwrap();
        let keys: Vec<&str> = table.rows.iter().map(|r| r.key[0].as_str()).collect();
        assert_eq!(keys, vec!["1", "2", "10"]);
    }

    #[test]
    fn pivot_from_sheet_uses_evaluated_formulas() {
        let mut sheet = Sheet::new("Data");
        for (col, name) in ["Region", "Sales"].iter().enumerate() {
            sheet.set(CellAddr::new(col as u32, 0), *name);
        }
        sheet.set(CellAddr::new(0, 1), "East");
        sheet.set(CellAddr::new(1, 1), "40");
        sheet.set(CellAddr::new(0, 2), "East");
        sheet.set(CellAddr::new(1, 2), "=B2+2");
        sheet.set(CellAddr::new(0, 3), "West");
        sheet.set(CellAddr::new(1, 3), "8");
        let spec = PivotSpec::new(vec![0], 1, PivotAgg::Sum);
        let table = pivot_from_sheet(&sheet, 0, 0, 1, 3, &spec).unwrap();
        assert_eq!(table.rows[0].cells, vec![Some(82.0)]);
        assert_eq!(table.value_field_name, "Sales");
    }

    #[test]
    fn empty_data_and_csv_quoting() {
        let table =
            build_pivot(&headers(), &[], &PivotSpec::new(vec![0], 3, PivotAgg::Sum)).unwrap();
        assert!(table.rows.is_empty());
        assert_eq!(table.grand_total, None);
        let rows = vec![row("East, North", "W", "Q1", 3.0)];
        let table = build_pivot(
            &headers(),
            &rows,
            &PivotSpec::new(vec![0], 3, PivotAgg::Sum),
        )
        .unwrap();
        assert!(table.to_csv().contains("\"East, North\",3"));
        assert!(table.summary().contains("Sum of Sales"));
    }

    #[test]
    fn agg_parse_roundtrip() {
        for agg in [
            PivotAgg::Sum,
            PivotAgg::Count,
            PivotAgg::Average,
            PivotAgg::Median,
            PivotAgg::StdDev,
            PivotAgg::DistinctCount,
        ] {
            assert_eq!(
                PivotAgg::parse(&agg.label().to_ascii_lowercase()),
                Some(agg)
            );
        }
        assert_eq!(PivotAgg::parse("banana"), None);
    }
}
