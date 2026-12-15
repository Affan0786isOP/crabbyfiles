//! Full-text search over the note store.
//!
//! An inverted index maps each token to per-note field counts
//! (title / tags / body). Queries are whitespace-separated terms
//! combined with AND; a term matches a token exactly or as a
//! prefix (`mark` finds `markdown`), and `#tag` terms restrict to
//! a tag. Ranking weights title hits highest, then tags, then
//! body, with pinned and recently-updated notes breaking ties.
//! Trashed notes are never indexed; archived notes are indexed
//! but flagged so the UI can show them separately.

use std::collections::HashMap;

use crate::markdown;
use crate::model::{Id, Note, Store};

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub note_id: Id,
    pub score: f64,
    pub archived: bool,
    /// Body excerpt centred on the first matching term.
    pub snippet: String,
}

#[derive(Default)]
struct FieldCounts {
    title: u32,
    tags: u32,
    body: u32,
}

#[derive(Default)]
pub struct SearchIndex {
    postings: HashMap<String, HashMap<Id, FieldCounts>>,
    /// Note metadata needed for ranking/snippets without borrowing
    /// the store during a query.
    meta: HashMap<Id, Meta>,
}

#[derive(Clone)]
struct Meta {
    pinned: bool,
    archived: bool,
    updated_at: i64,
    body_plain: String,
    tags: Vec<String>,
}

/// Lowercase alphanumeric tokens (Unicode-aware); `#tag` in body
/// text tokenises to `tag`.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            cur.extend(ch.to_lowercase());
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

impl SearchIndex {
    pub fn build(store: &Store) -> Self {
        let mut index = Self::default();
        for note in &store.notes {
            index.upsert(note);
        }
        index
    }

    /// Insert or replace one note (trashed notes are removed).
    pub fn upsert(&mut self, note: &Note) {
        self.remove(note.id);
        if note.trashed {
            return;
        }
        let body_plain = markdown::plain_text(&note.body);
        for token in tokenize(&note.title) {
            self.postings
                .entry(token)
                .or_default()
                .entry(note.id)
                .or_default()
                .title += 1;
        }
        for tag in &note.tags {
            for token in tokenize(tag) {
                self.postings
                    .entry(token)
                    .or_default()
                    .entry(note.id)
                    .or_default()
                    .tags += 1;
            }
        }
        for token in tokenize(&body_plain) {
            self.postings
                .entry(token)
                .or_default()
                .entry(note.id)
                .or_default()
                .body += 1;
        }
        self.meta.insert(
            note.id,
            Meta {
                pinned: note.pinned,
                archived: note.archived,
                updated_at: note.updated_at,
                body_plain,
                tags: note.tags.clone(),
            },
        );
    }

    pub fn remove(&mut self, note_id: Id) {
        if self.meta.remove(&note_id).is_none() {
            return;
        }
        self.postings.retain(|_, notes| {
            notes.remove(&note_id);
            !notes.is_empty()
        });
    }

    pub fn len(&self) -> usize {
        self.meta.len()
    }

    pub fn is_empty(&self) -> bool {
        self.meta.is_empty()
    }

    /// Run a query. Empty query returns no hits (the UI shows the
    /// current view instead). Results are best-first.
    pub fn search(&self, query: &str) -> Vec<Hit> {
        let mut tag_filters: Vec<String> = Vec::new();
        let mut terms: Vec<String> = Vec::new();
        for raw in query.split_whitespace() {
            if let Some(tag) = raw.strip_prefix('#') {
                let tag = crate::model::normalize_tag(tag);
                if !tag.is_empty() {
                    tag_filters.push(tag);
                }
            } else {
                terms.extend(tokenize(raw));
            }
        }
        if terms.is_empty() && tag_filters.is_empty() {
            return Vec::new();
        }

        // Score every candidate, requiring all terms to match (AND).
        let mut scores: HashMap<Id, f64> = HashMap::new();
        let mut matched_terms: HashMap<Id, usize> = HashMap::new();
        for term in &terms {
            let mut per_note: HashMap<Id, f64> = HashMap::new();
            for (token, notes) in &self.postings {
                let exact = token == term;
                if !exact && !token.starts_with(term.as_str()) {
                    continue;
                }
                // Prefix matches count for less than exact ones.
                let factor = if exact { 1.0 } else { 0.5 };
                for (id, counts) in notes {
                    let field_score = counts.title as f64 * 5.0
                        + counts.tags as f64 * 4.0
                        + (counts.body as f64).min(8.0);
                    *per_note.entry(*id).or_default() += field_score * factor;
                }
            }
            for (id, score) in per_note {
                *scores.entry(id).or_default() += score;
                *matched_terms.entry(id).or_default() += 1;
            }
        }

        let candidates: Vec<Id> = if terms.is_empty() {
            self.meta.keys().copied().collect()
        } else {
            matched_terms
                .iter()
                .filter(|(_, n)| **n == terms.len())
                .map(|(id, _)| *id)
                .collect()
        };

        let mut hits: Vec<Hit> = candidates
            .into_iter()
            .filter_map(|id| {
                let meta = self.meta.get(&id)?;
                if !tag_filters.iter().all(|t| meta.tags.contains(t)) {
                    return None;
                }
                let mut score = scores.get(&id).copied().unwrap_or(1.0);
                if meta.pinned {
                    score += 2.0;
                }
                Some(Hit {
                    note_id: id,
                    score,
                    archived: meta.archived,
                    snippet: snippet(&meta.body_plain, &terms),
                })
            })
            .collect();

        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(
                    self.meta[&b.note_id]
                        .updated_at
                        .cmp(&self.meta[&a.note_id].updated_at),
                )
        });
        hits
    }
}

/// Excerpt of `body` around the first term occurrence.
fn snippet(body: &str, terms: &[String]) -> String {
    let flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return String::new();
    }
    let lower = flat.to_lowercase();
    let mut start = 0usize;
    for term in terms {
        if let Some(pos) = lower.find(term.as_str()) {
            start = pos.saturating_sub(40);
            break;
        }
    }
    // Snap to char boundaries.
    while start > 0 && !flat.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (start + 140).min(flat.len());
    while end < flat.len() && !flat.is_char_boundary(end) {
        end += 1;
    }
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(flat[start..end].trim());
    if end < flat.len() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Store;

    fn seeded() -> (Store, Id, Id, Id) {
        let mut s = Store::new();
        let a = s.create_note(
            "Markdown guide",
            "Notes are markdown. Markdown is plain text.",
            None,
            100,
        );
        let b = s.create_note("Shopping", "Buy markdown-shaped cookies", None, 200);
        let c = s.create_note("Other", "Nothing relevant", None, 300);
        s.add_tag(a, "docs", 100);
        s.add_tag(b, "home", 200);
        (s, a, b, c)
    }

    #[test]
    fn title_beats_body_and_prefix_matches() {
        let (s, a, b, _) = seeded();
        let index = SearchIndex::build(&s);
        let hits = index.search("markdown");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].note_id, a, "title hit ranks first");
        assert_eq!(hits[1].note_id, b);
        assert!(hits[0].snippet.to_lowercase().contains("markdown"));
        // Prefix search.
        assert_eq!(index.search("mark")[0].note_id, a);
    }

    #[test]
    fn and_semantics_and_tag_filter() {
        let (s, a, _, _) = seeded();
        let index = SearchIndex::build(&s);
        assert_eq!(index.search("markdown plain").len(), 1);
        assert!(index.search("markdown zzz").is_empty());
        let tagged = index.search("#docs markdown");
        assert_eq!(tagged.len(), 1);
        assert_eq!(tagged[0].note_id, a);
        assert_eq!(index.search("#home").len(), 1);
        assert!(index.search("").is_empty());
        assert!(index.search("   ").is_empty());
    }

    #[test]
    fn trash_excluded_archive_flagged_and_upsert() {
        let (mut s, a, b, c) = seeded();
        s.trash(b, 400);
        s.set_archived(c, true, 400);
        s.set_body(c, "markdown in the archive", 400);
        let mut index = SearchIndex::build(&s);
        let hits = index.search("markdown");
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().any(|h| h.note_id == c && h.archived));
        assert!(!hits.iter().any(|h| h.note_id == b));

        // Upsert picks up edits; remove drops the note.
        s.set_title(a, "Renamed", 500);
        s.set_body(a, "no keyword here", 500);
        index.upsert(s.note(a).unwrap());
        assert!(!index.search("markdown").iter().any(|h| h.note_id == a));
        index.remove(c);
        assert!(index.search("markdown").is_empty());
    }

    #[test]
    fn tokenize_handles_punctuation_and_unicode() {
        assert_eq!(
            tokenize("Hello, #Deep-Work! Café"),
            vec!["hello", "deep", "work", "café"]
        );
    }
}
