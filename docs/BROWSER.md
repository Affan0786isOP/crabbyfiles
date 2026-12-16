# Crabby Browser

The browser lives in `crates/crabby-browser/`; its README is the
full honest-scope document (engine slice, JS subset, webfonts,
service-worker design, profile format). This note only indexes
the shell-depth surfaces:

- **Tabs/session** (`src/session.rs`): pin/duplicate/move,
  close-others/close-to-right, tab search, restore any of the
  last 25 closed tabs, per-tab back/forward + scroll, standard
  zoom ladder with per-site zoom memory. Session format v2
  persists stacks, scroll and recently-closed tabs; v1 profiles
  still restore.
- **Managers** (`src/library.rs` + shell): history (day groups,
  search), bookmarks (folders, rename/move, Netscape
  import/export, search), downloads (state machine, search).
- **Find-in-page** (`src/tools.rs`): match-case and whole-word
  chips, wrap-around, "n of m".
- **Form pickers** (`src/pickers.rs`): select dropdown (all
  options, disabled unchoosable, keyboard, multiple toggle),
  color palette + hex entry (`#rrggbb`), and an in-window file
  dialog (`accept` filter, 16 MiB cap) whose chosen file
  submits as a real multipart part. One file per pick.
- **Reader**: extraction plus persisted text-size/width/paper
  theme preferences and scrolling.
- **Print / Save as PDF** (`src/print.rs`, Ctrl+P): preview with
  paper/orientation/margins/scale/headers/page-range over the
  reader text extraction, own PDF 1.4 writer. No OS spooler yet
  and layout/images are not reproduced — labeled in the dialog.

Pure Rust, own UI engine, no webview, no telemetry. Screenshot
QA: `cargo run -p crabby-browser -- --render out.png --theme
light|dark|glass --page print|find|reader|historysearch|menu|picker-select|picker-color|picker-file`.
