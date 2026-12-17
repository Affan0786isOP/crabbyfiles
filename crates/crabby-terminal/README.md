# Crabby Terminal

Standalone tabbed terminal on the Crabby UI engine (own
platform/render/text/theme crates, no frameworks, no new
dependencies). Phase 3 of the Crabby suite roadmap, built isolated
from CrabbyFiles so it can ship as its own utility.

![Crabby Terminal](../../docs/screenshot-crabby-terminal.png)

## Profiles

Every tab is **PowerShell** or **bash**, on every OS:

| Profile | Windows | Linux/macOS |
|---|---|---|
| PowerShell | `pwsh.exe` → `powershell.exe` | `pwsh` → `powershell` |
| bash | Git Bash → `bash.exe` → `wsl.exe` | `/bin/bash` → `/usr/bin/bash` → `bash` |

Default tab: PowerShell on Windows, bash elsewhere. A profile that
is not installed opens a tab explaining that (hollow status dot) —
it never silently substitutes another shell.

## Use

```sh
cargo run -p crabby-terminal -- [--profile powershell|bash] [--cwd DIR]
```

- `+ PowerShell` / `+ bash` buttons, `+` for the default profile
- Ctrl+Shift+T new tab · Ctrl+Shift+W close tab · Ctrl+Tab /
  Ctrl+Shift+Tab cycle · Alt+1..9 jump · click tab / × to switch/close
- Shift+PageUp/Down and mouse wheel scroll scrollback (2,000 lines)
- Ctrl+Shift+F find in scrollback + live screen: smart-case
  (lowercase query = case-insensitive), all matches highlighted,
  current match in Crabby orange, Enter/Shift+Enter/F3 step with
  wrap, `n of m` count, Esc closes; matches refresh as output
  streams without yanking the view
- Ctrl+Shift+L cycles Light/Dark/Glass chrome (the pane stays a
  dark terminal surface in every theme, like Windows Terminal)
- **Selection + clipboard** (`src/selection.rs`): drag to select
  (stream selection over scrollback + live screen, highlight in
  the pane), **Alt+drag selects a rectangular block** — the same
  column span on every line, for lifting one column out of
  tabular output; short lines extract as empty rows so the
  rectangle's line count and alignment survive, and the status
  bar reports the block's lines × columns on release and on
  copy. Double-click selects a word/path/flag, Ctrl+Shift+C
  copies to the OS clipboard, Ctrl+Shift+V pastes.
  **Bracketed paste** (DECSET/DECRST 2004, tracked per pane by
  the VT grid): when the foreground program enabled it, the
  paste is wrapped in `ESC[200~` … `ESC[201~` so it is inserted
  literally — a multi-line paste does not run — and any
  embedded paste terminator in the clipboard is stripped so it
  cannot close the bracket early and have the rest executed as
  typing. With the mode off, paste is the safe plain fallback:
  control characters (incl. ESC) are stripped and newlines
  become Enter, with a status-bar warning when a multi-line
  paste will run command lines. A plain click only focuses
  the pane.
- **Ctrl+click opens links**: http/https in the browser, e-mail
  as mailto:, file paths with the OS default app (relative paths
  resolved against the pane's cwd; missing files report in the
  status bar instead of failing silently). Other schemes are
  refused.
- Ctrl+= / Ctrl+- / Ctrl+0 zoom the terminal font (9–28pt,
  clamped); grid, panes and selection follow. The size is
  persisted in the session file (saved on zoom and on close)
  and restored on start.
- **Link detection** (`src/links.rs`): URLs (incl. bare `www.`,
  bracketed IPv6 hosts, bare `host:port/path` dev servers,
  Markdown-embedded links and scp-like git remotes), e-mail
  addresses (incl. `mailto:`) and file paths with `:line:col`
  or MSVC `(line,col)` (compiler errors, Windows drive, UNC
  and relative backslash paths) are underlined in the pane; the
  status bar counts visible links. OSC 8 explicit hyperlinks are
  parsed, and only http/https/mailto/file URIs are considered
  openable. Single-line links only (wrapped URLs are not joined).
- **Shell integration** (`src/shell_integration.rs`): OSC 133
  prompt/command/output/exit marks (plus the VS Code OSC 633
  variant, including `E` command-line and `P;Cwd=`/prompt-type
  properties) and cwd reports (OSC 7, OSC 9;9, iTerm2
  `1337;CurrentDir`) are scanned from PTY output per pane —
  gutter dots (green/red/accent) on prompt lines, last exit
  code in the status bar, Ctrl+Up/Down jumps between prompts,
  and the reported cwd follows the shell for session restore.
  Secondary/right/continuation prompts do not open command
  blocks, prompt redraws coalesce, and a cwd reported for a
  different host (SSH) is not adopted as a local directory.
  Cwd reports must be absolute and control-character free;
  payload, cwd, command-text, and block counts are capped.
  Shells without integration simply show none of this.
- **Profile import** (`src/profile_import.rs`):
  `crabby-terminal --import-profiles <file>` detects the format
  from the file name/content — Windows Terminal `settings.json`
  (JSONC, incl. `profiles.defaults.commandline` inheritance),
  VS Code `settings.json` (`terminal.integrated.profiles.*`,
  candidate-path arrays, source-only profiles reported skipped),
  `alacritty.toml` (`[shell]` and newer `[terminal.shell]`,
  multi-line args, trailing comments) or `kitty.conf`
  (`include` lines are reported, not followed) — and prints
  importable profiles plus what was skipped and why
  (hidden/generated profiles, unset shell, unrecognised files
  instead of a wrong-format guess). Reports are validated:
  empty/control-character commands are rejected, empty cwd is
  dropped, and duplicate names are renamed with a note, also
  when merging several files.
- **Session persistence** (`src/persistence.rs`): on by default
  in the per-OS config dir (`~/.config/crabby-terminal/` on
  Linux, `%APPDATA%\CrabbyTerminal\` on Windows,
  `~/Library/Application Support/CrabbyTerminal/` on macOS);
  `CRABBY_TERMINAL_SESSION=<path>` relocates the file and
  `=off` disables it. Tabs/profiles/cwds, the active tab, the
  split layout and the font size are restored on start and
  saved on zoom/close. Layout, directories and font only —
  running processes and scrollback cannot survive a restart
  and are not claimed to. Older session files without a
  `font-size` line restore at the default 13pt; out-of-range
  or non-finite sizes are clamped/defaulted. The split pane's
  title is saved too (optional seventh field, only when
  non-empty, so older builds still read the common file).
  Restore is capped (1 MiB file, 128 tabs, 256-char titles,
  4 KiB cwds — every tab respawns a shell), control
  characters are stripped from restored titles, duplicated
  `active`/`font-size`/`split` records are first-wins, and a
  BOM is tolerated. `SessionState::save_to`/`load_from` are
  the hardened file API: atomic temp+rename save (0600 on
  Unix, since the file lists directories and titles; an
  empty tab set refuses without touching the file) and a
  size-capped load with distinct UTF-8/oversize errors. The
  GUI still writes via `serialize` + `fs::write` and reads
  with `read_to_string` + `parse` (main.rs wiring to
  `save_to`/`load_from` is the follow-up); the caps and
  sanitizing above apply either way. Non-UTF-8 Unix cwds
  round-trip via `\xNN` byte escapes.
- **Split panes** (two panes max, honest scope): `Split right` /
  `Split down` buttons or Alt+Shift+= / Alt+Shift+-; the second
  pane is its own PTY session in the active tab's profile. Click a
  pane or Alt+arrows to focus — arrows move only along the split
  axis and never wrap past the edge pane (unfocused pane dims,
  cursor only in the focused pane), drag the divider to resize
  (20–80% clamp; a corrupt/non-finite stored ratio sanitises to an
  even split), wheel scrolls the pane under the cursor, × in the
  pane header or Ctrl+Shift+X closes the pane. Layout model:
  `src/panes.rs` (directional focus, swap-sides mirroring). Tab
  model (`src/tabs.rs`): move/insert keep activation on the same
  tab; close-others/close-to-right return removed tabs in order.
- Real PTY per tab: `forkpty` on Linux/macOS, ConPTY on Windows
  (10 1809+; older Windows reports honestly). Background tabs keep
  draining output. ANSI/VT: SGR 256/RGB, cursor/erase, scroll
  regions, alternate screen, OSC title (tab label follows it).
- **Sixel graphics** (`DCS ... q`, in the shared VT grid so the
  embedded CrabbyFiles pane renders them too): palette
  definitions in RGB and HLS, raster attributes (declared size;
  pixels drawn 1:1, aspect ratio not rescaled), repeat
  introducer, graphics CR/LF bands, P2 transparent/opaque
  background. Images anchor to the line they were printed on,
  scroll into scrollback with the text, are saved/restored with
  the alternate screen, and are erased by ED (row granularity;
  EL and text overwrite do not erase). Cursor moves to the line
  below the image. Bounds: 4 MiB DCS payload (over-cap strings
  are consumed to ST and discarded), images clipped to
  4096x4096 / 2 Mpx, at most 16 placements / 4 Mpx retained
  (oldest evicted).
- **Kitty graphics** (`APC _ G`, same shared grid): transmit
  (`a=t`), transmit+display (`a=T`), place (`a=p`), delete
  (`a=d`, all selectors: all/id/number/range/cursor/cell/
  cell+z/column/row/z; uppercase frees the stored data),
  query (`a=q`); formats RGB (`f=24`), RGBA (`f=32`), PNG
  (`f=100`, own decoder, IHDR checked against the caps
  before decoding); chunked transfers (`m=1`); zlib
  compression (`o=z`, bounded inflate); image ids (`i=`) and
  terminal-assigned ids for image numbers (`I=`), placement
  ids (`p=`, reuse replaces), source rectangle (`x/y/w/h`),
  cell-box sizing (`c`/`r`, one alone preserves aspect),
  in-cell offset (`X`/`Y`), z-index (negative under text),
  cursor policy (`C`), quiet replies (`q=1`/`q=2`), and
  OK/error replies written back to the PTY (also primary/
  secondary DA and DSR, which graphics detection pairs with
  `a=q`). Placements scroll/erase/save with the alternate
  screen exactly like sixel. Bounds: 4 MiB per APC string,
  16 MiB chunked base64 / decoded payload, sixel's
  4096x4096 / 2 Mpx image caps, 32 stored images, shared
  16-placement / 4 Mpx budgets, display boxes up to
  1024x1024 cells. Not supported (honest `ENOTSUPPORTED`
  reply, never silence): file/temp-file/shared-memory
  transmission (`t=f/t/s` — terminal output must not name
  local files to read), Unicode placeholders (`U=1`),
  relative placements, animation (`a=f/a/c`).
- **XTWINOPS reports** (`CSI Ps t`, shared grid): 11 window
  state (not iconified), 14 text-area size in pixels, 16
  cell size in pixels, 18 text-area size in cells, 20/21
  icon label / window title (OSC title, controls stripped).
  Cell pixels are renderer-reported and follow font zoom in
  the standalone terminal (fixed metrics in the embedded
  pane); the PTY winsize pixel fields carry the same
  geometry on Unix (ConPTY has no pixel fields, XTWINOPS
  still answers). Window *manipulation* from program output
  (iconify/move/resize/raise/maximize, title stack) is not
  honoured, and position/whole-screen queries (13/15/19)
  stay silent rather than inventing numbers the grid does
  not know.
- **iTerm2 inline images** (OSC 1337, same shared grid):
  `File=<args>:<base64>` (BEL or ST terminated) and the
  multipart `MultipartFile=` / `FilePart=` / `FileEnd` form
  render on the sixel/kitty placement model (anchor, scroll
  into scrollback, alt-screen save/restore, ED erase, shared
  retention budget). `inline=1` displays; a download request
  (`inline` absent or `0`) is consumed and dropped — terminal
  output never writes a file, and `name=` is never used as a
  path. `width=`/`height=` accept cells (bare number), `Npx`,
  `N%` of the grid, or `auto`; one dimension given preserves
  aspect, both given fit inside the box unless
  `preserveAspectRatio=0` stretches, and an auto image wider
  than the line scales down to fit. `size=` must match the
  decoded payload. Raster formats only — PNG/JPEG/GIF/WebP/
  BMP/Netpbm via the render crate's own decoders (animated
  images show the first frame); PDF/SVG payloads are refused
  rather than handed to those decoders. Bounds: 4 MiB per OSC
  string (other OSCs keep a 512-byte cap), 16 MiB multipart
  base64, header dimensions checked against the shared
  4096x4096 / 2 Mpx caps before decoding. The protocol has
  no reply channel, so malformed/oversized payloads drop
  silently instead of printing.

## Architecture / honest caveats

- The VT grid/parser is the CrabbyFiles embedded-terminal model,
  included by path (`src/lib.rs`) so there is one implementation
  while this crate stays isolated from the app crate. Follow-up:
  extract it to `crates/terminal-core` shared by both.
- The PTY layer (`src/session.rs`) is profile-aware (program+args),
  adapted from the embedded pane's fixed-shell spawn.
- Verified: unit tests (profiles incl. Windows candidate order,
  tab close/cycle semantics, missing-profile tab), a real bash PTY
  round-trip test, `x86_64-pc-windows-gnu` check, headless
  screenshot QA (`CRABBY_TERMINAL_DEMO=1
  CRABBY_TERMINAL_RENDER=out.ppm`). Not yet run on real Windows or
  a real Mac; PowerShell tab verified only in its not-installed
  state on this Linux VM (no `pwsh` here).
- Not yet: settings UI (font zoom is keyboard-only, though
  now persisted), packaging/installer entry. Block selection
  is standalone-terminal only; the embedded CrabbyFiles pane
  still selects linearly. Selection uses absolute line
  coordinates and re-anchors when scrollback trims at its
  2,000-line cap: the highlight stays on the same text, a
  partial trim clamps it to the first retained line (copy then
  returns the retained suffix; a block keeps its column span),
  and it clears only when the whole selection was trimmed
  away. Typing, pasting, or switching tabs still clears it.

## Agent API

`src/agent.rs` is a semantic agent facade (suite pattern:
explicit permissions, confirmation, audit; library only, no
MCP/network transport). Default grant is read-only tab
metadata. Screen text/titles/cwd need the separate
`can_read_output` grant (audited, counts only in the audit).
Opening a shell tab or running a program needs the separate
`can_execute` grant plus explicit confirmation on every
call; `run_argv` spawns one program directly with an argv
array — there is no shell-string or keystroke-input verb,
and shells/interpreters/exec-wrappers are refused as the
program. See `actions()` for the full catalog, including
honestly unavailable verbs.
