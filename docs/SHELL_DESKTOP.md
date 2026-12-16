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
