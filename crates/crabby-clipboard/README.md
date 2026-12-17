# Crabby Clipboard

Standalone clipboard-history app for the Crabby suite:
capture on demand or poll-while-open, kind detection
(URL/email/path/colour/number/code/text), search, pins,
dedupe, and sensitive-entry masking — on the shared Crabby
UI engine (own platform/render/text/theme crates, pure Rust,
no frameworks, no webview, no new dependencies, no emojis).

The crate is intentionally standalone for now: it carries its
own empty `[workspace]` table so it builds without touching
the root workspace. Suite integration only needs to add
`crates/crabby-clipboard` to the root members list (and drop
that table and this crate's `Cargo.lock`).

## Run

```sh
cargo run --manifest-path crates/crabby-clipboard/Cargo.toml
cargo run --manifest-path crates/crabby-clipboard/Cargo.toml -- --demo
cargo run --manifest-path crates/crabby-clipboard/Cargo.toml -- --store ~/clipboard.crabby
cargo run --manifest-path crates/crabby-clipboard/Cargo.toml -- --theme glass --render out.png
```

Capture/copy go through the platform clipboard
(`request_clipboard_text` / `set_clipboard_text`). Search
supports words (AND), `kind:url` and `#pin`. Ctrl+F search,
Up/Down select, Enter copy, Ctrl+P pin, Delete removes.
The detail pane previews the selected transform (or its
refusal for sensitive entries) before Apply adds a new
entry; Insights shows the kind breakdown, most-copied
entries and retention with a prune-now action.

## Privacy and honest limits

- Entries that look like secrets (known token prefixes,
  JWTs, private keys, Luhn-valid card numbers, high-entropy
  tokens, `api_key = ...` shapes) are masked in lists,
  excluded from search content matching, and **never
  written to the store file**. Reveal is explicit per entry.
- Detection is heuristic and cannot catch everything. The
  store file is plain text; point `--store` somewhere
  private.
- No background watcher service: Capture is on-demand and
  Watch polls only while the window is open, so copies made
  while the app is closed are not recorded.
- The agent API is a library facade with permissions
  (including a separate sensitive-read permission),
  confirmation for destructive actions, and audit; it is
  not a network endpoint until a suite agent bus with caller
  authentication exists.

## Core (`src/lib.rs`)

- `model` — entries, classification, sensitive detection,
  history with dedupe/pin/cap/search, relative times, demo
  seed (fake token, labelled, shows masking).
- `persist` — strict line-oriented store, atomic save,
  sensitive entries withheld.
- `agent` — semantic facade: masked list/search, audited
  sensitive reads, add/delete/clear behind permissions +
  confirmation.
- `png` — dependency-free PNG writer for screenshot QA.

## Tests

```sh
cargo test --manifest-path crates/crabby-clipboard/Cargo.toml
```
