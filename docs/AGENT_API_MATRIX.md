# Crabby Agent API Coverage Matrix — all 34 crates

Snapshot: 2026-12-15, tracked tree at `49ff30b`. Method:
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
| MCP (Model Context Protocol) anywhere | **crabby-agent bus** — registry + MCP stdio `tools/list`/`tools/call` 1:1 with descriptors, deny-by-default grants, host confirmation; shell/settings/system-tools/notifications/search/quicksettings/launcher/widgets/wm registered in `crates/crabby-agent/src/shell_apps.rs`; lock/login deliberately **not** registered (no unlock/login verb) |
| Tests | 1,062 `#[test]` total; 37 agent-specific (incl. gate/audit-chain tests) |

## Matrix

| Crate (package, kind) | Actions | Permissions | Audit | Undo | MCP | Tests |
| --- | --- | --- | --- | --- | --- | --- |
| `app` (`crabbyfiles`, bin) — Files GUI | ◐ via `core` only; GUI crate itself has zero agent wiring (`grep agent` = 0) | ◐ file/plugin permissions, not agent grants | — | ◐ GUI ops undo, not agent | — | 0/86 |
| `core` (`crabby-core`, lib) — file engine | ● `AgentRequest` ×11: List/Stat/Search/ReadText/Copy/Move/Rename/CreateDir/Trash/Undo/Redo + `plan()` dry-run (`src/agent.rs`, 1,960 lines; `docs/AGENT_API.md`) | ● `AgentPolicy`: granted roots, `Access::ReadOnly/ReadWrite`, separate trash + content-search grants, caps | ● every attempt incl. denials/dry-runs; in-memory + optional JSONL file | ● inverse per mutation, undo+redo; undo of copy trashes it | — | 16/226 |
| `crabby-archive` (bin+lib) | — | — | — | — | — | 0/10 |
| `crabby-backup` (bin+lib) | ◐ snapshot plan/execute exists, not agent-gated | ◐ retention policy, not agent grants | — (`audited` = crypto wording only) | — (restore is the product, not agent undo) | — | 0/11 |
| `crabby-browser` (bin+lib) | ◐ UI `Action` enum only | — | — | — | — | 0/32 |
| `crabby-calculator` (bin+lib) | ● `AgentApi::actions()` ×4: evaluate/convert/clear_history/set_memory (`src/agent.rs`) | ● `AgentPermissions{can_read, can_control, require_confirmation}`, read-only default | ● every evaluation + control attempt | ◐ `undo_note` text only | — | 3/20 |
| `crabby-calendar` (bin+lib) | — | — | — | — | — | 0/24 |
| `crabby-clipboard` (bin+lib) | ● `actions()` ×5: list/get/add/delete/clear_unpinned (`src/agent.rs`) | ● read / **separate `can_read_sensitive`** / control / confirmation; sensitive entries masked by default | ● control attempts + sensitive reads | ◐ `undo_note` only | — | 2/8 |
| `crabby-clock` (bin+lib) | ● `actions()` ×6: list_alarms/next_alarm/add_alarm/set_alarm_enabled/delete_alarm/add_timer (`src/agent.rs`) | ● read/control/confirmation | ● every control attempt | ◐ `undo_note` only | — | 2/11 |
| `crabby-devmgr` (bin+lib) | ● facade `Action` ×5 + bus `devmgr.list/get/perform/audit` | ● `Permission::{ReadOnly, Operator, Admin}`; bus grant + host confirmation supplies operator/admin, unconfirmed = read-only refusal | ● `audit_log()` + bus audit | ● real: `undo_last()` via bus undo token | ● via crabby-agent | — |
| `crabby-diskmgr` (bin+lib) | ● facade `ActionKind` ×9 + bus `diskmgr.list/actions_for/plan/execute` | ● typed confirmation never taken from agent args; destructive kinds disabled/refused | ● `AuditLog` incl. refusals + bus audit | — (destructive ops never execute) | ● via crabby-agent | — |
| `crabby-eventviewer` (bin+lib) | ● facade methods + bus `eventviewer.list_sources/load/query/export/clear_view/clear_system_logs` | ● `Permission` ×4; system-log clear always refuses (descriptor says unavailable) | ● incl. denials + bus audit | — | ● via crabby-agent | — |
| `crabby-firewall` (bin+lib) | ● `AgentSession::actions()` ×6 + bus `firewall.*` 1:1; create/delete/set_enabled are **plan-only**, sealed plan returned, nothing executed | ● `Permission` ×4 + confirmation | ● hash-chained session audit + bus audit | — (plan only) | ● via crabby-agent | — |
| `crabby-image-viewer` (bin+lib) | ◐ UI `Action` only | — | — | — | — | 0/15 |
| `crabby-mail` (bin+lib) | ◐ mail `RuleAction` only | — | — | — | — | 0/18 |
| `crabby-media` (bin+lib) | — | — | — | — | — | 0/20 |
| `crabby-notes` (bin+lib) | — | — | — | — | — | 0/25 |
| `crabby-paint` (bin+lib) | ● `actions()` ×5: info/pick/export/clear/apply_filter (`src/agent.rs`) | ● read/control/confirmation (export is a control action) | ● every control attempt | ◐ canvas history is real (`can_undo/can_redo` exposed in `info`) but no agent undo verb; audit carries `undo_note` | — | 2/8 |
| `crabby-pdf` (bin+lib) | ◐ UI `Action` only | — | — | — | — | 0/28 |
| `crabby-recovery` (bin+lib) | ● bus `recovery.summary/list/get/plan_create/plan_drive` only; execute/restore/reset/write-drive **not registered** (facade disables them) | ● `Permission::{Read, Plan}`; admin ack/typed phrase never taken from agent args | ● hash-chained `AuditLog` + bus audit | — | ● via crabby-agent | — |
| `crabby-security` (bin+lib) | ◐ bus `security.actions/evaluate/status/checks/audit`; catalog write scopes have **no dispatch** and are not registered as mutations | ● `AgentScope` ×7 deny-by-default, non-delegable permission-change scope; status/checks refuse until granted + agent API enabled | ● hash-chained `AuditLog` via `authorize()` + bus audit | — | ● via crabby-agent (read/decision only) | — |
| `crabby-services` (bin+lib) | ● facade `AgentApi` + bus `services.list/get/actions_for/request_action` | ● read/control/confirmation; privilege need reported per action | ● via gate + bus audit | ◐ `undo_note` only | ● via crabby-agent | — |
| `crabby-shell` (bin+lib) | ● `src/agent.rs` facade (masked clipboard, sensitive/screenshot default-off, anti-spoof notification label) + bus `shell.*` ×12; screenshot unavailable until host enables `can_screenshot` | ● read/sensitive/control/screenshot split + confirmation | ● facade audit + bus audit | ◐ dismiss/clear notes only | ● via crabby-agent | — |
| Settings (`crabby-shell/src/settings.rs`, 16 categories) | ● `settings::AgentApi` list/get/plan_set/set/plan_reset/reset/audit + bus `settings.*` ×7; sensitive keys (auto-login/location/mic/camera) classified on descriptors, set/reset need plan + host confirmation unconditionally, secret values masked, unknown id explicit error | ● read/write split + Privacy > Agent access opt-in (writes refuse while off) | ● set/reset incl. denials + bus audit | ● set undo token restores previous value | ● via crabby-agent | — |
| `crabby-notifications` | ● facade `actions()` + bus `notifications.*` ×10 (incl. search) | ● read/dismiss/snooze/invoke/focus/permissions split + confirmation | ● facade + bus audit | ◐ history/notes | ● via crabby-agent | — |
| `crabby-search` | ● facade + bus `search.query/providers/execute/undo`; clipboard withheld in adapter, no providers attached by default (honest empty) | ● query/execute/clipboard/sensitive split | ● facade + bus audit | ● facade undo | ● via crabby-agent | — |
| `crabby-quicksettings` | ● facade + bus `quicksettings.*` ×8 incl. plan_change | ● read/control + confirmation for system changes | ● facade + bus audit | ● facade undo token | ● via crabby-agent | — |
| `crabby-launcher` | ● facade + bus `launcher.*` ×5; launch is plan-only (host spawns), discovered apps cannot launch in adapter | ● read/launch/discovered/pin split + confirmation | ● facade + bus audit | ◐ pin inverse note | ● via crabby-agent | — |
| `crabby-widgets` | ● facade + bus `widgets.*` ×8 | ● deny-by-default facade, bus grant + confirmation decides | ● facade + bus audit | ◐ remove/move notes | ● via crabby-agent | — |
| `crabby-wm` | ● facade + bus `wm.*` ×11; close unavailable until host enables `can_close`, no kill verb | ● read/control/close split; bus confirmation on all control verbs | ● facade + bus audit | ◐ inverse notes | ● via crabby-agent | — |
| `crabby-lock` / `crabby-login` | ◐ read-only privacy-filtered snapshot facades only; **not registered** in crabby-agent — no `lock.*`/`login.*` action and no unlock/login/credential verb exists (regression-tested) | ● `can_read` only, no control field exists | ● refusal audit in facade | n/a | — deliberately | — |
| `crabby-store` (bin+lib) | — (install/update state machine exists, not agent-gated) | — | — | — | — | 0/13 |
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

No agent API at all: `crabby-archive`, `crabby-backup`, `crabby-browser`,
`crabby-calendar`, `crabby-image-viewer`, `crabby-mail`, `crabby-media`,
`crabby-notes`, `crabby-pdf`, `crabby-shell`, `crabby-store`,
`crabby-task-manager`, `crabby-terminal`, `crabby-text-editor`.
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
