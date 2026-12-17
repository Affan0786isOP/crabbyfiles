//! AcroForm fields: parse, inspect, fill (validated), and export /
//! import values as XFDF and FDF.
//!
//! Field dictionaries resolve through [`crate::scan`]'s object
//! map, so fields inside FlateDecode object streams behind an
//! xref stream parse exactly like uncompressed ones. Encrypted
//! files are decrypted by the document layer before form
//! parsing (see [`crate::decrypt`]); scanned directly, an
//! encrypted or structurally corrupt file surfaces the scan
//! error rather than a fake empty form.
//! XFA forms are detected (`/XFA`) and reported, not filled.
//! Writing filled values back into the PDF bytes is a later slice
//! (it needs appearance-stream regeneration to look right in other
//! readers); XFDF/FDF export is the interoperable hand-off today,
//! and the in-memory fill model validates exactly what would be
//! written.

use std::collections::BTreeMap;
use std::fmt;

use crate::annotations::PageRect;
use crate::scan::{decode_pdf_string, object_set, scan};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormError(pub String);
impl fmt::Display for FormError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PDF form: {}", self.0)
    }
}
impl std::error::Error for FormError {}
type Result<T> = std::result::Result<T, FormError>;
fn err<T>(m: impl Into<String>) -> Result<T> {
    Err(FormError(m.into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    /// Checkbox or radio group (`/Btn` without pushbutton flag).
    Button,
    PushButton,
    Choice,
    Signature,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FieldValue {
    Text(String),
    /// Button on-state name, `None` = off (`/Off`).
    Button(Option<String>),
    Choice(Vec<String>),
    /// Signature present (contents are not interpreted).
    Signed(bool),
    Empty,
}

impl FieldValue {
    pub fn as_text(&self) -> String {
        match self {
            FieldValue::Text(t) => t.clone(),
            FieldValue::Button(Some(state)) => state.clone(),
            FieldValue::Button(None) => "Off".into(),
            FieldValue::Choice(v) => v.join(", "),
            FieldValue::Signed(true) => "(signed)".into(),
            FieldValue::Signed(false) | FieldValue::Empty => String::new(),
        }
    }
    pub fn is_empty(&self) -> bool {
        match self {
            FieldValue::Empty | FieldValue::Signed(false) | FieldValue::Button(None) => true,
            FieldValue::Text(t) => t.is_empty(),
            FieldValue::Choice(v) => v.is_empty(),
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormField {
    /// Fully qualified name (`parent.child`).
    pub name: String,
    pub kind: FieldKind,
    pub value: FieldValue,
    pub default_value: Option<FieldValue>,
    /// Tooltip / alternate name (`/TU`) for accessibility labels.
    pub tooltip: Option<String>,
    pub read_only: bool,
    pub required: bool,
    pub multiline: bool,
    pub password: bool,
    pub comb: bool,
    pub max_len: Option<usize>,
    /// Choice options (`/Opt` display values).
    pub options: Vec<String>,
    /// Editable combo box: free text allowed beyond `options`.
    pub editable_choice: bool,
    pub radio: bool,
    /// Widget rectangles with zero-based page, when resolvable.
    pub widgets: Vec<(usize, PageRect)>,
}

impl FormField {
    /// Label for a form-filling UI: tooltip wins, else the last
    /// name component humanised.
    pub fn label(&self) -> String {
        if let Some(t) = &self.tooltip {
            if !t.trim().is_empty() {
                return t.clone();
            }
        }
        self.name
            .rsplit('.')
            .next()
            .unwrap_or(&self.name)
            .replace(['_', '-'], " ")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Form {
    pub fields: Vec<FormField>,
    /// Document carries an XFA form (detected, not filled).
    pub has_xfa: bool,
    /// `/NeedAppearances` set: readers must regenerate appearances.
    pub need_appearances: bool,
}

impl Form {
    pub fn field(&self, name: &str) -> Option<&FormField> {
        self.fields.iter().find(|f| f.name == name)
    }
    pub fn field_mut(&mut self, name: &str) -> Option<&mut FormField> {
        self.fields.iter_mut().find(|f| f.name == name)
    }

    /// Required fields still empty — the "cannot submit yet" list.
    pub fn missing_required(&self) -> Vec<&str> {
        self.fields
            .iter()
            .filter(|f| f.required && f.value.is_empty())
            .map(|f| f.name.as_str())
            .collect()
    }

    /// Fill one field by name with validation. Text fields take
    /// the string as-is (multiline/max-length checked); buttons
    /// take an on-state name or `Off`/empty; choice fields take
    /// one option (or several, comma-separated for multi-select
    /// lists is *not* split — use [`Form::set_choice`]).
    pub fn set_value(&mut self, name: &str, value: &str) -> Result<()> {
        let field = self
            .field_mut(name)
            .ok_or_else(|| FormError(format!("no field named {name:?}")))?;
        if field.read_only {
            return err(format!("field {name:?} is read-only"));
        }
        match field.kind {
            FieldKind::Text => {
                if !field.multiline && value.contains(['\n', '\r']) {
                    return err(format!("field {name:?} is single-line"));
                }
                if let Some(max) = field.max_len {
                    if value.chars().count() > max {
                        return err(format!("field {name:?} allows at most {max} characters"));
                    }
                }
                field.value = FieldValue::Text(value.to_string());
            }
            FieldKind::Button => {
                field.value = if value.is_empty() || value.eq_ignore_ascii_case("off") {
                    FieldValue::Button(None)
                } else {
                    FieldValue::Button(Some(value.to_string()))
                };
            }
            FieldKind::Choice => {
                if !value.is_empty()
                    && !field.editable_choice
                    && !field.options.iter().any(|o| o == value)
                {
                    return err(format!(
                        "{value:?} is not an option for {name:?} ({})",
                        field.options.join(", ")
                    ));
                }
                field.value = if value.is_empty() {
                    FieldValue::Choice(Vec::new())
                } else {
                    FieldValue::Choice(vec![value.to_string()])
                };
            }
            FieldKind::PushButton => {
                return err(format!("field {name:?} is a push button, not fillable"))
            }
            FieldKind::Signature => {
                return err(format!(
                    "field {name:?} is a signature; sign with crate::sign::sign_pdf and a caller-supplied key, not by filling"
                ))
            }
            FieldKind::Unknown => return err(format!("field {name:?} has an unknown type")),
        }
        Ok(())
    }

    pub fn set_choice(&mut self, name: &str, values: &[&str]) -> Result<()> {
        let field = self
            .field_mut(name)
            .ok_or_else(|| FormError(format!("no field named {name:?}")))?;
        if field.kind != FieldKind::Choice {
            return err(format!("field {name:?} is not a choice field"));
        }
        if field.read_only {
            return err(format!("field {name:?} is read-only"));
        }
        for v in values {
            if !field.editable_choice && !field.options.iter().any(|o| o == v) {
                return err(format!("{v:?} is not an option for {name:?}"));
            }
        }
        field.value = FieldValue::Choice(values.iter().map(|v| v.to_string()).collect());
        Ok(())
    }

    /// Reset every field to its default value (or empty).
    pub fn reset(&mut self) {
        for field in &mut self.fields {
            field.value = field.default_value.clone().unwrap_or(FieldValue::Empty);
        }
    }

    /// XFDF export (the format Acrobat/others import). Only
    /// non-empty values are written.
    pub fn export_xfdf(&self) -> String {
        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xfdf xmlns=\"http://ns.adobe.com/xfdf/\" xml:space=\"preserve\">\n<fields>\n",
        );
        for field in &self.fields {
            if field.value.is_empty() {
                continue;
            }
            out.push_str(&format!("<field name=\"{}\">", xml_escape(&field.name)));
            match &field.value {
                FieldValue::Choice(values) => {
                    for v in values {
                        out.push_str(&format!("<value>{}</value>", xml_escape(v)));
                    }
                }
                other => {
                    out.push_str(&format!("<value>{}</value>", xml_escape(&other.as_text())));
                }
            }
            out.push_str("</field>\n");
        }
        out.push_str("</fields>\n</xfdf>\n");
        out
    }

    /// FDF export (classic Forms Data Format).
    pub fn export_fdf(&self) -> String {
        let mut fields = String::new();
        for field in &self.fields {
            if field.value.is_empty() {
                continue;
            }
            let value = match &field.value {
                FieldValue::Button(Some(state)) => format!("/{state}"),
                FieldValue::Choice(values) if values.len() > 1 => format!(
                    "[{}]",
                    values
                        .iter()
                        .map(|v| pdf_string(v))
                        .collect::<Vec<_>>()
                        .join(" ")
                ),
                other => pdf_string(&other.as_text()),
            };
            fields.push_str(&format!(
                "<< /T {} /V {value} >>\n",
                pdf_string(&field.name)
            ));
        }
        format!(
            "%FDF-1.2\n1 0 obj\n<< /FDF << /Fields [\n{fields}] >> >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n"
        )
    }

    /// Apply XFDF values (from [`Form::export_xfdf`] or another
    /// tool). Returns `(applied, skipped_unknown_or_invalid)`.
    pub fn import_xfdf(&mut self, xfdf: &str) -> (usize, Vec<String>) {
        let mut applied = 0;
        let mut skipped = Vec::new();
        for (name, values) in parse_xfdf_fields(xfdf) {
            let result = if values.len() > 1 {
                let refs: Vec<&str> = values.iter().map(|v| v.as_str()).collect();
                self.set_choice(&name, &refs)
            } else {
                self.set_value(&name, values.first().map(|v| v.as_str()).unwrap_or(""))
            };
            match result {
                Ok(()) => applied += 1,
                Err(_) => skipped.push(name),
            }
        }
        (applied, skipped)
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn parse_xfdf_fields(xfdf: &str) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    let mut rest = xfdf;
    while let Some(at) = rest.find("<field") {
        rest = &rest[at..];
        let Some(name_at) = rest.find("name=\"") else {
            break;
        };
        let after = &rest[name_at + 6..];
        let Some(name_end) = after.find('"') else {
            break;
        };
        let name = xml_unescape(&after[..name_end]);
        let Some(close) = rest.find("</field>") else {
            break;
        };
        let body = &rest[..close];
        let mut values = Vec::new();
        let mut vrest = body;
        while let Some(vat) = vrest.find("<value>") {
            vrest = &vrest[vat + 7..];
            let Some(vend) = vrest.find("</value>") else {
                break;
            };
            values.push(xml_unescape(&vrest[..vend]));
            vrest = &vrest[vend + 8..];
        }
        out.push((name, values));
        rest = &rest[close + 8..];
    }
    out
}

fn pdf_string(s: &str) -> String {
    let mut out = String::from("(");
    for c in s.chars() {
        match c {
            '(' | ')' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\{:03o}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(')');
    out
}

// ------------------------------------------------------------- parsing

/// Value text after `/Key` in a dict (up to the next `/Key` at the
/// same nesting, or `>>`). Deliberately small: field dicts are
/// shallow, and nested dicts only appear in /DA-adjacent keys we
/// do not read.
fn dict_value<'a>(dict: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("/{key}");
    let mut search = 0;
    loop {
        let at = dict[search..].find(&needle)? + search;
        let after = &dict[at + needle.len()..];
        if after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        {
            search = at + needle.len();
            continue;
        }
        // Cut at the next top-level key or dict end, tracking
        // bracket/paren depth so arrays of strings survive.
        let bytes = after.as_bytes();
        let mut depth = 0i32;
        let mut in_string = false;
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' if in_string => i += 1,
                b'(' => {
                    if !in_string {
                        depth += 1;
                    }
                    in_string = true;
                }
                b')' => {
                    in_string = false;
                    depth -= 1;
                }
                b'[' | b'<' if !in_string => depth += 1,
                b']' | b'>' if !in_string => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                b'/' if !in_string
                    && depth == 0
                    && !after[..i].trim().is_empty()
                    && bytes[i - 1].is_ascii_whitespace() =>
                {
                    break
                }
                _ => {}
            }
            i += 1;
        }
        return Some(after[..i].trim());
    }
}

fn parse_refs(value: &str) -> Vec<u32> {
    // Brackets stick to the first/last tokens: "[5 0 R 6 0 R]".
    let tokens: Vec<&str> = value
        .split_whitespace()
        .map(|t| t.trim_matches(['[', ']', '<', '>']))
        .filter(|t| !t.is_empty())
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 2 < tokens.len() + 1 && i + 2 <= tokens.len().saturating_sub(1) {
        if tokens.get(i + 2) == Some(&"R") {
            if let Ok(n) = tokens[i].parse::<u32>() {
                out.push(n);
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    out
}

fn parse_pdf_string(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix('(') {
        // Find the matching close paren honouring escapes/nesting.
        let bytes = rest.as_bytes();
        let mut depth = 1i32;
        let mut i = 0;
        let mut out: Vec<u8> = Vec::new();
        while i < bytes.len() {
            match bytes[i] {
                b'\\' if i + 1 < bytes.len() => {
                    let next = bytes[i + 1];
                    match next {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'(' | b')' | b'\\' => out.push(next),
                        b'0'..=b'7' => {
                            let mut val = (next - b'0') as u32;
                            let mut used = 1;
                            while used < 3
                                && bytes
                                    .get(i + 1 + used)
                                    .is_some_and(|b| (b'0'..=b'7').contains(b))
                            {
                                val = val * 8 + (bytes[i + 1 + used] - b'0') as u32;
                                used += 1;
                            }
                            out.push(val as u8);
                            i += used;
                        }
                        _ => out.push(next),
                    }
                    i += 2;
                }
                b'(' => {
                    depth += 1;
                    out.push(b'(');
                    i += 1;
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(decode_pdf_string(&out));
                    }
                    out.push(b')');
                    i += 1;
                }
                b => {
                    out.push(b);
                    i += 1;
                }
            }
        }
        None
    } else if raw.starts_with('<') && !raw.starts_with("<<") {
        let end = raw.find('>')?;
        let hex: String = raw[1..end]
            .chars()
            .filter(|c| c.is_ascii_hexdigit())
            .collect();
        let mut bytes = Vec::new();
        let mut chars = hex.chars();
        while let (Some(a), Some(b)) = (chars.next(), chars.next()) {
            bytes.push(u8::from_str_radix(&format!("{a}{b}"), 16).ok()?);
        }
        Some(decode_pdf_string(&bytes))
    } else {
        None
    }
}

fn parse_string_array(raw: &str) -> Vec<String> {
    // [(a) (b)] or [[(export) (display)] ...]: display wins.
    let mut out = Vec::new();
    let mut rest = raw.trim();
    if let Some(inner) = rest.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        rest = inner.trim();
    }
    while !rest.is_empty() {
        if rest.starts_with('[') {
            // Pair: take the last string in the pair.
            let Some(end) = rest.find(']') else { break };
            let pair = &rest[1..end];
            let strings = parse_string_array(pair);
            if let Some(last) = strings.last() {
                out.push(last.clone());
            }
            rest = rest[end + 1..].trim_start();
        } else if rest.starts_with('(') || rest.starts_with('<') {
            // Consume one string token.
            let mut depth = 0i32;
            let mut end = 0;
            for (i, c) in rest.char_indices() {
                match c {
                    '(' | '<' => depth += 1,
                    ')' | '>' => {
                        depth -= 1;
                        if depth == 0 {
                            end = i + c.len_utf8();
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if end == 0 {
                break;
            }
            if let Some(s) = parse_pdf_string(&rest[..end]) {
                out.push(s);
            }
            rest = rest[end..].trim_start();
        } else {
            // Skip unknown token.
            let skip = rest.find(char::is_whitespace).unwrap_or(rest.len());
            rest = rest[skip..].trim_start();
        }
    }
    out
}

fn parse_value(raw: &str, kind: FieldKind) -> FieldValue {
    let raw = raw.trim();
    match kind {
        FieldKind::Button | FieldKind::PushButton => {
            if let Some(name) = raw.strip_prefix('/') {
                let name = name.split_whitespace().next().unwrap_or("");
                if name.eq_ignore_ascii_case("off") || name.is_empty() {
                    FieldValue::Button(None)
                } else {
                    FieldValue::Button(Some(name.to_string()))
                }
            } else {
                FieldValue::Empty
            }
        }
        FieldKind::Choice => {
            if raw.starts_with('[') {
                FieldValue::Choice(parse_string_array(raw))
            } else if let Some(s) = parse_pdf_string(raw) {
                FieldValue::Choice(vec![s])
            } else {
                FieldValue::Empty
            }
        }
        FieldKind::Signature => FieldValue::Signed(raw.contains("<<") || raw.contains(" R")),
        _ => match parse_pdf_string(raw) {
            Some(s) => FieldValue::Text(s),
            None => FieldValue::Empty,
        },
    }
}

/// Parse the AcroForm of a PDF. `Ok` with zero fields means the
/// document genuinely has no form. An encrypted/corrupt file,
/// or an `/AcroForm` whose field objects cannot be resolved,
/// is an error — never a fake empty form.
pub fn parse_form(data: &[u8]) -> Result<Form> {
    if !data.starts_with(b"%PDF-") {
        return err("not a PDF file");
    }
    let set = object_set(data);
    let objects = &set.dicts;
    let scanned = scan(data);
    // Widget ref -> page index, via each page's /Annots.
    let mut widget_page: BTreeMap<u32, usize> = BTreeMap::new();
    for (page_idx, page_obj) in scanned.page_objects.iter().enumerate() {
        if let Some(dict) = objects.get(page_obj) {
            if let Some(annots) = dict_value(dict, "Annots") {
                for r in parse_refs(annots) {
                    widget_page.insert(r, page_idx);
                }
            }
        }
    }
    // Find the catalog's /AcroForm (inline dict or ref). The
    // trailer /Root catalog wins; a /Type /Catalog scan is the
    // fallback for broken trailers.
    let catalog = set.root.and_then(|r| objects.get(&r)).or_else(|| {
        objects
            .values()
            .find(|dict| dict.contains("/Type /Catalog") || dict.contains("/Type/Catalog"))
    });
    let mut acro: Option<String> = None;
    if let Some(dict) = catalog {
        if let Some(value) = dict_value(dict, "AcroForm") {
            if let Some(r) = parse_refs(value).first() {
                acro = objects.get(r).cloned();
            } else if value.contains("<<") {
                acro = Some(value.to_string());
            }
        }
    }
    let Some(acro) = acro else {
        if let Some(error) = &set.error {
            return err(error.clone());
        }
        return Ok(Form::default());
    };
    let mut form = Form {
        fields: Vec::new(),
        has_xfa: dict_value(&acro, "XFA").is_some(),
        need_appearances: dict_value(&acro, "NeedAppearances")
            .is_some_and(|v| v.starts_with("true")),
    };
    let roots = dict_value(&acro, "Fields")
        .map(parse_refs)
        .unwrap_or_default();
    if roots.is_empty() && !form.has_xfa {
        return err(match &set.error {
            Some(error) => format!("AcroForm present but its fields are unreadable: {error}"),
            None => "AcroForm present but no field objects".to_string(),
        });
    }
    for root in roots {
        collect_field(root, "", None, 0, objects, &widget_page, &mut form.fields);
    }
    if form.fields.is_empty() && !form.has_xfa {
        return err(match &set.error {
            Some(error) => format!("AcroForm fields are unreadable: {error}"),
            None => "AcroForm field objects could not be resolved".to_string(),
        });
    }
    Ok(form)
}

#[allow(clippy::too_many_arguments)]
fn collect_field(
    obj: u32,
    parent_name: &str,
    inherited_kind: Option<FieldKind>,
    inherited_flags: i64,
    objects: &BTreeMap<u32, String>,
    widget_page: &BTreeMap<u32, usize>,
    out: &mut Vec<FormField>,
) {
    let Some(dict) = objects.get(&obj) else {
        return;
    };
    let local_name = dict_value(dict, "T").and_then(parse_pdf_string);
    let name = match (&local_name, parent_name.is_empty()) {
        (Some(local), true) => local.clone(),
        (Some(local), false) => format!("{parent_name}.{local}"),
        (None, _) => parent_name.to_string(),
    };
    let kind = dict_value(dict, "FT")
        .map(|v| {
            let v = v.trim().trim_start_matches('/');
            match v.split_whitespace().next().unwrap_or("") {
                "Tx" => FieldKind::Text,
                "Btn" => FieldKind::Button,
                "Ch" => FieldKind::Choice,
                "Sig" => FieldKind::Signature,
                _ => FieldKind::Unknown,
            }
        })
        .or(inherited_kind);
    let flags: i64 = dict_value(dict, "Ff")
        .and_then(|v| v.split_whitespace().next()?.parse().ok())
        .unwrap_or(inherited_flags);
    let kids = dict_value(dict, "Kids").map(parse_refs).unwrap_or_default();
    // Kids with their own /T are sub-fields; kids without are
    // widget annotations of this field.
    let mut widgets: Vec<(usize, PageRect)> = Vec::new();
    let mut subfields: Vec<u32> = Vec::new();
    for kid in &kids {
        match objects.get(kid) {
            Some(kdict) if dict_value(kdict, "T").is_some() => subfields.push(*kid),
            Some(kdict) => {
                if let (Some(page), Some(rect)) = (
                    widget_page.get(kid),
                    dict_value(kdict, "Rect").and_then(|r| {
                        let nums: Vec<f32> = r
                            .trim_matches(['[', ']'])
                            .split_whitespace()
                            .filter_map(|n| n.parse().ok())
                            .collect();
                        (nums.len() == 4).then(|| {
                            PageRect::new(
                                nums[0].min(nums[2]),
                                nums[1].min(nums[3]),
                                (nums[2] - nums[0]).abs(),
                                (nums[3] - nums[1]).abs(),
                            )
                        })
                    }),
                ) {
                    widgets.push((*page, rect));
                }
            }
            None => {}
        }
    }
    // This field itself may be its own widget (merged dict).
    if widgets.is_empty() {
        if let (Some(page), Some(rect_raw)) = (widget_page.get(&obj), dict_value(dict, "Rect")) {
            let nums: Vec<f32> = rect_raw
                .trim_matches(['[', ']'])
                .split_whitespace()
                .filter_map(|n| n.parse().ok())
                .collect();
            if nums.len() == 4 {
                widgets.push((
                    *page,
                    PageRect::new(
                        nums[0].min(nums[2]),
                        nums[1].min(nums[3]),
                        (nums[2] - nums[0]).abs(),
                        (nums[3] - nums[1]).abs(),
                    ),
                ));
            }
        }
    }
    let is_terminal = subfields.is_empty();
    if is_terminal {
        if let Some(mut kind) = kind {
            if kind == FieldKind::Button && flags & 65_536 != 0 {
                kind = FieldKind::PushButton;
            }
            let value = dict_value(dict, "V")
                .map(|v| parse_value(v, kind))
                .unwrap_or(FieldValue::Empty);
            let default_value = dict_value(dict, "DV").map(|v| parse_value(v, kind));
            out.push(FormField {
                name: name.clone(),
                kind,
                value,
                default_value,
                tooltip: dict_value(dict, "TU").and_then(parse_pdf_string),
                read_only: flags & 1 != 0,
                required: flags & 2 != 0,
                multiline: flags & 4_096 != 0,
                password: flags & 8_192 != 0,
                comb: flags & 16_777_216 != 0,
                max_len: dict_value(dict, "MaxLen")
                    .and_then(|v| v.split_whitespace().next()?.parse().ok()),
                options: dict_value(dict, "Opt")
                    .map(parse_string_array)
                    .unwrap_or_default(),
                editable_choice: flags & 262_144 != 0,
                radio: flags & 32_768 != 0,
                widgets,
            });
        }
    }
    for kid in subfields {
        collect_field(kid, &name, kind, flags, objects, widget_page, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_pdf(objects: &[&str]) -> Vec<u8> {
        let mut pdf = b"%PDF-1.5\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
        }
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for off in &offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        pdf
    }

    fn form_pdf() -> Vec<u8> {
        make_pdf(&[
            "<< /Type /Catalog /Pages 2 0 R /AcroForm 3 0 R >>",
            "<< /Type /Pages /Kids [4 0 R] /Count 1 >>",
            "<< /Fields [5 0 R 6 0 R 7 0 R 8 0 R] /NeedAppearances true >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Annots [9 0 R 10 0 R] >>",
            // text, required, maxlen, tooltip, default
            "<< /FT /Tx /T (full_name) /TU (Your full name) /Ff 2 /MaxLen 10 /DV (Ada) /Kids [9 0 R] >>",
            // checkbox, checked
            "<< /FT /Btn /T (agree) /V /Yes /Kids [10 0 R] >>",
            // choice with options
            "<< /FT /Ch /T (color) /Opt [(red) (green) [(b) (blue)]] /V (green) >>",
            // parent with child text field
            "<< /T (address) /Kids [11 0 R] >>",
            "<< /Type /Annot /Subtype /Widget /Rect [72 700 300 722] /Parent 5 0 R >>",
            "<< /Type /Annot /Subtype /Widget /Rect [72 660 90 678] /Parent 6 0 R >>",
            "<< /FT /Tx /T (city) /V (Bethlehem) /Ff 4096 >>",
        ])
    }

    #[test]
    fn parses_field_inside_object_stream() {
        // Catalog, AcroForm, field and widget are all in the
        // ObjStm behind an xref stream.
        let form = parse_form(&crate::sample::compressed_sample_pdf()).unwrap();
        assert!(form.need_appearances);
        let field = form.field("full_name").expect("ObjStm field visible");
        assert_eq!(field.kind, FieldKind::Text);
        assert!(field.required);
        assert_eq!(field.value, FieldValue::Text("Ada Lovelace".into()));
        assert_eq!(field.tooltip.as_deref(), Some("Your full name"));
        assert_eq!(field.widgets.len(), 1);
        assert_eq!(field.widgets[0].0, 0);
    }

    #[test]
    fn corrupt_or_encrypted_form_is_an_error_not_empty() {
        let pdf = crate::sample::compressed_sample_pdf();
        let text = String::from_utf8_lossy(&pdf).into_owned();
        // Encrypted: /Encrypt in the xref stream dict.
        let at = text.find("/Root 1 0 R").unwrap();
        let mut encrypted = pdf[..at].to_vec();
        encrypted.extend_from_slice(b"/Encrypt 99 0 R ");
        encrypted.extend_from_slice(&pdf[at..]);
        let e = parse_form(&encrypted).unwrap_err();
        assert!(e.0.contains("encrypted"), "{e}");
        // Corrupt ObjStm payload.
        let mut corrupt = pdf.clone();
        let dict_at = text.find("/Type /ObjStm").unwrap();
        let stream_at = text[dict_at..].find("stream\n").unwrap() + dict_at + 7;
        for i in 0..16 {
            corrupt[stream_at + 4 + i] ^= 0xff;
        }
        let e = parse_form(&corrupt).unwrap_err();
        assert!(e.0.contains("object stream 15"), "{e}");
    }

    #[test]
    fn parses_fields_widgets_and_flags() {
        let form = parse_form(&form_pdf()).unwrap();
        assert!(form.need_appearances);
        assert!(!form.has_xfa);
        assert_eq!(form.fields.len(), 4);
        let name = form.field("full_name").unwrap();
        assert_eq!(name.kind, FieldKind::Text);
        assert!(name.required);
        assert_eq!(name.max_len, Some(10));
        assert_eq!(name.label(), "Your full name");
        assert_eq!(name.widgets.len(), 1);
        assert_eq!(name.widgets[0].0, 0);
        assert_eq!(
            form.field("agree").unwrap().value,
            FieldValue::Button(Some("Yes".into()))
        );
        let color = form.field("color").unwrap();
        assert_eq!(color.options, vec!["red", "green", "blue"]);
        assert_eq!(color.value, FieldValue::Choice(vec!["green".into()]));
        let city = form.field("address.city").unwrap();
        assert!(city.multiline);
        assert_eq!(city.value.as_text(), "Bethlehem");
        // Required but empty (DV does not count as filled).
        assert_eq!(form.missing_required(), vec!["full_name"]);
    }

    #[test]
    fn fill_validation_and_reset() {
        let mut form = parse_form(&form_pdf()).unwrap();
        assert!(
            form.set_value("full_name", "Roshan Kumar Singh").is_err(),
            "maxlen"
        );
        assert!(
            form.set_value("full_name", "two\nlines").is_err(),
            "single-line"
        );
        form.set_value("full_name", "Roshan").unwrap();
        assert!(form.missing_required().is_empty());
        assert!(form.set_value("color", "purple").is_err(), "not an option");
        form.set_value("color", "blue").unwrap();
        form.set_value("agree", "off").unwrap();
        assert_eq!(form.field("agree").unwrap().value, FieldValue::Button(None));
        assert!(form.set_value("nope", "x").is_err());
        form.reset();
        assert_eq!(form.field("full_name").unwrap().value.as_text(), "Ada");
    }

    #[test]
    fn xfdf_fdf_round_trip() {
        let mut form = parse_form(&form_pdf()).unwrap();
        form.set_value("full_name", "R & <Co>").unwrap();
        form.set_value("color", "red").unwrap();
        let xfdf = form.export_xfdf();
        assert!(xfdf.contains("R &amp; &lt;Co&gt;"));
        let mut form2 = parse_form(&form_pdf()).unwrap();
        let (applied, skipped) = form2.import_xfdf(&xfdf);
        assert!(applied >= 3, "applied {applied}, skipped {skipped:?}");
        assert_eq!(
            form2.field("full_name").unwrap().value.as_text(),
            "R & <Co>"
        );
        let fdf = form.export_fdf();
        assert!(fdf.starts_with("%FDF-1.2"));
        assert!(fdf.contains("/T (full_name)"));
        assert!(fdf.contains("/V /Yes"));
    }

    #[test]
    fn no_form_is_empty_not_error() {
        let pdf = make_pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
        ]);
        let form = parse_form(&pdf).unwrap();
        assert!(form.fields.is_empty());
        assert!(parse_form(b"junk").is_err());
    }
}
