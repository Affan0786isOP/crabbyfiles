# Crabby Notes

Standalone notes app for the Crabby suite: notebooks, tags,
pin/archive/trash, markdown notes with checklists, full-text
search, attachment metadata, local persistence and markdown
import/export — on the shared Crabby UI engine (own
platform/render/text/theme crates, pure Rust, no frameworks, no
webview, no new dependencies, no emojis).


## Run

```sh
cargo run --manifest-path crates/crabby-notes/Cargo.toml -- --demo
cargo run --manifest-path crates/crabby-notes/Cargo.toml -- --store ~/notes.crabby
cargo run --manifest-path crates/crabby-notes/Cargo.toml -- --theme glass --render out.png
cargo run --manifest-path crates/crabby-notes/Cargo.toml -- --store ~/notes.crabby --import-dir ~/notes-export
cargo run --manifest-path crates/crabby-notes/Cargo.toml -- --store ~/notes.crabby --sync-folder ~/Sync/crabby-notes
```

With no `--store`, seeded demo notes are shown (labelled
"DEMO DATA") and nothing is saved. With `--store PATH`, notes
persist to that local file (atomic unique-temp create_new 0600
write, fsync, rename; bounded 128 MiB load) and autosave on
change.

## Window

Windows-familiar three-pane layout — navy navigation pane
(Library / Notebooks / Tags / Archived / Trash), note-card list
with search, paper editor — in Light, Dark and Glass themes. In
Glass only the chrome is translucent; the editor paper stays
opaque. Icons are drawn vector shapes; the crab mark is drawn,
not an image or emoji.

- Click views, notebooks, tags and notes; tick checkboxes in the
  editor to update checklist state in the markdown source.
- Search is full-text (title/tags/body, prefix matching,
  `#tag` filters, AND semantics).
- Search results are ranked and show the match snippet and
  score on each card.
- History / Links / Library chips (Ctrl+H/L/E) open inspector
  panels: revision history with restore / restore-as-copy /
  pin / snapshot (restoring a revision whose title differs
  rewrites inbound `[[wiki links]]` to the restored title and
  reports the count in the status line, exactly as a rename
  does), outgoing + backlinks + related notes with
  broken-link and orphan health, and library totals with an
  attachment audit and export-all-markdown (never overwrites
  an earlier export folder).
- Pin / Archive / Trash / Export (markdown) from the editor
  toolbar; Ctrl+N new note, Ctrl+F search, Ctrl+S save,
  Up/Down move in the list, Delete trashes the selected note.
- Keyboard / assistive tech: Tab and Shift+Tab move through
  every control (theme radios, sidebar views, New Notebook,
  New Note, search, note list, title, editor actions, Add Tag,
  inspector tabs, body, checklist boxes, open panel controls)
  with a visible focus ring; arrows move within the view /
  note / theme / panel-tab groups with selection following
  focus; Enter/Space activates through the same paths as a
  click. Controls register names/roles/states via
  `push_semantic`; the semantics tree is published to the
  AT-SPI bridge on Unix (Action / EditableText / Selection
  commands route back through the same activation paths).
  Not yet verified with a real screen reader (Orca).
- Click the title or body to edit with a full cursor
  (arrows/Home/End, undo/redo, word delete).
- Library panel is the import picker and folder sync: type
  any import folder path (empty keeps the historical
  `crabby-notes-import/` beside the store), and any sync
  folder path (empty = `crabby-notes-sync/` beside the
  store). Enter in either field runs it. `--locale
  en|fr|de|es` localizes the chrome (sidebar, search,
  Library panel); note content is never translated.

## Core (`src/lib.rs`)

- `model` — `Store`, `Note`, `Notebook`, `Attachment` metadata,
  views, lifecycle, tag normalisation, checklist progress,
  revision history (auto-snapshot before each edit session,
  coalesced over 120 s so typing mints one revision, capped at
  50 unpinned per note; labelled + pinned revisions, restore
  snapshots the pre-restore state so it is itself undoable,
  restore-as-new-note; LCS line diff), seeded `demo_store`
  (every note labelled demo).
- `markdown` — subset parser to structured `Block`/`Span`
  (ATX + setext headings, paragraphs, bullet/ordered/checkbox
  lists, fenced code, quotes, rules, GFM tables with alignment,
  standalone images; bold/italic/code/strike/links/inline
  images/autolinks/escapes inline), plain-text/excerpt/
  word-count, checkbox toggling in source. Tables and image
  cards render in the editor.
- `attachments` — SHA-256 integrity verify/backfill, dedupe
  groups, body-reference scanning, orphan + missing-reference
  audit, storage accounting, quota check, safe file naming.
- `search` — inverted index with field-weighted ranking and
  snippets; trashed notes excluded, archived flagged.
- `persist` — strict line-oriented store format (v2, with
  revision records and exact per-tag records; v1 files still
  load) with atomic private save / bounded load, record and
  field caps, duplicate-record and unsafe-attachment
  rejection; markdown export with front matter (`create_new`
  0600, never overwrites or follows planted symlinks,
  attachment copy symlink-safe and capped) and import that
  also accepts plain markdown (first `# heading` or file name
  as title), single-note and whole-directory, with folder
  entry/file/byte caps and symlinked markdown refused.
- `transport` — folder sync transport: manifest + content-
  addressed, hash-verified note blobs + best-effort attachment
  copies in any directory (local/USB/replicated folder);
  three-way merge with conflict copies, tombstone deletes,
  sync-state sidecar beside the store. No network protocol
  and no app-level encryption of the folder (see
  `SYNC_DESIGN.md` limits).
- `i18n` — En/Fr/De/Es chrome catalog, completeness-tested.
- `agent` — semantic facade: metadata reads, audited body reads
  behind their own permission, create/update/tag/trash/restore
  behind permissions + confirmation, and revision history
  (metadata list on `can_read`; revision body/diff reads audited
  behind the body grant; snapshot / restore / restore-as-new-note
  / pin as confirmed control verbs, refused on trashed notes,
  restore snapshotting the pre-restore state and rewriting
  inbound wiki links when the restored title differs).
- `png` — dependency-free PNG writer for headless screenshot QA.
- `links` — `[[Title]]`/`[[Title|alias]]`/`[[Title#Heading]]` wiki
  links (code spans/fences excluded), backlinks, broken/ambiguous
  link report, orphans, tag co-occurrence, related notes; editor
  footer strip shows the link summary. Renaming a note rewrites
  inbound link targets in live (incl. archived) notes, preserving
  alias/heading/whitespace and leaving code untouched; each
  rewritten note is snapshotted first and `updated_at` is not
  bumped. The rewrite is skipped and reported when the old title
  is ambiguous or the new title is empty / cannot be a link
  target (`[ ] | #`); trashed notes are left as written. In the
  GUI the rewrite runs once when title editing finishes (Enter,
  click/Tab away, selection change, Ctrl+S), never per keystroke;
  agent `update_note` renames the same way and audits the count.
  Restoring a revision whose title differs from the current one
  rewrites inbound links to the restored title through the same
  shared path (`links::restore_revision_rewriting_links`) in
  both the GUI History panel and agent `restore_revision`, with
  the same ambiguity / empty / unsafe-title skips reported;
  restoring a trashed note in the GUI restores its content but
  leaves inbound links as written (its links do not resolve in
  Trash; the agent refuses trashed notes outright).

## Agent API

`src/agent.rs` follows the suite pattern: explicit permissions,
confirmation for control actions, and an audit entry for every
control attempt and sensitive read. Note bodies need their own
`can_read_body` grant (default off; excerpts withheld and bodies
unsearched without it, reads always audited). There is no purge
or empty-trash verb (trash/restore only), no notebook deletion,
and no attachment/import/export verbs (filesystem stays
user-only). Library facade only, not a network service or MCP
endpoint, until a suite agent bus with caller authentication
exists.

## Not yet (honest stubs)

- The agent history verbs live in the library facade; wiring
  them into the suite agent bus (`crabby-agent`) is a follow-up.

## Tests

```sh
cargo test --manifest-path crates/crabby-notes/Cargo.toml
```

## Sync design

`SYNC_DESIGN.md` + `src/sync.rs`: local-first manifest/blob sync
(stable sync ids, SHA-256 content addressing, vector clocks,
three-way merge with conflict copies, 90-day tombstones). Core logic plus the
folder transport (`src/transport.rs`) are implemented and
unit-tested, including a two-store pull/conflict/delete
round-trip and tampered-blob refusal, with hostile-manifest
caps, sync-id grammar, remote-note validation and idempotent
conflict apply. No live sync service, network protocol, or
folder encryption is claimed. Revision snapshots do not carry
attachment records.
