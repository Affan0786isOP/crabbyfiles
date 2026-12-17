# Crabby Paint

Lightweight layered raster drawing on the Crabby suite's own
UI engine, in pure Rust. Tier 1 standalone app; manifest:
`apps/paint/app.toml` (schema: `docs/APP_MANIFEST.md`), crate:
`crates/crabby-paint`, binary/package id: `crabby-paint`.

## What it does

- Pencil, soft/hard brush, spray, eraser, flood fill,
  gradient and line/rectangle/rounded/ellipse/triangle/star
  shapes, with brush-dynamics presets and sliders.
- Layers with visibility, opacity, blend modes, paintable
  masks and merge-down; adjustment layers; rectangular
  selection with copy/cut/paste/crop and content transforms;
  retained editable text objects; colour palette with hex
  entry and harmonies; zoom/pan and bounded undo/redo.
- Opens PNG/JPEG/GIF/WebP/BMP images through the engine
  decoder and layered `.crabbypaint` projects (layers, masks,
  blend modes and editable text intact); exports flattened
  PNG or BMP.
- Chrome localized en/es/fr/de (`--locale` >
  `CRABBY_PAINT_LOCALE`/`CRABBY_LOCALE` > `CRABBY_LANG` >
  `LC_ALL` > `LANG`; an invalid `--locale` exits 2); status
  messages stay English for now.
- Agent verbs behind a permission- and confirmation-gated
  library facade, including the `paint.health` read verb;
  not a network endpoint.

## Honest limits

- A focused drawing tool, not a Photoshop/GIMP replacement.
  Export is PNG/BMP only and flattens layers and text; only
  `.crabbypaint` keeps the layered document.
- Not yet released as a standalone download and no signed
  installer yet. File associations are
  proposed-owner-confirm with no default-handler claim
  (`default_for = []`); Crabby Image Viewer remains the
  distro default for image types.
- Mouse pressure is 1.0 — no stylus pressure/tilt proof on
  real hardware, and IME composition is not yet proven on
  real Windows/macOS input methods (see
  `docs/TESTING_BACKLOG.md`, Paint section).

Generated listing/website data lives in `apps/paint/generated/`
and is regenerated with
`python3 tools/app-manifest/app_manifest.py generate paint` —
never hand-edited.
