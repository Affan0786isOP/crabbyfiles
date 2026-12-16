# Crabby Launcher / Suite Registry

`crates/crabby-launcher` is the Crabby suite's Start menu and
app registry. Workspace member crate (path dependencies
only, zero new external dependencies).

## What it does

- **Suite registry**: one catalog entry for every known
  Crabby suite app (28: CrabbyFiles, Task Manager, Terminal,
  Text Editor, Image Viewer, Browser, Mail, Calendar, Notes,
  Media, PDF Reader, Archive, Backup, Store, Device
  Manager, Disk Management, Event Viewer, Services,
  Firewall, Security Center, Recovery, Calculator, Clock,
  Paint, Clipboard, Settings, Crabby Shell, Launcher), each
  with category, search keywords, argv, a drawn vector icon
  glyph, and honest notes where an entry is not a plain
  binary (Settings opens the Settings view inside Crabby
  Shell: `crabby-shell --view settings`).
- **Discovered apps**: Linux `.desktop` files from the XDG
  application directories (real scan, field codes stripped,
  `NoDisplay`/`Hidden` honored, categories mapped), and
  Windows Start Menu entries from the per-user and all-users
  Programs folders (`.url` and exported `.shortcut` fixtures
  parsed; binary `.lnk` listed by name, not launchable yet).
- **Sections**: Pinned (user-ordered), Recent (last
  launched), Frequent (launch count), categories with
  counts, alphabetical All apps.
- **Search**: ranked multi-token AND search over name,
  keywords, description, category and program; exact/prefix
  name matches rank first, pinned/frequent float slightly.
- **Launch plans**: argv only, spawned directly, never
  through a shell. Shell command payloads, URL targets and
  non-launchable entries are refused with a reason.
  `Terminal=true` apps wrap in `$TERMINAL -e` when set.
- **Customizable Start**: Windows-style (four-pane button,
  Pinned + Recommended + All apps), Linux-style (app-grid
  button, category sidebar + grid) and Crabby style (crab
  button, hero + Pinned + Frequent), switchable live in the
  UI (toolbar or F1/F2/F3). The default follows the host
  convention; Crabby is opt-in. Style, pins and usage
  persist with `--store PATH`.
- **Agent API**: library facade with permissions
  (read / launch / launch-discovered / pin), confirmation
  for control actions, audit entries for every attempt, and
  launch returning the exact argv plan before any spawn.

## Honest limits / stubs

- `.lnk` binary target parsing is not implemented; those
  Start Menu entries are discovery-only and labelled.
- URL shortcuts are modelled but open through the OS
  handler, not a direct spawn.
- Discovered icons are drawn glyphs/initials, not icon
  files from the source entries.
- No scroll physics yet: grids show what fits plus a
  "+n more" note; search and categories narrow the list.
- The agent API is not a network endpoint.

## Integration notes for the coordinator

1. Add `crates/crabby-launcher` to the root workspace
   members; drop the crate's `[workspace]` table and its
   `Cargo.lock`.
2. When a suite app is added/renamed, update
   `SUITE_APPS` in `src/registry.rs` and the known-list in
   its completeness test together; the test fails otherwise.
3. Crabby Shell's built-in launcher and this crate overlap:
   the intended end state is the shell embedding this
   registry/style model (or spawning `crabby-launcher`), so
   there is one Start implementation. Settings currently
   launches as `crabby-shell --view settings`; if the shell
   grows that flag, keep the registry argv in sync.
4. `src/chrome.rs` is the suite chrome copy (same as
   crabby-clock/crabby-calculator) until a shared suite-ui
   crate is extracted.

## QA

```sh
cargo test --manifest-path crates/crabby-launcher/Cargo.toml
cargo run --manifest-path crates/crabby-launcher/Cargo.toml -- \
  --theme light --style windows --render out.png
```

Screenshot QA (Light/Dark/Glass, all three Start styles,
search and section states) lives outside the repo in the
marketing batch folder.
