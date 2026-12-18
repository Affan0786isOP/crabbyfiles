# Crabby Shell desktop surface

The desktop is a real surface, not a fixed icon column:

- **Real `~/Desktop` entries** (`CRABBY_DESKTOP_DIR` override, then
  XDG `user-dirs.dirs`, then `~/Desktop`) render after the suite
  icons in a column-major grid that wraps by height. Folders sort
  first; sort by name / type / date modified / size from the
  context menu. Hidden files are skipped. Files carry an extension
  badge and a kind tile (image, PDF, archive, code, …); two-line
  labels wrap instead of truncating mid-word.
- **Select vs open**: single click selects (accent plate + label
  pill), double click or Enter opens. Folders open in CrabbyFiles
  (OS opener fallback), files in the OS default app, `.desktop`
  files launch their `Exec`. Arrow keys move the selection, F5
  refreshes, Delete moves a file to Trash.
- **Context menus** (right-click was previously ignored): empty
  desktop (New folder, New text file, sort modes with checkmarks,
  Refresh, Show widgets, Personalize, Display settings, Open
  Desktop in Files), desktop entries (Open, Open containing
  folder, Copy path, Properties, Move to Trash; Pin for app
  launchers), suite icons (Open, Pin/Unpin), pinned taskbar apps
  (Open, Unpin, Task Manager), Start, and the clock (Calendar,
  Notifications, Quick settings, Date and time settings). Menus
  flip/clamp inside the screen, are density-aware, and close on
  Escape or outside click. New items are really created (unique
  names), pins persist to the shell config, and Trash uses the
  freedesktop `~/.local/share/Trash` layout with `.trashinfo` —
  nothing is permanently deleted.
- **Live widget stack** (right side, toggleable): clock + date +
  workspace pills (urgent dots), mini calendar with today marked,
  System card with real CPU (`/proc/stat` deltas) and memory bars,
  battery (`/sys/class/power_supply`, hidden when absent), uptime
  and load, and a Notifications card with unread badge and the
  latest alert. Cards drop out when they would not fit above the
  taskbar and shift below a live toast. Clicking a card opens
  Calendar / Task Manager / Notifications.
- **Calendar flyout**: clicking the taskbar clock (the status pill
  still opens Quick Settings) opens a month view with prev/next/
  Today, day selection, and a notifications agenda. Events live
  in the Calendar app — the shell reads no account and says so.
- **Taskbar tooltips** on hover for Start, Search, pinned apps
  (with running state), workspaces, tray, status (with battery)
  and clock (with date).

Density: grid cells, widget cards and menu rows scale with the
UI/text/icon/padding sliders (`docs/UI_DENSITY.md`).

Honest limits: desktop entries refresh on a 5 s poll while the
desktop is visible (no inotify yet); cross-filesystem folder
trash asks for Files instead of copying recursively; the System
card CPU bar is a since-boot average until the second sample;
calendar shows notifications, not synced events.

Screenshot QA env: `CRABBY_SHELL_VIEW=desktop|calendar`,
`CRABBY_SHELL_THEME=light|dark|glass`, `CRABBY_DESKTOP_DIR=…`,
`CRABBY_SHELL_MENU=desktop|entry|taskbar|clock`,
`CRABBY_SHELL_SELECT=file`, `CRABBY_SHELL_HOVER=x,y`,
`CRABBY_SHELL_RENDER=/path/out.ppm`.

## Taskbar progress + desktop icon layout models (2026-12-18)

- `crates/crabby-shell/src/taskbar_progress_model.rs`: per-window
  progress reports (normal/paused/error/indeterminate), per-app
  taskbar aggregation (Error > Paused > Normal > Indeterminate,
  mean fraction of the winning state), smoothed-rate ETA offered
  only when honestly computable, stale-report expiry (120s
  determinate / 30s indeterminate), captions sanitized, a11y
  labels and tooltips. Renderer wiring (button bar + thumbnail
  overlay in Light/Dark/Glass) is owed; the model is complete
  and unit-tested standalone.
- `crates/crabby-shell/src/desktop_icon_layout.rs`: cell-based
  icon layout with snap/auto-arrange/free modes, sort keys
  (name/kind/modified/size), collision-free placement,
  nearest-free drop, swap, rename cell carry-over, folder
  reconcile without shuffling, resize/display-change remapping
  with deterministic overflow (icons never lost), rubber-band
  selection, keyboard navigation, and a tolerant versioned
  persistence format that repairs collisions instead of
  overlapping. Wiring into the desktop surface renderer and
  persisted shell state is owed.
