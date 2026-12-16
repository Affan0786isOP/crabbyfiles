# Crabby Image Viewer

Standalone photo viewer on the Crabby UI engine (own
platform/render/text/theme crates, pure Rust, no frameworks,
no webview). Gallery/filmstrip, zoom/pan/rotate, EXIF info
panel, slideshow, an Albums surface (folder/month/favorites/
top-rated/user groupings over a ratings/tags/favorites library
model, with a search/filter/sort control bar — text, favorites,
minimum stars, tag, five sort orders — and Info-panel curation:
favorite toggle, star rating, tag entry, add-to-album, New Album.
Curation persists in a `.crabby-library` text sidecar in the
photo folder; demo curation is in-memory and labelled),
and a non-destructive editor (crop aspect presets, rotate/flip,
straighten, exposure/brightness/contrast/highlights/shadows/
saturation/temperature/tint/vignette sliders, histogram with
clipping readout, auto-enhance, labeled undo/redo, before/after
compare). EXIF orientation (all 8 values, incl. mirrored) is
applied to the displayed image and thumbnails — portrait phone
photos show upright; the file itself is never rewritten. Edits
persist in a `<photo>.crabbyedit` text sidecar and export writes
a new copy — PNG by default (shared crabby-suite-ui encoder),
PPM or BMP selectable, with filter/resize options — the original
is never modified (JPEG encode is not claimed). The library
half is window-free and unit-tested (`gallery`, `view`, `exif`,
`edit`, `filters`, `library` modules).

```sh
cargo run -p crabby-image-viewer -- [photo-or-folder ...]
```

## Agent API

`src/agent.rs` is a semantic agent facade (suite pattern:
explicit permissions, confirmation, audit; library only, no
MCP/network transport). Default grant is read-only gallery
metadata and view state. EXIF needs the separate
`can_read_exif` grant (audited, field values never in audit
details), and GPS coordinates additionally need
`can_read_location`. Control is navigation/view state only;
rotation never writes the file. No delete/rename/edit/
clipboard/wallpaper/pixel-read verbs — see `actions()` for
the full catalog.
