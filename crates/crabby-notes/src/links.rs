//! Wiki-style links between notes: `[[Title]]`, `[[Title|alias]]`,
//! and `[[Title#Heading]]`, with backlinks, unresolved-link and
//! orphan reporting, and related-note ranking (shared tags +
//! link neighbourhood).
//!
//! Honest scope: resolution is exact-title, case-insensitive,
//! against live (non-trashed) notes. Duplicate titles are
//! reported as ambiguous instead of silently picking one. Links
//! inside fenced code blocks and inline code spans are not links.
//! Renaming a note rewrites inbound `[[...]]` targets in live
//! (including archived) notes via [`rename_note`], and restoring
//! a revision whose title differs from the current one does the
//! same via [`restore_revision_rewriting_links`] (the GUI History
//! panel and the agent facade share that one path); the rewrite
//! is skipped, and reported, when the old title is ambiguous or
//! the new title cannot be written as a link target, and trashed
//! notes are left untouched (their links do not resolve).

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
    /// Byte length of the whole `[[...]]` span in the body.
    pub len: usize,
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
    // `]]` positions indexed once: rescanning to end-of-line
    // for every `[[` is quadratic on a hostile line of openers
    // with no closer.
    let closers: Vec<usize> = (0..bytes.len().saturating_sub(1))
        .filter(|&j| bytes[j] == b']' && bytes[j + 1] == b']')
        .collect();
    let mut i = 0;
    let mut in_code = false;
    while i + 1 < bytes.len() {
        if bytes[i] == b'`' {
            in_code = !in_code;
            i += 1;
            continue;
        }
        if !in_code && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let closer = closers
                .get(closers.partition_point(|&p| p < i + 2))
                .map(|&p| p - (i + 2));
            if let Some(end_rel) = closer {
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
                            len: end_rel + 4,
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

/// Why a rename did not rewrite inbound links. The title change
/// itself still happens; only the link maintenance is skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenameSkip {
    /// Another live note shares the old title, so inbound links
    /// cannot honestly be attributed to the renamed note.
    AmbiguousOldTitle,
    /// The new title is empty (displayed as "Untitled note"),
    /// which no `[[...]]` target can name.
    EmptyNewTitle,
    /// The new title contains `[`, `]`, `|`, `#` or a control
    /// character, so it cannot be written as a link target.
    UnsafeNewTitle,
    /// The note itself is in Trash, where its links do not
    /// resolve; a revision restore still restores its content,
    /// but inbound links are left as written (agent restore
    /// refuses trashed notes outright, so this is GUI-only).
    TrashedNote,
}

impl RenameSkip {
    pub fn describe(&self) -> &'static str {
        match self {
            RenameSkip::AmbiguousOldTitle => {
                "another note shares the old title, so inbound links were left as written"
            }
            RenameSkip::EmptyNewTitle => "the new title is empty, so inbound links were left as written",
            RenameSkip::UnsafeNewTitle => {
                "the new title cannot be written as a [[link]] target, so inbound links were left as written"
            }
            RenameSkip::TrashedNote => {
                "the note is in Trash, so inbound links were left as written"
            }
        }
    }
}

/// Outcome of [`rename_note`] / [`rewrite_inbound_links`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameReport {
    pub old_title: String,
    pub new_title: String,
    /// Individual `[[...]]` targets rewritten.
    pub links_rewritten: usize,
    /// Notes whose bodies were rewritten, in store order.
    pub notes_touched: Vec<Id>,
    /// Set when link rewriting was skipped (title still changed).
    pub skipped: Option<RenameSkip>,
}

impl RenameReport {
    /// One-line status for the GUI / agent audit log.
    pub fn summary(&self) -> String {
        if let Some(skip) = self.skipped {
            return format!("Renamed to {:?} — {}.", self.new_title, skip.describe());
        }
        match (self.links_rewritten, self.notes_touched.len()) {
            (0, _) => format!("Renamed to {:?}.", self.new_title),
            (1, 1) => format!(
                "Renamed to {:?} — updated 1 link in 1 note.",
                self.new_title
            ),
            (links, 1) => format!(
                "Renamed to {:?} — updated {links} links in 1 note.",
                self.new_title
            ),
            (links, notes) => format!(
                "Renamed to {:?} — updated {links} links in {notes} notes.",
                self.new_title
            ),
        }
    }
}

/// Can `title` be written as a `[[...]]` target and parse back as
/// exactly that target?
fn link_safe_title(title: &str) -> bool {
    !title.is_empty()
        && !title
            .chars()
            .any(|c| matches!(c, '[' | ']' | '|' | '#') || c.is_control())
}

/// Rewrite every parsed wiki link in `body` whose target matches
/// `old_title` (exact, case-insensitive) to `new_title`, returning
/// the new body and how many links changed. Only the target text
/// is replaced: alias, heading and the author's inner whitespace
/// are preserved verbatim, and links in fenced/inline code are
/// not links and stay untouched. A no-op (empty/unchanged titles,
/// or no matching link) returns the body unchanged with count 0.
pub fn rewrite_link_target(body: &str, old_title: &str, new_title: &str) -> (String, usize) {
    let old_key = title_key(old_title);
    let new_title = new_title.trim();
    if old_key.is_empty() || new_title.is_empty() || old_title.trim() == new_title {
        return (body.to_string(), 0);
    }
    let links: Vec<WikiLink> = parse_wiki_links(body)
        .into_iter()
        .filter(|l| title_key(&l.target) == old_key)
        .collect();
    if links.is_empty() {
        return (body.to_string(), 0);
    }
    let mut out = String::with_capacity(body.len());
    let mut cursor = 0usize;
    for link in &links {
        // Inner text between the brackets; the trimmed target is a
        // contiguous span at its start (before any `#`/`|` suffix).
        let inner_start = link.offset + 2;
        let inner = &body[inner_start..link.offset + link.len - 2];
        let lead = inner.len() - inner.trim_start().len();
        let target_start = inner_start + lead;
        let target_end = target_start + link.target.len();
        debug_assert_eq!(&body[target_start..target_end], link.target.as_str());
        out.push_str(&body[cursor..target_start]);
        out.push_str(new_title);
        cursor = target_end;
    }
    out.push_str(&body[cursor..]);
    (out, links.len())
}

/// Rewrite inbound links to `note_id` from `old_title` to
/// `new_title` across every live (non-trashed) note, including
/// the renamed note's own self-links and archived notes. Each
/// touched note is snapshotted first, so the rewrite is undoable
/// from its revision history; `updated_at` is deliberately not
/// bumped, because link maintenance is not a user edit and must
/// not reorder the note list. Does not change any title — see
/// [`rename_note`] for the atomic operation. Returns `None` only
/// when the note does not exist.
pub fn rewrite_inbound_links(
    store: &mut Store,
    note_id: Id,
    old_title: &str,
    new_title: &str,
    now: i64,
) -> Option<RenameReport> {
    store.note(note_id)?;
    let old_title = old_title.trim().to_string();
    let new_title = new_title.trim().to_string();
    let mut report = RenameReport {
        old_title: old_title.clone(),
        new_title: new_title.clone(),
        links_rewritten: 0,
        notes_touched: Vec::new(),
        skipped: None,
    };
    if old_title == new_title {
        return Some(report);
    }
    if new_title.is_empty() {
        report.skipped = Some(RenameSkip::EmptyNewTitle);
        return Some(report);
    }
    if !link_safe_title(&new_title) {
        report.skipped = Some(RenameSkip::UnsafeNewTitle);
        return Some(report);
    }
    // Ambiguity is judged on the old title as it stood before the
    // rename: if another live note still carries it, inbound
    // links may belong to that note and must not be stolen. The
    // renamed note itself may already carry the new title (the
    // GUI commits keystrokes before the rename is finished), so
    // only *other* notes count.
    let old_key = title_key(&old_title);
    let ambiguous = store
        .notes
        .iter()
        .any(|n| n.id != note_id && !n.trashed && title_key(n.display_title()) == old_key);
    if ambiguous {
        report.skipped = Some(RenameSkip::AmbiguousOldTitle);
        return Some(report);
    }
    let ids: Vec<Id> = store
        .notes
        .iter()
        .filter(|n| !n.trashed)
        .map(|n| n.id)
        .collect();
    for id in ids {
        let Some(note) = store.note(id) else { continue };
        let (body, count) = rewrite_link_target(&note.body, &old_title, &new_title);
        if count == 0 {
            continue;
        }
        store.snapshot_revision(id, now);
        if let Some(note) = store.note_mut(id) {
            note.body = body;
        }
        report.links_rewritten += count;
        report.notes_touched.push(id);
    }
    Some(report)
}

/// Rename a note and rewrite inbound `[[old title]]` links to the
/// new title in one operation. The renamed note is snapshotted
/// before the change (via the usual edit-session coalescing in
/// `set_title`), each rewritten note is snapshotted too, and the
/// report says exactly what happened — including when rewriting
/// was skipped and why. Returns `None` for a missing note.
pub fn rename_note(
    store: &mut Store,
    note_id: Id,
    new_title: &str,
    now: i64,
) -> Option<RenameReport> {
    let old_title = store.note(note_id)?.title.clone();
    // Rewrite first, while the old title is still the note's own:
    // ambiguity checks and target matching see the pre-rename
    // store, exactly as the links were written against it.
    let report = rewrite_inbound_links(store, note_id, &old_title, new_title, now)?;
    store.set_title(note_id, new_title, now);
    Some(report)
}

/// Outcome of [`restore_revision_rewriting_links`]: the content
/// restore happened (pre-restore state snapshotted by the model),
/// and `links` says what happened to inbound wiki links when the
/// restored title differs from the pre-restore title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreReport {
    pub links: RenameReport,
}

impl RestoreReport {
    /// One-line status for the GUI History panel.
    pub fn summary(&self) -> String {
        let base = "Revision restored (pre-restore state snapshotted)";
        if let Some(skip) = self.links.skipped {
            return format!("{base}; {}.", skip.describe());
        }
        match (self.links.links_rewritten, self.links.notes_touched.len()) {
            (0, _) => format!("{base}."),
            (1, 1) => format!("{base} — updated 1 link in 1 note to the restored title."),
            (links, 1) => {
                format!("{base} — updated {links} links in 1 note to the restored title.")
            }
            (links, notes) => {
                format!("{base} — updated {links} links in {notes} notes to the restored title.")
            }
        }
    }

    /// Audit-log clause for the agent facade (empty when nothing
    /// was rewritten and nothing was skipped).
    pub fn link_note(&self) -> String {
        if self.links.links_rewritten > 0 {
            format!(
                "; {} inbound link(s) in {} note(s) rewritten to the restored title",
                self.links.links_rewritten,
                self.links.notes_touched.len()
            )
        } else if let Some(skip) = self.links.skipped {
            format!("; inbound links not rewritten ({})", skip.describe())
        } else {
            String::new()
        }
    }
}

/// Restore a note's content from one of its revisions and, when
/// the restored title differs from the current one, rewrite
/// inbound `[[wiki links]]` to the restored title — the restore
/// counterpart of [`rename_note`], shared by the GUI History
/// panel and the agent facade so the two cannot drift. The
/// model snapshots the pre-restore state first, so the restore
/// is itself undoable, and each rewritten note is snapshotted
/// too (see [`rewrite_inbound_links`]). A same-title restore
/// rewrites nothing. Restoring a trashed note restores its
/// content but skips the rewrite (reported as
/// [`RenameSkip::TrashedNote`]), matching the GUI rename path;
/// the agent facade refuses trashed notes before calling this.
/// Returns `None` when the note or revision does not exist or
/// the revision belongs to another note; nothing changes then.
pub fn restore_revision_rewriting_links(
    store: &mut Store,
    note_id: Id,
    revision_id: Id,
    now: i64,
) -> Option<RestoreReport> {
    let note = store.note(note_id)?;
    let (old_title, trashed) = (note.title.clone(), note.trashed);
    let revision = store.revision(revision_id)?;
    if revision.note_id != note_id {
        return None;
    }
    let new_title = revision.title.clone();
    if !store.restore_revision(note_id, revision_id, now) {
        return None;
    }
    let links = if old_title.trim() == new_title.trim() {
        RenameReport {
            old_title: old_title.trim().to_string(),
            new_title: new_title.trim().to_string(),
            links_rewritten: 0,
            notes_touched: Vec::new(),
            skipped: None,
        }
    } else if trashed {
        RenameReport {
            old_title: old_title.trim().to_string(),
            new_title: new_title.trim().to_string(),
            links_rewritten: 0,
            notes_touched: Vec::new(),
            skipped: Some(RenameSkip::TrashedNote),
        }
    } else {
        // The note already carries the restored title here, as in
        // the agent path this replaces: ambiguity is judged on
        // other live notes still carrying the old title.
        rewrite_inbound_links(store, note_id, &old_title, &new_title, now)?
    };
    Some(RestoreReport { links })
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
    fn hostile_openers_without_closers_parse_empty() {
        let body = "[[".repeat(50_000);
        assert!(parse_wiki_links(&body).is_empty());
        // A later real link after complete (non-nesting) text
        // still parses.
        let body = format!("{} [[Real]]", "plain ".repeat(10_000));
        let links = parse_wiki_links(&body);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "Real");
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
    fn rewrite_preserves_alias_heading_whitespace_and_code() {
        let body = "See [[Beta]] and [[ beta |the beta note]] plus [[Beta#Details]].\n\
                    ```\n[[Beta]] in a fence\n```\nInline `[[Beta]]` code, [[Betamax]] other.\n";
        let (out, count) = rewrite_link_target(body, "Beta", "Gamma Ray");
        assert_eq!(count, 3);
        assert_eq!(
            out,
            "See [[Gamma Ray]] and [[ Gamma Ray |the beta note]] plus [[Gamma Ray#Details]].\n\
             ```\n[[Beta]] in a fence\n```\nInline `[[Beta]]` code, [[Betamax]] other.\n"
        );
        // No-ops return the body untouched.
        assert_eq!(rewrite_link_target(body, "Beta", "Beta"), (body.into(), 0));
        assert_eq!(rewrite_link_target(body, "", "X"), (body.into(), 0));
        assert_eq!(rewrite_link_target(body, "Beta", "  "), (body.into(), 0));
        assert_eq!(rewrite_link_target(body, "Missing", "X"), (body.into(), 0));
    }

    #[test]
    fn rename_rewrites_inbound_self_and_archived_but_not_trashed() {
        let (mut s, alpha, beta, gamma) = seeded();
        // Self-link on the renamed note, an archived linker, and a
        // trashed linker.
        s.set_body(beta, "Self [[Beta]]; back to [[alpha#Details]].", 250);
        let archived = s.create_note("Old", "See [[Beta]].", None, 260);
        s.set_archived(archived, true, 260);
        let trashed = s.create_note("Gone", "See [[Beta]].", None, 270);
        s.trash(trashed, 270);
        let alpha_updated = s.note(alpha).unwrap().updated_at;

        let report = rename_note(&mut s, beta, "Beta Renamed", 1_000).unwrap();
        assert_eq!(report.skipped, None);
        assert_eq!(report.links_rewritten, 4, "alpha x2, self, archived");
        assert_eq!(report.notes_touched, vec![alpha, beta, archived]);
        assert_eq!(s.note(beta).unwrap().title, "Beta Renamed");
        assert!(s.note(alpha).unwrap().body.contains("[[Beta Renamed]]"));
        assert!(s
            .note(alpha)
            .unwrap()
            .body
            .contains("[[Beta Renamed|the beta note]]"));
        assert!(s.note(beta).unwrap().body.contains("[[Beta Renamed]]"));
        assert!(s.note(archived).unwrap().body.contains("[[Beta Renamed]]"));
        assert!(
            s.note(trashed).unwrap().body.contains("[[Beta]]"),
            "trashed notes are left untouched"
        );
        assert_eq!(
            s.note(alpha).unwrap().updated_at,
            alpha_updated,
            "link maintenance does not bump updated_at"
        );
        // The graph still resolves under the new title, and every
        // touched note kept a pre-rewrite revision to undo from.
        assert_eq!(backlinks(&s, beta).len(), 2, "alpha + archived");
        assert!(broken_links(&s).iter().all(|(t, _, _)| t == "Missing Note"));
        for id in [alpha, beta, archived] {
            assert!(
                s.revisions_for(id)
                    .iter()
                    .any(|r| r.body.contains("[[Beta]]") || r.title == "Beta"),
                "pre-rename revision kept for note {id}"
            );
        }
        assert_eq!(s.note(gamma).unwrap().body, "No links here.");
        assert!(rename_note(&mut s, 999_999, "Nope", 1_000).is_none());
    }

    #[test]
    fn rename_skips_rewrite_when_ambiguous_empty_or_unsafe() {
        let (mut s, alpha, beta, _) = seeded();
        let dupe = s.create_note("beta", "duplicate title", None, 400);
        let report = rename_note(&mut s, beta, "Beta Two", 1_000).unwrap();
        assert_eq!(report.skipped, Some(RenameSkip::AmbiguousOldTitle));
        assert_eq!(report.links_rewritten, 0);
        assert_eq!(
            s.note(beta).unwrap().title,
            "Beta Two",
            "title still changes"
        );
        assert!(s.note(alpha).unwrap().body.contains("[[Beta]]"));

        s.trash(dupe, 1_100);
        let report = rename_note(&mut s, beta, "  ", 1_200).unwrap();
        assert_eq!(report.skipped, Some(RenameSkip::EmptyNewTitle));
        let report = rename_note(&mut s, beta, "Has [brackets]", 1_300).unwrap();
        assert_eq!(report.skipped, Some(RenameSkip::UnsafeNewTitle));
        assert!(report.summary().contains("left as written"));
        // Same-title rename is a clean no-op.
        let report = rename_note(&mut s, beta, "Has [brackets]", 1_400).unwrap();
        assert_eq!(report.skipped, None);
        assert_eq!(report.links_rewritten, 0);
    }

    #[test]
    fn restore_rewrites_inbound_links_to_restored_title() {
        let (mut s, alpha, beta, _) = seeded();
        // Beta gains a self-link, then is snapshotted under its
        // original title and renamed (inbound links follow).
        s.set_body(beta, "Self [[Beta]]; back to [[alpha#Details]].", 250);
        let rev = s.snapshot_labeled(beta, "Original title", 260).unwrap();
        let report = rename_note(&mut s, beta, "Beta Renamed", 1_000).unwrap();
        assert_eq!(report.links_rewritten, 3, "alpha x2 + self");
        assert!(s.note(alpha).unwrap().body.contains("[[Beta Renamed]]"));

        // Restoring the pre-rename revision brings the title back
        // and rewrites inbound links back with it.
        let report = restore_revision_rewriting_links(&mut s, beta, rev, 2_000).unwrap();
        assert_eq!(report.links.skipped, None);
        assert_eq!(report.links.old_title, "Beta Renamed");
        assert_eq!(report.links.new_title, "Beta");
        // Alpha's two links rewrite; beta's restored self-link
        // already names the restored title, so it needs none.
        assert_eq!(report.links.links_rewritten, 2, "alpha x2");
        assert_eq!(report.links.notes_touched, vec![alpha]);
        assert_eq!(s.note(beta).unwrap().title, "Beta");
        assert!(s.note(alpha).unwrap().body.contains("[[Beta]]"));
        assert!(s
            .note(alpha)
            .unwrap()
            .body
            .contains("[[Beta|the beta note]]"));
        assert!(s.note(beta).unwrap().body.contains("Self [[Beta]]"));
        assert!(
            report
                .summary()
                .contains("updated 2 links in 1 note to the restored title"),
            "{}",
            report.summary()
        );
        assert!(report
            .link_note()
            .contains("2 inbound link(s) in 1 note(s) rewritten"));
        // Undoable both ways: the pre-restore (renamed) state was
        // snapshotted, and alpha kept a pre-rewrite revision.
        assert!(s
            .revisions_for(beta)
            .iter()
            .any(|r| r.title == "Beta Renamed"));
        assert!(s
            .revisions_for(alpha)
            .iter()
            .any(|r| r.body.contains("[[Beta Renamed]]")));
        assert_eq!(backlinks(&s, beta).len(), 1);

        // Same-title restore rewrites nothing and says so plainly.
        let rev2 = s.snapshot_labeled(beta, "Same title", 2_100).unwrap();
        s.set_body(beta, "edited body", 2_200);
        let report = restore_revision_rewriting_links(&mut s, beta, rev2, 2_300).unwrap();
        assert_eq!(report.links.links_rewritten, 0);
        assert_eq!(report.links.skipped, None);
        assert_eq!(
            report.summary(),
            "Revision restored (pre-restore state snapshotted)."
        );
        assert_eq!(report.link_note(), "");

        // Missing note / foreign revision: None, nothing changes.
        assert!(restore_revision_rewriting_links(&mut s, 999_999, rev, 2_400).is_none());
        let foreign = s.snapshot_labeled(alpha, "Alpha snap", 2_400).unwrap();
        assert!(restore_revision_rewriting_links(&mut s, beta, foreign, 2_500).is_none());
        assert_eq!(s.note(beta).unwrap().title, "Beta");
    }

    #[test]
    fn restore_skips_rewrite_when_ambiguous_or_trashed() {
        let (mut s, alpha, beta, _) = seeded();
        let rev = s.snapshot_labeled(beta, "Original", 260).unwrap();
        rename_note(&mut s, beta, "Beta Renamed", 1_000).unwrap();
        // Another live note now carries the pre-restore title, so
        // inbound [[Beta Renamed]] links cannot be attributed.
        let dupe = s.create_note("Beta Renamed", "impostor", None, 1_100);
        let report = restore_revision_rewriting_links(&mut s, beta, rev, 2_000).unwrap();
        assert_eq!(report.links.skipped, Some(RenameSkip::AmbiguousOldTitle));
        assert_eq!(report.links.links_rewritten, 0);
        assert_eq!(s.note(beta).unwrap().title, "Beta", "restore still happens");
        assert!(s.note(alpha).unwrap().body.contains("[[Beta Renamed]]"));
        assert!(report.summary().contains("left as written"));

        // Trashed note: content restores, links are left as
        // written and the skip is reported (GUI parity with the
        // rename path; the agent refuses trashed notes outright).
        s.trash(dupe, 2_100);
        let rev2 = s.snapshot_labeled(beta, "Beta again", 2_200).unwrap();
        // Point alpha at the current title again, then rename so
        // its link carries the pre-restore title.
        s.set_body(alpha, "See [[Beta]].", 2_250);
        rename_note(&mut s, beta, "Beta Final", 2_300).unwrap();
        assert!(s.note(alpha).unwrap().body.contains("[[Beta Final]]"));
        s.trash(beta, 2_400);
        let report = restore_revision_rewriting_links(&mut s, beta, rev2, 2_500).unwrap();
        assert_eq!(report.links.skipped, Some(RenameSkip::TrashedNote));
        assert_eq!(s.note(beta).unwrap().title, "Beta");
        assert!(s.note(alpha).unwrap().body.contains("[[Beta Final]]"));
        assert!(report.summary().contains("in Trash"));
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
