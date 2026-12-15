# Crabby Text Editor

Standalone tabbed text editor (Phase 3 suite app) on the Crabby UI
engine: own platform/render/text/theme crates, pure Rust, no
frameworks, no webview, no new dependencies.

![Crabby Text Editor](screenshot-text-editor.png)

## Run

```sh
cargo run -p crabby-text-editor -- [FILE...]
```

Files can also be dropped onto the window. Opening an already-open
file focuses its tab instead of duplicating it.

## Features

- Tabs with dirty dots, close buttons, per-tab scroll/caret state,
  unsaved-changes guard on close/quit (close again to discard)
- Syntax highlighting (lexical, hand-written tokenizer): Rust,
  Python, JavaScript, TypeScript, JSON, TOML, Markdown, Shell, C,
  C++, Go, HTML, CSS, YAML — keywords, strings, line + block
  comments, numbers, types, functions/macros, JSON/TOML/YAML keys
- Find & replace card: live match count, all-match highlighting,
  case-sensitive (`Aa`) and whole-word (`W`) toggles, replace one /
  replace all (one undo step)
- Editing: undo/redo with typing coalescing, auto-indent, smart
  Home, word movement/deletion, duplicate/delete line, indent /
  outdent selection, line-comment toggle, mouse selection,
  double-click word select, clipboard, drag-and-drop open
- Light/dark themes, adjustable font size, line numbers, current
  line highlight, status bar (Ln/Col, selection, language, words)

## Shortcuts

| Keys | Action |
|---|---|
| Ctrl+N / Ctrl+T | New tab |
| Ctrl+O / Ctrl+S / Ctrl+Shift+S | Open / Save / Save as (path prompt) |
| Ctrl+W / Ctrl+Q | Close tab / Quit (guards unsaved changes) |
| Ctrl+Tab / Ctrl+Shift+Tab | Cycle tabs |
| Ctrl+F / Ctrl+H, F3 / Shift+F3 | Find / Replace, next / previous match |
| Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y | Undo / Redo |
| Ctrl+A / C / X / V | Select all / Copy / Cut / Paste |
| Ctrl+/ | Toggle line comment |
| Ctrl+D / Ctrl+Shift+K | Duplicate line / Delete line |
| Ctrl+= / Ctrl+- | Font size |
| Tab / Shift+Tab | Indent / outdent (4 spaces) |

## Honest limitations

- Open/Save-as use a path prompt, not a native file dialog yet.
- Documents are held as one `String` (CRLF normalised to LF on
  open, saved as LF); binary files are refused. Fine for
  Notepad-class files, not a multi-GB log viewer.
- Highlighting is lexical, not a parser (no semantic tokens/LSP).
- No word wrap, minimap, split view, or multi-cursor yet.

## Headless QA hooks

```sh
CRABBY_EDIT_DEMO=1 CRABBY_EDIT_RENDER=/tmp/out.ppm cargo run -p crabby-text-editor
CRABBY_EDIT_THEME=light   # initial theme (default dark)
cargo test -p crabby-text-editor   # editing/find/highlight/tabs logic
```

The logic half (`src/lib.rs`) has no GUI dependencies and is fully
unit-tested; `src/main.rs` is presentation + input only.
