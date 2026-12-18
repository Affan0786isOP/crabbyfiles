# Crabby Backup — honest gaps

What exists (all in `crates/crabby-backup`, pure Rust audited
deps only, no C/frameworks/webview, no telemetry, no emojis):
local snapshot jobs with path-aware excludes, content-defined
chunk deduplication, plain-text digest-chained manifests,
symlink/hard-link/empty-dir/dir-metadata preservation, verify
(re-hash), plan-first restore with conflict policies and
manifest cross-checked execution, selective restore, compare,
GFS retention planning, plan-first chunk GC, self-contained
snapshot bundles (`.crabbundle`: manifest + every referenced
chunk/legacy file, hash-verified export/inspect/import,
plan-first, lock-serialized; Leap-3), cross-snapshot
timeline (file version history, deleted-file recovery
candidates, point-in-time listing and restore-to-time
planning, churn, unique-chunk growth and quota forecast,
parent-chain health; Leap-4, wired into the agent facade in
Leap-5 as read-only audited verbs `file_history` /
`deleted_files` / `timeline_search` / `most_changed` /
`storage_forecast`, bounded to 1,000 rows, and completed in
Leap-6 with `churn` / `chain_health` (exact totals, bounded
lists) / `point_in_time` / `restore_to_time_plan` (plan only,
bounded actions, exact counts); GUI wiring and bus
registration are still owed; Leap-7 added the read-only
`--timeline <id>` CLI report — chain health, growth, churn,
most-changed, deleted/recoverable, optional `--timeline-file`
history, `--timeline-at` point-in-time + restore-to-time plan
vs latest, `--timeline-quota` forecast, bounded rows), scheduling due
assessment, daemon tick, per-job inter-process lock with
plan/confirm break, encrypted `.crabenc` exports, in-window job
editor, progress/cancel, en/es/fr/de chrome (195 labels),
strict `--locale`, `--version`, diff detail with moved-file/
kind-change detection plus the `KeepNewer` conflict policy and
restore dry-run report (Leap-9: `--diff`, `--restore-plan
--policy`, agent `diff_snapshots` / `restore_dry_run` read-only
verbs, bus registration still owed; move detection is
manifest-deep, move-plus-edit is delete + add, target free
space is not probed), and restore-drill planning with persisted
per-job drill history (`drill-history.log`, Leap-15:
`--drill-plan` / `--drill-record` CLI + agent cadence from
real records + detail-panel drill row in the GUI; unsigned
local evidence, bus registration still owed),
confirmation-gated agent
verbs (`backup.*`, 17 on the bus) with separate overwrite /
prune / job-management grants. Leap-16: repair execution
(`integrity::execute_repair`, CLI `--repair-plan` /
`--repair-execute <job>:<snapshot>`): lock-held, fresh-plan
intersection only (stale/fabricated actions skipped), donor
bytes re-hashed at copy time, legacy files rewritten
atomically, damaged chunked files healed by restoring
missing/corrupt chunks into the job chunk store from verified
donor bytes (healing every snapshot sharing the chunk),
empty dirs/symlinks recreated (Unix), unlisted content never
deleted, post-repair verify in the report; exit 1 when not
fully repaired. Leap-17 wired it: GUI Repair button
(two-step plan -> Confirm repair, plan bound to the
selected job, healthy/unrecoverable-only snapshots store no
plan) and agent facade verbs `plan_repair` (read-only,
bounded view, stores the plan) / `execute_repair` (control +
confirmation, runs the stored plan once, bounded report);
bus registration in crabby-agent is still chief-batch
shared work. Leap-19: OS service plan (`src/service.rs`,
CLI `--service-plan systemd|launchd|windows
--service-exe <path> --service-jobs <path>`, agent facade
`service_plan`/`local_next_runs`): generated systemd user
unit+timer, launchd agent plist, and Windows Task
Scheduler XML with escaped paths and named install/
uninstall steps — plan only, nothing written/installed/run;
Unix SIGINT/SIGTERM graceful stop for `--daemon-loop`
(handler sets an atomic, loop checks it like the stop file,
a running backup finishes its job; non-Unix says so and
keeps the stop file); local-time schedule evaluation
(`--tz-next <schedule> --tz utc|+05:30|us:-05:00|eu:+01:00`,
fixed offset + US/EU DST rules with gap-shift/overlap
policies). Leap-18: monthly schedule (`monthly <1-31>
HH:MM`, clamped to month end, jobs file + editor + cycle
button), in-process daemon loop (`--daemon-loop` with
`--daemon-ticks` or `--daemon-stop-file`, jobs file
reloaded every tick, malformed file runs nothing that
tick, stop file honoured during sleeps), persisted
per-job failure backoff (`daemon-state.txt`, 5m doubling
to 6h + deterministic jitter, success clears, lock-held
is not a failure, malformed state fails closed, manual
runs ignore it), and agent facade `daemon_status`
(read-only, bounded; bus registration still owed).

Honest limits / not yet:

- **Local only.** No hosted/cloud backup service, no network
  destinations, no compression. A snapshot folder alone is not
  self-contained: move the whole `<job-id>/` folder including
  `chunks/`, or export a `.crabbundle` (one snapshot, not
  encrypted/signed/compressed; parent chain link stays a
  digest reference). Bundle GUI buttons are not wired yet;
  Leap-6 wired the agent verbs (`inspect_bundle` /
  `plan_bundle_import` read-only, `export_bundle` control +
  confirmation and never overwriting, two-step
  `execute_bundle_import` that re-plans and refuses a bundle
  swapped since planning), bus registration still owed.
- **No installed scheduler/service.** A host (shell service,
  cron, Task Scheduler) must start `--daemon-once` ticks or
  the `--daemon-loop` process. Leap-19 generates the exact
  service files/steps for review but still installs
  nothing itself; the user/host runs the steps. Unix
  signals stop the loop gracefully; Windows keeps the stop
  file. Jobs-file schedule times remain UTC; local-time
  evaluation is a stated-zone rule engine (fixed/US/EU
  DST), not a tz database and not host-zone detection, and
  due assessment still runs on the UTC template.
- **Unsigned manifests.** Digest-chained (tamper-evident), not
  signed: a writer who rewrites every manifest defeats the
  chain. Snapshot folders are plain; encryption is the
  `.crabenc` export layer only (PBKDF2-HMAC-SHA256, not
  memory-hard; no recovery key).
- **Dedup is per job.** Two jobs backing up the same content
  each keep their own chunk store. `src/shared_store.rs`
  (BOS refill 2026-12-18) is the pure cross-job planner for
  that gap: per-job inventories (adapted from manifests),
  exact union/saving/reclaim attribution, corrupt-chunk
  (same hash, two lengths) and malformed-input blockers,
  legacy unchunked bytes excluded from the saving, a
  saving-floor verdict, and ordered verify/copy/verify/
  repoint/retire-last steps with a confirmation fingerprint.
  It copies and deletes nothing; executing a migration, GUI
  wiring and bus registration are still owed. Chunk existence is trusted
  by size at ingest; Verify re-hashes every chunk, which is
  where store bit-rot is caught. GC execute is CLI/GUI only,
  deliberately not an agent verb.
- **Metadata limits.** Ownership and xattrs are not recorded;
  directory mtimes are not applied on Windows; hard-link
  detection is Unix-only; non-UTF-8 link targets and special
  files are skipped and counted; setuid/setgid are recorded
  but never applied. Exclude patterns are one list for all of
  a job's sources and match case-sensitively everywhere.
- **GUI limits.** No folder picker (paths typed or AT SetText);
  editor caret is end-of-field only, no selection model;
  cancellation is checked between files, so one huge file
  ingests to completion first. RTL locales are detected but
  the layout is not mirrored. Not verified with a real screen
  reader, real Windows/Mac filesystems, or high-DPI.
- **Agent limits.** Library facade + in-process bus adapter
  only, not a network endpoint; job management is deny-by-
  default on the bus until a host opts in; compare returns
  counts/summary, not full path lists. Leap-2 added the
  `health_all` facade verb, Leap-5 five timeline verbs and
  Leap-6 the remaining four timeline verbs plus four bundle
  verbs (bounded lists/audit); bus wiring for all of them is
  chief-batch shared work, not yet on the bus.
- **Case collisions (Leap-2).** Paths differing only by case,
  Windows reserved device names, and trailing-dot/space
  components are refused at scan and manifest parse, so a
  snapshot restores identically on case-insensitive
  filesystems. Folding is Unicode lowercase, not a full
  NTFS/APFS case table; a pre-Leap-2 snapshot holding such
  paths now fails to parse instead of restoring merged.
- **Not released standalone.** Manifest/listing are generated
  (`apps/backup/`), accent and `.crabenc` association are
  proposals pending owner confirmation, signing/store steps
  need Roshan's approval. No outreach/distribution.
