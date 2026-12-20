# Core suite release-quality gaps

Ranked audit of the 19 core suite apps (Explorer, Browser, Mail,
Calendar, Notes, Media, PDF, Archive, Backup, Store, Office,
Terminal, Text Editor, Image Viewer, Task Manager, Paint,
Calculator, Clock, Clipboard), depth-first per Roshan's
2026-12-16 directive. Kernel/compat/distro/shell/Settings breadth
is paused behind core suite completion. Evidence is VM/CI only;
nothing here claims real-Windows/Mac proof.

## Closed 2026-12-19 (Shell host next7-depth legs, chief/shell-next37)

Audit of base 92b7bde1 (shell-next36 next6-depth legs
landed; remaining depth was indexer ranking/phrase/
prefix/fuzzy, D-Bus variant/dict/match-rule/error,
Wayland keyboard-repeat/relative-pointer/lock/layer,
WASM i64/f64/globals/memory-grow/table/atomics, IPP
finishing/reasons/attributes, logind inhibit/schedule/
cgroup/class, AT-SPI collection/table/hypertext/value
and kiosk allowlist/URL/IME-composition/OSK/audit):
all eight next7-depth candidates built in the new
`host_next7` module, no substitution, no new dependency
(own-code wire subsets keep the pure-Rust audited-dep
policy), existing panels not rebuilt. One honest
substitution inside leg 1: the 600-document corpus is
deterministically generated in scope (labelled generated,
summary 0600) rather than files written to disk; no user
files are read either way. Executed vs modelled/fixture
per leg:

| Leg | Executed for real | Modelled / fixture / owed |
|---|---|---|
| Indexer rank | generated 600 docs, BM25 top-10 monotone with deterministic tie-break, positional phrase hits, prefix expansion capped, fuzzy edit-distance<=1 exact-first, summary 0600 | real-home corpus ranking quality, live index interop |
| D-Bus variant | signature parser (valid 7/7 incl. a{sa{sv}}, invalid refused 8/8, complete-types counted), variant dict unwrap redacted, match-rule validator (4 keys, bad refused 5/5), error classes=6 | live session-bus variant/match subscription |
| Wayland input | keyboard repeat schedule (15 repeats by 1s at 400ms/25s, disabled rate=0), relative-pointer accumulation, lock clamp, layer anchor geometry (bottom panel + top-right toast exact, bad anchors refused) | real compositor seat/layer-shell/input |
| Extension WASM globals | i64 (40+2)*3=126 and f64 1.5+2.25=3.75 via mutable globals, memory.grow 1->2 pages with over-cap -1, table null get, atomics + third-party refusals, audit 0600 | third-party WASM under sandbox enforcement, fuller proposals |
| IPP finishing | finishing/source/format negotiation with named substitutions, state-reasons severity tally (e=1 w=1 r=2 unknown=1), Get-Printer-Attributes loopback roundtrip, mutating/non-loopback refused | real CUPS finishing/reasons/attributes |
| Session logind schedule | inhibitor validate/assess (delay/block-weak/block, bad refused), scheduled-shutdown assessment (1800s remaining), cgroup path shape valid/malformed, summary 0600 | real logind inhibit/schedule/cgroup, display-manager lock |
| AT-SPI collection | collection query matched indices [0,1], table cell/header + out-of-range refusal, hypertext link-at-offset + overlap refusal, value percent/step/clamp | real AT-SPI registry/screen reader |
| Kiosk allowlist/IME | allowlist decisions 2/4, URL filter 2/5 (https-only, subdomain ok, spoof denied), IME composition candidate/commit/cancel by lengths, OSK layers, audit chain verified + tamper detected, 0600 | real kiosk lockdown + IME engine + OSK + exit gesture |

Safety: scoped dirs only (absolute, no parent
components, symlinks refused), fixed allowlists,
caps/timeouts, network limited to the 127.0.0.1
ephemeral fake IPP server, counts-only journal/agent
forms, no credential/unlock/power/print/extension-execute
verb or CLI op exists (asserted in tests). Card buttons
run the legs (Rank / D-Bus variant / Wayland input /
WASM globals / IPP finishing / Inhibit/schedule / A11y
collection / Kiosk allowlist; chrome i18n en/es/fr/de/ar).
Agent verbs `hostlegs10_state` (sensitive, counts/journal
tails) and `hostlegs10_assess` (host-confirmation-only,
plan/assess only). Catalog 863 to 865 measured from the
pin test. Remaining shell backlog: real-host proof of
every leg in TESTING_BACKLOG (real-home indexer ranking
+ live inotify, live session-bus variant/match calls,
compositor input/layer-shell, CUPS/IPP finishing/
reasons, logind inhibit/schedule/cgroup/display-manager
lock, AT-SPI registry/screen reader, kiosk lockdown +
IME engine + OSK, extension runtime with cryptographic
verification and fuller WASM proposals). No live
enforcement beyond the scoped/generated/fixture/loopback
execution above is claimed.

## Closed 2026-12-18 (Mail/Calendar Leap-22, chief)

- Calendar: Microsoft Graph delta sync (persisted
  `@odata.deltaLink` bound to account/calendar/window,
  tombstones via delta, expiry/window-roll/mismatch full
  resync with in-window pruning), Graph GUI write wiring
  via persisted coalescing pending-write queue (confirm
  on delete, replay-before-read, create re-key, 404
  already-gone, 429/401/403 honesty, never fake success),
  and JSCalendar CLI import/export + agent verbs
  (`calendar.import_jscalendar`/`export_jscalendar`, bus
  catalog 285 -> 290). Still open: live Microsoft account
  proof, JMAP transport/GUI account type, real-desktop
  proof (TESTING_BACKLOG Calendar section).

## Closed 2026-12-17 (Browser whole-app run)

- Browser: real downloads end to end (Content-Disposition
  incl. filename*, `download` attribute, unrenderable types,
  atomic .part save to Downloads with collision naming,
  saved-path persistence, executable warning, top-level image
  pages, HTTP error bodies rendered); retained JS runtime with
  shell click/key/change/submit dispatch (capture/bubble,
  inline + property handlers, preventDefault), script
  navigation followed with loop guard, alert() modal queue
  (confirm/prompt labeled cancel answers); per-origin
  persistent localStorage separate from sessionStorage with
  quota + clear-data row; CSS ::before/::after generated
  content (string/attr), opacity, text-transform; SuiteA11y
  registry for chrome + page controls with Tab/Enter keyboard
  path and focus ring; chrome i18n en/es/fr/de/ar with plural
  rules and persisted language; agent `start_download` real
  with always-required confirmation (catalog no longer claims
  no-engine). End gate: fmt, crabby-browser 269 tests,
  crabby-agent 89 tests, 18 new Light/Dark/Glass shots
  (downloads/clear/dialog/cssgen/a11y-focus/i18n), gallery
  1675 to 1693 refs == disk. Still open: real-site pass,
  screen-reader proof, mirrored RTL chrome, service-worker
  wiring, WOFF2 Brotli, real Windows/Mac proof.
## Closed 2026-12-17 (Store whole-app run, chief)

- Store: catalog completed (19 core apps + Shell/Widgets,
  scrolling grid/list, category filter, multi-token search);
  strict version/manifest/state/marker parsing; exact-size
  download caps, streaming verify, symlink-component refusal,
  expired-cache recovery; agent permission/channel/merge/
  expiry fixes plus `store.revoked_installed`; GUI
  single-operation gate and truthful cancel; CLI expiry/
  channel gates. Still open (hard walls, in
  docs/TESTING_BACKLOG.md): production signing key + remote
  catalog server, real Windows/Mac install proof, real screen
  reader pass, suite-app i18n framework + native speakers.
## Closed 2026-12-17 (Store Leap-1 finalization, chief)

- Store: manifest complete (hand-written long description,
  honest no-claim associations, generated listing/website
  JSON, README); chrome i18n depth en/es/fr/de wired painted +
  semantic; agent `store.catalog`/`store.install_plan`
  plan-only (catalog 381), install confirmation-gated. Still
  open (hard walls, TESTING_BACKLOG Store): production signing
  key + remote catalog, real install/screen-reader/native-
  speaker proof, catalog-content localization.
## Closed 2026-12-17 (Calendar whole-app run, chief)

- Calendar: RECURRENCE-ID overrides linked to series (no
  import data loss), ORGANIZER/CATEGORIES/URL/TRANSP/SEQUENCE,
  CalDAV UID-grouped sync, free/busy + agent action, year
  view, locale names (en/es/fr/de), full two-page event
  editor (location/notes/attendees/all-day/timezone/plain
  recurrence/status; custom rules preserved), calendar
  management dialog. Still open: VTODO/VJOURNAL, drag
  move/resize, complex-rule GUI editing, real-server and
  real-hardware proof (TESTING_BACKLOG Calendar section).
## Closed 2026-12-17 (Mail whole-app run, chief)

- Mail: multi-account switching with persisted active
  account; .eml/mbox import+export; List-Unsubscribe and
  calendar-invite RSVP surfaces; per-message CONDSTORE
  modseq with conditional flag push + conflict reporting;
  IDLE auth-expiry refresh; SuiteA11y wiring; en/es/fr/de
  chrome catalog; agent accounts/export/import/unsubscribe/
  RSVP verbs. Gallery 1675 to 1681 (accounts + invite
  trios; inbox/smart recaptured). Still open: real
  IMAP/SMTP/OAuth interop, PGP/Sieve, real screen-reader
  and native-speaker proof (mock/local fixtures only).

## Closed 2026-12-17 (chief batch A + round 16 landing)

- Worker PRs #106/#113 (Calculator statistics depth, Paint
  zoom clipping; #103/#105/#107/#108/#110 already merged
  upstream) plus round-16 Explorer FTP SIZE/REST resume,
  Browser hsl()/hwb()/modern rgb(), Mail LIST-STATUS
  sidebar badges, Calendar BYHOUR/BYMINUTE/BYSECOND, Backup
  sparse zero-chunk storage, Office Sheets XMATCH and Store
  signed manifest expiry merged (see CHANGELOG "chief batch
  A + round 16 landing"). Gallery 1555 PNGs, refs == disk,
  no new exact duplicates (pre-existing
  media-aac-huffman/synth trio byte-identical). Still open:
  real-server FTP/IMAP proof and real-Windows/Mac proof
  (mock/synthetic fixtures only).

## Closed 2026-12-17 (chief round 14 landing)

- Worker PRs #72-#86, #88-#93 plus round-14 Backup/Office/
  Store depth merged (see CHANGELOG "chief round 14
  landing"): Media HE-AAC SBR stage 2 (band tables,
  envelope/noise Huffman) and stage 3 (QMF filterbanks,
  patch map, limiter table, dequantization, envelope
  gains) and MP4/M4A AAC-LC decoding and H.264 P-slice
  CAVLC; Paint drag-handle selection scaling beside
  free-angle rotation; Terminal selection re-anchor;
  Calendar VALARM REPEAT/RELATED=END; Clock Egypt DST;
  Search clipboard provider; Editor restore find state;
  Notes restore link rewriting; Launcher .lnk parsing;
  Backup path-aware excludes; Office Sheets *IFS;
  Store signed security floor; Calculator/Viewer/
  Archive/Backup/Widgets/Quick Settings/Notifications
  render states. Still open: HE-AAC HF
  whitening/smoothing/noise+sinusoid application,
  inverse filtering, decoder wiring and PS (synthetic
  fixtures only, no encoder fixture, CRC unverified);
  gallery 1471 PNGs, refs == disk, no new exact
  duplicates (pre-existing media-aac-huffman/synth
  trio byte-identical).

## Closed 2026-12-16 (gap rounds)

- Archive/Calendar: parser truncation/mutation no-panic sweeps
  (issue #10). The format-neutral archive dispatch
  (`list_archive`/`read_archive_entry`) now gets every truncation
  prefix plus systematic single-byte mutations (flip/zero/0xFF) of
  valid 7z (Copy, Deflate, LZMA2, AES header-encrypted), RAR5
  stored, TAR, TAR.GZ, and xz/bzip2/zstd-wrapped tar seeds, and
  the ICS parser gets every truncation prefix plus systematic
  single-character mutations of a VTIMEZONE/RRULE/VALARM
  document. The sweep found and fixed a real panic: `list_tar`
  sliced past the end when the final entry's data padding was
  truncated away. Limits: entry reads capped at 8 per input,
  tar payload mutations strided past the first 1 KiB, no
  password-path mutation (KDF cost), no UI change so no
  screenshots.
- Calendar: ICS absolute `TRIGGER;VALUE=DATE-TIME` reminders
  import (before/at/after start, TZID/floating forms, honest
  warn-and-skip for unrelatable zones); `RELATED=END` conversion
  sign fixed.
- Calendar: absolute triggers are modelled as the single instant
  they name (`ReminderTrigger::Absolute`, RFC 5545 §3.8.6.3), so
  on a recurring event they fire once at that instant instead of
  repeating at the first occurrence's offset; export round-trips
  `VALUE=DATE-TIME` in the imported UTC/TZID/floating form
  (seconds preserved), relative triggers still repeat per
  occurrence. VALARM `REPEAT` remains unmodelled (warned on
  import, fires once).
- Explorer: FTP RMD folder delete, RNFR/RNTO rename, and
  recursive folder upload (MKD + STOR) in core and wired in the
  app (mock-server tested; empty folders only for delete, no
  recursive FTP delete). The dead `net.ftp_rmd_unsupported` /
  `net.ftp_rename_unsupported` i18n strings are gone from all
  catalogs (verified by grep; i18n parity tool reports 0 errors).
- Browser: paint-time `overflow:hidden/auto/scroll/clip`
  clipping to the padding box, then scrollable overflow proper
  (auto/scroll offsets, overlay scrollbars, wheel/drag/track).
- Browser: root overflow propagation (CSS Overflow 3 section
  3.3) and inline-box overflow. `html` values propagate to
  the viewport unless html is `visible` in both axes, when
  body's do; the element propagated from uses `visible`
  itself, viewport `visible` reads as `auto` and `clip` as
  `hidden`, and axis coupling now also computes `clip`
  beside a scrollable axis to `hidden`. A propagated
  `hidden` axis locks page scroll (wheel/keys, no bar, paint
  clipped at the viewport in the display list), `scroll`
  always bars, `auto` bars only on overflow, and wide
  content is reachable by horizontal page scroll (explicit
  widths wider than the containing block now overflow
  instead of clamping to fit). `display:inline-block` is a
  real atomic inline-level block container (shrink-to-fit,
  width/height, overflow hidden/clip/auto/scroll with
  offsets and bars, nested inside scrollers); plain
  non-replaced inline boxes keep the spec behavior
  (width/height/overflow inapplicable, words flow and wrap,
  no invented clip). Limits: inline-block baseline is
  approximated by the bottom margin edge, percentage widths
  resolve against the viewport at collection time, `contain`
  is not parsed so it cannot disable body propagation, and
  programmatic scrolling of a `hidden` viewport axis is not
  offered (no JS scroll API yet).
- Media: Matroska/WebM EBML probe demux (container, tracks,
  chapters, duration) and embedded text subtitle cue extraction
  from Clusters. Enclosed-codec decoding still unclaimed.
- Paint: text tool with a system font-family picker (true
  preview/commit), then editable text layers: retained text
  objects per layer (content/position/family/size/bold/
  colour + model-rendered glyph raster), click-select,
  drag-move, double-click re-edit (old glyphs hidden while
  editing), Delete, undo/redo, merge-down/apply-mask bake
  to pixels, export flattening, `.crabbypaint` v2
  persistence (v1 still readable). No IME composition;
  brush/adjustments do not affect text objects.
- Archive: traditional ZipCrypto decryption (stored/deflate)
  with password APIs in the app; strong / RAR encryption
  still detection-only (see remaining #2).
- Archive: WinZip AES decryption end to end (AE-1/AE-2,
  AES-128/192/256, stored/deflate) through the same app
  password APIs (read/preview/integrity/extract). RustCrypto
  `sha1 =0.11.0` adopted into `foundation` for
  PBKDF2-HMAC-SHA1/HMAC-SHA1 (legacy-format use only; see
  docs/DEPENDENCY_AUDIT.md). Interop evidence: pinned fixtures
  generated by pyzipper 0.4.0 (AE-2 at all three strengths)
  decrypt in-tree, and a spec-built AE-1 fixture was verified
  readable by pyzipper before pinning. No 7-Zip/WinZip binary
  exists on the build VM, so those readers are not yet
  directly tested. No encrypted-ZIP writer is offered.
- Archive: AES-256 7z encrypted-entry decryption end to end.
  Core implements the AES coder (`06F10701`): salt/IV property
  parsing (incl. short zero-padded IV and the no-salt/no-IV
  lone-byte form), SHA-256 key derivation over the UTF-16LE
  password (`salt || password || counter-LE64` repeated
  2^NumCyclesPower into one hash; `0x3F` direct mode; cycles
  above 24 refused before hashing, as 7-Zip does), AES-256-CBC
  over the existing audited pure-Rust `aes`/`sha2` crates in
  `foundation` (no new dependency; CBC is our construction over
  the block cipher, like CMAC/CCM; `foundation::aes` gained a
  legacy-only `decrypt_block`). Chained with Copy/Deflate/LZMA
  (and by construction LZMA2/bzip2/Delta) folders, solid
  folders, and AES-encrypted headers ("encrypt file names"):
  header-encrypted archives refuse to list without a password
  and open via `ArchiveDoc::open_bytes_with_password` /
  `open_path_with_password` (password not retained). Wired
  through the same app password APIs as WinZip AES
  (read/preview/integrity/extract); 7z has no password
  verifier, so a wrong password reports
  wrong-password-or-corrupt via downstream coder/CRC failure,
  and truncated/non-block-aligned ciphertext is refused.
  Fixture provenance: no py7zr/7z/libarchive binary exists on
  the build VM, so the three pinned fixtures
  (`sevenzip_fixture_aes_{deflate,lzma,header}.hex`) are
  spec-built and cross-verified with an independent Python
  implementation (hashlib KDF vectors, OpenSSL AES-256-CBC,
  zlib deflate, liblzma raw LZMA1): solid Deflate+AES at
  cycles=19 with a non-ASCII password, LZMA+AES with no salt,
  and Copy+AES with an encrypted header and short IV.
  Third-party-reader interop (a real 7-Zip/py7zr-written
  encrypted archive) is therefore NOT yet proven and stays in
  remaining #2. No encrypted-7z writer is offered. (The GUI
  password prompt missing at the time has since landed; see
  "Archive: GUI password prompt end to end" below.)
  Per-entry reads re-derive the key (stateless core API), so
  integrity/extract over many entries in one solid encrypted
  folder repeats the KDF per entry.
- Archive: third-party 7z interop verified both directions
  (worker branch `agent/archive-7z-interop`). Inbound: three
  archives written by py7zr 1.1.4 (Python 3.12, fixture-only
  tool, no product dependency) are pinned as
  `sevenzip_fixture_py7zr_{lzma,aes,aes_header}.hex` with
  generation parameters in the core test comments: plain
  solid LZMA (explicit filter; py7zr's default chain adds
  BCJ, which this reader honestly refuses), solid
  LZMA2+AES-256 encrypted entries with a plain header, and
  the same with an AES-encrypted header ("encrypt file
  names"). Core and Archive-app tests list/read/extract all
  three, including no-password refusal and
  wrong-password-or-corrupt. One real bug found and fixed:
  py7zr's header folder carries no digest, so a wrong
  password decrypted to garbage that failed header parsing
  with a bare parse error; that path now reports
  wrong-password-or-corrupt like the entry path. Outbound:
  Crabby-written archives from the new
  `sevenzip_write_sample` core example (Copy, Deflate, and
  LZMA solid folders; files + empty file + directory, fixed
  mtimes) were listed, integrity-tested, and extracted with
  exact contents by libarchive 3.7.2 (system library via
  libarchive-c 5.3), and listed/`test()`-verified by py7zr
  1.1.4. Honest limits: no real 7-Zip binary archive has
  been read yet (py7zr is the encrypted-archive writer
  proven; libarchive itself refuses encrypted 7z), py7zr
  1.1.4 `extractall` fails on Crabby-written solid archives
  that carry a folder digest (its folder-CRC check fires
  after the first substream is output; `test()` passes and
  libarchive extracts fine, so the writer keeps the
  spec-valid folder digest for now), and compressed/
  encrypted RAR remains open in remaining #2. No UI surface
  changed, so no new screenshots.
- PDF: signature creation + verification (Ed25519 detached CMS).
- PDF: compressed object streams + xref streams in the scan
  layer (previously render-only): `/W` widths, entry types
  0/1/2, `/Index`, `/Prev` chains, hybrid `/XRefStm`,
  FlateDecode object streams with PNG/TIFF predictors,
  newest-revision-wins over incremental updates. Catalog,
  pages, outline, Info, fonts/ToUnicode and AcroForm fields
  inside object streams are now visible to outline, search,
  forms, annotation bake/import and signing (plain replacement
  dictionaries appended on write). Encrypted or corrupt
  xref/object streams report an honest scan error instead of
  a fake empty outline/form. The synthetic fixture
  (`sample::compressed_sample_pdf`, predictor-encoded xref
  stream) is validated by poppler (`pdfinfo`/`pdftotext`:
  title, AcroForm, text) and Ghostscript rendering on the VM;
  no third-party producer binary (qpdf/pikepdf) exists here to
  generate an independent compressed file, so producer-side
  interop beyond that is still open under remaining #3.
  Light/Dark/Glass shots in `screenshots/apps/pdf/pdf-objstm-*`
  (gallery 937 PNGs).
- PDF: Standard security handler decryption + linearized
  corpus. Encrypted PDFs (R2 RC4-40, R3/R4 RC4/AESV2
  AES-128 crypt filters incl. Identity strings, R5/R6
  AESV3 AES-256 with Algorithm 2.B) authenticate with the
  empty/user/owner password and are rewritten decrypted in
  memory only, so render, outline, search and forms read
  them like plain files; the status line reports
  `decrypted (RC4-128, R3)`-style provenance. Object
  streams behind xref streams decrypt too (contained
  strings are not individually encrypted), plaintext XMP
  metadata from pre-R4 producers survives, and a synthetic
  linearized fixture (linearization dict, first-page xref,
  hint stream, main xref with `/Prev` back) proves both
  xref sections merge. Independent corpus: committed
  Ghostscript 10.02 pdfwrite fixtures (R3-128 empty-user,
  R2-40 user-password; indirect `/Length`, plaintext XMP)
  — they caught a password-padding bug the synthetic
  fixtures were self-consistent through. Limits: no
  password prompt UI at the time (non-empty user password
  was a clear open error; `open_bytes_with_password` is the
  API; the prompt has since landed, see "PDF: masked
  password prompt UI end to end" below),
  PubSec/SubFilter unsupported, bake/sign still refuse
  encrypted originals, permission bits reported not
  enforced, R5/R6 validated against spec fixtures only
  (no Acrobat/qpdf producer on the VM). Light/Dark/Glass
  shots in `screenshots/apps/pdf/pdf-encrypted-*`
  (`CRABBY_PDF_SAMPLE=encrypted`; gallery 967 PNGs).
- Archive: 7z writing end to end. Core `SevenZipWriter` emits
  one solid folder (Copy, Deflate, or LZMA1 via core's own
  greedy encoder — literal/new-match only, no rep matches or
  optimal parsing, so ratios trail 7-Zip/liblzma; Archive-app
  and Explorer creation use the LZMA coder with Copy fallback
  when it would not shrink the folder), plain header,
  pack/folder/substream
  CRC-32s, UTF-16LE names, empty-stream/empty-file bits for
  empty files and directories, Windows attributes with the Unix
  mode in the high bits (libarchive layout). Wired into the
  Archive app Format cycle (ZIP/TAR/TAR.GZ/7Z), Explorer
  context menu + command palette ("Compress to 7Z", all i18n
  catalogs), and the agent `create_archive` format (`7z`).
  Round-trip tested through the app model and Explorer extract;
  header structure cross-checked against the libarchive
  fixtures and an independent Python parse (signature/start/
  header CRCs, raw-deflate payload). The LZMA encoder's output
  (`.lzma`, raw known-size, and the packed stream of a written
  7z) was decoded by Python's liblzma on the build VM; no
  external 7z/libarchive binary exists there, so a third-party
  7z reader opening the whole archive is not yet proven.
  (Timestamps landed in the create-model round below.)
- Explorer: Unix permissions editing completed end to end. The
  Properties rwx/setuid/setgid/sticky checkboxes already existed;
  they now sit on a core permissions API (validated 0000-7777,
  read-back after chmod, kernel-dropped bits reported instead of
  claimed), an editable octal field synced with the checkboxes
  (invalid octal blocks Apply), undo/redo for mode changes, and a
  disabled, explained state when the mode cannot be read instead
  of a fake 0000 grid. Windows keeps attribute checkboxes with an
  honest no-ACL note; other platforms say permissions editing is
  unsupported. Light/Dark/Glass screenshots in
  screenshots/file-explorer/properties/ (headless render scene
  `properties-permissions`; Linux VM only).
- Explorer: multi-select Unix permissions editing end to end.
  Properties on a multi-selection shows the aggregate
  rwx/setuid/setgid/sticky state per bit (all/some/none with
  indeterminate dash rendering in the own UI engine; mixed ->
  set for all -> clear for all -> restore the mix), common or
  "Various" owner/group, and an octal field that shows the mode
  only when uniform and otherwise a "mixed" placeholder under an
  "Octal mode (all items)" label (typing applies one mode to
  all readable items). Core gained `aggregate_modes` /
  `apply_bit_masks` / `apply_mode_batch` / `apply_uniform_mode`:
  all requested modes validated before anything is touched,
  per-item read-back, partial-failure and kernel-dropped-bit
  counts reported in the status line (never claimed as applied),
  unreadable items skipped and counted instead of folded in as
  0000. The whole batch is one undo/redo step
  (`UndoAction::ChmodBatch`, per-item prior modes, so a mixed
  selection restores exactly; a partial undo failure keeps its
  record for retry). Windows multi-selections show aggregate
  attributes disabled with the honest no-ACL note; other
  platforms say permissions editing is unsupported.
  Light/Dark/Glass screenshots in
  screenshots/file-explorer/properties/ (headless render scene
  `properties-permissions-multi` over real temp files at
  0644/0755/0600/2775; Linux VM only, no real-Windows proof for
  the aggregate attribute rendering).
- Agent: fixed a pre-existing compile break on main
  (`restore_queue` gained a `&Library` parameter in the media
  merge; the agent undo call site was not updated), which was
  failing `cargo check -p crabby-agent` before this round.

- Archive: GUI password prompt end to end (masked modal,
  wrong-password retry with attempt count, cancel with honest
  per-action status) wired into header-encrypted 7z open,
  encrypted-entry preview/extract, and integrity test; password
  used once, scrubbed, never retained/logged/persisted, so the
  next encrypted operation prompts again. One password per
  operation; headless Light/Dark/Glass shots in
  `screenshots/apps/archive/archive-password*.png`.
- Calendar: VALARM `REPEAT`/`DURATION` modelled (RFC 5545):
  initial + repeat firings for relative, absolute, and
  recurring alarms, ICS round-trip incl. `REPEAT:0`, invalid
  combos warn and fire once, caps 1000 repeats / 10 leap-year
  interval, persistence lossless, Upcoming Reminders lists
  each firing. GUI new/edit form now creates, edits, and
  clears the schedule (Repeat count row: typed or stepped,
  blank = off/clear, `0` kept for ICS round-trip; Repeat
  every row: typed amount + seconds/minutes/hours/days/weeks
  unit, imported intervals decomposed losslessly), with live
  hint/validation against the same caps (1000 repeats,
  10 leap-year interval) and save refused on an invalid
  schedule; persistence + ICS export round-trip tested.
  Limits: only the form's one relative reminder is editable
  this way — an absolute reminder's repeat schedule is still
  preserved untouched, not GUI-editable.
- Browser: border-radius clip shaping: shorthand/longhands
  incl. logical, slash elliptical radii, percentages, spec
  corner-overlap scaling, rounded background/border ring, and
  rounded overflow clips (hidden/auto/scroll/clip, one-axis,
  nested, inline-block, root-propagated hidden, replaced/
  control content) with 1px AA in the render painter. Limits:
  GPU recording mode degrades rounded clip to rect scissor,
  max 4 rounded clip shapes, plain inline backgrounds still
  unpainted (pre-existing).
- Media: MP4/M4A ISOBMFF probe demux (brands, mvhd/trak/
  stsd codec entries incl. esds-resolved AAC type/rate/
  channels, avc1/hvc1, alac/fLaC/dOps, text tracks, ilst
  metadata + cover, chpl chapters, faststart/fragmented
  detection, seek-walk path probe for moov-at-end, corrupt
  boxes refused by name, fuzz-tested no-panic). Wired into
  library/track/video probing; AAC/ALAC/video decoding stays
  an honest named stub. Cross-checked against ffmpeg/ffprobe
  files on the VM.
- Browser: zlib preset dictionaries (RFC 1950 FDICT) in the
  browser's own inflate (`crates/crabby-browser/src/gzip.rs`).
  The FDICT flag and 4-byte DICTID are parsed
  (`zlib_preset_dictionary_id` lets a caller look a dictionary
  up by ID), `unzlib_with_dictionary` verifies the supplied
  dictionary's Adler-32 against the DICTID before decoding and
  seeds the sliding window with its last 32 KiB (history, not
  output: it does not count against the output cap), and
  `inflate_with_dictionary` does the same for raw DEFLATE.
  Absent or mismatched dictionaries are honest errors naming
  the required DICTID, and the `deflate` content-encoding path
  (`decode_content_encoding_with_dictionary`) reports them
  as-is instead of masking them behind the raw-DEFLATE
  fallback. CINFO over 7 is now refused; a smaller declared
  window does not shrink the history. Fixtures are Python
  zlib `zdict` streams (back-references into the dictionary,
  stored-block FDICT, small-window CINFO=1, a 48 KiB dictionary
  whose DICTID covers the whole dictionary while only its
  tail seeds the window, raw DEFLATE with dictionary) plus a
  spec-built empty-dictionary FDICT stream. Limits: the HTTP
  fetch path has no dictionary source — nothing negotiates a
  shared dictionary, so an FDICT response body still fails
  there, now naming the DICTID it needs; the render crate's
  PNG/PDF inflate still refuses preset dictionaries (those
  formats carry no dictionary to supply). No UI surface
  changed, so no new screenshots.
- Media: MP4/M4A embedded subtitle cue extraction from the
  sample tables (`stts`/`ctts` timing, `stsz`/`stz2` sizes,
  `stsc` chunk mapping, `stco`/`co64` offsets, `elst` edit
  mapping incl. empty edits/clipping/repeats/rate scaling).
  `tx3g` (mov_text; length prefix + `styl`-style modifier
  atoms stripped, UTF-8/UTF-16-BOM), QuickTime `text`,
  `wvtt` (`vttc`/`payl`, `vtte` gaps) and `stpp` (TTML `<p>`
  text, `begin`/`end`/`dur` as sample offsets, entities/
  `<br/>` handled) extract into the same cue sheet/overlay
  surface as Matroska cues; subtitle menu labels and
  `--probe` report extracted vs not-extracted honestly.
  Corrupt sample tables are refused by name (count
  mismatches, missing/duplicate tables, bad `stsc` runs),
  samples past EOF are dropped + flagged truncated, and
  extraction is fuzz-tested no-panic. Cross-checked against
  an ffmpeg-generated mov_text MP4 pinned as a fixture
  (exact cue times/text vs ffprobe + SRT round-trip).
  Limits: `c708` CEA-708 captions are a named skip, generic
  `sbtl`/`subt` entries are not guessed, tx3g/TTML styling
  is stripped not rendered, TTML ancestor timing is not
  applied, and legacy MacRoman QuickTime text is dropped.
- Media: fragmented-MP4 subtitle samples and CEA-608
  closed captions. `moof`/`traf` samples extract for every
  supported subtitle entry (`tfhd` defaults/base-data-offset
  incl. default-base-is-moof and the implicit first-traf/
  previous-traf rule, `tfdt` decode clock with continuation
  when absent, `trun` runs incl. continue-after-previous-run
  and version-1 composition offsets, `mvex`/`trex`
  defaults; hybrid table+fragment samples merge, edit list
  applies, an init segment alone yields zero cues not a
  skip). QuickTime caption tracks (handler `clcp`, entry
  `c608`, also entry `clcp`) decode CEA-608 from `cdat`
  (CC1; `cdt2`/CC3 when no `cdat`) in pop-on, roll-up and
  paint-on modes on the 15x32 grid (PAC row/indent, mid-row
  spacing, tab offsets, BS/DER, doubled-control suppression,
  basic/special/extended character sets) into the same cue
  sheet/overlay surface; cue boundaries follow EOC/EDM/CR
  as displayed, attributes are dropped to plain text.
  Corrupt fragments in an extracted track are refused by
  box name, in other tracks warned + skipped; truncated
  trailing `moof` is flagged with earlier cues kept.
  Synthetic spec-built fixtures only (no encoder on the VM
  writes fragmented subtitles or `c608` tracks), plus
  truncation/mutation no-panic sweeps over both shapes.
  Limits: CEA-708 (`c708`/`ccdp`) is not decoded, CEA-608
  second channel/XDS/text mode are skipped with a warning,
  a first `trun` without `data-offset` cannot be located
  and is refused by name, and fragment samples with no
  declared duration get an unknown cue end. No UI surface
  changed (existing subtitle menu/overlay), so no new
  screenshots.

- Archive: create-model timestamps end to end. `CreateItem`
  carries `modified_unix` (whole Unix seconds, pre-1970 kept
  negative), filled from the source file/directory by the queue
  expansion the Archive GUI and agent `create_archive` share;
  Explorer compress supplies it for ZIP/TAR.GZ/7Z alike (TAR.GZ
  already did). Writers: ZIP DOS date/time (clamped to
  1980..2107, 2-second floor) plus an Info-ZIP extended
  timestamp extra field (0x5455, both headers) when the time
  fits signed 32-bit seconds, so odd seconds and pre-1980 times
  survive exactly and the reader prefers UT over DOS; TAR/
  TAR.GZ mtime field (pax record beyond the octal range, so
  negative/far-future times survive); 7z FilesInfo MTime
  property with a defined-bitset (unknown/pre-1601 entries stay
  undefined, no fabricated epoch). Unknown times: ZIP writes
  the DOS epoch, TAR mtime 0, 7z no MTime. Deterministic
  fixed-instant round-trip tests per format (dir/file/empty,
  odd second, 1960, year 2112 clamp, unknown), queue/agent/
  Explorer paths tested with set mtimes, and written ZIP/TAR
  cross-read by Python `zipfile`/`tarfile` on the VM. Limits:
  whole seconds only (no sub-second), extraction does not yet
  restore mtimes to disk, the gzip wrapper header mtime stays
  0, and no third-party 7z reader exists on the VM to verify
  the MTime property externally.

- Explorer: Windows NTFS ACL editing model + Properties surface.
  Core `ntfs_acl` models DACLs platform-independently (canonical
  SIDs, allow/deny ACEs, generic/specific masks, Explorer rights
  presets, OI/CI/NP/IO/ID inheritance flags, protected and
  null-vs-empty DACL distinction, canonical ordering, duplicate
  merging, effective-rights computation, SDDL DACL round-trip)
  with validation that blocks Apply on errors (zero/unknown
  rights or flags, inheritance modifiers without an inherit flag,
  inheritance flags on a file, oversized ACL) and warns on
  lockout shapes (deny-Everyone-full, empty/null DACL, allow/deny
  overlap, non-canonical order). The OS path is cfg(windows):
  `GetNamedSecurityInfoW` read (principal names via
  `LookupAccountSidW`; unmodelled ACE types such as object/
  callback/audit ACEs refuse the read instead of being dropped on
  rewrite), `SetNamedSecurityInfoW` write of explicit entries
  only in canonical order with the protected/unprotected flag,
  then read-back; account-name resolution via
  `LookupAccountNameW`. Non-Windows returns honest Unsupported
  after validation. Properties on Windows replaces the no-ACL
  note with the DACL editor (entry list, add-by-name-or-SID,
  allow/deny + preset + inheritance cycling, remove, protected
  toggle, inherited rows disabled, multi-selection explained as
  single-item); Unix keeps the mode grid plus a Windows-only ACL
  note, and the headless `properties-ntfs-acl` scene renders the
  same surface disabled over labelled sample entries. Limits:
  DACL only (no owner/group/SACL editing), no arbitrary
  special-permissions mask editor beyond presets/custom display,
  3 visible rows on Windows (selection window + arrow keys), and
  no real-Windows proof — the Windows path is compile-checked
  for x86_64-pc-windows-gnu and the model/UI are unit-tested and
  screenshot-verified on the Linux VM only. Light/Dark/Glass in
  screenshots/file-explorer/properties/ (gallery 967 PNGs).

- Backup: empty directories are recorded in the snapshot
  manifest (`empty-dir` records, incl. nested empties, empty
  source root, and dirs whose only content was excluded),
  verified, compared, and restored plan-first (a blocking
  file/symlink blocks the whole restore, never deleted or
  followed); pre-existing manifests parse byte-identically.
  Job list pages past three jobs. Light/Dark/Glass in
  `screenshots/apps/backup/backup-jobs-paging-*.png`.
- Browser: JS regex named capture groups `(?<name>...)`,
  `\k<name>` backreferences (forward refs, Annex B literal
  `\k` without named groups), variable-length atomic
  lookbehind, `match.groups`, `$<name>` replacement and the
  groups replacer argument, under the shared step budget.
  Limit at the time: lookahead remained a labelled
  SyntaxError (closed below, round 3).
- Browser: CSS `contain` parsing (none/strict/content/size/
  inline-size/layout/style/paint, invalid dropped whole, not
  inherited) with layout/paint/size containment and
  contain-intrinsic-size placeholders; any active containment
  on html/body disables body overflow/background propagation
  (closing the earlier "`contain` is not parsed" limit).
  Light/Dark/Glass `apps/browser/browser-contain-*.png`.
- Calculator: multi-function graphing, up to 4 functions
  y1..y4 with per-slot colour/visibility/selection, presets,
  trace/analysis following the selection, numerically
  computed pairwise intersections (markers + list), curves
  broken at asymptotes; graphing shots recaptured in place.
- Mail: on-demand single-part re-fetch for metadata-only
  (oversized) attachments: recorded MIME section/encoding
  (legacy imports discovered + backfilled), read-only EXAMINE
  with UIDVALIDITY check, `UID FETCH BODY.PEEK[<section>]`
  in 1 MiB chunks under a 64 MiB decoded cap, strict transfer
  decoding, declared-size check, background GUI fetch to
  Downloads, honest offline/auth/server failures. Mock-server
  tested; no real IMAP server proof.
  Light/Dark/Glass `apps/mail/mail-attachment-refetch-*.png`.
- Store: GUI rollback confirmation + data-risk flow; rollback
  offered only when planner-eligible modulo explicit
  confirmation and data-risk acknowledgement (both bound to
  the exact candidate), execution re-plans and installs the
  signature-verified artifact via the shared verified path.
  Preview/demo never executes or persists.
  Light/Dark/Glass `apps/store/store-rollback-*.png`.
- Terminal: bracketed paste (DECSET 2004) per pane in the
  shared model (embedded terminal included); embedded paste
  markers stripped repeatedly so a crafted clipboard cannot
  close the bracket early; non-bracketed paste keeps the
  sanitized path + multi-line warning. Font zoom 9-28pt
  persisted in the session file (on by default in the per-OS
  config dir, relocatable/disableable; QA renders never touch
  the real file). Light/Dark/Glass
  `apps/terminal/terminal-bracketed-paste-*.png`.
- Image Viewer: own pure-Rust baseline JPEG export encoder
  (ITU T.81/JFIF, Annex K tables, 4:2:0 default, 4:4:4 +
  restart markers in API, quality 1-100, alpha flattened on
  white), format-cycle + quality chip in Edit. Validated by
  own-decoder PSNR round-trip plus PIL/libjpeg and ffmpeg
  decode on the VM. Light/Dark/Glass
  `apps/image-viewer/viewer-edit-jpeg-*.png`.
- Text Editor: snippet regex transforms
  `${VAR/regex/format/flags}` / `${1/...}` on an own bounded
  Pike VM (no new deps): capture refs, upcase/downcase/
  capitalize/camelcase/pascalcase/snakecase/kebabcase,
  conditionals. Limits: tabstop transforms use the initial
  default/choice value, expansion is one-shot (not live
  while typing), malformed/unsupported transforms stay
  literal with a warning.
- Archive: RAR4 (1.5-4.x) stored-entry listing/extraction
  with CRC-32 verification, zip-slip-safe extraction and
  bomb budget (RAR5 stored already existed); 64-bit sizes,
  DOS + extended-time mtimes, encoded-Unicode/UTF-8 names,
  Unix modes, symlink entries listed never created, SFX
  stubs. Limits: compressed, encrypted and split-volume
  RAR entries are honest Unsupported; no RAR writing.
- Media: ADTS AAC frame index + AudioSpecificConfig parser
  (MPEG-2/4, profiles, channel configs incl. 7.1/PCE, CRC,
  VBR fullness, resync with next-frame confirmation,
  truncated-tail/format-change accounting, seek cues; SBR/PS
  extension parsing). Limit: decoder is indexed-only and
  honest about it (`decodable()` false; Huffman/IMDCT/
  filterbank synthesis not implemented), so AAC audio still
  does not play.
- Media: CEA-708 caption decoding from MP4/MOV `c708`
  tracks (pure-Rust DTVCC: cc_data triplets, packets,
  service blocks incl. extended services, window/pen
  commands, G0-G3 text) into the embedded cue sheet from
  sample tables and fragmented `moof` samples with edit-list
  mapping, closing the earlier `c708` named-skip. Limits:
  CEA-608 compatibility triplets, non-selected services and
  unimplemented extension commands are counted + warned, not
  merged/rendered; Matroska has no CEA-708 CodecID, so
  carriage is MP4/MOV-only.
- Explorer: drag-out typed support/outcome
  (Started / Unsupported with reason / Rejected) across
  X11 XDND, Wayland `wl_data_device` (drag-source model,
  action negotiation, pre-v3 send-then-cancelled reads as
  accepted) and macOS; specific reasons instead of a bare
  "not supported" (missing manager/seat/serial distinguished).
  Limits at the time: copy-only everywhere, no Wayland
  drag icon, Windows drag-out still unimplemented
  (closed below, round 3), no real-compositor/Windows/
  Mac proof.
- PDF: masked password prompt UI end to end (modal in
  Light/Dark/Glass, wrong/empty retry with attempt count,
  cancel leaves document untouched, non-password failures
  close with the real reason, password used once, scrubbed,
  never retained/logged/persisted), closing the earlier
  "no password prompt UI" limit. Limit: typed text submits
  as UTF-8 (spec encoding for R5/R6; legacy R2-R4 non-ASCII
  PDFDocEncoding passwords may differ).
  Light/Dark/Glass `apps/pdf/pdf-password-*.png` +
  `pdf-password-error-*.png`.
- Task Manager: honest network/disk I/O counters: rates are
  `Option` end to end (None = sampling/unavailable,
  Some(0) = measured idle), per-source availability
  (available / unsupported platform / unreadable), malformed
  /proc rows dropped whole, PSI absence is None not 0%,
  manual refresh divides by real elapsed time, cumulative
  kernel totals shown. Unsupported/sampling render states
  added; resource shots recaptured + unsupported trio
  (Task Manager 21 shots). Limit: non-Linux platforms still
  have no I/O counter source, now shown honestly instead of
  fake 0 B/s.
- Core: fixed the pre-existing clippy `never_loop` error in
  `crates/core/src/sftp.rs` (channel-open loop that never
  looped is now a block expression); `cargo clippy -p
  crabby-core` passes with warnings only.

- Mail: IMAP QRESYNC quick resync (RFC 7162):
  `ENABLE QRESYNC`, `SELECT (QRESYNC (...))` returning
  `VANISHED (EARLIER)` + changed-flag FETCH, and
  `CHANGEDSINCE ... VANISHED`; IDLE sessions enable QRESYNC
  best-effort so expunges arrive as VANISHED (stable UIDs)
  instead of shifting EXPUNGE sequence numbers, with
  EXPUNGE kept when the server refuses. Mock-server tested;
  no real IMAP server proof. Limits: seq-match-data is never
  sent (known-UIDs form, omitted past the UID-set cap, when
  the server then reports every expunge since the modseq).
- Calendar: full VTIMEZONE observance expansion — custom
  TZIDs (e.g. Outlook Customized Time Zone) now resolve:
  STANDARD/DAYLIGHT observances with DTSTART/RRULE/RDATE/
  EXDATE onsets, second-precision TZOFFSETFROM/TO,
  transition expansion incl. southern-hemisphere
  year-spanning DST and pre-first-onset offsets, wall
  resolution with RFC 5545 gap/overlap policies, per-
  occurrence offsets for recurring events, import pre-scan
  (definition authoritative, invalid observances warn and
  fall back, duplicate TZIDs keep last with warning),
  export re-emitting each referenced definition once, and
  persistence of definitions per TZID (missing record is a
  strict load error). Limits: RRULE parts outside the
  supported subset (BYSETPOS etc.) keep DTSTART/RDATE
  onsets only with a warning; embedded IANA zones still
  export as bare TZID without a synthesized VTIMEZONE.
- Text Editor: folding depth — bracket folds (`{}`, `[]`,
  `()`; strings/comments skipped, mismatched closers
  recover), indentation (Python/YAML/plain text), Markdown
  headings, region markers and vim `{{{`/`}}}`; fold/unfold
  all, fold-level and recursive chords; fold state per
  tab/file persisted in the session and re-anchored by
  start-line fingerprint; vertical caret movement steps
  over folded lines, find/go-to-line/outline unfold
  ancestors, find/replace-all report matches inside folded
  blocks instead of acting silently. Lexical, not a parser.
  Light/Dark/Glass `apps/text-editor/editor-folding-*.png`.
- Task Manager: Windows process sampler —
  `platform::process_sampler` parses
  `NtQuerySystemInformation` SystemProcessInformation
  snapshots (pid/ppid/image/CPU times/working set+private
  bytes/threads/handles/session/base priority/I-O counters,
  per-thread suspended/running counts) with a pure
  bounds-checked 32/64-bit parser unit-tested on Linux with
  synthetic buffers; corrupt snapshots error instead of
  inventing rows. Windows FFI resolves the entry point from
  ntdll at call time, grows the buffer on
  STATUS_INFO_LENGTH_MISMATCH (capped), reads per-core
  times/GlobalMemoryStatusEx/uptime; off Windows it refuses
  honestly. Wired via explicit SamplerKind (Linux /proc,
  Windows NT, Unsupported-labelled), failures surface as
  `sampler_error`, suspended maps to Stopped so the toggle
  offers Resume, no fabricated user/cmdline/load/swap.
  Processes shots recaptured in place. Compile-checked for
  x86_64-pc-windows-gnu; no real-Windows run yet, and
  non-Linux network/disk I/O counter sources remain open.
- Browser: JS regex lookahead `(?=...)` / `(?!...)` with
  atomic capture semantics (positive commits its body's
  first success and captures persist, negative probes
  discard captures, bodies evaluate forwards even nested
  in lookbehind), quantifiable lookahead under RepeatMatcher
  rules (per-iteration capture clearing, optional empty
  iterations rejected), shared step budget covering
  assertion probes. Closes the earlier "lookahead is a
  labelled SyntaxError" limit.
- Terminal: sixel graphics (DCS q) in the shared VT grid
  and both renderers (standalone + embedded pane): RGB+HLS
  palette, raster attributes, repeat, band CR/LF, P2
  transparency; placements anchor to their line, scroll
  into scrollback, save/restore with alt screen, erase with
  ED. Bounded (4 MiB DCS payload, 4096x4096/2 Mpx per image
  clipped, 16 placements/4 Mpx retained). Limits: Kitty APC
  / iTerm2 OSC 1337 and non-sixel DCS payloads are consumed
  as string sequences, not rendered; no DA/XTWINOPS
  capability replies yet. Light/Dark/Glass
  `apps/terminal/terminal-sixel-*.png`.
- Explorer: Windows OLE drag-out — `platform::windows_drag`
  pure CF_HDROP/FileGroupDescriptorW encoders, effect
  negotiation, and real COM objects (IDataObject,
  IDropSource, IEnumFORMATETC) compiled on every OS and
  unit-tested on Linux; only HGLOBAL allocation and the
  modal DoDragDrop driver are cfg(windows). Copy only,
  matching X11/Wayland/macOS; OleInitialize on the window
  thread, honest unsupported if it fails. Closes the
  earlier "Windows drag-out unimplemented" limit.
  Compile-checked for x86_64-pc-windows-gnu; no
  real-Windows drop tested yet.
- Media: ALAC-in-MP4/M4A magic-cookie parse
  (`ALACSpecificConfig` frame length/bit depth/Rice
  parameters/channels/max frame bytes/average bitrate/
  sample rate, optional `chan` layout, legacy `frma`
  wrapping) plus sample-table per-frame index (offset/size/
  chunk, `stts` durations, exact coded sample count,
  seek cues, truncation and table/config-mismatch
  reporting). Indexed-only: audio-only ALAC opens with
  `decodable()` false and an honest synthesis-gap error, no
  fake PCM (like ADTS AAC). Synthesis (Rice/Golomb, LPC,
  matrixing), edit-list/gapless trimming and fragmented-MP4
  ALAC indexing remain named limits.
- Backup: content-addressed chunk deduplication replacing
  hard-link incrementals — gear-hash content-defined
  chunking (16 KiB min/256 KiB max), SHA-256-addressed
  per-job chunk store, manifest chunk references,
  verify/restore assembled and hash-verified through the
  store, legacy plain manifests byte-compatible, GC
  plan-first and fail-closed (`--gc-plan`/`--gc-execute`,
  never implicit, retention deletes no chunks, refuses on
  `.partial-` snapshots). Limits: dedup is per job (same
  content in two jobs stored twice), no inter-process lock
  against GC during a same-job backup.
- Office: ODS spreadsheet writing end to end — `export_ods`
  writes a real ODF package (stored-first mimetype,
  manifest, content.xml with automatic cell/column styles,
  data styles, typed cells, OpenFormula `of:` conversion
  with cached values, merged-cell spans + covered cells,
  column widths, repeated empty rows/columns; styles/meta/
  settings with active table); Sheets Export writes .xlsx
  and .ods. Sheet gains a merges model (merge/unmerge,
  undo, own format, insert/delete/sort handling); the ODS
  reader imports spans as merges, column widths, right
  alignment, error cells and style-only cells. Verified by
  importer round-trip + package validation in unit tests
  and LibreOffice headless recalculation on the VM.
  Limits: no merge/unmerge GUI yet, .xlsx export does not
  emit merges, no .pptx/.odt/.odp writing (see
  crates/crabby-office/GAPS.md).
- Archive: split-volume RAR stored-entry extraction
  (RAR4+RAR5) — volume-set facts (RAR5 main/end flags and
  0-based volume number, RAR4 MHD_VOLUME/EARC_NEXT_VOLUME),
  split fragments merged into logical entries with
  continuity validation, stored entries reassembled across
  volumes with CRC-32 verification; sibling sequencing by
  name (.partN.rar zero-padding preserved, legacy .rar/.rNN,
  plain-.rar first volume falling back to .part2.rar),
  opening any volume loads the set from the first, missing
  volume is `ArchiveError::MissingVolume` naming the
  expected file; caps 4096 volumes / 512 MiB in memory;
  zip-slip and bomb-budget pre-checks kept. Wired into the
  Archive app/agent and Explorer archive browsing/extract.
  Limits: compressed and encrypted split entries list
  merged and stay Unsupported; spec-built fixtures only
  (no rar/unrar binary on the VM); no RAR writing.
- PDF: hybrid-reference `/XRefStm` merge precedence +
  linearized validation — stream entries now win over the
  classic table within one revision in all three parsers
  (scan, decrypt, render), a newer incremental revision
  still wins over both, render records Free entries and
  rejects unknown xref-stream entry types, `/Prev` followed
  after the merge. Linearized module validates the Annex F
  dictionary (first object within 1024 bytes, /L, /H hint
  bounds, /O//E//N//T, /T locating the main table,
  startxref, single-subsection tables, first trailer
  /Prev) with honest warnings that never block opening;
  sections the xref chain never reaches are recovered
  through the dictionary with a warning; encrypted
  linearized files validate the original bytes. Spec-built
  fixtures validated with poppler. Limits: hint-stream
  contents are not decoded or validated (placeholder hint
  tables warn), producer corpus still owed (see Remaining).
- PDF: LibreOffice producer corpus fixture. A real
  LibreOffice 24.2.7.2 Writer PDF 1.7 (tagged, subset
  TrueType fonts with ToUnicode, outline, link annotation,
  structure tree, UTF-16BE metadata; headings, table,
  hyperlink, Unicode, page break) is pinned at
  `crates/crabby-pdf/tests/fixtures/libreoffice-producer.pdf`
  and cross-checked against poppler 24.02
  (`pdfinfo`/`pdftotext`): title/author, 2 pages, A4,
  outline titles with page destinations, per-page text
  (table cells, link text, café/€42), and non-blank
  rendering of both pages. It exposed two real scan-layer
  bugs, both fixed: indirect references butt-joined to the
  next token (`61 0 R/Last`, `/Contents 2 0 R>>`) parsed as
  no reference (empty outline, no page text), and an
  indirect `/Length 3 0 R` treated as a 3-byte stream
  length. Limits: one producer, unencrypted, classic xref
  table (no object/xref streams), no form fields; Acrobat/
  qpdf corpus, AES-256 R6 producer file, and hint-stream
  decoding remain in Remaining #3. No UI surface changed,
  so no screenshots.

## Closed 2026-12-16 (core-suite round 4)

- Media: ALAC PCM synthesis — Rice/Golomb entropy decoding,
  LPC prediction, stereo matrixing/unmatrixing; full decode
  verified lossless (sample-exact) against ffmpeg-encoded
  fixtures (mono 24-bit, stereo 16-bit, 5.1 16-bit, silence).
  Closes the round-3 "indexed-only, synthesis missing" limit.
  Edit-list/gapless trimming and fragmented-MP4 ALAC indexing
  remain named limits.
- Media: AAC synthesis filterbank (`aac_synth`) — inverse
  quantization/dequantizer, IMDCT, sine/KBD windows, all four
  window sequences, overlap-add, perfect-reconstruction
  tested. Still indexed-only: Huffman spectral/scalefactor
  decoding and the TNS/PNS/MS tools feeding the filterbank
  are missing, so no AAC PCM is claimed yet.
  Light/Dark/Glass `apps/media/media-aac-synth-*.png`.
- Archive: extraction restores entry modification times to
  disk (files and directories, applied after contents are
  written); restore failures are reported as warnings rather
  than failing the extraction or passing silently. Wired in
  core, the Archive app/agent, and Explorer extract.
  Light/Dark/Glass `apps/archive/archive-mtime-restore-*.png`.
- PDF: linearized hint-stream decode/validation — page-offset
  and shared-object hint tables are decoded and checked
  against the document (bounds, counts, offsets), with honest
  warnings that never block opening. Closes the round-3
  "hint contents not decoded" limit; an Acrobat/qpdf
  producer corpus is still owed (see Remaining).
- Terminal: Kitty graphics protocol (APC `G`) on the sixel
  placement model — transmit/display/delete, chunked
  payloads, placements anchor/scroll/erase like sixel — plus
  DA/DSR capability replies. iTerm2 OSC 1337 is still
  consumed, not rendered. Light/Dark/Glass
  `apps/terminal/terminal-kitty-*.png`.
- Task Manager: Windows network/disk I/O counter source —
  `platform::system_io` reads `GetIfTable2` interface
  counters and `IOCTL_DISK_PERFORMANCE` disk counters behind
  the same sampler surface as Linux; macOS remains honestly
  unsupported. Resource shots recaptured in place.
  Compile-checked for windows-gnu; no real-Windows proof yet.
- Explorer: NTFS ACL special-permissions editor — arbitrary
  access-mask editing beyond presets/custom display in
  Properties (per-right toggles synced with the mask),
  closing the earlier named limit. DACL only still (no
  owner/group/SACL editing); no real-Windows proof yet.
  Light/Dark/Glass
  `file-explorer/properties/properties-ntfs-acl-special-*.png`
  (properties-ntfs-acl recaptured in place).
- Office: Slides `.pptx` export — real OOXML presentation
  package (slides, layouts/masters, text, shapes) written
  from the Slides model; verified by importer round-trip and
  LibreOffice headless opening/rendering on the VM. No
  .odt/.odp writing yet (see crates/crabby-office/GAPS.md).
  Light/Dark/Glass `apps/office/office-slides-pptx-export-*.png`.
- Calendar: absolute-reminder GUI editing — create/edit
  `VALUE=DATE-TIME` reminders in the event form, including
  repeat editing and converting between relative and
  absolute triggers. Light/Dark/Glass
  `apps/calendar/calendar-absolute-gui-edit-*.png`.
- Backup: per-job inter-process lock — backup/GC take an
  exclusive per-job lock so GC cannot run during a same-job
  backup (or vice versa); stale locks are broken only
  explicitly, never implicitly. Closes the round-3 named
  limit; dedup remains per job.
- Browser: CSS `:has()` relational pseudo-class in selector
  matching (descendant/child/sibling relative selectors).
  `apps/browser/browser-cssmedia-*.png` recaptured in place.
- Mail: IMAP CONDSTORE — capability detection, `ENABLE
  CONDSTORE`, and `UNCHANGEDSINCE` conditional flag stores
  at the protocol layer. Local flag changes are not yet
  pushed through it; that wiring is the next slice.

## Closed 2026-12-16 (core-suite round 5)

- Archive: compressed RAR5 entry decoding (LZSS + Huffman +
  filters) in core, wired through the Archive app. Closes the
  compressed-RAR5 gap; RAR4 compressed, solid archives and
  encrypted RAR entries remain honest Unsupported, and there
  is still no RAR writing (see Remaining #2). No UI surface
  changed, so no new screenshots.
- Media: AAC Huffman spectral/scalefactor decoding
  (`aac_spectral` + normative ISO/IEC 14496-3 `aac_tables`):
  raw_data_block elements (SCE/CPE/LFE, FIL/DSE skip),
  ics_info with short-window grouping, section data,
  differential scalefactors incl. noise-energy and
  intensity-position accumulators, spectral Huffman tuples
  with sign bits and the codebook-11 escape, pulse data and
  mid/side stereo applied in the dequantized domain, feeding
  the round-4 filterbank. Proven on synthetic spec-syntax
  blocks plus ffmpeg AAC-LC ADTS fixtures (stereo 44.1 kHz,
  mono 32 kHz) decoding to reference PCM (RMS/peak match).
  Limits: TNS filtering, PNS noise generation and
  intensity-stereo reconstruction are parsed and flagged
  (`unapplied_tools`), not applied; coupling/PCE/Main
  prediction/LTP/SSR gain control are honest Unsupported;
  `AacDecoder` stays indexed-only until those tools and
  playback wiring land, so AAC audio still does not play.
  Light/Dark/Glass `apps/media/media-aac-huffman-*.png`.
- Media: HE-AAC SBR stage-1 parsing (`aac_sbr`):
  `sbr_extension_data` in fill elements (EXT_SBR_DATA /
  EXT_SBR_DATA_CRC, CRC located not verified), header with
  extra-1/extra-2 spec defaults, SCE/CPE data-extra and
  coupling, full `sbr_grid` for FIXFIX/FIXVAR/VARFIX/VARVAR
  (borders, transient pointer, per-envelope freq_res) and
  `sbr_dtdf`, attached to `AacRawDataBlock` and flagged in
  `unapplied_tools.sbr`. Synthetic spec-syntax tests only:
  no HE-AAC encoder on the VM (ffmpeg native AAC is
  LC-only, no libfdk/faac), so a real encoder fixture is
  still owed. Limits: inverse filtering, envelope/noise
  Huffman data, sinusoidals, PS extension container,
  master band tables and QMF reconstruction not parsed or
  applied; no HE-AAC PCM claimed, AAC stays indexed-only.
  No UI surface changed, so no new screenshots.
- Mail: SMTP PIPELINING (RFC 2920), CHUNKING/BDAT
  (RFC 3030), SIZE (RFC 1870) and 8BITMIME (RFC 6152) at the
  protocol layer: pipelined MAIL+RCPT envelope with reply
  draining on MAIL failure, BDAT exact byte-count chunks
  (auto over 256 KiB when CHUNKING is advertised), SIZE
  pre-flight refusal + `SIZE=` parameter, `BODY=8BITMIME`
  for non-ASCII raw messages, RFC 3463 enhanced code on the
  receipt. Mock-server tested. Limits: BDAT chunks are
  stop-and-wait; no BINARYMIME/SMTPUTF8/DSN.
- Browser: fetch init + FormData/Headers/URLSearchParams —
  `fetch(url, init)` with method/headers/body/redirect
  (follow/manual/error), string/URLSearchParams/
  FormData-multipart bodies, forbidden-header/CRLF
  sanitization, non-2xx resolves, HTTP cache bypassed; real
  `Response` (ok/status/statusText/url/redirected/headers/
  text/json/clone/bodyUsed, Set-Cookie filtered from script,
  GET/HEAD body rejects) and entry-list
  Headers/FormData/URLSearchParams incl. `FormData(form)`
  from live DOM controls. Light/Dark/Glass
  `apps/browser/browser-fetch-*.png`.
- Office: Slides `.odp` export — real ODF package from the
  Slides model (stored-first mimetype, manifest, 16:9
  content.xml with deduplicated automatic styles, shapes in
  z-order, placeholder classes, slide backgrounds, speaker
  notes, bar charts expanded into labelled shapes as in
  .pptx); importer reads back rounded-rect corner radius,
  arrow presets, line endpoint geometry, stroke width,
  fill/stroke none switches and drawing-page backgrounds.
  Verified by importer round-trip and LibreOffice headless
  ODP->PDF rendering / ODP->PPTX re-save keeping notes.
  Limits: no .odt writing yet, no editable chart object.
  Light/Dark/Glass `apps/office/office-slides-odp-export-*.png`.
- Notes: keyboard + AT-SPI accessibility wiring, closing the
  Notes a11y gap on the Clock pattern (SuiteA11y): semantic
  hit registry in Tab order with name/role/selected/checked
  state, Tab/Shift+Tab traversal with visible focus ring,
  roving-group arrows with selection following focus,
  Enter/Space plus AT Action/EditableText/Selection commands
  routed through the same activate path as pointer clicks,
  tree published to the AT-SPI bridge on Unix, high-contrast
  palette honoured. Not verified with a real screen reader.
  Light/Dark/Glass `apps/notes/notes-a11y-focus-*.png`.
- Clipboard: keyboard + AT-SPI accessibility wiring on the
  Clock/Notes pattern (SuiteA11y, issue #9): every control
  registers name/role/selected/checked/disabled state (theme
  radios, capture, Watch toggle, filter list, manual-add and
  search text fields, entry list with pin/copy buttons,
  detail actions, transform row, insights overlay; sensitive
  entries named by masked preview only), Tab/Shift+Tab
  traversal with visible focus ring, roving-group arrows with
  selection following focus, Alt+C/W/F/I mnemonics,
  Enter/Space plus AT Action/EditableText/Selection commands
  routed through the same activate path as pointer clicks,
  tree published to the AT-SPI bridge on Unix, high-contrast
  palette honoured. Legacy Ctrl+F/T/U/P, Up/Down selection
  and Enter-copy preserved. Not verified with a real screen
  reader. Light/Dark/Glass
  `apps/clipboard/clipboard-a11y-focus-*.png`.

- Archive: RAR5 AES-256 decryption for stored entries and
  encrypted headers (worker branch `agent/rar-encrypted-headers`).
  File encryption records parsed (KDF count, salt, IV, password
  check value, tweaked-checksum flag); PBKDF2-HMAC-SHA256 chain
  derives the AES key (2^kdf rounds, capped at 2^24), hash key
  (+16) and check value (+32, XOR-folded), verified against the
  hashcat mode-13000 example; AES-256-CBC over the audited
  foundation block cipher; tweaked CRC-32 verified via
  HMAC-SHA256; split stored ciphertext reassembles across
  volumes before decrypting. Encrypted headers (clear IV +
  padded CBC header per block) list/read/extract with a
  password and refuse password-required without one; wrong
  passwords fail on the check value, never garbage. Wired
  through Archive app `*_with_password` open/read/preview/
  test/extract with prompt-on-decryptable only. Fixtures
  generated independently (Python hashlib PBKDF2/HMAC +
  openssl AES-256-CBC, non-ASCII UTF-8 password, tweaked CRC,
  compressed+encrypted neighbour, header-encrypted archive),
  pinned as `rar5_fixture_{entry,header}_crypt.hex`; no
  rar/unrar/WinRAR-produced archive was available on the VM,
  so real-producer interop is still owed. Limits: encrypted
  compressed RAR remains list-only Unsupported (RAR4 AES-128
  landed round 6, below); BLAKE2sp hash records not verified;
  Explorer
  archive browsing has no password prompt; no UI surface
  changed, so no new screenshots.

- Media: SILK/Hybrid Opus LP-layer stage-1 parsing
  (PR #30) — config, VAD/LBRR header, stereo weights,
  frame type, gains, LSF stage-1 index on libopus
  fixtures; no PCM synthesis yet (see Remaining).

- Media: AAC TNS/PNS/intensity-stereo application +
  playback wiring (`aac_spectral` tools + `AacDecoder`
  streaming/seek): PNS noise generation at coded band
  energy (decoder-chosen LCG carried across frames,
  M/S-correlated where signalled), intensity-stereo
  reconstruction (`0.5^(0.25*position)`, out-of-phase and
  M/S sign flips), TNS reflection-coefficient dequantization
  by formula (no copied table), Levinson step-up and AR
  filtering per window/band range. AAC-LC mono/stereo ADTS
  now synthesizes interleaved PCM through `open_decoder`
  with frame-boundary seek (overlap primed from the
  previous frame); measured against ffmpeg's own decode of
  the pinned fixtures: stereo RMS error 3.8e-4 (58 dB SNR,
  was 43 dB with tools unapplied), mono 3.3e-4 (59 dB).
  Limits: HE-AAC SBR/PS not applied (implicit-SBR streams
  play the LC core at the ADTS rate), multichannel and
  Main/SSR/LTP profiles and MP4/M4A AAC stay indexed-only
  with the gap named, coupling/PCE honest Unsupported,
  PNS noise sequence is decoder-chosen (differs from other
  decoders and after seek). No UI surface changed, so no
  new screenshots.

## Closed 2026-12-17 (core-suite round 6 + worker PRs #32-40)

- Archive: RAR4 unpack-version-29 compressed entry decoding
  (LZSS + Huffman, 404 code lengths, distance cache,
  low-distance repeat-16; behaviour follows libarchive's
  BSD-licensed RAR reader, UnRAR not used), incl. split
  compressed entries once fragments merge. PPMd blocks,
  VM filters, solid and unpack versions 15/20/26 stay
  honest Unsupported.
- Archive: RAR4 AES-128 encrypted stored entries and
  encrypted headers (PR #36) — RAR 3.x SHA-1 KDF (262144
  rounds, UTF-16LE password, per-file/per-header salts),
  AES-128-CBC over audited pure-Rust crates, CRC-verified,
  wrong password is wrong-password-or-corrupt (no check
  value); split encrypted stored entries reassemble
  ciphertext then decrypt. Fixtures spec-crafted (Python
  hashlib + OpenSSL), KDF cross-checked against hashcat
  mode-12500; no WinRAR-produced archive tested yet.
- Backup: file mode + mtime recorded and restored, with
  metadata-only repair (round 6).
- Browser: Promise combinators (all/race/allSettled/any),
  adoption/thenables, finally and queueMicrotask (round 6),
  with Light/Dark/Glass Promise screenshots.
- Calendar: RFC 6578 CalDAV sync-collection incremental
  sync (round 6), with Light/Dark/Glass screenshots.
  Real-server proof still owed (see Remaining #7).
- Explorer: FTP recursive folder download and delete end
  to end (round 6), with Light/Dark/Glass network
  screenshots. Real-server proof still owed.
- Mail: DSN (RFC 3461) + SMTPUTF8 (RFC 6531) at the
  protocol layer (round 6).
- Media: AAC TNS filtering (round 6, profile-aware
  TNS_MAX_BANDS/ORDER, applied-vs-present census) merged
  with worker PR #35 PNS/intensity application + AAC-LC
  ADTS playback wiring (see round-5 Closed AAC entry,
  which this completes). H.264 stage-1 structure parsing
  (PR #38): Annex B/AVCC NAL splitting, avcC, SPS/PPS and
  slice headers verified against libx264 High/Baseline
  fixtures; no macroblock decoding yet.
- Office: Writer .odt export (ODF package, importer
  round-trip, LibreOffice-checked; round 6), with
  Light/Dark/Glass screenshots.
- Task Manager: macOS network/disk I/O counter source
  (PR #37, NET_RT_IFLIST2 + IOKit IOBlockStorageDriver;
  compile-checked apple-darwin, synthetic-buffer parser
  tests, never run on a real Mac).
- Screenshot states: Notes tag/pinned/trash 36 to 45
  (PR #32), Clock world-sorted/timer-finished/
  focus-finished 27 to 36 (PR #33), Terminal
  scrollback/zoom/profile-missing 27 to 36 (PR #34),
  Clipboard a11y-focus (PR #40, with keyboard + AT-SPI
  wiring). Gallery 1126 to 1168 PNGs with round-6 shots;
  index recounted against disk, all PNGs referenced,
  sha256 audit finds no new exact duplicates (only the
  pre-existing media-aac-huffman trio byte-identical to
  media-aac-synth). Duplicate worker PRs #31
  (clipboard-screenshots-r5, already in main) and #39
  (rar5-encrypted-r5, already in main as PR #25) were
  verified equivalent and skipped, not double-applied.

## Closed 2026-12-17 (core-suite round 7)

- PDF: third-party-reader checks of Crabby-written updates
  (poppler 24.02, Ghostscript 10.02.1, LibreOffice 24.2;
  bake over sample/object-stream/hybrid/linearized/
  LibreOffice-producer documents, sign over sample and
  LibreOffice documents). Three defects found and fixed:
  bake trailer dropped `/Info`/`/ID` (now carried forward,
  shared with signing), baked annotations had no `/AP`
  appearance streams (highlight/underline/strikeout/
  free-text/note now written), and the signature `/M` date
  was malformed. Committed fixtures with provenance in
  `crates/crabby-pdf/tests/fixtures/` (Crabby-baked,
  Crabby-signed, LibreOffice encrypted R3 with restricted
  permissions — first encrypted fixture not from
  Ghostscript), in-repo reopen/decrypt/import/verify
  tests, repeatable external check script that skips
  absent tools honestly. Ed25519 CMS still cannot be
  validated by poppler `pdfsig`/NSS or OpenSSL 3.0 (field,
  signer, ranges, coverage parse; CMS math via
  `openssl pkeyutl`); ECDSA/RSA needs a new audited
  dependency. Acrobat corpus still owed (Remaining #3;
  qpdf corpus landed PR #41, see round8-prep Closed). No UI change, no screenshots.
- Image Viewer: animated WebP playback (every composited
  frame, not just the first) via a window-free `anim`
  module unifying GIF/WebP playback: authored per-frame
  delays (20 ms floor), loop counts honoured for both
  formats (GIF NETSCAPE2.0, WebP ANIM; a GIF with no
  looping extension now plays once per spec), finite
  animations hold the last frame, `P` pauses/resumes/
  replays, canvas chip + Info Animation/Frame rows +
  `--info` summary. Light/Dark/Glass
  `viewer-anim-*.png` (Image Viewer 21 to 24). Limits:
  frames fully composited in memory (no streaming), APNG
  still shows its default image.
- Calculator: full `SuiteA11y` keyboard/AT-SPI wiring,
  closing the last core-suite app with no accessibility
  support — every control on all six tabs registers a
  spoken name/role/state, Tab/Shift+Tab with visible
  focus ring, roving arrows, Alt+C Copy, Enter/Space
  activation, AT-SPI publication on Unix
  (`CRABBY_A11Y_DISABLE=1` opts out). Audit caught and
  fixed a real bug: hex digit C was wired as Clear.
  Light/Dark/Glass `calculator-a11y-focus-*.png`
  (Calculator 15 to 18). Limits: not verified with a real
  screen reader; result is part of the expression field
  name, not a live region.
- Paint: selection content transforms on the active layer
  — flip horizontal/vertical, rotate 90° CW/CCW, scale
  50%/200% about the selection centre (premultiplied-alpha
  bilinear), arrow-key nudge (1 px, Shift 10 px), Ctrl+A
  select all, Transform panel in the Select tool.
  Flips/rotations/moves pixel-exact; a result leaving the
  canvas is refused with no mutation and no undo step.
  Light/Dark/Glass `paint-selection-*.png` (Paint 30 to
  33). Limits: text objects and layer masks not
  transformed; no free-angle rotate/skew or drag-handle
  scaling.
- Store: disk-space preflight before verified download/
  stage/install — peak-need model (staged + installed
  copies coexist, +1 MiB margin), real free-space probe
  (`statvfs` Linux, `GetDiskFreeSpaceExW` Windows; macOS
  honestly "unchecked"), known shortfall refused
  pre-download, at staging, and at the install copy with
  exact needed/free/shortfall numbers; install plan gains
  a "Check disk space" step. Light/Dark/Glass
  `store-disk-preflight-*.png` (Store 18 to 21). No
  production store server/signing key yet, unchanged.
- Text Editor: opt-in LSP client (pure Rust, no new
  dependencies) — own bounded JSON + `Content-Length`
  JSON-RPC framing, initialize advertising only
  implemented capabilities, didOpen/didChange/didClose/
  didSave with version tracking, diagnostics squiggles +
  gutter dots + Problems panel, Ctrl+Space completion,
  Ctrl+K Ctrl+I hover, F12 go-to-definition; server
  requests answered honestly (`applyEdit` refused,
  unknown methods MethodNotFound). Nothing spawns by
  default (`CRABBY_EDIT_LSP_CMD`, no shell quoting, no
  bundled server). Verified by unit tests with an
  in-memory fake server plus a real-process probe against
  an independent Python fake server; no real language
  server on the VM, so rust-analyzer interop still owed.
  Light/Dark/Glass `editor-lsp-*.png` (Text Editor 28 to
  31). Limits: no incremental sync, rename, references,
  formatting, code actions, semantic tokens or workspace
  edits; hover/completion/definition block the UI up to
  their 3 s timeout.
- Gallery 1168 to 1183 PNGs (+15 round-7 shots; PDF
  none); index recounted against disk, all PNGs
  referenced, sha256 audit finds no new exact duplicates
  (only the pre-existing media-aac-huffman trio
  byte-identical to media-aac-synth). No new
  dependencies, no telemetry, no spending.

## Closed 2026-12-17 (worker PRs #41-48, round8-prep integration)

- PDF: qpdf 12.4 producer corpus (PR #41) — linearized,
  AES-256 R6 user/owner, object-stream and linearized+R6
  fixtures open/decrypt/extract/validate clean; hint
  validation relaxed where qpdf writes placeholders.
  Acrobat-produced and true hybrid /XRefStm producer
  files still owed (Remaining #3).
- Terminal/Paint/Text Editor/Task Manager: keyboard +
  AT-SPI accessibility wiring (PRs #42-45, issue #9) —
  every control named/roled via `push_semantic`, Tab
  traversal with visible ring, mnemonics, AT-SPI
  publication on Unix; Light/Dark/Glass a11y-focus
  screenshots each (gallery 1183 to 1195). Not verified
  with a real screen reader. PR #45's macOS CI failure
  was a real test bug (no macOS process sampler, so
  End task stayed disabled/unreachable); fixed chief-side
  by seeding a synthetic row in the test.
- Media: SILK/Hybrid Opus LP-layer stages 1-2 (PR #46,
  superseding PR #30 stage 1) — LSF stage-2 residuals,
  interpolation, pitch/LTP, LCG seed on libopus
  NB/MB/WB/Hybrid fixtures; LSF reconstruction,
  excitation and LPC synthesis still missing, Opus
  stays indexed-only.
- Media: HE-AAC SBR stage-1 extension parsing (PR #48)
  — header/grid/dtdf parsed from fill elements and
  flagged unapplied; envelope/QMF reconstruction and
  PS still missing, HE-AAC stays indexed-only.
- Archive: PR #47 (RAR4 v29 compressed) NOT merged —
  fully duplicated by round-6 commit 404b2cf already
  on main, which is the more complete implementation
  (dictionary-size handling, split compressed entries,
  encrypted-entry wiring, three compressed-entry
  tests vs the worker's two); worker fixtures were
  libarchive-cross-checked but add no new coverage
  over the local spec-crafted suite.

## Closed 2026-12-17 (Calendar accessibility, issue #9)

- Calendar: keyboard + AT-SPI accessibility wiring on the
  Clock/Notes pattern (SuiteA11y), closing the Calendar
  a11y gap. Semantic hit registry in Tab order replacing
  manual click geometry, name/role/selected/checked state
  for theme/view radios, search, toolbar, mini/main day
  grids, calendar checkboxes, visible events, search
  results, reminder banner and all three dialogs (modal
  in the registry, focus-on-open/return-on-close, CalDAV
  password never in the tree), Tab/Shift+Tab traversal
  with visible ring, roving-group arrows (spatial day
  grids), Alt mnemonics, Enter/Space plus AT
  Action/EditableText/Selection commands through the same
  activate path as pointer clicks, tree published to the
  AT-SPI bridge on Unix, high-contrast palette honoured.
  Not verified with a real screen reader; only visible
  days/events are in the tree. Light/Dark/Glass
  `apps/calendar/calendar-a11y-focus-*.png`.

## Closed 2026-12-17 (worker a11y round)

- Archive: keyboard + AT-SPI accessibility wiring (issue
  #9), on the Clock/Notes pattern (SuiteA11y): semantic hit
  registry in Tab order with name/role/selected/disabled
  state, Tab/Shift+Tab traversal with visible focus ring,
  roving entry list with selection following focus and
  scroll-follow paging, Alt+E/T/I/P/F mnemonics, Enter/Space
  plus AT Action/EditableText/Selection commands routed
  through the same activate path as pointer clicks, tree
  published to the AT-SPI bridge on Unix, high-contrast
  palette honoured. Inspect/preview/password dialogs are
  modal in the registry with focus-in/return; the password
  field's accessible name carries only a character count
  (password never in tree/status/log, test-asserted). Not
  verified with a real screen reader; only visible rows are
  in the tree and multi-select stays pointer-only.
  Light/Dark/Glass `apps/archive/archive-a11y-focus-*.png`
  (gallery 1090 to 1093, Archive 28 to 31).

## Closed 2026-12-17 (Backup a11y, issue #9)

- Backup: keyboard + AT-SPI accessibility wiring on the
  Clock/Notes pattern (SuiteA11y): semantic hit registry in
  Tab order (theme radios, header backup, visible job rows
  with status/schedule/snapshot facts, paging with honest
  disabled states, detail label, Back up/Verify/Restore/
  Health, status bar), Tab/Shift+Tab traversal with visible
  ring, roving-group arrows with selection following focus
  (job arrows step past visible rows), Alt+B/V/R/H/P/N
  mnemonics, modal Restore/Health dialogs with focus-on-open
  and return-on-close, Enter/Space plus AT Action/Focus/
  Selection commands through the same activate path as
  pointer clicks, tree published to the AT-SPI bridge on
  Unix, high-contrast palette honoured. Disabled Previous/
  Next clicks are now honestly refused instead of drifting
  the selection. Not verified with a real screen reader;
  only visible job rows are in the tree and detail/history/
  health text is summary labels. Light/Dark/Glass
  `apps/backup/backup-a11y-focus-*.png` (Backup 18 to 21,
  gallery 1090 to 1093 on this branch).

## Closed 2026-12-17 (worker: AAC hardening)

- Media: ADTS CRC-16 verification (`verify_adts_frame_crc`)
  over the spec's protected bits — header + first 192 bits
  of each SCE/CPE/LFE, first 128 bits of a CPE's second ICS
  (double-protection overlap included), all of any DSE,
  zero-padding for short elements; protected multi-block
  frames get header-CRC-over-position-table plus per-block
  CRCs, and `header_length` now accounts for the position
  table (it previously assumed 9 bytes for every protected
  frame). Element spans are recorded by `aac_spectral` to
  locate the protected regions. Derived CRC fixtures
  (mono/stereo single-block, mono multi-block; CRCs computed
  by an independent Python implementation from the ffmpeg
  fixtures — no VM encoder writes ADTS CRCs, and ffmpeg's
  parser cannot skip the multi-block position table) plus
  truncation/mutation no-panic sweeps over ADTS index, CRC
  verifier, spectral decoder and AudioSpecificConfig.
  Limits: blocks with coupling/program-config elements
  report Unsupported (no verdict), and corruption that
  breaks the syntax itself reports Malformed rather than
  Mismatch, because protected regions are located by
  parsing. Indexing counts CRC-protected frames but does
  not verify them. No UI change, no screenshots.

## Closed 2026-12-17 (chief integration, worker PRs #49-58)

- Integrated locally by chief: #49 Calendar a11y, #50
  Archive a11y, #51 Backup a11y (all issue #9, SuiteA11y
  pattern, sections above), #52 Media H.264 stage-1+2
  (Annex B/AVCC, SPS/PPS/slice headers, CAVLC I-slice
  macroblock parsing; no picture reconstruction, H.264
  stays indexed-only), #54 Media ADTS CRC-16 verification
  + AAC truncation/mutation hardening (section above),
  and screenshot-state rounds #53 Backup, #55 Calendar,
  #56 Archive, #57 Clipboard, #58 Paint (issue #11).
  Gallery 1195 to 1264 PNGs; index recounted against
  disk. Honest limits unchanged: no real screen-reader,
  Windows or Mac verification; CI + Linux VM only.

## Closed 2026-12-17 (chief integration round 9 + worker PRs #59/#60)

- Worker PRs (CI green on head, 1 skipped installer-full
  each): #59 Text Editor replace/markdown/close-confirm
  screenshot states and #60 Task Manager sort-memory/
  force-kill-confirm/no-selection screenshot states
  (issue #11, Light/Dark/Glass, +9 PNGs each).
- Terminal: iTerm2 OSC 1337 inline images (File= and
  multipart FilePart/FileEnd) on the shared sixel/kitty
  placement model; downloads consumed, never written to
  disk; raster-only decoding, PDF/SVG refused; caps on
  OSC string/multipart size. +3 terminal-iterm2-* shots.
- Image Viewer: APNG playback (acTL/fcTL/fdAT, dispose
  none/background/previous, blend source/over, loop count
  and delays honoured, CRC/sequence validation, frame/
  pixel caps with still-image fallthrough). Closes the
  round-7 "APNG shows default image" limit. +3
  viewer-apng-* shots.
- Calculator: multi-argument functions (min/max/gcd/lcm/
  hypot/ncr/npr/atan2/logb/nthroot/pow) with comma
  arguments coexisting with thousands grouping, typed
  arity/domain errors, overflow instead of infinity.
  No keypad/layout change, no screenshots.
- Clipboard: store v2 (entry source recorded, v1 still
  loads) with per-line corruption recovery + LoadReport,
  sensitive entries dropped on load, durable atomic save
  (0600, fsync, rename, dir fsync). Only a bad header or
  oversized store is fatal; GUI and agent host both leave
  such a file untouched with saving off for the session
  (agent `load_or_fresh` fatal-header fallback fixed
  chief-side in this round). No screenshots.
- Paint: selection transforms (flip/rotate/scale/nudge)
  now carry the layer mask and fully-enclosed text
  objects atomically; partly-enclosed text stays put;
  refused transforms mutate nothing. No screenshots.
- Task Manager: macOS libproc process sampler
  (proc_listpids/proc_pidinfo, host_processor_info,
  vm_statistics64, xsw_usage; pure parsers unit-tested on
  every OS, Mach timebase conversion for CPU time).
  Compile-checked for apple targets, never run on a Mac;
  per-process disk I/O and full cmdline stay unavailable
  there. No screenshots.
- Text Editor: LSP document + range formatting
  (Shift+Alt+F), capability-gated (static + dynamic
  registration), strict atomic TextEdit application as
  one undo step. +3 editor-format-* shots. No real
  language server was available; fake-server tests only.
- Gallery 1264 to 1291 PNGs (+18 worker, +9 round 9);
  index recounted against disk, refs == PNGs, no
  missing/stale/duplicate refs. Honest limits unchanged:
  no real Windows/Mac/screen-reader proof; Linux VM + CI
  only, macOS sampler compile-checked only.

## Closed 2026-12-17 (worker PRs #61/#62)

- Worker PRs (no CI failures at merge check, a few checks
  still running): #61 Clock city-no-matches/alarm-snoozed/
  focus-break and #62 Notes archived/notebook/no-matches
  screenshot states (issue #11, Light/Dark/Glass, +9 PNGs
  each). Both render-state selections refactored into a
  tested `apply_render_state`, unioned chief-side with the
  newer main states (Clock world-sorted/world-pinned/
  timer-finished/focus-finished; Notes rename/pinned/
  trash); unknown names inert.
- Gallery 1291 to 1309 PNGs; index recounted against
  disk, refs == PNGs, no missing/stale/duplicate refs.
  Honest limits unchanged: no real Windows/Mac/
  screen-reader proof; Linux VM + CI only.

## Closed 2026-12-17 (chief integration round 10 + worker PR #63)

- Worker PR #63 (head CI green, 1 skipped installer-full):
  Terminal find-no-matches/shell-exited/truecolor
  screenshot states (issue #11, Light/Dark/Glass, +9
  PNGs, Terminal 42 to 51), unioned chief-side with the
  a11y-focus/iTerm2/scrollback/zoom/profile-missing
  render paths; unknown render-state names inert.
- Explorer: archive-browsing password prompt end to end
  (masked modal, wrong-password retry, cancel; password
  used for one operation, scrubbed, never retained/
  logged/persisted). ZipCrypto/password_prompt moved
  archive -> core so Explorer and Archive share them.
  +6 file-explorer/archive archive-password[-error]
  Light/Dark/Glass shots (folder 4 to 10).
- Archive: encrypted compressed RAR decrypt-then-unpack
  (RAR5 AES-256 and RAR4 AES-128, non-solid; solid/PPMd/
  VM-filter still honest refusals). Chief-side compose:
  core `ArchiveEntry::decryptable` and Explorer's RAR
  volume-set listing now use `is_decryptable()` instead
  of stored-only, so compressed encrypted RAR prompts
  in Explorer too instead of refusing.
- Browser: multi-member gzip decoding with FHCRC
  verification. Mail: IMAP LITERAL+/LITERAL-
  (RFC 7888) non-synchronizing APPEND. Calendar: RRULE
  BYSETPOS recurrence selection. PDF: text extraction
  inside Form XObjects (Do) recursively. Backup: staged
  hash-verified atomic restore landing for legacy plain
  files. Office: Sheets XLOOKUP/HLOOKUP with xlsx
  `_xlfn` future-prefix round-trip.
- Notes: agent revision-history verbs in the crabby-notes
  facade (list/read/diff/snapshot/restore/
  restore-as-new/pin, body reads sensitive-gated and
  audited), wired chief-side into the crabby-agent bus
  (descriptors, call arms, sensitive classification,
  undo tokens for pin and restore-as-new).
- Media: SILK normalized-LSF reconstruction +
  stabilization (RFC 6716 4.2.7.5.3-4). LSF
  interpolation and LPC synthesis/excitation remain.
- Gallery 1309 to 1324 PNGs (+6 Explorer, +9 PR #63);
  index recounted against disk, refs == PNGs, no
  missing/stale/duplicate refs. Honest limits unchanged:
  no real Windows/Mac/server/screen-reader proof; Linux
  VM + CI only.

## Closed 2026-12-17 (chief integration round 11 + worker PRs #64-#67)

- Worker PRs union-merged: #64 Store keyboard/AT-SPI a11y
  (round-11 policy row + Library verify/reclaim registered
  chief-side), #66 Media SILK LSF interpolation (stateless
  `silk_lsf_halves`; r11 state machinery already landed),
  #67 Archive RAR solid/PPMd/VM-filter honest refusals
  (`unsupported_reason` up front, archive-level solid
  marking, no partial extract output; encryption paths
  preserved). #65 Calculator a11y superseded by the landed
  chief-side Calculator a11y implementation.
- Calculator multi-argument keypad strip + gated comma;
  Clipboard last-good backup/recovery; Clock focus phase
  persistence (store v4); Text Editor LSP references
  panel; Paint adjustment layers (project v3); Store
  pin/skip/hold policy end to end; Task Manager Startup
  tab (XDG); Terminal block selection; Image Viewer TIFF.
- Gallery 1324 to 1354 PNGs; index recounted against
  disk, refs == PNGs. Honest limits unchanged: PPMd/VM/
  solid RAR still refuse (now by name up front), SILK
  excitation/LPC/PCM still missing, no real Windows/Mac/
  screen-reader proof; Linux VM + CI only.

## Closed 2026-12-17 (chief integration round 12)

- Round-11 staging plus eight finished round-12 depth
  branches merged onto main fe20fa1; Archive round 12
  still running and excluded (pending). Explorer FTP
  FEAT/MLSD listings (mock-server only); Browser Media
  Queries 4 conditions; Mail pending flag-edit/expunge
  push on sync (mock IMAP only, UIDPLUS-gated expunge);
  Calendar RRULE BYYEARDAY (no GUI editor for creating
  it yet); Notes phrase/exclusion search (exact tokens
  in quotes, no OR/field operators); PDF layout
  extraction enters Form XObjects at page position
  (baseline-y grouping, optional-content unevaluated);
  Backup directory mode+mtime record/restore
  (ownership/xattrs unrecorded, directory mtimes not
  applied on Windows, no real-Windows proof); Office
  Sheets copy/paste + fill with reference translation.
- Gallery 1354 to 1366 PNGs; index recounted against
  disk, refs == PNGs. Honest limits unchanged: no real
  FTP/IMAP server, Windows, Mac or screen-reader proof;
  Linux VM + CI only.
## Closed 2026-12-17 (worker: PDF hybrid corrupt-pointer honesty)

- PDF: corrupt hybrid `/XRefStm` pointers are now reported
  honestly in all three xref parsers (scan, decrypt, render)
  instead of silently ignored or merged with wrong
  precedence. Previously a negative/non-integer/name/
  indirect-reference `/XRefStm` (and `/Prev`) was treated as
  absent, a self-pointer/cycle broke the companion loop
  silently, and a pointer at a classic table merged that
  table with stream-wins precedence over the current
  revision. Now each is an error naming `/XRefStm` (scan:
  `error` set, `complete == false`; decrypt: `Corrupt`
  error; render: companion ignored), while the current
  revision's table entries still merge. Render also gained
  the scan layer's recovery: when a partial xref cannot
  reach the catalog (corrupt hybrid companion, catalog in
  an object stream), open retries once with plain-object
  scan + object-stream expansion filling only unclaimed
  numbers (Free/stale entries never resurrected; the plain
  scan no longer overwrites claimed xref entries). Pinned
  by `hybrid_corrupt_*` tests over the in-code synthetic
  hybrid fixture (past-EOF, plain/object-stream/mid-object
  targets, negative, name, reference, fractional,
  self-pointer, stale-table, corrupt companion `/W`):
  document opens with title/pages/text recovered and the
  defect reported. Poppler reads the canonical synthetic
  hybrid cleanly but refuses the conflicting/corrupt
  variants — recovery is Crabby behaviour, not producer
  proof. An Acrobat-produced corpus and a true hybrid
  producer file remain owed (Remaining #3): no Acrobat or
  hybrid-writing producer exists on the VM, and provenance
  is not faked. Fixtures README stale qpdf-owed paragraph
  corrected (qpdf corpus landed PR #41). No UI change, no
  screenshots, no new dependencies.

## Closed 2026-12-17 (worker: Archive RAR split-volume depth)

- Archive: split-volume RAR compressed/encrypted depth,
  reconciled with main's RAR encryption (worker PR #69,
  union-merged with PR #67 refusals and Archive BLAKE2sp
  round 12) — compressed entries spanning
  volumes are now proven at every packed-stream cut point in
  both generations (RAR5 and RAR4 version-29: fragments
  reassemble, then decode, including empty and 1-byte outer
  fragments and three-volume extract; the reassembly already
  existed, the proof and the RAR4 proper-volume-header
  coverage are new). Decryptable encrypted entries (RAR5
  AES-256 / RAR4 AES-128, stored or non-solid compressed,
  split or not, headers included) keep decrypting with a
  password, now asked for by generation; entries a password
  cannot help with refuse precisely instead of generically:
  `RarEntry::unsupported_reason` (hence listing detail, read,
  integrity and extract) names the exact combination —
  RAR5/RAR4 x split/unsplit x stored/compressed — for solid,
  malformed/unknown-version encryption record, implausible
  KDF count, unknown unpacked size, pre-AES and saltless
  entries, including for a lone fragment, where the feature
  is named rather than a missing volume (a lone decryptable
  fragment names the split). Header-encrypted volumes without
  a password name their generation, and the split-volume set
  when a set was supplied or sequenced from disk (part naming
  / later-volume open), in list and extract alike — still
  password-required. Fragment continuity now also compares
  reserved compression flags and the unknown-size flag
  (encryption record/salt already compared on main), so
  mismatched continuations refuse to merge; a malformed RAR5
  encryption record still lists as encrypted and refuses
  precisely on read. Fixtures are synthetic spec-shaped
  headers with placeholder ciphertext; no WinRAR/rar-produced
  archive is claimed. Honest limits: solid, PPMd/VM-filter,
  pre-AES and RAR 7.0 entries remain list-only (Remaining
  #2). No UI layout/rendering changed (listing detail text
  only), so no new screenshots.

## Closed 2026-12-17 (chief integration round 14 staging)

- Round-13 staging (eight apps: Calculator tangent
  intersections, Clipboard/Clock backup recovery, Media
  HE-AAC SBR band tables, Paint free-angle rotation,
  Task Manager macOS LaunchAgents Startup, Text Editor
  LSP rename, Image Viewer TIFF paging/Deflate) plus
  Store staged-rollout + Terminal XTWINOPS (round 13)
  and Explorer FTP EPSV, Browser CSS var(), Mail
  SPECIAL-USE, Calendar WKST (round 14) merged onto
  main 002ddacc, all merges clean. Honest limits
  unchanged: mock/synthetic fixtures only where the
  branches used them; no real FTP/IMAP server, Windows,
  Mac or screen-reader proof; Linux VM + CI only.
- Gallery 1369 to 1399 PNGs; index recounted against
  disk, refs == disk (0 missing/stale/duplicate refs),
  sha256 audit finds no new exact duplicates
  (pre-existing media-aac-huffman/synth trio remains
  byte-identical).

## Closed 2026-12-17 (worker: HE-AAC SBR QMF stage)

- Media: HE-AAC SBR QMF stage (`aac_sbr`, stacked on
  the stage-2 PR): 32-band complex QMF analysis and
  64-band synthesis filterbanks as direct spec sums
  over the normative 640-tap prototype window (first
  321 taps transcribed, rest generated by the mirror
  rules; sum c^2 = 64 exactly), HF patch-map
  derivation and transposition copy, limiter band
  table derivation, envelope/noise dequantization
  including coupled-pair level/balance unmapping,
  and per-envelope adjustment gains (mapped target /
  noise / sinusoid levels, current-energy estimation
  in both interpol_freq modes, limiter cap and boost
  per limiter band). Numeric evidence on synthetic
  signals: a band-centre tone puts >99% of analysis
  energy in its band (far bands <1% each);
  analysis-to-synthesis with the HF half zeroed
  reconstructs a low-band sine upsampled 2x with RMS
  error < 0.005 (measured 0.0008); a single rotating
  HF subband sample synthesizes a clean sine at its
  band frequency (residual <1% of amplitude); uniform
  target/current energies give the exact expected
  gain and the -3 dB limiter cap binds as computed.
  Limits: no inverse filtering (whitening) of the
  patched HF, no gain smoothing, added noise /
  sinusoids computed as levels but not applied, PS
  not decoded, nothing wired into the decoder path,
  CRC still unverified, synthetic fixtures only (real
  HE-AAC encoder fixture still owed) — HE-AAC stays
  indexed-only. No UI surface changed, so no
  screenshots.

## Remaining, ranked

1. Media decode depth: SILK/Hybrid Opus synthesis (LP-layer
   stages 1-2 parsing landed PR #30/#46: header/LBRR/
   stereo weights/frame type/gains/LSF stage-1+2
   residuals/interpolation factor/pitch/LTP/LCG seed on
   libopus NB/MB/WB/Hybrid fixtures; normalized-LSF
   reconstruction + stabilization landed round 10;
    LSF interpolation landed round 11; excitation, LPC
   synthesis still missing), HE-AAC SBR
   LSF interpolation math landed as exact RFC
   §4.2.7.5.5 Q15 blending, proven on synthetic vectors
   and on reconstructed fixture LSFs (cross-frame state
   still the caller's); excitation decoding landed for
   the first SILK frame (RFC §4.2.7.8 rate level/pulse
   counts/LSB escapes/shell splits/signs/Q23
   reconstruction, Tables 44-53 from the RFC text,
   end-of-frame sync verified on mono libopus fixtures,
   which also exposed and fixed LSF stage-2/prediction
   selection-table transcription errors, Tables 17-18
   and 21-22) — later regular/side frames, LSF-to-LPC
   conversion (Tables 27-28), and LPC/LTP synthesis still
   missing, so no PCM yet), HE-AAC SBR HF reconstruction
   completion and PS (stage-1 parsing PR #48, stage-2 band
   tables + envelope/noise Huffman decoding, and the
   QMF analysis/synthesis + patch map + limiter table
   + dequantization/unmapping + envelope gains stage
   landed; still missing inverse filtering, gain
   smoothing, noise/sinusoid application, decoder
   wiring and PS; synthetic fixtures only — no
   HE-AAC encoder fixture yet, CRC unverified), video frame decoding (H.264
   stage-1+2 landed PR #38 and after: Annex B/AVCC NAL
   splitting, avcC, SPS/PPS, slice headers, and the CAVLC
   macroblock layer for I slices — mb_type, Intra_4x4/
   chroma modes, CBP, QP tracking, residual coefficient
   levels in scan order, exact RBSP consumption — verified
   against libx264 High/Baseline fixtures with FFmpeg
   mb_type/QP cross-checks; CAVLC VLC tables are the
   normative H.264 Tables 9-4/9-5/9-7..9-10 transcribed
   from the specification, same provenance question as AAC
   Huffman/SILK tables. Still missing: CABAC and
   P/B/SP/SI macroblock layers, prediction, inverse
   transform/quantisation, motion compensation, loop
   filter — no picture is reconstructed, H.264 stays
   indexed-only), WASAPI/CoreAudio output backends.
   (AAC-LC mono/stereo ADTS playback landed round 6 —
   TNS/PNS/intensity applied and wired, on the ADTS index,
   config parsing, dequantizer, IMDCT/filterbank, Huffman
   spectral/scalefactor decoding and ADTS CRC verification
   from rounds 4-5 + hardening; HE-AAC SBR/PS,
   multichannel/Main/SSR/LTP AAC and MP4/M4A AAC remain
   indexed-only.) Largest honest-stub surface in the
   suite. (CEA-708 decoding and ALAC synthesis landed;
   see Closed.)
2. Archive: solid-archive extraction (including solid
   split-volume entries), RAR4 PPMd
   blocks and VM filters, pre-AES RAR4 unpack versions
   15/20/26, RAR 7.0 algorithm-version-1 entries, and a
   real WinRAR-produced encrypted-archive
   interop check (stored RAR4/RAR5 landed, split-volume
   stored landed round 3, compressed RAR5 landed round 5,
   RAR5 AES-256 stored/header decryption landed PR #25,
   RAR4 unpack-version-29 compressed and RAR4 AES-128
   stored/header decryption landed round 6 / PR #36;
   encrypted compressed RAR decrypt-then-unpack
   (RAR5 AES-256/RAR4 AES-128 non-solid) and the
   Explorer archive-browsing password prompt landed
   round 10; split-volume compressed proven at every cut
   point and still-unsupported encrypted combinations named
   precisely 2026-12-17).
   Third-party 7z interop is verified for py7zr-written
   AES/header-encrypted archives inbound and libarchive
   reading Crabby-written 7z outbound (see Closed); a real
   7-Zip-binary-written archive is still untested. RAR
   writing stays unoffered (proprietary format).
3. PDF: real-document fidelity beyond synthetic fixtures
   (object-stream/xref-stream, Standard-handler decryption,
   password prompt UI, hybrid /XRefStm precedence,
   linearized validation and hint-stream
   decoding/validation landed; Ghostscript encrypted
   fixtures and a LibreOffice 24.2 producer fixture are
   committed — producer corpus partial — round 7
   checked Crabby-written bake/sign updates against
   poppler, Ghostscript and LibreOffice, fixing the bake
   `/Info`/`/ID` drop, missing annotation `/AP` streams
   and the malformed signature `/M` date, with committed
   Crabby-baked/Crabby-signed and LibreOffice encrypted-R3
   fixtures, and PR #41 pinned a qpdf 12.4 producer corpus
   (pikepdf rewrites of the LibreOffice fixture: linearized,
   AES-256 R6 user/owner, object-stream, linearized+R6)
   that opens/decrypts/validates clean, and corrupt hybrid
   /XRefStm pointers now report honestly with render/scan
   recovery over the synthetic hybrid fixture — but an
   Acrobat-produced corpus and a true hybrid /XRefStm
   producer file are still owed: no Acrobat or
   hybrid-writing producer exists on the VM, so neither can
   be generated without faking provenance).
4. Explorer: real-Windows proof of the OLE drag-out path
   and the NTFS ACL read/apply path incl. the round-4
   special-permissions editor (all landed, compile-checked
   for windows-gnu, model/UI unit-tested and
   screenshot-verified on the Linux VM, never run on
   Windows).
5. Task Manager: real-Windows proof of the NT process
   sampler, the Windows Startup-folder backend (landed
   whole-app run: user/common Startup folders, user-only
   toggle via `Disabled` subfolder; Run keys and
   `StartupApproved` not read, `.lnk` targets unresolved)
   and the round-4 Windows network/disk I/O
   counter source (GetIfTable2 + IOCTL_DISK_PERFORMANCE;
   both landed, compile-checked windows-gnu, parsers
   unit-tested with synthetic buffers), and real-Mac proof
   of the macOS I/O counter source (NET_RT_IFLIST2 network
   + IOKit IOBlockStorageDriver disk statistics landed on
   agent/macos-io-counters, compile-checked apple-darwin,
   parsers unit-tested with synthetic buffers, never run
   on a Mac; macOS libproc process sampler landed round 9,
   compile-checked for apple targets and parser-unit-tested,
   never run on a Mac, so real-Mac proof is still owed).
6. Screenshot coverage: gallery 1471 PNGs after chief
   integration round 14 landing (2026-12-17),
   index counts recounted against disk, all 1471 PNGs
   referenced in
   screenshots/README.md (refs == disk, 0 missing/stale/
   duplicate refs; sha256 audit: no new exact
   duplicates, pre-existing media-aac-huffman/synth
   trio byte-identical). Per-app counts: Notes 63,
   Clock 54, Clipboard 51, Terminal 57, Task Manager
   48, Paint 48, Text Editor 52, Calculator 33, Image
   Viewer 42, Store 36, Browser 86, Calendar 51,
   Archive 52, Backup 42, Office 57, Media 40, Mail 28,
   Notifications 15, Quick Settings 12, Widgets 12.
   New Light/Dark/Glass trios this landing: Archive
   drag-over/empty-archive/queue-problems, Backup
   jobs-error/restore-conflict/restored, Calculator
   standard/units/programmer, Image Viewer
   empty/error/slideshow, Notes restore-links,
   Notifications apps/dnd/history, Office sheets-ifs,
   Quick Settings tray/calendar/confirm, Store
   security-floor, Widgets
   empty/calendar-next-month/configure-notes.
   Scale refresh of other surfaces still owed.
7. Real-hardware verification debt across all apps: Windows
   and Mac runs, high-DPI, and real FTP/CalDAV/IMAP servers.
   CI (Linux/Windows/macOS/Nix) is the current ceiling.

## Closed 2026-12-18 (Explorer archive worker + details columns, chief lane 1)

Archive compress/extract no longer run synchronously on the
UI thread: owned worker jobs with progress/cancel for every
format (core `ExtractProgress`, typed
`ArchiveError::Cancelled { written }`), modal progress
dialog, password-prompt retry through the worker, cancelled
compress writes nothing, cancelled extract reports written
files remaining. Details columns landed whole: choose/
resize/fit/reset, per-folder persistence, Extension sort
key, Rating/Tags display columns, a11y sort stops following
visible columns. Remaining Explorer debt is real-hardware
proof only (see TESTING_BACKLOG).

## Closed 2026-12-18 (Shell surfaces wiring, chief lane 5)

Start menu, system tray + DND schedule, notification-center
presentation, and taskbar progress models were model-only;
`main.rs` kept parallel ad-hoc logic. All four now drive
through single shared entry points in
`crates/crabby-shell/src/shell_surfaces.rs` (GUI, agent verbs
`shell.start_*`/`tray_*`/`snooze_notification`/
`notification_groups`/`*taskbar_progress`, and
`crabby-shell surfaces` CLI cannot drift): Start pins/folders/
layout/Recommended dismiss-block + search ranking, tray
visibility/overflow/attention + DND schedule toast gating,
notification grouping/search/snooze/toast coalescing, taskbar
progress file seam with stale expiry. Windows winget uninstall
discovery implemented from the WinGet Packages filesystem
(bounded, allowlisted ids, protected system packages refuse in
picker and executor); macOS uninstall remains honestly
unavailable. Registry steppers are spec-driven (native
step/min/max/unit): non-percent rows write, out-of-0..100
percent ranges clamp natively, host replay uses native step
sizes. Remaining shell debt: desktop_icon_layout model still
duplicates core::DesktopLayout (GUI uses core; model is the
richer arrange/sort engine, unwired), lock/login and window
management surfaces unchanged, real-host proof in
TESTING_BACKLOG.

## Closed 2026-12-19 (Shell surfaces next, chief lane 5)

Shell-next10's named GUI gaps closed: Start folder rename
text entry, drag-to-group/reorder (centre groups, edge
reorders, launch deferred to release), all-apps letter-jump
overlay, notification history search field + filter chips.
Tray status-indicator cluster drives the taskbar pill/tooltip
and tray register/unregister; Calendar agenda pane reads the
real Calendar store through the tray agenda model.
desktop_icon_layout vs core::DesktopLayout deduplicated
behind DesktopSurface (core = persisted positions, engine =
arrange/sort; GUI/agent/CLI share it). Lock policy wired as
LockSurface (tighten-only agent writes, confirmed user/CLI
weakening with warnings, preview redaction; still no
credential/unlock surface) and window management as
WindowSurface over the single WM model (model-only close is
Partial). Agent bus: live registration attaches persisted
surfaces, real TZif local offset for DND/tomorrow-morning,
seven new verbs (catalog 712 to 719). Remaining shell debt:
real compositor/EWMH window effects, crabby-lock/login
enforcement of the policy file on real sessions, WmApp bus
adapter still empty-model beside shell.window_*, bus desktop
grid fixed 12x8 and file-only metas (GUI includes suite
icons), real-host proof in TESTING_BACKLOG.

## Closed 2026-12-19 (Shell shared-model, chief lane 5)

Shell-next11's named remaining debt closed: `WmApp` live
registration attaches the persisted WindowSurface session
(reload/commit per call) instead of an empty model beside
`shell.window_*`; `WindowSurface` has no `DerefMut` or public
manager (launch/add-window is `WindowAction::AddWindow`
through apply); bus/CLI desktop metas include the suite
icons and the grid derives from stored resolution/scale via
shared GUI geometry (no fixed 12x8, no file-only metas);
crabby-lock/login enforce the shell lock-policy file through
`crabby-auth::lock_policy` (fail-closed header/defaults,
preview/media/idle/sleep/lockout; still no credential,
unlock or sign-in verb anywhere). Model-only audit also
wired the settings change journal end to end (agent
set/reset/import record, history + host-confirmed
undo/redo re-validated, Settings "history" panel, catalog
719 to 721). Remaining shell debt: real compositor/EWMH
window effects, real-session lock enforcement (compositor
grab/PAM/logind), GUI undo/redo buttons for the journal
(bus verbs exist), real-host proof in TESTING_BACKLOG.

## Closed 2026-12-19 (Shell journal/taskbar/digest/search, chief lane 5)

Shell-next12's GUI undo/redo debt closed: Settings history
panel buttons + keyboard, CLI undo/redo, and one shared
journal step (redacted/bulk skipped and counted, cursor
restored on refusal) across GUI/CLI/agent; GUI and CLI
writes journal like agent writes. Model-only audit also
wired the largest remaining shell/search models:
taskbar pins/jump lists/badges (`TaskbarSurface`, legacy
pin migration, menu move/clear/jump recents, CLI + agent
verbs), notification digest (persisted opt-in policy,
held toasts, scheduled/manual release, Notifications bar,
CLI + agent verbs; catalog 721 to 725), and search
federation score-tiebreak + private-mode suppression in
the overlay (pinned boost, app/recent dedup, no recall loss;
agent still gets no recents/files). Remaining shell debt:
real compositor/EWMH window effects and close-window menu
entries, real-session lock enforcement (compositor
grab/PAM/logind), workspace-layout/session-restore GUI
depth, real-host proof in TESTING_BACKLOG.

## Closed 2026-12-19 (Shell layouts/session, chief lane 5)

Shell-next13's workspace-layout/session-restore GUI debt
closed: both models were the largest remaining model-only
shell surfaces (layouts agent-only over an in-memory store,
session restore a planner with no snapshot persistence).
`LayoutSurface`/`SessionSurface` in shell_surfaces persist
atomic 0600 stores (corrupt stores refuse writes / load
whole-or-never, never silent reset) shared by the Settings
"layouts"/"session" cards (capture, restore preview + diff,
duplicate/rename/delete; health, preview skips, save/clear,
policy toggles), CLI `surfaces layouts|session ...`, and
agent verbs (existing layout verbs now persist/reload the
same store; new layout_restore_apply/session_state/
session_apply, catalog 725 to 728, session state counts-only
sensitive read, no titles). Restore moves/places windows in
the shared WM model and commits the window session;
missing-app launches are Partial host legs, nothing spawns.
Search corpus + Personalization rows deep-link to the cards;
chrome i18n en/fr/es/de/ar. Remaining shell debt: real
compositor/EWMH window effects and close-window menu
entries, real-session lock enforcement (compositor
grab/PAM/logind), real login-restore/host launch-wave
execution, real-host proof in TESTING_BACKLOG.

## Closed 2026-12-19 (Shell quick/switcher/idle/audit, chief lane 5)

Shell-next14's remaining named debt partially closed plus a
fresh model-only audit of whole shell surfaces: Quick
Settings was GUI-only (layout edits bypassed shared entry
points), Alt-Tab switcher prefs/tiles GUI-only, idle
deadlines/actuator plans/session-loop status CLI-loop-only
with no GUI/agent read, and the policy audit log was
write-only (recorded by the session loop, readable nowhere).
`QuickSurface`/`SwitcherSurface`/`IdleSurface`/
`PolicyAuditSurface` in shell_surfaces are the single shared
entry points for the Settings "quick"/"switcher"/"idle"/
"audit" cards, CLI `surfaces quick|switcher|idle|audit ...`,
and eight agent verbs (catalog 728 to 736; switcher/audit
state sensitive, idle/policy-audit apply host-confirmation
only at the bus). Quick toggle/slider agent/CLI writes are
stored preferences with a Partial host leg (nothing spawns;
GUI panel runs real backends); idle actuator output is an
allowlisted argv preview only (Wayland display-off refused);
audit prune refuses corrupt logs. Taskbar right-click menus
now carry Close window / Close all entries when WM-model
windows exist (close stays Partial without a compositor
channel). Search corpus + Personalization rows deep-link to
the cards; chrome i18n en/fr/es/de/ar. Remaining shell debt:
real compositor/EWMH window effects, real-session lock
enforcement (compositor grab/PAM/logind), real
login-restore/host launch-wave execution, live Quick radio/
volume backend proof, real-host proof in TESTING_BACKLOG.

## Closed 2026-12-19 (Shell family/policy/search/plans, chief lane 5)

Fresh model-only audit of whole shell/settings/search
surfaces: `settings_family` was readable only via the
family-gate seam, `settings_policy` was consumed by
`policy_gate` but editable through no shared entry point,
`settings_search` prefs had registry rows but no shared
surface (overlay read private mode ad hoc), and
`settings_applet_plans`/`settings_applet_probes` (pure
planners) had no consumer at all.
`FamilySurface`/`PolicySurface`/`SearchSurface`/
`PlansSurface` in shell_surfaces are the single shared entry
points for the Settings "family"/"policy"/"search-privacy"/
"plans" cards, CLI `surfaces family|policy|search-privacy|
plans ...`, and seven agent verbs (catalog 736 to 743;
family/search state sensitive, family/policy apply
host-confirmation-only, all agent writes tighten-only, no
credential/unlock verb). Family/policy persist through the
applet backend state files (canonicalized, atomic 0600,
corrupt state refuses); search prefs persist as `ext.search.*`
overrides (atomic merge-save, bounds refuse); plans are
preview-only over caller-supplied facts (system/boot pool
members refuse, unknown media skips, remote key-only
assumption stated, dial/speech refuse without backend
inventory; nothing spawns). Search corpus + Personalization
rows deep-link to the cards; chrome i18n en/fr/es/de/ar.
Remaining shell debt: real compositor/EWMH window effects,
real-session lock/family enforcement (compositor grab/PAM/
logind), real login-restore/host launch-wave execution, live
Quick radio/volume and applet backend (colord/modem/speech/
remote host) proof, real-host proof in TESTING_BACKLOG.

## Closed 2026-12-19 (Shell sound/power/focus/devices, chief/shell-next17)

Fresh model-only audit: `settings_sound` (6,800 lines),
`settings_power` (5,526), `settings_notifications` (4,775)
and `settings_devices` (3,833) were the largest remaining
shell models with no shared entry point (registry rendered
default rows + ext overrides; no CLI/agent path, decision
logic unconsumed). `SoundSurface`/`PowerSurface`/
`FocusSurface`/`DevicesSurface` in shell_surfaces are the
single shared entry points for the Settings
"sound-mic"/"power-battery"/"focus"/"devices" cards, CLI
`surfaces sound|power|focus|devices ...`, and eight agent
verbs (catalog 743 to 751; all four state verbs sensitive,
all apply verbs host-confirmation-only, agent writes
tighten-only on mic/notification-exposure/autoplay/
discoverable/sign-in dimensions, no credential/unlock/
pairing-secret verb). State persists through guarded
backend state files (SURFACE_BACKEND_MODULES, canonicalized,
atomic 0600, symlink/corrupt refused, bounds refuse);
inventory readouts are read-only sysfs with honest
no-hardware states; pair/test-page/scan and delivery/mic/
energy outputs are labelled previews. Search corpus +
Personalization rows deep-link to the cards; chrome i18n
en/fr/es/de/ar. Remaining: host backend legs
(PulseAudio/PipeWire + mic portal enforcement,
power-profiles-daemon/logind profile/timeout/button apply,
notification daemon delivery/focus enforcement,
BlueZ/CUPS/SANE pairing/printing/scanning), live
enforcement and real-host proof in TESTING_BACKLOG.

## Closed 2026-12-19 (Shell update/apps/display/accounts, chief/shell-next18)

Fresh model-only audit: `settings_system_update` (3,602
lines), `settings_apps` (3,340), `settings_display` (3,199)
and `settings_accounts` (2,548) were the largest remaining
shell models with no shared entry point (only `pub mod` in
lib.rs, plus the display Platform helper; no CLI/agent path,
decision logic unconsumed). No substitutions were needed.
`UpdateSurface`/`AppsSurface`/`DisplaySurface`/
`AccountsSurface` in shell_surfaces are the single shared
entry points for the Settings "update-recovery"/
"apps-defaults"/"display-graphics"/"accounts-signin" cards,
CLI `surfaces update|apps|display|accounts ...`, and eight
agent verbs (catalog 751 to 759; all four state verbs
sensitive, all apply verbs host-confirmation-only, agent
writes tighten-only: pause protection and sign-in
requirements only strengthen, defaults/aliases cannot be
granted, startup entries cannot be enabled, no credential/
unlock/reset-execute verb). State persists through guarded
backend state files (SURFACE_BACKEND_MODULES, canonicalized,
atomic 0600, symlink/corrupt refused, bounds refuse,
credential-shaped accounts keys refuse); check, recovery,
uninstall/modify and arrangement execution are labelled
preview plans with honest refusals where no backend
inventory exists; sign-in methods are presence flags only.
Search corpus + Personalization rows deep-link to the
cards; chrome i18n en/fr/es/de/ar. Remaining: host backend
legs (package-manager/update backend, snapshot backend,
default-apps registry/xdg-mime, compositor display apply,
accountsservice/logind), live enforcement and real-host
proof in TESTING_BACKLOG.

## Closed 2026-12-19 (Shell host next6-depth legs, chief/shell-next36)

Audit of base 26c5c57e (shell-next35 next5-depth legs
landed; remaining depth was indexer scale/compaction/GC/
integrity, D-Bus fd-passing/correlation/signatures,
Wayland output/fractional-scale/presentation/tablet-touch,
WASM SIMD depth/relaxed-simd/memory64/annotations, IPP
job progress/supplies/negotiation/events, logind users/
linger/seat/idle, AT-SPI actions/state-diff/text-boundaries/
magnification and kiosk watchdog/IME-learning/swipe/audit):
all eight next6-depth candidates built in the new
`host_next6` module, no substitution, no new dependency
(own-code wire subsets keep the pure-Rust audited-dep
policy), existing panels not rebuilt. One honest
substitution inside leg 1: the 5000-document corpus is
deterministically generated in scope (labelled generated,
segment summaries 0600) rather than 5000 files written to
disk; no user files are read either way. Executed vs
modelled/fixture per leg:

| Leg | Executed for real | Modelled / fixture / owed |
|---|---|---|
| Indexer scale | generated 5000 docs (live=4750 after 250 tombstones, postings=82250), 200 AND queries measured (p50/p95/p99 microseconds reported per run, total-hits=67020), compaction policy 8 segments -> 1, tombstone GC excluded=250, integrity hash chain verified + tamper detected, summary 0600; names hashed, queries never logged | real-home corpus at scale, on-disk segment format interop and live inotify-to-index wiring owed |
| D-Bus fd | fd fixture parse (field 9 count=2, indices [0,1], over-cap and index-beyond-count refused), signature validator (valid 8/8, invalid refused 10/10), serial correlation (matched/duplicate-or-unknown/expired counted, dup serial refused), fake-bus multi-call roundtrip scoped (3 calls, 3 replies correlated, Peer.Ping allowlist); SCM_RIGHTS never sent/received, no live fd, never a live bus | live session bus absent on this VM; real fd passing over SCM_RIGHTS and method calls against a real service owed (refusal stays); names redacted |
| Wayland output | wl_output modes (preferred 2560x1440@144Hz picked, rotated effective size, invalid refused), fractional scale (2560px@180/120 -> 1707 logical, over-scale refused), presentation-time buckets (presented=3 discarded=1), tablet/touch counts (pressure buckets, max-touch=2, dup/over-pressure refused), fake-compositor roundtrip (10 frames) scoped; coordinates/serials never stored | live compositor absent on this VM; real wl_output/fractional-scale/presentation/tablet/touch proof owed |
| Extension WASM vector | f32x4 splat/add/mul/extract lane0=7, i16x8 splat/add/extract lane3=123, v128 store/load lane5=7 over bounded 64KiB memory, relaxed-simd + memory64 + third-party refusals distinct/pre-opcode, custom annotations parsed (2 sections, name-section hash only), audit 0600; first-party checksum allowlist only | third-party extension execution under sandbox enforcement with cryptographic signature verification owed; FNV-1a checksum, no crypto claim; relaxed-simd/memory64/full SIMD proposals not implemented |
| IPP progress | job progress polling loopback (3 Get-Job-Attributes polls, processing 3/10 -> 7/10 -> completed 10/10, percent=100 terminal), supply levels (low=1 empty=1 unknown=1, over-range refused), media/copies negotiation (2 substitutions named, exact request 0), subscription events parsed fixture (2 events), mutating ops refused 2/2, non-loopback refused | real CUPS/printer proof owed; polling/events fixture+fake-server only, nothing prints/cancels/subscribes |
| Session logind users | user/session enumeration fixture (3 users, names redacted to len+hash, file 0600), linger model (kept-by-linger vs stops-at-logout), seat multi-session (3 sessions, 1 active, switch assessed not executed, dup/unknown refused), idle schedule assessment (lock in 600s, threshold-reached suspend assessed, unknown action refused) | real logind enumeration/linger/seats/VT switching/idle actions and display-manager lock/unlock owed; no power/lock/switch execution exists |
| AT-SPI action | action/keybinding model (4 actions, 1 keybinding conflict, unknown action + bad index refused, fixture performs counted), state-change diff (added=2 removed=1 changed-nodes=3), text boundaries (words/lines/sentences by offsets only), magnification tracking (2x visible 960x540, clamped origins, zoom refused); contents never stored | real AT-SPI registry/screen-reader proof owed; fixture-executed, no real action invoked |
| Kiosk watchdog/IME | watchdog policy in scoped registry (threshold 3, restarts decided=2, cap escalation=1, backoff 20s, token refusal; nothing launched/killed), IME learning refusal (2 requests refused, candidate lengths only, nothing retained), OSK swipe lengths model (path/direction counts only), session audit verification (4 lines verified, tamper detected, 0600 counts-only) | real kiosk lockdown, live IME engine, OSK surface, watchdog process control and physical exit gesture owed |

Safety: scoped dirs only (absolute, no parent
components, symlinks refused), fixed allowlists,
caps/timeouts, network limited to the 127.0.0.1
ephemeral fake IPP server and scoped Unix sockets,
counts-only journal/agent forms, no credential/unlock/
power/print/extension-execute verb or CLI op exists
(asserted in tests). Card buttons run the legs (Scale /
D-Bus FD / Wayland output / WASM vector / IPP progress /
Users/seat / A11y actions / Kiosk watchdog; chrome i18n
en/es/fr/de/ar). Agent verbs `hostlegs9_state`
(sensitive, counts/journal tails) and `hostlegs9_assess`
(host-confirmation-only, plan/assess only). Catalog 861
to 863 measured from the pin test. Remaining shell
backlog: real-host proof of every leg in TESTING_BACKLOG
(real-home indexer scale + live inotify, live session-bus
fd passing/calls, compositor output/scale/presentation/
tablet/touch, CUPS/IPP progress/supplies/events, logind
enumeration/linger/seat-switch/idle/display-manager lock,
AT-SPI registry/screen reader, kiosk lockdown + IME
engine + OSK + watchdog process control, extension
runtime with cryptographic verification and fuller WASM
proposals). No live enforcement beyond the
scoped/generated/fixture/loopback/fake-socket execution
above is claimed.

## Closed 2026-12-19 (Shell host next5-depth legs, chief/shell-next35)

Audit of base 5fb65371 (shell-next34 next4-depth legs
landed; remaining depth was indexer query/segments, D-Bus
signal emission/nested variants, Wayland drag/subsurfaces/
popup/input, WASM SIMD/tail-call/proposal refusals, IPP
job templates/subscriptions, logind session class/runtime
dir/redaction/scheduling, AT-SPI hyperlink/image/value/
focus/announcements and kiosk multi-app/IME switching):
all eight next5-depth candidates built in the new
`host_next5` module, no substitution, no new dependency
(own-code wire subsets keep the pure-Rust audited-dep
policy), existing panels not rebuilt. Executed vs
modelled/fixture per leg:

| Leg | Executed for real | Modelled / fixture / owed |
|---|---|---|
| Indexer query | phrase (hits=1, reversed=0), prefix (hits=2), title/ext field queries over scoped positional corpus, malformed grammar refused 6/6, snippet offsets/hash model, segment merge 3+2 docs -> 4 with 1 collision resolved over 0600 segment files, stats (distinct terms/postings/avg), watch snapshot diff added/changed/removed=1/1/1; names hashed, queries never logged | real-home corpus, live inotify-to-index wiring and query-language interop owed |
| D-Bus signal | signal emission encoder (type=4 PropertiesChanged, 136 bytes, non-allowlisted refused 2/2), Properties.Set refusal before any byte, nested a{sv} parse (keys=3 ao-paths=2 nested-variants=1 scalars=1), error mapping (unknown never echoed), peer-to-peer fake-socket roundtrip scoped; never sent to a live bus | live session bus absent on this VM; real signal delivery/subscription and Properties.Set against a real service owed (refusal stays); names redacted |
| Wayland DnD | drag model (offer/enter/accept/drop/finish, mime + unoffered-accept refused, drop hashed+counted), subsurface stacking order [4,2,3] with ancestor-cycle refusal, xdg_popup flip+slide placement in 800x600, keyboard repeat schedule (25 repeats), pointer axis step accumulation with remainder, fake-compositor frame roundtrip (6 frames) scoped | live compositor absent on this VM; real wl_data_device/subsurfaces/popup/input proof owed |
| Extension WASM SIMD | v128.const + i32x4.add lane2=33, splat/replace/mul lane1=14, i8x16.shuffle lane0=0x04030201, return_call tail-call result=42, exception try/catch + atomics prefix + GC prefix + third-party refusals pre-opcode/distinct, audit 0600; first-party checksum allowlist only | third-party extension execution under sandbox enforcement with cryptographic signature verification owed; FNV-1a checksum, no crypto claim; full SIMD/exceptions/GC/threads proposals not implemented |
| IPP template | job template validation (unsupported refused 5/5), defaults negotiation (3 substitutions named, negotiated valid), subscription lease states active/renew-soon/expired with create/renew send refusal, fake-server Get-Printer-Attributes typed groups loopback (operation-group=2 printer-group=8 ints=2 bools=2 printer-state=3; text lengths only) | real CUPS/printer proof owed; templates/subscriptions plan-only, never sent; nothing prints |
| Session logind class | session class/type combos valid 3/3 refused 3/3, runtime dir canonical model with hashed path and non-canonical refusal, inhibitor who/why redaction (lengths+hashes), scheduled power assessment (daily/weekly next-elapse model, malformed refused); scoped state 0600 | real logind sessions/seats/runtime dirs, inhibitor fds, user switching and display-manager lock/unlock owed; no power/lock/switch execution exists |
| AT-SPI hyperlink | hyperlink scheme allowlist (javascript/data refused, URI hashed), image extents/aspect, value clamp+snap+percent, document attributes allowlist (lengths only), focus tracking in fixture tree (disabled skipped, wrap + previous), announcement dedupe window (delivered=3 suppressed=1); contents never stored | real AT-SPI registry/screen-reader proof owed; fixture-executed |
| Kiosk multi/IME | multi-app policy in scoped registry (concurrency cap + not-allowed denied counted, confirm-token refusal; nothing launched), IME language cycle/switch with RTL detection and outside-set refusal, OSK prediction lengths only, lockdown audit export hash-chained 0600 counts-only | real kiosk lockdown, live IME engine, OSK surface and physical exit gesture owed |

Safety: scoped dirs only (absolute, no parent
components, symlinks refused), fixed allowlists,
caps/timeouts, network limited to the 127.0.0.1
ephemeral fake IPP server and scoped Unix sockets,
counts-only journal/agent forms, no credential/unlock/
power/print/extension-execute verb or CLI op exists
(asserted in tests). Card buttons run the legs (Query /
D-Bus signal / Wayland DnD / WASM SIMD / IPP template /
Session class / A11y links / Kiosk multi; chrome i18n
en/es/fr/de/ar). Agent verbs `hostlegs8_state`
(sensitive, counts/journal tails) and `hostlegs8_assess`
(host-confirmation-only, plan/assess only). Catalog 859
to 861 measured from the pin test. Remaining shell
backlog: real-host proof of every leg in TESTING_BACKLOG
(live session-bus signal delivery/subscription,
compositor drag/subsurfaces/popup/input, CUPS/IPP job +
subscription lifecycle, logind sessions/seats/inhibitor
fds/user-switch/display-manager lock, AT-SPI registry/
screen reader, kiosk lockdown + IME engine + OSK,
extension runtime with cryptographic verification and
fuller WASM proposals, indexer query/segments at
real-home scale with live inotify wiring). No live
enforcement beyond the scoped/fixture/loopback/
fake-socket execution above is claimed.

## Closed 2026-12-19 (Shell host next4-depth legs, chief/shell-next34)

Audit of base c725b533 (shell-next33 next3-depth legs
landed; remaining depth was indexer persistence, D-Bus
introspection/GetAll, Wayland surface/input, WASM
multi-value/bulk/funcref, IPP job planning, logind
inhibitor timing, AT-SPI component/selection/table and
kiosk policy/IME paging): all eight next4-depth
candidates built in the new `host_next4` module, no
substitution, no new dependency (own-code wire subsets
keep the pure-Rust audited-dep policy), existing panels
not rebuilt. Executed vs modelled/fixture per leg:

| Leg | Executed for real | Modelled / fixture / owed |
|---|---|---|
| Indexer persistence | format v2 write/read/checksum-verify scoped (4 live docs, 14 terms, symlink refused), v1-to-v2 migration (2 docs), corruption detected by checksum and quarantined rename-aside (nothing deleted), compaction (tombstone dropped, 314->256 bytes), ranked query (top score 3, ordering verified; query never logged), watch+index snapshot integration (probe add top score 4, remove tombstoned); names hashed, contents never stored | real-home corpus, inotify-to-index live wiring and index format interop owed |
| D-Bus introspection | method-return/error fixture parsing (error name retained, sender redacted), introspection XML subset parser (allowlisted interface parsed methods/signals/properties counted, non-allowlisted refused, DOCTYPE/ENTITY refused), object-path (3/3 accept, 5/5 refuse) and bus-name (3/3, 6/6) validators, scoped fake-bus Properties.GetAll roundtrip over Unix socket (a{sv} keys=3 s/u/b counted, values never retained) | live session bus absent on this VM; real-bus introspection/GetAll and signal delivery owed; no mutating call exists |
| Wayland surface | wl_surface attach/commit machine (damage committed, double-frame and released-buffer reattach refused), frame sequencing (out-of-order refused), xdg_toplevel configure states (maximized/tiled, ack discipline, stale serial refused), pointer/keyboard event models (counts only, unfocused key refused), scoped fake-compositor create/attach/damage/frame/commit roundtrip (frame-done + buffer release) | live compositor absent on this VM; real compositor surface/input proof owed |
| Extension WASM bulk | multi-value pair sum=42 via block type-index, sign-extension sum=-32896, saturating truncation (1e30->i32::MAX, NaN->0, -inf->i64::MIN), bulk memory fill+copy+load8 sum=342 with out-of-bounds copy trap, funcref call_indirect+ref.is_null+table.size=116, component-model and third-party refusals pre-opcode, audit log 0600; first-party checksum allowlist only | third-party extension execution under sandbox enforcement with cryptographic signature verification owed; FNV-1a checksum, no crypto claim |
| IPP jobs | Validate-Job/Create-Job plan-only builders (encoded lengths measured, send refusal executed, Print-Job plan and non-loopback URI refused), printer-state-reasons severity model (unknown counted, never retained), document-format negotiation (octet-stream skipped), scoped fake-server Get-Job-Attributes roundtrip on 127.0.0.1 ephemeral (job-state/impressions; text lengths only) | real CUPS/printer proof owed; job creation is plan-only, never sent; nothing prints |
| Session logind inhibitors | inhibitor block/delay timing in scoped state (delayed inside 5s cap, allowed after cap, block until release, double-release and bad-what refused), idle/lock hint propagation (flip at timeout, activity clears), seat device fixture model (graphical seat detection, sysfs paths hashed), power plan assessment only | real logind inhibitor fds, seat attach, user switching and display-manager lock/unlock owed; no power/lock/switch execution exists |
| AT-SPI component | component bounds containment/intersection/point-hit, selection model (multi/single, out-of-range refused), table model (cell index arithmetic, row/column selection), event listener registration over allowlisted classes (deliver/deregister, non-allowlisted refused), cache refresh plan; contents/payloads never stored | real AT-SPI registry/screen-reader proof owed; fixture-executed |
| Kiosk policy/IME | session policy enforcement in scoped registry (allowlist launch plan, denied counted, policy change without confirm token refused; nothing launched), IME candidate paging (11 candidates, 3 pages, lengths only, bad slot refused), on-screen keyboard layout model (33 keys, row widths), exit audit journal append-only 0600 with token-gated plan-only exit | real kiosk lockdown, live IME engine and physical exit gesture owed |

Safety: scoped dirs only (absolute, no parent
components, symlinks refused), fixed allowlists,
caps/timeouts, network limited to the 127.0.0.1
ephemeral fake IPP server and scoped Unix sockets,
counts-only journal/agent forms, no credential/unlock/
power/print/extension-execute verb or CLI op exists
(asserted in tests). Card buttons run the legs
(Persist / D-Bus introspect / Wayland surface / WASM
bulk / IPP jobs / Inhibitors / A11y component / Kiosk
policy; chrome i18n en/es/fr/de/ar). Agent verbs
`hostlegs7_state` (sensitive, counts/journal tails) and
`hostlegs7_assess` (host-confirmation-only, plan/assess
only). Catalog 857 to 859 measured from the pin test.
Remaining shell backlog: real-host proof of every leg
in TESTING_BACKLOG (live session-bus introspection/
GetAll/subscription, compositor surface/input, CUPS/IPP
job lifecycle, logind inhibitor fds/seats/user-switch/
display-manager lock, AT-SPI registry/screen reader,
kiosk lockdown + IME engine, extension runtime with
cryptographic verification, indexer persistence at
real-home scale with live inotify wiring). No live
enforcement beyond the scoped/fixture/loopback/
fake-socket execution above is claimed.

## Closed 2026-12-19 (Shell host next3-depth legs, chief/shell-next33)

Audit of base d08093ef (shell-next32 next2-depth legs
landed; remaining depth was recursive inotify, D-Bus
live-if-present, Wayland live-if-present, WASM
typed/control/table/memory depth, IPP
Get-Printer-Attributes/Get-Jobs depth, logind depth,
AT-SPI registry depth and kiosk/IME depth): all eight
next3-depth candidates built in the new `host_next3`
module, no substitution, no new dependency (own-code
inotify syscall subset and wire subsets keep the
pure-Rust audited-dep policy), existing panels not
rebuilt. Executed vs modelled/fixture per leg:

| Leg | Executed for real | Modelled / fixture / owed |
|---|---|---|
| Recursive inotify | scoped tree scan (depth<=4, dirs<=64, files<=512, symlinked dir refused), watch-limit accounting (whole plan refuses over limit), real recursive kernel watches over the scoped tree (17 kernel events in CLI smoke), newly created subdir watch added from the create event, rm_watch + ignored accounting, rename cookie pairing (3 paired, 0 unpaired), burst coalescing, synthetic-overflow-triggered rescan diff executed; names counted, never stored | real-home-scale recursive watch, watch-limit behaviour against a real user home and fsnotify limits owed |
| D-Bus live | session-bus address parsing (unix:path only; abstract refused), connect with 750ms timeouts + AUTH EXTERNAL / Hello / GetNameOwner read-only client executed end-to-end against a scoped fake bus on a Unix socket (guid/unique names counted by length, redacted), bounded signal queue backpressure/coalescing/priority retention executed | live session bus absent on this VM (honest unavailable row); real-bus Hello/GetNameOwner and AddMatch signal subscription/delivery owed |
| Wayland live | display socket path resolution, get_registry+sync roundtrip client executed against a scoped fake compositor (4 globals parsed, callback done), wl_shm pool model (overlap/format/extent/shrink/destroyed refusals), wl_buffer lifecycle machine (early-destroy refused), frame callback model (double-request/backwards-timestamp refused) | live compositor absent on this VM (honest unavailable row); real compositor registry/shm/buffer/frame proof owed |
| Extension WASM control | typed interpreter depth executed for first-party generated modules only (checksum allowlist): i64=42, f32=3.75, f64=6, block/loop/if/br sum=55, call_indirect via table=22 with exact type check (bad-type type-mismatch, oob undefined-element traps), memory store/load=1235 (oob memory-oob trap), per-class fuel accounting summing to total, audit log 0600; third-party and mutated modules refused pre-opcode | third-party extension execution under sandbox enforcement with cryptographic signature verification owed; FNV-1a checksum, no crypto claim |
| IPP attrs | Get-Printer-Attributes + Get-Jobs request builders (read-only op allowlist; mutating ops and non-loopback URIs refuse in the encoder) and typed response parsers executed against a scoped fake server on 127.0.0.1 ephemeral, loopback asserted both sides (printer-state/queued counts, 3 job states; text values lengths only), subscription lease/event-allowlist/sequence model, hold/release plan with confirm-token binding | real CUPS/printer proof owed; hold/release/subscription creation are plan/model only, never encoded or sent |
| Session logind | session/seat fixture property model (allowlisted keys, user/session names counted/redacted, non-allowlisted keys refused), inhibitor delay-lock timing executed in scoped state (delayed inside window, allowed after timeout, dup-held, released after last close), idle-hint propagation (notify once, idle_for, backwards-clock refusal), user-switching plan with seat-shape and lock-screen refusals | real logind inhibitor fds, seat attach, user switching and display-manager lock/unlock owed; no power/lock/switch execution exists |
| AT-SPI registry | registry/application tree model (6 nodes, relations validated, focused node, role/state/relation allowlists, duplicate/orphan refusals), editable-text lengths model (insert/select/delete/caret, readonly refusal; contents never stored), announcement priority queue (assertive-first drain, coalescing, counted drops, expiry) | real AT-SPI registry/screen-reader proof owed; fixture-executed |
| Kiosk/IME | allowlist enforcement over the scoped registry + process-launch plan (exec-prefix allowlist, shell-metacharacter/argv-cap refusals; nothing launched), IME composition state machine (compose/candidates/paging/commit/cancel, illegal-transition refusals, preedit lengths only), gesture sequence verifier (timing windows, wrong-order/too-fast/replay refusals) | real kiosk lockdown, live IME engine and physical exit gesture owed |

Safety: scoped dirs only (absolute, no parent
components, symlinks refused), fixed allowlists,
caps/timeouts, network limited to the 127.0.0.1
ephemeral fake IPP server and scoped Unix sockets,
counts-only journal/agent forms, no credential/unlock/
power/print/extension-execute verb or CLI op exists
(asserted in tests). Card buttons run the legs
(Recursive / D-Bus live / Wayland live / WASM control /
IPP attrs / Logind / A11y registry / Kiosk IME; chrome
i18n en/es/fr/de/ar). Agent verbs `hostlegs6_state`
(sensitive, counts/journal tails) and `hostlegs6_assess`
(host-confirmation-only, plan/assess only). Catalog 855
to 857 measured from the pin test. Remaining shell
backlog: real-host proof of every leg in
TESTING_BACKLOG (live session-bus subscription and
read-only calls, compositor registry/shm/buffer/frame,
CUPS/IPP, logind inhibitor fds/seats/user-switch/
display-manager lock, AT-SPI registry/screen reader,
kiosk lockdown + IME engine, extension runtime with
cryptographic verification, recursive inotify watch at
real-home scale). No live enforcement beyond the
scoped/fixture/loopback/fake-socket execution above is
claimed.

## Closed 2026-12-19 (Shell host next2-depth legs, chief/shell-next32)

Audit of base cd2f2719 (shell-next31 next-depth legs
landed; remaining depth was a real inotify watch leg,
D-Bus signal subscription execution, Wayland xdg
configure/ack depth, a WASM interpreter subset, IPP
localhost framing execution, logind lock/seat depth,
AT-SPI event/text/action depth and kiosk/IME gate
depth): all eight next2-depth candidates built in the
new `host_next2` module, no substitution, no new
dependency (own-code inotify syscall subset and wire
subsets keep the pure-Rust audited-dep policy), existing
panels not rebuilt. Executed vs modelled/fixture per leg:

| Leg | Executed for real | Modelled / fixture / owed |
|---|---|---|
| inotify watch | own-code inotify_init1/inotify_add_watch (nonblocking, cloexec) over the scoped demo corpus: real create/modify/rename/delete mutations produced 13 kernel events in CLI smoke, parsed (16-byte headers, name lengths only) and batched by kind; synthetic queue-overflow event parsed with rescan-required; polling snapshot-diff fallback executed; state 0600, names counted never stored | recursive inotify watch over a real home directory at scale, watch-limit (max_user_watches) handling, background daemon/indexer integration; non-Linux hosts report honest unavailable + fallback |
| D-Bus signals | match-rule validation for a 5-signal allowlist (PropertiesChanged, NameOwnerChanged, PrepareForSleep/Shutdown, SessionNew; eavesdrop, method-call, unknown interface, arg-filter and missing-type rules refused in tests), subscription model (duplicate/cap/unknown-unsubscribe refusals, delivery matching), PropertiesChanged sa{sv}as fixture encode/parse (2 changed, 1 invalidated, string values length-only), NameOwnerChanged sss fixture parse + appeared/changed-owner/vanished model (unique names never surfaced), 254 truncation prefixes no-panic; live socket stat-only (this VM: unavailable, honestly) | live AddMatch subscription and signal delivery against a real session bus/login1/a11y bus; any mutating call (no encoder exists) |
| Wayland xdg | wl_output geometry/mode/scale/done + wl_seat capabilities/name + xdg_wm_base ping/pong event-sequence model over encoded fixtures, xdg_surface configure/ack state machine (strictly increasing serials, stale/duplicate/unknown ack refused, deferred 0x0 size), fractional-scale numerator/120 model (2560x1440 at 180/120 -> 1707x960 logical, out-of-range refused), clipboard-offer model (mime allowlist, offered-check, 16 MiB announced-size cap; contents never stored); live display stat-only (this VM: unavailable) | live compositor configure/ack, fractional-scale and clipboard transfer; binding globals, moving/focusing/launching windows |
| Extension WASM interp | fuel-metered interpreter subset executed for first-party generated modules only (checksum allowlist): i32.const/locals/add/sub/mul/div_s/eqz/drop, gated capability calls (panel_log granted, announce capability-denied trap), memory.grow past the 2-page cap traps, unreachable traps, 50-fuel out-of-fuel vs 100000-fuel result=200, third-party-shaped module refused not-first-party before any opcode, audit log 0600 in scoped state | executing third-party code under a real WASM runtime with cryptographic signature verification and sandbox enforcement (FNV-1a checksum is structure evidence only, no crypto claim) |
| IPP localhost | job/printer state-transition models (legal paths plus stopped->processing and terminal-state-exit refusals), attribute-group parser depth (per-group attribute/value counts incl. additional values), real HTTP IPP framing executed against a scoped fake server bound to 127.0.0.1:0 (ephemeral, loopback asserted on bind and peer, 2s timeouts, size caps, server-side request-line/content-type/content-length/op validation, HTTP 200, 10 response attributes parsed client-side) | live IPP against a real CUPS with printers/jobs, supplies levels, print/cancel execution (does not exist; read-only Get-Printer-Attributes only) |
| Session lock/seat | inhibitor fd model (allowlisted what/mode, dup refcounts, close releases only after the last fd, delay locks expire after the 5s model window, non-allowlisted refused), idle-action model (active/warning/action/inhibited stages), seat-attach fixture model (2 seats, attach/detach counts, unknown seat/class refused, device paths never kept), session lock state machine (lock/unlock paths incl. failed-unlock return, illegal transitions refused); scoped state 0600 | real logind inhibitor fds, live seat attach, display-manager lock/unlock and guest switching, any power/session action execution (does not exist; no credential handling) |
| AT-SPI events | focus/state-change/selection/announcement event fixture model with burst coalescing (8 events, 5 kept, 3 coalesced in a 250ms window), text-interface model (character count/caret/selection ranges/word-range over lengths only, overflow refused, contents never stored), action-interface plan (known action planned, unknown refused; DoAction never runs) | live AT-SPI bus events/tree/text with a screen reader, performing actions, input injection (does not exist) |
| Kiosk/IME gate | launch-gate execution over the scoped registry file (assigned/allowed allow, blocked/unknown deny with reasons, registry 0600), IME candidate commit model (composition/candidate lengths only, commit/cancel clear all state, oversize refused, typed content never retained), exit-gesture timing model (corner sequence + hold/window guards, too-fast/wrong-order/expired refused) | real assigned-access lockdown enforcement, live IME engine composition, physical exit gesture, launching apps from the gate (does not exist) |

Safety: scoped dirs only (absolute, no parent
components, symlinks refused), fixed allowlists,
caps/timeouts, network limited to the 127.0.0.1
ephemeral fake IPP server, counts-only journal/agent
forms, no credential/unlock/power/print/
extension-execute verb or CLI op exists (asserted in
tests). Card buttons run the legs (Inotify watch /
D-Bus signals / Wayland xdg / WASM interp / IPP
localhost / Lock + seats / A11y events / Kiosk gate;
chrome i18n en/es/fr/de/ar). Agent verbs
`hostlegs5_state` (sensitive, counts/journal tails) and
`hostlegs5_assess` (host-confirmation-only, plan/assess
only). Catalog 853 to 855 measured from the pin test.
Remaining shell backlog: real-host proof of every leg
in TESTING_BACKLOG (live session-bus signal
subscription, compositor configure/ack/scale/clipboard,
CUPS/IPP, logind inhibitor fds/seats/display-manager
lock, AT-SPI events/text/actions with a screen reader,
kiosk lockdown + IME engine, extension runtime with
cryptographic verification, recursive inotify watch at
real-home scale). No live enforcement beyond the
scoped/fixture/loopback execution above is claimed.

## Closed 2026-12-19 (Shell host next-depth legs, chief/shell-next31)

Audit of base 603b09fb (shell-next30 depth legs landed;
remaining depth was indexer watch execution, D-Bus
property reads, Wayland protocol depth, WASM validation
depth, IPP parser hardening, session inhibitor/idle
depth and AT-SPI tree depth): all seven next-depth
candidates built in the new `host_next` module, no
substitution, no new dependency, existing panels not
rebuilt. Executed vs modelled/fixture per leg:

| Leg | Executed for real | Modelled / fixture / owed |
|---|---|---|
| Indexer watch | scoped polling watcher over the scoped demo corpus: bounded snapshot (5000-file cap, symlinks skipped) diff with added/changed/removed/renamed/same counts, debounce coalescing model, query-cache invalidation execution, generated 600-file corpus scale run (snapshot+diff timing measured and labelled), snapshot checksum corruption detection + rebuild recovery with the corrupt copy renamed aside (never deleted); snapshot/cache 0600, queries never journalled, agent counts only | inotify/fanotify watch on a real home directory at scale, background watcher daemon, multi-root corpora |
| D-Bus properties | own-code wire subset extended to Properties.Get (ss body) and GetAll for a fixed read-only allowlist (org.freedesktop.DBus Features, login1 Manager IdleHint/InhibitorsMax, a11y Status IsEnabled/ScreenReaderEnabled; non-allowlisted reads refused in tests), a{sv} variant parser (string values length-only), AddMatch signal-rule model for allowlisted signals, truncation-prefix + mutation no-panic hardening runs; fixture-executed always, live socket stat-only (this VM: unavailable, honestly) | live property reads against a real session bus/login1/a11y bus, live signal subscription, any mutating call (no encoder exists) |
| Wayland/X11 protocol | wl_registry.global encode/parse for 6 globals with version verification, wl_output geometry/mode/scale/done model (out-of-range scale and unknown opcode refused), wl_seat capability decode, xdg ping/pong serial model, handshake state machine (legal path to Ready, illegal jump refused), X11 setup-reply fixture parse (protocol/screens/formats counts only); live Wayland/X11 sockets stat-only (this VM: unavailable) | live handshake/registry/output/seat events against a real compositor, binding globals, moving/focusing/launching windows |
| Extension WASM depth | deep validation: canonical section order, import/export tables, start-function refusal, memory initial/max refusal over the 64-page cap, non-allowlisted import refusal, function/code count match (4 hostile variants refused in tests); capability-gate audit-log execution in scoped state (bounded, 0600); update/rollback execution over scoped version slots with hash verification and tampered-staged refusal | executing third-party code under a real WASM runtime with cryptographic signature verification (nothing executes; FNV slot hashes are structure evidence only) |
| CUPS IPP hardening | deep response parser (printer/job state enums, printer-state-reasons incl. additional-value keywords, job-state-reasons, queued count; names counted never shown), printer-reason severity and job-state label models, every truncation prefix refused, full single-byte mutation sweep no-panic, localhost HTTP framing fixture parse (status/content-type/content-length verified, chunked refused labelled); 127.0.0.1:631 connect probe (this VM: unavailable) | live IPP against a real CUPS (no IPP is sent live by design), supplies levels, print/cancel execution (does not exist) |
| Session inhibitor/idle | inhibitor lock model execution persisted in scoped state (allowlisted what/mode, block/delay/allowed decisions, release re-allows, non-allowlisted refused; holder names length-only), idle-hint model (threshold + inhibitor interaction), seat/session property diff execution from fixtures (changed keys only), guest-switching plan depth | real logind inhibitor locks, live seat/session properties, display-manager guest switching, any power/session action execution (does not exist) |
| Accessibility tree | AT-SPI tree-walk model from a fixture (13 nodes, focusable/role/depth counts, node+depth caps with labelled truncation), announcement priority-queue execution (assertive preempts polite, expiry dropped, duplicates coalesced; text length-only), magnification viewport model (scale clamped 1..=4, viewport clamped inside the screen following focus) | live AT-SPI tree reads with a screen reader, live announcements, changing magnifier/contrast live, input injection (does not exist) |

Safety: scoped dirs only (absolute, no parent components,
symlinks refused), fixed allowlists, caps/timeouts,
network limited to a 127.0.0.1 connect probe, counts-only
journal/agent forms, destructive recovery is
rename-aside with backup, no
credential/unlock/power/print/extension-execute verb or
CLI op exists (asserted in tests). Card buttons run the
legs (Watch index / D-Bus props / Wayland proto / WASM
deep / IPP hardened / Inhibitors / A11y tree; chrome
i18n en/es/fr/de/ar). Agent verbs `hostlegs4_state`
(sensitive, counts/journal tails) and `hostlegs4_assess`
(host-confirmation-only, plan/assess only). Catalog 851
to 853 measured from the pin test. Remaining shell
backlog: real-host proof of every leg in TESTING_BACKLOG
(live session bus property reads and signal subscription,
CUPS/IPP, compositor handshake/registry/output/seat,
logind inhibitors/properties and display-manager
switching, AT-SPI tree/announcements with a screen
reader, IME, kiosk enforcement, extension runtime with
cryptographic verification, inotify indexer watch at
real-home scale). No live enforcement beyond the
scoped/fixture execution above is claimed.

## Closed 2026-12-19 (Shell host-depth legs, chief/shell-next30)

Audit of base 28e5d5c3 (shell-next29 executors landed;
remaining depth was indexer watch/incremental, a D-Bus
client leg, IPP, extension runtime, compositor protocol,
session and accessibility depth): all seven depth
candidates built in the new `host_deep` module, no
substitution, no new dependency (the D-Bus wire subset is
small enough to own, keeping the pure-Rust audited-dep
policy intact), existing panels not rebuilt. Executed vs
modelled/fixture per leg:

| Leg | Executed for real | Modelled / fixture / owed |
|---|---|---|
| Indexer depth | scoped v2 index (mtime/size/hash) over the scoped demo corpus: build, rename detection by hash, changed/removed/same counts, tombstones, compaction execution with backup copy, term-frequency + recency ranked query, integrity re-hash verify, rebuild-plan execution; index 0600, queries never journalled, agent counts only | inotify/watch on a real home directory at scale, multi-root corpora |
| D-Bus read-only | own-code wire subset: AUTH EXTERNAL + Hello/ListNames/GetNameOwner(org.freedesktop.DBus) encoder/decoder with caps/timeouts and counts-only redaction; fixture encode/parse executed always; live client executes only when a session-bus socket exists (this VM: unavailable, honestly) | live-bus proof on a real desktop session, other read-only interfaces (only org.freedesktop.DBus is ever called; no mutating-call encoder exists) |
| CUPS IPP | Get-Printer-Attributes/Get-Jobs encoding (read-only allowlist + ipp://localhost URI enforced, Print-Job/Cancel-Job refused in tests) and response parsing over a recorded-shape fixture (counts only, names never returned); localhost-only 127.0.0.1:631 connect probe (this VM: unavailable) | live IPP against a real CUPS (no IPP is sent live by design), supplies levels, print/cancel execution (does not exist) |
| Extension runtime | WASM core-module validation (magic/version/section walk, component-model refused), manifest validation against the real verify + grant ledger, in-process capability gate for first-party test modules: declared/granted/attempted, deny-by-default, credentials always denied, fuel/memory/call counter caps, revocation enforced in the gate, counters 0600 | executing third-party code under a real WASM runtime with cryptographic signature verification (nothing executes) |
| Compositor depth | Wayland socket stat ($XDG_RUNTIME_DIR/$WAYLAND_DISPLAY, path redacted), X11 socket count, wl_display get_registry encode + recorded global-event parse, DRM connector/mode counts from sysfs (no serials), window sync diff execution in scoped state (0600) | live Wayland/X11 handshake and registry against a real compositor, moving/focusing/launching windows |
| Session depth | logind seat/session property parsing from a recorded fixture (counts only), live read-only seat/runtime-dir counts, idle/inhibitor model execution in scoped state, lock/session action journal (plans only) | live logind D-Bus properties, display-manager sign-in/switching, any power/session action execution (does not exist) |
| Accessibility depth | AT-SPI registry fixture app-tree counts, announcement queue model (assertive-first drain), magnification/focus tracking model in scoped state; bus presence redacted (this VM: unavailable); no typed content accepted or stored | live AT-SPI registry/tree reads with a screen reader, changing magnifier/contrast live |

Safety: scoped dirs only (absolute, no parent components,
symlinks refused), caps/timeouts on every socket/file
read, network limited to a 127.0.0.1 connect probe,
counts-only journal/agent forms, no
credential/unlock/power/print/extension-execute verb or
CLI op exists (asserted in tests). Card buttons run the
legs (Deep index / Probe D-Bus / Probe IPP / Runtime
gate / Deep compositor / Deep session / Deep access;
chrome i18n en/es/fr/de/ar). Agent verbs
`hostlegs3_state` (sensitive, counts/journal tails) and
`hostlegs3_assess` (host-confirmation-only, plan/assess
only). Catalog 849 to 851 measured from the pin test.
Remaining shell backlog: real-host proof of every leg in
TESTING_BACKLOG (live session bus, CUPS/IPP, compositor,
logind/display manager, AT-SPI/screen reader, IME, kiosk
enforcement, extension runtime with cryptographic
verification, indexer watch at scale). No live
enforcement beyond the scoped/fixture execution above is
claimed.

## Closed 2026-12-19 (Shell host legs session/CUPS/indexer/IME/compositor/kiosk/sandbox, chief/shell-next29)

Audit of base 3a83fed4 (shell-next28 executors landed;
remaining legs were compositor/session/CUPS/indexer/IME/
kiosk/accessibility, extension runtime/sandbox and
display-manager guest): all seven executor candidates
built for real where provable on this VM in `host_exec`,
no substitution, existing panels not rebuilt. Executed vs
modelled per leg:

| Leg | Executed for real | Still modelled / owed |
|---|---|---|
| Session/power | fixed-argv `loginctl list-sessions/list-seats --no-legend` parsed to counts only (ids/users/seats redacted), `/run/user` numeric-dir count, seat entry count, XDG session env presence redacted, sysfs power-supply type counts, `/sys/power/state` + `mem_sleep` capability tokens; on this VM loginctl degraded (no logind), honestly | logind D-Bus calls, display-manager sign-in/switching, any power/session action execution (plans stay non-executing by design) |
| CUPS/print | fixed-argv `lpstat -r/-p/-o/-d` parsed to scheduler/printer-by-state/queue/default counts (names, owners, titles redacted), CUPS socket stat, PPD count; on this VM all unavailable (no lpstat/CUPS), honestly | IPP requests, print/pause/cancel/reorder execution, supplies levels from a real printer |
| Indexer/search | scoped walk with caps (2000 files, depth 8, 1 MiB content) and skip rules (symlinks counted, never followed; hidden/VCS/build dirs skipped), token index 0600 in scoped state, incremental added/changed/unchanged/removed, measured build/query, panel relative-path matches, counts-only agent form | indexing a real home directory at scale, inotify/watch updates, web provider (stays off by default) |
| IME/accessibility | GTK/QT/XMODIFIERS/GLFW input-method and AT-SPI env presence redacted, AT-SPI bus socket stat (path never shown), candidate-window model execution in scoped state (counts only, no typed input accepted or stored), shortcut conflict re-check execution over panel state (finds the seeded alt-shift-print conflict) | real IME composition, AT-SPI registry/tree reads, binding shortcuts or changing contrast/magnifier/narrator live |
| Compositor | WAYLAND_DISPLAY/DISPLAY/XDG_SESSION_TYPE/XDG_CURRENT_DESKTOP presence redacted, DRM card/connector/connected/EDID-presence counts (serials never parsed), window/desktop sync plan over modelled desktops/rules | compositor protocol calls, moving/focusing/launching windows, layout apply visible live |
| Kiosk | launch-plan allowed/denied decisions over kiosk panel state incl. deny-by-default unknown apps, exit-gesture verification model with persisted counters in scoped state | real session lockdown/enforcement, admin-authenticated exit |
| Extension sandbox | declared vs granted vs simulated attempted access decisions for panel/actions/tray/search/network/filesystem/credentials against real verification + grant ledger, deny by default, credentials always denied, attempt log 0600 | extension runtime executing third-party code under enforcement, cryptographic signature verification |

Safety: probes are a fixed argv allowlist from fixed
system paths, no shell, 2s timeout, output cap, counts/
presence only (no user/session/printer names, serials,
contents or environment values shown or journalled);
scoped execution touches only the scoped state dir
(absolute, symlinked components refused; indexer root
explicit and read-only, index/state files 0600); no
credential/unlock/power-execute/print-execute/cancel/
compositor-control/kiosk-enable/extension-execute verb
or CLI op exists, asserted in tests. Card buttons run the
legs (Probe session/CUPS/IME/display, Build index, Kiosk
proof, Sandbox proof; chrome i18n en/es/fr/de/ar). Agent
verbs `hostlegs2_state` (sensitive, counts/journal tails)
and `hostlegs2_assess` (host-confirmation-only, plan/
assess only). Catalog 847 to 849 measured from the pin
test. Remaining shell backlog: real-host proof of every
leg in TESTING_BACKLOG (live logind/CUPS/compositor/IME/
kiosk/accessibility bus, display-manager guest
enforcement, extension runtime with cryptographic
verification). No live enforcement beyond the scoped
execution above is claimed.

## Closed 2026-12-19 (Shell host-leg executors, chief/shell-next28)

Audit of base 5615ec5a (panel/design backlog empty; the
next27 panels were models/plans only, `idle_actuators` is
the pre-existing argv-plan executor seam for idle actions,
applet backends are guarded state files, and the hostlegs
registry held probe plans as data): all six executor
candidates built for real where provable offline in the
new `host_exec` module, no substitution, existing panels
not rebuilt. Executed vs modelled per leg:

| Leg | Executed for real (scoped state dir) | Still modelled / owed |
|---|---|---|
| State repair | integrity scan of the actual 29 panel state files, schema detection (explicit `schema=N`, legacy/non-canonical = migration-available, future refused), quarantine rename-aside execution, migration to canonical current schema, per-surface reset, backup-before-repair copies, journal | repair against a real user's live profile; retention pruning of backups |
| Diagnostics probes | fixed read-only allowlist: /proc kernel/uptime/memory/load, sysfs power-supply count, env presence (redacted), D-Bus socket stat, fixed-argv `lpstat -r`/`systemctl --version` (no shell, 2s timeout, output cap/redaction); absent = unavailable | D-Bus name ownership calls, compositor/session/CUPS/indexer/IME/kiosk/accessibility leg probes and applies |
| Layout apply | bundle export, diff preview (counts/changed keys), apply execution with backup-before-apply, rollback execution restoring the backup | compositor applying the layout live |
| Measured performance | local harness: panel parse/serialize, scoped state load/save, search-corpus query; warmup + samples, nearest-rank p50/p95/max, budget comparison labelled proxy | real startup/frame/memory measurement on hardware |
| Extension verification | offline manifest structure, declared-file checksum chain, signature-structure check, trust states (checksum-verified/unsigned/mismatch/revoked), revocation list, capability grant ledger recording | cryptographic signature verification, extension runtime, sandbox enforcement (grants are recorded decisions, not enforcement; nothing executes third-party code) |
| Guest isolation | per-user state-dir isolation proof, shared-device rule enforcement in the model, scoped guest wipe execution (guest `.txt` state only, symlinks/subdirs refused, primary untouched) | display-manager guest sessions, switching, sign-in (no credential handled) |

Safety: executors only touch a scoped shell state
directory (absolute, no parent components, symlinked
components refused); destructive ops (quarantine, migrate,
reset, layout apply/rollback, grant recording, guest
wipe) require a confirm token bound to the hash of the
exact plan shown, backup first where a copy is kept, and
never delete user files (guest wipe deletes only the
scoped guest state files it listed, by design, keeping no
copy). Card buttons run only non-destructive legs; chrome
i18n en/es/fr/de/ar for the new executor buttons (Arabic
next27 strings corrected from German). Agent verbs
`hostexec_state` (sensitive, counts/journal tails) and
`hostexec_assess` (host-confirmation-only, plan/assess
only) — agents cannot execute probes/repairs/resets/
applies/wipes or grant capabilities, asserted in tests;
no credential/unlock/power-execute/extension-execute
verb exists. Catalog 845 to 847 measured from the pin
test. Remaining shell backlog: compositor/session/CUPS/
indexer/IME/kiosk/accessibility host legs, extension
runtime/sandbox enforcement with cryptographic
verification, display-manager guest enforcement, and
real-host proof in TESTING_BACKLOG. No live enforcement
beyond the scoped execution above is claimed.

## Closed 2026-12-19 (Shell extension-host/host-leg-executor/state-repair/consistency-audit/perf-budget/guest-session, chief/shell-next27)

Executor/host-leg audit against base a4c8436b (panel
backlog empty after shell-next26; the remaining named
work was host-leg depth, the extension/plugin host
product decision and real-host proof — this bundle builds
the design/model layer for all of it, no substitution,
existing surfaces not rebuilt):

| Area / module(s) | Seam before shell-next27 | Disposition |
|---|---|---|
| Shell extension/plugin host | absent: applet backends are first-party guarded modules, no manifest, capability sandbox, trust states or inventory | **extension-host-depth panel built** (design surface; host off by default, nothing executes third-party code) |
| Host-leg executor framework (`idle_actuators` executor seam, per-panel host-leg notes) | scattered plans: no leg registry, health states, probe catalogue, fallback policy or executor journal | **host-leg-executor-depth panel built** (probes are exact command/D-Bus plan data, never executed from panel/CLI/agent) |
| Shell state repair/recovery (guarded applet backends, diagnostics state-file report) | corrupt state refused but no integrity inventory, quarantine, schema registry, reset or backup-before-repair model | **state-repair-depth panel built** (rename-aside quarantine plan, never deletes) |
| Cross-surface consistency (seam conventions per bundle, gallery recounts) | manual per bundle: no seam-completeness, orphan-state, duplicate-verb, i18n-parity or gallery-coverage findings model | **consistency-audit-depth panel built** (report-only, auto-fix always refused) |
| Shell performance/resource budgets (diagnostics counters as estimates) | no per-surface memory/CPU/startup budget, frame budget or warning thresholds | **perf-budget-depth panel built** (labelled estimates, no fake measurements, no telemetry) |
| Multi-user / guest session (greeter users, session/power switching, family) | user labels and switching plans only: no guest model, per-user isolation, shared-device rules or wipe policy | **guest-session-depth panel built** (guest off by default, isolation cannot be weakened by agents, no credentials) |

The six panels extend `shell_panels` as the single shared
entry points for the shell cards "extension-host-depth" /
"host-leg-executor-depth" / "state-repair-depth" /
"consistency-audit-depth" / "perf-budget-depth" /
"guest-session-depth" (search deep links, chrome i18n
en/es/fr/de/ar), CLI `surfaces
extensions|hostlegs|staterepair|consistency|perfbudget|
guestsession state|plan|set|add|remove|move|reset` and
twelve agent verbs (catalog 833 to 845, measured from the
pin test; state sensitive, apply host-confirmation-only,
tighten-only). Extension host: manifest inventory with
declared-vs-granted capabilities (granted none by
default; network/filesystem/credential defaults refuse
to loosen, credentials are never declarable), signed/
unsigned/revoked/unknown trust (revoked/unknown or
network/filesystem-declaring extensions cannot be
enabled; enabling needs the host on, a signature while
required, and the user), install/enable/disable/remove
plans; agents can only disable, clear declared
capabilities or remove. Host legs: compositor, session/
power, CUPS, indexer, IME, kiosk, accessibility, layout
and diagnostics legs with modelled health, degrade/
block/ask fallback (agents can only strengthen), exact
probe data (`lpstat -r`, `org.freedesktop.login1.Manager`
and peers) and a redacted append-only journal model;
agents cannot fake health or execute probes. State
repair: schema version and status per state file,
quarantine/migrate/reset/backup plans with backup-first
and confirm; agents can only plan a scan. Consistency:
five-seam completeness (card/CLI/agent/i18n/screenshot),
orphan-state, duplicate-verb, i18n-parity and
gallery-coverage findings with severity; agents cannot
fake severity or seams. Perf budgets: memory/CPU/
startup estimates per surface against memory, startup
and frame budgets with warning thresholds; agents can
only lower budgets/thresholds or reduce animation.
Guest/multi-user: guest sessions off by default, guest
state always isolated and wiped on sign-out in the plan,
shared-device rules, switching linked to session/power;
agents cannot enable guest sessions or weaken isolation.
Guarded applet-backend state files (`shell_extension_host`,
`host_leg_executor`, `shell_state_repair`,
`shell_consistency_audit`, `shell_perf_budget`,
`guest_session_depth` join SURFACE_BACKEND_MODULES;
canonicalized, atomic 0600, symlink/corrupt refused,
strict parsers, bounds refuse with friendly wording,
never clamp). Agent rows redact extension/leg/state-file/
surface/account labels. Remaining shell backlog after
this bundle: the panel and design-surface backlog is
empty. What remains is only the real host legs
themselves — an extension runtime with sandbox
enforcement and signature verification, executor probe/
apply execution per leg, repair/quarantine/migration
execution against real state files, measured (not
estimated) performance, guest-session enforcement in the
display manager, the earlier compositor/session/CUPS/
indexer/IME/kiosk/accessibility/layout legs — and
real-host proof in TESTING_BACKLOG. No live enforcement
is claimed.

## Closed 2026-12-19 (Shell session-power/window-rules/input-method/layout-backup/kiosk/diagnostics/accessibility-shortcuts, chief/shell-next26)

Full shell audit against base 5a4781dc (every shell module
and surface re-enumerated; the seven candidates named for
this bundle were verified, none substituted, existing
surfaces not rebuilt):

| Area / module(s) | Seam before shell-next26 | Disposition |
|---|---|---|
| Start (`start_menu_model`, Start surface) + recommendations depth | card/CLI/agent (next10/25) | covered, not rebuilt |
| Taskbar/tray (`layer_taskbar`, `system_tray_model`, `taskbar_pins`, `taskbar_progress_model`) + overflow depth | card/CLI/agent (next10/13/25) | covered |
| Notifications (`notification_center_model`, `notification_digest`) + grouping depth | card/CLI/agent (next10/13/25) | covered |
| Search (`search_overlay_model`, `start_search_federation`, `settings_search`) + provider depth | card/CLI/agent (next10/13/25) | covered |
| Widgets board, clipboard, emoji, snip (`capture`) | panels (next22) | covered |
| Task view/workspaces (`workspaces`, `workspace_layouts`, `switcher`), quick edit (`quick`, `quick_settings_model`), share, greeter (`lock_screen_policy`) | panels/surfaces (next11/14/23) | covered |
| Print queue, flyouts, desktop menu (`desktop`, `desktop_icon_layout`), OOBE | depth panels (next24) | covered |
| Settings categories/applets (`settings_*`, applet backends/plans/probes/consumers, apply engine, bundle, change history, deeplink, migration, profiles, registry, policy/audit) | Settings cards + surface/agent seams (next12-21) | covered |
| Family (`family_gate/session/usage`), idle (`idle_watcher/actuators`), session services/restore (`session_services*`, `session_restore`), config watch, services, suite, tz database | surfaces/CLI/agent seams; models behind covered cards | covered as models; host legs owed |
| **Session/power/user-switching** (`core` SessionAction model, greeter, `settings_power*`, session restore) | model-only: no combined sign-out/switch/lock/sleep/restart/shutdown plan, confirmation, menu-order, FUS or restore-list panel | **session-power-depth panel built** |
| **Window management rules** (multitasking settings, workspaces) | no per-app desktop/always-on-top/opacity/focus/position-memory rules, conflict detection or apply preview | **window-rules-depth panel built** |
| **Input method / IME** (`settings_input` keyboard IME rows, emoji picker) | settings rows only: no methods list, candidate/composition, per-app memory or switching-shortcut panel | **input-method-depth panel built** |
| **Shell layout backup/restore** (workspace layouts restore) | workspace layouts only: no Start/taskbar/widgets/desktops/panels export/import JSON plan, diff or conflict strategy | **layout-backup-depth panel built** |
| **Kiosk / assigned access** | absent entirely | **kiosk-depth panel built** |
| **Shell diagnostics/health** (`settings_graphics_diag`, troubleshoot, privacy diagnostics level) | scattered rows: no shell component inventory, state-file health report, counter model or redacted export plan | **shell-diagnostics-depth panel built** |
| **Accessibility shortcuts** (`settings_accessibility`, input shortcuts) | settings rows only: no magnifier/narrator/contrast/sticky binding panel or Input conflict detection | **accessibility-shortcuts-depth panel built** |
| Desktop widgets depth, Start depth, taskbar depth, notification-center depth, search-overlay depth | boards/depth panels next22/25 | covered |
| Shell extension/plugin model | no plugin host exists; applet backends are first-party modules with guarded state, not third-party extensions | **not built: no extension host to panel; remains a product decision, not a panel gap** |

The seven panels extend `shell_panels` as the single shared
entry points for the shell cards "session-power-depth" /
"window-rules-depth" / "input-method-depth" /
"layout-backup-depth" / "kiosk-depth" /
"shell-diagnostics-depth" /
"accessibility-shortcuts-depth" (search deep links, chrome
i18n en/es/fr/de/ar), CLI `surfaces
sessionpower|windowrules|inputmethod|layoutbackup|kiosk|
shelldiag|a11yshortcuts state|plan|set|add|remove|move|
clear|reset` and fourteen agent verbs (catalog 819 to 833,
measured from the pin test; state sensitive, apply
host-confirmation-only, tighten-only). Session/power:
sign-out/switch-user/lock/sleep/restart/shutdown plans
(never executed), confirmations, power-menu ordering, fast
user switching, session-restore list with sensitive entries
hidden; agents cannot drop confirmations, show sensitive
restore entries or enable restore, and no credential/
unlock/power-execute/sign-out verb or CLI op exists
(asserted in tests). Window rules: per-app desktop
assignment, always-on-top, opacity (floor refuses, never
clamps), position/size memory, focus behaviour, duplicate-
app conflict detection and apply-plan preview; agents can
only disable/remove rules or move opacity toward opaque.
Input methods: methods list, candidate-window settings,
composition options, per-app input-source memory and
switching shortcuts; typed-content logging and keylogging
always refuse, typed content is never stored. Layout
backup: Start pins/taskbar/widgets/desktops/panels scopes
as a validated JSON export/import plan with diff preview
and ask/merge/replace conflict strategies; secrets and
contents always excluded, agents see counts only and
cannot choose replace or verify snapshots. Kiosk:
single/multi-app assigned-access model, allowed apps, exit
gesture plan and lockdown toggles with honest enforcement
notes; agents cannot enable or disable kiosk, weaken
lockdown, allow apps or enable kiosk exit. Diagnostics:
component inventory counts, state-file corrupt-detection
report model, performance counters labelled estimates and
a redacted diagnostic export plan; agents cannot enable
counters, unredact exports or fake component health.
Accessibility shortcuts: magnifier/narrator/contrast/
sticky-keys bindings, duplicate-binding conflict detection
against the Input surface model and a high-contrast quick
toggle plan; agents can only disable shortcuts. Guarded
applet-backend state files (`session_power_depth`,
`window_rules_depth`, `input_method_depth`,
`shell_layout_backup`, `kiosk_assigned_access`,
`shell_diagnostics_depth`,
`accessibility_shortcuts_depth` join
SURFACE_BACKEND_MODULES; canonicalized, atomic 0600,
symlink/corrupt refused, strict parsers, bounds refuse
with friendly wording, never clamp). Agent rows redact
app/file/user/snapshot labels where personal. Remaining
shell backlog after this bundle: the dedicated-panel/depth
panel backlog is empty — every audited shell surface now
has a card/CLI/agent seam. What remains is only host-leg
depth (display-manager/session and power, compositor
window/input-method/kiosk/accessibility legs, layout
apply, diagnostics probes, plus the earlier Start/taskbar/
notification/search/indexer/CUPS/flyout/desktop/OOBE legs),
the shell extension/plugin host product decision (no host
exists to panel), and real-host proof in TESTING_BACKLOG.
No live enforcement is claimed.

## Closed 2026-12-19 (Shell Start-recommendations/taskbar-overflow/notification-grouping/search-provider depth, chief/shell-next25)

Shell-next24's named next largest depth candidates, verified
against base bb93129e (Start/tray/notification-center/search
surfaces wired in shell-next10-15 existed; no depth
card/CLI/agent seam for any of the four, so all four were
built and no substitution was needed; existing surfaces not
rebuilt):

| Surface | Before | Disposition |
|---|---|---|
| Start recommendations | StartSurface pinned/Recommended rows | **start-recommendations-depth panel built** |
| Taskbar/tray overflow | tray + taskbar overflow flyouts | **taskbar-overflow-depth panel built** |
| Notification grouping | notification center/digest model | **notification-grouping-depth panel built** |
| Search providers | search overlay/federation model | **search-provider-depth panel built** |

The four depth panels extend `shell_panels` as the single
shared entry points for the shell cards, CLI `surfaces
startrecs|trayoverflow|notifgroups|searchproviders
state|plan|set|add|remove|move|clear|reset` and eight agent
verbs (catalog 811 to 819, measured from the pin test; state
sensitive, apply host-confirmation-only, tighten-only:
agents cannot enable recommendations/history exposure,
always-show sensitive tray indicators, enable notification
breakthrough/previews/history, or enable the web provider/
query logging/history or weaken safe search; file names,
jump-list labels, notification app labels are redacted in
agent rows and notification contents/search queries are
never stored or returned; no credential, unlock, launch,
open-file or search-execute verb exists, asserted in
tests). Start recommendations: recent apps/files/websites
with per-type toggles, pinned folders choice, most-used
list management, clear history, Start layout link to
Personalization, recommendation reasons labelled heuristic,
no telemetry. Taskbar overflow: system-tray overflow model
(show/hide/always-show per icon, overflow corner behaviour),
taskbar buttons (combine mode, labels, badges), jump lists
model (recent/pinned counts per app, clear; paths never
stored), taskbar alignment link, multi-monitor taskbar
rules. Notification grouping: per-app grouping rules,
group expand/collapse, priority ordering, quiet hours link
to Focus, notification history retention link, banner
actions model, critical breakthrough list; contents never
returned to agents. Search providers: provider registry
(apps/files/settings/web/calendar/mail/contacts),
per-provider enable/order, web search privacy (query never
logged, provider choice, safe search), indexing scope link
to the Search surface, search highlights/tips toggles,
provider result caps. Guarded applet-backend state files
(`start_recommendations_depth`, `tray_overflow_depth`,
`notification_grouping_depth`, `search_provider_depth`
join SURFACE_BACKEND_MODULES; canonicalized, atomic 0600,
symlink/corrupt refused, strict parsers, bounds refuse,
never clamp). Updated shell audit: every dedicated panel
and depth candidate named through shell-next24 now has a
shared card/CLI/agent seam. Remaining shell surface backlog
after this bundle: no named dedicated-panel or depth gap
remains from the shell-next24 audit; what remains is
host-leg depth (compositor Start/taskbar/notification/
search legs, indexer, CUPS, compositor flyouts/desktop,
installer/OOBE session) and real-host proof in
TESTING_BACKLOG. No live enforcement is claimed.

## Closed 2026-12-19 (Shell print-queue/flyout/desktop-menu/OOBE depth, chief/shell-next24)

Shell-next23's stated remaining backlog was host-leg depth
for already-covered surfaces, verified against base
5672f6b1 (devices/power/network/sound/DesktopSurface/
installer existed; no depth card/CLI/agent seam for any of
the four, so all four were built and no substitution was
needed; existing surfaces not rebuilt):

| Surface | Before | Disposition |
|---|---|---|
| Print queue / CUPS | Devices surface + CUPS settings rows | **print-queue-depth panel built** |
| Battery/network/volume flyouts | Power/Network/Sound + tray/quick flyout | **flyout-depth panel built** |
| Desktop context menu / arrangement | DesktopSurface icons only | **desktop-menu-depth panel built** |
| First-run OOBE | installer/first-boot surfaces | **oobe-depth panel built** |

The four depth panels extend `shell_panels` as the single
shared entry points for the shell cards, CLI `surfaces
printqueue|flyout|desktopmenu|oobe state|plan|set|add|
remove|move|clear|reset` and eight agent verbs (catalog
803 to 811, measured from the pin test; state sensitive,
apply host-confirmation-only, tighten-only: agents cannot
enable printer sharing, network discoverability, desktop
icon exposure of system locations, or OOBE privacy skips,
or raise volume/brightness beyond caps; document titles
and device/network labels are redacted in agent rows and
notification/clipboard/file contents are never returned; no
credential, unlock, PIN, print-execute, cancel-execute or
power-execute verb exists, asserted in tests). Print queue:
jobs list model (queued/printing/paused/error/done, pages,
copies, duplex/colour options), pause/resume/cancel/reorder
plans, honest modelled printer status, default printer +
Devices link, toner/paper warnings model; nothing prints
or cancels for real without the CUPS leg, previews
labelled. Flyout: battery per-device levels, saver link to
Power, labelled time-remaining estimate; network known
networks, data-usage link to Network, airplane/VPN states;
volume output/input devices, per-app mixer link to Sound,
spatial state, volume cap; one unified card sourcing
existing surfaces, no divergent state. Desktop menu:
sort/group/auto-arrange, icon size/spacing, show/hide
system icons, desktop folder locations, context-menu
entries model (new folder/file templates,
display/personalize deep links), alignment grid. OOBE:
steps model (language, keyboard, network, account,
privacy, apps, finish), skip rules (privacy steps never
skippable by agent or user flow), completion/resume state,
progress persistence, never blocks existing users, account
step presence-flags only (no credential handling). Guarded
applet-backend state files (`print_queue_depth`,
`flyout_depth`, `desktop_menu_depth`, `oobe_depth` join
SURFACE_BACKEND_MODULES; canonicalized, atomic 0600,
symlink/corrupt refused, strict parsers, bounds refuse,
never clamp). Remaining shell surface backlog after this
bundle: no named dedicated-panel or depth gap from the
shell-next23 audit remains; the next largest depth
candidates are Start recommendations depth, taskbar
overflow depth, notification grouping depth and search
provider depth, plus host-leg depth (CUPS, compositor
flyouts/desktop, installer/OOBE session) and real-host
proof in TESTING_BACKLOG. No live enforcement is claimed.

## Closed 2026-12-19 (Shell task-view/quick-tile/share/greeter panels, chief/shell-next23)

Shell-next22's stated remaining dedicated-panel gaps, verified
against base e5d9d92f (no task-view overview, quick-settings
tile-edit, share-sheet/nearby or lock-greeter card/CLI/agent
seam existed; Alt-Tab switcher, quick-settings flyout, remote
casting plans and lock policy were already wired and are not
rebuilt):

| Surface | Before | Disposition |
|---|---|---|
| Task view / desktop overview | SwitcherSurface + multitasking only | **task-view-overview panel built** |
| Quick settings tile edit | QuickSurface flyout only | **quick-tile-edit panel built** |
| Share sheet / nearby sharing | remote-casting plans only | **share-sheet panel built** |
| Lock screen / login greeter | LockSurface policy + lock/login apps | **lock-greeter panel built** |
| Print queue / device status | devices surface | verified, not rebuilt |
| Battery/network/volume flyouts | power/network/sound + tray | verified, not rebuilt |
| Desktop context menu / icons | DesktopSurface | verified, not rebuilt |
| First-run OOBE | installer/first-boot surfaces | verified, not rebuilt |

The four panels extend `shell_panels` as the single shared
entry points for the shell cards, CLI `surfaces
taskview|quickedit|share|greeter state|plan|set|add|remove|
move|clear|reset` and eight agent verbs (catalog 795 to 803,
measured from the pin test; state sensitive, apply
host-confirmation-only, tighten-only: agents cannot enable
nearby discoverability, lock-screen content exposure, share
targets, timeline/wallpaper exposure, tiles or edit mode, or
raise sliders/caps; desktop/user/target labels are redacted in
agent rows and notification/clipboard/file contents are never
returned; no share-send, unlock, credential, PIN, pairing or
power-execute verb exists, asserted in tests). Task view:
window-thumbnail model per desktop, desktop strip
create/rename/close with window-migration plan, timeline/
activity integration, keyboard shortcuts, per-desktop
wallpaper link to Personalization. Quick tile edit: tile grid
add/remove/reorder, brightness/volume sliders linked to
Display/Sound, per-tile state sourced from existing surfaces,
edit-mode persistence. Share sheet: share-targets model,
nearby discovery plan with honest no-radio state, PIN/QR
accept-flow model (auto-accept always refused), encrypted
transfer plan; nothing is sent. Lock greeter: user list,
sign-in option presence flags only (no credential handling),
lock-notification privacy, accessibility entry points, power
menu plan, lock wallpaper/status link to Personalization.
Guarded applet-backend state files (`taskview_overview`,
`quickedit_tiles`, `share_sheet`, `lock_greeter` join
SURFACE_BACKEND_MODULES; canonicalized, atomic 0600, symlink/
corrupt refused, strict parsers, bounds refuse, never clamp).
Remaining shell surface backlog after this bundle: no named
dedicated-panel gap from the shell-next22 audit remains;
print-queue depth, battery/network/volume flyout depth,
desktop context-menu depth and OOBE depth are already-covered
surfaces whose remaining work is host-leg depth (CUPS,
compositor overview/tiles, nearby radio/PIN/QR, greeter/
session), plus real-host proof in TESTING_BACKLOG. No live
enforcement is claimed.

## Closed 2026-12-19 (Shell widgets/clipboard/emoji/snip panels, chief/shell-next22)

Non-Settings shell-surface audit (base ef79a3ff; "surface" =
shared shell card + surfaces CLI + agent verbs):

| Surface | Before | Disposition |
|---|---|---|
| Start menu | StartSurface (shell-next10) | verified, not rebuilt |
| Taskbar / pins / progress | TaskbarSurface + ProgressSurface | verified, not rebuilt |
| Tray / overflow / DND | TraySurface | verified, not rebuilt |
| Notification center / digest | NotificationSurface + digest | verified, not rebuilt |
| Quick settings flyout | QuickSurface + crabby-quicksettings app | verified, not rebuilt |
| Alt-Tab / task view / desktops | SwitcherSurface + WindowSurface + multitasking | verified, not rebuilt |
| Search overlay | search_overlay_model + SearchSurface prefs | verified, not rebuilt |
| Widgets board | crabby-widgets app only, no shell seam | **widgets-board panel built** |
| Clipboard history panel | crabby-clipboard app + Advanced toggles only | **clipboard-history panel built** |
| Emoji/symbol/GIF picker | absent | **emoji-picker panel built** |
| Snipping/screenshot tool | capture.rs backend only | **snipping-tool panel built** |
| Lock screen / login greeter | LockSurface policy + crabby-lock/login apps | verified, not rebuilt |
| First-run/OOBE | installer/first-boot surfaces | verified, not rebuilt |
| Desktop icons / context menus | DesktopSurface | verified, not rebuilt |
| Snap layouts/assist | multitasking surface | verified, not rebuilt |
| On-screen keyboard / pen | accessibility/input surfaces | verified, not rebuilt |
| Share sheet / nearby sharing | remote-casting surface plans | verified, not rebuilt |
| Print queue/status | devices surface | verified, not rebuilt |
| Battery/network/volume flyouts | power/network/sound surfaces + tray | verified, not rebuilt |

The four panels in `shell_panels` are the single shared entry
points for the shell cards, CLI `surfaces
widgets|clipboard|emoji|snip ...` and eight agent verbs
(catalog 787 to 795, measured from the pin test; state
sensitive, apply host-confirmation-only, tighten-only:
clipboard history/sync, widget news/location, recording
audio and cursor capture cannot be enabled by an agent,
sensitive masking cannot be weakened, caps/retention cannot
grow; clipboard agent rows are counts/metadata only and
contents are never returned, asserted in tests; no
capture-execute/paste/insert/share-send/credential/PIN/
unlock verb exists). Guarded applet-backend state files
(`widgets_board`, `clipboard_panel`, `emoji_picker`,
`snip_tool` join SURFACE_BACKEND_MODULES; canonicalized,
atomic 0600, symlink/corrupt refused, strict parsers,
bounds refuse, never clamp). Weather/news/traffic/GIF data
is seeded local data labelled no-network; precise location
is never stored; password-manager clipboard entries are
never stored and sensitive previews are masked and not
persisted; capture history is metadata only. Remaining
gaps: compositor board rendering, clipboard portal
capture/paste/sync, input-method insert, capture/recording
pipeline and share-sheet execution host legs, plus the
still-unbuilt share-sheet/nearby UI, task-view overview
polish, greeter polish and quick-settings tile-edit depth
as dedicated panels. No live enforcement is claimed.

## Closed 2026-12-19 (Shell fonts/colour/speech/remote/storage/advanced, chief/shell-next21)

Full remaining-model audit of every `settings_*` module
(line counts at base 35d8ba24; "surface" = shared Settings
card + surfaces CLI + agent verbs):

| Module | Lines | Before | Disposition |
|---|---:|---|---|
| settings_storage | 3054 | lib/registry/applet-plans only | storage-maintenance |
| settings_scheduler | 956 | lib/registry/applet-backend | advanced-system |
| settings_troubleshoot | 906 | lib/registry/applet-backend | advanced-system |
| settings_graphics_diag | 831 | lib/registry, report-only | advanced-system (report) |
| settings_power_plans | 793 | lib/registry/applet-backend, type reused by idle | advanced-system |
| settings_speech | 701 | lib/registry/applet-backend, plans preview read | speech-typing |
| settings_phone_modem | 666 | lib/registry/applet-backend, plans preview read | remote-casting |
| settings_explorer_options | 659 | lib/registry/applet-backend/consumers | advanced-system |
| settings_env | 653 | lib/registry/applet-backend | advanced-system |
| settings_remote | 635 | lib/registry/applet-backend, plans preview read | remote-casting |
| settings_storage_spaces | 600 | lib/registry/applet-backend/plans | storage-maintenance |
| settings_optimize | 578 | lib/registry/applet-backend | storage-maintenance |
| settings_charmap | 530 | lib/registry/applet-backend/consumers | fonts-text |
| settings_fonts | 495 | lib/registry/applet-backend | fonts-text |
| settings_config_editor | 490 | lib/registry/applet-backend/consumers | advanced-system |
| settings_color | 481 | lib/registry/applet-backend | colour-effects |

Already-wired settings models (verified, not rebuilt):
accessibility, accounts, apps, devices, display, family,
gaming, input, multitasking, network, notifications,
personalization, policy, power, privacy_security, search,
sound, system_update, time_language (shared surfaces from
shell-next16..20). Infrastructure, not settings models:
applet_backends/consumers/plans/probes (guarded state files,
consumer syncs, PlansSurface previews), apply_engine,
backends, backends_platform, bundle, change_history,
control_applets (icon view driven from main), core,
deeplink, migration, network_backend, profiles, registry
(engines/registry driven by main/settings/agent paths).

The six grouped surfaces in shell_surfaces are the single
shared entry points for the Settings "fonts-text"/
"colour-effects"/"speech-typing"/"remote-casting"/
"storage-maintenance"/"advanced-system" cards, CLI
`surfaces fonts-text|colour|speech|remote|storage|advanced
...` (canonical `<module>:<key>` grammar: every model key
reachable, add-lines/remove-line for list entries,
unknown/duplicate/non-canonical keys refuse, bounds refuse
with out-of-bounds wording, never clamp), and twelve agent
verbs (catalog 775 to 787, measured from the pin test; all
state verbs sensitive, all apply verbs
host-confirmation-only, agent writes tighten-only:
remote/casting/developer-mode/discovery/clipboard-sync/
speech/dictation/voice-typing/scheduler/optimize/
storage-sense cannot be enabled, push-to-talk/NLA/
assistance-password/casting-PIN/cleanup-confirmation
protections cannot be disabled, cleanup retention cannot
be shortened, env/config values and agent-permission keys
are user-only; no credential/unlock/remote-secret/PIN/
install/dial/delete/run verb, asserted in tests;
credential-shaped keys/names refuse for everyone and
env/config/task-arg values are redacted in state rows).
Model state persists through each module's existing guarded
applet-backend state file; `storage` and the six
group-extras files join SURFACE_BACKEND_MODULES
(canonicalized, atomic 0600, symlink/corrupt refused).
Graphics diagnostic stays report-only (backend-supplied,
honest empty report). Font install/remove, colour-profile
apply, speech/dictation/TTS, remote/casting/phone-link,
cleanup/optimize/pool, scheduler/troubleshooter/developer
execution are preview plans with honest refusals;
recordings are never retained and cleanup/remote/casting
never execute from settings. The settings model-only
backlog is now empty; remaining gaps are the host backend
legs owed for every surface (fontconfig/text renderer,
colord/compositor, speech engine, remote/casting host,
storage privileged helper, systemd/env/config/explorer/
power host legs) and real-host proof in TESTING_BACKLOG.
No live enforcement is claimed.

## Closed 2026-12-19 (Shell gaming/accessibility/multitasking/input, chief/shell-next20)

Fresh model-only audit: `settings_multitasking` (4,273
lines), `settings_gaming` (4,017), `settings_input` (2,716)
and `settings_accessibility` (2,434) were the largest
remaining shell models with no shared entry point. Verified
before building: gaming was referenced only by lib.rs,
registry rows and the compat crate's own parser;
multitasking only by lib.rs, registry rows and the
switcher's Alt-Tab prefs read (no write path reached snap/
workspaces/tiling/shake/backgrounds); input only by lib.rs/
registry (host-executor helpers existed but nothing drove
them); accessibility only by lib.rs/registry (the ui/app
a11y types are separate models). Devices/storage/remote/
speech already had surfaces from earlier bundles, so no
substitutions were needed. `GamingSurface`/
`AccessibilitySurface`/`MultitaskingSurface`/`InputSurface`
in shell_surfaces are the single shared entry points for
the Settings "gaming-captures"/"accessibility-vision"/
"multitasking-windows"/"input-devices" cards, CLI
`surfaces gaming|accessibility|multitasking|input ...`
(canonical key grammar: every model key reachable, unknown/
duplicate/non-canonical keys refuse, bounds refuse, never
clamp), and eight agent verbs (catalog 767 to 775; all four
state verbs sensitive, all apply verbs
host-confirmation-only, agent writes tighten-only:
overlay/game-bar/capture/recording cannot be enabled or
lengthened, accessibility features cannot be disabled or
weakened and flash/destructive-voice cannot be enabled,
timeline/cross-device resume cannot be enabled, devices
cannot be enabled and shortcuts cannot be remapped,
agent-permission/audit keys are user-only; no credential/
unlock/remote-secret/launch/recording verb, asserted in
tests). State persists through guarded backend state files
(SURFACE_BACKEND_MODULES, canonicalized, atomic 0600,
symlink/corrupt refused); game launch, capture, overlay,
snap/desktop switching, magnifier/filter/narrator/caption
and libinput execution are preview plans with honest
refusals, recordings are never retained by settings, and
network latency is reported unmeasured, never fabricated.
Remaining model-only shell settings are now the smaller
registry/applet modules (fonts, colour, speech, remote and
similar sub-1k models) plus host backend legs owed for
every surface; no live enforcement is claimed.

## Closed 2026-12-19 (Shell personalization/network/time-language/privacy, chief/shell-next19)

Fresh model-only audit: `settings_personalization` (6,649
lines), `settings_network` (5,796), `settings_time_language`
(4,870) and `settings_privacy_security` (4,343) were the
largest remaining shell models with no shared entry point
(only `pub mod` in lib.rs, registry rows, and host-executor
helpers no surface drove; earlier bundles wired other host
executors, not these models). No substitutions were needed;
gaming (4,017) is next. `PersonalizationSurface`/
`NetworkSurface`/`TimeLanguageSurface`/`PrivacySurface` in
shell_surfaces are the single shared entry points for the
Settings "personalization-theme"/"network-internet"/
"time-language"/"privacy-security" cards, CLI
`surfaces personalization|network|time-language|privacy ...`,
and eight agent verbs (catalog 759 to 767; all four state
verbs sensitive, all apply verbs host-confirmation-only,
agent writes tighten-only: radios/hotspot/proxy cannot be
enabled, permissions cannot be granted or loosened,
diagnostics/activity/tracking cannot be raised, lock-screen
exposure cannot grow, clock sync cannot be weakened; no
credential/unlock/Wi-Fi-password/VPN-secret verb). State
persists through guarded backend state files
(SURFACE_BACKEND_MODULES, canonicalized, atomic 0600,
symlink/corrupt refused, strict parsers refuse
unknown/duplicate keys, bounds refuse, credential-shaped
network keys refuse, precise location never stored);
connect/VPN/hotspot/clock/language/find-my-device execution
are labelled preview plans with honest refusals. Search
corpus + Personalization rows deep-link to the cards; chrome
i18n en/fr/es/de/ar. Remaining: host backend legs
(compositor theming/wallpaper, NetworkManager/
wpa_supplicant, timedate/locale/keyboard, privacy-portal
enforcement), live enforcement and real-host proof in
TESTING_BACKLOG.
