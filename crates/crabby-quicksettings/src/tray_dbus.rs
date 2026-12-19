//! StatusNotifierItem watcher/host transport over the session
//! bus (platform D-Bus client, pure Rust, no new dependencies).
//!
//! Two roles, decided at connect time:
//! - **Watcher owner**: `org.kde.StatusNotifierWatcher` was free,
//!   so this process owns it and serves
//!   `RegisterStatusNotifierItem` / `RegisterStatusNotifierHost`,
//!   the `RegisteredStatusNotifierItems` /
//!   `IsStatusNotifierHostRegistered` / `ProtocolVersion`
//!   properties, and the registered/unregistered/host signals.
//!   Apps registering with us are fetched (properties + dbusmenu
//!   layout) and shown; owner-vanished cleanup uses
//!   `NameOwnerChanged`.
//! - **Host client**: another watcher (KDE/GNOME extension/…)
//!   already owns the name. We register as a host, read the
//!   registered items, subscribe to its signals, and fetch each
//!   item the same way.
//!
//! Either way the registry only ever contains items actually
//! read from the bus; every app-supplied string passes through
//! [`TrayItem::validate_and_sanitize`], counts are capped, and
//! calls are timeout-bounded. Activate / SecondaryActivate /
//! ContextMenu / Scroll and dbusmenu `clicked` events are sent
//! for real and their errors reported, never simulated.
//!
//! Honest limits: `IconPixmap` rendering is not decoded (the
//! themed `IconName` drives the glyph; an item with only a
//! pixmap shows the generic glyph and its title/tooltip), and
//! dbusmenu submenus are flattened with indentation rather than
//! nested flyouts. XEmbed legacy tray icons are out of scope.

use std::time::Duration;

use platform::dbus::{Message, MessageType, Value};
use platform::dbus_client::{session_bus_addresses, Connection};

use crate::tray::{
    TrayCategory, TrayItem, TrayMenuEntry, TrayRegistry, TrayStatus, ITEM_INTERFACE,
    MAX_MENU_ITEMS, MENU_INTERFACE, WATCHER_PATH, WATCHER_SERVICE,
};

const PROPS: &str = "org.freedesktop.DBus.Properties";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const CALL_TIMEOUT: Duration = Duration::from_secs(3);
/// Registered-item strings / property dicts from a hostile app
/// or watcher are capped before any allocation-heavy work.
const MAX_REGISTERED: usize = 512;
const MAX_PROPS: usize = 128;
const MAX_MENU_DEPTH: u8 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayRole {
    /// We own org.kde.StatusNotifierWatcher.
    Watcher,
    /// Another process owns the watcher; we are a host.
    Host,
}

impl TrayRole {
    pub fn label(self) -> &'static str {
        match self {
            TrayRole::Watcher => "watcher (Crabby owns org.kde.StatusNotifierWatcher)",
            TrayRole::Host => "host (registered with the existing watcher)",
        }
    }
}

/// Split a RegisteredStatusNotifierItems entry
/// (`service/path`, service may itself contain no `/`) into
/// (service, path). A bare service means the default path.
pub fn parse_registered(entry: &str) -> Option<(String, String)> {
    let entry = entry.trim();
    if entry.is_empty() || entry.len() > 512 || entry.chars().any(|c| c.is_control()) {
        return None;
    }
    match entry.find('/') {
        Some(i) if i > 0 => Some((entry[..i].to_string(), entry[i..].to_string())),
        None => Some((entry.to_string(), "/StatusNotifierItem".to_string())),
        _ => None,
    }
}

fn as_str(v: &Value) -> Option<&str> {
    match v {
        Value::String(s) | Value::ObjectPath(s) => Some(s),
        Value::Variant { value, .. } => as_str(value),
        _ => None,
    }
}

/// Flatten an `a{sv}` property dict into (key, value) pairs.
pub fn prop_pairs(v: &Value) -> Vec<(String, Value)> {
    let items = match v {
        Value::Array { items, .. } => items,
        Value::Variant { value, .. } => return prop_pairs(value),
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    for item in items.iter().take(MAX_PROPS) {
        if let Value::DictEntry(k, val) = item {
            if let Some(key) = as_str(k) {
                let inner = match &**val {
                    Value::Variant { value, .. } => (**value).clone(),
                    other => other.clone(),
                };
                out.push((key.to_string(), inner));
            }
        }
    }
    out
}

fn prop<'a>(props: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    props.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Build a (not yet sanitized) TrayItem from SNI properties.
/// ToolTip is `(sa(iiay)ss)`: icon name, pixmaps, title, text.
pub fn item_from_props(service: &str, path: &str, props: &[(String, Value)]) -> TrayItem {
    let get = |k: &str| prop(props, k).and_then(as_str).unwrap_or("").to_string();
    let mut tooltip = String::new();
    if let Some(Value::Struct(fields)) = prop(props, "ToolTip") {
        let title = fields.get(2).and_then(as_str).unwrap_or("");
        let text = fields.get(3).and_then(as_str).unwrap_or("");
        tooltip = match (title.trim(), text.trim()) {
            ("", t) => t.to_string(),
            (t, "") => t.to_string(),
            (t, x) => format!("{t} — {x}"),
        };
    }
    TrayItem {
        service: service.to_string(),
        path: path.to_string(),
        app_id: get("Id"),
        title: get("Title"),
        category: TrayCategory::from_sni_value(&get("Category"))
            .unwrap_or(TrayCategory::ApplicationStatus),
        status: TrayStatus::from_sni_value(&get("Status")).unwrap_or(TrayStatus::Active),
        icon_name: get("IconName"),
        tooltip,
        menu_path: get("Menu"),
        menu_entries: Vec::new(),
        menu_items: Vec::new(),
        pinned: false,
        seq: 0,
    }
}

/// Parse a dbusmenu `GetLayout` reply body:
/// `(u revision, (i id, a{sv} props, av children))`.
/// Flattened depth-first, capped, mnemonics (`_`) stripped.
pub fn parse_menu_layout(values: &[Value]) -> Vec<TrayMenuEntry> {
    let mut out = Vec::new();
    if let Some(root) = values.get(1) {
        walk_menu(root, 0, true, &mut out);
    }
    out
}

fn walk_menu(node: &Value, depth: u8, is_root: bool, out: &mut Vec<TrayMenuEntry>) {
    if out.len() >= MAX_MENU_ITEMS || depth > MAX_MENU_DEPTH {
        return;
    }
    let fields = match node {
        Value::Struct(f) => f,
        Value::Variant { value, .. } => return walk_menu(value, depth, is_root, out),
        _ => return,
    };
    let id = match fields.first() {
        Some(Value::Int32(i)) => *i,
        _ => return,
    };
    let props = fields.get(1).map(prop_pairs).unwrap_or_default();
    let label = prop(&props, "label")
        .and_then(as_str)
        .unwrap_or("")
        .replace("__", "\u{1}")
        .replace('_', "")
        .replace('\u{1}', "_");
    let separator = prop(&props, "type").and_then(as_str) == Some("separator");
    let enabled = !matches!(prop(&props, "enabled"), Some(Value::Bool(false)));
    let visible = !matches!(prop(&props, "visible"), Some(Value::Bool(false)));
    if !is_root && (separator || !label.trim().is_empty()) {
        out.push(TrayMenuEntry {
            id,
            label: label.trim().to_string(),
            enabled,
            visible,
            separator,
            depth,
        });
    }
    if let Some(Value::Array { items, .. }) = fields.get(2) {
        for child in items.iter().take(MAX_MENU_ITEMS * 2) {
            walk_menu(child, if is_root { 0 } else { depth + 1 }, false, out);
            if out.len() >= MAX_MENU_ITEMS {
                break;
            }
        }
    }
}

pub struct SniTransport {
    conn: Connection,
    pub role: TrayRole,
    pub registry: TrayRegistry,
    hosts: Vec<String>,
    /// Last transport event for the status line (honest, capped).
    pub last_event: String,
}

impl SniTransport {
    /// Connect to the session bus and take the watcher or host
    /// role. Errors are returned verbatim for the status line;
    /// nothing is faked when the bus is absent.
    pub fn connect() -> Result<SniTransport, String> {
        let addresses = session_bus_addresses().map_err(|e| e.to_string())?;
        let mut conn = Connection::connect_any(&addresses).map_err(|e| e.to_string())?;
        // DO_NOT_QUEUE (4): if a watcher exists we become a host
        // immediately instead of queueing to replace it later.
        let code = conn
            .request_name(WATCHER_SERVICE, 4)
            .map_err(|e| e.to_string())?;
        let role = if code == 1 || code == 4 {
            TrayRole::Watcher
        } else {
            TrayRole::Host
        };
        let mut t = SniTransport {
            conn,
            role,
            registry: TrayRegistry::new(),
            hosts: Vec::new(),
            last_event: String::new(),
        };
        // Watch registrations, item signals and owner changes.
        for rule in [
            format!("type='signal',interface='{WATCHER_SERVICE}'"),
            format!("type='signal',interface='{ITEM_INTERFACE}'"),
            "type='signal',interface='org.freedesktop.DBus',member='NameOwnerChanged'".to_string(),
            format!("type='signal',interface='{MENU_INTERFACE}',member='LayoutUpdated'"),
        ] {
            let _ = t.conn.add_match(&rule);
        }
        match role {
            TrayRole::Watcher => {
                t.last_event =
                    "Owning org.kde.StatusNotifierWatcher; waiting for tray apps to register."
                        .into();
            }
            TrayRole::Host => {
                let me = t.conn.unique_name().to_string();
                t.conn
                    .call_timeout(
                        Some(WATCHER_SERVICE),
                        WATCHER_PATH,
                        Some(WATCHER_SERVICE),
                        "RegisterStatusNotifierHost",
                        &[Value::String(me)],
                        CALL_TIMEOUT,
                    )
                    .map_err(|e| format!("RegisterStatusNotifierHost failed: {e}"))?;
                t.refresh_registered()?;
                t.last_event = format!(
                    "Registered as tray host; {} item(s) from the existing watcher.",
                    t.registry.len()
                );
            }
        }
        Ok(t)
    }

    fn refresh_registered(&mut self) -> Result<(), String> {
        let values = self
            .conn
            .call_timeout(
                Some(WATCHER_SERVICE),
                WATCHER_PATH,
                Some(PROPS),
                "Get",
                &[
                    Value::String(WATCHER_SERVICE.into()),
                    Value::String("RegisteredStatusNotifierItems".into()),
                ],
                CALL_TIMEOUT,
            )
            .map_err(|e| e.to_string())?;
        let mut seen = Vec::new();
        if let Some(Value::Variant { value, .. }) = values.into_iter().next() {
            if let Value::Array { items, .. } = *value {
                for item in items.iter().take(MAX_REGISTERED) {
                    if let Some(entry) = as_str(item) {
                        if let Some((service, path)) = parse_registered(entry) {
                            seen.push((service, path));
                        }
                    }
                }
            }
        }
        for (service, path) in &seen {
            self.fetch_item(service, path);
        }
        // Drop items the watcher no longer lists.
        let stale: Vec<(String, String)> = self
            .registry
            .ordered()
            .iter()
            .map(|i| (i.service.clone(), i.path.clone()))
            .filter(|k| !seen.contains(k))
            .collect();
        for (service, path) in stale {
            self.registry.unregister(&service, &path);
        }
        Ok(())
    }

    /// Fetch one item's properties + menu and register it.
    /// Failures keep any previous entry and are noted, never
    /// replaced with invented data.
    pub fn fetch_item(&mut self, service: &str, path: &str) {
        let props = match self.conn.call_timeout(
            Some(service),
            path,
            Some(PROPS),
            "GetAll",
            &[Value::String(ITEM_INTERFACE.into())],
            CALL_TIMEOUT,
        ) {
            Ok(values) => values.first().map(prop_pairs).unwrap_or_default(),
            Err(e) => {
                self.last_event = format!("Tray item {service}{path} unreadable: {e}");
                return;
            }
        };
        let mut item = item_from_props(service, path, &props);
        if !item.menu_path.is_empty() && item.menu_path != "/" {
            if let Ok(values) = self.conn.call_timeout(
                Some(service),
                &item.menu_path.clone(),
                Some(MENU_INTERFACE),
                "GetLayout",
                &[
                    Value::Int32(0),
                    Value::Int32(-1),
                    Value::array("s", Vec::new()),
                ],
                CALL_TIMEOUT,
            ) {
                item.menu_entries = parse_menu_layout(&values);
            }
        }
        let title = item.title.clone();
        match self.registry.try_register(item) {
            Ok(_) => {
                self.last_event = format!("Tray item registered: {title} ({service})");
            }
            Err(e) => {
                self.last_event = format!("Tray item {service}{path} refused: {e}");
            }
        }
    }

    fn reply(&mut self, call: &Message, args: &[Value]) {
        if let Ok(msg) = Message::method_return(
            self.conn.next_serial(),
            call.serial,
            call.fields.sender.as_deref(),
            args,
        ) {
            let _ = self.conn.send(&msg);
        }
    }

    fn reply_error(&mut self, call: &Message, name: &str, text: &str) {
        if let Ok(msg) = Message::error(
            self.conn.next_serial(),
            call.serial,
            call.fields.sender.as_deref(),
            name,
            text,
        ) {
            let _ = self.conn.send(&msg);
        }
    }

    fn emit(&mut self, member: &str, args: &[Value]) {
        let _ = self
            .conn
            .send_signal(WATCHER_PATH, WATCHER_SERVICE, member, args);
    }

    fn registered_strings(&self) -> Vec<Value> {
        self.registry
            .ordered()
            .iter()
            .map(|i| Value::String(format!("{}{}", i.service, i.path)))
            .collect()
    }

    /// Serve one watcher method call. Returns true if handled.
    fn serve_watcher(&mut self, msg: &Message) -> bool {
        let member = msg.fields.member.as_deref().unwrap_or("");
        let sender = msg.fields.sender.clone().unwrap_or_default();
        let args = msg.body_values().unwrap_or_default();
        match (msg.fields.interface.as_deref(), member) {
            (Some(WATCHER_SERVICE), "RegisterStatusNotifierItem") => {
                // Argument is a service name or an object path
                // (then the sender owns it), per spec.
                let arg = args.first().and_then(as_str).unwrap_or("").to_string();
                let (service, path) = if arg.starts_with('/') {
                    (sender.clone(), arg)
                } else if let Some((s, p)) = parse_registered(&arg) {
                    (s, p)
                } else {
                    self.reply_error(
                        msg,
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        "RegisterStatusNotifierItem needs a service or object path",
                    );
                    return true;
                };
                self.reply(msg, &[]);
                self.fetch_item(&service, &path);
                self.emit(
                    "StatusNotifierItemRegistered",
                    &[Value::String(format!("{service}{path}"))],
                );
                true
            }
            (Some(WATCHER_SERVICE), "RegisterStatusNotifierHost") => {
                let host = args.first().and_then(as_str).unwrap_or(&sender).to_string();
                if !host.is_empty() && !self.hosts.contains(&host) && self.hosts.len() < 64 {
                    self.hosts.push(host);
                }
                self.reply(msg, &[]);
                self.emit("StatusNotifierHostRegistered", &[]);
                self.last_event = "A tray host registered with Crabby's watcher.".into();
                true
            }
            (Some(PROPS), "Get") => {
                let iface = args.first().and_then(as_str).unwrap_or("");
                let key = args.get(1).and_then(as_str).unwrap_or("");
                if iface != WATCHER_SERVICE {
                    self.reply_error(
                        msg,
                        "org.freedesktop.DBus.Error.UnknownInterface",
                        "only the watcher interface is served here",
                    );
                    return true;
                }
                let value = match key {
                    "RegisteredStatusNotifierItems" => Value::array("s", self.registered_strings()),
                    "IsStatusNotifierHostRegistered" => {
                        // We are ourselves a host surface.
                        Value::Bool(true)
                    }
                    "ProtocolVersion" => Value::Int32(0),
                    _ => {
                        self.reply_error(
                            msg,
                            "org.freedesktop.DBus.Error.UnknownProperty",
                            "unknown watcher property",
                        );
                        return true;
                    }
                };
                match Value::variant(value) {
                    Ok(v) => self.reply(msg, &[v]),
                    Err(e) => {
                        self.reply_error(msg, "org.freedesktop.DBus.Error.Failed", &e.to_string())
                    }
                }
                true
            }
            (Some(PROPS), "GetAll") => {
                let dict = Value::dict(
                    "s",
                    "v",
                    vec![
                        (
                            Value::String("RegisteredStatusNotifierItems".into()),
                            Value::variant(Value::array("s", self.registered_strings()))
                                .unwrap_or(Value::Bool(false)),
                        ),
                        (
                            Value::String("IsStatusNotifierHostRegistered".into()),
                            Value::variant(Value::Bool(true)).unwrap_or(Value::Bool(false)),
                        ),
                        (
                            Value::String("ProtocolVersion".into()),
                            Value::variant(Value::Int32(0)).unwrap_or(Value::Bool(false)),
                        ),
                    ],
                );
                self.reply(msg, &[dict]);
                true
            }
            (Some("org.freedesktop.DBus.Introspectable"), "Introspect") => {
                self.reply(msg, &[Value::String(WATCHER_INTROSPECT.to_string())]);
                true
            }
            _ => false,
        }
    }

    /// Process pending bus traffic for up to `timeout`.
    /// Returns true when the registry changed (redraw/persist).
    pub fn poll(&mut self, timeout: Duration) -> bool {
        let before: Vec<String> = self
            .registry
            .ordered()
            .iter()
            .map(|i| format!("{}|{:?}|{}", i.key(), i.status, i.title))
            .collect();
        // Drain a bounded burst so a chatty app cannot starve UI.
        for n in 0..64 {
            let wait = if n == 0 { timeout } else { Duration::ZERO };
            let msg = match self.conn.recv_message(wait) {
                Ok(Some(m)) => m,
                Ok(None) => break,
                Err(e) => {
                    self.last_event = format!("Tray bus connection lost: {e}");
                    break;
                }
            };
            self.handle(msg);
        }
        let after: Vec<String> = self
            .registry
            .ordered()
            .iter()
            .map(|i| format!("{}|{:?}|{}", i.key(), i.status, i.title))
            .collect();
        before != after
    }

    fn handle(&mut self, msg: Message) {
        match msg.message_type {
            MessageType::MethodCall => {
                if self.role == TrayRole::Watcher
                    && msg.fields.path.as_deref() == Some(WATCHER_PATH)
                {
                    if !self.serve_watcher(&msg) {
                        self.reply_error(
                            &msg,
                            "org.freedesktop.DBus.Error.UnknownMethod",
                            "unknown watcher method",
                        );
                    }
                }
            }
            MessageType::Signal => {
                let iface = msg.fields.interface.as_deref().unwrap_or("");
                let member = msg.fields.member.as_deref().unwrap_or("");
                let sender = msg.fields.sender.clone().unwrap_or_default();
                let args = msg.body_values().unwrap_or_default();
                match (iface, member) {
                    (WATCHER_SERVICE, "StatusNotifierItemRegistered") => {
                        if self.role == TrayRole::Host {
                            if let Some((s, p)) =
                                args.first().and_then(as_str).and_then(parse_registered)
                            {
                                self.fetch_item(&s, &p);
                            }
                        }
                    }
                    (WATCHER_SERVICE, "StatusNotifierItemUnregistered") => {
                        if self.role == TrayRole::Host {
                            if let Some((s, p)) =
                                args.first().and_then(as_str).and_then(parse_registered)
                            {
                                self.registry.unregister(&s, &p);
                                self.last_event = format!("Tray item unregistered: {s}");
                            }
                        }
                    }
                    (ITEM_INTERFACE, "NewStatus") => {
                        let path = msg.fields.path.clone().unwrap_or_default();
                        if let Some(status) = args
                            .first()
                            .and_then(as_str)
                            .and_then(TrayStatus::from_sni_value)
                        {
                            if !self.registry.set_status(&sender, &path, status) {
                                self.fetch_item(&sender, &path);
                            }
                        }
                    }
                    (ITEM_INTERFACE, "NewTitle")
                    | (ITEM_INTERFACE, "NewIcon")
                    | (ITEM_INTERFACE, "NewToolTip")
                    | (ITEM_INTERFACE, "NewAttentionIcon")
                    | (MENU_INTERFACE, "LayoutUpdated") => {
                        // Refetch the item (menu path differs from
                        // item path; resolve by owner).
                        let path = msg.fields.path.clone().unwrap_or_default();
                        let item_path = if self.registry.get(&sender, &path).is_some() {
                            path
                        } else {
                            self.registry
                                .ordered()
                                .iter()
                                .find(|i| i.service == sender)
                                .map(|i| i.path.clone())
                                .unwrap_or(path)
                        };
                        if self.registry.get(&sender, &item_path).is_some() {
                            self.fetch_item(&sender, &item_path);
                        }
                    }
                    (DBUS, "NameOwnerChanged") => {
                        let name = args.first().and_then(as_str).unwrap_or("");
                        let new_owner = args.get(2).and_then(as_str).unwrap_or("");
                        if new_owner.is_empty() && !name.is_empty() {
                            let removed = self.registry.owner_vanished(name);
                            self.hosts.retain(|h| h != name);
                            if removed > 0 {
                                self.last_event =
                                    format!("Tray app {name} exited; {removed} item(s) removed.");
                                if self.role == TrayRole::Watcher {
                                    self.emit(
                                        "StatusNotifierItemUnregistered",
                                        &[Value::String(name.to_string())],
                                    );
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn item_call(&mut self, item: &TrayItem, member: &str, args: &[Value]) -> Result<(), String> {
        self.conn
            .call_timeout(
                Some(&item.service),
                &item.path,
                Some(ITEM_INTERFACE),
                member,
                args,
                CALL_TIMEOUT,
            )
            .map(|_| ())
            .map_err(|e| format!("{member} to {} failed: {e}", item.title))
    }

    pub fn activate(&mut self, item: &TrayItem, x: i32, y: i32) -> Result<(), String> {
        self.item_call(item, "Activate", &[Value::Int32(x), Value::Int32(y)])
    }
    pub fn secondary_activate(&mut self, item: &TrayItem, x: i32, y: i32) -> Result<(), String> {
        self.item_call(
            item,
            "SecondaryActivate",
            &[Value::Int32(x), Value::Int32(y)],
        )
    }
    pub fn context_menu(&mut self, item: &TrayItem, x: i32, y: i32) -> Result<(), String> {
        self.item_call(item, "ContextMenu", &[Value::Int32(x), Value::Int32(y)])
    }
    pub fn scroll(&mut self, item: &TrayItem, delta: i32, horizontal: bool) -> Result<(), String> {
        self.item_call(
            item,
            "Scroll",
            &[
                Value::Int32(delta),
                Value::String(if horizontal { "horizontal" } else { "vertical" }.into()),
            ],
        )
    }

    /// Send a dbusmenu `clicked` event for `entry_id`.
    pub fn menu_click(&mut self, item: &TrayItem, entry_id: i32) -> Result<(), String> {
        if item.menu_path.is_empty() || item.menu_path == "/" {
            return Err(format!("{} exposes no dbusmenu", item.title));
        }
        // AboutToShow first (some apps populate lazily); a
        // failure there does not block the click itself.
        let _ = self.conn.call_timeout(
            Some(&item.service),
            &item.menu_path,
            Some(MENU_INTERFACE),
            "AboutToShow",
            &[Value::Int32(0)],
            CALL_TIMEOUT,
        );
        self.conn
            .call_timeout(
                Some(&item.service),
                &item.menu_path,
                Some(MENU_INTERFACE),
                "Event",
                &[
                    Value::Int32(entry_id),
                    Value::String("clicked".into()),
                    Value::variant(Value::Int32(0)).map_err(|e| e.to_string())?,
                    Value::UInt32(0),
                ],
                CALL_TIMEOUT,
            )
            .map(|_| ())
            .map_err(|e| format!("menu click on {} failed: {e}", item.title))
    }
}

const WATCHER_INTROSPECT: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node><interface name="org.kde.StatusNotifierWatcher">
<method name="RegisterStatusNotifierItem"><arg name="service" type="s" direction="in"/></method>
<method name="RegisterStatusNotifierHost"><arg name="service" type="s" direction="in"/></method>
<property name="RegisteredStatusNotifierItems" type="as" access="read"/>
<property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
<property name="ProtocolVersion" type="i" access="read"/>
<signal name="StatusNotifierItemRegistered"><arg name="service" type="s"/></signal>
<signal name="StatusNotifierItemUnregistered"><arg name="service" type="s"/></signal>
<signal name="StatusNotifierHostRegistered"/>
</interface></node>"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn variant(v: Value) -> Value {
        Value::variant(v).unwrap()
    }

    #[test]
    fn registered_entries_parse() {
        assert_eq!(
            parse_registered(":1.42/StatusNotifierItem"),
            Some((":1.42".into(), "/StatusNotifierItem".into()))
        );
        assert_eq!(
            parse_registered("org.example.App"),
            Some(("org.example.App".into(), "/StatusNotifierItem".into()))
        );
        assert_eq!(
            parse_registered("org.example.App/org/example/Tray"),
            Some(("org.example.App".into(), "/org/example/Tray".into()))
        );
        assert_eq!(parse_registered(""), None);
        assert_eq!(parse_registered("/only/path"), None);
        assert_eq!(parse_registered("bad\u{7}name/x"), None);
        assert_eq!(parse_registered(&"x".repeat(600)), None);
    }

    #[test]
    fn item_props_extract_and_sanitize() {
        let props = prop_pairs(&Value::dict(
            "s",
            "v",
            vec![
                (
                    Value::String("Id".into()),
                    variant(Value::String("mail".into())),
                ),
                (
                    Value::String("Title".into()),
                    variant(Value::String("Mail\u{202e}evil".into())),
                ),
                (
                    Value::String("Category".into()),
                    variant(Value::String("Communications".into())),
                ),
                (
                    Value::String("Status".into()),
                    variant(Value::String("NeedsAttention".into())),
                ),
                (
                    Value::String("IconName".into()),
                    variant(Value::String("mail-unread".into())),
                ),
                (
                    Value::String("Menu".into()),
                    variant(Value::ObjectPath("/MenuBar".into())),
                ),
                (
                    Value::String("ToolTip".into()),
                    variant(Value::Struct(vec![
                        Value::String("mail".into()),
                        Value::array("(iiay)", vec![]),
                        Value::String("3 unread".into()),
                        Value::String("from Alex".into()),
                    ])),
                ),
            ],
        ));
        let mut item = item_from_props(":1.9", "/StatusNotifierItem", &props);
        item.validate_and_sanitize().unwrap();
        assert_eq!(item.app_id, "mail");
        assert_eq!(item.title, "Mailevil");
        assert_eq!(item.category, TrayCategory::Communications);
        assert_eq!(item.status, TrayStatus::NeedsAttention);
        assert_eq!(item.tooltip, "3 unread — from Alex");
        assert_eq!(item.menu_path, "/MenuBar");
        // Unknown category/status fall back, never panic.
        let bare = item_from_props(":1.1", "/StatusNotifierItem", &[]);
        assert_eq!(bare.category, TrayCategory::ApplicationStatus);
        assert_eq!(bare.status, TrayStatus::Active);
    }

    #[test]
    fn menu_layout_flattens_with_state() {
        let entry = |id: i32, label: &str, extra: Vec<(Value, Value)>, kids: Vec<Value>| {
            let mut props = vec![(
                Value::String("label".into()),
                variant(Value::String(label.into())),
            )];
            props.extend(extra);
            Value::Struct(vec![
                Value::Int32(id),
                Value::dict("s", "v", props),
                Value::array("v", kids.into_iter().map(variant).collect()),
            ])
        };
        let layout = vec![
            Value::UInt32(7),
            entry(
                0,
                "",
                vec![],
                vec![
                    entry(1, "_Open", vec![], vec![]),
                    entry(
                        2,
                        "",
                        vec![(
                            Value::String("type".into()),
                            variant(Value::String("separator".into())),
                        )],
                        vec![],
                    ),
                    entry(
                        3,
                        "More",
                        vec![],
                        vec![entry(
                            4,
                            "Sub _item",
                            vec![(Value::String("enabled".into()), variant(Value::Bool(false)))],
                            vec![],
                        )],
                    ),
                    entry(
                        5,
                        "Hidden",
                        vec![(Value::String("visible".into()), variant(Value::Bool(false)))],
                        vec![],
                    ),
                ],
            ),
        ];
        let entries = parse_menu_layout(&layout);
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0].label, "Open");
        assert!(entries[0].clickable());
        assert!(entries[1].separator && !entries[1].clickable());
        assert_eq!(entries[3].label, "Sub item");
        assert_eq!(entries[3].depth, 1);
        assert!(!entries[3].clickable(), "disabled");
        assert!(!entries[4].visible && !entries[4].clickable());
        // Hostile shapes yield nothing, not a panic.
        assert!(parse_menu_layout(&[]).is_empty());
        assert!(parse_menu_layout(&[Value::String("x".into())]).is_empty());
    }
}
