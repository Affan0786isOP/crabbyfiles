# Performance

Budgets (from the blueprint): idle ≤ 30 MiB, cold start ≤ 300 ms,
100k-entry folders scroll at 60 fps on the CPU renderer, single
self-contained executable.

Binary-size note (2026-12-14, Linux VM release build): the ADR 0002
crypto migration (RustCrypto/dalek primitives) took the binary from
5,000,064 to 5,231,608 bytes (+231,544 bytes, +4.6%, ~4.99 MiB) —
well inside the audit's +0.5–1.5 MiB estimate for the TLS+crypto
batch, before TLS itself migrates. Idle RAM not re-measured for
this slice.

## How to measure

`CRABBY_PERF_LOG=1` prints one line on exit:

```
perf: frames=N draw_avg_ms=X present_avg_ms=Y damage_avg_pct=Z
```

External harness (Xvfb, medians): spawn the release binary with a
fresh `HOME`, `CRABBY_INDEX_DISABLE=1 CRABBY_WIZARD=0
CRABBY_A11Y_DISABLE=1`, measure time to window, time to CPU
quiescence ("settle" ≈ first frame + startup work), RSS/PSS from
`/proc/<pid>/smaps_rollup`, idle CPU over 2 s, and process CPU for
60 wheel-scroll / 60 Down-key events injected with xdotool
(`--repeat 60 --delay 16`). Fixtures: 17-item folder, 100,000 empty
`.txt` files, gallery over 55 PNG screenshots (~1180×760).

## Baseline (2026-12-13, before this pass, release 3.55 MiB, Xvfb VM)

| Scenario | Window | Settle | Startup CPU | RSS | PSS | Idle CPU/2s | Interact CPU |
|---|---:|---:|---:|---:|---:|---:|---:|
| Small folder startup | 6.5 ms | 27 ms | 0.010 s | 14.2 MiB | 12.4 MiB | 0.000 s | — |
| Small scroll ×60 | 7.1 ms | 28 ms | 0.010 s | 14.2 MiB | 12.5 MiB | 0.000 s | 0.430 s |
| 100k startup | 5.6 ms | 554 ms | 0.400 s | 43.0 MiB | 41.3 MiB | 0.000 s | — |
| 100k scroll ×60 | 5.5 ms | 549 ms | 0.390 s | 40.9 MiB | 39.2 MiB | 0.000 s | 0.490 s |
| 100k Down ×60 | 6.8 ms | 614 ms | 0.410 s | 43.9 MiB | 42.4 MiB | 0.000 s | 1.460 s |
| Gallery 55 PNG startup | 6.4 ms | 150 ms | 0.050 s | 14.5 MiB | 12.8 MiB | 0.000 s | — |
| Grid 100k startup | 5.6 ms | 532 ms | 0.390 s | 40.5 MiB | 38.7 MiB | 0.000 s | — |

Window appears in ~6 ms because the window is created before the
initial listing; "settle" is the honest first-frame number. Idle CPU
is already zero (event-driven loop, 50 ms poll).

## Hot spots found

1. **Sort comparator allocated per comparison.** `natural_cmp`
   collected both names into `Vec<char>` plus two `String`s for digit
   runs; sorting 100k entries does ~1.7M comparisons. Stable sort
   also allocated an O(n/2) scratch buffer.
2. **`selected_entries()` hashed every visible path per call**, and
   was called several times per frame (status bar, preview). Moving
   selection in a 100k folder cost ~24 ms/key.
3. **`refilter()` cloned every path into a `HashSet`** to prune the
   selection — on every search keystroke — and lowercased every
   name for matching.
4. **Session snapshot written to disk on every dirty frame**, and
   the accessibility tree rebuilt every frame even when the AT-SPI
   server was disabled.
5. **Synchronous thumbnail/preview decoding inside draw**: gallery
   startup decoded ~12 images before first paint (150 ms settle);
   preview built (including recursive folder size) on selection
   change; filmstrip thumbnails were cloned per tile per frame;
   `blit` allocated a bilinear-scaled copy of the image per frame.
6. **Text**: `fit()` re-measured the prefix per character (O(n²)),
   `width()` re-measured every string every frame, glyph drawing
   did per-pixel bounds/index math and double cmap lookups.
7. **Full-frame present every frame** (copy + `XPutImage` of
   1180×760), even for a one-row selection change; one redraw per
   input event during key/wheel floods.
8. **Painter** SDF rasterizer plotted interior pixels one by one;
   `fill_rect` fast path still wrote pixel by pixel.
9. **Git badges** spawned `git rev-parse` on every navigation, even
   outside repositories.

## Optimizations in this pass

- Allocation-free `natural_cmp`; `sort_unstable_by`; stack-buffer
  extension classification; entry construction from `DirEntry`
  name without re-deriving it from the path.
- Small-selection fast path in `selected_entries` (name compare,
  no hashing); `selected_count`/`single_selected_entry` for the
  status bar and preview; selection pruning only on reload with
  borrowed paths; allocation-free ASCII search matching; visible
  buffer reuse.
- Session snapshot throttled to 1/s (clean exit still saves);
  a11y tree only built when the AT-SPI server is enabled.
- Two thumbnail worker threads: filmstrip, gallery large image,
  and preview data decode off the UI thread with placeholders and
  stale-result dropping. No per-frame thumbnail clones; `blit`
  bilinear-samples directly into the framebuffer.
- Text width cache (bounded), incremental `fit`, glyph+advance
  cache, direct glyph blitting, ASCII shaping fast path.
- Damage-region present: frame diff bounding box, partial
  `XPutImage` on X11, damage rect on Wayland, identical frames
  skipped, expose/resize forces full present. Event coalescing:
  queued input drained before redraw.
- Painter interior span fills; `Framebuffer::fill_span`.
- Git badge `.git` ancestor pre-check before spawning git.
- `CRABBY_PERF_LOG=1` frame/draw/present/damage counters.

## After (same harness, release 3.63 MiB)

| Scenario | Window | Settle | Startup CPU | RSS | PSS | Idle CPU/2s | Interact CPU |
|---|---:|---:|---:|---:|---:|---:|---:|
| Small folder startup | 5.9 ms | 6 ms | 0.000 s | 14.4 MiB | 13.0 MiB | 0.000 s | — |
| Small scroll ×60 | 5.7 ms | 46 ms | 0.020 s | 17.8 MiB | 16.3 MiB | 0.000 s | **0.250 s** (was 0.430) |
| 100k startup | 5.7 ms | **351 ms** (was 554) | **0.270 s** (was 0.400) | **36.5 MiB** (was 43.0) | 35.0 MiB | 0.010 s | — |
| 100k scroll ×60 | 6.4 ms | 395 ms | 0.280 s | 39.9 MiB | 38.4 MiB | 0.010 s | **0.270 s** (was 0.490) |
| 100k Down ×60 | 6.4 ms | 336 ms | 0.260 s | 48.7 MiB | 47.2 MiB | 0.000 s | **0.600 s** (was 1.460) |
| Gallery 55 PNG startup | 5.9 ms | 173 ms (was 150) | **0.030 s** (was 0.050) | 17.8 MiB | 16.4 MiB | 0.000 s | — |
| Grid 100k startup | 6.6 ms | **374 ms** (was 532) | 0.270 s | 36.5 MiB | 35.1 MiB | 0.000 s | — |

Notes and honest caveats:

- 100k first frame is ~37% faster and uses ~15% less memory;
  scroll redraw CPU roughly halved; selection movement in a 100k
  folder is ~2.4× cheaper per key. Idle CPU remains zero.
- Gallery "settle" (CPU quiescence) is slightly later because
  thumbnail decoding now finishes on worker threads after first
  paint instead of blocking it; startup CPU is lower and the
  window is interactive immediately with icon placeholders.
- RSS after interaction is a few MiB higher in small folders: the
  retained previous frame for damage computation costs one extra
  framebuffer (~3.4 MiB at 1180×760), plus width/glyph caches.
  The 100k startup RSS still improved (no stable-sort scratch, no
  path-clone sets).
- Numbers are from a shared-CPU VM under Xvfb with software
  rendering; treat ratios as indicative, not absolute. Real
  Windows/Wayland present paths are not yet measured.
- Remaining known costs: full redraw of the window contents per
  frame (damage only limits the present), entry strings dominate
  100k-folder memory, and synchronous listing of huge folders
  still blocks navigation (~350 ms at 100k).

## Parallel copy + async listing (2026-12-13)

Copy/move jobs now copy small files (≤1 MiB) on a thread pool
(default `clamp(2 × CPUs, 4, 8)` workers, tasks interleaved across
destination folders to avoid same-directory contention) while large
files stream sequentially. Benchmark (ignored test
`bench_parallel_copy_10k_small_files`, release, 10,000 × 4 KiB files
in 100 folders, this VM; two runs, second warm-cache):

| Engine | Run 1 | Run 2 |
|---|---:|---:|
| Sequential (legacy) | 1.470 s | 1.266 s |
| Parallel, 4 workers | 0.684 s | 0.583 s |
| Parallel, 8 workers | 0.864 s | 0.351 s |
| Parallel, 16 workers | 0.901 s | 0.471 s |
| Parallel, auto (8) | 1.025 s | **0.313 s** |

Roughly 2–4× the sequential engine on this shared-CPU VM; the
rustyfiles comparison point (1.0 s for the same fixture shape vs
Explorer's 17 s) was measured on a Ryzen 7 9800X3D / NVMe / Windows,
so absolute numbers are not comparable — the shape (parallel across
folders, never block the UI) is what we adopted.

Directory listing is now streamed from a loader thread in batches
of 1024 entries with metadata attached; navigation supersedes
in-flight loads. The 100k-folder settle above no longer blocks the
UI thread: first batch paints after ~1024 entries, sorting happens
once on completion.

## GPU quad compositing (2026-12-13, slice 2)

The app no longer CPU-composites when GPU acceleration is on. Draw
code paints through a dual-mode `Painter`: CPU mode rasterizes into
the framebuffer (the baseline), recording mode appends to a
`render::Scene` display list that the Vulkan presenter draws as
quads. What is a quad, exactly:

- **SDF quads**: backgrounds, rows, tabs, buttons, fields, dialogs,
  menus (rounded rects), borders/focus rings (SDF ring mode),
  icon strokes and chevrons (capsule lines), circles, gradients,
  and drop shadows (smoothstep SDF mode). The fragment shader
  gained border/shadow modes; assembly source is kept in
  `crates/render/src/shaders/quad.frag.spvasm`, assembled offline
  into embedded SPIR-V (the build needs no shader compiler).
- **Glyph-atlas quads**: all text. Unique glyph bitmaps are packed
  (deduplicated) into an R8 atlas per frame.
- **Image-atlas quads**: thumbnails/previews/gallery images
  (GPU bilinear sampling) and filled polygons — folder/page icon
  shapes have no SDF form, so each *unique* shape is CPU-rasterized
  once into an atlas tile (28 tiles for the list view below, not
  one per row) and drawn as a 1:1 image quad.
- Clips ride along as scissored quad batches in painter's order.
  Legacy semantics preserved: shape ops honor the painter clip,
  glyph/image blits ignore it (as the CPU blits always have).
- **CPU fallback is identical**: the same scene replays onto the
  framebuffer (`Scene::render_cpu`, pixel-identical to direct CPU
  painting, unit-tested) when Vulkan is unavailable, presentation
  fails, or an atlas overflows (e.g. a preview image wider than
  the 2048px image atlas redraws that frame on the CPU). The CPU
  gradient painter was unified to true SDF coverage (it previously
  approximated corners with row bands) so CPU/GPU corners match.
- **Uploads**: only the two atlases, and only when their bytes
  changed since the previous frame (content-hash skip in the
  presenter). Identical scenes skip the present entirely. The old
  full-frame upload path (`present_framebuffer`, 3.59 MB/frame at
  1180x760) is no longer used by the app.

Control: Settings → System → GPU acceleration (Auto/On/Off,
persisted `system.gpu`), overridden by `CRABBY_GPU=0|1|auto`;
`CRABBY_GPU_STATS=1` logs scene composition per presented frame.
Native Wayland sessions still use CPU presentation (no libwayland
handles for Vulkan; XWayland works). Windows/macOS GPU paths are
type-checked only (windows-gnu check passes), not run.

Verified under Xvfb on Mesa lavapipe (software Vulkan), 1180x760,
15-item fixture folder, list view with preview pane:

- Scene: 986 quads (181 SDF, 758 glyph, 47 image), 33 clip
  batches, 156 unique glyphs, 28 polygon tiles. First-frame upload
  262,144 B (32 KiB glyph atlas + 224 KiB image atlas — shelf
  packing waste included); hover-fade frames after that upload
  **0 B** (atlases unchanged, only quad colors move).
- GPU vs CPU screenshot of the same frame: max channel diff 2,
  RMSE 0.066, 0.43% of pixels differ at all (float GPU blending vs
  integer CPU blending at AA edges). `docs/screenshot-slice2.png`
  (entry context menu over the list, GPU path).
- Interaction flood (60 Down + 60 wheel, `--delay 16`, release,
  this shared-CPU VM): scene recording ("draw") averaged
  **1.21 ms/frame vs 4.41 ms** CPU rasterization; present averaged
  8.24 ms GPU vs 0.32 ms CPU damage-region present, and process
  CPU over the flood was 1.31 s vs 0.64 s. That present cost is
  lavapipe rasterizing ~1,000 SDF/glyph quads on the CPU plus
  vsync — on real hardware the quad draw is near-free and the
  3.6x cheaper draw is the win, but that is unmeasured here and
  the numbers above are the honest VM ones: software Vulkan is
  slower end-to-end than the CPU painter for this UI, exactly as
  with the previous full-frame-upload presenter (2.16 ms present
  for one quad). `CRABBY_PERF_LOG=1` now also reports
  `quads_avg`/`upload_avg_kib`.

## Built-in speed test (2026-12-13)

Settings-free entry points: command palette "Speed Test…",
background context menu → Tools → Speed Test…, or the
`CRABBY_SPEEDTEST=run` debug hook. The engine
(`crates/core/src/speedtest.rs`) builds synthetic fixtures in a
temp folder — 100,000 empty `file-NNNNNN.txt` entries plus
5,000 × 4 KiB pattern-filled files in 50 folders — then measures:

- **Folder open**: `list_directory` + metadata + natural sort +
  visible count, median of 3 runs (best also shown). Excludes
  painting, thumbnails, and icons.
- **Search**: case-insensitive substring filter over the 100k
  names (the search-as-you-type path), median of 21 runs.
- **Small-file copy**: the app's parallel copy queue with its
  normal worker count, same volume, no fsync; destination file
  count + bytes verified after the clock stops.

Fixture creation is setup: timed separately, never counted, and
the temp folder is deleted afterwards (also on cancel/error).
Because setup just wrote the fixtures, the OS page cache is warm —
results are warm-cache numbers for that machine/filesystem/moment,
not cold-disk figures and not comparable to another app measured
elsewhere. The dialog and the copyable text report both carry
that methodology, plus the fixture path, so a shared result
cannot silently become a stronger claim. `TMPDIR` controls where
fixtures live (a tmpfs temp dir will flatter every number; the
report path makes that visible).
