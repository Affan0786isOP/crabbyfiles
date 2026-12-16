# Crabby Agent API Coverage Matrix — all 34 crates

Snapshot: 2026-12-15, tracked tree at `49ff30b`.
**Updated 2026-12-15 (P1 registry wiring):** the nine P1 apps
(browser, mail, calendar, notes, media, pdf, archive, backup,
store) all have `src/agent.rs` facades in main and are now
registered in the unified `crabby-agent` registry / MCP server
(94 actions: 91 catalog verbs + `pdf.add_highlight`,
`backup.list_snapshots`, `backup.history`; 129 registry actions
total incl. `bus.*`). Their matrix rows below reflect this; the
rest of the snapshot (crate counts, other rows) is unchanged
from `49ff30b` and should be re-run wholesale after Batch D/E
integration settles. See `docs/AGENT_BUS.md`. Method:
`cargo metadata --no-deps` (33 workspace members) plus the one excluded
crate (`crates/tls-rustls`, ADR 0002 prototype) = **34 crate directories**;
per-crate `grep` for agent actions / permissions / audit / undo / MCP and
`#[test]` counts. Untracked crates appearing during parallel Batch D work
(`crabby-launcher`, `crabby-lock`, `crabby-notifications`,
`crabby-quicksettings`, `crabby-search` at scan time) are **not** in the
34; they are listed under "Missing apps" because that is what they fill.

Legend: ● agent-exposed · ◐ partial / note-only / underlying non-agent
capability · — none · n/a engine crate (no agent surface expected).
"Tests" = agent-specific tests / total `#[test]` in the crate.

## Summary counts

| Measure | Count |
| --- | --- |
| Crate directories inventoried | 34 (33 workspace + 1 excluded prototype) |
| User-facing binaries | 26 (`app` = CrabbyFiles + 25 `crabby-*` apps) |
| Libraries | 6 (`core`, `foundation`, `platform`, `render`, `text`, `ui`) |
| Other | 1 cdylib (`shell-dll`), 1 excluded prototype (`tls-rustls`) |
| Crates with a semantic agent API | **12 / 34** (`core` + 11 apps) |
| Standalone apps with agent API | **11 / 25** `crabby-*` |
| …with explicit permissions | 12 / 12 agent crates |
| …with an audit log | 12 / 12 agent crates |
| …with a real agent undo verb/inverse | **2** (`core` undo+redo, `crabby-devmgr` `undo_last`) |
| …with undo as audit `undo_note` only | 5 (calculator, clipboard, clock, paint, services) |
| …with no undo story | 5 (diskmgr, eventviewer, firewall, recovery, security) |
| MCP (Model Context Protocol) anywhere | **1 crate** — `crabby-agent` (added after this snapshot): unified registry + MCP stdio + authenticated local IPC over files/calculator/clock/clipboard/paint and the nine P1 apps (129 actions); facades themselves remain library APIs |
| Tests | 1,062 `#[test]` total; 37 agent-specific (incl. gate/audit-chain tests) |

## Matrix

| Crate (package, kind) | Actions | Permissions | Audit | Undo | MCP | Tests |
| --- | --- | --- | --- | --- | --- | --- |
| `app` (`crabbyfiles`, bin) — Files GUI | ◐ via `core` only; GUI crate itself has zero agent wiring (`grep agent` = 0) | ◐ file/plugin permissions, not agent grants | — | ◐ GUI ops undo, not agent | — | 0/86 |
| `core` (`crabby-core`, lib) — file engine | ● `AgentRequest` ×11: List/Stat/Search/ReadText/Copy/Move/Rename/CreateDir/Trash/Undo/Redo + `plan()` dry-run (`src/agent.rs`, 1,960 lines; `docs/AGENT_API.md`) | ● `AgentPolicy`: granted roots, `Access::ReadOnly/ReadWrite`, separate trash + content-search grants, caps | ● every attempt incl. denials/dry-runs; in-memory + optional JSONL file | ● inverse per mutation, undo+redo; undo of copy trashes it | — | 16/226 |
| `crabby-archive` (bin+lib) | ● `actions()` ×6: list/test_integrity/read_entry/extract/extract_replace/create_archive (`src/agent.rs`) | ● read / **separate `can_read_content`** / control / **separate `can_overwrite`** / confirmation; extract/create confined to host `allowed_root` | ● control attempts + content reads | ◐ `undo_note` only (delete extracted/created files) | ● via `crabby-agent` registry/MCP | agent tests in crate + registry tests |
| `crabby-backup` (bin+lib) | ● `actions()` ×7: list_jobs/verify/plan_restore/run_backup/execute_restore/execute_restore_overwrite/apply_retention (+ list_snapshots/history methods) | ● read/control / **separate `can_overwrite`** / **separate `can_prune`** / confirmation | ● control attempts + verify/plan | ◐ `undo_note` only (pruned snapshots unrecoverable) | ● via `crabby-agent` registry/MCP | agent tests in crate + registry tests |
| `crabby-browser` (bin+lib) | ● `actions()` ×16 incl. honest unavailable start_download/set_privacy_settings | ● read / **separate `can_read_history`** / control / confirmation (erase always confirms; privacy settings never delegable) | ● control attempts + history reads | ◐ `undo_note` only | ● via `crabby-agent` registry/MCP | agent tests in crate + registry tests |
| `crabby-calculator` (bin+lib) | ● `AgentApi::actions()` ×4: evaluate/convert/clear_history/set_memory (`src/agent.rs`) | ● `AgentPermissions{can_read, can_control, require_confirmation}`, read-only default | ● every evaluation + control attempt | ◐ `undo_note` text only | — | 3/20 |
| `crabby-calendar` (bin+lib) | ● `actions()` ×10 incl. unavailable import_ics/send_invitation | ● read / **separate `can_read_details`** / control / confirmation | ● control attempts + detail reads/export | ◐ `undo_note` only | ● via `crabby-agent` registry/MCP | agent tests in crate + registry tests |
| `crabby-clipboard` (bin+lib) | ● `actions()` ×5: list/get/add/delete/clear_unpinned (`src/agent.rs`) | ● read / **separate `can_read_sensitive`** / control / confirmation; sensitive entries masked by default | ● control attempts + sensitive reads | ◐ `undo_note` only | — | 2/8 |
| `crabby-clock` (bin+lib) | ● `actions()` ×6: list_alarms/next_alarm/add_alarm/set_alarm_enabled/delete_alarm/add_timer (`src/agent.rs`) | ● read/control/confirmation | ● every control attempt | ◐ `undo_note` only | — | 2/11 |
| `crabby-devmgr` (bin+lib) | ● `Action` ×5: Enable/Disable/Uninstall/UpdateDriver/Rescan, `perform_action` | ● `Permission::{ReadOnly, Operator, Admin}` per action + confirmation for destructive | ● `audit_log()` with actor/permission/result | ● real: `Action::inverse()` + `undo_last()` (disable→enable, uninstall→rescan) | — | 3/14 |
| `crabby-diskmgr` (bin+lib) | ● `ActionKind` ×9 (Refresh…ResizePartition), `actions_for`/`plan`/`execute`, dry-run | ● `Permission::{Allowed, RequiresConfirmation, Denied, NotImplemented}` + typed confirmation; destructive kinds gated/disabled | ● `AuditLog` (JSON) incl. refusals | — (by design: destructive ops never execute) | — | 2/11 |
| `crabby-eventviewer` (bin+lib) | ● `AgentApi` methods: list_sources/load/query/export/clear_view/clear_system_logs (no `actions()` catalog) | ● `Permission::{ReadLogs, ExportLogs, ClearView, ClearSystemLogs}`; system-log clear grantable in name, always refuses | ● incl. denials | — | — | 1/15 |
| `crabby-firewall` (bin+lib) | ● `AgentSession::actions()` ×6 `firewall.*`; `request_create/delete/set_enabled` are **plan-only**, agent layer executes nothing | ● `Permission::{Read, CreateRule, DeleteRule, ToggleFirewall}` + confirmation | ● actor/action/target/outcome | — | — | 1/14 |
| `crabby-image-viewer` (bin+lib) | ◐ UI `Action` only | — | — | — | — | 0/15 |
| `crabby-mail` (bin+lib) | ● `actions()` ×13 incl. unavailable delete_permanently/sync_account; send_message always refuses (no SMTP in facade), queue_draft queues only | ● read / **separate `can_read_body`** / control / **separate `can_send`** (queue) / confirmation | ● control attempts + body reads | ● bus undo for mark_read/set_flagged; else `undo_note` | ● via `crabby-agent` registry/MCP | agent tests in crate + registry tests |
| `crabby-media` (bin+lib) | ● `actions()` ×9: search/player_info/play/pause/enqueue/clear_queue/clear_playlist/remove_from_library/scan | ● read/control / **separate `can_scan`** / confirmation for destructive | ● every control attempt | ◐ `undo_note` only | ● via `crabby-agent` registry/MCP | agent tests in crate + registry tests |
| `crabby-notes` (bin+lib) | ● `actions()` ×16 incl. unavailable purge_note/export_notes | ● read / **separate `can_read_body`** / control / confirmation | ● control attempts + body reads | ● bus undo trash↔restore, pin/archive toggles; else `undo_note` | ● via `crabby-agent` registry/MCP | agent tests in crate + registry tests |
| `crabby-paint` (bin+lib) | ● `actions()` ×5: info/pick/export/clear/apply_filter (`src/agent.rs`) | ● read/control/confirmation (export is a control action) | ● every control attempt | ◐ canvas history is real (`can_undo/can_redo` exposed in `info`) but no agent undo verb; audit carries `undo_note` | — | 2/8 |
| `crabby-pdf` (bin+lib) | ● `actions()` ×8 (+ add_highlight method) | ● read / **separate `can_read_text`** / control / confirmation for destructive | ● control attempts + text reads/search | ◐ `undo_note` only | ● via `crabby-agent` registry/MCP | agent tests in crate + registry tests |
| `crabby-recovery` (bin+lib) | ● `agent_dispatch` string actions ×4: `recovery.list/get/summary/plan_create`; destructive always denied | ● `Permission::{Read, Plan}` + `Actor::{Human, Agent, System}`, admin ack + typed phrase | ● `AuditLog` JSONL, denials recorded | — | — | 1/13 |
| `crabby-security` (bin+lib) | ◐ `AGENT_ACTIONS` catalog ×10 `security.*` + `AgentPolicy::evaluate` → `Decision`, but **no dispatch/execute function** | ● `AgentScope` ×7 (`security.status.read` … `security.permissions.change`), deny-by-default, non-delegable scopes | ● hash-chained `AuditLog` (`prev_hash`/`hash`, `verify()`, serialize/parse) — strongest audit in the suite | — | — | 2/16 |
| `crabby-services` (bin+lib) — origin of the suite pattern | ● `AgentApi::list/get/actions_for/request_action`, `Action` ×5: Start/Stop/Restart/Enable/Disable | ● `AgentPermissions{can_read, can_control, require_confirmation}` + `ConfirmationGate` shared with GUI | ● via gate, every attempt | ◐ `undo_note` in `ActionDescriptor` only | — | 2/13 |
| `crabby-shell` (bin+lib) | ◐ UI `Action` only; settings/launcher/notifications are shell-internal | ◐ app-permission model in settings, not agent grants | — | — | — | 0/14 |
| `crabby-store` (bin+lib) | ● `actions()` ×6: search/installed/update_offers/load_manifest/install/uninstall | ● read/control/confirmation + host-pinned signing key (none = no manifest/install) + verified signed manifest, no downgrade | ● every control attempt | ◐ `undo_note` only (uninstall/reinstall) | ● via `crabby-agent` registry/MCP | agent tests in crate + registry tests |
| `crabby-task-manager` (bin+lib) | — (kill-process exists in GUI, ungated for agents) | — | — | — | — | 0/10 |
| `crabby-terminal` (bin+lib) | — | — | — | — | — | 0/9 |
| `crabby-text-editor` (bin+lib) | ◐ UI `Action` only | — | — | ◐ real editor undo/redo history, not agent-exposed | — | 0/16 |
| `foundation` (lib) — geometry/color/crypto | n/a | n/a | n/a (`audited` = ADR 0002 crypto wording) | n/a | — | 0/84 |
| `platform` (lib) — OS layer | n/a | n/a | n/a | n/a | — | 0/88 |
| `render` (lib) — software renderer | n/a | n/a | n/a | n/a | — | 0/73 |
| `shell-dll` (`crabby-shell-dll`, cdylib) — Explorer thumbnail COM | n/a | n/a | n/a | n/a | — | 0/4 |
| `text` (`crabby-text`, lib) — TrueType/shaping | n/a | n/a | n/a | n/a | — | 0/40 |
| `tls-rustls` (lib, **excluded** from workspace) — rustls prototype | n/a | n/a | n/a | n/a | — | 0/10 |
| `ui` (lib) — widget engine | ◐ adjacent: plugin system (`PluginAction`, `PermissionSet`, `PluginRuntime` in `src/plugin.rs`) is the closest shared permission model, but it is for plugins, not agents | ◐ plugin permissions | — | ◐ widget-level undo/redo | — | 0/63 |

## Shape inconsistency (the real gap behind the counts)

The 12 agent APIs share intent — explicit permissions, confirmation for
control/destructive actions, audit of every attempt — but **not a shared
type or transport**. Five shapes coexist:

1. Typed request/response + policy + plan/execute (`core`).
2. `AgentApi` + `AgentPermissions{can_read, can_control,
   require_confirmation}` + `actions() -> Vec<ActionInfo>` + `audit()`
   (calculator, clipboard, clock, paint, services — each redefines
   `AgentPermissions`/`AuditEntry`/`ActionInfo` locally).
3. Manager facade with `Permission` enum + `perform_action`/`plan`/
   `execute` (devmgr, diskmgr).
4. Session/dispatch variants (firewall `AgentSession` plan-only,
   recovery `agent_dispatch` string actions, eventviewer `AgentApi`
   without a catalog).
5. Catalog + policy evaluation only, no executor (security).

There is no shared agent-types crate, no agent bus, and no MCP server:
every facade header says the same thing — library-only, "a future suite
agent bus can expose it once transport + caller authentication exist"
(calculator `src/agent.rs`). An external agent today can drive **none**
of the 12 without linking Rust against each crate individually.

## Missing agent coverage (14 of 25 standalone apps)

No agent API at all (updated): `crabby-image-viewer`, `crabby-shell`,
`crabby-task-manager`, `crabby-terminal`, `crabby-text-editor`.
(The nine P1 apps listed here at snapshot time — archive, backup,
browser, calendar, mail, media, notes, pdf, store — now have
facades and are wired into the `crabby-agent` registry/MCP.)
Highest-risk ungated capabilities among these: terminal (arbitrary
commands), task-manager (kill process), store (install/update), backup
(restore), mail (send), browser (navigation/downloads). Lowest-risk /
read-mostly wins: calendar, notes, media, image-viewer, pdf.
`app` (CrabbyFiles GUI) is covered semantically by `core::agent` but
the GUI never constructs an `Agent`, so there is no approval-prompt
host integration yet (`docs/AGENT_API.md` describes it as guidance).

## Missing apps (no standalone crate in the tracked 34)

Roadmap/shell-promised, currently shell-internal or absent
(`docs/ROADMAP.md` Phase 2, `docs/DISTRO.md`):

- **Settings / Control Center** — `crabby-shell/src/settings.rs` only,
  no `crabby-settings` crate.
- **Launcher / search overlay** — shell-internal start menu; no
  `crabby-launcher` or `crabby-search` in the tracked tree.
- **Notification center** — shell-internal "Alerts" panel; explicitly
  no D-Bus `org.freedesktop.Notifications` server yet
  (`docs/DISTRO.md`).
- **Lock screen** and **quick settings** — absent entirely.
- **Screenshot / snipping** — shell-internal "Shot" (shell desktop
  only, no compositor capture protocol); no standalone app.

(The five untracked crates seen during this scan — launcher, lock,
notifications, quicksettings, search — are parallel workers filling
exactly the first four bullets; re-run this matrix after they land.)

No crate and no roadmap commitment found (suite-completeness gaps, not
promised work): contacts, weather, maps, to-do/tasks, voice recorder,
camera, scanner (only a `scan` module inside `crabby-pdf`), fonts
viewer, character map, help/about, remote desktop. Also missing as
infrastructure rather than an app: a shared **agent bus / MCP server**
crate and a shared **agent-types** crate (see above).

## Recommended order

1. Extract shared agent types (`AgentPermissions`, `AuditEntry`,
   `ActionInfo`, confirmation gate) into one place (`ui` or a new
   `crabby-agent` crate) before adding the next facade — 5 local
   redefinitions already exist.
2. Add the transport once (MCP server over the shared types, caller
   authentication, security-center scopes as the grant UI — security
   already has the scope catalog, policy evaluator, and hash-chained
   audit; it only lacks dispatch).
3. Give security a dispatch function and paint/text-editor real agent
   undo verbs; convert the 5 `undo_note`-only facades where an inverse
   exists (services start↔stop, clock add↔delete, clipboard
   delete→restore).
4. Cover the ungated high-risk apps (terminal, task-manager, store,
   backup) with plan/confirmation/audit before the read-mostly ones.
