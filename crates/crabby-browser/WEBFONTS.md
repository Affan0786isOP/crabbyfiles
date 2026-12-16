# Crabby Browser webfonts design

Status: **fetch/decode/render slice implemented** for WOFF and
TTF/OTF (`src/webfonts.rs` decode + matching,
`Document::load_webfonts` in `src/engine.rs`, measure/paint
plumbing through `Paint::Text.webfont`, shell rasterization in
`src/main.rs`). A page declaring `@font-face` gets its fonts
fetched as subresources (cookies/cache/third-party rules via
the binary fetch path), WOFF unwrapped by the own zlib inflate,
TTF/OTF handed to `crabby-text`, and text measured *and*
rasterized with the serving face, per-codepoint fallback for
uncovered glyphs. Caps: 16 faces, 2 MiB encoded each, 8 MiB
decoded. Failures are recorded per family and noted in the
page banner; text keeps the fallback stack.

Still not done, labeled in the note when hit:

- **WOFF2**: needs Brotli (options below). WOFF2 sources are
  skipped by format hint/extension without downloading; a
  WOFF2-only face fails honestly. Most `@font-face` rules list
  WOFF/TTF fallbacks, which are used instead.
- **`local(...)`** sources are not resolved against system
  fonts yet; a local-only face fails honestly, other sources
  in the same rule are still tried.
- **CORS** is not enforced for cross-origin fonts (the engine
  has no CORS anywhere yet); Google Fonts sends `*`, so this
  only matters for non-CORS self-hosting that real browsers
  would block.
- Variable-font instance selection: a variable face renders at
  its default instance; weight matching still picks the face.
- `font-display` is parsed and retained; loading is synchronous
  before first paint, so there is no FOUT/FOIT window.

The rest of this document is the original design the slice was
built from, kept for the WOFF2 decision and the reasoning.

## What already exists to build on

- `crabby-text` parses TrueType/OpenType from bytes
  (`Font::load(Vec<u8>)`, `.ttc` faces, CFF-flavored `.otf`),
  reads `cmap` coverage, family names, advances, outlines, and
  rasterizes glyphs. Variable fonts (`fvar`/`gvar`/HVAR) are
  supported. That covers TTF/OTF webfonts with no new decoder.
- `crabby-text::fallback::FontDatabase` resolves codepoints to
  faces by coverage and shapes mixed-script runs, but it is
  built around system font directories (`add_file`, `scan_dir`)
  and family *preference substrings*, not per-document faces.
- The browser engine already has the subresource machinery:
  `fetch_binary_from` (file/data/http/https, redirects, cookies,
  HTTP cache, third-party rules, size caps) and the cookie/cache
  layer in `netstate.rs`. Font fetches must go through it so
  privacy settings and caching apply identically.
- `src/gzip.rs` has an own DEFLATE inflate with checksum
  verification. That is exactly what WOFF (zlib-compressed SFNT
  tables) needs.
- Layout measures text through a callback
  (`Measure = Fn(&str, size, bold) -> f32`) and paint carries
  `Paint::Text { font_family, bold, italic, monospace, .. }`.
  The shell currently draws every run with one UI font.

## The three gaps, in dependency order

### 1. Decoding: WOFF yes, WOFF2 not yet

- **TTF/OTF**: hand bytes to `Font::load`. Done, modulo caps.
- **WOFF**: parse the WOFF header/table directory, inflate each
  compressed table with the existing DEFLATE, reassemble an
  SFNT, hand to `Font::load`. A few hundred lines, own code,
  testable against a fixture font. This is the next slice.
- **WOFF2**: needs Brotli decompression plus the WOFF2-specific
  transform reconstruction (glyf/loca/hmtx transforms). There is
  no Brotli decoder in the tree and the dependency policy
  (pure-Rust audited crates only, justification + pin +
  cargo-audit per dep) makes "just add a crate" a decision, not
  a default. Options, in preference order:
  1. Write an own Brotli decoder (RFC 7932). It is a large but
     well-specified format; the static dictionary is the painful
     part (120 KB table, generated). Realistically a multi-day
     slice with its own fuzz-ish tests.
  2. Audit a pure-Rust Brotli crate under the dependency policy
     and pin it. Faster, but adds the first compression
     dependency to a deliberately dependency-light tree.
  3. Keep skipping WOFF2 and use the author's WOFF/TTF fallback
     sources. Most `@font-face` rules list several formats;
     `FontFace::preferred_source()` already ranks decodable
     formats ahead of WOFF2 for exactly this reason. Google
     Fonts serves WOFF2-only to modern UAs, so this option alone
     leaves the most common webfont source unloaded -- acceptable
     as a labeled limit, not as the end state.

  Recommendation: ship WOFF + TTF/OTF first (covers self-hosted
  fonts and older stacks), then decide Brotli own-vs-crate with
  real usage data. Until then the banner note stays honest for
  WOFF2-only pages.

### 2. Loading: per-document faces, matched on demand

- `Document::load_webfonts()` modeled on `load_images()`:
  collect `font_faces()` from inline + external sheets, resolve
  each preferred source against the document base (external
  sheets resolve against the sheet URL -- that needs the sheet
  URL retained on `StyleSheet`, a small change), fetch via
  `fetch_binary_from` with caps (16 faces, 2 MiB each), decode,
  and store `HashMap<family-lowercase, Vec<LoadedFace>>` on the
  document. Failures are recorded and noted, never faked.
- `local(...)` sources resolve against system fonts by family
  name through `FontDatabase` instead of fetching.
- Only load faces the page actually uses: match
  `font-family` stacks seen in computed styles against declared
  faces (`webfonts::match_font`, weight/style/unicode-range
  aware) before fetching, so a page declaring 40 faces for
  other pages' benefit does not download all of them. The
  simple version loads every declared face under the cap; the
  used-only version needs a style walk, which layout already
  does -- collect used (family, weight, italic) triples during
  a pre-layout pass.
- CORS: real browsers require `Access-Control-Allow-Origin` for
  cross-origin fonts. The engine does not enforce CORS anywhere
  yet; fonts are the first place it becomes user-visible
  (Google Fonts sends `*`, so it works either way). Decide with
  the fetch slice: enforce for fonts only (spec-correct, may
  break non-CORS self-hosting that currently "works" by not
  loading at all), and label it in the note when blocked.
- `font-display` (`swap`/`block`/`fallback`/`optional`): our
  load is synchronous before first paint, like images, so there
  is no FOUT/FOIT window to manage. `optional` can be honored
  by skipping faces that would need a network fetch when the
  page is already slow -- only meaningful once loading is async.
  Parsed and retained today; no behavior yet.

### 3. Rendering: measure and paint must agree

This is the part that must not land half-done: if paint uses a
webfont but layout measured with the UI font, text overflows
its boxes and wraps wrong.

- Extend the measure callback to take the family stack and
  italic flag: `Fn(&str, size, bold, italic, &[String]) -> f32`.
  The shell resolves the stack against the document's loaded
  faces (then system fallback) and measures with the real face;
  tests keep `approx_measure` with the extra parameters ignored.
- The shell's `Text` glyph cache is keyed by `(char, size)`;
  it becomes `(face_id, char, size)`, with per-document faces
  registered alongside the UI font. Bold/italic: prefer a real
  face at that weight/style (`match_font` scoring); synthesize
  (double-strike bold, shear italic) only when no face matches,
  as today.
- Per-codepoint fallback inside a run: a webfont rarely covers
  every script on the page. Runs should split by coverage
  (`Font::has_glyph`) with fallback to the next family in the
  stack, then system fonts -- the same shape as
  `FontDatabase::shape`, but the database needs a
  document-faces-first mode. Extending `FontDatabase` with
  `add_font(Font, family_override)` and a resolution order is
  cleaner than a second matcher in the browser crate.
- Variable fonts: `font-weight: 100 900` ranges already parse.
  Selecting an instance by weight needs `crabby-text` variable
  support wired through the same face registry (axis values per
  run). Defer until static faces render; treat a variable font
  as its default instance meanwhile, labeled.

## Security / robustness rules for the fetch slice

- Same caps discipline as images/scripts: face count, bytes per
  face, decoded glyph count; a hostile font must not hang layout
  (the text crate's parsers are bounds-checked, but add a
  load-time timeout-by-size, not wall clock, to stay
  deterministic in tests).
- No font is ever loaded from a `javascript:` or non-http(s)/
  file/data URL; `data:` fonts are allowed (common for icon
  fonts) with the same byte cap.
- Fonts are document-scoped: never installed system-wide, never
  persisted to the profile, dropped with the tab's document.
- Third-party cookie/cache rules apply via the existing
  subresource path; a font fetch must not become a tracking
  side channel beyond what images already are.

## Test plan for the fetch slice

- WOFF decode fixture (a small OFL font subset, checked in as
  hex like the render crate's other fixtures) -> glyph advance
  and raster assertions.
- Engine test: `@font-face` with a `data:` TTF, assert the face
  loads, the note flips from "not fetched yet" to loaded, and
  layout width changes vs fallback.
- Screenshot fixture (`--page webfont`) in Light/Dark/Glass,
  with a visibly distinct display face so the screenshot proves
  the webfont rendered, plus a WOFF2-only rule proving the
  honest fallback note.
