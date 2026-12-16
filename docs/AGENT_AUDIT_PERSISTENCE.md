# Agent audit persistence

Status: implemented in `foundation::audit`, wired into the core
agent API (`crates/core/src/agent.rs`) and the suite bus / MCP host
(`crates/crabby-agent`). The per-app agent facades still keep
in-memory audit rings; they can adopt the same module (see
"Adoption" below) without new dependencies.

## Why

Before this, every audit trail in the suite was in-memory only, or
(in the core agent and the bus) mirrored to a JSON-lines file with
best-effort appends: sequence numbers reset each session, sink
failures were silently swallowed, there was no hash chain or fsync,
and deleting the tail of the file was undetectable. An audit log
that the audited agent — or a crash — can quietly rewrite is a
diary, not evidence.

## Shared home

`crates/foundation/src/audit.rs`. Foundation is the lowest crate in
the workspace (41 crates depend on it, including `crabby-core` and
transitively `crabby-agent`), and it already wraps the audited
pure-Rust SHA-256 and the OS randomness source (ADR 0002), so the
log needs no new external dependency and no dependency cycle. A
new crate would have added a workspace member for one module; the
bus and core both reach foundation already.

## Format

One JSON object per line (JSONL), UTF-8, `\n`-terminated:

```json
{"v":1,"seq":42,"ts":1765838400,"session":"<32 hex>","actor":"agent","action":"files.copy","outcome":"completed","detail":"Copy a -> b [/path/a, /path/b]","prev":"<64 hex>","hash":"<64 hex>"}
```

- `seq` — monotonic across sessions, recovered from the verified
  tail on open. Never resets, never reuses.
- `ts` — caller-supplied Unix seconds (hosts pass their clock;
  ordering comes from `seq`, not the clock).
- `session` — 16 random bytes (hex) per open handle, so entries
  from different processes are distinguishable in one trail.
- `actor` / `action` / `outcome` / `detail` — caller fields, length
  capped (256 / 256 / 64 / 2048 bytes; overlong values are
  truncated with a ` [truncated]` marker, counted inside the cap).
- `prev` — hash of the previous entry; all-zero for the genesis
  entry (`seq` 1), or the prior segment's head after rotation.
- `hash` — SHA-256 over a canonical encoding: the domain separator
  `crabby-audit-v1`, the raw `prev` bytes, `seq` and `ts` as
  fixed-width big-endian integers, then each string field as a
  `u32` big-endian length prefix plus its bytes. Length prefixes
  make field boundaries unambiguous.

### Head anchor

Beside the log, `<log>.head` holds one JSON object:

```json
{"v":1,"seq":42,"head":"<64 hex>"}
```

It is rewritten after every append: write a fresh temp file in the
same directory (`0600`), fsync it, rename over the anchor, fsync
the directory. The log entry is fsynced *before* the anchor moves,
so the anchor never names an entry that is not durable.

### Rotation

When an append would push the segment past `max_bytes` (default
16 MiB; `0` disables), the segment is archived by rename to
`<log>.<last_seq>.archive` (`.1`, `.2`, … on collision) and a new
segment starts. Its first entry has action `audit.rotate`, detail
`prior_seq=N prior_head=<hex>`, and `prev` set to the prior head,
so the chain is continuous across segments and each archive's head
is committed by the next segment. `seq` continues; the rotation
entry consumes one sequence number.

The new segment is staged at `<log>.new` and fsynced before either
rename, so a crash mid-rotation leaves a recoverable state that
open resolves (staging beside an intact log is discarded; staging
with the log already archived is moved into place and verified).
Archives are never deleted by this module — retention is operator
policy. Verify an archive standalone with
`foundation::audit::verify_file(path, None)` (chain only; its head
is anchored by the next segment's rotation entry).

## Semantics

- **Open verifies everything.** The full chain and the anchor are
  checked before the handle is returned. Corruption, truncation,
  a missing/malformed anchor for a non-empty log, a symlinked log
  or anchor path, or a second live handle (advisory exclusive file
  lock) all fail the open. Hosts therefore fail at startup, not on
  first append.
- **Crash windows recover; tampering does not.** An anchor *behind*
  a chain-valid log by **at most one entry**
  (`MAX_ANCHOR_RECOVERY_LAG`) — the crash between log fsync and
  anchor rename, after which the poisoned handle cannot append
  further — is re-anchored on open. A larger lag is not a crash
  window this writer can produce; it is entries appended without
  anchoring (the chain hash has no secret, so they can be forged
  chain-valid), and open refuses rather than laundering them into
  the trusted anchor. A torn final line (crash mid-append) is
  truncated on open only if the anchor does not cover it and it is
  no larger than one stored line could be, and the recovery is
  surfaced via `recovered_torn_tail()`. A torn tail *combined
  with* an anchor-behind complete entry is refused: no single
  crash produces both, and recovering would truncate one foreign
  append while re-anchoring (legitimizing) the other. An anchor
  *ahead* of the log is truncation and is refused. Strict
  verification (`verify()` / `verify_file`) never discards bytes
  and requires the anchor to match the head exactly.
- **Append is durable before it returns** (fsync on by default;
  `AuditConfig::fsync = false` is for tests/ephemeral hosts only).
  Every error is returned to the caller — nothing is swallowed.
  After a failed append the handle is poisoned: further appends
  error until the log is reopened and re-verified.
- **Foreign writes are detected.** Append checks the file size
  against the handle's tracked size, so a writer ignoring the
  advisory lock produces `ConcurrentModification`, not a silently
  forked chain.
- **Permissions.** Files are created `0600` on Unix (with
  `O_NOFOLLOW` for the final component); a pre-existing wider file
  is tightened to `0600` on open. Windows has no std equivalent
  for either, so there the symlink pre-check is best-effort and
  ACLs are the operator's responsibility (documented limit).
- **Legacy files are refused.** Pre-chain JSON-lines audit files
  do not parse as chained entries; open fails with a message
  telling the operator to move the old file aside. Silently
  chaining onto an untrusted history would launder it.

### Caller wiring (fail closed)

- Core agent: `AgentPolicy::with_audit_file` opens the log in
  `Agent::new` (the file must still lie outside every granted
  root). A sink failure during `plan` is the call's error; during
  `execute` the mutation has already happened, so the failure is
  sticky (`Agent::audit_sink_error`) and all further plan/execute
  calls refuse until the host rebuilds the agent (gate refusals
  themselves are not recorded — the sink is broken; the sticky
  error is the record). In-memory entries
  are kept as a 4096-entry ring for UI; `hash: None` marks the one
  entry that failed to persist.
- Bus: `Registry::set_audit_file` opens/verifies immediately and
  returns setup errors. `HostOptions::build_registry` first
  validates the audit file (and its `.head`/`.lock`/`.new`
  sidecars) against every granted root — file roots plus export/
  archive roots — with the core's
  `validate_audit_file_outside_roots`, so a root containing the
  trail (e.g. `--root-rw $HOME` with the default per-user audit
  file) refuses startup instead of handing the agent its own
  audit log through `files.*`. A sink failure is sticky
  (`Registry::audit_sink_error`) and gates `call`/`undo` (a granted `bus.audit` read of
  the in-memory ring still works; it is a sensitive,
  own-entries-only read, never a zero-grant one). Same in-memory ring.
- MCP host (`crabby-agent-mcp`): persistent by default at the
  per-user location (`$XDG_DATA_HOME/crabby-agent/audit.jsonl`,
  `~/.local/share/crabby-agent/audit.jsonl`,
  `~/Library/Application Support/CrabbyAgent/audit.jsonl`, or
  `%LOCALAPPDATA%\CrabbyAgent\audit.jsonl`), `--audit-file FILE`
  overrides, `--no-audit-file` opts out explicitly. A log that
  fails verification refuses startup.

## Threat model

In scope — detected, assuming the verifier and the anchor are
intact:

- Editing, deleting, or reordering any stored entry (hash chain +
  sequence continuity).
- Truncating the tail, or replacing the log with a shorter/older
  copy (anchor ahead of log).
- Appending entries without anchoring (anchor behind by more
  than the one-entry crash window is refused at open, not
  re-anchored), or deleting the anchor (anchor/log disagreement;
  missing anchor refused). One forged entry appended to the log
  alone is indistinguishable from the crash window and is the
  residual bound.
- Planting a symlink to redirect the trail (refused; `O_NOFOLLOW`
  on Unix).
- A second cooperating process writing concurrently (lock refusal)
  and a non-cooperating one (size check).
- Crash/power loss mid-append or mid-rotation (fsync ordering,
  torn-tail and staging recovery).

Out of scope — not detected, by design or by limit:

- **Rewriting log and anchor consistently.** The anchor is a local
  file; anyone who can write both can forge a self-consistent
  trail (the chain has no secret key). This is the fundamental
  limit of local anchoring. Mitigations available today: keep the
  log outside agent-writable roots (enforced for the core agent),
  `0600` permissions, and record `audit_head()` externally
  (another machine, a ticket, a signed note) — any later rewrite
  then disagrees with the recorded head. External anchoring
  (append-only remote sink, transparency log, periodic signed
  head publication) is future work.
- **Deleting both files.** Absence of a trail is visible only if
  the host expects one; the MCP host recreates an empty log, which
  is why external head recording matters for high-assurance use.
- **A compromised host process** that simply does not call the
  audit API, or a hostile local process racing path swaps beyond
  the final-component `O_NOFOLLOW` (parent-directory TOCTOU).
- **Clock lies.** `ts` is host-supplied; `seq` is the ordering.

## Privacy

Audit entries record actor, action, outcome, and detail. Detail
must never contain file contents, credentials, or secrets. Paths
are part of the trail (they are what the agent touched). Query
text is recorded by length only: the core agent rebuilds search
details as `Search under <root> (query N chars)`, and the bus
replaces search-action details with their length. Hosts adopting
this log for new action types must apply the same rule to any
free-text argument (search queries, message bodies, clipboard
contents): record that it happened and how big it was, not what it
said. The log itself is sensitive metadata — hence `0600`, and
hence keeping it outside agent-readable roots where the host can.

## Adoption

Per-app facades (security center, firewall, recovery, settings
applets, …) still keep in-memory, sometimes hash-chained, rings.
To persist one: open a `PersistentAuditLog` at a host-chosen path
outside agent-writable areas, append on every recorded attempt,
surface `AuditError` to the caller instead of dropping it, keep
the in-memory ring for UI, and gate further mutations on a sticky
sink error the way the core agent and bus do. Do not invent a
second on-disk format per app.
