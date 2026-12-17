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
- **Multi-cursor** (`src/multicursor.rs`): Ctrl+Shift+D adds the
  next occurrence of the selection/word, Ctrl+Shift+L selects all
  occurrences, Ctrl+Alt+Up/Down adds a cursor above/below,
  Alt+click adds a caret, Esc collapses. Typing, Enter,
  Backspace/Delete and Left/Right apply at every cursor as one
  undo step; extra selections/carets are painted and the status
  bar shows the cursor count.
- **Code folding** (`src/folding.rs`): bracket blocks (`{}`,
  `[]`, `()`; strings/comments skipped, mismatched closers
  recover), Python/YAML/plain-text indentation, Markdown
  headings, region markers (`#region`, `// region`,
  `<!-- #region -->`, `-- region`, …) and vim `{{{`/`}}}` markers.
  Ctrl+Shift+[ folds at the caret, Ctrl+Shift+] unfolds,
  Ctrl+Alt+[ / ] fold/unfold all, Ctrl+K chord (Ctrl+0 fold all,
  Ctrl+J unfold all, Ctrl+1–5 fold level, Ctrl+[ / ] recursive),
  gutter chevrons toggle, folded blocks show a `+N lines` chip.
  Fold state is per tab/file and persists in the session
  (remembered per path after closing, re-anchored by start-line
  fingerprint when lines move). Vertical caret movement steps
  over folded lines (selections still span hidden text); find,
  go-to-line and outline jumps unfold ancestors, and find /
  replace-all report how many matches sit in folded blocks
  instead of acting on them silently. Lexical, not a parser. The
  module also carries the minimap viewport/click mapping.
- **Snippets** (`src/snippets.rs`): VS Code body syntax
  (`$1`, `${1:default}`, `${1|a,b|}` choices, mirrors, `$0`,
  `$TM_FILENAME` variables, escapes; regex transforms are kept
  literal with a warning, not mangled). Built-ins per language;
  type a prefix (`fn`, `impl`, `for`, `test`, `def`, …) and press
  Tab, then Tab through placeholders.
- **Encoding + line endings** (`src/encoding.rs`): BOM detection
  for UTF-8/UTF-16LE/BE/UTF-32LE/BE, BOM-less UTF-16 heuristic,
  Windows-1252 fallback for legacy files (CJK encodings are not
  guessed). The detected encoding and LF/CRLF/CR ending are shown
  in the status bar and preserved on save — a UTF-16LE PowerShell
  script stays UTF-16LE. Repaired bytes and unrepresentable
  characters are reported, never silent.

- **Session + recovery** (`src/session.rs`): theme, font size,
  outline visibility, open tabs (path, caret, scroll), recent
  files and the unsaved text of dirty tabs are kept in a
  per-user session file (atomic tmp+rename writes, refreshed
  every 10s while running and on quit) and restored on launch —
  a crash or accidental quit recovers unsaved buffers, clearly
  labelled "not yet saved to disk" (recovery is not autosave;
  the file on disk changes only when you save). Recovery copies
  cap at 2 MiB per tab and 16 MiB in total, tabs at 128, and
  the session file itself at 40 MiB in both directions, so a
  crafted or runaway file cannot make restore allocate or
  reopen files without bound. Control characters are escaped
  in the file, non-UTF-8 Unix paths round-trip losslessly, and
  only absolute config/home roots are honoured for the default
  location. `SessionState::save_to`/`load_from` provide an
  atomic owner-only (0600 on Unix) write and a capped read;
  the GUI still writes via its own tmp+rename, so wiring it to
  `save_to` is the follow-up for end-to-end 0600. Tabs restore
  only when no files are
  named on the command line; settings/recent always restore.
  `CRABBY_EDIT_SESSION=<path>` relocates the file,
  `CRABBY_EDIT_SESSION=off` disables persistence. Collapsed folds
  restore per tab and per file path. The global find-bar state
  (open, query, replacement, case/whole-word options, and the
  current match when its offset is still a match in the restored
  tab) also restores — note that puts the search query and
  replacement text on disk in the per-user session file, where
  they can outlive the tab they were searched in (the same file
  already holds unsaved buffer text; `CRABBY_EDIT_SESSION=off`
  disables all persistence). Undo history is not restored.
- **External changes**: files changed on disk by another program
  are detected (mtime+size, checked every 2s); clean tabs reload
  in place keeping caret/scroll, dirty tabs warn once per change
  and keep your edits (Save overwrites).
- **Language server** (`src/lsp.rs`, opt-in via
  `CRABBY_EDIT_LSP_CMD="rust-analyzer"`; nothing spawned by
  default, no server bundled): diagnostics squiggles + Problems
  panel, Ctrl+Space completion, Ctrl+K Ctrl+I hover, F12 go to
  definition, Shift+F12 find all references (bottom panel with
  file:line + source preview per row, sorted/de-duplicated,
  Up/Down + Enter or click to jump, Esc closes), F2 rename
  symbol (prepareRename when the server offers it, modal prompt
  seeded with the placeholder; the returned WorkspaceEdit —
  `changes` or `documentChanges` — is validated against every
  affected file before any tab changes, closed files open as
  tabs, and every touched tab is left dirty/unsaved, one undo
  step each: rename never writes to disk by itself, and file
  create/rename/delete operations in an edit are refused by
  name), Shift+Alt+F format selection/document as one undo
  step. Only capabilities the server actually offers are used;
  code actions/semantic tokens are not implemented and not
  advertised.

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
