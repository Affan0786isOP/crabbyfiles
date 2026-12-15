# Agent API facades: Terminal, Task Manager, Text Editor, Image Viewer

Batch D follow-up. These four apps previously had no agent API,
permissions or audit; terminal execution and task-manager kill are
the highest-risk verbs in the suite. Each crate now carries a
`src/agent.rs` facade following the suite pattern. No new
dependencies, pure Rust, no shell-string execution anywhere.

## Suite pattern (all four)

- **Default read-only.** `AgentPermissions::default()` grants only
  metadata reads. Every sensitive read and every control verb is
  default-off behind a named grant (`grant_*` builders; fields are
  private so grants are explicit and greppable).
- **Honest catalog.** `actions()` lists every verb with risk,
  required permission, confirmation requirement and availability.
  Verbs we refuse to expose (type-into-PTY, delete file, share
  image, start process, …) are listed `available: false` with the
  reason, never faked or silently omitted.
- **Confirmation gates.** Destructive/executing verbs require
  `confirmed: true` on every call, on top of their permission.
- **Audit ring.** Every facade attempt — denied included — appends
  `{seq, action, outcome, detail}` (cap 256). Details contain only
  counts, indices, pids, byte lengths and FNV-1a hashes. Never
  argv, command lines, document text, EXIF values or coordinates.
- **Caller-asserted confirmation limitation.** `confirmed: bool` is
  asserted by the caller. Before any MCP or other external
  transport exposes these facades, the host must issue and verify
  confirmation tokens itself (bound to action + target + expiry),
  or a compromised caller can simply pass `true`. The facades are
  safe to wire to a trusted in-process host today; they are not yet
  a security boundary against an untrusted caller.

## Per app

### Terminal (`crabby-terminal::agent::AgentTerminal`)

| Verb | Gate | Notes |
|---|---|---|
| `terminal.list_sessions` | metadata | title/profile/cwd/exited/active |
| `terminal.list_profiles` | metadata | installed? + resolved program |
| `terminal.read_output` | `can_read_output` | ≤200 lines / 16K chars; **no redaction performed** — scrollback may contain secrets, hence default-off |
| `terminal.run_command` | `can_execute` + confirm | argv only, **no shell** (shell interpreters refused as argv[0]), cwd canonicalised and confined to granted roots (no roots = deny all), env cleared except `PATH`, stdin null, stdout/stderr capped at 64 KiB each and drained past the cap, timeout ≤30 s with kill. Audit: argc + argv bytes + hash |
| `terminal.kill_session` | `can_kill_session` + confirm | closes tab; PTY drop SIGHUPs/terminates the shell |
| `terminal.send_input`, `terminal.open_session` | unavailable | PTY input is ungated shell execution; deliberately not exposed |

`run_command` is injection-avoidance, **not a sandbox**: a granted
program runs with the user's full privileges. It executes outside
any tab (captured output returned to the caller), so it cannot be
used to drive an interactive shell.

### Task Manager (`crabby-task-manager::agent::AgentTaskManager`)

| Verb | Gate | Notes |
|---|---|---|
| `task.list_processes` / `task.process_details` | metadata | pid/ppid/name/user/state/cpu/mem/threads; **cmdline only with `can_read_cmdline`** (argv carries tokens) |
| `task.system_summary` | metadata | counts, memory/swap %, load, uptime, cores |
| `task.kill_process` | `can_kill` + confirm | target must be in the caller-supplied fresh snapshot (no blind pid kills); protected set refused: pid ≤1, self, ancestors of self in the snapshot, kernel threads, named system processes (init/systemd/launchd, smss/csrss/wininit/lsass/…); existing `kill_guard` still runs underneath |
| `task.set_priority` | `can_change_priority` + confirm | `renice -n <nice> -p <pid>` argv, nice ∈ −20..=19, same protected set; unavailable on Windows (catalog says so) |
| `task.start_process` | unavailable | launching is `terminal.run_command`'s gated surface |

Residual risk: pid reuse between snapshot and signal (TOCTOU).
Hosts should snapshot immediately before confirming.

### Text Editor (`crabby-text-editor::agent::AgentTextEditor`)

| Verb | Gate | Notes |
|---|---|---|
| `editor.list_documents` | metadata | title/path/dirty/language/lines/bytes |
| `editor.read_content` | `can_read_content` | byte offset, ≤64 KiB per call, char-boundary snapped |
| `editor.replace_range` | `can_write` | in-memory, ≤64 KiB insert, goes through the undoable insert path so the user can undo; moves that tab's caret; does not save |
| `editor.save_document` | `can_write` + confirm | overwrites the document's existing file only; untitled → honestly unavailable |
| `editor.open_file` / `save_as` / `close_document` / `delete_file` | unavailable | open would bypass content gating; save-as path choice and discarding dirty work are the user's; no delete verb exists |

### Image Viewer (`crabby-image-viewer::agent::AgentImageViewer`)

| Verb | Gate | Notes |
|---|---|---|
| `viewer.current_image` / `viewer.list_gallery` | metadata | path/name/ext/size, paged ≤200 |
| `viewer.read_exif` | `can_read_exif` | header read capped at 4 MiB; **location fields (GPS/altitude/lat/long) redacted unless `can_read_location` is separately granted** — both grants required for coordinates |
| `viewer.navigate` | `can_navigate` | next/prev/select, bounds-checked |
| `viewer.set_zoom` (+ rotate) | `can_navigate` | scale clamped to the view's MIN/MAX; host re-clamps pan |
| `viewer.delete_image` / `share_image` / `edit_image` | unavailable | no delete/share/edit verb exists |

## Gaps / follow-ups

- Host-issued confirmation tokens before MCP/external transport
  (see limitation above). This applies suite-wide.
- Facades are not yet wired into the four binaries' event loops or
  any transport; they are library surfaces with tests, ready for a
  host to own alongside the tab/gallery/editor state.
- Terminal output redaction is a documented non-feature: if a
  future grant wants safer reads, add opt-in pattern redaction and
  say plainly it is best-effort.
- Task-manager priority on Windows and process sampling on
  non-Linux remain the pre-existing honest placeholders.
- Editor save is a plain overwrite (matching the app's current
  save); atomic temp+rename would change file permissions/inode
  semantics and should be an app-wide decision, not facade-only.
