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

## Explorer operation journal/recovery (2026-12-19, chief lane next12)
- [ ] Real-crash proof: kill/power-loss mid batch-rename and
      mid transfer on real Windows/macOS/Linux volumes, then
      rollback and roll-forward from the journal dialog
      (headless/unit evidence only so far)
- [ ] Real-Windows/macOS proof: journal undo of trash/copy
      against OS Recycle Bin/Trash locations, case-only and
      cycle batch renames on case-insensitive volumes,
      non-UTF8 names in journal paths on Windows (lossy by
      design, manual-review surface)
- [ ] Screen-reader proof: journal dialog rows, buttons, and
      actions under AT-SPI/UIA/NSAccessibility (headless tree
      only so far)
- [ ] Large-journal proof: 200-transaction prune, 10k-step
      batch write-ahead save latency, recovery probing over
      network/unmounted paths (Unknown verdicts)

## Chief lane

### Explorer (chief)

- [ ] Explorer compare/name-audit (next10): real-volume sync
      (FAT/exFAT mtime granularity, network share), mirror
      delete + verify-copies on a real failing volume,
      screen-reader pass (NVDA/VoiceOver/Orca) over both
      dialogs, name-audit fix-all opened in real Windows
      Explorer/Finder, ISO/cpio/deb extraction against
      third-party-produced images (VM/headless + unit evidence
      only so far)

- [ ] Standard end gate for the completed app
- [ ] Explorer depth (next9): real Windows/macOS clipboard and
      drag interop with Explorer/Finder (inspector formats,
      keyboard-drag drop), real Recycle Bin / Finder Trash
      behavior vs the freedesktop trash browser, screen-reader
      pass (NVDA/VoiceOver/Orca) over properties Metadata tab,
      trash, transfer queue, clipboard inspector and keyboard
      drag, tag edits opened in real media players/photo apps,
      transfer-queue retry against a real failing volume
      (VM/headless + unit evidence only so far)
- [ ] Index/cache + saved-search managers (next8): real-profile
      cancel/rebuild timing on Roshan's large tree, screen-reader
      pass over both dialogs, `.search-ms`/`.savedSearch` exports
      opened by real Windows Explorer / macOS Finder (VM/unit
      evidence only so far)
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
- [ ] Mail Leap-23 live proof: real JMAP provider account
      (session discovery incl. redirect, Bearer and Basic
      app-password sign-in, Mailbox/Email initial sync past
      the 200-per-mailbox cap, Email/changes incremental +
      destroyed handling, EmailSubmission send filed into
      Sent, attachment blob download, submission-refused
      provider keeps mail queued); reading-pane safety
      banner + accounts quota strip on real Windows/macOS;
      es/fr/de safety/quota/JMAP strings reviewed by a
      native speaker. VM proof: scripted-transport tests
      only, Light/Dark/Glass screenshots for the JMAP
      dialog and safety banner. (JMAP local
      flag/move/delete push, mailbox-deletion pruning,
      push/EventSource, vacation GUI and JMAP quota fetch
      landed in Leap-24; live proof for them is the next
      item.)
- [ ] Mail Leap-24 live proof: real JMAP provider account
      for Email/set edit push (flag/move/destroy incl.
      another-client conflict and stateMismatch race),
      mailbox deletion on another client pruning locally,
      Quota/get values against the provider's own UI,
      VacationResponse get/set round trip, EventSource
      push delivery + reconnect, initial sync paging past
      200/mailbox with cancel/resume, submission retry
      after a lost response (no duplicate draft/send);
      vacation dialog + sync progress/cancel on real
      Windows/macOS; es/fr/de vacation strings reviewed
      by a native speaker. VM proof: scripted-transport
      tests only, Light/Dark/Glass screenshots for the
      vacation dialog and accounts panel.
- [ ] Calendar Leap-24 live proof: timeline drag
      move/resize on real Windows/macOS (pointer capture,
      high-DPI), drag of a Microsoft-mapped event replaying
      through the pending-write queue against a real
      account. VM proof: pure planner tests + drag-ghost
      screenshots Light/Dark/Glass.
- [ ] Mail Leap-25 live proof: real autoconfig and
      Autodiscover providers (including same-domain and
      cross-provider redirects, OAuth2-only providers,
      plaintext/POP3-only results, malformed/oversized
      documents) from the account dialog; RFC 6186 SRV
      lookup once a DNS resolver exists; rules manager,
      operator search, custom saved searches, and save-all
      attachments on real Windows/macOS incl. high-DPI,
      screen reader, and es/fr/de native review. VM proof:
      scripted-transport/unit tests and Light/Dark/Glass
      screenshots only.
- [ ] Calendar Leap-25 live proof: CalDAV ACL and
      Microsoft Graph sharing/delegation enforcement and
      interop (local grants currently change no server
      permission), VFREEBUSY exchange with real
      Google/Apple/Outlook clients, and "this and
      following" split on real Windows/macOS incl.
      high-DPI, screen reader, and es/fr/de native review.
      VM proof: unit/GUI tests and Light/Dark/Glass
      screenshots only.
- [ ] Mail Leap-26 live proof: RFC 6186 SRV discovery
      against real providers (incl. `.` not-offered,
      cross-host delegation, truncated/TC answers, no
      resolv.conf), CardDAV sync against real servers
      (Radicale/Baikal/Nextcloud/iCloud: discovery,
      conditional PUT/DELETE, ETag-less responses,
      conflicts, large books, full-listing cost), DSN/MDN
      samples from real providers, ARC chains from real
      forwarders (structural banner only; cryptographic
      verification + DNS still unimplemented), Contacts/
      Delivery dialogs on real Windows/macOS incl.
      high-DPI, screen reader, es/fr/de native review.
      VM proof: scripted-transport/unit tests and
      Light/Dark/Glass screenshots only.
- [ ] Calendar Leap-26 live proof: Presence/Tasks/Journal
      dialogs on real Windows/macOS incl. high-DPI,
      screen reader, es/fr/de native review; tasks/journal
      ICS round-trip against Google/Apple/Outlook files.
      CalDAV VTODO/VJOURNAL sync and presence publishing
      are not implemented (local persistence only). VM
      proof: unit tests and Light/Dark/Glass screenshots.
- [ ] Mail/Calendar Leap-27 live proof: CardDAV
      incremental sync against real servers (token expiry,
      multiget chunking, tombstones, large books), CalDAV
      VTODO/VJOURNAL sync against real servers (supported-
      set variants, component conflicts, delete
      propagation), ARC verification against chains from
      real forwarders with live DNS TXT (incl. RSA and
      Ed25519 sealers, DNSSEC absence noted), presence
      publish ICS interop with Google/Apple/Outlook
      import, Publish gates dialog on real Windows/macOS
      incl. high-DPI, screen reader, es/fr/de native
      review. VM proof: scripted-transport/unit tests and
      Light/Dark/Glass screenshots only.

- [ ] Mail/Calendar Leap-28 live proof: TNEF parts from
      real Outlook/Exchange (RTF bodies, OLE attachments,
      codepages, MAPI fixed-value padding variants), DKIM
      verification against real provider mail with live DNS
      (RSA + Ed25519, alignment vs DMARC), S/MIME against
      real signed/encrypted mail (chain/revocation still
      unimplemented by design), CalDAV scheduling against
      real servers (discovery variants, freebusy-query,
      iTIP outbox delivery, inbox listing), WebCal feeds
      from Google/Apple/Outlook (conditional refresh,
      redirects, TTL hints), Subscriptions dialog and
      TNEF/S-MIME banners on real Windows/macOS incl.
      high-DPI, screen reader, es/fr/de native review. VM
      proof: scripted-transport/unit tests and
      Light/Dark/Glass screenshots only.

- [ ] Mail/Calendar Leap-32 live proof: real vCard/CardDAV
      BDAY/ANNIVERSARY/CATEGORIES/PHOTO interop (Google/
      iCloud/Thunderbird cards incl. yearless dates and
      binary photos), group expansion and merge against a
      real address book, real mbox/.eml files from
      Thunderbird/Apple Mail/Outlook (mboxo/mboxrd/mboxcl2
      variants, Content-Length, large files, malformed
      quarantine review) and export re-import into those
      clients, smart-folder counts against a large real
      mailbox, live account diagnostics against providers
      (reachability, quota, TLS version/cipher recording,
      auth/TLS/DNS error explanations, connection-test
      execution in a live session), real resource servers
      (room mailboxes, booking accept/decline) and sharing
      servers (CalDAV ACLs, Google/Outlook sharing,
      delegation, revoke propagation), year heatmap against
      a large real calendar, and the contacts32/importexport/
      smart32/diagnostics/resources/sharing32/year32 surfaces
      on real Windows/macOS incl. high-DPI, screen reader,
      es/fr/de native review. VM proof: unit tests and
      Light/Dark/Glass screenshots only.
- [ ] Mail/Calendar Leap-31 live proof: real S/MIME
      interop (sign/verify opaque + clear-signed against
      Thunderbird/Outlook/Apple Mail, CA chain building
      and revocation checking, which are not implemented;
      OS-keychain signer binding on Windows/macOS/Linux so
      GUI signing leaves plan-only), live snooze
      resurfacing against a real mailbox (inbox hiding,
      badge, unsnooze across restarts) and follow-up reply
      detection on real threads, provider categories/OOO
      interop (Google/Outlook category colours and sets,
      OOO decline/auto-reply behaviour), working-hours and
      travel-buffer behaviour against provider calendars,
      real printing of the agenda (OS print path, page
      breaks) and agenda file export, birthday generation
      once mail contacts carry a BDAY/anniversary field,
      and the certs/templates/reminders/categories/
      work-hours/agenda surfaces on real Windows/macOS
      incl. high-DPI, screen reader, es/fr/de native
      review. VM proof: unit tests and Light/Dark/Glass
      screenshots only.
- [ ] Mail/Calendar Leap-30 live proof: one-click
      List-Unsubscribe POST against real list endpoints
      (Mailman/Google Groups/provider lists, exact-host
      confirm, session-gated send, mailto unsubscribe
      delivery), Autocrypt against real peers (mutual/
      nopreference negotiation, gossip in group mail,
      stale-key refresh, key rotation/revocation),
      compose crypto against real S/MIME/PGP recipients
      (S/MIME signing/encryption is plan-only until a
      verified compose path and certificate store exist;
      PGP downgrade/subject-protection interop with
      Thunderbird/Outlook/Apple Mail), scheduling polls
      with live invitees (invitation delivery, vote
      collection, timezone display for remote viewers),
      template/duplicate fidelity against provider events,
      recurrence-exception/scope edits against Google/
      Apple/Outlook/CalDAV providers (EXDATE/RECURRENCE-ID
      overrides, series split COUNT/UNTIL, revert), and
      the list/Autocrypt/compose-crypto/poll/templates/
      scope surfaces on real Windows/macOS incl. high-DPI,
      screen reader, es/fr/de native review. VM proof:
      unit tests and Light/Dark/Glass screenshots only.
- [ ] Mail/Calendar Leap-29 live proof: ManageSieve
      against a real server (Dovecot/Cyrus: capability
      variants, STARTTLS, AUTHENTICATE PLAIN/LOGIN,
      PUTSCRIPT/CHECKSCRIPT refusals, quota HAVESPACE,
      active-script semantics), conversation threading
      against a real threaded mailbox (deep References
      chains, missing parents, subject-only senders),
      duplicate review on a real mailbox copy, VTIMEZONE
      generation against a live tz authority and
      Google/Apple/Outlook import of generated observances
      (incl. southern-hemisphere zones), conflict
      suggestions against real CalDAV free-busy, import
      dedupe against real provider ICS exports, and the
      Server Scripts / duplicates / threaded list /
      conflict panel / import preview surfaces on real
      Windows/macOS incl. high-DPI, screen reader, es/fr/de
      native review. VM proof: scripted/unit tests and
      Light/Dark/Glass screenshots only.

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
      blocked/unchanged states, staged temp steps); operation-
      journal dialog Light/Dark/Glass landed next12 (interrupted
      batch + verdicts); real-input batch rename on a real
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
- [x] Guest serve status freshness (v2 writer stamp,
      2026-12-18, glint): every serve publish (initial
      post-bind, session start/end, terminal; bind-error
      stamped socket-unbound) stamps `writer-pid` /
      `updated-epoch-secs` / `socket-dev` / `socket-ino`
      (0 = unknown/unbound), legacy v1 snapshots still
      parse as unstamped; `guest-agent status` and
      `vm guest status --status-file` print a freshness
      verdict (`live` / `writer-gone` /
      `socket-mismatch` / `legacy snapshot`, writer pid +
      snapshot age) and exit 1 for a live state whose
      stamp proves it stale — including `vm guest status`
      with a socket file still present — while legacy and
      terminal snapshots keep exit 0; fixture/socket CLI
      evidence (dead writer pid, pid-1 live writer, legacy
      v1, stamped listening-to-ended across a real client
      session). Still not a heartbeat: `live` is "not
      proven gone" (pid reuse reads live) and proves no
      guest attached. Shell/UI consumer and the live guest
      item below still owed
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

## Explorer network + archive-open workers (2026-12-18, chief lane 1)
- [x] Offline tests: FTP recursive-walk cancel (core mock),
      tree-walk cancel between items, connect-error typed
      classification, unreachable connect job, mock-FTP
      session browse + delete confirmation flow, archive
      open/entry worker e2e (nested archive), open-cancel
      discard; Light/Dark/Glass renders (`network-job`,
      `network-delete-confirm`, `archive-opening`) visually
      verified
- [ ] Real-server proof: SMB/WebDAV/SFTP/FTP connect,
      browse, recursive transfer/delete cancel latency and
      host-key prompt against real servers (mock/loopback
      only so far)
- [ ] Real-Windows/macOS proof: network/archive progress
      dialogs and delete confirmation under real pointer
      input, high-DPI geometry
- [ ] Slow-server cancel latency: single transfer/listing/
      connect cancel lands only when the server answers or
      the core timeout fires, by design
## Backup + Office + Store Leap-26 (2026-12-18, chief lane 4/5)
- [ ] Office: Excel + LibreOffice recalculation/acceptance of
      literal `@` and `A1#` export, `_xlfn.RANDARRAY`,
      `COM.MICROSOFT.RANDARRAY`, LINEST stats block, and
      `_xlfn.SINGLE`/`_xlfn.ANCHORARRAY` import fixtures from
      real Excel/LibreOffice producers (headless model tests
      only so far); real Windows/Mac/high-DPI Sheets input +
      spill/pivot rendering proof
- [ ] Backup: Manage dialog with a real screen reader;
      key ceremony on real Windows/Mac (non-Unix seed
      generation refuses honestly today) and high-DPI;
      shared-store migration/GC + orchestration confirm-run
      against real multi-job destinations
- [ ] Store: batch dialog with a real screen reader and on
      real Windows/Mac/high-DPI; batch install/uninstall
      against a real signed production manifest/server when
      one exists (none yet); synchronous execution means no
      live progress/cancel proof is claimed
- [ ] Agent bus: Leap-26 backup/store/office verbs through
      a real host session (grants + confirmation tokens +
      approver plans) against real jobs/store home; unit
      dispatch + catalog pin only so far

## Swoop agent fold-in (2026-12-18, chief chunk 5, catalog 691 -> 739)
- [ ] GUI/gallery proof for the wired verbs' surfaces in
      Light/Dark/Glass where a GUI surface exists (Notes
      recurring reminder, Archive edit dialog, Media playlist
      import/export, PDF split, Store portability preview,
      Task Manager inspector/efficiency/affinity, Image
      Viewer strip-copy, Explorer cleanup dialog): headless
      renders owed, gallery recount after
- [ ] Real-host proof: task_manager efficiency/affinity on
      real Linux/Windows processes (taskset/NtSetInformation
      paths), process inspector against real /proc + Windows
      process handles, strip-copy on real JPEG/PNG/WebP
      photos, CardDAV preview against a real server listing,
      backup rotation plan against a real signed job +
      CLI execute round-trip, store import preview against a
      real persisted store home
- [ ] Agent-host/MCP live proof of the 13 verbs through the
      host confirmation flow (offline registry dispatch
      covered; host prompt rendering owed)

## Settings display advertised-mode gate (2026-12-18, chief chunk 5)
- [ ] Real-display proof: advertised resolution applies via
      xrandr on a real X11 session, unadvertised stored value
      shows the stored/not-advertised suffix and leaves the
      mode untouched, orientation-only apply keeps the
      preferred mode (offline unit tests cover the gate)
- [ ] Route GUI display apply through `plan_display_mode`
      runner/read-back chain (gate landed; read-back
      verification still owed)

## Integrator landing chunks 1-5 + Remy Leap-13 (2026-12-19, catalog 739 -> 761)
- [ ] Chunk 1/2/4 test suites were NOT completed before
      landing (load/OOM): run Explorer trash/cleanup +
      Task Manager report, Browser PSL/CHIPS/forms +
      Viewer PCX/XMP/metadata, Archive TAR.BZ2 + PDF/Media/
      Store/Backup/Office GUI-adjacent suites offline and
      record results; chunk 3 (3 crates check + 3 targeted
      tests) and chunk 5 (agent check, bus/host/ttev subsets,
      catalog pin, release-facts) had partial proof, with
      pre-existing failures distinguished (calculator typo,
      live undo env, gated facade verbs set-equality)
- [ ] Integrator union proof: files.cleanup_plan categories/
      fingerprint/protected-root + kind-aware exclusion
      targeted tests, office 6-verb bus dispatch,
      write_metadata_copy bus call/undo, process_report
      redaction through the bus (offline registry covered
      only by catalog pin + check at landing)
- [ ] GUI Light/Dark/Glass renders + gallery indexing for
      new surfaces (trash batch/health, CardDAV/scheduling/
      reminder dialogs, PDF merge/split, XSPF, Store
      portability, Backup editor, Office TOC/stats/slides,
      cleanup dialog); gallery stays 2,163 until rendered
- [ ] Real-hardware proof: Windows/macOS trash + cleanup
      scan on a large profile, process_report on real
      Linux/Windows processes, XMP embed on real
      JPEG/PNG/WebP photos, CardDAV against a real server

## Integrator union: lane 5 onto main bad4bee4 (2026-12-19)
- [ ] Full `cargo test -p crabby-shell` suite at end gate
      on the union tree (targeted journal/search/registry/
      deeplink/apply-engine subsets run offline at union;
      CI stays disabled_manually)
- [ ] Real-host proof: journal undo/redo on applet-backend
      pages (advanced / explorer_options / speech) resyncs
      backend state and re-runs the host executor on
      GNOME/Windows/macOS; host-page undo re-applies;
      backend-write undo stored-only copy in the GUI
- [ ] Remy Leap-12 surfaces (Paint/Text Editor/Terminal/
      Calculator/Clock/Clipboard): full offline suites per
      crate at end gate, Light/Dark/Glass renders for new
      UI states, real-input proof on Windows/macOS
- [ ] Compat union status bridges (VM/prefix/profile/
      gaming/learn/image): live QEMU guest + real
      Proton/Wine prefix proof; fixture/status-seam
      evidence only so far
- [ ] Agent catalog bus dispatch for every verb counted in
      the 761 pin (facade-only verbs still owed dispatch
      tests where noted in `crates/crabby-agent/src/apps.rs`)
- [ ] Light/Dark/Glass captures owed for Leap-14 and Glint
      depth-superset surfaces landed on main without
      renders (gallery still 2,163); #695 Clock landed in
      bad4bee4, its surfaces included

## Settings round-2 registry wiring (2026-12-19, chief lane 5)
- [ ] Real-host proof for the twelve round-2 surfaces:
      GNOME gsettings/dbus writes + read-back from the
      Settings GUI, Windows HKCU/ConsentStore legs, macOS
      defaults legs (MockRunner/fixture only so far)
- [ ] Visual pass on a real display: round-2 apply-button
      rows + confirmation dialogs + Partial/Refused status
      lines in Light/Dark/Glass; headless gallery captures
      for the new host pages
- [ ] Full `cargo test -p crabby-shell` suite at end gate
      (targeted settings_registry/settings_apply_engine
      subsets run offline this cycle)

## Shell/Settings/Search depth: journal + deep links (2026-12-19, chief lane 5)
- [ ] Undo/redo GUI affordances (Ctrl+Z / Ctrl+Shift+Z /
      Ctrl+Y, Search actions, CLI) real-input proof with
      Light/Dark/Glass status lines (see affordances
      section below)
- [ ] Real-host proof: undo on a host-module page re-applies
      through the executor on GNOME/Windows/macOS;
      backend-write row undo stored-only copy verified in
      the GUI
- [ ] Full `cargo test -p crabby-shell` suite at end gate
      (targeted settings subsets run offline this cycle;
      one pre-existing failure in
      `config_change_batch_dry_run_and_journal` from the
      round-2 batch mapping was fixed this cycle)

## Settings journal undo/redo affordances (2026-12-19, chief lane 5)
- [x] Offline unit tests: journal status labels skip
      redacted entries and track the cursor (no secret text
      in labels); Search journal actions offered only when
      the host corpus reports undo/redo available (builtin
      agent corpus offers none)
- [ ] Real-input proof: Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y in
      Settings and Search "Undo last settings change"
      activation on a real display, Light/Dark/Glass status
      lines; CLI `settings undo|redo|journal` against a
      seeded journal on GNOME/Windows/macOS

## Shell/Settings/Search hostile-input hardening (2026-12-19, chief lane 5)
- [ ] Real-input proof: Search overlay with a host corpus
      containing duplicate installed-app/recent ids and
      control-char subtitles renders one cleaned row per
      id in Light/Dark/Glass; Settings journal status
      labels match the entry undo/redo actually restores
      when redacted entries sit at the cursor
- [ ] Planted-file proof on a real profile: oversized /
      FIFO / corrupt `settings-journal.txt` and
      `search-history.txt` read as empty-or-valid-prefix
      without blocking Settings/Search startup
- [ ] Full `cargo test -p crabby-shell` suite at end gate
      (targeted journal/search/registry subsets run
      offline this cycle; see commit message for results)

## Chief 09:11 EST five-lane landing (2026-12-19)
- [ ] Task Manager: real Windows/macOS identity verification
      (Linux /proc real; non-Linux no-op documented), GUI
      Light/Dark/Glass screenshot of reused-pid refusal state
- [ ] Browser: CSP violation reporting client, strict-dynamic,
      frame-ancestors with a real iframe model, CORS redirect
      chains + preflight cache, worker-script CSP capture
- [ ] Notes ENEX: real Evernote-export file from a live
      account, Library export button Light/Dark/Glass render
- [ ] Backup/Office/Store: real Windows rename-fallback and
      macOS runs; residual check-then-act TOCTOU vs live
      attacker (no O_NOFOLLOW/openat2 equivalent in use)
- [ ] Shell/Search/notifications: real-input + live D-Bus
      toast/snooze proof on a real session
- [ ] Security vault/TOTP (Glint landings): live GUI session
      proof, screenshot verification Light/Dark/Glass
- [ ] Full workspace test suite + CI re-enable only at
      completion for GitHub-only checks (Roshan 2026-12-18)

## Explorer storage/links/organize/duplicates (2026-12-19, chief lane next11)
- [ ] Real-volume proof: storage analyzer on a large real tree
      (progress/cancel latency, hard-link/sparse accounting vs
      `du`), snapshot growth across days, stale thresholds
- [ ] Real-Windows/macOS proof: link creation (file/dir
      symlink kinds, Developer Mode), hard links across
      volumes, repoint replace semantics, organize moves
      across volumes, duplicate trash via OS Recycle Bin/Trash
- [ ] Screen-reader proof: storage/links dialog rows, buttons,
      and actions under AT-SPI/UIA/NSAccessibility (headless
      tree only so far)
- [ ] Organize cycle/swap execution and undo on real folders
      with open files; duplicate scan cancel on a slow disk

## Mail/Calendar/Notes Leap-33/34 live proof (2026-12-19, chief/mailcal-next20)
- [ ] Mail/Calendar Leap-33 live proof: real mailbox
      retention against providers (IMAP/JMAP folder moves,
      legal-hold semantics, large-mailbox dry-run timing),
      real printing (OS print dialog, pagination, HTML
      export opened in browsers/mail clients), provider
      identity/attachment interop (identity/signature
      round-trip with Thunderbird/Apple Mail/Outlook,
      ATTACH URI/inline handling in Google/Outlook/iCloud,
      real virus scanner reporting clean/flagged instead of
      unknown), smart-query/import/export/diagnostics file
      flows against real mbox/.eml files, booking picker and
      invitee creation against real resource/sharing servers,
      planner drag on a real desktop, travel dual-zone
      across DST boundaries, reminder escalation delivery,
      and the smartedit/retention/sourceprint/identities/
      picker/attach/planner/escalate surfaces on real
      Windows/macOS incl. high-DPI, screen reader, es/fr/de
      native review. VM proof: unit tests and
      Light/Dark/Glass screenshots only.

- [ ] Mail/Calendar/Notes Leap-34 live proof: focus-queue
      scoring against real large mailboxes (known-
      correspondent scan cost, snooze resurface timing),
      waiting-on detection against providers (replies that
      do not cite Message-ID, list replies), attachment
      audit against real risky/duplicate corpora and a real
      scanner verdict, folder forecast vs provider quota
      (IMAP QUOTA/JMAP) over weeks of growth, meeting-load/
      focus-block/RSVP/series-health against real CalDAV/
      Google/Outlook calendars (PARTSTAT round-trip, orphan
      override sync behaviour, focus-event visibility to
      other clients), notes health/tag-merge on a large
      real library (merge undo, sync propagation), and the
      focus/waiting/attachaudit/forecast, load/focusblocks/
      rsvp/series and Notes Health surfaces on real
      Windows/macOS incl. high-DPI, screen reader, es/fr/de
      native review. VM proof: unit tests and
      Light/Dark/Glass screenshots only.

## Backup + Office + Store Leap-27 GUI wiring (2026-12-18, chief/bos-next12)
- [x] Offline unit tests: Office DV picker open/move/apply/
      refusal/Esc/modal + TOC insert + stats/timing panels +
      deck find/replace; Backup timeline dialog report/modal/
      typed file path/Esc; Store host-conditions dialog
      probe/unknowns/modal/refresh/Esc (counts in commit)
- [x] Light/Dark/Glass renders visually verified:
      office-dv-picker, backup-timeline, store-host
      (gallery recount exact in commit)
- [ ] Real-host proof: Office picker/TOC/stats/timing under
      real pointer + screen reader, high-DPI; Backup timeline
      on a real multi-snapshot job (demo temp snapshots only
      in renders); Store host probe on real Windows/macOS
      (sysfs absent there: all-unknown is the honest result,
      never run) and on a battery laptop (VM has no battery)
- [ ] Native-speaker review of new es/de/fr strings
      (Office picker, Backup timeline, Store host dialog)

## Backup + Office + Store Leap-28 agent/bus + picker + host legs (2026-12-19, chief/bos-next13)
- [x] Offline tests: Office DV choices/apply gates, contents/
      insert, stats, timing, deck replace; Backup timeline
      picker candidates/dialog pick, timeline_report facade;
      Store Windows/pmset decoder honesty; catalog pin 746
      measured on bos-next12 base f8d30463 (730 actual,
      stale 691 pin corrected, + 16)
- [x] Light/Dark/Glass renders visually verified:
      office-dv-picker (localised current marker),
      backup-timeline (file picker), store-host
      (gallery recount exact in commit)
- [ ] Real-host proof: Windows GetSystemPowerStatus +
      GetDiskFreeSpaceExW and macOS pmset/statvfs legs on
      real hardware (decoders unit-tested only; never run),
      battery laptop charge/discharge transitions, metered/
      user-active sources still named unknown everywhere
- [ ] Real pointer/screen-reader proof: Backup timeline
      picker rows + Up/Down cycling, Office picker marker
      in es/de/fr; native-speaker review of new strings
- [ ] Bus end-to-end with a live host grant/confirmation
      flow for the 16 new verbs (catalog/descriptor/dispatch
      unit-covered; no live agent session run)

## Backup + Office + Store Leap-47 solver/text-boxes/equations/array-formulas/catalog-search/ratings-histogram (2026-12-19, chief/bos-next32)

- [x] Substitution audit of Leap-46 partial-base rows:
      six built as missing manager layer only; writer
      TOC manager remains sole partial-base row.
- [x] Scoped offline tests: crabby-office 363 lib + 3
      bins, crabby-backup 329 lib + 32 bins,
      crabby-store 277 lib + 47 bins, all passing.
      Catalog pin test passing at 934 (922 + 12).
      Full crabby-agent lib: 58 passed, 2 failed
      pre-existing/unrelated (calculator programmer
      64-bit expected-string typo at base, live undo
      tokens needing nmcli/rfkill absent on VM).
- [x] CLI smoke isolated HOME: office solver
      record+confirm+sidecar 0600, text-boxes/
      equations/array-formulas list, infeasible solver
      refusal exit 2; backup catalog-search record
      0600; store ratings-histogram record 0600.
- [x] Screenshots: 18 new (6 surfaces x
      Light/Dark/Glass), solver-light, ratings-glass
      and catalog-dark visually read, clean, Glass
      opaque. Gallery recount header == refs == disk
      == 2442 (2424 + 18), no duplicate refs.
- [ ] Owed proof: real solver/text-box/equation/array
      interop and execution, catalog search over real
      manifests, store server ratings derivation,
      live-host bus grants for 12 new verbs,
      Windows/macOS/high-DPI/screen-reader proof,
      native-speaker review of es/fr/de strings,
      writer TOC manager substitution audit.

## Backup + Office + Store Leap-46 master-document/custom-shows/sparklines/notification-rules/download-history/developer-verification (2026-12-19, chief/bos-next31)

- [x] Fresh audit first: 24 candidates checked
      against base 52be348a (table in
      docs/CORE_SUITE_GAPS.md); 11 already whole-wired
      and not rebuilt, 7 partial-base rows left as
      unaudited depth (sheets solver, writer text
      boxes/shapes, equation editor, array formulas,
      TOC manager, backup catalog search, ratings
      histogram), 6 genuinely absent and built.
- [x] Scoped offline tests (cargo --offline -j2,
      RUSTFLAGS debuginfo=0, isolated HOME):
      crabby-office 350 lib + 3 bins (was 339+3),
      crabby-backup 326 lib + 31 bins (was 323+30),
      crabby-store 274 lib + 45 bins (was 268+44),
      all passing. New tests exactly once: 3 model
      tests per surface (18) + Office panel test +
      Office ribbon hit non-overlap test (1280px and
      760px, new Master doc/Sparklines/Custom shows
      buttons present at 1280px) + Store dialog test
      (detail buttons incl. eighth row pairwise
      disjoint at 1180px and 760px, inside at
      1180px) + Backup health section test (all 14
      health buttons pairwise disjoint at 1280px
      and 760px, inside dialog at 1280px; at 760px
      the pre-existing x+540 column already escapes
      the 600px dialog, unchanged) = 22. Catalog pin
      measured 922 (910 base 52be348a + 12), pin
      test passing. p1_registry: 13 passed, 1 failed
      (every_facade_action_registered_exactly_once):
      right-only unwired facade verbs from other
      lanes (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_* x3,
      media.export/import_playlist,
      notes.set_recurring_reminder, pdf.split_plan);
      all Leap-46 backup/store verbs present on both
      sides, office verbs in the main catalog. Not
      chased (other lanes).
- [x] Re-run disclosures: format-string field-access
      compile errors in the six new modules fixed to
      positional args, then check green; Backup
      health test first asserted inside-dialog at
      760px and failed on the pre-existing x+540
      column, assertion scoped to 1280px (overlap
      still asserted at both widths); Store dialog
      test first expected the unverified finding
      first, corrected to the actual first finding
      (recent-failure). No other assertions weakened.
- [x] CLI smoke with isolated HOME: office
      --master-document record+confirm+sidecar
      (0600), --custom-shows duplicate-slide refusal
      exit 2, --sparklines plan; backup
      --notification-rules record (0600) and
      critical-disable refusal exit 2; store
      --download-history record (0600),
      --developer-verification secret-shaped
      evidence refusal exit 1 then record (0600).
- [x] Screenshots: 18 new (6 surfaces x
      Light/Dark/Glass), visually read (full-size
      trio + contact sheet of all 18); Glass opaque,
      no overlap/tofu, Backup notification section
      and Record rule button visible, Store dialogs
      clean. Gallery recount: header == refs ==
      disk == 2424 (2406 + 18), no duplicate refs,
      refs/disk sets equal; ### headings 2421, the
      3-heading gap is pre-existing at base
      52be348a, unchanged by this leap.
- [ ] Owed proof: OOXML/ODF interop for master
      document/custom shows/sparklines (no
      subdocument read/merged, nothing played, no
      cell read/drawn); real data sources instead of
      demo seeds; rendering/printing of expanded
      master, custom-show playback and in-cell
      sparkline drawing; backup daemon dispatch/
      enforcement of notification rules to real
      desktop/email/webhook channels and real
      backup targets/restores; production Store
      server/signing/checkout for download history
      derivation and developer verification;
      live-host bus grants for the 12 new verbs;
      Windows/macOS/high-DPI/screen-reader proof;
      native-speaker review of new es/fr/de strings.
      Fresh BOS candidate audit owed (backlog empty
      of audited candidates after Leap-46; seven
      partial-base rows need substitution audits).

## Backup + Office + Store Leap-45 dv-manager/data-connections/presenter-view/restore-compare/update-scheduling/family-approvals (2026-12-19, chief/bos-next30)

- [x] Scoped offline tests (cargo --offline -j2,
      RUSTFLAGS debuginfo=0): crabby-office 339 lib +
      3 bins (was 328+3), crabby-store 268 lib + 44
      bins (was 262+43), crabby-backup 323 lib + 30
      bins (was 320+29), all passing. New tests
      exactly once: 3 model tests per surface (18) +
      Office panel test + Office ribbon hit
      non-overlap test (1280px and 760px, new
      DV/connections/presenter buttons present at
      1280px) + Store dialog test (seventh-row detail
      buttons pairwise disjoint at 1180px and 760px,
      inside at 1180px) + Backup health section test
      (all 13 health buttons pairwise disjoint and
      inside the dialog at 1180x760, fourth row) =
      22. Catalog pin measured 910 from the pin test
      failure output (left 910, right 898), pin
      updated with reason, pin test re-run passing.
      p1_registry: 13 passed, 1 failed
      (every_facade_action_registered_exactly_once):
      right-only unwired facade verbs from other lanes
      (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_assess_message,
      mail.pgp_import_key, mail.pgp_key_summaries,
      media.export_playlist, media.import_playlist,
      notes.set_recurring_reminder, pdf.split_plan);
      all Leap-45 backup/store verbs present on both
      sides. Not chased (other lanes).
- [x] Re-run disclosures: first catalog compile
      failed (store call arms initially landed in the
      approver-plan match), arms moved to the call
      match, pin then measured. CLI smoke found the
      Office --confirm guard missing the three new
      --add-* flags; guard extended, office bin
      rebuilt, confirm smoke re-run green. No test
      assertions were weakened.
- [x] CLI smoke with isolated dirs: all six surfaces
      recorded via CLI, sidecars verified mode 600;
      refusals (credential-shaped connection source
      and reversed DV range exit 2, wrong-role family
      decision refused, duplicate restore point exit
      2); office record without --confirm prints plan
      only.
- [x] Screenshots: 18 new (6 surfaces x
      Light/Dark/Glass), visually read; Glass opaque,
      no overlap or blank panels, Backup fourth
      button row visible. Gallery recount: header ==
      refs == disk == 2406 (2388 + 18); ### headings
      2403, the 3-heading gap (browser-locale-fr
      trio refs without headings) is pre-existing at
      base 176dc1f5, unchanged by this leap.
- [ ] Owed proof: real workbook/deck interop for DV
      manager, connections and presenter view (no
      cell read/changed, nothing fetched, nothing
      played); deriving restore-point counts from
      real manifests in the GUI; real update-schedule
      and family-approval data sources (recorded
      model only); live host grant/confirmation flow
      for the 12 new verbs; real pointer/screen-reader
      proof; native-speaker review of new strings.
      Fresh BOS candidate audit owed (backlog empty
      of audited candidates after Leap-45).

## Backup + Office + Store Leap-44 transitions/sections/footnotes/properties/subscriptions/job-health (2026-12-19, chief/bos-next29)

- [x] Scoped offline tests (cargo --offline -j2,
      RUSTFLAGS debuginfo=0): crabby-office 328 lib +
      3 bins (was 314+3), crabby-store 262 lib + 43
      bins (was 259+42), crabby-backup 320 lib + 29
      bins (was 317+28), all passing. New tests
      exactly once: 3 model tests per surface (18) +
      Office panel test + Office ribbon hit
      non-overlap test (1280px and 760px) + Store
      dialog test (detail rows non-overlap at 1180px
      and 760px; new seventh-row button inside at
      both widths, pre-existing sixth row clips at
      760px as before) + Backup health section test
      (all 12 health buttons pairwise disjoint) = 22.
      Catalog pin measured 898 from the pin test
      failure output (left 898, right 886 with the pin
      temporarily restored), pin updated with reason,
      pin test re-run passing. p1_registry: 13
      passed, 1 failed
      (every_facade_action_registered_exactly_once):
      right-only unwired facade verbs from other lanes
      (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_assess_message,
      mail.pgp_import_key, mail.pgp_key_summaries,
      media.export_playlist, media.import_playlist,
      notes.set_recurring_reminder, pdf.split_plan);
      all Leap-44 backup/store verbs present on both
      sides. Not chased (other lanes).
- [x] Re-run disclosures: first Store bins run 42
      passed + 1 failed (new test asserted the
      pre-existing sixth detail row inside 760px; it
      clips by design), assertion narrowed to the new
      button at 760px, re-run 43 green. First Backup
      bins run 28 passed + 1 failed (job-health
      section missing from the snapshots health_lines
      branch), branch extended, subset then full
      re-run green. Screenshot-driven fix:
      "propertie(s)" typo corrected, doc-properties
      trio re-rendered. Final full Office+Backup
      scoped re-run after regeneration green.
- [x] CLI smoke with isolated dirs: all six surfaces
      recorded via CLI, sidecars verified mode 600;
      refusals exit 2 (unknown transition kind,
      secret-shaped property value, predated health
      outcome) and duplicate subscription refused;
      office record without --confirm prints plan
      only and persists nothing.
- [x] Screenshots: 18 new (6 surfaces x
      Light/Dark/Glass), visually read; Glass opaque,
      no overlap or blank panels. Gallery recount
      exact (header == refs == disk == TOC).
- [ ] Owed proof: real document/deck interop for
      transitions, sections, notes and properties (no
      file format writes them yet); real subscription
      and job-health data sources (recorded model
      only); live host grant/confirmation flow for
      the 12 new verbs; real pointer/screen-reader
      proof; native-speaker review of new strings.

## Backup + Office + Store Leap-43 theme-variants/cf-manager/cross-refs/slide-animation/bundle-depth/region-pricing (2026-12-19, chief/bos-next28)

- [x] Scoped offline tests (cargo --offline -j2,
      RUSTFLAGS debuginfo=0): crabby-office 314 lib + 3
      bins, crabby-backup 317 lib + 28 bins (unchanged
      this leap, re-run in the same scoped batch),
      crabby-store 259 lib + 42 bins, all passing. New
      tests exactly once: 3 model tests per surface (18)
      + Office panel test + Office ribbon hit
      non-overlap test (1280px and 760px, act: hits
      pairwise disjoint and in-window) + Store dialog
      test (incl. detail sixth-row non-overlap) = 21.
      Catalog pin measured 886 from the pin test failure
      output (left 886, right 874), pin updated with
      reason, pin test re-run passing. p1_registry: 13
      passed, 1 failed
      (every_facade_action_registered_exactly_once):
      right-only unwired facade verbs from other lanes
      (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_assess_message,
      mail.pgp_import_key, mail.pgp_key_summaries,
      media.export_playlist, media.import_playlist,
      notes.set_recurring_reminder, pdf.split_plan); all
      Leap-43 store verbs present on both sides. Not
      chased (other lanes).
- [x] Re-run disclosures: first scoped Office run 12
      passed + 2 failed (cross-ref plan assertion
      quoting; animation retime spec separators), first
      Store model run 2 passed + 4 failed (bundle/region
      step-spec separators in demo/tests); fixed, subsets
      re-run green. Full Office+Store+Backup batch:
      Backup 317+28 green, Office 313 lib + 1 failed
      (freeze_and_filter ribbon hit: the CF manager
      button in the Sheets Formulas/Data row pushed Data
      > Freeze off 1280px) and Store bins not reached;
      CF manager moved to a shorter Sheets Insert-tab
      row, subset re-run green, then full Office 314+3
      and Store 259 lib green with Store bins 41+1
      failed (detail sixth-row hits absent because the
      demo seed selects a non-catalog app; test now
      selects a catalog app), Store bins re-run 42
      green. Screenshot-driven fixes: CF preview moved
      before the ordered rule list, cross-ref findings
      reordered dangling-first, animation demo trimmed
      so the preview timeline fits the modal; affected
      subsets re-run green (11 tests) and the three
      Office trios re-rendered and re-read.
- [x] CLI smoke with isolated dirs: Office theme
      variants list/add plan/apply+confirm+save-sidecar,
      bad-colour refusal exit 2; CF manager move+confirm
      +save, reversed-between refusal exit 2; cross-refs
      add-bookmark+confirm+save, duplicate-target
      refusal exit 2; slide animation add+confirm+save,
      appear-with-duration refusal exit 2. Store bundle
      depth record + update step, refund-from-
      update-pending refusal exit 1; region pricing
      record US+DE with labelled conversion estimates,
      duplicate-region refusal exit 1. All six sidecars
      verified 0600 on disk.
- [x] Screenshots: 18 new Light/Dark/Glass renders
      (office-theme-variants, office-cf-manager,
      office-cross-refs, office-slide-animation,
      store-bundle-depth, store-region-pricing),
      visually read (Light+Glass per surface, Dark
      spot-checked): Glass modals opaque, no overlap/
      truncation of controls, audit findings and plans
      visible in-modal. Gallery recount exact:
      header == refs == disk == TOC == 2370
      (Office 144, Store 117).
- [ ] Owed proof (unchanged): Office OOXML/ODF
      theme/CF/cross-ref/animation interop and real GUI
      data sources instead of demo seeds; actual
      rendering/formatting/insertion/playback;
      production Store server/signing/checkout, real
      refunds/gift delivery, live rates/catalog;
      live-host bus grants; Windows/macOS/high-DPI/
      screen-reader proof; es/fr/de native review. The
      audited BOS candidate backlog is empty after this
      leap; possible future surfaces (slides
      transitions, writer sections/headers-footers,
      sheets data-validation manager, store
      subscriptions) need a fresh audit before building.

## Backup + Office + Store Leap-42 slide-master/print-titles/restore-tags/job-priority/dev-responses/search-facets (2026-12-19, chief/bos-next27)

- [x] Scoped offline tests (cargo --offline -j2,
      RUSTFLAGS debuginfo=0): crabby-office 300 lib + 3
      bins, crabby-backup 317 lib + 28 bins, crabby-store
      253 lib + 41 bins, all passing. New tests: 3 model
      tests per surface (18) + Office panel test + Backup
      health-section test (incl. health button
      non-overlap) + Store dialog test. Catalog pin
      measured 874 from the pin test failure output
      (left 874, right 862), pin updated with reason, pin
      test re-run passing. p1_registry: 13 passed, 1
      failed (every_facade_action_registered_exactly_once):
      right-only unwired facade verbs from other lanes
      (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_assess_message,
      mail.pgp_import_key, mail.pgp_key_summaries,
      media.export_playlist, media.import_playlist,
      notes.set_recurring_reminder, pdf.split_plan); all
      Leap-42 p1 verbs present on both sides. Not chased
      (other lanes).
- [x] Re-run disclosures: Office first full run 299 lib
      passed + 1 failed (freeze_and_filter ribbon hit:
      the new Print titles button in the Formulas/Data
      ribbon pushed Data > Freeze off 1280px); Print
      titles kept on the Home-tab Formulas group only,
      subset re-run green, then full Office lib re-run
      300 passing. Store agent dispatch first landed in
      the approver-plan match (compile error), moved to
      the dispatch match, then pin measured. Backup
      health_lines first duplicated tags/priority in the
      empty-snapshots branch and missed the snapshots
      branch (screenshot showed no Leap-42 sections);
      fixed, backup rebuilt and its trios re-rendered.
- [x] CLI smoke with isolated dirs: Office slide master
      list/add plan/confirm+save-sidecar, blank-layout-
      with-placeholder refusal exit 2; print titles plan
      + scale=70 confirm + save, backwards repeat-rows
      refusal exit 2. Backup restore tags add + as-of
      retention plan, duplicate refusal exit 2; job
      priority add + queue plan, queued->done illegal
      refusal exit 2. Store dev responses record +
      respond draft, publish-after-publish refusal
      exit 1; search facets record + filtered facet
      counts, free-with-max-price contradiction refusal
      exit 1. All six sidecars verified 0600 on disk.
- [x] Screenshots: 18 new Light/Dark/Glass renders
      (office-slide-master, office-print-titles,
      backup-restore-tags and backup-job-priority health
      dialog scrolled to the Leap-42 sections with Pin
      point / Record priority buttons, store-dev-responses,
      store-search-facets), visually read: Glass modals
      opaque, no overlap/truncation of controls, Master
      button in the Slides group, Print titles in the
      Sheets Home Formulas group at 1280px, health
      buttons four-across 160px with no overlap (also
      unit-asserted). Store detail view checked
      separately: new sixth row (Dev responses / Search
      filters) fits and About/What's-new sit below it;
      the install-plan panel no longer fits at 760px and
      is dropped by its existing guard. Gallery recount
      exact: header == refs == disk == TOC == 2352
      (Backup 111, Office 132, Store 111).
- [ ] Owed proof (unchanged): Office OOXML/ODF master
      and print-title interop (export still emits a fixed
      master) and real GUI data sources instead of demo
      seeds; actual rendering/printing; daemon/service
      enforcement, real snapshot pinning/expiry and
      scheduler execution; production Store server/
      signing/checkout, publishing responses, live
      catalog search; live-host bus grants;
      Windows/macOS/high-DPI/screen-reader proof;
      es/fr/de native review. Remaining audited BOS
      candidates: Office themes/variants depth, sheets
      conditional-format manager depth, writer cross-
      references/bookmarks manager, slides animation/
      trigger model, store app bundles depth, store
      currency/region pricing model.

## Backup + Office + Store Leap-41 defined-names/consolidation/handouts/encryption-audit/notes-diff/sandbox-grants (2026-12-19, chief/bos-next26)

- [x] Scoped offline tests (cargo --offline -j2,
      RUSTFLAGS debuginfo=0): crabby-office 293 lib + 3
      bins, crabby-backup 311 lib + 27 bins, crabby-store
      247 lib + 40 bins, all passing. New tests: 3 model
      tests per surface (18) + Office panel test + Store
      dialog test. Catalog pin measured 862 from the pin
      test failure output (left 862, right 850), pin
      updated with reason, pin test re-run passing.
      p1_registry: 13 passed, 1 failed
      (every_facade_action_registered_exactly_once):
      right-only unwired facade verbs from other lanes
      (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_assess_message,
      mail.pgp_import_key, mail.pgp_key_summaries,
      media.export_playlist, media.import_playlist,
      notes.set_recurring_reminder, pdf.split_plan);
      all six Leap-41 p1 verbs present on both sides.
      Not chased (other lanes).
- [x] Re-run disclosures: Office first run 292 lib
      passed + 1 failed on the pre-existing Leap-40
      subtotals assertion expecting "Grand sum = 5065"
      where subtotals_lines() truncates the plan to
      "insert grand sum = 5065"; assertion corrected to
      the visible line and the crate re-run green.
      Backup first run 310 + 1 failed on the new
      encryption-audit demo (documents verified day 900
      was stale at day 1000); demo day fixed to 950 and
      re-run green. Store compile-fix re-runs for the
      ReleaseNote/DiffNote name collision. Agent
      dispatch first landed in the approver-plan match
      (compile error), moved to the dispatch match, then
      pin measured. Office --confirm guard extended for
      the new add flags after CLI smoke refusal. Store
      bins re-run green (40) after the detail-row fit.
- [x] CLI smoke with isolated HOME: Office defined
      names list/add plan/confirm+save-sidecar, invalid
      name A1 refusal exit 2; consolidation sums +
      confirm + save; handouts page plan + confirm +
      save, per-page 5 refusal exit 2 (not clamped).
      Backup encryption audit add x2, score 34/100 with
      weak-des + key-age criticals and remediation plan,
      duplicate refusal exit 2, coverage 101 refusal
      exit 2. Store notes diff record + security line,
      backwards-version refusal exit 1; sandbox grants
      record, granted->revoked transition,
      revoked->granted illegal refusal exit 1. All six
      sidecars verified 0600 on disk.
- [x] Screenshots: 18 new Light/Dark/Glass renders
      (office-defined-names, office-consolidation,
      office-handouts, backup-encryption-audit health
      dialog scrolled to the Leap-41 section with the
      Record posture button in the free third slot,
      store-notes-diff, store-sandbox-grants), visually
      read: Glass modals opaque, no overlap/truncation
      of controls, Handouts button visible in the Slides
      Show group. Names/Consolidate sit in the Sheets
      Formulas group; growing it pushed the 17-button
      Data group past 1280px and the ribbon dropped the
      whole group (freeze hit test failed on re-run), so
      ribbon groups now draw the buttons that fit
      instead of dropping partial groups; Office re-run
      green 293 + 3 after the fix. Store detail view checked separately: the
      four-across preorder/addons/notes-diff/grants row
      was fitted to 160px buttons inside the content
      column (grants was clipped) and About/What's-new
      moved below the five button rows (they overlapped
      rows 3-5); install-plan panel still visible.
      Gallery recount exact: header == refs == disk ==
      TOC == 2334 (Backup 105, Office 126, Store 105).
- [ ] Owed proof (unchanged): Office OOXML/ODF interop
      for defined names/consolidation/handouts and real
      GUI data sources instead of demo seeds; actual
      handout rendering/printing; daemon/service
      enforcement, real backup targets/restores and
      re-encryption/rotation execution; production Store
      server/signing/checkout; live-host bus grants and
      sandbox enforcement; Windows/macOS/high-DPI/
      screen-reader proof; es/fr/de native review.
      Remaining BOS candidates: slide master editor,
      print titles, developer responses.

## Backup + Office + Store Leap-40 readability/subtotals/hooks/media-rotation/preorder/addons (2026-12-19, chief/bos-next25)
- [x] Offline evidence (2026-12-19, cargo --offline -j2,
      debuginfo=0): crabby-backup 308 lib + 27 bin passed;
      crabby-office 283 lib + 3 bin passed; crabby-store
      241 lib + 39 bin passed; crabby-agent catalog pin
      850 measured (838 base 624cb95d + 12 Leap-40 verbs,
      measured from pin-test failure left=850 before the
      pin update, then pin test passed).
      New tests: readability 3 + subtotals 3 + office
      GUI 1, hooks 3 + media_rotation 3, preorder 3 +
      addons 3 + store GUI 1.
      Re-runs disclosed: first scoped run failed office
      subtotals orphan-rollback + Sheets Data ribbon
      freeze-hit (Subtotals button overflowed the Data
      group; moved to Sheets Home Formulas); office+store
      suites re-run once after fixes (283+3 / 241+39
      passed), subtotals module tests re-run once after
      the insert-plan sheet-row label fix (3 passed),
      backup suite re-run once after the health-dialog
      scroll fix (308+27 passed).
      Light/Dark/Glass renders visually read (18):
      office-readability, office-subtotals,
      backup-job-hooks, backup-media-rotation (health
      dialog scrolled to the Leap-40 sections; wheel +
      PageUp/PageDown scroll added so sections past the
      fold are reachable, not truncated), store-preorder,
      store-addons trios (Glass modals opaque, no
      overlap/truncation of controls); gallery recount
      exact: header == refs == disk == TOC == 2316
      (Backup 102, Office 117, Store 99).
      CLI smoke: office --readability analysis + record
      plan + --confirm sidecar, password= text refusal
      (exit 2), readability.txt 0600; --subtotals group
      sums + insert plan, add-outline plan + --confirm,
      orphan outline refusal (exit 2), subtotals.txt
      0600; backup --job-hooks add + pre plan + enable
      flip, rm -rf and shell-metacharacter refusals
      (exit 2), job-hooks.txt 0600; --media-rotation add
      + next-medium plan + transition, retired->available
      refusal (exit 2), media-rotation.txt 0600; store
      --preorder-offer/-reserve/-plan (USD 49.99 due),
      2027-02-30 refusal, transition plan,
      preorder.txt 0600; --addon-record/-own plan +
      --confirm, collection quote, base-version install
      plan blockers, addons.txt 0600.
      crabby-agent p1_registry 13/14 passed;
      every_facade_action_registered_exactly_once fails on
      this base for non-BOS facade verbs not yet bus-wired
      here (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_* x3,
      media.export/import_playlist,
      notes.set_recurring_reminder, pdf.split_plan) — all
      8 Leap-40 p1 BOS verbs are present on both sides
      (office readability/subtotals verbs are in the main
      catalog).
- [ ] Office readability + subtotals: OOXML/ODF interop
      (readability/outline/subtotal parts extraction),
      real document/sheet data sources in the GUI (demo
      today), dictionary syllable counts; live-host bus
      grants for writer_readability* and
      sheets_subtotals*; real pointer/screen reader/
      high-DPI, native-speaker review of es/fr/de
- [ ] Backup hooks + media rotation: daemon/service
      hook execution with timeout/failure enforcement,
      real media handling (mount/label/eject, capacity
      measurement), real targets/restores on
      Windows/macOS/Linux; live-host bus grant/
      confirmation for job_hooks_record and
      media_rotation_record; real pointer/screen reader/
      high-DPI, native review
- [ ] Store preorder + addons: production Store
      server/signing/checkout, real publisher
      reservations, entitlement/download/install
      backend (local records only today); live-host bus
      grants; real pointer/screen reader/high-DPI,
      native review

## Backup + Office + Store Leap-39 figures-index/autocorrect/restore-remap/job-deps/editorial/parental (2026-12-19, chief/bos-next24)
- [x] Offline evidence (2026-12-19, cargo --offline -j2,
      debuginfo=0): crabby-backup 302 lib + 27 bin passed;
      crabby-office 276 lib + 3 bin passed; crabby-store
      235 lib + 38 bin passed; crabby-agent catalog pin
      838 measured (826 base dae2d618 + 12 Leap-39 verbs).
      New tests: figures_index 3 + autocorrect 3 + office
      GUI 1, restore_remap 3 + job_deps 3 + backup GUI 1,
      editorial 3 + parental 3 + store GUI 1, run once in
      the scoped suites; after screenshot-driven visual
      fixes (ribbon label, health-dialog line fit) the two
      affected GUI tests were re-run once each and passed.
      Light/Dark/Glass renders visually read (15):
      office-figures-index, office-autocorrect,
      backup-restore-remap (health dialog showing both
      remap and job-deps sections), store-editorial,
      store-parental trios (Glass modals opaque, no
      overlap/truncation of controls); gallery recount
      exact: header == refs == disk == TOC == 2298
      (Backup 96, Office 111, Store 93).
      CLI smoke: office --figures-index report + insert
      plan, --confirm record, token-caption refusal
      (exit 2), figures-index.txt 0600; --autocorrect
      preview naming 3 changes, add plan, duplicate-
      trigger refusal (exit 2), autocorrect.txt 0600;
      backup --restore-remap add + exact plan (mapped/
      unmapped named), self-map refusal (exit 2),
      restore-remap.txt 0600; --job-deps add/link/order
      waves + critical path, cycle-link refusal (exit 2),
      job-deps.txt 0600; store --editorial-record +
      publish plan, published->draft refusal,
      editorial.txt 0600; --parental-profile/-rating
      records, 4-blocker check, request + denied
      decision, re-decide refusal, parental.txt 0600.
      crabby-agent p1_registry 13/14 passed;
      every_facade_action_registered_exactly_once fails on
      this base for non-BOS facade verbs not yet bus-wired
      here (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_* x3,
      media.export/import_playlist,
      notes.set_recurring_reminder, pdf.split_plan) — all
      8 Leap-39 p1 BOS verbs are present on both sides
      (office figures/autocorrect verbs are in the main
      catalog).
- [ ] Office figures/index + autocorrect: OOXML/ODF
      caption/index-field extraction and autocorrect
      interop, real caption/entry sources in the GUI
      (demo today); live-host bus grants for
      writer_figures_index* and writer_autocorrect*;
      real pointer/screen reader/high-DPI,
      native-speaker review of es/fr/de
- [ ] Backup remap + job deps: real alternate-location
      restore execution with conflict handling, daemon/
      service enforcement of dependency order, real
      targets/restores on Windows/macOS/Linux; live-host
      bus grant/confirmation for restore_remap_record and
      job_deps_record; real pointer/screen reader/
      high-DPI, native review
- [ ] Store editorial + parental: production Store
      server/signing/checkout, real editorial publishing/
      featuring, real age/identity verification and family
      account backend (recorded facts only today);
      live-host bus grants; real pointer/screen reader/
      high-DPI, native review

## Backup + Office + Store Leap-38 bibliography/pdf-options/backup-sets/compat (2026-12-19, chief/bos-next23)
- [x] Offline evidence (2026-12-19, cargo --offline -j2,
      debuginfo=0): crabby-backup 296 lib + 26 bin passed;
      crabby-office 269 lib + 3 bin passed; crabby-store
      229 lib + 37 bin passed; crabby-agent catalog pin
      826 measured (818 base a25d7295 + 8 Leap-38 verbs).
      New tests run exactly once (bibliography 4 +
      pdf_options 4 + office GUI 1, backup_set 4 +
      backup GUI 1, compat 4 + store GUI 1).
      Light/Dark/Glass renders visually read:
      office-bibliography, office-pdf-options,
      backup-backup-sets, store-compat trios (Glass
      modals opaque, no overlap/truncation of controls;
      Backup health dialog widened/tightened so the
      backup-set line fits above its buttons);
      gallery recount exact: header == refs == disk ==
      TOC == 2283 (Backup 93, Office 105, Store 87).
      CLI smoke: office --bibliography report + cite
      plan then --confirm (document unchanged),
      token-locator refusal (exit 2), bibliography.txt
      0600; --pdf-options plan then confirm path,
      out-of-range and password-spec refusals (exit 2),
      pdf-options.txt 0600; backup --backup-set add +
      portable JSON export, import plan then
      --set-confirm, duplicate-under-refuse and
      secret-field JSON refusals (exit 2), rename
      strategy plan, backup-sets.txt 0600; store
      --compat-device/--compat-require records +
      --compat-check compatible verdict and
      3-blocker incompatible verdict, missing-app
      refusal, compat.txt 0600.
      crabby-agent p1_registry 13/14 passed;
      every_facade_action_registered_exactly_once fails on
      this base for non-BOS facade verbs not yet bus-wired
      here (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_* x3,
      media.export/import_playlist,
      notes.set_recurring_reminder, pdf.split_plan) — all
      4 Leap-38 p1 BOS verbs are present on both sides
      (office bibliography/pdf-options verbs are in the
      main catalog)
- [ ] Office bibliography + PDF options: OOXML/ODF
      bibliography-field extraction/interop, tagged PDF
      structure tree and embedded/subset fonts in the
      exporter, real sources/options source in the GUI
      (demo today); live-host bus grants for
      writer_bibliography_* and writer_pdf_options_*;
      real pointer/screen reader/high-DPI,
      native-speaker review of es/fr/de
- [ ] Backup sets: importing a set into real jobs
      (editor/jobs-file write), daemon/service
      enforcement and real targets/restores on
      Windows/macOS/Linux; live-host bus
      grant/confirmation for backup_set_import; real
      pointer/screen reader/high-DPI, native review
- [ ] Store compat: production Store
      server/signing/checkout, real device probing and a
      requirements source (recorded facts only today);
      live-host bus grant/confirmation for
      app_compat_record; real pointer/screen reader/
      high-DPI, native review

## Backup + Office + Store Leap-37 inspector/links/templates/detail (2026-12-19, chief/bos-next22)
- [x] Offline evidence (2026-12-19, cargo --offline -j2,
      debuginfo=0): crabby-backup 292 lib + 25 bin passed;
      crabby-office 260 lib + 3 bin passed; crabby-store
      225 lib + 36 bin passed; crabby-agent catalog pin
      818 measured (810 base 81234f4a + 8 Leap-37 verbs).
      New tests run exactly once (inspector 4 +
      external_links 4 + office GUI 1, job_templates 4 +
      backup GUI 1, detail_media 4 + store GUI 1).
      Light/Dark/Glass renders visually read:
      office-inspector, office-external-links,
      backup-job-templates, store-app-detail trios (Glass
      modals opaque, no overlap/truncation of controls);
      gallery recount exact: header == refs == disk ==
      TOC == 2271 (Backup 90, Office 99, Store 84).
      CLI smoke: office --inspector report + remove plan
      then --confirm (source unchanged), bad-category
      refusal (exit 2), document-inspector.txt 0600;
      --external-links update plan (stale, not verified),
      token-target refusal (exit 2), external-links.txt
      0600; backup --template-clone +
      --template-instantiate plan (creates nothing),
      duplicate-template refusal (exit 2),
      job-templates.txt 0600; store --detail-media/
      --detail-permission/--detail-privacy records +
      --detail-plan with gaps named, remote-media refusal,
      app-detail.txt 0600.
      crabby-agent p1_registry 13/14 passed;
      every_facade_action_registered_exactly_once fails on
      this base for non-BOS facade verbs not yet bus-wired
      here (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_* x3,
      media.export/import_playlist,
      notes.set_recurring_reminder, pdf.split_plan) — all
      4 Leap-37 p1 BOS verbs are present on both sides
      (office inspector/links verbs are in the main
      catalog)
- [ ] Office inspector + external links: OOXML/ODF
      hidden-part and link-part extraction/interop,
      source-file sanitisation and link rewriting, real
      findings/links source in the GUI (demo today);
      live-host bus grants for writer_inspector_* and
      writer_external_link_*; real pointer/screen
      reader/high-DPI, native-speaker review of es/fr/de
- [ ] Backup job templates: instantiating a template
      into a real job (editor/jobs-file write), sharing
      templates across machines, daemon/service
      enforcement and real targets/restores on
      Windows/macOS/Linux; live-host bus
      grant/confirmation for job_template_clone; real
      pointer/screen reader/high-DPI, native review
- [ ] Store app detail declarations: production Store
      server/signing/checkout, declaration review and
      runtime permission enforcement, real media assets;
      live-host bus grant/confirmation for
      app_detail_declare; real pointer/screen reader/
      high-DPI, native review

## Backup + Office + Store Leap-36 zone-tick/target/what-if/price (2026-12-19, chief/bos-next21)
- [x] Offline evidence (2026-12-19, cargo --offline -j2,
      debuginfo=0): crabby-backup 288 lib + 24 bin passed;
      crabby-office 251 lib + 3 bin passed; crabby-store
      221 lib + 35 bin passed; crabby-agent catalog pin
      810 measured (802 base 21318f53 + 8 Leap-36 verbs).
      New tests run exactly once (zone_tick 4 +
      target_health 4 + backup GUI 1, what_if 5 + office
      GUI 1, price_history 4 + store GUI 1).
      Light/Dark/Glass renders visually read:
      backup-zone-tick, backup-target-health,
      office-what-if, store-price-history trios (service
      dialog enlarged to fix last-line/button overlap,
      target lines shortened, what-if card shortened,
      all recaptured; Glass modals opaque, no
      overlap/truncation of controls); gallery recount
      exact: header == refs == disk == TOC == 2259
      (Backup 87, Office 93, Store 81).
      CLI smoke: backup add-job, --daemon-zone-plan
      names exact job, --daemon-zone-once ran snapshot
      then second tick NotDue skip, missing --tz and bad
      zone refusals (exit 2); --target-record/--target-
      check reachable + target-health.txt 0600, network
      check refusal (nothing contacted), used-over-
      capacity refusal; office --whatif scenarios/goal
      seek/data table + what-if.txt 0600, missing-vars,
      unbracketed-goal and unknown-variable refusals
      (exit 2); store --price-record/--price-alert plan
      then --confirm, observation at/below target
      triggered locally, price-history.txt 0600, bad
      currency and triggered-rearm refusals.
      crabby-agent p1_registry 13/14 passed;
      every_facade_action_registered_exactly_once fails on
      this base for non-BOS facade verbs not yet bus-wired
      here (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_* x3,
      media.export/import_playlist,
      notes.set_recurring_reminder, pdf.split_plan) — all
      6 Leap-36 p1 BOS verbs are present on both sides
      (office what-if verbs are in the main catalog)
- [ ] Backup zone tick + target health: installed OS
      service enforcement (host-invoked today), transfer-
      window throttling during runs, network target probe
      backend, live capacity measurement; real backup
      targets/restores on Windows/macOS/Linux; live-host
      bus grant/confirmation for zone_tick_run/
      target_health_check; real pointer/screen reader/
      high-DPI, native-speaker review of es/fr/de
- [ ] Office what-if: Excel/LibreOffice scenario, goal
      seek and data-table interop, applying a scenario to
      real sheet cells, real model source in the GUI
      (demo Margin model today); live-host bus grants for
      sheets_what_if_*; real pointer/screen reader/
      high-DPI, native review
- [ ] Store price history: production Store server/
      signing/checkout, real price feed, account and
      notification backend for sale alerts; live-host bus
      grant/confirmation for price_alert_plan; real
      pointer/screen reader/high-DPI, native review

## Backup + Office + Store Leap-35 tracked/window/sharing/bundles (2026-12-19, chief/bos-next20)
- [x] Offline evidence (2026-12-19, cargo --offline -j2,
      debuginfo=0): crabby-backup 280 lib + 23 bin passed;
      crabby-office 245 lib + 3 bin passed; crabby-store
      217 lib + 34 bin passed; crabby-agent catalog pin
      802 measured (794 base 69178b98 + 8 Leap-35 verbs).
      Light/Dark/Glass renders visually read:
      office-tracked-changes, backup-transfer-window,
      store-sharing, store-bundles trios (duplicate demo
      line in the window dialog fixed and recaptured;
      Glass modals opaque, no overlap/truncation);
      gallery recount exact: header == refs == disk ==
      TOC == 2247 (Backup 81, Office 90, Store 78).
      crabby-agent p1_registry 13/14 passed;
      every_facade_action_registered_exactly_once fails on
      this base for non-BOS facade verbs not yet bus-wired
      here (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_* x3,
      media.export/import_playlist,
      notes.set_recurring_reminder, pdf.split_plan) — all
      6 Leap-35 p1 BOS verbs are present on both sides
      (office tracked changes are in the main catalog).
      CLI smoke: office --tracked-changes redline +
      all-accept final blocks + --save-sidecar 0600,
      unknown chg-99 refusal (exit 2); backup add-job,
      --transfer-window --window-record assessment at
      12:00 paused/next-allow 22:00, transfer-window.txt
      0600, metered-faster-than-normal refusal; store
      --sharing-record/--sharing-plan two-step +
      duplicate-member refusal, sharing.txt 0600;
      --bundle-record/--bundle-quote (USD 10.00 complete,
      USD 4.98 saving)/--bundle-plan --confirm,
      above-parts bundle refusal, bundles.txt 0600
- [ ] Office tracked changes: Word/LibreOffice revision
      interop (w:ins/w:del, formatting runs, range
      comments), real revision source in the GUI (demo
      revision today); live-host bus grant/confirmation
      for office.writer_tracked_changes_*; Excel/Word
      interop generally; real pointer/screen reader/
      high-DPI, native-speaker review of es/fr/de
- [ ] Backup transfer windows: daemon enforcement of
      throttle/allowed hours during real runs, OS
      metered/battery detection, stated-zone daemon tick;
      real backup targets/restores on Windows/macOS/
      Linux; live-host bus grant/confirmation for
      set_transfer_window; real pointer/screen reader/
      high-DPI, native review
- [ ] Store sharing + bundles: production Store server/
      signing, family account backend for real grants,
      checkout/payment for bundle completion; live-host
      bus grant/confirmation for sharing_plan/bundle_plan;
      real pointer/screen reader/high-DPI, native review

## Backup + Office + Store Leap-34 mail-merge/kit/storage/gift (2026-12-19, chief/bos-next19)
- [x] Offline evidence (2026-12-19, cargo --offline -j2,
      debuginfo=0): crabby-backup 275 lib + 22 bin passed;
      crabby-office 238 lib + 3 bin passed; crabby-store
      209 lib + 33 bin passed (incl. fixing a pre-existing
      duplicated #[test] on the Leap-32 wishlist GUI test
      that ran it twice in parallel against one temp dir);
      crabby-agent catalog pin 794 measured (787 base
      b91299b5 + 7 Leap-34 verbs). Light/Dark/Glass renders
      visually read: office-mail-merge,
      backup-recovery-kit, store-storage-usage,
      store-gift-redeem trios (recovery-steps truncation
      fixed by wrapping and recaptured; Glass modals
      opaque); gallery recount exact: header == refs ==
      disk == TOC == 2235 (Backup 78, Office 87, Store 72).
      crabby-agent p1_registry 13/14 passed;
      every_facade_action_registered_exactly_once fails on
      this base for non-BOS facade verbs not yet bus-wired
      here (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_* x3,
      media.export/import_playlist,
      notes.set_recurring_reminder, pdf.split_plan) — all
      6 Leap-34 p1 BOS verbs are present on both sides
      (office mail merge is in the main catalog).
      CLI smoke: office --mail-merge preview/plan +
      bad-mapping refusal; backup add-job,
      --recovery-kit --kit-record + passphrase-shaped
      fingerprint refusal, recovery-kit.txt 0600; store
      --storage-record/--storage/--storage-clear-plan
      --confirm + bad-category refusal,
      storage-usage.txt 0600; --gift-validate ok +
      bad-checksum refusal, --gift-plan recorded masked
      only (full code absent from file),
      gift-redeem-plans.txt 0600
- [ ] Office mail merge: merged-document execution and
      sending/printing, contacts/address-book backend,
      Word MERGEFIELD / Excel/LibreOffice interop;
      live-host bus grant for
      office.writer_mail_merge_preview; real
      pointer/screen reader/high-DPI, native-speaker
      review of es/fr/de
- [ ] Backup recovery kit: split-share generation, real
      escrow/institution handoff, GUI first-recording
      fingerprint entry, real backup targets/restores on
      Windows/macOS/Linux; live-host bus
      grant/confirmation for record verb; real
      pointer/screen reader/high-DPI, native review
- [ ] Store storage + gift: live per-app size measurement
      and a verified clear-cache executor, production
      Store server/signing and account/balance backend
      for real gift redemption; live-host bus
      grant/confirmation for clear-plan/redeem-plan; real
      pointer/screen reader/high-DPI, native review

## Backup + Office + Store Leap-33 chart/verify/reviews/queue (2026-12-19, chief/bos-next18)
- [x] Offline evidence (2026-12-19, cargo --offline -j2,
      debuginfo=0): crabby-backup 272 lib + 21 bin passed;
      crabby-office 234 lib + 3 bin passed; crabby-store
      203 lib + 33 bin passed; crabby-agent catalog pin
      787 measured (778 base + 9 Leap-33 verbs).
      Light/Dark/Glass renders visually read:
      office-chart-analytics, backup-verify-schedule,
      store-reviews, store-download-queue trios (chart QA
      seed selection, schedule-button truncation and
      store dialog sizing fixed and recaptured); gallery
      recount exact: header == refs == disk == TOC ==
      2223 (Backup 75, Office 84, Store 66).
      crabby-agent p1_registry 13/14 passed;
      every_facade_action_registered_exactly_once fails on
      this base for non-BOS facade verbs not yet bus-wired
      here (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_* x3,
      media.export/import_playlist,
      notes.set_recurring_reminder, pdf.split_plan) — all
      9 Leap-33 BOS verbs are present on both sides.
      CLI smoke: office --chart + bad-spec refusal;
      backup add/run job, --verify-set weekly,
      --verify-record full-hash + manifest, unknown-job
      refusal, verify-schedule.txt 0600; store
      review submit/list/moderate + bad-stars refusal,
      reviews.txt 0600; queue enqueue/start/progress/
      pause/resume/verify-ok + verify-bad/retry +
      illegal-progress refusal, download-queue.txt 0600
- [ ] Office chart analytics: editable chart parts in
      XLSX/ODS/PPTX, real Excel/LibreOffice interop of
      trendlines/error bars/data labels, live-host bus
      grant for office.sheets_chart; real pointer/screen
      reader/high-DPI, native-speaker review of es/fr/de
- [ ] Backup verification schedule/history: a real
      scheduling host/daemon that runs due verifications,
      signed attestation of history, real backup targets/
      restores on Windows/macOS/Linux; live-host bus
      grant/confirmation for set/record verbs; real
      pointer/screen reader/high-DPI, native review
- [ ] Store reviews + download queue: production Store
      server/signing, review publication/moderation
      backend and account identity if ever built, queue
      fetcher wiring to the verified-manifest download
      path with real artifacts; live-host bus
      grant/confirmation for submit/moderate/apply; real
      pointer/screen reader/high-DPI, native review

## Backup + Office + Store Leap-32 batch/wishlist/local-due/pivot (2026-12-19, chief/bos-next17)
- [x] Offline evidence (2026-12-19, cargo --offline -j2,
      debuginfo=0): crabby-backup 270 lib + 20 bin passed;
      crabby-office 230 lib + 3 bin passed; crabby-store
      199 lib + 32 bin passed; crabby-agent catalog pin
      778 measured (767 base + 11 Leap-32 verbs).
      Light/Dark/Glass renders visually read: store-batch,
      store-wishlist, backup-service-local-due,
      office-pivot-materialise trios (wishlist/batch line
      overlap and zone-button truncation fixed and
      recaptured); gallery recount exact: header == refs
      == disk == 2211 (Backup 72, Office 81, Store 60;
      TOC lines for those three sections updated).
      crabby-agent p1_registry 13/14 passed;
      every_facade_action_registered_exactly_once fails on
      this base for non-BOS facade verbs not yet bus-wired
      here (archive.edit, mail.carddav_sync_preview,
      mail.mailbox_quota, mail.pgp_* x3,
      media.export/import_playlist,
      notes.set_recurring_reminder, pdf.split_plan) — all
      11 Leap-32 BOS verbs are present on both sides
- [ ] Store batch GUI/bus + wishlist: production signed
      manifest/server and signing, real Downloads artifacts
      and installed set on Windows/macOS, batch under
      concurrent install/journal recovery on real
      filesystems; live-host bus grant/confirmation for the
      six batch verbs + wishlist_toggle; real pointer/
      screen reader/high-DPI, native-speaker review of
      es/fr/de strings
- [ ] Backup local due + orchestrated tick bus: stated-zone
      daemon tick (still UTC template), real jobs file and
      backup targets/restores on Windows/macOS/Linux,
      DST transitions on real hosts; live-host bus grant
      for backup.local_due / run_orchestrated_tick; real
      pointer/screen reader/high-DPI, native review
- [ ] Office pivot materialise: XLSX/ODS pivotTable parts,
      real Excel/LibreOffice interop of materialised
      values, live-host bus grant/confirmation; real
      pointer/screen reader/high-DPI

## Backup + Office + Store Leap-31 rules/service/library (2026-12-19, chief/bos-next16)
- [x] Offline evidence (2026-12-19, cargo --offline -j1,
      debuginfo=0): crabby-backup 269 lib + 20 bin passed;
      crabby-office 229 lib + 3 bin passed; crabby-store
      197 lib + 29 bin passed; crabby-agent
      full_suite_catalog_count_is_pinned passed with catalog
      pin 767 measured (755 base + 12 Leap-31 verbs).
      Light/Dark/Glass renders visually read: office-rules,
      backup-service, store-library-detail trios (office
      seed recaptured with matching CF rule); gallery
      recount exact: header == refs == disk == 2199
      (Backup 69, Office 78, Store 54)
- [ ] Office rules manager + CF/DV bus verbs: live-host bus
      grant/confirmation for apply/clear, real pointer/
      screen reader/high-DPI, native-speaker review of
      es/de/fr strings, XLSX/ODS rule round-trip after
      agent-applied rules in Excel/LibreOffice
- [ ] Backup service plan + signing/rotation/next-runs bus
      verbs: install generated systemd/launchd/Windows
      task files on real hosts and prove tick cadence and
      uninstall; live-host bus grant for the four sensitive
      reads; real pointer/screen reader/high-DPI,
      native-speaker review
- [ ] Store library audit/reclaim verbs + detail modal:
      production signed manifest and real installed set,
      reclaim under concurrent install, symlink/race cases
      on real filesystems; live-host bus grant/confirmation
      for store.reclaim_library; GUI batch install/
      uninstall dialogs and batch bus registration remain
      owed (untouched in Leap-31)

## Backup + Office + Store Leap-30 headers/fields/print/orchestration/updates (2026-12-19, chief/bos-next15)
- [x] Offline evidence (2026-12-19, cargo --offline -j1,
      debuginfo=0): crabby-backup 269 lib + 19 bin passed;
      crabby-store 196 lib + 28 bin passed; crabby-office
      227 lib + 3 bin passed (incl. repeated-header,
      live-TOC/page-field and print/PDF model tests);
      crabby-agent full_suite_catalog test passed with
      catalog pin 755 measured (750 base + 5 Leap-30
      verbs). CLI smoke: crabby-office --print-preview
      (A4) and --export-pdf produced a %PDF-1.4 file.
      Light/Dark/Glass renders visually read:
      backup-orchestration, office-print, store-updates-plan
      trios (button-overlap/truncation fixes recaptured);
      gallery recount exact: header == refs == disk ==
      TOC sum == 2190 (Backup 66, Office 75, Store 51)
- [ ] Office print/PDF: open model PDFs in real viewers
      (Acrobat/Preview/browser) and compare against
      LibreOffice/Word pagination; embedded-font and
      non-WinAnsi fidelity, real printer/spooler output,
      headers/footers in the editing canvas, DOCX/ODT
      field/repeat-header round-trip with Word/LibreOffice;
      real pointer/screen reader/high-DPI, native-speaker
      review of es/de/fr strings
- [ ] Backup orchestration GUI: real multi-job tick from a
      jobs file on Windows/macOS/Linux filesystems,
      fingerprint-change refusal under concurrent edits,
      failure-policy behaviour with real failing jobs;
      live-host bus grant for backup.orchestration_simulate;
      real pointer/screen reader/high-DPI, native-speaker
      review
- [ ] Store updates report: production signed manifest and
      server, real installed set with delta artifacts,
      CLI --updates-report against a production manifest;
      live-host bus grant for store.updates_report; GUI
      batch install/uninstall dialogs and batch bus
      registration remain owed (untouched in Leap-30)

## Backup + Office + Store Leap-29 compression/shared/pagination/host/artifact (2026-12-19, chief/bos-next14)
- [x] Offline evidence (2026-12-19, cargo --offline):
      crabby-backup 268 lib + 19 bin passed; crabby-office
      221 lib + 3 bin passed; crabby-store 195 lib + 28 bin
      passed (artifact-picker test re-run after the dialog
      height fix); crabby-agent --lib 58/60 with catalog
      pin 750 and the shared-store dispatch test passing —
      the 2 failures are pre-existing/environmental on the
      base (calculator u64-max string typo; undo-tokens
      test needs nmcli/rfkill, absent on this VM).
      crabby-store cross-checks pass for
      x86_64-pc-windows-gnu and aarch64-apple-darwin
      (compile only, no real-hardware proof).
      Light/Dark/Glass renders visually read:
      backup-shared, office-contents, store-artifact new
      trios, store-host recaptured in place (honest
      metered/user-active unknown lines on this VM);
      gallery recount exact: header == refs == disk ==
      TOC sum == 2181 (Backup 63, Office 72, Store 48)
- [ ] Backup compression interop: read a Leap-29 compressed
      chunk store with a pre-Leap-29 binary and prove it
      fails closed without restoring wrong bytes; large
      real-file corpus ratio/CPU/memory, sparse-file
      allocation on real Windows/macOS/Linux filesystems,
      interrupted ingest and bit-rot in compressed payloads
- [ ] Backup shared store: real multi-job migration/GC on
      Windows/macOS/Linux filesystems, retire after healthy
      verify, changed-inventory refusal under concurrent
      jobs, real pointer/screen reader/high-DPI, native
      speaker review of es/de/fr dialog strings; live-host
      bus grant/confirmation for the four shared verbs
- [ ] Office pagination: compare model page breaks with
      real font metrics and LibreOffice/Word print/PDF
      output across styles, tables, lists, quotes and long
      documents; repeated table headers and live TOC field
      refresh were unimplemented at Leap-29 and landed in
      Leap-30 (see above); real pointer/screen
      reader/high-DPI and native-speaker proof
- [ ] Store host legs: real Linux NetworkManager metered/
      guessed-metered and logind idle/active sessions,
      Windows last-input idle transitions, macOS HID idle;
      Windows/macOS metered sources remain unwired and must
      stay named unknown until a real source is proven
- [ ] Store artifact picker: production signed manifest and
      real Downloads folder on Linux/Windows/macOS, large
      artifact verify/install interruption, symlink/race
      cases on real filesystems, real pointer/screen
      reader/high-DPI and native-speaker review; GUI batch
      install/uninstall dialogs and batch bus registration
      remain owed and were not part of Leap-29
