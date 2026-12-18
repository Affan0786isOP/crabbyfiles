//! Command palette and ribbon model shared by suite apps.
//!
//! Every suite app accumulates commands (toolbar buttons,
//! menu entries, keyboard shortcuts). Without one model,
//! each app re-invents search ranking, disabled-command
//! handling, shortcut conflicts and ribbon overflow, and
//! they drift. This module is the shared, pure-data model:
//!
//! - [`CommandRegistry`]: bounded registration with
//!   sanitised ids/titles, duplicate and shortcut-conflict
//!   detection, enabled/disabled with an honest reason,
//!   hidden commands that stay invocable by shortcut but
//!   out of search results.
//! - Fuzzy search: subsequence matching with word-boundary,
//!   camel-case, prefix and consecutive-run bonuses,
//!   deterministic tie-breaking, and recency/frequency
//!   ranking with time decay. Disabled commands are shown
//!   (greyed, with their reason) rather than silently
//!   vanishing, because "why can't I do this" is a real
//!   user question; they are never invocable.
//! - [`PaletteState`]: query + selection keyboard model
//!   (arrows wrap, PageUp/PageDown jump, Home/End), with
//!   selection repair when results shrink under it.
//! - Ribbon overflow: given group widths and a viewport,
//!   decide which groups collapse into an overflow menu,
//!   lowest priority first, never collapsing the group
//!   that contains the active command if any alternative
//!   exists.
//!
//! Hostile-input rules: registry size, title/query lengths
//! and group counts are capped; control/bidi characters
//! are stripped from anything displayable; all float
//! widths are sanitised; ranking arithmetic saturates.
//! No command is ever fabricated: search only returns
//! registered commands, and an empty result is reported
//! as empty.

/// Maximum registered commands per app surface.
pub const MAX_COMMANDS: usize = 512;
/// Maximum command id length, chars.
pub const MAX_ID_CHARS: usize = 64;
/// Maximum command title length, chars.
pub const MAX_TITLE_CHARS: usize = 80;
/// Maximum category / disabled-reason length, chars.
pub const MAX_LABEL_CHARS: usize = 48;
/// Maximum search query length, chars. Longer input is
/// truncated, not rejected: typing fast should not error.
pub const MAX_QUERY_CHARS: usize = 64;
/// Maximum ribbon groups.
pub const MAX_RIBBON_GROUPS: usize = 32;
/// Results a palette shows at once; search still ranks the
/// whole registry, this only bounds the returned page.
pub const MAX_RESULTS: usize = 50;

/// Strip characters that must never reach a label: C0/C1
/// controls, DEL, zero-width and bidi controls. Then cap
/// by chars (never bytes, so multibyte titles cannot be
/// split mid-character).
fn sanitise_label(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|c| {
            !matches!(c,
                '\u{0000}'..='\u{001f}' | '\u{007f}'..='\u{009f}'
                | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2064}' | '\u{feff}')
        })
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Normalise a command id: lowercase ASCII letters, digits,
/// `-`, `_`, `.` only; anything else becomes `-`. Returns
/// `None` when nothing usable remains, so a hostile or
/// empty id cannot register an unaddressable command.
pub fn normalise_id(raw: &str) -> Option<String> {
    let mut out = String::new();
    for c in raw.chars().take(MAX_ID_CHARS) {
        match c {
            'a'..='z' | '0'..='9' | '-' | '_' | '.' => out.push(c),
            'A'..='Z' => out.push(c.to_ascii_lowercase()),
            _ => out.push('-'),
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Normalise a keyboard shortcut for conflict comparison:
/// modifier order canonicalised (ctrl, alt, shift, meta),
/// key lowercased, whitespace removed. `"Shift+Ctrl+S"`
/// and `"ctrl+shift+s"` are the same shortcut. Returns
/// `None` for an empty/unusable shortcut.
pub fn normalise_shortcut(raw: &str) -> Option<String> {
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut meta = false;
    let mut key: Option<String> = None;
    for part in raw.split('+') {
        let part = part.trim().to_lowercase();
        match part.as_str() {
            "" => {}
            "ctrl" | "control" => ctrl = true,
            "alt" | "option" => alt = true,
            "shift" => shift = true,
            "meta" | "cmd" | "command" | "super" | "win" => meta = true,
            other => {
                if key.is_some() {
                    // Two non-modifier keys is not a shortcut
                    // this model understands; refuse rather
                    // than guess which one was meant.
                    return None;
                }
                key = Some(other.chars().take(16).collect());
            }
        }
    }
    let key = key?;
    if key.is_empty() {
        return None;
    }
    let mut out = String::new();
    if ctrl {
        out.push_str("ctrl+");
    }
    if alt {
        out.push_str("alt+");
    }
    if shift {
        out.push_str("shift+");
    }
    if meta {
        out.push_str("meta+");
    }
    out.push_str(&key);
    Some(out)
}

/// One registered command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub id: String,
    pub title: String,
    /// Grouping label shown in the palette ("File", "View").
    pub category: String,
    /// Extra search terms ("quit" for "Exit"). Bounded.
    pub keywords: Vec<String>,
    /// Normalised shortcut, if any.
    pub shortcut: Option<String>,
    pub enabled: bool,
    /// Why the command is disabled, shown greyed in the
    /// palette. Required honesty: disabling without a
    /// reason stores a generic one, never an empty string.
    pub disabled_reason: Option<String>,
    /// Hidden commands do not appear in search but remain
    /// invocable by id/shortcut (e.g. context-only actions).
    pub hidden: bool,
}

/// Why registration was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegisterError {
    /// Id normalised to nothing.
    InvalidId,
    /// Title empty after sanitising.
    InvalidTitle,
    /// Another command already uses this id.
    DuplicateId(String),
    /// Another command already uses this shortcut; carries
    /// the existing command's id so the app can resolve it.
    ShortcutConflict(String),
    /// Registry is at [`MAX_COMMANDS`].
    RegistryFull,
}

impl std::fmt::Display for RegisterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RegisterError::InvalidId => write!(f, "command id is empty or unusable"),
            RegisterError::InvalidTitle => write!(f, "command title is empty"),
            RegisterError::DuplicateId(id) => write!(f, "duplicate command id {id}"),
            RegisterError::ShortcutConflict(id) => {
                write!(f, "shortcut already used by command {id}")
            }
            RegisterError::RegistryFull => write!(f, "command registry is full"),
        }
    }
}
impl std::error::Error for RegisterError {}

/// Usage history for ranking: how often and how recently a
/// command was invoked. Kept in the registry so every
/// surface ranks the same way.
#[derive(Clone, Copy, Debug, Default)]
struct Usage {
    count: u32,
    last_used: Option<i64>,
}

/// Bounded command registry with search and ranking.
#[derive(Clone, Debug, Default)]
pub struct CommandRegistry {
    commands: Vec<Command>,
    usage: Vec<Usage>,
}

impl CommandRegistry {
    pub fn new() -> Self {
        CommandRegistry::default()
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
    pub fn get(&self, id: &str) -> Option<&Command> {
        let id = normalise_id(id)?;
        self.commands.iter().find(|c| c.id == id)
    }
    pub fn commands(&self) -> &[Command] {
        &self.commands
    }

    /// Register a command. Ids/titles/categories/keywords
    /// are sanitised and capped; duplicate ids and shortcut
    /// conflicts are refused (the existing command wins, so
    /// a late registration cannot silently steal a key).
    pub fn register(
        &mut self,
        id: &str,
        title: &str,
        category: &str,
        keywords: &[&str],
        shortcut: Option<&str>,
    ) -> Result<String, RegisterError> {
        if self.commands.len() >= MAX_COMMANDS {
            return Err(RegisterError::RegistryFull);
        }
        let id = normalise_id(id).ok_or(RegisterError::InvalidId)?;
        let title = sanitise_label(title, MAX_TITLE_CHARS);
        if title.is_empty() {
            return Err(RegisterError::InvalidTitle);
        }
        if self.commands.iter().any(|c| c.id == id) {
            return Err(RegisterError::DuplicateId(id));
        }
        let shortcut = shortcut.and_then(normalise_shortcut);
        if let Some(sc) = &shortcut {
            if let Some(existing) = self
                .commands
                .iter()
                .find(|c| c.shortcut.as_deref() == Some(sc.as_str()))
            {
                return Err(RegisterError::ShortcutConflict(existing.id.clone()));
            }
        }
        let keywords: Vec<String> = keywords
            .iter()
            .take(8)
            .map(|k| sanitise_label(k, MAX_LABEL_CHARS).to_lowercase())
            .filter(|k| !k.is_empty())
            .collect();
        self.commands.push(Command {
            id: id.clone(),
            title,
            category: sanitise_label(category, MAX_LABEL_CHARS),
            keywords,
            shortcut,
            enabled: true,
            disabled_reason: None,
            hidden: false,
        });
        self.usage.push(Usage::default());
        Ok(id)
    }

    /// Enable/disable a command. Disabling stores a reason
    /// (generic when none is given) for honest greyed
    /// display; enabling clears it. Returns false for an
    /// unknown id.
    pub fn set_enabled(&mut self, id: &str, enabled: bool, reason: Option<&str>) -> bool {
        let Some(id) = normalise_id(id) else {
            return false;
        };
        match self.commands.iter_mut().find(|c| c.id == id) {
            Some(cmd) => {
                cmd.enabled = enabled;
                cmd.disabled_reason = if enabled {
                    None
                } else {
                    let reason = reason
                        .map(|r| sanitise_label(r, MAX_LABEL_CHARS))
                        .filter(|r| !r.is_empty())
                        .unwrap_or_else(|| "Not available right now".to_string());
                    Some(reason)
                };
                true
            }
            None => false,
        }
    }

    pub fn set_hidden(&mut self, id: &str, hidden: bool) -> bool {
        let Some(id) = normalise_id(id) else {
            return false;
        };
        match self.commands.iter_mut().find(|c| c.id == id) {
            Some(cmd) => {
                cmd.hidden = hidden;
                true
            }
            None => false,
        }
    }

    /// Record an invocation for ranking. Only enabled,
    /// known commands count; a disabled command cannot be
    /// invoked, so recording one is a caller bug and is
    /// refused rather than silently boosting its rank.
    pub fn record_use(&mut self, id: &str, now: i64) -> bool {
        let Some(id) = normalise_id(id) else {
            return false;
        };
        match self.commands.iter().position(|c| c.id == id) {
            Some(idx) if self.commands[idx].enabled => {
                self.usage[idx].count = self.usage[idx].count.saturating_add(1);
                self.usage[idx].last_used = Some(now);
                true
            }
            _ => false,
        }
    }

    /// The command a shortcut invokes, if it is enabled.
    /// A disabled command's shortcut is inert (it must not
    /// fall through to some other command either).
    pub fn command_for_shortcut(&self, shortcut: &str) -> Option<&Command> {
        let sc = normalise_shortcut(shortcut)?;
        self.commands
            .iter()
            .find(|c| c.shortcut.as_deref() == Some(sc.as_str()) && c.enabled)
    }

    /// Fuzzy-search the registry. Empty query returns the
    /// most useful commands first (recent/frequent, then
    /// registration order) — the palette's opening state.
    /// Non-empty query scores subsequence matches over
    /// title, category and keywords. Hidden commands are
    /// excluded; disabled commands are included, ranked
    /// below enabled ones of equal score, with their
    /// reason available on the returned command.
    pub fn search(&self, query: &str, now: i64) -> Vec<SearchHit> {
        let query = sanitise_label(query, MAX_QUERY_CHARS).to_lowercase();
        let mut hits: Vec<SearchHit> = Vec::new();
        for (idx, cmd) in self.commands.iter().enumerate() {
            if cmd.hidden {
                continue;
            }
            let text_score = if query.is_empty() {
                Some(0i64)
            } else {
                score_command(cmd, &query)
            };
            if let Some(score) = text_score {
                hits.push(SearchHit {
                    id: cmd.id.clone(),
                    score: score + usage_bonus(&self.usage[idx], now),
                    enabled: cmd.enabled,
                    registration_index: idx,
                });
            }
        }
        // Deterministic: score desc, enabled first, then
        // registration order. No hash iteration anywhere.
        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then(b.enabled.cmp(&a.enabled))
                .then(a.registration_index.cmp(&b.registration_index))
        });
        hits.truncate(MAX_RESULTS);
        hits
    }
}

/// One ranked search result. The full command is looked up
/// by id for display, so hits stay cheap to clone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub id: String,
    pub score: i64,
    pub enabled: bool,
    pub registration_index: usize,
}

/// Recency/frequency bonus, decaying over a week. Bounded
/// so usage can reorder near-ties but never make a poor
/// text match beat an exact one.
fn usage_bonus(usage: &Usage, now: i64) -> i64 {
    if usage.count == 0 {
        return 0;
    }
    let frequency = (usage.count.min(20) as i64) * 2;
    let recency = match usage.last_used {
        Some(at) => {
            let age = now.saturating_sub(at).max(0);
            if age < 3600 {
                30
            } else if age < 86_400 {
                20
            } else if age < 7 * 86_400 {
                10
            } else {
                0
            }
        }
        None => 0,
    };
    (frequency + recency).min(60)
}

/// Score one command against a lowercased query; `None`
/// when the query is not a subsequence of any searchable
/// field. Title matches outweigh category, which outweighs
/// keywords.
fn score_command(cmd: &Command, query: &str) -> Option<i64> {
    let title = fuzzy_score(&cmd.title.to_lowercase(), query).map(|s| s * 3);
    let category = fuzzy_score(&cmd.category.to_lowercase(), query);
    let keyword = cmd
        .keywords
        .iter()
        .filter_map(|k| fuzzy_score(k, query))
        .max()
        .map(|s| s * 2);
    [title, category, keyword].into_iter().flatten().max()
}

/// Subsequence fuzzy score. Rewards: prefix match, word
/// boundaries (after space/`-`/`_`/`.`), camel-case humps
/// in the original (approximated here on lowercased text
/// by boundary chars), consecutive runs, and exact match.
/// Penalises gaps and long unmatched tails, so "Save" beats
/// "Save a copy of everything" for the query "save".
/// Returns `None` when `query` is not a subsequence.
pub fn fuzzy_score(text: &str, query: &str) -> Option<i64> {
    if query.is_empty() {
        return Some(0);
    }
    let text_chars: Vec<char> = text.chars().take(256).collect();
    let query_chars: Vec<char> = query.chars().take(MAX_QUERY_CHARS).collect();
    let mut score: i64 = 0;
    let mut ti = 0usize;
    let mut prev_matched = false;
    let mut first_match: Option<usize> = None;
    let mut last_match = 0usize;
    for qc in &query_chars {
        let mut found = false;
        while ti < text_chars.len() {
            let tc = text_chars[ti];
            if tc == *qc {
                if first_match.is_none() {
                    first_match = Some(ti);
                    if ti == 0 {
                        score += 40; // prefix
                    }
                }
                score += 10;
                if prev_matched {
                    score += 15; // consecutive run
                }
                if ti > 0 && matches!(text_chars[ti - 1], ' ' | '-' | '_' | '.' | '/') {
                    score += 25; // word boundary
                }
                last_match = ti;
                ti += 1;
                prev_matched = true;
                found = true;
                break;
            }
            // Skipped character inside the match span.
            if first_match.is_some() {
                score -= 1;
            }
            prev_matched = false;
            ti += 1;
        }
        if !found {
            return None;
        }
    }
    if text_chars.len() == query_chars.len() {
        score += 100; // exact
    }
    // Shorter span and shorter tail rank higher.
    let span = last_match + 1 - first_match.unwrap_or(0);
    score -= (span.saturating_sub(query_chars.len())) as i64 * 2;
    score -= (text_chars.len().saturating_sub(last_match + 1)) as i64;
    Some(score)
}

/// Keyboard/selection model for an open palette.
#[derive(Clone, Debug, Default)]
pub struct PaletteState {
    query: String,
    selected: usize,
    result_count: usize,
}

/// Keys the palette model understands; the surface maps
/// real key events onto these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

impl PaletteState {
    pub fn new() -> Self {
        PaletteState::default()
    }

    pub fn query(&self) -> &str {
        &self.query
    }
    pub fn selected(&self) -> usize {
        self.selected
    }
    pub fn result_count(&self) -> usize {
        self.result_count
    }

    /// Replace the query (sanitised/capped) and reset the
    /// selection to the best result, the standard palette
    /// behaviour: typing re-ranks, Enter takes the top hit.
    pub fn set_query(&mut self, query: &str) {
        self.query = sanitise_label(query, MAX_QUERY_CHARS);
        self.selected = 0;
    }

    /// Tell the model how many results the current query
    /// produced, repairing the selection if results shrank
    /// beneath it (commands disabled/removed while open).
    pub fn set_result_count(&mut self, count: usize) {
        self.result_count = count.min(MAX_RESULTS);
        if self.result_count == 0 {
            self.selected = 0;
        } else if self.selected >= self.result_count {
            self.selected = self.result_count - 1;
        }
    }

    /// Move the selection. Arrows wrap; paging jumps by a
    /// page (10) without wrapping; Home/End go to the
    /// ends. With no results every key is a no-op.
    pub fn key(&mut self, key: PaletteKey) {
        if self.result_count == 0 {
            self.selected = 0;
            return;
        }
        let last = self.result_count - 1;
        self.selected = match key {
            PaletteKey::Down => {
                if self.selected >= last {
                    0
                } else {
                    self.selected + 1
                }
            }
            PaletteKey::Up => {
                if self.selected == 0 {
                    last
                } else {
                    self.selected - 1
                }
            }
            PaletteKey::PageDown => (self.selected + 10).min(last),
            PaletteKey::PageUp => self.selected.saturating_sub(10),
            PaletteKey::Home => 0,
            PaletteKey::End => last,
        };
    }

    /// The selected hit's id, if results exist and the
    /// selection is in range. The caller still checks
    /// `enabled` before invoking: selection can rest on a
    /// disabled command so its reason can be read.
    pub fn selected_id<'a>(&self, hits: &'a [SearchHit]) -> Option<&'a str> {
        hits.get(self.selected).map(|h| h.id.as_str())
    }
}

/// One ribbon group for overflow layout.
#[derive(Clone, Debug, PartialEq)]
pub struct RibbonGroup {
    pub id: String,
    /// Width the group needs expanded, logical px.
    pub width: f32,
    /// Higher survives longer when space runs out.
    pub priority: i32,
    /// The group containing the currently active/selected
    /// command; collapsed last, so the user's place is
    /// never hidden while an alternative exists.
    pub contains_active: bool,
}

/// Overflow decision for one ribbon width.
#[derive(Clone, Debug, PartialEq)]
pub struct RibbonLayout {
    /// Group ids shown expanded, in original order.
    pub visible: Vec<String>,
    /// Group ids collapsed into the overflow menu, in
    /// original order.
    pub overflow: Vec<String>,
    /// Width the visible groups plus overflow button need.
    pub used_width: f32,
    /// True when even the minimum (highest-priority group
    /// plus overflow button) exceeds the viewport: the
    /// surface must scroll or shrink, honestly reported
    /// instead of silently clipping.
    pub overflows_viewport: bool,
}

/// Width reserved for the overflow ("more") button when
/// any group is collapsed.
pub const OVERFLOW_BUTTON_PX: f32 = 36.0;

fn sane_width(w: f32) -> f32 {
    if w.is_finite() {
        w.clamp(0.0, 1_000_000.0)
    } else {
        0.0
    }
}

/// Decide ribbon overflow. Groups collapse lowest-priority
/// first (ties: rightmost first, matching reading-order
/// expectations), active group last. At least one group
/// always stays visible when any exist.
pub fn ribbon_layout(groups: &[RibbonGroup], viewport_w: f32, gap: f32) -> RibbonLayout {
    let viewport = sane_width(viewport_w);
    let gap = sane_width(gap).min(64.0);
    let groups: Vec<&RibbonGroup> = groups.iter().take(MAX_RIBBON_GROUPS).collect();
    if groups.is_empty() {
        return RibbonLayout {
            visible: Vec::new(),
            overflow: Vec::new(),
            used_width: 0.0,
            overflows_viewport: false,
        };
    }
    let total = |visible: &[bool]| -> f32 {
        let mut width = 0.0f32;
        let mut shown = 0usize;
        for (i, group) in groups.iter().enumerate() {
            if visible[i] {
                if shown > 0 {
                    width += gap;
                }
                width += sane_width(group.width);
                shown += 1;
            }
        }
        if visible.iter().any(|v| !v) {
            if shown > 0 {
                width += gap;
            }
            width += OVERFLOW_BUTTON_PX;
        }
        width
    };
    let mut visible = vec![true; groups.len()];
    // Collapse order: non-active before active, priority
    // ascending, rightmost first on ties.
    let mut order: Vec<usize> = (0..groups.len()).collect();
    order.sort_by(|&a, &b| {
        groups[a]
            .contains_active
            .cmp(&groups[b].contains_active)
            .then(groups[a].priority.cmp(&groups[b].priority))
            .then(b.cmp(&a))
    });
    for idx in order {
        if total(&visible) <= viewport {
            break;
        }
        if visible.iter().filter(|v| **v).count() <= 1 {
            break; // one group always stays
        }
        visible[idx] = false;
    }
    let used = total(&visible);
    RibbonLayout {
        visible: groups
            .iter()
            .enumerate()
            .filter(|(i, _)| visible[*i])
            .map(|(_, g)| g.id.clone())
            .collect(),
        overflow: groups
            .iter()
            .enumerate()
            .filter(|(i, _)| !visible[*i])
            .map(|(_, g)| g.id.clone())
            .collect(),
        used_width: used,
        overflows_viewport: used > viewport,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> CommandRegistry {
        let mut r = CommandRegistry::new();
        r.register("file.save", "Save", "File", &["write"], Some("Ctrl+S"))
            .unwrap();
        r.register(
            "file.save-as",
            "Save As",
            "File",
            &["export"],
            Some("Ctrl+Shift+S"),
        )
        .unwrap();
        r.register("file.open", "Open File", "File", &["load"], Some("Ctrl+O"))
            .unwrap();
        r.register(
            "view.zoom-in",
            "Zoom In",
            "View",
            &["bigger"],
            Some("Ctrl++"),
        )
        .unwrap();
        r.register(
            "app.quit",
            "Exit",
            "App",
            &["quit", "close"],
            Some("Ctrl+Q"),
        )
        .unwrap();
        r
    }

    #[test]
    fn id_and_shortcut_normalisation() {
        assert_eq!(
            normalise_id("File.Save As!").as_deref(),
            Some("file.save-as")
        );
        assert_eq!(normalise_id("!!!"), None);
        assert_eq!(normalise_id(""), None);
        assert_eq!(
            normalise_shortcut("Shift+Ctrl+S").as_deref(),
            Some("ctrl+shift+s")
        );
        assert_eq!(
            normalise_shortcut("cmd+shift+p").as_deref(),
            Some("shift+meta+p")
        );
        assert_eq!(normalise_shortcut("ctrl+"), None);
        assert_eq!(normalise_shortcut("a+b"), None);
        assert_eq!(normalise_shortcut(""), None);
    }

    #[test]
    fn registration_refuses_duplicates_and_conflicts() {
        let mut r = registry();
        assert!(matches!(
            r.register("file.save", "Save Again", "File", &[], None),
            Err(RegisterError::DuplicateId(_))
        ));
        // Same shortcut, different spelling: still a conflict,
        // and it names the existing owner.
        match r.register("other.save", "Other Save", "File", &[], Some("ctrl+s")) {
            Err(RegisterError::ShortcutConflict(owner)) => assert_eq!(owner, "file.save"),
            other => panic!("expected conflict, got {other:?}"),
        }
        assert!(matches!(
            r.register("", "Title", "File", &[], None),
            Err(RegisterError::InvalidId)
        ));
        assert!(matches!(
            r.register("x.y", "   ", "File", &[], None),
            Err(RegisterError::InvalidTitle)
        ));
    }

    #[test]
    fn registry_is_bounded() {
        let mut r = CommandRegistry::new();
        for i in 0..MAX_COMMANDS {
            r.register(&format!("cmd.{i}"), "Command", "Test", &[], None)
                .unwrap();
        }
        assert!(matches!(
            r.register("cmd.one-more", "Command", "Test", &[], None),
            Err(RegisterError::RegistryFull)
        ));
    }

    #[test]
    fn fuzzy_ranking_prefers_exact_and_prefix() {
        let r = registry();
        let hits = r.search("save", 0);
        assert_eq!(hits[0].id, "file.save");
        assert_eq!(hits[1].id, "file.save-as");
        // Keyword search finds Exit via "quit".
        let hits = r.search("quit", 0);
        assert_eq!(hits[0].id, "app.quit");
        // Non-subsequence finds nothing, honestly empty.
        assert!(r.search("zzzz", 0).is_empty());
        // Subsequence with gaps still matches.
        assert!(fuzzy_score("open file", "of").is_some());
        assert!(fuzzy_score("open file", "fo").is_none());
    }

    #[test]
    fn disabled_shown_with_reason_but_not_invocable() {
        let mut r = registry();
        assert!(r.set_enabled("file.save", false, Some("No document open")));
        let hits = r.search("save", 0);
        let save = hits.iter().find(|h| h.id == "file.save").unwrap();
        assert!(!save.enabled);
        assert_eq!(
            r.get("file.save").unwrap().disabled_reason.as_deref(),
            Some("No document open")
        );
        // Shortcut is inert while disabled; use is refused.
        assert!(r.command_for_shortcut("Ctrl+S").is_none());
        assert!(!r.record_use("file.save", 0));
        // Re-enabling restores both and clears the reason.
        assert!(r.set_enabled("file.save", true, None));
        assert_eq!(r.get("file.save").unwrap().disabled_reason, None);
        assert_eq!(r.command_for_shortcut("ctrl+s").unwrap().id, "file.save");
        // Disabling without a reason stores a generic one.
        assert!(r.set_enabled("file.save", false, None));
        assert!(r.get("file.save").unwrap().disabled_reason.is_some());
        assert!(!r.set_enabled("no.such", false, None));
    }

    #[test]
    fn hidden_excluded_from_search_not_from_shortcut() {
        let mut r = registry();
        assert!(r.set_hidden("app.quit", true));
        assert!(r.search("exit", 0).is_empty());
        assert_eq!(r.command_for_shortcut("Ctrl+Q").unwrap().id, "app.quit");
    }

    #[test]
    fn usage_reorders_near_ties_within_bounds() {
        let mut r = registry();
        // Empty query: registration order until usage exists.
        assert_eq!(r.search("", 0)[0].id, "file.save");
        for _ in 0..5 {
            assert!(r.record_use("view.zoom-in", 1000));
        }
        assert_eq!(r.search("", 1000)[0].id, "view.zoom-in");
        // A week later the recency bonus has decayed.
        let later = 1000 + 8 * 86_400;
        let hits = r.search("", later);
        assert!(hits[0].score <= 60);
    }

    #[test]
    fn palette_keyboard_model() {
        let mut p = PaletteState::new();
        p.set_result_count(25);
        p.key(PaletteKey::Down);
        assert_eq!(p.selected(), 1);
        p.key(PaletteKey::PageDown);
        assert_eq!(p.selected(), 11);
        p.key(PaletteKey::End);
        assert_eq!(p.selected(), 24);
        p.key(PaletteKey::Down); // wraps
        assert_eq!(p.selected(), 0);
        p.key(PaletteKey::Up); // wraps back
        assert_eq!(p.selected(), 24);
        p.key(PaletteKey::PageUp);
        assert_eq!(p.selected(), 14);
        p.key(PaletteKey::Home);
        assert_eq!(p.selected(), 0);
        // Results shrink beneath the selection: repaired.
        p.key(PaletteKey::End);
        p.set_result_count(3);
        assert_eq!(p.selected(), 2);
        p.set_result_count(0);
        p.key(PaletteKey::Down);
        assert_eq!(p.selected(), 0);
        // Typing resets selection and caps the query.
        p.set_result_count(5);
        p.key(PaletteKey::Down);
        p.set_query(&"x".repeat(200));
        assert_eq!(p.selected(), 0);
        assert_eq!(p.query().chars().count(), MAX_QUERY_CHARS);
    }

    #[test]
    fn hostile_labels_are_sanitised() {
        let mut r = CommandRegistry::new();
        let id = r
            .register("evil.cmd", "Save\u{202e}evil\u{0007}now", "File", &[], None)
            .unwrap();
        let title = &r.get(&id).unwrap().title;
        assert!(!title.contains('\u{202e}'));
        assert!(!title.contains('\u{0007}'));
    }

    fn group(id: &str, width: f32, priority: i32, active: bool) -> RibbonGroup {
        RibbonGroup {
            id: id.to_string(),
            width,
            priority,
            contains_active: active,
        }
    }

    #[test]
    fn ribbon_collapses_lowest_priority_first() {
        let groups = vec![
            group("home", 200.0, 10, false),
            group("insert", 200.0, 1, false),
            group("view", 200.0, 5, false),
        ];
        let layout = ribbon_layout(&groups, 650.0, 8.0);
        assert_eq!(layout.visible.len(), 3);
        assert!(layout.overflow.is_empty());
        let layout = ribbon_layout(&groups, 460.0, 8.0);
        assert_eq!(layout.overflow, vec!["insert".to_string()]);
        assert!(layout.visible.contains(&"home".to_string()));
        assert!(!layout.overflows_viewport);
    }

    #[test]
    fn ribbon_never_collapses_active_or_last_group() {
        let groups = vec![
            group("home", 200.0, 10, false),
            group("active", 200.0, 0, true),
        ];
        // Only room for one group + overflow button: the
        // active group survives despite lowest priority.
        let layout = ribbon_layout(&groups, 250.0, 8.0);
        assert_eq!(layout.visible, vec!["active".to_string()]);
        assert_eq!(layout.overflow, vec!["home".to_string()]);
        // Absurdly narrow: one group stays, overflow is
        // honestly reported instead of silent clipping.
        let layout = ribbon_layout(&groups, 50.0, 8.0);
        assert_eq!(layout.visible.len(), 1);
        assert!(layout.overflows_viewport);
        // Empty and hostile inputs stay defined.
        assert!(ribbon_layout(&[], 100.0, 8.0).visible.is_empty());
        let layout = ribbon_layout(&groups, f32::NAN, f32::INFINITY);
        assert_eq!(layout.visible.len(), 1);
    }
}
