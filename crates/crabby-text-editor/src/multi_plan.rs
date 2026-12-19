//! Multi-cursor edit planning (Leap-10): compute a batch of
//! simultaneous edits *without applying them*, so the UI (or
//! the agent facade) can preview, validate and only then
//! commit as one undo step.
//!
//! [`crate::multicursor`] owns the live selection set and
//! applies edits directly. What it cannot do is answer
//! "what would this do?" for the batch operations editors
//! offer on top of many cursors: numbering each selection
//! (`$n`, zero-padded, alphabetic, roman), templating around
//! the selected text with case transforms, incrementing the
//! number at each cursor, surrounding/toggling delimiters,
//! aligning carets into a column, and case-converting every
//! selection. Each planner here returns an [`EditPlan`]:
//! sorted, non-overlapping replacement edits plus the errors
//! that stopped individual selections, never a half-applied
//! document.
//!
//! Invariants a plan guarantees (checked by
//! [`validate_plan`] and re-checked in [`apply_plan`]):
//! edits are sorted by start, non-overlapping, inside the
//! text, and on char boundaries. Applying a plan also maps
//! old offsets to new ones ([`map_offset`]) so cursors and
//! bookmarks can survive the batch.
//!
//! Hostile-input rules: selection count, template size and
//! total replacement size are capped; overlapping or
//! out-of-bounds selections are reported per selection
//! instead of panicking or silently merging; unknown
//! template placeholders are errors, not literal output.

/// Most selections one plan considers.
pub const MAX_PLAN_SELECTIONS: usize = 1_024;
/// Most bytes in one template.
pub const MAX_TEMPLATE_BYTES: usize = 16 * 1024;
/// Most total replacement bytes one plan produces.
pub const MAX_PLAN_BYTES: usize = 1024 * 1024;

/// One replacement: `text[start..end]` becomes `replacement`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanEdit {
    pub start: usize,
    pub end: usize,
    pub replacement: String,
    /// Index of the selection that produced this edit.
    pub selection: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanError {
    /// Selection index, or `usize::MAX` for plan-wide errors.
    pub selection: usize,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditPlan {
    pub edits: Vec<PlanEdit>,
    pub errors: Vec<PlanError>,
}

impl EditPlan {
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }
    /// Net byte change applying the plan would cause.
    pub fn net_delta(&self) -> i64 {
        self.edits
            .iter()
            .map(|e| e.replacement.len() as i64 - (e.end - e.start) as i64)
            .sum()
    }
}

/// Normalise caller selections: sort by start, then report
/// (and drop) any that overlap an earlier kept selection or
/// fall outside the text / off char boundaries. Returns the
/// kept `(original_index, start, end)` triples in document
/// order — numbering follows document order, not the order
/// cursors happened to be added.
fn prepare(
    text: &str,
    selections: &[(usize, usize)],
) -> (Vec<(usize, usize, usize)>, Vec<PlanError>) {
    let mut errors: Vec<PlanError> = Vec::new();
    if selections.len() > MAX_PLAN_SELECTIONS {
        errors.push(PlanError {
            selection: usize::MAX,
            message: format!("too many selections (cap {MAX_PLAN_SELECTIONS})"),
        });
        return (Vec::new(), errors);
    }
    let mut sorted: Vec<(usize, usize, usize)> = selections
        .iter()
        .enumerate()
        .map(|(i, &(a, b))| (i, a.min(b), a.max(b)))
        .collect();
    sorted.sort_by_key(|&(_, start, end)| (start, end));
    let mut kept: Vec<(usize, usize, usize)> = Vec::new();
    for (idx, start, end) in sorted {
        if end > text.len() {
            errors.push(PlanError {
                selection: idx,
                message: format!("selection {start}..{end} is outside the text"),
            });
            continue;
        }
        if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            errors.push(PlanError {
                selection: idx,
                message: "selection is not on a char boundary".to_string(),
            });
            continue;
        }
        if let Some(&(_, _, prev_end)) = kept.last() {
            // Touching selections are fine (adjacent edits);
            // only true overlap is refused. Two carets at the
            // same offset would both insert there in an
            // undefined order, so that counts as overlap.
            if start < prev_end
                || (start == prev_end && start == end && {
                    let (_, ps, pe) = kept[kept.len() - 1];
                    ps == pe && ps == start
                })
            {
                errors.push(PlanError {
                    selection: idx,
                    message: "selection overlaps an earlier selection".to_string(),
                });
                continue;
            }
        }
        kept.push((idx, start, end));
    }
    (kept, errors)
}

fn finish(edits: Vec<PlanEdit>, mut errors: Vec<PlanError>) -> EditPlan {
    let total: usize = edits.iter().map(|e| e.replacement.len()).sum();
    if total > MAX_PLAN_BYTES {
        errors.push(PlanError {
            selection: usize::MAX,
            message: format!("plan replacements exceed {MAX_PLAN_BYTES} bytes"),
        });
        return EditPlan {
            edits: Vec::new(),
            errors,
        };
    }
    EditPlan { edits, errors }
}

/// Check a plan against a text: sorted, non-overlapping, in
/// bounds, char boundaries. Returns every violation found.
pub fn validate_plan(text: &str, plan: &EditPlan) -> Vec<PlanError> {
    let mut errors = Vec::new();
    let mut prev_end: Option<usize> = None;
    for edit in &plan.edits {
        if edit.start > edit.end || edit.end > text.len() {
            errors.push(PlanError {
                selection: edit.selection,
                message: format!("edit {}..{} is outside the text", edit.start, edit.end),
            });
            continue;
        }
        if !text.is_char_boundary(edit.start) || !text.is_char_boundary(edit.end) {
            errors.push(PlanError {
                selection: edit.selection,
                message: "edit is not on a char boundary".to_string(),
            });
        }
        if let Some(prev) = prev_end {
            if edit.start < prev {
                errors.push(PlanError {
                    selection: edit.selection,
                    message: "edits overlap or are out of order".to_string(),
                });
            }
        }
        prev_end = Some(edit.end);
    }
    errors
}

/// Apply a valid plan, producing the new text. Refuses
/// (whole, no partial result) when the plan carries errors
/// or fails validation against this text.
pub fn apply_plan(text: &str, plan: &EditPlan) -> Result<String, String> {
    if !plan.errors.is_empty() {
        return Err(format!(
            "plan has {} error(s); first: {}",
            plan.errors.len(),
            plan.errors[0].message
        ));
    }
    let violations = validate_plan(text, plan);
    if let Some(first) = violations.first() {
        return Err(first.message.clone());
    }
    let mut out = String::with_capacity((text.len() as i64 + plan.net_delta()).max(0) as usize);
    let mut pos = 0usize;
    for edit in &plan.edits {
        out.push_str(&text[pos..edit.start]);
        out.push_str(&edit.replacement);
        pos = edit.end;
    }
    out.push_str(&text[pos..]);
    Ok(out)
}

/// Where an old byte offset lands after applying `plan`.
/// Offsets inside a replaced range land at the end of the
/// replacement (`bias_after = true`) or its start; offsets
/// elsewhere shift by the net delta of edits before them.
pub fn map_offset(plan: &EditPlan, offset: usize, bias_after: bool) -> usize {
    let mut shift: i64 = 0;
    for edit in &plan.edits {
        if offset < edit.start {
            break;
        }
        if offset < edit.end || (offset == edit.start && edit.start == edit.end) {
            let base = (edit.start as i64 + shift).max(0) as usize;
            return if bias_after {
                base + edit.replacement.len()
            } else {
                base
            };
        }
        shift += edit.replacement.len() as i64 - (edit.end - edit.start) as i64;
    }
    (offset as i64 + shift).max(0) as usize
}

/// Alphabetic sequence label: 0->a, 25->z, 26->aa (bijective
/// base-26, like spreadsheet columns but lowercase).
pub fn alpha_label(mut n: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push((b'a' + (n % 26) as u8) as char);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    out.iter().rev().collect()
}

/// Roman numeral for 1..=3999; `None` outside that range.
pub fn roman_label(n: usize) -> Option<String> {
    if n == 0 || n > 3999 {
        return None;
    }
    const TABLE: &[(usize, &str)] = &[
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut n = n;
    let mut out = String::new();
    for &(value, glyph) in TABLE {
        while n >= value {
            out.push_str(glyph);
            n -= value;
        }
    }
    Some(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TemplateOptions {
    /// Value `$n` starts at for the first selection.
    pub start: i64,
    /// Increment per selection.
    pub step: i64,
}

impl Default for TemplateOptions {
    fn default() -> Self {
        Self { start: 1, step: 1 }
    }
}

/// Expand one template for one selection. Placeholders:
/// - `$n` sequence number (options.start + index*step),
///   `$i` zero-based index, `${n:03}` zero-padded width,
/// - `${alpha}` / `${ALPHA}` alphabetic label,
///   `${roman}` / `${ROMAN}` roman numeral,
/// - `${selected}` the selected text, `${upper}`,
///   `${lower}`, `${title}` its case transforms,
///   `${len}` its char count,
/// - `$$` a literal dollar sign.
/// Anything else after `$` is an error.
fn expand_template(
    template: &str,
    index: usize,
    selected: &str,
    options: &TemplateOptions,
) -> Result<String, String> {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    let number = options
        .start
        .checked_add(
            (index as i64)
                .checked_mul(options.step)
                .ok_or("sequence overflow")?,
        )
        .ok_or("sequence overflow")?;
    while i < chars.len() {
        let c = chars[i];
        if c != '$' {
            out.push(c);
            i += 1;
            continue;
        }
        match chars.get(i + 1) {
            Some('$') => {
                out.push('$');
                i += 2;
            }
            Some('n') => {
                out.push_str(&number.to_string());
                i += 2;
            }
            Some('i') => {
                out.push_str(&index.to_string());
                i += 2;
            }
            Some('{') => {
                let close = chars[i + 2..]
                    .iter()
                    .position(|&c| c == '}')
                    .map(|rel| i + 2 + rel)
                    .ok_or("unclosed ${ in template")?;
                let name: String = chars[i + 2..close].iter().collect();
                let value = match name.as_str() {
                    "selected" => selected.to_string(),
                    "upper" => selected.to_uppercase(),
                    "lower" => selected.to_lowercase(),
                    "title" => title_case(selected),
                    "len" => selected.chars().count().to_string(),
                    "alpha" => alpha_label(index),
                    "ALPHA" => alpha_label(index).to_uppercase(),
                    "roman" => roman_label(index + 1).ok_or("roman label out of range")?,
                    "ROMAN" => roman_label(index + 1)
                        .ok_or("roman label out of range")?
                        .to_uppercase(),
                    "n" => number.to_string(),
                    "i" => index.to_string(),
                    _ => {
                        // ${n:03} / ${i:04} zero-padded forms.
                        if let Some((kind, width)) = name.split_once(':') {
                            let width: usize = width
                                .parse()
                                .map_err(|_| format!("bad placeholder ${{{name}}}"))?;
                            if width > 32 {
                                return Err("placeholder width too large".to_string());
                            }
                            match kind {
                                "n" => format!("{number:0width$}"),
                                "i" => format!("{index:0width$}"),
                                _ => return Err(format!("unknown placeholder ${{{name}}}")),
                            }
                        } else {
                            return Err(format!("unknown placeholder ${{{name}}}"));
                        }
                    }
                };
                out.push_str(&value);
                i = close + 1;
            }
            _ => return Err("dangling $ in template (use $$ for a literal)".to_string()),
        }
    }
    Ok(out)
}

/// Plan replacing each selection with `template` expanded
/// for that selection (numbering in document order).
pub fn plan_template(
    text: &str,
    selections: &[(usize, usize)],
    template: &str,
    options: &TemplateOptions,
) -> EditPlan {
    if template.len() > MAX_TEMPLATE_BYTES {
        return EditPlan {
            edits: Vec::new(),
            errors: vec![PlanError {
                selection: usize::MAX,
                message: format!("template exceeds {MAX_TEMPLATE_BYTES} bytes"),
            }],
        };
    }
    let (kept, mut errors) = prepare(text, selections);
    let mut edits = Vec::new();
    for (index, (sel, start, end)) in kept.into_iter().enumerate() {
        match expand_template(template, index, &text[start..end], options) {
            Ok(replacement) => edits.push(PlanEdit {
                start,
                end,
                replacement,
                selection: sel,
            }),
            Err(message) => errors.push(PlanError {
                selection: sel,
                message,
            }),
        }
    }
    finish(edits, errors)
}

/// Plan incrementing (by `delta`, may be negative) the first
/// integer in each selection; a caret selection expands to
/// the number it touches. Zero-padding and `0x` hex form are
/// preserved. Selections without a number are errors.
pub fn plan_increment(text: &str, selections: &[(usize, usize)], delta: i64) -> EditPlan {
    let (kept, mut errors) = prepare(text, selections);
    let mut edits = Vec::new();
    for (sel, start, end) in kept {
        match increment_one(text, start, end, delta) {
            Ok((s, e, replacement)) => edits.push(PlanEdit {
                start: s,
                end: e,
                replacement,
                selection: sel,
            }),
            Err(message) => errors.push(PlanError {
                selection: sel,
                message,
            }),
        }
    }
    // Expanded caret ranges could in principle collide with a
    // neighbouring edit; surface that through validation
    // instead of producing an unapplicable plan silently.
    let plan = finish(edits, errors);
    let violations = validate_plan(text, &plan);
    if violations.is_empty() {
        plan
    } else {
        let mut errors = plan.errors;
        errors.extend(violations);
        EditPlan {
            edits: Vec::new(),
            errors,
        }
    }
}

fn increment_one(
    text: &str,
    start: usize,
    end: usize,
    delta: i64,
) -> Result<(usize, usize, String), String> {
    let bytes = text.as_bytes();
    // Find the number: inside the selection if it has one,
    // else expand around a caret.
    let (mut s, mut e) = if start == end {
        let mut s = start;
        while s > 0 && (bytes[s - 1].is_ascii_alphanumeric()) {
            s -= 1;
        }
        let mut e = end;
        while e < bytes.len() && bytes[e].is_ascii_alphanumeric() {
            e += 1;
        }
        (s, e)
    } else {
        (start, end)
    };
    // Trim to the first digit run (with optional 0x / sign)
    // inside [s, e).
    let mut i = s;
    while i < e && !bytes[i].is_ascii_digit() && bytes[i] != b'-' {
        i += 1;
    }
    if i >= e {
        return Err("selection contains no number".to_string());
    }
    s = i;
    let negative = bytes[s] == b'-';
    if negative {
        if s + 1 >= e || !bytes[s + 1].is_ascii_digit() {
            return Err("selection contains no number".to_string());
        }
    }
    let digits_start = if negative { s + 1 } else { s };
    let hex = digits_start + 1 < e
        && bytes[digits_start] == b'0'
        && (bytes[digits_start + 1] == b'x' || bytes[digits_start + 1] == b'X');
    let mut j = if hex { digits_start + 2 } else { digits_start };
    let body_start = j;
    while j < e
        && if hex {
            bytes[j].is_ascii_hexdigit()
        } else {
            bytes[j].is_ascii_digit()
        }
    {
        j += 1;
    }
    if j == body_start {
        return Err("selection contains no number".to_string());
    }
    e = j;
    let body = &text[body_start..e];
    let width = body.len();
    let value = i64::from_str_radix(body, if hex { 16 } else { 10 })
        .map_err(|_| "number is too large".to_string())?;
    let value = if negative { -value } else { value };
    let next = value
        .checked_add(delta)
        .ok_or("increment overflows".to_string())?;
    let replacement = if hex {
        let prefix = &text[s..body_start]; // keeps sign + 0x case
        if next < 0 {
            format!("-0x{:0width$x}", next.unsigned_abs(), width = width)
        } else {
            format!("{prefix}{next:0width$x}", width = width)
        }
    } else if next < 0 {
        format!("-{:0width$}", next.unsigned_abs(), width = width)
    } else {
        format!("{next:0width$}", width = width)
    };
    Ok((s, e, replacement))
}

/// Plan surrounding each selection with `open`/`close`, or
/// removing them when the selection is already surrounded
/// (toggle, per selection). A caret gets the pair inserted
/// around it.
pub fn plan_surround(
    text: &str,
    selections: &[(usize, usize)],
    open: &str,
    close: &str,
) -> EditPlan {
    if open.is_empty() || close.is_empty() || open.len() > 64 || close.len() > 64 {
        return EditPlan {
            edits: Vec::new(),
            errors: vec![PlanError {
                selection: usize::MAX,
                message: "surround delimiters must be 1..=64 bytes".to_string(),
            }],
        };
    }
    let (kept, errors) = prepare(text, selections);
    let mut edits = Vec::new();
    for (sel, start, end) in kept {
        let before_ok = start >= open.len()
            && text.is_char_boundary(start - open.len())
            && &text[start - open.len()..start] == open;
        let after_ok = end + close.len() <= text.len()
            && text.is_char_boundary(end + close.len())
            && &text[end..end + close.len()] == close;
        if before_ok && after_ok && start < end {
            // Unwrap: one edit spanning delimiters+selection.
            edits.push(PlanEdit {
                start: start - open.len(),
                end: end + close.len(),
                replacement: text[start..end].to_string(),
                selection: sel,
            });
        } else {
            edits.push(PlanEdit {
                start,
                end,
                replacement: format!("{open}{}{close}", &text[start..end]),
                selection: sel,
            });
        }
    }
    let plan = finish(edits, errors);
    // Unwrap edits reach outside their selection and could
    // collide with a neighbour; validate and report.
    let violations = validate_plan(text, &plan);
    if violations.is_empty() {
        plan
    } else {
        let mut errors = plan.errors;
        errors.extend(violations);
        EditPlan {
            edits: Vec::new(),
            errors,
        }
    }
}

/// Plan padding spaces before each caret so all carets share
/// the widest caret column (char columns within their
/// lines). Non-caret selections and carets sharing a line
/// with an earlier caret are errors. Carets already at the
/// target column produce no edit.
pub fn plan_align_carets(text: &str, selections: &[(usize, usize)]) -> EditPlan {
    let (kept, mut errors) = prepare(text, selections);
    let mut carets: Vec<(usize, usize, usize)> = Vec::new(); // (sel, offset, column)
    let mut seen_lines: Vec<usize> = Vec::new();
    for (sel, start, end) in kept {
        if start != end {
            errors.push(PlanError {
                selection: sel,
                message: "align needs carets, not selections".to_string(),
            });
            continue;
        }
        let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
        if seen_lines.contains(&line_start) {
            errors.push(PlanError {
                selection: sel,
                message: "two carets share a line".to_string(),
            });
            continue;
        }
        seen_lines.push(line_start);
        let column = text[line_start..start].chars().count();
        carets.push((sel, start, column));
    }
    let target = carets.iter().map(|&(_, _, c)| c).max().unwrap_or(0);
    let edits = carets
        .into_iter()
        .filter(|&(_, _, column)| column < target)
        .map(|(sel, offset, column)| PlanEdit {
            start: offset,
            end: offset,
            replacement: " ".repeat(target - column),
            selection: sel,
        })
        .collect();
    finish(edits, errors)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseTransform {
    Upper,
    Lower,
    Title,
    Sentence,
    Snake,
    Kebab,
    Camel,
    Pascal,
}

fn title_case(s: &str) -> String {
    let mut out = String::new();
    let mut word_start = true;
    for c in s.chars() {
        if c.is_alphanumeric() {
            if word_start {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            word_start = false;
        } else {
            out.push(c);
            word_start = true;
        }
    }
    out
}

/// Split an identifier/phrase into words: on non-alphanumerics
/// and on lower->upper humps (`fooBar` -> foo, Bar).
fn split_words(s: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in s.chars() {
        if c.is_alphanumeric() {
            if c.is_uppercase() && prev_lower && !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            prev_lower = c.is_lowercase() || c.is_ascii_digit();
            cur.push(c);
        } else {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

pub fn transform_case(s: &str, transform: CaseTransform) -> String {
    match transform {
        CaseTransform::Upper => s.to_uppercase(),
        CaseTransform::Lower => s.to_lowercase(),
        CaseTransform::Title => title_case(s),
        CaseTransform::Sentence => {
            let lower = s.to_lowercase();
            let mut chars = lower.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        }
        CaseTransform::Snake => split_words(s)
            .iter()
            .map(|w| w.to_lowercase())
            .collect::<Vec<_>>()
            .join("_"),
        CaseTransform::Kebab => split_words(s)
            .iter()
            .map(|w| w.to_lowercase())
            .collect::<Vec<_>>()
            .join("-"),
        CaseTransform::Camel => {
            let words = split_words(s);
            let mut out = String::new();
            for (i, w) in words.iter().enumerate() {
                if i == 0 {
                    out.push_str(&w.to_lowercase());
                } else {
                    out.push_str(&title_case(&w.to_lowercase()));
                }
            }
            out
        }
        CaseTransform::Pascal => split_words(s)
            .iter()
            .map(|w| title_case(&w.to_lowercase()))
            .collect(),
    }
}

/// Plan case-converting every selection.
pub fn plan_case(text: &str, selections: &[(usize, usize)], transform: CaseTransform) -> EditPlan {
    let (kept, errors) = prepare(text, selections);
    let edits = kept
        .into_iter()
        .map(|(sel, start, end)| PlanEdit {
            start,
            end,
            replacement: transform_case(&text[start..end], transform),
            selection: sel,
        })
        .collect();
    finish(edits, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_numbering_in_document_order() {
        let text = "a b c";
        // Selections given out of order; numbering follows the
        // document, and edits come back sorted.
        let plan = plan_template(
            text,
            &[(4, 5), (0, 1), (2, 3)],
            "$n. ${selected}",
            &TemplateOptions::default(),
        );
        assert!(plan.is_valid(), "{:?}", plan.errors);
        assert_eq!(apply_plan(text, &plan).unwrap(), "1. a 2. b 3. c");
    }

    #[test]
    fn template_placeholders() {
        let text = "foo bar";
        let plan = plan_template(
            text,
            &[(0, 3), (4, 7)],
            "${n:03}-${alpha}-${roman}-${upper}-${len}-$$",
            &TemplateOptions::default(),
        );
        assert_eq!(
            apply_plan(text, &plan).unwrap(),
            "001-a-i-FOO-3-$ 002-b-ii-BAR-3-$"
        );
        let opts = TemplateOptions {
            start: 10,
            step: -3,
        };
        let plan = plan_template(text, &[(0, 3), (4, 7)], "$n", &opts);
        assert_eq!(apply_plan(text, &plan).unwrap(), "10 7");
    }

    #[test]
    fn template_errors_are_reported_not_literal() {
        let plan = plan_template("x", &[(0, 1)], "${bogus}", &TemplateOptions::default());
        assert!(!plan.is_valid());
        assert!(apply_plan("x", &plan).is_err());
        let plan = plan_template("x", &[(0, 1)], "cost $", &TemplateOptions::default());
        assert!(!plan.is_valid());
    }

    #[test]
    fn overlapping_and_invalid_selections_refused() {
        let text = "héllo";
        let plan = plan_template(text, &[(0, 3), (2, 4)], "x", &TemplateOptions::default());
        assert!(!plan.is_valid());
        // Byte 2 is inside 'é'.
        let plan = plan_template(text, &[(2, 3)], "x", &TemplateOptions::default());
        assert!(!plan.is_valid());
        let plan = plan_template(text, &[(0, 99)], "x", &TemplateOptions::default());
        assert!(!plan.is_valid());
        // Duplicate carets are ambiguous.
        let plan = plan_template(text, &[(1, 1), (1, 1)], "x", &TemplateOptions::default());
        assert!(!plan.is_valid());
    }

    #[test]
    fn increment_preserves_padding_hex_and_sign() {
        let text = "a=007 b=0x1f c=-3 d=99";
        let sels = vec![(2, 5), (8, 12), (15, 17), (20, 22)];
        let plan = plan_increment(text, &sels, 1);
        assert!(plan.is_valid(), "{:?}", plan.errors);
        assert_eq!(apply_plan(text, &plan).unwrap(), "a=008 b=0x20 c=-2 d=100");
        // Caret inside a number expands to it.
        let plan = plan_increment(text, &[(3, 3)], 10);
        assert_eq!(apply_plan(text, &plan).unwrap(), "a=017 b=0x1f c=-3 d=99");
        let plan = plan_increment("no digits", &[(0, 2)], 1);
        assert!(!plan.is_valid());
    }

    #[test]
    fn surround_toggles_per_selection() {
        let text = "say (hi) and bye";
        // "hi" is already parenthesised; "bye" is not.
        let plan = plan_surround(text, &[(5, 7), (13, 16)], "(", ")");
        assert!(plan.is_valid(), "{:?}", plan.errors);
        assert_eq!(apply_plan(text, &plan).unwrap(), "say hi and (bye)");
        let plan = plan_surround("x", &[(1, 1)], "[", "]");
        assert_eq!(apply_plan("x", &plan).unwrap(), "x[]");
    }

    #[test]
    fn align_carets_pads_to_widest_column() {
        let text = "a = 1\nlonger = 2\n";
        // Carets just before each '='.
        let plan = plan_align_carets(text, &[(2, 2), (13, 13)]);
        assert!(plan.is_valid(), "{:?}", plan.errors);
        assert_eq!(apply_plan(text, &plan).unwrap(), "a      = 1\nlonger = 2\n");
        let plan = plan_align_carets(text, &[(0, 1)]);
        assert!(!plan.is_valid(), "selection is not a caret");
    }

    #[test]
    fn case_transforms() {
        assert_eq!(
            transform_case("fooBar baz", CaseTransform::Snake),
            "foo_bar_baz"
        );
        assert_eq!(transform_case("foo_bar", CaseTransform::Camel), "fooBar");
        assert_eq!(transform_case("foo-bar", CaseTransform::Pascal), "FooBar");
        assert_eq!(transform_case("fooBar", CaseTransform::Kebab), "foo-bar");
        assert_eq!(
            transform_case("hELLO wORLD", CaseTransform::Title),
            "Hello World"
        );
        assert_eq!(transform_case("hELLO", CaseTransform::Sentence), "Hello");
        let plan = plan_case("aa bb", &[(0, 2), (3, 5)], CaseTransform::Upper);
        assert_eq!(apply_plan("aa bb", &plan).unwrap(), "AA BB");
    }

    #[test]
    fn labels_alpha_and_roman() {
        assert_eq!(alpha_label(0), "a");
        assert_eq!(alpha_label(25), "z");
        assert_eq!(alpha_label(26), "aa");
        assert_eq!(alpha_label(27), "ab");
        assert_eq!(roman_label(4).unwrap(), "iv");
        assert_eq!(roman_label(2026).unwrap(), "mmxxvi");
        assert_eq!(roman_label(0), None);
        assert_eq!(roman_label(4000), None);
    }

    #[test]
    fn map_offset_tracks_edits() {
        let text = "a b c";
        let plan = plan_template(text, &[(0, 1), (4, 5)], "long", &TemplateOptions::default());
        // Offset 2 (the space after a) shifts by +3.
        assert_eq!(map_offset(&plan, 2, true), 5);
        // Inside first replacement: start or end by bias.
        assert_eq!(map_offset(&plan, 0, false), 0);
        assert_eq!(map_offset(&plan, 0, true), 4);
        // End of text shifts by both deltas.
        assert_eq!(map_offset(&plan, 5, true), 11);
    }

    #[test]
    fn validate_plan_catches_hand_built_bad_plans() {
        let plan = EditPlan {
            edits: vec![
                PlanEdit {
                    start: 2,
                    end: 4,
                    replacement: "x".into(),
                    selection: 0,
                },
                PlanEdit {
                    start: 3,
                    end: 5,
                    replacement: "y".into(),
                    selection: 1,
                },
            ],
            errors: Vec::new(),
        };
        assert!(!validate_plan("abcdef", &plan).is_empty());
        assert!(apply_plan("abcdef", &plan).is_err());
    }

    #[test]
    fn selection_cap_enforced() {
        let sels: Vec<(usize, usize)> = (0..MAX_PLAN_SELECTIONS + 1).map(|i| (i, i)).collect();
        let text = "x".repeat(MAX_PLAN_SELECTIONS + 2);
        let plan = plan_template(&text, &sels, "y", &TemplateOptions::default());
        assert!(!plan.is_valid());
    }
}
