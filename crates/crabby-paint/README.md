# Crabby Paint

Standalone lightweight drawing app for the Crabby suite:
pencil, soft/hard brush, eraser, flood fill, line/rectangle/
ellipse shapes (outline or filled), colour picker, palette
with hex entry and recent colours, flip/rotate/invert/
grayscale/blur, bounded undo/redo, zoom, and PNG/BMP
export — on the shared Crabby UI engine (own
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
brush size, P/B/E/G/L/R/O/I tool shortcuts.

## Honest limits

- Single layer; no text tool and no selection tool yet.
- The eraser paints the background colour (there is no
  transparency-erase mode on a single layer).
- PNG export uses the shared crabby-suite-ui encoder
  (per-row filters + fixed-Huffman DEFLATE, pure Rust). BMP export is 32-bit
  uncompressed.
- The agent API is a library facade with permissions,
  confirmation and audit; it is not a network endpoint until
  a suite agent bus with caller authentication exists.

## Core (`src/lib.rs`)

- `canvas` — ARGB raster canvas: alpha-blended brush stamps
  and gap-free strokes, shapes, tolerance flood fill,
  resize/flip/rotate, invert/grayscale/blur, bounded
  snapshot undo history (byte-capped), BMP encoder, engine
  decoder import, seeded demo artwork drawn with the same
  primitives.
- `agent` — semantic facade: info/pick reads, export/clear/
  filter control behind permissions + confirmation, audit.
- `png` — dependency-free PNG writer (screenshot QA + export).

## Tests

```sh
cargo test --manifest-path crates/crabby-paint/Cargo.toml
```
