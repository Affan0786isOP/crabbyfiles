# Crabby Semantic Action Bus, MCP Adapter, and Local IPC

One registry for every suite app's semantic actions, exposed to
agents over **MCP (stdio JSON-RPC)** and to local processes over an
**authenticated Unix-socket IPC**, both behind the host gate:
host-owned sessions, transport-derived actor identity, and
single-use plan-bound confirmation tokens
([AGENT_MCP_HOST.md](AGENT_MCP_HOST.md)). Implemented in
`crates/crabby-agent` (pure Rust, internal crates only; the
JSON codec is in-crate and size/depth bounded). The file actions
are the typed API from [AGENT_API.md](AGENT_API.md); calculator,
clock, clipboard, paint, terminal, task-manager, text-editor,
and image-viewer actions wrap those apps' `agent` facades
(the high-risk four via `crates/crabby-agent/src/ttev.rs`);
browser/mail/calendar/notes/media/pdf/archive/backup/store via
`src/apps_p1.rs`; shell, settings, the seven system tools
(devmgr, diskmgr, eventviewer, services, firewall, security,
recovery) and notifications/search/quicksettings/launcher/
widgets/wm wrap theirs in `src/shell_apps.rs`. Auth/login/lock
status facades are registered (`src/auth_status.rs`): status
reads are available (honestly `not_available` when no provider
is wired), while credential/unlock/sign-in verbs are listed
`available: false`, never grantable — not even by `*` — and
host-confirmation-only in the audit classification.

```sh
cargo run -p crabby-agent --bin crabby-agent -- demo   # guided tour
cargo run -p crabby-agent --bin crabby-agent-mcp -- --help
```

## Model

- **Action ids** are `app.verb`: `files.list`, `files.copy`,
  `files.search`, `files.trash`, `calculator.evaluate`,
  `clock.add_alarm`, `clipboard.list`, `paint.clear`, plus meta
  actions `bus.actions`, `bus.audit`, `bus.session`,
  `bus.undo` (**311 total**:
  files 9, calculator 6, clock 7, clipboard 5, paint 5,
  terminal 12, task_manager 12, text_editor 19, image_viewer
  17, P1 apps 98, shell/settings/system-tools/shell-adjacent
  99, auth 5, login 6, lock 7, bus 4 — 280 available, 31
  unavailable including the never-grantable credential/unlock/
  sign-in verbs; verified by `facade-audit`, see below).
  MCP `tools/list` and `bus.actions` show only actions granted
  to this session (description, mutation/confirmation flags,
  JSON input schema): ungranted, sensitive, host-only, and
  unavailable verbs are not disclosed to a caller that cannot
  use them, and a zero-grant session lists nothing. The full
  catalog stays host-side (`Registry::descriptors`, the CLI
  listing, `facade-audit`). Agent arguments never carry
  authority: `actor`/`permissions`/`confirmed` keys inside
  arguments are rejected, not ignored.
  `bus.session` is the compact own-session introspection
  form: actor, the session's own grant patterns, allowed-action
  ids (`include_actions: false` omits the list), counts,
  per-app totals, confirmation TTL, and pending-confirmation
  counts for this session only. It never widens grants and
  does not disclose other sessions, tokens, or registry grant
  patterns; `bus.audit` remains explicit-grant, own-entries.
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
  are two-step. The first call validates and plans the exact
  action/arguments and returns the plan plus a single-use
  confirmation token (`needs_confirmation`); it executes only
  after **host** approval — the host approver (GUI/terminal
  prompt, or an explicit `--preapprove-confirmations` launch
  policy) — when the agent re-calls with the same arguments
  plus `_confirmation_token` before the token expires
  (default 120 s). Issuance is not approval, and there is no
  argument that asserts it: `_confirmed`, `actor`,
  `permissions`, `session_id`, and friends in tool arguments
  are stripped and ignored, so an agent cannot self-approve,
  spoof identity, or widen grants. Replay, expiry, plan
  substitution, and wrong-session presentation are distinct
  audited errors. At execute time the host also **re-plans**
  the stored action/arguments against current state and
  requires the exact approved plan text: stateful facades
  (a pending backup restore, a loaded store manifest, a
  canonical path behind a symlink) cannot be swapped after
  approval and spent under the old approval — a changed or
  no-longer-valid plan is `confirmation_plan_mismatch` and
  consumes the token. `backup.execute_restore*` plans name
  the exact snapshot/target/policy/conflicts/bytes, and an
  Overwrite-policy plan runs only through
  `backup.execute_restore_overwrite`, never the plain verb.
  `store.load_manifest`/`store.install` plans name the
  verified manifest identity (channel, generated-at, digest)
  and entry version/size/SHA-256. See
  [AGENT_MCP_HOST.md](AGENT_MCP_HOST.md).
- **Host-confirmation-only (destructive).** Terminal
  open/run/close, `task_manager.kill_process` and
  `task_manager.suspend_process`, editor
  open/save/save-as/close/rename, and viewer
  open-gallery/rename ignore
  client-asserted confirmation entirely — `--trust-client-
  confirmation` does not apply to transports, and their MCP
  schemas advertise only `_confirmation_token`, never
  `_confirmed`. They execute only via the host-token flow
  above, and only when the matching host capability flag
  (below) is also enabled. Agent arguments never carry
  `actor`/`permissions`/`confirmed` authority; transports
  strip those keys and the bus rejects them in-process.
- **Sensitive reads.** Terminal screen text and scrollback,
  process cmdlines, editor document bodies/search, note
  export, and image EXIF are excluded
  from `readonly` and additionally need a host capability flag
  (below, all default off) — a bus grant alone cannot enable
  them. GPS inside EXIF needs its own flag on top. Audit detail
  for sensitive/host-only actions is outcome codes only: never
  argv values, document/screen/cmdline text, or EXIF values.
  Editor-open/viewer-gallery are confined to host read roots,
  editor save-as/terminal cwd and editor/viewer rename
  (basename-only, never overwrites) to host write roots.
  `terminal.read_scrollback` pages bounded history under the
  same output capability as screen text;
  `task_manager.suspend_process` (SIGSTOP, exact pid+name,
  kill capability) undoes via SIGCONT;
  `text_editor.format_document` is a conservative whitespace
  formatter applied as one undoable in-memory edit.
- **Session quota.** Each host session carries a request/
  mutation quota with optional expiry (`SessionQuota`,
  default 100k/10k, host-configurable per session) and a
  per-session cap on live confirmation prompts (8; 64 global),
  so one agent cannot loop forever, fatigue the approver, or
  starve other sessions. Over-quota calls return
  `quota_exceeded` and are audited; denials count too.
- **Dry-run.** `_dry_run: true` (MCP) / `"dry_run": true` (IPC) /
  `--dry-run` (CLI) validates and describes without executing.
- **Audit.** Every attempt — completed, denied, dry-run, failed,
  approved, including unauthenticated IPC requests — is appended with
  sequence, time, actor, action, outcome, and undo id.
  `--audit-file` persists it as a hash-chained, fsynced,
  head-anchored append-only log (sequence continues across
  sessions; sink failures fail closed); the MCP host defaults to
  a per-user audit file unless `--no-audit-file`. See
  `docs/AGENT_AUDIT_PERSISTENCE.md`. `bus.audit` reads it, but
  it is a sensitive read: it needs an explicit grant
  (`bus.audit`, `bus.*`, or `*`; never `readonly`) and returns
  only the caller's own entries — other actors' details and
  undo ids stay private — unless both grant layers are `*`.
- **Undo ids.** Undoable mutations return an unguessable
  `undo_id` (`undo_` + 128 random bits, never a sequence
  number); `bus.undo {"undo_id": "undo_…"}` reverses exactly
  that mutation. Undo needs the original action's grant,
  confirmation again where the original needed it, and the
  same actor that performed the mutation (session `*` is the
  operator override); a non-owner gets no plan text and
  cannot spend the id. Undo records are retention-capped. Tokens
  are bound to the exact mutation: they capture the previous
  value or a bounded snapshot (never assume the old value was
  simply the negation), and undo refuses when the state has
  moved on in a way that would revert the wrong object (a
  different tab, a later search/quick-settings/device action,
  an editor tab edited since). Coverage spans files,
  calculator (memory, cleared history), clock (alarms,
  timers), clipboard, paint, terminal/editor/viewer session
  state (editor save restores captured prior contents up to
  4 MiB), browser (tabs, navigation, bookmarks, history),
  mail (read/flag/move/trash/draft/queue), calendar and notes
  (full snapshot restore), media (queue/playlist/library),
  pdf (page, annotations), archive (extract-skip and new
  archives delete exactly what was written), backup (created
  snapshot), store install, shell/notifications (dismissed or
  cleared items restored from snapshot), launcher pins,
  widgets, wm placement/focus/layout/state, search and
  devmgr (newest-action-bound), diskmgr mount/unmount,
  eventviewer view, and services start/stop/enable/disable.
  Honestly not undoable, and saying so in the result `note`:
  replaced archive files, pruned backup snapshots, cleared
  browsing data, cancelled downloads, store uninstall (needs a
  verified artifact), service restart, discarded dirty editor
  tabs, killed processes, closed terminal sessions, plan-only
  firewall/recovery requests, and cleared clipboard history
  (possibly sensitive entries are never retained for undo).
  Files undo trashes copies instead of deleting.

Defense in depth: the per-app facades keep their own permission
checks and audit; the core file policy (granted roots, no
overwrite, no permanent delete, trash/content grants, caps)
applies underneath bus grants. Clipboard sensitive reads stay off
unless the host enables them in code; `paint.export` is confined
to a host-chosen export root and never overwrites. Likewise shell
sensitive-clipboard/screenshot, search clipboard, launcher
discovered-app launch and wm close stay off in their adapters,
Settings writes refuse while Privacy > Agent access is off
(sensitive keys always need host confirmation), firewall and
recovery plans execute nothing, and diskmgr destructive kinds
keep refusing.

## P1 apps (browser, mail, calendar, notes, media, pdf, archive, backup, store)

Descriptors are derived from each facade's own `actions()` catalog
(91 verbs) plus three facade methods the catalogs omit
(`pdf.add_highlight`, `backup.list_snapshots`, `backup.history`),
so the registry cannot drift from what the apps enforce. Honest
availability is part of the descriptor: verbs the facade marks
unavailable carry `[unavailable: <reason>]`, are listed
`available: false`, and are never grantable (not even by `*`);
calling one returns `not_available` and is audited. Sensitive
reads (history, mail/note bodies, calendar details, PDF text,
archive contents, and searches over them) are flagged
`sensitive`, excluded from `readonly`, and audit-redacted.
Metadata lists that would launder those reads are sensitive
too: tab/bookmark/download URLs, clipboard list/get, mail
subjects/addresses, calendar occurrence titles/locations,
note titles, archive entry names, backup job paths/history/
verify/plan, PDF info, settings values (`settings.list`),
notification titles/bodies, and window titles.
`backup.plan_restore` is additionally mutating (it stores the
pending plan), so it is never a `readonly` call. That includes
`browser.start_download`, `browser.set_privacy_settings`,
`mail.delete_permanently`, `mail.sync_account`, and
`notes.purge_note` — there is
no permanent-delete verb anywhere in the registry (trash
only). `calendar.import_ics` is wired as an additive, bounded
in-band import (existing ids skipped, never overwritten,
always confirms, undo deletes exactly the imported events);
`notes.export_notes` is a bounded in-band sensitive read
(bodies included, notes-body opt-in, writes no files).
`calendar.send_invitation` prepares the iTIP `METHOD:REQUEST`
invitation ICS for an event's attendees and returns it
in-band with `sent: false` (details opt-in, always confirms,
sensitive): there is no mail transport or organizer identity
in the facade, so nothing is ever actually sent by it.
`task_manager.set_priority` sets one process's nice value by
exact pid+name (kill capability, host-confirmation-only, undo
restores the previous nice where readable — lowering it back
may need privilege). `image_viewer.edit_image` applies a
non-destructive edit via the `.crabbyedit` sidecar only
(write-root confined, host-confirmation-only, undo restores
the previous sidecar and refuses if it changed since), and
`image_viewer.copy_to_clipboard` copies the image path text
into the shared clipboard history (host-confirmation-only,
undo deletes the entry; unavailable when the host wires no
shared clipboard).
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
permissions, or confirmation state. Transports strip `actor`,
`permissions`, `confirmed`, `_confirmed` (and variants); a
confirmation-gated P1 mutation executes only via the
host-approved single-use token flow above (or the in-process
host prompt/trust when embedding, never from agent input).

## Shell, settings, system tools, shell-adjacent apps

Shell, settings, devmgr, diskmgr, eventviewer, services,
firewall, security, recovery, notifications, search,
quicksettings, launcher, widgets, and wm are registered via
`src/shell_apps.rs` (99 actions). Sealed facades stay sealed:
firewall requests return a plan and execute nothing, recovery
execute/restore/reset/write are not registered,
`eventviewer.clear_system_logs` is listed `available: false`
(never grantable), diskmgr destructive kinds are refused by
the facade, and settings writes are gated by Privacy > Agent
access with sensitive rows requiring plan + host confirmation
(secret-like values are never returned). Destructive system
verbs (`devmgr.perform`, `diskmgr.execute`,
`services.request_action`, firewall rule changes, app launch,
wm close) are host-confirmation-only. Clipboard/log/settings/
audit reads are `sensitive` (excluded from `readonly`,
audit-redacted). Auth/login/lock register **status reads
only**; every credential/unlock/sign-in/control verb is
listed `available: false`, host-confirmation-only for audit
classification, and never grantable — not even by `*`. There
is no usable lock/login verb in this registry.

## Live app hosting and the GUI approval window

By default the standalone binaries register demo/empty app
facades. `--live` hosts the real suite stores instead: clock
alarms, clipboard history (sensitive entries still withheld
from the file), browser profile (history/bookmarks/downloads/
privacy/session), mail, calendar, notes, and settings
(merge-save to the shared settings file; system writes stay
off) are loaded at startup and persisted after every
successful mutation and undo, in the same formats/locations
the GUI apps use (env overrides `CRABBY_CLOCK_STORE`,
`CRABBY_CLIPBOARD_STORE`, `CRABBY_NOTES_STORE`,
`CRABBY_CALENDAR_STORE`). `--live-dir DIR` puts every store
under one directory (implies `--live`; portable installs and
tests). A corrupt existing store refuses startup rather than
being overwritten with empty state, and live stores must sit
outside every granted file root so an agent cannot read or
trash the host's own stores through `files.*`. Persistence
failure after a mutation is a `persist_warning` on the
result, not an error: the mutation already happened and its
undo token stays valid. Apps with no store of their own stay
session-only and are labelled as such at startup:
calculator, paint, terminal, text editor, image viewer,
media, pdf, archive, store, shell, notifications,
search, quicksettings, widgets, wm. Backup jobs load from
`backup-jobs.txt` in the live dir (or `CRABBY_BACKUP_JOBS`) —
the same strict jobs file `crabby-backup --daemon-once`
reads; absent means empty/session-only, malformed refuses
startup. Files always operate on
the real filesystem under granted roots.

`crabby-agent-host` is the GUI form: the same host options,
live hosting on by default (`--no-live` opts out), MCP stdio
on a side thread, and a native approval window (own UI
engine; Light/Dark/Glass) where confirmation-gated mutations
wait with their exact plan and arguments for a human
Approve/Deny. Approval is disabled when the arguments cannot
be shown in full in the panel (truncated or over the
fully-visible budget): nobody approves what they cannot
inspect; Deny stays available. See
[AGENT_MCP_HOST.md](AGENT_MCP_HOST.md).

## Host options (all binaries)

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
--preapprove-confirmations      host approves every planned mutation (unattended)
--confirmation-ttl SECS         confirmation token lifetime (default 120)
--trust-client-confirmation     deprecated: ignored by MCP/IPC (in-process CLI only)
--audit-file FILE               persistent hash-chained audit log (anchor: FILE.head)
--no-audit-file                 MCP host: no default per-user audit log
--trash-dir DIR                 agent trash directory
--export-root DIR               confine paint.export (default: first --root-rw)
--actor NAME                    audit actor name
--live                          host the real suite app stores (load + persist)
--live-dir DIR                  live stores under DIR (implies --live)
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
               "--allow", "files.copy", "--root-rw", "/home/user/Documents/Inbox"]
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
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"files__copy","arguments":{"src":"/home/user/Documents/a.pdf","dest":"/home/user/Documents/Inbox/a.pdf"}}}
{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"files__copy","arguments":{"src":"/home/user/Documents/a.pdf","dest":"/home/user/Documents/Inbox/a.pdf","_confirmation_token":"ct_<from id 5, after host approval>"}}}
```

Denials are tool results with `isError: true` and
`structuredContent: {"code": "permission_denied", "message": …}`
(stable codes: `permission_denied`, `needs_confirmation`,
`confirmation_denied`, `confirmation_expired`,
`confirmation_replayed`, `confirmation_plan_mismatch`,
`confirmation_wrong_session`, `not_available`, `unknown_action`,
`invalid_input`, `not_found`, `conflict`, `failed`), so the
calling agent can re-plan instead of retrying. A pending
confirmation is `isError: true` with the plan and token in
`structuredContent`; an already-approved plan returns
`approved_pending_execution` (`isError: false`) telling the
agent to re-call with the token. Without an approver or
`--preapprove-confirmations`, gated mutations pend and expire
unexecuted — grants alone never mutate unattended.

## Local IPC (Unix socket / Windows named pipe, authenticated)

There is deliberately **no TCP listener**, loopback or
otherwise. `serve-ipc` binds `<dir>/crabby-agent.sock` (mode
0600, directory forced 0700) on Unix, or a named pipe
`\\.\pipe\crabby-agent-<hash of canonical dir>` on Windows —
created first-instance-only (a squatted name fails the bind)
with a protected DACL for the current user only (the default
pipe DACL would let Everyone read), remote clients rejected,
and a spare instance kept open so the name is never free to
squat between connections. It writes a fresh 256-bit token to
`<dir>/crabby-agent.token` (0600 on Unix; on Windows the host
must keep `<dir>` user-private, e.g. under `%LOCALAPPDATA%`). Each connection carries one
bounded JSON line and must present the token (constant-time
compare); unauthenticated requests are refused before dispatch
and audited. Actor identity and grants come from the host
session bound to the server; `actor`/`confirmed`/`permissions`
envelope fields are ignored. With `--prompt`,
confirmation-gated mutations ask on the server terminal at plan
time, showing the actor, action, description, plan, and the
exact arguments (escaped against terminal/bidi spoofing;
arguments too large to display in full are denied, not approved
from a truncated view), and the client executes the approved
plan once by presenting its confirmation token — the client
cannot self-approve.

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
{"token":"<hex>","action":"clock.add_alarm","arguments":{"label":"Gym","hour":7,"minute":0,"days":[false,true,true,true,true,true,false]},"dry_run":false}
{"ok":false,"error":{"code":"needs_confirmation","message":"host approval required…","plan":"clock.add_alarm","confirmation_token":"ct_<hex>","expires_at":1730000120,"status":"pending"}}
{"token":"<hex>","action":"clock.add_alarm","arguments":{"label":"Gym","hour":7,"minute":0,"days":[false,true,true,true,true,true,false]},"dry_run":false,"confirmation_token":"ct_<hex>"}
{"ok":true,"result":{"id":1,"undo_id":"undo_9f2c…"}}
```

On Windows the same commands work over the named pipe
(`--dir` selects the pipe name and token location; use a
user-private directory). The Windows transport is
cross-compiled and covered by a CI Windows round-trip test,
but has not yet been verified on real Windows hardware.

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
  these actions. Same-user processes that can read the IPC token
  file are trusted to *ask*; session grants and host approval
  still decide. The headless stdio binary offers pending-expire
  by default or explicit `--preapprove-confirmations`;
  `crabby-agent-host` is the GUI approval window.
- Without `--live`, suite app state in the standalone binaries
  is session-local demo/empty state. With `--live`, the stored
  apps above are real and persisted; the session-only list in
  the live-hosting section is exact, not aspirational. The bus
  can still be hosted inside the running suite apps, which own
  their in-memory state.
- One registry, serialized calls: audit sequence and undo order
  are total. IPC handles one request per connection.
- No MCP resources/prompts/sampling yet; tools only.
