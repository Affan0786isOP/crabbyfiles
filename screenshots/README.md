# Crabby Screenshots

Every CrabbyFiles / Crabby suite / Crabby shell screenshot captured during development, organized by OS function so anyone can review the current state of each surface. Light, Dark and Glass theme variants are included where they were captured.

**1195 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. Oversized uncompressed framebuffer dumps were palette-quantized to keep the repository lean, with no visible change at review size. The overnight2-6 staging queue brought the gallery from 426 to 632 (231 shots added across rounds 2-6; 25 older same-name suite renders were replaced by the newer round-3 renders when loose shots were filed into their app folders). Morning a11y wiring (2026-12-16) added `accessibility-i18n/a11y-wiring-{light,dark,glass,high-contrast,large-text}.png`. Morning visual polish (2026-12-16) recaptured `apps/text-editor/text-editor-{light,dark,glass}.png` — the old Dark/Glass pair was an exact duplicate because the empty-document minimap panicked the headless render — and added `file-explorer/views-themes/explorer-home-{light,dark,glass}.png` for the Crabby-identity Explorer theme. A sha256 audit of every PNG in this folder now finds no exact duplicates. Morning4 staging (2026-12-16) merged the apps/shell/settings/browser/media/mail/agent/compat/kernel/distro/packaging/a11y/visual branches, bringing the gallery from 632 to 707 (75 net new PNGs: apps depth, settings apply confirmations, shell desktop/calendar, browser CSS-media, media video, a11y wiring, Explorer home); index recounted against disk. Morning-4 visual round recaptured the 9 canonical Light/Dark/Glass shots for `apps/launcher`, `apps/lock`, and `apps/notifications` in place after fixing label truncation/padding (count unchanged by that recapture). Morning-4 distro/Store round added 18 `system/first-boot/` Light/Dark/Glass shots (707 to 725); integrator recounted index against disk and sha256-audited for exact duplicates. Morning-5 a11y input wiring (2026-12-16) added `accessibility-i18n/a11y-input-{light,dark,glass}.png` (sticky/slow/bounce keys in the real input path; 725 to 728). Morning-5 visual OS round (2026-12-16) unified the five admin apps (Firewall, Event Viewer, Services, Disk Management, Task Manager) onto the shared navy OS header band + wallpaper background and added 15 `morning5-*-{light,dark,glass}.png` shots under their `apps/` folders (728 to 743 after the a11y-input shots; integrator recounted 743 PNGs on disk). Morning-6 visual OS round (2026-12-16) brought the remaining flat-beige suite surfaces (Backup, Device Manager, Security Center, Recovery, Calendar) onto the shared navy OS header band + wallpaper, gave Image Viewer navy toolbar/filmstrip/status chrome and Archive a drawn crab tile + navy status bar, adding 21 `morning6-*-{light,dark,glass}.png` shots under their `apps/` folders (743 to 764); sha256 audit finds no exact duplicates. Morning-6 Office GUI wiring (2026-12-16) added 6 `apps/office/office-open-*.png` shots (sample .docx in Light/Dark/Glass, .odt, in-window Open prompt, open-error state; 764 to 770 after the visual round; integrator recounted 770 PNGs on disk). Morning-6 distro/Settings round (2026-12-16) added `apps/installer/morning6-installer-manifest-{light,dark,glass}.png` (Summary step with digest-sealed install manifest + preflight refusal; 770 to 773 after the visual and Office rounds; integrator recounted 773 PNGs on disk, sha256 audit finds no exact duplicates). Visual QA + v0.2 release prep (2026-12-16) audited every PNG (no exact duplicates; one all-black `shell/desktop-taskbar/crabby-screenshot-20261215-233048.png` removed as a blank frame), added canonical `apps/office/office-{light,dark,glass}.png` (Office was missing from the render script), recaptured archive/calculator/notes after shared-chrome truncation fixes in `crabby-suite-ui`, and removed the three `morning6-archive-*.png` shots the recapture made exact duplicates of the canonical archive shots (773 to 772); index recounted against disk. GUI-wiring depth round (2026-12-16) added 33 Light/Dark/Glass shots for newly wired panels/dialogs (Paint layer masks, Image Viewer filters/export options, Office File ribbon + sheet tabs, Calculator stats analysis + graph derivative/integral, Clock city DST detail, Clipboard transforms, Archive Inspect, Backup health/compare, Store update channel; 773 to 806); index recounted against disk, sha256 audit finds no exact duplicates. Suite completion round (2026-12-16) merged GUI wiring (+33), browser/mail/media backends (+12), settings apply (+6) with visual-QA removals; integrator recounted 823 PNGs on disk, sha256 audit finds no exact duplicates, index regenerated against disk. Core-suite depth-first integration (2026-12-16) merged the nine finished app branches (Explorer/Browser, Mail/Calendar, Notes/Media, PDF/Archive, Backup/Store, Office, Terminal/Editor, Image Viewer/Paint, Task Manager/Calculator/Clock/Clipboard), adding 81 new Light/Dark/Glass shots (823 to 904); integrator recounted against disk, sha256 audit finds no exact duplicates and no blank frames among the new shots. Gap-round merges after that (2026-12-16: Browser scrollable overflow, Media MKV subtitles, Paint font picker) added 9 shots that reached disk ahead of the index; Archive 7z creation added `apps/archive/archive-create-7z-{light,dark,glass}.png` (Format: 7Z with a ready create queue). Index recounted against disk at 928 PNGs with all 12 previously unindexed shots filed into their sections; sha256 audit of the archive folder finds no exact duplicates. Core-suite gap round (2026-12-16 evening) added Explorer Properties permissions Light/Dark/Glass (`file-explorer/properties/properties-permissions-{light,dark,glass}.png`, editable octal synced with rwx checkboxes) and Paint editable-text Light/Dark/Glass (`apps/paint/paint-text-edit-{light,dark,glass}.png`); index recounted against disk at 934 PNGs, sha256 audit finds no exact duplicates. Explorer multi-select permissions round (2026-12-16) added `file-explorer/properties/properties-permissions-multi-{light,dark,glass}.png` (aggregate tri-state rwx/setuid/setgid/sticky, mixed octal placeholder); index recounted against disk at 937 PNGs. Morning4 staging (2026-12-16) merged the apps/shell/settings/browser/media/mail/agent/compat/kernel/distro/packaging/a11y/visual branches, bringing the gallery from 632 to 707 (75 net new PNGs: apps depth, settings apply confirmations, shell desktop/calendar, browser CSS-media, media video, a11y wiring, Explorer home); index recounted against disk. Morning-4 visual round recaptured the 9 canonical Light/Dark/Glass shots for `apps/launcher`, `apps/lock`, and `apps/notifications` in place after fixing label truncation/padding (count unchanged by that recapture). Morning-4 distro/Store round added 18 `system/first-boot/` Light/Dark/Glass shots (707 to 725); integrator recounted index against disk and sha256-audited for exact duplicates. Morning-5 a11y input wiring (2026-12-16) added `accessibility-i18n/a11y-input-{light,dark,glass}.png` (sticky/slow/bounce keys in the real input path; 725 to 728). Morning-5 visual OS round (2026-12-16) unified the five admin apps (Firewall, Event Viewer, Services, Disk Management, Task Manager) onto the shared navy OS header band + wallpaper background and added 15 `morning5-*-{light,dark,glass}.png` shots under their `apps/` folders (728 to 743 after the a11y-input shots; integrator recounted 743 PNGs on disk). Morning-6 visual OS round (2026-12-16) brought the remaining flat-beige suite surfaces (Backup, Device Manager, Security Center, Recovery, Calendar) onto the shared navy OS header band + wallpaper, gave Image Viewer navy toolbar/filmstrip/status chrome and Archive a drawn crab tile + navy status bar, adding 21 `morning6-*-{light,dark,glass}.png` shots under their `apps/` folders (743 to 764); sha256 audit finds no exact duplicates. Morning-6 Office GUI wiring (2026-12-16) added 6 `apps/office/office-open-*.png` shots (sample .docx in Light/Dark/Glass, .odt, in-window Open prompt, open-error state; 764 to 770 after the visual round; integrator recounted 770 PNGs on disk). Morning-6 distro/Settings round (2026-12-16) added `apps/installer/morning6-installer-manifest-{light,dark,glass}.png` (Summary step with digest-sealed install manifest + preflight refusal; 770 to 773 after the visual and Office rounds; integrator recounted 773 PNGs on disk, sha256 audit finds no exact duplicates). Visual QA + v0.2 release prep (2026-12-16) audited every PNG (no exact duplicates; one all-black `shell/desktop-taskbar/crabby-screenshot-20261215-233048.png` removed as a blank frame), added canonical `apps/office/office-{light,dark,glass}.png` (Office was missing from the render script), recaptured archive/calculator/notes after shared-chrome truncation fixes in `crabby-suite-ui`, and removed the three `morning6-archive-*.png` shots the recapture made exact duplicates of the canonical archive shots (773 to 772); index recounted against disk. GUI-wiring depth round (2026-12-16) added 33 Light/Dark/Glass shots for newly wired panels/dialogs (Paint layer masks, Image Viewer filters/export options, Office File ribbon + sheet tabs, Calculator stats analysis + graph derivative/integral, Clock city DST detail, Clipboard transforms, Archive Inspect, Backup health/compare, Store update channel; 773 to 806); index recounted against disk, sha256 audit finds no exact duplicates. Suite completion round (2026-12-16) merged GUI wiring (+33), browser/mail/media backends (+12), settings apply (+6) with visual-QA removals; integrator recounted 823 PNGs on disk, sha256 audit finds no exact duplicates, index regenerated against disk. Core-suite depth-first integration (2026-12-16) merged the nine finished app branches (Explorer/Browser, Mail/Calendar, Notes/Media, PDF/Archive, Backup/Store, Office, Terminal/Editor, Image Viewer/Paint, Task Manager/Calculator/Clock/Clipboard), adding 81 new Light/Dark/Glass shots (823 to 904); integrator recounted against disk, sha256 audit finds no exact duplicates and no blank frames among the new shots. Gap-round merges after that (2026-12-16: Browser scrollable overflow, Media MKV subtitles, Paint font picker) added 9 shots that reached disk ahead of the index; Archive 7z creation added `apps/archive/archive-create-7z-{light,dark,glass}.png` (Format: 7Z with a ready create queue). Index recounted against disk at 928 PNGs with all 12 previously unindexed shots filed into their sections; sha256 audit of the archive folder finds no exact duplicates. Core-suite gap round (2026-12-16 evening) added Explorer Properties permissions Light/Dark/Glass (`file-explorer/properties/properties-permissions-{light,dark,glass}.png`, editable octal synced with rwx checkboxes) and Paint editable-text Light/Dark/Glass (`apps/paint/paint-text-edit-{light,dark,glass}.png`); index recounted against disk at 934 PNGs, sha256 audit finds no exact duplicates. Browser root/inline overflow round (2026-12-16 evening) added `apps/browser/browser-root-overflow-{light,dark,glass}.png` (propagated overflow-x:hidden wide banner cut with no h-bar, overflow-y:scroll bar despite fitting, inline-block hidden/auto/scroll/clip chips in the line); index recounted against disk at 940 PNGs. **949 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. Archive AES-256 7z round (2026-12-16) added `apps/archive/archive-aes-7z-{light,dark,glass}.png` (encrypted solid Deflate+AES-256 fixture listing, Password protection column); index recounted against disk at 943 PNGs. **949 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. PDF object-stream round (2026-12-16) added `apps/pdf/pdf-objstm-{light,dark,glass}.png` (object-stream/xref-stream sample with outline, search hits and Forms count visible; 934 to 937). Calendar VALARM REPEAT/DURATION round (2026-12-16) added `apps/calendar/calendar-valarm-repeat-{light,dark,glass}.png` (repeating reminder expanded in Upcoming Reminders as Design review (1/3)-(3/3) at 9:45/9:50/9:55; 946 to 949). Browser border-radius round (2026-12-16) added `apps/browser/browser-border-radius-{light,dark,glass}.png` (elliptical/longhand/percentage radii, rounded overflow hidden/auto/clip/nested/inline-block clips, pill/oval/avatar; 946 to 949). MP4/M4A probe round (2026-12-16) added `apps/media/media-mp4-{light,dark,glass}.png` (ilst metadata, brands/tracks/chapters/faststart, indexed-only AAC/H.264). Archive password-prompt round (2026-12-16) added `apps/archive/archive-password-{light,dark,glass}.png` and `archive-password-error-{light,dark,glass}.png` (masked modal prompt, wrong-password retry). Integrator merged Archive/Calendar/Browser/Media branches and recounted against disk at 961 PNGs. Calendar GUI repeat-edit round (2026-12-16) added `apps/calendar/calendar-valarm-repeat-edit-{light,dark,glass}.png` (edit form Repeat 2 more times / Repeat every 5 minutes, focused count row, total-firings hint; 961 to 964). PDF encrypted/linearized round (2026-12-16) added `apps/pdf/pdf-encrypted-{light,dark,glass}.png` (owner-restricted RC4-128 sample decrypted in memory, outline + Forms count + `decrypted (RC4-128, R3)` status visible; 964 to 967). Max-parallel core-suite round (2026-12-16) merged Media fMP4/clcp, Archive LZMA encoder, PDF decryption, Explorer NTFS ACL (+3), Task Manager Windows controls (+6), Paint IME (+3), Notes/Clock/Clipboard depth (+36), Office OOXML write (recaptured in place); index recounted against disk at 1015 PNGs. Core-suite integration round 2 (2026-12-16) merged 15 branches (Backup empty-dirs/paging +3, Mail attachment re-fetch +3, Store rollback +3, Terminal bracketed paste +3, Image Viewer JPEG export +3, PDF password prompt +6, Browser CSS contain +3, Task Manager I/O counters +3 incl. unsupported state, Calculator multi-graph recaptured in place; Browser regex, Editor snippet transforms, Archive RAR stored extract, Media AAC ADTS probe + CEA-708, Explorer drag-out added no shots); index regenerated against disk at 1042 PNGs (1015 to 1042). Terminal sixel round (2026-12-16) added `apps/terminal/terminal-sixel-{light,dark,glass}.png` (560x192 sixel test pattern: color bars, checkerboard, gradient + disc, caption below); index recounted against disk at 1045 PNGs. Core-suite integration round 3 (2026-12-16) merged 12 branches (Mail QRESYNC, Calendar VTIMEZONE, Editor folding +3, Task Manager Windows sampler recaptured in place, Browser regex lookahead, Terminal sixel +3, Explorer Windows drag-out, Media ALAC probe, Backup dedup, Office ODS write, Archive RAR split-volume, PDF hybrid xref); integrator recounted 1048 PNGs on disk (1042 + 6), index counts verified against disk, sha256 audit finds no exact duplicates, all 1048 PNGs referenced in the index. Core-suite integration round 4 (2026-12-16) merged 12 branches (Media ALAC synthesis, Media AAC synthesis filterbank +3, Archive mtime restore +3, PDF hint stream, Terminal kitty graphics +3, Task Manager Windows I/O counters recaptured in place, Explorer NTFS ACL special permissions +3 with properties-ntfs-acl recaptured in place, Office Slides .pptx export +3, Calendar absolute-reminder GUI edit +3, Backup GC lock, Browser CSS :has() with browser-cssmedia recaptured in place, Mail IMAP CONDSTORE); integrator recounted 1066 PNGs on disk (1048 + 18), index counts verified against disk, sha256 audit finds no exact duplicates, all 1066 PNGs referenced in the index. Clock accessibility round (2026-12-16, issue #9) added `apps/clock/clock-a11y-focus-{light,dark,glass}.png` (keyboard focus ring on the stopwatch toggle after Tab traversal; 1066 to 1069). Display-scale QA (issue #11, 2026-12-16) added `apps/notes/notes-scale{100,125,150}-{light,dark,glass}.png` via `tools/render-scale-screenshots.sh` (Notes representative surface, CRABBY_UI_SCALE; 1069 to 1078), each visually inspected; the round fixed Notes markdown word-spacing, card meta/progress overlap and button-label clipping at 125%/150%. Other surfaces not yet scale-refreshed. Core-suite round 5 integration (2026-12-16) merged Archive RAR5 compressed decode, Media AAC Huffman spectral decode (+3 `apps/media/media-aac-huffman-{light,dark,glass}.png`), Mail SMTP PIPELINING/BDAT/SIZE/8BITMIME, Browser fetch/FormData/Headers (+3 `apps/browser/browser-fetch-{light,dark,glass}.png`), Office Slides .odp export (+3 `apps/office/office-slides-odp-export-{light,dark,glass}.png`) and Notes keyboard/AT-SPI a11y (+3 `apps/notes/notes-a11y-focus-{light,dark,glass}.png`); integrator recounted 1090 PNGs on disk (1078 + 12), index verified against disk with all 1090 PNGs referenced; sha256 audit finds the new media-aac-huffman trio byte-identical to the media-aac-synth trio (same render), no other exact duplicates. Text Editor screenshot round (2026-12-17, PR #27) added `apps/text-editor/editor-{find,snippet,open}-{light,dark,glass}.png` (find/replace toggles + match count, Tab-expanded snippet placeholder, open-file path card; 1090 to 1099, Text Editor 19 to 28); sha256 audit finds no new exact duplicates. Paint screenshot round (2026-12-17, PR #28) added `apps/paint/paint-{gradient,shapes,text-selected}-{light,dark,glass}.png` (radial gradient drag-commit, filled shapes, selected editable text; 1099 to 1108, Paint 21 to 30); sha256 audit finds no new exact duplicates. Task Manager screenshot round (2026-12-17, PR #29) added `apps/task-manager/task-manager-{end-confirm,search,resource-unreadable}-{light,dark,glass}.png` (armed End-task confirmation, filtered process table, unreadable Resource Monitor counters; 1108 to 1117, Task Manager 21 to 30); sha256 audit finds no new exact duplicates. Clipboard screenshot round (2026-12-17, agent/clipboard-screenshots; PNGs rendered by integrator, branch carried render states only) added `apps/clipboard/clipboard-{pinned,watch,revealed}-{light,dark,glass}.png` (pinned filter, watch toggle on, sensitive entry revealed in detail pane; 1117 to 1126, Clipboard 24 to 33); sha256 audit finds no new exact duplicates.
**1099 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. Oversized uncompressed framebuffer dumps were palette-quantized to keep the repository lean, with no visible change at review size. The overnight2-6 staging queue brought the gallery from 426 to 632 (231 shots added across rounds 2-6; 25 older same-name suite renders were replaced by the newer round-3 renders when loose shots were filed into their app folders). Morning a11y wiring (2026-12-16) added `accessibility-i18n/a11y-wiring-{light,dark,glass,high-contrast,large-text}.png`. Morning visual polish (2026-12-16) recaptured `apps/text-editor/text-editor-{light,dark,glass}.png` — the old Dark/Glass pair was an exact duplicate because the empty-document minimap panicked the headless render — and added `file-explorer/views-themes/explorer-home-{light,dark,glass}.png` for the Crabby-identity Explorer theme. A sha256 audit of every PNG in this folder now finds no exact duplicates. Morning4 staging (2026-12-16) merged the apps/shell/settings/browser/media/mail/agent/compat/kernel/distro/packaging/a11y/visual branches, bringing the gallery from 632 to 707 (75 net new PNGs: apps depth, settings apply confirmations, shell desktop/calendar, browser CSS-media, media video, a11y wiring, Explorer home); index recounted against disk. Morning-4 visual round recaptured the 9 canonical Light/Dark/Glass shots for `apps/launcher`, `apps/lock`, and `apps/notifications` in place after fixing label truncation/padding (count unchanged by that recapture). Morning-4 distro/Store round added 18 `system/first-boot/` Light/Dark/Glass shots (707 to 725); integrator recounted index against disk and sha256-audited for exact duplicates. Morning-5 a11y input wiring (2026-12-16) added `accessibility-i18n/a11y-input-{light,dark,glass}.png` (sticky/slow/bounce keys in the real input path; 725 to 728). Morning-5 visual OS round (2026-12-16) unified the five admin apps (Firewall, Event Viewer, Services, Disk Management, Task Manager) onto the shared navy OS header band + wallpaper background and added 15 `morning5-*-{light,dark,glass}.png` shots under their `apps/` folders (728 to 743 after the a11y-input shots; integrator recounted 743 PNGs on disk). Morning-6 visual OS round (2026-12-16) brought the remaining flat-beige suite surfaces (Backup, Device Manager, Security Center, Recovery, Calendar) onto the shared navy OS header band + wallpaper, gave Image Viewer navy toolbar/filmstrip/status chrome and Archive a drawn crab tile + navy status bar, adding 21 `morning6-*-{light,dark,glass}.png` shots under their `apps/` folders (743 to 764); sha256 audit finds no exact duplicates. Morning-6 Office GUI wiring (2026-12-16) added 6 `apps/office/office-open-*.png` shots (sample .docx in Light/Dark/Glass, .odt, in-window Open prompt, open-error state; 764 to 770 after the visual round; integrator recounted 770 PNGs on disk). Morning-6 distro/Settings round (2026-12-16) added `apps/installer/morning6-installer-manifest-{light,dark,glass}.png` (Summary step with digest-sealed install manifest + preflight refusal; 770 to 773 after the visual and Office rounds; integrator recounted 773 PNGs on disk, sha256 audit finds no exact duplicates). Visual QA + v0.2 release prep (2026-12-16) audited every PNG (no exact duplicates; one all-black `shell/desktop-taskbar/crabby-screenshot-20261215-233048.png` removed as a blank frame), added canonical `apps/office/office-{light,dark,glass}.png` (Office was missing from the render script), recaptured archive/calculator/notes after shared-chrome truncation fixes in `crabby-suite-ui`, and removed the three `morning6-archive-*.png` shots the recapture made exact duplicates of the canonical archive shots (773 to 772); index recounted against disk. GUI-wiring depth round (2026-12-16) added 33 Light/Dark/Glass shots for newly wired panels/dialogs (Paint layer masks, Image Viewer filters/export options, Office File ribbon + sheet tabs, Calculator stats analysis + graph derivative/integral, Clock city DST detail, Clipboard transforms, Archive Inspect, Backup health/compare, Store update channel; 773 to 806); index recounted against disk, sha256 audit finds no exact duplicates. Suite completion round (2026-12-16) merged GUI wiring (+33), browser/mail/media backends (+12), settings apply (+6) with visual-QA removals; integrator recounted 823 PNGs on disk, sha256 audit finds no exact duplicates, index regenerated against disk. Core-suite depth-first integration (2026-12-16) merged the nine finished app branches (Explorer/Browser, Mail/Calendar, Notes/Media, PDF/Archive, Backup/Store, Office, Terminal/Editor, Image Viewer/Paint, Task Manager/Calculator/Clock/Clipboard), adding 81 new Light/Dark/Glass shots (823 to 904); integrator recounted against disk, sha256 audit finds no exact duplicates and no blank frames among the new shots. Gap-round merges after that (2026-12-16: Browser scrollable overflow, Media MKV subtitles, Paint font picker) added 9 shots that reached disk ahead of the index; Archive 7z creation added `apps/archive/archive-create-7z-{light,dark,glass}.png` (Format: 7Z with a ready create queue). Index recounted against disk at 928 PNGs with all 12 previously unindexed shots filed into their sections; sha256 audit of the archive folder finds no exact duplicates. Core-suite gap round (2026-12-16 evening) added Explorer Properties permissions Light/Dark/Glass (`file-explorer/properties/properties-permissions-{light,dark,glass}.png`, editable octal synced with rwx checkboxes) and Paint editable-text Light/Dark/Glass (`apps/paint/paint-text-edit-{light,dark,glass}.png`); index recounted against disk at 934 PNGs, sha256 audit finds no exact duplicates. Explorer multi-select permissions round (2026-12-16) added `file-explorer/properties/properties-permissions-multi-{light,dark,glass}.png` (aggregate tri-state rwx/setuid/setgid/sticky, mixed octal placeholder); index recounted against disk at 937 PNGs. Morning4 staging (2026-12-16) merged the apps/shell/settings/browser/media/mail/agent/compat/kernel/distro/packaging/a11y/visual branches, bringing the gallery from 632 to 707 (75 net new PNGs: apps depth, settings apply confirmations, shell desktop/calendar, browser CSS-media, media video, a11y wiring, Explorer home); index recounted against disk. Morning-4 visual round recaptured the 9 canonical Light/Dark/Glass shots for `apps/launcher`, `apps/lock`, and `apps/notifications` in place after fixing label truncation/padding (count unchanged by that recapture). Morning-4 distro/Store round added 18 `system/first-boot/` Light/Dark/Glass shots (707 to 725); integrator recounted index against disk and sha256-audited for exact duplicates. Morning-5 a11y input wiring (2026-12-16) added `accessibility-i18n/a11y-input-{light,dark,glass}.png` (sticky/slow/bounce keys in the real input path; 725 to 728). Morning-5 visual OS round (2026-12-16) unified the five admin apps (Firewall, Event Viewer, Services, Disk Management, Task Manager) onto the shared navy OS header band + wallpaper background and added 15 `morning5-*-{light,dark,glass}.png` shots under their `apps/` folders (728 to 743 after the a11y-input shots; integrator recounted 743 PNGs on disk). Morning-6 visual OS round (2026-12-16) brought the remaining flat-beige suite surfaces (Backup, Device Manager, Security Center, Recovery, Calendar) onto the shared navy OS header band + wallpaper, gave Image Viewer navy toolbar/filmstrip/status chrome and Archive a drawn crab tile + navy status bar, adding 21 `morning6-*-{light,dark,glass}.png` shots under their `apps/` folders (743 to 764); sha256 audit finds no exact duplicates. Morning-6 Office GUI wiring (2026-12-16) added 6 `apps/office/office-open-*.png` shots (sample .docx in Light/Dark/Glass, .odt, in-window Open prompt, open-error state; 764 to 770 after the visual round; integrator recounted 770 PNGs on disk). Morning-6 distro/Settings round (2026-12-16) added `apps/installer/morning6-installer-manifest-{light,dark,glass}.png` (Summary step with digest-sealed install manifest + preflight refusal; 770 to 773 after the visual and Office rounds; integrator recounted 773 PNGs on disk, sha256 audit finds no exact duplicates). Visual QA + v0.2 release prep (2026-12-16) audited every PNG (no exact duplicates; one all-black `shell/desktop-taskbar/crabby-screenshot-20261215-233048.png` removed as a blank frame), added canonical `apps/office/office-{light,dark,glass}.png` (Office was missing from the render script), recaptured archive/calculator/notes after shared-chrome truncation fixes in `crabby-suite-ui`, and removed the three `morning6-archive-*.png` shots the recapture made exact duplicates of the canonical archive shots (773 to 772); index recounted against disk. GUI-wiring depth round (2026-12-16) added 33 Light/Dark/Glass shots for newly wired panels/dialogs (Paint layer masks, Image Viewer filters/export options, Office File ribbon + sheet tabs, Calculator stats analysis + graph derivative/integral, Clock city DST detail, Clipboard transforms, Archive Inspect, Backup health/compare, Store update channel; 773 to 806); index recounted against disk, sha256 audit finds no exact duplicates. Suite completion round (2026-12-16) merged GUI wiring (+33), browser/mail/media backends (+12), settings apply (+6) with visual-QA removals; integrator recounted 823 PNGs on disk, sha256 audit finds no exact duplicates, index regenerated against disk. Core-suite depth-first integration (2026-12-16) merged the nine finished app branches (Explorer/Browser, Mail/Calendar, Notes/Media, PDF/Archive, Backup/Store, Office, Terminal/Editor, Image Viewer/Paint, Task Manager/Calculator/Clock/Clipboard), adding 81 new Light/Dark/Glass shots (823 to 904); integrator recounted against disk, sha256 audit finds no exact duplicates and no blank frames among the new shots. Gap-round merges after that (2026-12-16: Browser scrollable overflow, Media MKV subtitles, Paint font picker) added 9 shots that reached disk ahead of the index; Archive 7z creation added `apps/archive/archive-create-7z-{light,dark,glass}.png` (Format: 7Z with a ready create queue). Index recounted against disk at 928 PNGs with all 12 previously unindexed shots filed into their sections; sha256 audit of the archive folder finds no exact duplicates. Core-suite gap round (2026-12-16 evening) added Explorer Properties permissions Light/Dark/Glass (`file-explorer/properties/properties-permissions-{light,dark,glass}.png`, editable octal synced with rwx checkboxes) and Paint editable-text Light/Dark/Glass (`apps/paint/paint-text-edit-{light,dark,glass}.png`); index recounted against disk at 934 PNGs, sha256 audit finds no exact duplicates. Browser root/inline overflow round (2026-12-16 evening) added `apps/browser/browser-root-overflow-{light,dark,glass}.png` (propagated overflow-x:hidden wide banner cut with no h-bar, overflow-y:scroll bar despite fitting, inline-block hidden/auto/scroll/clip chips in the line); index recounted against disk at 940 PNGs. **949 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. Archive AES-256 7z round (2026-12-16) added `apps/archive/archive-aes-7z-{light,dark,glass}.png` (encrypted solid Deflate+AES-256 fixture listing, Password protection column); index recounted against disk at 943 PNGs. **949 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. PDF object-stream round (2026-12-16) added `apps/pdf/pdf-objstm-{light,dark,glass}.png` (object-stream/xref-stream sample with outline, search hits and Forms count visible; 934 to 937). Calendar VALARM REPEAT/DURATION round (2026-12-16) added `apps/calendar/calendar-valarm-repeat-{light,dark,glass}.png` (repeating reminder expanded in Upcoming Reminders as Design review (1/3)-(3/3) at 9:45/9:50/9:55; 946 to 949). Browser border-radius round (2026-12-16) added `apps/browser/browser-border-radius-{light,dark,glass}.png` (elliptical/longhand/percentage radii, rounded overflow hidden/auto/clip/nested/inline-block clips, pill/oval/avatar; 946 to 949). MP4/M4A probe round (2026-12-16) added `apps/media/media-mp4-{light,dark,glass}.png` (ilst metadata, brands/tracks/chapters/faststart, indexed-only AAC/H.264). Archive password-prompt round (2026-12-16) added `apps/archive/archive-password-{light,dark,glass}.png` and `archive-password-error-{light,dark,glass}.png` (masked modal prompt, wrong-password retry). Integrator merged Archive/Calendar/Browser/Media branches and recounted against disk at 961 PNGs. Calendar GUI repeat-edit round (2026-12-16) added `apps/calendar/calendar-valarm-repeat-edit-{light,dark,glass}.png` (edit form Repeat 2 more times / Repeat every 5 minutes, focused count row, total-firings hint; 961 to 964). PDF encrypted/linearized round (2026-12-16) added `apps/pdf/pdf-encrypted-{light,dark,glass}.png` (owner-restricted RC4-128 sample decrypted in memory, outline + Forms count + `decrypted (RC4-128, R3)` status visible; 964 to 967). Max-parallel core-suite round (2026-12-16) merged Media fMP4/clcp, Archive LZMA encoder, PDF decryption, Explorer NTFS ACL (+3), Task Manager Windows controls (+6), Paint IME (+3), Notes/Clock/Clipboard depth (+36), Office OOXML write (recaptured in place); index recounted against disk at 1015 PNGs. Core-suite integration round 2 (2026-12-16) merged 15 branches (Backup empty-dirs/paging +3, Mail attachment re-fetch +3, Store rollback +3, Terminal bracketed paste +3, Image Viewer JPEG export +3, PDF password prompt +6, Browser CSS contain +3, Task Manager I/O counters +3 incl. unsupported state, Calculator multi-graph recaptured in place; Browser regex, Editor snippet transforms, Archive RAR stored extract, Media AAC ADTS probe + CEA-708, Explorer drag-out added no shots); index regenerated against disk at 1042 PNGs (1015 to 1042). Terminal sixel round (2026-12-16) added `apps/terminal/terminal-sixel-{light,dark,glass}.png` (560x192 sixel test pattern: color bars, checkerboard, gradient + disc, caption below); index recounted against disk at 1045 PNGs. Core-suite integration round 3 (2026-12-16) merged 12 branches (Mail QRESYNC, Calendar VTIMEZONE, Editor folding +3, Task Manager Windows sampler recaptured in place, Browser regex lookahead, Terminal sixel +3, Explorer Windows drag-out, Media ALAC probe, Backup dedup, Office ODS write, Archive RAR split-volume, PDF hybrid xref); integrator recounted 1048 PNGs on disk (1042 + 6), index counts verified against disk, sha256 audit finds no exact duplicates, all 1048 PNGs referenced in the index. Core-suite integration round 4 (2026-12-16) merged 12 branches (Media ALAC synthesis, Media AAC synthesis filterbank +3, Archive mtime restore +3, PDF hint stream, Terminal kitty graphics +3, Task Manager Windows I/O counters recaptured in place, Explorer NTFS ACL special permissions +3 with properties-ntfs-acl recaptured in place, Office Slides .pptx export +3, Calendar absolute-reminder GUI edit +3, Backup GC lock, Browser CSS :has() with browser-cssmedia recaptured in place, Mail IMAP CONDSTORE); integrator recounted 1066 PNGs on disk (1048 + 18), index counts verified against disk, sha256 audit finds no exact duplicates, all 1066 PNGs referenced in the index. Clock accessibility round (2026-12-16, issue #9) added `apps/clock/clock-a11y-focus-{light,dark,glass}.png` (keyboard focus ring on the stopwatch toggle after Tab traversal; 1066 to 1069). Display-scale QA (issue #11, 2026-12-16) added `apps/notes/notes-scale{100,125,150}-{light,dark,glass}.png` via `tools/render-scale-screenshots.sh` (Notes representative surface, CRABBY_UI_SCALE; 1069 to 1078), each visually inspected; the round fixed Notes markdown word-spacing, card meta/progress overlap and button-label clipping at 125%/150%. Other surfaces not yet scale-refreshed. Core-suite round 5 integration (2026-12-16) merged Archive RAR5 compressed decode, Media AAC Huffman spectral decode (+3 `apps/media/media-aac-huffman-{light,dark,glass}.png`), Mail SMTP PIPELINING/BDAT/SIZE/8BITMIME, Browser fetch/FormData/Headers (+3 `apps/browser/browser-fetch-{light,dark,glass}.png`), Office Slides .odp export (+3 `apps/office/office-slides-odp-export-{light,dark,glass}.png`) and Notes keyboard/AT-SPI a11y (+3 `apps/notes/notes-a11y-focus-{light,dark,glass}.png`); integrator recounted 1090 PNGs on disk (1078 + 12), index verified against disk with all 1090 PNGs referenced; sha256 audit finds the new media-aac-huffman trio byte-identical to the media-aac-synth trio (same render), no other exact duplicates. Notes tag/pinned/trash-confirm round (2026-12-17) added `apps/notes/notes-{tag,pinned,trash}-{light,dark,glass}.png` (1090 to 1099); index recounted against disk, sha256 audit finds no exact duplicates.
**1099 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. Oversized uncompressed framebuffer dumps were palette-quantized to keep the repository lean, with no visible change at review size. The overnight2-6 staging queue brought the gallery from 426 to 632 (231 shots added across rounds 2-6; 25 older same-name suite renders were replaced by the newer round-3 renders when loose shots were filed into their app folders). Morning a11y wiring (2026-12-16) added `accessibility-i18n/a11y-wiring-{light,dark,glass,high-contrast,large-text}.png`. Morning visual polish (2026-12-16) recaptured `apps/text-editor/text-editor-{light,dark,glass}.png` — the old Dark/Glass pair was an exact duplicate because the empty-document minimap panicked the headless render — and added `file-explorer/views-themes/explorer-home-{light,dark,glass}.png` for the Crabby-identity Explorer theme. A sha256 audit of every PNG in this folder now finds no exact duplicates. Morning4 staging (2026-12-16) merged the apps/shell/settings/browser/media/mail/agent/compat/kernel/distro/packaging/a11y/visual branches, bringing the gallery from 632 to 707 (75 net new PNGs: apps depth, settings apply confirmations, shell desktop/calendar, browser CSS-media, media video, a11y wiring, Explorer home); index recounted against disk. Morning-4 visual round recaptured the 9 canonical Light/Dark/Glass shots for `apps/launcher`, `apps/lock`, and `apps/notifications` in place after fixing label truncation/padding (count unchanged by that recapture). Morning-4 distro/Store round added 18 `system/first-boot/` Light/Dark/Glass shots (707 to 725); integrator recounted index against disk and sha256-audited for exact duplicates. Morning-5 a11y input wiring (2026-12-16) added `accessibility-i18n/a11y-input-{light,dark,glass}.png` (sticky/slow/bounce keys in the real input path; 725 to 728). Morning-5 visual OS round (2026-12-16) unified the five admin apps (Firewall, Event Viewer, Services, Disk Management, Task Manager) onto the shared navy OS header band + wallpaper background and added 15 `morning5-*-{light,dark,glass}.png` shots under their `apps/` folders (728 to 743 after the a11y-input shots; integrator recounted 743 PNGs on disk). Morning-6 visual OS round (2026-12-16) brought the remaining flat-beige suite surfaces (Backup, Device Manager, Security Center, Recovery, Calendar) onto the shared navy OS header band + wallpaper, gave Image Viewer navy toolbar/filmstrip/status chrome and Archive a drawn crab tile + navy status bar, adding 21 `morning6-*-{light,dark,glass}.png` shots under their `apps/` folders (743 to 764); sha256 audit finds no exact duplicates. Morning-6 Office GUI wiring (2026-12-16) added 6 `apps/office/office-open-*.png` shots (sample .docx in Light/Dark/Glass, .odt, in-window Open prompt, open-error state; 764 to 770 after the visual round; integrator recounted 770 PNGs on disk). Morning-6 distro/Settings round (2026-12-16) added `apps/installer/morning6-installer-manifest-{light,dark,glass}.png` (Summary step with digest-sealed install manifest + preflight refusal; 770 to 773 after the visual and Office rounds; integrator recounted 773 PNGs on disk, sha256 audit finds no exact duplicates). Visual QA + v0.2 release prep (2026-12-16) audited every PNG (no exact duplicates; one all-black `shell/desktop-taskbar/crabby-screenshot-20261215-233048.png` removed as a blank frame), added canonical `apps/office/office-{light,dark,glass}.png` (Office was missing from the render script), recaptured archive/calculator/notes after shared-chrome truncation fixes in `crabby-suite-ui`, and removed the three `morning6-archive-*.png` shots the recapture made exact duplicates of the canonical archive shots (773 to 772); index recounted against disk. GUI-wiring depth round (2026-12-16) added 33 Light/Dark/Glass shots for newly wired panels/dialogs (Paint layer masks, Image Viewer filters/export options, Office File ribbon + sheet tabs, Calculator stats analysis + graph derivative/integral, Clock city DST detail, Clipboard transforms, Archive Inspect, Backup health/compare, Store update channel; 773 to 806); index recounted against disk, sha256 audit finds no exact duplicates. Suite completion round (2026-12-16) merged GUI wiring (+33), browser/mail/media backends (+12), settings apply (+6) with visual-QA removals; integrator recounted 823 PNGs on disk, sha256 audit finds no exact duplicates, index regenerated against disk. Core-suite depth-first integration (2026-12-16) merged the nine finished app branches (Explorer/Browser, Mail/Calendar, Notes/Media, PDF/Archive, Backup/Store, Office, Terminal/Editor, Image Viewer/Paint, Task Manager/Calculator/Clock/Clipboard), adding 81 new Light/Dark/Glass shots (823 to 904); integrator recounted against disk, sha256 audit finds no exact duplicates and no blank frames among the new shots. Gap-round merges after that (2026-12-16: Browser scrollable overflow, Media MKV subtitles, Paint font picker) added 9 shots that reached disk ahead of the index; Archive 7z creation added `apps/archive/archive-create-7z-{light,dark,glass}.png` (Format: 7Z with a ready create queue). Index recounted against disk at 928 PNGs with all 12 previously unindexed shots filed into their sections; sha256 audit of the archive folder finds no exact duplicates. Core-suite gap round (2026-12-16 evening) added Explorer Properties permissions Light/Dark/Glass (`file-explorer/properties/properties-permissions-{light,dark,glass}.png`, editable octal synced with rwx checkboxes) and Paint editable-text Light/Dark/Glass (`apps/paint/paint-text-edit-{light,dark,glass}.png`); index recounted against disk at 934 PNGs, sha256 audit finds no exact duplicates. Explorer multi-select permissions round (2026-12-16) added `file-explorer/properties/properties-permissions-multi-{light,dark,glass}.png` (aggregate tri-state rwx/setuid/setgid/sticky, mixed octal placeholder); index recounted against disk at 937 PNGs. Morning4 staging (2026-12-16) merged the apps/shell/settings/browser/media/mail/agent/compat/kernel/distro/packaging/a11y/visual branches, bringing the gallery from 632 to 707 (75 net new PNGs: apps depth, settings apply confirmations, shell desktop/calendar, browser CSS-media, media video, a11y wiring, Explorer home); index recounted against disk. Morning-4 visual round recaptured the 9 canonical Light/Dark/Glass shots for `apps/launcher`, `apps/lock`, and `apps/notifications` in place after fixing label truncation/padding (count unchanged by that recapture). Morning-4 distro/Store round added 18 `system/first-boot/` Light/Dark/Glass shots (707 to 725); integrator recounted index against disk and sha256-audited for exact duplicates. Morning-5 a11y input wiring (2026-12-16) added `accessibility-i18n/a11y-input-{light,dark,glass}.png` (sticky/slow/bounce keys in the real input path; 725 to 728). Morning-5 visual OS round (2026-12-16) unified the five admin apps (Firewall, Event Viewer, Services, Disk Management, Task Manager) onto the shared navy OS header band + wallpaper background and added 15 `morning5-*-{light,dark,glass}.png` shots under their `apps/` folders (728 to 743 after the a11y-input shots; integrator recounted 743 PNGs on disk). Morning-6 visual OS round (2026-12-16) brought the remaining flat-beige suite surfaces (Backup, Device Manager, Security Center, Recovery, Calendar) onto the shared navy OS header band + wallpaper, gave Image Viewer navy toolbar/filmstrip/status chrome and Archive a drawn crab tile + navy status bar, adding 21 `morning6-*-{light,dark,glass}.png` shots under their `apps/` folders (743 to 764); sha256 audit finds no exact duplicates. Morning-6 Office GUI wiring (2026-12-16) added 6 `apps/office/office-open-*.png` shots (sample .docx in Light/Dark/Glass, .odt, in-window Open prompt, open-error state; 764 to 770 after the visual round; integrator recounted 770 PNGs on disk). Morning-6 distro/Settings round (2026-12-16) added `apps/installer/morning6-installer-manifest-{light,dark,glass}.png` (Summary step with digest-sealed install manifest + preflight refusal; 770 to 773 after the visual and Office rounds; integrator recounted 773 PNGs on disk, sha256 audit finds no exact duplicates). Visual QA + v0.2 release prep (2026-12-16) audited every PNG (no exact duplicates; one all-black `shell/desktop-taskbar/crabby-screenshot-20261215-233048.png` removed as a blank frame), added canonical `apps/office/office-{light,dark,glass}.png` (Office was missing from the render script), recaptured archive/calculator/notes after shared-chrome truncation fixes in `crabby-suite-ui`, and removed the three `morning6-archive-*.png` shots the recapture made exact duplicates of the canonical archive shots (773 to 772); index recounted against disk. GUI-wiring depth round (2026-12-16) added 33 Light/Dark/Glass shots for newly wired panels/dialogs (Paint layer masks, Image Viewer filters/export options, Office File ribbon + sheet tabs, Calculator stats analysis + graph derivative/integral, Clock city DST detail, Clipboard transforms, Archive Inspect, Backup health/compare, Store update channel; 773 to 806); index recounted against disk, sha256 audit finds no exact duplicates. Suite completion round (2026-12-16) merged GUI wiring (+33), browser/mail/media backends (+12), settings apply (+6) with visual-QA removals; integrator recounted 823 PNGs on disk, sha256 audit finds no exact duplicates, index regenerated against disk. Core-suite depth-first integration (2026-12-16) merged the nine finished app branches (Explorer/Browser, Mail/Calendar, Notes/Media, PDF/Archive, Backup/Store, Office, Terminal/Editor, Image Viewer/Paint, Task Manager/Calculator/Clock/Clipboard), adding 81 new Light/Dark/Glass shots (823 to 904); integrator recounted against disk, sha256 audit finds no exact duplicates and no blank frames among the new shots. Gap-round merges after that (2026-12-16: Browser scrollable overflow, Media MKV subtitles, Paint font picker) added 9 shots that reached disk ahead of the index; Archive 7z creation added `apps/archive/archive-create-7z-{light,dark,glass}.png` (Format: 7Z with a ready create queue). Index recounted against disk at 928 PNGs with all 12 previously unindexed shots filed into their sections; sha256 audit of the archive folder finds no exact duplicates. Core-suite gap round (2026-12-16 evening) added Explorer Properties permissions Light/Dark/Glass (`file-explorer/properties/properties-permissions-{light,dark,glass}.png`, editable octal synced with rwx checkboxes) and Paint editable-text Light/Dark/Glass (`apps/paint/paint-text-edit-{light,dark,glass}.png`); index recounted against disk at 934 PNGs, sha256 audit finds no exact duplicates. Browser root/inline overflow round (2026-12-16 evening) added `apps/browser/browser-root-overflow-{light,dark,glass}.png` (propagated overflow-x:hidden wide banner cut with no h-bar, overflow-y:scroll bar despite fitting, inline-block hidden/auto/scroll/clip chips in the line); index recounted against disk at 940 PNGs. **949 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. Archive AES-256 7z round (2026-12-16) added `apps/archive/archive-aes-7z-{light,dark,glass}.png` (encrypted solid Deflate+AES-256 fixture listing, Password protection column); index recounted against disk at 943 PNGs. **949 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. PDF object-stream round (2026-12-16) added `apps/pdf/pdf-objstm-{light,dark,glass}.png` (object-stream/xref-stream sample with outline, search hits and Forms count visible; 934 to 937). Calendar VALARM REPEAT/DURATION round (2026-12-16) added `apps/calendar/calendar-valarm-repeat-{light,dark,glass}.png` (repeating reminder expanded in Upcoming Reminders as Design review (1/3)-(3/3) at 9:45/9:50/9:55; 946 to 949). Browser border-radius round (2026-12-16) added `apps/browser/browser-border-radius-{light,dark,glass}.png` (elliptical/longhand/percentage radii, rounded overflow hidden/auto/clip/nested/inline-block clips, pill/oval/avatar; 946 to 949). MP4/M4A probe round (2026-12-16) added `apps/media/media-mp4-{light,dark,glass}.png` (ilst metadata, brands/tracks/chapters/faststart, indexed-only AAC/H.264). Archive password-prompt round (2026-12-16) added `apps/archive/archive-password-{light,dark,glass}.png` and `archive-password-error-{light,dark,glass}.png` (masked modal prompt, wrong-password retry). Integrator merged Archive/Calendar/Browser/Media branches and recounted against disk at 961 PNGs. Calendar GUI repeat-edit round (2026-12-16) added `apps/calendar/calendar-valarm-repeat-edit-{light,dark,glass}.png` (edit form Repeat 2 more times / Repeat every 5 minutes, focused count row, total-firings hint; 961 to 964). PDF encrypted/linearized round (2026-12-16) added `apps/pdf/pdf-encrypted-{light,dark,glass}.png` (owner-restricted RC4-128 sample decrypted in memory, outline + Forms count + `decrypted (RC4-128, R3)` status visible; 964 to 967). Max-parallel core-suite round (2026-12-16) merged Media fMP4/clcp, Archive LZMA encoder, PDF decryption, Explorer NTFS ACL (+3), Task Manager Windows controls (+6), Paint IME (+3), Notes/Clock/Clipboard depth (+36), Office OOXML write (recaptured in place); index recounted against disk at 1015 PNGs. Core-suite integration round 2 (2026-12-16) merged 15 branches (Backup empty-dirs/paging +3, Mail attachment re-fetch +3, Store rollback +3, Terminal bracketed paste +3, Image Viewer JPEG export +3, PDF password prompt +6, Browser CSS contain +3, Task Manager I/O counters +3 incl. unsupported state, Calculator multi-graph recaptured in place; Browser regex, Editor snippet transforms, Archive RAR stored extract, Media AAC ADTS probe + CEA-708, Explorer drag-out added no shots); index regenerated against disk at 1042 PNGs (1015 to 1042). Terminal sixel round (2026-12-16) added `apps/terminal/terminal-sixel-{light,dark,glass}.png` (560x192 sixel test pattern: color bars, checkerboard, gradient + disc, caption below); index recounted against disk at 1045 PNGs. Core-suite integration round 3 (2026-12-16) merged 12 branches (Mail QRESYNC, Calendar VTIMEZONE, Editor folding +3, Task Manager Windows sampler recaptured in place, Browser regex lookahead, Terminal sixel +3, Explorer Windows drag-out, Media ALAC probe, Backup dedup, Office ODS write, Archive RAR split-volume, PDF hybrid xref); integrator recounted 1048 PNGs on disk (1042 + 6), index counts verified against disk, sha256 audit finds no exact duplicates, all 1048 PNGs referenced in the index. Core-suite integration round 4 (2026-12-16) merged 12 branches (Media ALAC synthesis, Media AAC synthesis filterbank +3, Archive mtime restore +3, PDF hint stream, Terminal kitty graphics +3, Task Manager Windows I/O counters recaptured in place, Explorer NTFS ACL special permissions +3 with properties-ntfs-acl recaptured in place, Office Slides .pptx export +3, Calendar absolute-reminder GUI edit +3, Backup GC lock, Browser CSS :has() with browser-cssmedia recaptured in place, Mail IMAP CONDSTORE); integrator recounted 1066 PNGs on disk (1048 + 18), index counts verified against disk, sha256 audit finds no exact duplicates, all 1066 PNGs referenced in the index. Clock accessibility round (2026-12-16, issue #9) added `apps/clock/clock-a11y-focus-{light,dark,glass}.png` (keyboard focus ring on the stopwatch toggle after Tab traversal; 1066 to 1069). Display-scale QA (issue #11, 2026-12-16) added `apps/notes/notes-scale{100,125,150}-{light,dark,glass}.png` via `tools/render-scale-screenshots.sh` (Notes representative surface, CRABBY_UI_SCALE; 1069 to 1078), each visually inspected; the round fixed Notes markdown word-spacing, card meta/progress overlap and button-label clipping at 125%/150%. Other surfaces not yet scale-refreshed. Core-suite round 5 integration (2026-12-16) merged Archive RAR5 compressed decode, Media AAC Huffman spectral decode (+3 `apps/media/media-aac-huffman-{light,dark,glass}.png`), Mail SMTP PIPELINING/BDAT/SIZE/8BITMIME, Browser fetch/FormData/Headers (+3 `apps/browser/browser-fetch-{light,dark,glass}.png`), Office Slides .odp export (+3 `apps/office/office-slides-odp-export-{light,dark,glass}.png`) and Notes keyboard/AT-SPI a11y (+3 `apps/notes/notes-a11y-focus-{light,dark,glass}.png`); integrator recounted 1090 PNGs on disk (1078 + 12), index verified against disk with all 1090 PNGs referenced; sha256 audit finds the new media-aac-huffman trio byte-identical to the media-aac-synth trio (same render), no other exact duplicates. Clock screenshot-states round (2026-12-17) added `apps/clock/clock-{world-sorted,timer-finished,focus-finished}-{light,dark,glass}.png` (world clock sorted west-to-east, Tea timer finished banner, focus phase finished with short break ready; 1090 to 1099); index recounted against disk, sha256 audit finds no exact duplicates.
**1099 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. Oversized uncompressed framebuffer dumps were palette-quantized to keep the repository lean, with no visible change at review size. The overnight2-6 staging queue brought the gallery from 426 to 632 (231 shots added across rounds 2-6; 25 older same-name suite renders were replaced by the newer round-3 renders when loose shots were filed into their app folders). Morning a11y wiring (2026-12-16) added `accessibility-i18n/a11y-wiring-{light,dark,glass,high-contrast,large-text}.png`. Morning visual polish (2026-12-16) recaptured `apps/text-editor/text-editor-{light,dark,glass}.png` — the old Dark/Glass pair was an exact duplicate because the empty-document minimap panicked the headless render — and added `file-explorer/views-themes/explorer-home-{light,dark,glass}.png` for the Crabby-identity Explorer theme. A sha256 audit of every PNG in this folder now finds no exact duplicates. Morning4 staging (2026-12-16) merged the apps/shell/settings/browser/media/mail/agent/compat/kernel/distro/packaging/a11y/visual branches, bringing the gallery from 632 to 707 (75 net new PNGs: apps depth, settings apply confirmations, shell desktop/calendar, browser CSS-media, media video, a11y wiring, Explorer home); index recounted against disk. Morning-4 visual round recaptured the 9 canonical Light/Dark/Glass shots for `apps/launcher`, `apps/lock`, and `apps/notifications` in place after fixing label truncation/padding (count unchanged by that recapture). Morning-4 distro/Store round added 18 `system/first-boot/` Light/Dark/Glass shots (707 to 725); integrator recounted index against disk and sha256-audited for exact duplicates. Morning-5 a11y input wiring (2026-12-16) added `accessibility-i18n/a11y-input-{light,dark,glass}.png` (sticky/slow/bounce keys in the real input path; 725 to 728). Morning-5 visual OS round (2026-12-16) unified the five admin apps (Firewall, Event Viewer, Services, Disk Management, Task Manager) onto the shared navy OS header band + wallpaper background and added 15 `morning5-*-{light,dark,glass}.png` shots under their `apps/` folders (728 to 743 after the a11y-input shots; integrator recounted 743 PNGs on disk). Morning-6 visual OS round (2026-12-16) brought the remaining flat-beige suite surfaces (Backup, Device Manager, Security Center, Recovery, Calendar) onto the shared navy OS header band + wallpaper, gave Image Viewer navy toolbar/filmstrip/status chrome and Archive a drawn crab tile + navy status bar, adding 21 `morning6-*-{light,dark,glass}.png` shots under their `apps/` folders (743 to 764); sha256 audit finds no exact duplicates. Morning-6 Office GUI wiring (2026-12-16) added 6 `apps/office/office-open-*.png` shots (sample .docx in Light/Dark/Glass, .odt, in-window Open prompt, open-error state; 764 to 770 after the visual round; integrator recounted 770 PNGs on disk). Morning-6 distro/Settings round (2026-12-16) added `apps/installer/morning6-installer-manifest-{light,dark,glass}.png` (Summary step with digest-sealed install manifest + preflight refusal; 770 to 773 after the visual and Office rounds; integrator recounted 773 PNGs on disk, sha256 audit finds no exact duplicates). Visual QA + v0.2 release prep (2026-12-16) audited every PNG (no exact duplicates; one all-black `shell/desktop-taskbar/crabby-screenshot-20261215-233048.png` removed as a blank frame), added canonical `apps/office/office-{light,dark,glass}.png` (Office was missing from the render script), recaptured archive/calculator/notes after shared-chrome truncation fixes in `crabby-suite-ui`, and removed the three `morning6-archive-*.png` shots the recapture made exact duplicates of the canonical archive shots (773 to 772); index recounted against disk. GUI-wiring depth round (2026-12-16) added 33 Light/Dark/Glass shots for newly wired panels/dialogs (Paint layer masks, Image Viewer filters/export options, Office File ribbon + sheet tabs, Calculator stats analysis + graph derivative/integral, Clock city DST detail, Clipboard transforms, Archive Inspect, Backup health/compare, Store update channel; 773 to 806); index recounted against disk, sha256 audit finds no exact duplicates. Suite completion round (2026-12-16) merged GUI wiring (+33), browser/mail/media backends (+12), settings apply (+6) with visual-QA removals; integrator recounted 823 PNGs on disk, sha256 audit finds no exact duplicates, index regenerated against disk. Core-suite depth-first integration (2026-12-16) merged the nine finished app branches (Explorer/Browser, Mail/Calendar, Notes/Media, PDF/Archive, Backup/Store, Office, Terminal/Editor, Image Viewer/Paint, Task Manager/Calculator/Clock/Clipboard), adding 81 new Light/Dark/Glass shots (823 to 904); integrator recounted against disk, sha256 audit finds no exact duplicates and no blank frames among the new shots. Gap-round merges after that (2026-12-16: Browser scrollable overflow, Media MKV subtitles, Paint font picker) added 9 shots that reached disk ahead of the index; Archive 7z creation added `apps/archive/archive-create-7z-{light,dark,glass}.png` (Format: 7Z with a ready create queue). Index recounted against disk at 928 PNGs with all 12 previously unindexed shots filed into their sections; sha256 audit of the archive folder finds no exact duplicates. Core-suite gap round (2026-12-16 evening) added Explorer Properties permissions Light/Dark/Glass (`file-explorer/properties/properties-permissions-{light,dark,glass}.png`, editable octal synced with rwx checkboxes) and Paint editable-text Light/Dark/Glass (`apps/paint/paint-text-edit-{light,dark,glass}.png`); index recounted against disk at 934 PNGs, sha256 audit finds no exact duplicates. Explorer multi-select permissions round (2026-12-16) added `file-explorer/properties/properties-permissions-multi-{light,dark,glass}.png` (aggregate tri-state rwx/setuid/setgid/sticky, mixed octal placeholder); index recounted against disk at 937 PNGs. Morning4 staging (2026-12-16) merged the apps/shell/settings/browser/media/mail/agent/compat/kernel/distro/packaging/a11y/visual branches, bringing the gallery from 632 to 707 (75 net new PNGs: apps depth, settings apply confirmations, shell desktop/calendar, browser CSS-media, media video, a11y wiring, Explorer home); index recounted against disk. Morning-4 visual round recaptured the 9 canonical Light/Dark/Glass shots for `apps/launcher`, `apps/lock`, and `apps/notifications` in place after fixing label truncation/padding (count unchanged by that recapture). Morning-4 distro/Store round added 18 `system/first-boot/` Light/Dark/Glass shots (707 to 725); integrator recounted index against disk and sha256-audited for exact duplicates. Morning-5 a11y input wiring (2026-12-16) added `accessibility-i18n/a11y-input-{light,dark,glass}.png` (sticky/slow/bounce keys in the real input path; 725 to 728). Morning-5 visual OS round (2026-12-16) unified the five admin apps (Firewall, Event Viewer, Services, Disk Management, Task Manager) onto the shared navy OS header band + wallpaper background and added 15 `morning5-*-{light,dark,glass}.png` shots under their `apps/` folders (728 to 743 after the a11y-input shots; integrator recounted 743 PNGs on disk). Morning-6 visual OS round (2026-12-16) brought the remaining flat-beige suite surfaces (Backup, Device Manager, Security Center, Recovery, Calendar) onto the shared navy OS header band + wallpaper, gave Image Viewer navy toolbar/filmstrip/status chrome and Archive a drawn crab tile + navy status bar, adding 21 `morning6-*-{light,dark,glass}.png` shots under their `apps/` folders (743 to 764); sha256 audit finds no exact duplicates. Morning-6 Office GUI wiring (2026-12-16) added 6 `apps/office/office-open-*.png` shots (sample .docx in Light/Dark/Glass, .odt, in-window Open prompt, open-error state; 764 to 770 after the visual round; integrator recounted 770 PNGs on disk). Morning-6 distro/Settings round (2026-12-16) added `apps/installer/morning6-installer-manifest-{light,dark,glass}.png` (Summary step with digest-sealed install manifest + preflight refusal; 770 to 773 after the visual and Office rounds; integrator recounted 773 PNGs on disk, sha256 audit finds no exact duplicates). Visual QA + v0.2 release prep (2026-12-16) audited every PNG (no exact duplicates; one all-black `shell/desktop-taskbar/crabby-screenshot-20261215-233048.png` removed as a blank frame), added canonical `apps/office/office-{light,dark,glass}.png` (Office was missing from the render script), recaptured archive/calculator/notes after shared-chrome truncation fixes in `crabby-suite-ui`, and removed the three `morning6-archive-*.png` shots the recapture made exact duplicates of the canonical archive shots (773 to 772); index recounted against disk. GUI-wiring depth round (2026-12-16) added 33 Light/Dark/Glass shots for newly wired panels/dialogs (Paint layer masks, Image Viewer filters/export options, Office File ribbon + sheet tabs, Calculator stats analysis + graph derivative/integral, Clock city DST detail, Clipboard transforms, Archive Inspect, Backup health/compare, Store update channel; 773 to 806); index recounted against disk, sha256 audit finds no exact duplicates. Suite completion round (2026-12-16) merged GUI wiring (+33), browser/mail/media backends (+12), settings apply (+6) with visual-QA removals; integrator recounted 823 PNGs on disk, sha256 audit finds no exact duplicates, index regenerated against disk. Core-suite depth-first integration (2026-12-16) merged the nine finished app branches (Explorer/Browser, Mail/Calendar, Notes/Media, PDF/Archive, Backup/Store, Office, Terminal/Editor, Image Viewer/Paint, Task Manager/Calculator/Clock/Clipboard), adding 81 new Light/Dark/Glass shots (823 to 904); integrator recounted against disk, sha256 audit finds no exact duplicates and no blank frames among the new shots. Gap-round merges after that (2026-12-16: Browser scrollable overflow, Media MKV subtitles, Paint font picker) added 9 shots that reached disk ahead of the index; Archive 7z creation added `apps/archive/archive-create-7z-{light,dark,glass}.png` (Format: 7Z with a ready create queue). Index recounted against disk at 928 PNGs with all 12 previously unindexed shots filed into their sections; sha256 audit of the archive folder finds no exact duplicates. Core-suite gap round (2026-12-16 evening) added Explorer Properties permissions Light/Dark/Glass (`file-explorer/properties/properties-permissions-{light,dark,glass}.png`, editable octal synced with rwx checkboxes) and Paint editable-text Light/Dark/Glass (`apps/paint/paint-text-edit-{light,dark,glass}.png`); index recounted against disk at 934 PNGs, sha256 audit finds no exact duplicates. Browser root/inline overflow round (2026-12-16 evening) added `apps/browser/browser-root-overflow-{light,dark,glass}.png` (propagated overflow-x:hidden wide banner cut with no h-bar, overflow-y:scroll bar despite fitting, inline-block hidden/auto/scroll/clip chips in the line); index recounted against disk at 940 PNGs. **949 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. Archive AES-256 7z round (2026-12-16) added `apps/archive/archive-aes-7z-{light,dark,glass}.png` (encrypted solid Deflate+AES-256 fixture listing, Password protection column); index recounted against disk at 943 PNGs. **949 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. PDF object-stream round (2026-12-16) added `apps/pdf/pdf-objstm-{light,dark,glass}.png` (object-stream/xref-stream sample with outline, search hits and Forms count visible; 934 to 937). Calendar VALARM REPEAT/DURATION round (2026-12-16) added `apps/calendar/calendar-valarm-repeat-{light,dark,glass}.png` (repeating reminder expanded in Upcoming Reminders as Design review (1/3)-(3/3) at 9:45/9:50/9:55; 946 to 949). Browser border-radius round (2026-12-16) added `apps/browser/browser-border-radius-{light,dark,glass}.png` (elliptical/longhand/percentage radii, rounded overflow hidden/auto/clip/nested/inline-block clips, pill/oval/avatar; 946 to 949). MP4/M4A probe round (2026-12-16) added `apps/media/media-mp4-{light,dark,glass}.png` (ilst metadata, brands/tracks/chapters/faststart, indexed-only AAC/H.264). Archive password-prompt round (2026-12-16) added `apps/archive/archive-password-{light,dark,glass}.png` and `archive-password-error-{light,dark,glass}.png` (masked modal prompt, wrong-password retry). Integrator merged Archive/Calendar/Browser/Media branches and recounted against disk at 961 PNGs. Calendar GUI repeat-edit round (2026-12-16) added `apps/calendar/calendar-valarm-repeat-edit-{light,dark,glass}.png` (edit form Repeat 2 more times / Repeat every 5 minutes, focused count row, total-firings hint; 961 to 964). PDF encrypted/linearized round (2026-12-16) added `apps/pdf/pdf-encrypted-{light,dark,glass}.png` (owner-restricted RC4-128 sample decrypted in memory, outline + Forms count + `decrypted (RC4-128, R3)` status visible; 964 to 967). Max-parallel core-suite round (2026-12-16) merged Media fMP4/clcp, Archive LZMA encoder, PDF decryption, Explorer NTFS ACL (+3), Task Manager Windows controls (+6), Paint IME (+3), Notes/Clock/Clipboard depth (+36), Office OOXML write (recaptured in place); index recounted against disk at 1015 PNGs. Core-suite integration round 2 (2026-12-16) merged 15 branches (Backup empty-dirs/paging +3, Mail attachment re-fetch +3, Store rollback +3, Terminal bracketed paste +3, Image Viewer JPEG export +3, PDF password prompt +6, Browser CSS contain +3, Task Manager I/O counters +3 incl. unsupported state, Calculator multi-graph recaptured in place; Browser regex, Editor snippet transforms, Archive RAR stored extract, Media AAC ADTS probe + CEA-708, Explorer drag-out added no shots); index regenerated against disk at 1042 PNGs (1015 to 1042). Terminal sixel round (2026-12-16) added `apps/terminal/terminal-sixel-{light,dark,glass}.png` (560x192 sixel test pattern: color bars, checkerboard, gradient + disc, caption below); index recounted against disk at 1045 PNGs. Core-suite integration round 3 (2026-12-16) merged 12 branches (Mail QRESYNC, Calendar VTIMEZONE, Editor folding +3, Task Manager Windows sampler recaptured in place, Browser regex lookahead, Terminal sixel +3, Explorer Windows drag-out, Media ALAC probe, Backup dedup, Office ODS write, Archive RAR split-volume, PDF hybrid xref); integrator recounted 1048 PNGs on disk (1042 + 6), index counts verified against disk, sha256 audit finds no exact duplicates, all 1048 PNGs referenced in the index. Core-suite integration round 4 (2026-12-16) merged 12 branches (Media ALAC synthesis, Media AAC synthesis filterbank +3, Archive mtime restore +3, PDF hint stream, Terminal kitty graphics +3, Task Manager Windows I/O counters recaptured in place, Explorer NTFS ACL special permissions +3 with properties-ntfs-acl recaptured in place, Office Slides .pptx export +3, Calendar absolute-reminder GUI edit +3, Backup GC lock, Browser CSS :has() with browser-cssmedia recaptured in place, Mail IMAP CONDSTORE); integrator recounted 1066 PNGs on disk (1048 + 18), index counts verified against disk, sha256 audit finds no exact duplicates, all 1066 PNGs referenced in the index. Clock accessibility round (2026-12-16, issue #9) added `apps/clock/clock-a11y-focus-{light,dark,glass}.png` (keyboard focus ring on the stopwatch toggle after Tab traversal; 1066 to 1069). Display-scale QA (issue #11, 2026-12-16) added `apps/notes/notes-scale{100,125,150}-{light,dark,glass}.png` via `tools/render-scale-screenshots.sh` (Notes representative surface, CRABBY_UI_SCALE; 1069 to 1078), each visually inspected; the round fixed Notes markdown word-spacing, card meta/progress overlap and button-label clipping at 125%/150%. Other surfaces not yet scale-refreshed. Core-suite round 5 integration (2026-12-16) merged Archive RAR5 compressed decode, Media AAC Huffman spectral decode (+3 `apps/media/media-aac-huffman-{light,dark,glass}.png`), Mail SMTP PIPELINING/BDAT/SIZE/8BITMIME, Browser fetch/FormData/Headers (+3 `apps/browser/browser-fetch-{light,dark,glass}.png`), Office Slides .odp export (+3 `apps/office/office-slides-odp-export-{light,dark,glass}.png`) and Notes keyboard/AT-SPI a11y (+3 `apps/notes/notes-a11y-focus-{light,dark,glass}.png`); integrator recounted 1090 PNGs on disk (1078 + 12), index verified against disk with all 1090 PNGs referenced; sha256 audit finds the new media-aac-huffman trio byte-identical to the media-aac-synth trio (same render), no other exact duplicates. Terminal scrollback/zoom/profile-missing round (2026-12-17) added `apps/terminal/terminal-{scrollback,zoom,profile-missing}-{light,dark,glass}.png` (numbered history scrolled 24 lines back with badge + scrollbar, 20pt font zoom, explanatory PowerShell-not-installed tab; 1090 to 1099); index recounted against disk, sha256 audit finds no exact duplicates.
**1093 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. Oversized uncompressed framebuffer dumps were palette-quantized to keep the repository lean, with no visible change at review size. The overnight2-6 staging queue brought the gallery from 426 to 632 (231 shots added across rounds 2-6; 25 older same-name suite renders were replaced by the newer round-3 renders when loose shots were filed into their app folders). Morning a11y wiring (2026-12-16) added `accessibility-i18n/a11y-wiring-{light,dark,glass,high-contrast,large-text}.png`. Morning visual polish (2026-12-16) recaptured `apps/text-editor/text-editor-{light,dark,glass}.png` — the old Dark/Glass pair was an exact duplicate because the empty-document minimap panicked the headless render — and added `file-explorer/views-themes/explorer-home-{light,dark,glass}.png` for the Crabby-identity Explorer theme. A sha256 audit of every PNG in this folder now finds no exact duplicates. Morning4 staging (2026-12-16) merged the apps/shell/settings/browser/media/mail/agent/compat/kernel/distro/packaging/a11y/visual branches, bringing the gallery from 632 to 707 (75 net new PNGs: apps depth, settings apply confirmations, shell desktop/calendar, browser CSS-media, media video, a11y wiring, Explorer home); index recounted against disk. Morning-4 visual round recaptured the 9 canonical Light/Dark/Glass shots for `apps/launcher`, `apps/lock`, and `apps/notifications` in place after fixing label truncation/padding (count unchanged by that recapture). Morning-4 distro/Store round added 18 `system/first-boot/` Light/Dark/Glass shots (707 to 725); integrator recounted index against disk and sha256-audited for exact duplicates. Morning-5 a11y input wiring (2026-12-16) added `accessibility-i18n/a11y-input-{light,dark,glass}.png` (sticky/slow/bounce keys in the real input path; 725 to 728). Morning-5 visual OS round (2026-12-16) unified the five admin apps (Firewall, Event Viewer, Services, Disk Management, Task Manager) onto the shared navy OS header band + wallpaper background and added 15 `morning5-*-{light,dark,glass}.png` shots under their `apps/` folders (728 to 743 after the a11y-input shots; integrator recounted 743 PNGs on disk). Morning-6 visual OS round (2026-12-16) brought the remaining flat-beige suite surfaces (Backup, Device Manager, Security Center, Recovery, Calendar) onto the shared navy OS header band + wallpaper, gave Image Viewer navy toolbar/filmstrip/status chrome and Archive a drawn crab tile + navy status bar, adding 21 `morning6-*-{light,dark,glass}.png` shots under their `apps/` folders (743 to 764); sha256 audit finds no exact duplicates. Morning-6 Office GUI wiring (2026-12-16) added 6 `apps/office/office-open-*.png` shots (sample .docx in Light/Dark/Glass, .odt, in-window Open prompt, open-error state; 764 to 770 after the visual round; integrator recounted 770 PNGs on disk). Morning-6 distro/Settings round (2026-12-16) added `apps/installer/morning6-installer-manifest-{light,dark,glass}.png` (Summary step with digest-sealed install manifest + preflight refusal; 770 to 773 after the visual and Office rounds; integrator recounted 773 PNGs on disk, sha256 audit finds no exact duplicates). Visual QA + v0.2 release prep (2026-12-16) audited every PNG (no exact duplicates; one all-black `shell/desktop-taskbar/crabby-screenshot-20261215-233048.png` removed as a blank frame), added canonical `apps/office/office-{light,dark,glass}.png` (Office was missing from the render script), recaptured archive/calculator/notes after shared-chrome truncation fixes in `crabby-suite-ui`, and removed the three `morning6-archive-*.png` shots the recapture made exact duplicates of the canonical archive shots (773 to 772); index recounted against disk. GUI-wiring depth round (2026-12-16) added 33 Light/Dark/Glass shots for newly wired panels/dialogs (Paint layer masks, Image Viewer filters/export options, Office File ribbon + sheet tabs, Calculator stats analysis + graph derivative/integral, Clock city DST detail, Clipboard transforms, Archive Inspect, Backup health/compare, Store update channel; 773 to 806); index recounted against disk, sha256 audit finds no exact duplicates. Suite completion round (2026-12-16) merged GUI wiring (+33), browser/mail/media backends (+12), settings apply (+6) with visual-QA removals; integrator recounted 823 PNGs on disk, sha256 audit finds no exact duplicates, index regenerated against disk. Core-suite depth-first integration (2026-12-16) merged the nine finished app branches (Explorer/Browser, Mail/Calendar, Notes/Media, PDF/Archive, Backup/Store, Office, Terminal/Editor, Image Viewer/Paint, Task Manager/Calculator/Clock/Clipboard), adding 81 new Light/Dark/Glass shots (823 to 904); integrator recounted against disk, sha256 audit finds no exact duplicates and no blank frames among the new shots. Gap-round merges after that (2026-12-16: Browser scrollable overflow, Media MKV subtitles, Paint font picker) added 9 shots that reached disk ahead of the index; Archive 7z creation added `apps/archive/archive-create-7z-{light,dark,glass}.png` (Format: 7Z with a ready create queue). Index recounted against disk at 928 PNGs with all 12 previously unindexed shots filed into their sections; sha256 audit of the archive folder finds no exact duplicates. Core-suite gap round (2026-12-16 evening) added Explorer Properties permissions Light/Dark/Glass (`file-explorer/properties/properties-permissions-{light,dark,glass}.png`, editable octal synced with rwx checkboxes) and Paint editable-text Light/Dark/Glass (`apps/paint/paint-text-edit-{light,dark,glass}.png`); index recounted against disk at 934 PNGs, sha256 audit finds no exact duplicates. Explorer multi-select permissions round (2026-12-16) added `file-explorer/properties/properties-permissions-multi-{light,dark,glass}.png` (aggregate tri-state rwx/setuid/setgid/sticky, mixed octal placeholder); index recounted against disk at 937 PNGs. Morning4 staging (2026-12-16) merged the apps/shell/settings/browser/media/mail/agent/compat/kernel/distro/packaging/a11y/visual branches, bringing the gallery from 632 to 707 (75 net new PNGs: apps depth, settings apply confirmations, shell desktop/calendar, browser CSS-media, media video, a11y wiring, Explorer home); index recounted against disk. Morning-4 visual round recaptured the 9 canonical Light/Dark/Glass shots for `apps/launcher`, `apps/lock`, and `apps/notifications` in place after fixing label truncation/padding (count unchanged by that recapture). Morning-4 distro/Store round added 18 `system/first-boot/` Light/Dark/Glass shots (707 to 725); integrator recounted index against disk and sha256-audited for exact duplicates. Morning-5 a11y input wiring (2026-12-16) added `accessibility-i18n/a11y-input-{light,dark,glass}.png` (sticky/slow/bounce keys in the real input path; 725 to 728). Morning-5 visual OS round (2026-12-16) unified the five admin apps (Firewall, Event Viewer, Services, Disk Management, Task Manager) onto the shared navy OS header band + wallpaper background and added 15 `morning5-*-{light,dark,glass}.png` shots under their `apps/` folders (728 to 743 after the a11y-input shots; integrator recounted 743 PNGs on disk). Morning-6 visual OS round (2026-12-16) brought the remaining flat-beige suite surfaces (Backup, Device Manager, Security Center, Recovery, Calendar) onto the shared navy OS header band + wallpaper, gave Image Viewer navy toolbar/filmstrip/status chrome and Archive a drawn crab tile + navy status bar, adding 21 `morning6-*-{light,dark,glass}.png` shots under their `apps/` folders (743 to 764); sha256 audit finds no exact duplicates. Morning-6 Office GUI wiring (2026-12-16) added 6 `apps/office/office-open-*.png` shots (sample .docx in Light/Dark/Glass, .odt, in-window Open prompt, open-error state; 764 to 770 after the visual round; integrator recounted 770 PNGs on disk). Morning-6 distro/Settings round (2026-12-16) added `apps/installer/morning6-installer-manifest-{light,dark,glass}.png` (Summary step with digest-sealed install manifest + preflight refusal; 770 to 773 after the visual and Office rounds; integrator recounted 773 PNGs on disk, sha256 audit finds no exact duplicates). Visual QA + v0.2 release prep (2026-12-16) audited every PNG (no exact duplicates; one all-black `shell/desktop-taskbar/crabby-screenshot-20261215-233048.png` removed as a blank frame), added canonical `apps/office/office-{light,dark,glass}.png` (Office was missing from the render script), recaptured archive/calculator/notes after shared-chrome truncation fixes in `crabby-suite-ui`, and removed the three `morning6-archive-*.png` shots the recapture made exact duplicates of the canonical archive shots (773 to 772); index recounted against disk. GUI-wiring depth round (2026-12-16) added 33 Light/Dark/Glass shots for newly wired panels/dialogs (Paint layer masks, Image Viewer filters/export options, Office File ribbon + sheet tabs, Calculator stats analysis + graph derivative/integral, Clock city DST detail, Clipboard transforms, Archive Inspect, Backup health/compare, Store update channel; 773 to 806); index recounted against disk, sha256 audit finds no exact duplicates. Suite completion round (2026-12-16) merged GUI wiring (+33), browser/mail/media backends (+12), settings apply (+6) with visual-QA removals; integrator recounted 823 PNGs on disk, sha256 audit finds no exact duplicates, index regenerated against disk. Core-suite depth-first integration (2026-12-16) merged the nine finished app branches (Explorer/Browser, Mail/Calendar, Notes/Media, PDF/Archive, Backup/Store, Office, Terminal/Editor, Image Viewer/Paint, Task Manager/Calculator/Clock/Clipboard), adding 81 new Light/Dark/Glass shots (823 to 904); integrator recounted against disk, sha256 audit finds no exact duplicates and no blank frames among the new shots. Gap-round merges after that (2026-12-16: Browser scrollable overflow, Media MKV subtitles, Paint font picker) added 9 shots that reached disk ahead of the index; Archive 7z creation added `apps/archive/archive-create-7z-{light,dark,glass}.png` (Format: 7Z with a ready create queue). Index recounted against disk at 928 PNGs with all 12 previously unindexed shots filed into their sections; sha256 audit of the archive folder finds no exact duplicates. Core-suite gap round (2026-12-16 evening) added Explorer Properties permissions Light/Dark/Glass (`file-explorer/properties/properties-permissions-{light,dark,glass}.png`, editable octal synced with rwx checkboxes) and Paint editable-text Light/Dark/Glass (`apps/paint/paint-text-edit-{light,dark,glass}.png`); index recounted against disk at 934 PNGs, sha256 audit finds no exact duplicates. Browser root/inline overflow round (2026-12-16 evening) added `apps/browser/browser-root-overflow-{light,dark,glass}.png` (propagated overflow-x:hidden wide banner cut with no h-bar, overflow-y:scroll bar despite fitting, inline-block hidden/auto/scroll/clip chips in the line); index recounted against disk at 940 PNGs. **949 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. Archive AES-256 7z round (2026-12-16) added `apps/archive/archive-aes-7z-{light,dark,glass}.png` (encrypted solid Deflate+AES-256 fixture listing, Password protection column); index recounted against disk at 943 PNGs. **949 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (36 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host, the installer prototype and Office); unchanged renders are byte-identical. PDF object-stream round (2026-12-16) added `apps/pdf/pdf-objstm-{light,dark,glass}.png` (object-stream/xref-stream sample with outline, search hits and Forms count visible; 934 to 937). Calendar VALARM REPEAT/DURATION round (2026-12-16) added `apps/calendar/calendar-valarm-repeat-{light,dark,glass}.png` (repeating reminder expanded in Upcoming Reminders as Design review (1/3)-(3/3) at 9:45/9:50/9:55; 946 to 949). Browser border-radius round (2026-12-16) added `apps/browser/browser-border-radius-{light,dark,glass}.png` (elliptical/longhand/percentage radii, rounded overflow hidden/auto/clip/nested/inline-block clips, pill/oval/avatar; 946 to 949). MP4/M4A probe round (2026-12-16) added `apps/media/media-mp4-{light,dark,glass}.png` (ilst metadata, brands/tracks/chapters/faststart, indexed-only AAC/H.264). Archive password-prompt round (2026-12-16) added `apps/archive/archive-password-{light,dark,glass}.png` and `archive-password-error-{light,dark,glass}.png` (masked modal prompt, wrong-password retry). Integrator merged Archive/Calendar/Browser/Media branches and recounted against disk at 961 PNGs. Calendar GUI repeat-edit round (2026-12-16) added `apps/calendar/calendar-valarm-repeat-edit-{light,dark,glass}.png` (edit form Repeat 2 more times / Repeat every 5 minutes, focused count row, total-firings hint; 961 to 964). PDF encrypted/linearized round (2026-12-16) added `apps/pdf/pdf-encrypted-{light,dark,glass}.png` (owner-restricted RC4-128 sample decrypted in memory, outline + Forms count + `decrypted (RC4-128, R3)` status visible; 964 to 967). Max-parallel core-suite round (2026-12-16) merged Media fMP4/clcp, Archive LZMA encoder, PDF decryption, Explorer NTFS ACL (+3), Task Manager Windows controls (+6), Paint IME (+3), Notes/Clock/Clipboard depth (+36), Office OOXML write (recaptured in place); index recounted against disk at 1015 PNGs. Core-suite integration round 2 (2026-12-16) merged 15 branches (Backup empty-dirs/paging +3, Mail attachment re-fetch +3, Store rollback +3, Terminal bracketed paste +3, Image Viewer JPEG export +3, PDF password prompt +6, Browser CSS contain +3, Task Manager I/O counters +3 incl. unsupported state, Calculator multi-graph recaptured in place; Browser regex, Editor snippet transforms, Archive RAR stored extract, Media AAC ADTS probe + CEA-708, Explorer drag-out added no shots); index regenerated against disk at 1042 PNGs (1015 to 1042). Terminal sixel round (2026-12-16) added `apps/terminal/terminal-sixel-{light,dark,glass}.png` (560x192 sixel test pattern: color bars, checkerboard, gradient + disc, caption below); index recounted against disk at 1045 PNGs. Core-suite integration round 3 (2026-12-16) merged 12 branches (Mail QRESYNC, Calendar VTIMEZONE, Editor folding +3, Task Manager Windows sampler recaptured in place, Browser regex lookahead, Terminal sixel +3, Explorer Windows drag-out, Media ALAC probe, Backup dedup, Office ODS write, Archive RAR split-volume, PDF hybrid xref); integrator recounted 1048 PNGs on disk (1042 + 6), index counts verified against disk, sha256 audit finds no exact duplicates, all 1048 PNGs referenced in the index. Core-suite integration round 4 (2026-12-16) merged 12 branches (Media ALAC synthesis, Media AAC synthesis filterbank +3, Archive mtime restore +3, PDF hint stream, Terminal kitty graphics +3, Task Manager Windows I/O counters recaptured in place, Explorer NTFS ACL special permissions +3 with properties-ntfs-acl recaptured in place, Office Slides .pptx export +3, Calendar absolute-reminder GUI edit +3, Backup GC lock, Browser CSS :has() with browser-cssmedia recaptured in place, Mail IMAP CONDSTORE); integrator recounted 1066 PNGs on disk (1048 + 18), index counts verified against disk, sha256 audit finds no exact duplicates, all 1066 PNGs referenced in the index. Clock accessibility round (2026-12-16, issue #9) added `apps/clock/clock-a11y-focus-{light,dark,glass}.png` (keyboard focus ring on the stopwatch toggle after Tab traversal; 1066 to 1069). Display-scale QA (issue #11, 2026-12-16) added `apps/notes/notes-scale{100,125,150}-{light,dark,glass}.png` via `tools/render-scale-screenshots.sh` (Notes representative surface, CRABBY_UI_SCALE; 1069 to 1078), each visually inspected; the round fixed Notes markdown word-spacing, card meta/progress overlap and button-label clipping at 125%/150%. Other surfaces not yet scale-refreshed. Core-suite round 5 integration (2026-12-16) merged Archive RAR5 compressed decode, Media AAC Huffman spectral decode (+3 `apps/media/media-aac-huffman-{light,dark,glass}.png`), Mail SMTP PIPELINING/BDAT/SIZE/8BITMIME, Browser fetch/FormData/Headers (+3 `apps/browser/browser-fetch-{light,dark,glass}.png`), Office Slides .odp export (+3 `apps/office/office-slides-odp-export-{light,dark,glass}.png`) and Notes keyboard/AT-SPI a11y (+3 `apps/notes/notes-a11y-focus-{light,dark,glass}.png`); integrator recounted 1090 PNGs on disk (1078 + 12), index verified against disk with all 1090 PNGs referenced; sha256 audit finds the new media-aac-huffman trio byte-identical to the media-aac-synth trio (same render), no other exact duplicates. Clipboard keyboard/AT-SPI a11y (issue #9) added `apps/clipboard/clipboard-a11y-focus-{light,dark,glass}.png` (1090 to 1093; focus ring on Capture now after Tab traversal, visually inspected). Core-suite round 6 + worker PRs #32-40 integration (2026-12-17) added 42 shots (Browser Promise, Calendar CalDAV sync-collection, Explorer FTP folder ops, Office Writer .odt export, Notes tag/pinned/trash, Clock world-sorted/timer/focus-finished, Terminal scrollback/zoom/profile-missing, Clipboard a11y-focus; 1126 to 1168); index recounted against disk, sha256 audit finds no new exact duplicates (only the pre-existing media-aac-huffman trio byte-identical to media-aac-synth).

## Index

- [accessibility-i18n](#accessibilityi18n) — 23 shots. Accessibility themes and internationalization (Arabic, Spanish, Hindi, Portuguese, Chinese, Korean, Italian)
- [apps/agent](#appsagent) — 6 shots. Apps Agent screenshots (Light/Dark/Glass where captured)
- [apps/agent-host](#appsagenthost) — 3 shots. Crabby Agent Host approval window (Light/Dark/Glass)
- [apps/archive](#appsarchive) — 28 shots. Crabby Archive manager
- [apps/backup](#appsbackup) — 18 shots. Crabby Backup
- [apps/browser](#appsbrowser) — 77 shots. Crabby Browser engine, reader and JavaScript pages
- [apps/calculator](#appscalculator) — 18 shots. Crabby Calculator
- [apps/calendar](#appscalendar) — 39 shots. Crabby Calendar
- [apps/clipboard](#appsclipboard) — 36 shots. Crabby Clipboard history
- [apps/clock](#appsclock) — 36 shots. Crabby Clock
- [apps/devmgr](#appsdevmgr) — 9 shots. Crabby Device Manager
- [apps/diskmgr](#appsdiskmgr) — 6 shots. Crabby Disk Management
- [apps/eventviewer](#appseventviewer) — 6 shots. Crabby Event Viewer
- [apps/firewall](#appsfirewall) — 6 shots. Crabby Firewall
- [apps/image-viewer](#appsimageviewer) — 24 shots. Crabby Image Viewer and EXIF
- [apps/installer](#appsinstaller) — 15 shots. Crabby Installer prototype (dry-run, Light/Dark/Glass)
- [apps/launcher](#appslauncher) — 3 shots. Crabby Launcher
- [apps/lock](#appslock) — 3 shots. Crabby Lock screen
- [apps/login](#appslogin) — 3 shots. Crabby Login greeter
- [apps/mail](#appsmail) — 28 shots. Crabby Mail inbox, compose and account setup
- [apps/media](#appsmedia) — 40 shots. Crabby Media player
- [apps/notes](#appsnotes) — 45 shots. Crabby Notes
- [apps/notifications](#appsnotifications) — 6 shots. Crabby Notifications center
- [apps/office](#appsoffice) — 48 shots. Apps Office screenshots (Light/Dark/Glass where captured)
- [apps/paint](#appspaint) — 36 shots. Crabby Paint
- [apps/pdf](#appspdf) — 27 shots. Crabby PDF reader
- [apps/quicksettings](#appsquicksettings) — 3 shots. Crabby Quick Settings
- [apps/recovery](#appsrecovery) — 9 shots. Crabby Recovery
- [apps/search](#appssearch) — 3 shots. Crabby Search
- [apps/security](#appssecurity) — 12 shots. Crabby Security Center
- [apps/services](#appsservices) — 6 shots. Crabby Services
- [apps/shell](#appsshell) — 3 shots. Crabby Shell desktop
- [apps/store](#appsstore) — 21 shots. Crabby Store
- [apps/system-tools](#appssystemtools) — 15 shots. Apps System Tools screenshots (Light/Dark/Glass where captured)
- [apps/task-manager](#appstaskmanager) — 33 shots. Crabby Task Manager
- [apps/terminal](#appsterminal) — 39 shots. Crabby Terminal
- [apps/text-editor](#appstexteditor) — 34 shots. Crabby Text Editor
- [apps/widgets](#appswidgets) — 3 shots. Crabby Widgets board
- [apps/wm](#appswm) — 3 shots. Crabby Window Management
- [compatibility](#compatibility) — 6 shots. Proton/Wine detection, learned launch plan, seamless VM (Light/Dark/Glass)
- [density/dark](#densitydark) — 8 shots. Density Dark screenshots (Light/Dark/Glass where captured)
- [density/glass](#densityglass) — 8 shots. Density Glass screenshots (Light/Dark/Glass where captured)
- [density/light](#densitylight) — 8 shots. Density Light screenshots (Light/Dark/Glass where captured)
- [file-explorer/archive](#fileexplorerarchive) — 4 shots. Archive browsing, creation and compression
- [file-explorer/explorer-depth](#fileexplorerexplorerdepth) — 21 shots. File Explorer Explorer Depth screenshots (Light/Dark/Glass where captured)
- [file-explorer/file-operations](#fileexplorerfileoperations) — 4 shots. Copy/move progress, conflicts, organize and compare
- [file-explorer/first-run-wizard](#fileexplorerfirstrunwizard) — 4 shots. First-run setup wizard
- [file-explorer/nearby-sharing](#fileexplorernearbysharing) — 3 shots. Nearby sharing, pairing PIN/QR and incoming transfers
- [file-explorer/network](#fileexplorernetwork) — 6 shots. Network locations, SMB/WebDAV dialogs and listings
- [file-explorer/plugins](#fileexplorerplugins) — 3 shots. Plugin loading and execution
- [file-explorer/properties](#fileexplorerproperties) — 16 shots. File properties: general, details, hashes, permissions
- [file-explorer/search](#fileexplorersearch) — 3 shots. File search, content search and command palette
- [file-explorer/tags-collections](#fileexplorertagscollections) — 6 shots. Tags, collections, shelf and pinned items
- [file-explorer/updates-recovery](#fileexplorerupdatesrecovery) — 3 shots. Update prompts and crash recovery
- [file-explorer/views-themes](#fileexplorerviewsthemes) — 19 shots. File Explorer views, themes (Light/Dark/Glass), grid thumbnails, preview handlers, gallery, columns, selection and menus
- [history](#history) — 13 shots. Early development slices and polish iterations, kept for history
- [qa-contact-sheets](#qacontactsheets) — 4 shots. QA contact sheets grouping many screens
- [settings](#settings) — 84 shots. Settings / Control Center categories and confirmations
- [shell/calendar](#shellcalendar) — 3 shots. Shell calendar flyout (Light/Dark/Glass)
- [shell/desktop-taskbar](#shelldesktoptaskbar) — 28 shots. Desktop entries, widget stack, context menus, taskbar, tray, utilities and toasts
- [shell/launcher](#shelllauncher) — 16 shots. Start/launcher (Windows, Linux and Crabby styles) and suite tiles
- [shell/login-lock](#shellloginlock) — 48 shots. Login greeter and lock screen (preview)
- [shell/notifications](#shellnotifications) — 10 shots. Notification center
- [shell/quick-settings](#shellquicksettings) — 9 shots. Quick Settings panel
- [shell/search](#shellsearch) — 3 shots. Shell search overlay
- [shell/widgets](#shellwidgets) — 28 shots. Desktop widgets board and configuration
- [shell/window-management](#shellwindowmanagement) — 27 shots. Window tiling, overview, Alt-Tab and snap
- [system/disk-management](#systemdiskmanagement) — 3 shots. Disk Management with kernel health signals (Light/Dark/Glass)
- [system/first-boot](#systemfirstboot) — 18 shots. First-boot OOBE wizard, all 6 steps (Light/Dark/Glass)
- [system/security](#systemsecurity) — 3 shots. Security Center with kernel-hardening check (Light/Dark/Glass)
- [system/task-manager](#systemtaskmanager) — 3 shots. Task Manager with PSI stall + per-process I/O (Light/Dark/Glass)

## accessibility-i18n

Accessibility themes and internationalization (Arabic, Spanish, Hindi, Portuguese, Chinese, Korean, Italian)

### a11y-input-dark.png
<img src="accessibility-i18n/a11y-input-dark.png" width="720" alt="a11y-input-dark.png">

### a11y-input-glass.png
<img src="accessibility-i18n/a11y-input-glass.png" width="720" alt="a11y-input-glass.png">

### a11y-input-light.png
<img src="accessibility-i18n/a11y-input-light.png" width="720" alt="a11y-input-light.png">

### a11y-settings-dark.png
<img src="accessibility-i18n/a11y-settings-dark.png" width="720" alt="a11y-settings-dark.png">

### a11y-settings-glass.png
<img src="accessibility-i18n/a11y-settings-glass.png" width="720" alt="a11y-settings-glass.png">

### a11y-settings-high-contrast.png
<img src="accessibility-i18n/a11y-settings-high-contrast.png" width="720" alt="a11y-settings-high-contrast.png">

### a11y-settings-light.png
<img src="accessibility-i18n/a11y-settings-light.png" width="720" alt="a11y-settings-light.png">

### a11y-wiring-dark.png
<img src="accessibility-i18n/a11y-wiring-dark.png" width="720" alt="a11y-wiring-dark.png">

### a11y-wiring-glass.png
<img src="accessibility-i18n/a11y-wiring-glass.png" width="720" alt="a11y-wiring-glass.png">

### a11y-wiring-high-contrast.png
<img src="accessibility-i18n/a11y-wiring-high-contrast.png" width="720" alt="a11y-wiring-high-contrast.png">

### a11y-wiring-large-text.png
<img src="accessibility-i18n/a11y-wiring-large-text.png" width="720" alt="a11y-wiring-large-text.png">

### a11y-wiring-light.png
<img src="accessibility-i18n/a11y-wiring-light.png" width="720" alt="a11y-wiring-light.png">

### dark.png
<img src="accessibility-i18n/dark.png" width="720" alt="dark.png">

### glass.png
<img src="accessibility-i18n/glass.png" width="720" alt="glass.png">

### i18n-ar-settings.png
<img src="accessibility-i18n/i18n-ar-settings.png" width="720" alt="i18n-ar-settings.png">

### i18n-ar.png
<img src="accessibility-i18n/i18n-ar.png" width="720" alt="i18n-ar.png">

### i18n-es.png
<img src="accessibility-i18n/i18n-es.png" width="720" alt="i18n-es.png">

### i18n-hi-settings.png
<img src="accessibility-i18n/i18n-hi-settings.png" width="720" alt="i18n-hi-settings.png">

### i18n-it-settings.png
<img src="accessibility-i18n/i18n-it-settings.png" width="720" alt="i18n-it-settings.png">

### i18n-ko-settings.png
<img src="accessibility-i18n/i18n-ko-settings.png" width="720" alt="i18n-ko-settings.png">

### i18n-pt-settings.png
<img src="accessibility-i18n/i18n-pt-settings.png" width="720" alt="i18n-pt-settings.png">

### i18n-zh-settings.png
<img src="accessibility-i18n/i18n-zh-settings.png" width="720" alt="i18n-zh-settings.png">

### light.png
<img src="accessibility-i18n/light.png" width="720" alt="light.png">

## apps/agent

Apps Agent screenshots.

### agent-audit-dark.png
<img src="apps/agent/agent-audit-dark.png" width="720" alt="agent-audit-dark.png">

### agent-audit-glass.png
<img src="apps/agent/agent-audit-glass.png" width="720" alt="agent-audit-glass.png">

### agent-audit-light.png
<img src="apps/agent/agent-audit-light.png" width="720" alt="agent-audit-light.png">

### agent-policy-dark.png
<img src="apps/agent/agent-policy-dark.png" width="720" alt="agent-policy-dark.png">

### agent-policy-glass.png
<img src="apps/agent/agent-policy-glass.png" width="720" alt="agent-policy-glass.png">

### agent-policy-light.png
<img src="apps/agent/agent-policy-light.png" width="720" alt="agent-policy-light.png">

## apps/agent-host

Crabby Agent Host approval window (Light/Dark/Glass, demo data).

### agent-host-approval-dark.png
<img src="apps/agent-host/agent-host-approval-dark.png" width="720" alt="agent-host-approval-dark.png">

### agent-host-approval-glass.png
<img src="apps/agent-host/agent-host-approval-glass.png" width="720" alt="agent-host-approval-glass.png">

### agent-host-approval-light.png
<img src="apps/agent-host/agent-host-approval-light.png" width="720" alt="agent-host-approval-light.png">

## apps/archive

Crabby Archive manager. Suite polish round 2: `archive-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh archive`.

### archive-aes-7z-dark.png
<img src="apps/archive/archive-aes-7z-dark.png" width="720" alt="archive-aes-7z-dark.png">

### archive-aes-7z-glass.png
<img src="apps/archive/archive-aes-7z-glass.png" width="720" alt="archive-aes-7z-glass.png">

### archive-aes-7z-light.png
<img src="apps/archive/archive-aes-7z-light.png" width="720" alt="archive-aes-7z-light.png">

### archive-create-7z-dark.png
<img src="apps/archive/archive-create-7z-dark.png" width="720" alt="archive-create-7z-dark.png">

### archive-create-7z-glass.png
<img src="apps/archive/archive-create-7z-glass.png" width="720" alt="archive-create-7z-glass.png">

### archive-create-7z-light.png
<img src="apps/archive/archive-create-7z-light.png" width="720" alt="archive-create-7z-light.png">

### archive-dark.png
<img src="apps/archive/archive-dark.png" width="720" alt="archive-dark.png">

### archive-glass.png
<img src="apps/archive/archive-glass.png" width="720" alt="archive-glass.png">

### archive-inspect-dark.png
<img src="apps/archive/archive-inspect-dark.png" width="720" alt="archive-inspect-dark.png">

### archive-inspect-glass.png
<img src="apps/archive/archive-inspect-glass.png" width="720" alt="archive-inspect-glass.png">

### archive-inspect-light.png
<img src="apps/archive/archive-inspect-light.png" width="720" alt="archive-inspect-light.png">

### archive-light.png
<img src="apps/archive/archive-light.png" width="720" alt="archive-light.png">

### archive-mtime-restore-dark.png
<img src="apps/archive/archive-mtime-restore-dark.png" width="720" alt="archive-mtime-restore-dark.png">

### archive-mtime-restore-glass.png
<img src="apps/archive/archive-mtime-restore-glass.png" width="720" alt="archive-mtime-restore-glass.png">

### archive-mtime-restore-light.png
<img src="apps/archive/archive-mtime-restore-light.png" width="720" alt="archive-mtime-restore-light.png">

### archive-password-dark.png
<img src="apps/archive/archive-password-dark.png" width="720" alt="archive-password-dark.png">

### archive-password-error-dark.png
<img src="apps/archive/archive-password-error-dark.png" width="720" alt="archive-password-error-dark.png">

### archive-password-error-glass.png
<img src="apps/archive/archive-password-error-glass.png" width="720" alt="archive-password-error-glass.png">

### archive-password-error-light.png
<img src="apps/archive/archive-password-error-light.png" width="720" alt="archive-password-error-light.png">

### archive-password-glass.png
<img src="apps/archive/archive-password-glass.png" width="720" alt="archive-password-glass.png">

### archive-password-light.png
<img src="apps/archive/archive-password-light.png" width="720" alt="archive-password-light.png">

### archive-preview-dark.png
<img src="apps/archive/archive-preview-dark.png" width="720" alt="archive-preview-dark.png">

### archive-preview-glass.png
<img src="apps/archive/archive-preview-glass.png" width="720" alt="archive-preview-glass.png">

### archive-preview-light.png
<img src="apps/archive/archive-preview-light.png" width="720" alt="archive-preview-light.png">

### archive-tar-probe-light.png
<img src="apps/archive/archive-tar-probe-light.png" width="720" alt="archive-tar-probe-light.png">

### overnight4-archive-dark.png
<img src="apps/archive/overnight4-archive-dark.png" width="720" alt="overnight4-archive-dark.png">

### overnight4-archive-glass.png
<img src="apps/archive/overnight4-archive-glass.png" width="720" alt="overnight4-archive-glass.png">

### overnight4-archive-light.png
<img src="apps/archive/overnight4-archive-light.png" width="720" alt="overnight4-archive-light.png">

## apps/backup

Crabby Backup. Suite polish round 2: `backup-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh backup`.

### backup-dark.png
<img src="apps/backup/backup-dark.png" width="720" alt="backup-dark.png">

### backup-glass.png
<img src="apps/backup/backup-glass.png" width="720" alt="backup-glass.png">

### backup-health-dark.png
<img src="apps/backup/backup-health-dark.png" width="720" alt="backup-health-dark.png">

### backup-health-glass.png
<img src="apps/backup/backup-health-glass.png" width="720" alt="backup-health-glass.png">

### backup-health-light.png
<img src="apps/backup/backup-health-light.png" width="720" alt="backup-health-light.png">

### backup-jobs-paging-dark.png
<img src="apps/backup/backup-jobs-paging-dark.png" width="720" alt="backup-jobs-paging-dark.png">

### backup-jobs-paging-glass.png
<img src="apps/backup/backup-jobs-paging-glass.png" width="720" alt="backup-jobs-paging-glass.png">

### backup-jobs-paging-light.png
<img src="apps/backup/backup-jobs-paging-light.png" width="720" alt="backup-jobs-paging-light.png">

### backup-light.png
<img src="apps/backup/backup-light.png" width="720" alt="backup-light.png">

### backup-real-jobs-dark.png
<img src="apps/backup/backup-real-jobs-dark.png" width="720" alt="backup-real-jobs-dark.png">

### backup-real-jobs-glass.png
<img src="apps/backup/backup-real-jobs-glass.png" width="720" alt="backup-real-jobs-glass.png">

### backup-real-jobs-light.png
<img src="apps/backup/backup-real-jobs-light.png" width="720" alt="backup-real-jobs-light.png">

### morning6-backup-dark.png
<img src="apps/backup/morning6-backup-dark.png" width="720" alt="morning6-backup-dark.png">

### morning6-backup-glass.png
<img src="apps/backup/morning6-backup-glass.png" width="720" alt="morning6-backup-glass.png">

### morning6-backup-light.png
<img src="apps/backup/morning6-backup-light.png" width="720" alt="morning6-backup-light.png">

### overnight4-backup-dark.png
<img src="apps/backup/overnight4-backup-dark.png" width="720" alt="overnight4-backup-dark.png">

### overnight4-backup-glass.png
<img src="apps/backup/overnight4-backup-glass.png" width="720" alt="overnight4-backup-glass.png">

### overnight4-backup-light.png
<img src="apps/backup/overnight4-backup-light.png" width="720" alt="overnight4-backup-light.png">

## apps/browser

Crabby Browser engine, reader and JavaScript pages. Suite polish round 2: `browser-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh browser`.

### browser-border-radius-dark.png
<img src="apps/browser/browser-border-radius-dark.png" width="720" alt="browser-border-radius-dark.png">

### browser-border-radius-glass.png
<img src="apps/browser/browser-border-radius-glass.png" width="720" alt="browser-border-radius-glass.png">

### browser-border-radius-light.png
<img src="apps/browser/browser-border-radius-light.png" width="720" alt="browser-border-radius-light.png">

### browser-contain-dark.png
<img src="apps/browser/browser-contain-dark.png" width="720" alt="browser-contain-dark.png">

### browser-contain-glass.png
<img src="apps/browser/browser-contain-glass.png" width="720" alt="browser-contain-glass.png">

### browser-contain-light.png
<img src="apps/browser/browser-contain-light.png" width="720" alt="browser-contain-light.png">

### browser-cssmedia-dark.png
<img src="apps/browser/browser-cssmedia-dark.png" width="720" alt="browser-cssmedia-dark.png">

### browser-cssmedia-glass.png
<img src="apps/browser/browser-cssmedia-glass.png" width="720" alt="browser-cssmedia-glass.png">

### browser-cssmedia-light.png
<img src="apps/browser/browser-cssmedia-light.png" width="720" alt="browser-cssmedia-light.png">

### browser-dark.png
<img src="apps/browser/browser-dark.png" width="720" alt="browser-dark.png">

### browser-fetch-dark.png
<img src="apps/browser/browser-fetch-dark.png" width="720" alt="browser-fetch-dark.png">

### browser-fetch-glass.png
<img src="apps/browser/browser-fetch-glass.png" width="720" alt="browser-fetch-glass.png">

### browser-fetch-light.png
<img src="apps/browser/browser-fetch-light.png" width="720" alt="browser-fetch-light.png">

### browser-glass.png
<img src="apps/browser/browser-glass.png" width="720" alt="browser-glass.png">

### browser-js-dark.png
<img src="apps/browser/browser-js-dark.png" width="720" alt="browser-js-dark.png">

### browser-js-glass.png
<img src="apps/browser/browser-js-glass.png" width="720" alt="browser-js-glass.png">

### browser-js-light.png
<img src="apps/browser/browser-js-light.png" width="720" alt="browser-js-light.png">

### browser-js-shots-engine-light.png
<img src="apps/browser/browser-js-shots-engine-light.png" width="720" alt="browser-js-shots-engine-light.png">

### browser-js2-dark.png
<img src="apps/browser/browser-js2-dark.png" width="720" alt="browser-js2-dark.png">

### browser-js2-glass.png
<img src="apps/browser/browser-js2-glass.png" width="720" alt="browser-js2-glass.png">

### browser-js2-light.png
<img src="apps/browser/browser-js2-light.png" width="720" alt="browser-js2-light.png">

### browser-light.png
<img src="apps/browser/browser-light.png" width="720" alt="browser-light.png">

### browser-overflow-clip-dark.png
<img src="apps/browser/browser-overflow-clip-dark.png" width="720" alt="browser-overflow-clip-dark.png">

### browser-overflow-clip-glass.png
<img src="apps/browser/browser-overflow-clip-glass.png" width="720" alt="browser-overflow-clip-glass.png">

### browser-overflow-clip-light.png
<img src="apps/browser/browser-overflow-clip-light.png" width="720" alt="browser-overflow-clip-light.png">

### browser-overflow-scroll-dark.png
<img src="apps/browser/browser-overflow-scroll-dark.png" width="720" alt="browser-overflow-scroll-dark.png">

### browser-overflow-scroll-glass.png
<img src="apps/browser/browser-overflow-scroll-glass.png" width="720" alt="browser-overflow-scroll-glass.png">

### browser-overflow-scroll-light.png
<img src="apps/browser/browser-overflow-scroll-light.png" width="720" alt="browser-overflow-scroll-light.png">

### browser-picker-color-dark.png
<img src="apps/browser/browser-picker-color-dark.png" width="720" alt="browser-picker-color-dark.png">

### browser-picker-color-glass.png
<img src="apps/browser/browser-picker-color-glass.png" width="720" alt="browser-picker-color-glass.png">

### browser-picker-color-light.png
<img src="apps/browser/browser-picker-color-light.png" width="720" alt="browser-picker-color-light.png">

### browser-picker-file-dark.png
<img src="apps/browser/browser-picker-file-dark.png" width="720" alt="browser-picker-file-dark.png">

### browser-picker-file-glass.png
<img src="apps/browser/browser-picker-file-glass.png" width="720" alt="browser-picker-file-glass.png">

### browser-picker-file-light.png
<img src="apps/browser/browser-picker-file-light.png" width="720" alt="browser-picker-file-light.png">

### browser-picker-select-dark.png
<img src="apps/browser/browser-picker-select-dark.png" width="720" alt="browser-picker-select-dark.png">

### browser-picker-select-glass.png
<img src="apps/browser/browser-picker-select-glass.png" width="720" alt="browser-picker-select-glass.png">

### browser-picker-select-light.png
<img src="apps/browser/browser-picker-select-light.png" width="720" alt="browser-picker-select-light.png">

### browser-posfloat-dark.png
<img src="apps/browser/browser-posfloat-dark.png" width="720" alt="browser-posfloat-dark.png">

### browser-posfloat-glass.png
<img src="apps/browser/browser-posfloat-glass.png" width="720" alt="browser-posfloat-glass.png">

### browser-posfloat-light.png
<img src="apps/browser/browser-posfloat-light.png" width="720" alt="browser-posfloat-light.png">

### browser-promise-dark.png
<img src="apps/browser/browser-promise-dark.png" width="720" alt="browser-promise-dark.png">

### browser-promise-glass.png
<img src="apps/browser/browser-promise-glass.png" width="720" alt="browser-promise-glass.png">

### browser-promise-light.png
<img src="apps/browser/browser-promise-light.png" width="720" alt="browser-promise-light.png">

### browser-root-overflow-dark.png
<img src="apps/browser/browser-root-overflow-dark.png" width="720" alt="browser-root-overflow-dark.png">

### browser-root-overflow-glass.png
<img src="apps/browser/browser-root-overflow-glass.png" width="720" alt="browser-root-overflow-glass.png">

### browser-root-overflow-light.png
<img src="apps/browser/browser-root-overflow-light.png" width="720" alt="browser-root-overflow-light.png">

### browser-tabs-find-dark.png
<img src="apps/browser/browser-tabs-find-dark.png" width="720" alt="browser-tabs-find-dark.png">

### browser-tabs-find-glass.png
<img src="apps/browser/browser-tabs-find-glass.png" width="720" alt="browser-tabs-find-glass.png">

### browser-tabs-find-light.png
<img src="apps/browser/browser-tabs-find-light.png" width="720" alt="browser-tabs-find-light.png">

### browser-tabs-historysearch-dark.png
<img src="apps/browser/browser-tabs-historysearch-dark.png" width="720" alt="browser-tabs-historysearch-dark.png">

### browser-tabs-historysearch-glass.png
<img src="apps/browser/browser-tabs-historysearch-glass.png" width="720" alt="browser-tabs-historysearch-glass.png">

### browser-tabs-historysearch-light.png
<img src="apps/browser/browser-tabs-historysearch-light.png" width="720" alt="browser-tabs-historysearch-light.png">

### browser-tabs-menu-dark.png
<img src="apps/browser/browser-tabs-menu-dark.png" width="720" alt="browser-tabs-menu-dark.png">

### browser-tabs-menu-glass.png
<img src="apps/browser/browser-tabs-menu-glass.png" width="720" alt="browser-tabs-menu-glass.png">

### browser-tabs-menu-light.png
<img src="apps/browser/browser-tabs-menu-light.png" width="720" alt="browser-tabs-menu-light.png">

### browser-tabs-print-dark.png
<img src="apps/browser/browser-tabs-print-dark.png" width="720" alt="browser-tabs-print-dark.png">

### browser-tabs-print-glass.png
<img src="apps/browser/browser-tabs-print-glass.png" width="720" alt="browser-tabs-print-glass.png">

### browser-tabs-print-light.png
<img src="apps/browser/browser-tabs-print-light.png" width="720" alt="browser-tabs-print-light.png">

### browser-tabs-reader-dark.png
<img src="apps/browser/browser-tabs-reader-dark.png" width="720" alt="browser-tabs-reader-dark.png">

### browser-tabs-reader-glass.png
<img src="apps/browser/browser-tabs-reader-glass.png" width="720" alt="browser-tabs-reader-glass.png">

### browser-tabs-reader-light.png
<img src="apps/browser/browser-tabs-reader-light.png" width="720" alt="browser-tabs-reader-light.png">

### engine-dark.png
<img src="apps/browser/engine-dark.png" width="720" alt="engine-dark.png">

### engine-glass.png
<img src="apps/browser/engine-glass.png" width="720" alt="engine-glass.png">

### engine-light.png
<img src="apps/browser/engine-light.png" width="720" alt="engine-light.png">

### js-dark.png
<img src="apps/browser/js-dark.png" width="720" alt="js-dark.png">

### js-glass.png
<img src="apps/browser/js-glass.png" width="720" alt="js-glass.png">

### js-light.png
<img src="apps/browser/js-light.png" width="720" alt="js-light.png">

### overnight4-autofill-dark.png
<img src="apps/browser/overnight4-autofill-dark.png" width="720" alt="overnight4-autofill-dark.png">

### overnight4-autofill-glass.png
<img src="apps/browser/overnight4-autofill-glass.png" width="720" alt="overnight4-autofill-glass.png">

### overnight4-autofill-light.png
<img src="apps/browser/overnight4-autofill-light.png" width="720" alt="overnight4-autofill-light.png">

### reader-glass.png
<img src="apps/browser/reader-glass.png" width="720" alt="reader-glass.png">

### suite-backends-areas-dark.png
<img src="apps/browser/suite-backends-areas-dark.png" width="720" alt="suite-backends-areas-dark.png">

### suite-backends-areas-glass.png
<img src="apps/browser/suite-backends-areas-glass.png" width="720" alt="suite-backends-areas-glass.png">

### suite-backends-areas-light.png
<img src="apps/browser/suite-backends-areas-light.png" width="720" alt="suite-backends-areas-light.png">

### suite-backends-layout-dark.png
<img src="apps/browser/suite-backends-layout-dark.png" width="720" alt="suite-backends-layout-dark.png">

### suite-backends-layout-glass.png
<img src="apps/browser/suite-backends-layout-glass.png" width="720" alt="suite-backends-layout-glass.png">

### suite-backends-layout-light.png
<img src="apps/browser/suite-backends-layout-light.png" width="720" alt="suite-backends-layout-light.png">

## apps/calculator

Crabby Calculator. Suite polish round 2: `calculator-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh calculator`.

### calculator-a11y-focus-dark.png
<img src="apps/calculator/calculator-a11y-focus-dark.png" width="720" alt="calculator-a11y-focus-dark.png">

### calculator-a11y-focus-glass.png
<img src="apps/calculator/calculator-a11y-focus-glass.png" width="720" alt="calculator-a11y-focus-glass.png">

### calculator-a11y-focus-light.png
<img src="apps/calculator/calculator-a11y-focus-light.png" width="720" alt="calculator-a11y-focus-light.png">

### calculator-dark.png
<img src="apps/calculator/calculator-dark.png" width="720" alt="calculator-dark.png">

### calculator-date-stats-dark.png
<img src="apps/calculator/calculator-date-stats-dark.png" width="720" alt="calculator-date-stats-dark.png">

### calculator-date-stats-glass.png
<img src="apps/calculator/calculator-date-stats-glass.png" width="720" alt="calculator-date-stats-glass.png">

### calculator-date-stats-light.png
<img src="apps/calculator/calculator-date-stats-light.png" width="720" alt="calculator-date-stats-light.png">

### calculator-glass.png
<img src="apps/calculator/calculator-glass.png" width="720" alt="calculator-glass.png">

### calculator-graph-derivative-dark.png
<img src="apps/calculator/calculator-graph-derivative-dark.png" width="720" alt="calculator-graph-derivative-dark.png">

### calculator-graph-derivative-glass.png
<img src="apps/calculator/calculator-graph-derivative-glass.png" width="720" alt="calculator-graph-derivative-glass.png">

### calculator-graph-derivative-light.png
<img src="apps/calculator/calculator-graph-derivative-light.png" width="720" alt="calculator-graph-derivative-light.png">

### calculator-graphing-dark.png
<img src="apps/calculator/calculator-graphing-dark.png" width="720" alt="calculator-graphing-dark.png">

### calculator-graphing-glass.png
<img src="apps/calculator/calculator-graphing-glass.png" width="720" alt="calculator-graphing-glass.png">

### calculator-graphing-light.png
<img src="apps/calculator/calculator-graphing-light.png" width="720" alt="calculator-graphing-light.png">

### calculator-light.png
<img src="apps/calculator/calculator-light.png" width="720" alt="calculator-light.png">

### calculator-stats-analysis-dark.png
<img src="apps/calculator/calculator-stats-analysis-dark.png" width="720" alt="calculator-stats-analysis-dark.png">

### calculator-stats-analysis-glass.png
<img src="apps/calculator/calculator-stats-analysis-glass.png" width="720" alt="calculator-stats-analysis-glass.png">

### calculator-stats-analysis-light.png
<img src="apps/calculator/calculator-stats-analysis-light.png" width="720" alt="calculator-stats-analysis-light.png">

## apps/calendar

Crabby Calendar. Suite polish round 2: `calendar-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh calendar`.

### calendar-absolute-gui-edit-dark.png
<img src="apps/calendar/calendar-absolute-gui-edit-dark.png" width="720" alt="calendar-absolute-gui-edit-dark.png">

### calendar-absolute-gui-edit-glass.png
<img src="apps/calendar/calendar-absolute-gui-edit-glass.png" width="720" alt="calendar-absolute-gui-edit-glass.png">

### calendar-absolute-gui-edit-light.png
<img src="apps/calendar/calendar-absolute-gui-edit-light.png" width="720" alt="calendar-absolute-gui-edit-light.png">

### calendar-absolute-reminder-dark.png
<img src="apps/calendar/calendar-absolute-reminder-dark.png" width="720" alt="calendar-absolute-reminder-dark.png">

### calendar-absolute-reminder-glass.png
<img src="apps/calendar/calendar-absolute-reminder-glass.png" width="720" alt="calendar-absolute-reminder-glass.png">

### calendar-absolute-reminder-light.png
<img src="apps/calendar/calendar-absolute-reminder-light.png" width="720" alt="calendar-absolute-reminder-light.png">

### calendar-caldav-incremental-dark.png
<img src="apps/calendar/calendar-caldav-incremental-dark.png" width="720" alt="calendar-caldav-incremental-dark.png">

### calendar-caldav-incremental-glass.png
<img src="apps/calendar/calendar-caldav-incremental-glass.png" width="720" alt="calendar-caldav-incremental-glass.png">

### calendar-caldav-incremental-light.png
<img src="apps/calendar/calendar-caldav-incremental-light.png" width="720" alt="calendar-caldav-incremental-light.png">

### calendar-dark.png
<img src="apps/calendar/calendar-dark.png" width="720" alt="calendar-dark.png">

### calendar-glass.png
<img src="apps/calendar/calendar-glass.png" width="720" alt="calendar-glass.png">

### calendar-light.png
<img src="apps/calendar/calendar-light.png" width="720" alt="calendar-light.png">

### calendar-valarm-repeat-dark.png
<img src="apps/calendar/calendar-valarm-repeat-dark.png" width="720" alt="calendar-valarm-repeat-dark.png">

### calendar-valarm-repeat-edit-dark.png
<img src="apps/calendar/calendar-valarm-repeat-edit-dark.png" width="720" alt="calendar-valarm-repeat-edit-dark.png">

### calendar-valarm-repeat-edit-glass.png
<img src="apps/calendar/calendar-valarm-repeat-edit-glass.png" width="720" alt="calendar-valarm-repeat-edit-glass.png">

### calendar-valarm-repeat-edit-light.png
<img src="apps/calendar/calendar-valarm-repeat-edit-light.png" width="720" alt="calendar-valarm-repeat-edit-light.png">

### calendar-valarm-repeat-glass.png
<img src="apps/calendar/calendar-valarm-repeat-glass.png" width="720" alt="calendar-valarm-repeat-glass.png">

### calendar-valarm-repeat-light.png
<img src="apps/calendar/calendar-valarm-repeat-light.png" width="720" alt="calendar-valarm-repeat-light.png">

### depth-calendar-dark.png
<img src="apps/calendar/depth-calendar-dark.png" width="720" alt="depth-calendar-dark.png">

### depth-calendar-glass.png
<img src="apps/calendar/depth-calendar-glass.png" width="720" alt="depth-calendar-glass.png">

### depth-calendar-light.png
<img src="apps/calendar/depth-calendar-light.png" width="720" alt="depth-calendar-light.png">

### finish-calendar-agenda-glass.png
<img src="apps/calendar/finish-calendar-agenda-glass.png" width="720" alt="finish-calendar-agenda-glass.png">

### finish-calendar-caldav-dark.png
<img src="apps/calendar/finish-calendar-caldav-dark.png" width="720" alt="finish-calendar-caldav-dark.png">

### finish-calendar-caldav-glass.png
<img src="apps/calendar/finish-calendar-caldav-glass.png" width="720" alt="finish-calendar-caldav-glass.png">

### finish-calendar-caldav-light.png
<img src="apps/calendar/finish-calendar-caldav-light.png" width="720" alt="finish-calendar-caldav-light.png">

### finish-calendar-detail-dark.png
<img src="apps/calendar/finish-calendar-detail-dark.png" width="720" alt="finish-calendar-detail-dark.png">

### finish-calendar-detail-glass.png
<img src="apps/calendar/finish-calendar-detail-glass.png" width="720" alt="finish-calendar-detail-glass.png">

### finish-calendar-detail-light.png
<img src="apps/calendar/finish-calendar-detail-light.png" width="720" alt="finish-calendar-detail-light.png">

### finish-calendar-edit-dark.png
<img src="apps/calendar/finish-calendar-edit-dark.png" width="720" alt="finish-calendar-edit-dark.png">

### finish-calendar-reminder-light.png
<img src="apps/calendar/finish-calendar-reminder-light.png" width="720" alt="finish-calendar-reminder-light.png">

### finish-calendar-week-dark.png
<img src="apps/calendar/finish-calendar-week-dark.png" width="720" alt="finish-calendar-week-dark.png">

### finish-calendar-week-glass.png
<img src="apps/calendar/finish-calendar-week-glass.png" width="720" alt="finish-calendar-week-glass.png">

### finish-calendar-week-light.png
<img src="apps/calendar/finish-calendar-week-light.png" width="720" alt="finish-calendar-week-light.png">

### morning6-calendar-dark.png
<img src="apps/calendar/morning6-calendar-dark.png" width="720" alt="morning6-calendar-dark.png">

### morning6-calendar-glass.png
<img src="apps/calendar/morning6-calendar-glass.png" width="720" alt="morning6-calendar-glass.png">

### morning6-calendar-light.png
<img src="apps/calendar/morning6-calendar-light.png" width="720" alt="morning6-calendar-light.png">

### overnight4-calendar-dark.png
<img src="apps/calendar/overnight4-calendar-dark.png" width="720" alt="overnight4-calendar-dark.png">

### overnight4-calendar-glass.png
<img src="apps/calendar/overnight4-calendar-glass.png" width="720" alt="overnight4-calendar-glass.png">

### overnight4-calendar-light.png
<img src="apps/calendar/overnight4-calendar-light.png" width="720" alt="overnight4-calendar-light.png">

## apps/clipboard

Crabby Clipboard history. Suite polish round 2: `clipboard-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh clipboard`. Keyboard-focus shots regenerate with `CRABBY_CLIPBOARD_RENDER_STATE=a11y-focus crabby-clipboard --demo --theme <theme> --render <out>`.

### clipboard-a11y-focus-dark.png
<img src="apps/clipboard/clipboard-a11y-focus-dark.png" width="720" alt="clipboard-a11y-focus-dark.png">

### clipboard-a11y-focus-glass.png
<img src="apps/clipboard/clipboard-a11y-focus-glass.png" width="720" alt="clipboard-a11y-focus-glass.png">

### clipboard-a11y-focus-light.png
<img src="apps/clipboard/clipboard-a11y-focus-light.png" width="720" alt="clipboard-a11y-focus-light.png">

### clipboard-dark.png
<img src="apps/clipboard/clipboard-dark.png" width="720" alt="clipboard-dark.png">

### clipboard-glass.png
<img src="apps/clipboard/clipboard-glass.png" width="720" alt="clipboard-glass.png">

### clipboard-insights-dark.png
<img src="apps/clipboard/clipboard-insights-dark.png" width="720" alt="clipboard-insights-dark.png">

### clipboard-insights-glass.png
<img src="apps/clipboard/clipboard-insights-glass.png" width="720" alt="clipboard-insights-glass.png">

### clipboard-insights-light.png
<img src="apps/clipboard/clipboard-insights-light.png" width="720" alt="clipboard-insights-light.png">

### clipboard-light.png
<img src="apps/clipboard/clipboard-light.png" width="720" alt="clipboard-light.png">

### clipboard-pinned-dark.png
<img src="apps/clipboard/clipboard-pinned-dark.png" width="720" alt="clipboard-pinned-dark.png">

### clipboard-pinned-glass.png
<img src="apps/clipboard/clipboard-pinned-glass.png" width="720" alt="clipboard-pinned-glass.png">

### clipboard-pinned-light.png
<img src="apps/clipboard/clipboard-pinned-light.png" width="720" alt="clipboard-pinned-light.png">

### clipboard-revealed-dark.png
<img src="apps/clipboard/clipboard-revealed-dark.png" width="720" alt="clipboard-revealed-dark.png">

### clipboard-revealed-glass.png
<img src="apps/clipboard/clipboard-revealed-glass.png" width="720" alt="clipboard-revealed-glass.png">

### clipboard-revealed-light.png
<img src="apps/clipboard/clipboard-revealed-light.png" width="720" alt="clipboard-revealed-light.png">

### clipboard-search-dark.png
<img src="apps/clipboard/clipboard-search-dark.png" width="720" alt="clipboard-search-dark.png">

### clipboard-search-glass.png
<img src="apps/clipboard/clipboard-search-glass.png" width="720" alt="clipboard-search-glass.png">

### clipboard-search-light.png
<img src="apps/clipboard/clipboard-search-light.png" width="720" alt="clipboard-search-light.png">

### clipboard-sensitive-dark.png
<img src="apps/clipboard/clipboard-sensitive-dark.png" width="720" alt="clipboard-sensitive-dark.png">

### clipboard-sensitive-glass.png
<img src="apps/clipboard/clipboard-sensitive-glass.png" width="720" alt="clipboard-sensitive-glass.png">

### clipboard-sensitive-light.png
<img src="apps/clipboard/clipboard-sensitive-light.png" width="720" alt="clipboard-sensitive-light.png">

### clipboard-transform-dark.png
<img src="apps/clipboard/clipboard-transform-dark.png" width="720" alt="clipboard-transform-dark.png">

### clipboard-transform-glass.png
<img src="apps/clipboard/clipboard-transform-glass.png" width="720" alt="clipboard-transform-glass.png">

### clipboard-transform-light.png
<img src="apps/clipboard/clipboard-transform-light.png" width="720" alt="clipboard-transform-light.png">

### clipboard-transform-preview-dark.png
<img src="apps/clipboard/clipboard-transform-preview-dark.png" width="720" alt="clipboard-transform-preview-dark.png">

### clipboard-transform-preview-glass.png
<img src="apps/clipboard/clipboard-transform-preview-glass.png" width="720" alt="clipboard-transform-preview-glass.png">

### clipboard-transform-preview-light.png
<img src="apps/clipboard/clipboard-transform-preview-light.png" width="720" alt="clipboard-transform-preview-light.png">

### clipboard-watch-dark.png
<img src="apps/clipboard/clipboard-watch-dark.png" width="720" alt="clipboard-watch-dark.png">

### clipboard-watch-glass.png
<img src="apps/clipboard/clipboard-watch-glass.png" width="720" alt="clipboard-watch-glass.png">

### clipboard-watch-light.png
<img src="apps/clipboard/clipboard-watch-light.png" width="720" alt="clipboard-watch-light.png">

### overnight4-clipboard-dark.png
<img src="apps/clipboard/overnight4-clipboard-dark.png" width="720" alt="overnight4-clipboard-dark.png">

### overnight4-clipboard-glass.png
<img src="apps/clipboard/overnight4-clipboard-glass.png" width="720" alt="overnight4-clipboard-glass.png">

### overnight4-clipboard-light.png
<img src="apps/clipboard/overnight4-clipboard-light.png" width="720" alt="overnight4-clipboard-light.png">

### overnight4-shell-clipboard-dark.png
<img src="apps/clipboard/overnight4-shell-clipboard-dark.png" width="720" alt="overnight4-shell-clipboard-dark.png">

### overnight4-shell-clipboard-glass.png
<img src="apps/clipboard/overnight4-shell-clipboard-glass.png" width="720" alt="overnight4-shell-clipboard-glass.png">

### overnight4-shell-clipboard-light.png
<img src="apps/clipboard/overnight4-shell-clipboard-light.png" width="720" alt="overnight4-shell-clipboard-light.png">

## apps/clock

Crabby Clock. Suite polish round 2: `clock-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh clock`. Keyboard-focus shots regenerate with `CRABBY_CLOCK_RENDER_STATE=a11y-focus crabby-clock --demo --theme <theme> --render <out>`.

### clock-a11y-focus-dark.png
<img src="apps/clock/clock-a11y-focus-dark.png" width="720" alt="clock-a11y-focus-dark.png">

### clock-a11y-focus-glass.png
<img src="apps/clock/clock-a11y-focus-glass.png" width="720" alt="clock-a11y-focus-glass.png">

### clock-a11y-focus-light.png
<img src="apps/clock/clock-a11y-focus-light.png" width="720" alt="clock-a11y-focus-light.png">

### clock-alarms-dark.png
<img src="apps/clock/clock-alarms-dark.png" width="720" alt="clock-alarms-dark.png">

### clock-alarms-glass.png
<img src="apps/clock/clock-alarms-glass.png" width="720" alt="clock-alarms-glass.png">

### clock-alarms-light.png
<img src="apps/clock/clock-alarms-light.png" width="720" alt="clock-alarms-light.png">

### clock-city-detail-dark.png
<img src="apps/clock/clock-city-detail-dark.png" width="720" alt="clock-city-detail-dark.png">

### clock-city-detail-glass.png
<img src="apps/clock/clock-city-detail-glass.png" width="720" alt="clock-city-detail-glass.png">

### clock-city-detail-light.png
<img src="apps/clock/clock-city-detail-light.png" width="720" alt="clock-city-detail-light.png">

### clock-city-search-dark.png
<img src="apps/clock/clock-city-search-dark.png" width="720" alt="clock-city-search-dark.png">

### clock-city-search-glass.png
<img src="apps/clock/clock-city-search-glass.png" width="720" alt="clock-city-search-glass.png">

### clock-city-search-light.png
<img src="apps/clock/clock-city-search-light.png" width="720" alt="clock-city-search-light.png">

### clock-dark.png
<img src="apps/clock/clock-dark.png" width="720" alt="clock-dark.png">

### clock-focus-dark.png
<img src="apps/clock/clock-focus-dark.png" width="720" alt="clock-focus-dark.png">

### clock-focus-finished-dark.png
<img src="apps/clock/clock-focus-finished-dark.png" width="720" alt="clock-focus-finished-dark.png">

### clock-focus-finished-glass.png
<img src="apps/clock/clock-focus-finished-glass.png" width="720" alt="clock-focus-finished-glass.png">

### clock-focus-finished-light.png
<img src="apps/clock/clock-focus-finished-light.png" width="720" alt="clock-focus-finished-light.png">

### clock-focus-glass.png
<img src="apps/clock/clock-focus-glass.png" width="720" alt="clock-focus-glass.png">

### clock-focus-light.png
<img src="apps/clock/clock-focus-light.png" width="720" alt="clock-focus-light.png">

### clock-glass.png
<img src="apps/clock/clock-glass.png" width="720" alt="clock-glass.png">

### clock-light.png
<img src="apps/clock/clock-light.png" width="720" alt="clock-light.png">

### clock-ringing-dark.png
<img src="apps/clock/clock-ringing-dark.png" width="720" alt="clock-ringing-dark.png">

### clock-ringing-glass.png
<img src="apps/clock/clock-ringing-glass.png" width="720" alt="clock-ringing-glass.png">

### clock-ringing-light.png
<img src="apps/clock/clock-ringing-light.png" width="720" alt="clock-ringing-light.png">

### clock-stopwatch-dark.png
<img src="apps/clock/clock-stopwatch-dark.png" width="720" alt="clock-stopwatch-dark.png">

### clock-stopwatch-glass.png
<img src="apps/clock/clock-stopwatch-glass.png" width="720" alt="clock-stopwatch-glass.png">

### clock-stopwatch-light.png
<img src="apps/clock/clock-stopwatch-light.png" width="720" alt="clock-stopwatch-light.png">

### clock-timer-dark.png
<img src="apps/clock/clock-timer-dark.png" width="720" alt="clock-timer-dark.png">

### clock-timer-finished-dark.png
<img src="apps/clock/clock-timer-finished-dark.png" width="720" alt="clock-timer-finished-dark.png">

### clock-timer-finished-glass.png
<img src="apps/clock/clock-timer-finished-glass.png" width="720" alt="clock-timer-finished-glass.png">

### clock-timer-finished-light.png
<img src="apps/clock/clock-timer-finished-light.png" width="720" alt="clock-timer-finished-light.png">

### clock-timer-glass.png
<img src="apps/clock/clock-timer-glass.png" width="720" alt="clock-timer-glass.png">

### clock-timer-light.png
<img src="apps/clock/clock-timer-light.png" width="720" alt="clock-timer-light.png">

### clock-world-sorted-dark.png
<img src="apps/clock/clock-world-sorted-dark.png" width="720" alt="clock-world-sorted-dark.png">

### clock-world-sorted-glass.png
<img src="apps/clock/clock-world-sorted-glass.png" width="720" alt="clock-world-sorted-glass.png">

### clock-world-sorted-light.png
<img src="apps/clock/clock-world-sorted-light.png" width="720" alt="clock-world-sorted-light.png">

## apps/devmgr

Crabby Device Manager. Suite polish round 2: `devmgr-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh devmgr`.

### devmgr-dark.png
<img src="apps/devmgr/devmgr-dark.png" width="720" alt="devmgr-dark.png">

### devmgr-glass.png
<img src="apps/devmgr/devmgr-glass.png" width="720" alt="devmgr-glass.png">

### devmgr-light.png
<img src="apps/devmgr/devmgr-light.png" width="720" alt="devmgr-light.png">

### morning6-devmgr-dark.png
<img src="apps/devmgr/morning6-devmgr-dark.png" width="720" alt="morning6-devmgr-dark.png">

### morning6-devmgr-glass.png
<img src="apps/devmgr/morning6-devmgr-glass.png" width="720" alt="morning6-devmgr-glass.png">

### morning6-devmgr-light.png
<img src="apps/devmgr/morning6-devmgr-light.png" width="720" alt="morning6-devmgr-light.png">

### overnight4-devmgr-diagnosis-dark.png
<img src="apps/devmgr/overnight4-devmgr-diagnosis-dark.png" width="720" alt="overnight4-devmgr-diagnosis-dark.png">

### overnight4-devmgr-diagnosis-glass.png
<img src="apps/devmgr/overnight4-devmgr-diagnosis-glass.png" width="720" alt="overnight4-devmgr-diagnosis-glass.png">

### overnight4-devmgr-diagnosis-light.png
<img src="apps/devmgr/overnight4-devmgr-diagnosis-light.png" width="720" alt="overnight4-devmgr-diagnosis-light.png">

## apps/diskmgr

Crabby Disk Management. Suite polish round 2: `diskmgr-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh diskmgr`.

### diskmgr-dark.png
<img src="apps/diskmgr/diskmgr-dark.png" width="720" alt="diskmgr-dark.png">

### diskmgr-glass.png
<img src="apps/diskmgr/diskmgr-glass.png" width="720" alt="diskmgr-glass.png">

### diskmgr-light.png
<img src="apps/diskmgr/diskmgr-light.png" width="720" alt="diskmgr-light.png">

### morning5-diskmgr-dark.png
<img src="apps/diskmgr/morning5-diskmgr-dark.png" width="720" alt="morning5-diskmgr-dark.png">

### morning5-diskmgr-glass.png
<img src="apps/diskmgr/morning5-diskmgr-glass.png" width="720" alt="morning5-diskmgr-glass.png">

### morning5-diskmgr-light.png
<img src="apps/diskmgr/morning5-diskmgr-light.png" width="720" alt="morning5-diskmgr-light.png">

## apps/eventviewer

Crabby Event Viewer. Suite polish round 2: `eventviewer-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh eventviewer`.

### eventviewer-dark.png
<img src="apps/eventviewer/eventviewer-dark.png" width="720" alt="eventviewer-dark.png">

### eventviewer-glass.png
<img src="apps/eventviewer/eventviewer-glass.png" width="720" alt="eventviewer-glass.png">

### eventviewer-light.png
<img src="apps/eventviewer/eventviewer-light.png" width="720" alt="eventviewer-light.png">

### morning5-eventviewer-dark.png
<img src="apps/eventviewer/morning5-eventviewer-dark.png" width="720" alt="morning5-eventviewer-dark.png">

### morning5-eventviewer-glass.png
<img src="apps/eventviewer/morning5-eventviewer-glass.png" width="720" alt="morning5-eventviewer-glass.png">

### morning5-eventviewer-light.png
<img src="apps/eventviewer/morning5-eventviewer-light.png" width="720" alt="morning5-eventviewer-light.png">

## apps/firewall

Crabby Firewall. Suite polish round 2: `firewall-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh firewall`.

### firewall-dark.png
<img src="apps/firewall/firewall-dark.png" width="720" alt="firewall-dark.png">

### firewall-glass.png
<img src="apps/firewall/firewall-glass.png" width="720" alt="firewall-glass.png">

### firewall-light.png
<img src="apps/firewall/firewall-light.png" width="720" alt="firewall-light.png">

### morning5-firewall-dark.png
<img src="apps/firewall/morning5-firewall-dark.png" width="720" alt="morning5-firewall-dark.png">

### morning5-firewall-glass.png
<img src="apps/firewall/morning5-firewall-glass.png" width="720" alt="morning5-firewall-glass.png">

### morning5-firewall-light.png
<img src="apps/firewall/morning5-firewall-light.png" width="720" alt="morning5-firewall-light.png">

## apps/image-viewer

Crabby Image Viewer and EXIF. Suite polish round 2: `image-viewer-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh image-viewer`.

### crabby-image-viewer-exif.png
<img src="apps/image-viewer/crabby-image-viewer-exif.png" width="720" alt="crabby-image-viewer-exif.png">

### crabby-image-viewer-gallery.png
<img src="apps/image-viewer/crabby-image-viewer-gallery.png" width="720" alt="crabby-image-viewer-gallery.png">

### crabby-image-viewer.png
<img src="apps/image-viewer/crabby-image-viewer.png" width="720" alt="crabby-image-viewer.png">

### image-viewer-dark.png
<img src="apps/image-viewer/image-viewer-dark.png" width="720" alt="image-viewer-dark.png">

### image-viewer-glass.png
<img src="apps/image-viewer/image-viewer-glass.png" width="720" alt="image-viewer-glass.png">

### image-viewer-light.png
<img src="apps/image-viewer/image-viewer-light.png" width="720" alt="image-viewer-light.png">

### morning6-image-viewer-dark.png
<img src="apps/image-viewer/morning6-image-viewer-dark.png" width="720" alt="morning6-image-viewer-dark.png">

### morning6-image-viewer-glass.png
<img src="apps/image-viewer/morning6-image-viewer-glass.png" width="720" alt="morning6-image-viewer-glass.png">

### morning6-image-viewer-light.png
<img src="apps/image-viewer/morning6-image-viewer-light.png" width="720" alt="morning6-image-viewer-light.png">

### viewer-anim-dark.png
<img src="apps/image-viewer/viewer-anim-dark.png" width="720" alt="viewer-anim-dark.png">

### viewer-anim-glass.png
<img src="apps/image-viewer/viewer-anim-glass.png" width="720" alt="viewer-anim-glass.png">

### viewer-anim-light.png
<img src="apps/image-viewer/viewer-anim-light.png" width="720" alt="viewer-anim-light.png">

### viewer-edit-filter-dark.png
<img src="apps/image-viewer/viewer-edit-filter-dark.png" width="720" alt="viewer-edit-filter-dark.png">

### viewer-edit-filter-glass.png
<img src="apps/image-viewer/viewer-edit-filter-glass.png" width="720" alt="viewer-edit-filter-glass.png">

### viewer-edit-filter-light.png
<img src="apps/image-viewer/viewer-edit-filter-light.png" width="720" alt="viewer-edit-filter-light.png">

### viewer-edit-jpeg-dark.png
<img src="apps/image-viewer/viewer-edit-jpeg-dark.png" width="720" alt="viewer-edit-jpeg-dark.png">

### viewer-edit-jpeg-glass.png
<img src="apps/image-viewer/viewer-edit-jpeg-glass.png" width="720" alt="viewer-edit-jpeg-glass.png">

### viewer-edit-jpeg-light.png
<img src="apps/image-viewer/viewer-edit-jpeg-light.png" width="720" alt="viewer-edit-jpeg-light.png">

### viewer-exif-dark.png
<img src="apps/image-viewer/viewer-exif-dark.png" width="720" alt="viewer-exif-dark.png">

### viewer-exif-glass.png
<img src="apps/image-viewer/viewer-exif-glass.png" width="720" alt="viewer-exif-glass.png">

### viewer-exif-light.png
<img src="apps/image-viewer/viewer-exif-light.png" width="720" alt="viewer-exif-light.png">

### viewer-library-dark.png
<img src="apps/image-viewer/viewer-library-dark.png" width="720" alt="viewer-library-dark.png">

### viewer-library-glass.png
<img src="apps/image-viewer/viewer-library-glass.png" width="720" alt="viewer-library-glass.png">

### viewer-library-light.png
<img src="apps/image-viewer/viewer-library-light.png" width="720" alt="viewer-library-light.png">

## apps/installer

Crabby Installer prototype welcome step (Calamares-style, dry-run only, demo data; Light/Dark/Glass).

### installer-dark.png
<img src="apps/installer/installer-dark.png" width="720" alt="installer-dark.png">

### installer-glass.png
<img src="apps/installer/installer-glass.png" width="720" alt="installer-glass.png">

### installer-keyboard-dark.png
<img src="apps/installer/installer-keyboard-dark.png" width="720" alt="installer-keyboard-dark.png">

### installer-keyboard-glass.png
<img src="apps/installer/installer-keyboard-glass.png" width="720" alt="installer-keyboard-glass.png">

### installer-keyboard-light.png
<img src="apps/installer/installer-keyboard-light.png" width="720" alt="installer-keyboard-light.png">

### installer-light.png
<img src="apps/installer/installer-light.png" width="720" alt="installer-light.png">

### installer-location-dark.png
<img src="apps/installer/installer-location-dark.png" width="720" alt="installer-location-dark.png">

### installer-location-glass.png
<img src="apps/installer/installer-location-glass.png" width="720" alt="installer-location-glass.png">

### installer-location-light.png
<img src="apps/installer/installer-location-light.png" width="720" alt="installer-location-light.png">

### installer-summary-dark.png
<img src="apps/installer/installer-summary-dark.png" width="720" alt="installer-summary-dark.png">

### installer-summary-glass.png
<img src="apps/installer/installer-summary-glass.png" width="720" alt="installer-summary-glass.png">

### installer-summary-light.png
<img src="apps/installer/installer-summary-light.png" width="720" alt="installer-summary-light.png">

### morning6-installer-manifest-dark.png
<img src="apps/installer/morning6-installer-manifest-dark.png" width="720" alt="morning6-installer-manifest-dark.png">

### morning6-installer-manifest-glass.png
<img src="apps/installer/morning6-installer-manifest-glass.png" width="720" alt="morning6-installer-manifest-glass.png">

### morning6-installer-manifest-light.png
<img src="apps/installer/morning6-installer-manifest-light.png" width="720" alt="morning6-installer-manifest-light.png">

## apps/launcher

Crabby Launcher. Suite polish round 2: `launcher-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh launcher`.

### launcher-dark.png
<img src="apps/launcher/launcher-dark.png" width="720" alt="launcher-dark.png">

### launcher-glass.png
<img src="apps/launcher/launcher-glass.png" width="720" alt="launcher-glass.png">

### launcher-light.png
<img src="apps/launcher/launcher-light.png" width="720" alt="launcher-light.png">

## apps/lock

Crabby Lock screen. Suite polish round 2: `lock-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh lock`.

### lock-dark.png
<img src="apps/lock/lock-dark.png" width="720" alt="lock-dark.png">

### lock-glass.png
<img src="apps/lock/lock-glass.png" width="720" alt="lock-glass.png">

### lock-light.png
<img src="apps/lock/lock-light.png" width="720" alt="lock-light.png">

## apps/login

Crabby Login greeter. Suite polish round 2: `login-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh login`.

### login-dark.png
<img src="apps/login/login-dark.png" width="720" alt="login-dark.png">

### login-glass.png
<img src="apps/login/login-glass.png" width="720" alt="login-glass.png">

### login-light.png
<img src="apps/login/login-light.png" width="720" alt="login-light.png">

## apps/mail

Crabby Mail inbox, compose and account setup. Suite polish round 2: `mail-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh mail`.

### finish-mail-compose-dark.png
<img src="apps/mail/finish-mail-compose-dark.png" width="720" alt="finish-mail-compose-dark.png">

### finish-mail-compose-glass.png
<img src="apps/mail/finish-mail-compose-glass.png" width="720" alt="finish-mail-compose-glass.png">

### finish-mail-compose-light.png
<img src="apps/mail/finish-mail-compose-light.png" width="720" alt="finish-mail-compose-light.png">

### finish-mail-inbox-dark.png
<img src="apps/mail/finish-mail-inbox-dark.png" width="720" alt="finish-mail-inbox-dark.png">

### finish-mail-inbox-glass.png
<img src="apps/mail/finish-mail-inbox-glass.png" width="720" alt="finish-mail-inbox-glass.png">

### finish-mail-inbox-light.png
<img src="apps/mail/finish-mail-inbox-light.png" width="720" alt="finish-mail-inbox-light.png">

### finish-mail-smart-dark.png
<img src="apps/mail/finish-mail-smart-dark.png" width="720" alt="finish-mail-smart-dark.png">

### finish-mail-smart-glass.png
<img src="apps/mail/finish-mail-smart-glass.png" width="720" alt="finish-mail-smart-glass.png">

### finish-mail-smart-light.png
<img src="apps/mail/finish-mail-smart-light.png" width="720" alt="finish-mail-smart-light.png">

### mail-account-dark.png
<img src="apps/mail/mail-account-dark.png" width="720" alt="mail-account-dark.png">

### mail-account-glass.png
<img src="apps/mail/mail-account-glass.png" width="720" alt="mail-account-glass.png">

### mail-account-light.png
<img src="apps/mail/mail-account-light.png" width="720" alt="mail-account-light.png">

### mail-attachment-refetch-dark.png
<img src="apps/mail/mail-attachment-refetch-dark.png" width="720" alt="mail-attachment-refetch-dark.png">

### mail-attachment-refetch-glass.png
<img src="apps/mail/mail-attachment-refetch-glass.png" width="720" alt="mail-attachment-refetch-glass.png">

### mail-attachment-refetch-light.png
<img src="apps/mail/mail-attachment-refetch-light.png" width="720" alt="mail-attachment-refetch-light.png">

### mail-dark.png
<img src="apps/mail/mail-dark.png" width="720" alt="mail-dark.png">

### mail-glass-compose.png
<img src="apps/mail/mail-glass-compose.png" width="720" alt="mail-glass-compose.png">

### mail-glass.png
<img src="apps/mail/mail-glass.png" width="720" alt="mail-glass.png">

### mail-inbox-dark.png
<img src="apps/mail/mail-inbox-dark.png" width="720" alt="mail-inbox-dark.png">

### mail-inbox-glass.png
<img src="apps/mail/mail-inbox-glass.png" width="720" alt="mail-inbox-glass.png">

### mail-inbox-light.png
<img src="apps/mail/mail-inbox-light.png" width="720" alt="mail-inbox-light.png">

### mail-light.png
<img src="apps/mail/mail-light.png" width="720" alt="mail-light.png">

### overnight4-smart-dark.png
<img src="apps/mail/overnight4-smart-dark.png" width="720" alt="overnight4-smart-dark.png">

### overnight4-smart-glass.png
<img src="apps/mail/overnight4-smart-glass.png" width="720" alt="overnight4-smart-glass.png">

### overnight4-smart-light.png
<img src="apps/mail/overnight4-smart-light.png" width="720" alt="overnight4-smart-light.png">

### suite-backends-account-dark.png
<img src="apps/mail/suite-backends-account-dark.png" width="720" alt="suite-backends-account-dark.png">

### suite-backends-account-glass.png
<img src="apps/mail/suite-backends-account-glass.png" width="720" alt="suite-backends-account-glass.png">

### suite-backends-account-light.png
<img src="apps/mail/suite-backends-account-light.png" width="720" alt="suite-backends-account-light.png">

## apps/media

Crabby Media player. Suite polish round 2: `media-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh media`.

### demo.png
<img src="apps/media/demo.png" width="720" alt="demo.png">

### media-aac-huffman-dark.png
<img src="apps/media/media-aac-huffman-dark.png" width="720" alt="media-aac-huffman-dark.png">

### media-aac-huffman-glass.png
<img src="apps/media/media-aac-huffman-glass.png" width="720" alt="media-aac-huffman-glass.png">

### media-aac-huffman-light.png
<img src="apps/media/media-aac-huffman-light.png" width="720" alt="media-aac-huffman-light.png">

### media-aac-synth-dark.png
<img src="apps/media/media-aac-synth-dark.png" width="720" alt="media-aac-synth-dark.png">

### media-aac-synth-glass.png
<img src="apps/media/media-aac-synth-glass.png" width="720" alt="media-aac-synth-glass.png">

### media-aac-synth-light.png
<img src="apps/media/media-aac-synth-light.png" width="720" alt="media-aac-synth-light.png">

### media-dark.png
<img src="apps/media/media-dark.png" width="720" alt="media-dark.png">

### media-glass.png
<img src="apps/media/media-glass.png" width="720" alt="media-glass.png">

### media-light.png
<img src="apps/media/media-light.png" width="720" alt="media-light.png">

### media-matroska-dark.png
<img src="apps/media/media-matroska-dark.png" width="720" alt="media-matroska-dark.png">

### media-matroska-glass.png
<img src="apps/media/media-matroska-glass.png" width="720" alt="media-matroska-glass.png">

### media-matroska-light.png
<img src="apps/media/media-matroska-light.png" width="720" alt="media-matroska-light.png">

### media-mkv-subtitles-dark.png
<img src="apps/media/media-mkv-subtitles-dark.png" width="720" alt="media-mkv-subtitles-dark.png">

### media-mkv-subtitles-glass.png
<img src="apps/media/media-mkv-subtitles-glass.png" width="720" alt="media-mkv-subtitles-glass.png">

### media-mkv-subtitles-light.png
<img src="apps/media/media-mkv-subtitles-light.png" width="720" alt="media-mkv-subtitles-light.png">

### media-mp4-dark.png
<img src="apps/media/media-mp4-dark.png" width="720" alt="media-mp4-dark.png">

### media-mp4-glass.png
<img src="apps/media/media-mp4-glass.png" width="720" alt="media-mp4-glass.png">

### media-mp4-light.png
<img src="apps/media/media-mp4-light.png" width="720" alt="media-mp4-light.png">

### media-playlists-dark.png
<img src="apps/media/media-playlists-dark.png" width="720" alt="media-playlists-dark.png">

### media-playlists-glass.png
<img src="apps/media/media-playlists-glass.png" width="720" alt="media-playlists-glass.png">

### media-playlists-light.png
<img src="apps/media/media-playlists-light.png" width="720" alt="media-playlists-light.png">

### music-smart-dark.png
<img src="apps/media/music-smart-dark.png" width="720" alt="music-smart-dark.png">

### music-smart-glass.png
<img src="apps/media/music-smart-glass.png" width="720" alt="music-smart-glass.png">

### music-smart-light.png
<img src="apps/media/music-smart-light.png" width="720" alt="music-smart-light.png">

### photos-albums-dark.png
<img src="apps/media/photos-albums-dark.png" width="720" alt="photos-albums-dark.png">

### photos-albums-glass.png
<img src="apps/media/photos-albums-glass.png" width="720" alt="photos-albums-glass.png">

### photos-albums-light.png
<img src="apps/media/photos-albums-light.png" width="720" alt="photos-albums-light.png">

### photos-edit-dark.png
<img src="apps/media/photos-edit-dark.png" width="720" alt="photos-edit-dark.png">

### photos-edit-glass.png
<img src="apps/media/photos-edit-glass.png" width="720" alt="photos-edit-glass.png">

### photos-edit-light.png
<img src="apps/media/photos-edit-light.png" width="720" alt="photos-edit-light.png">

### photos-viewer-glass.png
<img src="apps/media/photos-viewer-glass.png" width="720" alt="photos-viewer-glass.png">

### real.png
<img src="apps/media/real.png" width="720" alt="real.png">

### real2-nowbar.png
<img src="apps/media/real2-nowbar.png" width="720" alt="real2-nowbar.png">

### suite-backends-library-dark.png
<img src="apps/media/suite-backends-library-dark.png" width="720" alt="suite-backends-library-dark.png">

### suite-backends-library-glass.png
<img src="apps/media/suite-backends-library-glass.png" width="720" alt="suite-backends-library-glass.png">

### suite-backends-library-light.png
<img src="apps/media/suite-backends-library-light.png" width="720" alt="suite-backends-library-light.png">

### video-dark.png
<img src="apps/media/video-dark.png" width="720" alt="video-dark.png">

### video-glass.png
<img src="apps/media/video-glass.png" width="720" alt="video-glass.png">

### video-light.png
<img src="apps/media/video-light.png" width="720" alt="video-light.png">

## apps/notes

Crabby Notes. Suite polish round 2: `notes-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh notes`.

### depth-notes-dark.png
<img src="apps/notes/depth-notes-dark.png" width="720" alt="depth-notes-dark.png">

### depth-notes-glass.png
<img src="apps/notes/depth-notes-glass.png" width="720" alt="depth-notes-glass.png">

### depth-notes-light.png
<img src="apps/notes/depth-notes-light.png" width="720" alt="depth-notes-light.png">

### notes-a11y-focus-dark.png
<img src="apps/notes/notes-a11y-focus-dark.png" width="720" alt="notes-a11y-focus-dark.png">

### notes-a11y-focus-glass.png
<img src="apps/notes/notes-a11y-focus-glass.png" width="720" alt="notes-a11y-focus-glass.png">

### notes-a11y-focus-light.png
<img src="apps/notes/notes-a11y-focus-light.png" width="720" alt="notes-a11y-focus-light.png">

### notes-dark.png
<img src="apps/notes/notes-dark.png" width="720" alt="notes-dark.png">

### notes-edit-dark.png
<img src="apps/notes/notes-edit-dark.png" width="720" alt="notes-edit-dark.png">

### notes-edit-glass.png
<img src="apps/notes/notes-edit-glass.png" width="720" alt="notes-edit-glass.png">

### notes-edit-light.png
<img src="apps/notes/notes-edit-light.png" width="720" alt="notes-edit-light.png">

### notes-glass.png
<img src="apps/notes/notes-glass.png" width="720" alt="notes-glass.png">

### notes-history-dark.png
<img src="apps/notes/notes-history-dark.png" width="720" alt="notes-history-dark.png">

### notes-history-glass.png
<img src="apps/notes/notes-history-glass.png" width="720" alt="notes-history-glass.png">

### notes-history-light.png
<img src="apps/notes/notes-history-light.png" width="720" alt="notes-history-light.png">

### notes-library-dark.png
<img src="apps/notes/notes-library-dark.png" width="720" alt="notes-library-dark.png">

### notes-library-glass.png
<img src="apps/notes/notes-library-glass.png" width="720" alt="notes-library-glass.png">

### notes-library-light.png
<img src="apps/notes/notes-library-light.png" width="720" alt="notes-library-light.png">

### notes-light.png
<img src="apps/notes/notes-light.png" width="720" alt="notes-light.png">

### notes-links-dark.png
<img src="apps/notes/notes-links-dark.png" width="720" alt="notes-links-dark.png">

### notes-links-glass.png
<img src="apps/notes/notes-links-glass.png" width="720" alt="notes-links-glass.png">

### notes-links-light.png
<img src="apps/notes/notes-links-light.png" width="720" alt="notes-links-light.png">

### notes-pinned-dark.png
<img src="apps/notes/notes-pinned-dark.png" width="720" alt="notes-pinned-dark.png">

### notes-pinned-glass.png
<img src="apps/notes/notes-pinned-glass.png" width="720" alt="notes-pinned-glass.png">

### notes-pinned-light.png
<img src="apps/notes/notes-pinned-light.png" width="720" alt="notes-pinned-light.png">
### notes-scale100-dark.png
<img src="apps/notes/notes-scale100-dark.png" width="720" alt="notes-scale100-dark.png">

### notes-scale100-glass.png
<img src="apps/notes/notes-scale100-glass.png" width="720" alt="notes-scale100-glass.png">

### notes-scale100-light.png
<img src="apps/notes/notes-scale100-light.png" width="720" alt="notes-scale100-light.png">

### notes-scale125-dark.png
<img src="apps/notes/notes-scale125-dark.png" width="720" alt="notes-scale125-dark.png">

### notes-scale125-glass.png
<img src="apps/notes/notes-scale125-glass.png" width="720" alt="notes-scale125-glass.png">

### notes-scale125-light.png
<img src="apps/notes/notes-scale125-light.png" width="720" alt="notes-scale125-light.png">

### notes-scale150-dark.png
<img src="apps/notes/notes-scale150-dark.png" width="720" alt="notes-scale150-dark.png">

### notes-scale150-glass.png
<img src="apps/notes/notes-scale150-glass.png" width="720" alt="notes-scale150-glass.png">

### notes-scale150-light.png
<img src="apps/notes/notes-scale150-light.png" width="720" alt="notes-scale150-light.png">

### notes-search-dark.png
<img src="apps/notes/notes-search-dark.png" width="720" alt="notes-search-dark.png">

### notes-search-glass.png
<img src="apps/notes/notes-search-glass.png" width="720" alt="notes-search-glass.png">

### notes-search-light.png
<img src="apps/notes/notes-search-light.png" width="720" alt="notes-search-light.png">

### notes-tag-dark.png
<img src="apps/notes/notes-tag-dark.png" width="720" alt="notes-tag-dark.png">

### notes-tag-glass.png
<img src="apps/notes/notes-tag-glass.png" width="720" alt="notes-tag-glass.png">

### notes-tag-light.png
<img src="apps/notes/notes-tag-light.png" width="720" alt="notes-tag-light.png">

### notes-trash-dark.png
<img src="apps/notes/notes-trash-dark.png" width="720" alt="notes-trash-dark.png">

### notes-trash-glass.png
<img src="apps/notes/notes-trash-glass.png" width="720" alt="notes-trash-glass.png">

### notes-trash-light.png
<img src="apps/notes/notes-trash-light.png" width="720" alt="notes-trash-light.png">

### overnight4-notes-dark.png
<img src="apps/notes/overnight4-notes-dark.png" width="720" alt="overnight4-notes-dark.png">

### overnight4-notes-glass.png
<img src="apps/notes/overnight4-notes-glass.png" width="720" alt="overnight4-notes-glass.png">

### overnight4-notes-light.png
<img src="apps/notes/overnight4-notes-light.png" width="720" alt="overnight4-notes-light.png">

## apps/notifications

Crabby Notifications center. Suite polish round 2: `notifications-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh notifications`.

### notifications-dark.png
<img src="apps/notifications/notifications-dark.png" width="720" alt="notifications-dark.png">

### notifications-glass.png
<img src="apps/notifications/notifications-glass.png" width="720" alt="notifications-glass.png">

### notifications-light.png
<img src="apps/notifications/notifications-light.png" width="720" alt="notifications-light.png">

### overnight4-notifications-dark.png
<img src="apps/notifications/overnight4-notifications-dark.png" width="720" alt="overnight4-notifications-dark.png">

### overnight4-notifications-glass.png
<img src="apps/notifications/overnight4-notifications-glass.png" width="720" alt="overnight4-notifications-glass.png">

### overnight4-notifications-light.png
<img src="apps/notifications/overnight4-notifications-light.png" width="720" alt="overnight4-notifications-light.png">

## apps/office

Apps Office screenshots.

### office-dark.png
<img src="apps/office/office-dark.png" width="720" alt="office-dark.png">

### office-file-ribbon-dark.png
<img src="apps/office/office-file-ribbon-dark.png" width="720" alt="office-file-ribbon-dark.png">

### office-file-ribbon-glass.png
<img src="apps/office/office-file-ribbon-glass.png" width="720" alt="office-file-ribbon-glass.png">

### office-file-ribbon-light.png
<img src="apps/office/office-file-ribbon-light.png" width="720" alt="office-file-ribbon-light.png">

### office-find-dark.png
<img src="apps/office/office-find-dark.png" width="720" alt="office-find-dark.png">

### office-find-glass.png
<img src="apps/office/office-find-glass.png" width="720" alt="office-find-glass.png">

### office-find-light.png
<img src="apps/office/office-find-light.png" width="720" alt="office-find-light.png">

### office-glass.png
<img src="apps/office/office-glass.png" width="720" alt="office-glass.png">

### office-import-sheets-dark.png
<img src="apps/office/office-import-sheets-dark.png" width="720" alt="office-import-sheets-dark.png">

### office-import-sheets-glass.png
<img src="apps/office/office-import-sheets-glass.png" width="720" alt="office-import-sheets-glass.png">

### office-import-sheets-light.png
<img src="apps/office/office-import-sheets-light.png" width="720" alt="office-import-sheets-light.png">

### office-import-slides-dark.png
<img src="apps/office/office-import-slides-dark.png" width="720" alt="office-import-slides-dark.png">

### office-import-slides-glass.png
<img src="apps/office/office-import-slides-glass.png" width="720" alt="office-import-slides-glass.png">

### office-import-slides-light.png
<img src="apps/office/office-import-slides-light.png" width="720" alt="office-import-slides-light.png">

### office-import-writer-dark.png
<img src="apps/office/office-import-writer-dark.png" width="720" alt="office-import-writer-dark.png">

### office-import-writer-glass.png
<img src="apps/office/office-import-writer-glass.png" width="720" alt="office-import-writer-glass.png">

### office-import-writer-light.png
<img src="apps/office/office-import-writer-light.png" width="720" alt="office-import-writer-light.png">

### office-light.png
<img src="apps/office/office-light.png" width="720" alt="office-light.png">

### office-open-error-light.png
<img src="apps/office/office-open-error-light.png" width="720" alt="office-open-error-light.png">

### office-open-prompt-light.png
<img src="apps/office/office-open-prompt-light.png" width="720" alt="office-open-prompt-light.png">

### office-open-writer-dark.png
<img src="apps/office/office-open-writer-dark.png" width="720" alt="office-open-writer-dark.png">

### office-open-writer-glass.png
<img src="apps/office/office-open-writer-glass.png" width="720" alt="office-open-writer-glass.png">

### office-open-writer-light.png
<img src="apps/office/office-open-writer-light.png" width="720" alt="office-open-writer-light.png">

### office-open-writer-odt-light.png
<img src="apps/office/office-open-writer-odt-light.png" width="720" alt="office-open-writer-odt-light.png">

### office-sheet-tabs-dark.png
<img src="apps/office/office-sheet-tabs-dark.png" width="720" alt="office-sheet-tabs-dark.png">

### office-sheet-tabs-glass.png
<img src="apps/office/office-sheet-tabs-glass.png" width="720" alt="office-sheet-tabs-glass.png">

### office-sheet-tabs-light.png
<img src="apps/office/office-sheet-tabs-light.png" width="720" alt="office-sheet-tabs-light.png">

### office-sheets-dark.png
<img src="apps/office/office-sheets-dark.png" width="720" alt="office-sheets-dark.png">

### office-sheets-glass.png
<img src="apps/office/office-sheets-glass.png" width="720" alt="office-sheets-glass.png">

### office-sheets-light.png
<img src="apps/office/office-sheets-light.png" width="720" alt="office-sheets-light.png">

### office-slides-dark.png
<img src="apps/office/office-slides-dark.png" width="720" alt="office-slides-dark.png">

### office-slides-glass.png
<img src="apps/office/office-slides-glass.png" width="720" alt="office-slides-glass.png">

### office-slides-light.png
<img src="apps/office/office-slides-light.png" width="720" alt="office-slides-light.png">

### office-slides-odp-export-dark.png
<img src="apps/office/office-slides-odp-export-dark.png" width="720" alt="office-slides-odp-export-dark.png">

### office-slides-odp-export-glass.png
<img src="apps/office/office-slides-odp-export-glass.png" width="720" alt="office-slides-odp-export-glass.png">

### office-slides-odp-export-light.png
<img src="apps/office/office-slides-odp-export-light.png" width="720" alt="office-slides-odp-export-light.png">

### office-slides-pptx-export-dark.png
<img src="apps/office/office-slides-pptx-export-dark.png" width="720" alt="office-slides-pptx-export-dark.png">

### office-slides-pptx-export-glass.png
<img src="apps/office/office-slides-pptx-export-glass.png" width="720" alt="office-slides-pptx-export-glass.png">

### office-slides-pptx-export-light.png
<img src="apps/office/office-slides-pptx-export-light.png" width="720" alt="office-slides-pptx-export-light.png">

### office-unsaved-dark.png
<img src="apps/office/office-unsaved-dark.png" width="720" alt="office-unsaved-dark.png">

### office-unsaved-glass.png
<img src="apps/office/office-unsaved-glass.png" width="720" alt="office-unsaved-glass.png">

### office-unsaved-light.png
<img src="apps/office/office-unsaved-light.png" width="720" alt="office-unsaved-light.png">

### office-writer-dark.png
<img src="apps/office/office-writer-dark.png" width="720" alt="office-writer-dark.png">

### office-writer-glass.png
<img src="apps/office/office-writer-glass.png" width="720" alt="office-writer-glass.png">

### office-writer-light.png
<img src="apps/office/office-writer-light.png" width="720" alt="office-writer-light.png">

### office-writer-odt-export-dark.png
<img src="apps/office/office-writer-odt-export-dark.png" width="720" alt="office-writer-odt-export-dark.png">

### office-writer-odt-export-glass.png
<img src="apps/office/office-writer-odt-export-glass.png" width="720" alt="office-writer-odt-export-glass.png">

### office-writer-odt-export-light.png
<img src="apps/office/office-writer-odt-export-light.png" width="720" alt="office-writer-odt-export-light.png">

## apps/paint

Crabby Paint. Suite polish round 2: `paint-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh paint`.

### paint-a11y-focus-dark.png
<img src="apps/paint/paint-a11y-focus-dark.png" width="720" alt="paint-a11y-focus-dark.png">

### paint-a11y-focus-glass.png
<img src="apps/paint/paint-a11y-focus-glass.png" width="720" alt="paint-a11y-focus-glass.png">

### paint-a11y-focus-light.png
<img src="apps/paint/paint-a11y-focus-light.png" width="720" alt="paint-a11y-focus-light.png">

### paint-dark.png
<img src="apps/paint/paint-dark.png" width="720" alt="paint-dark.png">

### paint-dynamics-dark.png
<img src="apps/paint/paint-dynamics-dark.png" width="720" alt="paint-dynamics-dark.png">

### paint-dynamics-glass.png
<img src="apps/paint/paint-dynamics-glass.png" width="720" alt="paint-dynamics-glass.png">

### paint-dynamics-light.png
<img src="apps/paint/paint-dynamics-light.png" width="720" alt="paint-dynamics-light.png">

### paint-font-picker-dark.png
<img src="apps/paint/paint-font-picker-dark.png" width="720" alt="paint-font-picker-dark.png">

### paint-font-picker-glass.png
<img src="apps/paint/paint-font-picker-glass.png" width="720" alt="paint-font-picker-glass.png">

### paint-font-picker-light.png
<img src="apps/paint/paint-font-picker-light.png" width="720" alt="paint-font-picker-light.png">

### paint-glass.png
<img src="apps/paint/paint-glass.png" width="720" alt="paint-glass.png">

### paint-gradient-dark.png
<img src="apps/paint/paint-gradient-dark.png" width="720" alt="paint-gradient-dark.png">

### paint-gradient-glass.png
<img src="apps/paint/paint-gradient-glass.png" width="720" alt="paint-gradient-glass.png">

### paint-gradient-light.png
<img src="apps/paint/paint-gradient-light.png" width="720" alt="paint-gradient-light.png">

### paint-light.png
<img src="apps/paint/paint-light.png" width="720" alt="paint-light.png">

### paint-mask-dark.png
<img src="apps/paint/paint-mask-dark.png" width="720" alt="paint-mask-dark.png">

### paint-mask-glass.png
<img src="apps/paint/paint-mask-glass.png" width="720" alt="paint-mask-glass.png">

### paint-mask-light.png
<img src="apps/paint/paint-mask-light.png" width="720" alt="paint-mask-light.png">

### paint-selection-dark.png
<img src="apps/paint/paint-selection-dark.png" width="720" alt="paint-selection-dark.png">

### paint-selection-glass.png
<img src="apps/paint/paint-selection-glass.png" width="720" alt="paint-selection-glass.png">

### paint-selection-light.png
<img src="apps/paint/paint-selection-light.png" width="720" alt="paint-selection-light.png">

### paint-shapes-dark.png
<img src="apps/paint/paint-shapes-dark.png" width="720" alt="paint-shapes-dark.png">

### paint-shapes-glass.png
<img src="apps/paint/paint-shapes-glass.png" width="720" alt="paint-shapes-glass.png">

### paint-shapes-light.png
<img src="apps/paint/paint-shapes-light.png" width="720" alt="paint-shapes-light.png">

### paint-text-edit-dark.png
<img src="apps/paint/paint-text-edit-dark.png" width="720" alt="paint-text-edit-dark.png">

### paint-text-edit-glass.png
<img src="apps/paint/paint-text-edit-glass.png" width="720" alt="paint-text-edit-glass.png">

### paint-text-edit-light.png
<img src="apps/paint/paint-text-edit-light.png" width="720" alt="paint-text-edit-light.png">

### paint-text-ime-dark.png
<img src="apps/paint/paint-text-ime-dark.png" width="720" alt="paint-text-ime-dark.png">

### paint-text-ime-glass.png
<img src="apps/paint/paint-text-ime-glass.png" width="720" alt="paint-text-ime-glass.png">

### paint-text-ime-light.png
<img src="apps/paint/paint-text-ime-light.png" width="720" alt="paint-text-ime-light.png">

### paint-text-selected-dark.png
<img src="apps/paint/paint-text-selected-dark.png" width="720" alt="paint-text-selected-dark.png">

### paint-text-selected-glass.png
<img src="apps/paint/paint-text-selected-glass.png" width="720" alt="paint-text-selected-glass.png">

### paint-text-selected-light.png
<img src="apps/paint/paint-text-selected-light.png" width="720" alt="paint-text-selected-light.png">

### paint-text-tool-dark.png
<img src="apps/paint/paint-text-tool-dark.png" width="720" alt="paint-text-tool-dark.png">

### paint-text-tool-glass.png
<img src="apps/paint/paint-text-tool-glass.png" width="720" alt="paint-text-tool-glass.png">

### paint-text-tool-light.png
<img src="apps/paint/paint-text-tool-light.png" width="720" alt="paint-text-tool-light.png">

## apps/pdf

Crabby PDF reader. Suite polish round 2: `pdf-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh pdf`. `pdf-objstm-{light,dark,glass}.png` is the object-stream/xref-stream sample (`CRABBY_PDF_SAMPLE=objstm CRABBY_PDF_DEMO=1`). `pdf-encrypted-{light,dark,glass}.png` is the owner-restricted encrypted sample decrypted in memory (`CRABBY_PDF_SAMPLE=encrypted`). `pdf-password-{light,dark,glass}.png` and `pdf-password-error-{light,dark,glass}.png` are the masked modal password prompt for the locked sample and its wrong-password retry state (`CRABBY_PDF_DIALOG=password` / `password-error`; dummy masked value, not a credential).

### depth-pdf-dark.png
<img src="apps/pdf/depth-pdf-dark.png" width="720" alt="depth-pdf-dark.png">

### depth-pdf-glass.png
<img src="apps/pdf/depth-pdf-glass.png" width="720" alt="depth-pdf-glass.png">

### depth-pdf-light.png
<img src="apps/pdf/depth-pdf-light.png" width="720" alt="depth-pdf-light.png">

### overnight4-pdf-dark.png
<img src="apps/pdf/overnight4-pdf-dark.png" width="720" alt="overnight4-pdf-dark.png">

### overnight4-pdf-glass.png
<img src="apps/pdf/overnight4-pdf-glass.png" width="720" alt="overnight4-pdf-glass.png">

### overnight4-pdf-light.png
<img src="apps/pdf/overnight4-pdf-light.png" width="720" alt="overnight4-pdf-light.png">

### pdf-dark.png
<img src="apps/pdf/pdf-dark.png" width="720" alt="pdf-dark.png">

### pdf-encrypted-dark.png
<img src="apps/pdf/pdf-encrypted-dark.png" width="720" alt="pdf-encrypted-dark.png">

### pdf-encrypted-glass.png
<img src="apps/pdf/pdf-encrypted-glass.png" width="720" alt="pdf-encrypted-glass.png">

### pdf-encrypted-light.png
<img src="apps/pdf/pdf-encrypted-light.png" width="720" alt="pdf-encrypted-light.png">

### pdf-forms-dark.png
<img src="apps/pdf/pdf-forms-dark.png" width="720" alt="pdf-forms-dark.png">

### pdf-forms-glass.png
<img src="apps/pdf/pdf-forms-glass.png" width="720" alt="pdf-forms-glass.png">

### pdf-forms-light.png
<img src="apps/pdf/pdf-forms-light.png" width="720" alt="pdf-forms-light.png">

### pdf-glass.png
<img src="apps/pdf/pdf-glass.png" width="720" alt="pdf-glass.png">

### pdf-light.png
<img src="apps/pdf/pdf-light.png" width="720" alt="pdf-light.png">

### pdf-objstm-dark.png
<img src="apps/pdf/pdf-objstm-dark.png" width="720" alt="pdf-objstm-dark.png">

### pdf-objstm-glass.png
<img src="apps/pdf/pdf-objstm-glass.png" width="720" alt="pdf-objstm-glass.png">

### pdf-objstm-light.png
<img src="apps/pdf/pdf-objstm-light.png" width="720" alt="pdf-objstm-light.png">

### pdf-password-dark.png
<img src="apps/pdf/pdf-password-dark.png" width="720" alt="pdf-password-dark.png">

### pdf-password-error-dark.png
<img src="apps/pdf/pdf-password-error-dark.png" width="720" alt="pdf-password-error-dark.png">

### pdf-password-error-glass.png
<img src="apps/pdf/pdf-password-error-glass.png" width="720" alt="pdf-password-error-glass.png">

### pdf-password-error-light.png
<img src="apps/pdf/pdf-password-error-light.png" width="720" alt="pdf-password-error-light.png">

### pdf-password-glass.png
<img src="apps/pdf/pdf-password-glass.png" width="720" alt="pdf-password-glass.png">

### pdf-password-light.png
<img src="apps/pdf/pdf-password-light.png" width="720" alt="pdf-password-light.png">

### pdf-search-dark.png
<img src="apps/pdf/pdf-search-dark.png" width="720" alt="pdf-search-dark.png">

### pdf-search-glass.png
<img src="apps/pdf/pdf-search-glass.png" width="720" alt="pdf-search-glass.png">

### pdf-search-light.png
<img src="apps/pdf/pdf-search-light.png" width="720" alt="pdf-search-light.png">

## apps/quicksettings

Crabby Quick Settings. Suite polish round 2: `quicksettings-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh quicksettings`.

### quicksettings-dark.png
<img src="apps/quicksettings/quicksettings-dark.png" width="720" alt="quicksettings-dark.png">

### quicksettings-glass.png
<img src="apps/quicksettings/quicksettings-glass.png" width="720" alt="quicksettings-glass.png">

### quicksettings-light.png
<img src="apps/quicksettings/quicksettings-light.png" width="720" alt="quicksettings-light.png">

## apps/recovery

Crabby Recovery. Suite polish round 2: `recovery-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh recovery`.

### morning6-recovery-dark.png
<img src="apps/recovery/morning6-recovery-dark.png" width="720" alt="morning6-recovery-dark.png">

### morning6-recovery-glass.png
<img src="apps/recovery/morning6-recovery-glass.png" width="720" alt="morning6-recovery-glass.png">

### morning6-recovery-light.png
<img src="apps/recovery/morning6-recovery-light.png" width="720" alt="morning6-recovery-light.png">

### recovery-dark.png
<img src="apps/recovery/recovery-dark.png" width="720" alt="recovery-dark.png">

### recovery-glass.png
<img src="apps/recovery/recovery-glass.png" width="720" alt="recovery-glass.png">

### recovery-light.png
<img src="apps/recovery/recovery-light.png" width="720" alt="recovery-light.png">

### recovery-overnight3-dark.png
<img src="apps/recovery/recovery-overnight3-dark.png" width="720" alt="recovery-overnight3-dark.png">

### recovery-overnight3-glass.png
<img src="apps/recovery/recovery-overnight3-glass.png" width="720" alt="recovery-overnight3-glass.png">

### recovery-overnight3-light.png
<img src="apps/recovery/recovery-overnight3-light.png" width="720" alt="recovery-overnight3-light.png">

## apps/search

Crabby Search. Suite polish round 2: `search-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh search`.

### search-dark.png
<img src="apps/search/search-dark.png" width="720" alt="search-dark.png">

### search-glass.png
<img src="apps/search/search-glass.png" width="720" alt="search-glass.png">

### search-light.png
<img src="apps/search/search-light.png" width="720" alt="search-light.png">

## apps/security

Crabby Security Center. Suite polish round 2: `security-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh security`.

### morning6-security-dark.png
<img src="apps/security/morning6-security-dark.png" width="720" alt="morning6-security-dark.png">

### morning6-security-glass.png
<img src="apps/security/morning6-security-glass.png" width="720" alt="morning6-security-glass.png">

### morning6-security-light.png
<img src="apps/security/morning6-security-light.png" width="720" alt="morning6-security-light.png">

### security-agent-dark.png
<img src="apps/security/security-agent-dark.png" width="720" alt="security-agent-dark.png">

### security-agent-glass.png
<img src="apps/security/security-agent-glass.png" width="720" alt="security-agent-glass.png">

### security-agent-light.png
<img src="apps/security/security-agent-light.png" width="720" alt="security-agent-light.png">

### security-dark.png
<img src="apps/security/security-dark.png" width="720" alt="security-dark.png">

### security-glass.png
<img src="apps/security/security-glass.png" width="720" alt="security-glass.png">

### security-light.png
<img src="apps/security/security-light.png" width="720" alt="security-light.png">

### security-vault-dark.png
<img src="apps/security/security-vault-dark.png" width="720" alt="security-vault-dark.png">

### security-vault-glass.png
<img src="apps/security/security-vault-glass.png" width="720" alt="security-vault-glass.png">

### security-vault-light.png
<img src="apps/security/security-vault-light.png" width="720" alt="security-vault-light.png">

## apps/services

Crabby Services. Suite polish round 2: `services-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh services`.

### morning5-services-dark.png
<img src="apps/services/morning5-services-dark.png" width="720" alt="morning5-services-dark.png">

### morning5-services-glass.png
<img src="apps/services/morning5-services-glass.png" width="720" alt="morning5-services-glass.png">

### morning5-services-light.png
<img src="apps/services/morning5-services-light.png" width="720" alt="morning5-services-light.png">

### services-dark.png
<img src="apps/services/services-dark.png" width="720" alt="services-dark.png">

### services-glass.png
<img src="apps/services/services-glass.png" width="720" alt="services-glass.png">

### services-light.png
<img src="apps/services/services-light.png" width="720" alt="services-light.png">

## apps/shell

Crabby Shell desktop. Suite polish round 2: `shell-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh shell`.

### shell-dark.png
<img src="apps/shell/shell-dark.png" width="720" alt="shell-dark.png">

### shell-glass.png
<img src="apps/shell/shell-glass.png" width="720" alt="shell-glass.png">

### shell-light.png
<img src="apps/shell/shell-light.png" width="720" alt="shell-light.png">

## apps/store

Crabby Store. Suite polish round 2: `store-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh store`.

### overnight4-store-install-plan-dark.png
<img src="apps/store/overnight4-store-install-plan-dark.png" width="720" alt="overnight4-store-install-plan-dark.png">

### overnight4-store-install-plan-glass.png
<img src="apps/store/overnight4-store-install-plan-glass.png" width="720" alt="overnight4-store-install-plan-glass.png">

### overnight4-store-install-plan-light.png
<img src="apps/store/overnight4-store-install-plan-light.png" width="720" alt="overnight4-store-install-plan-light.png">

### store-channel-dark.png
<img src="apps/store/store-channel-dark.png" width="720" alt="store-channel-dark.png">

### store-channel-glass.png
<img src="apps/store/store-channel-glass.png" width="720" alt="store-channel-glass.png">

### store-channel-light.png
<img src="apps/store/store-channel-light.png" width="720" alt="store-channel-light.png">

### store-dark.png
<img src="apps/store/store-dark.png" width="720" alt="store-dark.png">

### store-disk-preflight-dark.png
<img src="apps/store/store-disk-preflight-dark.png" width="720" alt="store-disk-preflight-dark.png">

### store-disk-preflight-glass.png
<img src="apps/store/store-disk-preflight-glass.png" width="720" alt="store-disk-preflight-glass.png">

### store-disk-preflight-light.png
<img src="apps/store/store-disk-preflight-light.png" width="720" alt="store-disk-preflight-light.png">

### store-glass.png
<img src="apps/store/store-glass.png" width="720" alt="store-glass.png">

### store-light.png
<img src="apps/store/store-light.png" width="720" alt="store-light.png">

### store-persisted-library-dark.png
<img src="apps/store/store-persisted-library-dark.png" width="720" alt="store-persisted-library-dark.png">

### store-persisted-library-glass.png
<img src="apps/store/store-persisted-library-glass.png" width="720" alt="store-persisted-library-glass.png">

### store-persisted-library-light.png
<img src="apps/store/store-persisted-library-light.png" width="720" alt="store-persisted-library-light.png">

### store-rollback-dark.png
<img src="apps/store/store-rollback-dark.png" width="720" alt="store-rollback-dark.png">

### store-rollback-glass.png
<img src="apps/store/store-rollback-glass.png" width="720" alt="store-rollback-glass.png">

### store-rollback-light.png
<img src="apps/store/store-rollback-light.png" width="720" alt="store-rollback-light.png">

### store-updates-dark.png
<img src="apps/store/store-updates-dark.png" width="720" alt="store-updates-dark.png">

### store-updates-glass.png
<img src="apps/store/store-updates-glass.png" width="720" alt="store-updates-glass.png">

### store-updates-light.png
<img src="apps/store/store-updates-light.png" width="720" alt="store-updates-light.png">

## apps/system-tools

Apps System Tools screenshots.

### diskmgr-dark.png
<img src="apps/system-tools/diskmgr-dark.png" width="720" alt="diskmgr-dark.png">

### diskmgr-glass.png
<img src="apps/system-tools/diskmgr-glass.png" width="720" alt="diskmgr-glass.png">

### diskmgr-light.png
<img src="apps/system-tools/diskmgr-light.png" width="720" alt="diskmgr-light.png">

### eventviewer-sample-dark.png
<img src="apps/system-tools/eventviewer-sample-dark.png" width="720" alt="eventviewer-sample-dark.png">

### eventviewer-sample-glass.png
<img src="apps/system-tools/eventviewer-sample-glass.png" width="720" alt="eventviewer-sample-glass.png">

### eventviewer-sample-light.png
<img src="apps/system-tools/eventviewer-sample-light.png" width="720" alt="eventviewer-sample-light.png">

### task-manager-performance-dark.png
<img src="apps/system-tools/task-manager-performance-dark.png" width="720" alt="task-manager-performance-dark.png">

### task-manager-performance-glass.png
<img src="apps/system-tools/task-manager-performance-glass.png" width="720" alt="task-manager-performance-glass.png">

### task-manager-performance-light.png
<img src="apps/system-tools/task-manager-performance-light.png" width="720" alt="task-manager-performance-light.png">

### task-manager-processes-dark.png
<img src="apps/system-tools/task-manager-processes-dark.png" width="720" alt="task-manager-processes-dark.png">

### task-manager-processes-glass.png
<img src="apps/system-tools/task-manager-processes-glass.png" width="720" alt="task-manager-processes-glass.png">

### task-manager-processes-light.png
<img src="apps/system-tools/task-manager-processes-light.png" width="720" alt="task-manager-processes-light.png">

### task-manager-resource-dark.png
<img src="apps/system-tools/task-manager-resource-dark.png" width="720" alt="task-manager-resource-dark.png">

### task-manager-resource-glass.png
<img src="apps/system-tools/task-manager-resource-glass.png" width="720" alt="task-manager-resource-glass.png">

### task-manager-resource-light.png
<img src="apps/system-tools/task-manager-resource-light.png" width="720" alt="task-manager-resource-light.png">

## apps/task-manager

Crabby Task Manager. Suite polish round 2: `task-manager-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh task-manager`.

### morning5-task-manager-dark.png
<img src="apps/task-manager/morning5-task-manager-dark.png" width="720" alt="morning5-task-manager-dark.png">

### morning5-task-manager-glass.png
<img src="apps/task-manager/morning5-task-manager-glass.png" width="720" alt="morning5-task-manager-glass.png">

### morning5-task-manager-light.png
<img src="apps/task-manager/morning5-task-manager-light.png" width="720" alt="morning5-task-manager-light.png">

### task-manager-a11y-focus-dark.png
<img src="apps/task-manager/task-manager-a11y-focus-dark.png" width="720" alt="task-manager-a11y-focus-dark.png">

### task-manager-a11y-focus-glass.png
<img src="apps/task-manager/task-manager-a11y-focus-glass.png" width="720" alt="task-manager-a11y-focus-glass.png">

### task-manager-a11y-focus-light.png
<img src="apps/task-manager/task-manager-a11y-focus-light.png" width="720" alt="task-manager-a11y-focus-light.png">

### task-manager-dark.png
<img src="apps/task-manager/task-manager-dark.png" width="720" alt="task-manager-dark.png">

### task-manager-end-confirm-dark.png
<img src="apps/task-manager/task-manager-end-confirm-dark.png" width="720" alt="task-manager-end-confirm-dark.png">

### task-manager-end-confirm-glass.png
<img src="apps/task-manager/task-manager-end-confirm-glass.png" width="720" alt="task-manager-end-confirm-glass.png">

### task-manager-end-confirm-light.png
<img src="apps/task-manager/task-manager-end-confirm-light.png" width="720" alt="task-manager-end-confirm-light.png">

### task-manager-glass.png
<img src="apps/task-manager/task-manager-glass.png" width="720" alt="task-manager-glass.png">

### task-manager-light.png
<img src="apps/task-manager/task-manager-light.png" width="720" alt="task-manager-light.png">

### task-manager-performance-dark.png
<img src="apps/task-manager/task-manager-performance-dark.png" width="720" alt="task-manager-performance-dark.png">

### task-manager-performance-glass.png
<img src="apps/task-manager/task-manager-performance-glass.png" width="720" alt="task-manager-performance-glass.png">

### task-manager-performance-light.png
<img src="apps/task-manager/task-manager-performance-light.png" width="720" alt="task-manager-performance-light.png">

### task-manager-priority-confirm-dark.png
<img src="apps/task-manager/task-manager-priority-confirm-dark.png" width="720" alt="task-manager-priority-confirm-dark.png">

### task-manager-priority-confirm-glass.png
<img src="apps/task-manager/task-manager-priority-confirm-glass.png" width="720" alt="task-manager-priority-confirm-glass.png">

### task-manager-priority-confirm-light.png
<img src="apps/task-manager/task-manager-priority-confirm-light.png" width="720" alt="task-manager-priority-confirm-light.png">

### task-manager-resource-dark.png
<img src="apps/task-manager/task-manager-resource-dark.png" width="720" alt="task-manager-resource-dark.png">

### task-manager-resource-glass.png
<img src="apps/task-manager/task-manager-resource-glass.png" width="720" alt="task-manager-resource-glass.png">

### task-manager-resource-light.png
<img src="apps/task-manager/task-manager-resource-light.png" width="720" alt="task-manager-resource-light.png">

### task-manager-resource-unreadable-dark.png
<img src="apps/task-manager/task-manager-resource-unreadable-dark.png" width="720" alt="task-manager-resource-unreadable-dark.png">

### task-manager-resource-unreadable-glass.png
<img src="apps/task-manager/task-manager-resource-unreadable-glass.png" width="720" alt="task-manager-resource-unreadable-glass.png">

### task-manager-resource-unreadable-light.png
<img src="apps/task-manager/task-manager-resource-unreadable-light.png" width="720" alt="task-manager-resource-unreadable-light.png">

### task-manager-resource-unsupported-dark.png
<img src="apps/task-manager/task-manager-resource-unsupported-dark.png" width="720" alt="task-manager-resource-unsupported-dark.png">

### task-manager-resource-unsupported-glass.png
<img src="apps/task-manager/task-manager-resource-unsupported-glass.png" width="720" alt="task-manager-resource-unsupported-glass.png">

### task-manager-resource-unsupported-light.png
<img src="apps/task-manager/task-manager-resource-unsupported-light.png" width="720" alt="task-manager-resource-unsupported-light.png">

### task-manager-search-dark.png
<img src="apps/task-manager/task-manager-search-dark.png" width="720" alt="task-manager-search-dark.png">

### task-manager-search-glass.png
<img src="apps/task-manager/task-manager-search-glass.png" width="720" alt="task-manager-search-glass.png">

### task-manager-search-light.png
<img src="apps/task-manager/task-manager-search-light.png" width="720" alt="task-manager-search-light.png">

### task-manager-suspend-confirm-dark.png
<img src="apps/task-manager/task-manager-suspend-confirm-dark.png" width="720" alt="task-manager-suspend-confirm-dark.png">

### task-manager-suspend-confirm-glass.png
<img src="apps/task-manager/task-manager-suspend-confirm-glass.png" width="720" alt="task-manager-suspend-confirm-glass.png">

### task-manager-suspend-confirm-light.png
<img src="apps/task-manager/task-manager-suspend-confirm-light.png" width="720" alt="task-manager-suspend-confirm-light.png">

## apps/terminal

Crabby Terminal. Suite polish round 2: `terminal-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh terminal`.

### crabby-terminal.png
<img src="apps/terminal/crabby-terminal.png" width="720" alt="crabby-terminal.png">

### terminal-a11y-focus-dark.png
<img src="apps/terminal/terminal-a11y-focus-dark.png" width="720" alt="terminal-a11y-focus-dark.png">

### terminal-a11y-focus-glass.png
<img src="apps/terminal/terminal-a11y-focus-glass.png" width="720" alt="terminal-a11y-focus-glass.png">

### terminal-a11y-focus-light.png
<img src="apps/terminal/terminal-a11y-focus-light.png" width="720" alt="terminal-a11y-focus-light.png">

### terminal-bracketed-paste-dark.png
<img src="apps/terminal/terminal-bracketed-paste-dark.png" width="720" alt="terminal-bracketed-paste-dark.png">

### terminal-bracketed-paste-glass.png
<img src="apps/terminal/terminal-bracketed-paste-glass.png" width="720" alt="terminal-bracketed-paste-glass.png">

### terminal-bracketed-paste-light.png
<img src="apps/terminal/terminal-bracketed-paste-light.png" width="720" alt="terminal-bracketed-paste-light.png">

### terminal-dark.png
<img src="apps/terminal/terminal-dark.png" width="720" alt="terminal-dark.png">

### terminal-find-dark.png
<img src="apps/terminal/terminal-find-dark.png" width="720" alt="terminal-find-dark.png">

### terminal-find-glass.png
<img src="apps/terminal/terminal-find-glass.png" width="720" alt="terminal-find-glass.png">

### terminal-find-light.png
<img src="apps/terminal/terminal-find-light.png" width="720" alt="terminal-find-light.png">

### terminal-glass.png
<img src="apps/terminal/terminal-glass.png" width="720" alt="terminal-glass.png">

### terminal-kitty-dark.png
<img src="apps/terminal/terminal-kitty-dark.png" width="720" alt="terminal-kitty-dark.png">

### terminal-kitty-glass.png
<img src="apps/terminal/terminal-kitty-glass.png" width="720" alt="terminal-kitty-glass.png">

### terminal-kitty-light.png
<img src="apps/terminal/terminal-kitty-light.png" width="720" alt="terminal-kitty-light.png">

### terminal-light.png
<img src="apps/terminal/terminal-light.png" width="720" alt="terminal-light.png">

### terminal-links-marks-dark.png
<img src="apps/terminal/terminal-links-marks-dark.png" width="720" alt="terminal-links-marks-dark.png">

### terminal-links-marks-glass.png
<img src="apps/terminal/terminal-links-marks-glass.png" width="720" alt="terminal-links-marks-glass.png">

### terminal-links-marks-light.png
<img src="apps/terminal/terminal-links-marks-light.png" width="720" alt="terminal-links-marks-light.png">

### terminal-profile-missing-dark.png
<img src="apps/terminal/terminal-profile-missing-dark.png" width="720" alt="terminal-profile-missing-dark.png">

### terminal-profile-missing-glass.png
<img src="apps/terminal/terminal-profile-missing-glass.png" width="720" alt="terminal-profile-missing-glass.png">

### terminal-profile-missing-light.png
<img src="apps/terminal/terminal-profile-missing-light.png" width="720" alt="terminal-profile-missing-light.png">

### terminal-scrollback-dark.png
<img src="apps/terminal/terminal-scrollback-dark.png" width="720" alt="terminal-scrollback-dark.png">

### terminal-scrollback-glass.png
<img src="apps/terminal/terminal-scrollback-glass.png" width="720" alt="terminal-scrollback-glass.png">

### terminal-scrollback-light.png
<img src="apps/terminal/terminal-scrollback-light.png" width="720" alt="terminal-scrollback-light.png">

### terminal-selection-dark.png
<img src="apps/terminal/terminal-selection-dark.png" width="720" alt="terminal-selection-dark.png">

### terminal-selection-glass.png
<img src="apps/terminal/terminal-selection-glass.png" width="720" alt="terminal-selection-glass.png">

### terminal-selection-light.png
<img src="apps/terminal/terminal-selection-light.png" width="720" alt="terminal-selection-light.png">

### terminal-sixel-dark.png
<img src="apps/terminal/terminal-sixel-dark.png" width="720" alt="terminal-sixel-dark.png">

### terminal-sixel-glass.png
<img src="apps/terminal/terminal-sixel-glass.png" width="720" alt="terminal-sixel-glass.png">

### terminal-sixel-light.png
<img src="apps/terminal/terminal-sixel-light.png" width="720" alt="terminal-sixel-light.png">

### terminal-split-down-dark.png
<img src="apps/terminal/terminal-split-down-dark.png" width="720" alt="terminal-split-down-dark.png">

### terminal-split-right-dark.png
<img src="apps/terminal/terminal-split-right-dark.png" width="720" alt="terminal-split-right-dark.png">

### terminal-split-right-glass.png
<img src="apps/terminal/terminal-split-right-glass.png" width="720" alt="terminal-split-right-glass.png">

### terminal-split-right-light.png
<img src="apps/terminal/terminal-split-right-light.png" width="720" alt="terminal-split-right-light.png">

### terminal-zoom-dark.png
<img src="apps/terminal/terminal-zoom-dark.png" width="720" alt="terminal-zoom-dark.png">

### terminal-zoom-glass.png
<img src="apps/terminal/terminal-zoom-glass.png" width="720" alt="terminal-zoom-glass.png">

### terminal-zoom-light.png
<img src="apps/terminal/terminal-zoom-light.png" width="720" alt="terminal-zoom-light.png">

### terminal.png
<img src="apps/terminal/terminal.png" width="720" alt="terminal.png">

## apps/text-editor

Crabby Text Editor. Suite polish round 2: `text-editor-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh text-editor`.

### editor-find-dark.png
<img src="apps/text-editor/editor-find-dark.png" width="720" alt="editor-find-dark.png">

### editor-find-glass.png
<img src="apps/text-editor/editor-find-glass.png" width="720" alt="editor-find-glass.png">

### editor-find-light.png
<img src="apps/text-editor/editor-find-light.png" width="720" alt="editor-find-light.png">

### editor-folding-dark.png
<img src="apps/text-editor/editor-folding-dark.png" width="720" alt="editor-folding-dark.png">

### editor-folding-glass.png
<img src="apps/text-editor/editor-folding-glass.png" width="720" alt="editor-folding-glass.png">

### editor-folding-light.png
<img src="apps/text-editor/editor-folding-light.png" width="720" alt="editor-folding-light.png">

### editor-goto-dark.png
<img src="apps/text-editor/editor-goto-dark.png" width="720" alt="editor-goto-dark.png">

### editor-goto-glass.png
<img src="apps/text-editor/editor-goto-glass.png" width="720" alt="editor-goto-glass.png">

### editor-goto-light.png
<img src="apps/text-editor/editor-goto-light.png" width="720" alt="editor-goto-light.png">

### editor-lsp-dark.png
<img src="apps/text-editor/editor-lsp-dark.png" width="720" alt="editor-lsp-dark.png">

### editor-lsp-glass.png
<img src="apps/text-editor/editor-lsp-glass.png" width="720" alt="editor-lsp-glass.png">

### editor-lsp-light.png
<img src="apps/text-editor/editor-lsp-light.png" width="720" alt="editor-lsp-light.png">

### editor-multicursor-fold-dark.png
<img src="apps/text-editor/editor-multicursor-fold-dark.png" width="720" alt="editor-multicursor-fold-dark.png">

### editor-multicursor-fold-glass.png
<img src="apps/text-editor/editor-multicursor-fold-glass.png" width="720" alt="editor-multicursor-fold-glass.png">

### editor-multicursor-fold-light.png
<img src="apps/text-editor/editor-multicursor-fold-light.png" width="720" alt="editor-multicursor-fold-light.png">

### editor-open-dark.png
<img src="apps/text-editor/editor-open-dark.png" width="720" alt="editor-open-dark.png">

### editor-open-glass.png
<img src="apps/text-editor/editor-open-glass.png" width="720" alt="editor-open-glass.png">

### editor-open-light.png
<img src="apps/text-editor/editor-open-light.png" width="720" alt="editor-open-light.png">

### editor-recovered-dark.png
<img src="apps/text-editor/editor-recovered-dark.png" width="720" alt="editor-recovered-dark.png">

### editor-recovered-glass.png
<img src="apps/text-editor/editor-recovered-glass.png" width="720" alt="editor-recovered-glass.png">

### editor-recovered-light.png
<img src="apps/text-editor/editor-recovered-light.png" width="720" alt="editor-recovered-light.png">

### editor-snippet-dark.png
<img src="apps/text-editor/editor-snippet-dark.png" width="720" alt="editor-snippet-dark.png">

### editor-snippet-glass.png
<img src="apps/text-editor/editor-snippet-glass.png" width="720" alt="editor-snippet-glass.png">

### editor-snippet-light.png
<img src="apps/text-editor/editor-snippet-light.png" width="720" alt="editor-snippet-light.png">

### text-editor-dark.png
<img src="apps/text-editor/text-editor-dark.png" width="720" alt="text-editor-dark.png">

### text-editor-glass.png
<img src="apps/text-editor/text-editor-glass.png" width="720" alt="text-editor-glass.png">

### text-editor-light.png
<img src="apps/text-editor/text-editor-light.png" width="720" alt="text-editor-light.png">

### text-editor-outline-minimap-dark.png
<img src="apps/text-editor/text-editor-outline-minimap-dark.png" width="720" alt="text-editor-outline-minimap-dark.png">

### text-editor-outline-minimap-glass.png
<img src="apps/text-editor/text-editor-outline-minimap-glass.png" width="720" alt="text-editor-outline-minimap-glass.png">

### text-editor-outline-minimap-light.png
<img src="apps/text-editor/text-editor-outline-minimap-light.png" width="720" alt="text-editor-outline-minimap-light.png">

### text-editor.png
<img src="apps/text-editor/text-editor.png" width="720" alt="text-editor.png">

## apps/widgets

Crabby Widgets board. Suite polish round 2: `widgets-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh widgets`.

### widgets-dark.png
<img src="apps/widgets/widgets-dark.png" width="720" alt="widgets-dark.png">

### widgets-glass.png
<img src="apps/widgets/widgets-glass.png" width="720" alt="widgets-glass.png">

### widgets-light.png
<img src="apps/widgets/widgets-light.png" width="720" alt="widgets-light.png">

## apps/wm

Crabby Window Management. Suite polish round 2: `wm-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh wm`.

### wm-dark.png
<img src="apps/wm/wm-dark.png" width="720" alt="wm-dark.png">

### wm-glass.png
<img src="apps/wm/wm-glass.png" width="720" alt="wm-glass.png">

### wm-light.png
<img src="apps/wm/wm-light.png" width="720" alt="wm-light.png">

## compatibility

Proton/Wine detection, learned launch plan, seamless VM (Light/Dark/Glass), rendered from the crabby-compat fixture report (see docs/COMPATIBILITY.md)

### dark.png
<img src="compatibility/dark.png" width="720" alt="dark.png">

### depth-dark.png
<img src="compatibility/depth-dark.png" width="720" alt="depth-dark.png">

### depth-glass.png
<img src="compatibility/depth-glass.png" width="720" alt="depth-glass.png">

### depth-light.png
<img src="compatibility/depth-light.png" width="720" alt="depth-light.png">

### glass.png
<img src="compatibility/glass.png" width="720" alt="glass.png">

### light.png
<img src="compatibility/light.png" width="720" alt="light.png">

## density/dark

Density Dark screenshots.

### compact-desktop.png
<img src="density/dark/compact-desktop.png" width="720" alt="compact-desktop.png">

### compact-settings.png
<img src="density/dark/compact-settings.png" width="720" alt="compact-settings.png">

### default-desktop.png
<img src="density/dark/default-desktop.png" width="720" alt="default-desktop.png">

### default-settings.png
<img src="density/dark/default-settings.png" width="720" alt="default-settings.png">

### large-desktop.png
<img src="density/dark/large-desktop.png" width="720" alt="large-desktop.png">

### large-settings.png
<img src="density/dark/large-settings.png" width="720" alt="large-settings.png">

### spacious-desktop.png
<img src="density/dark/spacious-desktop.png" width="720" alt="spacious-desktop.png">

### spacious-settings.png
<img src="density/dark/spacious-settings.png" width="720" alt="spacious-settings.png">

## density/glass

Density Glass screenshots.

### compact-desktop.png
<img src="density/glass/compact-desktop.png" width="720" alt="compact-desktop.png">

### compact-settings.png
<img src="density/glass/compact-settings.png" width="720" alt="compact-settings.png">

### default-desktop.png
<img src="density/glass/default-desktop.png" width="720" alt="default-desktop.png">

### default-settings.png
<img src="density/glass/default-settings.png" width="720" alt="default-settings.png">

### large-desktop.png
<img src="density/glass/large-desktop.png" width="720" alt="large-desktop.png">

### large-settings.png
<img src="density/glass/large-settings.png" width="720" alt="large-settings.png">

### spacious-desktop.png
<img src="density/glass/spacious-desktop.png" width="720" alt="spacious-desktop.png">

### spacious-settings.png
<img src="density/glass/spacious-settings.png" width="720" alt="spacious-settings.png">

## density/light

Density Light screenshots.

### compact-desktop.png
<img src="density/light/compact-desktop.png" width="720" alt="compact-desktop.png">

### compact-settings.png
<img src="density/light/compact-settings.png" width="720" alt="compact-settings.png">

### default-desktop.png
<img src="density/light/default-desktop.png" width="720" alt="default-desktop.png">

### default-settings.png
<img src="density/light/default-settings.png" width="720" alt="default-settings.png">

### large-desktop.png
<img src="density/light/large-desktop.png" width="720" alt="large-desktop.png">

### large-settings.png
<img src="density/light/large-settings.png" width="720" alt="large-settings.png">

### spacious-desktop.png
<img src="density/light/spacious-desktop.png" width="720" alt="spacious-desktop.png">

### spacious-settings.png
<img src="density/light/spacious-settings.png" width="720" alt="spacious-settings.png">

## file-explorer/archive

Archive browsing, creation and compression

### archive-dir.png
<img src="file-explorer/archive/archive-dir.png" width="720" alt="archive-dir.png">

### archive-menu.png
<img src="file-explorer/archive/archive-menu.png" width="720" alt="archive-menu.png">

### archive.png
<img src="file-explorer/archive/archive.png" width="720" alt="archive.png">

### compress-menu.png
<img src="file-explorer/archive/compress-menu.png" width="720" alt="compress-menu.png">

## file-explorer/explorer-depth

File Explorer Explorer Depth screenshots.

### batch-rename-dark.png
<img src="file-explorer/explorer-depth/batch-rename-dark.png" width="720" alt="batch-rename-dark.png">

### batch-rename-glass.png
<img src="file-explorer/explorer-depth/batch-rename-glass.png" width="720" alt="batch-rename-glass.png">

### batch-rename-light.png
<img src="file-explorer/explorer-depth/batch-rename-light.png" width="720" alt="batch-rename-light.png">

### breadcrumb-overflow-dark.png
<img src="file-explorer/explorer-depth/breadcrumb-overflow-dark.png" width="720" alt="breadcrumb-overflow-dark.png">

### breadcrumb-overflow-glass.png
<img src="file-explorer/explorer-depth/breadcrumb-overflow-glass.png" width="720" alt="breadcrumb-overflow-glass.png">

### breadcrumb-overflow-light.png
<img src="file-explorer/explorer-depth/breadcrumb-overflow-light.png" width="720" alt="breadcrumb-overflow-light.png">

### columns-dark.png
<img src="file-explorer/explorer-depth/columns-dark.png" width="720" alt="columns-dark.png">

### columns-glass.png
<img src="file-explorer/explorer-depth/columns-glass.png" width="720" alt="columns-glass.png">

### columns-light.png
<img src="file-explorer/explorer-depth/columns-light.png" width="720" alt="columns-light.png">

### dual-pane-dark.png
<img src="file-explorer/explorer-depth/dual-pane-dark.png" width="720" alt="dual-pane-dark.png">

### dual-pane-glass.png
<img src="file-explorer/explorer-depth/dual-pane-glass.png" width="720" alt="dual-pane-glass.png">

### dual-pane-light.png
<img src="file-explorer/explorer-depth/dual-pane-light.png" width="720" alt="dual-pane-light.png">

### search-filters-dark.png
<img src="file-explorer/explorer-depth/search-filters-dark.png" width="720" alt="search-filters-dark.png">

### search-filters-glass.png
<img src="file-explorer/explorer-depth/search-filters-glass.png" width="720" alt="search-filters-glass.png">

### search-filters-light.png
<img src="file-explorer/explorer-depth/search-filters-light.png" width="720" alt="search-filters-light.png">

### session-restore-dark.png
<img src="file-explorer/explorer-depth/session-restore-dark.png" width="720" alt="session-restore-dark.png">

### session-restore-glass.png
<img src="file-explorer/explorer-depth/session-restore-glass.png" width="720" alt="session-restore-glass.png">

### session-restore-light.png
<img src="file-explorer/explorer-depth/session-restore-light.png" width="720" alt="session-restore-light.png">

### type-ahead-dark.png
<img src="file-explorer/explorer-depth/type-ahead-dark.png" width="720" alt="type-ahead-dark.png">

### type-ahead-glass.png
<img src="file-explorer/explorer-depth/type-ahead-glass.png" width="720" alt="type-ahead-glass.png">

### type-ahead-light.png
<img src="file-explorer/explorer-depth/type-ahead-light.png" width="720" alt="type-ahead-light.png">

## file-explorer/file-operations

Copy/move progress, conflicts, organize and compare

### compare.png
<img src="file-explorer/file-operations/compare.png" width="720" alt="compare.png">

### ops-conflict.png
<img src="file-explorer/file-operations/ops-conflict.png" width="720" alt="ops-conflict.png">

### ops-progress.png
<img src="file-explorer/file-operations/ops-progress.png" width="720" alt="ops-progress.png">

### organize.png
<img src="file-explorer/file-operations/organize.png" width="720" alt="organize.png">

## file-explorer/first-run-wizard

First-run setup wizard

### wizard-appearance.png
<img src="file-explorer/first-run-wizard/wizard-appearance.png" width="720" alt="wizard-appearance.png">

### wizard-default.png
<img src="file-explorer/first-run-wizard/wizard-default.png" width="720" alt="wizard-default.png">

### wizard-import.png
<img src="file-explorer/first-run-wizard/wizard-import.png" width="720" alt="wizard-import.png">

### wizard-paths.png
<img src="file-explorer/first-run-wizard/wizard-paths.png" width="720" alt="wizard-paths.png">

## file-explorer/nearby-sharing

Nearby sharing, pairing PIN/QR and incoming transfers

### incoming.png
<img src="file-explorer/nearby-sharing/incoming.png" width="720" alt="incoming.png">

### nearby-qr.png
<img src="file-explorer/nearby-sharing/nearby-qr.png" width="720" alt="nearby-qr.png">

### nearby.png
<img src="file-explorer/nearby-sharing/nearby.png" width="720" alt="nearby.png">

## file-explorer/network

Network locations, SMB/WebDAV dialogs and listings

### network-dialog.png
<img src="file-explorer/network/network-dialog.png" width="720" alt="network-dialog.png">

### network-ftp-folder-ops-dark.png
<img src="file-explorer/network/network-ftp-folder-ops-dark.png" width="720" alt="network-ftp-folder-ops-dark.png">

### network-ftp-folder-ops-glass.png
<img src="file-explorer/network/network-ftp-folder-ops-glass.png" width="720" alt="network-ftp-folder-ops-glass.png">

### network-ftp-folder-ops-light.png
<img src="file-explorer/network/network-ftp-folder-ops-light.png" width="720" alt="network-ftp-folder-ops-light.png">

### network-listing.png
<img src="file-explorer/network/network-listing.png" width="720" alt="network-listing.png">

### network-webdav.png
<img src="file-explorer/network/network-webdav.png" width="720" alt="network-webdav.png">

## file-explorer/plugins

Plugin loading and execution

### plugins-loaded.png
<img src="file-explorer/plugins/plugins-loaded.png" width="720" alt="plugins-loaded.png">

### plugins-palette.png
<img src="file-explorer/plugins/plugins-palette.png" width="720" alt="plugins-palette.png">

### plugins-ran.png
<img src="file-explorer/plugins/plugins-ran.png" width="720" alt="plugins-ran.png">

## file-explorer/properties

File properties: general, details, hashes, permissions

### properties-details.png
<img src="file-explorer/properties/properties-details.png" width="720" alt="properties-details.png">

### properties-general.png
<img src="file-explorer/properties/properties-general.png" width="720" alt="properties-general.png">

### properties-hashes.png
<img src="file-explorer/properties/properties-hashes.png" width="720" alt="properties-hashes.png">

### properties-ntfs-acl-dark.png
<img src="file-explorer/properties/properties-ntfs-acl-dark.png" width="720" alt="properties-ntfs-acl-dark.png">

### properties-ntfs-acl-glass.png
<img src="file-explorer/properties/properties-ntfs-acl-glass.png" width="720" alt="properties-ntfs-acl-glass.png">

### properties-ntfs-acl-light.png
<img src="file-explorer/properties/properties-ntfs-acl-light.png" width="720" alt="properties-ntfs-acl-light.png">

### properties-ntfs-acl-special-dark.png
<img src="file-explorer/properties/properties-ntfs-acl-special-dark.png" width="720" alt="properties-ntfs-acl-special-dark.png">

### properties-ntfs-acl-special-glass.png
<img src="file-explorer/properties/properties-ntfs-acl-special-glass.png" width="720" alt="properties-ntfs-acl-special-glass.png">

### properties-ntfs-acl-special-light.png
<img src="file-explorer/properties/properties-ntfs-acl-special-light.png" width="720" alt="properties-ntfs-acl-special-light.png">

### properties-permissions-dark.png
<img src="file-explorer/properties/properties-permissions-dark.png" width="720" alt="properties-permissions-dark.png">

### properties-permissions-glass.png
<img src="file-explorer/properties/properties-permissions-glass.png" width="720" alt="properties-permissions-glass.png">

### properties-permissions-light.png
<img src="file-explorer/properties/properties-permissions-light.png" width="720" alt="properties-permissions-light.png">

### properties-permissions-multi-dark.png
<img src="file-explorer/properties/properties-permissions-multi-dark.png" width="720" alt="properties-permissions-multi-dark.png">

### properties-permissions-multi-glass.png
<img src="file-explorer/properties/properties-permissions-multi-glass.png" width="720" alt="properties-permissions-multi-glass.png">

### properties-permissions-multi-light.png
<img src="file-explorer/properties/properties-permissions-multi-light.png" width="720" alt="properties-permissions-multi-light.png">

### properties-permissions.png
<img src="file-explorer/properties/properties-permissions.png" width="720" alt="properties-permissions.png">

## file-explorer/search

File search, content search and command palette

### content-search.png
<img src="file-explorer/search/content-search.png" width="720" alt="content-search.png">

### global-search.png
<img src="file-explorer/search/global-search.png" width="720" alt="global-search.png">

### palette.png
<img src="file-explorer/search/palette.png" width="720" alt="palette.png">

## file-explorer/tags-collections

Tags, collections, shelf and pinned items

### collections.png
<img src="file-explorer/tags-collections/collections.png" width="720" alt="collections.png">

### pinned.png
<img src="file-explorer/tags-collections/pinned.png" width="720" alt="pinned.png">

### shelf.png
<img src="file-explorer/tags-collections/shelf.png" width="720" alt="shelf.png">

### tag-dialog.png
<img src="file-explorer/tags-collections/tag-dialog.png" width="720" alt="tag-dialog.png">

### tag-filter.png
<img src="file-explorer/tags-collections/tag-filter.png" width="720" alt="tag-filter.png">

### tags.png
<img src="file-explorer/tags-collections/tags.png" width="720" alt="tags.png">

## file-explorer/updates-recovery

Update prompts and crash recovery

### crash-prompt.png
<img src="file-explorer/updates-recovery/crash-prompt.png" width="720" alt="crash-prompt.png">

### update-restart.png
<img src="file-explorer/updates-recovery/update-restart.png" width="720" alt="update-restart.png">

### update.png
<img src="file-explorer/updates-recovery/update.png" width="720" alt="update.png">

## file-explorer/views-themes

File Explorer views, themes (Light/Dark/Glass), grid thumbnails, preview handlers, gallery, columns, selection and menus. `explorer-home-{light,dark,glass}.png` regenerate with `CRABBY_RENDER_SCENE=explorer-home CRABBY_THEME=<theme> CRABBY_RENDER=<out.ppm> EXPLORER_START_DIR=<demo-folder> crabbyfiles` (palette-quantize the PPM to PNG like the suite shots).

### app2.png
<img src="file-explorer/views-themes/app2.png" width="720" alt="app2.png">

### columns.png
<img src="file-explorer/views-themes/columns.png" width="720" alt="columns.png">

### crabbyfiles.png
<img src="file-explorer/views-themes/crabbyfiles.png" width="720" alt="crabbyfiles.png">

### dark.png
<img src="file-explorer/views-themes/dark.png" width="720" alt="dark.png">

### explorer-home-dark.png
<img src="file-explorer/views-themes/explorer-home-dark.png" width="720" alt="explorer-home-dark.png">

### explorer-home-glass.png
<img src="file-explorer/views-themes/explorer-home-glass.png" width="720" alt="explorer-home-glass.png">

### explorer-home-light.png
<img src="file-explorer/views-themes/explorer-home-light.png" width="720" alt="explorer-home-light.png">

### focus.png
<img src="file-explorer/views-themes/focus.png" width="720" alt="focus.png">

### gallery.png
<img src="file-explorer/views-themes/gallery.png" width="720" alt="gallery.png">

### glass.png
<img src="file-explorer/views-themes/glass.png" width="720" alt="glass.png">

### grid-thumbnails-dark.png
<img src="file-explorer/views-themes/grid-thumbnails-dark.png" width="720" alt="grid-thumbnails-dark.png">

### grid-thumbnails-glass.png
<img src="file-explorer/views-themes/grid-thumbnails-glass.png" width="720" alt="grid-thumbnails-glass.png">

### grid-thumbnails-light.png
<img src="file-explorer/views-themes/grid-thumbnails-light.png" width="720" alt="grid-thumbnails-light.png">

### light.png
<img src="file-explorer/views-themes/light.png" width="720" alt="light.png">

### menu.png
<img src="file-explorer/views-themes/menu.png" width="720" alt="menu.png">

### preview-handler-csv-light.png
<img src="file-explorer/views-themes/preview-handler-csv-light.png" width="720" alt="preview-handler-csv-light.png">

### preview-handler-docx-light.png
<img src="file-explorer/views-themes/preview-handler-docx-light.png" width="720" alt="preview-handler-docx-light.png">

### preview.png
<img src="file-explorer/views-themes/preview.png" width="720" alt="preview.png">

### selected.png
<img src="file-explorer/views-themes/selected.png" width="720" alt="selected.png">

## history

Early development slices and polish iterations, kept for history

### current-dark.png
<img src="history/current-dark.png" width="720" alt="current-dark.png">

### current-list.png
<img src="history/current-list.png" width="720" alt="current-list.png">

### gpu-present.png
<img src="history/gpu-present.png" width="720" alt="gpu-present.png">

### polish-dark.png
<img src="history/polish-dark.png" width="720" alt="polish-dark.png">

### polish-list.png
<img src="history/polish-list.png" width="720" alt="polish-list.png">

### polish-menu.png
<img src="history/polish-menu.png" width="720" alt="polish-menu.png">

### slice1.png
<img src="history/slice1.png" width="720" alt="slice1.png">

### slice2.png
<img src="history/slice2.png" width="720" alt="slice2.png">

### slice3-tofu.png
<img src="history/slice3-tofu.png" width="720" alt="slice3-tofu.png">

### slice3.png
<img src="history/slice3.png" width="720" alt="slice3.png">

### slice4.png
<img src="history/slice4.png" width="720" alt="slice4.png">

### slice5.png
<img src="history/slice5.png" width="720" alt="slice5.png">

### slice6.png
<img src="history/slice6.png" width="720" alt="slice6.png">

## qa-contact-sheets

QA contact sheets grouping many screens

### contact-sheet.png
<img src="qa-contact-sheets/contact-sheet.png" width="720" alt="contact-sheet.png">

### contact.png
<img src="qa-contact-sheets/contact.png" width="720" alt="contact.png">

### morning-2026-12-16-contact-sheet.png
<img src="qa-contact-sheets/morning-2026-12-16-contact-sheet.png" width="720" alt="morning-2026-12-16-contact-sheet.png">

### shell-qa-contact-sheet.png
<img src="qa-contact-sheets/shell-qa-contact-sheet.png" width="720" alt="shell-qa-contact-sheet.png">

## settings

Settings / Control Center categories and confirmations

### all-accessibility.png
<img src="settings/all-accessibility.png" width="720" alt="all-accessibility.png">

### all-bluetooth.png
<img src="settings/all-bluetooth.png" width="720" alt="all-bluetooth.png">

### all-default-apps.png
<img src="settings/all-default-apps.png" width="720" alt="all-default-apps.png">

### all-display.png
<img src="settings/all-display.png" width="720" alt="all-display.png">

### all-gaming.png
<img src="settings/all-gaming.png" width="720" alt="all-gaming.png">

### all-network.png
<img src="settings/all-network.png" width="720" alt="all-network.png">

### all-personalization.png
<img src="settings/all-personalization.png" width="720" alt="all-personalization.png">

### all-power.png
<img src="settings/all-power.png" width="720" alt="all-power.png">

### all-printers.png
<img src="settings/all-printers.png" width="720" alt="all-printers.png">

### all-privacy.png
<img src="settings/all-privacy.png" width="720" alt="all-privacy.png">

### all-sound.png
<img src="settings/all-sound.png" width="720" alt="all-sound.png">

### all-startup.png
<img src="settings/all-startup.png" width="720" alt="all-startup.png">

### all-storage.png
<img src="settings/all-storage.png" width="720" alt="all-storage.png">

### all-time.png
<img src="settings/all-time.png" width="720" alt="all-time.png">

### all-update.png
<img src="settings/all-update.png" width="720" alt="all-update.png">

### all-users.png
<img src="settings/all-users.png" width="720" alt="all-users.png">

### apply-a11y-dark.png
<img src="settings/apply-a11y-dark.png" width="720" alt="apply-a11y-dark.png">

### apply-a11y-glass.png
<img src="settings/apply-a11y-glass.png" width="720" alt="apply-a11y-glass.png">

### apply-a11y-light.png
<img src="settings/apply-a11y-light.png" width="720" alt="apply-a11y-light.png">

### apply-bluetooth-dark.png
<img src="settings/apply-bluetooth-dark.png" width="720" alt="apply-bluetooth-dark.png">

### apply-bluetooth-glass.png
<img src="settings/apply-bluetooth-glass.png" width="720" alt="apply-bluetooth-glass.png">

### apply-bluetooth-light.png
<img src="settings/apply-bluetooth-light.png" width="720" alt="apply-bluetooth-light.png">

### apply-confirm-lid-dark.png
<img src="settings/apply-confirm-lid-dark.png" width="720" alt="apply-confirm-lid-dark.png">

### apply-confirm-lid-glass.png
<img src="settings/apply-confirm-lid-glass.png" width="720" alt="apply-confirm-lid-glass.png">

### apply-confirm-lid-light.png
<img src="settings/apply-confirm-lid-light.png" width="720" alt="apply-confirm-lid-light.png">

### apply-confirm-sleep-dark.png
<img src="settings/apply-confirm-sleep-dark.png" width="720" alt="apply-confirm-sleep-dark.png">

### apply-confirm-sleep-glass.png
<img src="settings/apply-confirm-sleep-glass.png" width="720" alt="apply-confirm-sleep-glass.png">

### apply-confirm-sleep-light.png
<img src="settings/apply-confirm-sleep-light.png" width="720" alt="apply-confirm-sleep-light.png">

### apply-display-dark.png
<img src="settings/apply-display-dark.png" width="720" alt="apply-display-dark.png">

### apply-display-glass.png
<img src="settings/apply-display-glass.png" width="720" alt="apply-display-glass.png">

### apply-display-light.png
<img src="settings/apply-display-light.png" width="720" alt="apply-display-light.png">

### apply-network-dark.png
<img src="settings/apply-network-dark.png" width="720" alt="apply-network-dark.png">

### apply-network-glass.png
<img src="settings/apply-network-glass.png" width="720" alt="apply-network-glass.png">

### apply-network-light.png
<img src="settings/apply-network-light.png" width="720" alt="apply-network-light.png">

### apply-power-dark.png
<img src="settings/apply-power-dark.png" width="720" alt="apply-power-dark.png">

### apply-power-glass.png
<img src="settings/apply-power-glass.png" width="720" alt="apply-power-glass.png">

### apply-power-light.png
<img src="settings/apply-power-light.png" width="720" alt="apply-power-light.png">

### apply-printers-dark.png
<img src="settings/apply-printers-dark.png" width="720" alt="apply-printers-dark.png">

### apply-printers-glass.png
<img src="settings/apply-printers-glass.png" width="720" alt="apply-printers-glass.png">

### apply-printers-light.png
<img src="settings/apply-printers-light.png" width="720" alt="apply-printers-light.png">

### apply-sound-dark.png
<img src="settings/apply-sound-dark.png" width="720" alt="apply-sound-dark.png">

### apply-sound-glass.png
<img src="settings/apply-sound-glass.png" width="720" alt="apply-sound-glass.png">

### apply-sound-light.png
<img src="settings/apply-sound-light.png" width="720" alt="apply-sound-light.png">

### apply-time-dark.png
<img src="settings/apply-time-dark.png" width="720" alt="apply-time-dark.png">

### apply-time-glass.png
<img src="settings/apply-time-glass.png" width="720" alt="apply-time-glass.png">

### apply-time-light.png
<img src="settings/apply-time-light.png" width="720" alt="apply-time-light.png">

### crabby-settings-bluetooth-glass.png
<img src="settings/crabby-settings-bluetooth-glass.png" width="720" alt="crabby-settings-bluetooth-glass.png">

### crabby-settings-confirm-glass.png
<img src="settings/crabby-settings-confirm-glass.png" width="720" alt="crabby-settings-confirm-glass.png">

### crabby-settings-power-light.png
<img src="settings/crabby-settings-power-light.png" width="720" alt="crabby-settings-power-light.png">

### crabby-settings-storage-dark.png
<img src="settings/crabby-settings-storage-dark.png" width="720" alt="crabby-settings-storage-dark.png">

### crabby-settings.png
<img src="settings/crabby-settings.png" width="720" alt="crabby-settings.png">

### current-settings.png
<img src="settings/current-settings.png" width="720" alt="current-settings.png">

### depth-accessibility-dark.png
<img src="settings/depth-accessibility-dark.png" width="720" alt="depth-accessibility-dark.png">

### depth-accessibility-glass.png
<img src="settings/depth-accessibility-glass.png" width="720" alt="depth-accessibility-glass.png">

### depth-accessibility-light.png
<img src="settings/depth-accessibility-light.png" width="720" alt="depth-accessibility-light.png">

### depth-display-dark.png
<img src="settings/depth-display-dark.png" width="720" alt="depth-display-dark.png">

### depth-display-glass.png
<img src="settings/depth-display-glass.png" width="720" alt="depth-display-glass.png">

### depth-display-light.png
<img src="settings/depth-display-light.png" width="720" alt="depth-display-light.png">

### depth-power-dark.png
<img src="settings/depth-power-dark.png" width="720" alt="depth-power-dark.png">

### depth-power-glass.png
<img src="settings/depth-power-glass.png" width="720" alt="depth-power-glass.png">

### depth-power-light.png
<img src="settings/depth-power-light.png" width="720" alt="depth-power-light.png">

### depth-privacy-dark.png
<img src="settings/depth-privacy-dark.png" width="720" alt="depth-privacy-dark.png">

### depth-privacy-glass.png
<img src="settings/depth-privacy-glass.png" width="720" alt="depth-privacy-glass.png">

### depth-privacy-light.png
<img src="settings/depth-privacy-light.png" width="720" alt="depth-privacy-light.png">

### depth-recovery-dark.png
<img src="settings/depth-recovery-dark.png" width="720" alt="depth-recovery-dark.png">

### depth-recovery-glass.png
<img src="settings/depth-recovery-glass.png" width="720" alt="depth-recovery-glass.png">

### depth-recovery-light.png
<img src="settings/depth-recovery-light.png" width="720" alt="depth-recovery-light.png">

### docs-crabby-settings.png
<img src="settings/docs-crabby-settings.png" width="720" alt="docs-crabby-settings.png">

### glass-settings.png
<img src="settings/glass-settings.png" width="720" alt="glass-settings.png">

### merge-shots-settings-dark.png
<img src="settings/merge-shots-settings-dark.png" width="720" alt="merge-shots-settings-dark.png">

### polish-settings.png
<img src="settings/polish-settings.png" width="720" alt="polish-settings.png">

### privacy-dark.png
<img src="settings/privacy-dark.png" width="720" alt="privacy-dark.png">

### settings-about.png
<img src="settings/settings-about.png" width="720" alt="settings-about.png">

### settings-accessibility-dark.png
<img src="settings/settings-accessibility-dark.png" width="720" alt="settings-accessibility-dark.png">

### settings-dark.png
<img src="settings/settings-dark.png" width="720" alt="settings-dark.png">

### settings-glass.png
<img src="settings/settings-glass.png" width="720" alt="settings-glass.png">

### settings-gpu.png
<img src="settings/settings-gpu.png" width="720" alt="settings-gpu.png">

### settings-light.png
<img src="settings/settings-light.png" width="720" alt="settings-light.png">

### settings-nearby.png
<img src="settings/settings-nearby.png" width="720" alt="settings-nearby.png">

### settings-system.png
<img src="settings/settings-system.png" width="720" alt="settings-system.png">

### settings-time-language-dark.png
<img src="settings/settings-time-language-dark.png" width="720" alt="settings-time-language-dark.png">

### settings-time-language-glass.png
<img src="settings/settings-time-language-glass.png" width="720" alt="settings-time-language-glass.png">

### settings-time-language-light.png
<img src="settings/settings-time-language-light.png" width="720" alt="settings-time-language-light.png">

### settings.png
<img src="settings/settings.png" width="720" alt="settings.png">

## shell/calendar

Shell calendar flyout (Light/Dark/Glass)

### calendar-dark.png
<img src="shell/calendar/calendar-dark.png" width="720" alt="calendar-dark.png">

### calendar-glass.png
<img src="shell/calendar/calendar-glass.png" width="720" alt="calendar-glass.png">

### calendar-light.png
<img src="shell/calendar/calendar-light.png" width="720" alt="calendar-light.png">

## shell/desktop-taskbar

Desktop, taskbar, tray, utilities and toasts

### clock-menu-dark.png
<img src="shell/desktop-taskbar/clock-menu-dark.png" width="720" alt="clock-menu-dark.png">

### crabby-screenshot-20261215-233136.png
<img src="shell/desktop-taskbar/crabby-screenshot-20261215-233136.png" width="720" alt="crabby-screenshot-20261215-233136.png">

### crabby-shell-calculator.png
<img src="shell/desktop-taskbar/crabby-shell-calculator.png" width="720" alt="crabby-shell-calculator.png">

### crabby-shell-tasks.png
<img src="shell/desktop-taskbar/crabby-shell-tasks.png" width="720" alt="crabby-shell-tasks.png">

### crabby-shell.png
<img src="shell/desktop-taskbar/crabby-shell.png" width="720" alt="crabby-shell.png">

### dark-utilities.png
<img src="shell/desktop-taskbar/dark-utilities.png" width="720" alt="dark-utilities.png">

### desktop-context-menu-dark.png
<img src="shell/desktop-taskbar/desktop-context-menu-dark.png" width="720" alt="desktop-context-menu-dark.png">

### desktop-context-menu-glass.png
<img src="shell/desktop-taskbar/desktop-context-menu-glass.png" width="720" alt="desktop-context-menu-glass.png">

### desktop-context-menu-light.png
<img src="shell/desktop-taskbar/desktop-context-menu-light.png" width="720" alt="desktop-context-menu-light.png">

### desktop-entry-menu-dark.png
<img src="shell/desktop-taskbar/desktop-entry-menu-dark.png" width="720" alt="desktop-entry-menu-dark.png">

### desktop-widgets-dark.png
<img src="shell/desktop-taskbar/desktop-widgets-dark.png" width="720" alt="desktop-widgets-dark.png">

### desktop-widgets-glass.png
<img src="shell/desktop-taskbar/desktop-widgets-glass.png" width="720" alt="desktop-widgets-glass.png">

### desktop-widgets-light.png
<img src="shell/desktop-taskbar/desktop-widgets-light.png" width="720" alt="desktop-widgets-light.png">

### desktop.png
<img src="shell/desktop-taskbar/desktop.png" width="720" alt="desktop.png">

### glass-utilities.png
<img src="shell/desktop-taskbar/glass-utilities.png" width="720" alt="glass-utilities.png">

### light-utilities.png
<img src="shell/desktop-taskbar/light-utilities.png" width="720" alt="light-utilities.png">

### overnight4-shell-desktop-dark.png
<img src="shell/desktop-taskbar/overnight4-shell-desktop-dark.png" width="720" alt="overnight4-shell-desktop-dark.png">

### overnight4-shell-desktop-glass.png
<img src="shell/desktop-taskbar/overnight4-shell-desktop-glass.png" width="720" alt="overnight4-shell-desktop-glass.png">

### overnight4-shell-desktop-light.png
<img src="shell/desktop-taskbar/overnight4-shell-desktop-light.png" width="720" alt="overnight4-shell-desktop-light.png">

### shell-settings-dark.png
<img src="shell/desktop-taskbar/shell-settings-dark.png" width="720" alt="shell-settings-dark.png">

### shell-settings-glass.png
<img src="shell/desktop-taskbar/shell-settings-glass.png" width="720" alt="shell-settings-glass.png">

### shell-settings-light.png
<img src="shell/desktop-taskbar/shell-settings-light.png" width="720" alt="shell-settings-light.png">

### shell-suite-dark.png
<img src="shell/desktop-taskbar/shell-suite-dark.png" width="720" alt="shell-suite-dark.png">

### shell-suite-glass.png
<img src="shell/desktop-taskbar/shell-suite-glass.png" width="720" alt="shell-suite-glass.png">

### shell-suite-light.png
<img src="shell/desktop-taskbar/shell-suite-light.png" width="720" alt="shell-suite-light.png">

### shell.png
<img src="shell/desktop-taskbar/shell.png" width="720" alt="shell.png">

### taskbar-tooltip-dark.png
<img src="shell/desktop-taskbar/taskbar-tooltip-dark.png" width="720" alt="taskbar-tooltip-dark.png">

### toast-crop.png
<img src="shell/desktop-taskbar/toast-crop.png" width="720" alt="toast-crop.png">

## shell/launcher

Start/launcher (Windows, Linux and Crabby styles) and suite tiles

### launcher-crabby-glass.png
<img src="shell/launcher/launcher-crabby-glass.png" width="720" alt="launcher-crabby-glass.png">

### launcher-dark.png
<img src="shell/launcher/launcher-dark.png" width="720" alt="launcher-dark.png">

### launcher-glass.png
<img src="shell/launcher/launcher-glass.png" width="720" alt="launcher-glass.png">

### launcher-light.png
<img src="shell/launcher/launcher-light.png" width="720" alt="launcher-light.png">

### launcher-overnight3-dark.png
<img src="shell/launcher/launcher-overnight3-dark.png" width="720" alt="launcher-overnight3-dark.png">

### launcher-overnight3-glass.png
<img src="shell/launcher/launcher-overnight3-glass.png" width="720" alt="launcher-overnight3-glass.png">

### launcher-overnight3-light.png
<img src="shell/launcher/launcher-overnight3-light.png" width="720" alt="launcher-overnight3-light.png">

### merge-shots-launcher-dark.png
<img src="shell/launcher/merge-shots-launcher-dark.png" width="720" alt="merge-shots-launcher-dark.png">

### merge-shots-launcher-glass.png
<img src="shell/launcher/merge-shots-launcher-glass.png" width="720" alt="merge-shots-launcher-glass.png">

### merge-shots-launcher-light.png
<img src="shell/launcher/merge-shots-launcher-light.png" width="720" alt="merge-shots-launcher-light.png">

### overnight4-shell-launcher-dark.png
<img src="shell/launcher/overnight4-shell-launcher-dark.png" width="720" alt="overnight4-shell-launcher-dark.png">

### overnight4-shell-launcher-glass.png
<img src="shell/launcher/overnight4-shell-launcher-glass.png" width="720" alt="overnight4-shell-launcher-glass.png">

### overnight4-shell-launcher-light.png
<img src="shell/launcher/overnight4-shell-launcher-light.png" width="720" alt="overnight4-shell-launcher-light.png">

### shell-launcher-dark.png
<img src="shell/launcher/shell-launcher-dark.png" width="720" alt="shell-launcher-dark.png">

### shell-launcher-glass.png
<img src="shell/launcher/shell-launcher-glass.png" width="720" alt="shell-launcher-glass.png">

### shell-launcher-light.png
<img src="shell/launcher/shell-launcher-light.png" width="720" alt="shell-launcher-light.png">

## shell/login-lock

Login greeter and lock screen (preview)

### launcher-dark.png
<img src="shell/login-lock/launcher-dark.png" width="720" alt="launcher-dark.png">

### launcher-glass.png
<img src="shell/login-lock/launcher-glass.png" width="720" alt="launcher-glass.png">

### launcher-light.png
<img src="shell/login-lock/launcher-light.png" width="720" alt="launcher-light.png">

### lock-dark-error.png
<img src="shell/login-lock/lock-dark-error.png" width="720" alt="lock-dark-error.png">

### lock-dark-locked.png
<img src="shell/login-lock/lock-dark-locked.png" width="720" alt="lock-dark-locked.png">

### lock-dark-lockout.png
<img src="shell/login-lock/lock-dark-lockout.png" width="720" alt="lock-dark-lockout.png">

### lock-dark-password.png
<img src="shell/login-lock/lock-dark-password.png" width="720" alt="lock-dark-password.png">

### lock-dark-pin.png
<img src="shell/login-lock/lock-dark-pin.png" width="720" alt="lock-dark-pin.png">

### lock-dark.png
<img src="shell/login-lock/lock-dark.png" width="720" alt="lock-dark.png">

### lock-error-dark.png
<img src="shell/login-lock/lock-error-dark.png" width="720" alt="lock-error-dark.png">

### lock-glass-error.png
<img src="shell/login-lock/lock-glass-error.png" width="720" alt="lock-glass-error.png">

### lock-glass-locked.png
<img src="shell/login-lock/lock-glass-locked.png" width="720" alt="lock-glass-locked.png">

### lock-glass-lockout.png
<img src="shell/login-lock/lock-glass-lockout.png" width="720" alt="lock-glass-lockout.png">

### lock-glass-password.png
<img src="shell/login-lock/lock-glass-password.png" width="720" alt="lock-glass-password.png">

### lock-glass-pin.png
<img src="shell/login-lock/lock-glass-pin.png" width="720" alt="lock-glass-pin.png">

### lock-glass.png
<img src="shell/login-lock/lock-glass.png" width="720" alt="lock-glass.png">

### lock-light-error.png
<img src="shell/login-lock/lock-light-error.png" width="720" alt="lock-light-error.png">

### lock-light-locked.png
<img src="shell/login-lock/lock-light-locked.png" width="720" alt="lock-light-locked.png">

### lock-light-lockout.png
<img src="shell/login-lock/lock-light-lockout.png" width="720" alt="lock-light-lockout.png">

### lock-light-password.png
<img src="shell/login-lock/lock-light-password.png" width="720" alt="lock-light-password.png">

### lock-light-pin.png
<img src="shell/login-lock/lock-light-pin.png" width="720" alt="lock-light-pin.png">

### lock-light.png
<img src="shell/login-lock/lock-light.png" width="720" alt="lock-light.png">

### login-dark-error.png
<img src="shell/login-lock/login-dark-error.png" width="720" alt="login-dark-error.png">

### login-dark-greeter.png
<img src="shell/login-lock/login-dark-greeter.png" width="720" alt="login-dark-greeter.png">

### login-dark-lockout.png
<img src="shell/login-lock/login-dark-lockout.png" width="720" alt="login-dark-lockout.png">

### login-dark-password.png
<img src="shell/login-lock/login-dark-password.png" width="720" alt="login-dark-password.png">

### login-dark-pin.png
<img src="shell/login-lock/login-dark-pin.png" width="720" alt="login-dark-pin.png">

### login-dark.png
<img src="shell/login-lock/login-dark.png" width="720" alt="login-dark.png">

### login-error-dark.png
<img src="shell/login-lock/login-error-dark.png" width="720" alt="login-error-dark.png">

### login-glass-error.png
<img src="shell/login-lock/login-glass-error.png" width="720" alt="login-glass-error.png">

### login-glass-greeter.png
<img src="shell/login-lock/login-glass-greeter.png" width="720" alt="login-glass-greeter.png">

### login-glass-lockout.png
<img src="shell/login-lock/login-glass-lockout.png" width="720" alt="login-glass-lockout.png">

### login-glass-password.png
<img src="shell/login-lock/login-glass-password.png" width="720" alt="login-glass-password.png">

### login-glass-pin.png
<img src="shell/login-lock/login-glass-pin.png" width="720" alt="login-glass-pin.png">

### login-glass.png
<img src="shell/login-lock/login-glass.png" width="720" alt="login-glass.png">

### login-light-error.png
<img src="shell/login-lock/login-light-error.png" width="720" alt="login-light-error.png">

### login-light-greeter.png
<img src="shell/login-lock/login-light-greeter.png" width="720" alt="login-light-greeter.png">

### login-light-lockout.png
<img src="shell/login-lock/login-light-lockout.png" width="720" alt="login-light-lockout.png">

### login-light-password.png
<img src="shell/login-lock/login-light-password.png" width="720" alt="login-light-password.png">

### login-light-pin.png
<img src="shell/login-lock/login-light-pin.png" width="720" alt="login-light-pin.png">

### login-light.png
<img src="shell/login-lock/login-light.png" width="720" alt="login-light.png">

### login-signed-in.png
<img src="shell/login-lock/login-signed-in.png" width="720" alt="login-signed-in.png">

### shell-dark-quick.png
<img src="shell/login-lock/shell-dark-quick.png" width="720" alt="shell-dark-quick.png">

### shell-dark-security.png
<img src="shell/login-lock/shell-dark-security.png" width="720" alt="shell-dark-security.png">

### shell-glass-quick.png
<img src="shell/login-lock/shell-glass-quick.png" width="720" alt="shell-glass-quick.png">

### shell-glass-security.png
<img src="shell/login-lock/shell-glass-security.png" width="720" alt="shell-glass-security.png">

### shell-light-quick.png
<img src="shell/login-lock/shell-light-quick.png" width="720" alt="shell-light-quick.png">

### shell-light-security.png
<img src="shell/login-lock/shell-light-security.png" width="720" alt="shell-light-security.png">

## shell/notifications

Notification center

### crabby-shell-notifications.png
<img src="shell/notifications/crabby-shell-notifications.png" width="720" alt="crabby-shell-notifications.png">

### dark-notifications.png
<img src="shell/notifications/dark-notifications.png" width="720" alt="dark-notifications.png">

### glass-notifications.png
<img src="shell/notifications/glass-notifications.png" width="720" alt="glass-notifications.png">

### light-notifications.png
<img src="shell/notifications/light-notifications.png" width="720" alt="light-notifications.png">

### notifications-dark.png
<img src="shell/notifications/notifications-dark.png" width="720" alt="notifications-dark.png">

### notifications-glass.png
<img src="shell/notifications/notifications-glass.png" width="720" alt="notifications-glass.png">

### notifications-light.png
<img src="shell/notifications/notifications-light.png" width="720" alt="notifications-light.png">

### overnight4-shell-notifications-dark.png
<img src="shell/notifications/overnight4-shell-notifications-dark.png" width="720" alt="overnight4-shell-notifications-dark.png">

### overnight4-shell-notifications-glass.png
<img src="shell/notifications/overnight4-shell-notifications-glass.png" width="720" alt="overnight4-shell-notifications-glass.png">

### overnight4-shell-notifications-light.png
<img src="shell/notifications/overnight4-shell-notifications-light.png" width="720" alt="overnight4-shell-notifications-light.png">

## shell/quick-settings

Quick Settings panel

### dark-quick.png
<img src="shell/quick-settings/dark-quick.png" width="720" alt="dark-quick.png">

### glass-quick.png
<img src="shell/quick-settings/glass-quick.png" width="720" alt="glass-quick.png">

### light-quick.png
<img src="shell/quick-settings/light-quick.png" width="720" alt="light-quick.png">

### quicksettings-overnight3-dark.png
<img src="shell/quick-settings/quicksettings-overnight3-dark.png" width="720" alt="quicksettings-overnight3-dark.png">

### quicksettings-overnight3-glass.png
<img src="shell/quick-settings/quicksettings-overnight3-glass.png" width="720" alt="quicksettings-overnight3-glass.png">

### quicksettings-overnight3-light.png
<img src="shell/quick-settings/quicksettings-overnight3-light.png" width="720" alt="quicksettings-overnight3-light.png">

### shell-quick-dark.png
<img src="shell/quick-settings/shell-quick-dark.png" width="720" alt="shell-quick-dark.png">

### shell-quick-glass.png
<img src="shell/quick-settings/shell-quick-glass.png" width="720" alt="shell-quick-glass.png">

### shell-quick-light.png
<img src="shell/quick-settings/shell-quick-light.png" width="720" alt="shell-quick-light.png">

## shell/search

Shell search overlay

### search-dark.png
<img src="shell/search/search-dark.png" width="720" alt="search-dark.png">

### search-glass.png
<img src="shell/search/search-glass.png" width="720" alt="search-glass.png">

### search-light.png
<img src="shell/search/search-light.png" width="720" alt="search-light.png">

## shell/widgets

Desktop widgets board and configuration

### launcher-widgets-dark.png
<img src="shell/widgets/launcher-widgets-dark.png" width="720" alt="launcher-widgets-dark.png">

### launcher-widgets-glass.png
<img src="shell/widgets/launcher-widgets-glass.png" width="720" alt="launcher-widgets-glass.png">

### launcher-widgets-light.png
<img src="shell/widgets/launcher-widgets-light.png" width="720" alt="launcher-widgets-light.png">

### shell-desktop-dark.png
<img src="shell/widgets/shell-desktop-dark.png" width="720" alt="shell-desktop-dark.png">

### shell-desktop-glass.png
<img src="shell/widgets/shell-desktop-glass.png" width="720" alt="shell-desktop-glass.png">

### shell-desktop-light.png
<img src="shell/widgets/shell-desktop-light.png" width="720" alt="shell-desktop-light.png">

### suite-polish-shots-widgets-dark.png
<img src="shell/widgets/suite-polish-shots-widgets-dark.png" width="720" alt="suite-polish-shots-widgets-dark.png">

### suite-polish-shots-widgets-glass.png
<img src="shell/widgets/suite-polish-shots-widgets-glass.png" width="720" alt="suite-polish-shots-widgets-glass.png">

### suite-polish-shots-widgets-light.png
<img src="shell/widgets/suite-polish-shots-widgets-light.png" width="720" alt="suite-polish-shots-widgets-light.png">

### widgets-add-dark.png
<img src="shell/widgets/widgets-add-dark.png" width="720" alt="widgets-add-dark.png">

### widgets-add-glass.png
<img src="shell/widgets/widgets-add-glass.png" width="720" alt="widgets-add-glass.png">

### widgets-add-light.png
<img src="shell/widgets/widgets-add-light.png" width="720" alt="widgets-add-light.png">

### widgets-board-dark.png
<img src="shell/widgets/widgets-board-dark.png" width="720" alt="widgets-board-dark.png">

### widgets-board-glass.png
<img src="shell/widgets/widgets-board-glass.png" width="720" alt="widgets-board-glass.png">

### widgets-board-light.png
<img src="shell/widgets/widgets-board-light.png" width="720" alt="widgets-board-light.png">

### widgets-configure-dark.png
<img src="shell/widgets/widgets-configure-dark.png" width="720" alt="widgets-configure-dark.png">

### widgets-configure-glass.png
<img src="shell/widgets/widgets-configure-glass.png" width="720" alt="widgets-configure-glass.png">

### widgets-configure-light.png
<img src="shell/widgets/widgets-configure-light.png" width="720" alt="widgets-configure-light.png">

### widgets-confirm-dark.png
<img src="shell/widgets/widgets-confirm-dark.png" width="720" alt="widgets-confirm-dark.png">

### widgets-confirm-glass.png
<img src="shell/widgets/widgets-confirm-glass.png" width="720" alt="widgets-confirm-glass.png">

### widgets-confirm-light.png
<img src="shell/widgets/widgets-confirm-light.png" width="720" alt="widgets-confirm-light.png">

### widgets-dark.png
<img src="shell/widgets/widgets-dark.png" width="720" alt="widgets-dark.png">

### widgets-edit-dark.png
<img src="shell/widgets/widgets-edit-dark.png" width="720" alt="widgets-edit-dark.png">

### widgets-edit-glass.png
<img src="shell/widgets/widgets-edit-glass.png" width="720" alt="widgets-edit-glass.png">

### widgets-edit-light.png
<img src="shell/widgets/widgets-edit-light.png" width="720" alt="widgets-edit-light.png">

### widgets-glass.png
<img src="shell/widgets/widgets-glass.png" width="720" alt="widgets-glass.png">

### widgets-light.png
<img src="shell/widgets/widgets-light.png" width="720" alt="widgets-light.png">

### widgets-notes.png
<img src="shell/widgets/widgets-notes.png" width="720" alt="widgets-notes.png">

## shell/window-management

Window tiling, overview, Alt-Tab and snap

### dark-alttab.png
<img src="shell/window-management/dark-alttab.png" width="720" alt="dark-alttab.png">

### glass-alttab.png
<img src="shell/window-management/glass-alttab.png" width="720" alt="glass-alttab.png">

### launcher-windows-dark.png
<img src="shell/window-management/launcher-windows-dark.png" width="720" alt="launcher-windows-dark.png">

### light-alttab.png
<img src="shell/window-management/light-alttab.png" width="720" alt="light-alttab.png">

### overnight4-wm-snap-dark.png
<img src="shell/window-management/overnight4-wm-snap-dark.png" width="720" alt="overnight4-wm-snap-dark.png">

### overnight4-wm-snap-glass.png
<img src="shell/window-management/overnight4-wm-snap-glass.png" width="720" alt="overnight4-wm-snap-glass.png">

### overnight4-wm-snap-light.png
<img src="shell/window-management/overnight4-wm-snap-light.png" width="720" alt="overnight4-wm-snap-light.png">

### overnight4-wm-tiling-dark.png
<img src="shell/window-management/overnight4-wm-tiling-dark.png" width="720" alt="overnight4-wm-tiling-dark.png">

### overnight4-wm-tiling-glass.png
<img src="shell/window-management/overnight4-wm-tiling-glass.png" width="720" alt="overnight4-wm-tiling-glass.png">

### overnight4-wm-tiling-light.png
<img src="shell/window-management/overnight4-wm-tiling-light.png" width="720" alt="overnight4-wm-tiling-light.png">

### windows-fixes.png
<img src="shell/window-management/windows-fixes.png" width="720" alt="windows-fixes.png">

### wm-alttab-dark.png
<img src="shell/window-management/wm-alttab-dark.png" width="720" alt="wm-alttab-dark.png">

### wm-alttab-glass.png
<img src="shell/window-management/wm-alttab-glass.png" width="720" alt="wm-alttab-glass.png">

### wm-alttab-light.png
<img src="shell/window-management/wm-alttab-light.png" width="720" alt="wm-alttab-light.png">

### wm-alttab.png
<img src="shell/window-management/wm-alttab.png" width="720" alt="wm-alttab.png">

### wm-dark.png
<img src="shell/window-management/wm-dark.png" width="720" alt="wm-dark.png">

### wm-glass.png
<img src="shell/window-management/wm-glass.png" width="720" alt="wm-glass.png">

### wm-light.png
<img src="shell/window-management/wm-light.png" width="720" alt="wm-light.png">

### wm-overview-dark.png
<img src="shell/window-management/wm-overview-dark.png" width="720" alt="wm-overview-dark.png">

### wm-overview-glass.png
<img src="shell/window-management/wm-overview-glass.png" width="720" alt="wm-overview-glass.png">

### wm-overview-light.png
<img src="shell/window-management/wm-overview-light.png" width="720" alt="wm-overview-light.png">

### wm-snap-dark.png
<img src="shell/window-management/wm-snap-dark.png" width="720" alt="wm-snap-dark.png">

### wm-snap-glass.png
<img src="shell/window-management/wm-snap-glass.png" width="720" alt="wm-snap-glass.png">

### wm-snap-light.png
<img src="shell/window-management/wm-snap-light.png" width="720" alt="wm-snap-light.png">

### wm-tiling-dark.png
<img src="shell/window-management/wm-tiling-dark.png" width="720" alt="wm-tiling-dark.png">

### wm-tiling-glass.png
<img src="shell/window-management/wm-tiling-glass.png" width="720" alt="wm-tiling-glass.png">

### wm-tiling-light.png
<img src="shell/window-management/wm-tiling-light.png" width="720" alt="wm-tiling-light.png">

## system/disk-management

Disk Management: real kernel health signals from sysfs (device state, NVMe firmware/transport, block I/O counters), explicitly no SMART verdict.

### disk-management-health-signals-dark.png
<img src="system/disk-management/disk-management-health-signals-dark.png" width="720" alt="disk-management-health-signals-dark.png">

### disk-management-health-signals-glass.png
<img src="system/disk-management/disk-management-health-signals-glass.png" width="720" alt="disk-management-health-signals-glass.png">

### disk-management-health-signals-light.png
<img src="system/disk-management/disk-management-health-signals-light.png" width="720" alt="disk-management-health-signals-light.png">

## system/first-boot

First-boot (OOBE) wizard for Crabby Linux: welcome, appearance, default apps, privacy (telemetry locked off, agent access deny-by-default), updates, done. Runs once per home; prototype dry-run, no disk writes.

### first-boot-appearance-dark.png
<img src="system/first-boot/first-boot-appearance-dark.png" width="720" alt="first-boot-appearance-dark.png">

### first-boot-appearance-glass.png
<img src="system/first-boot/first-boot-appearance-glass.png" width="720" alt="first-boot-appearance-glass.png">

### first-boot-appearance-light.png
<img src="system/first-boot/first-boot-appearance-light.png" width="720" alt="first-boot-appearance-light.png">

### first-boot-defaults-dark.png
<img src="system/first-boot/first-boot-defaults-dark.png" width="720" alt="first-boot-defaults-dark.png">

### first-boot-defaults-glass.png
<img src="system/first-boot/first-boot-defaults-glass.png" width="720" alt="first-boot-defaults-glass.png">

### first-boot-defaults-light.png
<img src="system/first-boot/first-boot-defaults-light.png" width="720" alt="first-boot-defaults-light.png">

### first-boot-done-dark.png
<img src="system/first-boot/first-boot-done-dark.png" width="720" alt="first-boot-done-dark.png">

### first-boot-done-glass.png
<img src="system/first-boot/first-boot-done-glass.png" width="720" alt="first-boot-done-glass.png">

### first-boot-done-light.png
<img src="system/first-boot/first-boot-done-light.png" width="720" alt="first-boot-done-light.png">

### first-boot-privacy-dark.png
<img src="system/first-boot/first-boot-privacy-dark.png" width="720" alt="first-boot-privacy-dark.png">

### first-boot-privacy-glass.png
<img src="system/first-boot/first-boot-privacy-glass.png" width="720" alt="first-boot-privacy-glass.png">

### first-boot-privacy-light.png
<img src="system/first-boot/first-boot-privacy-light.png" width="720" alt="first-boot-privacy-light.png">

### first-boot-updates-dark.png
<img src="system/first-boot/first-boot-updates-dark.png" width="720" alt="first-boot-updates-dark.png">

### first-boot-updates-glass.png
<img src="system/first-boot/first-boot-updates-glass.png" width="720" alt="first-boot-updates-glass.png">

### first-boot-updates-light.png
<img src="system/first-boot/first-boot-updates-light.png" width="720" alt="first-boot-updates-light.png">

### first-boot-welcome-dark.png
<img src="system/first-boot/first-boot-welcome-dark.png" width="720" alt="first-boot-welcome-dark.png">

### first-boot-welcome-glass.png
<img src="system/first-boot/first-boot-welcome-glass.png" width="720" alt="first-boot-welcome-glass.png">

### first-boot-welcome-light.png
<img src="system/first-boot/first-boot-welcome-light.png" width="720" alt="first-boot-welcome-light.png">

## system/security

Security Center: kernel-hardening check from real /proc/sys + /sys/kernel/security readouts (ASLR, kptr/dmesg restrictions, unprivileged BPF, ptrace scope, lockdown, LSM).

### security-kernel-hardening-dark.png
<img src="system/security/security-kernel-hardening-dark.png" width="720" alt="security-kernel-hardening-dark.png">

### security-kernel-hardening-glass.png
<img src="system/security/security-kernel-hardening-glass.png" width="720" alt="security-kernel-hardening-glass.png">

### security-kernel-hardening-light.png
<img src="system/security/security-kernel-hardening-light.png" width="720" alt="security-kernel-hardening-light.png">

## system/task-manager

Task Manager: Linux PSI stall pressure (cpu/mem/io avg10) in the System card, per-process storage I/O totals and open FD count in the detail line.

### task-manager-pressure-io-dark.png
<img src="system/task-manager/task-manager-pressure-io-dark.png" width="720" alt="task-manager-pressure-io-dark.png">

### task-manager-pressure-io-glass.png
<img src="system/task-manager/task-manager-pressure-io-glass.png" width="720" alt="task-manager-pressure-io-glass.png">

### task-manager-pressure-io-light.png
<img src="system/task-manager/task-manager-pressure-io-light.png" width="720" alt="task-manager-pressure-io-light.png">
