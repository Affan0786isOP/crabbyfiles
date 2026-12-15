//! Note model and in-memory store: notebooks, tags, pin / archive /
//! trash lifecycle, checklist state and attachment metadata.
//!
//! Timestamps are Unix seconds (`i64`) supplied by the caller, so
//! the core stays deterministic and unit-testable; the GUI passes
//! the wall clock. IDs are monotonically increasing `u64`s shared
//! across notebooks, notes and attachments (never reused).

use crate::markdown;

pub type Id = u64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notebook {
    pub id: Id,
    pub name: String,
    /// RGB accent for the sidebar dot, `0xRRGGBB`.
    pub color_rgb: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub id: Id,
    pub file_name: String,
    pub mime: String,
    pub size_bytes: u64,
    /// Lowercase hex SHA-256 when known (integrity / dedupe).
    pub sha256_hex: Option<String>,
    /// Path relative to the store's attachment folder.
    pub relative_path: String,
}

impl Attachment {
    /// Best-effort MIME guess from the file extension.
    pub fn guess_mime(file_name: &str) -> &'static str {
        let ext = file_name
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "svg" => "image/svg+xml",
            "pdf" => "application/pdf",
            "md" | "markdown" => "text/markdown",
            "txt" => "text/plain",
            "mp3" => "audio/mpeg",
            "mp4" => "video/mp4",
            "zip" => "application/zip",
            _ => "application/octet-stream",
        }
    }

    pub fn is_image(&self) -> bool {
        self.mime.starts_with("image/")
    }

    /// Human size: `812 B`, `34 KB`, `2.4 MB`.
    pub fn size_label(&self) -> String {
        human_size(self.size_bytes)
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 || (value.fract()).abs() < 0.05 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub id: Id,
    pub title: String,
    /// Markdown source; the single source of truth for content and
    /// checklist state.
    pub body: String,
    pub notebook_id: Option<Id>,
    /// Normalised tags (lowercase, no leading `#`, deduped, sorted).
    pub tags: Vec<String>,
    pub pinned: bool,
    pub archived: bool,
    pub trashed: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub attachments: Vec<Attachment>,
}

impl Note {
    pub fn display_title(&self) -> &str {
        if self.title.trim().is_empty() {
            "Untitled note"
        } else {
            self.title.trim()
        }
    }

    pub fn excerpt(&self, max_chars: usize) -> String {
        markdown::excerpt(&self.body, max_chars)
    }

    /// `(done, total)` checklist progress.
    pub fn checklist_progress(&self) -> (usize, usize) {
        let boxes = markdown::checklist(&self.body);
        (boxes.iter().filter(|b| **b).count(), boxes.len())
    }

    pub fn word_count(&self) -> usize {
        markdown::word_count(&self.body)
    }
}

/// Normalise a user-typed tag: trim, strip `#`, lowercase, collapse
/// inner whitespace to `-`. Empty result means "not a tag".
pub fn normalize_tag(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('#')
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
}

/// Which slice of the store the note list shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    All,
    Pinned,
    Unfiled,
    Notebook(Id),
    Tag(String),
    Archived,
    Trash,
}

impl View {
    pub fn label(&self, store: &Store) -> String {
        match self {
            View::All => "All Notes".into(),
            View::Pinned => "Pinned".into(),
            View::Unfiled => "Unfiled".into(),
            View::Notebook(id) => store
                .notebook(*id)
                .map(|n| n.name.clone())
                .unwrap_or_else(|| "Notebook".into()),
            View::Tag(tag) => format!("#{tag}"),
            View::Archived => "Archived".into(),
            View::Trash => "Trash".into(),
        }
    }

    fn includes(&self, note: &Note) -> bool {
        match self {
            View::Trash => note.trashed,
            View::Archived => note.archived && !note.trashed,
            _ if note.trashed || note.archived => false,
            View::All => true,
            View::Pinned => note.pinned,
            View::Unfiled => note.notebook_id.is_none(),
            View::Notebook(id) => note.notebook_id == Some(*id),
            View::Tag(tag) => note.tags.iter().any(|t| t == tag),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Store {
    pub notebooks: Vec<Notebook>,
    pub notes: Vec<Note>,
    pub next_id: Id,
}

impl Store {
    pub fn new() -> Self {
        Self {
            notebooks: Vec::new(),
            notes: Vec::new(),
            next_id: 1,
        }
    }

    fn alloc_id(&mut self) -> Id {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    // ----- notebooks -----
    pub fn create_notebook(&mut self, name: &str, color_rgb: u32) -> Id {
        let id = self.alloc_id();
        self.notebooks.push(Notebook {
            id,
            name: name.trim().to_string(),
            color_rgb,
        });
        id
    }

    pub fn notebook(&self, id: Id) -> Option<&Notebook> {
        self.notebooks.iter().find(|n| n.id == id)
    }

    pub fn rename_notebook(&mut self, id: Id, name: &str) -> bool {
        match self.notebooks.iter_mut().find(|n| n.id == id) {
            Some(nb) if !name.trim().is_empty() => {
                nb.name = name.trim().to_string();
                true
            }
            _ => false,
        }
    }

    /// Delete a notebook; its notes become Unfiled (never deleted).
    pub fn delete_notebook(&mut self, id: Id) -> bool {
        let before = self.notebooks.len();
        self.notebooks.retain(|n| n.id != id);
        if self.notebooks.len() == before {
            return false;
        }
        for note in &mut self.notes {
            if note.notebook_id == Some(id) {
                note.notebook_id = None;
            }
        }
        true
    }

    pub fn notebook_note_count(&self, id: Id) -> usize {
        self.notes
            .iter()
            .filter(|n| n.notebook_id == Some(id) && !n.trashed && !n.archived)
            .count()
    }

    // ----- notes -----
    pub fn create_note(
        &mut self,
        title: &str,
        body: &str,
        notebook_id: Option<Id>,
        now: i64,
    ) -> Id {
        let id = self.alloc_id();
        let notebook_id = notebook_id.filter(|nb| self.notebook(*nb).is_some());
        self.notes.push(Note {
            id,
            title: title.trim().to_string(),
            body: body.to_string(),
            notebook_id,
            tags: Vec::new(),
            pinned: false,
            archived: false,
            trashed: false,
            created_at: now,
            updated_at: now,
            attachments: Vec::new(),
        });
        id
    }

    pub fn note(&self, id: Id) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }

    pub fn note_mut(&mut self, id: Id) -> Option<&mut Note> {
        self.notes.iter_mut().find(|n| n.id == id)
    }

    pub fn set_title(&mut self, id: Id, title: &str, now: i64) -> bool {
        match self.note_mut(id) {
            Some(n) => {
                n.title = title.trim().to_string();
                n.updated_at = now;
                true
            }
            None => false,
        }
    }

    pub fn set_body(&mut self, id: Id, body: &str, now: i64) -> bool {
        match self.note_mut(id) {
            Some(n) => {
                n.body = body.to_string();
                n.updated_at = now;
                true
            }
            None => false,
        }
    }

    pub fn set_notebook(&mut self, id: Id, notebook_id: Option<Id>, now: i64) -> bool {
        if let Some(nb) = notebook_id {
            if self.notebook(nb).is_none() {
                return false;
            }
        }
        match self.note_mut(id) {
            Some(n) => {
                n.notebook_id = notebook_id;
                n.updated_at = now;
                true
            }
            None => false,
        }
    }

    pub fn add_tag(&mut self, id: Id, raw: &str, now: i64) -> bool {
        let tag = normalize_tag(raw);
        if tag.is_empty() {
            return false;
        }
        match self.note_mut(id) {
            Some(n) => {
                if !n.tags.contains(&tag) {
                    n.tags.push(tag);
                    n.tags.sort();
                }
                n.updated_at = now;
                true
            }
            None => false,
        }
    }

    pub fn remove_tag(&mut self, id: Id, raw: &str, now: i64) -> bool {
        let tag = normalize_tag(raw);
        match self.note_mut(id) {
            Some(n) => {
                let before = n.tags.len();
                n.tags.retain(|t| t != &tag);
                n.updated_at = now;
                n.tags.len() != before
            }
            None => false,
        }
    }

    /// All tags in use (live notes only) with counts, sorted by name.
    pub fn tag_counts(&self) -> Vec<(String, usize)> {
        let mut counts: Vec<(String, usize)> = Vec::new();
        for note in self.notes.iter().filter(|n| !n.trashed) {
            for tag in &note.tags {
                match counts.iter_mut().find(|(t, _)| t == tag) {
                    Some((_, c)) => *c += 1,
                    None => counts.push((tag.clone(), 1)),
                }
            }
        }
        counts.sort();
        counts
    }

    pub fn set_pinned(&mut self, id: Id, pinned: bool) -> bool {
        match self.note_mut(id) {
            Some(n) => {
                n.pinned = pinned;
                true
            }
            None => false,
        }
    }

    pub fn set_archived(&mut self, id: Id, archived: bool, now: i64) -> bool {
        match self.note_mut(id) {
            Some(n) => {
                n.archived = archived;
                if archived {
                    n.trashed = false;
                }
                n.updated_at = now;
                true
            }
            None => false,
        }
    }

    /// Move to Trash (soft delete). Pin state is kept so a restore
    /// returns the note exactly as it was.
    pub fn trash(&mut self, id: Id, now: i64) -> bool {
        match self.note_mut(id) {
            Some(n) => {
                n.trashed = true;
                n.archived = false;
                n.updated_at = now;
                true
            }
            None => false,
        }
    }

    pub fn restore(&mut self, id: Id, now: i64) -> bool {
        match self.note_mut(id) {
            Some(n) => {
                n.trashed = false;
                n.archived = false;
                n.updated_at = now;
                true
            }
            None => false,
        }
    }

    /// Permanently delete one trashed note. Refuses live notes so
    /// callers cannot bypass the Trash step by accident.
    pub fn purge(&mut self, id: Id) -> bool {
        let before = self.notes.len();
        self.notes.retain(|n| !(n.id == id && n.trashed));
        self.notes.len() != before
    }

    pub fn empty_trash(&mut self) -> usize {
        let before = self.notes.len();
        self.notes.retain(|n| !n.trashed);
        before - self.notes.len()
    }

    pub fn duplicate_note(&mut self, id: Id, now: i64) -> Option<Id> {
        let mut copy = self.note(id)?.clone();
        copy.id = self.alloc_id();
        copy.title = format!("{} copy", copy.display_title());
        copy.pinned = false;
        copy.trashed = false;
        copy.created_at = now;
        copy.updated_at = now;
        // Attachment metadata is copied; ids are re-allocated so the
        // two notes never share an attachment identity.
        for att in &mut copy.attachments {
            att.id = self.alloc_id();
        }
        let new_id = copy.id;
        self.notes.push(copy);
        Some(new_id)
    }

    /// Flip a checklist item inside the note body.
    pub fn toggle_checkbox(&mut self, id: Id, index: usize, now: i64) -> bool {
        let Some(note) = self.note(id) else {
            return false;
        };
        let Some(body) = markdown::toggle_checkbox_in_source(&note.body, index) else {
            return false;
        };
        self.set_body(id, &body, now)
    }

    pub fn add_attachment(
        &mut self,
        note_id: Id,
        file_name: &str,
        size_bytes: u64,
        sha256_hex: Option<String>,
        relative_path: &str,
        now: i64,
    ) -> Option<Id> {
        if self.note(note_id).is_none() {
            return None;
        }
        let att_id = self.alloc_id();
        let note = self.note_mut(note_id)?;
        note.attachments.push(Attachment {
            id: att_id,
            file_name: file_name.to_string(),
            mime: Attachment::guess_mime(file_name).to_string(),
            size_bytes,
            sha256_hex,
            relative_path: relative_path.to_string(),
        });
        note.updated_at = now;
        Some(att_id)
    }

    pub fn remove_attachment(&mut self, note_id: Id, attachment_id: Id, now: i64) -> bool {
        match self.note_mut(note_id) {
            Some(n) => {
                let before = n.attachments.len();
                n.attachments.retain(|a| a.id != attachment_id);
                n.updated_at = now;
                n.attachments.len() != before
            }
            None => false,
        }
    }

    /// Notes for a view, pinned first, then most recently updated
    /// (title breaks ties so ordering is stable).
    pub fn list(&self, view: &View) -> Vec<&Note> {
        let mut out: Vec<&Note> = self.notes.iter().filter(|n| view.includes(n)).collect();
        out.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then(b.updated_at.cmp(&a.updated_at))
                .then(a.display_title().cmp(b.display_title()))
        });
        out
    }

    pub fn count(&self, view: &View) -> usize {
        self.notes.iter().filter(|n| view.includes(n)).count()
    }
}

/// Seeded sample content for first run / screenshot QA. Every note
/// is explicitly labelled demo data.
pub fn demo_store(now: i64) -> Store {
    let mut s = Store::new();
    let personal = s.create_notebook("Personal", 0xf06423);
    let work = s.create_notebook("Work", 0x2f6fed);
    let ideas = s.create_notebook("Ideas", 0x1f9d6b);

    let welcome = s.create_note(
        "Welcome to Crabby Notes (demo)",
        "# Welcome to Crabby Notes\n\nThis is **demo data** so you can see the three-pane layout. \
         Notes are plain *markdown* underneath, stored locally.\n\n## Try it\n\n- [x] Open a note from the list\n- [ ] Tick a checkbox in this note\n- [ ] Search for `markdown` in the search box\n- [ ] Pin, archive or trash a note from the toolbar\n\n> Your real notes never leave this machine unless you export them.\n\nSee [CrabbyFiles](https://crabbyfiles.com) for the rest of the suite.\n",
        Some(personal),
        now - 3_600,
    );
    s.set_pinned(welcome, true);
    s.add_tag(welcome, "getting-started", now - 3_600);
    s.add_tag(welcome, "demo", now - 3_600);
    s.add_attachment(
        welcome,
        "welcome-card.png",
        48_213,
        None,
        "attachments/welcome-card.png",
        now - 3_600,
    );

    let groceries = s.create_note(
        "Weekend groceries (demo)",
        "# Weekend groceries\n\n- [x] Coffee beans\n- [x] Oat milk\n- [ ] Sourdough\n- [ ] Tomatoes\n- [ ] Basil\n\nMarket closes at **2 pm** on Saturday.\n",
        Some(personal),
        now - 7_200,
    );
    s.add_tag(groceries, "home", now - 7_200);
    s.add_tag(groceries, "demo", now - 7_200);

    let meeting = s.create_note(
        "Release checklist (demo)",
        "# Release checklist\n\n1. Freeze the branch\n2. Run the full test suite\n3. Tag and publish\n\n```sh\ncargo test -p crabby-notes\n```\n\nOwner: release captain. Rollback plan is in the runbook.\n",
        Some(work),
        now - 86_400,
    );
    s.add_tag(meeting, "release", now - 86_400);
    s.add_tag(meeting, "demo", now - 86_400);

    let idea = s.create_note(
        "Idea: reading queue (demo)",
        "# Reading queue\n\nA small list of papers and posts to work through on quiet evenings.\n\n- Local-first sync patterns\n- Markdown as a storage format\n- Keyboard-first note taking\n",
        Some(ideas),
        now - 172_800,
    );
    s.add_tag(idea, "reading", now - 172_800);
    s.add_tag(idea, "demo", now - 172_800);

    let archived = s.create_note(
        "Old packing list (demo)",
        "# Packing list\n\n- [x] Passport\n- [x] Charger\n- [x] Notebook\n",
        Some(personal),
        now - 2_592_000,
    );
    s.add_tag(archived, "demo", now - 2_592_000);
    s.set_archived(archived, true, now - 2_592_000);

    let trashed = s.create_note(
        "Scratch (demo)",
        "Rough numbers, superseded.\n",
        None,
        now - 2_678_400,
    );
    s.add_tag(trashed, "demo", now - 2_678_400);
    s.trash(trashed, now - 2_678_400);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded() -> (Store, Id, Id, Id) {
        let mut s = Store::new();
        let nb = s.create_notebook("Work", 0x2f6fed);
        let a = s.create_note("Alpha", "- [ ] one\n- [x] two\n", Some(nb), 100);
        let b = s.create_note("Beta", "body", None, 200);
        (s, nb, a, b)
    }

    #[test]
    fn lifecycle_views_and_ordering() {
        let (mut s, nb, a, b) = seeded();
        // Beta is newer, so it sorts first until Alpha is pinned.
        assert_eq!(s.list(&View::All)[0].id, b);
        s.set_pinned(a, true);
        assert_eq!(s.list(&View::All)[0].id, a);
        assert_eq!(s.count(&View::Pinned), 1);
        assert_eq!(s.count(&View::Notebook(nb)), 1);
        assert_eq!(s.count(&View::Unfiled), 1);

        s.set_archived(a, true, 300);
        assert_eq!(s.count(&View::All), 1);
        assert_eq!(s.count(&View::Archived), 1);
        s.restore(a, 400);
        assert_eq!(s.count(&View::All), 2);

        s.trash(b, 500);
        assert_eq!(s.count(&View::Trash), 1);
        assert!(!s.purge(a), "live notes cannot be purged");
        assert!(s.purge(b));
        assert_eq!(s.count(&View::Trash), 0);
    }

    #[test]
    fn notebook_delete_unfiles_notes() {
        let (mut s, nb, a, _) = seeded();
        assert!(s.delete_notebook(nb));
        assert_eq!(s.note(a).unwrap().notebook_id, None);
        assert!(!s.delete_notebook(nb));
        // Unknown notebook ids are rejected, not stored.
        assert!(!s.set_notebook(a, Some(9999), 1));
    }

    #[test]
    fn tags_normalise_and_count() {
        let (mut s, _, a, b) = seeded();
        s.add_tag(a, "  #Deep Work ", 1);
        s.add_tag(a, "deep-work", 2);
        s.add_tag(b, "deep-work", 3);
        assert_eq!(s.note(a).unwrap().tags, vec!["deep-work".to_string()]);
        assert_eq!(s.tag_counts(), vec![("deep-work".to_string(), 2)]);
        assert_eq!(s.count(&View::Tag("deep-work".into())), 2);
        assert!(s.remove_tag(a, "#Deep Work", 4));
        assert!(!s.add_tag(a, "   ", 5));
    }

    #[test]
    fn checklist_toggle_and_progress() {
        let (mut s, _, a, _) = seeded();
        assert_eq!(s.note(a).unwrap().checklist_progress(), (1, 2));
        assert!(s.toggle_checkbox(a, 0, 999));
        assert_eq!(s.note(a).unwrap().checklist_progress(), (2, 2));
        assert_eq!(s.note(a).unwrap().updated_at, 999);
        assert!(!s.toggle_checkbox(a, 7, 1000));
    }

    #[test]
    fn attachments_and_duplicate() {
        let (mut s, _, a, _) = seeded();
        let att = s
            .add_attachment(a, "photo.JPG", 2_500_000, None, "attachments/photo.jpg", 10)
            .unwrap();
        let note = s.note(a).unwrap();
        assert_eq!(note.attachments[0].mime, "image/jpeg");
        assert!(note.attachments[0].is_image());
        assert_eq!(note.attachments[0].size_label(), "2.4 MB");
        let copy = s.duplicate_note(a, 20).unwrap();
        assert_ne!(copy, a);
        assert_eq!(s.note(copy).unwrap().title, "Alpha copy");
        assert_ne!(s.note(copy).unwrap().attachments[0].id, att);
        assert!(s.remove_attachment(a, att, 30));
        assert!(s.note(a).unwrap().attachments.is_empty());
    }

    #[test]
    fn demo_store_is_labelled_and_complete() {
        let s = demo_store(1_700_000_000);
        assert_eq!(s.notebooks.len(), 3);
        assert!(s.notes.iter().all(|n| n.title.contains("(demo)")));
        assert!(s.count(&View::All) >= 4);
        assert_eq!(s.count(&View::Archived), 1);
        assert_eq!(s.count(&View::Trash), 1);
        assert_eq!(s.count(&View::Pinned), 1);
    }

    #[test]
    fn human_sizes() {
        assert_eq!(human_size(812), "812 B");
        assert_eq!(human_size(34_816), "34 KB");
        assert_eq!(human_size(2_500_000), "2.4 MB");
    }
}
