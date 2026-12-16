# Crabby Semantic Action Bus, MCP Adapter, and Local IPC

One registry for every suite app's semantic actions, exposed to
agents over **MCP (stdio JSON-RPC)** and to local processes over an
**authenticated Unix-socket IPC**. Implemented in
`crates/crabby-agent` (pure Rust, no external dependencies; the
JSON codec is in-crate and size/depth bounded). The file actions
are the typed API from [AGENT_API.md](AGENT_API.md); calculator,
clock, clipboard, paint, terminal, task-manager, text-editor,
and image-viewer actions wrap those apps' `agent` facades
(the high-risk four via `crates/crabby-agent/src/ttev.rs`).

```sh
cargo run -p crabby-agent --bin crabby-agent -- demo   # guided tour
cargo run -p crabby-agent --bin crabby-agent-mcp -- --help
```

## Model

- **Action ids** are `app.verb`: `files.list`, `files.copy`,
  `files.search`, `files.trash`, `calculator.evaluate`,
  `clock.add_alarm`, `clipboard.list`, `paint.clear`, plus meta
  actions `bus.actions`, `bus.audit`, `bus.undo` (**95 total**:
  files 9, calculator 6, clock 7, clipboard 5, paint 5,
  terminal 12, task_manager 12, text_editor 19, image_viewer
  17, bus 3 — including unavailable verbs, see below).
  `bus.actions` returns every descriptor with description,
  mutation/confirmation flags, JSON input schema, and whether it
  is granted to this caller.
- **Deny by default.** A fresh registry grants nothing. The host
  grants patterns: an action id (`files.copy`), an app wildcard
  (`clock.*`), `readonly` (every non-mutating, non-sensitive
  action), or `*`. Verbs a facade never offers agents (shell
  strings, keystroke injection, kill-by-name, editor/viewer
  delete, ...) are listed with `available: false` and are never
  grantable, not even by `*`; calling one returns
  `not_available` and is audited.
  Ungranted calls return `permission_denied` and are audited.
  Listing tools is not authorization; every call re-checks.
- **Confirmation.** Mutations flagged `requires_confirmation`
  run only when the host's server-side prompt approves, or when
  the host explicitly enabled `--trust-client-confirmation`
  (appropriate when the MCP host already prompted the user).
  A client sending `_confirmed: true` cannot self-approve
  otherwise. Refusals return `needs_confirmation` with the plan
  text when the app can produce one (files always can).
- **Host-confirmation-only (destructive).** Terminal
  open/run/close, `task_manager.kill_process`, editor
  open/save/save-as/close, and viewer open-gallery ignore
  client-asserted confirmation entirely — `--trust-client-
  confirmation` does not apply, and their MCP schemas do not
  advertise `_confirmed`. Only the host prompt approves them
  (the plan is issued first via dry-run / `needs_confirmation`;
  a future host-issued confirmation token binds to that plan).
  Agent arguments never carry `actor`/`permissions`/`confirmed`;
  the bus rejects those keys. In the MCP stdio binary there is
  no prompt, so these verbs plan but never execute there; use
  `serve-ipc --prompt` or an embedding host.
- **Sensitive reads.** Terminal screen text, process cmdlines,
  editor document bodies/search, and image EXIF are excluded
  from `readonly` and additionally need a host capability flag
  (below, all default off) — a bus grant alone cannot enable
  them. GPS inside EXIF needs its own flag on top. Audit detail
  for sensitive/host-only actions is outcome codes only: never
  argv values, document/screen/cmdline text, or EXIF values.
  Editor-open/viewer-gallery are confined to host read roots,
  editor save-as/terminal cwd to host write roots.
- **Dry-run.** `_dry_run: true` (MCP) / `"dry_run": true` (IPC) /
  `--dry-run` (CLI) validates and describes without executing.
- **Audit.** Every attempt — completed, denied, dry-run, failed,
  including unauthenticated IPC requests — is appended with
  sequence, time, actor, action, outcome, and undo id;
  `--audit-file` mirrors it as JSON lines. `bus.audit` reads it.
- **Undo ids.** Undoable mutations return `undo_id`;
  `bus.undo {"undo_id": "undo-3"}` reverses exactly that
  mutation. Undo needs the original action's grant and, where
  the original needed confirmation, confirmation again. Files
  undo trashes copies instead of deleting; sensitive clipboard
  entries are never retained for undo; a few actions are honestly
  not undoable (`calculator.clear_history`, `clock.add_timer`,
  `paint.export`) and say so in the result `note`.

Defense in depth: the per-app facades keep their own permission
checks and audit; the core file policy (granted roots, no
overwrite, no permanent delete, trash/content grants, caps)
applies underneath bus grants. Clipboard sensitive reads stay off
unless the host enables them in code; `paint.export` is confined
to a host-chosen export root and never overwrites.

## Host options (both binaries)

```text
--root-ro DIR / --root-rw DIR   file roots (repeatable)
--readonly                      grant every non-mutating action
--allow PATTERN                 grant id / app.* / readonly / * (repeatable)
--allow-all                     grant everything (confirmation still applies)
--allow-trash                   enable files.trash
--allow-content-search          enable content: search phrases
--allow-terminal-output         terminal screen-text reads (sensitive)
--allow-terminal-execute        terminal open_tab/run_argv (host confirmation only)
--allow-task-cmdline            process command-line reads (sensitive)
--allow-task-kill               task_manager.kill_process (host confirmation only)
--allow-editor-body             editor body reads/search (sensitive)
--allow-editor-save             editor save/save_as (host confirmation only)
--allow-viewer-exif             image EXIF reads (sensitive)
--allow-viewer-location         GPS field in EXIF (needs --allow-viewer-exif)
--trust-client-confirmation     honor client _confirmed:true
--audit-file FILE               append audit JSON lines
--trash-dir DIR                 agent trash directory
--export-root DIR               confine paint.export (default: first --root-rw)
--actor NAME                    audit actor name
```

With no roots, files actions are denied by the core policy even
if granted on the bus. With no `--allow`/`--readonly`, everything
is denied. Start narrow: `--root-ro ~/Documents --readonly`.

## MCP (stdio)

`crabby-agent-mcp` speaks newline-delimited JSON-RPC 2.0
(`initialize`, `ping`, `tools/list`, `tools/call`; protocol
versions 2024-11-05, 2025-03-26, 2025-06-18). Tool names map
dots to double underscores (`files.copy` → `files__copy`).
Stdout is protocol-only; diagnostics go to stderr. Nothing opens
a socket.

MCP host configuration example:

```json
{
  "mcpServers": {
    "crabby": {
      "command": "crabby-agent-mcp",
      "args": ["--root-ro", "/home/user/Documents", "--readonly",
               "--allow", "files.copy", "--root-rw", "/home/user/Documents/Inbox",
               "--trust-client-confirmation"]
    }
  }
}
```

Example session (one JSON object per line):

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"example","version":"0"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"files__search","arguments":{"root":"/home/user/Documents","query":"ext:pdf"}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"files__copy","arguments":{"src":"/home/user/Documents/a.pdf","dest":"/home/user/Documents/Inbox/a.pdf","_dry_run":true}}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"files__copy","arguments":{"src":"/home/user/Documents/a.pdf","dest":"/home/user/Documents/Inbox/a.pdf","_confirmed":true}}}
{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"bus__undo","arguments":{"undo_id":"undo-1","_confirmed":true}}}
```

Denials are tool results with `isError: true` and
`structuredContent: {"code": "permission_denied", "message": …}`
(stable codes: `permission_denied`, `needs_confirmation`, `not_available`,
`unknown_action`, `invalid_input`, `not_found`, `conflict`,
`failed`), so the calling agent can re-plan instead of retrying.

## Local IPC (Unix socket, authenticated)

There is deliberately **no TCP listener**, loopback or
otherwise. `serve-ipc` binds `<dir>/crabby-agent.sock` (mode
0600, directory forced 0700) and writes a fresh 256-bit token to
`<dir>/crabby-agent.token` (0600). Each connection carries one
bounded JSON line and must present the token (constant-time
compare); unauthenticated requests are refused before dispatch
and audited. With `--prompt`, confirmation-gated mutations ask
on the server terminal — the client cannot self-approve.

```sh
# server (grants are server-side; the token only authenticates)
crabby-agent serve-ipc --dir "$XDG_RUNTIME_DIR/crabby" \
  --root-rw ~/Documents --readonly --allow files.copy --prompt

# client
crabby-agent ipc --dir "$XDG_RUNTIME_DIR/crabby" call files.list '{"path":"/home/user/Documents"}'
crabby-agent ipc --dir "$XDG_RUNTIME_DIR/crabby" call files.copy \
  '{"src":"/home/user/Documents/a.pdf","dest":"/home/user/Documents/b.pdf"}' --dry-run
```

Wire format (one line each way):

```json
{"token":"<hex>","actor":"my-script","action":"clock.add_alarm","arguments":{"label":"Gym","hour":7,"minute":0,"days":[false,true,true,true,true,true,false]},"dry_run":false,"confirmed":false}
{"ok":true,"result":{"id":1,"undo_id":"undo-1"}}
{"ok":false,"error":{"code":"needs_confirmation","message":"confirmation required: …"}}
```

Windows named pipes are not implemented yet; `serve-ipc` returns
`Unsupported` there instead of falling back to a network socket.
Use MCP stdio on Windows.

## CLI demo

`crabby-agent demo` runs a self-contained tour in a temp
workspace: granted read, ungranted trash denied, root-escape
denied, dry-run plan, unconfirmed mutation refused, confirmed
copy with undo id, `bus.undo`, a calculator call, and the full
audit trail. `crabby-agent actions [host options]` lists the
registry with grant state; `crabby-agent call <action> '<json>'
[host options]` invokes in-process.

## Limits and non-goals

- Not an OS sandbox; it constrains callers whose only surface is
  these actions. Same-user processes that can read the token
  file are trusted to *ask*; grants and prompts still decide.
- Suite app state in the standalone binaries is session-local
  (empty clock/clipboard/terminal/editor/viewer, fresh canvas,
  live process snapshot): the bus is ready to be
  hosted inside the running suite apps, which own real state.
  Files actions operate on real granted roots today.
- One registry, serialized calls: audit sequence and undo order
  are total. IPC handles one request per connection.
- No MCP resources/prompts/sampling yet; tools only.
