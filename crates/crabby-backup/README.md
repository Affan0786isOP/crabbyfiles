# Crabby Backup

Local snapshot backup on the Crabby UI engine (own platform / render /
text / theme crates, pure Rust, no C, no frameworks, no webview).
Navy / crab / paper suite styling, Light / Dark / Glass, opaque
dialogs, no emojis.

## What works

Core library (`src/lib.rs`), all exercised by unit tests against real
temp directories:

- **Job model** — name/slug, sources, destination, schedule
  (manual / hourly / daily / weekly, UTC model with `next_after`),
  retention (keep-last-N and/or keep-days), excludes (`*.tmp`, exact
  names), enabled flag. Validation rejects a destination inside a
  source or vice versa.
- **Snapshot manifest** — plain-text `manifest.txt` per snapshot:
  every file's relative path, size, mtime and SHA-256 (foundation's
  audited pure-Rust `crypto::Sha256`), plus an `empty-dir` record
  for each directory holding no backed-up file in its subtree
  (truly empty, nested empties each listed, an empty source root,
  or a directory whose only content was excluded/skipped).
  Readable and diffable in any editor; unsafe paths (`..`,
  absolute), duplicates and empty-dir records contradicting the
  file list are rejected on parse. Manifests written before
  `empty-dir` records existed have none and parse byte-identically
  (same canonical text, so the parent-digest chain is undisturbed);
  the next backup of such a job starts recording empty dirs.
- **Incremental backup** — scan + hash, diff against the previous
  snapshot (added / changed / deleted / unchanged), copy only
  added+changed, hard-link unchanged files from the previous snapshot
  (copy fallback is reported, not hidden). Built in a `.partial-`
  folder and renamed into place, so an interrupted run never looks
  complete. Symlinks are skipped and counted, never followed.
- **Verify** — re-hash every file in a snapshot; reports missing and
  corrupt files by name, recorded empty directories missing from
  `files/`, and unlisted files/directories present there.
- **Restore, plan-first** — `plan_restore` classifies every file
  (copy / overwrite / skip / keep-both-rename / fail) and every
  recorded empty directory (create / already present / blocked)
  before anything is written; identical target files always skip.
  `execute_restore` refuses a plan containing conflicts under the
  fail policy and never deletes anything. A file or symlink
  blocking an empty directory's path (or an ancestor) blocks the
  whole restore under every policy, Overwrite included: making
  room would mean deleting or following it. Selective restore can
  pick empty directories by exact path or prefix, alone or with
  files; compare reports empty-dir additions/removals (a directory
  that gains files leaves the empty set).
- **Encrypted exports** (`src/encryption.rs`) — seal any file (e.g. a
  snapshot archive) as `.crabenc`: PBKDF2-HMAC-SHA256 (600k iterations)
  + HKDF, chunked ChaCha20-Poly1305 AEAD with authenticated header,
  chunk counters and final flag (reorder/truncate/tamper all fail).
  Decryption renames into place only after full authentication, so a
  wrong password never leaves partial plaintext. Snapshot folders
  themselves stay plain (hard-link incrementals); encryption is the
  export layer. No recovery key; PBKDF2 is not memory-hard (Argon2
  needs the ADR 0002 dependency process first).
- **Compare + selective restore** (`src/compare.rs`) — diff any two
  snapshot manifests (added/changed/deleted/unchanged, per-source
  grouping; manifest-deep, Verify is the re-hash check) and plan a
  subset restore by exact paths or source prefixes with a
  bytes/overwrite/conflict estimate and unmatched-selection
  reporting, classified by the same `plan_restore` safety rules.
- **Scheduling decisions + GFS retention** (`src/planning.rs`) —
  `assess_job`/`assess_jobs` classify each job Disabled / Manual /
  NeverRun / Due / Overdue / NotDue from its schedule and last
  *successful* run in the history log, counting missed occurrences
  (capped) with a grace window and a catch-up policy (run once vs
  skip missed; replaying each missed snapshot is deliberately not
  offered). `plan_gfs_retention` thins snapshots by
  daily/weekly/monthly buckets plus keep-last, with a reason per
  kept snapshot; the newest and future-dated snapshots are never
  pruned. Pruning still goes through the existing apply step and
  never runs implicitly.
- **Daemon tick + persisted jobs** (`src/daemon.rs`) — strict
  line-format jobs file (parse fails closed on any malformed
  line), atomic save, per-job lock file, run-due-once for a host
  scheduler (`--daemon-once`). Not an installed OS service.
- **Tamper-evident chain** (`src/integrity.rs`) — each manifest
  records the SHA-256 of its parent manifest's canonical text;
  rewriting or splicing/rolling back a parent snapshot breaks
  the child's link and `verify_chain` reports it. This is not a
  signature: a writer who rewrites every manifest defeats it.
- **History log** — append-only `history.log` per job (backup /
  failed / verified / restored / pruned).
- **Retention pruning** — pure decision function plus an apply step
  that only removes manifest-bearing snapshot folders directly under
  the job's `snapshots/` directory (empty directories inside go
  with the snapshot), never the newest, and never runs implicitly
  during a backup.

Snapshot layout:

```text
<destination>/<job-id>/snapshots/<yyyymmdd-hhmmss>/manifest.txt
<destination>/<job-id>/snapshots/<yyyymmdd-hhmmss>/files/<rel-path>...
<destination>/<job-id>/history.log
```

## GUI

With a jobs file present the window shows **real jobs**: job rows,
detail, last-diff stats and history come from the persisted jobs,
their snapshots and `history.log` on disk, and Back up now /
Verify / Restore plan / Health act on the selected job. Restore
writes to `<destination>/<job-id>-restore` (shown in the plan
dialog before anything is written). Create a job with:

```sh
crabby-backup --add-job Documents --source ~/Documents --destination /media/backup/crabby
# jobs file: $CRABBY_BACKUP_JOBS, else ~/.config/crabby/backup-jobs.txt
# (--jobs <path> overrides; the file is plain text and editable)
crabby-backup --daemon-once ~/.config/crabby/backup-jobs.txt  # host scheduler tick
```

The job list shows three jobs at a time and pages/scrolls past
them: Previous/Next buttons with a `4-6 of 7`-style range label
and scrollbar, mouse wheel over the list, Up/Down, PageUp/PageDown
and Home/End. Selection, detail, history and the action buttons
always act on the selected job, on whichever page it sits.

Without a jobs file the window shows clearly labeled **demo jobs**
(Documents / Photos / Projects); "Run demo backup" performs a real
incremental backup of sample files under the system temp folder
(`crabby-backup-demo/`) and Verify / Restore / Health operate on
that snapshot. A malformed jobs file is reported in the status
line and demo mode is labeled; it is never silently ignored.

```sh
cargo run -p crabby-backup -- --theme light
cargo run -p crabby-backup -- --render out.png
# screenshot QA past page one: CRABBY_BACKUP_RENDER_JOB=4 (index)
cargo run -p crabby-backup -- --once
cargo test -p crabby-backup
```

## Honest limits / not yet

- No OS scheduler registration or installed service: a host
  (shell service, cron, Task Scheduler) must call
  `--daemon-once` periodically. Schedule times are UTC.
- No in-window job editor or folder picker yet: jobs are created
  with `--add-job` or by editing the jobs file.
- No compression, deduplication beyond hard-links, network
  destinations, or progress/cancel UI. Backups run synchronously
  on the UI thread.
- Manifests are unsigned (digest-chained, see above); snapshot
  folders are plain, encryption is the `.crabenc` export layer.
- Hard-links need snapshots on one filesystem; cross-device
  destinations fall back to copying unchanged files (reported).
- Empty-directory records carry no timestamps/permissions: restore
  recreates the directory structure, not directory metadata.
  A directory whose contents were all excluded or skipped
  symlinks is recorded and restored as empty.
- Screenshot PNGs use stored (uncompressed) zlib blocks: correct
  but ~2.6 MB at 1180x760 before palette quantization.

## Agent API

`src/agent.rs` is a semantic agent facade (suite pattern):
default read-only jobs/snapshots/history/verify/restore-plan;
backup/restore/prune control with confirmation. Restore is
two-step (plan is stored inside the facade, executed once,
never agent-fabricated), `Overwrite` restore needs a separate
`can_overwrite` grant, and retention pruning needs a separate
`can_prune` grant. Restore refuses symlink destinations,
out-of-target destinations, and stale plans before writing.
Every control attempt is audited. Library facade only, not a
network endpoint/MCP server, until a suite agent bus with
caller authentication exists.
