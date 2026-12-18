# Crabby Search

Spotlight-like unified search overlay for the Crabby suite:
apps, files, settings, actions, calculator and clipboard in
one keyboard-first list with fuzzy ranking, recents/frequents
(frecency), a preview pane, and a semantic agent API — on the
shared Crabby UI engine (own platform/render/text/theme
crates, pure Rust, no frameworks, no webview, no new
dependencies, no emojis; Light/Dark/Glass with glass chrome
only and opaque preview paper).

The crate is intentionally standalone for now: it carries its
own empty `[workspace]` table so it builds without touching
the root workspace. Suite integration only needs to add
`crates/crabby-search` to the root members list (and drop that
table and this crate's `Cargo.lock`). Full design and honest
limits: `docs/SEARCH_OVERLAY.md`.

## Run

```sh
cargo run --manifest-path crates/crabby-search/Cargo.toml
cargo run --manifest-path crates/crabby-search/Cargo.toml -- --demo
cargo run --manifest-path crates/crabby-search/Cargo.toml -- --store ~/search-history.crabby
cargo run --manifest-path crates/crabby-search/Cargo.toml -- --clipboard-store ~/clipboard.crabby
cargo run --manifest-path crates/crabby-search/Cargo.toml -- --index-cache ~/crabby-search-index.bin
cargo run --manifest-path crates/crabby-search/Cargo.toml -- --theme glass --query terminal --render out.png
```

Type to search. Prefixes scope results: `app:` `file:` `set:`
`act:` `clip:`, `>` for actions, `=` for calculator (bare
math like `128*46` works too). Up/Down select, Enter runs,
Tab cycles category, Ctrl+1-9 quick-runs, Ctrl+Z undoes,
Esc clears then closes. Destructive actions need a second
Enter to confirm.

## Honest provider status

Every result carries its source label in the UI; nothing
pretends to be wired when it is not.

| Provider | Status today |
|---|---|
| Apps | Catalog of Crabby suite apps. No OS installed-apps scan; launching needs Crabby Shell integration (Enter explains). |
| Files | **Live bounded scan** of home document folders (depth 3, 4000 entries, names + metadata only) or `--scan-root` by default; with `--index` / `--index-cache PATH` the **persistent CrabbyFiles index** (crawl once, mtime-pruned incremental update, operator + content search: `ext:` `size:` `modified:` `path:` `kind:` `content:`, ranked by name/content/recency, capped at 60k entries / 2k content docs for the overlay, truncation reported). Demo mode uses a labelled fixture. Opening needs shell/CrabbyFiles integration. |
| Settings | Catalog of 21 settings pages with `crabby-settings://` deep links (shell resolves; overlay Enter explains until shell-hosted). |
| Actions | Theme switching and clear-recents work now (clear is undoable). System actions (lock, sleep, empty trash…) are catalog-only. |
| Calculator | Fully real: own evaluator, Enter copies the result. |
| Clipboard | **Live Crabby Clipboard store** with `--clipboard-store PATH` (loaded once at startup, read-only, never rewritten; body-text matching; copy-back works). Sensitive-looking entries are excluded entirely — never shown, searchable, or copyable from Search. Crabby Clipboard has no default store path, so without the flag the provider is honestly not wired and shows no entries; `--demo` uses labelled demo entries. Restart the overlay to refresh after copying new entries. |

There is no global hotkey or background indexer/watcher yet;
the scan/index happens once at startup (indexing is
synchronous, with progress/cancellation in the library API,
and a failed update keeps serving the previous index). The agent API
is a library facade with permissions (query / execute /
clipboard / sensitive), confirmation for destructive actions,
audit, and undo — not a network endpoint.

## Core (`src/lib.rs`)

- `model` — categories, items, provider trait, fuzzy scoring
  with match highlighting, multi-token AND, frecency history
  with persistence, ranked engine, query prefixes.
- `providers` — apps/settings/actions catalogs, calculator,
  clipboard (live store/demo/injected/not-wired), files (live scan or
  fixture), each with an honest `SourceStatus`.
- `file_search` — indexed files provider over the persistent
  `crabby-core` index (open-or-build with cache validation,
  incremental/full refresh, ranked operator/content search,
  fuzzy fallback) plus saved searches (named queries, atomic
  line-format persistence).
- `explain` — Search Leap-3: query explanation (scope/terms/
  phrases/exclusions/operators), category grouping + facet
  counts, bounded result pagination, and typo-correction
  suggestions drawn only from candidate titles. Model only;
  overlay/agent wiring is owed (no UI surface changed).
- `calc` — arithmetic evaluator (`+ - * / % ^`, parens,
  percent, `pi`/`e`, sqrt/abs/round/floor/ceil/ln/log10/trig).
- `agent` — semantic facade: query/execute/undo behind
  permissions, clipboard withholding + sensitive masking,
  destructive confirmation, audit; catalog executes report
  `wired: false` instead of claiming success.
- `png` — dependency-free PNG writer for screenshot QA.

## Tests

```sh
cargo test --manifest-path crates/crabby-search/Cargo.toml
```
