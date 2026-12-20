# Core suite release-quality gaps

Ranked audit of the 19 core suite apps (Explorer, Browser, Mail,
Calendar, Notes, Media, PDF, Archive, Backup, Store, Office,
Terminal, Text Editor, Image Viewer, Task Manager, Paint,
Calculator, Clock, Clipboard), depth-first per Roshan's
2026-12-16 directive. Kernel/compat/distro/shell/Settings breadth
is paused behind core suite completion. Evidence is VM/CI only;
nothing here claims real-Windows/Mac proof.

## Closed 2026-12-19 (Mail/Calendar/Notes Leap-34, chief)

- Mail: focused-inbox explainable triage queue + confirmed
  batch actions (never delete), automatic waiting-on
  detection over Sent mail with nudge draft/watch,
  attachment audit (risky/disguised/large/duplicate),
  folder growth forecast with honest quota ETA. Calendar:
  meeting-load analytics, focus-block finder + confirmed
  booking with slot re-check, RSVP tracker with stale
  flags + free alternatives, recurring-series health
  (orphan overrides/exceptions/ending soon). Notes:
  library health score + issue rows, tag taxonomy
  suggestions + confirmed merge, hub notes, checklist/
  reminder rollup. Sixteen agent verbs (Mail 5, Calendar
  6, Notes 5; mutating always-confirm, sensitive; P1 pin
  402 -> 418). Audit substitutions: snooze/follow-up
  queues and link primitives already existed. Still open:
  real provider/printing/scanner/desktop proof
  (TESTING_BACKLOG).

## Closed 2026-12-19 (Mail/Calendar Leap-33, chief)

- Leap-32 GUI gaps closed: smart-query text editing
  (validated, inline bad-operator error, save only valid),
  import GUI apply bound to dry-run hash with quarantine/
  dedupe, export + diagnostics overwrite-confirmed writes
  with copy-summary, resource booking picker with conflict
  check, sharing new-invitee creation (Owner excluded).
  Mail: per-folder retention/archive policies + legal hold
  (dry-run, confirmed Archive/Trash only, never permanent
  delete/auto-run), source/header inspector (reconstructed
  headers, raw block not retained, auth summary, redacted
  copy), print preview + escaped HTML, identities/
  signatures manager (reply-to + crypto defaults, JSON,
  persisted re-validated, no private keys; GUI add is a
  validated placeholder, field editing via JSON/agent).
  Calendar: event attachments (reference/inline caps,
  ATTACH export, scan unknown), advanced search + saved
  filters, week planner move/resize plan + keyboard
  alternative, travel dual-zone + departure/arrival model,
  reminder escalation snooze/dismiss/overdue. Eighteen
  agent verbs (Mail 8, Calendar 10; mutating always-
  confirm, sensitive, no agent file writes; P1 pin
  384 -> 402). Audit substitutions: retention planner,
  Signature type, basic calendar search, VALARM repeats,
  week drag, sharing/resources already existed; Leap-33
  built policy book/legal hold, identity binding, structured
  filters, escalation state, planner plan model, picker/
  invitee creation over them. Still open: real provider
  retention/printing/identity/attachment interop, real
  scanner, real-desktop proof (TESTING_BACKLOG).

## Closed 2026-12-19 (Mail/Calendar Leap-32, chief)

- Mail: contacts completion (`src/contacts.rs` BDAY/
  ANNIVERSARY incl. yearless, distinct CATEGORIES, PHOTO
  reference with binary preserved verbatim; `src/leap32.rs`
  group rename/membership, compose expansion with dedupe,
  field-level merge plan never auto-merge, birthday records
  from real contacts); mailbox import/export (mbox
  Content-Length, dry-run validation/dedupe/quarantine,
  folder/thread/selection export manifest with FNV-1a
  checksums, agent verbs write no files); smart-folder
  manager (operator queries, live counts, pin, edit/
  duplicate/delete-confirm, JSON, persisted re-validated);
  redacted account diagnostics + connection-test plan
  (credentials never shown). Calendar: rooms/resources
  directory + bookings + conflicts + availability +
  request plan (local, nothing sent); sharing completion
  (roles/status/delegation/decision preview/revoke plan,
  local records, no server sync); year view + activity
  heatmap (density, busiest/streaks, category filter,
  click-through to month). Seventeen agent verbs (Mail 9,
  Calendar 8; merge/import/book/share apply
  always-confirm, rest assess/plan; sensitive; P1 pin
  367 -> 384). Audit substitutions: contact groups/merge/
  vCard, mbox/.eml, Leap-25 saved searches, Leap-25 share
  grants and basic year view already existed; Leap-32
  built the missing fields/plans/manager/preview/heatmap
  over them. Still open: real vCard/CardDAV BDAY interop,
  real mbox from Thunderbird/Apple Mail, live diagnostics
  against providers, real resource/sharing servers,
  real-desktop proof (TESTING_BACKLOG).

## Closed 2026-12-19 (Mail/Calendar Leap-31, chief)

- Mail: S/MIME certificate store (`src/leap31.rs` +
  `src/leap31_gui.rs`: public certs only, private-key
  blocks refuse the whole import and are never stored or
  logged, opaque keychain-handle signing reference,
  SAN/KeyUsage/EKU parsing, expiry/wrong-usage warnings,
  per-identity defaults, recipient lookup feeding the
  Leap-30 readiness matrix with real store state; CMS
  SignedData opaque + clear-signed construction via a
  signer callback, test-verified through the existing
  assessor; live GUI signing plan-only until the host
  binds an OS-keychain signer, missing piece named; chain
  trust/revocation not validated); canned-response
  template library (categories, placeholder validation +
  sample preview, insert into draft, JSON import/export,
  persisted re-validated); unified snooze/follow-up
  reminder assessment over the existing queues
  (thread-aware JWZ reply detection, due/overdue/replied/
  resurfaced, injected clock, nothing sent automatically).
  Calendar: category book + calendar sets (contrast-
  checked colours, Okabe-Ito palette, filter chips,
  one-click set switching, meta persistence re-validated);
  per-calendar working hours, OOO decline-new plan with
  message template (nothing declined/sent), typed
  locations, travel buffers feeding conflict checks with
  departure plans; printable agenda (grouped by day,
  all-day first, escaped text/HTML export) and
  birthday/anniversary generation from host-supplied
  contact dates with dedupe (mail contacts have no BDAY
  field yet). Sixteen agent verbs (Mail 9, Calendar 7;
  import/remove/snooze-apply always-confirm, rest
  assess/plan; sensitive; P1 pin 351 -> 367). Audit note:
  snooze/follow-up queues, JWZ threading, event
  categories, presence/OOO and transition planning already
  existed; Leap-31 built the missing store/library/
  assessment surfaces over them. Still open: real S/MIME
  interop + CA chain/revocation + keychain signer binding,
  live snooze resurfacing, provider categories/OOO
  interop, real printing, contact BDAY field, real-desktop
  proof (TESTING_BACKLOG).

## Closed 2026-12-19 (Mail/Calendar Leap-30, chief)

- Mail: mailing-list actions (`src/leap30.rs` +
  `src/leap30_gui.rs`: RFC 2369 List-Post/Help/Subscribe
  added to existing List-Id/Unsubscribe storage, RFC 8058
  one-click exact POST plan with explicit exact-host
  confirmation, mailto drafts, HTTP/exotic refused, never
  auto-unsubscribe, live POST session-gated/not sent from
  dialog); Autocrypt Level 1 readiness (header/gossip
  summaries over existing harvest/peer state, secret
  keydata refused, unverified, stale/gossip-only flagged);
  compose crypto readiness/plan (PGP/S-MIME matrix,
  downgrade blocked until explicit plaintext confirm,
  subject-protection plan, secret-free draft state; PGP
  existing verified path, S/MIME compose plan-only).
  Calendar: scheduling polls (local votes/tally/best slot,
  timezone display, deadline/reminder plan, JSON
  export/import, confirmed finalize to real event, no
  invitations sent); event templates + duplication
  (library, confirmed apply, single/series duplicate with
  shift, JSON validation, meta persistence re-validated;
  template recurrence is simple freq/interval/count);
  recurring occurrence scope editor (this/following/
  series, EXDATE+RECURRENCE-ID, split COUNT/UNTIL, fresh
  UID, exception list/revert, ICS round-trip; GUI edit
  apply is a location-change demonstration over the full
  model). Nine agent verbs (Mail 3 assess/plan, Calendar
  6; poll_finalize always-confirm, scope apply not
  exposed; sensitive where personal; P1 pin 342 -> 351).
  Audit note: Autocrypt harvest, PGP compose, exception
  detach/cancel/restore and series split already existed;
  Leap-30 built the missing surfaces/plans over them, no
  wholesale substitution. Still open: live list endpoints,
  real Autocrypt peers, S/MIME/PGP interop, live poll
  invitees, provider recurrence interop, real-desktop
  proof (TESTING_BACKLOG).

## Closed 2026-12-19 (Mail/Calendar Leap-29, chief)

- Mail: ManageSieve RFC 5804 client
  (`src/managesieve_client.rs`: capability/banner parsing,
  AUTHENTICATE planning with PLAIN/LOGIN refused off
  TLS/loopback and session-only credentials,
  LISTSCRIPTS/GETSCRIPT/PUTSCRIPT/SETACTIVE/DELETESCRIPT/
  RENAMESCRIPT/CHECKSCRIPT/HAVESPACE builders + parsers
  incl. literals, NO/BYE taxonomy, name/size validation,
  active tracking) with a Server Scripts dialog (active
  badge, view/edit, activate/deactivate, two-click delete,
  check result, honest not-connected states); JWZ
  conversation threading (`src/thread_view.rs`: References/
  In-Reply-To graph, missing-parent placeholders, cycle
  breaking, subject fallback only without headers, depth
  flattening, unread/flagged/attachment rollups, persisted
  collapse) with conversation toggle, threaded rows, count
  badges and a thread summary header; duplicate detection
  (`src/duplicates.rs`: exact Message-ID + near-duplicate
  normalized subject/sender/body hash, keep recommendation,
  never auto-delete) with a review dialog and confirmed
  move-to-trash plan. Calendar: VTIMEZONE generation +
  observance engine (`src/tz_generate.rs`: required zone
  set UTC/Americas/Europe/Asia/Sydney/Auckland, selectable
  DST gap/overlap policies, editor timezone picker
  conversion, export VTIMEZONE for non-UTC, foreign
  observance import with canonicalization of generated
  definitions, 2024-2027 transition tests); conflict
  detection + reschedule suggestions
  (`src/editor_conflicts.rs`: per-calendar/attendee overlap,
  all-day/TRANSP, working-hours-aware ranked suggestions,
  editor banner + apply panel); import dedupe/conflict
  resolution (`src/import_preview.rs`: new/duplicate/
  updated/conflicting classification by UID+SEQUENCE,
  per-item keep/replace/keep-both, bulk choices, report,
  preview dialog, never silent overwrite). Eight agent
  verbs (Mail 4, Calendar 4; sensitive where personal;
  P1 pin 334 -> 342). Still open: live ManageSieve server,
  real threaded mailbox, live tz authority, real CalDAV
  conflicts, plus real-desktop proof (TESTING_BACKLOG).

## Closed 2026-12-19 (Mail/Calendar Leap-28, chief)

- Mail: TNEF (`winmail.dat`, MS-OXTNEF) decoding
  (`src/tnef.rs`: message/attachment attributes with
  checksum verification, MAPI property blocks incl. named
  props, LZFu RTF decompression + RTF-to-text, OLE named
  never executed, bounded/no-panic swept) expanded at MIME
  import into real attachments/body with a persisted
  summary + reading-pane banner; DKIM cryptographic
  verification (`src/dkim_verify.rs`, RFC 6376/8463: every
  signature, body hash, bottom-up `h=` selection, `i=`
  identity domain, `t=`/`x=`, `q=dns/txt` only, `l=`
  flagged, From alignment separate from validity, keys
  caller-supplied or DNS on request, no DNSSEC); S/MIME
  CMS assessment (`src/smime.rs`, RFC 5652: SignedData
  certificate summaries + SignerInfo verification RSA/
  ECDSA P-256/Ed25519 incl. messageDigest, SHA-1/MD5
  refused, EnvelopedData recipient/algorithm summary,
  never decrypts, chain never claimed) with import
  summary/banner and opaque-content body recovery.
  Calendar: CalDAV scheduling RFC 6638
  (`src/caldav_schedule.rs`: principal discovery of
  schedule inbox/outbox/default calendar/user addresses/
  auto-schedule, freebusy-query POST + schedule-response
  parsing into busy periods, confirm-gated iTIP outbox
  delivery, schedule-inbox listing; origin-pinned hrefs,
  session-only auth); WebCal subscriptions
  (`src/webcal.rs` + Subscriptions dialog: webcal/https
  only, credential URLs refused, conditional ETag/
  Last-Modified refresh, same-origin redirects only,
  refresh interval clamped with feed hint honoured,
  failure keeps previous events, persisted in store meta,
  confirm-remove). Nine agent verbs (Mail 3, Calendar 6;
  sensitive; P1 pin 325 -> 334). Still open: live
  Outlook/TNEF, DKIM provider, S/MIME chain/revocation,
  CalDAV scheduling server, and WebCal feed proof, plus
  real-desktop proof (TESTING_BACKLOG).

## Closed 2026-12-19 (Mail/Calendar Leap-27, chief)

- Mail: CardDAV RFC 6578 sync-token incremental rounds
  (changed members via addressbook-multiget, 404
  tombstones, expired-token/unsupported/truncated named
  full-listing fallback, bare auth failures never fall
  back, token advances only on clean rounds, base hash
  tracks the local vCard form); ARC cryptographic
  verification (`src/arc_verify.rs`, RFC 8617 highest AMS
  + every AS, DKIM canonicalization, rsa-sha256 +
  ed25519-sha256 pure Rust, rsa-sha1 refused, revoked/
  testing keys never pass, missing key = Unverifiable)
  over caller-supplied raw bytes with caller-supplied or
  explicitly-fetched DNS TXT keys (no DNSSEC; stored-mail
  banner stays structural). Calendar: CalDAV VTODO/
  VJOURNAL component sync in the event collection
  (supported-component-set gate with named local-only
  exclusion, three-way upload/download/delete/conflict,
  unknown components skipped by name, token held on
  component conflicts/failures); presence publishing
  gates (off by default, named audience required,
  per-field opt-ins, custom location names never leave,
  exact redacted preview, confirm-to-export ICS, no
  server publish claimed). Three agent verbs
  (`mail.arc_verify`, `calendar.presence_publish_preview`,
  `calendar.presence_publish_export`; sensitive, export
  always confirms; P1 pin 322 -> 325). Still open: live
  CardDAV/CalDAV/ARC provider proof, presence-publish
  interop, and real-desktop proof (TESTING_BACKLOG).

## Closed 2026-12-19 (Mail/Calendar Leap-26, chief)

- Mail: RFC 6186 SRV autodiscovery fallback via a new
  pure-Rust bounded DNS wire client (`src/srv.rs`, system
  resolver config only, UDP, no DNSSEC, TC refused, `.`
  honoured, no credential/address local-part sent);
  persisted address book + Contacts dialog (search/edit/
  confirm-delete/write/import vCard+CSV/export vCard/
  reviewed suggestions) and HTTPS CardDAV transport+sync
  (`src/carddav_sync.rs`, origin-pinned hrefs, no
  authenticated redirects, session-only password,
  conflicts reported, deletes opt-in, full listing);
  DSN/MDN + ARC capture at MIME import, Delivery center
  dialog (Sent-matched, unmatched flagged, confirm-draft
  never auto-resend, MDN = display evidence only) and
  reading-pane report/ARC banners (ARC structural only,
  never authentication). Calendar: Presence dialog +
  persistence (location pattern/overrides, OOO planning
  only, focus windows/audit, day brief), Tasks (VTODO)
  and Journal (VJOURNAL) dialogs + store-meta ICS
  persistence. Nineteen agent verbs (Mail 7, Calendar 12;
  sensitive, confirm-gated, undo; P1 pin 303 -> 322).
  Still open: live SRV/CardDAV/DSN provider proof, ARC
  cryptographic verification + DNS, CardDAV incremental
  sync-token use, CalDAV VTODO/VJOURNAL sync, presence
  publishing, and real-desktop proof (TESTING_BACKLOG).

## Closed 2026-12-19 (Mail/Calendar Leap-25, chief)

- Mail account setup, rules, search, attachments: Mozilla
  autoconfig + Microsoft Autodiscover discovery in the
  account dialog (HTTPS only, hosts pinned to the mail
  domain/subdomains, bounded entity-safe XML, no credential
  ever sent, plaintext/POP3 recorded but never selected,
  ranked IMAP/SMTP applied to the form with warnings);
  a rules manager dialog (create/edit/delete with confirm,
  reorder, enable/stop/match controls, first condition and
  action edited with extras preserved, date conditions,
  8-row paging, dry-run match count/samples); operator
  search (`from:`/`subject:`/phrases/negation/OR) through
  the inverted index with persisted custom saved searches
  that retain operator semantics (cap 4, confirm delete);
  save-all attachments with total size and metadata-only
  parts skipped by name rather than faked. Calendar:
  sharing/delegation dialog with persisted local grants
  (free-busy/viewer/editor-delegate, expiry, confirm
  revoke, expired grants retained and labeled, Owner not
  grantable locally), next-7-days VFREEBUSY preview/export
  (busy spans only), and occurrence-detail "this and
  following" series split with confirming second click.
  Six agent verbs (`autodiscovery_plan`,
  `parse_discovery_document`, `list_shares`, `grant_share`,
  `revoke_share`, `export_freebusy`; sensitive reads,
  grant/revoke always-confirm with restore undo; P1 pin
  297 -> 303). Still open: RFC 6186 SRV lookup (no DNS
  resolver yet), live autoconfig/Autodiscover provider
  proof, server ACL/delegation enforcement (CalDAV/Graph),
  free-busy interop, and real-desktop proof
  (TESTING_BACKLOG Mail/Calendar sections).

## Closed 2026-12-18 (Mail/Calendar Leap-24, chief)

- Mail JMAP gaps closed: local flag/move/delete edits push
  via `Email/set` with `ifInState` state checks, per-edit
  classification against current server objects
  (already-applied / patch / destroy / named conflict),
  a persisted coalescing offline queue, and never fake
  success (refusals and conflicts stay queued with the
  reason); mailbox-deletion pruning (custom folders pruned
  with their mail, pending-edit mail kept visible in
  Inbox, system folders lose only the stale mapping);
  JMAP quota fetch (RFC 9425 `Quota/get`, octets/count,
  unlimited and non-Email quotas skipped) wired to the
  accounts quota strip and `mailbox_quota` agent verb;
  vacation reply GUI over `VacationResponse` (cached server
  value vs queued update always labeled, queued push with
  state check, named refusal without the capability);
  push via the session `eventSourceUrl` EventSource
  (HTTPS-only, StateChange resync) with labeled 5-minute
  polling fallback when push is not supportable; initial
  sync pages past 200/mailbox (2000/mailbox cap) with
  footer progress and cancel, state recorded only on
  complete paging; submission duplicate-draft mitigation
  (recorded imported-draft reuse, Message-ID draft search,
  existing-submission suppression). Three new agent verbs
  (`vacation_response`, `queue_vacation_response`
  always-confirms with queue-restore undo,
  `pending_jmap_edits`; P1 pin 294 -> 297). Calendar:
  week/day timeline drag move + bottom-edge resize
  (15-minute snap, visible-window clamp, ghost preview,
  editor save path incl. Microsoft queue mirror;
  recurring/all-day refused by name). Still open: live
  JMAP provider proof for all of the above, real-desktop
  proof (TESTING_BACKLOG Mail/Calendar sections).

## Closed 2026-12-18 (Mail/Calendar Leap-23, chief)

- Mail: every facade verb bus-wired (the last four -
  `pgp_key_summaries`, `pgp_assess_message` body-gated,
  `pgp_import_key` always-confirms/sensitive with undo,
  `mailbox_quota` unknown-honest; P1 catalog pin
  290 -> 294; Calendar stays exactly-once; the registry
  set-equality test now names only backup x9 + store x8
  from other lanes). JMAP transport + GUI account type:
  HTTPS-only discovery, Bearer/Basic auth, requests
  pinned to session endpoints, Mailbox/Email sync into
  the local store (initial newest-200-per-mailbox,
  Email/changes incremental), attachment blob fetch, and
  EmailSubmission send refused by name when unsupported.
  Reading-pane message-safety banner and accounts-panel
  quota strip landed with en/es/fr/de strings and
  Light/Dark/Glass screenshots. Still open: live JMAP
  provider proof, JMAP local-edit push/push-notifications/
  vacation/quota fetch, real-desktop proof
  (TESTING_BACKLOG Mail section).

## Closed 2026-12-19 (Backup/Office/Store Leap-47, chief/bos-next32)

Substitution audit of the seven Leap-46 partial-base
rows against bfdf9949: six had a real base but a
genuinely missing manager layer and were built as
that layer only (sheets solver over regress/what-if,
writer text boxes over slides shapes/import, equations
over chart labels, array formulas over import/spill,
backup catalog search over snapshot compare/timeline,
store ratings histogram over reviews aggregate).
Writer TOC manager remains partial-base (contents
actions + export TOC, no recorded manager) and is the
sole remaining unaudited-depth row. Built six whole
recorded-model surfaces: Office solver, text boxes,
equations, array formulas; Backup catalog search;
Store ratings histogram. Each: shared model + GUI +
CLI + agent verbs (+12, catalog pin 934) + en/es/fr/de
i18n + tests + Light/Dark/Glass screenshots. Strict
atomic 0600 sidecars, bounds/duplicates refuse never
clamp, secret-shaped refused, demo refuses and
persists nothing, recorded-model-only labelling.

## Closed 2026-12-19 (Backup/Office/Store Leap-46, chief/bos-next31)

Fresh audit of 24 candidates against base 52be348a
(grep + module-header evidence). Eighteen already had
whole wired surfaces and were NOT rebuilt:

| Candidate | Verdict |
|---|---|
| Sheets scenarios | Wired (what_if.rs Leap-36 scenario manager/goal seek/data tables) |
| Sheets solver | Partial base only (regress.rs trendline solver); no constraint-solver manager — remains unaudited depth, not built |
| Writer master document | ABSENT (no master/subdocument hits) — BUILT |
| Writer mail-merge fields depth | Wired (mail_merge.rs Leap-34 field mapping/preview/plan) |
| Slides custom shows | ABSENT (no custom-show hits) — BUILT |
| Slides rehearsal timings execution | Wired as recorded model (presenter_view.rs Leap-45 rehearsal audit); real playback owed, not a new surface |
| Sheets sparklines manager | ABSENT (no sparkline hits) — BUILT |
| Writer text boxes/shapes manager | Partial base (slides shapes + import/export text boxes); no Writer manager — remains unaudited depth, not built |
| Office equation editor depth | Partial base (chart/regress equation labels); no equation model — remains unaudited depth, not built |
| Sheets array formulas manager | Partial base (import.rs array-formula handling, spill.rs); no manager — remains unaudited depth, not built |
| Writer TOC manager | Wired in part (contents/live-contents actions, export TOC); no recorded TOC manager — remains unaudited depth, not built |
| Slides handout master | Wired (handouts.rs Leap-41 layout/page plan) |
| Backup bandwidth schedule execution | Wired as recorded policy (transfer_window.rs Leap-35 assess/ETA); daemon enforcement owed, not a new surface |
| Backup integrity repair plan | Wired (integrity.rs plan_repair + execute_repair Leap-16) |
| Backup catalog search | Partial base (snapshot compare/timeline search); no catalog-search surface — remains unaudited depth, not built |
| Backup retention simulation | Wired (retention.rs Leap-11 GFS dry-run planner with reclaim estimate) |
| Backup job cloning | Wired (job_templates.rs Leap-37 clone/instantiate plans) |
| Backup notification rules | ABSENT (hooks exist, no notification-rule hits) — BUILT |
| Store wishlists depth | Wired (wishlist.rs Leap-32 collections) |
| Store pre-order depth | Wired (preorder.rs Leap-40 offers/reservations/readiness) |
| Store app permissions manager | Wired (sandbox_grants.rs Leap-41 grants/transitions/expiry) |
| Store download history | ABSENT (download_queue.rs is in-flight state; no history hits) — BUILT |
| Store ratings histogram | Partial base (reviews.rs Leap-33 aggregate/moderation); no histogram surface — remains unaudited depth, not built |
| Store developer verification plan | ABSENT (dev_responses.rs exists; no verification hits) — BUILT |

Built six whole recorded-model surfaces: Office
master document, custom shows, sparklines; Backup
notification rules; Store download history,
developer verification. Each: shared model + GUI +
CLI + agent verbs (+12, catalog pin measured 922) +
en/es/fr/de i18n + tests + Light/Dark/Glass
screenshots. Strict atomic 0600 sidecars,
bounds/duplicates/illegal transitions refuse never
clamp, secret-shaped refused, demo refuses and
persists nothing, recorded-model-only labelling,
Glass opaque, no emojis/telemetry/secrets.

Remaining BOS candidates: none built-ready. The
partial-base rows above (sheets solver, writer text
boxes/shapes, equation editor, array formulas, TOC
manager, backup catalog search, ratings histogram)
are unaudited depth, not audited candidates; each
needs its own substitution audit before building.
BOS candidate backlog is EMPTY of audited
candidates; a fresh audit is owed.

## Closed 2026-12-19 (Backup/Office/Store Leap-45, chief/bos-next30)

Substitution audit of the six Leap-44 depth candidates
against base 176dc1f5 (grep evidence): every candidate
had a real base surface but a genuinely missing depth
layer, so all six were built as the missing layer only,
nothing rebuilt:

| Candidate | Existing base | Missing layer built |
|---|---|---|
| Sheets DV manager depth | Leap-22 DV rules + prompt/dropdown + agent dv verbs | Manager list/order, input-message/error-alert audit, invalid-cell findings over supplied values |
| Sheets external data connections | Writer external links (Leap-37) | Sheets connection records (kind/source/refresh/state), credential-shaped source refusal, refresh plan, stale/broken audit |
| Slides presenter view | Presenter drawing + timing estimate | Notes/next-slide/timer recorded model, rehearsal-timings audit, show plan |
| Backup restore-point comparison | Snapshot compare/diffplan + restore tags/pins | Named-pair comparison surface: added/removed/changed, size/file deltas, tag/pin diff, diff plan |
| Store update scheduling | Leap-4 schedule planner + schedule_plan verb | Persisted per-app windows, metered/battery rules, audit |
| Store family purchase approvals | Leap-39 parental profiles/approvals | Request lifecycle with approver roles, expiry, audit |

Built six whole recorded-model surfaces: Office DV
manager, data connections, presenter view; Backup
restore-point comparison; Store update scheduling,
family approvals. Each: shared model + GUI + CLI +
agent verbs (+12, catalog pin measured 910) +
en/es/fr/de i18n + tests + Light/Dark/Glass
screenshots. Strict atomic 0600 sidecars,
bounds/duplicates/illegal transitions refuse never
clamp, secret-shaped refused, demo refuses and
persists nothing, recorded-model-only labelling,
Glass opaque, no emojis/telemetry/secrets.

Remaining BOS candidates: none named. The six
Leap-44 candidates are built; BOS candidate backlog
is EMPTY of audited candidates. A fresh audit is
owed before naming further depth candidates; do not
invent candidates without substitution evidence.

## Closed 2026-12-19 (Backup/Office/Store Leap-44, chief/bos-next29)

Fresh audit of twelve candidates against the whole
BOS surface (grep evidence at base 6109d746):

| Candidate | Verdict |
|---|---|
| Slides transitions | Genuine gap (timing allowance only) — BUILT |
| Writer sections / headers-footers | Genuine gap (table header rows only) — BUILT |
| Sheets data-validation manager depth | DV + rules manager exist (Leap-22); substitution risk — REMAINS |
| Store subscriptions | Genuine gap (entitlement mentions only) — BUILT |
| Office document properties / custom fields | Absent — BUILT |
| Sheets external data connections manager | External links exist; depth unaudited — REMAINS |
| Writer footnote/endnote manager | Export/import mentions only — BUILT |
| Slides presenter view model | Presenter exists; depth unaudited — REMAINS |
| Backup restore-point comparison depth | Compare/diff exist; depth unaudited — REMAINS |
| Backup job health scoring | Target health exists; job score absent — BUILT |
| Store app update scheduling | schedule.rs + update_plan exist — REMAINS (depth) |
| Store family purchase approvals depth | Parental exists — REMAINS (depth) |

Built six whole recorded-model surfaces: Office slide
transitions, writer sections/headers-footers,
footnote/endnote manager, document properties/custom
fields; Store subscriptions; Backup job health
scoring. Each: shared model + GUI + CLI + agent verbs
(+12, catalog pin measured 898) + en/es/fr/de i18n +
tests + Light/Dark/Glass screenshots. Strict atomic
0600 sidecars, bounds/duplicates/illegal transitions
refuse never clamp, secret-shaped refused, demo
refuses and persists nothing, recorded-model-only
labelling, Glass opaque, no emojis/telemetry/secrets.

Remaining BOS candidates: sheets data-validation
manager depth, sheets external data connections
manager, slides presenter view model, backup
restore-point comparison depth, store app update
scheduling depth, store family purchase approvals
depth. BOS candidate backlog is NOT empty: six
candidates remain, all depth extensions of existing
surfaces needing a fresh substitution audit first.

## Closed 2026-12-19 (Backup/Office/Store Leap-43, chief/bos-next28)

- Office: theme variants (colour/font/effects variants,
  missing-slot/contrast audit, apply-theme plan), sheets
  conditional-format manager (priority order,
  stop-if-true, range audit, preview over supplied
  values), writer cross-references/bookmarks (targets,
  dangling/duplicate audit, insert-reference plan) and
  slides animation/triggers (per-object animations,
  on-click/with/after triggers, timing/order audit,
  preview timeline plan) — shared models + GUI panels +
  CLI + bus verbs + i18n. Still open: OOXML/ODF
  theme/CF/cross-ref/animation interop, real GUI data
  sources instead of demo seeds, actual rendering/
  formatting/insertion/playback, live-host bus grants,
  Windows/macOS/high-DPI/screen-reader proof, es/fr/de
  native review.
- Store: bundle depth (bundle updates, pro-rata-capped
  partial-refund plans, gifting plans over Leap-35
  complete-my-bundle) and currency/region pricing
  (per-region price records, conversion estimates
  labelled with rate source/date, availability and
  tax-inclusive flags, price audit) — detail dialogs +
  CLI + bus verbs + i18n. Still open: production Store
  server/signing/checkout, real refunds/gift delivery,
  live rates/catalog, live-host bus grants,
  hardware/screen-reader proof, native review.
- Catalog pin 874 -> 886 measured (+12 Leap-43 verbs,
  sensitive reads, confirmation-gated writes with
  approver plans naming exact targets); gallery
  2352 -> 2370 exact.
- BOS candidate backlog: EMPTY. The six remaining
  audited candidates from Leap-42 (Office
  themes/variants, sheets conditional-format manager,
  writer cross-references/bookmarks, slides animation/
  trigger, store app bundles depth, store currency/
  region pricing) are all built in this leap; no
  audited candidate remains unbuilt. A fresh audit
  noticed possible future surfaces that are NOT yet
  audited candidates: slides transition model, writer
  sections/headers-footers manager, sheets
  data-validation manager depth, store subscription
  depth. Building any of them needs a new audit first.

## Closed 2026-12-19 (Backup/Office/Store Leap-42, chief/bos-next27)

- Office: slide master editor (recorded layouts/
  placeholders/theme colours/fonts, missing-placeholder
  and contrast audit, apply-to-slides plan over the
  existing fixed export master) and print titles (repeat
  rows/columns, print area, page-setup audit, preview
  page plan) — shared models + GUI panels + CLI + bus
  verbs + i18n. Still open: OOXML/ODF master/print-title
  interop (export still emits a fixed master), real GUI
  data sources instead of demo seeds, actual rendering/
  printing, live-host bus grants, Windows/macOS/high-DPI/
  screen-reader proof, es/fr/de native review.
- Backup: restore-point tagging/pinning (tags, pin
  state, retention plan) and job priority/queue
  (priorities, weights, legal queue transitions, run
  order, starvation findings) — health dialog + CLI +
  bus verbs + i18n. Still open: daemon/service
  enforcement, real snapshot pinning/expiry and scheduler
  execution, live-host bus grants, hardware/screen-reader
  proof, native review.
- Store: developer responses to reviews (lifecycle,
  templates, unanswered-low-rating audit) and search
  filters/facets (strict filter model, facet counts) —
  detail dialogs + CLI + bus verbs + i18n. Still open:
  production Store server/signing/checkout, publishing
  responses or searching a live catalog, live-host bus
  grants, hardware/screen-reader proof, native review.
- Catalog pin 862 -> 874 measured (+12 Leap-42 verbs,
  sensitive reads, confirmation-gated writes with
  approver plans naming exact targets); gallery
  2334 -> 2352 exact.
- BOS candidate backlog: the three remaining named
  candidates from Leap-41 (slide master editor, print
  titles, developer responses) are now built, plus three
  audit surfaces (restore tagging/pinning, job
  priority/queue, search filters/facets). Remaining
  audited candidates not built: Office themes/variants
  depth, sheets conditional-format manager depth, writer
  cross-references/bookmarks manager, slides animation/
  trigger model, store app bundles depth, store
  currency/region pricing model.

## Closed 2026-12-19 (Backup/Office/Store Leap-41, chief/bos-next26)

- Office: defined-names manager (scope/use counts,
  unused/overlap/large-range audit, guarded delete plan
  over the existing sheet name model), data consolidation
  (combine recorded source rows by label, coverage
  findings, write-to-target plan) and slide handouts
  (slides-per-page layout, notes lines, preview page
  plan, readiness findings) — shared models + GUI panels
  + CLI + bus verbs + i18n. Still open: OOXML/ODF interop
  for defined-name/consolidation/handout parts, real GUI
  data sources instead of demo seeds, actual handout
  rendering/printing, live-host bus grants,
  Windows/macOS/high-DPI/screen-reader proof, es/fr/de
  native review. Slide master editor and print titles
  remain candidates (export emits a fixed master; no
  print-title rows/columns surface yet).
- Backup: encryption audit (recorded posture, weak-
  algorithm/key-age/coverage/verification findings, score,
  remediation plan) — health dialog + CLI + bus verbs +
  i18n. Still open: daemon/service enforcement, real
  targets/restores and re-encryption/rotation execution,
  live-host bus grants, hardware/screen-reader proof,
  native review.
- Store: update-notes diff (added/removed/unchanged,
  security highlighting) and sandbox grants (legal
  transitions, expiry/sensitive findings) — detail
  dialogs + CLI + bus verbs + i18n. Still open:
  production Store server/signing/checkout, live-host bus
  grants and sandbox enforcement, hardware/screen-reader
  proof, native review. Developer responses to reviews
  remain a candidate.
- Catalog pin 850 -> 862 measured (+12 Leap-41 verbs,
  sensitive reads, confirmation-gated writes with approver
  plans naming exact targets); gallery 2316 -> 2334 exact.

## Closed 2026-12-19 (Backup/Office/Store Leap-40, chief/bos-next25)

- Office: readability + writing goals (Flesch ease/grade,
  long sentences, word-goal progress, count-only
  snapshots) and subtotals + outline groups (per-group
  subtotals, grand total, collapsed outline, insert-rows
  plan) — shared model + Writer/Sheets GUI panels + CLI +
  bus verbs + i18n. Still open: OOXML/ODF interop for
  readability/outline/subtotal parts, real GUI data
  sources instead of demo seeds, live-host bus grants,
  Windows/macOS/high-DPI/screen-reader proof, es/fr/de
  native review.
- Backup: job hooks (pre/post/on-failure recorded plans,
  shell/secret refusal, run-order plan) and media
  rotation (recorded pool, next-media plan, offsite-due
  warnings) — health dialog + CLI + bus verbs + i18n.
  Still open: daemon/service hook execution and media
  handling (mount/label/eject), real targets/restores,
  live-host bus grants, hardware/screen-reader proof,
  native review.
- Store: pre-orders (offers, reservations, release
  readiness/amount-due plan) and add-ons/DLC (catalog,
  ownership transitions, collection quote, base-version
  install plan) — detail dialogs + CLI + bus verbs +
  i18n. Still open: production Store server/signing/
  checkout, real publisher reservations and entitlement
  backend, live-host bus grants, hardware/screen-reader
  proof, native review.
- Catalog pin 838 -> 850 measured (+12 Leap-40 verbs, sensitive reads, confirmation-gated writes with approver plans naming exact targets); gallery 2298 -> 2316
  exact.

## Closed 2026-12-19 (Backup/Office/Store Leap-39, chief/bos-next24)

- Office: table of figures + index generator (recorded
  captions/index terms, numbering/page-order/see-also
  audit, generated ToF + grouped index, exact insert plan)
  and autocorrect/autotext manager (recorded entries,
  duplicate/loop audit, named-change preview) — shared
  model + Writer GUI panels + CLI + bus verbs + i18n.
  Still open: OOXML/ODF caption/index-field and
  autocorrect interop, real GUI data sources instead of
  demo seeds, live-host bus grants, Windows/macOS/
  high-DPI/screen-reader proof, es/fr/de native review.
- Backup: alternate-location restore remap plans
  (longest-prefix rules, conflict strategies, collision/
  unmapped naming) and job dependency/order graph
  (cycle refusal, topological waves, blocked/critical-
  path plan) — health dialog + CLI + bus verbs + i18n.
  Still open: real alternate-location restore execution,
  daemon/service enforcement of the dependency graph,
  real targets/restores, live-host bus grants, hardware/
  screen-reader proof, native review.
- Store: editorial collections (draft/published/archived
  lifecycle, publish readiness) and parental controls /
  age-rating gate (profiles, ratings, approvals, named
  blockers) — detail dialogs + CLI + bus verbs + i18n.
  Still open: production Store server/signing/checkout,
  real editorial publishing, real age/identity
  verification and account backend, live-host bus grants,
  hardware/screen-reader proof, native review.
- Catalog pin 826 -> 838 measured (+12 verbs); gallery
  2283 -> 2298 exact (Backup 96, Office 111, Store 93).

## Closed 2026-12-19 (Backup/Office/Store Leap-38, chief/bos-next23)

- Office: bibliography/citations manager (recorded
  sources, APA/MLA/Chicago entries + markers, uncited
  audit, exact cite plan, credential locators refused,
  0600 sidecar) behind Writer Review > Citations modal,
  CLI `--bibliography/--sources/--style/--cite
  [--confirm]`, bus `office.writer_bibliography`
  sensitive read + `office.writer_bibliography_cite`
  sensitive confirmation-gated. Recorded sources only;
  package bibliography extraction still owed.
- Office: PDF export options (range/metadata/tagged/
  font-embedding plans, dpi/grayscale/bookmarks/
  annotations, exact export plan, passwords refused,
  0600 sidecar) behind Writer Review > PDF opts modal,
  CLI `--pdf-options/--options/--output [--confirm]`,
  bus `office.writer_pdf_options` sensitive read +
  `office.writer_pdf_options_set` sensitive
  confirmation-gated. Tagged/embedded output is a
  labelled plan; recording exports nothing.
- Backup: backup set export/import (portable JSON,
  strict validation, secret/unknown fields refuse the
  whole import, refuse/skip/rename conflict plan, 0600)
  behind Health dialog backup-set section + two-step
  record, CLI `--backup-set/--set-add/--set-export/
  --set-import [--set-strategy] [--set-confirm]`, bus
  `backup.backup_set_export` sensitive read +
  `backup.backup_set_import` confirmation-gated.
  Importing creates no job and runs nothing.
- Store: install size + device compatibility (recorded
  requirements vs recorded device, download/install/peak
  bytes, exact blockers, 0600) behind Detail > Size +
  compatibility dialog, CLI `--compat/--compat-device/
  --compat-require/--compat-check`, bus
  `store.app_compat_check` sensitive read +
  `store.app_compat_record` confirmation-gated. No
  device probe; nothing downloaded or installed.
  Catalog 818 -> 826 measured.
  Still open: Office OOXML/ODF interop (bibliography
  fields, tagged PDF/font embedding), daemon/service
  enforcement + real targets/restores, production Store
  server/signing/checkout, live-host bus grants,
  real-host proof.

## Closed 2026-12-19 (Backup/Office/Store Leap-37, chief/bos-next22)

- Office: document inspector (hidden metadata/comments/
  revisions/hidden-text/custom-XML/embedded findings,
  category totals, exact remove plan, 0600 sidecar)
  behind Writer Review > Inspector modal, CLI
  `--inspector/--findings/--remove [--confirm]`, bus
  `office.writer_inspector_report` sensitive read +
  `office.writer_inspector_remove` sensitive
  confirmation-gated. Recorded findings only; package
  hidden-part extraction and source sanitisation still
  owed (never claimed).
- Office: external links manager (kind/state model,
  legal transitions, break/update plans, credential/
  token targets refused, 0600 sidecar) behind Writer
  Review > Links modal, CLI `--external-links/--links/
  --break/--update [--confirm]`, bus
  `office.writer_external_links` sensitive read +
  `office.writer_external_link_update` sensitive
  confirmation-gated. Nothing fetched; updated links are
  stale, never verified.
- Backup: job cloning/templates (sources/destination/
  schedule/retention/exclusions, clone + instantiate
  plans, 0600) behind Health dialog template section +
  two-step clone, CLI `--job-templates/
  --template-clone/--template-instantiate`, bus
  `backup.job_templates_list` sensitive read +
  `backup.job_template_clone` confirmation-gated.
  Instantiating creates no job and runs nothing.
- Store: app detail media gallery + permission/privacy
  declarations (alt text required, remote media refused,
  completeness plan with gaps, 0600) behind Detail >
  Media + privacy dialog, CLI `--app-detail/
  --detail-media/--detail-permission/--detail-privacy/
  --detail-plan`, bus `store.app_detail_list` sensitive
  read + `store.app_detail_declare` confirmation-gated.
  No server/review/permission backend; nothing verified,
  published or granted. Catalog 810 -> 818 measured.
  Still open: Office package interop (hidden parts, link
  parts), daemon/service enforcement + real targets/
  restores, production Store server/signing/checkout,
  live-host bus grants, real-host proof.

## Closed 2026-12-19 (Backup/Office/Store Leap-36, chief/bos-next21)

- Backup: stated-zone daemon tick (fixed/US-DST/EU-DST
  wall-clock schedules, gap shifts forward, overlap
  earlier, exactly-once per local day, shared lock +
  backoff path) behind Service dialog plan/run, CLI
  `--daemon-zone-plan/--daemon-zone-once --tz`, bus
  `backup.zone_tick_plan` sensitive read +
  `backup.zone_tick_run` confirmation-gated. Host zone
  never guessed; daemon still not an installed service.
- Backup: target health records + warnings (stale,
  capacity 75%/90%, never-checked, unreachable) behind
  Health dialog section, CLI `--target-health/
  --target-record/--target-check`, bus
  `backup.target_health_list` sensitive read +
  `backup.target_health_check` confirmation-gated.
  Local metadata probes only; network probe backend
  still owed (refuses honestly).
- Office: what-if scenario manager / goal seek / data
  tables over a safe formula model (0600 sidecar)
  behind Sheets Data > What-if modal, CLI `--whatif/
  --vars/--scenario/--goal/--table/--table2`, bus
  `office.sheets_what_if_evaluate` +
  `office.sheets_what_if_goal_seek` sensitive reads.
  No Excel interop; apply writes model values only.
- Store: price history + sale alerts (observations,
  current/lowest/highest, armed/triggered/paused/
  expired) behind Detail > Price history dialog, CLI
  `--price-history/--price-record/--price-alert`, bus
  `store.price_history_list` sensitive read +
  `store.price_alert_plan` confirmation-gated. No price
  feed/notification backend; buys nothing. Catalog
  802 -> 810 measured. Still open: installed-service
  daemon enforcement, network target probing, Excel
  what-if interop, price feed/notifications, production
  server/signing, real-host proof.

## Closed 2026-12-19 (Backup/Office/Store Leap-35, chief/bos-next20)

- Office: tracked changes + redline (insert/delete/
  replace/format, authors, accept/reject one/all/by
  author, final-text derivation, 0600 sidecar) behind
  Writer Review > Changes modal (en/es/fr/de), CLI
  `--tracked-changes/--revised/--author/--resolve/
  --save-sidecar`, bus
  `office.writer_tracked_changes_preview` sensitive read
  + `office.writer_tracked_changes_apply` sensitive
  confirmation-gated. No Word/LibreOffice revision
  interop yet.
- Backup: bandwidth + schedule windows (throttle,
  allowed hours wrapping midnight, metered/battery
  policy, assessment with ETA/next allowed hour) behind
  GUI Window dialog, CLI `--transfer-window/
  --window-spec/--window-at/--window-metered/
  --window-battery/--window-bytes/--window-record`, bus
  `backup.transfer_window_assess` sensitive read +
  `backup.set_transfer_window` confirmation-gated.
  Assessment only; daemon enforcement still owed.
- Store: library/family sharing states (owned/shared-
  out/shared-in/borrowed/revoked, member cap, share
  plan) behind Detail > Sharing dialog, CLI
  `--sharing/--sharing-record/--sharing-plan`, bus
  `store.sharing_list` sensitive read +
  `store.sharing_plan` confirmation-gated. Local records
  only; no family backend.
- Store: app bundles + complete-my-bundle quote/plan
  (owned credit, exact missing apps, saving) behind
  Detail > Bundles dialog, CLI `--bundles/
  --bundle-record/--bundle-quote/--bundle-plan`, bus
  `store.bundle_quote` sensitive read +
  `store.bundle_plan` confirmation-gated. No checkout/
  payment backend; plans buy nothing. Catalog
  794 -> 802 measured. Still open: revision interop,
  daemon throttle/window enforcement, family backend,
  bundle checkout, production server/signing, real-host
  proof.

## Closed 2026-12-19 (Backup/Office/Store Leap-34, chief/bos-next19)

- Office: mail merge (template fields, CSV/contacts
  source, field mapping, per-record preview, merge plan
  with missing values named) from one shared model behind
  Writer Review > Mail merge modal (en/es/fr/de), CLI
  `--mail-merge/--source/--map/--record`, bus
  `office.writer_mail_merge_preview` sensitive read.
  Plan/preview only; saved jobs keep no record values.
- Backup: recovery-kit export plan (printable summary,
  key fingerprint, escrow choices) behind GUI Recovery
  kit dialog, CLI `--recovery-kit/--kit-fingerprint/
  --kit-escrow/--kit-record`, bus
  `backup.recovery_kit_plan` sensitive read +
  `backup.recovery_kit_record` confirmation-gated. No
  secret material anywhere; no escrow service contacted.
- Store: per-app storage usage by category + safe/unsafe
  clear classification + two-step clear-cache plan
  (cache/logs only, exact targets/bytes) behind Detail >
  Storage dialog, CLI `--storage/--storage-record/
  --storage-clear-plan`, bus `store.storage_usage_list`
  sensitive read + `store.storage_clear_cache_plan`
  confirmation-gated. Plan only; deletes nothing.
- Store: gift/redeem code format+checksum validation +
  redeem plans (masked code only, never stored/logged)
  behind Detail > Gift code dialog, CLI
  `--gift-validate/--gift-plan/--gift-plans`, bus
  `store.gift_code_validate` sensitive read +
  `store.gift_redeem_plan` confirmation-gated. No
  account/balance backend; nothing redeemed. Catalog
  787 -> 794 measured. Still open: merge execution/
  sending, split-share generation, clear-cache executor
  + live measurement, gift backend, production
  server/signing, real-host proof.

## Closed 2026-12-19 (Backup/Office/Store Leap-33, chief/bos-next18)

- Office: chart analytics (trendlines linear/log/exp/
  power/poly2/moving-average, forecast, error bars,
  data labels) from one shared model behind Sheets
  Data > Chart modal (drawn bars/trendline/error caps,
  preset cycling, en/es/fr/de), CLI `--chart/--range/
  --spec`, bus `office.sheets_chart` sensitive read.
  Analytics only; no editable chart part exported.
- Backup: verification schedule + integrity report
  history (manifest vs full-hash tiers, due/overdue
  assessment, append-only records, strict atomic 0600
  persistence) behind GUI Verify... dialog, CLI
  `--verify-schedule/--verify-set/--verify-record`,
  bus `backup.verification_schedule` sensitive read +
  set/record confirmation-gated. Assessment only, no
  background daemon; unsigned local evidence.
- Store: ratings/reviews + moderation states
  (pending/approved/flagged/rejected, legal transitions,
  approved-only aggregates, strict atomic 0600) behind
  Detail > Reviews dialog, CLI
  `--reviews/--review-submit/--review-moderate`, bus
  `store.reviews_list` sensitive read + submit/moderate
  confirmation-gated. Local only, nothing published.
- Store: download queue pause/resume/retry + integrity
  states (persisted queue state, priority/concurrency
  bounds, ETA, forged-Ready refusal) behind Detail >
  Download queue dialog, CLI
  `--download-queue/--download-queue-apply`, bus
  `store.download_queue_list` sensitive read + apply
  confirmation-gated. State only; bytes move via the
  verified-manifest path. Catalog 778 -> 787 measured.
  Still open: production server/signing, real-host
  proof, editable chart parts, verification daemon,
  review publication backend, queue fetcher wiring.

## Closed 2026-12-19 (Backup/Office/Store Leap-32, chief/bos-next17)

- Store: batch install/uninstall GUI dialog (Updates +
  Library Batch button; mode toggle, pick list, whole-batch
  plan lines, two-step Plan -> Confirm bound to mode +
  picks + plan summary, pick/mode change voids the plan;
  install executes the journaled on-disk batch from
  Downloads artifacts verified size/SHA-256 against the
  signed entry, uninstall executes the journaled on-disk
  batch, demo/preview/malformed-state refuse) and bus
  registration for the six facade batch verbs
  `store.install_batch`, `store.uninstall_batch`,
  `store.install_batch_on_disk`,
  `store.uninstall_batch_on_disk`,
  `store.recover_install_batch_on_disk`,
  `store.recover_uninstalls_on_disk` (destructive,
  confirmation-gated, approver plan names apps/artifacts;
  artifacts are app_id=/absolute/path references re-verified
  against the signed manifest; on-disk verbs refuse until
  a host configures a store home via
  `StoreApp::with_store_home`). Batch GUI/bus gap closed.
- Backup: local-time due assessment
  (`assess_job_local`, exact mirror of the UTC assessment
  over stated-zone local occurrences incl. DST gap shift;
  CLI `--tz-due <jobs-file> --tz <zone>`, agent/bus
  `backup.local_due` sensitive read, service dialog zone
  cycling with local due lines en/es/de/fr) and bus
  registration for `backup.run_orchestrated_tick`
  (destructive, confirmation-gated, approver plan names
  due jobs/waves/fingerprint, optional
  expected_fingerprint binding refuses a changed plan) —
  the last facade verb without a bus row. Daemon tick
  itself still assesses on the UTC template.
- Office: pivot materialise agent/bus verb
  `office.sheets_pivot_materialise` (write,
  confirmation-gated; same range/spec spellings as the
  read verb, values into an empty target rectangle,
  non-empty or source-overlapping target refuses whole,
  1M-cell range cap; materialised values, not a live
  pivotTable part).
- Store: wishlist / collections (local-only wished apps
  grouped by collection, strict atomic 0600 persistence
  with symlink/corrupt refusal, Detail > Wishlist dialog
  with collection cycling + toggle rows en/es/fr/de,
  CLI `--wishlist` / `--wishlist-toggle`, bus
  `store.wishlist_list` sensitive read +
  `store.wishlist_toggle` confirmation-gated; wishing
  downloads/installs/transmits nothing, no account or
  sharing backend). Catalog 767 -> 778 measured.
  Still open: production server/signing, real-host proof,
  XLSX/ODS pivotTable parts, daemon local-zone tick.

## Closed 2026-12-19 (Backup/Office/Store Leap-31, chief/bos-next16)

- Office: CF/DV rules manager modal (Data > Rules; every
  conditional-formatting and data-validation rule with match
  counts / error style / invalid total, two-step delete,
  one undo step) and agent/bus verbs
  `office.sheets_cf_list/apply/clear` +
  `office.sheets_dv_list/apply/clear` (prompt spellings,
  sensitive reads, confirmation-gated writes, bare
  time-period CF refused without an explicit anchor).
- Backup: OS service plan GUI modal (systemd/launchd/
  Windows kind + tick interval, generated files and
  install/uninstall steps, plan only) and bus registration
  for `backup.verify_signatures`, `backup.rotation_plan`,
  `backup.service_plan`, `backup.local_next_runs`
  (sensitive reads; public keys only, seeds never cross).
- Store: library integrity detail modal (bounded findings,
  manifest-checked vs self-consistent honesty, two-step
  reclaim, demo refuses) and agent/bus verbs
  `store.library_audit` + `store.reclaim_library`
  (destructive, confirmation-gated, expected-bytes binding
  refuses a changed reclaim set; malformed state refuses).
  Catalog 755 -> 767 measured. Batch surfaces untouched.
  Still open: production server/signing, real-host proof,
  batch GUI/bus surfaces.

## Closed 2026-12-19 (Backup/Office/Store Leap-30, chief/bos-next15)

- Office: repeated table headers in model pagination
  (header height reserved on continuation pages, header
  never stranded alone; `repeat_header` persisted in
  CRABDOC, imported headers repeat by default), live TOC /
  page-number / page-count fields (cached rendering,
  fixed-point refresh in place, one undo step), and a
  print/PDF model: Letter/A4/Legal page setup, preview
  honesty surface (GUI modal, CLI `--print-preview`),
  and a pure-Rust model PDF writer (core Helvetica, no
  embedded fonts, WinAnsi replacements counted, repeated
  headers drawn; CLI `--export-pdf`). Still open: real
  font/print fidelity, printer/spooler output, embedded
  fonts, headers/footers in the editing canvas.
- Backup: orchestration GUI depth — modal wave plan over
  all loaded jobs (parallel stepper, failure-policy
  toggle, what-if simulation for the selected job,
  two-step fingerprint-bound tick for real jobs only,
  demo honestly refused) plus `backup.orchestration_simulate`
  bus verb. Still open: real multi-job tick proof on
  Windows/macOS, screen-reader/native-speaker proof.
- Store: updates depth — aggregated updates report
  (security/revoked first, held named with reasons,
  download/delta totals) in a GUI Update plan modal, CLI
  `--updates-report` over a verified manifest file, and
  `store.updates_report` bus verb (catalog 750 -> 755
  with the five Leap-30 verbs). Batch surfaces untouched.
  Still open: production server/signing, real-host proof.

## Closed 2026-12-19 (Backup/Office/Store Leap-29, chief/bos-next14)

- Backup: pure-Rust LZ77 chunk-store compression under the
  existing plain-byte chunk identity (manifests unchanged;
  bundle records stay plain and re-compress on import),
  completion savings in GUI/CLI/agent output, modal
  shared-store migration/GC GUI over every loaded job, and
  bus registration for the four shared-store verbs
  (catalog 746 -> 750). Still open: pre-Leap-29 reader
  interop on compressed chunks, real multi-job/filesystem,
  Windows/Mac, screen-reader and native-speaker proof.
- Office: deterministic Writer model pagination (Letter,
  1-inch margins, documented width estimates, keep and
  widow/orphan rules) feeding TOC dot-leader page numbers,
  navigation page numbers, page count/current page and
  thumbnail jumps. Still open: real font/print/PDF
  pagination fidelity, repeated table headers, live TOC
  fields, real pointer/screen-reader/high-DPI proof.
- Store: metered/user-active host legs where allowlisted
  unprivileged sources exist (Linux nmcli/loginctl, Windows
  last-input, macOS ioreg idle; Windows/macOS metered stays
  named unknown) and a single-app Install-from-file picker
  gated by the signature-verified manifest, exact size and
  SHA-256, policy/relations and two-step Verify/Confirm.
  Batch GUI dialogs/bus verbs were deliberately untouched.
  Still open: real NetworkManager/logind/Windows/macOS
  proof, production signing/server, real Downloads and
  platform install/screen-reader proof.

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
  occurrence. (VALARM `REPEAT`/`DURATION` was unmodelled at
  this point; it landed later — see the VALARM entry below.)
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
  The absolute reminder's repeat schedule is GUI-editable
  the same way (its own Repeat count / Repeat every rows,
  preserved zone form; Light/Dark/Glass shots in
  `screenshots/apps/calendar/calendar-valarm-repeat*.png`).
  Hardening (worker, 2026-12-17): one interval-range
  predicate now governs expansion, span, labels and ICS
  export, so a programmatically-built over-cap interval
  fires once everywhere (as `validate()` always claimed)
  instead of still firing and exporting a pair re-import
  would drop; `RELATED=END` + `REPEAT` composition and
  week/combined `DURATION` forms (`P1W`, `P1DT2H30M`) are
  test-covered. Limits: only the form's first relative and
  first absolute reminder are editable this way — further
  reminders are preserved untouched on save.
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

## Closed 2026-12-18 (Backup + Office + Store Leap-26, chief lane 4/5)

- Office: implicit intersection/`@` + legacy scalar
  intersection, broadcast `#N/A` padding, omitted `,,`
  arguments, cross-sheet `A1#`, bare range/name anchors,
  lazy array branches, RAND/RANDBETWEEN/RANDARRAY
  (volatile coherent SplitMix stream, not a crypto RNG
  claim), LINEST with Excel stats block (collinear x
  refuses `#NUM!`), `_xlfn.SINGLE`/`ANCHORARRAY` import
  mapping, agent `sheets.pivot_materialise`
  (plan/confirm, existing sheet, overwrite refused whole;
  still no live XLSX/ODS pivotTable part), spill/pivot
  render state. Excel/LibreOffice recalculation of literal
  `@`/`A1#` export + ODS spellings still owed.
- Backup: Manage dialog (Keys/Shared store/Orchestration
  tabs, EN/ES/DE/FR chrome, modal semantics) — key
  generate/rotate ceremony (two-step, create-new 0600
  seed, re-sign, jobs file last, old seed untouched,
  partial failures named), verify signatures, shared-store
  migration/GC plan-confirm (fingerprint + retire bound),
  orchestration plan/confirm-run (fingerprint bound).
  Agent-bus registration landed with it: every backup
  facade catalog verb + service/verify extras on the bus
  (plans stateful/sensitive, executors confirmation-
  gated with approver plans naming pending fingerprints).
- Store: GUI batch install/uninstall dialog (plan dry-run,
  confirmation bound to exact inputs, synchronous
  journaled executors, honest per-item outcomes, no
  invented progress; signed-manifest/freshness/channel/
  pinned-key gates, disk-only installed state, preview/
  demo refusal, pending journals surfaced with explicit
  single-journal recovery, multiple recover none).
  Agent-bus registration landed with it: remote status,
  uninstall plan, batch install/uninstall in-memory +
  journaled on-disk + journal recovery (host store-home
  opt-in, pinned-key/manifest gates refuse honestly).
  Artifact picker, real screen
  reader/Windows/Mac/high-DPI proof still owed.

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

## Closed 2026-12-18 (Explorer network + archive-open workers, chief lane 1)

Network locations and archive opening no longer run
synchronously on the UI thread. Connect/browse/transfer/
delete/rename/new-folder run as owned worker jobs (session
moves to the worker and back, listing snapshot behind the
modal progress dialog, per-item progress/cancel on tree
walks incl. core FTP progress variants, cancel-discard for
single transfers/listings/connects); connect outcomes are
typed (unreachable / auth-refused / host-key unknown vs
changed / cancelled / plain failure), host-key prompts stay
modal on the UI thread, session passwords are scrubbed on
failure/cancel and never logged or persisted, and remote
delete is confirmation-gated. Archive open (incl. RAR
volume-set load and nested archives) and single-entry open
decode on the archive worker with password retry through
the worker; cancel discards the result, and the
single-entry/solid-7z limits are stated in the dialog.
Remaining Explorer debt is real-hardware / real-server
proof only (see TESTING_BACKLOG).

## Closed 2026-12-18 (Explorer index/cache + saved-search managers, chief lane 1)

Indexing and thumbnail caching gained their management
surface: a dialog over core `FileIndex::status` /
`ThumbCache::snapshot` with roots/exclusions/file/counts/
content/size/built/stale/truncated honesty, update,
confirmation-gated rebuild and delete, and a real cooperative
cancel that restores the previous index (startup, watch, and
dialog runs share the cancel flag); thumbnail occupancy,
counters, clear-with-exact-report, and a persisted budget
cycle. Saved searches gained a manager (open/rename/edit
query/duplicate/confirm-delete/reorder/export `.search-ms` +
`.savedSearch` with unexpressible-clause reporting, live
result counts). Global search gained PageUp/PageDown,
Ctrl+Home/End, Ctrl+Enter containing-folder, Ctrl+Shift+C
copy-path. Agent `files.index_status` /
`files.saved_searches` landed read-only (catalog 691 -> 693).
Network delete/rename/mkdir/upload hints no longer claim a
completed server change is discarded. Remaining Explorer debt
is real-hardware / real-server proof only (TESTING_BACKLOG).

## Closed 2026-12-19 (Explorer depth bundle, chief lane next9)

Properties gained a Metadata tab wiring the core embedded-tag
model (edit/batch/remove/strip/copy-as-text, edited-fields-only
semantics); preview pane/quick look surface handler identity,
line count and truncation with copy-text; the transfer queue
shows planner preflight, opens empty, and is fully keyboard
driven with finished copy/move retry; trash gained filter,
sort, stats, restore-here, health/orphan purge, and
fingerprint-bound retention prune; clipboard state became
inspectable (effect/paths/existence/formats, paste/copy/clear)
and drag-and-drop gained a keyboard/AT destination picker over
the same drop planner; the a11y/keyboard audit fixed modal
text leaking into type-ahead and added tree nodes/actions for
trash/queue/clipboard/keyboard-drag/properties/preview. Agent
`files.properties` / `files.preview` / `files.trash_status` /
`files.drop_plan` landed read-only (catalog measured 724; 693 pin stale by 27 pre-existing, +4 new).
Remaining Explorer debt is real-hardware / real-OS proof only
(TESTING_BACKLOG).

## Closed 2026-12-19 (Explorer compare/sync + name audit, chief lane next10)

Compare/Sync rewired from the synchronous library diff onto the
core `folder_compare` model: worker compare/apply with cancel
and progress, five sync modes, hash modes, hidden/identical/
verify toggles, type conflicts, case collisions, failure and
truncation honesty, plan bytes, dry-run, copyable report, apply
report; mirror deletes two-step confirmed and refused from a
partial scan. Filename portability became a dialog (worker
scan, localized issue rows, suggestions, fixable filter,
rename selected / fix-all with live re-validation, one
`RenameBatch` undo step, rescan, copyable report).
`.iso`/`.cpio`/`.deb`/`.a` now open through the Explorer
archive gate. Agent `files.compare_folders` / `files.sync_plan`
/ `files.name_audit` landed read-only (catalog measured 727;
credential-named entries excluded and counted, never named).
Remaining Explorer debt is real-hardware / real-OS proof only
(TESTING_BACKLOG).

## Closed 2026-12-19 (Explorer storage/links/organize/duplicates, chief lane next11)

Audit of unwired core Explorer models found `storage`,
`links`, `organize_plan`, and `dup_detect` with no GUI surface
(`grouping`, `permissions`/`ntfs_acl`, `detail_columns`,
`xattr`, `file_tools` were already wired; ACL editing is
Windows-gated by design, sample preview elsewhere). Storage
analyzer dialog (worker scan, categories/folders/extensions/
largest/stale/age/growth-vs-snapshot), links dialog (create/
inspect/broken-scan/repair/repoint), organize rewired onto
the rules planner (collision policies, diagnostics, token-
bound two-step execution, undo), duplicate finder on a worker
with the detection plan (keeper/name-grouping/gates) shown.
Agent `files.link_scan` read-only (catalog measured 728;
credential-named links/targets excluded and counted).
Remaining Explorer debt is real-hardware / real-OS proof only
(TESTING_BACKLOG), plus `opjournal` recovery UI (journal is
written by batch operations; no journal browser surface yet).

## Closed 2026-12-19 (Explorer operation journal, chief lane next12)

The `opjournal` model is wired end to end: persistent journal
loaded at startup with recovery decode (torn tail counted,
unreadable file disables recording, never overwritten), pruned
to 200 (interrupted transactions exempt), saved atomically.
All undoable GUI actions journal through one `push_undo`
funnel (ops-queue copy/move/trash, renames, organize and
name-audit batches); duplicate-cleanup trash and new-folder
creation journal directly. Batch rename executes through the
explicit-mapping planner with a write-ahead transaction
(persisted before the first rename; failed write-ahead aborts
untouched), step states, and one undo step. Journal
browser/recovery dialog (filters, step detail with live
verdicts, two-step rollback/roll-forward with manual-review
ambiguity, journal undo/redo, prune, reload, copy report);
startup status surfaces interrupted transactions, recovery
never automatic; Ctrl+Z/Y fall through to the journal after
restart and in-memory undo/redo keep journal state in step.
Agent `files.journal_status` read-only (catalog measured 729;
paths/labels never disclosed, credential-named transactions
excluded and counted). Honest non-coverage: chmod (no journal
step kind), OS Recycle Bin/Trash deletes, and sync-apply
(counts-only report) are not journaled. Remaining Explorer
debt is real-hardware / real-OS proof only (TESTING_BACKLOG).
