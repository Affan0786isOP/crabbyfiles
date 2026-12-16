//! HTML form model and submission (pure Rust, no new deps).
//!
//! Real today: forms are collected from the parsed DOM with their
//! controls in document order (text-like inputs, hidden, checkbox,
//! radio, submit/button/reset, textarea, select/option, button),
//! the HTML "successful controls" rules decide what is submitted
//! (disabled, unnamed, unchecked, non-submitter buttons excluded;
//! fieldset[disabled] honored with the first-legend exception),
//! and submission builds a real request: GET mutates the action
//! URL's query, POST encodes as `application/x-www-form-urlencoded`,
//! `text/plain`, or `multipart/form-data`, then goes through the
//! engine fetch (cookies/cache/redirect method-rewriting included).
//!
//! Honest limits: no file inputs (excluded, labeled in
//! [`Form::notes`]), no image-button coordinates, no constraint
//! validation yet (required/pattern/type checks are the shell's
//! next step; [`Form::validate`] covers required + email/url
//! shape only), no `form=` attribute association for controls
//! outside the form element, charset is always UTF-8.

use crate::engine::{resolve_url, Document, Element, Node};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormMethod {
    Get,
    Post,
    /// `method=dialog`: closes a dialog, never submits.
    Dialog,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Enctype {
    UrlEncoded,
    TextPlain,
    Multipart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKind {
    Text,
    Hidden,
    Checkbox,
    Radio,
    Submit,
    Button,
    Reset,
    Textarea,
    Select,
    /// File/image inputs: present in the model, never submitted
    /// by this slice (labeled).
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectOption {
    pub value: String,
    pub label: String,
    pub selected: bool,
    pub disabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormControl {
    pub kind: ControlKind,
    /// Original input `type` (lowercased), e.g. "email".
    pub input_type: String,
    pub name: String,
    pub value: String,
    pub checked: bool,
    pub disabled: bool,
    pub required: bool,
    pub readonly: bool,
    pub multiple: bool,
    pub options: Vec<SelectOption>,
    /// Visible label text (button text / value / placeholder),
    /// for the shell to render. Never an emoji.
    pub label: String,
}

impl FormControl {
    pub fn is_submitter_candidate(&self) -> bool {
        self.kind == ControlKind::Submit && !self.disabled
    }
}

#[derive(Clone, Debug)]
pub struct Form {
    pub action: String,
    pub method: FormMethod,
    pub enctype: Enctype,
    pub name: String,
    pub id: String,
    pub controls: Vec<FormControl>,
    /// Honest notes (unsupported controls etc.) for the UI banner.
    pub notes: Vec<String>,
}

/// One name/value pair in the submission data set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormEntry {
    pub name: String,
    pub value: String,
}

/// A ready-to-send submission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Submission {
    pub method: FormMethod,
    pub url: String,
    /// `None` for GET.
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

const TEXT_LIKE: &[&str] = &[
    "text",
    "search",
    "tel",
    "url",
    "email",
    "password",
    "number",
    "date",
    "time",
    "datetime-local",
    "month",
    "week",
    "color",
    "range",
];

fn control_from_input(el: &Element, fieldset_disabled: bool) -> FormControl {
    let input_type = el
        .attr("type")
        .unwrap_or("text")
        .trim()
        .to_ascii_lowercase();
    let kind = match input_type.as_str() {
        "hidden" => ControlKind::Hidden,
        "checkbox" => ControlKind::Checkbox,
        "radio" => ControlKind::Radio,
        "submit" => ControlKind::Submit,
        "button" => ControlKind::Button,
        "reset" => ControlKind::Reset,
        "file" | "image" => ControlKind::Unsupported,
        t if TEXT_LIKE.contains(&t) => ControlKind::Text,
        // Unknown types fall back to text, per HTML.
        _ => ControlKind::Text,
    };
    let value = el.attr("value").unwrap_or("").to_string();
    let label = match kind {
        ControlKind::Submit => {
            if value.is_empty() {
                "Submit".to_string()
            } else {
                value.clone()
            }
        }
        _ => el.attr("placeholder").unwrap_or("").to_string(),
    };
    FormControl {
        kind,
        input_type,
        name: el.attr("name").unwrap_or("").to_string(),
        value: if matches!(kind, ControlKind::Checkbox | ControlKind::Radio)
            && el.attr("value").is_none()
        {
            "on".to_string()
        } else {
            value
        },
        checked: el.attr("checked").is_some(),
        disabled: fieldset_disabled || el.attr("disabled").is_some(),
        required: el.attr("required").is_some(),
        readonly: el.attr("readonly").is_some(),
        multiple: false,
        options: Vec::new(),
        label,
    }
}

fn collect_controls(
    el: &Element,
    fieldset_disabled: bool,
    out: &mut Vec<FormControl>,
    notes: &mut Vec<String>,
) {
    for child in &el.children {
        let Node::Element(child) = child else {
            continue;
        };
        match child.tag.as_str() {
            "input" => {
                let control = control_from_input(child, fieldset_disabled);
                if control.kind == ControlKind::Unsupported {
                    notes.push(format!(
                        "{} input '{}' is not submitted yet (no file/image upload in this engine slice)",
                        control.input_type,
                        if control.name.is_empty() { "(unnamed)" } else { &control.name }
                    ));
                }
                out.push(control);
            }
            "textarea" => {
                // A leading newline in textarea content is stripped.
                let raw = child.text_content();
                let value = raw
                    .strip_prefix("\r\n")
                    .or_else(|| raw.strip_prefix('\n'))
                    .unwrap_or(&raw)
                    .to_string();
                out.push(FormControl {
                    kind: ControlKind::Textarea,
                    input_type: "textarea".into(),
                    name: child.attr("name").unwrap_or("").to_string(),
                    value,
                    checked: false,
                    disabled: fieldset_disabled || child.attr("disabled").is_some(),
                    required: child.attr("required").is_some(),
                    readonly: child.attr("readonly").is_some(),
                    multiple: false,
                    options: Vec::new(),
                    label: child.attr("placeholder").unwrap_or("").to_string(),
                });
            }
            "select" => {
                let mut options = Vec::new();
                collect_options(child, child.attr("disabled").is_some(), &mut options);
                let multiple = child.attr("multiple").is_some();
                // Single-select with nothing marked selected picks
                // the first non-disabled option (HTML rule).
                if !multiple && !options.iter().any(|o| o.selected) {
                    if let Some(first) = options.iter_mut().find(|o| !o.disabled) {
                        first.selected = true;
                    }
                }
                // Single-select: last `selected` attribute wins.
                if !multiple {
                    if let Some(last) = options.iter().rposition(|o| o.selected) {
                        for (i, o) in options.iter_mut().enumerate() {
                            o.selected = i == last;
                        }
                    }
                }
                let value = options
                    .iter()
                    .find(|o| o.selected)
                    .map(|o| o.value.clone())
                    .unwrap_or_default();
                out.push(FormControl {
                    kind: ControlKind::Select,
                    input_type: "select".into(),
                    name: child.attr("name").unwrap_or("").to_string(),
                    value,
                    checked: false,
                    disabled: fieldset_disabled || child.attr("disabled").is_some(),
                    required: child.attr("required").is_some(),
                    readonly: false,
                    multiple,
                    options,
                    label: String::new(),
                });
            }
            "button" => {
                let input_type = child
                    .attr("type")
                    .unwrap_or("submit")
                    .trim()
                    .to_ascii_lowercase();
                let kind = match input_type.as_str() {
                    "button" => ControlKind::Button,
                    "reset" => ControlKind::Reset,
                    // Missing/invalid button type means submit.
                    _ => ControlKind::Submit,
                };
                out.push(FormControl {
                    kind,
                    input_type,
                    name: child.attr("name").unwrap_or("").to_string(),
                    value: child.attr("value").unwrap_or("").to_string(),
                    checked: false,
                    disabled: fieldset_disabled || child.attr("disabled").is_some(),
                    required: false,
                    readonly: false,
                    multiple: false,
                    options: Vec::new(),
                    label: crate::engine::collapse_ws(&child.text_content()),
                });
            }
            "fieldset" => {
                let disabled_here = child.attr("disabled").is_some();
                if disabled_here {
                    // First legend child stays enabled.
                    let mut legend_seen = false;
                    for grand in &child.children {
                        if let Node::Element(grand) = grand {
                            if grand.tag == "legend" && !legend_seen {
                                legend_seen = true;
                                collect_controls(grand, fieldset_disabled, out, notes);
                            } else {
                                collect_controls(grand, true, out, notes);
                            }
                        }
                    }
                } else {
                    collect_controls(child, fieldset_disabled, out, notes);
                }
            }
            "form" => {
                // Nested forms are invalid HTML; browsers ignore
                // the inner tag, its controls belong to the outer.
                collect_controls(child, fieldset_disabled, out, notes);
            }
            _ => collect_controls(child, fieldset_disabled, out, notes),
        }
    }
}

fn collect_options(el: &Element, group_disabled: bool, out: &mut Vec<SelectOption>) {
    for child in &el.children {
        let Node::Element(child) = child else {
            continue;
        };
        match child.tag.as_str() {
            "option" => {
                let label = crate::engine::collapse_ws(&child.text_content());
                out.push(SelectOption {
                    value: child
                        .attr("value")
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| label.clone()),
                    label,
                    selected: child.attr("selected").is_some(),
                    disabled: group_disabled || child.attr("disabled").is_some(),
                });
            }
            "optgroup" => {
                collect_options(
                    child,
                    group_disabled || child.attr("disabled").is_some(),
                    out,
                );
            }
            _ => {}
        }
    }
}

impl Document {
    /// All forms in the document, in document order, with actions
    /// resolved against the document base URL.
    pub fn forms(&self) -> Vec<Form> {
        fn walk(el: &Element, base: &str, out: &mut Vec<Form>) {
            if el.tag == "form" {
                out.push(form_from_element(el, base));
                return; // nested form tags belong to this form
            }
            for child in &el.children {
                if let Node::Element(child) = child {
                    walk(child, base, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &self.base_url, &mut out);
        out
    }
}

fn form_from_element(el: &Element, base: &str) -> Form {
    let method = match el
        .attr("method")
        .unwrap_or("get")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "post" => FormMethod::Post,
        "dialog" => FormMethod::Dialog,
        _ => FormMethod::Get,
    };
    let enctype = match el
        .attr("enctype")
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "multipart/form-data" => Enctype::Multipart,
        "text/plain" => Enctype::TextPlain,
        _ => Enctype::UrlEncoded,
    };
    let action = el
        .attr("action")
        .and_then(|a| resolve_url(base, a))
        .unwrap_or_else(|| base.to_string());
    let mut controls = Vec::new();
    let mut notes = Vec::new();
    collect_controls(el, false, &mut controls, &mut notes);
    // Radio groups: last checked attribute in a group wins.
    let mut last_checked: Vec<(String, usize)> = Vec::new();
    for (i, c) in controls.iter().enumerate() {
        if c.kind == ControlKind::Radio && c.checked {
            if let Some(slot) = last_checked.iter_mut().find(|(n, _)| *n == c.name) {
                slot.1 = i;
            } else {
                last_checked.push((c.name.clone(), i));
            }
        }
    }
    for (i, c) in controls.iter_mut().enumerate() {
        if c.kind == ControlKind::Radio && c.checked {
            c.checked = last_checked
                .iter()
                .any(|(n, idx)| *n == c.name && *idx == i);
        }
    }
    Form {
        action,
        method,
        enctype,
        name: el.attr("name").unwrap_or("").to_string(),
        id: el.attr("id").unwrap_or("").to_string(),
        controls,
        notes,
    }
}

impl Form {
    /// Set the value of the first text-like/textarea/hidden
    /// control with `name` (shell editing). Returns false when no
    /// such editable control exists.
    pub fn set_value(&mut self, name: &str, value: &str) -> bool {
        for c in &mut self.controls {
            if c.name == name
                && matches!(
                    c.kind,
                    ControlKind::Text | ControlKind::Textarea | ControlKind::Hidden
                )
            {
                c.value = value.to_string();
                return true;
            }
        }
        false
    }

    /// Check/uncheck a checkbox, or select a radio by value
    /// (unchecking its group mates).
    pub fn set_checked(&mut self, name: &str, value: Option<&str>, checked: bool) -> bool {
        let mut found = false;
        for c in &mut self.controls {
            if c.name != name {
                continue;
            }
            match c.kind {
                ControlKind::Checkbox => {
                    if value.map(|v| v == c.value).unwrap_or(true) {
                        c.checked = checked;
                        found = true;
                    }
                }
                ControlKind::Radio => {
                    if value.map(|v| v == c.value).unwrap_or(false) {
                        c.checked = checked;
                        found = true;
                    } else if checked {
                        c.checked = false;
                    }
                }
                _ => {}
            }
        }
        found
    }

    /// Select an option by value on a select control.
    pub fn set_selected(&mut self, name: &str, value: &str) -> bool {
        for c in &mut self.controls {
            if c.name == name && c.kind == ControlKind::Select {
                let mut found = false;
                for o in &mut c.options {
                    if o.value == value && !o.disabled {
                        o.selected = true;
                        found = true;
                    } else if !c.multiple {
                        o.selected = false;
                    }
                }
                if found {
                    c.value = value.to_string();
                }
                return found;
            }
        }
        false
    }

    /// The submission data set: successful controls only.
    /// `submitter` is the index of the activated submit control,
    /// or `None` for implicit submission (Enter key: no button
    /// entry, matching browsers when no default button applies).
    pub fn entries(&self, submitter: Option<usize>) -> Vec<FormEntry> {
        let mut out = Vec::new();
        for (i, c) in self.controls.iter().enumerate() {
            if c.disabled || c.name.is_empty() {
                continue;
            }
            match c.kind {
                ControlKind::Text | ControlKind::Hidden | ControlKind::Textarea => {
                    out.push(FormEntry {
                        name: c.name.clone(),
                        value: normalize_newlines(&c.value),
                    })
                }
                ControlKind::Checkbox | ControlKind::Radio => {
                    if c.checked {
                        out.push(FormEntry {
                            name: c.name.clone(),
                            value: c.value.clone(),
                        });
                    }
                }
                ControlKind::Select => {
                    for o in &c.options {
                        if o.selected && !o.disabled {
                            out.push(FormEntry {
                                name: c.name.clone(),
                                value: o.value.clone(),
                            });
                        }
                    }
                }
                ControlKind::Submit => {
                    if submitter == Some(i) {
                        out.push(FormEntry {
                            name: c.name.clone(),
                            value: c.value.clone(),
                        });
                    }
                }
                ControlKind::Button | ControlKind::Reset | ControlKind::Unsupported => {}
            }
        }
        out
    }

    /// Minimal constraint validation: required emptiness and
    /// email/url shape. Returns human-readable problems; empty
    /// means submittable. (Full HTML validation is a later slice.)
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for c in &self.controls {
            if c.disabled {
                continue;
            }
            let display_name = if c.name.is_empty() {
                "(unnamed)"
            } else {
                &c.name
            };
            if c.required {
                let empty = match c.kind {
                    ControlKind::Checkbox | ControlKind::Radio => !c.checked,
                    ControlKind::Select => {
                        !c.options.iter().any(|o| o.selected && !o.value.is_empty())
                    }
                    ControlKind::Text | ControlKind::Textarea => c.value.trim().is_empty(),
                    _ => false,
                };
                if empty {
                    problems.push(format!("{display_name} is required"));
                    continue;
                }
            }
            if c.kind == ControlKind::Text && !c.value.is_empty() {
                match c.input_type.as_str() {
                    "email" => {
                        let v = c.value.trim();
                        let ok = v
                            .split_once('@')
                            .map(|(a, b)| {
                                !a.is_empty()
                                    && b.contains('.')
                                    && !b.starts_with('.')
                                    && !b.ends_with('.')
                                    && !v.contains(char::is_whitespace)
                            })
                            .unwrap_or(false);
                        if !ok {
                            problems.push(format!("{display_name} must be an email address"));
                        }
                    }
                    "url" => {
                        if crate::url::parse_absolute(c.value.trim()).is_none() {
                            problems.push(format!("{display_name} must be a URL"));
                        }
                    }
                    "number" => {
                        if c.value.trim().parse::<f64>().is_err() {
                            problems.push(format!("{display_name} must be a number"));
                        }
                    }
                    _ => {}
                }
            }
        }
        problems
    }

    /// Build the submission. `boundary` is injectable for tests;
    /// pass `None` for a generated multipart boundary.
    pub fn build_submission(
        &self,
        submitter: Option<usize>,
        boundary: Option<&str>,
    ) -> Result<Submission, String> {
        if self.method == FormMethod::Dialog {
            return Err("method=dialog forms do not submit".into());
        }
        let entries = self.entries(submitter);
        match self.method {
            FormMethod::Get => Ok(Submission {
                method: FormMethod::Get,
                url: mutate_action_query(&self.action, &encode_urlencoded(&entries)),
                content_type: None,
                body: Vec::new(),
            }),
            FormMethod::Post => {
                let (content_type, body) = match self.enctype {
                    Enctype::UrlEncoded => (
                        "application/x-www-form-urlencoded".to_string(),
                        encode_urlencoded(&entries).into_bytes(),
                    ),
                    Enctype::TextPlain => (
                        "text/plain".to_string(),
                        encode_text_plain(&entries).into_bytes(),
                    ),
                    Enctype::Multipart => {
                        let boundary = boundary
                            .map(|b| b.to_string())
                            .unwrap_or_else(generate_boundary);
                        (
                            format!("multipart/form-data; boundary={boundary}"),
                            encode_multipart(&entries, &boundary),
                        )
                    }
                };
                Ok(Submission {
                    method: FormMethod::Post,
                    url: strip_fragment(&self.action),
                    content_type: Some(content_type),
                    body,
                })
            }
            FormMethod::Dialog => unreachable!(),
        }
    }
}

fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n")
}

/// application/x-www-form-urlencoded serializer (WHATWG URL):
/// alphanumerics and `* - . _` pass, space becomes `+`, every
/// other byte is percent-encoded. Note `~` is encoded here,
/// unlike RFC 3986.
pub fn encode_urlencoded_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn encode_urlencoded(entries: &[FormEntry]) -> String {
    entries
        .iter()
        .map(|e| {
            format!(
                "{}={}",
                encode_urlencoded_component(&e.name),
                encode_urlencoded_component(&e.value)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

pub fn encode_text_plain(entries: &[FormEntry]) -> String {
    let mut out = String::new();
    for e in entries {
        out.push_str(&e.name);
        out.push('=');
        out.push_str(&e.value);
        out.push_str("\r\n");
    }
    out
}

pub fn encode_multipart(entries: &[FormEntry], boundary: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for e in entries {
        // Names cannot contain CR/LF/quote unescaped in the
        // disposition header; percent-escape those bytes.
        let name = e
            .name
            .replace('\r', "%0D")
            .replace('\n', "%0A")
            .replace('"', "%22");
        out.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n")
                .as_bytes(),
        );
        out.extend_from_slice(e.value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    out
}

fn generate_boundary() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "----CrabbyFormBoundary{:016x}{:08x}",
        nanos,
        std::process::id()
    )
}

/// GET submission: replace the action's query with the encoded
/// data set (fragment is kept, per HTML "mutate action URL").
fn mutate_action_query(action: &str, query: &str) -> String {
    let (before_frag, frag) = match action.split_once('#') {
        Some((a, f)) => (a, Some(f)),
        None => (action, None),
    };
    let base = before_frag.split('?').next().unwrap_or(before_frag);
    let mut out = format!("{base}?{query}");
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    out
}

fn strip_fragment(url: &str) -> String {
    url.split('#').next().unwrap_or(url).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::parse_html;

    const PAGE: &str = r#"<html><body>
      <form id="search" action="/find?old=1#results" method="get">
        <input type="text" name="q" value="crab files">
        <input type="hidden" name="src" value="web">
        <input type="checkbox" name="exact" checked>
        <input type="checkbox" name="safe" value="yes">
        <input type="radio" name="sort" value="date" checked>
        <input type="radio" name="sort" value="rel" checked>
        <input type="text" name="disabled_field" value="x" disabled>
        <input type="text" value="unnamed">
        <select name="lang">
          <option value="en">English</option>
          <option value="de" selected>Deutsch</option>
        </select>
        <textarea name="notes">
line one
line two</textarea>
        <input type="submit" name="go" value="Search">
        <button type="submit" name="alt" value="2">Alt search</button>
        <input type="reset" name="rst" value="Reset">
      </form>
      <form action="https://example.com/login" method="post">
        <input type="email" name="user" required>
        <input type="password" name="pass" required>
        <input type="file" name="avatar">
        <button>Sign in</button>
      </form>
    </body></html>"#;

    fn doc() -> Document {
        parse_html(PAGE, "https://example.com/app/index.html")
    }

    #[test]
    fn collect_forms_and_controls() {
        let forms = doc().forms();
        assert_eq!(forms.len(), 2);
        let search = &forms[0];
        assert_eq!(search.method, FormMethod::Get);
        assert_eq!(search.action, "https://example.com/find?old=1#results");
        assert_eq!(search.id, "search");
        let login = &forms[1];
        assert_eq!(login.method, FormMethod::Post);
        // File input labeled, button without type is submit.
        assert!(
            login.notes.iter().any(|n| n.contains("file input")),
            "{:?}",
            login.notes
        );
        assert!(login
            .controls
            .iter()
            .any(|c| c.kind == ControlKind::Submit && c.label == "Sign in"));
    }

    #[test]
    fn successful_controls_rules() {
        let forms = doc().forms();
        let search = &forms[0];
        let submit_idx = search.controls.iter().position(|c| c.name == "go").unwrap();
        let entries = search.entries(Some(submit_idx));
        let pairs: Vec<(&str, &str)> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.value.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("q", "crab files"),
                ("src", "web"),
                ("exact", "on"),
                // safe unchecked: excluded. sort: last checked wins.
                ("sort", "rel"),
                // disabled + unnamed excluded.
                ("lang", "de"),
                ("notes", "line one\r\nline two"),
                ("go", "Search"),
                // alt button not the submitter; reset never.
            ]
        );
        // Implicit submission: no button entry.
        assert!(!search.entries(None).iter().any(|e| e.name == "go"));
    }

    #[test]
    fn get_submission_mutates_query_keeps_fragment() {
        let forms = doc().forms();
        let sub = forms[0].build_submission(None, None).unwrap();
        assert_eq!(sub.method, FormMethod::Get);
        assert!(
            sub.url
                .starts_with("https://example.com/find?q=crab+files&src=web"),
            "{}",
            sub.url
        );
        assert!(sub.url.ends_with("#results"), "{}", sub.url);
        assert!(!sub.url.contains("old=1"));
        assert!(sub.body.is_empty() && sub.content_type.is_none());
    }

    #[test]
    fn post_urlencoded_and_editing() {
        let mut forms = doc().forms();
        let login = &mut forms[1];
        assert_eq!(login.validate().len(), 2); // both required
        assert!(login.set_value("user", "a+b@example.com"));
        assert!(login.set_value("pass", "p@ss word~"));
        assert!(login.validate().is_empty());
        let sub = login.build_submission(None, None).unwrap();
        assert_eq!(sub.method, FormMethod::Post);
        assert_eq!(sub.url, "https://example.com/login");
        assert_eq!(
            sub.content_type.as_deref(),
            Some("application/x-www-form-urlencoded")
        );
        // ~ is percent-encoded by the urlencoded serializer.
        assert_eq!(
            String::from_utf8(sub.body).unwrap(),
            "user=a%2Bb%40example.com&pass=p%40ss+word%7E"
        );
    }

    #[test]
    fn multipart_and_text_plain_encoding() {
        let entries = vec![
            FormEntry {
                name: "a".into(),
                value: "1".into(),
            },
            FormEntry {
                name: "b\"x".into(),
                value: "two\r\nlines".into(),
            },
        ];
        let body = encode_multipart(&entries, "BOUNDARY");
        let text = String::from_utf8(body).unwrap();
        assert!(
            text.contains("--BOUNDARY\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n1\r\n"),
            "{text}"
        );
        assert!(text.contains("name=\"b%22x\""), "{text}");
        assert!(text.ends_with("--BOUNDARY--\r\n"));
        assert_eq!(encode_text_plain(&entries), "a=1\r\nb\"x=two\r\nlines\r\n");
    }

    #[test]
    fn fieldset_disabled_first_legend_exception() {
        let html = r#"<form action="/x">
          <fieldset disabled>
            <legend><input name="in_legend" value="1"></legend>
            <input name="in_fieldset" value="2">
          </fieldset>
          <input name="outside" value="3">
        </form>"#;
        let doc = parse_html(html, "https://e.com/");
        let form = &doc.forms()[0];
        let entries = form.entries(None);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["in_legend", "outside"]);
    }

    #[test]
    fn select_defaults_and_multiple() {
        let html = r#"<form action="/x">
          <select name="one"><option>Alpha</option><option value="b">Beta</option></select>
          <select name="many" multiple>
            <option value="1" selected>One</option>
            <option value="2">Two</option>
            <option value="3" selected disabled>Three</option>
          </select>
        </form>"#;
        let doc = parse_html(html, "https://e.com/");
        let mut form = doc.forms().into_iter().next().unwrap();
        let pairs: Vec<(String, String)> = form
            .entries(None)
            .iter()
            .map(|e| (e.name.clone(), e.value.clone()))
            .collect();
        // Option without value uses its text; disabled selected
        // option is not submitted.
        assert_eq!(
            pairs,
            vec![("one".into(), "Alpha".into()), ("many".into(), "1".into())]
        );
        assert!(form.set_selected("one", "b"));
        assert_eq!(form.entries(None)[0].value, "b");
    }

    #[test]
    fn checkbox_radio_editing_and_validation() {
        let mut forms = doc().forms();
        let search = &mut forms[0];
        assert!(search.set_checked("safe", None, true));
        assert!(search.set_checked("sort", Some("date"), true));
        let entries = search.entries(None);
        assert!(entries.iter().any(|e| e.name == "safe" && e.value == "yes"));
        assert!(entries
            .iter()
            .any(|e| e.name == "sort" && e.value == "date"));
        assert!(!entries.iter().any(|e| e.name == "sort" && e.value == "rel"));

        let html = r#"<form action="/x"><input type="email" name="e" value="not-an-email">
          <input type="number" name="n" value="abc"></form>"#;
        let doc = parse_html(html, "https://e.com/");
        let problems = doc.forms()[0].validate();
        assert_eq!(problems.len(), 2, "{problems:?}");
    }

    #[test]
    fn dialog_method_and_unknown_types() {
        let html = r#"<form method="dialog"><input type="weird" name="w" value="1"></form>"#;
        let doc = parse_html(html, "https://e.com/");
        let form = &doc.forms()[0];
        assert_eq!(form.method, FormMethod::Dialog);
        assert_eq!(form.controls[0].kind, ControlKind::Text);
        assert!(form.build_submission(None, None).is_err());
    }
}

/// Submit a form through the engine fetch: GET navigation or
/// POST with the encoded body. Cookies, cache, and redirect
/// method-rewriting all apply as for any navigation.
pub fn submit_form(
    form: &Form,
    submitter: Option<usize>,
) -> Result<crate::engine::Fetched, crate::engine::FetchError> {
    let submission = form
        .build_submission(submitter, None)
        .map_err(crate::engine::FetchError::Unsupported)?;
    match submission.method {
        FormMethod::Get => crate::engine::fetch(&submission.url),
        FormMethod::Post => crate::engine::fetch_request(
            &submission.url,
            &crate::engine::HttpRequest::post(
                submission
                    .content_type
                    .as_deref()
                    .unwrap_or("application/x-www-form-urlencoded"),
                submission.body,
            ),
        ),
        FormMethod::Dialog => Err(crate::engine::FetchError::Unsupported(
            "method=dialog forms do not submit".into(),
        )),
    }
}
