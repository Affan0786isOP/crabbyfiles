//! Persistence: one tab-separated, backslash-escaped text file
//! for live items, history, per-app permissions and focus
//! settings. Same approach as crabby-clock's alarm store:
//! human-inspectable, zero dependencies, atomic
//! write-temp-then-rename. Malformed lines are skipped, never
//! fatal, so a hand-edited or truncated store still loads.

use std::path::Path;

use crate::model::{
    AppPermission, Center, CloseReason, FocusMode, HistoryEntry, Notification, NotificationAction,
    QuietHours, Source, Urgency,
};
use crate::schedule::{days_tag, parse_days, FocusSchedule, ScheduleSet};

const HEADER: &str = "crabby-notifications 1";

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unesc(s: &str) -> String {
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

fn opt(v: &Option<String>) -> String {
    v.as_deref().map(esc).unwrap_or_default()
}

fn parse_opt(s: &str) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(unesc(s))
    }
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

fn parse_reason(s: &str) -> CloseReason {
    if let Some(rest) = s.strip_prefix("action:") {
        CloseReason::ActionInvoked(unesc(rest))
    } else if let Some(rest) = s.strip_prefix("suppressed:") {
        CloseReason::Suppressed(unesc(rest))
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
    for s in center.schedules.schedules() {
        out.push_str(&format!(
            "schedule\t{}\t{}\t{}\t{}\t{}\t{}\n",
            esc(&s.name),
            s.mode.tag(),
            days_tag(s.days),
            s.start_min,
            s.end_min,
            u8::from(s.enabled)
        ));
    }
    for p in &center.permissions {
        out.push_str(&format!(
            "app\t{}\t{}\t{}\t{}\t{}\t{}\n",
            esc(&p.app_id),
            esc(&p.app_name),
            u8::from(p.allowed),
            u8::from(p.banners),
            u8::from(p.allow_in_focus),
            u8::from(p.keep_history)
        ));
    }
    for n in center.items() {
        let actions = n
            .actions
            .iter()
            .map(|a| format!("{}={}", esc(&a.id), esc(&a.label)))
            .collect::<Vec<_>>()
            .join(",");
        out.push_str(&format!(
            "item\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            n.id,
            esc(&n.app_id),
            esc(&n.app_name),
            esc(&n.title),
            esc(&n.body),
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
    for h in center.history() {
        out.push_str(&format!(
            "hist\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            h.id,
            esc(&h.app_id),
            esc(&h.app_name),
            esc(&h.title),
            esc(&h.body),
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
    for line in lines {
        let f: Vec<&str> = line.split('\t').collect();
        match f.first().copied() {
            Some("focus") if f.len() >= 5 => {
                focus = FocusMode::parse(f[1]).unwrap_or(FocusMode::Off);
                quiet = QuietHours {
                    start_min: f[2].parse().unwrap_or(22 * 60),
                    end_min: f[3].parse().unwrap_or(7 * 60),
                    enabled: f[4] == "1",
                };
            }
            Some("schedule") if f.len() >= 7 => {
                // Invalid rows (bad mode/days/times, duplicate
                // name, over cap) are skipped, never fatal,
                // like every other malformed line.
                let parsed = (|| {
                    let mode = FocusMode::parse(f[2])?;
                    let days = parse_days(f[3])?;
                    let start: u16 = f[4].parse().ok()?;
                    let end: u16 = f[5].parse().ok()?;
                    let mut schedule =
                        FocusSchedule::new(unesc(f[1]), mode, days, start, end).ok()?;
                    schedule.enabled = f[6] == "1";
                    Some(schedule)
                })();
                if let Some(schedule) = parsed {
                    let _ = schedules.add(schedule);
                }
            }
            Some("app") if f.len() >= 7 => permissions.push(AppPermission {
                app_id: unesc(f[1]),
                app_name: unesc(f[2]),
                allowed: f[3] == "1",
                banners: f[4] == "1",
                allow_in_focus: f[5] == "1",
                keep_history: f[6] == "1",
            }),
            Some("item") if f.len() >= 15 => {
                let actions = if f[9].is_empty() {
                    Vec::new()
                } else {
                    f[9].split(',')
                        .filter_map(|pair| {
                            let (id, label) = pair.split_once('=')?;
                            Some(NotificationAction::new(unesc(id), unesc(label)))
                        })
                        .collect()
                };
                if let Ok(id) = f[1].parse::<u64>() {
                    items.push(Notification {
                        id,
                        app_id: unesc(f[2]),
                        app_name: unesc(f[3]),
                        title: unesc(f[4]),
                        body: unesc(f[5]),
                        urgency: Urgency::from_dbus_byte(f[6].parse().unwrap_or(1)),
                        category: parse_opt(f[7]),
                        group_key: parse_opt(f[8]),
                        actions,
                        created_unix: f[10].parse().unwrap_or(0),
                        expires_unix: f[11].parse().ok(),
                        read: f[12] == "1",
                        snoozed_until_unix: f[13].parse().ok(),
                        source: Source::from_tag(f[14]),
                    });
                }
            }
            Some("hist") if f.len() >= 11 => {
                if let Ok(id) = f[1].parse::<u64>() {
                    history.push(HistoryEntry {
                        id,
                        app_id: unesc(f[2]),
                        app_name: unesc(f[3]),
                        title: unesc(f[4]),
                        body: unesc(f[5]),
                        urgency: Urgency::from_dbus_byte(f[6].parse().unwrap_or(1)),
                        created_unix: f[7].parse().unwrap_or(0),
                        closed_unix: f[8].parse().unwrap_or(0),
                        reason: parse_reason(f[9]),
                        source: Source::from_tag(f[10]),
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

pub fn save(center: &Center, path: &Path) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serialize(center)).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("rename to {}: {e}", path.display()))
}

pub fn load(path: &Path) -> Result<Center, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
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
        assert_eq!(back.items()[0].title, "a\tb");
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
}
