# CrabbyFiles Agent Semantic API

A safe, typed API for agents — AI assistants, scripts, and plugins — to
work with files through CrabbyFiles semantics instead of raw filesystem
access. Implemented in `crates/core/src/agent.rs` (`crabby_core::agent`),
with a runnable demo in `crates/core/examples/agent_api.rs`:

```sh
cargo run -p crabby-core --example agent_api
```

## Why a semantic API

Giving an agent a shell or raw paths means trusting it with everything
the user can do. This API inverts that: the host grants specific roots
with specific access, the agent submits typed requests, and every
request is validated, bounded, audited, and (for mutations) undoable.

## Model

- **`AgentPolicy`** — the grant. Roots with `Access::ReadOnly` or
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
| Symlink inside a copied folder points outside | Copy preflight walks the tree and denies any descendant symlink whose target leaves the roots; directory symlinks are refused outright. |
| Read-only area gets modified | Read-only roots deny every mutation. When roots nest, the longest matching root wins, so a read-only subfolder inside a read-write root stays read-only. |
| Accidental or malicious deletion | There is **no permanent-delete verb** and **no overwrite conflict policy** (`AgentConflict` has no `Overwrite` variant). The only deletion is `Trash`, which needs its own grant. |
| Agent deletes/moves the granted root | Roots themselves can never be moved, renamed, or trashed. Copy/move into itself is rejected. |
| Runaway work | Policy caps on listing/search results, search walk size, copy bytes/files, and read size, checked before the operation runs. |
| Privacy leak via search | Name search is covered by a read grant; `content:` phrases read file bodies and need the separate `allow_content_search` grant. Hidden files are excluded unless explicitly requested, and hidden/symlinked directories are never descended into. |
| "What did the agent do?" | Append-only audit log (in memory and optionally JSON lines on disk): sequence, time, actor, request kind, paths, outcome (`completed` / `denied` / `failed` / `dry_run`), detail. |
| Mistakes | Every mutation records an inverse. Undo of a copy trashes the copy; undo of trash restores the original path; a failed undo keeps its record so it can be retried. Redo is supported until the next new mutation. |

Destination parents must already exist — agents create folders
explicitly with `CreateDir`, so a typo cannot silently sprout a tree.
Rename takes a bare file name, never a path.

## Audit format

One JSON object per line when `with_audit_file` is set (keep the file
and the trash directory **outside** the granted roots so the agent
cannot tamper with its own trail):

```json
{"seq":3,"unix_time":1766000000,"actor":"assistant","kind":"trash","paths":["/home/user/Documents/old.txt"],"outcome":"completed","detail":"ok"}
```

`agent.audit_log()` returns the same records in memory;
`agent.audit_jsonl()` renders them as JSON lines.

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

## Suite app facades (Terminal, Task Manager, Text Editor, Image Viewer)

The same pattern — explicit permissions, confirmation for control
actions, an audit entry for every control attempt and sensitive
read — is implemented as a library facade (`src/agent.rs`,
`AgentApi` with an `actions()` catalog) in Crabby Terminal, Crabby
Task Manager, Crabby Text Editor and Crabby Image Viewer.
Sensitive surfaces get their own default-off grant and audited
reads: terminal screen text/titles/cwd, process command lines,
document bodies/search, EXIF (and GPS behind a further grant).
Audit details carry ids, names and counts, never terminal output,
command lines, document text, search queries or EXIF values.

The two highest-risk verbs are shaped narrowly. Terminal
execution needs a separate `can_execute` grant plus explicit
confirmation on every call, is argv-only (`run_argv` spawns one
program directly, no shell), and refuses shells, interpreters and
exec-wrappers as the program; there is no shell-string or
keystroke-input verb. Process killing needs a separate `can_kill`
grant plus explicit confirmation on every call and an exact
pid+name match against the latest snapshot (re-sampled first on a
live facade); PID 0/1, kernel threads and the task manager itself
are refused, and there is no kill-by-name or kill-all verb.
Saving a document likewise needs its own grant plus confirmation,
and save-as never overwrites another existing file. Verbs whose
machinery does not exist (suspend/priority, formatting, image
editing, wallpaper) are listed in `actions()` as unavailable with
the reason instead of faking success.

There is **no MCP server and no network/IPC transport** for these
APIs yet. They are in-process library facades; a future suite
agent bus (or MCP bridge) must authenticate the caller and map
each tool 1:1 onto an `actions()` entry with the same permission,
confirmation and audit gates — the transport must not become a
way around them. The GUI binaries do not yet share their live
state with these facades; a host constructs an `AgentApi` over
the app model (tab set, snapshot, editor, gallery).
