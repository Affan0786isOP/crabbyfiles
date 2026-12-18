//! Browser Leap-4: reading list (save-for-later) model.
//!
//! Plain data with the same storage discipline as history and
//! bookmarks: only normalized http/https/file URLs persist
//! (via [`crate::library::storable_url`], so credentials,
//! `data:` bodies and `javascript:` payloads are refused),
//! titles/tags are cleaned display text, and every list is
//! capped. Entries dedupe by normalized URL — saving the
//! same page twice refreshes it instead of duplicating it —
//! and carry read state, tags, and an optional note.
//! Serialization is a bounded, escaped line format the
//! profile layer can store; parsing never panics on hostile
//! input and drops invalid lines instead of failing whole.
//!
//! Wired end to end since Leap-5: shell UI
//! (`crabby://reading-list`, menu save-for-later), profile
//! persistence (reading block in profile.txt), and agent
//! verbs. Nothing here fetches or renders a page; opening an
//! item navigates the shell like any other link.

use crate::library::{clean_display_text, storable_url};

pub const MAX_READING_ITEMS: usize = 5_000;
pub const MAX_TAGS_PER_ITEM: usize = 16;
pub const MAX_TAG_CHARS: usize = 48;
pub const MAX_NOTE_CHARS: usize = 1_000;
const MAX_SERIALIZED_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadingItem {
    pub id: u64,
    pub url: String,
    pub title: String,
    pub tags: Vec<String>,
    pub note: String,
    pub added_unix: u64,
    /// `None` = unread.
    pub read_unix: Option<u64>,
}

impl ReadingItem {
    pub fn is_unread(&self) -> bool {
        self.read_unix.is_none()
    }
    /// Host portion for display/grouping, empty for file URLs
    /// without a host.
    pub fn host(&self) -> &str {
        let rest = self.url.split("://").nth(1).unwrap_or("");
        let host = rest.split(['/', '?', '#', ':']).next().unwrap_or("");
        host
    }
}

fn clean_tags(tags: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        let cleaned = clean_display_text(tag, MAX_TAG_CHARS).to_lowercase();
        if !cleaned.is_empty() && !out.contains(&cleaned) && out.len() < MAX_TAGS_PER_ITEM {
            out.push(cleaned);
        }
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadingList {
    items: Vec<ReadingItem>,
    next_id: u64,
}

impl ReadingList {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            next_id: 1,
        }
    }

    pub fn items(&self) -> &[ReadingItem] {
        &self.items
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn unread_count(&self) -> usize {
        self.items.iter().filter(|i| i.is_unread()).count()
    }

    /// Save a page. Returns the item id, or `None` when the
    /// URL is not storable or the list is full. Re-saving an
    /// already-listed URL refreshes title/tags/note, moves it
    /// to the front, and marks it unread again (saving is an
    /// intent to read), keeping the original id and added time.
    pub fn save(
        &mut self,
        url: &str,
        title: &str,
        tags: &[&str],
        note: &str,
        now: u64,
    ) -> Option<u64> {
        let url = storable_url(url, false)?;
        let title = {
            let cleaned = clean_display_text(title, crate::library::MAX_TITLE_CHARS);
            if cleaned.is_empty() {
                url.clone()
            } else {
                cleaned
            }
        };
        let tags = clean_tags(tags);
        let note = clean_display_text(note, MAX_NOTE_CHARS);
        if let Some(pos) = self.items.iter().position(|i| i.url == url) {
            let mut item = self.items.remove(pos);
            item.title = title;
            if !tags.is_empty() {
                item.tags = tags;
            }
            if !note.is_empty() {
                item.note = note;
            }
            item.read_unix = None;
            let id = item.id;
            self.items.insert(0, item);
            return Some(id);
        }
        if self.items.len() >= MAX_READING_ITEMS {
            return None;
        }
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.items.insert(
            0,
            ReadingItem {
                id,
                url,
                title,
                tags,
                note,
                added_unix: now,
                read_unix: None,
            },
        );
        Some(id)
    }

    pub fn contains_url(&self, url: &str) -> bool {
        match storable_url(url, false) {
            Some(normalized) => self.items.iter().any(|i| i.url == normalized),
            None => false,
        }
    }

    pub fn mark_read(&mut self, id: u64, now: u64) -> bool {
        match self.items.iter_mut().find(|i| i.id == id) {
            Some(item) => {
                item.read_unix = Some(now);
                true
            }
            None => false,
        }
    }

    pub fn mark_unread(&mut self, id: u64) -> bool {
        match self.items.iter_mut().find(|i| i.id == id) {
            Some(item) => {
                item.read_unix = None;
                true
            }
            None => false,
        }
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|i| i.id != id);
        self.items.len() != before
    }

    /// Remove every read item; returns how many went.
    pub fn clear_read(&mut self) -> usize {
        let before = self.items.len();
        self.items.retain(|i| i.is_unread());
        before - self.items.len()
    }

    pub fn set_tags(&mut self, id: u64, tags: &[&str]) -> bool {
        match self.items.iter_mut().find(|i| i.id == id) {
            Some(item) => {
                item.tags = clean_tags(tags);
                true
            }
            None => false,
        }
    }

    /// All tags in use, sorted, with counts — for filter chips.
    pub fn tag_counts(&self) -> Vec<(String, usize)> {
        let mut counts: Vec<(String, usize)> = Vec::new();
        for item in &self.items {
            for tag in &item.tags {
                match counts.iter_mut().find(|(t, _)| t == tag) {
                    Some((_, n)) => *n += 1,
                    None => counts.push((tag.clone(), 1)),
                }
            }
        }
        counts.sort_by(|a, b| a.0.cmp(&b.0));
        counts
    }

    /// Case-insensitive substring search over title, URL,
    /// tags and note. Empty query returns everything, in
    /// list order (most recently saved first).
    pub fn search(&self, query: &str) -> Vec<&ReadingItem> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return self.items.iter().collect();
        }
        self.items
            .iter()
            .filter(|i| {
                i.title.to_lowercase().contains(&q)
                    || i.url.to_lowercase().contains(&q)
                    || i.note.to_lowercase().contains(&q)
                    || i.tags.iter().any(|t| t.contains(&q))
            })
            .collect()
    }

    pub fn unread(&self) -> Vec<&ReadingItem> {
        self.items.iter().filter(|i| i.is_unread()).collect()
    }

    /// Serialize to the bounded line format:
    /// `id \t added \t read|- \t url \t title \t tags,csv \t note`
    /// with `\`, tab and newline escaped in text fields.
    pub fn serialize(&self) -> String {
        let mut out = String::from("crabby-reading-list v1\n");
        for item in &self.items {
            let read = item
                .read_unix
                .map(|t| t.to_string())
                .unwrap_or_else(|| "-".to_string());
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                item.id,
                item.added_unix,
                read,
                escape(&item.url),
                escape(&item.title),
                escape(&item.tags.join(",")),
                escape(&item.note),
            ));
        }
        out
    }

    /// Parse the line format. Hostile or corrupt input drops
    /// bad lines (bad numbers, unstorable URLs, duplicate
    /// ids/URLs) instead of failing; caps are re-applied.
    pub fn deserialize(text: &str) -> ReadingList {
        let mut list = ReadingList::new();
        if text.len() > MAX_SERIALIZED_BYTES {
            return list;
        }
        let mut lines = text.lines();
        match lines.next() {
            Some("crabby-reading-list v1") => {}
            _ => return list,
        }
        for line in lines {
            if list.items.len() >= MAX_READING_ITEMS {
                break;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() != 7 {
                continue;
            }
            let (Ok(id), Ok(added)) = (fields[0].parse::<u64>(), fields[1].parse::<u64>()) else {
                continue;
            };
            let read_unix = if fields[2] == "-" {
                None
            } else {
                match fields[2].parse::<u64>() {
                    Ok(t) => Some(t),
                    Err(_) => continue,
                }
            };
            let Some(url) = storable_url(&unescape(fields[3]), false) else {
                continue;
            };
            if id == 0 || list.items.iter().any(|i| i.id == id || i.url == url) {
                continue;
            }
            let title = {
                let cleaned =
                    clean_display_text(&unescape(fields[4]), crate::library::MAX_TITLE_CHARS);
                if cleaned.is_empty() {
                    url.clone()
                } else {
                    cleaned
                }
            };
            let tag_text = unescape(fields[5]);
            let tag_refs: Vec<&str> = tag_text.split(',').collect();
            list.next_id = list.next_id.max(id.saturating_add(1));
            list.items.push(ReadingItem {
                id,
                url,
                title,
                tags: clean_tags(&tag_refs),
                note: clean_display_text(&unescape(fields[6]), MAX_NOTE_CHARS),
                added_unix: added,
                read_unix,
            });
        }
        list
    }
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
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

    #[test]
    fn save_dedupes_by_normalized_url_and_refreshes() {
        let mut list = ReadingList::new();
        let id = list
            .save("https://example.com/article", "Article", &["Rust"], "", 100)
            .unwrap();
        list.mark_read(id, 200);
        let again = list
            .save(
                "https://EXAMPLE.com/article",
                "Article v2",
                &["web"],
                "read later",
                300,
            )
            .unwrap();
        assert_eq!(id, again);
        assert_eq!(list.len(), 1);
        let item = &list.items()[0];
        assert_eq!(item.title, "Article v2");
        assert_eq!(item.tags, vec!["web"]);
        assert_eq!(item.added_unix, 100);
        assert!(item.is_unread(), "re-saving marks unread again");
        assert!(list.contains_url("https://example.com/article"));
    }

    #[test]
    fn hostile_urls_are_refused() {
        let mut list = ReadingList::new();
        assert!(list.save("javascript:alert(1)", "x", &[], "", 1).is_none());
        assert!(list.save("data:text/html,hi", "x", &[], "", 1).is_none());
        assert!(list.save("", "x", &[], "", 1).is_none());
        assert!(list.is_empty());
    }

    #[test]
    fn read_state_tags_search_and_clear() {
        let mut list = ReadingList::new();
        let a = list
            .save("https://a.example/1", "Alpha post", &["rust", "web"], "", 1)
            .unwrap();
        let _b = list
            .save(
                "https://b.example/2",
                "Beta notes",
                &["web"],
                "about alpha",
                2,
            )
            .unwrap();
        assert_eq!(list.unread_count(), 2);
        assert!(list.mark_read(a, 10));
        assert_eq!(list.unread_count(), 1);
        assert_eq!(
            list.tag_counts(),
            vec![("rust".to_string(), 1), ("web".to_string(), 2)]
        );
        assert_eq!(list.search("ALPHA").len(), 2);
        assert_eq!(list.search("rust").len(), 1);
        assert_eq!(list.search("").len(), 2);
        assert_eq!(list.clear_read(), 1);
        assert_eq!(list.len(), 1);
        assert!(list.mark_unread(list.items()[0].id));
        assert!(!list.remove(9999));
    }

    #[test]
    fn serialize_round_trip_with_escapes() {
        let mut list = ReadingList::new();
        let id = list
            .save(
                "https://example.com/a?x=1",
                "Title\twith\\escapes",
                &["One", "two"],
                "note line",
                42,
            )
            .unwrap();
        list.mark_read(id, 99);
        let text = list.serialize();
        let back = ReadingList::deserialize(&text);
        assert_eq!(back.len(), 1);
        let item = &back.items()[0];
        assert_eq!(item.url, "https://example.com/a?x=1");
        assert_eq!(item.tags, vec!["one", "two"]);
        assert_eq!(item.read_unix, Some(99));
        assert_eq!(item.added_unix, 42);
        // New saves after load do not collide with loaded ids.
        let mut back = back;
        let new_id = back
            .save("https://example.com/b", "B", &[], "", 100)
            .unwrap();
        assert_ne!(new_id, id);
    }

    #[test]
    fn deserialize_drops_hostile_lines() {
        let text = "crabby-reading-list v1\n\
            1\t10\t-\thttps://ok.example/\tOK\t\t\n\
            2\t10\t-\tjavascript:alert(1)\tBad\t\t\n\
            1\t10\t-\thttps://dup.example/\tDup id\t\t\n\
            nope\n\
            3\tbad\t-\thttps://x.example/\tBad num\t\t\n";
        let list = ReadingList::deserialize(text);
        assert_eq!(list.len(), 1);
        assert_eq!(list.items()[0].title, "OK");
        assert!(ReadingList::deserialize("garbage").is_empty());
        assert!(ReadingList::deserialize("").is_empty());
    }

    #[test]
    fn host_extraction() {
        let mut list = ReadingList::new();
        list.save("https://sub.example.com:8443/path", "T", &[], "", 1)
            .unwrap();
        assert_eq!(list.items()[0].host(), "sub.example.com");
    }
}
