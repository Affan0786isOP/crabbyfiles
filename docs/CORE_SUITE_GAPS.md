# Core suite release-quality gaps

Ranked audit of the 19 core suite apps (Explorer, Browser, Mail,
Calendar, Notes, Media, PDF, Archive, Backup, Store, Office,
Terminal, Text Editor, Image Viewer, Task Manager, Paint,
Calculator, Clock, Clipboard), depth-first per Roshan's
2026-12-16 directive. Kernel/compat/distro/shell/Settings breadth
is paused behind core suite completion. Evidence is VM/CI only;
nothing here claims real-Windows/Mac proof.

## Closed 2026-12-16 (this round)

- Calendar: ICS absolute `TRIGGER;VALUE=DATE-TIME` reminders
  import (before/at/after start, TZID/floating forms, honest
  warn-and-skip for unrelatable zones); `RELATED=END` conversion
  sign fixed.
- Explorer: FTP RMD folder delete and RNFR/RNTO rename in core
  and wired in the app (mock-server tested; empty folders only,
  no recursive FTP delete).
- Browser: paint-time `overflow:hidden/auto/scroll/clip`
  clipping to the padding box, nested intersection, per-axis
  values, hit boxes shrunk to the clip. No scrollbars/scroll
  offsets invented.
- Media: Matroska/WebM EBML probe demux (container, tracks,
  chapters, duration, embedded subtitle listing). Cluster
  extraction and enclosed-codec decoding still unclaimed.
- Paint: text tool rasterizing into the active layer (size,
  colour, synthetic bold, multi-line, one undo step). Committed
  text is pixels, not an editable text layer; single UI font,
  no IME composition.

## Remaining, ranked

1. Media decode depth: SILK/Hybrid Opus, AAC/ALAC (MP4/M4A),
   video frame decoding, Matroska cluster extraction (embedded
   subtitle cues), WASAPI/CoreAudio output backends. Largest
   honest-stub surface in the suite.
2. Archive: encrypted-entry decryption (ZIP/7z/RAR detection
   exists, decryption refused), 7z/RAR writing, compressed RAR
   extraction.
3. PDF: signature creation (fields display only), plus
   real-document fidelity checks beyond synthetic fixtures.
4. Browser: scrollable overflow (scrollbars/offsets),
   overflow on inline boxes, root overflow propagation,
   border-radius clip shaping, zlib preset dictionaries.
5. Explorer: FTP folder upload, drag-out on unsupported
   platforms, permissions editing on unsupported platforms;
   dead i18n strings `net.ftp_rmd_unsupported` /
   `net.ftp_rename_unsupported` to remove from all 7 catalogs.
6. Task Manager: Windows suspend/resume and set-priority
   machinery, network/disk I/O counters on unsupported
   platforms.
7. Paint: font picker, IME composition, editable text layers.
8. Calendar: absolute triggers on recurring events repeat at
   the first occurrence's offset (model is start-relative).
9. Screenshot thin spots (2026-12-16 counts): Notes 12,
   Task Manager 12, Clock 12, Clipboard 12, Paint 12,
   Archive 13 — add surface coverage as those apps deepen.
10. Real-hardware verification debt across all apps: Windows
    and Mac runs, high-DPI, real FTP/CalDAV/IMAP servers.
    CI (Linux/Windows/macOS/Nix) is the current ceiling.
