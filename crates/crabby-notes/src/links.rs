//! Wiki-style links between notes: `[[Title]]`, `[[Title|alias]]`,
//! and `[[Title#Heading]]`, with backlinks, unresolved-link and
//! orphan reporting, and related-note ranking (shared tags +
//! link neighbourhood).
//!
//! Honest scope: resolution is exact-title, case-insensitive,
//! against live (non-trashed) notes. Duplicate titles are
//! reported as ambiguous instead of silently picking one. Links
//! inside fenced code blocks and inline code spans are not links.
//! Nothing here rewrites note bodies: renaming a note does not yet
//! rewrite inbound `[[...]]` text (the unresolved report is how
//! that breakage surfaces until rename-rewrite lands).

use crate::model::{Id, Note, Store};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WikiLink {
    /// Target title as written (trimmed).
    pub target: String,
    pub alias: Option<String>,
    pub heading: Option<String>,
    /// Byte offset of `[[` in the body.
    pub offset: usize,
}

impl WikiLink {
    pub fn display_text(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.target)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolution {
    Resolved(Id),
    Unresolved,
    /// More than one live note carries this title.
    Ambiguous(Vec<Id>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedLink {
    pub link: WikiLink,
    pub resolution: Resolution,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backlink {
    pub from_id: Id,
    pub from_title: String,
    /// How many times the source note links here.
    pub mentions: usize,
    pub archived: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedNote {
    pub id: Id,
    pub title: String,
    pub score: i64,
    pub shared_tags: Vec<String>,
    pub links_here: bool,
    pub linked_from_here: bool,
}

/// Parse wiki links out of a markdown body, skipping fenced code
/// blocks and inline code spans. Unterminated `[[` is plain text.
pub fn parse_wiki_links(body: &str) -> Vec<WikiLink> {
    let mut out = Vec::new();
    let mut in_fence = false;
    let mut line_start = 0usize;
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            line_start += line.len();
            continue;
        }
        if !in_fence {
            parse_line(line, line_start, &mut out);
        }
        line_start += line.len();
    }
    out
}

fn parse_line(line: &str, base: usize, out: &mut Vec<WikiLink>) {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_code = false;
    while i + 1 < bytes.len() {
        if bytes[i] == b'`' {
            in_code = !in_code;
            i += 1;
            continue;
        }
        if !in_code && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            if let Some(end_rel) = line[i + 2..].find("]]") {
                let inner = &line[i + 2..i + 2 + end_rel];
                if !inner.contains('[') && !inner.trim().is_empty() {
                    let (target_part, alias) = match inner.split_once('|') {
                        Some((t, a)) => (t, Some(a.trim().to_string())),
                        None => (inner, None),
                    };
                    let (target, heading) = match target_part.split_once('#') {
                        Some((t, h)) => (t.trim().to_string(), Some(h.trim().to_string())),
                        None => (target_part.trim().to_string(), None),
                    };
                    if !target.is_empty() {
                        out.push(WikiLink {
                            target,
                            alias: alias.filter(|a| !a.is_empty()),
                            heading: heading.filter(|h| !h.is_empty()),
                            offset: base + i,
                        });
                    }
                    i += 2 + end_rel + 2;
                    continue;
                }
            }
        }
        i += 1;
    }
}

fn title_key(title: &str) -> String {
    title.trim().to_lowercase()
}

/// Live notes (not trashed) carrying `title`, exact match,
/// case-insensitive. Archived notes still resolve (they exist;
/// the UI can badge them), trashed notes do not.
pub fn resolve_title(store: &Store, title: &str) -> Resolution {
    let key = title_key(title);
    let ids: Vec<Id> = store
        .notes
        .iter()
        .filter(|n| !n.trashed && title_key(n.display_title()) == key)
        .map(|n| n.id)
        .collect();
    match ids.len() {
        0 => Resolution::Unresolved,
        1 => Resolution::Resolved(ids[0]),
        _ => Resolution::Ambiguous(ids),
    }
}

/// Outgoing links of one note, resolved against the store.
pub fn outgoing_links(store: &Store, note_id: Id) -> Vec<ResolvedLink> {
    let Some(note) = store.note(note_id) else {
        return Vec::new();
    };
    parse_wiki_links(&note.body)
        .into_iter()
        .map(|link| {
            let resolution = resolve_title(store, &link.target);
            ResolvedLink { link, resolution }
        })
        .collect()
}

/// Notes that link to `note_id` (by resolved title), newest
/// updated first. Self-links are excluded.
pub fn backlinks(store: &Store, note_id: Id) -> Vec<Backlink> {
    let Some(target) = store.note(note_id) else {
        return Vec::new();
    };
    let key = title_key(target.display_title());
    // Only count mentions when this note is the unique resolution;
    // an ambiguous title cannot honestly attribute backlinks.
    if !matches!(resolve_title(store, &key), Resolution::Resolved(id) if id == note_id) {
        return Vec::new();
    }
    let mut out: Vec<(i64, Backlink)> = Vec::new();
    for note in &store.notes {
        if note.id == note_id || note.trashed {
            continue;
        }
        let mentions = parse_wiki_links(&note.body)
            .iter()
            .filter(|l| title_key(&l.target) == key)
            .count();
        if mentions > 0 {
            out.push((
                note.updated_at,
                Backlink {
                    from_id: note.id,
                    from_title: note.display_title().to_string(),
                    mentions,
                    archived: note.archived,
                },
            ));
        }
    }
    out.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.from_title.cmp(&b.1.from_title))
    });
    out.into_iter().map(|(_, b)| b).collect()
}

/// Every unresolved or ambiguous link target in live notes, with
/// the notes that mention it. This is the broken-link report.
pub fn broken_links(store: &Store) -> Vec<(String, Resolution, Vec<Id>)> {
    let mut by_target: BTreeMap<String, (String, Vec<Id>)> = BTreeMap::new();
    for note in store.notes.iter().filter(|n| !n.trashed) {
        for link in parse_wiki_links(&note.body) {
            let key = title_key(&link.target);
            let entry = by_target
                .entry(key)
                .or_insert_with(|| (link.target.clone(), Vec::new()));
            if !entry.1.contains(&note.id) {
                entry.1.push(note.id);
            }
        }
    }
    by_target
        .into_iter()
        .filter_map(|(_, (target, from))| match resolve_title(store, &target) {
            Resolution::Resolved(_) => None,
            other => Some((target, other, from)),
        })
        .collect()
}

/// Live, unarchived notes with no resolved link in or out.
pub fn orphan_notes(store: &Store) -> Vec<Id> {
    let mut linked: Vec<Id> = Vec::new();
    for note in store.notes.iter().filter(|n| !n.trashed) {
        let outs = outgoing_links(store, note.id);
        if outs
            .iter()
            .any(|l| matches!(l.resolution, Resolution::Resolved(_)))
        {
            linked.push(note.id);
            for l in &outs {
                if let Resolution::Resolved(id) = l.resolution {
                    linked.push(id);
                }
            }
        }
    }
    store
        .notes
        .iter()
        .filter(|n| !n.trashed && !n.archived && !linked.contains(&n.id))
        .map(|n| n.id)
        .collect()
}

/// Tag co-occurrence: tags that appear alongside `tag` on live
/// notes, most frequent first. Powers "related tags" chips.
pub fn cooccurring_tags(store: &Store, tag: &str) -> Vec<(String, usize)> {
    let tag = crate::model::normalize_tag(tag);
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for note in store.notes.iter().filter(|n| !n.trashed && !n.archived) {
        if note.tags.contains(&tag) {
            for t in &note.tags {
                if *t != tag {
                    *counts.entry(t.clone()).or_default() += 1;
                }
            }
        }
    }
    let mut out: Vec<(String, usize)> = counts.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out
}

/// Related notes for the editor footer: shared tags weigh 2 each,
/// a link in either direction weighs 5, same notebook weighs 1.
/// Trashed/archived notes are excluded; ties break by recency.
pub fn related_notes(store: &Store, note_id: Id, limit: usize) -> Vec<RelatedNote> {
    let Some(me) = store.note(note_id) else {
        return Vec::new();
    };
    let my_out: Vec<Id> = outgoing_links(store, note_id)
        .into_iter()
        .filter_map(|l| match l.resolution {
            Resolution::Resolved(id) => Some(id),
            _ => None,
        })
        .collect();
    let linking_here: Vec<Id> = backlinks(store, note_id)
        .into_iter()
        .map(|b| b.from_id)
        .collect();
    let mut scored: Vec<(i64, i64, RelatedNote)> = Vec::new();
    for note in &store.notes {
        if note.id == note_id || note.trashed || note.archived {
            continue;
        }
        let shared: Vec<String> = note
            .tags
            .iter()
            .filter(|t| me.tags.contains(t))
            .cloned()
            .collect();
        let links_here = linking_here.contains(&note.id);
        let linked_from_here = my_out.contains(&note.id);
        let mut score = shared.len() as i64 * 2;
        if links_here || linked_from_here {
            score += 5;
        }
        if me.notebook_id.is_some() && me.notebook_id == note.notebook_id {
            score += 1;
        }
        if score > 0 {
            scored.push((
                score,
                note.updated_at,
                RelatedNote {
                    id: note.id,
                    title: note.display_title().to_string(),
                    score,
                    shared_tags: shared,
                    links_here,
                    linked_from_here,
                },
            ));
        }
    }
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.title.cmp(&b.2.title))
    });
    scored.into_iter().take(limit).map(|(_, _, r)| r).collect()
}

/// One-line link summary for a note, e.g.
/// `Links to 2 notes · linked from 1 · 1 broken`.
pub fn link_summary(store: &Store, note_id: Id) -> String {
    let outs = outgoing_links(store, note_id);
    let resolved = outs
        .iter()
        .filter(|l| matches!(l.resolution, Resolution::Resolved(_)))
        .count();
    let broken = outs.len() - resolved;
    let backs = backlinks(store, note_id).len();
    let mut parts = vec![format!(
        "Links to {resolved} note{}",
        if resolved == 1 { "" } else { "s" }
    )];
    parts.push(format!("linked from {backs}"));
    if broken > 0 {
        parts.push(format!("{broken} broken"));
    }
    parts.join(" · ")
}

/// Convenience for the GUI: does this note participate in the
/// link graph at all?
pub fn has_links(store: &Store, note: &Note) -> bool {
    !parse_wiki_links(&note.body).is_empty() || !backlinks(store, note.id).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded() -> (Store, Id, Id, Id) {
        let mut s = Store::new();
        let nb = s.create_notebook("Personal", 0xf06423);
        let alpha = s.create_note(
            "Alpha",
            "See [[Beta]] and [[Beta|the beta note]] plus [[Missing Note]].\n\n```\n[[Not A Link]]\n```\nInline `[[Also Not]]` code.\n",
            Some(nb),
            300,
        );
        let beta = s.create_note("Beta", "Back to [[alpha#Details]].", Some(nb), 200);
        let gamma = s.create_note("Gamma", "No links here.", None, 100);
        s.add_tag(alpha, "demo", 300);
        s.add_tag(beta, "demo", 200);
        s.add_tag(beta, "release", 200);
        s.add_tag(gamma, "demo", 100);
        (s, alpha, beta, gamma)
    }

    #[test]
    fn parses_alias_heading_and_skips_code() {
        let links = parse_wiki_links("[[Beta]] [[Beta|alias]] [[Beta#Head]] [[ ]] [[open");
        assert_eq!(links.len(), 3);
        assert_eq!(links[1].display_text(), "alias");
        assert_eq!(links[2].heading.as_deref(), Some("Head"));
        let (s, alpha, _, _) = seeded();
        let outs = outgoing_links(&s, alpha);
        assert_eq!(outs.len(), 3, "fenced/inline code links excluded");
        assert_eq!(
            outs.iter()
                .filter(|l| matches!(l.resolution, Resolution::Resolved(_)))
                .count(),
            2
        );
    }

    #[test]
    fn backlinks_broken_and_orphans() {
        let (s, alpha, beta, gamma) = seeded();
        let backs = backlinks(&s, beta);
        assert_eq!(backs.len(), 1);
        assert_eq!(backs[0].from_id, alpha);
        assert_eq!(backs[0].mentions, 2);
        assert_eq!(backlinks(&s, alpha)[0].from_id, beta);
        let broken = broken_links(&s);
        assert_eq!(broken.len(), 1);
        assert_eq!(broken[0].0, "Missing Note");
        assert_eq!(orphan_notes(&s), vec![gamma]);
        assert_eq!(
            link_summary(&s, alpha),
            "Links to 2 notes · linked from 1 · 1 broken"
        );
    }

    #[test]
    fn ambiguous_and_trashed_titles_do_not_resolve() {
        let (mut s, _, beta, _) = seeded();
        let dupe = s.create_note("beta", "duplicate title", None, 400);
        assert!(matches!(
            resolve_title(&s, "Beta"),
            Resolution::Ambiguous(ids) if ids.len() == 2
        ));
        assert!(backlinks(&s, beta).is_empty(), "ambiguous: no attribution");
        s.trash(dupe, 500);
        assert_eq!(resolve_title(&s, "Beta"), Resolution::Resolved(beta));
        s.trash(beta, 600);
        assert_eq!(resolve_title(&s, "Beta"), Resolution::Unresolved);
    }

    #[test]
    fn related_and_cooccurring_tags() {
        let (s, alpha, beta, gamma) = seeded();
        let related = related_notes(&s, alpha, 10);
        assert_eq!(related[0].id, beta, "link + shared tag + notebook wins");
        assert!(related[0].links_here && related[0].linked_from_here);
        assert_eq!(related[0].shared_tags, vec!["demo".to_string()]);
        assert_eq!(related[1].id, gamma);
        assert_eq!(
            cooccurring_tags(&s, "#Demo"),
            vec![("release".to_string(), 1)]
        );
    }
}
