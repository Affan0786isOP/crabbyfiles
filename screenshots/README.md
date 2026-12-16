# Crabby Screenshots

Every CrabbyFiles / Crabby suite / Crabby shell screenshot captured during development, organized by OS function so anyone can review the current state of each surface. Light, Dark and Glass theme variants are included where they were captured.

**426 screenshots.** Suite app shots were re-rendered for the v0.2.0 packaging prep (35 apps x Light/Dark/Glass via `tools/render-suite-screenshots.sh`, now including agent-host and the installer prototype); unchanged renders are byte-identical. Exact duplicates were removed by content hash. Oversized uncompressed framebuffer dumps were palette-quantized to keep the repository lean, with no visible change at review size.

## Index

- [accessibility-i18n](#accessibility-i18n) — 11 shots. Accessibility themes and internationalization (Arabic, Spanish, Hindi, Portuguese, Chinese, Korean, Italian)
- [apps/agent-host](#appsagent-host) — 3 shots. Crabby Agent Host approval window (Light/Dark/Glass)
- [apps/archive](#appsarchive) — 3 shots. Crabby Archive manager
- [apps/backup](#appsbackup) — 3 shots. Crabby Backup
- [apps/browser](#appsbrowser) — 20 shots. Crabby Browser engine, reader and JavaScript pages
- [apps/calculator](#appscalculator) — 3 shots. Crabby Calculator
- [apps/calendar](#appscalendar) — 3 shots. Crabby Calendar
- [apps/clipboard](#appsclipboard) — 3 shots. Crabby Clipboard history
- [apps/clock](#appsclock) — 3 shots. Crabby Clock
- [apps/devmgr](#appsdevmgr) — 3 shots. Crabby Device Manager
- [apps/diskmgr](#appsdiskmgr) — 3 shots. Crabby Disk Management
- [apps/eventviewer](#appseventviewer) — 3 shots. Crabby Event Viewer
- [apps/firewall](#appsfirewall) — 3 shots. Crabby Firewall
- [apps/image-viewer](#appsimageviewer) — 6 shots. Crabby Image Viewer and EXIF
- [apps/installer](#appsinstaller) — 3 shots. Crabby Installer prototype (dry-run, Light/Dark/Glass)
- [apps/launcher](#appslauncher) — 3 shots. Crabby Launcher
- [apps/lock](#appslock) — 3 shots. Crabby Lock screen
- [apps/login](#appslogin) — 3 shots. Crabby Login greeter
- [apps/mail](#appsmail) — 10 shots. Crabby Mail inbox, compose and account setup
- [apps/media](#appsmedia) — 6 shots. Crabby Media player
- [apps/notes](#appsnotes) — 3 shots. Crabby Notes
- [apps/notifications](#appsnotifications) — 3 shots. Crabby Notifications center
- [apps/paint](#appspaint) — 3 shots. Crabby Paint
- [apps/pdf](#appspdf) — 3 shots. Crabby PDF reader
- [apps/quicksettings](#appsquicksettings) — 3 shots. Crabby Quick Settings
- [apps/recovery](#appsrecovery) — 3 shots. Crabby Recovery
- [apps/search](#appssearch) — 3 shots. Crabby Search
- [apps/security](#appssecurity) — 6 shots. Crabby Security Center
- [apps/services](#appsservices) — 3 shots. Crabby Services
- [apps/shell](#appsshell) — 3 shots. Crabby Shell desktop
- [apps/store](#appsstore) — 6 shots. Crabby Store
- [apps/task-manager](#appstaskmanager) — 3 shots. Crabby Task Manager
- [apps/terminal](#appsterminal) — 5 shots. Crabby Terminal
- [apps/text-editor](#appstexteditor) — 4 shots. Crabby Text Editor
- [apps/widgets](#appswidgets) — 3 shots. Crabby Widgets board
- [apps/wm](#appswm) — 3 shots. Crabby Window Management
- [compatibility](#compatibility) — 3 shots. Proton/Wine detection, learned launch plan, seamless VM (Light/Dark/Glass)
- [density](#density) — 24 shots. Size/density presets (Compact/Default/Spacious/Large) x Light/Dark/Glass, desktop + Settings sliders
- [file-explorer/archive](#file-explorerarchive) — 4 shots. Archive browsing, creation and compression
- [file-explorer/file-operations](#file-explorerfile-operations) — 4 shots. Copy/move progress, conflicts, organize and compare
- [file-explorer/first-run-wizard](#file-explorerfirst-run-wizard) — 4 shots. First-run setup wizard
- [file-explorer/nearby-sharing](#file-explorernearby-sharing) — 3 shots. Nearby sharing, pairing PIN/QR and incoming transfers
- [file-explorer/network](#file-explorernetwork) — 3 shots. Network locations, SMB/WebDAV dialogs and listings
- [file-explorer/plugins](#file-explorerplugins) — 3 shots. Plugin loading and execution
- [file-explorer/properties](#file-explorerproperties) — 4 shots. File properties: general, details, hashes, permissions
- [file-explorer/search](#file-explorersearch) — 3 shots. File search, content search and command palette
- [file-explorer/tags-collections](#file-explorertags-collections) — 6 shots. Tags, collections, shelf and pinned items
- [file-explorer/updates-recovery](#file-explorerupdates-recovery) — 3 shots. Update prompts and crash recovery
- [file-explorer/views-themes](#file-explorerviews-themes) — 16 shots. File Explorer views, themes (Light/Dark/Glass), grid thumbnails, preview handlers, gallery, columns, selection and menus
- [history](#history) — 13 shots. Early development slices and polish iterations, kept for history
- [qa-contact-sheets](#qa-contact-sheets) — 4 shots. QA contact sheets grouping many screens
- [settings](#settings) — 39 shots. Settings / Control Center categories and confirmations
- [shell/desktop-taskbar](#shelldesktop-taskbar) — 17 shots. Desktop, taskbar, tray, utilities and toasts
- [shell/launcher](#shelllauncher) — 10 shots. Start/launcher (Windows, Linux and Crabby styles) and suite tiles
- [shell/login-lock](#shelllogin-lock) — 43 shots. Login greeter and lock screen (preview)
- [shell/notifications](#shellnotifications) — 7 shots. Notification center
- [shell/quick-settings](#shellquick-settings) — 6 shots. Quick Settings panel
- [shell/search](#shellsearch) — 3 shots. Shell search overlay
- [shell/widgets](#shellwidgets) — 28 shots. Desktop widgets board and configuration
- [shell/window-management](#shellwindow-management) — 21 shots. Window tiling, overview, Alt-Tab and snap
- [system/disk-management](#systemdisk-management) — 3 shots. Disk Management with kernel health signals (Light/Dark/Glass)
- [system/security](#systemsecurity) — 3 shots. Security Center with kernel-hardening check (Light/Dark/Glass)
- [system/task-manager](#systemtask-manager) — 3 shots. Task Manager with PSI stall + per-process I/O (Light/Dark/Glass)

## accessibility-i18n

Accessibility themes and internationalization (Arabic, Spanish, Hindi, Portuguese, Chinese, Korean, Italian; hi/pt/zh/ko/it are partial core catalogs)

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

### archive-dark.png
<img src="apps/archive/archive-dark.png" width="720" alt="archive-dark.png">

### archive-glass.png
<img src="apps/archive/archive-glass.png" width="720" alt="archive-glass.png">

### archive-light.png
<img src="apps/archive/archive-light.png" width="720" alt="archive-light.png">

## apps/backup

Crabby Backup. Suite polish round 2: `backup-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh backup`.

### backup-dark.png
<img src="apps/backup/backup-dark.png" width="720" alt="backup-dark.png">

### backup-glass.png
<img src="apps/backup/backup-glass.png" width="720" alt="backup-glass.png">

### backup-light.png
<img src="apps/backup/backup-light.png" width="720" alt="backup-light.png">

## apps/browser

Crabby Browser engine, reader and JavaScript pages. Suite polish round 2: `browser-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh browser`.

### browser-dark.png
<img src="apps/browser/browser-dark.png" width="720" alt="browser-dark.png">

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

### browser-posfloat-dark.png
<img src="apps/browser/browser-posfloat-dark.png" width="720" alt="browser-posfloat-dark.png">

### browser-posfloat-glass.png
<img src="apps/browser/browser-posfloat-glass.png" width="720" alt="browser-posfloat-glass.png">

### browser-posfloat-light.png
<img src="apps/browser/browser-posfloat-light.png" width="720" alt="browser-posfloat-light.png">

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

### reader-glass.png
<img src="apps/browser/reader-glass.png" width="720" alt="reader-glass.png">

## apps/calculator

Crabby Calculator. Suite polish round 2: `calculator-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh calculator`.

### calculator-dark.png
<img src="apps/calculator/calculator-dark.png" width="720" alt="calculator-dark.png">

### calculator-glass.png
<img src="apps/calculator/calculator-glass.png" width="720" alt="calculator-glass.png">

### calculator-light.png
<img src="apps/calculator/calculator-light.png" width="720" alt="calculator-light.png">

## apps/calendar

Crabby Calendar. Suite polish round 2: `calendar-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh calendar`.

### calendar-dark.png
<img src="apps/calendar/calendar-dark.png" width="720" alt="calendar-dark.png">

### calendar-glass.png
<img src="apps/calendar/calendar-glass.png" width="720" alt="calendar-glass.png">

### calendar-light.png
<img src="apps/calendar/calendar-light.png" width="720" alt="calendar-light.png">

## apps/clipboard

Crabby Clipboard history. Suite polish round 2: `clipboard-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh clipboard`.

### clipboard-dark.png
<img src="apps/clipboard/clipboard-dark.png" width="720" alt="clipboard-dark.png">

### clipboard-glass.png
<img src="apps/clipboard/clipboard-glass.png" width="720" alt="clipboard-glass.png">

### clipboard-light.png
<img src="apps/clipboard/clipboard-light.png" width="720" alt="clipboard-light.png">

## apps/clock

Crabby Clock. Suite polish round 2: `clock-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh clock`.

### clock-dark.png
<img src="apps/clock/clock-dark.png" width="720" alt="clock-dark.png">

### clock-glass.png
<img src="apps/clock/clock-glass.png" width="720" alt="clock-glass.png">

### clock-light.png
<img src="apps/clock/clock-light.png" width="720" alt="clock-light.png">

## apps/devmgr

Crabby Device Manager. Suite polish round 2: `devmgr-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh devmgr`.

### devmgr-dark.png
<img src="apps/devmgr/devmgr-dark.png" width="720" alt="devmgr-dark.png">

### devmgr-glass.png
<img src="apps/devmgr/devmgr-glass.png" width="720" alt="devmgr-glass.png">

### devmgr-light.png
<img src="apps/devmgr/devmgr-light.png" width="720" alt="devmgr-light.png">

## apps/diskmgr

Crabby Disk Management. Suite polish round 2: `diskmgr-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh diskmgr`.

### diskmgr-dark.png
<img src="apps/diskmgr/diskmgr-dark.png" width="720" alt="diskmgr-dark.png">

### diskmgr-glass.png
<img src="apps/diskmgr/diskmgr-glass.png" width="720" alt="diskmgr-glass.png">

### diskmgr-light.png
<img src="apps/diskmgr/diskmgr-light.png" width="720" alt="diskmgr-light.png">

## apps/eventviewer

Crabby Event Viewer. Suite polish round 2: `eventviewer-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh eventviewer`.

### eventviewer-dark.png
<img src="apps/eventviewer/eventviewer-dark.png" width="720" alt="eventviewer-dark.png">

### eventviewer-glass.png
<img src="apps/eventviewer/eventviewer-glass.png" width="720" alt="eventviewer-glass.png">

### eventviewer-light.png
<img src="apps/eventviewer/eventviewer-light.png" width="720" alt="eventviewer-light.png">

## apps/firewall

Crabby Firewall. Suite polish round 2: `firewall-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh firewall`.

### firewall-dark.png
<img src="apps/firewall/firewall-dark.png" width="720" alt="firewall-dark.png">

### firewall-glass.png
<img src="apps/firewall/firewall-glass.png" width="720" alt="firewall-glass.png">

### firewall-light.png
<img src="apps/firewall/firewall-light.png" width="720" alt="firewall-light.png">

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

## apps/installer

Crabby Installer prototype welcome step (Calamares-style, dry-run only, demo data; Light/Dark/Glass).

### installer-dark.png
<img src="apps/installer/installer-dark.png" width="720" alt="installer-dark.png">

### installer-glass.png
<img src="apps/installer/installer-glass.png" width="720" alt="installer-glass.png">

### installer-light.png
<img src="apps/installer/installer-light.png" width="720" alt="installer-light.png">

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
### viewer-exif-dark.png
<img src="apps/image-viewer/viewer-exif-dark.png" width="720" alt="viewer-exif-dark.png">

### viewer-exif-glass.png
<img src="apps/image-viewer/viewer-exif-glass.png" width="720" alt="viewer-exif-glass.png">

### viewer-exif-light.png
<img src="apps/image-viewer/viewer-exif-light.png" width="720" alt="viewer-exif-light.png">

## apps/mail

Crabby Mail inbox, compose and account setup. Suite polish round 2: `mail-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh mail`.

### mail-account-dark.png
<img src="apps/mail/mail-account-dark.png" width="720" alt="mail-account-dark.png">

### mail-account-glass.png
<img src="apps/mail/mail-account-glass.png" width="720" alt="mail-account-glass.png">

### mail-account-light.png
<img src="apps/mail/mail-account-light.png" width="720" alt="mail-account-light.png">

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

## apps/media

Crabby Media player. Suite polish round 2: `media-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh media`.

### demo.png
<img src="apps/media/demo.png" width="720" alt="demo.png">

### media-dark.png
<img src="apps/media/media-dark.png" width="720" alt="media-dark.png">

### media-glass.png
<img src="apps/media/media-glass.png" width="720" alt="media-glass.png">

### media-light.png
<img src="apps/media/media-light.png" width="720" alt="media-light.png">

### real.png
<img src="apps/media/real.png" width="720" alt="real.png">

### real2-nowbar.png
<img src="apps/media/real2-nowbar.png" width="720" alt="real2-nowbar.png">

## apps/notes

Crabby Notes. Suite polish round 2: `notes-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh notes`.

### notes-dark.png
<img src="apps/notes/notes-dark.png" width="720" alt="notes-dark.png">

### notes-glass.png
<img src="apps/notes/notes-glass.png" width="720" alt="notes-glass.png">

### notes-light.png
<img src="apps/notes/notes-light.png" width="720" alt="notes-light.png">

## apps/notifications

Crabby Notifications center. Suite polish round 2: `notifications-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh notifications`.

### notifications-dark.png
<img src="apps/notifications/notifications-dark.png" width="720" alt="notifications-dark.png">

### notifications-glass.png
<img src="apps/notifications/notifications-glass.png" width="720" alt="notifications-glass.png">

### notifications-light.png
<img src="apps/notifications/notifications-light.png" width="720" alt="notifications-light.png">

## apps/paint

Crabby Paint. Suite polish round 2: `paint-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh paint`.

### paint-dark.png
<img src="apps/paint/paint-dark.png" width="720" alt="paint-dark.png">

### paint-glass.png
<img src="apps/paint/paint-glass.png" width="720" alt="paint-glass.png">

### paint-light.png
<img src="apps/paint/paint-light.png" width="720" alt="paint-light.png">

## apps/pdf

Crabby PDF reader. Suite polish round 2: `pdf-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh pdf`.

### pdf-dark.png
<img src="apps/pdf/pdf-dark.png" width="720" alt="pdf-dark.png">

### pdf-glass.png
<img src="apps/pdf/pdf-glass.png" width="720" alt="pdf-glass.png">

### pdf-light.png
<img src="apps/pdf/pdf-light.png" width="720" alt="pdf-light.png">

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

### recovery-dark.png
<img src="apps/recovery/recovery-dark.png" width="720" alt="recovery-dark.png">

### recovery-glass.png
<img src="apps/recovery/recovery-glass.png" width="720" alt="recovery-glass.png">

### recovery-light.png
<img src="apps/recovery/recovery-light.png" width="720" alt="recovery-light.png">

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

### security-dark.png
<img src="apps/security/security-dark.png" width="720" alt="security-dark.png">

### security-glass.png
<img src="apps/security/security-glass.png" width="720" alt="security-glass.png">

### security-light.png
<img src="apps/security/security-light.png" width="720" alt="security-light.png">

### security-agent-dark.png
<img src="apps/security/security-agent-dark.png" width="720" alt="security-agent-dark.png">

### security-agent-glass.png
<img src="apps/security/security-agent-glass.png" width="720" alt="security-agent-glass.png">

### security-agent-light.png
<img src="apps/security/security-agent-light.png" width="720" alt="security-agent-light.png">

## apps/services

Crabby Services. Suite polish round 2: `services-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh services`.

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

### store-dark.png
<img src="apps/store/store-dark.png" width="720" alt="store-dark.png">

### store-glass.png
<img src="apps/store/store-glass.png" width="720" alt="store-glass.png">

### store-light.png
<img src="apps/store/store-light.png" width="720" alt="store-light.png">

### store-updates-dark.png
<img src="apps/store/store-updates-dark.png" width="720" alt="store-updates-dark.png">

### store-updates-glass.png
<img src="apps/store/store-updates-glass.png" width="720" alt="store-updates-glass.png">

### store-updates-light.png
<img src="apps/store/store-updates-light.png" width="720" alt="store-updates-light.png">

## apps/task-manager

Crabby Task Manager. Suite polish round 2: `task-manager-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh task-manager`.

### task-manager-dark.png
<img src="apps/task-manager/task-manager-dark.png" width="720" alt="task-manager-dark.png">

### task-manager-glass.png
<img src="apps/task-manager/task-manager-glass.png" width="720" alt="task-manager-glass.png">

### task-manager-light.png
<img src="apps/task-manager/task-manager-light.png" width="720" alt="task-manager-light.png">

## apps/terminal

Crabby Terminal. Suite polish round 2: `terminal-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh terminal`.

### crabby-terminal.png
<img src="apps/terminal/crabby-terminal.png" width="720" alt="crabby-terminal.png">

### terminal-dark.png
<img src="apps/terminal/terminal-dark.png" width="720" alt="terminal-dark.png">

### terminal-glass.png
<img src="apps/terminal/terminal-glass.png" width="720" alt="terminal-glass.png">

### terminal-light.png
<img src="apps/terminal/terminal-light.png" width="720" alt="terminal-light.png">
### terminal-find-dark.png
<img src="apps/terminal/terminal-find-dark.png" width="720" alt="terminal-find-dark.png">

### terminal-find-glass.png
<img src="apps/terminal/terminal-find-glass.png" width="720" alt="terminal-find-glass.png">

### terminal-find-light.png
<img src="apps/terminal/terminal-find-light.png" width="720" alt="terminal-find-light.png">

### terminal.png
<img src="apps/terminal/terminal.png" width="720" alt="terminal.png">

## apps/text-editor

Crabby Text Editor. Suite polish round 2: `text-editor-light/dark/glass.png` regenerate with `tools/render-suite-screenshots.sh text-editor`.

### text-editor-dark.png
<img src="apps/text-editor/text-editor-dark.png" width="720" alt="text-editor-dark.png">

### text-editor-glass.png
<img src="apps/text-editor/text-editor-glass.png" width="720" alt="text-editor-glass.png">

### text-editor-light.png
<img src="apps/text-editor/text-editor-light.png" width="720" alt="text-editor-light.png">

### editor-goto-dark.png
<img src="apps/text-editor/editor-goto-dark.png" width="720" alt="editor-goto-dark.png">

### editor-goto-glass.png
<img src="apps/text-editor/editor-goto-glass.png" width="720" alt="editor-goto-glass.png">

### editor-goto-light.png
<img src="apps/text-editor/editor-goto-light.png" width="720" alt="editor-goto-light.png">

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

File Explorer views, themes (Light/Dark/Glass), grid thumbnails, preview handlers, gallery, columns, selection and menus

### app2.png
<img src="file-explorer/views-themes/app2.png" width="720" alt="app2.png">

### columns.png
<img src="file-explorer/views-themes/columns.png" width="720" alt="columns.png">

### crabbyfiles.png
<img src="file-explorer/views-themes/crabbyfiles.png" width="720" alt="crabbyfiles.png">

### dark.png
<img src="file-explorer/views-themes/dark.png" width="720" alt="dark.png">

### demo.gif
<img src="file-explorer/views-themes/demo.gif" width="720" alt="demo.gif">

### focus.png
<img src="file-explorer/views-themes/focus.png" width="720" alt="focus.png">

### gallery.png
<img src="file-explorer/views-themes/gallery.png" width="720" alt="gallery.png">

### grid-thumbnails-dark.png
<img src="file-explorer/views-themes/grid-thumbnails-dark.png" width="720" alt="grid-thumbnails-dark.png">

### grid-thumbnails-glass.png
<img src="file-explorer/views-themes/grid-thumbnails-glass.png" width="720" alt="grid-thumbnails-glass.png">

### grid-thumbnails-light.png
<img src="file-explorer/views-themes/grid-thumbnails-light.png" width="720" alt="grid-thumbnails-light.png">

### preview-handler-csv-light.png
<img src="file-explorer/views-themes/preview-handler-csv-light.png" width="720" alt="preview-handler-csv-light.png">

### preview-handler-docx-light.png
<img src="file-explorer/views-themes/preview-handler-docx-light.png" width="720" alt="preview-handler-docx-light.png">

### glass.png
<img src="file-explorer/views-themes/glass.png" width="720" alt="glass.png">

### light.png
<img src="file-explorer/views-themes/light.png" width="720" alt="light.png">

### menu.png
<img src="file-explorer/views-themes/menu.png" width="720" alt="menu.png">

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

### settings.png
<img src="settings/settings.png" width="720" alt="settings.png">

### settings-accessibility-dark.png
<img src="settings/settings-accessibility-dark.png" width="720" alt="settings-accessibility-dark.png">

### settings-time-language-dark.png
<img src="settings/settings-time-language-dark.png" width="720" alt="settings-time-language-dark.png">

### settings-time-language-glass.png
<img src="settings/settings-time-language-glass.png" width="720" alt="settings-time-language-glass.png">

### settings-time-language-light.png
<img src="settings/settings-time-language-light.png" width="720" alt="settings-time-language-light.png">

## shell/desktop-taskbar

Desktop, taskbar, tray, utilities and toasts

### crabby-screenshot-20261215-233048.png
<img src="shell/desktop-taskbar/crabby-screenshot-20261215-233048.png" width="720" alt="crabby-screenshot-20261215-233048.png">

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

### desktop.png
<img src="shell/desktop-taskbar/desktop.png" width="720" alt="desktop.png">

### glass-utilities.png
<img src="shell/desktop-taskbar/glass-utilities.png" width="720" alt="glass-utilities.png">

### light-utilities.png
<img src="shell/desktop-taskbar/light-utilities.png" width="720" alt="light-utilities.png">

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

### merge-shots-launcher-dark.png
<img src="shell/launcher/merge-shots-launcher-dark.png" width="720" alt="merge-shots-launcher-dark.png">

### merge-shots-launcher-glass.png
<img src="shell/launcher/merge-shots-launcher-glass.png" width="720" alt="merge-shots-launcher-glass.png">

### merge-shots-launcher-light.png
<img src="shell/launcher/merge-shots-launcher-light.png" width="720" alt="merge-shots-launcher-light.png">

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

## shell/quick-settings

Quick Settings panel

### dark-quick.png
<img src="shell/quick-settings/dark-quick.png" width="720" alt="dark-quick.png">

### glass-quick.png
<img src="shell/quick-settings/glass-quick.png" width="720" alt="glass-quick.png">

### light-quick.png
<img src="shell/quick-settings/light-quick.png" width="720" alt="light-quick.png">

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

## compatibility

Proton/Wine detection, learned launch plan, seamless VM (Light/Dark/Glass), rendered from the crabby-compat fixture report (see docs/COMPATIBILITY.md)

### light.png
<img src="compatibility/light.png" width="720" alt="light.png">

### dark.png
<img src="compatibility/dark.png" width="720" alt="dark.png">

### glass.png
<img src="compatibility/glass.png" width="720" alt="glass.png">

## density

Size & density customization QA: Compact / Default / Spacious / Large presets in Light, Dark and Glass, desktop and Settings (Personalization sliders). See `docs/UI_DENSITY.md`. Regenerate with `tools/render-density-screenshots.sh`.

![density/dark/compact-desktop.png](density/dark/compact-desktop.png)

![density/dark/compact-settings.png](density/dark/compact-settings.png)

![density/dark/default-desktop.png](density/dark/default-desktop.png)

![density/dark/default-settings.png](density/dark/default-settings.png)

![density/dark/large-desktop.png](density/dark/large-desktop.png)

![density/dark/large-settings.png](density/dark/large-settings.png)

![density/dark/spacious-desktop.png](density/dark/spacious-desktop.png)

![density/dark/spacious-settings.png](density/dark/spacious-settings.png)

![density/glass/compact-desktop.png](density/glass/compact-desktop.png)

![density/glass/compact-settings.png](density/glass/compact-settings.png)

![density/glass/default-desktop.png](density/glass/default-desktop.png)

![density/glass/default-settings.png](density/glass/default-settings.png)

![density/glass/large-desktop.png](density/glass/large-desktop.png)

![density/glass/large-settings.png](density/glass/large-settings.png)

![density/glass/spacious-desktop.png](density/glass/spacious-desktop.png)

![density/glass/spacious-settings.png](density/glass/spacious-settings.png)

![density/light/compact-desktop.png](density/light/compact-desktop.png)

![density/light/compact-settings.png](density/light/compact-settings.png)

![density/light/default-desktop.png](density/light/default-desktop.png)

![density/light/default-settings.png](density/light/default-settings.png)

![density/light/large-desktop.png](density/light/large-desktop.png)

![density/light/large-settings.png](density/light/large-settings.png)

![density/light/spacious-desktop.png](density/light/spacious-desktop.png)

![density/light/spacious-settings.png](density/light/spacious-settings.png)

### morning-2026-12-16-contact-sheet.png
<img src="qa-contact-sheets/morning-2026-12-16-contact-sheet.png" width="720" alt="morning-2026-12-16-contact-sheet.png">

## system/disk-management

Disk Management: real kernel health signals from sysfs (device state, NVMe firmware/transport, block I/O counters), explicitly no SMART verdict.

### disk-management-health-signals-light.png
<img src="system/disk-management/disk-management-health-signals-light.png" width="720" alt="disk-management-health-signals-light.png">

### disk-management-health-signals-dark.png
<img src="system/disk-management/disk-management-health-signals-dark.png" width="720" alt="disk-management-health-signals-dark.png">

### disk-management-health-signals-glass.png
<img src="system/disk-management/disk-management-health-signals-glass.png" width="720" alt="disk-management-health-signals-glass.png">

## system/security

Security Center: kernel-hardening check from real /proc/sys + /sys/kernel/security readouts (ASLR, kptr/dmesg restrictions, unprivileged BPF, ptrace scope, lockdown, LSM).

### security-kernel-hardening-light.png
<img src="system/security/security-kernel-hardening-light.png" width="720" alt="security-kernel-hardening-light.png">

### security-kernel-hardening-dark.png
<img src="system/security/security-kernel-hardening-dark.png" width="720" alt="security-kernel-hardening-dark.png">

### security-kernel-hardening-glass.png
<img src="system/security/security-kernel-hardening-glass.png" width="720" alt="security-kernel-hardening-glass.png">

## system/task-manager

Task Manager: Linux PSI stall pressure (cpu/mem/io avg10) in the System card, per-process storage I/O totals and open FD count in the detail line.

### task-manager-pressure-io-light.png
<img src="system/task-manager/task-manager-pressure-io-light.png" width="720" alt="task-manager-pressure-io-light.png">

### task-manager-pressure-io-dark.png
<img src="system/task-manager/task-manager-pressure-io-dark.png" width="720" alt="task-manager-pressure-io-dark.png">

### task-manager-pressure-io-glass.png
<img src="system/task-manager/task-manager-pressure-io-glass.png" width="720" alt="task-manager-pressure-io-glass.png">
