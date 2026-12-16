# Agent-permissions security audit — 2026-12-15 (Batch D, worker 9)

Scope: every agent/API/permission/audit surface in the workspace at
`49ff30b` (main): `crates/core/src/agent.rs`, the per-app semantic
facades (calculator, clipboard, clock, paint, services, firewall,
eventviewer, recovery, security, diskmgr, devmgr), the WASM plugin
capability system (`crates/ui/src/plugin.rs`, `plugin_wasm.rs`,
`crates/app/src/plugins.rs`), and the shell/privilege execution paths
those surfaces can reach. Grep-driven (`agent`, `MCP`, `permission`,
`audit`, `Command::new`, `pkexec`/`sudo`/elevation) plus line-level
review of each facade. Small fixes that were safe and did not collide
with parallel Batch D work are included in this branch and marked
**[fixed here]**; everything else is report-only with a concrete fix
sketch. Core `agent.rs`/`ops.rs` were being edited by worker D1 in
parallel, so core findings below are deliberately not patched here.

## Threat model, and what actually exists today

- **There is no MCP server and no network agent endpoint.** `MCP`
  matches nothing in `crates/` or `docs/`; no agent facade binds a
  socket. The core `Agent` is constructed only by
  `crates/core/examples/agent_api.rs`; the per-app `AgentApi` types
  are library facades, mostly not wired into their binaries.
- The one **live** untrusted-code surface is WASM plugins, and it is
  now deny-by-default with a consent prompt (this supersedes finding
  4 of `docs/SECURITY_AUDIT_2026-12-15.md`, which predates the consent
  flow).
- Severities below therefore assume the intended next step — a host
  (MCP server, shell, or another app) exposing these facades to a
  less-trusted agent whose *only* surface is the facade. Where a
  finding only matters under that assumption, it says so. Same-process
  Rust code can always bypass a library facade; that is documented
  for the core API (`docs/AGENT_API.md`, "Not an OS sandbox") and is
  not counted as a finding by itself.

## Ranked risks

### 1. High (design, pre-MCP) — Permission and confirmation are caller-asserted

Across the suite, the two gates that are supposed to separate an
agent from a human are values the *caller* supplies:

- `confirmed: bool` parameters the agent itself sets:
  `crabby-calculator/src/agent.rs` (`gate`), `crabby-clock`,
  `crabby-clipboard`, `crabby-paint` (same pattern),
  `crabby-services/src/lib.rs` `request_action_with(.., confirmed)`,
  `crabby-firewall/src/lib.rs` `AgentSession::gate(.., confirmed)` and
  `execute_plan(plan, confirmed)`, `crabby-diskmgr` `ActionRequest
  { confirmed, typed_confirmation, actor }`, `crabby-devmgr`
  `perform_action(actor, permission, .., confirmed)`,
  `crabby-recovery` `AgentRequest { admin_acknowledged,
  typed_phrase }` plus caller-supplied `Actor` and permission set in
  `agent_dispatch`.
- Permission state in `pub` fields the holder can rewrite:
  `AgentApi { pub permissions, pub calc/history/canvas/alarms }` in
  calculator/clipboard/clock/paint, `crabby-services`
  `AgentApi { pub services, pub backend, pub permissions, pub gate }`
  (and `ConfirmationGate { pub pending, pub audit }`),
  `crabby-diskmgr` `DiskManager { pub snapshot, pub audit }`,
  `crabby-security` `AgentPolicy { pub permissions }` and
  `AuditLog { pub entries }`, core `AgentPolicy` (all fields `pub`).
- Actor identity is a free-form string everywhere (`Agent::new(actor)`,
  firewall `AgentSession.actor`, diskmgr `actor`), so audit entries
  attribute actions to whatever the caller claimed.

Today this is only a footgun for the host author. The moment an MCP
or IPC layer forwards agent-supplied arguments into these parameters
— the obvious way to wire them up — every permission check,
confirmation dialog, typed phrase, and audit attribution collapses
to the agent's say-so, including for firewall rule creation and
service control.

Fix before any transport exists: make the session object host-owned
with private fields; permissions set only through a host API;
confirmation as an opaque, single-use token the host mints after a
real user gesture, bound to a hash of the exact plan (action +
target + argv) and expiring quickly; actor identity derived from
the transport/auth, never from the request payload. The core
`Agent::plan` → approve → `execute` flow is the right shape; it
needs the same binding (today `execute` re-validates, so a swapped
file at the same path between plan and execute is acted on without
the user seeing the change — documented TOCTOU, but the approval
should at least be bound to the plan the user saw).

### 2. High — Core agent: moving/trashing an *ancestor* of a restricted root escapes the restriction

`crates/core/src/agent.rs` resolves access by longest matching root
(`access_for`, ~L832) and refuses to move/rename/trash a root itself
(`reject_root_itself`, ~L896). It never checks whether the target is
an **ancestor** of a granted root. With roots `ReadWrite /home/u`
and `ReadOnly /home/u/Vault`:

- `Trash /home/u/Documents` is fine, but if the read-only root were
  `/home/u/Documents/Vault`, then `Trash /home/u/Documents`,
  `Move /home/u/Documents -> …`, and `Rename /home/u/Documents`
  all pass validation (the target itself is read-write, is not a
  root) and relocate the read-only vault wholesale.
- The same move relocates a nested read-write root, after which the
  session's canonical roots point at a path the agent just emptied
  (and could recreate with different content).
- It also relocates the audit file or trash directory if the host
  placed either inside a granted root (see finding 6).

Copying an ancestor is read-only with respect to the vault and is
fine; mutation verbs are the problem.

Fix: in `validate` for `Move`/`Rename`/`Trash` (and the undo/redo
equivalents), deny when any granted root is strictly inside the
canonical target. Add a regression test next to
`nested_read_only_root_wins_over_read_write_parent`.

### 3. High — Core agent: cross-device Move/Trash dereferences symlinks that Copy would refuse

Copy is preflighted (`preflight_copy`, ~L912): descendant symlinks
escaping the roots are denied, directory symlinks refused. `Move`
and `Trash` have **no preflight**, because same-filesystem rename
only moves the link. But `crates/core/src/ops.rs` `move_path` falls
back, on any rename error (cross-device is the common case), to
`copy_path(.., ConflictPolicy::Overwrite)` + `remove_any(src)`, and
`copy_recursive` follows file *and* directory symlinks. So an agent
granted read-write roots on two filesystems can `Move` a folder
containing `link -> /home/u/.ssh` (or any outside file) across
devices and receive a dereferenced copy inside its root, then read
it — exactly the leak `preflight_copy` exists to prevent. Trash
across devices does the same into the trash dir. The fallback's
`Overwrite` also means a destination created between validation and
execution can be destroyed, contradicting the API's
no-overwrite guarantee.

Related gaps in the same area:

- `apply_redo` for `Record::Copy` re-runs `copy_path` with **no**
  `preflight_copy` and no cap check, so a source tree that gained an
  escaping symlink (or grew past the caps) after the original copy
  is copied unchecked on redo.
- `recheck_writable` (~L1377) is a lexical `require` on the recorded
  path, not a canonicalization. If an intermediate component was
  swapped for a symlink to outside (or into a read-only root) after
  the mutation, undo/redo follow it. `apply_redo` for
  `Record::Trash` also skips the "trashed path is inside the trash
  dir" check that undo performs.
- Undo of `CreateDir` trashes the directory *with whatever contents
  the user added since*, and undo of `Copy` uses the trash even when
  `allow_trash` was never granted. Both are defensible, neither is
  documented in `docs/AGENT_API.md`.

Fix: run the symlink half of preflight (split it from the counting
half) for `Move`/`Trash`/redo-copy; make `move_path`'s fallback
refuse to dereference symlinks or take a policy flag the agent path
sets; canonicalize in `recheck_writable` (existing path, or
canonical parent + name for not-yet-existing destinations).

### 4. Medium-high — Plugins: `shell.open` could launch executables; grants are keyed by id only

- **[fixed here]** `open_path` required `shell.open` and path scope,
  but opening a `.exe`/`.sh`/`.desktop`/`.ps1`/`.lnk` in the current
  folder *runs* it via the OS handler
  (`crates/app/src/plugins.rs` → `platform::shell::open_path`;
  `xdg-open` / `ShellExecuteW`). The consent prompt describes the
  capability as "Open files with other apps"
  (`crates/ui/src/plugin.rs` `Capability::describe`). A plugin the
  user approved for opening documents could launch any executable
  sitting in the browsed folder, no selection needed.
  `plugin_wasm.rs` now refuses executable/script extensions.
- Grants persist in `grants.toml` keyed **only by plugin id**
  (`load_one` in `plugin_wasm.rs`): no hash of the wasm, no version,
  no author binding. Replacing a plugin folder with different code
  under the same id (a malicious "update", another program writing
  to the plugins dir) silently inherits the user's consent. An
  update that *adds* requested capabilities is not re-prompted
  either — the recorded grant is intersected and the new caps are
  silently denied (fail-closed, but the user is never asked).
  Fix: record a SHA-256 of manifest+wasm with the grant; re-prompt
  when it changes or when requested ⊋ recorded.
- Per-command `requires` is checked before the command runs
  (`check_command`), but host calls check only the plugin-wide
  grant. A command declaring `requires = ["ui.notify"]` can call
  `open_path`/`set_clipboard`/`read_dir` if the plugin was granted
  those caps for a different command. Least privilege per command
  is declared but not enforced. Fix: carry the invoking command's
  `requires` in `HostState` and intersect at call time.
- Five capabilities can be requested, consented to, and persisted
  but have no host ABI yet: `fs.write`, `clipboard.read`, `network`,
  `ui.dialog`, `settings` (`Capability::all` vs `host_imports`).
  When those host functions land, every existing grant that ticked
  them activates without new consent. Fix: refuse/ignore
  unimplemented caps at grant time, or version the grant.
- **[fixed here]** Host-side accumulation was unbounded: `log`
  accepted 1 MiB strings × 1000 entries; `notify`/`set_clipboard`/
  `open_path`/`refresh` pushed unlimited actions (each up to 1 MiB
  of text); `read_dir` collected and sorted every name before
  truncating to 100k. Fuel bounds instructions, not host memory.
  Now: log lines truncated to 4 KiB, ≤64 actions per invocation,
  ≤64 KiB action text, `read_dir` capped during collection.
- **[fixed here]** `save_plugin_grant` wrote through
  `grants.toml` with `fs::write`, following a planted symlink onto
  an arbitrary user-writable file when the user answered a consent
  prompt, and interpolated `plugin_id` into TOML unchecked (the
  manifest parser validates ids, but the function is public).
  Now: id re-validated, write via pid-unique temp file (0600 on
  Unix) + rename, which replaces a symlink instead of following it.
- Entry/manifest symlinks: `load_one` rejects `..` in the entry
  path lexically, but the entry file, the manifest, and whole
  plugin directories may be symlinks to elsewhere. Sandboxed code,
  so impact is mostly grant-identity (above); still worth
  canonicalizing and requiring containment in the plugins dir.
- `init` runs at load/`apply_grant` with the full grant but empty
  selection/current-dir, so path-scoped calls deny; notify/clipboard
  actions queued by `init` are silently discarded on the next
  `invoke`. Harmless today, surprising contract.

### 5. Medium — Core agent resource caps that don't bound the resource

- `ReadText` does `fs::read(&path)` on the whole file and truncates
  afterwards (`agent.rs` ~L1175): `max_read_bytes` bounds the
  *response*, not memory. A multi-GiB file in a granted root OOMs
  the host. It also accepts special files: a FIFO blocks forever,
  a device node streams. Fix: `metadata.is_file()` check + bounded
  `take(max + 1)` read. (Content search's `read_text_file` in
  `search.rs` does check size first — but follows symlinks, see
  below.)
- `List` calls `list_directory`, which materializes every entry,
  then sorts and truncates to the cap. `max_entries` bounds the
  response only. Fix: bounded selection (keep smallest `limit`,
  count the rest for `truncated`).
- `preflight_copy` counts files and bytes but **not directories**:
  a tree of millions of empty directories passes a 10k-file cap and
  is then created at the destination. Count directories toward
  `max_copy_files` (or a separate cap).
- Content search walks the granted tree but reads through symlinked
  *files*: `run_search` (~L1278) never descends symlinked dirs, yet
  a symlink inside the root pointing outside is content-matched via
  `read_text_file(&path, …)`, giving a match/no-match oracle over
  outside file contents (and returning the entry) to an agent with
  `allow_content_search`. Name-only search returning the symlink's
  own name/metadata is equivalent to `List` and fine. Fix: skip
  symlink entries for content phrases, or canonicalize + `require`.
- No rate limiting or cumulative quota anywhere in the agent
  surfaces (see table below): per-request caps still allow
  repeating a 1 GiB copy, 50k-entry search walk, or trash operation
  indefinitely; the in-memory audit `Vec` and undo stack grow
  without bound for the life of a session. A host exposing this to
  a model loop needs a requests/minute and bytes/session budget in
  `AgentPolicy`, plus audit rotation.

### 6. Medium — Audit logs: integrity, secrecy, and coverage gaps

- Core: the JSONL sink is best-effort and silent (`record_audit`,
  ~L806): if `audit_file` is unwritable, in a missing directory, or
  a directory itself, execution proceeds and only the in-memory log
  exists. The file is created with default permissions (typically
  world-readable), never fsynced, sequence numbers restart at 1
  per session and collide when sessions append to one file, and
  there is no hash chain. `Agent::new` does not enforce the
  documented "keep audit file and trash dir outside granted roots"
  — inside a root, the agent can move/trash/rename its own trail
  (and read trashed files back). Fix: validate both paths against
  the roots at construction, create the audit file 0600, surface
  sink failure as an error *before* mutating (open/check at
  construction), add a session id.
- Core audit detail leaks the search query: `plan()` records
  `Search {query:?} under …` as the dry-run detail (~L628), so a
  `content:` phrase — often the secret being searched for — lands
  in the audit file. Audit paths are the raw requested paths.
  **[eventviewer equivalent fixed here]** — its query audit detail
  embedded the query text; now logs length only. Calculator logs
  full expressions, clock logs alarm/timer labels, paint logs
  export paths, firewall logs list queries and rule names, recovery
  logs targets and echoes labels in messages. None of these is a
  credential by construction, but audit logs are exactly what gets
  exported for support; adopt the shell model's `redact_summary`
  approach (`crates/crabby-shell/src/settings_privacy_security.rs`,
  currently unwired — and note its masking misses `--password
  value`, spaced `password = value`, and `?token=` in URLs).
- `crabby-security`'s hash-chained log is the strongest design, but:
  `entries` is `pub` (truncate/rewrite + rehash is undetectable
  without an externally anchored head hash; tail truncation is
  undetectable even with verify), the canonical hash input joins
  fields with `|` unescaped so field boundaries are ambiguous, and
  in the binary the policy and audit are **session-only** — grants
  and the trail vanish on exit (`main.rs` `App::new`), while the UI
  copy implies a durable record. Its `--json` CLI prints status,
  checks, and actions with `agent_api_enabled: false` without
  consulting the master toggle or grants — fine for a local user,
  a trap if a wrapper shells out to it believing policy is
  enforced. The `api_*` payload functions likewise take no
  permission check; enforcement is entirely the caller's job.
  **[fixed here]** `set_granted` silently succeeded when the scope
  was absent from the vec, and a duplicate granted entry survived
  revocation (`is_granted` is `any`); both now behave.
- Coverage is inconsistent: core and eventviewer audit every
  attempt including denials; firewall audits reads and refusals;
  services audited only executions (**[fixed here]** — denied and
  unconfirmed control attempts are now recorded); calculator/
  clipboard/clock/paint audit control attempts but not reads
  (`history()`, `list()`, `list_alarms()`, `info()`/`pick()` return
  data unaudited — clipboard `list` in particular enumerates
  history, sensitive entries masked but countable, with no trail).

### 7. Medium — Privileged execution plans are unsealed; PATH-resolved helpers

- `crabby-firewall`: `PlannedCommand` fields are `pub` and
  `execute_plan(plan, confirmed)` runs `plan.program`/`plan.args`,
  escalating via `pkexec` when `plan.requires_privilege`. Anything
  that can call `execute_plan` can construct
  `program: "sh", args: ["-c", …]` and get a root shell behind the
  OS auth dialog (which does not reliably show the command). The
  agent session correctly returns plans for the host to execute,
  but nothing seals a plan between user confirmation and execution.
  `which("pkexec")` searches `PATH` before system dirs, so a
  user-writable `PATH` entry can substitute a fake `pkexec`
  (credential-phishing prompt) or fake backend tools; backend
  program names (`ufw`, `nft`, …) are passed bare to `pkexec`.
  `PlannedCommand::display` quotes only whitespace, so the
  confirmation/audit/`sudo …` instruction string misrepresents
  args containing quotes or shell metacharacters (rule names and
  remotes are validated to safe alphabets in `plan_create`, which
  is good; `plan_delete` on Windows interpolates an unvalidated
  parsed rule name into `name=…`).
  Fix: private fields + constructor-only plans, program allowlist
  with absolute paths from fixed dirs, proper shell quoting in
  `display`.
- `crabby-diskmgr`: no agent identity or permission set at all —
  any caller presenting `confirmed: true` (and, for destructive
  kinds, the target name as `typed_confirmation`, which the agent
  knows) can mount/unmount any non-system partition via
  `udisksctl` (PATH-resolved; polkit is the real gate). Destructive
  actions are hard-disabled (`DESTRUCTIVE_ACTIONS_ENABLED: false`)
  and system mounts are denied — the right defaults. `actor` is
  self-asserted in the audit log.
- `crabby-devmgr`: `perform_action` takes `permission` as an
  argument (finding 1); the GUI derives it from the *real* uid in
  `/proc/self/status`, not effective uid. **[fixed here]**
  `linux_execute` wrote `enable`/`remove`/`authorized` under
  whatever `sysfs_path` a device record carried;
  `with_devices` accepts caller-supplied records, so an elevated
  host could be pointed at same-named files anywhere. The
  canonical path must now be under `/sys/devices`.
- `crabby-services`: `validate_service_id` correctly rejects
  leading `-`, `/`, `..`, and shell metacharacters, and execution
  is argv-only — no shell injection found. `systemctl`/`service`
  are PATH-resolved; nothing runs through sudo. Control requires
  `can_control` *and* (via `get`) `can_read`, fail-closed.
- `crabby-recovery`: destructive actions are hard-disabled and
  plan-only, which is the right posture. But
  `plan_create_point` interpolates the label into a command preview
  (`timeshift --create --comments "{label}"`,
  `Checkpoint-Computer -Description "{label}"`) and the blocked
  reason tells the user to "run the previewed command in an admin
  terminal". `validate_label` allows `"`, `$`, backticks, and `;`,
  so an agent-supplied label is shell/PowerShell injection into a
  command the user is instructed to paste as admin. Fix:
  single-quote escaping per shell, or reject quote/`$`/backtick in
  labels. (Not patched here: worker D6 is editing this crate.)
- `crabby-paint` `export(path, …)`: any path ending `.png`/`.bmp`
  is truncated/overwritten via `fs::write`, following symlinks,
  with no scoped root and no create-new check — an agent with
  `can_control` + self-confirmation overwrites existing images (or
  a symlink target). Fix: create-new-only or an export root,
  mirroring the core API's no-overwrite rule. (Worker D7 is
  editing this crate; report-only here.)
- Shell injection elsewhere: no `sh -c`/`cmd /C` construction from
  agent data was found. `crabby-shell` launches `.desktop` `Exec`
  via argv parsing (`exec_argv`, field codes dropped) — a
  user-installed desktop file is user-trusted by definition.
  `platform::shell::open_path` passes the path as a single argv to
  `xdg-open` (a relative path starting with `-` would be parsed as
  an option; callers pass canonical/absolute paths today — add
  `--` or absolutize for defense in depth). Task manager kill
  guards pid ≤ 1 and self, argv-only.

### 8. Low-medium — Default-grant read in per-app facades

Core `AgentPolicy::default` (no roots, trash/content off),
`crabby-security` (no scopes, master toggle off), firewall
(`read_only` constructor, explicit permission set), eventviewer
(explicit grant vec; the GUI grants itself Read+Export), and
recovery (explicit set) are deny-by-default. But calculator,
clipboard, clock, paint, and services default to
`can_read: true, can_control: false, require_confirmation: true`.
Read is not harmless for clipboard history (sensitive entries are
masked and search cannot probe sensitive contents — verified in
`crabby-clipboard/src/model.rs` `search` — but non-sensitive
history, entry count, and exact sensitive-entry character counts
are exposed) or for service/alarm inventories. If a host
constructs `AgentPermissions::default()` believing it is the safe
choice, it has granted read. The untracked-in-HEAD suite crates in
the main working tree (launcher, lock, notifications,
quicksettings, search) mostly repeat the pattern; notifications is
the exception (all-off default) and lock correctly has no unlock
capability at all. Fix: default `can_read: false` with an explicit
`read_only()` constructor, as notifications does.

### 9. Low — Path/name edges in the core agent

- Windows names: rename/destination validation rejects `/`, `\`,
  `.`, `..` but not NTFS alternate data streams (`file:stream`),
  reserved device names (`CON`, `NUL`, `COM1`…), or trailing
  dot/space components. Gate a check on `cfg!(windows)` so Unix
  colon filenames keep working.
- Duplicate roots: granting the same canonical root read-only and
  read-write resolves by `max_by_key` on path length, i.e. the
  *last* equal-length grant wins — order-dependent escalation or
  restriction with no error. Dedupe in `Agent::new`, keeping the
  most restrictive access.
- `include_hidden` is an agent-chosen request field, not a host
  grant: hidden files (`.env`, `.ssh/…` if inside a root) are
  listable/searchable/readable whenever the root covers them.
  Hidden is presentation, not a boundary — `docs/AGENT_API.md`
  should say so plainly, and hosts should not grant home
  directories. Hardlinked files inside a root likewise expose
  outside content; inherent to path-based grants, worth one doc
  line. Case-insensitive filesystems rely on `canonicalize`
  returning on-disk case for the longest-root match; true on
  Windows/macOS in practice, untested in CI.
- Copy preserves source permissions (`ops::copy_file`
  `set_permissions`), including executable/setuid bits, into the
  destination. Same-owner, so no privilege gain, but an agent can
  stage an executable copy of a setuid binary inside its root.
- `Agent::new` creates `trash_dir` with `create_dir_all` following
  symlinks and accepts a trash dir inside a read-only root,
  silently making trash/undo a write path into it (see finding 6).

### Rate limiting, specifically

No agent surface rate-limits: core agent, all per-app facades,
plugin host calls (fuel per invocation only; a command can be
invoked repeatedly), firewall/services/diskmgr/devmgr actions, and
the `--json` CLIs. The only lockout in the tree is nearby-sharing's
PIN guard (`crates/core/src/nearby.rs`), which is not an agent
surface. Before MCP: per-session request budget, mutation budget,
and confirmation-prompt throttling (prompt fatigue is the realistic
attack on finding 1's fix).

## Positive controls verified

- Core: deny-by-default, canonical root containment, symlink-escape
  denial for sources/destinations/copy trees, longest-root-wins
  nesting, no delete/overwrite verbs, trash and content-search as
  separate grants, destination parent must exist, rename is
  bare-name only, plan/dry-run, every attempt audited, undo trashes
  rather than deletes. Tests cover escapes, nesting, caps, audit.
- Plugins: deny-by-default consent, grant ∩ manifest intersection,
  call-time capability checks, path scoping to current folder +
  selection with canonicalization, unknown imports fail to load,
  fuel/memory/table caps in the WASM interpreter, no Enter-to-allow
  in the consent dialog.
- Clipboard: sensitive masking, separate `can_read_sensitive`,
  sensitive reads audited, search cannot probe sensitive text,
  audit details never contain entry text.
- Security center: ChangePermissions is non-delegable, write scopes
  always need confirmation, hash-chained audit with verify,
  locked privacy toggles.
- Firewall/recovery/diskmgr/eventviewer: destructive operations
  hard-disabled or gated-refused (system-log clearing always
  refuses), typed confirmations, plan-before-execute, argv-only
  execution, validated rule names/remotes/service ids.
- No shell-string execution of agent data found anywhere; no
  `sudo` invocation (pkexec only in firewall, polkit in diskmgr).

## Fixes included in this branch

1. `crates/ui/src/plugin_wasm.rs` — `shell.open` refuses
   executable/script extensions; bounded log lines/actions/action
   text/`read_dir` collection; `save_plugin_grant` validates the
   plugin id and writes atomically via temp+rename (0600 Unix)
   instead of following a planted `grants.toml` symlink. Tests for
   each. `docs/PLUGINS.md` updated.
2. `crates/crabby-devmgr/src/lib.rs` — sysfs control writes require
   the canonical device path under `/sys/devices`. Test with a
   caller-supplied record pointing at a temp dir.
3. `crates/crabby-security/src/lib.rs` — `set_granted` updates all
   duplicate entries and inserts missing scopes instead of silent
   no-op. Test.
4. `crates/crabby-eventviewer/src/lib.rs` — query audit detail logs
   length, not query text; query limit clamped to 20k like load.
   Test asserts query text absent from audit.
5. `crates/crabby-services/src/lib.rs` — denied and unconfirmed
   agent control attempts are audit-recorded (`record_refusal`);
   existing test updated to expect refusal entries.

## Recommended order for the rest

1. Host-owned session + confirmation tokens + transport-derived
   actor (finding 1) — before any MCP/IPC wiring.
2. Core ancestor-of-root denial; Move/Trash/redo symlink
   preflight; canonical `recheck_writable` (findings 2–3).
3. Core bounded `ReadText`/`List`, directory counting, content
   search symlink skip, audit/trash placement validation, dedupe
   roots, query redaction in plan detail (findings 5–6, 9).
4. Plugin grant identity (hash + re-prompt on change/expansion),
   per-command capability intersection, unimplemented-cap handling
   (finding 4).
5. Seal firewall plans + absolute helper paths; recovery label
   quoting; paint export create-new (finding 7).
6. Default-deny read in per-app facades; rate/cumulative budgets;
   audit persistence/anchoring for security center (findings 6, 8).

## Verification

`cargo test -p ui -p crabby-devmgr -p crabby-security
-p crabby-eventviewer -p crabby-services` — all passing
(15 + 15 + 17 + 13 + 66 tests), including the new regression tests
named above. Changed files are `rustfmt`-clean.
