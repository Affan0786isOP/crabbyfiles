# Crabby Backup (P1)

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
  audited pure-Rust `crypto::Sha256`). Readable and diffable in any
  editor; unsafe paths (`..`, absolute) are rejected on parse.
- **Incremental backup** — scan + hash, diff against the previous
  snapshot (added / changed / deleted / unchanged), copy only
  added+changed, hard-link unchanged files from the previous snapshot
  (copy fallback is reported, not hidden). Built in a `.partial-`
  folder and renamed into place, so an interrupted run never looks
  complete. Symlinks are skipped and counted, never followed.
- **Verify** — re-hash every file in a snapshot; reports missing and
  corrupt files by name.
- **Restore, plan-first** — `plan_restore` classifies every file
  (copy / overwrite / skip / keep-both-rename / fail) before anything
  is written; identical target files always skip. `execute_restore`
  refuses a plan containing conflicts under the fail policy and never
  deletes anything.
- **Encrypted exports** (`src/encryption.rs`) — seal any file (e.g. a
  snapshot archive) as `.crabenc`: PBKDF2-HMAC-SHA256 (600k iterations)
  + HKDF, chunked ChaCha20-Poly1305 AEAD with authenticated header,
  chunk counters and final flag (reorder/truncate/tamper all fail).
  Decryption renames into place only after full authentication, so a
  wrong password never leaves partial plaintext. Snapshot folders
  themselves stay plain (hard-link incrementals); encryption is the
  export layer. No recovery key; PBKDF2 is not memory-hard (Argon2
  needs the ADR 0002 dependency process first).
- **History log**- **Compare + selective restore** (`src/compare.rs`) — diff any two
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
  pruned. Pure planning only — still no daemon, and pruning still
  goes through the existing apply step.
- **History log** — append-only `history.log` per job (backup /
  failed / verified / restored / pruned).
- **Retention pruning** — pure decision function plus an apply step
  that only removes manifest-bearing snapshot folders directly under
  the job's `snapshots/` directory, never the newest, and never runs
  implicitly during a backup.

Snapshot layout:

```text
<destination>/<job-id>/snapshots/<yyyymmdd-hhmmss>/manifest.txt
<destination>/<job-id>/snapshots/<yyyymmdd-hhmmss>/files/<rel-path>...
<destination>/<job-id>/history.log
```

## GUI

`src/main.rs` shows clearly labeled **demo jobs** (Documents / Photos /
Projects) with job detail, last-diff stats and a demo history log.
"Run demo backup" performs a *real* incremental backup of sample files
under the system temp folder (`crabby-backup-demo/`); Verify and the
Restore-plan dialog (opaque, four conflict policies) then operate on
that real snapshot. Nothing outside the temp folder is touched.

```sh
cargo run --manifest-path crates/crabby-backup/Cargo.toml -- --theme light
cargo run --manifest-path crates/crabby-backup/Cargo.toml -- --render out.png
cargo run --manifest-path crates/crabby-backup/Cargo.toml -- --once
cargo test --manifest-path crates/crabby-backup/Cargo.toml
```

## Honest limits / not yet

- This crate is **not yet a workspace member** (own `[workspace]` table
  so parallel suite work does not touch the root `Cargo.toml`/lockfile).
  Integration = drop that table, add to root members.
- Scheduling is a model only — no daemon, no OS scheduler registration,
  times are UTC (no timezone conversion yet).
- No job editor / folder picker, no persisted job list,
  compression, deduplication beyond hard-links, network destinations,
  or progress/cancel UI. Backups run synchronously.
- Hard-links need source snapshots on one filesystem; cross-device
  destinations fall back to copying unchanged files (reported).
- Empty directories are not recorded in the manifest.
- Screenshot PNGs use stored (uncompressed) zlib blocks: correct but
  ~2.6 MB at 1180x760.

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
