# Unify Explorer — User Guide

Unify Explorer is a file explorer that looks and behaves the same on Windows
and Linux, so switching systems doesn't mean relearning your file manager.
It is a single self-contained program with no dependencies above the
operating system.

> Status: pre-release (0.1.0). The Linux build is the reference; the Windows
> backend compiles but is still being verified on real hardware. See
> `docs/ARCHITECTURE.md` for an honest status table.

## Getting around

- **Sidebar** — quick access to Home, Desktop, Documents, Downloads,
  Pictures, Music, Videos, and the system root/drive.
- **Toolbar** — Back, Forward, Up, Refresh; an editable address bar; and a
  search box that filters the current folder as you type.
- **Breadcrumbs** — click any segment of the path to jump there.
- **Tabs** — open folders in tabs, pin the ones you live in, reopen closed
  tabs, and pick up your session where you left off.
- **Dual pane** — two folders side by side for copy/move workflows.
- **Views** — four of them, switchable in the top bar (or Ctrl+1…4) and
  remembered between runs:
  - **List** — details with sortable Name/Type/Size/Modified headers.
  - **Grid** — icon tiles.
  - **Columns** (Miller) — one column per folder level; click a folder to
    drill in, ← goes back, and selecting a file shows its preview in the
    last column.
  - **Gallery** — a large preview with a filmstrip underneath; ←/→ (or the
    edge chevrons, or the mouse wheel) browses, double-click opens.
  Toggle hidden files from the header. Folders with 100,000 files stay
  scrollable — only visible rows are drawn.
- **Terminal** — Ctrl+` (or the *Term* button) opens a real shell in a
  bottom pane, starting in the current folder, with colors and scrollback
  (Shift+PageUp/PageDown or the wheel). Ctrl+` again hides it; the shell
  keeps running. Linux only for now.

## Working with files

- **Select** — click, Ctrl+click to toggle, Shift+click for a range,
  Ctrl+A for all. Arrow keys move the selection.
- **Open** — double-click or Enter.
- **Copy / cut / paste** — Ctrl+C, Ctrl+X, Ctrl+V (also in the right-click
  menu). Paste, delete, and drag-and-drop run as background jobs in a
  queue with a progress dialog (overall + per-job bars, pause/resume/
  cancel; Esc hides it while jobs keep running). If a destination file
  already exists you're asked: Replace, Skip, or Keep both, optionally
  applied to all remaining conflicts. Settings → Behavior → **Verify
  copies** SHA-256-checks every copied file.
- **Undo / redo** — Ctrl+Z / Ctrl+Y undoes copy, move, delete-to-trash,
  and rename.
- **Rename** — F2 for one file; **Batch Rename** (right-click) for patterns
  like `{name}`, `{n:04}`, `{date}` with a live preview.
- **Delete** — Del sends to the Trash/Recycle Bin, never straight to gone.
- **New folder** — Ctrl+Shift+N.
- **Preview** — a details/preview pane for images, text, media metadata
  (EXIF/ID3/FLAC), PDFs, and hex; **Space** opens Quick Look.
- **Archives** — browse and extract ZIP files; compress selections to ZIP.
- **Find duplicates** — size-then-hash duplicate finder (right-click menu).
- **Disk usage** — treemap view of what's eating space.
- **Tags, labels, ratings** — right-click → *Tags & Rating…* assigns a
  Finder-style color label, a 0–5 star rating, and comma-separated tags
  to the selection (multi-select works; the dialog prefills what the
  selection shares). Colored dots and stars show next to names in list,
  grid, column, and dual-pane views. The sidebar **TAGS** section lists
  every tag with its count — click one to filter the current folder to
  items carrying it, click again (or *All items*) to clear. Metadata
  persists in the library sidecar (`library.toml` in the data dir,
  portable-mode aware) and follows renames.
- **Git badges** — in a Git work tree, changed items get a status pill
  (**M** modified, **A** added, **?** untracked, **R** renamed, **D**
  deleted, **U** conflict); folders aggregate the most severe badge
  inside them. Refreshed on navigation and F5; needs `git` on PATH.
- **Drag shelf** — Ctrl+Shift+D toggles a shelf panel for collecting
  files across folders: drag items onto it (dragging to the bottom edge
  reveals it), right-click → *Add to Shelf*, or drop files from another
  app onto it. Click chips to select a subset, right-click a chip to
  remove it, then **Copy Here** / **Move Here** into the current folder —
  or drag chips back out onto the listing to copy them there.
- **Drag out to other apps** — drag selected files (or shelf chips)
  past the window edge and drop them into another application (XDND on
  X11, `wl_data_device` on Wayland); the cursor shows whether the
  target accepts. Dropping files *in* from other apps works the same
  way, including onto the shelf. Copying also fills the primary
  selection, and middle-click pastes it. Large clipboard payloads use
  incremental (INCR) transfers on X11.
- **Paste clipboard as file** — Ctrl+Alt+V (or right-click menu) writes
  the clipboard into the current folder: an image becomes
  `Clipboard Image.png` (`.jpg`/`.bmp`/… by type), plain text becomes
  `Clipboard.txt`. A copied file list still pastes as files.
- **Search** — instant filename search with operators, e.g. `ext:pdf`,
  `size:>10mb`, `dm:today`, `!exclude`, `a|b`.
- **Search everywhere** — Ctrl+Shift+F searches your whole home folder
  from a persistent index that builds in the background on first launch
  (watch the status bar) and updates incrementally after that. Folder
  sizes are indexed too, so `size:>1gb folder:` finds space hogs.
  Enter opens a folder or reveals a file in its parent.
- **Content search** — the index also tokenizes small text, code, and
  markdown files (up to 1 MiB each), so `content:word` and
  `content:"exact phrase"` search inside files, ranked by match count
  with a highlighted snippet under each result. Camel-case and
  snake_case names are split, so `content:query` finds
  `parseQueryString`. Combine freely: `ext:md content:"launch plan"`.
- **Saved searches / collections** — in Search everywhere, Ctrl+S
  saves the current query as a named collection in the sidebar
  *SAVED SEARCHES* section (a smart folder: it re-runs live against
  the index every time you open it). Click to open, ✕ on hover to
  remove. A few defaults (Documents, Large files, Images) are seeded
  on first run. Collections persist in `library.toml` alongside tags.
- **Network locations** — sidebar *NETWORK → Connect…* (or command
  palette) browses SMB shares (`smb://server/share`), WebDAV, FTP, and
  HTTP(S) directory listings in a virtual listing: Enter/double-click
  opens (files download to a temp folder first), Backspace goes up,
  Delete removes, Ctrl+Shift+N creates a folder, Ctrl+V uploads pasted
  local files, Esc disconnects. HTTP listings are read-only. Saved
  connections appear in the sidebar; **passwords are kept in memory for
  the session only and never written to disk**, so reconnecting after a
  restart asks again.
- **Nearby sharing** — right-click → *Share Nearby…*: pick a nearby device,
  confirm the matching PIN on both ends, and transfer files over your
  local network at full speed, end-to-end encrypted. Works Windows↔Linux.
  While receiving, the dialog shows a **pairing QR code** (name, key
  fingerprint, PIN, address) the sender can scan instead of typing.
  Accepting a transfer **trusts that device's key** (trust on first use):
  trusted devices are badged in the list, can be allowed to **auto-accept**
  in Settings → Nearby, and if a known name ever presents a *different*
  key you get a loud key-mismatch warning. Transfers show progress with
  **Pause/Resume** (Ctrl+P) and **Cancel**; pausing holds the encrypted
  session, cancelling removes partial files.

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| Ctrl+L | Focus address bar (selects all) |
| Ctrl+F | Focus search (current folder) |
| Ctrl+Shift+F | Search everywhere (global index) |
| Ctrl+S (in Search everywhere) | Save search as collection |
| Ctrl+T / Ctrl+W | New tab / close tab |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+Shift+P | Command palette |
| Ctrl+A | Select all |
| Ctrl+C / Ctrl+X / Ctrl+V | Copy / cut / paste |
| Ctrl+Shift+C | Copy path |
| Ctrl+Shift+N | New folder |
| Ctrl+H | Show/hide hidden files |
| F2 | Rename |
| F5 | Refresh |
| F6 or Tab (dual pane) | Switch pane |
| Space | Quick Look |
| Enter | Open selection |
| Backspace | Up one folder |
| Delete | Move to Trash |
| ↑ / ↓ (Shift extends) | Move selection |
| Ctrl+1 / 2 / 3 / 4 | List / Grid / Columns / Gallery view |
| Ctrl+` | Toggle terminal pane |
| Ctrl+, | Settings |
| Ctrl+Shift+D | Toggle drag shelf |
| Ctrl+Alt+V | Paste clipboard as file |
| ← / → | Move selection (grid/gallery); back / drill in (columns) |
| Esc | Clear search / close dialog / quit |
| Ctrl+Z / Ctrl+Y | Undo / redo file operation (text fields: text undo) |

In text fields: Home/End, Shift+arrows to select, Ctrl+A select all.

## Settings

Press **Ctrl+,** (or the ⚙ button, the command palette, or right-click →
*Settings…*). Changes apply immediately and save automatically:

- **Appearance** — Light / Dark / System theme (System follows your OS),
  accent color, density (Compact / Comfortable / Spacious), font size,
  preview pane, dual pane.
- **Behavior** — show hidden files, confirm before moving to trash,
  open items with a single or double click.
- **Nearby** — device name shown to nearby devices, visibility
  (Everyone / Trusted only / Hidden — only Everyone announces on the
  network; manual address + PIN / pairing QR always works), the folder
  received files land in (blank = the folder you're looking at), and the
  **trusted devices** list: per-device auto-accept toggle and Remove.
- **Index** — search-index roots and excluded folders (comma-separated,
  `~` = home; blank roots = home), with *Apply & reindex*.
- **About** — version, settings/data locations, portable-mode status.

Settings live in `~/.config/unify-explorer/settings.toml` on Linux
(`%APPDATA%\UnifyExplorer\settings.toml` on Windows); the search index
and other data live in `~/.local/share/unify-explorer/`. Unknown keys in
the file are preserved.

**Portable mode:** put a `portable.txt` file beside the executable (or set
`UNIFY_PORTABLE=1`) and config + data move to a `unify-explorer-data/`
folder beside the executable instead — handy for a USB stick.

## Install

- **Linux:** `cargo build --release && packaging/linux/install.sh`
  (installs to `~/.local`; `--uninstall` removes it).
- **Windows:** see `packaging/windows/installer-notes.md`.
- **macOS:** not supported yet — see `packaging/macos-notes.md`.
