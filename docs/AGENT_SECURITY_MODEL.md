# Crabby agent security model

Snapshot: branch `feat/agent-types` on main `15dc75b`. Companion:
`docs/AGENT_API_MATRIX.md` (coverage), `docs/AGENT_API.md` (file API
guide), `docs/AGENT_BUS.md` (bus/MCP operator guide),
`docs/AGENT_PERMISSIONS_SECURITY_AUDIT_2026-12-15.md` (audit findings).

## Shared vocabulary (`crabby-agent-types`)

One zero-dependency crate below every facade holds the types the
facades used to redefine locally. It is a new crate rather than part
of `crabby-agent` because the bus depends on `crabby-core` and the
app facades — types the facades use cannot live in the bus without a
dependency cycle.

- `PermissionLevel` — `Deny < ReadOnly < ReadWrite < Operator <
  Admin`. `Deny` is an explicit carve-out that beats a broader grant
  under longest-match root resolution.
- `AgentPermissions` — `can_read` / `can_read_sensitive` /
  `can_control` / `require_confirmation`; read-only by default.
  Sensitive reads (note bodies, clipboard secrets, credential files)
  are a separate grant from ordinary reads.
- `ActionInfo` — catalog entry (name, description, allowed,
  confirmation, reason, mutates, level).
- `Plan` + `Confirmation` — dry-run description for a host approval
  prompt, and the confirmation gate state. Plan descriptions are for
  the human approver; audit trails record action + paths, never
  free-text descriptions that can embed query text.
- `AuditEntry` / `AuditOutcome` — append-only record (seq, time,
  actor, action, target, paths, outcome, ok, detail, undo note).
  JSONL keys keep the historical `unix_time`/`kind` spelling.
- `AgentError` — shared taxonomy with stable `code()` strings for
  transports; `is_denial()` separates policy refusals from failures.
- `SessionQuota` — per-session request/mutation caps + grant expiry.
- `is_sensitive_file_name` / `windows_unsafe_name_reason` — name
  checks file-touching facades apply on all platforms.

Migrated so far (re-exported under historical names, no behavior
change): `core` (`Access`, `AgentPlan`, `AuditEntry`, `AuditOutcome`,
`AgentError`), `crabby-calculator`, `crabby-notes` (body grant is now
`can_read_sensitive`), `crabby-devmgr` (`Permission`, audit
projection `to_shared`, `ActionError -> AgentError`).

### Migration recipe for the remaining facades

1. Add `crabby-agent-types = { path = "../crabby-agent-types" }`.
2. Delete the local `AgentPermissions`/`AuditEntry`/`ActionInfo`
   definitions; `pub use crabby_agent_types::{...};` so the crate's
   public names do not change.
3. Rename any facade-specific sensitive-read field to
   `can_read_sensitive`; construct audit entries with
   `AuditEntry::new(at, action, detail, ok, undo_note)` and catalog
   entries with `ActionInfo::new(...)` (+ `.mutating(level)`).
4. Struct-literal callers add `..AgentPermissions::default()`.
5. Facades with a `Permission` enum alias it to `PermissionLevel`
   if the variants order the same way; otherwise map at the boundary
   and add `to_shared()` audit projection + error conversion like
   devmgr.
6. Run the facade's tests plus `crabby-agent` (bus) tests.

## File facade (`core::agent`) enforcement

- **Deny by default, longest match wins.** No roots = no access.
  Canonical paths only; `..` and escaping symlinks denied, including
  symlinks inside copied/moved/trashed trees. Nested roots refine
  broader ones, including `Access::Deny` carve-outs: denied subtrees
  are unreadable, invisible in listings/search, and block
  copy/move/trash of any ancestor tree containing them.
- **Grant boundaries cannot be relocated.** Moving, renaming, or
  trashing an ancestor of a nested root is denied (it would move the
  protected vault/carve-out with it); roots themselves likewise.
- **Sensitive names denied by default.** `.env*`, `*.pem`, `*.key`,
  `id_rsa*`/`id_ed25519*` (not `.pub`), `credentials*`, `.npmrc`,
  keystores, etc. are denied for read/stat/copy/move/rename and
  hidden from list/search (content search included), even under a
  read/write grant. Copy/rename laundering to a benign name and
  planting a credential name are both denied — including through
  a tree: a credential-named descendant, or a benign-named
  symlink whose target is credential-named (`notes.txt -> ../.env`
  inside a copied folder), blocks copy/move and is invisible to
  list/search, so the secret cannot be materialized or probed
  under the link's name. Host override:
  `AgentPolicy::with_sensitive_read(true)`. Trash of a sensitive
  file (or a tree containing one) stays allowed (undoable,
  exposes nothing). This is a denylist, not a proof — real
  secrets also belong behind `Deny` roots.
- **Windows-unsafe names rejected everywhere.** ADS colons
  (`file.txt:stream`), reserved device names (`CON`, `COM1`, ...),
  trailing dot/space, and illegal characters are refused for
  existing-path access, destinations, renames, and tree descendants
  on Linux/macOS too, so a grant cannot plant or read names that
  become stream/device aliases on Windows.
- **Bounded work.** Per-request caps on listing/search entries,
  search walk, read bytes, copy files/bytes (checked before running).
- **Session quota + expiry.** Default 100k requests / 10k mutations
  per session (plans count; refused mutation-cap probes still charge
  a request), optional `with_expiry(unix)`. Hosts can tighten via
  `with_quota` or opt out with `SessionQuota::unlimited()`.
- **Audit.** Every attempt (allowed, denied, dry-run, failed,
  quota-refused) is recorded with actor/action/paths/outcome;
  search query text never enters the trail. In-memory retention is
  capped (default 10k entries, oldest dropped, `seq` monotonic);
  the optional JSONL sink still receives every entry and must live
  outside granted roots (enforced), as must the trash directory.
- **Undo/redo.** Every mutation records an inverse; undo of a copy
  trashes it. Undo/redo re-validate recorded paths canonically
  before touching them.
- **No destructive verbs.** No permanent delete, no overwrite
  conflict policy, trash needs its own grant.

## Bus / MCP (`crabby-agent`)

Registry with deny-by-default action grants, host confirmation
prompts, dry-run plans, audit log, and undo ids; exposed via MCP
over stdio and authenticated local IPC. No network listener.
Registered apps today: the full suite (catalog 414 at Leap 4).
File actions inherit the core policy above (roots,
sensitive-name denial, quota). `search.query` is sensitive
(not `readonly`): its file results are scoped to the host's
granted roots with `Deny` carve-outs excluded, credential-named
and symlinked entries skipped, and the OS installed-apps
inventory appears only under the host flag
`--allow-search-installed-apps`; clipboard stays unwired.

## Residual risks / not yet done

- **Caller-asserted confirmation in library facades.** Per-app
  facades take `confirmed: bool` from the caller; only the bus/host
  prompt makes confirmation meaningful. Never expose a facade
  directly to an untrusted caller without a host gate.
- **Quotas/expiry only in some facades.** File facade, search
  facade (`SessionQuota` on query/execute/undo, capped query/
  limit/audit) and Security Center scope grants (per-scope
  expiry, persisted, denied at/after expiry) enforce them;
  other facades still have per-call bounds only.
- **Plugin grants.** WASM plugin consent is deny-by-default with a
  first-run prompt, but grants are not yet bound to a code hash with
  re-prompt on change (audit finding; not addressed here).
- **TOCTOU.** Validation and execution are not atomic; a hostile
  local process racing symlink swaps is out of scope (documented
  non-goal). Windows junctions/reparse points rely on
  `canonicalize` resolution and have no dedicated Windows test yet.
- **Denylist limits.** Sensitive-name checks are name-based; a
  secret in `notes.txt` is readable under a read grant. `Deny`
  roots are the strong tool.
- **Audit sink is best-effort.** A failed JSONL append does not fail
  the request; the in-memory log is authoritative per session.
- **No caller authentication in library facades.** Actor names are
  labels. Authentication exists only at the bus IPC layer.
- **Most facades unregistered on the bus** and most still define
  local types (see matrix); migration recipe above.
