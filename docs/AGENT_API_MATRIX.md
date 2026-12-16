# Crabby Agent API Coverage Matrix

Snapshot: branch `feat/agent-types` on main `15dc75b` (supersedes the
2026-12-15 `49ff30b` snapshot: 34 crates, 12 facades, no bus/MCP).
P1 wiring update: browser/mail/calendar/notes/media/pdf/
archive/backup/store registered on the bus (94 actions) on
top of the terminal/task-manager/editor/viewer wiring (95
with bus meta); registry total 189 before shell/settings.
Method: crate inventory + per-crate grep for agent facades,
permissions, audit, undo, MCP, shared-types use, and `#[test]` counts
(1,709 by grep across the tree; CI is the authority).

Legend: ● agent-exposed · ◐ partial · — none · n/a engine crate.
"Shared" = uses `crabby-agent-types` (see
`docs/AGENT_SECURITY_MODEL.md`).

## Summary counts

| Measure | Count |
| --- | --- |
| Crate directories | 45 (44 workspace + 1 excluded `tls-rustls` prototype) |
| Crates with a semantic agent facade | **34** (27 with `src/agent.rs` incl. `core` + 7 lib-embedded: devmgr, diskmgr, eventviewer, firewall, recovery, security, services) |
| …with explicit permissions + audit | 34 / 34 (deny-by-default or read-only default; audit incl. refusals) |
| …on shared `crabby-agent-types` | **4** (`core`, calculator, notes, devmgr) — rest still local redefinitions, migration recipe in the security model |
| Agent bus | ● `crabby-agent`: registry, deny-by-default grants, confirmation prompts, plans, audit, undo ids |
| MCP | ● stdio JSON-RPC (`crabby-agent-mcp`) + authenticated local IPC; no network listener |
| Apps registered on the bus | **5** (files/core, calculator, clock, clipboard, paint) — other 29 facades are library-only |
| Real agent undo verb | `core` undo+redo, devmgr `undo_last`, bus `bus.undo` for registered mutations |
| Undo as `undo_note` text only | most app facades (archive, backup, browser, calculator, calendar, clipboard, clock, image-viewer, launcher, mail, media, notes, notifications, paint, pdf, services, shell, store, task-manager, terminal, widgets, wm, …) |
| No undo story | diskmgr, eventviewer, firewall, lock, login, recovery, security (several by design: destructive/plan-only) |
| Session quota/expiry | `core` only (100k requests / 10k mutations default, optional expiry) |

## Matrix

| Crate | Facade | Shared | Undo | Tests |
| --- | --- | --- | --- | --- |
| `app` (CrabbyFiles GUI) | ◐ via `core`; GUI has no agent host wiring | — | ◐ GUI ops | 86 |
| `core` (file engine) | ● typed `AgentRequest` ×11 + `plan()`; roots incl. `Deny` carve-outs, sensitive-name denial, Windows-unsafe name rejection, quota/expiry | ● | ● undo+redo | 244 |
| `crabby-agent` (bus) | ● registry + MCP stdio + IPC, 5 apps registered | — | ● undo ids | 2 |
| `crabby-agent-types` | n/a shared vocabulary crate (zero deps) | ● | n/a | 5 |
| `crabby-archive` | ● `src/agent.rs` | — | ◐ note | 15 |
| `crabby-backup` | ● `src/agent.rs` | — | ◐ note | 15 |
| `crabby-browser` | ● `src/agent.rs` | — | ◐ note | 52 |
| `crabby-calculator` | ● evaluate/convert/clear_history/set_memory | ● | ◐ note | 19 |
| `crabby-calendar` | ● `src/agent.rs` | — | ◐ note | 28 |
| `crabby-clipboard` | ● incl. separate sensitive-read grant | — | ◐ note | 8 |
| `crabby-clock` | ● alarms/timers | — | ◐ note | 10 |
| `crabby-devmgr` | ● Enable/Disable/Uninstall/UpdateDriver/Rescan, Operator/Admin | ● `Permission` alias + audit projection | ● `undo_last` | 17 |
| `crabby-diskmgr` | ● plan/execute, destructive gated/disabled | — | — by design | 14 |
| `crabby-eventviewer` | ● list/load/query/export/clear | — | — | 18 |
| `crabby-firewall` | ● plan-only session | — | — | 17 |
| `crabby-image-viewer` | ● `src/agent.rs` | — | ◐ note | 20 |
| `crabby-launcher` | ● `src/agent.rs` | — | ◐ note | 16 |
| `crabby-lock` | ● `src/agent.rs` | — | — | 13 |
| `crabby-login` | ● `src/agent.rs` | — | — | 14 |
| `crabby-mail` | ● `src/agent.rs` | — | ◐ note | 36 |
| `crabby-media` | ● `src/agent.rs` | — | ◐ note | 39 |
| `crabby-notes` | ● bodies behind `can_read_sensitive`, audited | ● | ◐ note | 29 |
| `crabby-notifications` | ● `src/agent.rs` | — | ◐ note | 33 |
| `crabby-paint` | ● info/pick/export/clear/filter | — | ◐ note (canvas history real, no agent verb) | 7 |
| `crabby-pdf` | ● `src/agent.rs` | — | ◐ note | 30 |
| `crabby-quicksettings` | ● `src/agent.rs` | — | ◐ | 20 |
| `crabby-recovery` | ● string dispatch, destructive denied | — | — | 16 |
| `crabby-search` | ● `src/agent.rs` | — | ◐ | 14 |
| `crabby-security` | ◐ scope catalog + policy evaluate + hash-chained audit; still no dispatch/execute | — | — | 23 |
| `crabby-services` | ● list/get/actions/request + confirmation gate | — | ◐ note | 16 |
| `crabby-shell` | ● `src/agent.rs` (+ settings-internal permission models) | — | ◐ | 349 |
| `crabby-store` | ● `src/agent.rs` | — | ◐ note | 23 |
| `crabby-suite-ui` | n/a shared UI | — | n/a | 8 |
| `crabby-task-manager` | ● `src/agent.rs` | — | ◐ note | 14 |
| `crabby-terminal` | ● `src/agent.rs` | — | ◐ note | 15 |
| `crabby-text-editor` | ● `src/agent.rs` | — | ◐ editor history, no agent verb | 21 |
| `crabby-widgets` | ● `src/agent.rs` | — | ◐ note | 24 |
| `crabby-wm` | ● `src/agent.rs` | — | ◐ note | 19 |
| `foundation` / `platform` / `render` / `text` / `ui` | n/a engine (ui hosts the WASM plugin capability system) | — | n/a | 85/88/73/32/77 |
| `shell-dll` | n/a Explorer thumbnail COM | — | n/a | 4 |
| `tls-rustls` (excluded) | n/a rustls prototype | — | n/a | 1 |

## Shape status

The five historical shapes (typed core; `AgentApi`+permissions+
`actions()`; manager `Permission`+plan/execute; session/dispatch
variants; catalog-only security) still exist, but the vocabulary is
now defined once in `crabby-agent-types` and 4 representative
facades (core files, devmgr system tool, notes, calculator) are
migrated. The bus/MCP transport exists; the gap is registration
(5 of 34 facades) and migrating the remaining local type
redefinitions (recipe in `docs/AGENT_SECURITY_MODEL.md`).

## Recommended order

1. Register the already-migrated/high-value facades on the bus
   (notes, services, terminal, task-manager, store) behind host
   confirmation; never expose caller-asserted `confirmed` directly.
2. Migrate remaining facades to `crabby-agent-types` in batches
   (clipboard/clock/paint first — bus-registered, same shape as
   calculator).
3. Give security a dispatch function; add session quota/expiry to
   non-file facades; bind plugin grants to code hash + re-prompt.
4. Real undo verbs where an inverse exists (services start↔stop,
   clock add↔delete, clipboard delete→restore, paint/text-editor).

## Update: high-risk facades wired into the unified registry

Terminal, Task Manager, Text Editor, and Image Viewer facades
(now in main) are registered in `crabby-agent`
(`src/ttev.rs`), bringing the unified registry/MCP tool list
from 35 to **95 actions** (terminal 12 + task_manager 12 +
text_editor 19 + image_viewer 17, unavailable verbs included
and listed `available: false`, never grantable). Sensitive
reads are excluded from `readonly` and need separate host
capability flags (all default off); destructive verbs are
host-confirmation-only (host-approved single-use tokens;
client `_confirmed` never approves them); audit detail for those actions carries outcome codes
only. See `docs/AGENT_BUS.md`. The summary counts above are
the original 2026-12-15 snapshot and predate this wiring.
