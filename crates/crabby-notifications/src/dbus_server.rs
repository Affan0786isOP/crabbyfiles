//! Real freedesktop.org notification server (`org.freedesktop.Notifications`)
//! over Crabby's own pure-Rust D-Bus wire codec (`platform::dbus` /
//! `platform::dbus_client`) — the transport `platform_bridge`
//! used to call a stub.
//!
//! Implemented: `Notify` (actions as flat key/label pairs,
//! `replaces_id`, urgency/category/desktop-entry/transient/resident
//! hints, expire_timeout semantics), `CloseNotification`,
//! `GetCapabilities`, `GetServerInformation`, standard
//! `Introspectable.Introspect` + `Properties.GetAll`, and the two
//! signals clients actually wait on: `ActionInvoked(id, action_key)`
//! and `NotificationClosed(id, reason)` (1 expired, 2 dismissed,
//! 3 closed by call / action, 4 undefined).
//!
//! Honest limits:
//! - Owning the name is opt-in and polite: [`serve`] requests it
//!   with `DO_NOT_QUEUE` and never `REPLACE_EXISTING`, so a running
//!   GNOME/KDE/mako daemon keeps the name and we report that
//!   instead of stealing notifications from the user's desktop.
//! - Icons/image-data hints are accepted and ignored; capabilities
//!   do not advertise `icon-static`/`body-markup`/sound.
//! - A suppressed notification (per-app permission) returns id 0;
//!   there is no live notification to close or invoke.
//! - `resident` notifications stay live after a non-default action
//!   (signal only); other actions close into history, per spec.
//! - The GUI binary does not serve yet (its center is separate);
//!   `crabby-notifications --serve-dbus` runs this server headless
//!   so the wire path is exercised end to end. Merging the GUI
//!   center and the server center is the next slice.
//! - Sender identity: `Notify`/`CloseNotification` require the
//!   bus-authenticated unique sender name (`:1.N`, set by the
//!   bus daemon in the header, not claimable in the body).
//!   The creating connection owns its notification: only it
//!   may `replaces_id` or `CloseNotification` that id, so one
//!   bus client cannot close or hijack another's notification
//!   by guessing ids or copying its `app_name`. Honest limit:
//!   `app_name`/`desktop-entry` remain self-asserted display
//!   and permission identity (the freedesktop spec has no app
//!   authentication), so a same-user process can still post a
//!   *new* notification claiming another app's name; verifying
//!   the claim against the sender's PID/executable is owed.
//!   Notifications loaded from the shared store have no owner
//!   connection, so bus clients cannot close/replace them.

use crate::model::{sanitize_text, Center, CloseReason};

/// Caps for sender-controlled Notify payloads and server-side
/// queues: a hostile bus client must not grow server memory
/// or flood the event log / signal queue.
pub const MAX_NOTIFY_ACTIONS: usize = 16; // flat key/label strings
pub const MAX_NOTIFY_HINTS: usize = 64;
pub const MAX_EVENT_LOG: usize = 256;
pub const MAX_PENDING_SIGNALS: usize = 1024;
use crate::platform_bridge::{
    dbus_capabilities, dbus_notify_to_new, DBusNotifyParams, DBUS_INTERFACE, DBUS_OBJECT_PATH,
    SERVER_NAME, SERVER_VENDOR, SERVER_VERSION, SPEC_VERSION,
};
use platform::dbus::{Message, MessageType, Value};
use std::collections::{HashMap, HashSet};

pub const INTROSPECTION_XML: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.freedesktop.Notifications">
    <method name="Notify">
      <arg name="app_name" type="s" direction="in"/>
      <arg name="replaces_id" type="u" direction="in"/>
      <arg name="app_icon" type="s" direction="in"/>
      <arg name="summary" type="s" direction="in"/>
      <arg name="body" type="s" direction="in"/>
      <arg name="actions" type="as" direction="in"/>
      <arg name="hints" type="a{sv}" direction="in"/>
      <arg name="expire_timeout" type="i" direction="in"/>
      <arg name="id" type="u" direction="out"/>
    </method>
    <method name="CloseNotification">
      <arg name="id" type="u" direction="in"/>
    </method>
    <method name="GetCapabilities">
      <arg name="capabilities" type="as" direction="out"/>
    </method>
    <method name="GetServerInformation">
      <arg name="name" type="s" direction="out"/>
      <arg name="vendor" type="s" direction="out"/>
      <arg name="version" type="s" direction="out"/>
      <arg name="spec_version" type="s" direction="out"/>
    </method>
    <signal name="NotificationClosed">
      <arg name="id" type="u"/>
      <arg name="reason" type="u"/>
    </signal>
    <signal name="ActionInvoked">
      <arg name="id" type="u"/>
      <arg name="action_key" type="s"/>
    </signal>
  </interface>
  <interface name="org.freedesktop.DBus.Introspectable">
    <method name="Introspect">
      <arg name="xml_data" type="s" direction="out"/>
    </method>
  </interface>
  <interface name="org.freedesktop.DBus.Properties">
    <method name="Get">
      <arg name="interface_name" type="s" direction="in"/>
      <arg name="property_name" type="s" direction="in"/>
      <arg name="value" type="v" direction="out"/>
    </method>
    <method name="GetAll">
      <arg name="interface_name" type="s" direction="in"/>
      <arg name="properties" type="a{sv}" direction="out"/>
    </method>
  </interface>
</node>
"#;

/// A signal the transport must emit, in order.
#[derive(Clone, Debug, PartialEq)]
pub struct OutgoingSignal {
    pub member: &'static str,
    pub args: Vec<Value>,
}

/// What to reply to one method call. The transport assigns the
/// outgoing serial; dispatch stays pure and unit-testable.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Return(Vec<Value>),
    Error {
        name: &'static str,
        message: String,
    },
    /// Not a method call for us (signal, stray reply, other path
    /// with no-reply semantics handled by the caller).
    None,
}

fn invalid_args(message: impl Into<String>) -> Reply {
    Reply::Error {
        name: "org.freedesktop.DBus.Error.InvalidArgs",
        message: message.into(),
    }
}

fn access_denied(message: impl Into<String>) -> Reply {
    Reply::Error {
        name: "org.freedesktop.DBus.Error.AccessDenied",
        message: message.into(),
    }
}

/// A bus-assigned unique connection name (`:1.42`). The bus
/// daemon sets the sender header itself; a well-known name or
/// free-form string there is a forgery attempt (or a direct
/// in-process caller that never went through a bus).
pub fn is_unique_sender_name(name: &str) -> bool {
    if name.len() > 64 {
        return false;
    }
    let Some(rest) = name.strip_prefix(':') else {
        return false;
    };
    let mut parts = rest.split('.');
    let (Some(major), Some(minor), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !major.is_empty()
        && !minor.is_empty()
        && major.bytes().all(|b| b.is_ascii_digit())
        && minor.bytes().all(|b| b.is_ascii_digit())
}

fn as_str(v: &Value) -> Option<&str> {
    match v {
        Value::String(s) => Some(s),
        _ => None,
    }
}

fn hint<'a>(hints: &'a [Value], key: &str) -> Option<&'a Value> {
    hints
        .iter()
        .take(MAX_NOTIFY_HINTS)
        .find_map(|item| match item {
            Value::DictEntry(k, v) if as_str(k) == Some(key) => match &**v {
                Value::Variant { value, .. } => Some(&**value),
                other => Some(other),
            },
            _ => None,
        })
}

/// Who created a live notification, bound to the item's
/// identity at creation/last owner replace. The identity
/// check matters after a shared-store merge reassigns a
/// colliding local id: the old id may then name a different
/// (disk) notification, which the original sender must not
/// suddenly own.
struct OwnerRecord {
    sender: String,
    app_id: String,
    title: String,
    created_unix: i64,
}

pub struct NotificationServer {
    pub center: Center,
    pending_signals: Vec<OutgoingSignal>,
    resident_ids: HashSet<u64>,
    /// Live notification id -> bus-authenticated unique sender
    /// name of the connection that created it. Session-scoped:
    /// unique names are meaningless across server restarts, so
    /// this is deliberately not persisted.
    owners: HashMap<u64, OwnerRecord>,
    /// Human log lines (Notify/close/action) for the headless
    /// `--serve-dbus` CLI; drained by the caller.
    pub event_log: Vec<String>,
}

impl Default for NotificationServer {
    fn default() -> Self {
        NotificationServer {
            center: Center::default(),
            pending_signals: Vec::new(),
            resident_ids: HashSet::new(),
            owners: HashMap::new(),
            event_log: Vec::new(),
        }
    }
}

impl NotificationServer {
    pub fn new(center: Center) -> Self {
        NotificationServer {
            center,
            ..Default::default()
        }
    }

    pub fn drain_signals(&mut self) -> Vec<OutgoingSignal> {
        std::mem::take(&mut self.pending_signals)
    }

    fn push_signal(&mut self, signal: OutgoingSignal) {
        if self.pending_signals.len() >= MAX_PENDING_SIGNALS {
            self.pending_signals
                .drain(..self.pending_signals.len() - (MAX_PENDING_SIGNALS - 1));
        }
        self.pending_signals.push(signal);
    }

    /// Bounded, redacted event log: callers pass ids/app slugs
    /// only, never summaries or bodies.
    fn push_log(&mut self, line: String) {
        if self.event_log.len() >= MAX_EVENT_LOG {
            self.event_log
                .drain(..self.event_log.len() - (MAX_EVENT_LOG - 1));
        }
        self.event_log.push(sanitize_text(&line, 240, false));
    }

    fn queue_closed(&mut self, id: u64, reason: &CloseReason) {
        self.resident_ids.remove(&id);
        self.owners.remove(&id);
        self.push_signal(OutgoingSignal {
            member: "NotificationClosed",
            args: vec![
                Value::UInt32(u32::try_from(id).unwrap_or(0)),
                Value::UInt32(reason.dbus_code()),
            ],
        });
    }

    /// Drop owner/resident bookkeeping for ids no longer live
    /// (external store merge, clear-all, cap eviction), so the
    /// maps stay bounded by the live inbox.
    pub fn retain_live(&mut self) {
        let live: HashSet<u64> = self.center.items().iter().map(|n| n.id).collect();
        self.resident_ids.retain(|id| live.contains(id));
        self.owners.retain(|id, _| live.contains(id));
    }

    fn sender_owns(&self, id: u64, sender: &str) -> bool {
        match (self.owners.get(&id), self.center.get(id)) {
            (Some(owner), Some(item)) => {
                owner.sender == sender
                    && owner.app_id == item.app_id
                    && owner.title == item.title
                    && owner.created_unix == item.created_unix
            }
            _ => false,
        }
    }

    /// User clicked an action in the UI. Emits `ActionInvoked`
    /// first, then `NotificationClosed` unless the notification
    /// is resident and the action is not `default`.
    pub fn invoke_action(&mut self, id: u64, action_id: &str, now_unix: i64) -> Result<(), String> {
        let exists = self
            .center
            .get(id)
            .ok_or_else(|| format!("no live notification with id {id}"))?
            .actions
            .iter()
            .any(|a| a.id == action_id);
        if !exists {
            return Err(format!(
                "notification {id} has no action {:?}",
                sanitize_text(action_id, 64, false)
            ));
        }
        if self.resident_ids.contains(&id) && action_id != "default" {
            self.push_signal(OutgoingSignal {
                member: "ActionInvoked",
                args: vec![
                    Value::UInt32(u32::try_from(id).unwrap_or(0)),
                    Value::String(action_id.to_string()),
                ],
            });
            self.push_log(format!(
                "action {:?} invoked on notification {id}",
                sanitize_text(action_id, 64, false)
            ));
            return Ok(()); // resident: stays live, signal only
        }
        // Close first: a signal must never claim an action that
        // the center then refused.
        self.center.invoke_action(id, action_id, now_unix)?;
        self.push_signal(OutgoingSignal {
            member: "ActionInvoked",
            args: vec![
                Value::UInt32(u32::try_from(id).unwrap_or(0)),
                Value::String(action_id.to_string()),
            ],
        });
        self.push_log(format!(
            "action {:?} invoked on notification {id}",
            sanitize_text(action_id, 64, false)
        ));
        self.queue_closed(id, &CloseReason::ActionInvoked(action_id.to_string()));
        Ok(())
    }

    /// User dismissed it in the UI: reason 2.
    pub fn dismiss(&mut self, id: u64, now_unix: i64) -> bool {
        let closed = self.center.dismiss(id, now_unix);
        if closed {
            self.queue_closed(id, &CloseReason::Dismissed);
            self.push_log(format!("notification {id} dismissed"));
        }
        closed
    }

    /// Expire due notifications: reason 1 each. Returns count.
    pub fn expire_due(&mut self, now_unix: i64) -> usize {
        let ids = self.center.expire_due_ids(now_unix);
        for id in &ids {
            self.queue_closed(*id, &CloseReason::Expired);
            self.push_log(format!("notification {id} expired"));
        }
        ids.len()
    }

    fn notify(&mut self, sender: &str, args: &[Value], now_unix: i64) -> Reply {
        if args.len() != 8 {
            return invalid_args(format!("Notify takes 8 arguments, got {}", args.len()));
        }
        let (Some(app_name), Some(replaces_id), Some(app_icon), Some(summary), Some(body)) = (
            as_str(&args[0]),
            match &args[1] {
                Value::UInt32(v) => Some(*v),
                _ => None,
            },
            as_str(&args[2]),
            as_str(&args[3]),
            as_str(&args[4]),
        ) else {
            return invalid_args("Notify signature must be susssasa{sv}i");
        };
        let action_pairs: Vec<String> = match &args[5] {
            Value::Array { items, .. } => {
                // Bounded count and per-string length: extra
                // pairs beyond the model cap are ignored, not
                // cloned wholesale.
                let mut out = Vec::new();
                for item in items.iter().take(MAX_NOTIFY_ACTIONS) {
                    match as_str(item) {
                        Some(s) => out.push(crate::platform_bridge::bounded(s, 128)),
                        None => return invalid_args("Notify actions must be strings"),
                    }
                }
                out
            }
            _ => return invalid_args("Notify actions must be an array of strings"),
        };
        let hints: &[Value] = match &args[6] {
            Value::Array { items, .. } => items,
            _ => return invalid_args("Notify hints must be a{sv}"),
        };
        let expire_timeout_ms = match &args[7] {
            Value::Int32(v) => *v,
            _ => return invalid_args("Notify expire_timeout must be int32"),
        };
        // Wrong-typed consumed hints are InvalidArgs, never
        // silently defaulted (a string "critical" must not
        // quietly become normal, nor a byte urgency be dropped).
        for (key, ok) in [
            (
                "urgency",
                matches!(hint(hints, "urgency"), None | Some(Value::Byte(0..=2))),
            ),
            (
                "category",
                matches!(hint(hints, "category"), None | Some(Value::String(_))),
            ),
            (
                "desktop-entry",
                matches!(hint(hints, "desktop-entry"), None | Some(Value::String(_))),
            ),
            (
                "transient",
                matches!(hint(hints, "transient"), None | Some(Value::Bool(_))),
            ),
            (
                "resident",
                matches!(hint(hints, "resident"), None | Some(Value::Bool(_))),
            ),
        ] {
            if !ok {
                return invalid_args(format!("Notify hint {key} has the wrong type"));
            }
        }
        let bounded = crate::platform_bridge::bounded;
        let params = DBusNotifyParams {
            app_name: bounded(app_name, 256),
            replaces_id,
            // Icon is accepted and ignored; do not retain a
            // sender-sized copy of it.
            app_icon: bounded(app_icon, 256),
            summary: bounded(summary, 512),
            body: bounded(body, 8192),
            action_pairs,
            urgency_hint: match hint(hints, "urgency") {
                Some(Value::Byte(b)) => Some(*b),
                _ => None,
            },
            category_hint: hint(hints, "category")
                .and_then(as_str)
                .map(|c| bounded(c, 256)),
            expire_timeout_ms,
        };
        let mut new = dbus_notify_to_new(&params);
        // desktop-entry is the stable app identity when present;
        // app_name is display text that may be localized.
        if let Some(entry) = hint(hints, "desktop-entry").and_then(as_str) {
            if !entry.trim().is_empty() {
                new.app_id = crate::platform_bridge::slugify_app_id(
                    &crate::platform_bridge::bounded(entry, 256),
                );
            }
        }
        let transient = matches!(hint(hints, "transient"), Some(Value::Bool(true)));
        let resident = matches!(hint(hints, "resident"), Some(Value::Bool(true)));
        // Only the creating connection may replace its live
        // notification. A replaces_id naming another sender's
        // (or an ownerless store-loaded) notification is
        // ignored and the post lands as a fresh item, so
        // copying an app_name cannot hijack its notification.
        if let Some(rid) = new.replaces_id {
            if !self.sender_owns(rid, sender) {
                new.replaces_id = None;
            }
        }
        match self.center.post(new, now_unix) {
            Ok(outcome) => {
                let id = outcome.id.unwrap_or(0);
                if id != 0 {
                    if let Some(item) = self.center.get(id) {
                        self.owners.insert(
                            id,
                            OwnerRecord {
                                sender: sender.to_string(),
                                app_id: item.app_id.clone(),
                                title: item.title.clone(),
                                created_unix: item.created_unix,
                            },
                        );
                    }
                    if resident {
                        self.resident_ids.insert(id);
                    } else {
                        self.resident_ids.remove(&id);
                    }
                    // Redacted log: id + app slug + delivery,
                    // never the summary (message content).
                    self.push_log(format!(
                        "notify id={id} app={} delivery={}{}",
                        sanitize_text(
                            &self
                                .center
                                .get(id)
                                .map(|n| n.app_id.clone())
                                .unwrap_or_default(),
                            128,
                            false
                        ),
                        outcome.delivery.label(),
                        if transient { " transient" } else { "" }
                    ));
                } else {
                    self.push_log("notify suppressed".to_string());
                }
                // Owner/resident ids for items closed by other
                // paths (clear-all, cap eviction) must not
                // accumulate.
                self.retain_live();
                Reply::Return(vec![Value::UInt32(u32::try_from(id).unwrap_or(0))])
            }
            Err(e) => invalid_args(e),
        }
    }

    /// Dispatch one incoming message. Only method calls to our
    /// object path get replies; everything else is `Reply::None`.
    pub fn handle_message(&mut self, msg: &Message, now_unix: i64) -> Reply {
        if msg.message_type != MessageType::MethodCall {
            return Reply::None;
        }
        if msg.fields.path.as_deref() != Some(DBUS_OBJECT_PATH) {
            return Reply::Error {
                name: "org.freedesktop.DBus.Error.UnknownObject",
                message: format!(
                    "no object at {}",
                    sanitize_text(msg.fields.path.as_deref().unwrap_or("<none>"), 128, false)
                ),
            };
        }
        let Some(interface) = msg.fields.interface.as_deref() else {
            return Reply::Error {
                name: "org.freedesktop.DBus.Error.UnknownMethod",
                message: "method call has no interface".into(),
            };
        };
        // A call addressed to a different well-known name is
        // not ours to answer, however it reached us. (A unique
        // `:1.N` destination is checked exactly by the
        // transport, which knows our own unique name.)
        if let Some(dest) = msg.fields.destination.as_deref() {
            if dest != DBUS_INTERFACE && !is_unique_sender_name(dest) {
                return Reply::Error {
                    name: "org.freedesktop.DBus.Error.UnknownObject",
                    message: format!(
                        "no object for destination {}",
                        sanitize_text(dest, 128, false)
                    ),
                };
            }
        }
        let member = msg.fields.member.as_deref().unwrap_or("");
        // Mutating methods require the bus-authenticated unique
        // sender. Identity claimed in the body (app_name,
        // desktop-entry) never substitutes for it.
        let sender = msg.fields.sender.as_deref().unwrap_or("");
        if interface == DBUS_INTERFACE
            && matches!(member, "Notify" | "CloseNotification")
            && !is_unique_sender_name(sender)
        {
            return access_denied(
                "Notify/CloseNotification require a bus-authenticated unique sender",
            );
        }
        let args = match msg.body_values() {
            Ok(values) => values,
            Err(e) => return invalid_args(format!("undecodable body: {e}")),
        };
        match (interface, member) {
            (DBUS_INTERFACE, "Notify") => self.notify(sender, &args, now_unix),
            (DBUS_INTERFACE, "CloseNotification") => match args.as_slice() {
                [Value::UInt32(id)] => {
                    let id = u64::from(*id);
                    // Only the creating connection may close
                    // its notification. Anyone else's close is
                    // a silent no-op (same reply as an unknown
                    // id, so existence is not leaked).
                    if self.sender_owns(id, sender) && self.center.close_by_call(id, now_unix) {
                        self.queue_closed(id, &CloseReason::ClosedByCall);
                        self.push_log(format!("notification {id} closed by app"));
                    }
                    Reply::Return(vec![])
                }
                _ => invalid_args("CloseNotification takes one uint32 id"),
            },
            (DBUS_INTERFACE, "GetCapabilities") if args.is_empty() => {
                Reply::Return(vec![Value::array(
                    "s",
                    dbus_capabilities()
                        .into_iter()
                        .map(|c| Value::String(c.to_string()))
                        .collect(),
                )])
            }
            (DBUS_INTERFACE, "GetServerInformation") if args.is_empty() => Reply::Return(vec![
                Value::String(SERVER_NAME.into()),
                Value::String(SERVER_VENDOR.into()),
                Value::String(SERVER_VERSION.into()),
                Value::String(SPEC_VERSION.into()),
            ]),
            ("org.freedesktop.DBus.Introspectable", "Introspect") if args.is_empty() => {
                Reply::Return(vec![Value::String(INTROSPECTION_XML.into())])
            }
            ("org.freedesktop.DBus.Properties", "GetAll")
                if matches!(args.as_slice(), [Value::String(_)]) =>
            {
                Reply::Return(vec![Value::dict("s", "v", vec![])])
            }
            ("org.freedesktop.DBus.Properties", "Get")
                if matches!(args.as_slice(), [Value::String(_), Value::String(_)]) =>
            {
                Reply::Error {
                    name: "org.freedesktop.DBus.Error.InvalidArgs",
                    message: "org.freedesktop.Notifications has no properties".into(),
                }
            }
            (DBUS_INTERFACE, "GetCapabilities")
            | (DBUS_INTERFACE, "GetServerInformation")
            | ("org.freedesktop.DBus.Introspectable", "Introspect")
            | ("org.freedesktop.DBus.Properties", "GetAll")
            | ("org.freedesktop.DBus.Properties", "Get") => {
                invalid_args("wrong number or type of arguments")
            }
            _ => Reply::Error {
                name: "org.freedesktop.DBus.Error.UnknownMethod",
                message: format!(
                    "no method {}.{}",
                    sanitize_text(interface, 128, false),
                    sanitize_text(member, 128, false)
                ),
            },
        }
    }
}

// ---------- session-bus transport (Unix) ----------

#[cfg(unix)]
pub mod transport {
    use super::*;
    use platform::dbus_client::{session_bus_addresses, Connection};
    use std::time::Duration;

    /// RequestName flag: fail instead of queueing behind the
    /// current owner. We never pass REPLACE_EXISTING.
    pub const NAME_FLAG_DO_NOT_QUEUE: u32 = 4;

    /// Connect to the session bus and politely own
    /// `org.freedesktop.Notifications`. Errors (naming the likely
    /// incumbent) when another daemon already owns it.
    pub fn connect_and_own() -> Result<Connection, String> {
        let addresses = session_bus_addresses().map_err(|e| e.to_string())?;
        let mut conn =
            Connection::connect_any(&addresses).map_err(|e| format!("no session bus ({e})"))?;
        let code = conn
            .request_name(DBUS_INTERFACE, NAME_FLAG_DO_NOT_QUEUE)
            .map_err(|e| format!("RequestName failed: {e}"))?;
        match code {
            1 | 4 => Ok(conn), // primary owner / already owner
            3 => Err(
                "org.freedesktop.Notifications is already owned by another daemon; \
                 not stealing it (stop that daemon or run in a private session bus)"
                    .into(),
            ),
            other => Err(format!("RequestName returned unexpected code {other}")),
        }
    }

    /// One serve iteration: wait up to `timeout` for a call,
    /// reply, emit queued signals, expire due notifications.
    /// Returns true if a message was handled.
    pub fn serve_once(
        server: &mut NotificationServer,
        conn: &mut Connection,
        timeout: Duration,
        now_unix: i64,
    ) -> Result<bool, String> {
        let msg = conn
            .recv_message(timeout)
            .map_err(|e| format!("session bus read failed: {e}"))?;
        let mut handled = false;
        if let Some(msg) = msg {
            // Exact destination check: a call addressed to a
            // different unique connection is not ours, even
            // though dispatch accepts unique-name destinations
            // in principle.
            let for_us = match msg.fields.destination.as_deref() {
                None => true,
                Some(dest) => dest == DBUS_INTERFACE || dest == conn.unique_name(),
            };
            if for_us {
                handled = true;
                let reply = server.handle_message(&msg, now_unix);
                // FLAG_NO_REPLY_EXPECTED = 1.
                if msg.flags & 1 == 0 {
                    let outgoing = match reply {
                        Reply::Return(values) => Some(
                            Message::method_return(
                                conn.next_serial(),
                                msg.serial,
                                msg.fields.sender.as_deref(),
                                &values,
                            )
                            .map_err(|e| e.to_string())?,
                        ),
                        Reply::Error { name, message } => Some(
                            Message::error(
                                conn.next_serial(),
                                msg.serial,
                                msg.fields.sender.as_deref(),
                                name,
                                &message,
                            )
                            .map_err(|e| e.to_string())?,
                        ),
                        Reply::None => None,
                    };
                    if let Some(outgoing) = outgoing {
                        conn.send(&outgoing)
                            .map_err(|e| format!("reply send failed: {e}"))?;
                    }
                }
            }
        }
        server.expire_due(now_unix);
        for signal in server.drain_signals() {
            conn.send_signal(
                DBUS_OBJECT_PATH,
                DBUS_INTERFACE,
                signal.member,
                &signal.args,
            )
            .map_err(|e| format!("signal send failed: {e}"))?;
        }
        Ok(handled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(member: &str, args: Vec<Value>) -> Message {
        call_from(":1.42", member, args)
    }

    fn call_from(sender: &str, member: &str, args: Vec<Value>) -> Message {
        let mut msg = Message::method_call(
            7,
            Some(DBUS_INTERFACE),
            DBUS_OBJECT_PATH,
            Some(DBUS_INTERFACE),
            member,
            &args,
        )
        .unwrap();
        // As the bus daemon would stamp it.
        msg.fields.sender = Some(sender.to_string());
        msg
    }

    fn notify_args(actions: Vec<&str>, hints: Vec<(Value, Value)>) -> Vec<Value> {
        vec![
            Value::String("Firefox".into()),
            Value::UInt32(0),
            Value::String(String::new()),
            Value::String("Download complete".into()),
            Value::String("<b>file.zip</b> done".into()),
            Value::array(
                "s",
                actions
                    .into_iter()
                    .map(|a| Value::String(a.into()))
                    .collect(),
            ),
            Value::dict("s", "v", hints),
            Value::Int32(-1),
        ]
    }

    fn hint_pair(key: &str, value: Value) -> (Value, Value) {
        (Value::String(key.into()), Value::variant(value).unwrap())
    }

    #[test]
    fn notify_round_trip_with_actions_and_hints() {
        let mut server = NotificationServer::default();
        let reply = server.handle_message(
            &call(
                "Notify",
                notify_args(
                    vec!["default", "Open", "show", "Show in folder"],
                    vec![
                        hint_pair("urgency", Value::Byte(2)),
                        hint_pair("category", Value::String("transfer.complete".into())),
                        hint_pair("desktop-entry", Value::String("firefox".into())),
                    ],
                ),
            ),
            1000,
        );
        assert_eq!(reply, Reply::Return(vec![Value::UInt32(1)]));
        let n = server.center.get(1).unwrap();
        assert_eq!(n.app_id, "firefox");
        assert_eq!(n.body, "file.zip done");
        assert_eq!(n.actions.len(), 2);
        assert_eq!(n.urgency, crate::model::Urgency::Critical);

        // ActionInvoked precedes NotificationClosed(reason 3).
        server.invoke_action(1, "show", 1010).unwrap();
        let signals = server.drain_signals();
        assert_eq!(signals.len(), 2);
        assert_eq!(signals[0].member, "ActionInvoked");
        assert_eq!(
            signals[0].args,
            vec![Value::UInt32(1), Value::String("show".into())]
        );
        assert_eq!(signals[1].member, "NotificationClosed");
        assert_eq!(signals[1].args, vec![Value::UInt32(1), Value::UInt32(3)]);
        assert!(server.center.get(1).is_none());
        assert!(server.invoke_action(1, "show", 1011).is_err());
    }

    #[test]
    fn hostile_notify_is_bounded_and_log_redacted() {
        let mut server = NotificationServer::default();
        // Hostile but encodable: the transport message cap
        // rejects larger payloads before the server sees them.
        let big = "s".repeat(20_000);
        let mut args = notify_args(
            (0..1000).map(|_| "k").collect(),
            (0..100)
                .map(|i| hint_pair(&format!("hint{i}"), Value::String(big.clone())))
                .collect(),
        );
        args[0] = Value::String(big.clone());
        args[3] = Value::String(format!("Secret summary {big}"));
        args[4] = Value::String(big);
        let reply = server.handle_message(&call("Notify", args), 1000);
        assert!(matches!(reply, Reply::Return(_)), "{reply:?}");
        let n = &server.center.items()[0];
        assert!(n.title.chars().count() <= 120);
        assert!(n.body.chars().count() <= 1000);
        assert!(n.actions.len() <= 5);
        assert!(
            server
                .event_log
                .iter()
                .all(|l| !l.contains("Secret summary")),
            "event log must not carry summaries: {:?}",
            server.event_log
        );
        // Flood: log and signal queues stay capped.
        for i in 0..600 {
            let mut a = notify_args(vec![], vec![]);
            a[3] = Value::String(format!("Flood {i}"));
            server.handle_message(&call("Notify", a), 1000 + i);
            if let Some(id) = server.center.items().first().map(|n| n.id) {
                server.dismiss(id, 1000 + i);
            }
        }
        assert!(server.event_log.len() <= MAX_EVENT_LOG);
        assert!(server.drain_signals().len() <= MAX_PENDING_SIGNALS);
        // CloseNotification with extra args is invalid.
        let reply = server.handle_message(
            &call(
                "CloseNotification",
                vec![Value::UInt32(1), Value::UInt32(2)],
            ),
            2000,
        );
        assert!(matches!(reply, Reply::Error { .. }), "{reply:?}");
    }

    #[test]
    fn replace_close_expire_and_dismiss_signals() {
        let mut server = NotificationServer::default();
        let mut args = notify_args(vec![], vec![]);
        server.handle_message(&call("Notify", args.clone()), 1000);
        args[1] = Value::UInt32(1); // replaces_id
        args[3] = Value::String("Updated".into());
        let reply = server.handle_message(&call("Notify", args), 1005);
        assert_eq!(
            reply,
            Reply::Return(vec![Value::UInt32(1)]),
            "replace keeps id"
        );
        assert_eq!(server.center.items().len(), 1);
        assert_eq!(server.center.get(1).unwrap().title, "Updated");

        // CloseNotification: reason 3, history records closed-by-call.
        let reply = server.handle_message(&call("CloseNotification", vec![Value::UInt32(1)]), 1010);
        assert_eq!(reply, Reply::Return(vec![]));
        assert_eq!(
            server.drain_signals()[0].args,
            vec![Value::UInt32(1), Value::UInt32(3)]
        );
        assert_eq!(server.center.history()[0].reason, CloseReason::ClosedByCall);
        // Closing again is a no-op with no second signal.
        server.handle_message(&call("CloseNotification", vec![Value::UInt32(1)]), 1011);
        assert!(server.drain_signals().is_empty());

        // Expiry: reason 1. Dismiss: reason 2.
        let mut args = notify_args(vec![], vec![]);
        args[7] = Value::Int32(1000); // 1s
        server.handle_message(&call("Notify", args), 2000);
        assert_eq!(server.expire_due(2002), 1);
        assert_eq!(server.drain_signals()[0].args[1], Value::UInt32(1));
        server.handle_message(&call("Notify", notify_args(vec![], vec![])), 3000);
        let id = server.center.items()[0].id;
        assert!(server.dismiss(id, 3001));
        assert_eq!(server.drain_signals()[0].args[1], Value::UInt32(2));
    }

    #[test]
    fn resident_action_stays_live_except_default() {
        let mut server = NotificationServer::default();
        server.handle_message(
            &call(
                "Notify",
                notify_args(
                    vec!["default", "Open", "snooze", "Snooze"],
                    vec![hint_pair("resident", Value::Bool(true))],
                ),
            ),
            1000,
        );
        server.invoke_action(1, "snooze", 1001).unwrap();
        assert!(server.center.get(1).is_some(), "resident stays live");
        assert_eq!(server.drain_signals().len(), 1, "ActionInvoked only");
        server.invoke_action(1, "default", 1002).unwrap();
        assert!(
            server.center.get(1).is_none(),
            "default closes even resident"
        );
    }

    #[test]
    fn depth_strict_args_and_wrong_typed_hints() {
        let mut server = NotificationServer::default();
        // Extra args on no-arg methods are InvalidArgs, not success.
        assert!(matches!(
            server.handle_message(&call("GetCapabilities", vec![Value::String("x".into())]), 0),
            Reply::Error {
                name: "org.freedesktop.DBus.Error.InvalidArgs",
                ..
            }
        ));
        assert!(matches!(
            server.handle_message(&call("GetServerInformation", vec![Value::UInt32(1)]), 0),
            Reply::Error {
                name: "org.freedesktop.DBus.Error.InvalidArgs",
                ..
            }
        ));
        // Wrong-typed urgency hint is refused, not silently defaulted.
        let reply = server.handle_message(
            &call(
                "Notify",
                notify_args(
                    vec![],
                    vec![hint_pair("urgency", Value::String("critical".into()))],
                ),
            ),
            1000,
        );
        assert!(
            matches!(
                reply,
                Reply::Error {
                    name: "org.freedesktop.DBus.Error.InvalidArgs",
                    ..
                }
            ),
            "{reply:?}"
        );
        assert!(server.center.items().is_empty());
        // Huge action id in error is bounded/sanitized.
        let err = server
            .invoke_action(1, &format!("x\u{1b}{}", "y".repeat(100_000)), 1000)
            .unwrap_err();
        assert!(
            err.chars().count() <= 160 && !err.chars().any(|c| c.is_control()),
            "{}",
            err.len()
        );
    }

    #[test]
    fn capabilities_server_info_introspection_and_errors() {
        let mut server = NotificationServer::default();
        match server.handle_message(&call("GetCapabilities", vec![]), 0) {
            Reply::Return(values) => match &values[0] {
                Value::Array { items, .. } => {
                    let caps: Vec<&str> = items.iter().filter_map(as_str).collect();
                    assert!(caps.contains(&"actions") && caps.contains(&"body"));
                    assert!(!caps.contains(&"body-markup"), "do not over-advertise");
                }
                other => panic!("capabilities not an array: {other:?}"),
            },
            other => panic!("unexpected reply {other:?}"),
        }
        match server.handle_message(&call("GetServerInformation", vec![]), 0) {
            Reply::Return(values) => {
                assert_eq!(values.len(), 4);
                assert_eq!(as_str(&values[3]), Some(SPEC_VERSION));
            }
            other => panic!("unexpected reply {other:?}"),
        }
        let mut introspect = Message::method_call(
            1,
            Some(DBUS_INTERFACE),
            DBUS_OBJECT_PATH,
            Some("org.freedesktop.DBus.Introspectable"),
            "Introspect",
            &[],
        )
        .unwrap();
        introspect.fields.sender = Some(":1.42".into());
        match server.handle_message(&introspect, 0) {
            Reply::Return(values) => {
                let xml = as_str(&values[0]).unwrap();
                assert!(xml.contains("ActionInvoked") && xml.contains("Notify"));
            }
            other => panic!("unexpected reply {other:?}"),
        }
        // Unknown method / bad args / wrong path are D-Bus errors,
        // never panics or silent drops.
        assert!(matches!(
            server.handle_message(&call("Explode", vec![]), 0),
            Reply::Error {
                name: "org.freedesktop.DBus.Error.UnknownMethod",
                ..
            }
        ));
        assert!(matches!(
            server.handle_message(&call("Notify", vec![Value::String("x".into())]), 0),
            Reply::Error {
                name: "org.freedesktop.DBus.Error.InvalidArgs",
                ..
            }
        ));
        let wrong_path = Message::method_call(
            1,
            Some(DBUS_INTERFACE),
            "/org/example/Nope",
            Some(DBUS_INTERFACE),
            "Notify",
            &[],
        )
        .unwrap();
        assert!(matches!(
            server.handle_message(&wrong_path, 0),
            Reply::Error {
                name: "org.freedesktop.DBus.Error.UnknownObject",
                ..
            }
        ));
    }
    #[test]
    fn depth_sender_must_be_bus_authenticated_and_owns_its_notification() {
        let mut server = NotificationServer::default();
        // No sender header (never went through a bus): refused,
        // however convincing the claimed app_name is.
        let mut forged = call("Notify", notify_args(vec![], vec![]));
        forged.fields.sender = None;
        assert!(matches!(
            server.handle_message(&forged, 1000),
            Reply::Error {
                name: "org.freedesktop.DBus.Error.AccessDenied",
                ..
            }
        ));
        // A well-known name in the sender header is a forgery:
        // the daemon only ever stamps unique `:1.N` names.
        assert!(matches!(
            server.handle_message(
                &call_from("org.mozilla.firefox", "Notify", notify_args(vec![], vec![])),
                1000
            ),
            Reply::Error {
                name: "org.freedesktop.DBus.Error.AccessDenied",
                ..
            }
        ));
        assert!(server.center.items().is_empty());
        assert!(is_unique_sender_name(":1.42"));
        assert!(!is_unique_sender_name(":1"));
        assert!(!is_unique_sender_name(":1.42.7"));
        assert!(!is_unique_sender_name("org.example.App"));
        assert!(!is_unique_sender_name(":a.b"));

        // Owner posts; a different connection copying the same
        // app_name can neither replace nor close it.
        let reply = server.handle_message(&call("Notify", notify_args(vec![], vec![])), 1000);
        assert_eq!(reply, Reply::Return(vec![Value::UInt32(1)]));
        let mut hijack = notify_args(vec![], vec![]);
        hijack[1] = Value::UInt32(1); // replaces_id
        hijack[3] = Value::String("Hijacked".into());
        let reply = server.handle_message(&call_from(":1.99", "Notify", hijack), 1001);
        assert_eq!(
            reply,
            Reply::Return(vec![Value::UInt32(2)]),
            "foreign replaces_id lands as a fresh item"
        );
        assert_eq!(server.center.get(1).unwrap().title, "Download complete");
        let reply = server.handle_message(
            &call_from(":1.99", "CloseNotification", vec![Value::UInt32(1)]),
            1002,
        );
        assert_eq!(reply, Reply::Return(vec![]), "silent no-op");
        assert!(server.center.get(1).is_some(), "foreign close refused");
        assert!(server.drain_signals().is_empty());
        // The owner can still replace and close its own.
        let mut update = notify_args(vec![], vec![]);
        update[1] = Value::UInt32(1);
        update[3] = Value::String("Updated by owner".into());
        assert_eq!(
            server.handle_message(&call("Notify", update), 1003),
            Reply::Return(vec![Value::UInt32(1)])
        );
        assert_eq!(server.center.get(1).unwrap().title, "Updated by owner");
        server.handle_message(&call("CloseNotification", vec![Value::UInt32(1)]), 1004);
        assert!(server.center.get(1).is_none());
        assert_eq!(server.drain_signals().len(), 1);

        // After a store merge reassigns a colliding local id,
        // the old id names the disk notification: the original
        // sender must not own that different item.
        let mut server2 = NotificationServer::default();
        server2.handle_message(&call("Notify", notify_args(vec![], vec![])), 2000);
        let mut disk = Center::default();
        disk.post(
            crate::model::NewNotification::new("cal", "Cal", "Disk item", "b"),
            2000,
        )
        .unwrap();
        server2.center = crate::persist::merge_centers(&Center::default(), &server2.center, &disk);
        server2.retain_live();
        assert_eq!(server2.center.get(1).unwrap().title, "Disk item");
        server2.handle_message(&call("CloseNotification", vec![Value::UInt32(1)]), 2001);
        assert!(
            server2.center.get(1).is_some(),
            "ownership does not transfer across an id-collision merge"
        );

        // A call addressed to another well-known name is not
        // answered as if it were ours.
        let mut misaddressed = call("Notify", notify_args(vec![], vec![]));
        misaddressed.fields.destination = Some("org.example.Other".into());
        assert!(matches!(
            server.handle_message(&misaddressed, 1005),
            Reply::Error {
                name: "org.freedesktop.DBus.Error.UnknownObject",
                ..
            }
        ));
    }
}
