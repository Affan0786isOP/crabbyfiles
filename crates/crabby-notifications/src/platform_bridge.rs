//! Platform bridges: honest status + pure conversion code for
//! the three OS notification systems.
//!
//! - **Linux**: a freedesktop.org `org.freedesktop.Notifications`
//!   D-Bus server, **wired** in [`crate::dbus_server`] over
//!   Crabby's own pure-Rust D-Bus codec (no external crate).
//!   Owning the bus name is opt-in and polite (never replaces an
//!   incumbent daemon); the GUI center and server center are not
//!   merged yet, so `--serve-dbus` runs it headless.
//! - **Windows**: WinRT toast notifications need an AppUserModel
//!   ID, a Start-menu shortcut carrying it, and COM activation
//!   for button callbacks. The toast XML payload builder is
//!   real and tested; submission is a stub.
//! - **macOS**: `UNUserNotificationCenter` needs a signed app
//!   bundle and user authorization. The payload builder is
//!   real; scheduling is a stub.
//!
//! The GUI Platform tab renders [`all_bridges`] verbatim so the
//! stub state is visible in the product, not just in docs.

use crate::model::{sanitize_text, NewNotification, Notification, Source, Urgency};

/// Bounded prefix copy for untrusted bridge strings: at most
/// `max_chars` characters are ever cloned/scanned, however
/// large the sender's string was.
pub(crate) fn bounded(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BridgeStatus {
    /// Designed, conversion code tested, transport not wired.
    StubNotWired,
    /// Transport wired; runs only when explicitly started.
    WiredOptIn,
}

impl BridgeStatus {
    pub fn label(self) -> &'static str {
        match self {
            BridgeStatus::StubNotWired => "STUB - NOT WIRED",
            BridgeStatus::WiredOptIn => "WIRED - OPT-IN",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BridgeInfo {
    pub platform: &'static str,
    pub mechanism: &'static str,
    pub status: BridgeStatus,
    pub summary: &'static str,
    pub next_steps: &'static [&'static str],
}

pub fn all_bridges() -> Vec<BridgeInfo> {
    vec![
        BridgeInfo {
            platform: "Linux",
            mechanism: "D-Bus org.freedesktop.Notifications server",
            status: BridgeStatus::WiredOptIn,
            summary: "Notify/CloseNotification/GetCapabilities/GetServerInformation \
                      served over Crabby's own D-Bus codec with ActionInvoked and \
                      NotificationClosed signals. Opt-in: --serve-dbus owns the \
                      name politely and never replaces an incumbent daemon.",
            next_steps: &[
                "Merge the GUI center and the D-Bus server center",
                "Render banners from the server center in the shell",
                "Decode image-data / app-icon hints (not advertised yet)",
                "Resident + transient presentation polish",
            ],
        },
        BridgeInfo {
            platform: "Windows",
            mechanism: "WinRT toast (ToastNotificationManager)",
            status: BridgeStatus::StubNotWired,
            summary: "Toast XML payload generation is implemented and tested; \
                      nothing is submitted to Windows and no toast is mirrored in.",
            next_steps: &[
                "Register an AppUserModel ID via a Start-menu shortcut",
                "Submit toast XML through ToastNotificationManager (COM)",
                "Register a COM activator for button callbacks",
                "Mirror Action Center state back into history",
            ],
        },
        BridgeInfo {
            platform: "macOS",
            mechanism: "UNUserNotificationCenter",
            status: BridgeStatus::StubNotWired,
            summary: "Notification payload construction is implemented; nothing is \
                      scheduled with macOS and Notification Center is not read.",
            next_steps: &[
                "Ship inside a signed .app bundle with a bundle identifier",
                "Request user authorization (alert, badge, sound)",
                "Schedule UNNotificationRequest with category actions",
                "Handle delegate callbacks for action responses",
            ],
        },
    ]
}

// ---------------- Linux / freedesktop D-Bus ----------------

pub const DBUS_INTERFACE: &str = "org.freedesktop.Notifications";
pub const DBUS_OBJECT_PATH: &str = "/org/freedesktop/Notifications";
pub const SERVER_NAME: &str = "Crabby Notifications";
pub const SERVER_VENDOR: &str = "CrabbyFiles";
pub const SERVER_VERSION: &str = "0.2.0";
/// Spec version we target (Desktop Notifications Specification).
pub const SPEC_VERSION: &str = "1.2";

/// Capabilities `GetCapabilities` will advertise once wired.
/// Deliberately conservative: no `icon-static`, no sound, no
/// markup beyond plain body text until those are real.
pub fn dbus_capabilities() -> Vec<&'static str> {
    vec!["body", "actions", "persistence"]
}

/// The `Notify` method arguments, already unmarshalled from the
/// wire: `(app_name, replaces_id, app_icon, summary, body,
/// actions, hints, expire_timeout)`. Actions arrive as flat
/// key/label pairs; hints we consume are urgency and category.
#[derive(Clone, Debug, Default)]
pub struct DBusNotifyParams {
    pub app_name: String,
    pub replaces_id: u32,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    pub action_pairs: Vec<String>,
    pub urgency_hint: Option<u8>,
    pub category_hint: Option<String>,
    /// Milliseconds; -1 = server default, 0 = never expires.
    pub expire_timeout_ms: i32,
}

/// Convert freedesktop Notify parameters into the center model.
/// Pure and tested; this is the code the future transport calls.
pub fn dbus_notify_to_new(params: &DBusNotifyParams) -> NewNotification {
    // Every sender-controlled string is bounded before cloning:
    // the model caps stored fields, but conversion must not
    // first materialize megabyte copies of them.
    let app_name = bounded(&params.app_name, 256);
    let app_id = slugify_app_id(&app_name);
    let mut new = NewNotification::new(
        app_id,
        if app_name.trim().is_empty() {
            "Unknown app".to_string()
        } else {
            app_name
        },
        bounded(&params.summary, 512),
        strip_markup(&params.body),
    );
    new.urgency = params
        .urgency_hint
        .map(Urgency::from_dbus_byte)
        .unwrap_or(Urgency::Normal);
    new.category = params.category_hint.as_deref().map(|c| bounded(c, 256));
    new.source = Source::DBus;
    if params.replaces_id != 0 {
        new.replaces_id = Some(params.replaces_id as u64);
    }
    new.expires_in_secs = match params.expire_timeout_ms {
        -1 => None,   // server default TTL
        0 => Some(0), // never expires
        ms if ms > 0 => Some(((ms as i64) + 999) / 1000),
        _ => None,
    };
    // Flat pairs: [key, label, key, label, ...]; a dangling
    // final key without a label is dropped.
    // At most 5 action pairs survive the model; scan no more
    // than a few candidates, each bounded.
    for pair in params.action_pairs.chunks_exact(2).take(8) {
        new = new.action(&bounded(&pair[0], 128), &bounded(&pair[1], 128));
    }
    new
}

/// Strip the small HTML subset freedesktop bodies may carry
/// (`<b>`, `<i>`, `<u>`, `<a href>`, `<img>`) down to text.
/// We do not advertise `body-markup`, but senders send it
/// anyway; showing raw tags would be worse.
pub fn strip_markup(body: &str) -> String {
    // Bounded scan (stored bodies cap at 1000 chars) and a
    // single-pass entity decode: the old replace chain
    // double-decoded `&amp;lt;` into `<`, resurrecting markup
    // the sender had escaped.
    let mut out = String::new();
    let mut out_chars = 0usize;
    let mut in_tag = false;
    let mut chars = body.chars().take(16_384).peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            '&' if !in_tag => {
                let mut entity = String::new();
                let mut terminated = false;
                for next in chars.by_ref().take(10) {
                    if next == ';' {
                        terminated = true;
                        break;
                    }
                    if next.is_ascii_alphanumeric() || next == '#' {
                        entity.push(next);
                    } else {
                        entity.push(next);
                        break;
                    }
                }
                match (terminated, entity.as_str()) {
                    (true, "amp") => {
                        out.push('&');
                        out_chars += 1;
                    }
                    (true, "lt") => {
                        out.push('<');
                        out_chars += 1;
                    }
                    (true, "gt") => {
                        out.push('>');
                        out_chars += 1;
                    }
                    (true, "quot") => {
                        out.push('"');
                        out_chars += 1;
                    }
                    (true, "apos") => {
                        out.push('\'');
                        out_chars += 1;
                    }
                    _ => {
                        out.push('&');
                        out_chars += 1 + entity.chars().count();
                        out.push_str(&entity);
                        if terminated {
                            out.push(';');
                            out_chars += 1;
                        }
                    }
                }
            }
            _ if !in_tag => {
                out.push(ch);
                out_chars += 1;
            }
            _ => {}
        }
        if out_chars >= 8192 {
            break;
        }
    }
    out
}

pub fn slugify_app_id(app_name: &str) -> String {
    // Non-ASCII names would otherwise all collapse to the same
    // slug (sharing one permission row); suffix a stable hash
    // of the bounded name when any non-ASCII alphanumeric is
    // present so distinct apps stay distinct.
    let has_non_ascii = app_name
        .chars()
        .take(512)
        .any(|c| c.is_alphanumeric() && !c.is_ascii());
    let mut slug = String::new();
    // Bounded scan and output (app ids cap at 128 chars).
    for ch in app_name.trim().chars().take(512) {
        if slug.len() >= 128 {
            break;
        }
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if has_non_ascii {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for b in app_name
            .trim()
            .chars()
            .take(512)
            .collect::<String>()
            .bytes()
        {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        let base = if slug.is_empty() { "app" } else { &slug };
        let base: String = base.chars().take(110).collect();
        format!(
            "{}-{:08x}",
            base.trim_matches('-'),
            (hash & 0xffff_ffff) as u32
        )
    } else if slug.is_empty() {
        "unknown-app".into()
    } else {
        slug
    }
}

/// Parse `DBUS_SESSION_BUS_ADDRESS` (`unix:path=/run/user/1000/bus`
/// or `unix:abstract=...,guid=...`). Returns the socket path or
/// abstract name the future transport would connect to.
pub fn parse_session_bus_address(addr: &str) -> Option<String> {
    if addr.len() > 4096 {
        return None;
    }
    for part in addr.split(';').take(16) {
        let part = part.trim();
        if let Some(rest) = part.strip_prefix("unix:") {
            for kv in rest.split(',') {
                if let Some(v) = kv.strip_prefix("path=") {
                    return (!v.is_empty() && v.len() <= 1024).then(|| v.to_string());
                }
                if let Some(v) = kv.strip_prefix("abstract=") {
                    return (!v.is_empty() && v.len() <= 1024).then(|| format!("@{v}"));
                }
            }
        }
    }
    None
}

/// Legacy handle kept for the Platform tab. The real server is
/// [`crate::dbus_server::NotificationServer`] +
/// `dbus_server::transport::connect_and_own` (Unix); `start`
/// here still fails so old callers cannot silently believe this
/// handle is listening.
pub struct DBusServer {
    pub bus_address: Option<String>,
}

impl DBusServer {
    pub fn from_env() -> Self {
        Self {
            bus_address: std::env::var("DBUS_SESSION_BUS_ADDRESS")
                .ok()
                .and_then(|a| parse_session_bus_address(&a)),
        }
    }

    pub fn start(&self) -> Result<(), String> {
        Err(
            "use crabby-notifications --serve-dbus (dbus_server module); \
             this legacy handle does not listen (see docs/SHELL_WM_CONTROL.md)"
                .into(),
        )
    }
}

// ---------------- Windows toast ----------------

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Build the WinRT toast XML payload for a notification.
/// Real, tested, and currently submitted nowhere.
pub fn windows_toast_xml(n: &Notification) -> String {
    let mut xml = String::new();
    xml.push_str("<toast>");
    xml.push_str("<visual><binding template=\"ToastGeneric\">");
    // Bounded/sanitized even for hand-built notifications.
    let title = sanitize_text(&n.title, crate::model::MAX_TITLE_CHARS, false);
    let body = sanitize_text(&n.body, crate::model::MAX_BODY_CHARS, true);
    xml.push_str(&format!("<text>{}</text>", xml_escape(&title)));
    if !body.is_empty() {
        xml.push_str(&format!("<text>{}</text>", xml_escape(&body)));
    }
    xml.push_str("</binding></visual>");
    if !n.actions.is_empty() {
        xml.push_str("<actions>");
        for a in n.actions.iter().take(crate::model::MAX_ACTIONS) {
            xml.push_str(&format!(
                "<action content=\"{}\" arguments=\"crabby-notifications:{}:{}\"/>",
                xml_escape(&sanitize_text(&a.label, 40, false)),
                n.id,
                xml_escape(&sanitize_text(&a.id, 64, false))
            ));
        }
        xml.push_str("</actions>");
    }
    xml.push_str("</toast>");
    xml
}

pub fn windows_submit_toast(_n: &Notification) -> Result<(), String> {
    Err(
        "Windows toast submission is a stub: payload XML is generated, \
         but no AppUserModel ID / COM activator is registered yet"
            .into(),
    )
}

// ---------------- macOS ----------------

/// The fields a `UNMutableNotificationContent` would carry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacPayload {
    pub identifier: String,
    pub title: String,
    pub body: String,
    pub category_identifier: String,
    /// Interruption level name: passive / active / timeSensitive.
    pub interruption_level: &'static str,
}

pub fn mac_payload(n: &Notification) -> MacPayload {
    MacPayload {
        identifier: format!("crabby-notifications-{}", n.id),
        title: sanitize_text(&n.title, crate::model::MAX_TITLE_CHARS, false),
        body: sanitize_text(&n.body, crate::model::MAX_BODY_CHARS, true),
        category_identifier: n
            .category
            .as_deref()
            .map(|c| sanitize_text(c, 128, false))
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| "crabby.default".into()),
        interruption_level: match n.urgency {
            Urgency::Low => "passive",
            Urgency::Normal => "active",
            Urgency::Critical => "timeSensitive",
        },
    }
}

pub fn mac_schedule(_n: &Notification) -> Result<(), String> {
    Err(
        "macOS scheduling is a stub: payload is constructed, but there is \
         no signed app bundle or UNUserNotificationCenter authorization yet"
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Center;

    fn sample_notification() -> Notification {
        let mut c = Center::default();
        let id = c
            .post(
                NewNotification::new("mail", "Mail", "Hi <there>", "Body & soul")
                    .action("open", "Open")
                    .urgency(Urgency::Critical),
                1000,
            )
            .unwrap()
            .id
            .unwrap();
        c.get(id).unwrap().clone()
    }

    #[test]
    fn bridges_labelled_honestly() {
        let bridges = all_bridges();
        assert_eq!(bridges.len(), 3);
        assert_eq!(bridges[0].status.label(), "WIRED - OPT-IN", "Linux D-Bus");
        assert!(bridges[1..]
            .iter()
            .all(|b| b.status.label() == "STUB - NOT WIRED"));
        assert!(DBusServer { bus_address: None }.start().is_err());
        let n = sample_notification();
        assert!(windows_submit_toast(&n).is_err());
        assert!(mac_schedule(&n).is_err());
    }

    #[test]
    fn dbus_notify_conversion() {
        let params = DBusNotifyParams {
            app_name: "Firefox".into(),
            replaces_id: 7,
            summary: "Download complete".into(),
            body: "<b>file.zip</b> &amp; done".into(),
            action_pairs: vec![
                "default".into(),
                "Open".into(),
                "show".into(),
                "Show in folder".into(),
                "dangling".into(),
            ],
            urgency_hint: Some(2),
            category_hint: Some("transfer.complete".into()),
            expire_timeout_ms: 5000,
            ..Default::default()
        };
        let new = dbus_notify_to_new(&params);
        assert_eq!(new.app_id, "firefox");
        assert_eq!(new.body, "file.zip & done");
        assert_eq!(new.urgency, Urgency::Critical);
        assert_eq!(new.replaces_id, Some(7));
        assert_eq!(new.expires_in_secs, Some(5));
        assert_eq!(new.actions.len(), 2);
        assert_eq!(new.source, Source::DBus);
    }

    #[test]
    fn dbus_expire_timeout_semantics() {
        let base = DBusNotifyParams {
            app_name: "App".into(),
            summary: "Hi".into(),
            ..Default::default()
        };
        let mut p = base.clone();
        p.expire_timeout_ms = -1;
        assert_eq!(dbus_notify_to_new(&p).expires_in_secs, None);
        p.expire_timeout_ms = 0;
        assert_eq!(dbus_notify_to_new(&p).expires_in_secs, Some(0));
        p.expire_timeout_ms = 1500;
        assert_eq!(dbus_notify_to_new(&p).expires_in_secs, Some(2));
    }

    #[test]
    fn bus_address_parsing() {
        assert_eq!(
            parse_session_bus_address("unix:path=/run/user/1000/bus"),
            Some("/run/user/1000/bus".into())
        );
        assert_eq!(
            parse_session_bus_address("unix:abstract=/tmp/dbus-xyz,guid=abc"),
            Some("@/tmp/dbus-xyz".into())
        );
        assert_eq!(parse_session_bus_address("tcp:host=localhost"), None);
        assert_eq!(slugify_app_id("GNOME Calendar!"), "gnome-calendar");
        assert_eq!(slugify_app_id("  "), "unknown-app");
    }

    #[test]
    fn markup_decode_is_single_pass_and_bounded() {
        assert_eq!(strip_markup("<b>hi</b> &amp; bye"), "hi & bye");
        // Escaped markup stays escaped text, never resurrected.
        assert_eq!(strip_markup("&amp;lt;b&amp;gt;"), "&lt;b&gt;");
        assert_eq!(strip_markup("a &unknown; b & c"), "a &unknown; b & c");
        let huge = "x".repeat(1_000_000);
        assert!(strip_markup(&huge).chars().count() <= 8192);
        assert!(slugify_app_id(&huge).len() <= 128);
        assert_eq!(parse_session_bus_address(&huge), None);
        // Hostile Notify params are bounded in conversion.
        let params = DBusNotifyParams {
            app_name: huge.clone(),
            summary: huge.clone(),
            body: huge.clone(),
            action_pairs: (0..10_000).map(|i| format!("k{i}")).collect(),
            category_hint: Some(huge),
            ..Default::default()
        };
        let new = dbus_notify_to_new(&params);
        assert!(new.app_name.chars().count() <= 256);
        assert!(new.title.chars().count() <= 512);
        assert!(new.body.chars().count() <= 8192);
        assert!(new.actions.len() <= 8);
    }

    #[test]
    fn windows_xml_escapes_and_actions() {
        let xml = windows_toast_xml(&sample_notification());
        assert!(xml.contains("Hi &lt;there&gt;"));
        assert!(xml.contains("Body &amp; soul"));
        assert!(xml.contains("content=\"Open\""));
        assert!(xml.contains("crabby-notifications:1:open"));
    }

    #[test]
    fn depth_non_ascii_app_identity_does_not_collide() {
        assert_ne!(slugify_app_id("邮件"), slugify_app_id("银行"));
        assert_ne!(slugify_app_id("Mail 邮件"), slugify_app_id("Mail 银行"));
        assert_eq!(slugify_app_id("Firefox"), "firefox");
        assert_eq!(parse_session_bus_address("unix:path="), None);
        assert_eq!(parse_session_bus_address("unix:abstract="), None);
    }

    #[test]
    fn mac_payload_levels() {
        let p = mac_payload(&sample_notification());
        assert_eq!(p.interruption_level, "timeSensitive");
        assert_eq!(p.identifier, "crabby-notifications-1");
    }
}
