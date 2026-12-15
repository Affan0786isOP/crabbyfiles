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
crabby-image-viewer --demo --render out.ppm --view viewer|gallery|exif|zoom
# or: CRABBY_IMAGE_RENDER=out.ppm CRABBY_IMAGE_VIEW=exif crabby-image-viewer --demo
```

## Structure

The library half is window-free and unit-tested (15 tests):
`gallery` (discovery, natural sort, navigation), `view`
(zoom/pan/rotate transform + bilinear blitter), `exif` (container
parsing, hostile-input safe). The binary is only chrome and input.

## Known limits

- Thumbnails decode the full image then scale down; very large
  folders of huge photos will feel it in the grid. A scaled-decode
  path is future work.
- Rotation is view-only; it never rewrites the file.
- No editing, delete, or file operations — that stays in CrabbyFiles.
- Windows/macOS use the same platform layer as the explorer but
  have not had a real-hardware pass for this binary yet.
