# Crabby Notes sync design

Status: core logic implemented in `src/sync.rs` (manifest, hashing,
vector clocks, three-way merge planner, blob dedupe) and unit-tested.
The folder transport is wired (`src/transport.rs`, GUI Library panel + `--sync-folder`); this document is the contract any further transport
must implement. Nothing here claims a live sync service exists.

## Goals

Local-first: the store file remains the source of truth, sync is an
exchange of manifests + content-addressed blobs that works over a
dumb transport (a synced folder, WebDAV, S3-compatible bucket, or a
future Crabby relay). No server-side database, no account required
for folder/WebDAV, and a second device can join by pointing at the
same location.

## Identity

Local note ids are `u64`s allocated per device and collide across
devices. Sync identity is a stable `sync_id`, minted as
`<device-id>-<local-id>` the first time a note syncs and carried
with the note thereafter (persisted in the store and in markdown
export front matter, so export/import does not fork identity).
Device ids are random, generated once, stored in settings; they are
not user-identifying and appear in conflict-copy names only.

## Data exchanged

- **Manifest** (`crabby-notes-sync-manifest v1`, line-oriented like
  the store file): per note — sync_id, SHA-256 of canonical content
  (title, body, notebook *name*, sorted tags, lifecycle flags,
  attachment hashes; length-prefixed fields), updated_at, tombstone
  flag, vector clock, attachment SHA-256s.
- **Blobs**: note content and attachments addressed by SHA-256.
  Attachments already carry hashes in the model. Unchanged content
  is never re-uploaded; identical attachments across notes upload
  once (`blobs_to_upload`).
- **Base manifest**: each device keeps the manifest as of its last
  successful sync. That is what makes the merge three-way instead
  of timestamp guessing.

## Merge rules (implemented in `plan_merge`)

| base→local | base→remote | result |
|---|---|---|
| unchanged | unchanged | unchanged |
| changed | unchanged | push (or push-delete) |
| unchanged | changed | pull (or pull-delete) |
| changed | changed, same hash | converged; merge vector clocks |
| changed | changed, different | **conflict: keep both** |
| deleted | edited (or vice versa) | **conflict: keep both** |

Conflicts never resolve by last-writer-wins: wall clocks lie and a
note is user data. The remote version lands as a deterministic
conflict copy, `Title (conflict from <device> <date>)`, the local
version keeps the sync_id, and the user merges by hand (revision
history + line diff already exist for exactly this). Vector clocks
order causality and detect concurrency; they do not pick winners.

Deletes are tombstone records retained 90 days
(`TOMBSTONE_RETENTION_DAYS`) so a device that was offline for a
month still learns about the deletion instead of resurrecting the
note. After retention, a still-absent note is simply unknown.

## Transport contract (to implement)

1. Fetch remote manifest (conditional GET / ETag where available).
2. `plan_merge(base, local, remote)`; upload push blobs, then the
   new manifest last (manifest is the commit point; a crash before
   it leaves orphan blobs, which are harmless and deduped later).
3. Download pull blobs, verify SHA-256 before applying, apply
   pulls/deletes/conflict copies, then store the new base manifest.
4. Conditional writes (If-Match on the manifest ETag) so two
   devices syncing simultaneously get a retry, not a lost update —
   same discipline as the CalDAV planner in crabby-calendar.

## Encryption

Optional and transport-layer: seal blobs and the manifest with the
backup crate's `.crabenc` format (PBKDF2-HMAC-SHA256 +
ChaCha20-Poly1305) under a user password. The merge logic works on
hashes and is unaffected. Honest trade-off: even encrypted, a
server sees object sizes and timing; unencrypted, it sees note
titles in the manifest only if we put them there — we do not
(manifests carry hashes, not titles; titles are needed only
locally for conflict naming).

## Not in scope / open questions

- Real-time collaborative editing (CRDT text) — notes are
  single-author documents; conflict copies are the honest answer.
- Notebook rename propagation is by name in the content hash, so a
  rename looks like an edit to every note in it. Acceptable for v1;
  a notebook sync_id is the v2 fix if it hurts.
- Revision history does not sync in v1 (current content only);
  syncing revisions is additive later since they are content too.
