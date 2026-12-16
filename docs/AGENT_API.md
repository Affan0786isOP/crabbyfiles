# CrabbyFiles Agent Semantic API

A safe, typed API for agents — AI assistants, scripts, and plugins — to
work with files through CrabbyFiles semantics instead of raw filesystem
access. Implemented in `crates/core/src/agent.rs` (`crabby_core::agent`),
with a runnable demo in `crates/core/examples/agent_api.rs`:

```sh
cargo run -p crabby-core --example agent_api
```

For the unified suite-wide registry with MCP (stdio) and local
IPC transports, see [AGENT_BUS.md](AGENT_BUS.md)
(`crates/crabby-agent`); this document covers the file-action
policy layer underneath it.

## Why a semantic API

Giving an agent a shell or raw paths means trusting it with everything
the user can do. This API inverts that: the host grants specific roots
with specific access, the agent submits typed requests, and every
request is validated, bounded, audited, and (for mutations) undoable.

## Model

- **`AgentPolicy`** — the grant. Roots with `Access::Deny`, `Access::ReadOnly`, or
  `Access::ReadWrite`, plus separate opt-ins for trash and content
  search, plus caps (listing size, search walk, copy bytes/files, read
  size) and an optional JSON-lines audit file.
- **`Agent`** — one session per requesting agent, created with an actor
  name (recorded in the audit log), a policy, and a trash directory.
- **`AgentRequest` / `AgentResponse`** — typed verbs and results:
  `List`, `Stat`, `Search`, `ReadText`, `Copy`, `Move`, `Rename`,
  `CreateDir`, `Trash`, `Undo`, `Redo`.
- **`Agent::plan(&request)`** — full validation plus a human-readable
  description of the effect, without mutating anything. Show this in
  an approval prompt, then `execute` the same request.
- **`Agent::execute(request)`** — validate and run. Every attempt is
  audited, including denials and dry runs.

```rust
use crabby_core::{Access, Agent, AgentConflict, AgentPolicy, AgentRequest};

let policy = AgentPolicy::read_write("/home/user/Documents")
    .grant("/home/user/Documents/Vault", Access::ReadOnly) // nested restriction
    .with_trash(true)
    .with_audit_file("/home/user/.crabbyfiles/agent-audit.jsonl");
let mut agent = Agent::new("assistant", policy, "/home/user/.crabbyfiles/agent-trash")?;

let request = AgentRequest::Copy {
    src: "/home/user/Documents/report.pdf".into(),
    dest: "/home/user/Documents/Archive/report.pdf".into(),
    conflict: AgentConflict::Fail,
};
let plan = agent.plan(&request)?;      // "Copy ... -> ..." for approval UI
let response = agent.execute(request)?; // audited, undoable
agent.execute(AgentRequest::Undo)?;     // copy is trashed, not deleted
```

## Safety guarantees

| Threat | Guarantee |
| --- | --- |
| Agent wanders the filesystem | Deny by default: canonical paths must lie inside a granted root. No roots, no access. |
| `..` traversal, symlinked parents | Destinations are resolved via the canonical parent; sources are canonicalized. Escapes resolve outside the root and are denied. |
| Symlink inside a copied folder points outside | Copy/move/trash preflight walks the tree and denies any descendant symlink whose target leaves the roots; directory symlinks are refused outright. Search never returns or content-matches an escaping symlink. Undo/redo re-validate recorded paths canonically, so a parent swapped for an escaping symlink after the mutation is refused. |
| Read-only area gets modified | Read-only roots deny every mutation. When roots nest, the longest matching root wins, so a read-only subfolder inside a read-write root stays read-only. |
| Accidental or malicious deletion | There is **no permanent-delete verb** and **no overwrite conflict policy** (`AgentConflict` has no `Overwrite` variant). The only deletion is `Trash`, which needs its own grant. |
| Agent deletes/moves the granted root | Roots themselves can never be moved, renamed, or trashed. Copy/move into itself is rejected. |
| Runaway work | Policy caps on listing/search results, search walk size, copy bytes/files, and read size, checked before the operation runs. |
| Privacy leak via search | Name search is covered by a read grant; `content:` phrases read file bodies and need the separate `allow_content_search` grant. Hidden files are excluded unless explicitly requested, and hidden/symlinked directories are never descended into. |
| "What did the agent do?" | Append-only audit log (in memory and optionally JSON lines on disk): sequence, time, actor, request kind, paths, outcome (`completed` / `denied` / `failed` / `dry_run`), detail. |
| Mistakes | Every mutation records an inverse. Undo of a copy trashes the copy; undo of trash restores the original path; a failed undo keeps its record so it can be retried. Redo is supported until the next new mutation. |

Destination parents must already exist — agents create folders
explicitly with `CreateDir`, so a typo cannot silently sprout a tree.
Rename takes a bare file name, never a path. The trash directory and
audit file must lie outside every granted root — `Agent::new` rejects
overlap instead of trusting the host to remember — and the audit log
is opened and fully verified at construction, so a corrupt,
truncated, symlinked, or unwritable sink fails there rather than
silently dropping appends. A sink failure mid-session is sticky
(`agent.audit_sink_error()`) and gates further work. `ReadText` reads at most cap+1 bytes (regular files
only), so the read cap bounds memory, not just the returned string.

## Audit format

With `with_audit_file` set, the trail is a persistent append-only
log: one JSON object per line, hash-chained to its predecessor,
fsynced on append, with a `<file>.head` anchor that makes tail
truncation detectable and a sequence that continues across
sessions. Keep the file (and its anchor) and the trash directory
**outside** the granted roots so the agent cannot tamper with its
own trail. Full format, threat model, and privacy rules:
`docs/AGENT_AUDIT_PERSISTENCE.md`.

`agent.audit_log()` returns this session's records in memory (a
bounded ring; each carries the persisted entry's `hash` when one
was written); `agent.audit_jsonl()` renders them as JSON lines.

## Confirmation is the host's job (for now)

`plan()` is advisory: `execute()` does not require a prior plan, an
approval token, or proof that the executed request is the one the user
approved. A host that needs user confirmation must gate the `execute`
call itself and pass exactly the approved request. A future
`require_confirmation` policy with single-use, request-bound approval
tokens (hash of the canonical request + expiry) would let the core
enforce this; until then, never expose bare `execute` to an
untrusted caller and call it "confirmed".

## MCP adapter: not yet implemented

There is currently **no MCP (Model Context Protocol) server, JSON-RPC
transport, or tool-schema layer** — the API is in-process Rust only,
and nothing in the app constructs an `Agent` yet. An adapter should be
a thin, host-owned shell over this API:

- stdio JSON-RPC (`initialize`, `tools/list`, `tools/call`) mapping
  1:1 onto `AgentRequest` variants, with JSON schemas generated from
  the same definitions so they cannot drift;
- roots, trash, audit file, and grants come from host configuration /
  user consent UI, **never** from MCP client arguments;
- mutations go through `plan()` + user approval (MCP elicitation or
  host UI) before `execute`, per the confirmation note above;
- `AgentError` variants map to structured tool errors (`OutsideRoot`
  and `PermissionDenied` are final, not retryable);
- no new verbs in the adapter: if it is not an `AgentRequest`, the
  adapter must not invent it (especially no permanent delete, no
  overwrite, no shell).

## Limits and non-goals

- **Not an OS sandbox.** In-process code with direct filesystem access
  can bypass this API. It constrains a *requesting* agent whose only
  surface is these requests.
- **TOCTOU.** Validation and execution are not atomic; a hostile local
  process racing symlink swaps between check and use is out of scope.
- **No arbitrary writes.** There is no "write file contents" verb yet;
  copy/move/rename/create-dir/trash cover file organization. A future
  write verb should be create-new-only (never overwrite) with its own
  grant and size cap.
- **One session, serialized.** `Agent` is not `Sync`; drive it from one
  thread/task so audit sequence and undo stay coherent.
- **Audit is not tamper-evident.** Records are append-only by
  convention: no hash chain, signature, fsync, or write-ahead entry
  (a crash mid-mutation can leave an effect with no record), sequence
  numbers restart per session, and the actor name is an unauthenticated
  host-supplied string. Treat the log as a review trail, not proof.
- **Deny carve-outs, sensitive names, quotas.** `Access::Deny`
  carves a no-access subfolder out of a broader grant (unreadable and
  invisible in list/search; ancestors containing it cannot be
  copied/moved/trashed). Credential-named files (`.env`, `*.pem`,
  `id_rsa*`, ...) are denied by default even under a grant — host
  override `with_sensitive_read(true)` — and Windows-unsafe names
  (ADS colons, reserved device names) are rejected on all platforms.
  Sessions have request/mutation quotas and optional grant expiry
  (`with_quota` / `with_expiry`). See
  `docs/AGENT_SECURITY_MODEL.md`. There is still no per-verb grant
  beyond trash/content-search/sensitive-read.
- Paths in responses are canonical (symlinks resolved).

## Host integration guidance

1. Grant the narrowest roots that fit the task; prefer read-only, add
   trash/content grants only when needed.
2. For mutations, call `plan()` first and surface `plan.description`
   for approval when the user has not pre-authorized the agent.
3. Treat `AgentError::PermissionDenied` / `OutsideRoot` as final for
   that request — surface them to the agent so it can re-plan instead
   of retrying.
4. Keep the audit file and trash outside granted roots, and review the
   audit log the way you would review shell history.

## Suite app facades

The same pattern — explicit permissions, confirmation for control
actions, an audit entry for every control attempt and sensitive
read — is implemented as a library facade (`src/agent.rs`,
`AgentApi` with an `actions()` catalog) in the suite apps:
Calculator, Clipboard, Clock, Paint, Browser, Mail, Calendar,
Notes, Media, PDF, Archive, Backup, Store, Shell, Terminal,
Task Manager, Text Editor and Image Viewer. Sensitive surfaces
get their own default-off grant and audited reads: clipboard
sensitive entries, browser history, mail/note/document bodies,
calendar descriptions/attendees, terminal screen text, process
command lines, EXIF (GPS behind a further grant). Audit details
carry ids, names and counts, never sensitive content.
Destructive or outward acts always require explicit confirmation
even when the host disabled it for ordinary control: erasing
browsing data, deleting a calendar series (no trash), queueing
mail to the Outbox, terminal execution (separate `can_execute`
grant, argv-only, shells/interpreters refused), process killing
(separate `can_kill` grant, exact pid+name match, PID 0/1 and
kernel threads refused), saving documents (save-as never
overwrites). Permanent deletion is not an agent verb anywhere
(trash only), permission-changing settings are never delegable,
and verbs whose machinery does not exist yet are listed in
`actions()` as unavailable with the reason instead of faking
success.

Transport: the suite agent bus (`crates/crabby-agent`, see
`docs/AGENT_BUS.md`) exposes a unified registry over MCP stdio
and authenticated Unix-socket IPC with deny-by-default grants,
confirmation the client cannot self-approve, dry-run plans,
audit and undo. Per-app facades above are library APIs; wiring
each into the bus registry is incremental work, and the
transport must not become a way around their gates.
