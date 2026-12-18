# Explorer link services

Core module: `crates/core/src/links.rs` (re-exported from
`crabby-core`). This closes a real Explorer gap: the core could
copy/move/trash and follow links, and the launcher could parse
`.lnk` files, but nothing could create, inspect, or repair a
link or shortcut.

## What landed

- Create symbolic links (file and directory kinds, validated
  against the target), hard links (regular files only), with
  absolute / relative / as-given stored-target styles. Relative
  is the default so a link and its target can move together.
- Conflict policies that never destroy data: fail, unique name
  (`name (1).ext`, broken symlinks count as occupied), or
  replace-link-only (an existing symlink may be replaced; a
  real file or directory is always refused).
- Inspect: raw stored target, one-hop and final resolved
  target, full chain with loop detection (40-hop cap), broken
  detection, target-is-dir, Unix hard-link count.
- Tree scan for broken/looping links: bounded depth/entries,
  never descends into symlinked directories, deterministic
  order, truncation and unreadable entries reported, totals
  counted past the listed cap.
- Repair: candidates by missing file name under search roots
  (same parent-folder name ranks first), and repointing that
  refuses non-links, is atomic on Unix (temp symlink + rename),
  and leaves the old target intact on failure.
- Batch link plans (one link per source into a destination
  folder) with per-item status, re-validated at execution.
- Shortcut files: freedesktop `.desktop` `Type=Link` entries
  (no `Exec` can be written or accepted), Windows `.url`
  Internet Shortcuts, and `.lnk` Shell Links (MS-SHLLINK
  writer with LinkInfo Unicode local base path + Unicode
  StringData, plus a defensive reader). All writers refuse
  control characters/newlines in fields, so names and targets
  cannot inject extra keys. Shortcut writes use `create_new`
  and never write through a symlink.

## Honest limits

- Windows directory-symlink creation may need Developer Mode
  or elevation; the OS error is surfaced verbatim.
- Junction creation is not offered (reparse-point ioctls);
  directory symlinks cover the Explorer use case.
- `.lnk` writing emits no IDList; resolution uses LinkInfo,
  the normal fallback. Verified: a core-written `.lnk` parses
  back through the launcher's `parse_lnk` with target,
  relative path, working directory, arguments, icon, and
  comment intact.
- Real-Windows and real-Mac proof is still owed; evidence here
  is Linux unit tests only. UI wiring (context-menu "Create
  link / shortcut", broken-link repair dialog) is the next
  step and is not claimed by this bundle.
