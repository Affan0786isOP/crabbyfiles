# Crabby Paint

Standalone layered drawing app for the Crabby suite:
pencil, soft/hard brush, spray, eraser (transparency on upper
layers), flood fill, gradient, line/rectangle/rounded/
ellipse/triangle/star shapes, rectangular selection with
copy/cut/paste/crop, layers with visibility/opacity/blend
modes/merge, colour palette with hex entry, harmonies and
recent colours, adjustments (invert/grayscale/sepia/blur/
sharpen/brightness/contrast/saturation), flip/rotate,
bounded undo/redo, zoom, and flattened PNG/BMP export — on
the shared Crabby UI engine (own
platform/render/text/theme crates, pure Rust, no frameworks,
no webview, no new dependencies, no emojis).

The crate is intentionally standalone for now: it carries its
own empty `[workspace]` table so it builds without touching
the root workspace. Suite integration only needs to add
`crates/crabby-paint` to the root members list (and drop that
table and this crate's `Cargo.lock`).

## Run

```sh
cargo run --manifest-path crates/crabby-paint/Cargo.toml
cargo run --manifest-path crates/crabby-paint/Cargo.toml -- --demo
cargo run --manifest-path crates/crabby-paint/Cargo.toml -- --open photo.jpg
cargo run --manifest-path crates/crabby-paint/Cargo.toml -- --theme glass --render out.png
```

Open reads PNG/JPEG/GIF/WebP/BMP through the engine decoder.
The path field in the toolbar is used by Open / Save PNG /
Save BMP. Ctrl+Z undo, Ctrl+Y redo, Ctrl+S save PNG, `[`/`]`
brush size, P/B/A/E/G/S/L/R/O/I tool shortcuts.

## Honest limits

- No text tool and no layer masks yet; adjustments apply
  destructively to the active layer (undoable).
- Export flattens layers; there is no layered project format
  yet, so layers do not survive save/reopen.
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
  visibility, opacity and Normal/Multiply/Screen/Overlay
  blend modes, merge-down, flatten, selection geometry, and
  bounded whole-document undo history (byte-capped).
- `agent` — semantic facade: info/pick reads, export/clear/
  filter control behind permissions + confirmation, audit.
- `png` — dependency-free PNG writer (screenshot QA + export).

## Tests

```sh
cargo test --manifest-path crates/crabby-paint/Cargo.toml
```
