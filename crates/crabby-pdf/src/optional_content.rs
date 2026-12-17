//! Optional-content (layer) visibility evaluation, ISO 32000
//! §8.11, for the scan/layout text layers. Page rendering
//! applies the same rules in `render::PdfDocument`.
//!
//! The catalog `/OCProperties` dictionary registers every
//! optional content group (`/OCGs`) and carries the default
//! configuration (`/D`) a reader applies on open: `/BaseState`
//! (`/ON` default, `/OFF`, or `/Unchanged` — in the default
//! configuration there is no earlier state to keep, so it
//! starts from ON), then the `/ON` and `/OFF` exception lists
//! (a group in both ends OFF, with a warning), then any
//! `/AS` usage applications for the View event whose
//! `/Category` includes `/View` (the group's
//! `/Usage << /View << /ViewState … >> >>` recommendation is
//! applied to the listed groups), and finally `/RBGroups`
//! radio-button exclusivity (first ON member wins).
//!
//! A group only affects visibility when one of its `/Intent`
//! names (default `/View`) matches the configuration's
//! `/Intent` (default `/View`; `/All` on either side matches
//! everything). A `/Design`-only group therefore does not
//! hide content in the ordinary viewing context — matching
//! Acrobat/PDFium, though Poppler 24.02 ignores intent and
//! hides such a group when it is listed in `/OFF` (verified
//! against a synthetic fixture; the core BaseState/ON/OFF,
//! OCMD-policy, `/VE` and nesting behaviour below matches
//! Poppler's `pdftotext`/`pdftoppm` output on that fixture).
//!
//! Content joins a group through `/OC /name BDC … EMC`
//! marked content (the name resolves in the current
//! `/Resources /Properties`), an inline property dictionary,
//! or an `/OC` entry on a Form XObject. The value is either
//! one group or an optional content membership dictionary
//! (OCMD): `/OCGs` plus a `/P` policy (`/AnyOn` default,
//! `/AllOn`, `/AnyOff`, `/AllOff`), or a `/VE` visibility
//! expression (`[/And …]`, `[/Or …]`, `[/Not …]` over group
//! and membership references, arbitrarily nested), which
//! takes precedence over `/OCGs`/`/P` when present.
//!
//! Honest failure modes, all reported through
//! [`OptionalContent::warnings`] rather than silently faked:
//! an unsupported or malformed `/VE` expression or `/P`
//! policy evaluates hidden (content is not leaked on the
//! strength of an expression we cannot prove visible);
//! a missing property-list name or a reference to a deleted
//! object is ignored (visible), as the specification requires
//! for null/deleted OCMD entries; `/AS` categories other
//! than View (Zoom/Language/User/…) and Print/Export events
//! are not applied to on-screen extraction/rendering and are
//! warned about. Print and Export `/AS` applications are
//! precomputed per configuration and applied only on the
//! print/export paths ([`OptionalContent::event_states`],
//! [`OptionalContent::with_event_applied`]): a Print event
//! with `/Category [/Print]` applies each listed group's
//! `/Usage /Print /PrintState`, an Export event likewise
//! `/ExportState`; on-screen View state is untouched, and
//! session view toggles do not carry into print/export
//! (the event application is the document's instruction
//! for that output). Alternate `/Configs` configurations are
//! parsed in full (name, `/BaseState`, `/ON`/`/OFF`, `/AS`,
//! `/Locked`, `/RBGroups`, `/Intent`, `/Order`); the default
//! `/D` governs on open, and the Layers panel can select an
//! alternate for the session
//! ([`OptionalContent::select_configuration`]). Applying a
//! configuration whose `/BaseState` is `/Unchanged` keeps
//! the current ON/OFF states for groups its `/ON`/`/OFF`
//! lists and `/AS` applications do not name, as the
//! specification requires; re-selecting the default always
//! recomputes from scratch, so Reset is exact. Selecting a
//! configuration drops session toggles made under the
//! previous one.
//!
//! The Layers panel toggles groups through session-only
//! overrides ([`OptionalContent::set_override`]): an override
//! replaces the default-configuration ON/OFF state for
//! extraction and rendering until reset or document close --
//! it is never written back to the file. Groups listed in
//! the default configuration's `/Locked` array refuse
//! overrides, intent-exempt groups (no matching `/Intent`)
//! cannot be hidden in this viewing context, and turning a
//! `/RBGroups` member ON turns its radio siblings OFF. The
//! panel lists groups in the configuration `/Order` display
//! tree when present: nested arrays become indented rows
//! under their text-string heading (a nested array headed by
//! a group reference, as some producers write parent layers,
//! indents the remaining entries under that group), and
//! registered groups `/Order` never mentions are appended
//! in registration order, as the specification requires.
//! Duplicate or unregistered `/Order` entries are skipped
//! with a warning; headings left with no groups under them
//! are dropped. Without `/Order` the panel falls back to
//! `/OCGs` registration order.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::scan::{decode_hex_bytes, decode_pdf_string, read_literal, unescape_name};

/// Deepest `/VE` / OCMD nesting evaluated. Real expressions
/// nest a handful deep; the cap (with cycle detection) stops
/// a self-referencing membership dictionary from recursing
/// forever. Past the cap the expression is unsupported and
/// evaluates hidden, with a warning.
const MAX_EXPRESSION_DEPTH: usize = 50;
/// Cap on distinct warnings retained (a hostile file must not
/// grow the list without bound; warnings are deduplicated).
const MAX_WARNINGS: usize = 64;
/// Cap on alternate `/Configs` configurations retained (a
/// hostile file must not make the panel build an unbounded
/// selector; entries past the cap are ignored with a
/// warning).
const MAX_CONFIGS: usize = 64;
/// Cap on `/Order` tree nodes walked (a hostile file must not
/// make the panel build an unbounded row list; entries past
/// the cap are skipped with a warning and their groups are
/// appended as unlisted).
const MAX_ORDER_NODES: usize = 8192;

/// One registered optional content group, in `/OCGs` order.
#[derive(Clone, Debug, PartialEq)]
pub struct OptionalContentGroup {
    /// Indirect object number of the group dictionary.
    pub object: u32,
    /// `/Name`, for a layers UI; empty when absent/malformed.
    pub name: String,
    /// Raw ON/OFF state from the default configuration.
    pub on: bool,
    /// Effective visibility in the viewing context: `on`, or
    /// true when the group's intent does not match the
    /// configuration intent (the group then has no effect).
    pub visible: bool,
    /// `/Intent` names (default `["View"]`).
    pub intents: Vec<String>,
    /// Listed in the default configuration's `/Locked`
    /// array: the reader must not let the user toggle it.
    pub locked: bool,
}

/// One row of the Layers panel display tree, built from the
/// default configuration's `/Order` array (see module docs).
/// `path` holds the heading (or parent-group) labels above
/// the row, outermost first, so a toggle's accessible name
/// can say which group it belongs to; `depth` is the
/// indentation level (`path.len()` except for unlabelled
/// nested arrays, which indent without adding a label).
#[derive(Clone, Debug, PartialEq)]
pub enum LayerDisplayRow {
    /// A text-string heading from a nested `/Order` array.
    /// Headings are presentation only: not toggleable, and
    /// keyboard traversal skips them.
    Heading {
        label: String,
        depth: usize,
        path: Vec<String>,
    },
    /// A registered group; `index` is its position in
    /// [`OptionalContent::groups`].
    Group {
        index: usize,
        depth: usize,
        path: Vec<String>,
    },
}

impl LayerDisplayRow {
    pub fn depth(&self) -> usize {
        match self {
            LayerDisplayRow::Heading { depth, .. } | LayerDisplayRow::Group { depth, .. } => *depth,
        }
    }

    pub fn path(&self) -> &[String] {
        match self {
            LayerDisplayRow::Heading { path, .. } | LayerDisplayRow::Group { path, .. } => path,
        }
    }

    /// Group index for toggle rows, `None` for headings.
    pub fn group_index(&self) -> Option<usize> {
        match self {
            LayerDisplayRow::Group { index, .. } => Some(*index),
            LayerDisplayRow::Heading { .. } => None,
        }
    }

    pub fn heading_label(&self) -> Option<&str> {
        match self {
            LayerDisplayRow::Heading { label, .. } => Some(label),
            LayerDisplayRow::Group { .. } => None,
        }
    }
}

/// One selectable optional-content configuration: the
/// default (`/D`, always first) or an alternate from
/// `/Configs`. `name` is the configuration's `/Name`, or a
/// generated label when the file omits it; `creator` is
/// its `/Creator` when present. `display_name` is what a
/// selector should show: duplicate names are disambiguated
/// with the creator (`Name — Creator`), or a positional
/// suffix (`Name (2)`) when creators do not distinguish
/// them, so two same-named configurations never present
/// as identical rows.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerConfiguration {
    pub name: String,
    pub creator: Option<String>,
    pub display_name: String,
    pub is_default: bool,
}

/// An `/AS` usage-application event (ISO 32000 Table 99):
/// when the event occurs, the configuration's applications
/// for it set listed groups from their `/Usage` entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerEvent {
    View,
    Print,
    Export,
}

impl LayerEvent {
    pub fn name(&self) -> &'static str {
        match self {
            LayerEvent::View => "View",
            LayerEvent::Print => "Print",
            LayerEvent::Export => "Export",
        }
    }
    /// `/Usage` subdictionary key + state key for the event.
    fn usage_keys(&self) -> (&'static str, &'static str) {
        match self {
            LayerEvent::View => ("View", "ViewState"),
            LayerEvent::Print => ("Print", "PrintState"),
            LayerEvent::Export => ("Export", "ExportState"),
        }
    }
}

/// `/BaseState` of a configuration.
#[derive(Clone, Copy, Debug, PartialEq)]
enum BaseState {
    On,
    Off,
    /// Keep the states in effect when the configuration is
    /// applied (for the default on open, that is all-ON).
    Unchanged,
}

/// A parsed configuration, ready to apply: everything that
/// differs between configurations, precomputed at parse
/// time so switching needs no object resolver. `exceptions`
/// is the merged `/ON` + `/OFF` + View-`/AS` result;
/// `/RBGroups` exclusivity is applied over the merged
/// states at selection time (it depends on `/BaseState`).
#[derive(Clone, Debug)]
struct ConfigState {
    name: String,
    creator: Option<String>,
    is_default: bool,
    intents: Vec<String>,
    base: BaseState,
    exceptions: HashMap<u32, bool>,
    /// Print-event `/AS` result, merged over the viewing
    /// states only on the print path.
    print_exceptions: HashMap<u32, bool>,
    /// Export-event `/AS` result, likewise for export.
    export_exceptions: HashMap<u32, bool>,
    locked: HashSet<u32>,
    rb_groups: Vec<Vec<u32>>,
    display_rows: Vec<LayerDisplayRow>,
}

/// The document's optional-content model: registered groups
/// with their default-configuration states, plus warnings
/// accumulated while parsing and evaluating. Evaluation takes
/// `&self` (warnings use interior mutability) so the flat
/// extractor, the layout extractor and their form resolvers
/// can share one model without borrow fights.
#[derive(Clone, Debug, Default)]
pub struct OptionalContent {
    present: bool,
    groups: Vec<OptionalContentGroup>,
    /// Effective visibility by group object number.
    states: HashMap<u32, bool>,
    config_intents: Vec<String>,
    /// Parsed configurations, default first; empty when the
    /// catalog carries no `/OCProperties`.
    configs: Vec<ConfigState>,
    /// Index into `configs` of the configuration in effect.
    selected_config: usize,
    /// Warning prefix while parsing an alternate
    /// configuration, so its warnings name it.
    warn_prefix: String,
    /// Session-only user toggles by group object number,
    /// replacing the default-configuration state.
    overrides: HashMap<u32, bool>,
    /// `/RBGroups` radio-button sets, for toggle exclusivity.
    rb_groups: Vec<Vec<u32>>,
    /// Layers panel rows in `/Order` display order (headings
    /// plus every registered group exactly once).
    display_rows: Vec<LayerDisplayRow>,
    warnings: RefCell<Vec<String>>,
}

/// A parsed PDF value from dictionary text (the scan layer
/// stores object dictionaries as latin-1 text). Only the
/// shapes optional-content dictionaries use are modelled
/// precisely; anything else is `Other`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Null,
    Bool(bool),
    Name(String),
    Str(Vec<u8>),
    Array(Vec<Value>),
    Dict(Vec<(String, Value)>),
    Ref(u32),
    Other,
}

impl Value {
    pub(crate) fn as_dict(&self) -> Option<&[(String, Value)]> {
        match self {
            Value::Dict(d) => Some(d),
            _ => None,
        }
    }
    fn as_name(&self) -> Option<&str> {
        match self {
            Value::Name(n) => Some(n),
            _ => None,
        }
    }
}

pub(crate) fn dict_get<'a>(dict: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    dict.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Parse one PDF value from dictionary text. Returns `None`
/// on malformed input. Depth-capped; trailing content after
/// the value (a stream dictionary's `stream` keyword never
/// reaches here — the scan layer strips it) is ignored.
pub(crate) fn parse_value(text: &str) -> Option<Value> {
    let bytes: Vec<u8> = text.chars().map(|c| c as u32 as u8).collect();
    let mut parser = Parser {
        bytes: &bytes,
        pos: 0,
    };
    parser.value(0)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn skip_ws(&mut self) {
        loop {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b'%' {
                while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                    self.pos += 1;
                }
                continue;
            }
            break;
        }
    }

    fn keyword(&mut self) -> Option<String> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.bytes.len()
            && !self.bytes[self.pos].is_ascii_whitespace()
            && !matches!(
                self.bytes[self.pos],
                b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
            )
        {
            self.pos += 1;
        }
        if self.pos == start {
            return None;
        }
        Some(String::from_utf8_lossy(&self.bytes[start..self.pos]).into_owned())
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > 64 {
            return None;
        }
        self.skip_ws();
        let b = *self.bytes.get(self.pos)?;
        match b {
            b'<' if self.bytes.get(self.pos + 1) == Some(&b'<') => {
                self.pos += 2;
                let mut dict = Vec::new();
                loop {
                    self.skip_ws();
                    if self.bytes.get(self.pos) == Some(&b'>')
                        && self.bytes.get(self.pos + 1) == Some(&b'>')
                    {
                        self.pos += 2;
                        return Some(Value::Dict(dict));
                    }
                    let key = match self.value(depth + 1)? {
                        Value::Name(n) => n,
                        _ => return None,
                    };
                    let value = self.value(depth + 1)?;
                    dict.push((key, value));
                    if dict.len() > 4096 {
                        return None;
                    }
                }
            }
            b'<' => {
                self.pos += 1;
                let start = self.pos;
                while self.pos < self.bytes.len() && self.bytes[self.pos] != b'>' {
                    self.pos += 1;
                }
                let bytes = decode_hex_bytes(&self.bytes[start..self.pos]);
                self.pos += 1; // '>' (or past end; caller tolerates)
                Some(Value::Str(bytes))
            }
            b'[' => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_ws();
                    match self.bytes.get(self.pos) {
                        Some(b']') => {
                            self.pos += 1;
                            return Some(Value::Array(items));
                        }
                        None => return None,
                        _ => items.push(self.value(depth + 1)?),
                    }
                    if items.len() > 65536 {
                        return None;
                    }
                }
            }
            b'/' => {
                self.pos += 1;
                let start = self.pos;
                while self.pos < self.bytes.len()
                    && !self.bytes[self.pos].is_ascii_whitespace()
                    && !matches!(
                        self.bytes[self.pos],
                        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
                    )
                {
                    self.pos += 1;
                }
                let raw = String::from_utf8_lossy(&self.bytes[start..self.pos]).into_owned();
                Some(Value::Name(unescape_name(&raw)))
            }
            b'(' => {
                let (bytes, used) = read_literal(self.bytes, self.pos + 1);
                self.pos += 1 + used;
                Some(Value::Str(bytes))
            }
            _ => {
                let tok = self.keyword()?;
                match tok.as_str() {
                    "true" => return Some(Value::Bool(true)),
                    "false" => return Some(Value::Bool(false)),
                    "null" => return Some(Value::Null),
                    _ => {}
                }
                if let Ok(num) = tok.parse::<u32>() {
                    // Look ahead for "gen R".
                    let save = self.pos;
                    if let Some(gen) = self.keyword() {
                        if gen.parse::<u32>().is_ok() {
                            let save2 = self.pos;
                            if self.keyword().as_deref() == Some("R") {
                                return Some(Value::Ref(num));
                            }
                            self.pos = save2;
                        }
                    }
                    self.pos = save;
                }
                Some(Value::Other)
            }
        }
    }
}

/// Resolves an indirect object number to its dictionary text.
pub(crate) type ObjectResolver<'a> = dyn Fn(u32) -> Option<String> + 'a;

/// A configuration's `/Name`, when present and non-empty.
fn config_name(config: &[(String, Value)]) -> Option<String> {
    config_string(config, "Name")
}

/// A configuration's `/Creator`, when present and non-empty.
fn config_creator(config: &[(String, Value)]) -> Option<String> {
    config_string(config, "Creator")
}

fn config_string(config: &[(String, Value)], key: &str) -> Option<String> {
    match dict_get(config, key) {
        Some(Value::Str(bytes)) => {
            let name = decode_pdf_string(bytes).trim().to_string();
            (!name.is_empty()).then_some(name)
        }
        _ => None,
    }
}

impl OptionalContent {
    /// True when the catalog carries `/OCProperties`.
    pub fn is_present(&self) -> bool {
        self.present
    }

    /// Registered groups in `/OCGs` order, with effective
    /// viewing visibility under the default configuration.
    pub fn groups(&self) -> &[OptionalContentGroup] {
        &self.groups
    }

    /// Layers panel rows in display order: `/Order` headings
    /// and groups (indented by nesting), then any registered
    /// groups `/Order` did not mention, in registration
    /// order. Every registered group appears exactly once.
    pub fn display_rows(&self) -> &[LayerDisplayRow] {
        &self.display_rows
    }

    /// Group indices in display order (headings skipped) --
    /// the keyboard traversal order for the Layers panel.
    pub fn display_group_order(&self) -> Vec<usize> {
        self.display_rows
            .iter()
            .filter_map(LayerDisplayRow::group_index)
            .collect()
    }

    /// Number of alternate `/Configs` configurations.
    pub fn alternate_configs(&self) -> usize {
        self.configs.len().saturating_sub(1)
    }

    /// Selectable configurations, default first. Empty when
    /// the document has no optional content; a single entry
    /// means only the default configuration exists.
    pub fn configurations(&self) -> Vec<LayerConfiguration> {
        // Duplicate names (case-insensitive) get a creator
        // or positional suffix in display_name; the raw
        // name/creator stay available separately.
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut totals: HashMap<String, usize> = HashMap::new();
        for c in &self.configs {
            *totals.entry(c.name.to_lowercase()).or_default() += 1;
        }
        // Display names already handed out, so a creator
        // suffix that still collides falls back to position.
        let mut used: HashSet<String> = HashSet::new();
        self.configs
            .iter()
            .map(|c| {
                let key = c.name.to_lowercase();
                let occurrence = {
                    let n = seen.entry(key.clone()).or_default();
                    *n += 1;
                    *n
                };
                let mut display_name = if totals[&key] > 1 {
                    match &c.creator {
                        Some(creator) => format!("{} \u{2014} {creator}", c.name),
                        None => format!("{} ({occurrence})", c.name),
                    }
                } else {
                    c.name.clone()
                };
                if !used.insert(display_name.to_lowercase()) {
                    display_name = format!("{display_name} ({occurrence})");
                    used.insert(display_name.to_lowercase());
                }
                LayerConfiguration {
                    name: c.name.clone(),
                    creator: c.creator.clone(),
                    display_name,
                    is_default: c.is_default,
                }
            })
            .collect()
    }

    /// Index into [`Self::configurations`] of the
    /// configuration currently in effect (0 = default).
    pub fn selected_configuration(&self) -> usize {
        self.selected_config
    }

    /// Apply configuration `index` for this session:
    /// recomputes group ON/OFF states (`/BaseState`, then
    /// `/ON`/`/OFF`/`/AS` exceptions, then `/RBGroups`
    /// exclusivity), `/Locked`, configuration `/Intent` and
    /// the `/Order` display rows. Session toggles made under
    /// the previous configuration are dropped. Returns
    /// false -- changing nothing -- for an out-of-range
    /// index or the configuration already in effect. The
    /// file is never modified.
    pub fn select_configuration(&mut self, index: usize) -> bool {
        if index >= self.configs.len() || index == self.selected_config {
            return false;
        }
        // `/BaseState /Unchanged` keeps the states in effect
        // now; re-selecting the default recomputes from
        // all-ON so Reset restores the document exactly.
        let current: HashMap<u32, bool> = if index == 0 {
            HashMap::new()
        } else {
            self.groups.iter().map(|g| (g.object, g.on)).collect()
        };
        self.overrides.clear();
        self.apply_configuration(index, &current);
        true
    }

    /// Back to the default configuration with no session
    /// toggles. Returns true when anything was reset.
    pub fn reset_to_default(&mut self) -> bool {
        let had_overrides = self.has_overrides();
        if self.selected_config != 0 {
            self.select_configuration(0);
            true
        } else {
            self.clear_overrides() || had_overrides
        }
    }

    /// Raw ON/OFF state of every registered group under the
    /// selected configuration (before session toggles), for
    /// syncing the render engine.
    pub fn configuration_states(&self) -> Vec<(u32, bool)> {
        self.groups.iter().map(|g| (g.object, g.on)).collect()
    }

    /// `/Intent` names of the selected configuration.
    pub fn configuration_intents(&self) -> &[String] {
        &self.config_intents
    }

    /// Raw ON/OFF state of every registered group when
    /// `event` occurs: the selected configuration's states
    /// with that event's `/AS` applications merged over
    /// them. View returns the viewing states; Print/Export
    /// ignore session view toggles (see module docs).
    pub fn event_states(&self, event: LayerEvent) -> Vec<(u32, bool)> {
        let exceptions = self.configs.get(self.selected_config).map(|c| match event {
            LayerEvent::View => None,
            LayerEvent::Print => Some(&c.print_exceptions),
            LayerEvent::Export => Some(&c.export_exceptions),
        });
        self.groups
            .iter()
            .map(|g| {
                let on = exceptions
                    .flatten()
                    .and_then(|e| e.get(&g.object).copied())
                    .unwrap_or(g.on);
                (g.object, on)
            })
            .collect()
    }

    /// True when `event` would change any group's state
    /// versus the viewing configuration (print dialog /
    /// export status can say so honestly).
    pub fn event_changes_states(&self, event: LayerEvent) -> bool {
        self.event_states(event)
            .iter()
            .zip(&self.groups)
            .any(|((_, on), g)| *on != g.on)
    }

    /// A clone of this model with `event` applied: group
    /// states/visibility recomputed under the event (intent
    /// still exempts), session toggles dropped. Extraction
    /// under the clone yields the print/export text without
    /// disturbing the viewing model.
    pub fn with_event_applied(&self, event: LayerEvent) -> Self {
        let mut model = self.clone();
        model.overrides.clear();
        let states: HashMap<u32, bool> = self.event_states(event).into_iter().collect();
        let matches: Vec<bool> = model
            .groups
            .iter()
            .map(|g| model.intent_matches(&g.intents))
            .collect();
        for (group, matches) in model.groups.iter_mut().zip(matches) {
            group.on = states.get(&group.object).copied().unwrap_or(group.on);
            group.visible = !matches || group.on;
            model.states.insert(group.object, group.visible);
        }
        model
    }

    /// Deduplicated warnings from parsing/evaluation.
    pub fn warnings(&self) -> Vec<String> {
        self.warnings.borrow().clone()
    }

    /// Effective on-screen visibility of a group right now:
    /// the session override when one is set and the group's
    /// intent matches this viewing context, else the
    /// default-configuration visibility.
    pub fn effective_visible(&self, group: &OptionalContentGroup) -> bool {
        match self.overrides.get(&group.object) {
            Some(on) if self.intent_matches(&group.intents) => *on,
            _ => group.visible,
        }
    }

    /// True when the Layers panel may toggle this group:
    /// registered, not `/Locked`, and its intent matches the
    /// viewing context (an intent-exempt group cannot be
    /// hidden here, so offering a toggle would lie).
    pub fn is_toggleable(&self, group: &OptionalContentGroup) -> bool {
        !group.locked && self.intent_matches(&group.intents)
    }

    /// The session override for a group, when toggled.
    pub fn override_for(&self, object: u32) -> Option<bool> {
        self.overrides.get(&object).copied()
    }

    /// True when any group carries a session override.
    pub fn has_overrides(&self) -> bool {
        !self.overrides.is_empty()
    }

    /// Set (`Some(on)`) or clear (`None`) a group's session
    /// override. Returns false -- changing nothing -- for an
    /// unregistered, `/Locked` or intent-exempt group.
    /// Turning a radio-button member ON also overrides its
    /// unlocked siblings OFF, matching reader behaviour.
    pub fn set_override(&mut self, object: u32, on: Option<bool>) -> bool {
        let Some(group) = self.groups.iter().find(|g| g.object == object) else {
            return false;
        };
        if !self.is_toggleable(group) {
            return false;
        }
        match on {
            Some(on) => {
                self.overrides.insert(object, on);
                if on {
                    let siblings: Vec<u32> = self
                        .rb_groups
                        .iter()
                        .filter(|members| members.contains(&object))
                        .flat_map(|members| members.iter().copied())
                        .filter(|member| *member != object)
                        .collect();
                    for sibling in siblings {
                        let toggleable = self
                            .groups
                            .iter()
                            .find(|g| g.object == sibling)
                            .is_some_and(|g| self.is_toggleable(g));
                        if toggleable {
                            self.overrides.insert(sibling, false);
                        }
                    }
                }
            }
            None => {
                self.overrides.remove(&object);
            }
        }
        true
    }

    /// Drop every session override, back to the default
    /// configuration. Returns true when any were set.
    pub fn clear_overrides(&mut self) -> bool {
        let had = !self.overrides.is_empty();
        self.overrides.clear();
        had
    }

    pub(crate) fn warn(&self, message: String) {
        let message = if self.warn_prefix.is_empty() {
            message
        } else {
            format!("{}{message}", self.warn_prefix)
        };
        let mut warnings = self.warnings.borrow_mut();
        if warnings.len() < MAX_WARNINGS && !warnings.contains(&message) {
            warnings.push(message);
        }
    }

    /// Parse the catalog's `/OCProperties` (inline or
    /// referenced) and compute default-configuration states.
    pub(crate) fn from_catalog(catalog_dict: &str, resolve: &ObjectResolver<'_>) -> Self {
        let mut oc = OptionalContent {
            config_intents: vec!["View".to_string()],
            ..OptionalContent::default()
        };
        let Some(catalog) = parse_value(catalog_dict) else {
            return oc;
        };
        let Some(catalog) = catalog.as_dict() else {
            return oc;
        };
        let Some(props_value) = dict_get(catalog, "OCProperties") else {
            return oc;
        };
        oc.present = true;
        let Some(props) = oc.resolve_dict(props_value, resolve) else {
            oc.warn(
                "catalog /OCProperties is not a readable dictionary; \
                     optional-content visibility not applied"
                    .to_string(),
            );
            return oc;
        };

        // Registered groups.
        let mut group_dicts: Vec<(u32, Vec<(String, Value)>)> = Vec::new();
        match dict_get(&props, "OCGs") {
            Some(Value::Array(items)) => {
                let mut seen = HashSet::new();
                for item in items {
                    match item {
                        Value::Ref(num) => {
                            if !seen.insert(*num) {
                                oc.warn(format!(
                                    "optional content group {num} 0 R is registered twice in /OCGs"
                                ));
                                continue;
                            }
                            match oc.resolve_dict(item, resolve) {
                                Some(dict) => group_dicts.push((*num, dict)),
                                None => oc.warn(format!(
                                    "optional content group {num} 0 R in /OCGs is missing or unreadable"
                                )),
                            }
                        }
                        Value::Null => {}
                        _ => {
                            oc.warn("/OCGs entry is not an indirect reference; ignored".to_string())
                        }
                    }
                }
            }
            Some(_) => oc.warn("/OCProperties /OCGs is not an array; no groups registered".into()),
            None => oc.warn("/OCProperties has no /OCGs array; no groups registered".into()),
        }

        // Group metadata first: configuration parsing needs
        // names for /Order rows and dictionaries for /AS.
        for (num, dict) in &group_dicts {
            if dict_get(dict, "Type").and_then(Value::as_name) != Some("OCG") {
                oc.warn(format!(
                    "registered optional content object {num} 0 R has no /Type /OCG"
                ));
            }
            let name = match dict_get(dict, "Name") {
                Some(Value::Str(bytes)) => decode_pdf_string(bytes),
                _ => String::new(),
            };
            let intents = match dict_get(dict, "Intent") {
                Some(value) => name_list(value, resolve).unwrap_or_else(|| {
                    oc.warn(format!(
                        "group {num} 0 R /Intent is malformed; assuming /View"
                    ));
                    vec!["View".to_string()]
                }),
                None => vec!["View".to_string()],
            };
            oc.groups.push(OptionalContentGroup {
                object: *num,
                name,
                on: true,
                visible: true,
                intents,
                locked: false,
            });
        }

        // Configurations: the default /D first, then every
        // alternate in /Configs, each parsed in full so the
        // panel can switch without a resolver.
        let mut config_dicts: Vec<(String, bool, Vec<(String, Value)>)> = Vec::new();
        let default_config = match dict_get(&props, "D") {
            Some(value) => match oc.resolve_dict(value, resolve) {
                Some(dict) => dict,
                None => {
                    oc.warn(
                        "/OCProperties /D is not a readable dictionary; \
                         all groups start ON"
                            .into(),
                    );
                    Vec::new()
                }
            },
            None => {
                oc.warn(
                    "/OCProperties has no default configuration /D; all groups start ON".into(),
                );
                Vec::new()
            }
        };
        let default_name = config_name(&default_config).unwrap_or_else(|| "Default".into());
        config_dicts.push((default_name, true, default_config));
        if let Some(configs_value) = dict_get(&props, "Configs") {
            match oc.resolve_value(configs_value, resolve) {
                Value::Array(items) => {
                    for item in &items {
                        if config_dicts.len() > MAX_CONFIGS {
                            oc.warn(format!(
                                "/Configs lists more than {MAX_CONFIGS} configurations; \
                                 the rest are ignored"
                            ));
                            break;
                        }
                        match oc.resolve_dict(item, resolve) {
                            Some(dict) => {
                                let fallback = format!("Configuration {}", config_dicts.len());
                                let name = config_name(&dict).unwrap_or(fallback);
                                config_dicts.push((name, false, dict));
                            }
                            None => oc.warn(
                                "/Configs entry is not a readable dictionary; ignored".into(),
                            ),
                        }
                    }
                }
                Value::Null => {}
                _ => oc.warn("/OCProperties /Configs is not an array; ignored".into()),
            }
        }
        for (name, is_default, dict) in &config_dicts {
            oc.warn_prefix = if *is_default {
                String::new()
            } else {
                format!("configuration '{name}': ")
            };
            let state = oc.parse_configuration(name, *is_default, dict, &group_dicts, resolve);
            oc.configs.push(state);
        }
        oc.warn_prefix.clear();
        oc.apply_configuration(0, &HashMap::new());
        oc
    }

    /// Parse one configuration dictionary into its
    /// precomputed state (see [`ConfigState`]). Warnings go
    /// through `warn_prefix`, set by the caller.
    fn parse_configuration(
        &self,
        name: &str,
        is_default: bool,
        config: &[(String, Value)],
        group_dicts: &[(u32, Vec<(String, Value)>)],
        resolve: &ObjectResolver<'_>,
    ) -> ConfigState {
        let intents = match dict_get(config, "Intent") {
            Some(intent) => match name_list(intent, resolve) {
                Some(names) if !names.is_empty() => names,
                Some(_) => {
                    self.warn(
                        "configuration /Intent is empty; optional content has no effect".into(),
                    );
                    Vec::new()
                }
                None => {
                    self.warn("configuration /Intent is malformed; assuming /View".into());
                    vec!["View".to_string()]
                }
            },
            None => vec!["View".to_string()],
        };
        let base = match dict_get(config, "BaseState").and_then(Value::as_name) {
            None | Some("ON") => BaseState::On,
            Some("OFF") => BaseState::Off,
            Some("Unchanged") => BaseState::Unchanged,
            Some(other) => {
                self.warn(format!(
                    "configuration /BaseState /{other} is not ON/OFF/Unchanged; assuming ON"
                ));
                BaseState::On
            }
        };
        let registered: HashSet<u32> = group_dicts.iter().map(|(num, _)| *num).collect();
        let mut exceptions: HashMap<u32, bool> = HashMap::new();
        let on_list = self.ref_list(config, "ON", resolve);
        let off_list = self.ref_list(config, "OFF", resolve);
        for num in &on_list {
            if registered.contains(num) {
                exceptions.insert(*num, true);
            } else {
                self.warn(format!(
                    "configuration /ON lists unregistered group {num} 0 R"
                ));
            }
        }
        for num in &off_list {
            if on_list.contains(num) {
                self.warn(format!("group {num} 0 R is in both /ON and /OFF; OFF wins"));
            }
            if registered.contains(num) {
                exceptions.insert(*num, false);
            } else {
                self.warn(format!(
                    "configuration /OFF lists unregistered group {num} 0 R"
                ));
            }
        }
        // /AS usage applications: View merges over the
        // /ON//OFF exceptions; Print/Export are precomputed
        // for their output paths only.
        let mut print_exceptions: HashMap<u32, bool> = HashMap::new();
        let mut export_exceptions: HashMap<u32, bool> = HashMap::new();
        if let Some(Value::Array(apps)) = dict_get(config, "AS") {
            for app in apps {
                self.apply_usage_application(
                    app,
                    group_dicts,
                    &mut exceptions,
                    &mut print_exceptions,
                    &mut export_exceptions,
                    resolve,
                );
            }
        }
        let locked: HashSet<u32> = self
            .ref_list(config, "Locked", resolve)
            .into_iter()
            .collect();
        let mut rb_groups = Vec::new();
        if let Some(Value::Array(groups)) = dict_get(config, "RBGroups") {
            for rb in groups {
                if let Value::Array(items) = rb {
                    rb_groups.push(
                        items
                            .iter()
                            .filter_map(|item| match item {
                                Value::Ref(num) => Some(*num),
                                _ => None,
                            })
                            .collect::<Vec<_>>(),
                    );
                }
            }
        }
        let display_rows = self.build_display_rows(config, resolve);
        ConfigState {
            name: name.to_string(),
            creator: config_creator(config),
            is_default,
            intents,
            base,
            exceptions,
            print_exceptions,
            export_exceptions,
            locked,
            rb_groups,
            display_rows,
        }
    }

    /// Make configuration `index` the one in effect,
    /// recomputing group states over `current` ON/OFF states
    /// (only consulted for `/BaseState /Unchanged`).
    fn apply_configuration(&mut self, index: usize, current: &HashMap<u32, bool>) {
        let Some(config) = self.configs.get(index).cloned() else {
            return;
        };
        self.selected_config = index;
        self.config_intents = config.intents.clone();
        self.rb_groups = config.rb_groups.clone();
        self.display_rows = config.display_rows.clone();
        let mut on_state: HashMap<u32, bool> = self
            .groups
            .iter()
            .map(|g| {
                let base = match config.base {
                    BaseState::On => true,
                    BaseState::Off => false,
                    BaseState::Unchanged => current.get(&g.object).copied().unwrap_or(true),
                };
                (
                    g.object,
                    config.exceptions.get(&g.object).copied().unwrap_or(base),
                )
            })
            .collect();
        // /RBGroups radio-button exclusivity: first ON
        // member wins.
        for members in &config.rb_groups {
            let mut kept_on = false;
            for num in members {
                if on_state.get(num) == Some(&true) {
                    if kept_on {
                        on_state.insert(*num, false);
                        let prefix = if config.is_default {
                            String::new()
                        } else {
                            format!("configuration '{}': ", config.name)
                        };
                        self.warn(format!(
                            "{prefix}radio-button group has several ON members; \
                             {num} 0 R turned OFF"
                        ));
                    } else {
                        kept_on = true;
                    }
                }
            }
        }
        let intent_matches: Vec<bool> = self
            .groups
            .iter()
            .map(|g| self.intent_matches(&g.intents))
            .collect();
        for (group, matches) in self.groups.iter_mut().zip(intent_matches) {
            group.on = on_state.get(&group.object).copied().unwrap_or(true);
            group.locked = config.locked.contains(&group.object);
            group.visible = !matches || group.on;
            self.states.insert(group.object, group.visible);
        }
    }

    /// Build the Layers panel rows from a configuration's
    /// `/Order` array (see module docs).
    /// Groups are already registered when this runs, so
    /// entries resolve against `self.groups`.
    fn build_display_rows(
        &self,
        config: &[(String, Value)],
        resolve: &ObjectResolver<'_>,
    ) -> Vec<LayerDisplayRow> {
        let mut rows: Vec<LayerDisplayRow> = Vec::new();
        let mut seen: HashSet<usize> = HashSet::new();
        if let Some(order) = dict_get(config, "Order") {
            match self.resolve_value(order, resolve) {
                Value::Array(items) => {
                    let mut budget = MAX_ORDER_NODES;
                    self.walk_order(&items, 0, &[], &mut rows, &mut seen, &mut budget, resolve);
                }
                Value::Null => {}
                _ => self.warn(
                    "configuration /Order is not an array; \
                     layers listed in registration order"
                        .into(),
                ),
            }
        }
        // Drop headings with no group under them (an empty
        // collection, or one whose groups were all skipped).
        let mut kept: Vec<LayerDisplayRow> = Vec::with_capacity(rows.len());
        for (i, row) in rows.iter().enumerate() {
            if let LayerDisplayRow::Heading { depth, .. } = row {
                let has_group = rows[i + 1..]
                    .iter()
                    .take_while(|next| next.depth() > *depth)
                    .any(|next| next.group_index().is_some());
                if !has_group {
                    continue;
                }
            }
            kept.push(row.clone());
        }
        // Registered groups /Order never mentioned are
        // appended in registration order.
        for index in 0..self.groups.len() {
            if seen.insert(index) {
                kept.push(LayerDisplayRow::Group {
                    index,
                    depth: 0,
                    path: Vec::new(),
                });
            }
        }
        kept
    }

    /// Walk one `/Order` array level, appending rows.
    #[allow(clippy::too_many_arguments)]
    fn walk_order(
        &self,
        items: &[Value],
        depth: usize,
        path: &[String],
        rows: &mut Vec<LayerDisplayRow>,
        seen: &mut HashSet<usize>,
        budget: &mut usize,
        resolve: &ObjectResolver<'_>,
    ) {
        for item in items {
            if *budget == 0 {
                self.warn(
                    "configuration /Order is very large; \
                     remaining entries ignored"
                        .into(),
                );
                return;
            }
            *budget -= 1;
            match item {
                Value::Ref(num) => match self.groups.iter().position(|g| g.object == *num) {
                    Some(index) => self.push_order_group(index, depth, path, rows, seen),
                    None => match self.resolve_value(item, resolve) {
                        // A nested array or heading string
                        // reached through a reference.
                        Value::Array(nested) => self
                            .walk_order_nested(&nested, depth, path, rows, seen, budget, resolve),
                        Value::Str(bytes) => self.push_order_heading(&bytes),
                        _ => self.warn(format!(
                            "/Order lists unregistered group {num} 0 R; skipped"
                        )),
                    },
                },
                Value::Array(nested) => {
                    self.walk_order_nested(nested, depth, path, rows, seen, budget, resolve)
                }
                Value::Str(bytes) => self.push_order_heading(bytes),
                Value::Null => {}
                _ => self.warn(
                    "/Order entry is not a group reference, heading or nested array; skipped"
                        .into(),
                ),
            }
        }
    }

    /// Walk a nested `/Order` array: a leading text string is
    /// the collection heading, a leading group reference is a
    /// parent layer; either way the remaining entries indent
    /// one level under it. An unlabelled nested array indents
    /// its entries without adding a heading or path label.
    #[allow(clippy::too_many_arguments)]
    fn walk_order_nested(
        &self,
        items: &[Value],
        depth: usize,
        path: &[String],
        rows: &mut Vec<LayerDisplayRow>,
        seen: &mut HashSet<usize>,
        budget: &mut usize,
        resolve: &ObjectResolver<'_>,
    ) {
        let Some((first, rest)) = items.split_first() else {
            return;
        };
        match first {
            Value::Str(bytes) => {
                let label = decode_pdf_string(bytes).trim().to_string();
                if label.is_empty() {
                    self.warn("/Order heading is empty; its layers are listed ungrouped".into());
                    self.walk_order(rest, depth, path, rows, seen, budget, resolve);
                } else {
                    rows.push(LayerDisplayRow::Heading {
                        label: label.clone(),
                        depth,
                        path: path.to_vec(),
                    });
                    let mut child_path = path.to_vec();
                    child_path.push(label);
                    self.walk_order(rest, depth + 1, &child_path, rows, seen, budget, resolve);
                }
            }
            Value::Ref(num) => match self.groups.iter().position(|g| g.object == *num) {
                Some(index) => {
                    self.push_order_group(index, depth, path, rows, seen);
                    let name = &self.groups[index].name;
                    let label = if name.trim().is_empty() {
                        format!("Layer {num} 0 R")
                    } else {
                        name.clone()
                    };
                    let mut child_path = path.to_vec();
                    child_path.push(label);
                    self.walk_order(rest, depth + 1, &child_path, rows, seen, budget, resolve);
                }
                None => {
                    self.walk_order(items, depth + 1, path, rows, seen, budget, resolve);
                }
            },
            _ => {
                self.walk_order(items, depth + 1, path, rows, seen, budget, resolve);
            }
        }
    }

    fn push_order_group(
        &self,
        index: usize,
        depth: usize,
        path: &[String],
        rows: &mut Vec<LayerDisplayRow>,
        seen: &mut HashSet<usize>,
    ) {
        if seen.insert(index) {
            rows.push(LayerDisplayRow::Group {
                index,
                depth,
                path: path.to_vec(),
            });
        } else {
            self.warn(format!(
                "/Order lists group {} 0 R more than once; later entries skipped",
                self.groups[index].object
            ));
        }
    }

    /// A heading string is only meaningful as the first
    /// element of a nested array (handled in
    /// [`Self::walk_order_nested`]); anywhere else it names
    /// no collection, so it is skipped with a warning.
    fn push_order_heading(&self, bytes: &[u8]) {
        let label = decode_pdf_string(bytes).trim().to_string();
        if label.is_empty() {
            self.warn("/Order heading is empty; skipped".into());
        } else {
            self.warn(format!(
                "/Order heading '{label}' is not the first element of a nested array; skipped"
            ));
        }
    }

    fn intent_matches(&self, group_intents: &[String]) -> bool {
        if self.config_intents.is_empty() {
            return false;
        }
        group_intents.iter().any(|intent| {
            intent == "All"
                || self
                    .config_intents
                    .iter()
                    .any(|config| config == "All" || config == intent)
        })
    }

    fn apply_usage_application(
        &self,
        app: &Value,
        group_dicts: &[(u32, Vec<(String, Value)>)],
        view_state: &mut HashMap<u32, bool>,
        print_state: &mut HashMap<u32, bool>,
        export_state: &mut HashMap<u32, bool>,
        resolve: &ObjectResolver<'_>,
    ) {
        let Some(app) = self.resolve_dict(app, resolve) else {
            self.warn("/AS usage application is not a readable dictionary; ignored".into());
            return;
        };
        let event = match dict_get(&app, "Event").and_then(Value::as_name) {
            Some("View") => LayerEvent::View,
            Some("Print") => LayerEvent::Print,
            Some("Export") => LayerEvent::Export,
            other => {
                self.warn(format!(
                    "/AS usage application has unsupported /Event {}; ignored",
                    other
                        .map(|n| format!("/{n}"))
                        .unwrap_or_else(|| "(missing)".into())
                ));
                return;
            }
        };
        let categories = match dict_get(&app, "Category") {
            Some(value) => name_list(value, resolve).unwrap_or_default(),
            None => Vec::new(),
        };
        for category in &categories {
            if category != event.name() {
                self.warn(format!(
                    "/AS {} application category /{category} is not evaluated \
                     (only /{} usage recommendations are applied)",
                    event.name(),
                    event.name()
                ));
            }
        }
        if !categories.iter().any(|c| c == event.name()) {
            return;
        }
        let Some(Value::Array(members)) = dict_get(&app, "OCGs") else {
            self.warn(format!(
                "/AS {} application lists no /OCGs; no groups automatically managed",
                event.name()
            ));
            return;
        };
        let (usage_key, state_key) = event.usage_keys();
        let target = match event {
            LayerEvent::View => view_state,
            LayerEvent::Print => print_state,
            LayerEvent::Export => export_state,
        };
        for member in members {
            let Value::Ref(num) = member else { continue };
            let Some((_, group)) = group_dicts.iter().find(|(n, _)| n == num) else {
                self.warn(format!(
                    "/AS {} application lists unregistered group {num} 0 R",
                    event.name()
                ));
                continue;
            };
            let state = dict_get(group, "Usage")
                .and_then(|usage| self.resolve_dict(usage, resolve))
                .and_then(|usage| {
                    dict_get(&usage, usage_key).and_then(|u| self.resolve_dict(u, resolve))
                })
                .and_then(|u| {
                    dict_get(&u, state_key)
                        .and_then(Value::as_name)
                        .map(str::to_string)
                });
            match state.as_deref() {
                Some("ON") => {
                    target.insert(*num, true);
                }
                Some("OFF") => {
                    target.insert(*num, false);
                }
                Some(other) => self.warn(format!(
                    "group {num} 0 R /Usage /{usage_key} /{state_key} /{other} is not ON/OFF; ignored"
                )),
                None => {}
            }
        }
    }

    /// Reference list under `key` (array of refs, or a single
    /// ref); nulls ignored, anything else warned about.
    fn ref_list(
        &self,
        dict: &[(String, Value)],
        key: &str,
        resolve: &ObjectResolver<'_>,
    ) -> Vec<u32> {
        let Some(value) = dict_get(dict, key) else {
            return Vec::new();
        };
        let value = self.resolve_value(value, resolve);
        match value {
            Value::Array(items) => items
                .iter()
                .filter_map(|item| match item {
                    Value::Ref(num) => Some(*num),
                    Value::Null => None,
                    _ => {
                        self.warn(format!(
                            "/{key} entry is not an indirect reference; ignored"
                        ));
                        None
                    }
                })
                .collect(),
            Value::Ref(num) => vec![num],
            Value::Null => Vec::new(),
            _ => {
                self.warn(format!("/{key} is not an array of references; ignored"));
                Vec::new()
            }
        }
    }

    /// Follow indirect references (bounded) to a direct value.
    pub(crate) fn resolve_value(&self, value: &Value, resolve: &ObjectResolver<'_>) -> Value {
        let mut current = value.clone();
        for _ in 0..16 {
            match current {
                Value::Ref(num) => match resolve(num).and_then(|text| parse_value(&text)) {
                    Some(next) => current = next,
                    None => return Value::Null,
                },
                other => return other,
            }
        }
        Value::Null
    }

    pub(crate) fn resolve_dict(
        &self,
        value: &Value,
        resolve: &ObjectResolver<'_>,
    ) -> Option<Vec<(String, Value)>> {
        match self.resolve_value(value, resolve) {
            Value::Dict(dict) => Some(dict),
            _ => None,
        }
    }

    /// Visibility of an `/OC` value: a group reference, an
    /// inline group/membership dictionary, or a reference to
    /// either. Missing/deleted references are visible (no
    /// effect); malformed membership expressions are hidden
    /// with a warning (see module docs).
    pub(crate) fn visibility_of_value(&self, value: &Value, resolve: &ObjectResolver<'_>) -> bool {
        let mut seen = HashSet::new();
        self.eval_value(value, resolve, 0, &mut seen)
            .unwrap_or(true)
    }

    /// Visibility of an inline marked-content property
    /// dictionary: either the dictionary itself is a group /
    /// membership dictionary, or it carries an `/OC` entry
    /// naming one.
    pub(crate) fn visibility_of_property_dict_text(
        &self,
        text: &str,
        resolve: &ObjectResolver<'_>,
    ) -> bool {
        let Some(value) = parse_value(text) else {
            self.warn("marked-content property dictionary is malformed; treated as visible".into());
            return true;
        };
        if let Some(dict) = value.as_dict() {
            let is_oc = matches!(
                dict_get(dict, "Type").and_then(Value::as_name),
                Some("OCG") | Some("OCMD")
            ) || dict_get(dict, "OCGs").is_some()
                || dict_get(dict, "VE").is_some();
            if !is_oc {
                if let Some(oc) = dict_get(dict, "OC") {
                    return self.visibility_of_value(oc, resolve);
                }
            }
        }
        self.visibility_of_value(&value, resolve)
    }

    /// Visibility named by a dictionary's `/OC` entry (a Form
    /// XObject dictionary, say); absent entry = visible.
    pub(crate) fn visibility_of_dict_oc_entry(
        &self,
        dict_text: &str,
        resolve: &ObjectResolver<'_>,
    ) -> bool {
        let Some(value) = parse_value(dict_text) else {
            return true;
        };
        let Some(dict) = value.as_dict() else {
            return true;
        };
        match dict_get(dict, "OC") {
            Some(oc) => self.visibility_of_value(oc, resolve),
            None => true,
        }
    }

    /// `None` = no effect (null/deleted/not optional content);
    /// callers that need a verdict treat that as visible,
    /// while OCMD policy evaluation ignores such entries.
    fn eval_value(
        &self,
        value: &Value,
        resolve: &ObjectResolver<'_>,
        depth: usize,
        seen: &mut HashSet<u32>,
    ) -> Option<bool> {
        if depth > MAX_EXPRESSION_DEPTH {
            self.warn(
                "optional-content visibility expression nested too deeply; treated as hidden"
                    .into(),
            );
            return Some(false);
        }
        match value {
            Value::Null => None,
            Value::Ref(num) => {
                if let Some(group) = self.groups.iter().find(|g| g.object == *num) {
                    return Some(self.effective_visible(group));
                }
                if let Some(visible) = self.states.get(num) {
                    return Some(*visible);
                }
                if !seen.insert(*num) {
                    self.warn(format!(
                        "optional-content membership reference {num} 0 R is cyclic; treated as hidden"
                    ));
                    return Some(false);
                }
                let resolved = resolve(*num).and_then(|text| parse_value(&text));
                let result = match resolved {
                    Some(dict_value) => {
                        let result = self.eval_dict_value(&dict_value, resolve, depth + 1, seen);
                        if result.is_none() {
                            // An unregistered group dictionary: it
                            // cannot be in /ON or /OFF, so it is
                            // ON unless its intent exempts it
                            // (also visible). Warn once.
                            self.warn(format!(
                                "optional content group {num} 0 R is not registered in /OCProperties; treated as ON"
                            ));
                            Some(true)
                        } else {
                            result
                        }
                    }
                    None => None, // deleted/missing: no effect
                };
                seen.remove(num);
                result
            }
            Value::Dict(_) => self.eval_dict_value(value, resolve, depth, seen),
            _ => {
                self.warn("optional-content value is not a group or membership dictionary; treated as visible".into());
                Some(true)
            }
        }
    }

    fn eval_dict_value(
        &self,
        value: &Value,
        resolve: &ObjectResolver<'_>,
        depth: usize,
        seen: &mut HashSet<u32>,
    ) -> Option<bool> {
        let dict = value.as_dict()?;
        match dict_get(dict, "Type").and_then(Value::as_name) {
            Some("OCG") => {
                // Inline (or unregistered) group: no configured
                // state can name it, so ON; intent can only
                // exempt it, which is also visible.
                Some(true)
            }
            Some("OCMD") => Some(self.eval_ocmd(dict, resolve, depth, seen)),
            _ if dict_get(dict, "OCGs").is_some() || dict_get(dict, "VE").is_some() => {
                self.warn("optional content membership dictionary has no /Type /OCMD".into());
                Some(self.eval_ocmd(dict, resolve, depth, seen))
            }
            _ => None,
        }
    }

    fn eval_ocmd(
        &self,
        dict: &[(String, Value)],
        resolve: &ObjectResolver<'_>,
        depth: usize,
        seen: &mut HashSet<u32>,
    ) -> bool {
        if let Some(ve) = dict_get(dict, "VE") {
            let ve = self.resolve_value(ve, resolve);
            return self.eval_expression(&ve, resolve, depth + 1, seen);
        }
        let policy = dict_get(dict, "P").and_then(Value::as_name);
        if let Some(other) = policy {
            if !matches!(other, "AnyOn" | "AllOn" | "AnyOff" | "AllOff") {
                self.warn(format!(
                    "optional content membership /P /{other} is not a known policy; treated as hidden"
                ));
                return false;
            }
        }
        let mut states: Vec<bool> = Vec::new();
        match dict_get(dict, "OCGs") {
            Some(Value::Array(items)) => {
                for item in items {
                    if let Some(visible) = self.eval_value(item, resolve, depth + 1, seen) {
                        states.push(visible);
                    }
                }
            }
            Some(single) => {
                if let Some(visible) = self.eval_value(single, resolve, depth + 1, seen) {
                    states.push(visible);
                }
            }
            None => {}
        }
        if states.is_empty() {
            // No groups (or only null/deleted): no effect.
            return true;
        }
        match policy {
            Some("AllOn") => states.iter().all(|v| *v),
            Some("AnyOff") => states.iter().any(|v| !*v),
            Some("AllOff") => states.iter().all(|v| !*v),
            _ => states.iter().any(|v| *v), // AnyOn (default)
        }
    }

    fn eval_expression(
        &self,
        value: &Value,
        resolve: &ObjectResolver<'_>,
        depth: usize,
        seen: &mut HashSet<u32>,
    ) -> bool {
        if depth > MAX_EXPRESSION_DEPTH {
            self.warn(
                "optional-content /VE expression nested too deeply; treated as hidden".into(),
            );
            return false;
        }
        let Value::Array(items) = value else {
            self.warn("optional-content /VE is not an array; treated as hidden".into());
            return false;
        };
        let Some(operator) = items.first().and_then(Value::as_name) else {
            self.warn(
                "optional-content /VE does not start with /And, /Or or /Not; treated as hidden"
                    .into(),
            );
            return false;
        };
        if !matches!(operator, "And" | "Or" | "Not") {
            self.warn(format!(
                "optional-content /VE operator /{operator} is unsupported; treated as hidden"
            ));
            return false;
        }
        let operands = &items[1..];
        if operands.is_empty() || (operator == "Not" && operands.len() != 1) {
            self.warn(format!(
                "optional-content /VE /{operator} has {} operand(s); treated as hidden",
                operands.len()
            ));
            return false;
        }
        let mut values = Vec::with_capacity(operands.len());
        for operand in operands {
            let value = match operand {
                Value::Array(_) => self.eval_expression(operand, resolve, depth + 1, seen),
                Value::Ref(_) | Value::Dict(_) => {
                    match self.eval_value(operand, resolve, depth + 1, seen) {
                        Some(visible) => visible,
                        None => {
                            self.warn(
                                "optional-content /VE operand is missing or deleted; treated as hidden"
                                    .into(),
                            );
                            return false;
                        }
                    }
                }
                _ => {
                    self.warn(
                        "optional-content /VE operand is not a group, membership dictionary or nested expression; treated as hidden"
                            .into(),
                    );
                    return false;
                }
            };
            values.push(value);
        }
        match operator {
            "And" => values.iter().all(|v| *v),
            "Or" => values.iter().any(|v| *v),
            _ => !values[0], // Not
        }
    }
}

/// Name or array-of-names value (`/Intent`, `/Category`),
/// following references. `None` when malformed.
fn name_list(value: &Value, resolve: &ObjectResolver<'_>) -> Option<Vec<String>> {
    let resolved;
    let value = match value {
        Value::Ref(num) => {
            resolved = resolve(*num).and_then(|text| parse_value(&text))?;
            &resolved
        }
        other => other,
    };
    match value {
        Value::Name(name) => Some(vec![name.clone()]),
        Value::Array(items) => {
            let mut names = Vec::new();
            for item in items {
                match item {
                    Value::Name(name) => names.push(name.clone()),
                    Value::Ref(num) => match resolve(*num).and_then(|text| parse_value(&text)) {
                        Some(Value::Name(name)) => names.push(name),
                        _ => return None,
                    },
                    _ => return None,
                }
            }
            Some(names)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(objects: &[(u32, &str)], catalog: &str) -> OptionalContent {
        let map: HashMap<u32, String> = objects
            .iter()
            .map(|(n, text)| (*n, text.to_string()))
            .collect();
        OptionalContent::from_catalog(catalog, &|num| map.get(&num).cloned())
    }

    #[test]
    fn base_state_on_off_and_intent() {
        let objects = [
            (6, "<< /Type /OCG /Name (On) >>"),
            (7, "<< /Type /OCG /Name (Off) >>"),
            (8, "<< /Type /OCG /Name (Design) /Intent /Design >>"),
            (9, "<< /Type /OCG /Name (Plain) >>"),
        ];
        let catalog = "<< /Type /Catalog /OCProperties << /OCGs [6 0 R 7 0 R 8 0 R 9 0 R] \
                       /D << /BaseState /OFF /ON [6 0 R] /OFF [7 0 R 8 0 R] >> >> >>";
        let oc = model(&objects, catalog);
        assert!(oc.is_present());
        let visible: Vec<bool> = oc.groups().iter().map(|g| g.visible).collect();
        // On: listed ON. Off: listed OFF. Design: OFF but
        // intent-exempt in the View context. Plain: BaseState OFF.
        assert_eq!(visible, [true, false, true, false]);
        assert_eq!(oc.groups()[0].name, "On");
        assert!(!oc.groups()[2].on && oc.groups()[2].visible);
        assert!(oc.warnings().is_empty(), "{:?}", oc.warnings());
    }

    #[test]
    fn ocmd_policies_ve_and_unsupported_expression() {
        let objects = [
            (6, "<< /Type /OCG /Name (On) >>"),
            (7, "<< /Type /OCG /Name (Off) >>"),
            (10, "<< /Type /OCMD /OCGs [6 0 R 7 0 R] /P /AllOn >>"),
            (11, "<< /Type /OCMD /OCGs [6 0 R 7 0 R] /P /AnyOff >>"),
            (12, "<< /Type /OCMD /VE [/Or 7 0 R [/Not 6 0 R]] >>"),
            (
                13,
                "<< /Type /OCMD /VE [/Xor 6 0 R 7 0 R] /OCGs [6 0 R] /P /AnyOn >>",
            ),
            (14, "<< /Type /OCMD /OCGs [99 0 R null] >>"),
            (15, "<< /Type /OCMD /OCGs [6 0 R] /P /Sometimes >>"),
        ];
        let catalog = "<< /OCProperties << /OCGs [6 0 R 7 0 R] \
                       /D << /BaseState /ON /OFF [7 0 R] >> >> >>";
        let oc = model(&objects, catalog);
        let map: HashMap<u32, String> = objects
            .iter()
            .map(|(n, text)| (*n, text.to_string()))
            .collect();
        let resolve = |num: u32| map.get(&num).cloned();
        assert!(!oc.visibility_of_value(&Value::Ref(10), &resolve), "AllOn");
        assert!(oc.visibility_of_value(&Value::Ref(11), &resolve), "AnyOff");
        assert!(
            !oc.visibility_of_value(&Value::Ref(12), &resolve),
            "VE Or/Not"
        );
        assert!(
            !oc.visibility_of_value(&Value::Ref(13), &resolve),
            "unsupported VE operator hides, no policy fallback"
        );
        assert!(
            oc.visibility_of_value(&Value::Ref(14), &resolve),
            "only deleted/null groups: no effect"
        );
        assert!(
            !oc.visibility_of_value(&Value::Ref(15), &resolve),
            "unknown policy"
        );
        let warnings = oc.warnings();
        assert!(warnings.iter().any(|w| w.contains("/Xor")), "{warnings:?}");
        assert!(
            warnings.iter().any(|w| w.contains("/Sometimes")),
            "{warnings:?}"
        );
    }

    #[test]
    fn overrides_locked_intent_and_radio_toggles() {
        let objects = [
            (6, "<< /Type /OCG /Name (Base) >>"),
            (7, "<< /Type /OCG /Name (Draft) >>"),
            (8, "<< /Type /OCG /Name (Frame) >>"),
            (9, "<< /Type /OCG /Name (Design) /Intent /Design >>"),
            (10, "<< /Type /OCG /Name (Radio A) >>"),
            (11, "<< /Type /OCG /Name (Radio B) >>"),
            (12, "<< /Type /OCMD /OCGs [6 0 R 7 0 R] /P /AllOn >>"),
        ];
        let catalog = "<< /OCProperties << /OCGs [6 0 R 7 0 R 8 0 R 9 0 R 10 0 R 11 0 R] \
                       /D << /BaseState /ON /OFF [7 0 R 9 0 R 11 0 R] /Locked [8 0 R] \
                       /RBGroups [[10 0 R 11 0 R]] >> >> >>";
        let mut oc = model(&objects, catalog);
        let map: HashMap<u32, String> = objects
            .iter()
            .map(|(n, text)| (*n, text.to_string()))
            .collect();
        let resolve = |num: u32| map.get(&num).cloned();
        let eff = |oc: &OptionalContent| -> Vec<bool> {
            oc.groups()
                .iter()
                .map(|g| oc.effective_visible(g))
                .collect()
        };
        assert_eq!(eff(&oc), [true, false, true, true, true, false]);
        assert!(oc.groups()[2].locked);
        assert!(
            !oc.visibility_of_value(&Value::Ref(12), &resolve),
            "AllOn draft off"
        );

        // Toggle the hidden draft on: membership follows.
        assert!(oc.set_override(7, Some(true)));
        assert_eq!(eff(&oc), [true, true, true, true, true, false]);
        assert!(oc.visibility_of_value(&Value::Ref(12), &resolve));
        assert_eq!(oc.override_for(7), Some(true));
        assert!(oc.has_overrides());

        // Locked and intent-exempt groups refuse; unknown too.
        assert!(!oc.set_override(8, Some(false)), "locked");
        assert!(!oc.set_override(9, Some(false)), "intent-exempt");
        assert!(!oc.set_override(99, Some(true)), "unregistered");
        assert_eq!(eff(&oc), [true, true, true, true, true, false]);

        // Radio exclusivity: B on turns A off.
        assert!(oc.set_override(11, Some(true)));
        assert_eq!(eff(&oc), [true, true, true, true, false, true]);

        // Clearing one override, then all, restores defaults.
        assert!(oc.set_override(7, None));
        assert_eq!(oc.override_for(7), None);
        assert!(oc.clear_overrides());
        assert!(!oc.has_overrides());
        assert_eq!(eff(&oc), [true, false, true, true, true, false]);
        assert!(!oc.clear_overrides(), "nothing left to clear");
    }

    #[test]
    fn as_view_application_and_radio_groups() {
        let objects = [
            (
                6,
                "<< /Type /OCG /Name (Usage) /Usage << /View << /ViewState /OFF >> >> >>",
            ),
            (7, "<< /Type /OCG /Name (Radio A) >>"),
            (8, "<< /Type /OCG /Name (Radio B) >>"),
        ];
        let catalog = "<< /OCProperties << /OCGs [6 0 R 7 0 R 8 0 R] /D << /BaseState /ON \
                       /AS [<< /Event /View /Category [/View /Zoom] /OCGs [6 0 R] >> \
                            << /Event /Print /Category [/Print] /OCGs [7 0 R] >>] \
                       /RBGroups [[7 0 R 8 0 R]] >> >> >>";
        let oc = model(&objects, catalog);
        let visible: Vec<bool> = oc.groups().iter().map(|g| g.visible).collect();
        assert_eq!(visible, [false, true, false]);
        let warnings = oc.warnings();
        assert!(warnings.iter().any(|w| w.contains("/Zoom")), "{warnings:?}");
        // Print applications are applied on the print path
        // now, not warned about on screen.
        assert!(!warnings.iter().any(|w| w.contains("Print")), "{warnings:?}");
        assert!(
            warnings.iter().any(|w| w.contains("radio-button")),
            "{warnings:?}"
        );
    }

    fn row_summary(oc: &OptionalContent) -> Vec<(String, usize, String)> {
        oc.display_rows()
            .iter()
            .map(|row| {
                let what = match row {
                    LayerDisplayRow::Heading { label, .. } => format!("heading:{label}"),
                    LayerDisplayRow::Group { index, .. } => {
                        format!("group:{}", oc.groups()[*index].name)
                    }
                };
                (what, row.depth(), row.path().join(">"))
            })
            .collect()
    }

    #[test]
    fn order_tree_nested_headings_and_unlisted_appended() {
        let objects = [
            (6, "<< /Type /OCG /Name (Base) >>"),
            (7, "<< /Type /OCG /Name (Notes) >>"),
            (8, "<< /Type /OCG /Name (Draft) >>"),
            (9, "<< /Type /OCG /Name (Frame) >>"),
            (10, "<< /Type /OCG /Name (Marks) >>"),
            // The /Order array itself may be indirect.
            (20, "[[(Artwork) 8 0 R [(Review) 7 0 R]] 6 0 R]"),
        ];
        let catalog = "<< /OCProperties << /OCGs [6 0 R 7 0 R 8 0 R 9 0 R 10 0 R] \
                       /D << /BaseState /ON /Order 20 0 R >> >> >>";
        let oc = model(&objects, catalog);
        assert_eq!(
            row_summary(&oc),
            [
                ("heading:Artwork".into(), 0, "".into()),
                ("group:Draft".into(), 1, "Artwork".into()),
                ("heading:Review".into(), 1, "Artwork".into()),
                ("group:Notes".into(), 2, "Artwork>Review".into()),
                ("group:Base".into(), 0, "".into()),
                // Frame and Marks are unlisted: appended in
                // registration order.
                ("group:Frame".into(), 0, "".into()),
                ("group:Marks".into(), 0, "".into()),
            ]
        );
        // Keyboard traversal follows display order.
        assert_eq!(oc.display_group_order(), [2, 1, 0, 3, 4]);
        assert!(oc.warnings().is_empty(), "{:?}", oc.warnings());
    }

    #[test]
    fn order_parent_group_duplicates_and_bad_entries() {
        let objects = [
            (6, "<< /Type /OCG /Name (Base) >>"),
            (7, "<< /Type /OCG /Name (Notes) >>"),
            (8, "<< /Type /OCG /Name (Draft) >>"),
            (9, "<< /Type /OCG /Name (Frame) >>"),
            (10, "<< /Type /OCG /Name (Marks) >>"),
        ];
        // Parent-group nesting, an empty collection, a
        // duplicate, an unregistered reference, a stray
        // heading string and an empty heading label.
        let catalog = "<< /OCProperties << /OCGs [6 0 R 7 0 R 8 0 R 9 0 R 10 0 R] \
                       /D << /BaseState /ON \
                       /Order [[6 0 R 7 0 R] [(Empty)] 8 0 R 8 0 R 99 0 R (Stray) [( ) 9 0 R]] >> >> >>";
        let oc = model(&objects, catalog);
        assert_eq!(
            row_summary(&oc),
            [
                ("group:Base".into(), 0, "".into()),
                ("group:Notes".into(), 1, "Base".into()),
                ("group:Draft".into(), 0, "".into()),
                ("group:Frame".into(), 0, "".into()),
                ("group:Marks".into(), 0, "".into()),
            ],
            "empty heading dropped, duplicate/unregistered/stray skipped"
        );
        let warnings = oc.warnings();
        assert!(
            warnings.iter().any(|w| w.contains("more than once")),
            "{warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.contains("unregistered group 99")),
            "{warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.contains("'Stray'")),
            "{warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.contains("heading is empty")),
            "{warnings:?}"
        );
    }

    #[test]
    fn order_absent_or_malformed_falls_back_to_registration() {
        let objects = [
            (6, "<< /Type /OCG /Name (Base) >>"),
            (7, "<< /Type /OCG /Name (Notes) >>"),
        ];
        let oc = model(
            &objects,
            "<< /OCProperties << /OCGs [7 0 R 6 0 R] /D << /BaseState /ON >> >> >>",
        );
        assert_eq!(oc.display_group_order(), [0, 1]);
        assert_eq!(oc.groups()[0].name, "Notes");
        assert!(oc.warnings().is_empty(), "{:?}", oc.warnings());

        let oc = model(
            &objects,
            "<< /OCProperties << /OCGs [6 0 R 7 0 R] \
             /D << /BaseState /ON /Order /Flat >> >> >>",
        );
        assert_eq!(oc.display_group_order(), [0, 1]);
        assert!(
            oc.warnings()
                .iter()
                .any(|w| w.contains("/Order is not an array")),
            "{:?}",
            oc.warnings()
        );
    }
    #[test]
    fn duplicate_config_names_disambiguate_by_creator_then_position() {
        let objects = [(6, "<< /Type /OCG /Name (Base) >>")];
        let catalog = "<< /OCProperties << /OCGs [6 0 R]                        /D << /Name (Proof) /Creator (Acme) >>                        /Configs [<< /Name (Proof) /Creator (Acme) >>                                  << /Name (proof) >>                                  << /Name (Solo) /Creator (Acme) >>] >> >>";
        let oc = model(&objects, catalog);
        let displays: Vec<String> = oc
            .configurations()
            .iter()
            .map(|c| c.display_name.clone())
            .collect();
        // Same name+creator still collides -> positional;
        // creator-less duplicate -> positional; unique name
        // is shown bare.
        assert_eq!(
            displays,
            [
                "Proof \u{2014} Acme",
                "Proof \u{2014} Acme (2)",
                "proof (3)",
                "Solo"
            ]
        );
        assert_eq!(oc.configurations()[0].creator.as_deref(), Some("Acme"));
        assert_eq!(oc.configurations()[2].creator, None);
    }

    #[test]
    fn alternate_configs_apply_switch_and_reset() {
        let objects = [
            (
                6,
                "<< /Type /OCG /Name (Base) /Usage << /View << /ViewState /OFF >> >> >>",
            ),
            (7, "<< /Type /OCG /Name (Notes) >>"),
            (8, "<< /Type /OCG /Name (Draft) >>"),
            (9, "<< /Type /OCG /Name (Frame) >>"),
            (10, "<< /Type /OCG /Name (Marks) /Intent /Design >>"),
        ];
        let catalog = "<< /OCProperties << /OCGs [6 0 R 7 0 R 8 0 R 9 0 R 10 0 R] \
                       /D << /Name (Working view) /BaseState /ON /OFF [8 0 R 10 0 R] \
                             /Locked [9 0 R] \
                             /Order [[(Artwork) 6 0 R [(Review) 7 0 R 8 0 R]] 9 0 R] >> \
                       /Configs [<< /Name (Print proof) /BaseState /OFF \
                                    /ON [6 0 R 9 0 R 10 0 R] /Locked [9 0 R] \
                                    /Intent [/View /Design] \
                                    /Order [[(Proof) 10 0 R 6 0 R] 9 0 R 7 0 R 8 0 R] >> \
                                 << /Name (Review only) /BaseState /Unchanged \
                                    /ON [6 0 R 8 0 R] \
                                    /AS [<< /Event /View /Category [/View] \
                                            /OCGs [6 0 R] >>] \
                                    /Order [7 0 R 8 0 R 6 0 R 9 0 R] >> \
                                 42 \
                                 << /BaseState /OFF >>] >> >>";
        let eff = |oc: &OptionalContent| -> Vec<bool> {
            oc.groups()
                .iter()
                .map(|g| oc.effective_visible(g))
                .collect()
        };
        let mut oc = model(&objects, catalog);
        let configs = oc.configurations();
        assert_eq!(
            configs
                .iter()
                .map(|c| (c.name.as_str(), c.is_default))
                .collect::<Vec<_>>(),
            [
                ("Working view", true),
                ("Print proof", false),
                ("Review only", false),
                ("Configuration 3", false),
            ],
            "malformed /Configs entry skipped, unnamed gets a label"
        );
        assert_eq!(oc.alternate_configs(), 3);
        assert_eq!(oc.selected_configuration(), 0);
        assert_eq!(eff(&oc), [true, true, false, true, true]);
        assert!(
            oc.warnings()
                .iter()
                .any(|w| w.contains("/Configs entry is not a readable dictionary")),
            "{:?}",
            oc.warnings()
        );

        // Same / out-of-range selection changes nothing.
        assert!(!oc.select_configuration(0));
        assert!(!oc.select_configuration(99));

        // Print proof: BaseState OFF + ON list; Design intent
        // now matches, so Marks is toggleable; Frame locked;
        // /Order follows the configuration.
        assert!(oc.select_configuration(1));
        assert_eq!(eff(&oc), [true, false, false, true, true]);
        assert!(oc.groups()[3].locked);
        assert!(oc.is_toggleable(&oc.groups()[4]), "Design intent in scope");
        assert_eq!(oc.display_group_order(), [4, 0, 3, 1, 2]);
        assert!(oc.set_override(10, Some(false)));
        assert_eq!(eff(&oc), [true, false, false, true, false]);

        // Review only, chained from Print proof: /Unchanged
        // keeps Notes OFF, Draft turns ON, the View /AS
        // application turns Base OFF despite /ON, Frame is
        // no longer locked, Marks is intent-exempt again,
        // and the toggle from Print proof is dropped.
        assert!(oc.select_configuration(2));
        assert!(!oc.has_overrides(), "toggles do not carry across configs");
        assert_eq!(eff(&oc), [false, false, true, true, true]);
        assert!(!oc.groups()[3].locked);
        assert!(!oc.is_toggleable(&oc.groups()[4]));
        assert_eq!(oc.display_group_order(), [1, 2, 0, 3, 4]);

        // Unnamed all-OFF configuration: only the
        // intent-exempt Marks group still shows.
        assert!(oc.select_configuration(3));
        assert_eq!(eff(&oc), [false, false, false, false, true]);

        // Reset recomputes the default exactly.
        assert!(oc.reset_to_default());
        assert_eq!(oc.selected_configuration(), 0);
        assert_eq!(eff(&oc), [true, true, false, true, true]);
        assert_eq!(oc.display_group_order(), [0, 1, 2, 3, 4]);
        assert!(!oc.reset_to_default(), "nothing left to reset");

        // /Unchanged applied straight from the default keeps
        // Notes ON instead.
        let mut oc = model(&objects, catalog);
        assert!(oc.select_configuration(2));
        assert_eq!(eff(&oc), [false, true, true, true, true]);
    }
}
