# Crabby Event Viewer

Standalone system log viewer on the Crabby UI engine (own
platform/render/text/theme crates, no frameworks, no new external
dependencies; the library is pure `std`). Crate:
`crates/crabby-eventviewer`, binary `crabby-eventviewer`.

## What works

- **Sources sidebar** with vector icons, per-source detail, and an
  honest `stub` marker for channels that are not wired yet.
- **Linux**
  - systemd journal via `journalctl -o json --no-pager` (priority,
    unit/identifier, PID, realtime timestamp; byte-array `MESSAGE`
    fields decoded). Journal times are shown in UTC.
  - Readable plain-text files under `/var/log` (tail-read, last
    2 MiB; rotated/compressed and binary accounting files such as
    `wtmp`/`btmp` are skipped, not misparsed). Classic BSD syslog
    and ISO-timestamp lines are parsed; unrecognised lines are kept
    whole, never dropped.
  - Kernel ring buffer via `dmesg`. On many systems this needs
    permission (`kernel.dmesg_restrict`); the OS error is shown in
    the table area instead of an empty list.
- **Levels** Debug / Info / Warning / Error / Critical (syslog
  priorities 7..0, notice folds into Info, alert/emerg into
  Critical), with per-level counts and toggle checkboxes. Plain
  log files and dmesg get conservative keyword inference.
- **Filter/search** over message, provider, source and level;
  newest first; keyboard navigation (Up/Down, PageUp/PageDown,
  Home/End), wheel scrolling for table and source list.
- **Detail pane**: full message, level pill, time, source,
  provider, PID, and the raw original line.
- **Export** the current filtered view as Text, CSV or JSON
  (GUI button / Ctrl+E writes `crabby-eventviewer-export.<ext>`;
  CLI `--once --export csv --out file`).
- **Themes** Light / Dark / Glass, same tokens as the explorer and
  the other suite apps. Dialogs use the opaque dialog surface,
  never glass translucency. No emojis; all icons are vector-drawn.
- **`--sample`** loads clearly labelled sample data for visual QA
  and demos. It is never the default and never mixed with real
  sources.

## Saved views, follow, i18n, accessibility

- **Saved views**: Ctrl+S saves the current source/filter/sort as a
  named view, F6 cycles views, `--list-views` / `--view <name>`
  work from the CLI. Views persist atomically to
  `$CRABBY_EV_VIEWS` or `$XDG_CONFIG_HOME/crabby/eventviewer-views.txt`
  (plain text, hand-editable, tolerant parse, 64-view cap). Viewer
  state only — never OS logs.
- **Follow (live tail)**: Ctrl+F on a plain log file appends new
  complete lines live; partial lines are held until their newline,
  truncation/rotation is detected and labelled. Read-only.
- **i18n**: chrome labels in English/French/German/Spanish
  (`--locale`, `CRABBY_EV_LOCALE`, else `LC_ALL`/`LANG`). Event
  messages are evidence and are never translated.
- **Accessibility**: `access::describe_view` exposes sources, level
  checkboxes (with counts), search, rows (level+time+provider+
  message, never colour-only) and detail as semantic nodes;
  the agent `describe` verb returns the same list. Platform
  screen-reader bridge wiring is still owed (see backlog).

## Clear is gated

"Clear view" asks for confirmation in an opaque dialog and only
clears the in-memory view; Refresh loads the events again.
Crabby Event Viewer **never truncates or deletes operating system
logs** — that destroys audit evidence and belongs to platform
retention tooling (`journalctl --vacuum-time`, Windows Event Log
channel policy, macOS log retention). The refusal is explicit in
code (`request_clear_system_logs`) and covered by tests, including
through the agent API.

## Semantic agent API

`crabby_eventviewer::AgentApi` is the non-pixel interface an agent
drives: `list_sources`, `load`, `query`, `export`, `list_views`,
`save_view`, `apply_view`, `describe`, `clear_view`,
`clear_system_logs`. Every call is permission-checked
(`read_logs`, `export_logs`, `clear_view`, `clear_system_logs`)
and appended to an audit log, including denials
(`audit_log()` / `audit_text()`). Even with the
`clear_system_logs` permission and confirmation, that call is
refused by the gate and the attempt is audited.

## CLI

```
crabby-eventviewer [--theme light|dark|glass] [--sample]
crabby-eventviewer --render out.png        # headless screenshot
crabby-eventviewer --list-sources
crabby-eventviewer --once [--source journal] [--query sshd]
                   [--level warning] [--export csv] [--out f.csv]
                   [--limit 2000]
```

Env: `CRABBY_EV_THEME`, `CRABBY_EV_RENDER`;
`CRABBY_EV_DIALOG=1` renders the clear-confirmation dialog for
visual QA.

## Honest stubs / not yet

- **Windows** Application / System / Security channels are read via
  wevtapi FFI (`EvtQuery`/`EvtNext`/`EvtRender` event XML).
  Implemented and parser-tested, **unverified on hardware**; the
  Security channel usually needs elevation, and localized message
  text (publisher metadata) is not rendered yet.
- **macOS** unified log via `log show --style ndjson --last 10m`.
  Implemented and parser-tested, **unverified on hardware**.
- No remote log sources; journal timestamps are UTC rather than
  local time (no timezone database dependency by design).
- Follow mode covers plain log files only (journal/dmesg/Windows/
  macOS sources refresh with F5); it polls, it does not use
  inotify/FSEvents yet.
- The headless PNG writer uses stored zlib blocks: correct but
  large (~3 MB at 1280x800). Screenshots for marketing should be
  recompressed, or the fixed-Huffman encoder from
  crabby-task-manager should move into the render crate and be
  shared.

## Integration

The crate is intentionally **not** in the root workspace yet (it
carries its own `[workspace]` table and lockfile), so parallel
suite work cannot clash in the root `Cargo.toml`/`Cargo.lock`.
To integrate:

1. Add `"crates/crabby-eventviewer"` to the root `[workspace]`
   members.
2. Delete the `[workspace]` table at the bottom of
   `crates/crabby-eventviewer/Cargo.toml` and its `Cargo.lock`.
3. It depends only on the in-tree `foundation`, `platform`,
   `render`, `crabby-text` and `ui` crates — no dependency
   allowlist changes.

Build/test standalone in the meantime:

```
cargo test --manifest-path crates/crabby-eventviewer/Cargo.toml
cargo run  --manifest-path crates/crabby-eventviewer/Cargo.toml -- --list-sources
```

Screenshots (sample data, visual QA): `eventviewer-light.png`,
`eventviewer-dark.png`, `eventviewer-glass.png` and
`eventviewer-dialog-glass.png` in the marketing folder.
