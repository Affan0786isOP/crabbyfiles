//! Mail productivity layer: snooze, saved searches (smart
//! folders), signatures, reply templates and undo-send.
//!
//! All of it is local and deterministic: snooze/undo-send are
//! queues with explicit deadlines the caller drains, saved
//! searches are just named [`SearchQuery`]s evaluated against
//! the local store, and templates render with named placeholders
//! (unknown ones are reported, never silently swallowed).
//! Nothing here talks to a server: a snoozed message is hidden
//! locally until its deadline, and undo-send only delays the
//! hand-off to the existing Outbox queue — mail is never shown
//! as sent before the server accepts it.

use crate::{MailStore, Message, MessageId, SearchQuery};

const DAY: i64 = 86_400;

// ---------------- snooze ----------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnoozePreset {
    /// Three hours from now (same working day, usually).
    LaterToday,
    /// Tomorrow at 08:00 local.
    TomorrowMorning,
    /// Next Monday at 08:00 local (strictly after today).
    NextWeek,
    /// Caller-chosen instant.
    Custom(i64),
}

impl SnoozePreset {
    pub fn label(self) -> &'static str {
        match self {
            SnoozePreset::LaterToday => "Later today",
            SnoozePreset::TomorrowMorning => "Tomorrow morning",
            SnoozePreset::NextWeek => "Next week",
            SnoozePreset::Custom(_) => "Custom time",
        }
    }

    pub fn all() -> [SnoozePreset; 3] {
        [
            SnoozePreset::LaterToday,
            SnoozePreset::TomorrowMorning,
            SnoozePreset::NextWeek,
        ]
    }
}

/// Deadline for a preset. `utc_offset_secs` is the local offset
/// east of UTC, so "08:00 local" is computed without a timezone
/// database (DST transitions can shift the wall-clock hour by
/// one — acceptable for a snooze, and stated here honestly).
pub fn snooze_until(preset: SnoozePreset, now_unix: i64, utc_offset_secs: i64) -> i64 {
    match preset {
        SnoozePreset::LaterToday => now_unix + 3 * 3600,
        SnoozePreset::Custom(t) => t.max(now_unix + 60),
        SnoozePreset::TomorrowMorning => {
            local_day_start(now_unix, utc_offset_secs) + DAY + 8 * 3600
        }
        SnoozePreset::NextWeek => {
            let start = local_day_start(now_unix, utc_offset_secs);
            // Days since epoch (local). 1970-01-01 was a Thursday,
            // so weekday Mon=0 is (days + 3) mod 7.
            let days = (start + utc_offset_secs).div_euclid(DAY);
            let weekday = (days + 3).rem_euclid(7);
            let until_monday = if weekday == 0 { 7 } else { 7 - weekday };
            start + until_monday * DAY + 8 * 3600
        }
    }
}

/// Unix time of local midnight at or before `now_unix`.
fn local_day_start(now_unix: i64, utc_offset_secs: i64) -> i64 {
    (now_unix + utc_offset_secs).div_euclid(DAY) * DAY - utc_offset_secs
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnoozedMessage {
    pub message_id: MessageId,
    pub until_unix: i64,
}

/// Local snooze queue. Snoozing an already-snoozed message moves
/// its deadline; waking returns ids in deadline order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnoozeQueue {
    items: Vec<SnoozedMessage>,
}

impl SnoozeQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snooze(&mut self, message_id: &str, until_unix: i64) {
        if let Some(item) = self.items.iter_mut().find(|i| i.message_id == message_id) {
            item.until_unix = until_unix;
        } else {
            self.items.push(SnoozedMessage {
                message_id: message_id.to_string(),
                until_unix,
            });
        }
        self.items.sort_by(|a, b| {
            a.until_unix
                .cmp(&b.until_unix)
                .then(a.message_id.cmp(&b.message_id))
        });
    }

    pub fn is_snoozed(&self, message_id: &str, now_unix: i64) -> bool {
        self.items
            .iter()
            .any(|i| i.message_id == message_id && i.until_unix > now_unix)
    }

    pub fn unsnooze(&mut self, message_id: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|i| i.message_id != message_id);
        self.items.len() != before
    }

    /// Remove and return every message whose deadline has passed,
    /// earliest first — these reappear in the inbox.
    pub fn wake_due(&mut self, now_unix: i64) -> Vec<MessageId> {
        let mut due = Vec::new();
        self.items.retain(|i| {
            if i.until_unix <= now_unix {
                due.push(i.message_id.clone());
                false
            } else {
                true
            }
        });
        due
    }

    pub fn pending(&self) -> &[SnoozedMessage] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// `id<TAB>until` lines, for the local store file.
    pub fn serialize(&self) -> String {
        self.items
            .iter()
            .map(|i| format!("{}\t{}", i.message_id, i.until_unix))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn deserialize(text: &str) -> SnoozeQueue {
        let mut q = SnoozeQueue::new();
        for line in text.lines() {
            if let Some((id, until)) = line.split_once('\t') {
                if let Ok(until) = until.trim().parse::<i64>() {
                    if !id.trim().is_empty() {
                        q.snooze(id.trim(), until);
                    }
                }
            }
        }
        q
    }
}

// ---------------- saved searches / smart folders ----------------

#[derive(Clone, Debug, PartialEq)]
pub struct SavedSearch {
    pub name: String,
    pub query: SearchQuery,
}

impl SavedSearch {
    pub fn new(name: &str, query: SearchQuery) -> Self {
        Self {
            name: name.to_string(),
            query,
        }
    }

    pub fn results<'a>(&self, store: &'a MailStore) -> Vec<&'a Message> {
        store.search(&self.query)
    }

    pub fn count(&self, store: &MailStore) -> usize {
        store.search(&self.query).len()
    }

    /// Results excluding messages snoozed past `now_unix`
    /// (hidden until they wake).
    pub fn results_at<'a>(&self, store: &'a MailStore, now_unix: i64) -> Vec<&'a Message> {
        store
            .search(&self.query)
            .into_iter()
            .filter(|m| !store.snoozed.is_snoozed(&m.id, now_unix))
            .collect()
    }

    pub fn count_at(&self, store: &MailStore, now_unix: i64) -> usize {
        self.results_at(store, now_unix).len()
    }

    /// The built-in smart folders every mailbox gets. They are
    /// plain saved searches, so users can see exactly what they
    /// match — no hidden ranking.
    pub fn builtins() -> Vec<SavedSearch> {
        vec![
            SavedSearch::new(
                "Unread",
                SearchQuery {
                    unread_only: true,
                    ..Default::default()
                },
            ),
            SavedSearch::new(
                "Flagged",
                SearchQuery {
                    flagged_only: true,
                    ..Default::default()
                },
            ),
            SavedSearch::new(
                "With attachments",
                SearchQuery {
                    has_attachment: true,
                    ..Default::default()
                },
            ),
        ]
    }

    /// One-line description of what the search matches, for the
    /// smart-folder tooltip / manage list.
    pub fn describe(&self) -> String {
        let q = &self.query;
        let mut parts = Vec::new();
        if q.unread_only {
            parts.push("unread".to_string());
        }
        if q.flagged_only {
            parts.push("flagged".to_string());
        }
        if q.has_attachment {
            parts.push("has attachment".to_string());
        }
        if let Some(from) = &q.from_contains {
            parts.push(format!("from contains {from:?}"));
        }
        if !q.text.trim().is_empty() {
            parts.push(format!("text {:?}", q.text.trim()));
        }
        if q.after_unix.is_some() {
            parts.push("after a date".to_string());
        }
        if q.before_unix.is_some() {
            parts.push("before a date".to_string());
        }
        if parts.is_empty() {
            "all mail".to_string()
        } else {
            parts.join(", ")
        }
    }
}

// ---------------- signatures & reply templates ----------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Signature {
    pub name: String,
    pub text: String,
}

impl Signature {
    pub fn new(name: &str, text: &str) -> Self {
        Self {
            name: name.to_string(),
            text: text.trim().to_string(),
        }
    }

    /// Append the signature to a draft body with the conventional
    /// `-- ` separator. Idempotent: applying twice (or to a body
    /// that already ends with it) changes nothing.
    pub fn apply(&self, body: &str) -> String {
        if self.text.is_empty() || body.trim_end().ends_with(&self.text) {
            return body.to_string();
        }
        let trimmed = body.trim_end();
        if trimmed.is_empty() {
            format!("-- \n{}", self.text)
        } else {
            format!("{trimmed}\n\n-- \n{}", self.text)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyTemplate {
    pub name: String,
    /// May contain `{sender}`, `{subject}` and `{my_name}`.
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedTemplate {
    pub text: String,
    /// Placeholders we did not recognize, left in place so the
    /// user sees and fixes them before sending.
    pub unknown_placeholders: Vec<String>,
}

impl ReplyTemplate {
    pub fn new(name: &str, body: &str) -> Self {
        Self {
            name: name.to_string(),
            body: body.to_string(),
        }
    }

    pub fn render(&self, sender: &str, subject: &str, my_name: &str) -> RenderedTemplate {
        let mut out = String::with_capacity(self.body.len());
        let mut unknown = Vec::new();
        let mut rest = self.body.as_str();
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let Some(close_rel) = rest[open..].find('}') else {
                out.push_str(&rest[open..]);
                rest = "";
                break;
            };
            let token = &rest[open + 1..open + close_rel];
            match token {
                "sender" => out.push_str(sender),
                "subject" => out.push_str(subject),
                "my_name" => out.push_str(my_name),
                other => {
                    out.push_str(&rest[open..=open + close_rel]);
                    if !unknown.iter().any(|u: &String| u == other) {
                        unknown.push(other.to_string());
                    }
                }
            }
            rest = &rest[open + close_rel + 1..];
        }
        out.push_str(rest);
        RenderedTemplate {
            text: out,
            unknown_placeholders: unknown,
        }
    }

    pub fn builtins() -> Vec<ReplyTemplate> {
        vec![
            ReplyTemplate::new(
                "Thanks, will review",
                "Hi {sender},\n\nThanks for sending this over. I will review \"{subject}\" and get back to you shortly.\n\nBest,\n{my_name}",
            ),
            ReplyTemplate::new(
                "Need more detail",
                "Hi {sender},\n\nThanks for the note on \"{subject}\". Could you share a little more detail so I can give you a precise answer?\n\nBest,\n{my_name}",
            ),
        ]
    }
}

// ---------------- undo send ----------------

/// How long a queued send can still be taken back.
pub const UNDO_SEND_WINDOW_SECS: i64 = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingSend {
    pub draft_id: String,
    pub deadline_unix: i64,
}

/// Holds outgoing drafts for [`UNDO_SEND_WINDOW_SECS`] before
/// they are handed to the Outbox/SMTP drain. Cancelling inside
/// the window returns the draft id so the UI can reopen it;
/// after the deadline the send is committed and `cancel` fails
/// honestly instead of pretending.
#[derive(Clone, Debug, Default)]
pub struct UndoSendQueue {
    items: Vec<PendingSend>,
}

impl UndoSendQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn queue(&mut self, draft_id: &str, now_unix: i64) -> i64 {
        let deadline = now_unix + UNDO_SEND_WINDOW_SECS;
        self.items.retain(|i| i.draft_id != draft_id);
        self.items.push(PendingSend {
            draft_id: draft_id.to_string(),
            deadline_unix: deadline,
        });
        deadline
    }

    /// Seconds left to undo, or `None` if not queued / expired.
    pub fn seconds_left(&self, draft_id: &str, now_unix: i64) -> Option<i64> {
        self.items
            .iter()
            .find(|i| i.draft_id == draft_id)
            .map(|i| i.deadline_unix - now_unix)
            .filter(|left| *left > 0)
    }

    pub fn cancel(&mut self, draft_id: &str, now_unix: i64) -> bool {
        if self.seconds_left(draft_id, now_unix).is_none() {
            return false;
        }
        self.items.retain(|i| i.draft_id != draft_id);
        true
    }

    /// Drafts whose undo window has closed; the caller now hands
    /// them to the Outbox queue for real sending.
    pub fn drain_committed(&mut self, now_unix: i64) -> Vec<String> {
        let mut out = Vec::new();
        self.items.retain(|i| {
            if i.deadline_unix <= now_unix {
                out.push(i.draft_id.clone());
                false
            } else {
                true
            }
        });
        out
    }

    pub fn pending(&self) -> &[PendingSend] {
        &self.items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo_mailbox;

    // 2026-12-16 12:00 UTC is a Wednesday.
    const WED_NOON_UTC: i64 = 1_797_422_400;

    #[test]
    fn snooze_presets_land_when_promised() {
        assert_eq!(
            snooze_until(SnoozePreset::LaterToday, WED_NOON_UTC, 0),
            WED_NOON_UTC + 3 * 3600
        );
        // Tomorrow 08:00 UTC.
        let t = snooze_until(SnoozePreset::TomorrowMorning, WED_NOON_UTC, 0);
        assert_eq!(t - WED_NOON_UTC, 20 * 3600);
        // Next Monday 08:00 UTC is 4d20h after Wed noon.
        let m = snooze_until(SnoozePreset::NextWeek, WED_NOON_UTC, 0);
        assert_eq!(m - WED_NOON_UTC, 4 * DAY + 20 * 3600);
        // Custom times in the past are pushed a minute out.
        assert_eq!(
            snooze_until(SnoozePreset::Custom(0), WED_NOON_UTC, 0),
            WED_NOON_UTC + 60
        );
    }

    #[test]
    fn snooze_respects_local_offset() {
        // 12:00 UTC = 07:00 EST (UTC-5): tomorrow 08:00 EST is
        // 25h later in absolute time.
        let t = snooze_until(SnoozePreset::TomorrowMorning, WED_NOON_UTC, -5 * 3600);
        assert_eq!(t - WED_NOON_UTC, 25 * 3600);
    }

    #[test]
    fn snooze_queue_wakes_in_deadline_order_and_round_trips() {
        let mut q = SnoozeQueue::new();
        q.snooze("b", 200);
        q.snooze("a", 100);
        q.snooze("b", 300); // reschedule, not duplicate
        assert_eq!(q.len(), 2);
        assert!(q.is_snoozed("a", 50));
        assert_eq!(q.wake_due(150), vec!["a".to_string()]);
        assert_eq!(q.wake_due(150), Vec::<String>::new());
        let restored = SnoozeQueue::deserialize(&q.serialize());
        assert_eq!(restored.pending(), q.pending());
        assert!(q.unsnooze("b"));
        assert!(q.is_empty());
    }

    #[test]
    fn builtin_smart_folders_count_real_demo_mail() {
        let store = demo_mailbox(WED_NOON_UTC);
        let builtins = SavedSearch::builtins();
        assert_eq!(builtins.len(), 3);
        for s in &builtins {
            // Counts agree with the underlying search, and the
            // description names the criterion.
            assert_eq!(s.count(&store), s.results(&store).len());
            assert!(!s.describe().is_empty());
        }
        let unread = &builtins[0];
        assert!(unread.results(&store).iter().all(|m| m.is_unread()));
    }

    #[test]
    fn signature_apply_is_idempotent() {
        let sig = Signature::new("Work", "Ada Lovelace\nCrabbyFiles");
        let once = sig.apply("Hello there.");
        assert_eq!(once, "Hello there.\n\n-- \nAda Lovelace\nCrabbyFiles");
        assert_eq!(sig.apply(&once), once);
        assert_eq!(Signature::default().apply("Hi"), "Hi");
    }

    #[test]
    fn template_render_reports_unknown_placeholders() {
        let t = ReplyTemplate::new("T", "Hi {sender}, re {subject}. {bogus} {bogus}");
        let r = t.render("Maya", "Design review", "Ada");
        assert_eq!(r.text, "Hi Maya, re Design review. {bogus} {bogus}");
        assert_eq!(r.unknown_placeholders, vec!["bogus".to_string()]);
        for builtin in ReplyTemplate::builtins() {
            assert!(builtin
                .render("Maya", "S", "Ada")
                .unknown_placeholders
                .is_empty());
        }
    }

    #[test]
    fn undo_send_window_is_enforced() {
        let mut q = UndoSendQueue::new();
        let deadline = q.queue("draft-1", 1000);
        assert_eq!(deadline, 1000 + UNDO_SEND_WINDOW_SECS);
        assert_eq!(q.seconds_left("draft-1", 1004), Some(6));
        assert!(q.cancel("draft-1", 1004));
        assert_eq!(q.seconds_left("draft-1", 1004), None);

        q.queue("draft-2", 1000);
        assert!(!q.cancel("draft-2", 2000), "expired undo must fail");
        assert_eq!(q.drain_committed(2000), vec!["draft-2".to_string()]);
        assert!(q.pending().is_empty());
    }
}
