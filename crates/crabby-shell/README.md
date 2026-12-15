# Crabby Shell

Taskbar, start-menu launcher, task manager, control center,
notification center, clipboard history, calculator and PNG
screenshot on the Crabby UI engine. Linux-first (`.desktop`
discovery, `/proc` processes).

Honest limits:

- Running-window list needs a WM protocol; the taskbar shows
  pinned + launched-this-session apps.
- Screenshot captures the shell's own framebuffer (desktop
  view), not other windows, until a real capture backend lands.
  Files are created `0600` and never overwrite.
- Clipboard history is in-memory, captured on demand via the
  platform clipboard. Sensitive-looking entries are masked in
  the panel and in agent lists; clicking still copies the real
  entry back. Detection is heuristic and cannot catch
  everything (a short plain password will not be masked).
- Notifications carry at most 3 validated action buttons.
  Action ids are opaque identifiers the host dispatches —
  never shell commands, paths or URLs.
- The agent API (`src/agent.rs`) is a library facade with
  permissions, confirmation and audit — including separate
  `can_read_sensitive` and `can_screenshot` permissions, both
  off by default. It is not a network or MCP endpoint until a
  suite agent bus with caller authentication and real human
  confirmation exists.

Layout:

- `lib.rs` — app discovery, config, notifications, clipboard
  history + masking, calculator, screenshot PNG.
- `agent.rs` — semantic facade: masked notification/clipboard
  /app lists, evaluate, post/dismiss/activate notifications,
  clear clipboard, launch by name (argv returned to host),
  screenshot authorisation. Audit ring capped at 1000 entries
  with a dropped counter.
- `settings.rs` — control-center settings model/backends.
- `main.rs` — rendering and input; headless QA via
  `CRABBY_SHELL_RENDER=/path/out.ppm` and `CRABBY_SHELL_VIEW=`.
