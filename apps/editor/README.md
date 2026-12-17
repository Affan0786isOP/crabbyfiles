# Crabby Editor

Tabbed text and code editor on the Crabby suite's own UI
engine, in pure Rust. Tier 2 standalone app; manifest:
`apps/editor/app.toml` (schema: `docs/APP_MANIFEST.md`), crate:
`crates/crabby-text-editor`, binary today:
`crabby-text-editor` (target package id `crabby-editor`).

## What it does

- Tabs with syntax highlighting (Rust, Python, JavaScript,
  TypeScript, JSON, TOML, Markdown, shell, C, C++, Go, HTML,
  CSS, YAML), plain and regex find/replace, go-to-line, soft
  word wrap, multi-cursor editing, code folding, a lexical
  outline sidebar with minimap, VS Code-style snippets and a
  command palette, in Light/Dark/Glass themes.
- Encoding and line endings are detected (UTF-8/16/32 with or
  without BOM, Windows-1252 fallback; LF/CRLF/CR) and preserved
  on save; damaged bytes are reported, never silent.
- Atomic saves shared by the GUI and the agent facade, with
  symlink resolution, dangling-symlink and read-only refusal,
  and a bound overwrite confirmation for save-as.
- Per-user session restore (tabs, caret/scroll, recent files,
  find state) and recovery of unsaved buffers after a crash —
  recovery is not autosave; disk changes only on save.
- Opt-in language-server client (`CRABBY_EDIT_LSP_CMD`):
  diagnostics, completion, hover, definition, references,
  rename and formatting against a user-configured server.
- Chrome localized en/fr/de/es (`--locale` >
  `CRABBY_EDIT_LOCALE`/`CRABBY_LOCALE` > `CRABBY_LANG` >
  `LC_ALL` > `LANG`; an invalid `--locale` exits 2); document
  content and status messages stay untranslated.
- Agent verbs behind a permission-, confirmation- and
  audit-gated library facade; document bodies need a separate
  grant and are never readable by read-only callers. Not a
  network endpoint.

## Honest limits

- Not an IDE: no debugger, no bundled language server, and
  nothing is spawned unless the user configures one.
- Outline and folding are lexical, not parser-based; CJK
  encodings are not guessed.
- File associations in the manifest are proposed pending
  owner confirmation, not registered with any OS, and claim
  no default handler.
- Unsigned and not yet released as a standalone download.

Full feature and limit detail: `crates/crabby-text-editor/README.md`.
