# Crabby Browser

A browser shell on Crabby's own pure-Rust UI engine (own
platform/render/text/theme crates, no frameworks, no webview, no
emojis — every icon is drawn vector geometry). Windows-familiar
layout (tab strip, toolbar, bookmarks bar, status bar) with
Crabby's navy/crab/paper identity and Light/Dark/Glass themes.
Glass applies to chrome only; menus, find bar, reader and dialogs
are opaque overlays.

## Honest scope (P1)

Real today:

- Tabs: open/close/pin/duplicate/move, per-tab back/forward
  stacks, zoom, restore-closed, session serialize/deserialize.
- Address bar: URL parsing/normalization (bare domains,
  localhost/IPs, default-port stripping, dot-segment resolution,
  userinfo dropped), search fallback (DuckDuckGo/Google/Bing),
  `crabby://` internal pages, `javascript:`/`data:` refused,
  HTTPS-only upgrade, history/bookmark suggestions model.
- History (dedupe, visit counts, search, prune, top sites),
  bookmarks (folders, star toggle, Netscape HTML import/export),
  downloads list state machine (pause/resume/cancel/progress/ETA,
  safe filenames).
- Find-in-page (case options, wrap-around, "n of m").
- Reader-mode text extraction from supplied HTML (heuristic:
  drops script/style/chrome subtrees, paragraphs from block tags).
- Privacy settings model (tracking protection levels, third-party
  cookies, Do Not Track, HTTPS-only, clear-on-exit, search
  engine) with config-string roundtrip, and clear-data with a
  counted report. Cookie/cache stores are modeled counters until
  the engine owns real ones.
- Internal pages rendered by the shell: start (hero, search,
  shortcut tiles, engine-status and privacy cards), history,
  bookmarks, downloads, settings, about; menu, find bar,
  clear-data dialog, reader overlay.

**Not yet: a web engine.** Nothing fetches or renders web pages.
External URLs are recorded in the tab/history and open on an
explanatory page — no fake render. Building Crabby's own
HTML/CSS/JS engine is the long-term work this shell is shaped
for; reader extraction currently runs on a bundled sample
article, labeled as such in the UI.

## Run

```sh
cargo run --manifest-path crates/crabby-browser/Cargo.toml -- [--theme light|dark|glass] [URL]
cargo run --manifest-path crates/crabby-browser/Cargo.toml -- --once
# Headless screenshot QA (seeds demo data, 1280x800 PNG):
cargo run --manifest-path crates/crabby-browser/Cargo.toml -- \
  --render out.png --theme glass --page settings
# --page: start|history|bookmarks|downloads|settings|web|about|menu|find|clear|reader
```

Keys: Ctrl+T/W/L/F/D/H/J, Ctrl+Tab, Ctrl+1..9, Ctrl+Shift+T
restore closed, Alt+Left/Right, Ctrl +/-/0 zoom, F5 reload.

## Layout

- `src/url.rs` — address parsing/normalization, internal pages.
- `src/session.rs` — tabs and session restore format.
- `src/library.rs` — history, bookmarks, downloads.
- `src/agent.rs` — semantic agent facade: tabs/bookmarks/
  downloads reads, audited history reads behind their own
  permission, control + erasure behind confirmation.
- `src/tools.rs` — find-in-page, reader extraction, privacy,
  clear-data, suggestions.
- `src/png.rs` — zero-dependency PNG encoder for `--render`.
- `src/main.rs` — GUI shell on the engine crates.

The library itself has no dependencies; only the binary uses the
engine crates.

## Agent API

`src/agent.rs` is a semantic facade for agents/automation,
following the suite pattern: explicit permissions, confirmation
for control actions, and an audit entry for every control attempt
and sensitive read. Browsing history needs its own
`can_read_history` grant (default off, always audited); erasing
history or browsing data always requires explicit confirmation;
privacy settings are read-only (never agent-writable). Opening a
tab records the address on the no-engine page, exactly like the
GUI: nothing is fetched or rendered, and there is no
start-download verb. Library facade only, not a network service
or MCP endpoint, until a suite agent bus with caller
authentication exists.
