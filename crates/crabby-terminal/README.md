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
  the pane), double-click selects a word/path/flag, Ctrl+Shift+C
  copies to the OS clipboard, Ctrl+Shift+V pastes. Paste is
  sanitized — control characters (incl. ESC) are stripped and
  newlines become Enter, with a status-bar warning when a
  multi-line paste will run command lines; bracketed paste is
  not tracked by the grid yet, so this safe plain paste is the
  honest behaviour. A plain click only focuses the pane.
- **Ctrl+click opens links**: http/https in the browser, e-mail
  as mailto:, file paths with the OS default app (relative paths
  resolved against the pane's cwd; missing files report in the
  status bar instead of failing silently). Other schemes are
  refused.
- Ctrl+= / Ctrl+- / Ctrl+0 zoom the terminal font (9–28pt);
  grid, panes and selection follow.
- **Link detection** (`src/links.rs`): URLs (incl. bare `www.`),
  e-mail addresses and file paths with `:line:col` (compiler
  errors, Windows drive paths) are underlined in the pane; the
  status bar counts visible links. OSC 8 explicit hyperlinks are
  parsed, and only http/https/mailto/file URIs are considered
  openable. Single-line links only (wrapped URLs are not joined).
- **Shell integration** (`src/shell_integration.rs`): OSC 133
  prompt/command/output/exit marks and OSC 7 cwd are scanned from
  PTY output per pane — gutter dots (green/red/accent) on prompt
  lines, last exit code in the status bar, Ctrl+Up/Down jumps
  between prompts, and the reported cwd follows the shell for
  session restore. Shells without integration simply show none
  of this.
- **Profile import** (`src/profile_import.rs`):
  `crabby-terminal --import-profiles <file>` reads Windows
  Terminal `settings.json` (JSONC), `alacritty.toml` or
  `kitty.conf` and prints importable profiles plus what was
  skipped and why (hidden/generated profiles, unset shell).
- **Session persistence** (`src/persistence.rs`): with
  `CRABBY_TERMINAL_SESSION=<path>`, tabs/profiles/cwds, the active
  tab and the split layout are restored on start and saved on
  close. Layout and directories only — running processes and
  scrollback cannot survive a restart and are not claimed to.
- **Split panes** (two panes max, honest scope): `Split right` /
  `Split down` buttons or Alt+Shift+= / Alt+Shift+-; the second
  pane is its own PTY session in the active tab's profile. Click a
  pane or Alt+arrows to focus (unfocused pane dims, cursor only in
  the focused pane), drag the divider to resize (20–80% clamp),
  wheel scrolls the pane under the cursor, × in the pane header or
  Ctrl+Shift+X closes the pane. Layout model: `src/panes.rs`.
- Real PTY per tab: `forkpty` on Linux/macOS, ConPTY on Windows
  (10 1809+; older Windows reports honestly). Background tabs keep
  draining output. ANSI/VT: SGR 256/RGB, cursor/erase, scroll
  regions, alternate screen, OSC title (tab label follows it).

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
- Not yet: settings UI (font zoom is keyboard-only and not
  persisted), block/rectangular selection, bracketed paste,
  packaging/installer entry. Selection uses absolute line
  coordinates: if scrollback trims at its cap while a selection
  is held, the highlight can shift — typing or switching tabs
  clears it.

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
