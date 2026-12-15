# Crabby Notes

Standalone notes app for the Crabby suite: notebooks, tags,
pin/archive/trash, markdown notes with checklists, full-text
search, attachment metadata, local persistence and markdown
import/export — on the shared Crabby UI engine (own
platform/render/text/theme crates, pure Rust, no frameworks, no
webview, no new dependencies, no emojis).

The crate is intentionally standalone for now: it carries its own
empty `[workspace]` table so it builds without touching the root
workspace. Suite integration only needs to add
`crates/crabby-notes` to the root members list (and drop that
table).

## Run

```sh
cargo run --manifest-path crates/crabby-notes/Cargo.toml -- --demo
cargo run --manifest-path crates/crabby-notes/Cargo.toml -- --store ~/notes.crabby
cargo run --manifest-path crates/crabby-notes/Cargo.toml -- --theme glass --render out.png
```

With no `--store`, seeded demo notes are shown (labelled
"DEMO DATA") and nothing is saved. With `--store PATH`, notes
persist to that local file (atomic write-temp-then-rename) and
autosave on change.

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
- Pin / Archive / Trash / Export (markdown) from the editor
  toolbar; Ctrl+N new note, Ctrl+F search, Ctrl+S save,
  Up/Down move in the list, Delete trashes the selected note.
- Click the title or body to edit. This P1 editor is
  append-style (typing adds at the end); full cursor editing is
  the next slice.

## Core (`src/lib.rs`)

- `model` — `Store`, `Note`, `Notebook`, `Attachment` metadata,
  views, lifecycle, tag normalisation, checklist progress,
  seeded `demo_store` (every note labelled demo).
- `markdown` — subset parser to structured `Block`/`Span`
  (headings, paragraphs, bullet/ordered/checkbox lists, fenced
  code, quotes, rules; bold/italic/code/strike/links inline),
  plain-text/excerpt/word-count, checkbox toggling in source.
- `search` — inverted index with field-weighted ranking and
  snippets; trashed notes excluded, archived flagged.
- `persist` — strict line-oriented store format with atomic
  save/load; markdown export with front matter and import that
  also accepts plain markdown (first `# heading` or file name
  as title), single-note and whole-directory.
- `png` — dependency-free PNG writer for headless screenshot QA.

## Tests

```sh
cargo test --manifest-path crates/crabby-notes/Cargo.toml
```
