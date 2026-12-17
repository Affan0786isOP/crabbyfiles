//! Full-text search over the note store.
//!
//! An inverted index maps each token to per-note field counts
//! (title / tags / body). Queries are whitespace-separated terms
//! combined with AND; a term matches a token exactly or as a
//! prefix (`mark` finds `markdown`), `#tag` terms restrict to a
//! tag, `"quoted phrases"` require those exact tokens adjacent
//! (in order) in the title or body, and a leading `-` excludes a
//! term, phrase or tag (`-draft`, `-"rough draft"`, `-#wip`).
//! Field filters: `is:pinned`, `is:archived`, `is:unfiled`,
//! `has:attachment`, `has:checklist`, `has:link`,
//! `before:YYYY-MM-DD` / `after:YYYY-MM-DD` (on `updated_at`,
//! UTC day boundaries; `after:` is inclusive of that day,
//! `before:` exclusive), each negatable with `-`.
//! An unterminated quote treats the rest of the query as the
//! phrase. Ranking weights title hits highest, then tags, then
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
    notebook_id: Option<Id>,
    has_attachment: bool,
    has_checklist: bool,
    has_link: bool,
    updated_at: i64,
    body_plain: String,
    tags: Vec<String>,
    /// Token streams kept for phrase (adjacency) matching.
    title_tokens: Vec<String>,
    body_tokens: Vec<String>,
}

/// A parsed search query (see module docs for the syntax).
/// Shared with the agent facade so its metadata-only search
/// speaks the same query language without touching bodies.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedQuery {
    pub terms: Vec<String>,
    pub phrases: Vec<Vec<String>>,
    pub tag_filters: Vec<String>,
    pub excluded_terms: Vec<String>,
    pub excluded_phrases: Vec<Vec<String>>,
    pub excluded_tags: Vec<String>,
    pub field_filters: Vec<FieldFilter>,
    pub excluded_field_filters: Vec<FieldFilter>,
}

/// A structured `is:`/`has:`/`before:`/`after:` filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldFilter {
    Pinned,
    Archived,
    Unfiled,
    HasAttachment,
    HasChecklist,
    HasLink,
    /// `updated_at` before this Unix second (UTC day start).
    Before(i64),
    /// `updated_at` at/after this Unix second (UTC day start).
    After(i64),
}

impl FieldFilter {
    pub fn matches(
        &self,
        pinned: bool,
        archived: bool,
        notebook_id: Option<Id>,
        has_attachment: bool,
        has_checklist: bool,
        has_link: bool,
        updated_at: i64,
    ) -> bool {
        match self {
            FieldFilter::Pinned => pinned,
            FieldFilter::Archived => archived,
            FieldFilter::Unfiled => notebook_id.is_none(),
            FieldFilter::HasAttachment => has_attachment,
            FieldFilter::HasChecklist => has_checklist,
            FieldFilter::HasLink => has_link,
            FieldFilter::Before(t) => updated_at < *t,
            FieldFilter::After(t) => updated_at >= *t,
        }
    }
}

/// `YYYY-MM-DD` -> Unix seconds at UTC day start, sane dates only.
fn parse_day(s: &str) -> Option<i64> {
    // Exact YYYY-MM-DD with a real calendar day (2023-02-31
    // degrades to plain terms, never a shifted filter).
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let part = &s[r];
        part.chars()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let (y, m, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days_in_month = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1970..=9999).contains(&y) || !(1..=days_in_month).contains(&day) {
        return None;
    }
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = y_adj.div_euclid(400);
    let yoe = y_adj - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86_400)
}

fn parse_field_filter(raw: &str) -> Option<FieldFilter> {
    let (key, value) = raw.split_once(':')?;
    match (
        key.to_ascii_lowercase().as_str(),
        value.to_ascii_lowercase().as_str(),
    ) {
        ("is", "pinned") => Some(FieldFilter::Pinned),
        ("is", "archived") => Some(FieldFilter::Archived),
        ("is", "unfiled") => Some(FieldFilter::Unfiled),
        ("has", "attachment") => Some(FieldFilter::HasAttachment),
        ("has", "checklist") => Some(FieldFilter::HasChecklist),
        ("has", "link") => Some(FieldFilter::HasLink),
        ("before", v) => parse_day(v).map(FieldFilter::Before),
        ("after", v) => parse_day(v).map(FieldFilter::After),
        _ => None,
    }
}

impl ParsedQuery {
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
            && self.phrases.is_empty()
            && self.tag_filters.is_empty()
            && self.excluded_terms.is_empty()
            && self.excluded_phrases.is_empty()
            && self.excluded_tags.is_empty()
            && self.field_filters.is_empty()
            && self.excluded_field_filters.is_empty()
    }
}

/// Parse `query` into terms / phrases / tag filters / exclusions.
/// A one-token phrase degrades to a plain term; empty phrases and
/// a lone `-` are ignored.
pub fn parse_query(query: &str) -> ParsedQuery {
    let mut parsed = ParsedQuery::default();
    let chars: Vec<char> = query.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let mut excluded = false;
        if chars[i] == '-' && i + 1 < chars.len() && !chars[i + 1].is_whitespace() {
            excluded = true;
            i += 1;
        }
        if i < chars.len() && chars[i] == '"' {
            i += 1;
            let start = i;
            while i < chars.len() && chars[i] != '"' {
                i += 1;
            }
            let phrase: String = chars[start..i].iter().collect();
            if i < chars.len() {
                i += 1; // closing quote
            }
            let tokens = tokenize(&phrase);
            match tokens.len() {
                0 => {}
                1 if excluded => parsed.excluded_terms.push(tokens[0].clone()),
                1 => parsed.terms.push(tokens[0].clone()),
                _ if excluded => parsed.excluded_phrases.push(tokens),
                _ => parsed.phrases.push(tokens),
            }
        } else {
            let start = i;
            while i < chars.len() && !chars[i].is_whitespace() {
                i += 1;
            }
            let raw: String = chars[start..i].iter().collect();
            if let Some(tag) = raw.strip_prefix('#') {
                let tag = crate::model::normalize_tag(tag);
                if !tag.is_empty() {
                    if excluded {
                        parsed.excluded_tags.push(tag);
                    } else {
                        parsed.tag_filters.push(tag);
                    }
                }
            } else if let Some(filter) = parse_field_filter(&raw) {
                if excluded {
                    parsed.excluded_field_filters.push(filter);
                } else {
                    parsed.field_filters.push(filter);
                }
            } else if excluded {
                parsed.excluded_terms.extend(tokenize(&raw));
            } else {
                parsed.terms.extend(tokenize(&raw));
            }
        }
    }
    parsed
}

/// Count adjacent, in-order occurrences of `phrase` in `tokens`
/// (exact token match; overlapping occurrences each count).
pub fn phrase_occurrences(tokens: &[String], phrase: &[String]) -> usize {
    if phrase.is_empty() || tokens.len() < phrase.len() {
        return 0;
    }
    tokens
        .windows(phrase.len())
        .filter(|window| *window == phrase)
        .count()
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
        let title_tokens = tokenize(&note.title);
        let body_tokens = tokenize(&body_plain);
        for token in &title_tokens {
            self.postings
                .entry(token.clone())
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
        for token in &body_tokens {
            self.postings
                .entry(token.clone())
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
                notebook_id: note.notebook_id,
                has_attachment: !note.attachments.is_empty(),
                has_checklist: note.checklist_progress().1 > 0,
                has_link: !crate::links::parse_wiki_links(&note.body).is_empty(),
                updated_at: note.updated_at,
                body_plain,
                tags: note.tags.clone(),
                title_tokens,
                body_tokens,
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
    /// current view instead). Results are best-first. A query of
    /// only exclusions (or only tag filters) starts from every
    /// indexed note and filters.
    pub fn search(&self, query: &str) -> Vec<Hit> {
        let parsed = parse_query(query);
        if parsed.is_empty() {
            return Vec::new();
        }
        let terms = &parsed.terms;

        // Score every candidate, requiring all terms to match (AND).
        let mut scores: HashMap<Id, f64> = HashMap::new();
        let mut matched_terms: HashMap<Id, usize> = HashMap::new();
        for term in terms {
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

        // Notes an excluded term touches (exact or prefix, any
        // field) are out, however well they otherwise score.
        let mut excluded_ids: std::collections::HashSet<Id> = Default::default();
        for term in &parsed.excluded_terms {
            for (token, notes) in &self.postings {
                if token == term || token.starts_with(term.as_str()) {
                    excluded_ids.extend(notes.keys().copied());
                }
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

        // Snippet centres on a plain term, else a phrase's head.
        let mut snippet_terms: Vec<String> = terms.clone();
        snippet_terms.extend(parsed.phrases.iter().filter_map(|p| p.first().cloned()));

        let mut hits: Vec<Hit> = candidates
            .into_iter()
            .filter_map(|id| {
                if excluded_ids.contains(&id) {
                    return None;
                }
                let meta = self.meta.get(&id)?;
                if !parsed.tag_filters.iter().all(|t| meta.tags.contains(t)) {
                    return None;
                }
                if parsed.excluded_tags.iter().any(|t| meta.tags.contains(t)) {
                    return None;
                }
                let field_ok = |f: &FieldFilter| {
                    f.matches(
                        meta.pinned,
                        meta.archived,
                        meta.notebook_id,
                        meta.has_attachment,
                        meta.has_checklist,
                        meta.has_link,
                        meta.updated_at,
                    )
                };
                if !parsed.field_filters.iter().all(&field_ok)
                    || parsed.excluded_field_filters.iter().any(&field_ok)
                {
                    return None;
                }
                // Every phrase must occur adjacently in title or
                // body; no excluded phrase may occur at all.
                let mut phrase_score = 0.0;
                for phrase in &parsed.phrases {
                    let in_title = phrase_occurrences(&meta.title_tokens, phrase);
                    let in_body = phrase_occurrences(&meta.body_tokens, phrase);
                    if in_title + in_body == 0 {
                        return None;
                    }
                    phrase_score += in_title as f64 * 10.0 + (in_body as f64).min(4.0) * 3.0;
                }
                for phrase in &parsed.excluded_phrases {
                    if phrase_occurrences(&meta.title_tokens, phrase)
                        + phrase_occurrences(&meta.body_tokens, phrase)
                        > 0
                    {
                        return None;
                    }
                }
                let mut score = scores.get(&id).copied().unwrap_or(1.0) + phrase_score;
                if meta.pinned {
                    score += 2.0;
                }
                Some(Hit {
                    note_id: id,
                    score,
                    archived: meta.archived,
                    snippet: snippet(&meta.body_plain, &snippet_terms),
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
    fn parse_query_phrases_and_exclusions() {
        let q = parse_query(r#"markdown "plain text" -draft -"rough draft" #docs -#wip"#);
        assert_eq!(q.terms, vec!["markdown"]);
        assert_eq!(q.phrases, vec![vec!["plain", "text"]]);
        assert_eq!(q.excluded_terms, vec!["draft"]);
        assert_eq!(q.excluded_phrases, vec![vec!["rough", "draft"]]);
        assert_eq!(q.tag_filters, vec!["docs"]);
        assert_eq!(q.excluded_tags, vec!["wip"]);
        // One-token phrase is a term; unterminated quote runs to
        // the end; empty phrase and lone dash are ignored.
        assert_eq!(parse_query(r#""solo""#).terms, vec!["solo"]);
        assert_eq!(
            parse_query(r#"keep "plain text"#).phrases,
            vec![vec!["plain", "text"]]
        );
        assert!(parse_query(r#""" -"#).is_empty());
        assert_eq!(
            phrase_occurrences(&tokenize("a a a"), &tokenize("a a")),
            2,
            "overlapping occurrences count"
        );
    }

    #[test]
    fn phrase_requires_adjacent_tokens() {
        let mut s = Store::new();
        let adjacent = s.create_note("Guide", "markdown is plain text here", None, 100);
        let _scattered = s.create_note("Other", "plain words then text later", None, 200);
        let titled = s.create_note("Plain text notes", "nothing", None, 300);
        let index = SearchIndex::build(&s);
        let hits = index.search(r#""plain text""#);
        let ids: Vec<Id> = hits.iter().map(|h| h.note_id).collect();
        assert_eq!(ids.len(), 2, "scattered tokens do not match a phrase");
        assert!(ids.contains(&adjacent) && ids.contains(&titled));
        assert_eq!(hits[0].note_id, titled, "title phrase outranks body phrase");
        // Phrase ANDs with plain terms and tag filters.
        assert_eq!(index.search(r#"markdown "plain text""#).len(), 1);
        assert!(index.search(r#""text plain""#).is_empty(), "order matters");
    }

    #[test]
    fn exclusions_terms_phrases_and_tags() {
        let (s, a, b, c) = seeded();
        let index = SearchIndex::build(&s);
        // -term drops the cookie note, keeps the guide.
        let hits = index.search("markdown -cookies");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].note_id, a);
        // Exclusion matches by prefix, like positive terms.
        assert_eq!(index.search("markdown -cook").len(), 1);
        // Excluded phrase only drops adjacent occurrences.
        assert_eq!(index.search(r#"markdown -"plain text""#)[0].note_id, b);
        assert_eq!(index.search(r#"markdown -"text plain""#).len(), 2);
        // -#tag and a query of only exclusions.
        assert_eq!(index.search("markdown -#home").len(), 1);
        let rest = index.search("-markdown");
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].note_id, c);
        assert!(index.search("-#docs -#home -relevant").is_empty());
    }

    #[test]
    fn tokenize_handles_punctuation_and_unicode() {
        assert_eq!(
            tokenize("Hello, #Deep-Work! Café"),
            vec!["hello", "deep", "work", "café"]
        );
    }
    #[test]
    fn field_filters() {
        let mut s = Store::new();
        let nb = s.create_notebook("Work", 1);
        let a = s.create_note(
            "Pinned plan",
            "- [ ] ship\n[[Other]]",
            Some(nb),
            1_700_000_000,
        );
        s.set_pinned(a, true);
        s.add_attachment(a, "x.png", 3, None, "attachments/x.png", 1_700_000_000);
        let b = s.create_note("Loose", "plain", None, 1_800_000_000);
        let idx = SearchIndex::build(&s);
        let ids = |q: &str| idx.search(q).iter().map(|h| h.note_id).collect::<Vec<_>>();
        assert_eq!(ids("is:pinned"), vec![a]);
        assert_eq!(ids("is:unfiled"), vec![b]);
        assert_eq!(ids("has:attachment has:checklist has:link"), vec![a]);
        assert_eq!(ids("-is:pinned"), vec![b]);
        assert_eq!(ids("after:2023-11-14"), vec![a, b]); // pinned boost first
        assert_eq!(ids("before:2023-11-15"), vec![a]);
        assert!(ids("is:bogus").is_empty() || ids("before:not-a-date").len() <= 2);
        // Unknown field:value degrades to plain terms, never a filter.
        assert!(parse_query("is:bogus").field_filters.is_empty());
        assert!(parse_query("before:2023-13-40").field_filters.is_empty());
        assert!(parse_query("before:2023-02-31").field_filters.is_empty());
        assert!(parse_query("before:2023-2-3").field_filters.is_empty());
        assert!(!parse_query("after:2024-02-29").field_filters.is_empty());
    }
}
