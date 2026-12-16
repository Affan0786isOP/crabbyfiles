# Crabby Paint

Standalone layered drawing app for the Crabby suite:
pencil, soft/hard brush, spray, eraser (transparency on upper
layers), flood fill, gradient, line/rectangle/rounded/
ellipse/triangle/star shapes, rectangular selection with
copy/cut/paste/crop, layers with visibility/opacity/blend
modes/merge, colour palette with hex entry, harmonies and
recent colours, adjustments (invert/grayscale/sepia/blur/
sharpen/brightness/contrast/saturation), flip/rotate,
bounded undo/redo, zoom, a Brush dynamics panel (presets plus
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
cargo run -p crabby-paint -- --open art.crabbypaint
cargo run -p crabby-paint -- --theme glass --view dynamics --render out.png
```

Open reads PNG/JPEG/GIF/WebP/BMP through the engine decoder,
and `.crabbypaint` projects (detected by magic) with layers,
masks, opacity and blend modes intact. The path field in the
toolbar is used by Open / Save PNG / Save BMP / Save Project.
Text tool: click the canvas and type (Enter = new line,
Ctrl+Enter commits into the active layer, Esc cancels);
the font button opens a picker over the system family
catalog (search, arrow keys, live preview rasterized in
the chosen face, Use font to apply).
Ctrl+Z undo, Ctrl+Y redo, Ctrl+S save PNG, `[`/`]` brush size,
D brush dynamics panel, M mask paint cycle, P/B/A/E/G/S/L/R/O/I
tool shortcuts.

## Honest limits

- Committed text is pixels, not an editable text layer;
  bold is synthetic, there is no IME composition, and
  colour-bitmap families are omitted from the font picker
  (they rasterize empty). The chosen family persists for
  the session only. Adjustments apply destructively to the active
  layer (undoable). Mouse pressure is 1.0 (the platform layer
  reports no stylus pressure), so pressure dynamics are not
  claimed — velocity thinning, taper and stabilizer are live.
- PNG/BMP export flattens layers; use Save Project
  (`.crabbypaint`, uncompressed v1 with checksum) to keep
  layers/masks/blend across save/reopen.
- PNG export uses the shared crabby-suite-ui encoder
  (per-row filters + fixed-Huffman DEFLATE, pure Rust). BMP export is 32-bit
  uncompressed.
- The agent API is a library facade with permissions,
  confirmation and audit; it is not a network endpoint until
  a suite agent bus with caller authentication exists.

## Core (`src/lib.rs`)

- `canvas` — ARGB raster canvas: alpha-blended brush stamps
  and gap-free strokes, spray, shapes, gradient, tolerance
  flood fill, selection regions, adjustments, HSV/harmony
  colour math, BMP encoder, engine decoder import, seeded
  demo artwork drawn with the same primitives.
- `document` — layered document: named layers with
  visibility, opacity, 12 blend modes and paintable masks,
  merge-down, flatten, selection geometry, and bounded
  whole-document undo history (byte-capped).
- `paint_ops` — brush dynamics (pressure/velocity/taper/
  spacing/stabilizer) and multi-stop gradient fills.
- `project` — layered `.crabbypaint` format (defensive decode:
  caps, bounds checks, checksum; corrupt files are rejected).
- `agent` — semantic facade: info/pick reads, export/clear/
  filter control behind permissions + confirmation, audit.
- `png` — dependency-free PNG writer (screenshot QA + export).

## Tests

```sh
cargo test -p crabby-paint --lib --bins
```
