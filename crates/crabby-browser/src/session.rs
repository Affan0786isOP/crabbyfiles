//! Tab and session model: per-tab back/forward stacks, pinning,
//! zoom, recently-closed restore, and a line-based session format
//! for restore-on-launch. No rendering or network here — a tab is
//! navigation state only until the web engine exists.

use crate::url::InternalPage;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavEntry {
    pub url: String,
    pub title: String,
}

impl NavEntry {
    pub fn new(url: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            title: title.into(),
        }
    }
}

/// Load state: external pages start in `NoEngine` (not fetched
/// yet); the shell moves them to `Ready` after the engine slice
/// renders them, or `Blocked` when loading fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadState {
    /// Internal page rendered by the shell.
    Ready,
    /// External URL recorded; engine has not loaded it yet.
    NoEngine,
    /// Address was refused (see message on the tab).
    Blocked,
}

#[derive(Clone, Debug)]
pub struct Tab {
    pub id: u64,
    pub current: NavEntry,
    pub back: Vec<NavEntry>,
    pub forward: Vec<NavEntry>,
    pub pinned: bool,
    pub zoom: f32,
    /// Page scroll offset, restored on tab switch / relaunch.
    pub scroll: f32,
    pub load_state: LoadState,
    pub reload_count: u32,
    pub notice: Option<String>,
}

impl Tab {
    pub fn new(id: u64, entry: NavEntry) -> Self {
        let load_state = if entry.url.starts_with("crabby://") {
            LoadState::Ready
        } else {
            LoadState::NoEngine
        };
        Self {
            id,
            current: entry,
            back: Vec::new(),
            forward: Vec::new(),
            pinned: false,
            zoom: 1.0,
            scroll: 0.0,
            load_state,
            reload_count: 0,
            notice: None,
        }
    }

    pub fn start_page(id: u64) -> Self {
        Self::new(
            id,
            NavEntry::new(InternalPage::Start.url(), InternalPage::Start.title()),
        )
    }

    pub fn title(&self) -> &str {
        if self.current.title.is_empty() {
            &self.current.url
        } else {
            &self.current.title
        }
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }
    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// Navigate, pushing the current entry onto the back stack.
    /// Navigating to the same URL is a reload, not a new entry.
    pub fn navigate(&mut self, entry: NavEntry) {
        if entry.url == self.current.url {
            self.current.title = entry.title;
            self.reload();
            return;
        }
        let old = std::mem::replace(&mut self.current, entry);
        self.scroll = 0.0;
        self.back.push(old);
        if self.back.len() > MAX_TAB_STACK {
            self.back.remove(0);
        }
        self.forward.clear();
        self.notice = None;
        self.load_state = if self.current.url.starts_with("crabby://") {
            LoadState::Ready
        } else {
            LoadState::NoEngine
        };
    }

    pub fn go_back(&mut self) -> Option<&NavEntry> {
        let prev = self.back.pop()?;
        let cur = std::mem::replace(&mut self.current, prev);
        self.forward.push(cur);
        self.refresh_load_state();
        Some(&self.current)
    }

    pub fn go_forward(&mut self) -> Option<&NavEntry> {
        let next = self.forward.pop()?;
        let cur = std::mem::replace(&mut self.current, next);
        self.back.push(cur);
        self.refresh_load_state();
        Some(&self.current)
    }

    fn refresh_load_state(&mut self) {
        self.notice = None;
        self.load_state = if self.current.url.starts_with("crabby://") {
            LoadState::Ready
        } else {
            LoadState::NoEngine
        };
    }

    pub fn reload(&mut self) {
        self.reload_count = self.reload_count.saturating_add(1);
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        // NaN/inf from a corrupt profile must not poison layout.
        self.zoom = if zoom.is_finite() {
            zoom.clamp(0.25, 5.0)
        } else {
            1.0
        };
    }
    /// Standard browser zoom ladder (percent).
    pub fn zoom_in(&mut self) {
        self.zoom = ZOOM_LADDER
            .iter()
            .chain(ZOOM_LADDER_HIGH.iter())
            .copied()
            .find(|z| *z > self.zoom + 0.001)
            .unwrap_or(5.0);
    }
    pub fn zoom_out(&mut self) {
        self.zoom = ZOOM_LADDER_HIGH
            .iter()
            .chain(ZOOM_LADDER.iter())
            .rev()
            .copied()
            .find(|z| *z < self.zoom - 0.001)
            .unwrap_or(0.25);
    }
    pub fn zoom_label(&self) -> String {
        format!("{:.0}%", self.zoom * 100.0)
    }
}

pub const MAX_RECENTLY_CLOSED: usize = 25;
/// Hard cap on restored/open tabs and per-tab history stack,
/// so a corrupt profile or runaway agent cannot allocate
/// unbounded session state.
pub const MAX_TABS: usize = 200;
pub const MAX_TAB_STACK: usize = 100;
pub const ZOOM_LADDER: [f32; 13] = [
    0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0,
];
/// Extended ladder above 200% (Ctrl+plus keeps going).
pub const ZOOM_LADDER_HIGH: [f32; 4] = [2.5, 3.0, 4.0, 5.0];

#[derive(Clone, Debug)]
pub struct Session {
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
    recently_closed: Vec<Tab>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        let mut s = Self {
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            recently_closed: Vec::new(),
        };
        s.open_start_tab();
        s
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }
    pub fn active_index(&self) -> usize {
        self.active
    }
    pub fn active(&self) -> &Tab {
        &self.tabs[self.active]
    }
    pub fn active_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn open_start_tab(&mut self) -> usize {
        let id = self.alloc_id();
        self.tabs.push(Tab::start_page(id));
        self.active = self.tabs.len() - 1;
        self.active
    }

    pub fn open_tab(&mut self, entry: NavEntry, activate: bool) -> usize {
        let id = self.alloc_id();
        // New tabs open right of the active tab, like Edge/Chrome.
        let at = (self.active + 1).min(self.tabs.len());
        self.tabs.insert(at, Tab::new(id, entry));
        if activate {
            self.active = at;
        } else if at <= self.active {
            self.active += 1;
        }
        at
    }

    pub fn duplicate_active(&mut self) -> usize {
        let entry = self.active().current.clone();
        let zoom = self.active().zoom;
        let idx = self.open_tab(entry, true);
        self.tabs[idx].zoom = zoom;
        idx
    }

    /// Close a tab. Closing the last tab leaves a fresh start tab
    /// (the shell stays open); the closed tab is restorable either
    /// way. Returns the closed tab's title.
    pub fn close_tab(&mut self, index: usize) -> Option<String> {
        if index >= self.tabs.len() {
            return None;
        }
        let closed = self.tabs.remove(index);
        let title = closed.title().to_string();
        self.recently_closed.push(closed);
        if self.recently_closed.len() > MAX_RECENTLY_CLOSED {
            self.recently_closed.remove(0);
        }
        if self.tabs.is_empty() {
            let id = self.alloc_id();
            self.tabs.push(Tab::start_page(id));
            self.active = 0;
        } else if index < self.active {
            self.active -= 1;
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        Some(title)
    }

    pub fn restore_closed(&mut self) -> Option<usize> {
        let mut tab = self.recently_closed.pop()?;
        tab.id = self.alloc_id();
        let at = (self.active + 1).min(self.tabs.len());
        self.tabs.insert(at, tab);
        self.active = at;
        Some(at)
    }

    pub fn recently_closed_titles(&self) -> Vec<String> {
        self.recently_closed
            .iter()
            .rev()
            .map(|t| t.title().to_string())
            .collect()
    }

    pub fn activate(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
    }

    pub fn cycle(&mut self, delta: isize) {
        let n = self.tabs.len() as isize;
        if n == 0 {
            return;
        }
        self.active = (self.active as isize + delta).rem_euclid(n) as usize;
    }

    /// Pin/unpin, keeping pinned tabs grouped at the left in their
    /// existing relative order. Returns the tab's new index.
    pub fn toggle_pin(&mut self, index: usize) -> Option<usize> {
        if index >= self.tabs.len() {
            return None;
        }
        let active_id = self.active().id;
        self.tabs[index].pinned = !self.tabs[index].pinned;
        let id = self.tabs[index].id;
        // Stable partition: pinned first.
        self.tabs.sort_by_key(|t| !t.pinned);
        self.active = self
            .tabs
            .iter()
            .position(|t| t.id == active_id)
            .unwrap_or(0);
        self.tabs.iter().position(|t| t.id == id)
    }

    /// Close every tab except `keep` (pinned tabs survive, as in
    /// Edge/Chrome). Closed tabs stay restorable. Returns count.
    pub fn close_others(&mut self, keep: usize) -> usize {
        if keep >= self.tabs.len() {
            return 0;
        }
        let keep_id = self.tabs[keep].id;
        let mut closed = 0;
        let mut i = 0;
        while i < self.tabs.len() {
            if self.tabs[i].id != keep_id && !self.tabs[i].pinned {
                let tab = self.tabs.remove(i);
                self.recently_closed.push(tab);
                closed += 1;
            } else {
                i += 1;
            }
        }
        while self.recently_closed.len() > MAX_RECENTLY_CLOSED {
            self.recently_closed.remove(0);
        }
        self.active = self.tabs.iter().position(|t| t.id == keep_id).unwrap_or(0);
        closed
    }

    /// Close unpinned tabs to the right of `index`. Returns count.
    pub fn close_to_right(&mut self, index: usize) -> usize {
        let mut closed = 0;
        let mut i = index + 1;
        while i < self.tabs.len() {
            if self.tabs[i].pinned {
                i += 1;
            } else {
                let tab = self.tabs.remove(i);
                self.recently_closed.push(tab);
                closed += 1;
            }
        }
        while self.recently_closed.len() > MAX_RECENTLY_CLOSED {
            self.recently_closed.remove(0);
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
        closed
    }

    /// Recently closed tabs, most recent first: (title, url).
    pub fn recently_closed(&self) -> Vec<(String, String)> {
        self.recently_closed
            .iter()
            .rev()
            .map(|t| (t.title().to_string(), t.current.url.clone()))
            .collect()
    }

    /// Restore the `n`th most recently closed tab (0 = latest).
    pub fn restore_closed_at(&mut self, n: usize) -> Option<usize> {
        if n >= self.recently_closed.len() {
            return None;
        }
        let idx = self.recently_closed.len() - 1 - n;
        let mut tab = self.recently_closed.remove(idx);
        tab.id = self.alloc_id();
        let at = (self.active + 1).min(self.tabs.len());
        self.tabs.insert(at, tab);
        self.active = at;
        Some(at)
    }

    /// Tab search: indices whose title or URL contains `query`
    /// (case-insensitive). Empty query matches every tab.
    pub fn search_tabs(&self, query: &str) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        self.tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                q.is_empty()
                    || t.title().to_lowercase().contains(&q)
                    || t.current.url.to_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return;
        }
        let active_id = self.active().id;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self
            .tabs
            .iter()
            .position(|t| t.id == active_id)
            .unwrap_or(0);
    }

    /// Session format v2: one record per line, tab-separated,
    /// `\t`/`\n`/`\r`/`\\` escaped in url/title.
    /// `tab<TAB>active<TAB>pinned<TAB>zoom<TAB>scroll<TAB>url<TAB>title`,
    /// then `back<TAB>url<TAB>title` / `forward<TAB>url<TAB>title`
    /// lines belonging to that tab (oldest first for back), and
    /// `closed<TAB>pinned<TAB>zoom<TAB>scroll<TAB>url<TAB>title`
    /// (+ its back/forward lines) for recently-closed tabs.
    /// v1 lines (`active<TAB>pinned<TAB>zoom<TAB>url<TAB>title`)
    /// still deserialize, so old profiles restore.
    pub fn serialize(&self) -> String {
        fn tab_lines(out: &mut String, kind: &str, tab: &Tab, active: bool) {
            if kind == "tab" {
                out.push_str(&format!(
                    "tab\t{}\t{}\t{:.2}\t{:.0}\t{}\t{}\n",
                    u8::from(active),
                    u8::from(tab.pinned),
                    tab.zoom,
                    tab.scroll,
                    escape(&tab.current.url),
                    escape(&tab.current.title),
                ));
            } else {
                out.push_str(&format!(
                    "closed\t{}\t{:.2}\t{:.0}\t{}\t{}\n",
                    u8::from(tab.pinned),
                    tab.zoom,
                    tab.scroll,
                    escape(&tab.current.url),
                    escape(&tab.current.title),
                ));
            }
            for e in &tab.back {
                out.push_str(&format!("back\t{}\t{}\n", escape(&e.url), escape(&e.title)));
            }
            for e in &tab.forward {
                out.push_str(&format!(
                    "forward\t{}\t{}\n",
                    escape(&e.url),
                    escape(&e.title)
                ));
            }
        }
        let mut out = String::from("# crabby-browser session v2\n");
        for (i, tab) in self.tabs.iter().enumerate() {
            tab_lines(&mut out, "tab", tab, i == self.active);
        }
        for tab in &self.recently_closed {
            tab_lines(&mut out, "closed", tab, false);
        }
        out
    }

    pub fn deserialize(text: &str) -> Option<Session> {
        // Bound the input itself before splitting lines.
        let text = &text[..text.len().min(16 * 1024 * 1024)];
        let mut session = Session {
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            recently_closed: Vec::new(),
        };
        // Which tab back/forward lines attach to: (is_closed, index).
        let mut attach: Option<(bool, usize)> = None;
        for line in text.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            match fields[0] {
                "tab" if fields.len() == 7 && session.tabs.len() < MAX_TABS => {
                    let id = session.alloc_id();
                    let mut tab = Tab::new(
                        id,
                        restored_entry(&unescape(fields[5]), &unescape(fields[6])),
                    );
                    tab.pinned = fields[2] == "1";
                    if let Ok(z) = fields[3].parse::<f32>() {
                        tab.set_zoom(z);
                    }
                    tab.scroll = fields[4]
                        .parse::<f32>()
                        .ok()
                        .filter(|v| v.is_finite())
                        .unwrap_or(0.0)
                        .clamp(0.0, 10_000_000.0);
                    if fields[1] == "1" {
                        session.active = session.tabs.len();
                    }
                    session.tabs.push(tab);
                    attach = Some((false, session.tabs.len() - 1));
                }
                "closed"
                    if fields.len() == 6 && session.recently_closed.len() < MAX_RECENTLY_CLOSED =>
                {
                    let id = session.alloc_id();
                    let mut tab = Tab::new(
                        id,
                        restored_entry(&unescape(fields[4]), &unescape(fields[5])),
                    );
                    tab.pinned = fields[1] == "1";
                    if let Ok(z) = fields[2].parse::<f32>() {
                        tab.set_zoom(z);
                    }
                    tab.scroll = fields[3]
                        .parse::<f32>()
                        .ok()
                        .filter(|v| v.is_finite())
                        .unwrap_or(0.0)
                        .clamp(0.0, 10_000_000.0);
                    session.recently_closed.push(tab);
                    attach = Some((true, session.recently_closed.len() - 1));
                }
                "back" | "forward" if fields.len() == 3 => {
                    if let Some((is_closed, idx)) = attach {
                        let entry = restored_entry(&unescape(fields[1]), &unescape(fields[2]));
                        let tab = if is_closed {
                            session.recently_closed.get_mut(idx)
                        } else {
                            session.tabs.get_mut(idx)
                        };
                        if let Some(tab) = tab {
                            let stack = if fields[0] == "back" {
                                &mut tab.back
                            } else {
                                &mut tab.forward
                            };
                            if stack.len() < MAX_TAB_STACK {
                                stack.push(entry);
                            }
                        }
                    }
                }
                // v1 line.
                _ if fields.len() == 5
                    && matches!(fields[0], "0" | "1")
                    && session.tabs.len() < MAX_TABS =>
                {
                    let id = session.alloc_id();
                    let mut tab = Tab::new(
                        id,
                        restored_entry(&unescape(fields[3]), &unescape(fields[4])),
                    );
                    tab.pinned = fields[1] == "1";
                    if let Ok(z) = fields[2].parse::<f32>() {
                        tab.set_zoom(z);
                    }
                    if fields[0] == "1" {
                        session.active = session.tabs.len();
                    }
                    session.tabs.push(tab);
                    attach = Some((false, session.tabs.len() - 1));
                }
                _ => {}
            }
        }
        while session.recently_closed.len() > MAX_RECENTLY_CLOSED {
            session.recently_closed.remove(0);
        }
        if session.tabs.is_empty() {
            return None;
        }
        if session.active >= session.tabs.len() {
            session.active = 0;
        }
        Some(session)
    }
}

/// Restored entries: only schemes the shell can open, URLs
/// normalized (credentials stripped), titles capped. A
/// javascript:/vbscript: tab in a tampered profile becomes
/// the start page instead of a click-to-run restore.
fn restored_entry(url: &str, title: &str) -> NavEntry {
    let title: String = title.chars().take(512).collect();
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("data:text/html") || lower.starts_with("data:text/plain") {
        if url.len() <= 64 * 1024 {
            return NavEntry::new(url.to_string(), title);
        }
    }
    match crate::library::storable_url(url, true) {
        Some(normalized) => NavEntry::new(normalized, title),
        None => NavEntry::new(
            InternalPage::Start.url(),
            if title.is_empty() {
                InternalPage::Start.title().to_string()
            } else {
                title
            },
        ),
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Per-site zoom memory: host -> zoom, applied when a tab lands
/// on a site the user zoomed before (100% entries are dropped).
#[derive(Clone, Debug, Default)]
pub struct SiteZoom {
    entries: Vec<(String, f32)>,
}

/// Host key for a URL (lowercase, port stripped); None for
/// internal/data/about URLs where zoom memory makes no sense.
pub fn host_key(url: &str) -> Option<String> {
    let parsed = crate::url::parse_absolute(url)?;
    if !matches!(parsed.scheme.as_str(), "http" | "https") || parsed.host.is_empty() {
        return None;
    }
    Some(parsed.host)
}

impl SiteZoom {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn get(&self, url: &str) -> Option<f32> {
        let host = host_key(url)?;
        self.entries
            .iter()
            .find(|(h, _)| *h == host)
            .map(|(_, z)| *z)
    }
    pub fn set(&mut self, url: &str, zoom: f32) {
        let Some(host) = host_key(url) else { return };
        self.entries.retain(|(h, _)| *h != host);
        if zoom.is_finite() && (zoom - 1.0).abs() > 0.001 {
            self.entries.push((host, zoom.clamp(0.25, 5.0)));
        }
        if self.entries.len() > 500 {
            self.entries.remove(0);
        }
    }
    pub fn entries(&self) -> &[(String, f32)] {
        &self.entries
    }
    pub fn restore(&mut self, entries: Vec<(String, f32)>) {
        let mut seen = std::collections::HashSet::new();
        self.entries = entries
            .into_iter()
            .filter(|(h, z)| {
                !h.is_empty()
                    && h.len() <= 253
                    && (0.25..=5.0).contains(z)
                    && seen.insert(h.to_ascii_lowercase())
            })
            .map(|(h, z)| (h.to_ascii_lowercase(), z))
            .take(500)
            .collect();
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(url: &str) -> NavEntry {
        NavEntry::new(url, url)
    }

    #[test]
    fn back_forward_stacks() {
        let mut s = Session::new();
        let tab = s.active_mut();
        tab.navigate(entry("https://example.com/"));
        tab.navigate(entry("https://example.org/"));
        assert!(tab.can_go_back() && !tab.can_go_forward());
        assert_eq!(tab.go_back().unwrap().url, "https://example.com/");
        assert_eq!(tab.go_back().unwrap().url, "crabby://start");
        assert!(tab.go_back().is_none());
        assert_eq!(tab.go_forward().unwrap().url, "https://example.com/");
        // Fresh navigation clears the forward stack.
        tab.navigate(entry("https://example.net/"));
        assert!(!tab.can_go_forward());
        assert_eq!(tab.back.last().unwrap().url, "https://example.com/");
    }

    #[test]
    fn same_url_navigate_is_reload() {
        let mut s = Session::new();
        let tab = s.active_mut();
        tab.navigate(entry("https://example.com/"));
        tab.navigate(entry("https://example.com/"));
        assert_eq!(tab.back.len(), 1);
        assert_eq!(tab.reload_count, 1);
    }

    #[test]
    fn load_state_is_honest_about_engine() {
        let mut s = Session::new();
        assert_eq!(s.active().load_state, LoadState::Ready);
        s.active_mut().navigate(entry("https://example.com/"));
        assert_eq!(s.active().load_state, LoadState::NoEngine);
        s.active_mut().go_back();
        assert_eq!(s.active().load_state, LoadState::Ready);
    }

    #[test]
    fn close_activates_neighbor_and_last_tab_reopens_start() {
        let mut s = Session::new();
        s.open_tab(entry("https://a.example/"), true);
        s.open_tab(entry("https://b.example/"), true);
        assert_eq!(s.tabs().len(), 3);
        s.close_tab(2);
        assert_eq!(s.active().current.url, "https://a.example/");
        s.close_tab(0);
        s.close_tab(0);
        assert_eq!(s.tabs().len(), 1);
        assert_eq!(s.active().current.url, "crabby://start");
    }

    #[test]
    fn restore_closed_brings_tab_back() {
        let mut s = Session::new();
        s.open_tab(entry("https://a.example/"), true);
        s.active_mut().navigate(entry("https://a.example/deep"));
        s.close_tab(s.active_index());
        assert_eq!(s.recently_closed_titles().len(), 1);
        let idx = s.restore_closed().unwrap();
        assert_eq!(s.tabs()[idx].current.url, "https://a.example/deep");
        assert!(s.tabs()[idx].can_go_back());
        assert!(s.restore_closed().is_none());
    }

    #[test]
    fn pin_groups_left_and_keeps_active() {
        let mut s = Session::new();
        s.open_tab(entry("https://a.example/"), false);
        s.open_tab(entry("https://b.example/"), true);
        let new_idx = s.toggle_pin(2).unwrap();
        assert_eq!(new_idx, 0);
        assert!(s.tabs()[0].pinned);
        assert_eq!(s.active().current.url, "https://b.example/");
        s.toggle_pin(0);
        assert!(!s.tabs()[0].pinned);
    }

    #[test]
    fn cycle_and_zoom_clamp() {
        let mut s = Session::new();
        s.open_tab(entry("https://a.example/"), true);
        s.cycle(1);
        assert_eq!(s.active_index(), 0);
        s.cycle(-1);
        assert_eq!(s.active_index(), 1);
        let tab = s.active_mut();
        tab.set_zoom(100.0);
        assert_eq!(tab.zoom, 5.0);
        tab.set_zoom(0.01);
        assert_eq!(tab.zoom, 0.25);
    }

    #[test]
    fn session_roundtrip_with_escapes() {
        let mut s = Session::new();
        s.open_tab(
            NavEntry::new("https://example.com/?q=a\tb", "Title\nwith \\ slash"),
            true,
        );
        s.toggle_pin(0);
        s.active_mut().set_zoom(1.5);
        let text = s.serialize();
        let restored = Session::deserialize(&text).unwrap();
        assert_eq!(restored.tabs().len(), 2);
        assert!(restored.tabs()[0].pinned);
        assert_eq!(restored.active().current.title, "Title\nwith \\ slash");
        // Tabs in URLs are stripped on restore (WHATWG preprocessing).
        assert_eq!(restored.active().current.url, "https://example.com/?q=ab");
        assert!((restored.active().zoom - 1.5).abs() < 0.001);
        assert!(Session::deserialize("garbage\n").is_none());
    }

    #[test]
    fn session_v2_restores_stacks_scroll_and_closed() {
        let mut s = Session::new();
        s.active_mut().navigate(entry("https://a.example/"));
        s.active_mut().navigate(entry("https://b.example/"));
        s.active_mut().go_back();
        s.active_mut().scroll = 640.0;
        s.open_tab(entry("https://c.example/"), true);
        s.close_tab(s.active_index());
        let restored = Session::deserialize(&s.serialize()).unwrap();
        let tab = restored.active();
        assert_eq!(tab.current.url, "https://a.example/");
        assert_eq!(tab.back.len(), 1);
        assert_eq!(tab.forward.len(), 1);
        assert_eq!(tab.forward[0].url, "https://b.example/");
        assert_eq!(tab.scroll, 640.0);
        assert_eq!(restored.recently_closed().len(), 1);
        assert_eq!(restored.recently_closed()[0].1, "https://c.example/");
        // v1 profile lines still restore.
        let v1 = "# crabby-browser session v1\n0\t1\t1.25\thttps://x.example/\tX\n1\t0\t1.00\tcrabby://start\tStart\n";
        let old = Session::deserialize(v1).unwrap();
        assert_eq!(old.tabs().len(), 2);
        assert!(old.tabs()[0].pinned);
        assert_eq!(old.active_index(), 1);
    }

    #[test]
    fn close_others_right_search_and_zoom_ladder() {
        let mut s = Session::new();
        s.open_tab(entry("https://rust.example/"), false);
        s.open_tab(entry("https://news.example/"), false);
        s.open_tab(entry("https://rust.example/docs"), false);
        assert_eq!(s.search_tabs("RUST").len(), 2);
        assert_eq!(s.search_tabs("").len(), 4);
        s.toggle_pin(1);
        // Pinned tab survives close-others (pinning reorders, so
        // keep the start tab by lookup).
        let keep = s
            .tabs()
            .iter()
            .position(|t| t.current.url == "crabby://start")
            .unwrap();
        assert_eq!(s.close_others(keep), 2);
        assert_eq!(s.tabs().len(), 2);
        assert_eq!(s.recently_closed().len(), 2);
        s.restore_closed_at(1);
        assert_eq!(s.tabs().len(), 3);
        let mut t = Tab::start_page(99);
        t.zoom_in();
        assert_eq!(t.zoom, 1.1);
        t.zoom_in();
        t.zoom_in();
        assert_eq!(t.zoom, 1.5);
        t.zoom_out();
        assert_eq!(t.zoom, 1.25);
        t.set_zoom(1.0);
        t.zoom_out();
        assert_eq!(t.zoom, 0.9);
        let mut sz = SiteZoom::new();
        sz.set("https://Example.COM:8443/a?b=1", 1.5);
        assert_eq!(sz.get("https://example.com/other"), Some(1.5));
        sz.set("https://example.com/", 1.0);
        assert_eq!(sz.get("https://example.com/"), None);
        assert_eq!(host_key("crabby://history"), None);
    }

    #[test]
    fn leap2_session_restore_hardening() {
        let text = "# crabby-browser session v2\n\
            tab\t1\t0\tNaN\tinf\tjavascript:alert(1)\tEvil\n\
            tab\t0\t0\t1.50\t120\thttps://user:pass@example.com/\tOk\n\
            back\tdata:text/html,hi\tData\n";
        let s = Session::deserialize(text).unwrap();
        assert_eq!(s.tabs()[0].current.url, "crabby://start");
        assert_eq!(s.tabs()[0].zoom, 1.0);
        assert_eq!(s.tabs()[0].scroll, 0.0);
        assert_eq!(s.tabs()[1].current.url, "https://example.com/");
        assert_eq!(host_key("http://[::1]:8080/a").as_deref(), Some("::1"));
        let mut t = Tab::start_page(1);
        t.set_zoom(f32::NAN);
        assert_eq!(t.zoom, 1.0);
    }
}
