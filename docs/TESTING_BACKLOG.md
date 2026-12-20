# Testing backlog — what each app still owes

Roshan, 2026-12-17: **complete everything first, all testing at the
end** (see `docs/AGENT_DIVISION.md`, "Checkpoint commits, all
testing at the end"). Because testing is deferred, it must be
recorded, or it will be forgotten. This file is that record: per
app, the testing still owed before the app can be called done.

## How agents use this file

- Every whole-app run **adds** its owed testing here as it builds
  (new subsystems, new UI states, new formats/protocols), in the
  app's section, as unchecked boxes with enough detail to run the
  test later without re-deriving it.
- The end gate **checks boxes off** with evidence: date, command
  or fixture, test counts, screenshot paths, CI run. A box is
  checked only when the test actually ran and passed — never on
  intent, never from VM/CI evidence for a real-hardware claim.
- Anything that cannot run yet (real Windows/Mac hardware,
  external servers/accounts, third-party producer files,
  production signing) stays unchecked with the blocker named.
  Honest unchecked beats fake checked.
- Whoever integrates a batch folds that batch's backlog updates
  in (same rule as `CHANGELOG.md` / `docs/CORE_SUITE_GAPS.md` /
  `screenshots/README.md`): PR bodies carry the additions and
  check-offs, one integrator per batch, claimed on issue #13.
- An app is not release-done while its section has unchecked
  boxes that are runnable locally. Hard-wall boxes stay listed
  as honest remaining limits in the PR body.


## Chief 22:11 EST cycle owed (2026-12-17 night)

- [x] crabby-agent catalog recount: stale pins (bus 422, ttev
  414 x3, host 435 x3, p1 total 152) measured 439 before
  wiring; `browser.retry_download` (Browser Leap-3) and Clock
  Leap-2 reads `upcoming_alarms`/`city_transitions`/
  `focus_plan` wired with dispatch tests; catalog now 443
  (p1 total 153), every pin at measured truth, none weakened.
  Evidence: `cargo test -p crabby-agent` 136 passed / 0 failed
  across 15 test binaries (2026-12-17 chief recount).
- [ ] Viewer Leap-2 review fixes (Tejaswi lane, per Remy
  review on PR #281): XMP panic, ICO, and CRLF handling.
- [ ] crabby-shell: full `cargo test -p crabby-shell` suite
  at end gate (settings_registry/settings subsets only so
  far).
- [x] crabby-shell: `settings_registry::core_value` overlay
  for conditionally-writable ext rows (2026-12-18, glint):
  GUI, agent facade (`ext_descriptor`/`ext_row` via
  `self.snapshot`), and crabby-agent search verb all plumb a
  real snapshot; `category_rows_with` cfg-injected variant;
  overlay + composition + facade tests. Search corpus stays
  host-free by design (labels/links only). No ext row
  dispatches to resolution/printers/default-apps yet — the
  conditional overlay is proven at `apply_core_overlay` level
  and ready when such rows land.
- [ ] Browser: streaming ranged fetch for resumed downloads
  (Leap-3 records the resume plan/validators; the fetch
  layer still owes the actual ranged streaming).

## Chief 21:41 EST cycle owed (2026-12-17 night)

- [x] crabby-shell: `settings_registry::dispatch_targets_are_real_writable_core_rows`
  fixed 2026-12-17 22:11 EST chief bundle A. Root causes: fixture had no
  monitor/printers/default-app roles, so conditionally-writable rows
  (`display.resolution`, `printers.default`, `default_apps.*`) were honest
  Info/absent; and `notifications.dnd` had apply/reset/quick-settings but no
  core row at all — added the Sound-category toggle row. Test now uses a
  realistic snapshot, collects all violations per run, and asserts honest
  bare-snapshot degradation. Evidence: `cargo test -p crabby-shell
  settings_registry` 11 passed; `settings::` 18 passed. Full
  `cargo test -p crabby-shell` still owed at end gate.
- [x] crabby-agent: full `cargo test -p crabby-agent` re-run 2026-12-17
  22:11 EST chief bundle A on main `0057a4f4` (catalog 435 after Notes
  Leap-2): 133 passed / 0 failed across 15 test binaries. The 8 stale-pin
  failures are gone; pins match measured catalog truth, no assertion weakened.
- [x] crabby-shell: `settings_registry::core_value` default-Snapshot
  gap closed 2026-12-18 (glint): real snapshot plumbed through
  GUI + agent facade + agent search; overlay tests added
  (`leap6_core_overlay_uses_real_snapshot_for_conditional_rows`,
  `category_rows_with_injected_config_overlays_dispatched_rows`,
  facade descriptor core-backend assertion).
- [ ] crabby-agent Windows IPC: malformed-frame auditing parity with Unix ipc.rs.
- [ ] Search/Shell Leap-2: Light/Dark/Glass screenshot evidence if UI-visible states changed.

## Standard end gate (every app, once, at completion)

- [ ] `cargo fmt --check` clean
- [ ] App crate full test suite passes (record count)
- [ ] Workspace check/test: affected crates + dependents minimum
      (record counts)
- [ ] One Light/Dark/Glass screenshot pass, every UI state of the
      completed app, visually inspected (no overlap, truncation,
      blank icons, low contrast); gallery index updated once,
      refs == disk, no duplicates
- [ ] Push once; CI verified once (all jobs), failures batched
      and fixed locally, one re-push maximum per failure batch
- [ ] Self-review + cross-review by another agent, no self-merge
- [ ] Honest remaining limits written in the PR body and mirrored
      as unchecked boxes below

## Chief lane

### Explorer (chief)

- [ ] Standard end gate for the completed app
- [ ] Real-Windows proof: OLE drag-out, NTFS ACL read/apply incl.
      special-permissions editor (landed, windows-gnu
      compile-checked, model/UI unit-tested, Linux-VM
      screenshots only — never run on Windows)
- [ ] Real-Windows retest on Roshan's large profile (~2.18M
      files): indexer RAM plateau, human double-click open,
      + tab button, DPI/GPU rendering
- [ ] Real FTP server interop (EPSV/PASV, MDTM/MFMT, recursive
      upload/download/delete) — mock-server tested only
- [ ] SMB interop against real Windows/Samba shares
- [ ] LAN nearby sharing between two real machines + Android
      companion (BLE/QR/PIN accept, encrypted transfer, resume)
- [ ] macOS: Finder/FSEvents/Retina/IME/Gatekeeper on a real Mac
- [ ] Linux Wayland compositor run (X11/Xvfb evidence only)
- [ ] Leap-1 finalization (chief/explorer-leap1): manifest
      owner decisions (package-id rename, accent vs icon bg,
      long listing copy, default-handler claims, signing)
- [ ] Leap-1: icon size generation (ico/icns/png) from
      assets/icons/suite/crabby-files.svg via manifest pipeline
- [ ] Leap-1: depth Settings section labels in partial
      languages (hi/pt/zh/ko/it fall back to English)
- [ ] Leap-1: screen-reader pass over Settings depth sections
      with localized labels (VM tree evidence only)
- [ ] Leap-2 (chief/explorer-leap2): run new core tests
      (ops move-overwrite staging/root guard/bounded undo,
      trash traversal/crafted-info/symlink-empty, search
      capped index + bounded content scan, entry usage_report
      hard-link/cap/cancel, duplicates bounded/partial-hash,
      agent health) — compile-checked only in the bundle run
      per testing-at-end; then app i18n tests for
      batch.footer/batch.rename_n/dup.partial (7 languages)
- [ ] Leap-2: move-overwrite staging on real Windows/macOS
      (rename-over-existing, staged-restore on failure) and
      cross-device move failure restoring the old destination
- [ ] Leap-2: duplicates dialog partial-scan status and batch
      rename footer/buttons in es/fr/de at real window sizes
      (Light/Dark/Glass trio owed; no screenshot sweep in bundle)

### Browser (chief)

- [x] Standard end gate for the completed app — done
      2026-12-17 in the whole-app run below (VM evidence only;
      real-site/real-hardware items remain open)
- [x] Whole-app run (release/browser-wholeapp) end gate: fmt
      applied, crabby-browser 269 tests pass, crabby-agent 89
      tests pass, Light/Dark/Glass trios rendered + inspected
      for downloads/clear/dialog/cssgen/a11y-focus/i18n
      (18 new shots, gallery 1675 to 1693, refs == disk)
- [x] Downloads: Content-Disposition (incl. filename*),
      attachment vs renderable types, `download` attribute,
      collision naming, atomic .part write, failure state,
      saved-path persistence, agent start_download confirmation
      — unit/agent tests pass; real-server download owed below
- [x] JS runtime retention: shell click/key/change dispatch to
      page listeners + inline handlers, preventDefault,
      script navigation follow with loop guard, alert dialog
      queue; localStorage per-origin persistence, sessionStorage
      separation, quota refusal, clear-data removal — unit
      tests pass; confirm/prompt answer cancel/null (labeled)
- [x] CSS generated content ::before/::after (string/attr/none),
      opacity, text-transform against fixture renderings —
      engine test + cssgen trio pass
- [ ] Screen-reader verification of the SuiteA11y registry
      (Tab/Enter keyboard path + focus ring verified by render;
      no AT-SPI/UIA/VoiceOver proof yet); mirrored RTL chrome
- [ ] Real-site compatibility pass (top sites render/interact;
      JS subset, service workers, WOFF2 limits recorded honestly)
- [ ] CSS depth verification: custom properties/`var()`,
      `calc()/min()/max()/clamp()`, overflow propagation,
      border-radius clipping against reference renderings
- [ ] Cookies/cache/forms persistence across restart; download
      handling end to end
- [ ] Real Windows/Mac run (input, IME, high-DPI)
- [ ] Browser download security (Tejaswi #227 cross-review):
      agent start_download public http/https only (file:/data:/
      loopback/private/link-local refused), redirect guard
      (no https->http downgrade, no public->private hop,
      Authorization stripped cross-origin, cookies recomputed
      per hop), textual downloads full 32 MiB bytes, symlink/
      dangling-symlink save tests — unit tests in PR; owed:
      DNS-rebinding TOCTOU (check and connect resolve
      separately; pinned-IP connect with TLS SNI/hostname
      verification not yet), real-server redirect chain,
      proxy-mode private-target behavior, GUI user-initiated
      file download still allowed by design

### Mail (chief)

- [x] Standard end gate for the completed app — 2026-12-17
      whole-app run: `cargo fmt -p crabby-mail -- --check`
      clean; `cargo test -p crabby-mail` 152 lib + 4 bin
      passed; dependent `cargo check -p crabby-agent` clean
      (one pre-existing crabby-media warning); Light/Dark/
      Glass renders visually inspected for inbox, accounts,
      invite, smart (import/export), compose and account
      setup (invite detail/button overlap found and fixed,
      re-rendered); gallery 1675 to 1681, refs == disk
      (1681 == 1681, no missing/stale/duplicate refs).
      CI + cross-review owed on the PR (no self-merge).
- [ ] Real IMAP/SMTP server interop (IDLE, APPEND, expunge,
      CONDSTORE, SPECIAL-USE/LIST-EXTENDED, LIST-STATUS,
      PIPELINING/BDAT/8BITMIME/SMTPUTF8, DSN)
- [ ] OAuth sign-in with a real provider account (client ID owed)
- [ ] PGP/Sieve if implemented; multi-folder sync against a
      second client on the same account
- [ ] Whole-app run 2026-12-17 owed: multi-account switch
      against two real accounts (keychain credential swap,
      IDLE stop/restart); conditional flag push conflict
      against a real CONDSTORE server with a second client;
      .eml/mbox round-trip against Thunderbird/Apple Mail
      produced files; RSVP reply accepted by a real calendar
      organizer; unsubscribe mailto/https against a real list;
      screen-reader pass (Orca/Narrator/VoiceOver) over the
      a11y registry; es/fr/de chrome reviewed by a native
      speaker at real window sizes (label truncation)
- [x] Leap-1 end gate: fmt clean (crabby-mail/crabby-agent),
      crabby-mail 155 lib + 5 bin tests, mail_registry 3,
      fr Light/Dark/Glass trio rendered (--locale fr,
      hermetic HOME, palette-quantized) and visually
      inspected — header/action overlap found and fixed with
      locale-aware wrapping geometry; gallery 1901 to 1904
      (Mail 37 to 40), refs == disk exact. CI + cross-review
      owed on the PR (no self-merge; push held this cycle).
- [ ] Leap-1 owed:
      corrupt-mailbox preservation exercised on real
      Windows/macOS (0600/rename semantics, backup naming);
      strict --locale exit code checked from packaged
      binaries; mail.* bus gating re-verified in a live host
      with real grants (mail_registry pins it in-process);
      manifest long_description/associations confirmed by
      owner before any store submission or OS registration

### Calendar (chief)

- [ ] Mail/Calendar Leap-22 live proof: real Microsoft
      account delta sync (initial + incremental +
      tombstone + expired-token resync), GUI
      create/edit/delete replay incl. offline queue across
      restart, 429 throttling behavior; JSCalendar
      import/export against a real JMAP-for-Calendars
      server file. VM proof: scripted-transport tests
      only (crabby-calendar 333 lib + 21 bin + 3
      integration), graph-queue screenshots
      Light/Dark/Glass.
- [ ] Standard end gate for the completed app (whole-app run
      2026-12-17: gate evidence in its PR; this box checks
      only when CI + cross-review land)
- [ ] Real CalDAV server interop (sync-collection incremental
      sync, reminders VALARM REPEAT/DURATION/RELATED,
      series+override single-resource upload/download)
- [ ] ICS import/export round-trip against Google/Apple/Outlook
      produced files incl. RECURRENCE-ID overrides; RRULE edge
      cases (BYWEEKNO, BYYEARDAY, WKST) cross-checked
- [ ] Timezone/DST transitions on real system tz data
- [ ] Real Windows/Mac run: editor pages, year view, calendar
      dialog, high-DPI, IME text entry, screen reader
      (AT-SPI tree is VM-verified only)
- [ ] Locale rendering with real es/fr/de system locale and
      font coverage for accented month/weekday names

### Backup (chief)

- [ ] Standard end gate for the completed app
- [x] Whole-app run (release/backup-wholeapp) end gate
      2026-12-17: `cargo test -p crabby-backup` 107 lib + 14
      bin passed (editor CRUD/delete token, i18n catalog,
      progress/cancel, agent can_manage_jobs, GUI editor +
      async), `cargo check -p crabby-agent` passed, CLI
      smoke in temp dir (add/list/run/verify/disable/
      delete-plan). Destructive paths confirmation-gated,
      temp dirs only.
- [x] Editor/progress screenshots Light/Dark/Glass
      (editor-new/editor-edit/editor-error/progress + main
      trio recaptured), visually inspected (fixed history
      overflow, footer overlap, EN retention label), gallery
      1675 to 1687, Backup 42 to 54, refs == disk
- [x] Leap-1 end gate (2026-12-17): `cargo fmt -p
      crabby-backup -p crabby-agent`; `cargo test -p
      crabby-backup` 113 lib + 14 bin passed (one selective-
      restore hardlink cross-check failure found and fixed at
      the gate); agent targeted `suite_actions_and_registry_
      listing` + `per_app_smoke_via_registry_dispatch` passed
      (catalog 396); manifest validator 19/19 clean; CLI smoke
      `--version` + strict `--locale ja` refused exit 2; fr
      Light/Dark/Glass trio rendered (`backup-locale-fr-*`,
      main render state) and visually inspected (detail-label
      overlap fixed), gallery 1901 to 1904 exact refs == disk.
      Not pushed / no PR this cycle (main CI gate priority);
      workspace-wide test + CI owed at integration.
- [ ] Leap-1 (2026-12-17) owed: live-host agent grant UX for
      backup.health/compare/gc_plan/retention_plan over the bus
      (facade + descriptor wiring unit-covered; host session /
      confirmation-token flow not exercised end to end);
      manifest generated-JSON drift check in CI; real es/fr/de
      system-locale rendering + font coverage (fr trio is
      headless render only); multi-million-file manifest parse
      timing on a real large profile (linear-time rewrite is
      unit-covered, not benchmarked at 2M+ records); oversize
      manifest/history refusal at the real caps (512 MiB /
      4 MiB tail unit-covered at reduced scale)
- [ ] Restore fidelity: mode/mtime, hard links, symlinks,
      path-aware excludes, directory metadata — restore onto a
      clean tree and diff
- [ ] Signed manifests / daemon / cloud destination if
      implemented; interrupted-backup resume
- [ ] Real Windows/Mac filesystem semantics (ACLs, reparse
      points, extended attributes); real screen reader pass
      for editor text fields; RTL layout mirroring

### Office (chief)

- [ ] Leap-1 finalization (2026-12-17): office.* bus verbs run
      over in-process demo models in register_suite; live
      host-state wiring (running window's documents) and
      capability-grant UX owed; manifest generated JSON drift
      is checked by app_manifest.py check (CI wiring owed if
      absent); accent color + file-association defaults await
      owner confirmation; long description owner-fill-in;
      native-speaker review of es/de/fr chrome strings and
      real screen-reader pass over localized a11y labels owed
- [ ] Standard end gate for the completed app
- [ ] Whole-app run (2026-12-17) owed: real screen-reader pass
      over the new SuiteA11y semantics/focus/AT commands;
      presenter view on real hardware/second display;
      .crabworkbook reopen after real multi-tab import;
      agent facade host integration (capability grant UX);
      es/de/fr chrome review by native speakers
- [ ] DOCX/XLSX/ODT/ODP round-trip against LibreOffice and
      Microsoft-produced files (open Crabby-written files in
      LibreOffice; open theirs in Crabby)
- [ ] Formula correctness cross-check (Sheets *IFS, MATCH/INDEX,
      wildcards) against LibreOffice results
- [ ] Large-document performance and fidelity (styles, tables,
      images, tracked changes if claimed)

### Store (chief)

- [x] Standard end gate for the completed app (2026-12-17
      whole-app run: fmt clean for touched crates, one
      pre-existing crabby-paint fmt diff on main left
      untouched; `cargo test -p crabby-store` 86 lib + 21 bin
      passed; `cargo test -p crabby-agent` 89 passed across
      suites; CLI smoke --once / --write-test-manifest /
      --check-manifest / --audit-library plus
      --manifest-url/--manifest-file mutual-exclusion refusal;
      39 Light/Dark/Glass screenshots under
      screenshots/apps/store/ visually inspected, gallery
      refs == disk at 1705 after merging current main; CI result recorded on the PR)
- [ ] Production signing key + remote catalog server (hard wall:
      no production key/server yet — staged rollout, signed
      security floor, version revocation/yank are model-tested)
- [ ] Install/update/rollback on real Windows (MSIX/Inno),
      macOS, Linux packages; SmartScreen/Gatekeeper behavior
- [ ] Disk-space preflight and interrupted-install recovery
      (crash between stage/install/state-save on real hardware;
      atomic-write + directory-sync is VM-tested only)
- [ ] Real screen reader pass (Orca/UIA/VoiceOver) over the
      scrolling catalog, category filter, channel dialog and
      rollback consent; AT-SPI tree is model-tested only
- [x] Suite-app i18n (Leap-1): Store chrome depth sections
      (nav/categories, catalog, detail/install-plan,
      updates/library, channel/policy) localized en/es/fr/de
      and wired painted + semantic; locale-fr trio rendered
- [ ] Store i18n remainder: catalog app content, release
      notes, manifest/plan step detail, chip labels and
      engine status/error text stay English; native-speaker
      pass owed per language; ar/ru/ja + partial languages
      not started for Store
- [ ] Large-artifact behavior: 512 MiB download/stage/install,
      delta creation index memory on real-size binaries, and
      library audit over many large artifacts (UI-thread audit
      may need a worker thread)
- [ ] Concurrent-operation UX on a real network: cancel during
      a buffered HTTPS download only takes effect at the next
      progress callback (no streaming transport yet)

## Tejaswi lane

### Services (Tejaswi, system-tools bundle)

- [ ] Standard end gate for the completed app
- [ ] Real systemd host: start/stop/restart/enable/disable a
      disposable unit end-to-end (VM has no running systemd;
      offline unit-file + /proc listing is what ran here)
- [ ] Windows SCM and macOS launchd on real hardware
- [ ] Screen-reader semantics proof (Tab focus ring + status
      announcements are visual/text only so far)
- [ ] User units (`systemctl --user`), template instances,
      socket/timer units, journal tail — not covered yet

### Media (Tejaswi)

- [ ] Standard end gate for the completed app
- [ ] Opus SILK/Hybrid synthesis to PCM (excitation, LSF-to-LPC,
      LPC/LTP synthesis) against libopus fixtures, listening/
      waveform comparison
- [ ] HE-AAC SBR completion (inverse filtering, smoothing,
      noise/sinusoid application, decoder wiring, PS) with a
      real HE-AAC encoder fixture; CRC verification
- [ ] H.264 picture reconstruction (CABAC, P/B macroblocks,
      prediction, inverse transform, motion compensation, loop
      filter) against FFmpeg-decoded frames — currently
      indexed-only, no picture reconstructed
- [ ] H.264 playback + interop (#213): reconstructed frames
      through the player pipeline (seek/pause/A-V sync) and
      interop against FFmpeg/real-camera H.264 streams
- [ ] AAC multichannel/Main/SSR/LTP and MP4/M4A AAC playback
- [ ] WASAPI (Windows) and CoreAudio (macOS) output backends on
      real hardware; A/V sync on real files
- [ ] AAC coupling channel elements (dependent/independent)
      against a real encoder fixture
- [x] PCE-defined layout (channel_configuration 0) wired into
      ADTS/MP4 format reporting + mono/stereo synthesis
      (Leap-1 bundle; synthetic PCE fixture, real-encoder
      PCE file still owed)
- [ ] Media i18n beyond chrome (status/probe prose English,
      native-speaker review) and screen-reader proof
- [ ] Media state serialize-side cap: load caps at 4 MiB but
      capture/serialize are uncapped, so a huge library could
      write a state that fails next load and disables saving
- [ ] Streaming decode for over-cap media (current 1/4 GiB
      whole-file caps are honest refusals, not streaming)

### PDF (Tejaswi)

- [x] Inline filespecs, cross-run search rects, chrome i18n (Leap-1)
- [ ] Standard end gate for the completed app
- [ ] Acrobat-produced corpus (hard wall: no Acrobat on the VM)
      and a true hybrid `/XRefStm` producer file
- [ ] Real-document fidelity: producer-generated compressed/
      encrypted/linearized files beyond the current
      Ghostscript/LibreOffice/qpdf corpus
- [ ] Crabby-written updates (bake, sign, form fill) verified in
      third-party readers (poppler, Ghostscript, LibreOffice,
      Acrobat when available)
- [ ] Signature verification against externally signed PDFs
- [ ] Agent `save_annotations` corrupt-sidecar no-clobber
      (GUI load/Ctrl+S path is protected; host-supplied
      store path has no load-failed flag yet)
- [ ] Workspace + fmt gate (#222): full workspace
      check/test and `cargo fmt --check` once at integration
      (PDF whole-app landed without the workspace gate; the
      bus registry test caught the missing adapter verbs)

### Archive (Tejaswi)

- [x] Standard end gate for the completed app (2026-12-17:
      crabby-archive 51+13 passed; crabby-core 456 passed,
      1 ignored, then zip64 fix re-verified 3/3 — full core
      rerun owed at integration)
- [ ] Solid-archive extraction incl. solid split-volume entries;
      RAR4 PPMd blocks and VM filters; pre-AES RAR4 unpack
      versions 15/20/26; RAR 7.0 algorithm-version-1 entries
- [ ] Real WinRAR-produced encrypted archive interop; real
      7-Zip-binary-written archive read (py7zr/libarchive proven,
      7-Zip binary not yet)
- [ ] Crabby-written ZIP/TAR/7z extracted by third-party tools
      (7-Zip, WinRAR, libarchive, py7zr) with exact contents
- [x] Password-path mutation/truncation sweeps (KDF cost noted)
      (2026-12-18: `password_sweep` tests sweep ZipCrypto,
      WinZip AES AE-1/AE-2, 7z AES folder/header, RAR5
      entry/headers and RAR4 entry/headers through the app
      model — every truncation/offset for the cheap-KDF
      formats, strided for RAR (fixed 262144-round RAR4 KDF,
      RAR5 kdf_count-12 fixture), cycles=19 7z fixtures
      excluded for KDF cost; structural salt/IV/check-value/
      KDF-parameter mutations pin wrong-password vs corrupt
      and the NumCyclesPower/kdf_count <= 24 caps refuse
      before hashing. Still owed above: real WinRAR/7-Zip
      binary interop; a hostile header can still force one
      bounded 2^24 derivation at the cap)
- [x] ZIP64 read/write: python zipfile + Info-ZIP unzip interop,
      saturated-field and extra-field edge cases (2026-12-17:
      python force_zip64 archive opens/tests clean; Crabby
      forced-ZIP64 extracted by python zipfile and unzip -t)
- [x] Split ZIP/7z volume-set open/extract; missing-volume naming
      (2026-12-17: Info-ZIP `zip -s 64k` 4-volume spanned set
      joins and integrity-tests clean; numeric sets and
      missing-volume naming unit-tested)
- [x] Encrypted create: deliberately not offered (legacy
      ZIP/7z password schemes are decrypt-for-compatibility
      only; see zipcrypto module docs) — policy, not a gap
- [x] Compression levels Fast/Normal/Maximum produce real,
      ordered ratio differences on a compressible corpus
      (unit-tested DEFLATE tiers + create-level ordering)
- [x] Create-spec/recent persistence across restart; corrupt
      prefs file tolerated (round-trip/lenient-parse unit test;
      GUI load/save wired, demo/render deterministic)
- [x] New UI states screenshot pass (ZIP64/split inspect)
      Light/Dark/Glass (archive-{zip64,split}-inspect trios,
      palette-quantized, visually verified)

### Notes (Tejaswi)

- [ ] Notes hardening follow-up: real folder-transport sync
      (#254) re-verified against the hardened manifest/apply
      caps and grammar; revision snapshots still do not carry
      attachment records (history restores note content, not
      attachment metadata); Windows ACL equivalent of the
      Unix 0600 private-file saves unverified on real Windows
- [ ] Standard end gate for the completed app
- [ ] Sync/persistence across restart and crash; wiki-link
      rewrite on rename/restore with a large vault
- [x] Sync transport + i18n (#214): folder transport
      two-store pull/conflict/delete round-trip + tampered-blob
      refusal unit-tested; En/Fr/De/Es chrome catalog
      completeness-tested, locale-fr screenshot trio
      (Leap-1 finalization 2026-12-17). Still owed: real
      screen-reader check of localized chrome, WebDAV/S3
      transport, folder encryption
- [ ] Search (phrase/exclusion) correctness on a large corpus
- [ ] Accessibility pass with a real screen reader (Orca/UIA/
      VoiceOver as available)

### Image Viewer (Tejaswi)

- [ ] Hardening bundle (2026-12-17): planted-symlink sidecar
      refusal, bounded image/sidecar reads, render 100M-pixel
      caps, gallery truncation status — unit-tested; real
      hostile-folder corpus + screen-reader pass still owed.
      Status text changed (truncation/ignored-sidecar notes);
      no new screenshots taken for text-only states.
- [ ] Standard end gate for the completed app
- [x] Format corpus (synthetic): TIFF multi-page/Deflate,
      animated WebP/GIF loops, QOI/TGA, ICC matrix/TRC
      conversion — unit-tested whole-app run 2026-12-17
- [ ] Format corpus (real files): camera JPEG/P3 HEIC-adjacent
      exports, LUT ICC profiles, very large images
- [ ] Real Windows/Mac run (high-DPI scaling, color management)

### Task Manager (Tejaswi)

- [x] Leap-1 finalization end gate 2026-12-17: i18n depth
      (actions/confirmations/headers/search/startup labels
      En/Fr/De/Es), manifest finalized, locale-fr renders
- [ ] Standard end gate for the completed app
- [ ] Leap-3 History on real Windows/macOS: recording uses
      the platform samplers' rows (compile-checked only
      there); history file paths/permissions on those OSes
      unverified. Linux: unit + GUI tests, L/D/G renders
- [ ] Real-Windows proof: NT process sampler, network/disk I/O
      counters (GetIfTable2 + IOCTL_DISK_PERFORMANCE),
      suspend/resume, set priority — synthetic-buffer tested only
- [ ] Real-Mac proof: libproc sampler, NET_RT_IFLIST2 + IOKit
      disk statistics — compile-checked only, never run on a Mac
- [ ] Startup tab backends (XDG autostart, LaunchAgents, Windows
      Run keys) on each real OS
- [ ] Tasks/export hardening on real Windows/macOS: startup
      scan caps, atomic toggle writes and canonical-parent
      refusal are Linux-tested with temp dirs/symlinks only;
      Windows ACLs for owner-only files are not set (Unix
      `0600` only)

### Security Center (Tejaswi, next-phase system tools)

- [ ] Backup-signal probe against a real Crabby Backup jobs file +
      destination history (configuration-only limit stands until
      history is read). Fixture tests done 2026-12-17
      (none/empty/disabled/manual/scheduled) in crabby-security
      52 lib tests passing.
- [ ] ClamAV signature freshness on a host with ClamAV installed
      (fresh + stale databases). Fixture bands unit-tested
      2026-12-17; screenshot overview shows the no-engine state.
- [ ] Agent bus `security.health` / `security.recommendations`
      grant/refusal flow end-to-end through a host transport.
- [ ] i18n chrome (En/Es/Fr/De) visual pass; probe evidence stays
      English by design. Native-speaker review owed.
- [ ] Screen-reader proof (AT-SPI/Narrator/VoiceOver) for semantic
      hits, focus order, modal containment, live announcements.
- [ ] Vault master-password GUI entry; SHA-1 TOTP; per-app
      permission enumeration; IPC transport for write scopes.
- [ ] Security persistence/quarantine hardening (2026-12-17)
      on real Windows/macOS: `0600`/dir-fsync are unix-only,
      case-insensitive-filesystem guard behavior and
      cross-device quarantine/restore copy paths are
      unit-tested on Linux only. Rename-phase mixed-generation
      state save remains possible on failure (staged, each file
      whole, verified on load; no transaction claimed).

### Recovery (Tejaswi, system-tools bundle)

- [x] Bundle end gate 2026-12-17: crabby-recovery tests,
      crabby-agent tests, fr-locale Light/Dark/Glass renders
- [ ] Privileged helper design/review before any create,
      restore, reset, drive-write or prune execution exists
- [ ] Real Windows VSS/reagentc and macOS tmutil proof on
      hardware (parsers are fixture-tested only)
- [ ] Real screen-reader pass over SuiteA11y hits
- [ ] Provider detail strings i18n (UI labels done En/Fr/De/Es)

## Remy lane

### Paint (Remy)

- [x] Leap-1 manifest/docs: hand-written listing copy,
      associations aligned to actually-openable
      PNG/JPEG/GIF/WebP/BMP + .crabbypaint (proposed-
      owner-confirm, default_for empty), generated
      listing/website data — app_manifest check 19
      manifests, 0 errors, 0 warnings
- [ ] Leap-1 bundle end gate (coordinator verifies):
      i18n locale flags, paint.health verb, screenshot
      trios, fmt/test gate; desktop MimeType/%F open
      proof on a real desktop — positional-open handling
      has landed (bare PATH / --open, '=' in path kept,
      duplicate file refused, unit-tested), so what
      remains is proving the association registration
      end to end before it ships
- [ ] Standard end gate for the completed app
- [ ] IME composition on real Windows/Mac input methods
- [ ] Stylus pressure/tilt on real hardware if claimed
- [ ] Project file (.crabbypaint) version migration: every older
      version opens, edits, re-saves without data loss
- [ ] Large-canvas performance; selection transforms (drag-handle
      scaling, free-angle rotation, skew) visual QA
- [x] Whole-app run (remy/paint-whole): skew H/V pixel+mask+text,
      canvas resize anchors, layer rename, settings v2 round-trip
      + v1 upgrade, recent files, unsaved-changes guard, bounded
      open read, atomic no-clobber export, layer-op undo history,
      agent verbs, i18n labels — unit tests + Light/Dark/Glass
      screenshot trios at end gate (paint-skew/image/i18n-es)

### Text Editor (Remy)

- [x] Whole-app run (remy/editor-whole): atomic GUI save/save-as
      + overwrite confirmation, session 0600 wiring, regex
      find/replace, word wrap, editing commands (sort/join/move
      lines, case, trim, bracket match), grapheme movement,
      snippet re-indent, indent detection, agent verbs,
      highlight/match caching — 185 lib + 11 bin tests,
      Light/Dark/Glass wrap/palette/regex trios visually
      verified, gallery 1684 exact
- [ ] Standard end gate for the completed app
- [ ] LSP against real language servers (rust-analyzer et al.):
      incremental sync, rename F2, find references, diagnostics
- [ ] Large-file performance; word wrap; multicursor; folding;
      session restore incl. find state
- [ ] IME composition on real Windows/Mac

### Terminal (Remy)

- [ ] Standard end gate for the completed app
- [x] Whole-app run (remy/terminal-whole) owed tests:
      theme persistence round-trip + settings-panel theme
      control, atomic owner-only save/load wiring, execve
      child-env isolation (real bash PTY), aligned 16 KiB
      OSC payload cap, profile-import caps, settings +
      split-down Light/Dark/Glass screenshots with exact
      gallery recount — evidenced in the PR end gate
- [x] Leap-1 (remy/terminal-leap1): manifest hand-written
      long description + generated JSON, chrome i18n
      en/fr/de/es with completeness test and locale-fr trio,
      terminal.health counts-only verb (catalog 393 after Office union), agent
      bidi/zero-width sanitisation — evidenced in PR end gate
- [ ] Whole-app run leftovers needing real hardware/other
      lanes: chdir-failure/NUL-arg/Drop-wedged-reader fault
      injection, Windows ConPTY write path; native-speaker
      review of fr/de/es chrome
- [ ] Real Windows ConPTY + PowerShell (pwsh → powershell → cmd
      preference) on Roshan's machine
- [ ] XTWINOPS/selection/scrollback behavior against reference
      terminals; shell integration with real shells
- [ ] Real Mac/Linux PTY behavior, resize, signals

### Calculator (Remy)

- [x] Standard end gate for the completed app (whole-app run
      2026-12-17: fmt check clean, 120 lib + 22 bin tests,
      Light/Dark/Glass trios visually verified, gallery
      recounted exact)
- [ ] Numeric correctness corpus (tangential intersections,
      statistics, unit conversion incl. Frequency) against a
      reference calculator
- [ ] Accessibility live region with a real screen reader
- [x] Leap-1 end gate: manifest validator 19/0, locale-fr
      Light/Dark/Glass trio, calculator + crabby-agent suites,
      gallery recounted exact (counts in the Leap-1 PR)
- [x] Whole-app run owed tests (all landed with the run): i18n catalog completeness +
      GUI wiring, ui-* persistence roundtrip/default store,
      live-region announcement politeness, new unit
      categories + temperature difference, programmer
      rotate/arithmetic-shift/shift-count, analysis
      overflow/caps/outliers/regression-r, date/finance/
      distribution depth, graph tangential roots/endpoint
      intersections/improper integrals, agent extended
      actions, engine erf/sinc/lgamma/mod/rem

### Clock (Remy)

- [x] Standard end gate for the completed app (whole-app run
      remy/clock-whole: 74 lib + 17 bin tests, fmt clean,
      Light/Dark/Glass trios visually verified, gallery
      recount exact at 1687)
- [ ] DST rules (incl. Egypt/Cairo) against system tzdata across
      transition boundaries; focus/timer survival across restart
      and system sleep
- [ ] Notification delivery on real Windows/Mac/Linux
- [ ] Leap-1: native-speaker review of es/de/fr/pt chrome;
      status sentences with embedded labels still English;
      real-AT screen-reader pass
- [x] Whole-app run (remy/clock-whole) owed at end gate: expanded
      world catalogue + Israel DST + solar sunrise/sunset vs
      known almanac values; accent/alias city search; i18n
      strings (en/es/de/fr/pt) + locale date/hour defaults;
      agent stopwatch/focus-skip/configure/timer-extend/world
      search actions (gate-before-lookup, audit); repeating
      timers + focus daily totals + locale/seconds prefs through
      store v5 (v2-v4 load, future-version refusal); custom timer
      label/duration text input; Light/Dark/Glass trios for new
      states, visually verified; gallery recount exact

### Clipboard (Remy)

- [x] Standard end gate for the completed app (whole-app run:
      fmt clean, 65 lib + 14 bin tests, insights Light/Dark/
      Glass recaptured and visually verified, gallery exact
      1702 after merging main; affected crabby-search 28 +
      crabby-agent 68 tests)
- [ ] Real OS clipboard interop (Windows/macOS/Linux formats,
      images, files) copy in Crabby, paste in other apps and
      vice versa
- [ ] Sensitive-entry handling: never bulk-revealed, excluded
      from Search provider; backup-store recovery after corruption
- [x] Whole-app run owed tests: sensitivity false negatives
      (DB_PASSWORD / oauth_client_secret / X-Api-Key / long
      pure-alpha bearer) with false-positive guards; hostile
      transform corpus (no panic, output caps enforced during
      generation); agent pin/clear-sensitive/stats + search
      grammar parity; persist byte-budget save refusal;
      GUI cap-drop status, reveal auto-hide, clear-all confirm
- [ ] Leap-1: native-speaker review of fr/de/es chrome;
      screen-reader pass over localized accessible names;
      status messages, transform names, detail facts and
      relative times still English (chrome-only i18n)
- [ ] Leap-1 locale-fr trio regenerate (synthetic demo only):
      `CRABBY_CLIPBOARD_RENDER_STATE=locale-fr
      crabby-clipboard --demo --locale fr --theme <theme>
      --render screenshots/apps/clipboard/clipboard-locale-fr-<theme>.png`

## Firewall bundle (2026-12-17)

- [ ] Real Windows Defender + macOS socketfilterfw/pf verification
      of rule toggle/create/delete plans on hardware
- [ ] Full dialog/form i18n beyond chrome strings; Orca/UIA/
      VoiceOver pass over the a11y semantic tree
- [ ] Live log tailing design; anchored audit head hash;
      typed-phrase destructive confirmation for agent actions
- [ ] Backend rule-reorder apply design (analysis-only today)

## Settings / Control Panel bundle (2026-12-17, chief)

- [x] End gate 2026-12-17: fmt clean; foundation 108,
      crabby-shell 407+5, crabby-agent lib 24 + integration
      suites passed; CLI export/search/applets/import/history
      smoke (sensitive refused); bundle-{i18n-es,search,applets}
      Light/Dark/Glass trios visually verified, gallery exact
      (1832 at author gate; 1838 after union with #234)
- [ ] Real Windows/Mac/Linux: applet sibling launches, deep-link
      category switches, export/import round-trip on a real
      profile, history file permissions
- [ ] Per-module row-body i18n beyond category/chrome labels
      (es/fr/de/pt landed; hi/ja/ar/ru/zh/ko/it/nl/pl/tr/uk/id
      catalogues still owed, English fallback today)
- [ ] Screen-reader pass (Orca/UIA/VoiceOver) over Settings
      sidebar/search/applet rows; keyboard-only applet activation

### Disk Management (diskmgmt bundle)
- [ ] GPT/MBR probe against real disks + sgdisk/fdisk cross-check (synthetic fixtures only so far)
- [ ] 4K-sector GPT, hybrid MBR, backup-header recovery cases
- [ ] SMART/NVMe health attributes (not implemented)
- [ ] Real Windows/macOS volume enumeration proof
- [ ] Screen-reader pass; wire i18n label model into GUI chrome
## Standalone app.toml manifests (2026-12-17, PR #232)

- [x] Validator/generator drift check wired into the
      integration gate: `app_manifest.py check-generated`
      (also part of `check`, run by packaging.yml and
      packaging/test-packaging.py) regenerates all 19 apps'
      listing/website JSON in memory and byte-diffs the
      committed pairs; missing/stale/extra/symlinked entries
      fail, with fixture cases in test-packaging.py
      (2026-12-18, glint/app-manifest-drift-gate)
- [x] Manifest claims audited per app against shipped
      binaries, as far as offline proof goes: status/URL
      vocabulary, icon/crate existence, and association
      format pinned by the schema; crate_name pinned to the
      suite-catalog binary/package row (four documented
      naming-drift exceptions, stale-exception check);
      entry point exists ([[bin]] name/path or implicit
      src/main.rs). Capability claims (pitch/associations
      vs a running binary) are not offline-provable and
      stay review + honest-limits; see APP_MANIFEST.md
- [ ] Store/website consumption of generated metadata
      verified end to end once a consumer exists; until
      then manifests are schema proof, not a live listing

## Shared platform (chief lane, shared duty)

- [ ] Full workspace test suite + gallery recount at each
      integration batch (once per batch, not per PR)
- [ ] CI all jobs green on origin main (Linux, Windows GUI
      smoke, macOS GUI smoke, Nix, Build, Packaging) — record
      run IDs; no green claim while queued/backlogged
- [ ] Accessibility bridges with real tools: Orca (Linux), UIA
      (Windows), VoiceOver (macOS)
- [ ] Agent semantic API: live facades in running GUI apps,
      permission/confirmation/audit/undo adversarial pass,
      Windows named-pipe transport on real Windows
- [ ] Shell/Settings/Control Panel on real Windows/Mac/Linux;
      login/lock remains preview/fail-closed until proven
- [ ] Installer: ISCC compile, silent install, uninstall cleanup,
      context menus, default handlers on real Windows; MSIX
      MakeAppx + smoke (Store identity verification held by
      Roshan); signing (unsigned releases until Roshan approves
      a route)
- [ ] Dependency audit (`cargo audit`) and license check per
      release; no C/framework/webview regression
- [ ] Performance/RAM on real hardware (VM/CI numbers are not
      real-hardware proof)

## Leap 4 shared/agent/search/security (2026-12-17, chief)

- [ ] End gate: crabby-search + crabby-agent + crabby-security
      test suites (new: installed-apps parsers/scan, file-scan
      sensitive/symlink/deny exclusion, search quota/expiry,
      bus search host-scoping + readonly denial, security grant
      expiry) — compile-checked only at landing, not run
- [ ] Real Windows Start Menu + macOS /Applications enumeration
      proof on hardware (Linux .desktop path is unit-tested;
      .lnk/.url name-only, binary Info.plist fallback)
- [ ] Search overlay Light/Dark/Glass screenshot trio with the
      Installed apps provider strip/results; gallery recount
- [ ] Agent adversarial pass: search.query under readonly/*/
      explicit grants, --allow-search-installed-apps on/off,
      Deny-root carve-out inside a granted root, expired
      security scope through the bus

## Device Manager bundle (2026-12-17)
- [ ] Real Bluetooth adapter + driver-version sysfs proof on
      hardware with hci devices (VM may expose none)
- [ ] Screen-reader pass over accessibility_tree model
      (Orca/UIA/VoiceOver); i18n beyond chrome labels
- [ ] Enable/disable/uninstall on real Windows/macOS hardware
- [ ] Notifications bundle: concurrent posters to shared
      store (locking), GUI reload under --serve-dbus + --post
      load, D-Bus Notify from real apps (notify-send, Firefox),
      Windows toast/macOS UNUserNotificationCenter transport,
      AT-SPI/UIA/VoiceOver bridge for inbox_tree, locale-fr
      screenshot trio visual QA

- [ ] Event Viewer: real Windows wevtapi + macOS unified-log runs;
  screen-reader bridge over `access::describe_view`; follow mode
  on journald (sd-journal) instead of F5 refresh; local-time
  journal timestamps with a timezone database.

## Browser Leap-1 (2026-12-17)
- [ ] French locale Light/Dark/Glass screenshot trio visual QA
      (menu/find/settings/settings-language surfaces; About
      version line now crate version, recapture about trio)
- [ ] Full workspace gate for chief/browser-leap1 (tests, fmt,
      clippy, gallery) at integration, once per batch
- [ ] Real Windows/macOS run: window, downloads, print/PDF,
      high-DPI, `--version`/`--lang` on packaged binaries
- [ ] Screen-reader pass (Orca/UIA/VoiceOver) over localized
      a11y labels; mirrored RTL (ar) chrome layout proof
- [ ] Agent download SSRF guard adversarial pass (redirects to
      private hosts, DNS rebinding) beyond unit refusal tests

## Leap 2 shell core (chief/leap2-shell-core, 2026-12-17)
- [ ] Run new unit tests at end gate (written, not run during
      bundle): crabby-shell core (panel/taskbar/desktop-layout/
      approval-inbox/i18n/a11y), crabby-wm persist, launcher
      start, search overlay, quicksettings backend,
      notifications banner, login/lock persist, widgets
      scheduler; then full workspace gate + clippy + fmt once
- [ ] Approvals panel Light/Dark/Glass screenshot trio
      (CRABBY_SHELL_VIEW=approvals render seed) + gallery index
      fold-in by integrator; approve/deny click-through on a
      real shell run; expiry-while-open behaviour
- [ ] Quick Settings backend on real hardware: nmcli/
      bluetoothctl/rfkill/wpctl/powerprofilesctl present and
      absent paths, writable vs read-only sysfs backlight,
      failure leaves model unchanged (VM may lack all of these)
- [ ] WM session restore against a real EWMH sync (restored
      model windows re-match or drop); shell save/load_session
      wired into shell startup/shutdown by integrator if wanted
- [ ] Desktop layout persistence wired into desktop icon
      draw/drag (model + file format landed; GUI still
      column-major by index); taskbar overflow + FocusRing
      wired into taskbar draw/keyboard; PanelState as the
      single flyout source in main (currently mirrored)
- [ ] Search hotkey OS registration (RegisterHotKey/X11 grab/
      Wayland portal) + conflict UX; Start pin groups and
      Recommended rendered in launcher/shell Start; banner
      queue driving real shell toasts; greeter/lock prefs
      loaded by their GUIs; widget scheduler driving board
      refresh + freshness labels on cards
- [ ] Shell chrome locales (fr/es/de/ar) screenshot QA incl.
      RTL mirroring; a11y tree bridge pass (Orca/UIA/VoiceOver)

## Settings core LEAP 3 (2026-12-17, chief/leap3-settings-core)
- [ ] End gate at integration: fmt, crabby-shell + crabby-agent
      tests (catalog 414 unchanged), workspace check once
- [x] Light/Dark/Glass screenshot trio: Settings search with core
      page hits (bundle + backend status) (2026-12-18, glint;
      settings/core-search-{light,dark,glass}.png seeded
      CRABBY_SETTINGS_QUERY=system via
      tools/render-settings-screenshots.sh, six System-bundle
      page hits with backend status, glass visually checked;
      gallery 2102 -> 2105 exact)
- [x] Light/Dark/Glass screenshot trio: dispatched ext row
      confirmation copy, es bundle labels; gallery recount once
      (2026-12-18, glint; settings/ext-confirm-{light,dark,glass}.png
      seeded CRABBY_SETTINGS_CONFIRM=ext.display.night_light.enabled
      and settings/es-labels-{light,dark,glass}.png seeded
      time.language="es" via tools/render-settings-screenshots.sh,
      ext-confirm-glass + es-labels-dark visually checked;
      gallery 2105 -> 2111 exact)
- [ ] Real hardware: dispatched ext writes (bluetooth, night
      light, reduce motion, storage sense) apply via core
      backends on Linux/Windows/macOS; sibling page launches
      (devmgr/services/security/firewall/recovery) from search
- [ ] Agent ext set/reset against a real profile (stored
      override + dispatched) with host confirmation; undo token
      round-trip for ext ids in shell_apps
- [ ] Screen-reader/keyboard pass over search page hits;
      per-page title i18n beyond bundle/chrome labels
## Browser Leap-2 (2026-12-17)
- [ ] Full browser crate test + fmt/clippy + Light/Dark/Glass
      screenshot trio (es/fr/de print/start/history/bookmarks/
      downloads/settings) at integration, once per batch
- [ ] Agent catalog wiring + adversarial pass for new facade
      verbs (health/activate/pin/restore) in crabby-agent;
      audit-redaction check over a live host session
- [ ] Real Windows/macOS: profile 0600 equivalent/ACL, clear-
      on-exit end to end, IPv6/localhost navigation, downloads
      folder save, print/PDF
- [ ] Screen-reader pass over newly localized chrome; mirrored
      RTL (ar) layout proof

## Office Leap-2 (2026-12-17)
- [x] Targeted `cargo test -p crabby-office leap2` (3 tests:
      lazy TEXTJOIN/IFS/IFNA, rounding/text/info, DATE
      serials) green at landing `e2c5626f`; fmt clean
- [ ] Full office crate test + clippy at next integration
      batch; TEXTJOIN/IFS/IFNA `_xlfn.` round-trip against
      LibreOffice/Excel; DATE/WEEKDAY pre-1900-03-01 weekday
      behaviour cross-checked in LibreOffice
- [ ] Function-chip inspector lists the new Sheets functions
      (UI wiring) + Light/Dark/Glass trio if chrome changes

## Chief Leap-2 apps (2026-12-17 evening)
- [x] Targeted suites at landing: Mail 170, Calendar 169,
      Backup 118, Store 97, Office leap2 3; PDF 220 + bus 9
      by author; fmt check clean after `ab401d95`
- [ ] Bus wiring for new health verbs (mail/backup/store)
      in crabby-agent catalog batch; gallery index recount
      for PDF trios; screenshot trios for Mail/Backup/Store
      i18n expansions
- [ ] Real-server IMAP/SMTP + CalDAV interop; real
      Windows/macOS path-case semantics for Backup restore

## Chief 23:11 EST cycle (2026-12-17 night)
- [ ] Task Manager Leap-2 (#283 union): full task-manager +
      crabby-agent suites, fmt/clippy at integration batch;
      Remy mediums in Tejaswi lane (resource_summary stale
      cache, process_tree pid u32 wrap); real Windows/macOS
      sampler/startup verification
- [ ] Viewer Leap-2 mediums (Remy post-merge review of #281):
      XMP 1 MiB multibyte-straddle panic, legacy zero-alpha
      ICO + AND mask, CRLF PAM/PFM mis-decode, per-draw
      clones, stale analysis after frame-step, dHash
      flat-image collisions, draw_star regression, prefs
      sort/empty-HOME, 7 unwired i18n strings,
      read_color_profile gating mismatch
- [ ] Gallery 1,967 refs == disk verified by script at
      landing; visual Light/Dark/Glass inspection of the 39
      newly indexed Leap-2 shots still owed

## Chief Leap-3 bundles (2026-12-17 23:11 EST cycle)
- [ ] Shell/Settings Leap-3 (`1e9a82f6`, 448 lib + 5 bin tests):
      Settings UI to edit shortcuts / clear launch history;
      Alt+Tab/F5 arms resolve through ShortcutRegistry;
      nav-history persistence; Light/Dark/Glass screenshots
      (Recommended frecency, Did-you-mean); real-keyboard
      Alt+Left/Right + rebound-chord verification
- [ ] Mail/Calendar Leap-3 (`f1010d47`, mail 170 + calendar 150
      lib tests): GUI surfaces (send-later picker, follow-up/
      block/duplicate panels, tasks view, free-slot dialog) +
      Light/Dark/Glass screenshots; scheduled-send drain in
      main loop tick; follow-up auto-arm on send; VTODO in
      persist format + CalDAV sync; agent verbs for
      scheduled-send/follow-up/tasks/free-slots
- [ ] Calculator Leap-3 agent wiring: catalog 449 pins updated
      by chief; bus-reachability test for
      calculator.factor/anova/quadratic at integration batch

## Leap 6 distro / installer (2026-12-17, glint)
- [x] Read-only probing landed + tested (#286): disk
      classification refusals (boot medium, running root,
      mounted, virtual, unknown size), requirements checks,
      PCI driver inventory, per-partition identity fixtures;
      wizard wiring with refused-target blocking and labelled
      demo fallback; partitions Light/Dark/Glass shots indexed
- [x] Helper design doc (`docs/DISTRO_HELPER.md`) + sandbox
      executor refusal/success tests (76 lib + 5 e2e installer
      tests, `validate-distro.sh` OK); sandbox is image-file
      only, inert metadata, no device/mount/format
- [ ] QEMU install harness (gate 3): install plan -> virtual
      disk -> boot installed system -> first-boot wizard runs
      once; needs qemu + built ISO (local VM has no qemu)
- [ ] Persistence: green three-boot QEMU run against a built
      ISO, then LUKS variant (wrong-passphrase refusal;
      `--luks` currently refuses), then real USB proof
- [x] Privileged helper validation/IPC/audit/polkit (gate 1):
      strict sealed-manifest parser, job allowlist, helper-side
      re-probing/identity/refusals, one-request socket IPC,
      audit log, auth_admin policy staged in live image;
      installer 112 tests, validate-distro OK
- [x] Helper SO_PEERCRED peer checks + secret-fd plumbing
      (2026-12-18, glint): exact-match allow-uid/PKEXEC_UID
      policy before request read, peer in audit log, LUKS
      secret only on inherited fd (redacted, bounded,
      secret-missing/secret-unexpected refusals); installer
      114 tests + 3 helper e2e, offline
- [x] Helper sandbox execution backend: validated jobs run
      against a file-backed image + target root only (real GPT
      bytes with CRCs, config generation, locked account,
      LUKS honestly refused); installer 116 tests
- [x] Helper GUI polkit invocation client (2026-12-18,
      glint): preflight before prompt, pkexec argv plan,
      private socket dir, secret pipe fd, strict event
      parse; installer 122 tests + 3 client e2e vs real
      helper binary, offline (no real polkit daemon run)
- [x] Wizard-to-helper run bridge (2026-12-18, glint):
      WizardRun state machine (seal -> typed/digest confirm
      binding via helper parser -> validate/execute dispatch
      -> event stream mapped to Install progress, refusal
      explanations, cancel only before dispatch, secret
      never stored/rendered); installer 133 tests + 2
      wizard e2e vs real helper binary, offline
- [x] Rendered Install step consumes WizardRun (2026-12-18,
      glint): pure InstallStepView per phase (headline/detail,
      job rows, refusals, log tail, cancel only pre-dispatch),
      typed-device confirmation field, validate/execute via
      pkexec transport, LUKS execute blocked until passphrase
      field lands; installer 136 tests, install-step
      Light/Dark/Glass shots indexed, offline
- [x] LUKS passphrase field on Install step (2026-12-18,
      glint): masked passphrase + confirm entry, execute
      blocked until ready (empty/too-short/mismatch) without
      burning the one-shot run, secret consumed by transport
      and entry cleared, never stored/rendered/logged;
      installer 139 tests, install-step shots refreshed
- [ ] Real polkit daemon run in live session (helper
      invocation through an actual auth_admin prompt)
- [x] Live-image runtime dependency completeness
      (2026-12-18, glint): package list now ships the tools
      invoked/staged by name (polkitd/pkexec, cryptsetup,
      efibootmgr, GRUB/systemd-boot, ESP/root fs tools,
      snapper/timeshift, pactl/udisksctl/upower/rfkill/
      brightnessctl userspace, locales/keyboard/tzdata),
      validator presence-pinned in validate-distro
- [x] Snapshot tool configuration wired into first boot
      (2026-12-18, glint): crabby-snapshot-setup.service runs
      --boot-apply every boot (gated off recovery/smoke);
      installed btrfs root staged once, live/ext4/absent-snapper
      log a skip at rc0, idempotent already-ready, interrupted
      staging repaired config-untouched; fixture-tested in
      validate-distro.sh. Timeshift still needs the user's
      backup-device choice; subvolume conversion landed
      below, real snapshot/rollback proof stays owed below
- [x] `/.snapshots` btrfs subvolume creation/conversion
      (2026-12-18, glint): --apply creates .snapshots as a
      subvolume (0750) when the btrfs binary is present and
      falls back to a plain dir + owed note (still rc0) on
      create failure or absent btrfs; --convert-subvolume
      converts an empty plain dir, reports an existing
      subvolume at rc0, and refuses non-empty (snapshot data
      never moved; manual conversion), absent btrfs, no
      snapper config, symlink, missing/non-directory and
      non-root, with create failure restoring a plain 0750
      dir; --boot-apply converts a staged empty plain dir,
      logs conversion still owed at rc0 for non-empty/absent
      btrfs, and its repair path creates a subvolume;
      --status names subvolume/plain/non-empty-plain.
      Fixture evidence only (fake btrfs in
      validate-distro.sh); first real snapper run + real
      snapshot/rollback proof stay owed below
- [x] Helper security review (2026-12-18, glint): validation
      core, sandbox executor, GUI client and wizard bridge
      reviewed; findings fixed with regression tests (see
      docs/DISTRO_HELPER.md "Security review" — residual
      TOCTOU/disk-identity items recorded there)
- [x] Disk serial/WWN identity binding (2026-12-18, glint):
      sealed `disk_serial` checked against the helper's
      re-probe (`target-serial-mismatch` for a different or
      absent probed serial, `target-serial-unbound` for a
      plan sealed without a serial the helper can see,
      empty+none passes); malformed serial forms refuse at
      parse; audit log carries codes only. Fixture evidence
      in `helper::tests::serial_binding_matrix` +
      `malformed_disk_serial_forms_refuse_at_parse`
- [ ] Real-hardware serial/WWN proof (gate 5): probed
      serials on real SATA/NVMe/USB disks match the sealed
      binding end to end, incl. a same-model disk swap
      refusing; devices exposing neither serial nor WWN
      characterised (current evidence is fixtures only)
- [x] Interrupted-install recovery journal + classifier
      (2026-12-18, glint): journal records sealed manifest
      digest, device+serial binding, mode, journal phase
      and per-job module/destructive/phase (no secrets);
      guarded storage (atomic 0600 writes, symlink/fifo/
      corrupt refusal on load); classifier verdicts
      (not-started / resume-from-job / completed / manual
      intervention / identity mismatch) with the
      never-guess rule (started/failed destructive-class
      or unknown job is manual intervention, identity
      mismatch refuses);
      read-only `crabby-installer --journal-status PATH`
      (strict rc2 args, identity labelled not re-probed);
      installer 206 lib + 17 bin tests, offline.
      Fixture evidence only; see docs/DISTRO_HELPER.md
      "Interrupted-install recovery journal"
- [x] Journal-wired sandbox execution (2026-12-18,
      glint): `execute_sandbox_journaled` + helper
      `--journal PATH` (sandbox-only, strict rc2) create
      the journal validated/dispatched after preflight
      (preflight refusal leaves none), save per job
      start/done/failure, complete at end; pre-existing
      journal refused with classifier verdict, corrupt
      refused untouched, mid-run failure records the
      failed job with partition still pending; installer
      210 lib + 17 bin tests, offline. Fixture evidence
      only; real-execution journaling below stays owed
- [x] Sandbox resume execution (2026-12-18, glint):
      `execute_sandbox_resume` + helper `--journal PATH
      --resume` (sandbox-only, strict rc2: `--resume`
      requires `--execute-sandbox` and `--journal`, no
      repeats, refused with `--validate`/`--execute`)
      continue an interrupted journaled sandbox run only
      on a `Resume` verdict identity-bound to the
      presented manifest (digest, device/serial, job
      sequence); missing (`journal-missing`), unreadable
      (`journal-unreadable`), identity-mismatched
      (`journal-identity-mismatch`) and not-started /
      completed / manual-intervention
      (`journal-not-resumable`) journals refuse untouched;
      `Done` jobs skipped (GPT not rewritten when
      `partition` is done), partial target tree accepted
      only under `--resume`, journal transitions back to
      running and saves per job start/done/failure to
      `Completed`. Fixture evidence only, offline; the
      real-execution item below stays owed
- [x] Installer recovery surface (2026-12-18, glint):
      `recovery_surface` probes a journal path seam
      (`--recovery-journal` / `CRABBY_INSTALL_JOURNAL`, no
      guessed default) and surfaces the classifier verdict
      as a Welcome-step banner + read-only
      `--recovery-notice PATH` (strict rc2 args, exit 1
      only for corrupt); corrupt journals reported never
      ignored, missing shows nothing, resume disabled
      until identity re-probed verified, execution stays
      gate-refused; Light/Dark/Glass renders (gallery
      2139); installer lib + bin tests, offline.
      Identity re-probe wiring landed 2026-12-18 (glint):
      `--recovery-notice` and the GUI launch probe live
      disks (`probe_live_system`) and classify against the
      re-probed identity, and the new `--recovery-manifest
      PATH` modifier (GUI + `--recovery-notice` only,
      strict rc2 conflicts mirroring `--recovery-journal`)
      presents a sealed manifest whose digest is checked
      against the journal — bounded 1 MiB regular-file
      read, symlink/fifo/non-regular refused, unreadable
      or unverifiable manifest exits 1 with no notice on
      the CLI and shows a corrupt-style refusal banner in
      the GUI, never a silent unverified fallback; strict
      arg-parser + manifest-read fixture tests, offline.
      Fixture evidence only; real-execution item below
      (QEMU gate 3 / real-hardware gate 5, incl. swapped-
      disk identity refusal) stays owed
      2139); installer 235 lib + 17 bin tests, offline.
      Fixture evidence only; identity re-probe wiring and
      real-execution item below stay owed
- [x] Canonical install-journal placement (2026-12-18,
      glint): `journal_placement` discovery explicit >
      `CRABBY_INSTALL_JOURNAL` > canonical
      `/var/lib/crabby-installer/install-journal.txt`
      (`CRABBY_INSTALL_STATE_DIR` relocation, absolute
      only, empty selected values refuse with no fallback),
      guarded 0700 parent preparation (symlinked
      components refused, victim intact), live-tmpfs
      persistence warning; helper `--journal-state-dir`
      sandbox journaling/resume (conflicts `--journal`,
      strict rc2) and wizard canonical probing by default
      on GUI launch (missing = no notice, renders never
      probe); installer 245 lib + 19 bin tests, offline.
      Fixture evidence only; real-execution item below
      stays owed
- [ ] Helper writes the recovery journal during real
      execution + real recovery resume proof: canonical
      placement above proven to persist across reboot/
      power loss on real live media (tmpfs state dir
      without persistence does not), resume
      after interruption proven on QEMU (gate 3) and real
      hardware (gate 5), incl. power loss mid-destructive-
      job classifying as manual intervention and a swapped
      disk refusing on identity mismatch (sandbox-form
      resume above is fixture evidence only; real
      execution still gate-refused)
- [x] Helper implementation + security review landed
      (#559-#593): validation/IPC/audit/polkit staging,
      sandbox execution backend, GUI polkit client,
      wizard-to-helper bridge, LUKS passphrase field, and
      the security review above are in tree with offline
      tests. Still owed and kept unchecked below: the real
      execution backend, a real polkit daemon run, and
      gates 3 (QEMU install harness) / 5 (real hardware)
- [ ] Helper real execution backend; `execute_real` stays
      refused until gates 3/5 pass
- [ ] Real-hardware proof (gate 5): BIOS + UEFI install,
      dual-boot alongside shrink vs real Windows partition,
      Secure Boot story, driver/firmware verdicts on real
      PCI hardware (current evidence is VM + fixtures only)
- [ ] Update channel design + proof (gate 6): Debian +
      Crabby repo; signing/spending need Roshan
- [ ] Real snapper snapshot + rollback proof on an installed
      btrfs root: `crabby-snapshot-setup` staging and
      `/.snapshots` subvolume creation/conversion
      (status/plan/apply/boot-apply/convert-subvolume,
      live/non-btrfs/absent-snapper/existing-config/symlink
      refusals, non-empty plain dir left to manual
      conversion) are fixture-tested with a fake `btrfs` in
      `validate-distro.sh` only; on a real installed system,
      run snapper for the first time against the converted
      subvolume, take a snapshot, roll back, and boot the
      rolled-back system before claiming update rollback
      works (timeshift backup-device-choice flow likewise
      unproven)
- [x] Screen-reader/keyboard model over installer wizard
      steps with probed (non-demo) data states (2026-12-18,
      glint): `a11y.rs` per-step roles/labels/focus order/
      shortcuts/live-region announcements, `--a11y-tree`
      dump over demo and probed state; installer 148 tests
- [x] Keyboard pass over installer wizard + first-boot GUI
      (2026-12-18, glint): focus model synced from the
      renderer's semantic hit registry (same ids/order/
      disabled state), Tab/Shift+Tab wrap, arrows select in
      radio groups, Enter/Space = click handler, refused
      disks/blocked Execute/disabled footer/locked telemetry
      skipped by Tab and explained on click, step-change
      entry focus, teal focus ring Light/Dark/Glass,
      label-only status announcements, secrets never echoed;
      exact Tab order asserted per rendered step incl.
      probed-shaped refused-disk state; installer 164 tests
      after union with the a11y model, keyboard/partitions/
      install/privacy trios refreshed, gallery 1997 exact,
      offline
- [ ] Rendered screen-reader pass (Orca/AT-SPI) over the
      installer wizard on a live session with probed
      (non-demo) data states; platform accessibility bridge
      for the Crabby UI engine (semantic metadata and the
      a11y model exist, no AT-SPI/UIA tree is published and
      no real screen reader has verified the wizard yet)

## Explorer Leap-5 group-by + multi-key sort (2026-12-18, chief)
- [x] Core grouped_visible_order + grouped geometry
      (grouped_row_top/header_top/hit/content_height) unit
      tested: filtered subset, collapse hides rows, band/row
      hit inversion (19 grouping tests pass offline)
- [x] cargo check -p crabbyfiles passes (2 pre-existing
      warnings); app sort-filter test pass
- [ ] Screenshot evidence Light/Dark/Glass: grouped list bands,
      collapsed group, multi-key sort header badges
- [ ] Real-input proof: band click collapse/expand, wheel and
      keyboard scroll with bands, dual-pane grouped order
      (bands render single-pane list only), grid/columns/gallery
      grouped order without bands
- [ ] Persist group key + collapsed groups + secondary sort
      levels per folder/session (session stores primary only);
      localize group-by menu/status strings; local UTC offset
      for Modified buckets (UTC day used, as in filter)

## Chief Leap-6 bundles (2026-12-18 01:41 EST cycle)
- [ ] Explorer Leap-6: Light/Dark/Glass screenshots (grouped
      grid bands, dual-pane bands, localized group menu/status,
      collapsed group grid/dual); real-input grid/dual band
      click + wheel/keyboard scroll with bands; partial-language
      (hi/pt/zh/ko/it) group strings; Windows local-offset run
- [ ] Browser Leap-6 (307/0): catalog wiring for 4 new facade
      verbs (update_reading_item, export/import_reading_list,
      forget_history_host); tags/notes editor UI + import/export
      picker; suggestions dropdown rendering; reading-list
      Light/Dark/Glass trio with noted/tagged item
- [ ] Mail/Calendar Leap-6 (mail 205+5, cal 169+19+3, 0 fail):
      real ManageSieve server/TLS proof; automatic vacation
      trigger; Shift_JIS/GB18030/EUC tables; task GUI + CalDAV
      task wiring; catalog wiring for vacation_plan,
      queue_vacation_reply, task_occurrences
- [ ] Backup/Office/Store Leap-6 (381/0): catalog wiring for
      8 backup bundle/timeline verbs + store resolve_plan;
      bundle/timeline/resolve GUI surfaces; LibreOffice
      recalculation of ODS COM.MICROSOFT.* spellings; inspector
      chip Light/Dark/Glass trio
- [ ] Shell/Settings Leap-6 (508+6, 1 pre-existing packaged
      .desktop failure): Light/Dark/Glass screenshots (desktop
      drag/drop highlight, overflow flyout, settings search
      overlay); real-input drag proof Win/Mac; Settings GUI
      chord-capture surface

## Chief Leap-8 bundles (2026-12-18 cycle, catalog 505 -> 518)
- [ ] Explorer Leap-8 checksum: Tools-menu + status
      Light/Dark/Glass screenshots (create/verify entries,
      created/skipped/exists/truncated/empty/clean/failed
      status states); real-input create + verify on a real
      folder (incl. existing-manifest refusal and a tampered
      file reporting mismatch)
- [ ] Mail Leap-8 sender authentication: reading-pane auth
      banner Light/Dark/Glass screenshots (verified/caution/
      failed/unknown + display-name warning states); needs
      imported mail carrying real Authentication-Results /
      DKIM-Signature headers (demo mail has none)
- [ ] Browser Leap-8 tab groups: Glass trio (group chips,
      collapsed group, group-by-site result) plus gallery
      indexing of the new shots; chip-click real input
      (collapse/expand, rename/color via menu, close group)
- [ ] Store Leap-8 signed relations: GUI detail surface for
      depends/conflicts lines + install-gate refusal/allow
      states (screenshot Light/Dark/Glass); docs/UPDATES.md
      lines for the signed-manifest relations + gate
- [ ] Shell/Settings Leap-8 Search overlay: GUI render/drive
      wiring of the overlay model (open, type, filter chips,
      keyboard navigation, activate result) plus
      Light/Dark/Glass screenshots

## Chief Leap-9/Leap-10 bundles + integration catalog wiring (2026-12-18, catalog 518 -> 574)
- [ ] Explorer Leap-9 duplicate cleanup: plan/confirm UI
      Light/Dark/Glass screenshots (keep-rule cycling, group
      list, fingerprint-bound confirm, trash-only execution
      result); real-input run on a real folder with duplicates
      (incl. hidden/sensitive exclusions and a stale-plan
      refusal after a file changes)
- [ ] Browser Leap-9 site permissions: manager UI
      Light/Dark/Glass screenshots (defaults, per-site rows,
      block/ask/allow states, expiry); real-input tighten +
      reset in the GUI and agent verbs against a live profile
      (persist/reload round-trip, reset-refused-when-allow)
- [ ] Mail/Calendar Leap-9 free/busy scheduling assistant:
      GUI surface Light/Dark/Glass screenshots (attendee rows,
      slot verdicts across timezones, tentative-hold states);
      real VFREEBUSY import from another calendar client and
      hold place/release real-input proof
- [ ] Backup Leap-9 snapshot diff + KeepNewer dry-run: GUI
      Light/Dark/Glass screenshots (moved/kind-change/largest
      lists, dry-run kept-newer/blocked states); real-input
      diff + dry-run on real snapshots/targets (no writes)
- [ ] Shell/Settings Leap-9 privacy permission center:
      Settings page Light/Dark/Glass screenshots (kind
      overview, app matrix, prompt queue, recent-access log);
      real-input revoke/default-policy changes and prompt
      allow/deny flow on a live shell
- [ ] Integration catalog wiring (574): agent-host GUI/MCP
      discovery of the 18 Leap-9 verbs with real grants
      (readonly excludes sensitive site-permission/calendar/
      backup/privacy reads; unavailable
      browser.set_default_permission never grantable);
      confirmation-token flow for set/reset site permission,
      hold place/release, revoke/default-policy on Win/Mac

- [ ] Explorer storage analytics (Leap-10): Light/Dark/Glass
  screenshots of the storage view; real-folder proof on a large
  profile (hardlink dedupe, stale list, truncated flag).
- [ ] Browser session snapshots/crash recovery (Leap-10):
  Light/Dark/Glass screenshots; real profile proof that
  restore.txt persists/seeds across restart and restore merges
  deduped tabs without private/file/form state.
- [ ] Mail filter rules (Leap-10): Light/Dark/Glass screenshots;
  real-message dry-run/apply proof, body-condition grant refusal,
  forward plan creates draft only and sends nothing.
- [ ] Store update channels/rollback (Leap-10): Light/Dark/Glass
  screenshots; signed-manifest proof for update_plan fingerprint,
  channel-switch never-downgrade, rollback retention gates.
- [ ] Shell workspace layouts (Leap-10): Light/Dark/Glass
  screenshots; real restore/hotkey proof on live windows/monitors.
- [ ] Clock planning verbs (Leap-4, wired 2026-12-18): GUI
  Light/Dark/Glass + real-input check for parse/sleep/daylight/
  DST/pace surfaces.
- [ ] Text Editor diff/spell/fuzzy/sort-mode (Leap-4, wired
  2026-12-18): Light/Dark/Glass screenshots; real-document proof,
  body-grant refusal for diff/spell.

## Chief Leap-11 bundles + integration catalog wiring (2026-12-18, catalog 574 -> 612)
- [ ] Explorer Leap-11 batch rename: batch-rename dialog
      Light/Dark/Glass screenshots (chain/cycle/collision rows,
      blocked/unchanged states, staged temp steps) plus the
      operation-journal recovery prompt (interrupted batch,
      undo/redo states); real-input batch rename on a real
      folder incl. case-only rename on real Windows and macOS
      (case-insensitive volumes) and journal recovery with
      non-Unicode paths on real Windows/macOS
- [ ] Browser Leap-11 memory saver: discarded-tab affordance
      Light/Dark/Glass screenshots (discarded tab strip state,
      restore affordance, exceptions manager, threshold/mode
      settings); real audible/form-dirty/capture signals from
      the GUI host (facade evaluations are session-state only),
      real-input discard/restore/sweep on a live profile, and
      tightening-only proof (enable/remove-exception refused
      for agents, lowering threshold refused)
- [ ] Mail Leap-11 deferrals: snooze and send-later planner
      dialogs Light/Dark/Glass screenshots (presets, quiet
      hours/workday adjustments, DST gap/overlap wording);
      host timezone table proof (real tz transitions supplied
      by the host, not a fixed offset) and real-input
      schedule/cancel with GUI drain on tick (draft stays a
      draft, never shown as sent)
- [ ] Calendar Leap-11 conflict planner: conflict-audit dialog
      Light/Dark/Glass screenshots (overlap pairs/clusters,
      double-booked minutes, outside-working-hours, per-day
      load, ranked resolutions); real-input audit/suggest on a
      real multi-calendar store and apply-a-suggestion proof
      through update_event
- [ ] Backup Leap-11 retention dry run: retention dry-run panel
      Light/Dark/Glass screenshots (GFS tier decisions, pinned
      snapshots, safety gates, blocked verdict, reclaim
      estimate with unknown-unique count); real-input dry run
      on real snapshots with a strict policy text (deletes
      nothing, blocked plan cannot be applied)
- [ ] Office Leap-11 document history: history panel
      Light/Dark/Glass screenshots (keep/prune summary,
      crash-recovery candidate); real-document history proof
      with encoded entries from a live office session
- [ ] Shell/Settings Leap-11 bundle migration: settings
      import/export UI Light/Dark/Glass screenshots (per-page
      export, import plan with conflicts/refusals, profile
      migration plan, rollback); real-input export/import/
      rollback round-trip on a live shell (sensitive keys never
      exported, audit counts only)
- [ ] Widgets depth (Remy #446, wired 2026-12-18): board
      summary/layout/accessibility Light/Dark/Glass screenshots;
      real-input duplicate/todo add/toggle/clear-done with undo
- [ ] Login/lock depth (Remy #457, wired 2026-12-18):
      accessibility tree + diagnostics Light/Dark/Glass
      screenshots on real greeter/lock surfaces; host provider
      wiring proof (counts/labels only, no credential material,
      unlock/sign-in still never available to agents)
- [ ] Integration catalog wiring (612): agent-host GUI/MCP
      discovery of the 38 Leap-11/#446/#457 verbs with real
      grants (readonly excludes sensitive discard-exceptions/
      deferral-list/retention-dry-run/history-plan/settings-
      bundle/login-lock reads; unavailable
      browser.enable_memory_saver and
      browser.remove_discard_exception never grantable);
      confirmation-token flow for discard/restore, deferral
      schedule/cancel, settings apply/rollback, widget todo
      edits on Win/Mac
## Chief Leap-12 bundles + integration catalog wiring (2026-12-18, catalog 612 -> 631 incl. 4 wm depth auto-counted)
- [ ] Explorer Leap-12 duplicate-detection planner:
      duplicate-review dialog Light/Dark/Glass screenshots
      (pending/confirmed groups, keeper choice, escalation
      steps, safety gates, potential vs reclaimable bytes);
      host-executor wiring proof (scheduled partial/full
      hashes run by the host, confirmed groups handed to
      the trash-only cleanup plan, no delete list released
      from the metadata-only plan); real-input plan on a
      large real folder incl. hard links, protected/system
      copies, and hostile names on real Windows and macOS
- [ ] Browser Leap-12 import/export + site-permission
      planners: import/export dialog Light/Dark/Glass
      screenshots (format detection, add/update/reject
      counts, gated bookmarklets, credentials stripped,
      export byte size); permission-plan surface (outcome/
      source, one-time peek not consumed); host-executor
      wiring proof (apply import/export and grant/deny stay
      user/GUI actions, history variants refused without
      the history grant); real Netscape HTML/JSON files from
      real Chrome/Firefox/Safari exports on Win/Mac
- [ ] Mail Leap-12 conversation threading: threaded view
      Light/Dark/Glass screenshots (reply trees,
      missing-parent placeholders, cycle-broken and
      subject-fallback rows, unread/flag rollups); GUI
      wiring proof on a real multi-folder mailbox (bus
      returns counts/rollups only, subjects/participants/
      ids stay in the GUI); real-input threading over
      imported mbox with deep/cyclic References chains
- [ ] Calendar Leap-12 availability planner: availability/
      slot-picker Light/Dark/Glass screenshots (working
      windows, busy blocks, ranked slots, tentative
      overlap, rank modes); host wiring proof with a real
      timezone table and multi-calendar store (stored times
      read as UTC convention verified against GUI zones,
      DST window materialisation); real-input slot pick
      through create_event on Win/Mac
- [ ] Backup Leap-12 restore-point verification + prune
      guard: verification panel Light/Dark/Glass
      screenshots (tier decisions, quarantine, chain-
      blocked points, gates, prune-protected badges);
      host-executor wiring proof (scheduled sample/full
      re-hash runs in-window, quarantine disposition is a
      human action, prune executor refuses guard-refused
      candidates incl. last verified/ancestors/newest);
      real-input verify plan + prune guard on real
      snapshots with a strict policy text (deletes nothing)
- [ ] Store Leap-12 channel/entitlement planners: update
      surface Light/Dark/Glass screenshots (channel
      resolution, downgrade refusal, entitlement states,
      offline grace, rollout deferral); host wiring proof
      with real verified-manifest offers and host-supplied
      entitlement facts (no entitlement supplied = denied,
      never invented; nothing fetched/charged/installed by
      the planners); real staged-rollout bucketing parity
      with update_offers on Win/Mac
- [ ] Search/Shell Leap-12 federation planners: Start/
      search federation Light/Dark/Glass screenshots
      (tiered rows, merged sources, suppressed-private
      counts, private-mode state, forget-plan steps);
      host wiring proof (recents/files only from
      host-granted sources, clipboard never a federation
      source, history recording decision honoured by the
      host, forget executor confirmation-gated and
      local-only); real-input federation + forget on a
      live shell/search profile on Win/Mac
- [ ] WM depth verbs auto-counted since the 612 pin
      (wm.accessibility_tree/diagnostics/force_close/
      kill_window, Remy WM depth): bus dispatch + schemas
      still owed (currently descriptor-only, mutates=true
      by default incl. the two reads); wire or list
      unavailable, with Light/Dark/Glass + real-input proof
- [ ] Integration catalog wiring (631): agent-host GUI/MCP
      discovery of the 15 Leap-12 planner verbs with real
      grants (readonly excludes sensitive history-import/
      library-export/site-permission/threading/restore-
      point/federation reads; all 15 read-only, no
      confirmation or undo surface); real Windows/Mac/
      hardware proof for every planner surface above
      (VM/headless evidence only so far)
## Chief Leap-13 bundles + integration catalog wiring (2026-12-18, catalog 631 -> 645)
- [ ] Explorer Leap-13 organize-by-rules planner:
      organize dialog Light/Dark/Glass screenshots (rule
      editor, ready/blocked/skipped rows, collision
      resolution, folder creation, rule issues/shadowing);
      host-executor wiring proof (confirmed plan executed
      through the journal with undo, re-validation against
      a changed tree, no move released from a blocked
      plan); real-input plan + execute on a large real
      folder on real Windows and macOS
- [ ] Browser Leap-13 download-queue planner: downloads
      panel Light/Dark/Glass screenshots (slots, per-host
      caps, waiting/held reasons, budgets, retry times);
      host wiring proof (GUI supplies progress/throughput
      so stall detection engages, queue plan drives the
      real scheduler, executables stay held until the
      confirmed start); real-network download queue with
      slow/failing hosts on Win/Mac
- [ ] Mail Leap-13 retention/storage + calendar Leap-13
      transitions: retention/storage surfaces
      Light/Dark/Glass screenshots (policy editor,
      protected rows, quota projection, age/folder/domain
      buckets, largest messages); host-executor wiring
      proof on a real mailbox (archive/trash apply is a
      confirmed user action, expunge separate, nothing
      moved by the planner); transition surface
      Light/Dark/Glass (legs, leave-by, tight/impossible
      severity, buffer collisions, proposals) with real
      timezone/location input and caller travel estimates
      on Win/Mac (no geocoding claim)
- [ ] Backup Leap-13 coverage / office compare-merge /
      store rollout-wave planners: coverage panel
      Light/Dark/Glass (verdict, RPO headroom/deadline,
      gap breaches, location classes, RTO estimate) with
      host wiring proof (real verification history and
      location registry feeding verified/offsite points,
      restore rate measured not invented); Writer
      compare/merge Light/Dark/Glass (word diffs,
      conflict rows, manual resolution) with host wiring
      proof (applying a merge is a confirmed edit with
      undo, conflicts never auto-applied); store rollout
      surface Light/Dark/Glass (wave decision, blockers,
      device bucket, promotion checklist) with real
      signed-manifest percentages and publisher pipeline
      proof on Win/Mac
- [ ] Shell Leap-13 session-restore + search Leap-13
      index-maintenance planners: session-restore
      Light/Dark/Glass (health score, crash-loop
      quarantine, restore waves, skips with reasons);
      host-executor wiring proof (real login restore on
      Win/Mac/Linux with monitor topology changes, scale
      changes, already-running and missing apps, titles
      withheld at the bus); index-maintenance surface
      Light/Dark/Glass (per-root action/reason/estimates,
      health grade, deferrals) with host wiring proof
      (real index statistics feeding the planner, planned
      privacy purge executed confirmation-gated, battery/
      disk conditions from the real host)
- [ ] Integration catalog wiring (645): agent-host GUI/MCP
      discovery of the 14 Leap-13 verbs with real grants
      (readonly excludes sensitive retention/storage/
      transitions/coverage/compare/merge/session/index-
      maintenance reads; plan_session_restore
      confirmation-token flow, host executes); real
      Windows/Mac/hardware/network/mailbox proof for
      every planner surface above (VM/headless evidence
      only so far)
- [ ] Pre-existing failure on the Leap-13 base (not
      introduced by catalog wiring):
      suite::packaged_desktop_files_match_registry
      (shell+search run: 599 + 99 tests, this 1 failure);
      fix the packaging registry drift and re-run
- [x] Complete-OS later settings models (env/scheduler/
      optimize/troubleshoot, 2026-12-18): rendered page
      Light/Dark/Glass for the four new core pages
      (system.advanced, apps.scheduler,
      system.optimize-drives, update.troubleshooting) —
      `screenshots/settings/applet-{advanced,scheduler,
      optimize,troubleshooting}-{light,dark,glass}.png`
      via tools/render-applet-screenshots.sh
- [ ] Complete-OS later settings models backend wiring proof (env apply to new processes,
      scheduler host executor firing due tasks, trim/
      defrag via privileged helper on real SSD/HDD,
      troubleshooter probes + confirmed fix plans on a
      real host) — pure-model unit evidence only so far
- [x] Complete-OS later applet models round 2 (storage
      spaces/policy/config editor/color/fonts/charmap,
      2026-12-18): rendered page Light/Dark/Glass for the
      six new core pages —
      `screenshots/settings/applet-{storage_spaces,policy,
      config_editor,color,fonts,charmap}-{light,dark,glass}.png`
- [ ] Complete-OS later applet models round 2 backend wiring proof (pool create
      via privileged helper, policy apply, config file write,
      ICC assignment to display backend, font install/enable,
      glyph rendering + clipboard copy) — pure-model unit
      evidence only so far
- [x] Complete-OS later applet models round 3 (remote/
      power plans/phone-modem/graphics diagnostic/family/
      explorer options/speech, 2026-12-18; applet map
      61/61): rendered page Light/Dark/Glass for the seven
      new core pages —
      `screenshots/settings/applet-{remote,power_plans,
      phone_modem,graphics_diag,family,explorer_options,
      speech}-{light,dark,glass}.png`
- [ ] Complete-OS later applet models round 3 backend wiring proof (remote host
      enable + auth, power-plan apply via privileged
      helper, modem enumeration, GPU/driver probing,
      family enforcement, explorer option consumption by
      CrabbyFiles, speech engine + microphone calibration)
      — pure-model unit evidence only so far

- [x] Applet native Settings rows (2026-12-18, glint):
      all 17 applet model modules render native rows()
      (labels/descriptions/kinds, scalar ids = serialized
      text keys so stored overrides keep applying) instead
      of the registry text dump; crabby-shell 696 lib + 7
      bin tests, registry test pins no text-dump fallback
- [x] Applet native rows: rendered Light/Dark/Glass pass
      over the 17 applet pages with native rows
      (2026-12-18, glint; 51 shots, all distinct, advanced
      glass + remote light visually checked; gallery
      2003 -> 2054 exact); backend wiring proof per
      module stays owed above
- [x] Core settings categories: rendered Light/Dark/Glass
      pass over the 16 core categories (2026-12-18, glint;
      48 shots via tools/render-settings-screenshots.sh, all
      distinct, display-glass + network-light visually
      checked; gallery 2054 -> 2102 exact). Duplicate
      unchecked applet-rendered item from the #596 union
      removed (checked item above is the record)
- [x] Applet file backends round 1 (2026-12-18, glint):
      `settings_applet_backends` guarded per-module state
      files for the 16 text-form applet modules (graphics_diag
      report-only), override merge + parser validation, row
      overlay under overrides, honest applied/stored-only
      suffixes; external syncs env -> environment.d, hidden
      fonts -> fontconfig reject conf, scheduler -> systemd
      user units (written, not enabled); color state-only
      (colord not driven). crabby-shell 746 lib + 13 bin
      tests (8 new incl. symlink/fifo victim-intact)
- [x] Applet backends round 2 consumers (2026-12-18,
      glint): `settings_applet_consumers` — config-editor
      materializes non-protected tree to
      `crabby/config-tree.txt` + `load_config_value` reader
      (protected never served); power-plans active timeouts
      synced to `crabby/power-plan.txt` +
      `effective_timeouts_now` idle-watcher read side
      (lid/button/processor not applied, said so);
      explorer-options via `explorer_view_defaults` (toggles
      + folder memory); charmap copy buffer to 0600
      clipboard seam (system clipboard not driven); policy
      via `policy_gate`/`agent_access_allowed` (computer
      scope wins); family via `family_decision`
      (bedtime/screen-time/category); troubleshooting
      observe-only host probes + report file;
      remote/speech/phone/storage/optimize explicitly
      state-only in the apply status. Fixture tests incl.
      symlink victim-intact
- [x] Complete-OS applet consumers round 5 (2026-12-18,
      glint): `idle_actuators` per-session argv plans +
      batch coalescing (lock-before-suspend fail-closed,
      Wayland display-off refused) + timeout-bounded
      executor seam (fake/true/false/missing/sleep tests,
      no real systemctl/loginctl/xset run); `family_session`
      watcher (whole-minute accrual cadence, warn/block
      transitions, corrupt-state accrual retained,
      symlink victim-intact); `policy_audit` guarded
      bounded 0600 decision log (rotation, corrupt/symlink
      refusal, sanitization). crabby-shell 834 lib + 16 bin
      offline; model/fixture evidence only
- [x] Complete-OS applet consumers round 6 (2026-12-18,
      glint): `session_services` orchestrator — one
      injected-input tick drives idle_watcher -> actuator
      batch via executor seam, family_session events, and
      policy_audit recording of family-block and idle
      lock/sleep/hibernate dispatch/refusal decisions
      (audit failure surfaced, never fatal), next-wake =
      min(idle deadline, family cadence, caller cap).
      crabby-shell 892 lib + 16 bin offline (14 new,
      fake executor); model/seam evidence only
- [x] Complete-OS applet consumers round 7 (2026-12-18,
      glint): `session_services_loop` runner — bounded
      sysfs Mains/online AC probe (fail-safe AC),
      activity seam-file mtime probe (metadata only),
      civil date/hour from epoch + fixed tz offset
      (leap/negative tested), wake-capped loop with
      max-ticks and dry-run executor, `crabby-shell
      session-services` CLI (strict rc2 args,
      --once/--max-ticks/--dry-run/--family-child).
      crabby-shell 925 lib + 18 bin offline (14 new loop
      tests); fixture/seam evidence only, CLI smoke
      --once --dry-run in isolated env
- [x] Complete-OS applet consumers round 8 (2026-12-18,
      glint): packaged systemd user unit
      `packaging/linux/systemd/crabby-session-services.service`
      defaults to `--dry-run` (real blank/lock/suspend only
      via explicit drop-in; Balanced defaults are nonzero),
      activity seam `%t/crabby-session/activity.seam` with
      guarded `--touch-activity` producer mode in the CLI
      (strict conflicts, symlink/non-regular refusal,
      0600 create); unit pins + mutation fixtures in
      test-packaging. Fixture/seam evidence only, no systemd
      user session run
- [x] Complete-OS applet consumers round 9 (2026-12-18,
      glint): family-gate seam — `crabby-shell family-gate
      --child NAME [--publish]` publishes the
      `family_decision_now` verdict to guarded strict-format
      `applets/family-gate.txt` (atomic 0600, symlink refusal,
      strict rc2 CLI, report-only default); crabby-auth shared
      bounded parser + guarded loader + fail-closed stale
      evaluation; crabby-login/crabby-lock consult
      `CRABBY_FAMILY_GATE_FILE` and refuse the model auth
      attempt with the family reason before lockout/
      authenticator (no lockout penalty, preview honesty
      kept). Fixture/model evidence only
- [x] Family-gate auto-publish wiring (2026-12-18, glint):
      `session_services` tick publishes `applets/family-gate.txt`
      on verdict change when a family child is configured
      (`publish_family_gate` config, default on; CLI
      `--no-family-gate-publish` strict rc2 opt-out, conflicts
      with `--touch-activity`; publishing happens even under
      `--dry-run`, which only stops idle actuators; summary
      line gains `family_gate_publishes`/`family_gate_errors`);
      packaged unit comment + test-packaging pins document the
      drop-in behavior and the `CRABBY_FAMILY_GATE_FILE`
      pointer login/lock need. Fixture/model evidence only —
      live greeter/session enforcement stays owed in the
      live-session item below
- [x] Session-services DST timezone database (2026-12-18,
      glint): `LoopOptions.tz_database` resolves the family
      date/hour offset per tick via `TzDatabase::offset_at`
      (fixed `tz_offset_secs` remains the fallback), CLI
      `--tz-file PATH` opt-in (conflicts with
      `--tz-offset-secs`/`--touch-activity`, duplicate/
      value-less rc2, unreadable/invalid file rc2 at
      startup, never re-read, no system-zone discovery).
      Synthetic TZif v1 fixture: spring-forward tick flips
      local 18:59 to 20:00 and the family decision to
      Bedtime, fixed-offset control stays allowed.
      Fixture evidence only; live real-tzdata proof stays
      in the applet-backends live-session item below
- [x] Session input-device activity, metadata-only opt-in
      (2026-12-18, glint): `SysfsProbe::with_input_activity_dir`
      builder + CLI `--activity-input-dir PATH` (e.g.
      `/dev/input`, strict rc2: duplicate/missing/empty value,
      conflicts with `--touch-activity` producer mode).
      Activity is seam-file mtime OR input-dir activity:
      bounded scan of `event<digits>` entries' mtime metadata
      only — input devices are never opened and no input
      events are read; a missing/unreadable directory counts
      as no activity. Packaged unit default unchanged
      (seam-only, `--dry-run`; input dir is a drop-in opt-in,
      documented in unit comments). Fixture-only evidence;
      live-session proof (real `/dev/input` mtimes advancing
      on actual keyboard/mouse use) stays owed in the
- [x] Session-services status seam round 11 (2026-12-18,
      glint): counts-only `session_services_status` seam
      published by the loop on start/each tick/finish when
      `--status-file PATH` is given (state, tick/action/
      family/audit/status-error counts, next wake, dry-run
      and family-child flags, epoch stamps; no names, paths,
      or command text), publishing errors counted in
      `status_errors` (loop summary + done line) and never
      fatal; CLI reader `--status --status-file PATH` prints
      one summary line (conflicts with every loop flag except
      `--status-file`, `--status-file` conflicts with
      `--touch-activity`, repeated/empty/value-less rc2,
      load/parse failure exit 1); packaged unit publishes
      `%t/crabby-session/status.txt` under its
      `RuntimeDirectory` (still `--dry-run` by default) with
      test-packaging pins + mutation fixtures (dropping
      `--status-file`/`RuntimeDirectory` or desyncing the
      seam path caught). crabby-shell 1010 lib + 35 bin tests pass offline.
      Fixture/model evidence only — a live UI consumer and
      live-session proof (real systemd user session
      publishing and being read back) stay owed in the
      live-session item below
- [ ] Applet backends live-session proof: environment.d at
      login, fontconfig rejection in a real app, systemd
      timer enable/fire, colord assignment, agent facade
      consulting `policy_gate`, a real greeter/session-lock
      consuming the round-9 family-gate seam (login/lock
      previews consult it; enforcement in a real session
      owed), shell file views consuming
      `explorer_view_defaults`, session loop driving
      `session_services` with real input-device activity
      and blank/lock/suspend on a live session (runner +
      CLI landed round 7, packaged dry-run unit + touch
      producer round 8, activity is the seam file and/or
      the opt-in `--activity-input-dir` `event<digits>`
      mtime metadata (devices never opened, no events read;
      missing/unreadable dir = no activity) with fixture
      evidence only — real `/dev/input` mtimes advancing on
      actual keyboard/mouse use in a live session is still
      owed; `--tz-file` DST offset resolution is synthetic-TZif
      fixture evidence only — a real system tzdata file
      across a live DST transition, incl. tzdata-update/
      zone-change restart behavior, is still owed), family session
      watcher observing a real login, policy audit written
      by the real agent facade,
      per-module rendered proof that backend state shows
      in the page
- [x] Applet backends round 4 planning/probe models
      (2026-12-18, glint): `settings_applet_plans` (storage
      pool plan, optimize eligibility, color assignment
      plan) + `settings_applet_probes` (remote host/session
      validation, modem inventory + dial plan, voice
      inventory + calibration plan); bounded hostile-input
      parsers, refusal-collecting validators, fixture tests.
      Planning only; execution/enablement stays owed above

## Compat guest-agent binary (2026-12-18, glint)
- [x] `crabby-guest-agent` session loop vs fixture host over
      real Unix socket (caps honesty, initial announce,
      clipboard both ways with echo suppression, feed diff,
      host shutdown) + end-to-end against host-side
      `guest-agent serve`; compat 198 lib tests
- [x] Host serve status seam (`guest-agent serve
      --status-file PATH`, also via `vm guest serve`;
      2026-12-18, glint): counts-only strict snapshot
      (atomic 0600, symlink refusal) tracking
      listening/serving/ended/failed + cumulative counts
      across sessions, `guest-agent status` strict reader,
      unwritable-seam/bind-failure/corrupt refusals;
      fixture/socket CLI evidence. Shell/UI consumer and
      live guest item below still owed
- [x] Managed `vm guest status` seam consumer
      (`vm guest <registry> <name> status
      --status-file PATH`, 2026-12-18, glint): composes
      the no-connect socket probe with strict
      `read_serve_status` parsing of the counts-only
      snapshot (strict rc2 args before the registry read:
      `--status-file PATH` once only, unknown/repeat/
      missing value refused; no flag = unchanged report;
      `plan` advertises the flag); socket verdict first,
      then state/stopped + session/message/window-control
      counts with the last-reported-not-proof-of-life
      note, corrupt/missing seam refused rc1 with the
      socket verdict still printed, inconsistent pairs
      flagged (`listening`/`serving` + absent socket =
      inconsistent/stale; `ended`/`failed` + present
      socket = possibly stale socket), exit 0 only for
      socket present + seam parses + `listening`/`serving`
      (else 1); fixture/socket CLI evidence. Shell/UI
      consumer and the live guest item below still owed —
      the snapshot stays last-reported state, not proof
      of life
- [ ] Live guest verification: agent inside a real QEMU guest
      over the virtio-serial chardev (windows/clipboard seams
      fed by a real enumerator/bridge), reconnect across VM
      snapshot revert; native clipboard replacing the
      remaining seam (X11 + Wayland enumerators landed, see
      below)
- [x] Host multi-session serve (`guest-agent serve
      --max-sessions N [--accept-timeout-secs N]`,
      2026-12-18, glint): default stays one session;
      sequential fresh sessions on one listener, a session
      error does not stop later sessions, accept wait
      bounded per connection (default the io timeout),
      `--send-file` re-offered until the guest confirms
      storage so an interrupted transfer can resume on the
      next connection; fixture/socket evidence. Live guest
      reconnect across snapshot revert still owed (item
      above)
- [x] Managed guest channel bridge (`vm guest
      <registry> <name> plan|status|serve`, 2026-12-18,
      glint): resolves the saved spec's guest-agent socket
      and clipboard policy (`--no-clipboard` honoured, raw
      serve cannot), status probes without connecting
      (absent/present/regular-file/symlink, victims
      intact), serve dry-run default and executed serve
      against the real `guest-agent client` over the saved
      socket; strict rc2 args, no-socket spec refused with
      remedy. Fixture/socket evidence; live guest item
      above still owed

## Chief Leap-14 bundles + integration catalog wiring (2026-12-18, catalog 674 bundle -> 691 union)
- [ ] Explorer Leap-14 transfer planner: transfer dialog
      Light/Dark/Glass screenshots (conflict rows,
      worker lanes, ETAs, verification plan, blocked/
      skipped reasons); host-executor wiring proof
      (confirmed plan executed through the journal with
      undo, re-validation against changed source and
      destination trees, resume from validated checkpoints
      only, no copy released from a blocked plan); real
      large-tree transfer on real Windows and macOS
- [ ] Browser Leap-14 site-data planner: site-data panel
      Light/Dark/Glass screenshots (usage rollups, quota
      verdicts, cleanup preview, protected/persistence
      exemptions); host wiring proof (real store inventory
      feeding entries/policy, confirmed clear_data as the
      only execution path, clear_site_data stays
      unavailable under every grant incl. `*`); real
      profile with partitioned third-party data on Win/Mac
- [ ] Mail Leap-14 outbox + calendar Leap-14 series split:
      outbox surface Light/Dark/Glass screenshots (release/
      hold/defer/dead-letter rows, backoff and wake times);
      host-executor wiring proof on a real mailbox (drain
      plan drives the real sender, accepted recipients
      never re-sent, auth hold respected); series-split
      surface Light/Dark/Glass (kept/migrated counts,
      truncation, override migration) with real timezone
      input and confirmation flow on Win/Mac
- [ ] Shell Leap-14 digest + search Leap-14 smart folders:
      digest surface Light/Dark/Glass screenshots (due
      sections, held items, bypass/exclusion counts);
      host wiring proof (real local clock/timezone feeding
      weekday/minute, due digest presented once, timer
      armed for next release, bodies never shown);
      smart-folder surface Light/Dark/Glass (criteria
      editor, presets, match explanations, caps) with host
      wiring proof (real index/filesystem entries feeding
      evaluation, no directory created by evaluating)
- [ ] Backup Leap-14 drill / office lint / store offline
      bundle planners: drill panel Light/Dark/Glass
      (due state, selected point, checklist, budgets) with
      host wiring proof (real drill/verification/location
      history feeding the planner, rehearsal restore into
      scratch on real hardware); lint surface
      Light/Dark/Glass (findings by kind/location, score)
      with host wiring proof (fixes are confirmed edits
      with undo, lint itself fixes nothing); offline-bundle
      surface Light/Dark/Glass (items, volumes, blockers,
      fingerprint) with real signed-manifest bundle
      carried to an offline machine and contents verified
      exact-match on Win/Mac
- [ ] Paint Leap-5 imaging reads: image-stats/wand-probe
      surfaces Light/Dark/Glass screenshots (dominant
      colours, percentiles, wand bounds/perimeter); host
      wiring proof on a real canvas (probe preview matches
      the confirmed fill region exactly, stats match the
      histogram surface)
- [ ] Integration catalog wiring (691 union): agent-host GUI/MCP
      discovery of the 18 Leap-14/Paint verbs plus the
      4 Paint pro-tools and 7 Text Editor body reads with real
      grants (readonly excludes sensitive outbox/series-
      split-plan/digest/smart-folder/drill/lint reads;
      split_series confirmation flow; clear_site_data
      unavailable under `*`); real Windows/Mac/hardware/
      network/mailbox proof for every planner surface
      above (VM/headless evidence only so far)
- [ ] Notifications catalog gate: host wiring proof for
      list/upsert/remove focus schedules against the live
      notification center (adapter state only so far;
      readonly excludes list_schedules and the now-wired
      sensitive metadata-only notifications.list_redacted);
      host proof that list_redacted never returns titles/
      bodies against the live center
- [ ] Pre-existing failure on the Leap-14 base (not
      introduced by catalog wiring):
      suite::packaged_desktop_files_match_registry
      (shell run: 617 tests, this 1 failure); fix the
      packaging registry drift and re-run

- [x] Native X11/EWMH enumerator (`x11_enum.rs` +
      `crabby-guest-agent feed --from x11 [--display DISPLAY]`,
      2026-12-18, glint): pure-std wire protocol over the
      display socket, Xauthority cookie auth, real focus from
      `_NET_ACTIVE_WINDOW`, hidden/desktop/dock skipped,
      bounded timed reads, TCP displays refused; fixture X
      server tests (auth offered, title fallback, focus,
      skips, missing client list honest error); compat 227
      lib tests. No live guest X session verified
- [x] Native Wayland enumerator (`wayland_enum.rs` +
      `crabby-guest-agent feed --from wayland
      [--display DISPLAY]`, 2026-12-18, glint): pure-std wire
      protocol over the compositor socket, registry sync,
      `zwlr_foreign_toplevel_manager_v1` bind (missing global
      = honest error), title/app_id/state events, activated =
      focused, minimized/untitled skipped, socket confined to
      `$XDG_RUNTIME_DIR`, bounded timed reads; fixture
      compositor tests (focus, skips, missing-manager error,
      socket-resolution rules); guest sync `--feed wayland`
      native cycle in test-packaging. No live guest Wayland
      session verified
- [x] Windows-feed producer (`window_feed.rs` +
      `crabby-guest-agent feed --from wmctrl|sway|hyprland`,
      2026-12-18, glint): fixture enumerator output for all
      three sources round-trips through `parse_windows_feed`;
      malformed/duplicate/multiple-focus/fold-collision inputs
      refuse; atomic 0600 write + symlink refusals tested;
      compat 214 lib tests
- [x] Guest seam sync loop + systemd user units
      (`packaging/guest-agent/crabby-guest-sync.sh`,
      2026-12-18, glint): enumerator/clipboard-reader output
      piped into the bounded producers, host seam applied
      with fixed writer argv, last-applied echo suppression,
      0700/0600 state, symlinked-state refusal; fake-tool
      fixture cycles in test-packaging.py
- [ ] Feed producer against real `wmctrl`/`swaymsg`/`hyprctl`
      output inside a guest (fixture text only so far)
- [x] Clipboard-seam bridge (`clipboard_bridge.rs` +
      `crabby-guest-agent clipboard --from/--apply
      xclip|xsel|wl`, 2026-12-18, glint): intake validation
      matches daemon announce rules (empty/oversize/binary/
      control/truncated-PNG refuse, at-cap text passes);
      atomic 0600 seam write + symlinked parent/target
      refusal with victim intact; format-aware apply-plan
      (PNG target for xclip/wl, xsel+PNG refuses, shell
      quoting); bounded regular-only intake read
- [x] Native X11 clipboard (`x11_clipboard.rs` +
      `crabby-guest-agent clipboard --from x11` /
      `--apply x11`, 2026-12-18, glint): TARGETS negotiation
      (PNG preferred, UTF8/text aliases, STRING Latin-1
      conversion, TARGETS-refusal fallback), INCR
      reassembly and INCR serving over 64 KiB, oversize
      refused whole by bytes-after, serve window ending on
      SelectionClear, sync loop native intake + background
      serve with echo suppression; fixture X server +
      fake-agent cycles
- [x] Native Wayland clipboard (`wayland_clipboard.rs` +
      `crabby-guest-agent clipboard --from wayland` /
      `--apply wayland`, 2026-12-18, glint): data-control
      client (ext preferred, zwlr fallback, neither =
      honest error), mime negotiation (PNG preferred, then
      UTF-8 text), SCM_RIGHTS pipe transfer bounded by the
      seam cap, serve window ending on cancelled with
      unknown-mime refusal, sync loop native intake +
      background serve with echo suppression; fixture
      compositor + fake-agent cycles
- [ ] Clipboard bridge against real `xclip`/`xsel`/
      `wl-clipboard`, native X11 clipboard against a live
      guest X session, and native Wayland clipboard
      against a live guest Wayland session (fixture
      evidence only so far); sync loop above is
      fixture-proven only
- [x] Drag-drop seam (`drag_drop.rs` + daemon
      `--drag-drop-dir` + `crabby-guest-agent drag-drop
      --offer/--clear/--show-inbox`, 2026-12-18, glint):
      cap offered only with the seam directory; outbox
      name list validated by the protocol rule
      (path/duplicate/over-cap refuse, torn list keeps last
      good + error transition), initial + changed offers
      announced, inbound host offer recorded atomically
      0600 to inbox and never materialized; producer/
      consumer CLI strict args, dry-run default; compat
      223 lib tests incl. fake-host session
- [x] Drag-drop service-unit sync loop (2026-12-18, glint):
      watched drop directory bridge (`drag_drop.rs`
      scan/sync + `drag-drop --sync-drop`, sync script
      `--drag-drop watch|none` default watch, agent unit
      `--drag-drop-dir`, checker + test-packaging pins);
      sorted regular file/dir base names offered, dotfile/
      symlink/other skipped+counted, hostile/over-64/
      over-256 listings refuse whole, torn seam untouched,
      inbox mirrored to `received.names`, names only;
      fixture/fake-agent evidence
- [x] Guest window-control requests (2026-12-18, glint):
      protocol kinds 19/20 + `WINDOW_CONTROL` cap
      (host-originated focus/close, known-open-window
      validators both sides, id 0 refused), daemon
      `--window-control-file` seam queue (session header,
      seq lines, 0600, symlink refusal, unknown-id
      counted not queued), host `guest-agent serve
      --focus-window/--close-window` queue (sent once
      after announcement, unsent counted, no resend
      across sessions), sync-loop apply via native X11/
      wmctrl/swaymsg with whole-seam validation +
      applied-seq state (hyprland/native-Wayland counted
      unapplied), unit wiring + checker/test-packaging
      pins; fixture/fake-tool/socket evidence
- [x] Native X11 window-control apply (2026-12-18,
      glint): `crabby-guest-agent window-control --apply
      x11 --request focus:ID|close:ID --execute` (EWMH
      client messages, unknown id refused still rc0,
      dry-run plan without `--execute`), sync loop x11
      feed applies natively with no wmctrl needed
      (wmctrl feed still wmctrl, sway still swaymsg),
      checker pins + test-packaging fake-agent argv/
      failure-count fixtures; fixture evidence only,
      live WM/guest proof still owed below
- [x] Native Wayland window-control apply (2026-12-18,
      glint): `crabby-guest-agent window-control --apply
      wayland --request focus:ID|close:ID --title TITLE
      --execute` (foreign-toplevel activate/close matched
      by exact unique title, since handle ids are
      connection-local; zero/duplicate title matches
      refused still rc0, dry-run plan prints title length
      only), sync loop wayland feed resolves id -> exact
      feed title (absent/empty counted unapplied, agent
      not called; hyprland still unapplied), checker pins
      + test-packaging fake-agent argv/unapplied fixtures;
      fixture evidence only, live guest proof still owed
      below
- [x] Hyprland window-control apply (2026-12-18,
      glint): `crabby-guest-agent window-control --apply
      hyprland --request focus:ID|close:ID --title TITLE
      [--hyprctl-bin PATH] --execute` (re-reads `hyprctl
      clients -j`, dispatches focuswindow/closewindow by
      address matched by exact unique title, since feed
      ids are folded 64-bit addresses; zero/duplicate
      title matches refused still rc0, dry-run plan
      default, hyprctl failure non-zero), sync loop
      hyprland feed resolves id -> exact feed title
      (absent/empty counted unapplied, agent not called),
      checker pins + test-packaging fake-agent argv/
      unapplied fixtures (wmctrl/swaymsg not called);
      fixture evidence only, live Hyprland guest proof
      still owed below
- [ ] Window control against a live guest session (real
      native-X11/wmctrl/swaymsg focus+close against a
      real window manager, title-matched Wayland
      foreign-toplevel activate/close against a real
      compositor, and title-matched Hyprland hyprctl
      focuswindow/closewindow dispatch in a live
      Hyprland guest, host confirmation via
      announcements)
- [ ] Drag-drop seam against a real guest file manager /
      host drop target inside a live guest (fixture hosts
      only so far); real drag start/drop event capture
      (the watched directory is an operator bridge, not a
      display-protocol drag source)
- [x] Guest-agent file transfer (2026-12-18, glint):
      protocol kinds 12-17 + `FILE_TRANSFER` cap
      (offer = base name/size/SHA-256, accept before
      chunks, in-order chunks, digest+size verify before
      `FileStored`), sender/receiver endpoints (existing
      plain inbox dir, `.part` O_EXCL 0600, no-overwrite
      final name, symlink-refused sender), host
      `guest-agent serve --file-inbox/--send-file/
      --file-max-mib`, client `--caps file` +
      `--send-file/--file-inbox/--file-max-mib` (dry-run
      plan), daemon `--file-inbox/--file-outbox/
      --file-max-mib` with `.sent` rename on host
      confirmation, packaged unit file dirs + checker
      pins; fixture-file and socket-host evidence,
      strict-arg unit tests. No live guest channel yet
- [ ] Live guest channel file transfer: host <-> agent
      inside a real QEMU guest, both directions, incl.
      abort/overwrite-refusal against a real inbox
- [ ] Virtio-serial wiring proof for the guest-agent
      channel (chardev + virtserialport fragments are
      plan-level; no QEMU run has carried the protocol)
- [ ] Windows guest agent (daemon is Linux/Unix only;
      Windows seamless guests have no Crabby agent)
- [x] Large-file soak at the 512 MiB protocol ceiling
      over a socket host (2026-12-18, glint): ignored
      `soak_512mib` test, run explicitly, full
      `MAX_FILE_BYTES` transfer guest client -> host serve
      over a local Unix socket, deterministic streaming
      content (never held whole in RAM), 2048 chunks of
      256 KiB, stored size + SHA-256 verified streaming,
      pre-existing inbox file untouched, no
      partial/sidecar left; stays ignored in normal suites
- [ ] Large-file soak at the 512 MiB protocol ceiling
      over a live guest channel (chunk/message caps,
      timeouts, memory on the real virtio-serial path)
- [ ] File resume over a live guest channel: interrupted
      transfer inside a real QEMU guest resumed in both
      directions (retained partial/sidecar in the real
      inbox, suffix-only resend, stale/active-state
      operator clearing); socket/socketpair evidence only
      so far
- [x] Guest protocol malformed-frame + hostile-sequence
      audit (2026-12-18, glint): deterministic mutation corpus
      over the frame codec (~68k cases: every truncation,
      byte flips, length lies incl. oversize refused from the
      header, unknown kinds 0/19-255, inner field lies,
      stream cap boundary 65536/65537; canonical re-encode
      invariant) + session-validator hostile sequences and
      48k-step seeded fuzz (caps escalation, transfer verb
      abuse both directions, concurrency/window caps,
      post-shutdown refusals). Holes fixed: `accept` re-runs
      codec structural validation for constructed messages,
      empty drag-drop offer refused on the wire,
      `note_file_offer_sent` requires Ready,
      double `note_file_complete_sent` refused; compat 281
      lib + 12 + 12 audit tests. Fixture evidence only; live
      guest proof stays owed above

## Explorer Trash service + browser (2026-12-18, chief lane 1)
- [x] Core trash_service unit tests (offline): deletion-date
      parsing (offsets/fraction/leap/invalid), enriched
      entries/stats/sort/search, restore policies
      (fail/unique/replace-file-only) + restore-to + batch
      reports, retention prune plans (age/count/size) with
      fingerprint-bound execution, orphan health/purge,
      directorysizes round-trip + refresh, per-volume trash
      choice, Windows $I v1/v2 parse + $Recycle.Bin scan,
      macOS .Trash scan, symlink-safe bounded sizing
- [ ] Trash browser Light/Dark/Glass screenshots (headless
      `trash` scene seeded; not yet captured) and real-input
      restore/delete/empty confirmation pass
- [ ] Real GNOME/KDE trash interop (items trashed by each
      appearing in the other), per-volume .Trash-<uid> on a
      real removable mount, Windows/macOS bin listing proof
      on real hardware (parsers are fixture-proven only)

## Explorer archive worker + details columns (2026-12-18, chief lane 1)
- [x] Offline unit/e2e tests: core extract-progress cancel
      (ZIP/TAR/7z/single-file), detail-columns model, app
      worker compress/extract + password retry + columns
      menu/drag/persist; Light/Dark/Glass renders
      (`archive-job`, `details-columns`) visually verified
- [ ] Real-Windows/macOS proof: archive progress dialog and
      column drag-resize under real pointer input, high-DPI
      header geometry, RTL column mirroring on a real RTL
      locale session
- [ ] Very-large-archive cancel latency on real hardware
      (single huge entry / solid 7z folder / LZMA finalize
      are entry-boundary cancellable only, by design)
## Settings host-executor GUI wiring (2026-12-18, chief/shell-next9)
- [x] Registry host wiring unit tests (offline): apply button
      + confirmation on all 8 host pages, danger gates for
      cleanup/uninstall, nested-override flattening, model
      reconstruction from overrides + core values reaching the
      executor, unknown-OS refusal (never fake applied),
      localized apply label; core host-surface rows
      apply/confirm; batch host steps dry-run/unconfirmed/
      confirmed-stored-only; Flatpak discovery safe-id filter
- [ ] Real-host proof: GNOME gsettings write + read-back from
      the Settings GUI for each surface, Windows
      HKCU/ConsentStore/Run-key legs, macOS defaults/duti
      legs, flatpak --user uninstall of a real app, winget
      uninstall on Windows
- [ ] Visual pass on a real display: apply-button rows,
      confirmation dialogs, and Partial/Refused status lines
      in Light/Dark/Glass (headless gallery captures seeded
      from the registry pages)

## Shell surfaces wiring (2026-12-18, chief/shell-next10)
- [x] Offline unit tests: shell_surfaces Start/Tray/
      Notification/Progress entry points (ghost gates, seeding,
      persistence, DND schedule, snooze/search/toast verdicts,
      progress seam roundtrip + stale expiry); agent surface
      verbs gate/apply; stepper specs (native units/ranges,
      overlay, replay step size); winget discovery safe-id +
      protected-system refusal + executor argv (mock runner)
- [x] Headless Light/Dark/Glass renders: Start pinned/folder/
      Recommended, tray overflow + progress bar, notification
      center snooze/grouping (visually verified)
- [ ] Real-host proof: winget uninstall of a real portable
      package on Windows (discovery is filesystem-proven only),
      Flatpak uninstall unchanged, DND schedule suppressing a
      real D-Bus toast, progress seam from a real suite app
      reporter, tray overflow/Start folder under real pointer
      input on Windows/macOS/Linux compositors

## Shell surfaces next (2026-12-19, chief/shell-next11)
- [x] Offline unit tests: shell_surfaces desktop dedup
      sort/drop/persist, lock tighten-only, window honest
      close legs, tray register/status-cluster/agenda,
      zoneinfo escape refusal (10 shell_surfaces tests);
      crabby-agent shell dispatch (9) + catalog pin 719 (1)
- [x] Headless Light/Dark/Glass renders visually verified:
      Start folder rename, letter-jump overlay, notification
      history search, calendar agenda (12 shots, gallery
      2163 to 2175 exact)
- [x] CLI smoke in isolated data dir: desktop/lock/windows/
      tray status reads, unconfirmed write refused, tray
      register + lock preview applied, ghost window close
      refused
- [ ] Real-host proof: Start drag-to-group/reorder and
      folder rename under real pointer/keyboard input on
      Windows/macOS/Linux compositors; desktop icon drag,
      auto-arrange and show/hide on a real desktop; tray
      status readings from real battery/network/Bluetooth
      hardware; agenda from a real synced Calendar account
      store; lock policy enforced by crabby-lock/login in a
      real session (idle/sleep/dynamic lock, preview
      redaction); window focus/close/move against a real
      compositor/EWMH (model-only close stays Partial until
      then); DND schedule and tomorrow-morning snooze across
      a real DST transition; screen-reader and native-speaker
      i18n pass for the new Chrome strings; high-DPI renders

## Shell shared-model (2026-12-19, chief/shell-next12)
- [x] Offline unit tests (j1, debuginfo=0 after OOM/quota at
      j2): crabby-auth lock_policy 2 passed; crabby-shell
      shell_surfaces+chrome 14 passed; crabby-agent wm/shell
      shared model, settings journal undo/redo, shell subset
      no lock/login verb, catalog pin 721 (4 passed across
      two runs; journal test uses a non-sensitive toggle
      because sensitive changes are redacted and skipped)
- [x] Headless Light/Dark/Glass renders visually verified:
      Settings change-history panel (redacted entry shown as
      value hidden) and lock-policy enforced preview
      (notifications hidden, media hidden, 5-minute idle);
      6 shots, gallery 2175 to 2181 exact. CLI smoke in
      isolated data dir: desktop/lock/windows state reads,
      unconfirmed desktop sort refused
- [ ] Real-host proof: wm.* vs shell.window_* coherence in a
      live shell session; desktop sort/reconcile on real
      displays at several resolutions/scales; lock policy
      enforced in a real session (idle/sleep wake, preview
      redaction, media/widgets, lockout timing) with a real
      authenticator; settings journal undo/redo against real
      host backends (rfkill/mimeapps/autostart legs);
      screen-reader/native-speaker pass for history Chrome
      strings; high-DPI renders

## Shell journal/taskbar/digest/search (2026-12-19, chief/shell-next13)
- [x] Offline unit tests (j1, debuginfo=0, incremental=0;
      disk-quota failures on two attempts were retried, not
      counted): crabby-shell lib filtered
      settings_change_history+shell_surfaces+
      notification_digest+taskbar_pins+search_overlay_model
      58 passed, 1 failed (federation tier order outranked
      frecency); after making overlay score primary and
      federation the score-tiebreak, the 2 affected search
      tests passed. crabby-agent catalog 2 passed (pin 725
      measured), shell+settings 11 passed (journal undo/redo
      through registry, no lock/login verb, sensitive gate)
- [x] CLI smoke in isolated data/config/settings dirs:
      settings set unconfirmed refused, confirmed set
      journaled, history can-undo, undo/redo --confirm
      round-trip 60%<->55%; surfaces taskbar list/pin/move
      (unconfirmed refused, legacy pins migrated, badges);
      surfaces notifications digest state/on/schedule
      07:30/release/off (unconfirmed refused). Stores 0600
- [x] Headless Light/Dark/Glass renders visually verified
      (all 12 read; Glass panels opaque, no overlap):
      Settings history Undo/Redo buttons (redacted entry
      hidden), Notifications digest bar (on, 2 held,
      releases, Turn off/Release now), taskbar jump menu
      (jump recent, unpin, clear recents, move left/right),
      search federation overlay (files: Apps+Settings
      groups). Gallery 2181 to 2193 exact
      (header == refs == disk == TOC == 2193)
- [ ] Real-host proof: GUI Undo/Redo buttons + Ctrl+Z/Y
      pointer/keyboard in a live session and against real
      host backends; taskbar badges/jump recents/close-window
      against a real compositor/EWMH; digest holding and
      scheduled release across real time/DST with the real
      notification server and DND; search private mode with
      real recents/history; screen-reader and native-speaker
      i18n pass for history/digest/taskbar strings;
      high-DPI renders; Windows/macOS/Linux compositors

## Shell layouts/session (2026-12-19, chief/shell-next14)
- [x] Offline unit tests (j1, debuginfo=0, incremental=0;
      one disk-quota failure retried after cleaning own
      incremental artifacts, not counted): crabby-shell lib
      filtered session_restore+shell_surfaces+agent::+core::+
      search_overlay_model 95 passed; crabby-agent lib
      filtered catalog+shell 13 passed (catalog pin 728
      measured, session_state sensitive gate, no lock/login
      verb); crabby-shell binary builds
- [x] CLI smoke in isolated data/config dirs: layouts
      list/preview/diff, unconfirmed capture refused,
      restore Work applied (2 moved), rename + hotkey;
      session state/preview/capture/restore (3 placed),
      minimized toggle; stores 0600
- [x] Headless Light/Dark/Glass renders visually verified
      (all 6 read; Glass cards opaque, no overlap/truncation):
      Settings workspace-layouts card (Focus/Work, hotkey,
      restore preview) and session-restore card (3-window
      snapshot, health 100, full preview, policy toggles).
      Gallery 2193 to 2199 exact
      (header == refs == disk == TOC == 2199)
- [ ] Real-host proof: layout capture/restore/hotkeys and
      session capture/restore against real windows/monitors
      and a real compositor/EWMH (moves are WM-model only;
      missing-app launch waves are a host leg never executed
      here); login-time session restore incl. crash-loop
      quarantine with real crash history, monitor topology/
      scale changes; GUI card pointer/keyboard (rename entry)
      in a live session; screen-reader/native-speaker i18n
      pass for layouts/session strings; high-DPI renders;
      Windows/macOS/Linux compositors

## Shell quick/switcher/idle/audit + taskbar close (2026-12-19, chief/shell-next15)
- [x] Offline scoped tests: crabby-shell lib filtered
      shell_surfaces/agent/policy_audit/core 75 passed;
      crabby-agent lib filtered catalog/shell 13 passed
      (catalog pin measured 736, schemas carry no authority
      keys, no lock/login verb)
- [x] CLI smoke isolated data/settings dirs: quick state,
      unconfirmed write refused, show game-mode, night-light
      toggle Partial stored-only, switcher grouping/state,
      idle lock 900 + deadline/plan-refusal state, audit
      state/prune; stores 0600
- [x] Headless Light/Dark/Glass renders visually verified
      (all 15 read; Glass cards/menu opaque, no overlap):
      Settings quick/switcher/idle/audit cards and taskbar
      close-window menu. Gallery 2199 to 2214 exact
      (header == refs == disk == TOC == 2214)
- [ ] Real-host proof: Quick radio/volume/brightness
      backends on real hardware; switcher live compositor
      thumbnails/modifier-release/real windows; idle
      actuators in live X11/Wayland/logind sessions
      (display blank, suspend/hibernate, inhibitors);
      policy audit concurrent writers/tamper-proof storage;
      taskbar close against real compositor windows; GUI
      pointer/keyboard, screen reader, native-speaker i18n,
      high-DPI; Windows/macOS/Linux

## Shell family/policy/search/plans (2026-12-19, chief/shell-next16)
- [x] Offline scoped tests: crabby-shell lib filtered
      shell_surfaces/agent/core/settings_applet_backends/
      consumers 86 passed; crabby-shell bin layout 18 passed
      (shortcut-row count formula updated for the surface
      rows added since shell-next14); crabby-agent lib
      filtered shell 11 passed + catalog pin measured 743.
      Full crabby-agent lib: 59 passed, 2 failed pre-existing/
      unrelated (calculator programmer decimal, live undo
      Wi-Fi backend nmcli/rfkill absent on VM)
- [x] CLI smoke isolated data/settings dirs: family
      state/add-child (unconfirmed refused)/screen-time/
      bedtime/block/decision, policy set/state, search-privacy
      set-bool/set-number bounds refused/decide, plans
      stored/optimize/pool system-member refused/remote
      refused/dial refused; family/policy/settings stores 0600
- [x] Headless Light/Dark/Glass renders visually verified
      (all 12 read; Glass cards opaque, no overlap, real
      seeded state on first paint): Settings family/policy/
      search-privacy/plans cards. Gallery 2214 to 2226 exact
      (header == refs == disk == TOC == 2226; no new exact
      duplicates among the 12)
- [ ] Real-host proof: family enforcement in live
      login/lock sessions (usage tracking, category/app
      blocking, web filter backend); policy consumption by
      every honoured backend on real sessions; search index/
      web/semantic backends honouring prefs live; applet plan
      execution backends (TRIM/defrag helper, pool creation,
      colord assignment, remote host listener, modem dial,
      speech synthesizer) - previews only here; GUI
      pointer/keyboard, screen reader, native-speaker i18n,
      high-DPI; Windows/macOS/Linux

## Shell sound/power/focus/devices (2026-12-19, chief/shell-next17)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_surfaces,
      agent::, core::, settings_applet_backends,
      settings_applet_consumers) 88 passed; shell bin layout
      18 passed; crabby-agent shell/catalog 13 passed
      (catalog pin measured 751 = 743 + 8). CLI smoke in an
      isolated HOME for all four surfaces incl. unconfirmed
      and out-of-bound refusals, mic/delivery decisions,
      energy recommendations, pair/test-page preview
      refusals; state files 0600. 12 screenshots
      (sound-mic/power-battery/focus/devices x
      Light/Dark/Glass, seeded state) read visually;
      gallery exact 2238 (header == refs == disk == TOC);
      3 pre-existing media-aac sha256 duplicate groups
      noted, untouched. Pre-existing unrelated
      crabby-agent lib failures (calculator programmer
      decimal; live-undo Wi-Fi nmcli/rfkill absent) not
      chased.
- [ ] Real-host proof: PulseAudio/PipeWire volume/mute/device
      apply and mic portal enforcement (capture indicator,
      per-app grants) on a real audio stack; power-profiles-
      daemon/logind profile, timeout, lid/power-button and
      charge-limit apply on real battery hardware;
      notification daemon delivery/focus/session enforcement
      live; BlueZ pairing/discoverable, CUPS default printer
      + test page, SANE scan, pen/camera backends on real
      devices; GUI pointer/keyboard, screen reader,
      native-speaker i18n, high-DPI; Windows/macOS/Linux
      real-host equivalents for every leg above. Previews
      and stored prefs here claim none of it.
## Shell update/apps/display/accounts (2026-12-19, chief/shell-next18)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_surfaces,
      agent::, core::, settings_applet_backends,
      settings_applet_consumers) 90 passed; shell bin layout
      36 passed; crabby-agent shell/catalog 12 passed
      (catalog pin measured 759 = 751 + 8). CLI smoke in an
      isolated HOME for all four surfaces incl. unconfirmed,
      out-of-bound, incapable-default and overlap refusals,
      honest check-unavailable, reset/uninstall preview
      refusals, sync-master refusal; state files 0600.
      12 screenshots (update-recovery/apps-defaults/
      display-graphics/accounts-signin x Light/Dark/Glass,
      seeded state) read visually; gallery exact 2250
      (header == refs == disk == TOC); 3 pre-existing
      media-aac sha256 duplicate groups noted, untouched.
      Pre-existing unrelated crabby-agent lib failures
      (calculator programmer decimal; live-undo Wi-Fi
      nmcli/rfkill absent) not chased.
- [ ] Real-host proof: package-manager/update backend check,
      download, install, pause/restart enforcement and
      snapshot backend restore points/reset/go-back on a
      real system; default-apps registry/xdg-mime apply,
      startup-entry apply and uninstall/modify execution;
      compositor display arrangement/mode/scale/night-light/
      HDR/colour-profile apply on real multi-monitor
      hardware; accountsservice/logind sign-in policy,
      dynamic lock, guest and work/school connection;
      GUI pointer/keyboard, screen reader, native-speaker
      i18n, high-DPI; Windows/macOS/Linux real-host
      equivalents for every leg above. Previews and stored
      prefs here claim none of it.
## Shell host next7-depth legs indexer-rank/D-Bus-variant/Wayland-input/WASM-global/IPP-finish/logind-schedule/a11y-collection/kiosk-allowlist (2026-12-19, chief/shell-next37)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered host_next 61 passed
      (incl. 8 new shell_next37 tests: indexer rank
      BM25/phrase/prefix/fuzzy + 0600; D-Bus variant
      signature/match-rule/error; Wayland repeat/pointer/
      lock/layer geometry; WASM i64=126/f64=3.75 globals,
      memory.grow cap, table null, atomics/third-party
      refusals, audit 0600; IPP finishing negotiation/
      reasons + loopback Get-Printer-Attributes; logind
      inhibit/schedule/cgroup + summary 0600; AT-SPI
      collection/table/hypertext/value; kiosk allowlist/
      URL/IME/OSK/audit 0600 + agent assess10 plan-only
      with execute-shaped ops refused); shell bin 36
      passed; crabby-agent shell 11 + catalog_pin 1 passed
      (catalog pin 865 = 863 + 2); cargo check bin+agent
      green; i18n parity 0 errors (40 pre-existing
      unused-key warnings). Re-runs disclosed: lib
      host_next7 first run 7 passed / 1 failed (test
      asserted Some(..) where rows render Ok(..)), fixed
      and re-run in the 61/61 host_next suite; one bin
      test compile was OOM-killed (SIGKILL) under parallel
      lane memory pressure, re-run with -j2 green; no code
      change from the OOM. CLI smoke in an isolated HOME
      only: indexer rank + rank-counts, dbus variant,
      wayland input, wasm global, ipp finish, session
      schedule, a11y collection, kiosk allowlist all exit
      0 with executed rows; assess *-plan sampled exit 0,
      assess ipp-cancel/poweroff exit 1, indexer bogus
      exit 2 usage; summary/audit/registry/journal files
      0600. What was really executed: everything above
      inside isolated test HOME / explicitly scoped state
      dirs and the 127.0.0.1 ephemeral fake IPP server;
      what is modelled/fixture: see CORE_SUITE_GAPS
      shell-next37 table (generated corpus labelled, no
      session bus/compositor/CUPS/AT-SPI service on this
      VM, no third-party code, no power/print/compositor/
      session/kiosk execution). 24 screenshots (hostnext7
      indexer-rank/dbus-variant/wayland-input/wasm-global/
      ipp-finish/logind-schedule/a11y-collection/
      kiosk-allowlist x Light/Dark/Glass, real executor
      results from an isolated HOME via
      CRABBY_HOSTEXEC_CARD) read visually (samples across
      themes incl. Glass; opaque Glass, no overlap/tofu
      beyond the card renderer's standard row/button
      ellipsis); gallery header == refs == disk == 2604
      (2589 ### headings, 15 pre-existing grouped entries
      untouched, no missing/unindexed/duplicate refs).
      Pre-existing warnings documented, not chased: unused
      items in shell lib, one bin unreachable-pattern
      warning.
- [ ] Real-host proof owed (shell-next37 legs): indexer
      ranking/phrase/fuzzy over a real-home corpus with
      live inotify wiring; live session-bus variant/match
      -rule subscription and method calls; real compositor
      keyboard repeat/relative-pointer/pointer-lock/
      layer-shell; third-party WASM under sandbox
      enforcement with cryptographic verification (atomics/
      threads/full proposals unimplemented); real CUPS
      finishing/state-reasons/printer attributes; real
      logind inhibitor taking/scheduled shutdown/cgroup/
      display-manager lock; real AT-SPI registry/screen
      reader; real kiosk lockdown + IME engine + OSK +
      allowlist enforcement + exit gesture. No live
      enforcement beyond scoped/generated/fixture/loopback
      execution is claimed.

## Shell host next6-depth legs indexer-scale/D-Bus-fd/Wayland-output/WASM-vector/IPP-progress/logind-users/a11y-action/kiosk-watchdog (2026-12-19, chief/shell-next36)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered host_next 53 passed
      (incl. 8 new shell_next36 tests: indexer scale
      5000/4750/250 compaction/GC/integrity + 0600; D-Bus
      fd fixture/signature validator/correlation +
      fake-bus multi-call roundtrip; Wayland output/
      fractional-scale/presentation/touch +
      fake-compositor roundtrip; WASM f32x4=7/i16x8=123/
      v128-memory exact results, relaxed-simd/memory64/
      third-party refusals, annotations, audit 0600; IPP
      progress model/supplies/negotiation + loopback
      polling to 100%; logind users/linger/seat/idle +
      enumeration 0600; AT-SPI action/diff/boundaries/
      magnifier; kiosk watchdog/IME-refusal/swipe/audit
      0600 + agent assess9 plan-only with execute-shaped
      ops refused); shell bin 36 passed; crabby-agent
      shell 11 + catalog_pin 1 passed (catalog pin
      measured 863 = 861 + 2 from the pin test failure
      output left: 863, then updated and re-run green);
      i18n parity 0 errors (40 pre-existing unused-key
      warnings). Re-runs disclosed: lib host_next first
      run 51 passed / 2 failed (test word count 7 vs
      actual 8; i32.const 100 needed two-byte signed LEB),
      fixed and re-run 53/53; catalog_pin first run failed
      at the old 861 pin by design (measurement), re-run
      1/1 after the pin update. CLI smoke in an isolated
      HOME only: indexer scale + scale-counts, dbus fd,
      wayland output, wasm vector, ipp progress, session
      users, a11y action, kiosk watchdog all exit 0 with
      executed rows; assess *-plan sampled exit 0, assess
      ipp-cancel/poweroff exit 1, indexer bogus/kiosk exit
      exit 2 usage; summary/audit/enumeration/registry/
      session-audit/journal files 0600. What was really
      executed: everything above inside isolated test
      HOME / explicitly scoped state dirs, scoped
      fake-bus/fake-compositor Unix sockets, and the
      127.0.0.1 ephemeral fake IPP server; what is
      modelled/fixture: see CORE_SUITE_GAPS shell-next36
      table (generated corpus labelled, no session bus/
      compositor/CUPS/AT-SPI service on this VM, no
      SCM_RIGHTS, no third-party code, no power/print/
      compositor/session/kiosk execution). 24 screenshots
      (hostnext6 indexer-scale/dbus-fd/wayland-output/
      wasm-vector/ipp-progress/logind-users/a11y-action/
      kiosk-watchdog x Light/Dark/Glass, real executor
      results from an isolated HOME via
      CRABBY_HOSTEXEC_CARD) read visually (8 samples
      across themes incl. Glass; opaque Glass, no
      overlap/tofu beyond the card renderer's standard
      row/button ellipsis); gallery header == refs ==
      disk == 2580 (2565 ### headings, 15 pre-existing
      grouped entries untouched, no missing/unindexed/
      duplicate refs). Pre-existing warnings documented,
      not chased: unused variables in host_exec/host_next3,
      one bin unreachable-pattern warning; calculator
      failure pre-existing per bundle brief, not in scope.
- [ ] Real-host proof owed (shell-next36 legs): indexer
      scale/compaction/GC over a real-home corpus with
      live inotify wiring and on-disk segment interop;
      live session-bus SCM_RIGHTS fd passing and method
      calls; real compositor wl_output modes/transforms,
      fractional scale, presentation-time, tablet/touch;
      third-party WASM under sandbox enforcement with
      cryptographic verification (relaxed-simd/memory64/
      full SIMD proposals unimplemented); real CUPS job
      progress/supplies/subscription events; real logind
      enumeration/linger/seat VT switching/idle actions/
      display-manager lock; real AT-SPI registry/screen
      reader; real kiosk lockdown + IME engine + OSK +
      watchdog process control + exit gesture. No live
      enforcement beyond scoped/generated/fixture/
      loopback/fake-socket execution is claimed.

## Shell host next5-depth legs indexer-query/D-Bus-signal/Wayland-DnD/WASM-SIMD/IPP-template/logind-session/a11y-hyperlink/kiosk-multi (2026-12-19, chief/shell-next35)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered host_next 45 passed
      (incl. 8 new shell_next35 tests: indexer phrase/
      prefix/field/merge/watch + 0600; D-Bus signal encode/
      Set refusal/nested variant/error mapping + fake-peer
      roundtrip; Wayland drag/stacking/popup/repeat/axis +
      fake-compositor roundtrip; WASM SIMD exact lane
      results, tail-call, exceptions/atomics/GC/third-party
      refusals, audit 0600; IPP template/negotiation/lease
      + loopback typed-groups roundtrip; logind class/
      runtime/redaction/schedule exact elapses; AT-SPI
      hyperlink/value/focus/dedupe; kiosk multi-app/IME/
      prediction/audit 0600 + agent assess8 plan-only with
      execute-shaped ops refused); shell bin 36 passed;
      crabby-agent shell 11 + catalog_pin 1 passed (catalog
      pin measured 861 = 859 + 2 from the pin test failure
      output left: 861, then updated and re-run green);
      i18n parity 0 errors (40 pre-existing unused-key
      warnings). Re-runs disclosed: catalog_pin first run
      failed at the old 859 pin by design (measurement),
      re-run 1/1 after the pin update; screenshot render
      first attempt wrote nothing (tilde not expanded in
      env assignment), re-run 24/24. CLI smoke in an
      isolated HOME only: indexer query + query-counts,
      dbus signal, wayland dnd, wasm simd, ipp template,
      session class, a11y hyperlink, kiosk multi all exit 0
      with executed rows; assess *-plan (8) exit 0, assess
      ipp-print/poweroff exit 1, ipp print/kiosk exit/bogus
      exit 2 usage; segment/audit/state/registry/journal
      files 0600. What was really executed: everything
      above inside isolated test HOME / explicitly scoped
      state dirs, scoped fake-peer/fake-compositor Unix
      sockets, and the 127.0.0.1 ephemeral fake IPP server;
      what is modelled/fixture: see CORE_SUITE_GAPS
      shell-next35 table (no session bus/compositor/CUPS/
      AT-SPI service on this VM, no third-party code, no
      power/print/compositor/session/kiosk execution).
      24 screenshots (hostnext5 indexer-query/dbus-signal/
      wayland-dnd/wasm-simd/ipp-template/logind-session/
      a11y-hyperlink/kiosk-multi x Light/Dark/Glass, real
      executor results from an isolated HOME via
      CRABBY_HOSTEXEC_CARD) read visually (samples across
      themes incl. Glass; opaque Glass, no overlap/tofu
      beyond the card renderer's standard row/button
      ellipsis); gallery header == refs == disk == 2556
      (2541 ### headings, 15 pre-existing grouped entries
      untouched, no missing/unindexed/duplicate refs).
      Pre-existing warnings documented, not chased: unused
      imports/dead code in earlier host modules and shell
      settings, one bin warning.
- [ ] Real-host proof owed (shell-next35 legs): indexer
      query/segment merge over a real-home corpus with live
      inotify wiring; live session-bus signal delivery/
      subscription; real compositor wl_data_device drag,
      subsurfaces, xdg_popup and input repeat/axis;
      third-party WASM under sandbox enforcement with
      cryptographic verification (full SIMD/exceptions/GC/
      threads proposals unimplemented); real CUPS job
      template/subscription lifecycle; real logind
      sessions/seats/runtime dirs/inhibitor fds/user-switch/
      display-manager lock; real AT-SPI registry/screen
      reader; real kiosk lockdown + IME engine + OSK +
      exit gesture. No live enforcement beyond scoped/
      fixture/loopback/fake-socket execution is claimed.

## Shell host next4-depth legs indexer-persist/D-Bus-introspect/Wayland-surface/WASM-bulk/IPP-jobs/logind-inhibit/a11y-component/kiosk-policy (2026-12-19, chief/shell-next34)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered host_next 37 passed
      (incl. 10 new shell_next34 tests: persist format
      v2/migrate/quarantine/compaction/ranked query +
      rerun determinism; D-Bus validators/introspection/
      error fixture/GetAll body + fake-bus roundtrip;
      Wayland surface/configure/input models + fake-
      compositor roundtrip; WASM multi-value/sign-ext/
      trunc-sat/bulk/funcref exact results, bulk trap,
      component + third-party refusals, audit 0600; IPP
      job plan/send refusal/reasons/negotiation +
      loopback roundtrip; logind inhibitor timing/hints/
      seats/power plan; AT-SPI bounds/selection/table/
      listeners; kiosk policy/IME paging/OSK/exit audit
      0600 + agent assess7 plan-only with execute-shaped
      ops refused); shell bin 36 passed; crabby-agent
      shell 11 + catalog_pin 1 passed (catalog pin
      measured 859 = 857 + 2 from the pin test, then
      updated). Re-runs disclosed: shell_next34 first run
      7 passed / 3 failed (SUN_LEN socket path in test
      temp dirs, i32.const 111 LEB sign bit), fixed and
      re-run 10/10. CLI smoke in an isolated HOME only:
      indexer persist + persist-counts, dbus introspect,
      wayland surface, wasm bulk, ipp jobs, session
      inhibit-depth, a11y component, kiosk policy all
      exit 0 with executed rows; assess *-plan exit 0,
      assess ipp-print/poweroff exit 1, ipp print/kiosk
      exit/bogus exit 2 usage; index/audit/state/
      registry/journal files 0600. What was really
      executed: everything above inside isolated test
      HOME / explicitly scoped state dirs, scoped
      fake-bus/fake-compositor Unix sockets, and the
      127.0.0.1 ephemeral fake IPP server; what is
      modelled/fixture: see CORE_SUITE_GAPS shell-next34
      table (no session bus/compositor/CUPS/AT-SPI
      service on this VM, no third-party code, no
      power/print/compositor/session/kiosk execution).
      24 screenshots (hostnext4 indexer-persist/
      dbus-introspect/wayland-surface/wasm-bulk/ipp-jobs/
      logind-inhibit/a11y-component/kiosk-policy x
      Light/Dark/Glass, real executor results from an
      isolated HOME via CRABBY_HOSTEXEC_CARD) read
      visually (full-size samples across themes; opaque
      Glass, no overlap/tofu beyond the card renderer's
      standard row ellipsis); gallery header == refs ==
      disk == 2532 (2517 ### headings, 15 pre-existing
      grouped entries untouched). Pre-existing
      warnings/failures documented, not chased: unused
      imports in host_next2/calendar, dead-code warnings
      in host_next3/host_exec, one bin warning.
- [ ] Real-host proof owed (shell-next34 legs): indexer
      persistence over a real-home corpus with live
      inotify-to-index wiring; live session-bus
      introspection/Properties.GetAll and signal
      delivery; real compositor wl_surface/input/xdg
      proof; third-party WASM under sandbox enforcement
      with cryptographic verification; real CUPS
      Validate-Job/Create-Job/Get-Job-Attributes; real
      logind inhibitor fds/seat attach/user-switch/
      display-manager lock; real AT-SPI registry/screen
      reader; real kiosk lockdown + IME engine + exit
      gesture. No live enforcement beyond scoped/
      fixture/loopback/fake-socket execution is claimed.

## Shell host next3-depth legs recursive-inotify/D-Bus-live/Wayland-live/WASM-control/IPP-attrs/session-logind/a11y-registry/kiosk-IME (2026-12-19, chief/shell-next33)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_panels 35,
      agent:: 16, core:: 36, settings_applet_backends 9,
      host_exec 12, host_deep 6, host_next:: 8,
      host_next2 9, host_next3 10) 141 passed (131 base +
      10 new shell_next33 tests: recursive scan caps/
      cookie pairing/coalescing + real scoped-tree kernel
      events with new-dir watch add/rm_watch/rescan +
      state 0600; D-Bus fake-bus AUTH/Hello/GetNameOwner
      roundtrip with redacted name lengths, signal queue
      backpressure/coalescing/priority, address parsing,
      honest unavailable; Wayland fake-compositor
      get_registry+sync roundtrip, shm pool/buffer
      lifecycle/frame callback refusals, honest
      unavailable; WASM i64/f32/f64 typed results,
      block/loop/if/br sum, call_indirect type checks,
      memory bounds, per-class fuel summing to total,
      third-party refusal, audit 0600; IPP GPA/Get-Jobs
      localhost roundtrip, mutating-op encoder refusals,
      subscription lease/sequence, hold/release plan;
      logind fixture redaction, inhibitor delay timing,
      idle-hint propagation, switch plan; AT-SPI registry
      tree/relations, editable-text lengths, announcement
      queue; kiosk allowlist/launch plan, IME machine,
      gesture verifier replay refusal; agent assess6
      plan-only with every execute-shaped op refused);
      shell bin 36 passed; crabby-agent shell_apps 11 +
      catalog_pin 1 passed (catalog pin measured 857 =
      855 + 2 from the pin test, then updated). CLI smoke
      in an isolated HOME/scoped state dir only: indexer
      recursive (17 real kernel events, new-dir watch
      added, cookie paired, overflow rescan) +
      recursive-counts, dbus live (fake-bus roundtrip
      executed, live unavailable: no session bus on this
      VM, queue coalesced/dropped counts), wayland live
      (fake-compositor roundtrip, live unavailable: no
      WAYLAND_DISPLAY, shm/buffer/frame models), wasm
      control (typed/control/table/memory/fuel outcomes),
      ipp attrs (127.0.0.1 ephemeral fake server GPA +
      Get-Jobs, subscription/plan models), session logind
      (fixture/inhibitor/idle/switch-plan models), a11y
      registry (tree/text/announcement models), kiosk ime
      (allowlist/launch-plan/IME/gesture), assess
      wasm-control-plan and indexer-inotify-plan ok,
      assess ipp-print/power-off/unlock/wasm-execute
      exit 1, wasm execute/session switch/kiosk launch/
      dbus connect/wayland bind exit 2 usage; state/audit/
      registry/journal files 0600. What was really
      executed: everything above inside isolated test
      HOME / explicitly scoped state dirs, the real
      recursive inotify syscall subset on the scoped
      tree, scoped fake-bus/fake-compositor Unix sockets,
      and the 127.0.0.1 ephemeral fake IPP server; what
      is modelled/fixture: see CORE_SUITE_GAPS
      shell-next33 table (no session bus/compositor/
      CUPS/AT-SPI service on this VM, no third-party
      code, no power/print/compositor/session/kiosk
      execution). 24 screenshots (hostnext3 recursive/
      dbus-live/wayland-live/wasm-control/ipp-attrs/
      session-logind/a11y-registry/kiosk-ime x
      Light/Dark/Glass, real executor results incl.
      honest unavailable from isolated HOMEs via
      CRABBY_HOSTEXEC_CARD) read visually (contact sheet
      of all 24 + full-size samples; opaque Glass, no
      overlap/tofu; rows shortened and the recursive trio
      re-rendered after first reads showed row/button
      truncation); gallery header == refs == disk ==
      2508 (2493 ### headings, 15 pre-existing grouped
      entries untouched, refs/disk sets identical, no
      duplicate refs; settings TOC 402 -> 426).
      Pre-existing warnings/failures documented, not
      chased: dead-code warnings in settings.rs/
      settings_control_applets.rs/shell_surfaces.rs/
      host_exec.rs, one unreachable-pattern warning in
      main.rs, calendar unused-import warnings, and the
      pre-existing crabby-agent calculator
      expected-value typo failure (not in the scoped
      filter). Re-runs disclosed: host_next3 lib tests
      after first compile (4 failures fixed: Unix socket
      SUN_LEN path, WASM i32.const LEB bound, rename-pair
      count assertion), filtered lib suite, bin suite,
      catalog pin measured then updated, CLI smoke once
      (shm pool size fixed after), renders in two rounds
      as above.
- [ ] Real-host proof: live D-Bus AUTH/Hello/GetNameOwner
      and AddMatch signal subscription/delivery against a
      real session bus/login1/a11y bus; Wayland
      get_registry/sync, wl_shm buffers and frame
      callbacks against a live compositor; IPP
      Get-Printer-Attributes/Get-Jobs against a real CUPS
      with printers/jobs; recursive inotify watch over a
      real home directory at scale incl. watch-limit
      handling; extension runtime executing third-party
      code under sandbox enforcement with cryptographic
      signature verification; real logind inhibitor fds,
      seat attach, user switching and display-manager
      lock/unlock; AT-SPI registry/text/announcements
      with a real screen reader; kiosk assigned-access
      lockdown, live IME engine and physical exit
      gesture; GUI pointer/keyboard interaction with the
      new card buttons; native-speaker i18n review;
      high-DPI; Windows/macOS/Linux real-host runs. No
      live enforcement beyond the scoped/fixture/
      loopback/fake-socket execution is claimed until
      then.
## Shell host next2-depth legs inotify/D-Bus-signals/Wayland-xdg/WASM-interp/IPP-localhost/session-lockseat/a11y-events/kiosk-gate (2026-12-19, chief/shell-next32)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_panels 35,
      agent:: 16, core:: 36, settings_applet_backends 9,
      host_exec 12, host_deep 6, host_next:: 8,
      host_next2 9) 131 passed (122 base + 9 new
      shell_next32 tests: inotify synthetic parse/
      overflow + real scoped-corpus kernel events +
      fallback diff + state 0600; D-Bus match-rule
      allowlist/hostile refusals, subscription model,
      PropertiesChanged/NameOwnerChanged fixtures,
      truncation prefixes, honest unavailable; Wayland
      configure/ack machine + refusals, fractional
      scale, clipboard offer caps; WASM interpreter
      add=42, capability grant/deny, fuel trap vs
      result=200, memory-cap/unreachable traps,
      third-party not-first-party, audit 0600; IPP
      localhost fake-server roundtrip HTTP 200/10
      attrs, group counts, transition models; inhibitor
      fd dup/close/delay expiry, idle stages, seat
      attach/detach, lock machine; AT-SPI coalescing
      8->5, text lengths model, action plan; kiosk
      registry gate decisions, IME commit/cancel,
      exit-gesture timing; agent assess5 plan-only with
      every execute-shaped op refused); shell bin 36
      passed; crabby-agent shell_apps 11 + catalog_pin 1
      passed (catalog pin measured 855 = 853 + 2 from
      the pin test failure output, then updated).
      CLI smoke in an isolated HOME/scoped state dir
      only: indexer inotify (13 real kernel events,
      overflow rescan model, polling fallback diff) +
      inotify-counts, dbus signals (5 modelled, 5/5
      hostile refused, fixtures parsed, 254 prefixes,
      live unavailable: no session bus on this VM),
      wayland xdg (output/seat/ping-pong, configure/ack,
      fractional scale, clipboard offer, live
      unavailable), wasm interp (add 42, gate/fuel/trap
      outcomes), ipp localhost (127.0.0.1 ephemeral fake
      server, HTTP 200, 10 attrs, groups/transitions),
      session lockseat (fd/idle/seat/lock models),
      a11y events (coalescing/text/action models),
      kiosk gate (registry decisions, IME commit,
      exit gesture), assess wasm-interp-plan and
      indexer-watch-plan ok, assess ipp-print/power-off/
      unlock/wasm-run exit 1, wasm execute/session
      unlock/kiosk exit exit 2 usage; state/audit/
      registry/journal files 0600. What was really
      executed: everything above inside isolated test
      HOME / explicitly scoped state dirs, the real
      inotify syscall subset on the scoped corpus, and
      the 127.0.0.1 ephemeral fake IPP server; what is
      modelled/fixture: see CORE_SUITE_GAPS
      shell-next32 table (no session bus/compositor/
      CUPS/AT-SPI service on this VM, no third-party
      code, no power/print/compositor/session/kiosk
      execution). 24 screenshots (hostnext2 inotify/
      dbus-signals/wayland-xdg/wasm-interp/ipp-localhost/
      session-lockseat/a11y-events/kiosk-gate x
      Light/Dark/Glass, real executor results incl.
      honest unavailable from isolated HOMEs via
      CRABBY_HOSTEXEC_CARD) read visually (8+ full-size
      + all 24 on a contact sheet; opaque Glass, no
      overlap/tofu; rows shortened and affected trios
      re-rendered after first reads showed ellipsis
      truncation); gallery header == refs == disk ==
      2484 (2469 ### headings, 15 pre-existing grouped
      entries untouched, refs/disk sets identical, no
      duplicate refs; settings TOC 378 -> 402).
      Pre-existing warnings/failures documented, not
      chased: dead-code warnings in settings.rs/
      settings_control_applets.rs/shell_surfaces.rs/
      host_exec.rs, one unreachable-pattern warning in
      main.rs, calendar unused-import warnings, and the
      pre-existing crabby-agent calculator
      expected-value typo failure (not in the scoped
      filter). Re-runs disclosed: host_next2 lib tests
      after first compile (2 failures fixed: IPP attr
      count, WASM LEB body size), filtered lib suite,
      bin suite, catalog pin measured then updated,
      CLI smoke once, renders in three rounds as above.
- [ ] Real-host proof: live D-Bus AddMatch signal
      subscription/delivery (PropertiesChanged,
      NameOwnerChanged, PrepareForSleep) against a real
      session bus/login1/a11y bus; Wayland configure/ack,
      fractional scale and clipboard transfer against a
      live compositor; IPP against a real CUPS with
      printers/jobs; recursive inotify watch over a real
      home directory at scale incl. watch-limit handling;
      extension runtime executing third-party code under
      sandbox enforcement with cryptographic signature
      verification; real logind inhibitor fds, seat
      attach and display-manager lock/unlock; AT-SPI
      events/text/actions with a real screen reader;
      kiosk assigned-access lockdown, live IME engine and
      physical exit gesture; GUI pointer/keyboard
      interaction with the new card buttons;
      native-speaker i18n review; high-DPI;
      Windows/macOS/Linux real-host runs. No live
      enforcement beyond the scoped/fixture/loopback
      execution is claimed until then.
## Shell host next-depth legs watch/D-Bus-props/Wayland/WASM/IPP-hardening/inhibitors/a11y-tree (2026-12-19, chief/shell-next31)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_panels 35,
      agent:: 16, core:: 36, settings_applet_backends 9,
      host_exec 12, host_deep 6, host_next 8) 122 passed
      (114 base + 8 new shell_next31 tests: indexer watch
      diff 1/1/1/1/2 + debounce + cache invalidation +
      600-file scale + corruption recovery with
      rename-aside and snapshot 0600; D-Bus Properties
      Get ss encode + allowlist refusals, a{sv} fixture
      parse, signal-rule allowlist, honest unavailable;
      Wayland global round-trip, output model + refusals,
      seat caps, handshake machine, X11 setup fixture;
      WASM deep validation + 4 hostile-variant refusals,
      audit log 0600, update/rollback + tamper refusal;
      IPP deep parse states/reasons, every truncation
      prefix refused, mutation sweep, HTTP framing;
      inhibitor model decisions/release/refusals, idle
      hint, property diff; AT-SPI tree walk caps,
      announcement queue order/expiry/coalescing,
      magnification clamp; agent assess4 plan-only with
      every execute-shaped op refused); shell bin 36
      passed; crabby-agent shell_apps 11 + catalog_pin 1
      passed (catalog pin measured 853 = 851 + 2 from the
      pin test failure output, then updated and re-run
      green). CLI smoke in an isolated HOME/scoped state
      dir only: indexer watch (1 added, 1 changed, 1
      removed, 1 renamed, 2 same; 600-file scale measured
      8 ms; corruption detected and rebuilt) +
      watch-counts, dbus props (5 Get encoded, a{sv}
      parsed, 200 prefixes/67 mutations, live
      unavailable: no session bus on this VM), wayland
      proto (6 globals, output/seat/handshake models,
      X11 fixture, live unavailable), wasm deep (accepted
      + 4/4 refusals, audit log, rollback restored
      1.0.0), ipp hardened (states/reasons parsed, 318
      prefixes/318 mutations, HTTP framing, live
      unavailable on 127.0.0.1:631), session inhibit
      (3 locks, idle hint, 3-key diff), a11y tree (13
      nodes, queue order, viewport clamp), assess
      wasm-deep-plan ok, assess ipp-print/power-off/
      unlock exit 1, wasm run/session switch exit 2
      usage; snapshot/audit/journal/locks files 0600.
      What was really executed: everything above inside
      isolated test HOME / explicitly scoped state dirs,
      read-only socket stat and the localhost-only
      connect probe; what is modelled/fixture: see
      CORE_SUITE_GAPS shell-next31 table (no session
      bus/CUPS/compositor/AT-SPI service on this VM, no
      IPP sent live, no third-party code, no
      power/print/compositor/session execution). 21
      screenshots (hostnext watch/dbus-props/wayland/
      wasm/ipp/session/a11y x Light/Dark/Glass, real
      executor results incl. honest unavailable from
      isolated HOMEs via CRABBY_HOSTEXEC_CARD) read
      visually (8 full-size + all 21 on a contact sheet;
      opaque Glass, no overlap/tofu; rows shortened and
      re-rendered in three rounds after first reads
      showed ellipsis truncation); gallery header ==
      refs == disk == 2460 (2445 ### headings, 15
      pre-existing grouped entries untouched, refs/disk
      sets identical, no duplicate refs). Pre-existing
      warnings/failures documented, not chased: dead-code
      warnings in settings.rs/settings_control_applets.rs/
      shell_surfaces.rs/host_exec.rs, one unreachable-
      pattern warning in main.rs, and the pre-existing
      crabby-agent calculator expected-value typo failure
      (not in the scoped filter). Re-runs disclosed:
      host_next lib tests after first compile, filtered
      lib suite, bin suite, catalog pin measured then
      re-run, CLI smoke once, renders three rounds as
      above, final filtered lib/bin/agent re-runs after
      row shortening.
- [ ] Real-host proof: D-Bus Properties Get/GetAll and
      PropertiesChanged subscription against a live
      session bus/login1/a11y bus; Wayland handshake/
      registry/output/seat events against a live
      compositor and X11 setup against a real X server;
      IPP deep states/reasons against a real CUPS with
      printers/jobs; inotify/fanotify indexer watch over
      a real home directory at scale; extension runtime
      executing third-party code under sandbox enforcement
      with cryptographic signature verification; real
      logind inhibitor locks, seat/session properties and
      display-manager guest switching; AT-SPI tree/
      announcements/magnification with a real screen
      reader; GUI pointer/keyboard interaction with the
      new card buttons; native-speaker i18n review;
      high-DPI; Windows/macOS/Linux real-host runs. No
      live enforcement beyond the scoped/fixture
      execution is claimed until then.
## Shell host-depth legs indexer/D-Bus/IPP/runtime/compositor/session/a11y (2026-12-19, chief/shell-next30)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_panels 35,
      agent:: 16, core:: 36, settings_applet_backends 9,
      host_exec 12, host_deep 6) 114 passed (108 base + 6
      new shell_next30 tests: indexer-deep
      rename/tombstone/rank/verify/compact/rebuild with
      index 0600 and pure merge/rank tables; D-Bus wire
      encode/parse round-trip for Hello/ListNames/
      GetNameOwner, fixture ListNames reply counts,
      malformed refusal, no-bus honest unavailable, names
      never surfaced; IPP encode allowlist + localhost-URI
      refusals incl. Print-Job/Cancel-Job, fixture parse
      counts/state, names never surfaced; WASM validation
      incl. component-model refusal, gate decision table
      (fuel/memory/revocation/credentials), full gate
      sequence 1 allowed/6 denied; Wayland fixture
      encode/parse, DRM mode counts over a scoped
      sysfs-shaped fixture, window-sync diff + no-op
      re-sync, logind/AT-SPI fixture counts, session/a11y
      models; agent assess3 plan-only with every
      execute-shaped op refused); shell bin 36 passed;
      crabby-agent shell_apps 11 + catalog_pin 1 passed
      (catalog pin measured 851 = 849 + 2 from the pin
      test failure output, then updated and re-run
      green). CLI smoke in an isolated HOME/scoped state
      dir only: indexer deep (4 added, 1 renamed, 1
      changed, 1 removed, 1 same; ranked 3 matches;
      verify 0 mismatches) + deep-counts, dbus probe
      (fixture ok, live unavailable: no session bus on
      this VM), ipp probe (fixture parsed, live
      unavailable: nothing on 127.0.0.1:631), ext-runtime
      gate (1 allowed/6 denied), compositor deep
      (Wayland/X11 unavailable, handshake fixture, DRM 0
      connectors on this VM, window-sync executed),
      session deep (fixture + live counts 0/0 + idle
      model), a11y deep (fixture + bus unavailable +
      queue/magnify models), assess dbus-plan ok, assess
      ipp-print/power-off exit 1; index/gate/journal
      files 0600. What was really executed: everything
      above inside isolated test HOME / explicitly scoped
      state dirs, read-only host probes and the
      localhost-only connect probe; what is modelled/
      fixture: see CORE_SUITE_GAPS shell-next30 table (no
      session bus/CUPS/compositor/AT-SPI service on this
      VM, no IPP sent live, no third-party code, no
      power/print/compositor/session execution). 21
      screenshots (hostdeep indexer/dbus/ipp/ext-runtime/
      compositor/session/a11y x Light/Dark/Glass, real
      executor results incl. honest unavailable from
      isolated HOMEs via CRABBY_HOSTEXEC_CARD) read
      visually (7 full-size + all 21 on contact sheets;
      opaque Glass, no overlap/tofu; rows shortened and
      re-rendered once after first reads, deterministic
      re-seed fixed); gallery header == refs == disk ==
      2439 (2424 ### headings, 15 pre-existing grouped
      entries untouched, refs/disk sets identical, no
      duplicate refs). Pre-existing warnings/failures
      documented, not chased: dead-code/private-interface
      warnings in settings.rs/settings_control_applets.rs/
      shell_surfaces.rs/host_exec.rs and the pre-existing
      crabby-agent calculator expected-value typo failure
      (not in the scoped filter). Re-runs disclosed:
      host_deep lib tests after first compile, catalog
      pin measured then re-run, filtered lib/bin/agent
      suites, host_deep re-run after row shortening (one
      assertion-update round), CLI smoke once, renders
      two rounds as above; one background catalog-pin run
      was interrupted by a runtime restart with no
      confirmed result and was re-run in the foreground.
- [ ] Real-host proof: D-Bus read-only client against a
      live session bus (Hello/ListNames/GetNameOwner
      counts); IPP Get-Printer-Attributes/Get-Jobs
      against a real CUPS with printers/jobs; indexer
      watch/incremental over a real home directory at
      scale; extension runtime executing third-party code
      under sandbox enforcement with cryptographic
      signature verification; compositor handshake/
      registry and window sync against a live Wayland/X11
      session with real monitors; logind properties and
      display-manager guest/switching; AT-SPI registry/
      tree and announcements with a real screen reader;
      GUI pointer/keyboard interaction with the new card
      buttons; native-speaker i18n review; high-DPI;
      Windows/macOS/Linux real-host runs. No live
      enforcement beyond the scoped/fixture execution is
      claimed until then.
## Shell host legs session/CUPS/indexer/IME/compositor/kiosk/sandbox (2026-12-19, chief/shell-next29)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_panels 35,
      agent:: 16, core:: 36, settings_applet_backends 9,
      host_exec 12) 108 passed (103 base + 5 new
      shell_next29 tests: session/CUPS/compositor probes
      honest-unavailable with empty session env, lpstat
      printer/queue parsers counts-only, action plans
      non-executing; indexer seed/build/query/incremental
      with hidden+symlink skips, index 0600, agent
      counts-only query, bad-term refusals, journal
      counts-only; IME env/AT-SPI unavailable, candidate
      model counts persisted, a11y conflict re-check finds
      alt-shift-print x2, disabled shortcuts ignored;
      kiosk launch-plan allowed/denied/unknown-app,
      exit-gesture model, sandbox denied-before-grant /
      panel-allowed-after-grant / network+credentials
      denied, attempt log, credentials decision table;
      agent assess2 plan-only with every execute-shaped
      op refused); shell bin 36 passed; crabby-agent
      shell_apps 11 + catalog_pin 1 passed (catalog pin
      measured 849 = 847 + 2 from the pin test failure
      output, then updated and re-run green). CLI smoke in
      an isolated HOME/scoped state dir only: session
      probe (3 available / 2 degraded loginctl-no-logind /
      5 unavailable on this VM), cups probe (0/0/6, no
      lpstat/CUPS), indexer seed-demo/build/build
      (incremental unchanged)/query (2 matches)/counts,
      ime probe (0/0/6 + candidate model + conflict
      re-check), compositor probe (1/0/4, no session),
      kiosk proof, extensions seed-demo + sandbox proof
      (0 allowed / 7 denied), assess session-plan/
      sandbox-plan ok, assess power-off/print exit 1,
      unknown op exit 2; index/journal/candidate/kiosk/
      attempt-log files 0600. What was really executed:
      everything above inside isolated test HOME /
      explicitly scoped state dirs and read-only host
      probes; what is modelled: see CORE_SUITE_GAPS
      shell-next29 table (no logind/CUPS/IME/compositor/
      kiosk/accessibility service on this VM, no D-Bus
      call, no power/print/compositor/kiosk/code
      execution). 21 screenshots (hostexec session-power/
      cups-print/indexer-search/ime-a11y/compositor/
      kiosk/sandbox-proof x Light/Dark/Glass, real
      executor results incl. honest unavailable/degraded
      from the isolated HOME via CRABBY_HOSTEXEC_CARD)
      read visually, all 21 final renders (opaque Glass,
      no overlap/truncation/tofu; rows shortened and
      re-rendered twice after first reads, session trio
      re-rendered a third time for the 5-digit-micros
      truncation); gallery header == refs == disk == 2418
      (2403 ### headings, 15 pre-existing grouped entries
      untouched, refs/disk sets identical, no duplicate
      refs; settings TOC 357 to 378). Pre-existing
      warnings/failures documented, not chased: dead-code
      warnings in settings.rs/settings_control_applets.rs/
      shell_surfaces.rs, crabby-calendar/mail warnings,
      the shell-next23 unreachable-pattern warning in
      main.rs, and the pre-existing crabby-agent
      calculator expected-value typo failure (not in the
      scoped filter). Re-runs disclosed: shell_next29 lib
      tests run after first compile, again after row
      shortening (one compile-fix round for two unused
      format args), filtered lib/bin/agent suites, then a
      final full scoped re-run after docs/gallery
      (108/36/12 passed, rustfmt check clean; catalog pin
      re-run after the 849 update); CLI smoke
      once with full log; renders three rounds as above.
- [ ] Real-host proof: session/power probes and plans
      against live logind and a display manager (guest
      sessions, switching, wipe on sign-out); CUPS probes
      and queue model against a real CUPS with printers
      and queued jobs; indexer over a real home directory
      at scale with watch updates; IME composition with a
      real input method and AT-SPI registry/tree with a
      screen reader; compositor probes and sync against a
      live Wayland/X11 session with real monitors/EDID;
      kiosk lockdown enforcement and admin exit in a real
      session; extension runtime executing third-party
      code under sandbox enforcement with cryptographic
      signature verification; GUI pointer/keyboard
      interaction with the new card buttons; native-speaker
      i18n review; high-DPI; Windows/macOS/Linux real-host
      runs. No live enforcement beyond the scoped
      execution is claimed until then.
## Shell host-leg executors (2026-12-19, chief/shell-next28)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_panels,
      agent::, core::, settings_applet_backends, host_exec)
      103 passed (96 base + 7 new host_exec tests: repair
      scan ok/corrupt/migration/future counts, wrong-token
      refusal, quarantine rename-aside + backup, migration
      to canonical, future-schema untouched, token
      single-plan, reset with backup, journal counts-only,
      scoped-dir refusals; probe allowlist length, env/D-Bus
      unavailable-never-healthy with empty session env, real
      /proc kernel probe, fixed-argv command probes honest
      status; layout export/diff counts-only/apply/rollback
      with wrong-token refusals and tampered-bundle refusal;
      measured perf rows/percentiles/budget-proxy, probe
      file cleanup; extension verify checksum-verified/
      mismatch/revoked/unsigned, credentials capability
      refused, grant ledger token/undeclared/revoked
      refusals; guest shared-device rules, isolation proof,
      wipe token, primary untouched, symlinked guest state
      refused; agent assess-only with every execute-shaped
      op refused); shell bin 36 passed; crabby-agent
      shell_apps 11 + catalog_pin 1 passed (catalog pin
      measured 847 = 845 + 2). CLI smoke in an isolated
      HOME/scoped state dir only: repair scan/execute/
      reset-plan/reset incl. wrong-token exit 1, probes run
      (6 available / 6 unavailable on this VM: no
      Wayland/X11/D-Bus session, no lpstat; systemctl
      --version real), layout export/diff/apply/rollback
      incl. refusals, perf measure (real timings), extension
      seed-demo/verify/grant (undeclared network refused)/
      ledger, guest seed-demo/proof/wipe incl. refusal,
      assess plan ok / assess execute-op exit 1 / unknown
      op exit 2; journal/ledger/export/state files 0600.
      What was really executed: everything above inside
      isolated test HOME / explicitly scoped state dirs and
      read-only host probes; what is modelled: see
      CORE_SUITE_GAPS shell-next28 table (no compositor/
      session/CUPS/IME/kiosk/accessibility leg, no D-Bus
      call, no cryptographic signature, no sandbox
      enforcement, no display-manager session). 18
      screenshots (hostexec probes/state-repair/
      perf-measured/extension-verify/layout-diff/
      guest-isolation x Light/Dark/Glass, real executor
      results from the isolated HOME via
      CRABBY_HOSTEXEC_CARD) read visually, all 18 final
      renders (opaque Glass, no overlap/truncation/tofu;
      long rows shortened and re-rendered after first
      reads); gallery header == refs == disk == 2397
      (2382 headings, 15 pre-existing grouped entries
      untouched, refs/disk sets identical, no duplicate
      refs; settings TOC 339 to 357). Pre-existing
      warnings/failures documented, not chased: dead-code
      warnings in settings.rs/settings_control_applets.rs/
      shell_surfaces.rs, crabby-calendar warnings, the
      shell-next23 unreachable-pattern warning in main.rs,
      and the pre-existing crabby-agent calculator
      expected-value typo failure (not in the scoped
      filter). Re-runs disclosed: host_exec lib tests run
      once after two compile fixes; filtered lib/bin/agent
      suites, then lib/bin/agent re-run after screenshot
      row shortening (103/36/12 passed; two stale test
      assertions updated for the shortened rows); CLI smoke twice (second run captured
      full log); renders re-run after row shortening.
- [ ] Real-host proof: repair/quarantine/migrate/reset
      against a real user profile with the shell running;
      probes and applies against a real compositor,
      logind/session, CUPS, indexer, IME, kiosk and
      accessibility bus incl. D-Bus name ownership;
      layout apply visible in a live compositor; measured
      startup/frame/memory on real hardware; extension
      runtime with sandbox enforcement and cryptographic
      signature verification against real packages; guest
      sessions in a real display manager with wipe on
      sign-out; GUI pointer/keyboard interaction with the
      executor card buttons; screen-reader pass;
      native-speaker i18n review; high-DPI; Windows/macOS/
      Linux real-host runs. No live enforcement beyond the
      scoped execution is claimed until then.
## Shell extension-host/host-leg-executor/state-repair/consistency-audit/perf-budget/guest-session (2026-12-19, chief/shell-next27)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_panels 35,
      agent:: 16, core:: 36, settings_applet_backends 9)
      96 passed (7 new panel tests: extension host-off/
      signed-only enable, network/filesystem/credential
      defaults and credential capability always refused,
      cap bound, clear refused, and agent enable/grant/
      trust/signature/auto-update/sandbox tighten-only
      with redacted labels and no execute/grant op in the
      grammar; host-leg registry/probe-plan data, core-leg
      remove and clear refused, and agent fake-health/
      probe/weaken-fallback/journal/confirm tighten-only;
      state-repair corrupt/migration counts, add, clear
      refused, and agent fake-status/quarantine/reset/
      auto-repair/backup/confirm tighten-only; consistency
      findings count, auto-fix always refused, seam bounds,
      and agent fake-severity/seams/scope tighten-only;
      perf-budget over-count, labelled estimates, estimate
      bounds, and agent fake-status/estimate, budget-raise
      and animation-raise tighten-only; guest off-by-
      default, enable-guest flow, guest isolation and
      primary-remove/clear refused, and agent guest-enable/
      isolation/wipe/network/shared tighten-only; 0600
      persistence and corrupt refusal for all six state
      files plus hand-edited sandbox-loosening, unsigned-
      enabled and auto-fix refusals); shell bin 36 passed;
      crabby-agent shell_apps 11 and catalog_pin 1 passed
      (catalog pin measured 845 = 833 + 12 from the pin
      test's own left/right output, then updated). CLI
      smoke in an isolated HOME for all six panels incl.
      state, six preview plans (probe plan shows exact
      command/D-Bus data), sandbox/auto-fix/out-of-bounds/
      guest-off refusals, unconfirmed refusal (exit 1),
      execute/probe/delete op refusals (exit 2), adds,
      move, remove, core-leg remove refusal; state files
      0600. 18 screenshots (extension-host-depth/
      host-leg-executor-depth/state-repair-depth/
      consistency-audit-depth/perf-budget-depth/
      guest-session-depth x Light/Dark/Glass, seeded
      state) read visually (opaque Glass, no overlap/
      truncation/tofu, seeded state and host-leg notes
      visible; long extension/sandbox/privacy rows were
      shortened and the perf trio re-rendered after first
      read); gallery header == refs == disk == 2379 (2364
      headings, 15 pre-existing grouped entries untouched,
      refs/disk sets verified identical, no duplicate
      refs; settings TOC count incremented 321 to 339,
      pre-existing TOC/section count drift untouched).
      Pre-existing warnings/failures documented, not
      chased: dead-code warnings in settings.rs/
      settings_control_applets.rs, crabby-calendar and
      crabby-browser warnings, the shell-next23
      unreachable-pattern warning for virtual desktops in
      main.rs, and one pre-existing crabby-agent
      calculator test failure
      (programmer_64bit_value_is_exact_decimal_string,
      expected-value typo in base, untouched by this
      bundle; apps:: filter 18 passed, 1 failed).
- [ ] Real-host proof: extension runtime with sandbox
      enforcement, signature verification, capability
      grants and install/enable/remove against real
      third-party packages; executor legs probing and
      applying against a real compositor, logind/session
      and power, CUPS, indexer, IME, kiosk enforcement,
      accessibility bus and layout state, with journal
      outcomes; state repair quarantining/migrating/
      resetting real corrupt state files with backups;
      consistency audit run against the real surface/
      verb/i18n/gallery inventory; measured performance
      (memory/CPU/startup/frame) on real hardware against
      the budgets; guest sessions in a real display
      manager with isolation, wipe-on-sign-out,
      shared-device rules and account switching; GUI
      pointer/keyboard interaction with the six cards;
      screen-reader pass; native-speaker i18n review
      (en/es/fr/de/ar chrome); high-DPI rendering;
      Windows/macOS/Linux real-host runs. No live
      enforcement is claimed until then.
## Shell session-power/window-rules/input-method/layout-backup/kiosk/diagnostics/accessibility-shortcuts (2026-12-19, chief/shell-next26)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_panels,
      agent::, core::, settings_applet_backends) 89
      passed (8 new panel tests: session/power
      visibility/add/clear-restore-only/lock-protected/
      bounds and confirmation/sensitive-restore/restore
      tighten-only with redacted user/restore labels and
      no shutdown/sign-out op in the grammar, window
      rules conflict detection/opacity-floor/add and
      always-on-top/desktop tighten-only, input methods
      enable/bounds/clear-refused and typed-content-
      logging/keylogging always refused plus per-app/
      prediction tighten-only, layout backup JSON export
      plan/secrets-contents refused/clear-confirm-token
      and auto-backup/replace/verify tighten-only with
      counts-only agent rows, kiosk user enable/last-
      allowed-app/clear-refused and agent enable/disable/
      lockdown/exit/allow-app/USB tighten-only,
      diagnostics paths/contents refused and counters/
      fake-health/unredact tighten-only, accessibility
      shortcuts conflict detection/rebind/bounds and
      enable/rebind/high-contrast/conflict-check
      tighten-only, 0600 persistence and corrupt refusal
      for all seven state files plus hand-edited
      keylogging refusal); shell bin 36 passed;
      crabby-agent shell/catalog 13 passed (catalog pin
      measured 833 = 819 + 14 from the pin test's own
      left/right output, then updated). CLI smoke in an
      isolated HOME for all seven panels incl.
      unconfirmed refusal, out-of-bounds refusal,
      keylogging/secrets/paths refusals, layout clear
      confirm token, kiosk enable/clear refusal, adds,
      binding set, shutdown-op refusal (exit 2) and
      preview plans; state files 0600. 21 screenshots
      (session-power-depth/window-rules-depth/
      input-method-depth/layout-backup-depth/kiosk-depth/
      shell-diagnostics-depth/accessibility-shortcuts-
      depth x Light/Dark/Glass, seeded state) read
      visually (opaque Glass, no overlap/truncation/tofu,
      seeded state and host-leg notes visible; the
      accessibility conflicts line was shortened and its
      trio re-rendered after first read); gallery header
      == refs == disk == 2361 (2346 headings, 15
      pre-existing grouped entries untouched, refs/disk
      sets verified identical, no duplicates).
      Pre-existing warnings documented, not chased:
      dead-code warnings in settings.rs/
      settings_control_applets.rs, crabby-calendar
      warnings, and the shell-next23 unreachable-pattern
      warning for virtual desktops in main.rs (untouched,
      not in touched code).
- [ ] Real-host proof: display-manager/session leg with
      live sign-out/switch-user/lock/sleep/restart/
      shutdown confirmations, fast user switching and
      session restore; compositor window leg applying
      per-app desktop/always-on-top/opacity/focus/
      position-size rules with conflict handling;
      input-method leg with live candidate windows,
      composition, per-app source memory and switching
      shortcuts; layout export/import applied to a real
      shell profile with diff/conflict resolution; kiosk
      enforcement (single/multi-app lockdown, exit
      gesture with admin auth, idle reset) on a real
      session; diagnostics probes against real state
      files and counters; accessibility leg binding
      magnifier/narrator/contrast/sticky shortcuts with
      Input conflict resolution; GUI pointer/keyboard
      interaction with the seven cards; screen-reader
      pass; native-speaker i18n review (en/es/fr/de/ar
      chrome); high-DPI rendering; Windows/macOS/Linux
      real-host runs. No live enforcement is claimed
      until then.
## Shell Start-recommendations/taskbar-overflow/notification-grouping/search-provider depth (2026-12-19, chief/shell-next25)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_panels,
      agent::, core::, settings_applet_backends) 81
      passed (5 new panel tests: recommendations
      add/reason/layout/clear-history-confirm and
      enable/history/websites/layout tighten-only with
      redacted file names, tray visibility/badge/combine/
      alignment/jump-clear and sensitive always-show
      tighten-only, notification group priority/expand/
      breakthrough/quiet-hours bounds and breakthrough/
      previews/history tighten-only with contents never
      stored, search provider web-gating/caps/order and
      web/logging/safe-search tighten-only, no launch/
      open-file/search op in the grammar, 0600 persistence
      and corrupt refusal for all four state files plus
      hand-edited query-logging refusal); shell bin 36
      passed; crabby-agent shell/catalog 13 passed
      (catalog pin measured 819 = 811 + 8 from the pin
      test's own left/right output, then updated). CLI
      smoke in an isolated HOME for all four panels incl.
      unconfirmed refusal, out-of-bounds refusals,
      clear-history confirm token, query-logging refusal
      and preview plans; state files 0600. 12 screenshots
      (start-recommendations-depth/taskbar-overflow-depth/
      notification-grouping-depth/search-provider-depth x
      Light/Dark/Glass, seeded state) read visually
      (opaque Glass, no overlap/truncation/tofu, seeded
      state and host-leg notes visible); gallery header
      == refs == disk == 2340 (2325 headings, 15
      pre-existing grouped entries untouched).
      Pre-existing warnings documented, not chased: dead-code
      warnings in settings.rs/settings_control_applets.rs
      and the shell-next23 unreachable-pattern warning for
      virtual desktops in main.rs (untouched, not in touched
      code).
- [ ] Real-host proof: compositor Start with live recent/
      most-used recommendations, pinned folders, per-type
      privacy toggles and clear history against real usage;
      compositor taskbar/tray with live overflow flyout,
      always-show indicators, combine/labels/badges, jump
      lists with real recent/pinned entries, alignment and
      multi-monitor taskbars; notification daemon with live
      per-app grouping, expand/collapse, priority ordering,
      quiet hours/Focus, history retention, banner actions
      and critical breakthrough; search/indexer leg with
      live provider results in registry order, web provider
      queries with safe search, indexing scope, highlights/
      tips and result caps; GUI pointer/keyboard
      interaction with the four cards; screen-reader pass;
      native-speaker i18n review (en/es/fr/de/ar chrome);
      high-DPI rendering; Windows/macOS/Linux real-host
      runs. No live enforcement is claimed until then.
## Shell print-queue/flyout/desktop-menu/OOBE depth (2026-12-19, chief/shell-next24)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_panels, agent::,
      core::, settings_applet_backends) 76 passed (5 new
      panel tests: print jobs add/status/copies/duplex/
      reorder/clear-done-only and sharing/resume/copies
      tighten-only with redacted titles, flyout devices/
      levels/volume-cap bounds and discoverability/VPN/
      spatial/raise tighten-only, desktop menu entries/
      sort/group/spacing bounds and system-location
      exposure tighten-only, OOBE privacy-never-skippable/
      finish-gated/completion and diagnostics/location/
      settle tighten-only, no print/cancel/unlock op in the
      grammar, 0600 persistence and corrupt refusal for all
      four state files plus hand-edited privacy-skip
      refusal); shell bin 36 passed; crabby-agent
      shell/catalog 13 passed (catalog pin measured 811 =
      803 + 8 from the pin test's own left/right output,
      then updated). CLI smoke in an isolated HOME for all
      four panels incl. unconfirmed refusal, out-of-bounds
      refusals, privacy-skip refusal and preview plans;
      state files 0600. 12 screenshots
      (print-queue-depth/flyout-depth/desktop-menu-depth/
      oobe-depth x Light/Dark/Glass, seeded state) read
      visually (opaque Glass, no overlap/truncation/tofu,
      seeded state and host-leg notes visible); gallery
      header == refs == disk == 2328 (2313 headings, 15
      pre-existing grouped entries untouched).
- [ ] Real-host proof: CUPS print queue with real
      pause/resume/cancel/reorder, printer status and
      toner/paper levels; compositor battery/network/volume
      flyouts with live per-device levels, known-network
      join, airplane/VPN toggles, output/input switching
      and per-app mixer against Power/Network/Sound
      backends; compositor desktop context menu with real
      sort/group/auto-arrange, icon size/spacing, system
      icons and new folder/file templates; installer/OOBE
      session with real language/keyboard/network/account/
      privacy/apps steps, resume after interruption and
      existing-user non-blocking; GUI pointer/keyboard
      interaction with the four cards; screen-reader pass;
      native-speaker i18n review (en/es/fr/de/ar chrome);
      high-DPI rendering; Windows/macOS/Linux real-host
      runs. No live enforcement is claimed until then.
## Shell task-view/quick-tile/share/greeter panels (2026-12-19, chief/shell-next23)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_panels, agent::,
      core::, settings_applet_backends) 71 passed (5 new panel
      tests: desktop create/rename/wallpaper/migration/
      timeline bounds, tile catalogue add/state/reorder/
      slider bounds, share auto-accept and encryption
      refusals plus PIN/QR/discoverability tighten-only,
      greeter last-admin protection and lock-exposure
      tighten-only, redacted agent labels, no send/unlock/
      power op in the grammar, 0600 persistence and corrupt
      refusal for all four state files); shell bin 36 passed;
      crabby-agent shell/catalog 13 passed (catalog pin
      measured 803 = 795 + 8 from the pin test's own left/right
      output, then updated). CLI smoke in an isolated HOME for
      all four panels incl. unconfirmed refusal, out-of-bounds
      refusals (timeline 999, brightness 101), auto-accept
      refusal, last-admin removal refusal, desktop migration
      and accept/sign-in preview plans, send/unlock usage
      refusals; state files 0600. 12 screenshots
      (task-view-overview/quick-tile-edit/share-sheet/
      lock-greeter x Light/Dark/Glass, seeded state) read
      visually (opaque Glass, no overlap/truncation/tofu,
      seeded state and host-leg notes visible; two row-label
      collisions found and fixed before final capture);
      gallery header == refs == disk == 2316 (2301 headings,
      15 pre-existing grouped entries untouched); 3
      pre-existing media-aac sha256 duplicate groups noted,
      untouched.
- [ ] Real-host proof: compositor task-view overview with
      live window thumbnails, desktop create/rename/close
      window migration, timeline/activity integration and
      per-desktop wallpaper; quick-settings tile grid edit
      with live radio toggles and brightness/volume sliders
      against Display/Sound backends; nearby-sharing radio
      discovery, PIN/QR accept flow and encrypted transfer
      between real devices; greeter/session sign-in with
      password/PIN/biometric/smartcard presence, lock-screen
      notification privacy, accessibility entry points and
      power menu; print queue/CUPS depth; GUI
      pointer/keyboard interaction with the four cards;
      screen-reader pass; native-speaker i18n review
      (en/es/fr/de/ar chrome); high-DPI rendering;
      Windows/macOS/Linux real-host runs. No live
      enforcement is claimed until then.
## Shell widgets/clipboard/emoji/snip panels (2026-12-19, chief/shell-next22)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_panels, agent::,
      core::, settings_applet_backends) 66 passed (5 new panel
      tests: board add/resize/refresh/reorder, precise-location
      and telemetry refusals, clipboard masking/
      password-manager refusal/caps/clear token, emoji
      search/skin-tone/GIF plan, snip modes/delay bounds/
      plans, 0600 persistence, corrupt and symlinked state
      refusal, sensitive-preview-in-file refusal); shell bin
      36 passed; crabby-agent shell/catalog 13 passed (catalog
      pin measured 795 = 787 + 8 from the pin test's own
      left/right output, then updated). CLI smoke in an
      isolated HOME for all four panels incl. unconfirmed
      refusal, precise-location refusal, out-of-bounds
      refusals (widget refresh 9999, snip delay 99),
      password-manager refusal, masked sensitive entry,
      clear-all without token refusal, emoji search/insert
      plan, capture op usage refusal; state files 0600.
      12 screenshots (widgets-board/clipboard-history/
      emoji-picker/snipping-tool x Light/Dark/Glass, seeded
      state) read visually (opaque Glass, no
      overlap/truncation/tofu, seeded state and host-leg
      notes visible; emoji card shows names because the UI
      font has no colour-emoji coverage); gallery exact 2304
      (header == refs == disk == TOC); 3 pre-existing
      media-aac sha256 duplicate groups noted, untouched.
- [ ] Real-host proof: compositor widgets-board rendering,
      hover-open and per-widget refresh with real data
      providers (weather/news/traffic live sources);
      clipboard portal capture/paste, cross-device sync,
      password-manager flag interop and keyboard navigation
      in a live session; input-method emoji/symbol insert
      (type and paste modes) and colour-emoji rendering;
      capture pipeline (rectangle/window/fullscreen/freeform,
      delay, cursor), annotation editing, save/copy/share
      execution and screen recording with/without audio;
      nearby-sharing radio/PIN/QR accept flow; greeter/
      session and lock-screen interaction; GUI
      pointer/keyboard interaction with the four cards;
      screen-reader pass; native-speaker i18n review
      (en/es/fr/de/ar chrome); high-DPI rendering;
      Windows/macOS/Linux real-host runs. No live
      enforcement is claimed until then.
## Shell fonts/colour/speech/remote/storage/advanced (2026-12-19, chief/shell-next21)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_surfaces,
      agent::, core::, settings_applet_backends,
      settings_applet_consumers) 93 passed; shell bin 36
      passed; crabby-agent shell/catalog 13 passed (catalog
      pin measured 787 = 775 + 12 from the pin test's own
      left/right output, then updated). New grouped-surface
      test covers all six groups: tighten-only rules,
      out-of-bounds wording, add-lines/remove-line list
      entries, credential-shaped refusals, env/config/arg
      redaction, 0600 state files, corrupt-state refusal
      with the bad file preserved. CLI smoke in an isolated
      HOME for all six surfaces incl. unconfirmed refusal,
      out-of-bound refusals with friendly wording (cursor
      size 999, low-space warn 999), credential-name refusal
      (API_TOKEN), scheduler task add-lines, honest
      calibration-plan refusal and cleanup-plan preview
      (never deletes); state files 0600. 18 screenshots
      (fonts-text/colour-effects/speech-typing/
      remote-casting/storage-maintenance/advanced-system x
      Light/Dark/Glass, seeded state) read visually (opaque
      Glass, no overlap/truncation, seeded state and
      host-leg notes visible); gallery exact 2292 (header
      == refs == disk == TOC); 3 pre-existing media-aac
      sha256 duplicate groups noted, untouched.
      Pre-existing unrelated crabby-agent lib failures
      (calculator programmer decimal; live-undo Wi-Fi
      nmcli/rfkill absent) not chased.
- [ ] Real-host proof: fontconfig install/remove and text
      renderer fallback/smoothing/hinting on a real host;
      colord profile apply and compositor transparency/
      animation/cursor-theme legs; speech engine
      recognition/dictation/voice commands, TTS voices and
      calibration with real voices/microphone, and
      recordings-never-retained proof end to end; remote
      desktop/assistance host, casting/projection receiver,
      phone-link/cross-device and modem legs; storage
      cleanup/optimize/pool privileged-helper execution
      (never from settings); environment/config/explorer/
      scheduler (systemd)/troubleshooter/power-plan/
      graphics-diagnostic host legs; GUI pointer/keyboard
      interaction with the six cards; screen-reader pass;
      native-speaker i18n review (en/es/fr/de/ar chrome);
      high-DPI rendering; Windows/macOS/Linux real-host
      runs. No live enforcement is claimed until then.
## Shell gaming/accessibility/multitasking/input (2026-12-19, chief/shell-next20)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_surfaces,
      agent::, core::, settings_applet_backends,
      settings_applet_consumers) 92 passed; shell bin 36
      passed; crabby-agent shell/catalog 13 passed (catalog
      pin measured 775 = 767 + 8 from the pin test's own
      left/right output, then updated). CLI smoke in an
      isolated HOME for all four surfaces incl. unconfirmed
      refusal, out-of-bound refusals (overlay opacity, text
      scale, pointer speed), shortcut-conflict refusal,
      honest launch-plan (executed=false), contrast-preview
      (21.00:1) and snap-plan previews; state files 0600.
      12 screenshots (gaming-captures/accessibility-vision/
      multitasking-windows/input-devices x Light/Dark/Glass,
      seeded state) read visually (opaque Glass, no overlap/
      truncation, seeded state and host-leg notes visible);
      gallery exact 2274 (header == refs == disk == TOC);
      3 pre-existing media-aac sha256 duplicate groups
      noted, untouched. Pre-existing unrelated
      crabby-agent lib failures (calculator programmer
      decimal; live-undo Wi-Fi nmcli/rfkill absent) not
      chased.
- [ ] Real-host proof: compositor snap/tiling/virtual-
      desktop create/rename/switch and Alt-Tab behaviour on
      a real compositor; libinput pointer/touchpad/pen/touch
      apply, gesture recognition and palm rejection on real
      hardware; magnifier, colour-filter, narrator/screen-
      reader (AT-SPI/UIA), caption and eye-control backends;
      game-mode daemon, overlay renderer, capture encoder
      (background/HDR/audio) and controller input pipeline;
      GUI pointer/keyboard interaction with the four cards;
      screen-reader pass over the cards; native-speaker i18n
      review (en/es/fr/de/ar chrome); high-DPI rendering;
      Windows/macOS/Linux real-host runs. No live
      enforcement is claimed until then.

## Shell personalization/network/time-language/privacy (2026-12-19, chief/shell-next19)
- [x] Offline scoped tests + CLI smoke + screenshots
      (2026-12-19): shell lib filtered (shell_surfaces,
      agent::, core::, settings_applet_backends,
      settings_applet_consumers) 91 passed; shell bin layout
      36 passed; crabby-agent shell/catalog 13 passed
      (catalog pin measured 767 = 759 + 8). CLI smoke in an
      isolated HOME for all four surfaces incl. unconfirmed,
      out-of-bound (slideshow), unknown-timezone and
      connect/reset/set-time preview refusals, honest
      known-network connect and permission-decide previews;
      state files 0600. 12 screenshots
      (personalization-theme/network-internet/
      time-language-surface/privacy-security x
      Light/Dark/Glass, seeded state) read visually;
      gallery exact 2262 (header == refs == disk == TOC);
      3 pre-existing media-aac sha256 duplicate groups
      noted, untouched. Pre-existing unrelated
      crabby-agent lib failures (calculator programmer
      decimal; live-undo Wi-Fi nmcli/rfkill absent) not
      chased.
- [ ] Real-host proof: compositor theming/wallpaper/lock/
      Start/taskbar apply on a real compositor;
      NetworkManager/wpa_supplicant Wi-Fi scan/connect/
      forget, VPN connect, hotspot broadcast, proxy/DNS/IP
      apply and data-usage enforcement on real hardware;
      timedate clock/timezone set, locale/language install,
      keyboard layout/IME apply; privacy-portal permission
      enforcement, find-my-device, disk-encryption and
      firewall/antivirus status on a real system; GUI
      pointer/keyboard, screen reader, native-speaker i18n,
      high-DPI; Windows/macOS/Linux real-host equivalents
      for every leg above. Previews and stored prefs here
      claim none of it.
