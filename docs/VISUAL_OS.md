# Crabby visual OS layer

Crabby should read as an operating system at a glance:
Windows-familiar layout, Crabby identity (navy/teal depth,
crab-orange accent, drawn crab mark, squircle app tiles).
Not a Windows clone; no emojis; every icon is a drawn vector
glyph; no external image assets.

## Shared layer (`crates/crabby-suite-ui/src/os.rs`)

- `OsTokens`: accent + soft accent, four elevation surfaces,
  hover/selected fills, two stroke weights, acrylic tints,
  shadow and danger, per Light/Dark/Glass. Radius scale
  6/10/14/18 and a type scale (caption/body/title/display)
  live next to the tokens.
- `draw_wallpaper`: procedural mesh scene — multi-stop
  gradient, soft colour glows, sweeping ribbons, contour
  rings, bottom vignette. Variants: ocean (default), sunset,
  forest, mono. Light theme gets a light scene.
- `draw_acrylic`: backdrop-blurred tint + stroke + top
  highlight edge (taskbar, Start, flyouts, widget).
- `draw_window_chrome`: layered shadow, rounded frame, title
  bar with app tile + title/subtitle, min/max/close caption
  buttons (close hover is red), focus vs unfocused dimming,
  accent hairline on the focused window. Generic over a
  `ChromeText` trait so the shell and suite apps share it.
- `draw_snap_hint`: translucent snap preview + quadrant picker.
- `draw_tray_glyph`: wifi, volume, battery, chevron, bell,
  search, power, bluetooth vector glyphs.
- `draw_card`, `draw_focus_ring`, `draw_avatar`,
  `draw_running_indicator`.

Suite apps benefit through `chrome`: richer palette tokens on
`Pal`, wallpaper-backed `draw_background` (content cards stay
opaque), gradient title bar with crab tile, elevated cards,
hover shadows on buttons, gradient app tiles in `icons`.

## Shell scene (`crates/crabby-shell`)

- Desktop: wallpaper scene, icon column (Files, Browser,
  Terminal, Text Editor, Settings, Store) with labels and
  hover plates, acrylic clock/workspace widget top-right,
  notification toast and Alt-Tab overlay actually drawn.
- Taskbar: acrylic with highlight edge; Start (crab + label),
  search pill, pinned/running icon buttons with running
  indicators and focused plate, workspace chips (no longer
  overlapping the Settings pin), tray icon buttons with
  unread badge, system-status pill (wifi/volume/battery),
  clock/date, show-desktop sliver.
- Start menu: two-pane acrylic panel anchored above the
  taskbar — search, category chips and pinned grid on the
  left; Recommended (recent + everyday apps) on the right;
  user avatar row with Settings and Power in the footer.
- Panel windows (Settings, Tasks, Suite, Calculator, …) use
  real window chrome; tabs live in the title bar; maximize
  toggles a full-work-area window; close/minimize return to
  the desktop; hovering the top screen edge shows the snap
  hint. Settings sidebar uses vector category icons with an
  accent-soft selection instead of letter avatars on an
  orange slab.

## Screenshot QA

Headless renders (`CRABBY_SHELL_RENDER`, plus
`CRABBY_SHELL_VIEW` / `CRABBY_SHELL_THEME` /
`CRABBY_SHELL_HOVER=x,y` for hover states) produced:

- `docs/screenshot-os-desktop-{light,dark,glass}.png`
- `docs/screenshot-os-start-{light,dark,glass}.png`
- `docs/screenshot-os-settings-{light,dark,glass}.png`
- `docs/screenshot-os-app-{light,dark,glass}.png`
  (Calculator window on the desktop)

Regenerate with `tools/render-os-screenshots.sh`.
