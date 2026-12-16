# Crabby Semantic Action Bus, MCP Adapter, and Local IPC

One registry for every suite app's semantic actions, exposed to
agents over **MCP (stdio JSON-RPC)** and to local processes over an
**authenticated Unix-socket IPC**. Implemented in
`crates/crabby-agent` (pure Rust, no external dependencies; the
JSON codec is in-crate and size/depth bounded). The file actions
are the typed API from [AGENT_API.md](AGENT_API.md); calculator,
clock, clipboard, and paint actions wrap those apps' `agent`
facades.

```sh
cargo run -p crabby-agent --bin crabby-agent -- demo   # guided tour
cargo run -p crabby-agent --bin crabby-agent-mcp -- --help
```

## Model

- **Action ids** are `app.verb`: `files.list`, `files.copy`,
  `files.search`, `files.trash`, `calculator.evaluate`,
  `clock.add_alarm`, `clipboard.list`, `paint.clear`, plus meta
  actions `bus.actions`, `bus.audit`, `bus.undo` (35 total).
  `bus.actions` returns every descriptor with description,
  mutation/confirmation flags, JSON input schema, and whether it
  is granted to this caller.
- **Deny by default.** A fresh registry grants nothing. The host
  grants patterns: an action id (`files.copy`), an app wildcard
  (`clock.*`), `readonly` (every non-mutating action), or `*`.
  Ungranted calls return `permission_denied` and are audited.
  Listing tools is not authorization; every call re-checks.
- **Confirmation.** Mutations flagged `requires_confirmation`
  run only when the host's server-side prompt approves, or when
  the host explicitly enabled `--trust-client-confirmation`
  (appropriate when the MCP host already prompted the user).
  A client sending `_confirmed: true` cannot self-approve
  otherwise. Refusals return `needs_confirmation` with the plan
  text when the app can produce one (files always can).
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

## P1 apps (browser, mail, calendar, notes, media, pdf, archive, backup, store)

Descriptors are derived from each facade's own `actions()` catalog
(91 verbs) plus three facade methods the catalogs omit
(`pdf.add_highlight`, `backup.list_snapshots`, `backup.history`),
so the registry cannot drift from what the apps enforce. Honest
availability is part of the descriptor: verbs the facade marks
unavailable carry `[unavailable: <reason>]`, are registered as
mutating + confirmation-required (never covered by `readonly`),
and dispatch refuses with the facade's reason. That includes
`browser.start_download`, `browser.set_privacy_settings`,
`mail.delete_permanently`, `mail.sync_account`,
`calendar.import_ics`, `calendar.send_invitation`,
`notes.purge_note`, and `notes.export_notes` — there is no
permanent-delete verb anywhere in the registry (trash only).
`mail.send_message` dispatches to the facade, which always
refuses: no SMTP transport/credentials are wired to it, and
`mail.queue_draft` only queues to the Outbox. `store.install`
requires a verified signed manifest (`store.load_manifest`)
under a host-pinned key (`--store-key-hex`); with no key pinned
both refuse. Archive extract/create are confined to
`--archive-root` (default: the export root; none = refused), and
replacing files is its own verb (`archive.extract_replace`,
likewise `backup.execute_restore_overwrite`) gated by
`--allow-overwrite`.

Sensitive surfaces stay default-off in the facades even when the
bus grants the action, until the host opts in: browser history
(`--allow-history`), mail bodies (`--allow-mail-body`) and
queueing (`--allow-mail-queue`), calendar details
(`--allow-calendar-details`), note bodies (`--allow-notes-body`),
PDF text (`--allow-pdf-text`), archive entry contents
(`--allow-archive-content`), backup pruning
(`--allow-backup-prune`), and media filesystem scan
(`--allow-media-scan`). Sensitive reads and every control attempt
are audited by the facades as well as the bus. Destructive verbs
(trash, delete, clear, prune, uninstall, install, extract,
restore, …) require confirmation; undo ids exist where a real
inverse exists (notes trash/restore/pin/archive, mail
read/flag), and other mutations state their undo story in the
result `note`.

Confirmation separation: the agent cannot supply actor,
permissions, or confirmation state. MCP strips `actor`,
`permissions`, `confirmed` (and underscore variants) from tool
arguments; only `_confirmed` is read, and it is honored only
when the host enabled `--trust-client-confirmation`. Residual
limitation: in that mode `_confirmed` is still a caller
assertion, not a host-issued token — there are no host
confirmation tokens in the base yet. Hosts that need proof of
human approval should use the server-side prompt (`--prompt` on
IPC, or the `Registry::set_prompt` callback when embedding).

## Host options (both binaries)

```text
--root-ro DIR / --root-rw DIR   file roots (repeatable)
--readonly                      grant every non-mutating action
--allow PATTERN                 grant id / app.* / readonly / * (repeatable)
--allow-all                     grant everything (confirmation still applies)
--allow-trash                   enable files.trash
--allow-content-search          enable content: search phrases
--trust-client-confirmation     honor client _confirmed:true
--audit-file FILE               append audit JSON lines
--trash-dir DIR                 agent trash directory
--export-root DIR               confine paint.export (default: first --root-rw)
--actor NAME                    audit actor name
--allow-history                 browser history reads (audited)
--allow-mail-body               mail body reads (audited)
--allow-mail-queue              queue drafts to Outbox (never sends)
--allow-calendar-details        event details/export (audited)
--allow-notes-body              note body reads (audited)
--allow-pdf-text                PDF text reads (audited)
--allow-archive-content         archive entry reads (audited)
--allow-overwrite               archive/backup overwrite verbs
--allow-backup-prune            backup retention pruning
--allow-media-scan              media filesystem scan
--archive-root DIR              confine archive extract/create (default: export root)
--store-key-hex HEX             pin store signing key (none = no installs)
--store-channel NAME            expected manifest channel (default stable)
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
(stable codes: `permission_denied`, `needs_confirmation`,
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
  (empty clock/clipboard, fresh canvas; empty P1 mail/calendar/
  notes/media/backup state, sample PDF/archive documents, no
  store key): the bus is ready to be hosted inside the running
  suite apps, which own real state. Files actions operate on
  real granted roots today.
- One registry, serialized calls: audit sequence and undo order
  are total. IPC handles one request per connection.
- No MCP resources/prompts/sampling yet; tools only.
