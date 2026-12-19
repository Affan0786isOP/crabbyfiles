# Crabby Paint

Standalone layered drawing app for the Crabby suite:
pencil, soft/hard brush, spray, eraser (transparency on upper
layers), flood fill, gradient, line/rectangle/rounded/
ellipse/triangle/star shapes, rectangular selection with
copy/cut/paste/crop and content transforms (Select tool:
flip H/V, rotate 90 CW/CCW, free-angle rotate in 15-degree
steps, scale 50%/200% about the centre, skew H/V in 15-degree
steps, eight-handle drag
scaling — corners and edge midpoints, anchored opposite
edge, Shift keeps aspect on corners, preview outline with
a single commit on release, Esc cancels — all with
premultiplied-alpha bilinear resampling, arrow-key nudge
1px / Shift 10px, Ctrl+A select all), layers with visibility/opacity/blend
modes/merge/rename (Image panel, with canvas resize and
recent files), colour palette with hex entry, harmonies and
recent colours, adjustments (invert/grayscale/sepia/blur/
sharpen/emboss/edge/pixelate/auto-levels/brightness/
contrast/saturation/hue/posterize/threshold, destructive
or as non-destructive adjustment layers), flip/rotate,
studio tools in the library/agent API (symmetry painting,
arrow/Bézier shapes, clone stamp, smudge, trim/border,
grid/guide snap, export-preset sizing) and pro tools in the
library/agent API (perspective warp/lens distortion, path
simplify/smooth/text-on-path layout, ordered + extra
error-diffusion dithering, animation frames/onion skin,
seamless tiling, diffusion inpainting, measurement/rulers/
guides; no GUI toolbar tools for these yet), bounded undo/redo, zoom, a Brush dynamics panel (presets plus
opacity/velocity-thinning/taper/stabilizer/spacing sliders,
fill tolerance and gradient angle, wired into the live stroke
path), layered `.crabbypaint` project save/reopen, and flattened
PNG/BMP export — on
the shared Crabby UI engine (own
platform/render/text/theme crates, pure Rust, no frameworks,
no webview, no new dependencies, no emojis).

## Run

```sh
cargo run -p crabby-paint
cargo run -p crabby-paint -- --demo
cargo run -p crabby-paint -- --open photo.jpg
cargo run -p crabby-paint -- --locale es
cargo run -p crabby-paint -- --open art.crabbypaint
cargo run -p crabby-paint -- --theme glass --view dynamics --render out.png
cargo run -p crabby-paint -- --view selection --render out.png
cargo run -p crabby-paint -- --view rotate --render out.png
cargo run -p crabby-paint -- --view zoom --render out.png
```

Headless screenshot states (`--view`, also `CRABBY_PAINT_VIEW`):
dynamics, text, text-edit, text-selected, text-ime, font,
gradient, shapes, layers, selection, picker, adjustment,
a11y-focus, blank (new blank canvas), rotate (free-angle
selection rotation), rotate-doc (document rotated 90
degrees), mask-paint (mask Hide painting
mode), skew (selection skew H), image (canvas resize /
layer rename / recent files panel), i18n-es (Spanish
chrome), and zoom (300% canvas clipped to the viewport), each
driven through the same activation paths as the window.

Open reads PNG/JPEG/GIF/WebP/BMP through the engine decoder,
and `.crabbypaint` projects (detected by magic) with layers,
masks, opacity and blend modes intact. The path field in the
toolbar is used by Open / Save PNG / Save BMP / Save Project.
Text tool: click the canvas and type (Enter = new line,
Ctrl+Enter commits a retained editable text object on the
active layer, Esc cancels); click existing text to select
it, drag to move, double-click (or Enter / Edit) to
re-edit, Delete removes it, blanking it in the editor
deletes it — all undoable. IME composition works in the
entry: platform preedit (XIM / Wayland text-input-v3 /
Windows IMM / macOS marked text) shows underlined at the
caret with the converting clause highlighted and a
candidate popup where the backend supplies one; the IME
commit inserts, Esc cancels the composition only, and
unconverted preedit is never saved into a text object.
Pasted text is normalised (CRLF/CR/Unicode line separators
become one line break, tabs become four spaces, bidi/format
controls are dropped), and Backspace deletes a whole
grapheme cluster (combining marks, flags, ZWJ emoji,
keycaps, Indic conjuncts) rather than half of one.
The font button opens a picker
 over the system family catalog (search with a live match
count, arrow keys, preview rasterized in the chosen face,
Use font to apply; a search with no matches says so, Enter
refuses and keeps the picker open instead of applying a
hidden family, and families omitted from the catalog are
counted in the status line).
Zooming past fit clips the canvas, checkerboard, selection
outline/handles and text overlays to the canvas viewport
(the card area above the zoom controls); pointer mapping
uses the same viewport, so clicks on the tools/palette/
toolbar never land on the canvas underneath. While the
zoomed canvas overflows, pan with Space+drag (canvas
focused), middle-drag, the mouse wheel over the canvas, or
the edge scrollbars (draggable, and Left/Right adjustable
when focused); the pan is clamped so the canvas always
covers the viewport, and Fit/New/Open recentre it.
Ctrl+Z undo, Ctrl+Y redo, Ctrl+S save PNG, `[`/`]` brush size,
D brush dynamics panel, M mask paint cycle, P/B/A/E/G/S/L/R/O/I
tool shortcuts.

## Honest limits

- Text objects are editable (content/position/family/
  size/bold/colour retained per layer, persisted in
  `.crabbypaint` (v3; v1/v2 files still open) with their
  glyph raster so projects
  display identically without the font; re-editing on a
  machine without the family falls back and says so).
  Bold is synthetic, IME composition sits at the entry
  caret in the single chosen face (no mid-text caret, no
  per-glyph fallback — pick a family covering the script
  being composed; the path/hex/font-search fields take
  committed text only), and colour-bitmap families are
  omitted from the font picker
  (they rasterize empty). Brush/eraser paint beneath text
  objects and adjustments do not affect them; merge-down
  and apply-mask bake text into pixels, as does PNG/BMP
  export flattening. Document flip/rotate reposition text
  objects but keep glyphs upright. The chosen family for
  new text persists across sessions (per-OS config dir,
  `crabby-paint/settings.txt`; `CRABBY_PAINT_SETTINGS=<path>`
  relocates it, `=off` disables, demo/render never touch
  it). Settings v2 also persist tool, colours, brush
  radius/dynamics, text size/bold, recent colours and
  recent files (atomic write; v1 files load with defaults).
  The family name is restored at startup and resolved
  lazily on first text entry, so launch never waits on the
  catalog scan; a family that is no longer installed falls
  back and the status line says so. Unsaved changes are
  tracked (status bar shows Unsaved); New/Open/recent over
  a dirty document and PNG/BMP export over an existing
  file need a confirming second click, and export writes
  atomically. Open refuses non-regular files and files
  over 512 MB by metadata size before reading. Chrome
  labels (toolbar, tools, headings) translate to Spanish,
  French and German via --locale >
  CRABBY_PAINT_LOCALE/CRABBY_LOCALE > CRABBY_LANG > LC_ALL >
  LANG (an invalid --locale exits 2); status messages
  remain English. Adjustments apply destructively to the
  active layer or, with the Adjust panel's As layer toggle,
  as non-destructive adjustment layers over everything
  beneath (blend mode, opacity and mask gate the effect;
  neighbourhood and auto-levels kinds recompute over the
  composite beneath; undoable either way). Mouse pressure is 1.0 (the platform layer
  reports no stylus pressure), so pressure dynamics are not
  claimed — velocity thinning, taper and stabilizer are live.
- Selection transforms act on the active layer as a unit:
  pixels, the layer mask, and text objects lying fully
  inside the selection move together (mask cleared to
  reveal at the origin; text repositioned with glyphs
  upright on flip/rotate, rescaled with its raster on
  scale — a size scaled past the 12-96 editor range is
  clamped again on re-edit). Text only partly inside the
  selection stays put rather than being split. The
  transformed bounding box replaces what was under it
  (flips/90-degree rotations/moves are pixel-exact), and a
  transform whose result would leave the canvas is
  refused outright, mutating nothing, rather than
  clipped. Free-angle rotation (15-degree panel steps;
  the model takes any angle, multiples of 90 canonicalise
  to the exact paths) resamples bilinearly in
  premultiplied alpha and composites over its bounding
  box, so anti-aliased edges blend and uncovered corners
  keep the pixels and mask that were there; enclosed text
  orbits the centre with glyphs upright. Drag-handle
  scaling previews the outline only (no live pixel
  preview) and commits once on release; handles clamp
  inside the canvas at a minimum 1x1 and never flip past
  their anchor, edge handles ignore Shift, and text glyphs
  distort under a non-uniform drag (em size follows the
  vertical factor) until re-edit re-renders them. Skew
  H/V (15-degree panel steps; model refuses |angle| >= 80)
  shears pixels and mask bilinearly and moves enclosed
  text centres with glyphs upright. There is still no
  angle entry field or drag-to-rotate handle.
- PNG/BMP export flattens layers (text included); use
  Save Project (`.crabbypaint`, uncompressed v3 with
  checksum; v1/v2 files still open) to keep layers/masks/
  blend/editable text/adjustment layers across
  save/reopen. Save is checked and atomic (synced temp
  file + rename): a document the format cannot store —
  e.g. over 512 text objects on one layer — is refused
  with the reason instead of writing a project that would
  not reopen, and a failed save leaves the previous file
  untouched. A project from a newer format version is
  reported as such. Long layer names/families truncate at
  256 bytes on a character boundary.
- PNG export uses the shared crabby-suite-ui encoder
  (per-row filters + fixed-Huffman DEFLATE, pure Rust). BMP export is 32-bit
  uncompressed.
- The agent API is a library facade with permissions,
  confirmation and a bounded audit trail (1024 entries, with
  a dropped count); it is not a network endpoint until
  a suite agent bus with caller authentication exists.
  Export never overwrites, creates the file owner-only on
  Unix, and removes a partial file on write failure;
  undo/redo are gated facade verbs, so hosts should not
  drive the canvas/history fields directly. Read denials
  are not facade-audited (host bus audit covers calls), and
  the public canvas/history/permissions fields still let a
  host bypass the facade entirely.

## Core (`src/lib.rs`)

- `canvas` — ARGB raster canvas: alpha-blended brush stamps
  and gap-free strokes, spray, shapes, gradient, tolerance
  flood fill, selection regions, adjustments (incl. Gaussian blur, median despeckle, seeded noise, vignette), HSV/harmony
  colour math, BMP encoder, engine decoder import, seeded
  demo artwork drawn with the same primitives. Geometry is
  clipped to the canvas (huge/off-canvas drag boxes and
  stroke endpoints cannot hang painting), non-finite
  coordinates/parameters are refused or sanitised, canvas
  dimensions cap at 8192 per axis, flood fill is a scanline
  span fill with tolerance measured against the seed colour,
  and blur/sharpen work in premultiplied alpha so transparent
  pixels' stored RGB cannot tint opaque neighbours.
- `document` — layered document: named layers with
  visibility, opacity, 12 blend modes, paintable masks and
  retained editable text objects (capped at 512 per layer,
  matching the project format; ids are never reissued),
  merge-down (bakes text), flatten, selection geometry, and
  bounded whole-document undo history (byte cap across
  undo+redo combined, plus a 256-entry cap per stack; one
  snapshot is always kept). Hostile model values are
  contained rather than trusted: non-finite opacity reads
  as invisible, non-finite mask stamps and invalid text
  objects are refused, extreme selection geometry cannot
  overflow, and mismatched layer sizes refuse merge-down
  instead of truncating.
- `text_tool` / `font_picker` — text entry + object
  rendering from the model, and the system family catalog
  (sanitized/capped family names, Latin-first representative
  faces, bounded verified face loading, ranked token search
  with diacritic folding; a no-match search selects nothing
  rather than confirming a hidden family).
- `paint_ops` — brush dynamics (pressure/velocity/taper/
  spacing/stabilizer) and multi-stop gradient fills (linear/
  radial/conic/diamond, clamp/repeat/reflect tiling with a
  cycle count, optional Bayer dither against banding).
  Dynamic strokes clip each segment to the canvas before
  interpolating, count only stamps actually laid, never
  double-stamp the endpoint, and cap at 262144 stamps;
  gradient stops are sorted once per fill, not per pixel.
- `selection_mask` — per-pixel selection coverage: ellipse,
  lasso polygon (even-odd), magic wand (contiguous or
  select-by-colour, tolerance against the seed colour),
  combine (add/subtract/intersect), invert, grow/shrink
  (square morphology), feather (box-blur ramp), bounds, and
  coverage-weighted masked fill/clear/extract plus global
  colour replace and radius-averaged eyedropper sampling.
  Masks act on one canvas's pixels only (not text objects
  or layer masks); hostile geometry is capped/refused.
- `palette` — GIMP `.gpl` palette import/export (defensive
  parse: size/colour caps, strict channels, line-numbered
  errors; opaque RGB, as the format has no alpha), hex
  colour and HSL conversion, redmean nearest colour,
  median-cut palette extraction (deterministic, sample-
  capped, ignores under-half-alpha pixels), and quantize-
  to-palette with optional Floyd-Steinberg dithering,
  preserving alpha.
- `project` — layered `.crabbypaint` format (defensive decode:
  caps, bounds checks, checksum, strict field values; corrupt
  or newer-version files are rejected with the reason;
  checked, atomic save that cannot write an unopenable
  project or truncate the previous one).
- `agent` — semantic facade: paint.health/info/pick reads
  (can_read is full canvas disclosure, unaudited), export/clear/filter/
  draw-rect/draw-line/flood-fill/resize/undo/redo/host-undo
  control behind permissions + confirmation, bounded
  sanitised audit, hostile-geometry canvas refused.
- `strings` — chrome i18n catalog (en/es/fr/de) over the
  foundation locale parser; English fallback.
- `png` — dependency-free PNG writer (screenshot QA + export).

## Tests

```sh
cargo test -p crabby-paint --lib --bins
```
