# Feature Catalogue — Researched 2026-12-13

Sources: Reddit sentiment summaries (Directory Opus mentions), XDA/How-To
Geek coverage of Explorer alternatives and complaints, competitor feature
sets (Directory Opus, Total Commander, XYplorer, Files, OneCommander),
Everything (voidtools) search, macOS Finder. All features below are in
scope for the full product; tiers are about build order, not inclusion.

## What people love most (recurring themes)

1. **Speed above all** — instant folder open, no lag, no freezing on copy.
   The #1 complaint about Windows 11 Explorer and #1 praise for alternatives.
2. **Dual pane + tabs** — two folders side by side, tabs in each pane,
   tab groups/workspaces saved per workflow, pinned/locked tabs, reopen
   closed tab, session restore.
3. **Queued, resumable file operations** — copy queue, pause/resume,
   verified copy (checksum), better conflict handling, undo everything.
4. **Instant search (Everything-style)** — filename index over whole drives,
   results as you type, operators (`ext:`, `size:>1gb`, `dm:today`,
   `!exclude`, regex), folder sizes in results.
5. **Batch rename** — patterns, wildcards, regex, numbering, metadata-based
   (date/EXIF), live preview.
6. **Duplicate finder + folder sync/compare** — the tools people cite for
   actually paying for Directory Opus/Total Commander.
7. **Tags, color labels, ratings, comments** — organization beyond folders
   (Finder/XYplorer style), searchable everywhere.
8. **Quick Look preview** — Spacebar instant preview of anything (images,
   PDF, video, code, archives), arrow through selection, markup/trim.
9. **Column view + branch/flat view** — Finder columns for deep trees;
   flatten a folder tree into one list (XYplorer branch view).
10. **Customization + scripting** — custom toolbars/buttons/menus/hotkeys,
    custom columns, saved layouts, scripting for repetitive tasks.
11. **Collections / virtual folders / smart folders** — group files from
    anywhere; saved searches that stay live.
12. **Portable mode** — run from USB, settings travel with you (XYplorer).

## Full catalogue by area

### Navigation & views
Dual pane (horizontal/vertical), quad view option, tabs + tab groups +
workspaces/layouts, pinned tabs, breadcrumb with dropdowns + editable path
with autocomplete, column view, branch/flat view, gallery/filmstrip view,
grouping by any attribute, per-folder view memory, folder tree sidebar,
favorites/history/recent, type-ahead jump, filter bar (instant, regex),
folder sizes always visible, disk-usage treemap view.

### Operations
Copy/move queue with pause/resume/verify, undo/redo history panel,
batch rename studio, duplicate finder (name/size/hash/similar images),
folder compare & sync (one/two-way, scheduled), split/join files,
checksum create/verify (CRC/MD5/SHA), secure delete, encrypt/decrypt
files/folders (vault), new folder with selection, compress/extract all
archive formats, image convert/resize/rotate batch, PDF merge/split,
metadata batch edit (EXIF/ID3/tags/ratings/comments).

### Search & organization
Everything-style instant index (NTFS USN journal / Linux fanotify+index),
content search + OCR text extraction, semantic/AI local search (optional,
on-device), saved searches/smart folders, tags + color labels + ratings,
collections, auto-organize rules (watch folder → sort by rules),
recent/frequent smart lists, duplicate & large-file cleanup assistant.

### Preview & media
Spacebar Quick Look for everything, preview pane with metadata, built-in
image viewer/editor (crop/annotate), video/audio player with trim,
text/code viewer with syntax highlighting, hex viewer, font preview,
archive contents preview, 3D model preview, markdown render.

### Sharing & connectivity
Nearby sharing (our protocol, PIN/QR, encrypted), QR-code share to phone,
SMB/NFS/FTP/SFTP/WebDAV, cloud drives (OneDrive/Google Drive/Dropbox
placeholders), phone/MTP, send-to, share sheet integration, temporary
download link via local server (LAN share link).

### Power & customization
Command palette, fully remappable shortcuts, custom toolbar buttons/
menus/status bar, custom columns (scripted), scripting API + plugin API
(sandboxed), themes + icon packs, portable mode, settings sync/export,
terminal integration (embedded terminal pane, open here), Git status
badges + basic Git actions, environment-variable/path copy formats
(Unix/Windows/WSL path conversion), admin/elevated mode, file locking
indicator (who/what has it open), version history/snapshots where FS
supports, recycle-bin/trash management with restore-to-original.

### Quality of life people beg for
No ads/recommendations ever, no OneDrive nagging, context menu that is
complete in one level, folder size column, file extensions always
controllable, copy path/name in one click, paste-as-file from clipboard
image/text, drag shelf (drop stack to collect files), clipboard file
history, middle-click folder → new tab, scroll-tab switching, rename
with Tab to next file, natural sort, remember scroll/selection per folder.
