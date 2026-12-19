//! Persistence: one tab-separated, backslash-escaped text file
//! for live items, history, per-app permissions and focus
//! settings. Same approach as crabby-clock's alarm store:
//! human-inspectable, zero dependencies, atomic
//! write-temp-then-rename. Malformed lines are skipped, never
//! fatal, so a hand-edited or truncated store still loads.

use std::path::Path;

use crate::model::{
    clamp_timestamp, sanitize_text, AppPermission, Center, CloseReason, FocusMode, HistoryEntry,
    Notification, NotificationAction, QuietHours, Source, Urgency, DEFAULT_MAX_HISTORY,
    DEFAULT_MAX_ITEMS, MAX_ACTIONS, MAX_BODY_CHARS, MAX_NOTIFICATION_ID, MAX_PERMISSIONS,
    MAX_TITLE_CHARS,
};

/// Hard cap on the shared store file; a hostile/corrupt store
/// must not be slurped unbounded into every poster/GUI.
pub const MAX_STORE_BYTES: u64 = 4 * 1024 * 1024;
/// Longest legitimate store line (escaped 1000-char body plus
/// every other capped field) is well under this; longer lines
/// are skipped without splitting/allocating their fields.
pub const MAX_STORE_LINE_BYTES: usize = 16 * 1024;
use crate::schedule::{days_tag, parse_days, FocusSchedule, ScheduleSet};

const HEADER: &str = "crabby-notifications 1";

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        // Action lists are comma-joined id=label pairs; escape
        // the separators so a label cannot inject phantom actions.
        .replace(',', "\\,")
        .replace('=', "\\=")
}

/// Unescape at most `max_chars` output characters, so a hostile
/// multi-megabyte field is never fully materialized just to be
/// truncated by `sanitize_text` afterwards.
fn unesc_bounded(s: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(s.len().min(max_chars.saturating_mul(4)));
    let mut produced = 0usize;
    let mut chars = s.chars();
    while produced < max_chars {
        let Some(c) = chars.next() else { break };
        produced += 1;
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

fn opt(v: &Option<String>) -> String {
    v.as_deref()
        .map(|v| esc(&sanitize_text(v, 128, false)))
        .unwrap_or_default()
}

fn parse_opt(s: &str) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(unesc_bounded(s, 512))
    }
}

/// Parse a persisted timestamp, clamped into the sane range;
/// `None`/garbage stays `None` for optional fields.
fn parse_ts(s: &str) -> Option<i64> {
    s.parse::<i64>().ok().map(clamp_timestamp)
}

fn reason_tag(r: &CloseReason) -> String {
    match r {
        CloseReason::Dismissed => "dismissed".into(),
        CloseReason::ClosedByCall => "closed-by-call".into(),
        CloseReason::Expired => "expired".into(),
        CloseReason::Cleared => "cleared".into(),
        CloseReason::Replaced => "replaced".into(),
        CloseReason::ActionInvoked(id) => format!("action:{}", esc(id)),
        CloseReason::Suppressed(why) => format!("suppressed:{}", esc(why)),
    }
}

/// Split on unescaped `sep` (backslash escapes the next char),
/// so escaped separators inside a field do not split it.
fn split_escaped(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == sep {
            out.push(&s[start..i]);
            start = i + c.len_utf8();
        }
    }
    out.push(&s[start..]);
    out
}
fn split_once_escaped(s: &str, sep: char) -> Option<(&str, &str)> {
    let parts = split_escaped(s, sep);
    if parts.len() < 2 {
        return None;
    }
    let first = parts[0];
    Some((first, &s[first.len() + sep.len_utf8()..]))
}

fn parse_source(s: &str) -> Option<Source> {
    match s {
        "local" => Some(Source::Local),
        "dbus" => Some(Source::DBus),
        "windows" => Some(Source::WindowsToast),
        "macos" => Some(Source::MacToast),
        "demo" => Some(Source::Demo),
        _ => None,
    }
}
fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

fn parse_reason(s: &str) -> CloseReason {
    if let Some(rest) = s.strip_prefix("action:") {
        CloseReason::ActionInvoked(sanitize_text(&unesc_bounded(rest, 256), 64, false))
    } else if let Some(rest) = s.strip_prefix("suppressed:") {
        CloseReason::Suppressed(sanitize_text(&unesc_bounded(rest, 512), 128, false))
    } else {
        match s {
            "expired" => CloseReason::Expired,
            "cleared" => CloseReason::Cleared,
            "closed-by-call" => CloseReason::ClosedByCall,
            "replaced" => CloseReason::Replaced,
            _ => CloseReason::Dismissed,
        }
    }
}

pub fn serialize(center: &Center) -> String {
    let mut out = String::new();
    out.push_str(HEADER);
    out.push('\n');
    out.push_str(&format!(
        "focus\t{}\t{}\t{}\t{}\n",
        center.focus.tag(),
        center.quiet_hours.start_min,
        center.quiet_hours.end_min,
        u8::from(center.quiet_hours.enabled)
    ));
    // Focus schedules: `schedule` lines after `focus`. Older
    // stores have none; older binaries skip the unknown line
    // kind, so the format stays backward/forward compatible.
    for s in center.schedules.schedules().iter().take(16) {
        out.push_str(&format!(
            "schedule\t{}\t{}\t{}\t{}\t{}\t{}\n",
            esc(&sanitize_text(&s.name, 60, false)),
            s.mode.tag(),
            days_tag(s.days),
            s.start_min,
            s.end_min,
            u8::from(s.enabled)
        ));
    }
    for p in center.permissions.iter().take(MAX_PERMISSIONS) {
        out.push_str(&format!(
            "app\t{}\t{}\t{}\t{}\t{}\t{}\n",
            esc(&sanitize_text(&p.app_id, 128, false)),
            esc(&sanitize_text(&p.app_name, 60, false)),
            u8::from(p.allowed),
            u8::from(p.banners),
            u8::from(p.allow_in_focus),
            u8::from(p.keep_history)
        ));
    }
    // The store format itself is capped (deserialize enforces
    // the same counts): serializing a hand-grown center must
    // not produce a file `load` would then refuse.
    for n in center.items().iter().take(DEFAULT_MAX_ITEMS) {
        let actions = n
            .actions
            .iter()
            .take(MAX_ACTIONS)
            .map(|a| {
                format!(
                    "{}={}",
                    esc(&sanitize_text(&a.id, 64, false)),
                    esc(&sanitize_text(&a.label, 40, false))
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        out.push_str(&format!(
            "item\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            n.id,
            esc(&sanitize_text(&n.app_id, 128, false)),
            esc(&sanitize_text(&n.app_name, 60, false)),
            esc(&sanitize_text(&n.title, MAX_TITLE_CHARS, false)),
            esc(&sanitize_text(&n.body, MAX_BODY_CHARS, true)),
            n.urgency.dbus_byte(),
            opt(&n.category),
            opt(&n.group_key),
            actions,
            n.created_unix,
            n.expires_unix.map(|t| t.to_string()).unwrap_or_default(),
            u8::from(n.read),
            n.snoozed_until_unix
                .map(|t| t.to_string())
                .unwrap_or_default(),
            n.source.tag()
        ));
    }
    for h in center.history().iter().take(DEFAULT_MAX_HISTORY) {
        out.push_str(&format!(
            "hist\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            h.id,
            esc(&sanitize_text(&h.app_id, 128, false)),
            esc(&sanitize_text(&h.app_name, 60, false)),
            esc(&sanitize_text(&h.title, MAX_TITLE_CHARS, false)),
            esc(&sanitize_text(&h.body, MAX_BODY_CHARS, true)),
            h.urgency.dbus_byte(),
            h.created_unix,
            h.closed_unix,
            reason_tag(&h.reason),
            h.source.tag()
        ));
    }
    out
}

pub fn deserialize(text: &str) -> Result<Center, String> {
    // Same cap as `load`, enforced here too: direct callers
    // cannot hand us an unbounded string to split.
    if text.len() as u64 > MAX_STORE_BYTES {
        return Err(format!("store text exceeds {MAX_STORE_BYTES} byte cap"));
    }
    let mut lines = text.lines();
    match lines.next() {
        Some(h) if h.trim() == HEADER => {}
        _ => return Err("not a crabby-notifications store (bad header)".into()),
    }
    let mut items = Vec::new();
    let mut history = Vec::new();
    let mut permissions = Vec::new();
    let mut focus = FocusMode::Off;
    let mut quiet = QuietHours::default();
    let mut schedules = ScheduleSet::new();
    let mut seen_focus = false;
    for line in lines {
        if line.len() > MAX_STORE_LINE_BYTES {
            continue; // hostile/corrupt line: skip, never split it
        }
        // Bounded field count: legit lines have at most 15.
        let f: Vec<&str> = line.split('\t').take(20).collect();
        match f.first().copied() {
            Some("focus") if f.len() == 5 && !seen_focus => {
                // First focus line wins; a later duplicate must
                // not turn DND off. Malformed rows are skipped.
                if let (Some(mode), Ok(start), Ok(end), Some(enabled)) = (
                    FocusMode::parse(f[1]),
                    f[2].parse::<u16>(),
                    f[3].parse::<u16>(),
                    parse_bool(f[4]),
                ) {
                    if start < 1440 && end < 1440 {
                        seen_focus = true;
                        focus = mode;
                        quiet = QuietHours {
                            start_min: start,
                            end_min: end,
                            enabled,
                        };
                    }
                }
            }
            Some("schedule") if f.len() == 7 => {
                // Invalid rows (bad mode/days/times, duplicate
                // name, over cap) are skipped, never fatal,
                // like every other malformed line.
                let parsed = (|| {
                    let mode = FocusMode::parse(f[2])?;
                    let days = parse_days(f[3])?;
                    let start: u16 = f[4].parse().ok()?;
                    let end: u16 = f[5].parse().ok()?;
                    let mut schedule =
                        FocusSchedule::new(unesc_bounded(f[1], 256), mode, days, start, end)
                            .ok()?;
                    schedule.enabled = parse_bool(f[6])?;
                    Some(schedule)
                })();
                if let Some(schedule) = parsed {
                    let _ = schedules.add(schedule);
                }
            }
            Some("app") if f.len() == 7 && permissions.len() < MAX_PERMISSIONS => {
                let app_id = sanitize_text(&unesc_bounded(f[1], 512), 128, false);
                // Empty/duplicate permission rows are dropped: a
                // later duplicate must not shadow the stored
                // (possibly blocked) row for the same app.
                if app_id.is_empty()
                    || permissions
                        .iter()
                        .any(|p: &AppPermission| p.app_id == app_id)
                {
                    continue;
                }
                let (Some(allowed), Some(banners), Some(allow_in_focus), Some(keep_history)) = (
                    parse_bool(f[3]),
                    parse_bool(f[4]),
                    parse_bool(f[5]),
                    parse_bool(f[6]),
                ) else {
                    continue;
                };
                permissions.push(AppPermission {
                    app_id,
                    app_name: sanitize_text(&unesc_bounded(f[2], 256), 60, false),
                    allowed,
                    banners,
                    allow_in_focus,
                    keep_history,
                })
            }
            Some("item") if f.len() == 15 && items.len() < DEFAULT_MAX_ITEMS => {
                let actions = if f[9].is_empty() {
                    Vec::new()
                } else {
                    split_escaped(f[9], ',')
                        .into_iter()
                        .take(32)
                        .filter_map(|pair| {
                            let (id, label) = split_once_escaped(pair, '=')?;
                            Some(NotificationAction::new(
                                sanitize_text(&unesc_bounded(id, 256), 64, false),
                                sanitize_text(&unesc_bounded(label, 256), 40, false),
                            ))
                        })
                        .take(MAX_ACTIONS)
                        .collect()
                };
                if let Ok(id) = f[1].parse::<u64>() {
                    if id == 0
                        || id > MAX_NOTIFICATION_ID
                        || items.iter().any(|n: &Notification| n.id == id)
                    {
                        continue;
                    }
                    let (Ok(urgency_byte), Some(source), Some(read), Some(created)) = (
                        f[6].parse::<u8>(),
                        parse_source(f[14]),
                        parse_bool(f[12]),
                        parse_ts(f[10]),
                    ) else {
                        continue;
                    };
                    if urgency_byte > 2
                        || sanitize_text(&unesc_bounded(f[2], 512), 128, false).is_empty()
                        || sanitize_text(&unesc_bounded(f[4], 1024), MAX_TITLE_CHARS, false)
                            .is_empty()
                        || (!f[11].is_empty() && parse_ts(f[11]).is_none())
                        || (!f[13].is_empty() && parse_ts(f[13]).is_none())
                    {
                        continue;
                    }
                    items.push(Notification {
                        id,
                        app_id: sanitize_text(&unesc_bounded(f[2], 512), 128, false),
                        app_name: sanitize_text(&unesc_bounded(f[3], 256), 60, false),
                        title: sanitize_text(&unesc_bounded(f[4], 1024), MAX_TITLE_CHARS, false),
                        body: sanitize_text(&unesc_bounded(f[5], 8192), MAX_BODY_CHARS, true),
                        urgency: Urgency::from_dbus_byte(urgency_byte),
                        category: parse_opt(f[7])
                            .map(|v| sanitize_text(&v, 128, false))
                            .filter(|v| !v.is_empty()),
                        group_key: parse_opt(f[8])
                            .map(|v| sanitize_text(&v, 128, false))
                            .filter(|v| !v.is_empty()),
                        actions,
                        created_unix: created,
                        expires_unix: parse_ts(f[11]),
                        read,
                        snoozed_until_unix: parse_ts(f[13]),
                        source,
                    });
                }
            }
            Some("hist") if f.len() == 11 && history.len() < DEFAULT_MAX_HISTORY => {
                if let Ok(id) = f[1].parse::<u64>() {
                    if id == 0
                        || id > MAX_NOTIFICATION_ID
                        || history.iter().any(|h: &HistoryEntry| h.id == id)
                    {
                        continue;
                    }
                    let (Ok(urgency_byte), Some(source), Some(created), Some(closed)) = (
                        f[6].parse::<u8>(),
                        parse_source(f[10]),
                        parse_ts(f[7]),
                        parse_ts(f[8]),
                    ) else {
                        continue;
                    };
                    if urgency_byte > 2
                        || sanitize_text(&unesc_bounded(f[2], 512), 128, false).is_empty()
                        || sanitize_text(&unesc_bounded(f[4], 1024), MAX_TITLE_CHARS, false)
                            .is_empty()
                    {
                        continue;
                    }
                    history.push(HistoryEntry {
                        id,
                        app_id: sanitize_text(&unesc_bounded(f[2], 512), 128, false),
                        app_name: sanitize_text(&unesc_bounded(f[3], 256), 60, false),
                        title: sanitize_text(&unesc_bounded(f[4], 1024), MAX_TITLE_CHARS, false),
                        body: sanitize_text(&unesc_bounded(f[5], 8192), MAX_BODY_CHARS, true),
                        urgency: Urgency::from_dbus_byte(urgency_byte),
                        created_unix: created,
                        closed_unix: closed,
                        reason: parse_reason(f[9]),
                        source,
                    });
                }
            }
            _ => {} // skip malformed/unknown lines
        }
    }
    let mut center = Center::default();
    center.restore(items, history, permissions, focus, quiet);
    center.schedules = schedules;
    Ok(center)
}

/// Every existing component of `parent` must be a plain
/// directory (macOS canonical /tmp, /var, /etc links exempt),
/// so temp+rename cannot be redirected through a symlink.
fn check_parent_components(parent: &Path) -> Result<(), String> {
    let mut cur = std::path::PathBuf::new();
    for comp in parent.components() {
        cur.push(comp.as_os_str());
        let Ok(md) = std::fs::symlink_metadata(&cur) else {
            continue;
        };
        if md.file_type().is_symlink() {
            let exempt = matches!(cur.to_str(), Some("/tmp" | "/var" | "/etc"))
                && std::fs::read_link(&cur)
                    .map(|t| {
                        matches!(
                            t.to_str(),
                            Some("private/tmp" | "private/var" | "private/etc")
                        )
                    })
                    .unwrap_or(false);
            if exempt {
                continue;
            }
            return Err(format!(
                "store directory component is a symlink: {}",
                cur.display()
            ));
        }
        if !md.is_dir() {
            return Err(format!(
                "store directory component is not a directory: {}",
                cur.display()
            ));
        }
    }
    Ok(())
}

pub fn save(center: &Center, path: &Path) -> Result<(), String> {
    use std::io::Write;
    // Never write a store `load` would refuse, and never
    // clobber the existing store with one: check before any
    // temp file is created.
    if center.items().len() > DEFAULT_MAX_ITEMS
        || center.history().len() > DEFAULT_MAX_HISTORY
        || center.permissions.len() > MAX_PERMISSIONS
        || center.schedules.len() > 16
    {
        return Err(
            "center exceeds store format caps; refusing to save with silent truncation".into(),
        );
    }
    let text = serialize(center);
    if text.len() as u64 > MAX_STORE_BYTES {
        return Err(format!(
            "serialized store exceeds {MAX_STORE_BYTES} byte cap; not writing {}",
            path.display()
        ));
    }
    // Unique create_new temp (0600 on Unix) so a pre-planted
    // symlink at a predictable .tmp path cannot redirect the
    // write; rename replaces the store path itself.
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(parent) = parent {
        check_parent_components(parent)?;
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
        check_parent_components(parent)?;
    }
    let stem = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "notifications".into());
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut last_err = String::new();
    for attempt in 0..16u32 {
        let tmp_name = format!(".{stem}.tmp-{}-{nonce}-{attempt}", std::process::id());
        let tmp = parent
            .map(|p| p.join(&tmp_name))
            .unwrap_or_else(|| tmp_name.into());
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&tmp) {
            Ok(mut file) => {
                let write = file
                    .write_all(text.as_bytes())
                    .and_then(|()| file.sync_all());
                drop(file);
                if let Err(e) = write {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(format!("write {}: {e}", tmp.display()));
                }
                std::fs::rename(&tmp, path).map_err(|e| {
                    let _ = std::fs::remove_file(&tmp);
                    format!("rename to {}: {e}", path.display())
                })?;
                #[cfg(unix)]
                if let Some(dir) = parent {
                    if let Ok(d) = std::fs::File::open(dir) {
                        let _ = d.sync_all();
                    }
                }
                return Ok(());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                last_err = e.to_string();
                continue;
            }
            Err(e) => return Err(format!("write {}: {e}", tmp.display())),
        }
    }
    Err(format!("could not create temp store file: {last_err}"))
}

pub fn load(path: &Path) -> Result<Center, String> {
    use std::io::Read;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        check_parent_components(parent)?;
    }
    // No-follow/non-blocking: a symlinked store is not read
    // through and a fifo refuses instead of blocking.
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let flags = 0o400000 | 0o4000; // O_NOFOLLOW | O_NONBLOCK
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let flags = 0x0100 | 0x0004;
        options.custom_flags(flags);
    }
    let file = options
        .open(path)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    if meta.len() > MAX_STORE_BYTES {
        return Err(format!(
            "store {} exceeds {MAX_STORE_BYTES} byte cap",
            path.display()
        ));
    }
    let mut text = String::new();
    file.take(MAX_STORE_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    if text.len() as u64 > MAX_STORE_BYTES {
        return Err(format!(
            "store {} exceeds {MAX_STORE_BYTES} byte cap",
            path.display()
        ));
    }
    deserialize(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{seed_demo, NewNotification, Urgency};

    const NOW: i64 = 1_797_372_330;

    #[test]
    fn roundtrip_demo_center() {
        let mut c = Center::default();
        seed_demo(&mut c, NOW);
        c.focus = FocusMode::Focus;
        c.quiet_hours.enabled = true;
        let text = serialize(&c);
        let back = deserialize(&text).unwrap();
        assert_eq!(back.items().len(), c.items().len());
        assert_eq!(back.history().len(), c.history().len());
        assert_eq!(back.focus, FocusMode::Focus);
        assert!(back.quiet_hours.enabled);
        assert_eq!(back.items()[0].title, c.items()[0].title);
        assert_eq!(
            back.permission("crabby-calendar").map(|p| p.allow_in_focus),
            Some(true)
        );
        let with_actions = back
            .items()
            .iter()
            .find(|n| n.app_id == "crabby-security")
            .unwrap();
        assert_eq!(with_actions.urgency, Urgency::Critical);
        assert_eq!(with_actions.actions.len(), 2);
    }

    #[test]
    fn schedules_roundtrip_and_bad_rows_skipped() {
        let mut c = Center::default();
        c.schedules
            .add(crate::schedule::FocusSchedule::work_focus())
            .unwrap();
        let mut night = crate::schedule::FocusSchedule::weeknight_dnd();
        night.enabled = false;
        c.schedules.add(night).unwrap();
        let back = deserialize(&serialize(&c)).unwrap();
        assert_eq!(back.schedules.schedules(), c.schedules.schedules());
        assert!(!back.schedules.schedules()[1].enabled);
        // Hand-edited garbage rows are skipped; the valid one loads.
        let text = format!(
            "{HEADER}\nschedule\tBad\toff\tmon\t60\t120\t1\n\
             schedule\tBad2\tfocus\tfunday\t60\t120\t1\n\
             schedule\tBad3\tfocus\tmon\t120\t120\t1\n\
             schedule\tGood\tdnd\tmon-fri\t1320\t420\t1\n\
             schedule\tgood\tdnd\tmon\t60\t120\t1\n"
        );
        let back = deserialize(&text).unwrap();
        assert_eq!(back.schedules.len(), 1);
        assert_eq!(back.schedules.schedules()[0].name, "Good");
        // A pre-schedule store (no schedule lines) still loads.
        let old = format!("{HEADER}\nfocus\toff\t1320\t420\t0\n");
        assert!(deserialize(&old).unwrap().schedules.is_empty());
    }

    #[test]
    fn escapes_tabs_and_newlines() {
        let mut c = Center::default();
        c.post(
            NewNotification::new("mail", "Mail", "a\tb", "line1\nline2 \\ end"),
            NOW,
        )
        .unwrap();
        let back = deserialize(&serialize(&c)).unwrap();
        // Titles are single-line: tab sanitised to a space.
        assert_eq!(back.items()[0].title, "a b");
        assert_eq!(back.items()[0].body, "line1\nline2 \\ end");
    }

    #[test]
    fn bad_header_rejected_malformed_lines_skipped() {
        assert!(deserialize("hello\n").is_err());
        let text = format!("{HEADER}\ngarbage line\nfocus\tdnd\t1320\t420\t1\nitem\tbroken\n");
        let c = deserialize(&text).unwrap();
        assert_eq!(c.focus, FocusMode::DoNotDisturb);
        assert!(c.items().is_empty());
    }
    #[test]
    fn hostile_store_fields_are_bounded_and_deduped() {
        let big = "x".repeat(5_000);
        let text = format!(
            "{HEADER}\n\
             app\tmail\tMail\t0\t1\t0\t1\n\
             app\tmail\tMail Again\t1\t1\t1\t1\n\
             app\t\tNo Id\t1\t1\t1\t1\n\
             item\t0\tapp\tApp\tZero id\tbody\t1\t\t\t\t{NOW}\t\t0\t\tlocal\n\
             item\t4294967296\tapp\tApp\tHuge id\tbody\t1\t\t\t\t{NOW}\t\t0\t\tlocal\n\
             item\t7\tapp\tApp\t{big}\t{big}\t2\t\t\t\t-999999999999\t999999999999\t0\t\tlocal\n\
             hist\t8\tapp\tApp\tOld\t{big}\t1\t-5\t999999999999\taction:{big}\tlocal\n"
        );
        let c = deserialize(&text).unwrap();
        // First permission row wins; blocked stays blocked.
        assert_eq!(c.permissions.len(), 1);
        assert!(!c.permission("mail").unwrap().allowed);
        assert_eq!(c.items().len(), 1);
        assert!(c.items()[0].title.chars().count() <= MAX_TITLE_CHARS);
        assert!(c.items()[0].body.chars().count() <= MAX_BODY_CHARS);
        assert_eq!(c.items()[0].created_unix, 0);
        assert_eq!(
            c.items()[0].expires_unix,
            Some(crate::model::MAX_TIMESTAMP_UNIX)
        );
        assert_eq!(c.history().len(), 1);
        assert!(c.history()[0].reason.label().chars().count() <= 80);
        // Oversized whole-text input is refused outright.
        assert!(deserialize(&format!("{HEADER}\n{}", "y".repeat(5 * 1024 * 1024))).is_err());
    }

    #[test]
    fn truncation_and_mutation_sweep_never_panics() {
        let mut c = Center::default();
        seed_demo(&mut c, NOW);
        let text = serialize(&c);
        // Every truncation point on a char boundary.
        for end in (0..text.len()).step_by(37) {
            if text.is_char_boundary(end) {
                let _ = deserialize(&text[..end]);
            }
        }
        // Deterministic single-byte mutations across the file.
        let bytes = text.as_bytes();
        for i in (0..bytes.len()).step_by(53) {
            for replacement in [b'\t', b'\\', b'9', 0x7f] {
                let mut mutated = bytes.to_vec();
                mutated[i] = replacement;
                if let Ok(s) = std::str::from_utf8(&mutated) {
                    if let Ok(back) = deserialize(s) {
                        assert!(back.items().len() <= DEFAULT_MAX_ITEMS);
                        assert!(back.history().len() <= DEFAULT_MAX_HISTORY);
                        assert!(back.permissions.len() <= MAX_PERMISSIONS);
                    }
                }
            }
        }
    }

    #[test]
    fn depth_duplicate_focus_unknown_source_and_symlinks_fail_closed() {
        // Later duplicate focus line must not turn DND off.
        let text = format!("{HEADER}\nfocus\tdnd\t1320\t420\t1\nfocus\toff\t1320\t420\t0\n");
        assert_eq!(deserialize(&text).unwrap().focus, FocusMode::DoNotDisturb);
        // Unknown source provenance is dropped, never relabelled Local;
        // empty history rows are dropped too.
        let text = format!("{HEADER}\nitem\t1\tapp\tApp\tHi\tbody\t9\t\t\t\t{NOW}\t\t0\t\tevil-source\nhist\t2\t\t\t\tbody\t1\t{NOW}\t{NOW}\tdismissed\tlocal\nhist\t2\tapp\tApp\tOld\tbody\t1\t{NOW}\t{NOW}\tdismissed\tlocal\nhist\t2\tapp\tApp\tDup\tbody\t1\t{NOW}\t{NOW}\tdismissed\tlocal\n");
        let c = deserialize(&text).unwrap();
        assert!(c.items().is_empty(), "{:?}", c.items());
        assert_eq!(c.history().len(), 1);
        #[cfg(unix)]
        {
            let dir =
                std::env::temp_dir().join(format!("crabby-notify-depth-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("real")).unwrap();
            let store = dir.join("real/notifications.crabby");
            save(&Center::default(), &store).unwrap();
            let link = dir.join("link.crabby");
            std::os::unix::fs::symlink(&store, &link).unwrap();
            assert!(
                load(&link).is_err(),
                "symlinked store must not be read through"
            );
            std::os::unix::fs::symlink(dir.join("real"), dir.join("linkdir")).unwrap();
            assert!(save(&Center::default(), &dir.join("linkdir/other.crabby")).is_err());
            assert!(!dir.join("real/other.crabby").exists());
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn depth_action_separators_roundtrip_and_save_refuses_truncation() {
        let mut c = Center::default();
        c.post(
            NewNotification::new("mail", "Mail", "Hi", "b").action("a,b", "x=y,z=w"),
            NOW,
        )
        .unwrap();
        let back = deserialize(&serialize(&c)).unwrap();
        assert_eq!(back.items()[0].actions.len(), 1);
        assert_eq!(back.items()[0].actions[0].id, "a,b");
        assert_eq!(back.items()[0].actions[0].label, "x=y,z=w");
        // Oversized center: save refuses instead of silently truncating.
        let mut big = Center::default();
        big.max_items = 10_000;
        for i in 0..(DEFAULT_MAX_ITEMS + 1) {
            big.post(
                NewNotification::new("mail", "Mail", format!("n{i}"), ""),
                NOW,
            )
            .unwrap();
        }
        let dir = std::env::temp_dir().join(format!("crabby-notify-trunc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("notifications.crabby");
        std::fs::write(&store, "keep").unwrap();
        assert!(save(&big, &store).is_err());
        assert_eq!(std::fs::read_to_string(&store).unwrap(), "keep");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_caps_counts_and_text_and_save_is_0600() {
        let mut text = format!("{HEADER}\n");
        for i in 0..(DEFAULT_MAX_ITEMS + 50) {
            text.push_str(&format!(
                "item\t{}\tapp\tApp\t{}\tbody\t1\t\t\t\t{NOW}\t\t0\t\tlocal\n",
                i + 1,
                "t".repeat(500)
            ));
        }
        let c = deserialize(&text).unwrap();
        assert_eq!(c.items().len(), DEFAULT_MAX_ITEMS);
        assert!(c.items()[0].title.chars().count() <= MAX_TITLE_CHARS);

        let dir =
            std::env::temp_dir().join(format!("crabby-notify-persist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("notifications.crabby");
        // Pre-planted predictable temp symlink must not be followed.
        #[cfg(unix)]
        {
            let victim = dir.join("victim.txt");
            std::fs::write(&victim, "keep").unwrap();
            let _ = std::os::unix::fs::symlink(&victim, store.with_extension("tmp"));
            save(&c, &store).unwrap();
            assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&store).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        #[cfg(not(unix))]
        save(&c, &store).unwrap();
        assert_eq!(load(&store).unwrap().items().len(), DEFAULT_MAX_ITEMS);
        std::fs::remove_dir_all(&dir).ok();
    }
}
