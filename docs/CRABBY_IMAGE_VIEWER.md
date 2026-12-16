# Crabby Image Viewer

Standalone photo viewer (`crates/crabby-image-viewer`, binary
`crabby-image-viewer`) on the Crabby UI engine: own
platform/render/text/theme crates, pure Rust, no frameworks, no
webview. It is the Phase 3 suite app from `docs/ROADMAP.md`, built
isolated from the explorer so it can ship and be tested on its own.

![Viewer](screenshot-crabby-image-viewer.png)

## What it does

- **Gallery from a folder.** Open one photo and every supported
  image beside it becomes the gallery (natural filename order, so
  `img2` precedes `img10`). Filmstrip along the bottom, full grid
  gallery on `G`, arrow/Home/End/PageUp/PageDown navigation with
  wrap-around.
- **Zoom that feels right.** Mouse-wheel zoom anchored at the
  cursor, drag to pan (clamped to the image edges), double-click
  toggles fit / 100%, `+`/`-`/`0`/`1` keys, toolbar zoom controls,
  `R` rotates in 90-degree steps. Transparency shows a checkerboard.
- **EXIF info panel** (`I`): dimensions, megapixels, format, file
  size, modified time, plus camera make/model, lens, shutter,
  aperture, ISO, focal length, taken date, flash, colour space and
  GPS. Parsed from JPEG APP1, PNG `eXIf`, WebP `EXIF` and raw TIFF,
  including writers that store rationals as SHORT pairs.
- **Animated GIF playback** at the frame delays in the file.
- **Slideshow** (`Space`, 3 s per photo), immersive mode (`F` hides
  all chrome), Glass/Dark/Light themes (`T`).
- **Drag-and-drop** photos or a folder onto the window,
  **Ctrl+V** pastes a clipboard image, **Ctrl+C** copies the
  current file path.
- **Albums + library curation** (`A`): smart albums (all,
  favorites, top rated, folder, month) plus user albums, with a
  search/filter/sort control bar (text, favorites-only, minimum
  stars, tag, newest/oldest/name/largest/rating) whose Results
  open as a sorted grid. The Info panel carries a Library card:
  favorite toggle (`V` anywhere), star rating, tag entry and
  add-to-album; New Album seeds from the current photo.
  Curation persists in `.crabby-library` in the photo folder
  (demo curation is in-memory and labelled).
- **Non-destructive editor** (`E`): crop aspect presets,
  flip/rotate/straighten, nine adjustment sliders, histogram
  with clipping, auto-enhance, convolution filters, labeled
  undo/redo, before/after compare, and export through the
  edit -> filter -> resize pipeline as PNG (default, shared
  suite-ui encoder), PPM or BMP with size cap and resampler
  choice. Edits persist in `<photo>.crabbyedit`; the original
  is never modified. No JPEG encoder is claimed.

![Gallery](screenshot-crabby-image-viewer-gallery.png)
![EXIF panel](screenshot-crabby-image-viewer-exif.png)

## Formats

Decoded by the own-engine decoders in `crates/render`: PNG, JPEG,
GIF (animated), WebP, BMP, PPM/PGM. AVIF/HEIC/TIFF are not decoded
yet and are deliberately excluded from gallery scans rather than
listed as broken thumbnails; opening one explicitly shows an honest
error card.

## Usage

```sh
crabby-image-viewer [photo-or-folder ...]
crabby-image-viewer --demo              # synthetic gallery, no files needed
crabby-image-viewer --info photo.jpg    # print EXIF and exit
crabby-image-viewer --list folder       # print gallery order and exit
```

Headless screenshot QA (same pattern as crabby-shell):

```sh
crabby-image-viewer --demo --render out.ppm --view viewer|gallery|albums|library|edit|exif|zoom
# or: CRABBY_IMAGE_RENDER=out.ppm CRABBY_IMAGE_VIEW=exif crabby-image-viewer --demo
```

## Structure

The library half is window-free and unit-tested: `gallery`
(discovery, natural sort, navigation), `view` (zoom/pan/rotate
transform + bilinear blitter), `exif` (container parsing,
hostile-input safe), `edit` (non-destructive stack, histogram,
PNG/PPM/BMP export), `filters` (convolution, resampling, export
pipeline), `library` (albums, search, curation sidecar) and
`agent` (permissioned facade). The binary is chrome and input,
with GUI-wiring tests driving the same click/key paths.

## Known limits

- Thumbnails decode the full image then scale down; very large
  folders of huge photos will feel it in the grid. A scaled-decode
  path is future work.
- Rotation is view-only; it never rewrites the file. Editor
  export writes a new copy; there is no delete/rename.
- JPEG export, AVIF/HEIC/TIFF decode and scaled thumbnail
  decode are not claimed.
- Windows/macOS use the same platform layer as the explorer but
  have not had a real-hardware pass for this binary yet.
