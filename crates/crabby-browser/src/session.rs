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
        self.back.push(old);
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
        self.reload_count += 1;
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom.clamp(0.25, 5.0);
    }
    pub fn zoom_in(&mut self) {
        self.set_zoom(self.zoom * 1.1);
    }
    pub fn zoom_out(&mut self) {
        self.set_zoom(self.zoom / 1.1);
    }
}

pub const MAX_RECENTLY_CLOSED: usize = 25;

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
        self.next_id += 1;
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

    /// Line format, one tab per line:
    /// `active<TAB>pinned<TAB>zoom<TAB>url<TAB>title`
    /// with `\t`, `\n`, `\r`, `\\` escaped in url/title.
    pub fn serialize(&self) -> String {
        let mut out = String::from("# crabby-browser session v1\n");
        for (i, tab) in self.tabs.iter().enumerate() {
            out.push_str(&format!(
                "{}\t{}\t{:.2}\t{}\t{}\n",
                u8::from(i == self.active),
                u8::from(tab.pinned),
                tab.zoom,
                escape(&tab.current.url),
                escape(&tab.current.title),
            ));
        }
        out
    }

    pub fn deserialize(text: &str) -> Option<Session> {
        let mut session = Session {
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            recently_closed: Vec::new(),
        };
        for line in text.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() != 5 {
                continue;
            }
            let id = session.alloc_id();
            let mut tab = Tab::new(id, NavEntry::new(unescape(fields[3]), unescape(fields[4])));
            tab.pinned = fields[1] == "1";
            if let Ok(z) = fields[2].parse::<f32>() {
                tab.set_zoom(z);
            }
            if fields[0] == "1" {
                session.active = session.tabs.len();
            }
            session.tabs.push(tab);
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
        assert_eq!(restored.active().current.url, "https://example.com/?q=a\tb");
        assert!((restored.active().zoom - 1.5).abs() < 0.001);
        assert!(Session::deserialize("garbage\n").is_none());
    }
}
