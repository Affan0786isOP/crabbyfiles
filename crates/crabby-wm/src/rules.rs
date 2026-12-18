//! Per-application window rules: the classic WM surface that
//! decides where a newly-seen window lands before the user
//! touches it (i3 `assign` / sway `for_window` / KWin rules).
//!
//! A rule matches on app id and/or title (exact or substring,
//! case-insensitive; every specified matcher must hold) and
//! carries optional actions: target workspace/monitor by name,
//! floating vs tiled, a snap zone, a window state, sticky,
//! always-on-top, focus / do-not-focus, and minimum size.
//! When several rules match, the winner is chosen by explicit
//! priority first, then matcher specificity (exact app beats
//! substring, app+title beats app alone), then declaration
//! order — deterministic, and [`RuleSet::explain`] says why.
//!
//! Planning and applying are separate: [`RuleSet::plan`]
//! computes the change list (and warnings for a workspace or
//! monitor name that does not exist) without mutating, so a
//! UI/agent can show it first; [`RuleSet::apply`] executes
//! through the model's own gated methods (move/snap/state),
//! never by poking fields the state machine owns. Rules
//! serialize to a tolerant tab-separated text format in the
//! same style as `persist`; a hostile file is capped and
//! garbled lines are reported, never panicked on.
//!
//! Honest limit: rules act on the model. On a host compositor
//! the resulting placement still has to travel the gated
//! EWMH-control / compositor channel; a rule never moves a
//! real window by itself.

use crate::model::{Placement, SnapZone, Window, WindowState, Wm};
use crate::shell::{sanitize_display_text, MAX_APP_CHARS, MAX_TITLE_CHARS};

/// Bounds: a rules file is untrusted input.
pub const MAX_RULES: usize = 256;
pub const MAX_RULE_NAME_CHARS: usize = 64;
pub const RULES_HEADER: &str = "crabby-wm-rules\t1";

#[derive(Clone, Debug, PartialEq)]
pub struct WindowRule {
    pub name: String,
    /// Higher wins before specificity is considered.
    pub priority: i32,
    pub app_exact: Option<String>,
    pub app_contains: Option<String>,
    pub title_contains: Option<String>,
    pub title_exact: Option<String>,
    // ----- actions (None = leave alone) -----
    pub workspace_name: Option<String>,
    pub monitor_name: Option<String>,
    /// Some(true) float, Some(false) tile.
    pub floating: Option<bool>,
    pub snap: Option<SnapZone>,
    pub state: Option<WindowState>,
    pub sticky: Option<bool>,
    pub always_on_top: Option<bool>,
    /// Some(false) = do not steal focus (background launch).
    pub focus: Option<bool>,
    pub min_w: Option<i32>,
    pub min_h: Option<i32>,
}

impl WindowRule {
    pub fn new(name: &str) -> Self {
        Self {
            name: sanitize_display_text(name, MAX_RULE_NAME_CHARS),
            priority: 0,
            app_exact: None,
            app_contains: None,
            title_contains: None,
            title_exact: None,
            workspace_name: None,
            monitor_name: None,
            floating: None,
            snap: None,
            state: None,
            sticky: None,
            always_on_top: None,
            focus: None,
            min_w: None,
            min_h: None,
        }
    }

    pub fn for_app(name: &str, app: &str) -> Self {
        let mut r = Self::new(name);
        r.app_exact = Some(sanitize_display_text(app, MAX_APP_CHARS));
        r
    }

    fn has_matcher(&self) -> bool {
        self.app_exact.is_some()
            || self.app_contains.is_some()
            || self.title_contains.is_some()
            || self.title_exact.is_some()
    }

    fn has_action(&self) -> bool {
        self.workspace_name.is_some()
            || self.monitor_name.is_some()
            || self.floating.is_some()
            || self.snap.is_some()
            || self.state.is_some()
            || self.sticky.is_some()
            || self.always_on_top.is_some()
            || self.focus.is_some()
            || self.min_w.is_some()
            || self.min_h.is_some()
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("rule needs a name".into());
        }
        if !self.has_matcher() {
            return Err(format!(
                "rule {:?} has no matcher (it would match every window)",
                self.name
            ));
        }
        if !self.has_action() {
            return Err(format!("rule {:?} has no action", self.name));
        }
        if self.snap.is_some() && self.floating == Some(true) {
            return Err(format!(
                "rule {:?} asks for both floating and a snap zone",
                self.name
            ));
        }
        for (label, v) in [("min_w", self.min_w), ("min_h", self.min_h)] {
            if let Some(v) = v {
                if !(1..=8192).contains(&v) {
                    return Err(format!("rule {:?} {label} {v} out of range", self.name));
                }
            }
        }
        Ok(())
    }

    /// Specificity score: exact matchers and combined matchers
    /// beat a lone substring. Only compared at equal priority.
    pub fn specificity(&self) -> u32 {
        let mut s = 0;
        if self.app_exact.is_some() {
            s += 40;
        }
        if self.title_exact.is_some() {
            s += 30;
        }
        if self.app_contains.is_some() {
            s += 20;
        }
        if self.title_contains.is_some() {
            s += 10;
        }
        s
    }

    pub fn matches(&self, app: &str, title: &str) -> bool {
        let app_l = app.to_lowercase();
        let title_l = title.to_lowercase();
        if let Some(v) = &self.app_exact {
            if app_l != v.to_lowercase() {
                return false;
            }
        }
        if let Some(v) = &self.app_contains {
            if !app_l.contains(&v.to_lowercase()) {
                return false;
            }
        }
        if let Some(v) = &self.title_exact {
            if title_l != v.to_lowercase() {
                return false;
            }
        }
        if let Some(v) = &self.title_contains {
            if !title_l.contains(&v.to_lowercase()) {
                return false;
            }
        }
        self.has_matcher()
    }

    fn describe_actions(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(v) = &self.monitor_name {
            out.push(format!("monitor {v:?}"));
        }
        if let Some(v) = &self.workspace_name {
            out.push(format!("workspace {v:?}"));
        }
        if let Some(z) = self.snap {
            out.push(format!("snap {}", z.label()));
        } else if let Some(f) = self.floating {
            out.push(if f { "float".into() } else { "tile".into() });
        }
        if let Some(s) = self.state {
            out.push(format!("state {}", s.label()));
        }
        if let Some(v) = self.sticky {
            out.push(format!("sticky {v}"));
        }
        if let Some(v) = self.always_on_top {
            out.push(format!("always-on-top {v}"));
        }
        if let Some(v) = self.focus {
            out.push(if v { "focus".into() } else { "no-focus".into() });
        }
        if let (Some(w), Some(h)) = (self.min_w, self.min_h) {
            out.push(format!("min-size {w}x{h}"));
        }
        out
    }
}

/// What applying the winning rule would do, computed without
/// mutating. `warnings` name actions that cannot be honoured
/// (unknown workspace/monitor) so the caller can surface them
/// instead of silently half-applying.
#[derive(Clone, Debug, PartialEq)]
pub struct RulePlan {
    pub window: u64,
    pub rule_name: Option<String>,
    pub changes: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuleReport {
    pub window: u64,
    pub rule_name: Option<String>,
    pub applied: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuleSet {
    pub rules: Vec<WindowRule>,
}

impl RuleSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, rule: WindowRule) -> Result<(), String> {
        rule.validate()?;
        if self.rules.len() >= MAX_RULES {
            return Err(format!("rule cap {MAX_RULES} reached"));
        }
        if self.rules.iter().any(|r| r.name == rule.name) {
            return Err(format!("a rule named {:?} already exists", rule.name));
        }
        self.rules.push(rule);
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.rules.len();
        self.rules.retain(|r| r.name != name);
        self.rules.len() != before
    }

    /// The winning rule for an app/title, if any.
    pub fn winner(&self, app: &str, title: &str) -> Option<&WindowRule> {
        self.rules
            .iter()
            .filter(|r| r.matches(app, title))
            .enumerate()
            .max_by(|(ia, a), (ib, b)| {
                a.priority
                    .cmp(&b.priority)
                    .then(a.specificity().cmp(&b.specificity()))
                    // Earlier declaration wins ties.
                    .then(ib.cmp(ia))
            })
            .map(|(_, r)| r)
    }

    /// Human explanation of the decision, for settings UI.
    pub fn explain(&self, app: &str, title: &str) -> String {
        let matching: Vec<&WindowRule> = self
            .rules
            .iter()
            .filter(|r| r.matches(app, title))
            .collect();
        match self.winner(app, title) {
            None => format!("no rule matches app {app:?}"),
            Some(w) => format!(
                "rule {:?} wins (priority {}, specificity {}) over {} other match(es): {}",
                w.name,
                w.priority,
                w.specificity(),
                matching.len().saturating_sub(1),
                w.describe_actions().join(", ")
            ),
        }
    }

    pub fn plan(&self, wm: &Wm, window: u64) -> Result<RulePlan, String> {
        let w = wm
            .window(window)
            .ok_or_else(|| format!("no window {window}"))?;
        let Some(rule) = self.winner(&w.app, &w.title) else {
            return Ok(RulePlan {
                window,
                rule_name: None,
                changes: Vec::new(),
                warnings: Vec::new(),
            });
        };
        let mut warnings = Vec::new();
        if let Some(name) = &rule.workspace_name {
            if !wm.workspaces.iter().any(|s| &s.name == name) {
                warnings.push(format!("workspace {name:?} does not exist; skipped"));
            }
        }
        if let Some(name) = &rule.monitor_name {
            if !wm.monitors.iter().any(|m| &m.name == name) {
                warnings.push(format!("monitor {name:?} does not exist; skipped"));
            }
        }
        Ok(RulePlan {
            window,
            rule_name: Some(rule.name.clone()),
            changes: rule.describe_actions(),
            warnings,
        })
    }

    /// Apply the winning rule to one window through the model.
    pub fn apply(&self, wm: &mut Wm, window: u64) -> Result<RuleReport, String> {
        let plan = self.plan(wm, window)?;
        let Some(rule) = wm
            .window(window)
            .and_then(|w| self.winner(&w.app, &w.title).cloned())
        else {
            return Ok(RuleReport {
                window,
                rule_name: None,
                applied: Vec::new(),
                warnings: plan.warnings,
            });
        };
        let mut applied = Vec::new();
        let mut warnings = plan.warnings;
        // Monitor first (it re-homes to that monitor's
        // workspace), then the explicit workspace.
        if let Some(name) = &rule.monitor_name {
            if let Some(m) = wm.monitors.iter().find(|m| &m.name == name).map(|m| m.id) {
                match wm.move_window_to_monitor(window, m) {
                    Ok(()) => applied.push(format!("monitor {name:?}")),
                    Err(e) => warnings.push(e),
                }
            }
        }
        if let Some(name) = &rule.workspace_name {
            if let Some(ws) = wm.workspaces.iter().find(|s| &s.name == name).map(|s| s.id) {
                match wm.move_window_to_workspace(window, ws) {
                    Ok(()) => applied.push(format!("workspace {name:?}")),
                    Err(e) => warnings.push(e),
                }
            }
        }
        if let Some(z) = rule.snap {
            match wm.snap(window, z) {
                Ok(()) => applied.push(format!("snap {}", z.label())),
                Err(e) => warnings.push(e),
            }
        } else if let Some(f) = rule.floating {
            match wm.set_floating(window, f) {
                Ok(()) => applied.push(if f { "float".into() } else { "tile".into() }),
                Err(e) => warnings.push(e),
            }
        }
        if let Some(s) = rule.state {
            match wm.set_state(window, s) {
                Ok(()) => applied.push(format!("state {}", s.label())),
                Err(e) => warnings.push(e),
            }
        }
        if let Some(w) = wm.window_mut(window) {
            if let Some(v) = rule.sticky {
                w.sticky = v;
                applied.push(format!("sticky {v}"));
            }
            if let Some(v) = rule.always_on_top {
                w.always_on_top = v;
                applied.push(format!("always-on-top {v}"));
            }
            if let Some(v) = rule.min_w {
                w.min_w = v;
            }
            if let Some(v) = rule.min_h {
                w.min_h = v;
            }
            if rule.min_w.is_some() || rule.min_h.is_some() {
                applied.push(format!("min-size {}x{}", w.min_w, w.min_h));
            }
        }
        match rule.focus {
            Some(true) => {
                // Switch the monitor to the window's workspace
                // first, like Alt-Tab commit.
                if let Some(w) = wm.window(window) {
                    let (mon, ws) = (w.monitor, w.workspace);
                    let _ = wm.switch_workspace(mon, ws);
                }
                if wm.focus(window) {
                    applied.push("focus".into());
                }
            }
            Some(false) => {
                if wm.focused == Some(window) {
                    wm.focused = None;
                    if let Some(next) =
                        wm.mru.iter().copied().find(|x| {
                            *x != window && wm.window(*x).is_some_and(|w| wm.is_visible(w))
                        })
                    {
                        wm.focus(next);
                    }
                }
                applied.push("no-focus".into());
            }
            None => {}
        }
        Ok(RuleReport {
            window,
            rule_name: Some(rule.name),
            applied,
            warnings,
        })
    }

    /// Apply to every window (e.g. after editing rules).
    /// Windows with no matching rule are counted, not errors.
    pub fn apply_all(&self, wm: &mut Wm) -> Vec<RuleReport> {
        let ids: Vec<u64> = wm.windows.iter().map(|w: &Window| w.id).collect();
        ids.into_iter()
            .filter_map(|id| self.apply(wm, id).ok())
            .collect()
    }

    // ----- text format -----
    pub fn serialize(&self) -> String {
        let mut out = String::from(RULES_HEADER);
        out.push('\n');
        for r in &self.rules {
            let fields: Vec<String> = vec![
                "rule".into(),
                esc(&r.name),
                r.priority.to_string(),
                esc_opt(&r.app_exact),
                esc_opt(&r.app_contains),
                esc_opt(&r.title_contains),
                esc_opt(&r.title_exact),
                esc_opt(&r.workspace_name),
                esc_opt(&r.monitor_name),
                opt_bool(r.floating),
                r.snap.map(|z| z.label().to_string()).unwrap_or_default(),
                r.state.map(|s| s.label().to_string()).unwrap_or_default(),
                opt_bool(r.sticky),
                opt_bool(r.always_on_top),
                opt_bool(r.focus),
                r.min_w.map(|v| v.to_string()).unwrap_or_default(),
                r.min_h.map(|v| v.to_string()).unwrap_or_default(),
            ];
            out.push_str(&fields.join("\t"));
            out.push('\n');
        }
        out
    }

    /// Tolerant parse: returns the set plus per-line problems.
    pub fn deserialize(text: &str) -> (RuleSet, Vec<String>) {
        let mut set = RuleSet::new();
        let mut problems = Vec::new();
        for (lineno, line) in text.lines().enumerate() {
            // Not trim_end(): trailing empty fields are tabs.
            let line = line.trim_end_matches('\r');
            if line.is_empty() || line == RULES_HEADER {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() != 17 || f[0] != "rule" {
                problems.push(format!("line {}: not a rule record", lineno + 1));
                continue;
            }
            let mut r = WindowRule::new(&unesc(f[1]));
            r.priority = f[2].parse().unwrap_or(0);
            r.app_exact = opt_str(f[3]);
            r.app_contains = opt_str(f[4]);
            r.title_contains = opt_str(f[5]);
            r.title_exact = opt_str(f[6]);
            r.workspace_name = opt_str(f[7]);
            r.monitor_name = opt_str(f[8]);
            r.floating = parse_bool(f[9]);
            r.snap = SnapZone::ALL.iter().find(|z| z.label() == f[10]).copied();
            if !f[10].is_empty() && r.snap.is_none() {
                problems.push(format!(
                    "line {}: unknown snap zone {:?}",
                    lineno + 1,
                    f[10]
                ));
            }
            r.state = [
                WindowState::Normal,
                WindowState::Minimized,
                WindowState::Maximized,
                WindowState::Fullscreen,
            ]
            .into_iter()
            .find(|s| s.label() == f[11]);
            if !f[11].is_empty() && r.state.is_none() {
                problems.push(format!("line {}: unknown state {:?}", lineno + 1, f[11]));
            }
            r.sticky = parse_bool(f[12]);
            r.always_on_top = parse_bool(f[13]);
            r.focus = parse_bool(f[14]);
            r.min_w = f[15].parse().ok();
            r.min_h = f[16].parse().ok();
            // Re-sanitise matcher text from an untrusted file.
            r.app_exact = r
                .app_exact
                .map(|v| sanitize_display_text(&v, MAX_APP_CHARS));
            r.app_contains = r
                .app_contains
                .map(|v| sanitize_display_text(&v, MAX_APP_CHARS));
            r.title_contains = r
                .title_contains
                .map(|v| sanitize_display_text(&v, MAX_TITLE_CHARS));
            r.title_exact = r
                .title_exact
                .map(|v| sanitize_display_text(&v, MAX_TITLE_CHARS));
            match set.add(r) {
                Ok(()) => {}
                Err(e) => problems.push(format!("line {}: {e}", lineno + 1)),
            }
            if set.rules.len() >= MAX_RULES {
                problems.push(format!("rule cap {MAX_RULES} reached; rest ignored"));
                break;
            }
        }
        (set, problems)
    }
}

fn esc(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\t', "%09")
        .replace('\n', "%0A")
        .replace('\r', "%0D")
}

fn esc_opt(v: &Option<String>) -> String {
    v.as_deref().map(esc).unwrap_or_default()
}

fn unesc(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn opt_str(s: &str) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(unesc(s))
    }
}

fn opt_bool(v: Option<bool>) -> String {
    match v {
        Some(true) => "1".into(),
        Some(false) => "0".into(),
        None => String::new(),
    }
}

fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// Placement a rule would produce, for previews that do not
/// want the full plan. `None` = rule leaves placement alone.
pub fn rule_placement(rule: &WindowRule) -> Option<Placement> {
    if let Some(z) = rule.snap {
        Some(Placement::Snapped(z))
    } else {
        rule.floating.map(|f| {
            if f {
                Placement::Floating
            } else {
                Placement::Tiled
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::demo_wm;

    fn chat_rule() -> WindowRule {
        let mut r = WindowRule::for_app("chat to workspace 3", "chat-app");
        r.workspace_name = Some("3 · Chat".into());
        r.focus = Some(false);
        r
    }

    #[test]
    fn priority_then_specificity_then_order() {
        let mut set = RuleSet::new();
        let mut broad = WindowRule::new("broad");
        broad.app_contains = Some("chat".into());
        broad.floating = Some(true);
        set.add(broad).unwrap();
        set.add(chat_rule()).unwrap();
        // Exact app (specificity 40) beats substring (20).
        assert_eq!(
            set.winner("chat-app", "hi").unwrap().name,
            "chat to workspace 3"
        );
        // Explicit priority overrides specificity.
        let mut urgent = WindowRule::new("urgent");
        urgent.app_contains = Some("chat".into());
        urgent.priority = 10;
        urgent.sticky = Some(true);
        set.add(urgent).unwrap();
        assert_eq!(set.winner("chat-app", "hi").unwrap().name, "urgent");
        assert!(set.explain("chat-app", "hi").contains("urgent"));
        assert!(set.winner("other", "hi").is_none());
        assert!(set.explain("other", "hi").contains("no rule"));
    }

    #[test]
    fn validation_refuses_match_all_and_conflicts() {
        let mut set = RuleSet::new();
        let mut all = WindowRule::new("all");
        all.floating = Some(true);
        assert!(set.add(all).is_err());
        let mut noact = WindowRule::for_app("noact", "x");
        assert!(set.add(noact.clone()).is_err());
        noact.floating = Some(true);
        noact.snap = Some(SnapZone::LeftHalf);
        assert!(set.add(noact).is_err());
        set.add(chat_rule()).unwrap();
        assert!(set.add(chat_rule()).is_err(), "duplicate name");
        assert!(set.remove("chat to workspace 3"));
        assert!(!set.remove("chat to workspace 3"));
    }

    #[test]
    fn apply_moves_and_unfocuses() {
        let mut wm = demo_wm();
        let ws1 = wm.workspaces[0].id;
        let mon = wm.primary_monitor().unwrap().id;
        let id = wm.add_window("hello", "chat-app", ws1, mon).unwrap();
        assert_eq!(wm.focused, Some(id));
        let mut set = RuleSet::new();
        set.add(chat_rule()).unwrap();
        let plan = set.plan(&wm, id).unwrap();
        assert!(plan.warnings.is_empty(), "{plan:?}");
        assert!(plan.changes.iter().any(|c| c.contains("workspace")));
        let report = set.apply(&mut wm, id).unwrap();
        let ws3 = wm
            .workspaces
            .iter()
            .find(|s| s.name == "3 · Chat")
            .unwrap()
            .id;
        assert_eq!(wm.window(id).unwrap().workspace, ws3);
        assert_ne!(wm.focused, Some(id), "no-focus rule must not steal focus");
        assert!(report.applied.iter().any(|c| c == "no-focus"));
    }

    #[test]
    fn unknown_workspace_warns_and_rest_applies() {
        let mut wm = demo_wm();
        let ws1 = wm.workspaces[0].id;
        let mon = wm.primary_monitor().unwrap().id;
        let id = wm.add_window("t", "term", ws1, mon).unwrap();
        let mut r = WindowRule::for_app("term float", "term");
        r.workspace_name = Some("no such workspace".into());
        r.floating = Some(true);
        r.sticky = Some(true);
        let mut set = RuleSet::new();
        set.add(r).unwrap();
        let report = set.apply(&mut wm, id).unwrap();
        assert_eq!(report.warnings.len(), 1);
        assert_eq!(wm.window(id).unwrap().placement, Placement::Floating);
        assert!(wm.window(id).unwrap().sticky);
    }

    #[test]
    fn snap_state_and_min_size_apply() {
        let mut wm = demo_wm();
        let ws1 = wm.workspaces[0].id;
        let mon = wm.primary_monitor().unwrap().id;
        let id = wm.add_window("doc", "editor", ws1, mon).unwrap();
        let mut r = WindowRule::for_app("editor left", "editor");
        r.snap = Some(SnapZone::LeftHalf);
        r.min_w = Some(400);
        r.min_h = Some(300);
        r.always_on_top = Some(true);
        let mut set = RuleSet::new();
        set.add(r).unwrap();
        set.apply(&mut wm, id).unwrap();
        let w = wm.window(id).unwrap();
        assert_eq!(w.placement, Placement::Snapped(SnapZone::LeftHalf));
        assert_eq!((w.min_w, w.min_h), (400, 300));
        assert!(w.always_on_top);
    }

    #[test]
    fn serialize_roundtrip_and_hostile_input() {
        let mut set = RuleSet::new();
        set.add(chat_rule()).unwrap();
        let mut r = WindowRule::new("tabs\tand%percents");
        // Title matcher is re-sanitised on load (tab -> space).
        r.title_contains = Some("100% done".into());
        r.state = Some(WindowState::Minimized);
        set.add(r).unwrap();
        let text = set.serialize();
        let (back, problems) = RuleSet::deserialize(&text);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(back, set);
        let (empty, problems) = RuleSet::deserialize("garbage\nrule\ttoo\tfew\n");
        assert!(empty.rules.is_empty());
        assert_eq!(problems.len(), 2);
    }

    #[test]
    fn apply_all_counts_unmatched() {
        let mut wm = demo_wm();
        let mut set = RuleSet::new();
        set.add(chat_rule()).unwrap();
        let reports = set.apply_all(&mut wm);
        assert_eq!(reports.len(), wm.windows.len());
        assert!(reports.iter().all(|r| r.rule_name.is_none()));
    }
}
