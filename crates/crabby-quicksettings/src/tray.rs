//! System-tray registry model, designed around the freedesktop
//! StatusNotifierItem (SNI) / AppIndicator protocol - the same
//! design KDE, GNOME (via extension), XFCE and waybar hosts use:
//!
//! - A **watcher** owns `org.kde.StatusNotifierWatcher` on the
//!   session bus. Apps call `RegisterStatusNotifierItem(service)`
//!   and the watcher broadcasts `StatusNotifierItemRegistered`.
//! - The **host** (Crabby Shell's taskbar) calls
//!   `RegisterStatusNotifierHost`, reads `RegisteredStatusNotifierItems`,
//!   and renders one icon per item.
//! - Each **item** implements `org.kde.StatusNotifierItem`:
//!   properties Id, Title, Category, Status (Passive / Active /
//!   NeedsAttention), IconName or IconPixmap, ToolTip, Menu
//!   (a com.canonical.dbusmenu object path); methods Activate(x,y),
//!   SecondaryActivate(x,y), ContextMenu(x,y), Scroll(delta, dir).
//! - Legacy XEmbed tray icons are explicitly out of scope.
//!
//! This crate ships the registry model + overflow/attention
//! logic and the GUI preview. The D-Bus watcher/host transport
//! is the integration step for crabby-shell (it already has a
//! dbus client in the platform crate); nothing here pretends a
//! live bus connection exists.

pub const WATCHER_SERVICE: &str = "org.kde.StatusNotifierWatcher";
pub const WATCHER_PATH: &str = "/StatusNotifierWatcher";
pub const ITEM_INTERFACE: &str = "org.kde.StatusNotifierItem";
pub const MENU_INTERFACE: &str = "com.canonical.dbusmenu";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCategory {
    ApplicationStatus,
    Communications,
    SystemServices,
    Hardware,
}

impl TrayCategory {
    pub fn label(self) -> &'static str {
        match self {
            TrayCategory::ApplicationStatus => "Application",
            TrayCategory::Communications => "Communications",
            TrayCategory::SystemServices => "System",
            TrayCategory::Hardware => "Hardware",
        }
    }
    pub fn sni_value(self) -> &'static str {
        match self {
            TrayCategory::ApplicationStatus => "ApplicationStatus",
            TrayCategory::Communications => "Communications",
            TrayCategory::SystemServices => "SystemServices",
            TrayCategory::Hardware => "Hardware",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayStatus {
    Passive,
    Active,
    NeedsAttention,
}

impl TrayStatus {
    pub fn label(self) -> &'static str {
        match self {
            TrayStatus::Passive => "Passive",
            TrayStatus::Active => "Active",
            TrayStatus::NeedsAttention => "Needs attention",
        }
    }
    pub fn sni_value(self) -> &'static str {
        match self {
            TrayStatus::Passive => "Passive",
            TrayStatus::Active => "Active",
            TrayStatus::NeedsAttention => "NeedsAttention",
        }
    }
    /// Sort weight: attention first, passive last.
    fn rank(self) -> u8 {
        match self {
            TrayStatus::NeedsAttention => 0,
            TrayStatus::Active => 1,
            TrayStatus::Passive => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrayItem {
    /// Unique bus name of the owning app, e.g. ":1.42" or
    /// "org.example.App". Part of the SNI identity.
    pub service: String,
    /// Object path, usually "/StatusNotifierItem".
    pub path: String,
    pub app_id: String,
    pub title: String,
    pub category: TrayCategory,
    pub status: TrayStatus,
    /// Themed icon name (IconName); pixmap fallback is a
    /// transport concern, not modelled here.
    pub icon_name: String,
    pub tooltip: String,
    pub menu_items: Vec<String>,
    /// Registration order (stable tie-breaker).
    pub seq: u64,
}

impl TrayItem {
    pub fn key(&self) -> String {
        format!("{}{}", self.service, self.path)
    }
}

#[derive(Clone, Debug, Default)]
pub struct TrayRegistry {
    items: Vec<TrayItem>,
    next_seq: u64,
}

impl TrayRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register (or re-register: same service+path replaces the
    /// old entry, matching watcher behaviour when an app
    /// restarts). Returns true if this replaced an existing item.
    pub fn register(&mut self, mut item: TrayItem) -> bool {
        let key = item.key();
        if let Some(slot) = self.items.iter_mut().find(|i| i.key() == key) {
            item.seq = slot.seq;
            *slot = item;
            return true;
        }
        item.seq = self.next_seq;
        self.next_seq += 1;
        self.items.push(item);
        false
    }

    pub fn unregister(&mut self, service: &str, path: &str) -> bool {
        let before = self.items.len();
        self.items
            .retain(|i| !(i.service == service && i.path == path));
        self.items.len() != before
    }

    /// A bus name vanishing unregisters everything it owned.
    pub fn owner_vanished(&mut self, service: &str) -> usize {
        let before = self.items.len();
        self.items.retain(|i| i.service != service);
        before - self.items.len()
    }

    pub fn set_status(&mut self, service: &str, path: &str, status: TrayStatus) -> bool {
        match self
            .items
            .iter_mut()
            .find(|i| i.service == service && i.path == path)
        {
            Some(i) => {
                i.status = status;
                true
            }
            None => false,
        }
    }

    pub fn get(&self, service: &str, path: &str) -> Option<&TrayItem> {
        self.items
            .iter()
            .find(|i| i.service == service && i.path == path)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn attention_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.status == TrayStatus::NeedsAttention)
            .count()
    }

    /// Display order: NeedsAttention first, then Active, then
    /// Passive; registration order inside each band.
    pub fn ordered(&self) -> Vec<&TrayItem> {
        let mut v: Vec<&TrayItem> = self.items.iter().collect();
        v.sort_by_key(|i| (i.status.rank(), i.seq));
        v
    }

    /// Split into icons shown on the bar vs the overflow flyout.
    /// Attention items are never hidden in overflow: if they
    /// alone exceed capacity, capacity grows to fit them.
    pub fn split_visible(&self, capacity: usize) -> (Vec<&TrayItem>, Vec<&TrayItem>) {
        let ordered = self.ordered();
        let attention = self.attention_count();
        let cap = capacity.max(attention).min(ordered.len());
        (ordered[..cap].to_vec(), ordered[cap..].to_vec())
    }
}

/// Demo registry, labelled as demo wherever it is shown. Real
/// items arrive from the SNI watcher at integration time.
pub fn demo_registry() -> TrayRegistry {
    let mut r = TrayRegistry::new();
    let mk = |service: &str,
              app: &str,
              title: &str,
              cat,
              status,
              icon: &str,
              tip: &str,
              menu: &[&str]| TrayItem {
        service: service.into(),
        path: "/StatusNotifierItem".into(),
        app_id: app.into(),
        title: title.into(),
        category: cat,
        status,
        icon_name: icon.into(),
        tooltip: tip.into(),
        menu_items: menu.iter().map(|s| s.to_string()).collect(),
        seq: 0,
    };
    r.register(mk(
        ":1.101",
        "crabbyfiles",
        "CrabbyFiles",
        TrayCategory::ApplicationStatus,
        TrayStatus::Active,
        "crabbyfiles",
        "CrabbyFiles - 2 transfers done",
        &["Open CrabbyFiles", "Pause transfers", "Quit"],
    ));
    r.register(mk(
        ":1.102",
        "network",
        "Network",
        TrayCategory::Hardware,
        TrayStatus::Active,
        "network-wireless",
        "Wi-Fi: CrabbyNet, 78%",
        &["Disconnect", "Network settings"],
    ));
    r.register(mk(
        ":1.103",
        "bluetooth",
        "Bluetooth",
        TrayCategory::Hardware,
        TrayStatus::Passive,
        "bluetooth",
        "Bluetooth on, no devices",
        &["Turn off Bluetooth", "Bluetooth settings"],
    ));
    r.register(mk(
        ":1.104",
        "mail",
        "Crabby Mail",
        TrayCategory::Communications,
        TrayStatus::NeedsAttention,
        "mail-unread",
        "3 unread messages",
        &["Open inbox", "Mark all read"],
    ));
    r.register(mk(
        ":1.105",
        "updates",
        "Software updates",
        TrayCategory::SystemServices,
        TrayStatus::NeedsAttention,
        "software-update-available",
        "5 updates available",
        &["Review updates", "Remind me tomorrow"],
    ));
    r.register(mk(
        ":1.106",
        "chat",
        "Chat",
        TrayCategory::Communications,
        TrayStatus::Passive,
        "chat",
        "Chat - away",
        &["Open chat", "Set status"],
    ));
    r.register(mk(
        ":1.107",
        "backup",
        "Crabby Backup",
        TrayCategory::SystemServices,
        TrayStatus::Passive,
        "backup",
        "Last backup 2 h ago",
        &["Back up now", "Backup settings"],
    ));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(service: &str, status: TrayStatus) -> TrayItem {
        TrayItem {
            service: service.into(),
            path: "/StatusNotifierItem".into(),
            app_id: service.into(),
            title: service.into(),
            category: TrayCategory::ApplicationStatus,
            status,
            icon_name: "app".into(),
            tooltip: String::new(),
            menu_items: vec![],
            seq: 0,
        }
    }

    #[test]
    fn register_dedupes_and_unregisters() {
        let mut r = TrayRegistry::new();
        assert!(!r.register(item(":1.1", TrayStatus::Active)));
        assert!(r.register(item(":1.1", TrayStatus::Passive))); // replaced
        assert_eq!(r.len(), 1);
        assert_eq!(
            r.get(":1.1", "/StatusNotifierItem").unwrap().status,
            TrayStatus::Passive
        );
        assert!(r.unregister(":1.1", "/StatusNotifierItem"));
        assert!(r.is_empty());
        assert!(!r.unregister(":1.1", "/StatusNotifierItem"));
    }

    #[test]
    fn owner_vanished_removes_all_its_items() {
        let mut r = TrayRegistry::new();
        r.register(item(":1.1", TrayStatus::Active));
        let mut second = item(":1.1", TrayStatus::Active);
        second.path = "/StatusNotifierItem2".into();
        r.register(second);
        r.register(item(":1.2", TrayStatus::Active));
        assert_eq!(r.owner_vanished(":1.1"), 2);
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn ordering_and_overflow_keep_attention_visible() {
        let r = demo_registry();
        assert_eq!(r.attention_count(), 2);
        let ordered = r.ordered();
        assert_eq!(ordered[0].status, TrayStatus::NeedsAttention);
        assert_eq!(ordered[1].status, TrayStatus::NeedsAttention);
        // Capacity 1 still shows both attention items.
        let (visible, overflow) = r.split_visible(1);
        assert_eq!(visible.len(), 2);
        assert_eq!(overflow.len(), r.len() - 2);
        let (visible, overflow) = r.split_visible(4);
        assert_eq!(visible.len(), 4);
        assert_eq!(overflow.len(), 3);
        assert!(overflow
            .iter()
            .all(|i| i.status != TrayStatus::NeedsAttention));
    }

    #[test]
    fn set_status() {
        let mut r = demo_registry();
        assert!(r.set_status(":1.106", "/StatusNotifierItem", TrayStatus::NeedsAttention));
        assert_eq!(r.attention_count(), 3);
        assert!(!r.set_status(":9.9", "/StatusNotifierItem", TrayStatus::Active));
    }
}
