# Crabby Terminal

Tabbed terminal for PowerShell and bash on Crabby's own UI
engine — small, fast, no webview. Tier 1 standalone app;
manifest: `apps/terminal/app.toml` (schema:
`docs/APP_MANIFEST.md`), crate: `crates/crabby-terminal`,
binary/package id: `crabby-terminal`.

## What it does

- Real PTY tabs (forkpty on Linux/macOS, ConPTY on Windows):
  PowerShell and bash profiles on every OS; a profile that is
  not installed opens an explanatory tab instead of silently
  substituting another shell.
- Full VT grid: truecolor, scrollback with find
  (case/whole-word), split panes, drag/block selection,
  bracketed paste, sixel/kitty/iTerm2 inline images,
  shell-integration prompt marks, clickable links/paths.
- Session layout, font size and theme restore on start from
  an owner-only, bounded session file; profile import
  (report-only) from Windows Terminal / alacritty / kitty
  configs via `--import-profiles`.
- Chrome localized en/fr/de/es (`--locale`,
  `CRABBY_TERMINAL_LOCALE`, `CRABBY_LOCALE`, `LC_ALL`/`LANG`;
  unsupported `--locale` exits 2); shell output, profile
  names and engine diagnostics stay as written.
- Agent verbs (`terminal.health`, `terminal.list_profiles`,
  `terminal.list_tabs`, `terminal.read_output`,
  `terminal.read_scrollback`, `terminal.activate_tab`,
  `terminal.scroll_tab`, `terminal.close_tab`,
  `terminal.open_tab`, `terminal.run_argv`): health/metadata
  are read-gated counts and labels only (titles/cwd need the
  output grant), output reads are sensitive-gated and
  audited, and open/run/close need explicit confirmation of
  the exact argv. Shell-string execution, keystroke
  injection and settings changes are never offered to
  agents.

## Honest limits

- Real-Windows ConPTY + PowerShell verification still owed;
  macOS PTY/resize/signal proof also owed. No real-Windows
  or Mac claims from VM/CI evidence.
- Not yet released as a standalone download; no signing or
  store submission claimed. Associations are
  proposed-owner-confirm with `default_for = []`: a terminal
  claims no file types, and scripts are never executed by
  double-click through Crabby Terminal.
- Screen-reader proof with a real AT still owed;
  native-speaker review of fr/de/es chrome still owed.
