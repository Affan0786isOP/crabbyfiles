# Shared suite-ui: migration guide

`crates/crabby-suite-ui` is the single shared copy of the suite
window chrome and PNG encoder. It was extracted from the
byte-identical `chrome.rs` (637 lines) and `png.rs` copies in
Calculator, Clock, Clipboard and Paint, plus the PNG-only copies
in Notes, Calendar and Browser. Those seven crates are migrated, and Recipe A is now complete:
Launcher, Lock, Login, Notifications, Quick Settings, Search,
Widgets and WM followed (Widgets' local `Hits::mark/clip_from`
was ported into the shared chrome first). No crate carries its
own `chrome.rs`/`png.rs` file any more. This guide remains for
Recipes B and C. Pure Rust, no external dependencies,
no emojis (icons are drawn vector shapes).

## What the crate provides

- `crabby_suite_ui::chrome` — glyph-cached `Text`, the navy /
  crab-orange / paper `Pal` palette in Light/Dark/Glass
  (`palette`, `theme_from_str`, `theme_name`), drawn `crab_mark`,
  `draw_titlebar` (theme switcher, hit ids `theme:light|dark|glass`),
  `draw_statusbar`, `draw_background`, `panel`, `card`, `button`
  (`Btn`), `tab_strip` (hit ids `tab:<index>`), `chip`,
  `status_pill` (`PillTone::{Neutral,Accent,Good,Warn,Danger}`),
  `search_bar`, `dialog_rect` / `draw_dialog` (dim backdrop +
  opaque panel in every theme), `heading`, and the `Hits`
  click-hit registry (topmost hit wins).
- `crabby_suite_ui::png` — `encode_png_argb` / `encode_png_rgba`:
  per-row filter choice + fixed-Huffman DEFLATE with greedy LZ77
  (the former Browser/Calendar encoder, generalized to RGBA).
  Decoded pixels are identical to the old stored-DEFLATE copies;
  encoded bytes are smaller. Do not assert on exact PNG bytes or
  file sizes in tests — decode and compare pixels.
- Flat re-exports at the crate root for the common names.

Glass rule (suite-wide): only chrome is translucent. Content
surfaces that carry reading material (paper, canvas, display,
dialog) stay opaque in every theme. `palette(Glass).paper` and
`draw_dialog` enforce this; keep it that way.

## Recipe A: crate with its own `chrome.rs` / `png.rs` files

This is exactly what the seven migrated crates did; behaviour
and public API are unchanged.

1. Add to the crate's `Cargo.toml`:
   `crabby-suite-ui = { path = "../crabby-suite-ui" }`
2. In `src/main.rs`, replace `mod chrome;` with
   `use crabby_suite_ui::chrome;` and delete `src/chrome.rs`.
   All `chrome::…` call sites keep working unchanged.
3. In `src/lib.rs`, replace `pub mod png;` with
   `pub use crabby_suite_ui::png;` and delete `src/png.rs`.
   `crate::png::…`, `<crate>::png::…` and the existing
   `pub use png::{encode_png_argb, …}` re-exports keep working.
4. Fix any copy that described the old encoder (search for
   "stored-deflate") — Paint's docs/status text were updated.
5. Optionally adopt the newer helpers where they replace inline
   code pixel-identically (Clipboard's search field and DEMO
   DATA badge now use `chrome::search_bar` /
   `chrome::status_pill(.., PillTone::Accent)`).

## Recipe B: PNG encoder inlined in `lib.rs`

Backup, DevMgr, DiskMgr, EventViewer, Firewall, Mail, Recovery,
Security, Services, Store and Task Manager each define
`pub fn encode_png_argb` inside `lib.rs` (with local
crc32/adler32/deflate helpers).

1. Add the `crabby-suite-ui` path dependency.
2. Delete the local encoder and its private helpers; add
   `pub use crabby_suite_ui::png::encode_png_argb;`
   (plus `pub use crabby_suite_ui::png;` if callers use a
   `png::` path).
3. Keep the crate's own PNG tests — they should still pass,
   since they decode/compare pixels. Drop or relax any
   exact-size assertions (output is now compressed).

## Recipe C: inline chrome in `main.rs` (the careful one)

Every other GUI crate (Archive, Backup, Browser, Calendar,
DevMgr, DiskMgr, EventViewer, Firewall, Image Viewer, Mail,
Media, Notes, PDF, Recovery, Security, Services, Shell, Store,
Task Manager, Terminal, Text Editor, and the explorer `app`)
carries its own `Text`/`Pal`/`palette`/title-bar code inline
in `main.rs`. These are **not** byte-identical to
`chrome.rs`: title heights differ (52 vs 54), palettes have
app-specific fields, and some title bars carry extra controls.
Migrate one app at a time and screenshot-diff all three themes:

1. Add the dependency; import `chrome::{Text, Hits, …}` and
   delete the local `Text` first (it is the most uniform piece).
2. Map the local palette onto `chrome::Pal`. If the app needs
   extra colours, keep a small app-local struct holding only
   those, built from `chrome::palette(kind)` — do not fork `Pal`.
3. Replace title/status bars with `draw_titlebar` /
   `draw_statusbar` only if the layout matches; apps with extra
   title-bar controls keep their bar but should reuse
   `crab_mark`, `button`, `status_pill`, `search_bar` and
   `draw_dialog` inside it.
4. Preserve hit-id strings (`theme:…`, `tab:…`, app ids) so
   keyboard/agent actions keep working.
5. Verify: `cargo test -p <crate>`, then `--render` screenshots
   in Light, Dark and Glass before/after; pixels should match
   except where a deliberate visual change was agreed.

## Rules

- Never copy `chrome.rs`/`png.rs` into a new crate; depend on
  `crabby-suite-ui` from day one.
- New shared widgets land in `crabby-suite-ui` with a render
  test in all three themes (see `chrome::tests`), then get
  adopted by at least one app in the same change.
- App-specific drawing (canvas, charts, message lists) stays in
  the app; suite-ui is chrome, not a widget framework.
- App icons come from `crabby_suite_ui::icons` (`IconGlyph`,
  `draw_app_tile_icon`, `SUITE_ICONS`): one distinct glyph+tint
  per suite app, never an emoji. Generated SVGs for installers
  and `.desktop` files live in `assets/icons/suite/`; regenerate
  with `cargo run -p crabby-suite-ui --example gen-suite-icons`
  after changing the catalog (a launcher test cross-checks the
  catalog against the suite registry).
