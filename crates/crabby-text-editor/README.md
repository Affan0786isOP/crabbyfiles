# Crabby Text Editor

Standalone tabbed editor on the Crabby UI engine (own
platform/render/text/theme crates, pure Rust, no frameworks,
no webview). Syntax highlighting, find/replace, undo/redo, Ctrl+G go-to-line
(`42` or `42:7`, clamped, with a toolbar button), Light/Dark/Glass
themes (Theme button cycles all three);
the library half (`src/lib.rs`) is pure logic, unit-tested
headlessly, and `src/main.rs` is presentation + input.

```sh
cargo run -p crabby-text-editor -- [FILE...]
```

- **Outline sidebar** (toolbar `Outline`, Ctrl+Shift+O): lexical
  symbol list — functions/types/impls (Rust), def/class (Python),
  function/class/interface/arrow consts (JS/TS), Go funcs/types,
  C/C++ types, shell functions, Markdown headings, TOML/YAML/JSON
  sections, CSS selectors. Kind badge + line number per row,
  current symbol highlighted, click to jump, wheel scrolls.
  Line-shape based, not a parser — labelled as such in the UI.
- **Minimap strip**: whole-file density bars (code/comment/heading
  colours), viewport box and caret marker; click or drag to scroll.
  Model: `src/outline.rs` (`Document::outline`, `minimap_rows`).
- Themes cycle Light → Dark → Glass (`Theme` button,
  `CRABBY_EDIT_THEME=light|dark|glass`).

## Agent API

`src/agent.rs` is a semantic agent facade (suite pattern:
explicit permissions, confirmation, audit; library only, no
MCP/network transport). Default grant is read-only tab
metadata; document bodies and in-document search need the
separate `can_read_body` grant (audited with counts only —
audit details never carry body text, queries or
replacements). Editing is in-memory and undoable under
`can_control`; writing to disk needs the separate `can_save`
grant plus explicit confirmation on every call, and save-as
never overwrites another existing file. No delete/rename/
run/format verbs — see `actions()` for the full catalog.
