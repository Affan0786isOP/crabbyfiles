# Core suite release-quality gaps

Ranked audit of the 19 core suite apps (Explorer, Browser, Mail,
Calendar, Notes, Media, PDF, Archive, Backup, Store, Office,
Terminal, Text Editor, Image Viewer, Task Manager, Paint,
Calculator, Clock, Clipboard), depth-first per Roshan's
2026-12-16 directive. Kernel/compat/distro/shell/Settings breadth
is paused behind core suite completion. Evidence is VM/CI only;
nothing here claims real-Windows/Mac proof.

## Closed 2026-12-16 (gap rounds)

- Calendar: ICS absolute `TRIGGER;VALUE=DATE-TIME` reminders
  import (before/at/after start, TZID/floating forms, honest
  warn-and-skip for unrelatable zones); `RELATED=END` conversion
  sign fixed.
- Explorer: FTP RMD folder delete, RNFR/RNTO rename, and
  recursive folder upload (MKD + STOR) in core and wired in the
  app (mock-server tested; empty folders only for delete, no
  recursive FTP delete). The dead `net.ftp_rmd_unsupported` /
  `net.ftp_rename_unsupported` i18n strings are gone from all
  catalogs (verified by grep; i18n parity tool reports 0 errors).
- Browser: paint-time `overflow:hidden/auto/scroll/clip`
  clipping to the padding box, then scrollable overflow proper
  (auto/scroll offsets, overlay scrollbars, wheel/drag/track).
- Media: Matroska/WebM EBML probe demux (container, tracks,
  chapters, duration) and embedded text subtitle cue extraction
  from Clusters. Enclosed-codec decoding still unclaimed.
- Paint: text tool rasterizing into the active layer, with a
  system font-family picker (true preview/commit). Committed
  text is pixels, not an editable text layer; no IME composition.
- Archive: traditional ZipCrypto decryption (stored/deflate)
  with password APIs in the app; WinZip AES / strong / 7z / RAR
  encryption still detection-only (see remaining #2).
- PDF: signature creation + verification (Ed25519 detached CMS).
- Archive: 7z writing end to end. Core `SevenZipWriter` emits
  one solid folder (Copy, or Deflate when that shrinks it —
  there is no LZMA encoder in the tree, so output is never
  claimed to be LZMA), plain header, pack/folder/substream
  CRC-32s, UTF-16LE names, empty-stream/empty-file bits for
  empty files and directories, Windows attributes with the Unix
  mode in the high bits (libarchive layout). Wired into the
  Archive app Format cycle (ZIP/TAR/TAR.GZ/7Z), Explorer
  context menu + command palette ("Compress to 7Z", all i18n
  catalogs), and the agent `create_archive` format (`7z`).
  Round-trip tested through the app model and Explorer extract;
  header structure cross-checked against the libarchive
  fixtures and an independent Python parse (signature/start/
  header CRCs, raw-deflate payload). No external 7z/libarchive
  binary exists on the build VM, so third-party-reader interop
  is not yet proven. No timestamps are written (the create
  model carries none).
- Explorer: Unix permissions editing completed end to end. The
  Properties rwx/setuid/setgid/sticky checkboxes already existed;
  they now sit on a core permissions API (validated 0000-7777,
  read-back after chmod, kernel-dropped bits reported instead of
  claimed), an editable octal field synced with the checkboxes
  (invalid octal blocks Apply), undo/redo for mode changes, and a
  disabled, explained state when the mode cannot be read instead
  of a fake 0000 grid. Windows keeps attribute checkboxes with an
  honest no-ACL note; other platforms say permissions editing is
  unsupported. Multi-select still shows permissions for single
  items only. Light/Dark/Glass screenshots in
  screenshots/file-explorer/properties/ (headless render scene
  `properties-permissions`; Linux VM only).
- Agent: fixed a pre-existing compile break on main
  (`restore_queue` gained a `&Library` parameter in the media
  merge; the agent undo call site was not updated), which was
  failing `cargo check -p crabby-agent` before this round.

## Remaining, ranked

1. Media decode depth: SILK/Hybrid Opus, AAC/ALAC (MP4/M4A),
   video frame decoding, WASAPI/CoreAudio output backends.
   Largest honest-stub surface in the suite.
2. Archive: encrypted-entry decryption beyond ZipCrypto
   (WinZip AES and AES-256 7z both need HMAC-SHA1; no audited
   SHA-1 in tree), compressed RAR extraction, an LZMA encoder
   so 7z output can use the format's native coder, third-party
   7z interop verification, and create-model timestamps.
   RAR writing stays unoffered (proprietary format).
3. PDF: real-document fidelity checks beyond synthetic
   fixtures.
4. Browser: overflow on inline boxes, root overflow
   propagation, border-radius clip shaping, zlib preset
   dictionaries.
5. Explorer: drag-out on unsupported platforms; Windows NTFS ACL
   editing and multi-select permissions editing.
6. Task Manager: Windows suspend/resume and set-priority
   machinery, network/disk I/O counters on unsupported
   platforms.
7. Paint: IME composition, editable text layers.
8. Calendar: absolute triggers on recurring events repeat at
   the first occurrence's offset (model is start-relative).
9. Screenshot thin spots (2026-12-16 counts): Notes 12,
   Task Manager 12, Clock 12, Clipboard 12 — add surface
   coverage as those apps deepen. (Archive 16, Paint 15 after
   this round; gallery 928 PNGs, index recounted.)
10. Real-hardware verification debt across all apps: Windows
    and Mac runs, high-DPI, real FTP/CalDAV/IMAP servers, and
    a third-party 7z reader opening Crabby-written archives.
    CI (Linux/Windows/macOS/Nix) is the current ceiling.
