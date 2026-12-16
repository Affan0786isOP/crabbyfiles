# Crabby Recovery

Standalone system-recovery tool on the Crabby UI engine (own
platform/render/text/theme crates, pure Rust, no new dependencies, no
emojis — icons are drawn vectors, dialogs are opaque in every theme
including Glass).

**Safety posture first:** Crabby Recovery reads what it can verify and
plans what it cannot safely do. It never escalates privileges, never
runs Timeshift/snapper/btrfs/VSS/`tmutil` commands, and every
destructive path — restore, system reset, recovery-drive write — is
disabled by construction: the model says so, the GUI shows so, and the
agent API denies it and writes an audit entry. Creating a restore
point is gated and stops at a reviewed plan, because execution needs a
privileged helper that does not exist yet. Claiming otherwise would be
dishonest.

## Status: done vs stub

| Area | State |
| --- | --- |
| Restore-point list model (id, provider, label, created, kind, size, tags, verified) | Done |
| Linux Timeshift detection | Done, honest: binary/config presence + readable snapshot store (`/timeshift/snapshots`, `/run/timeshift/...`), points parsed from directory names + `info.json` comments/tags. Unreadable store = "No access", zero points claimed |
| Linux Snapper detection | Done, honest: binary/configs + readable `/.snapshots`, points parsed from `info.xml` (date/description/type). Same no-access rule |
| Btrfs | Detection only: root fstype from `/proc/mounts` + tools presence. Subvolume listing needs admin rights, so no snapshots are claimed; Snapper/Timeshift are the readable view |
| Windows System Restore | `vssadmin list shadows` + `reagentc /info` enumeration (needs elevation); applying stays in WinRE. Cross-checked, **unverified on hardware** |
| macOS Time Machine | `tmutil destinationinfo/listbackups/status` enumeration; restoring stays in macOS Recovery. Cross-checked, **unverified on hardware** |
| Create restore point | Gated plan only (see below); execution disabled, command preview shown for an admin terminal |
| Restore / rollback | Disabled, denied + audited |
| System reset options | Catalogued per OS with danger level and keeps-files flag; **all disabled**, "Why disabled?" dialog explains |
| Startup repair / boot options | Info catalogue per OS (boot menu, recovery mode, UEFI, WinRE, macOS Recovery, live USB, memory test); reference commands shown, never executed |
| Backup status | Derived from readable stores only: up to date (≤7 days) / stale / never run / not configured / unknown |
| Recovery-drive creator | Model only: candidate validation (removable, ≥8 GiB, not system disk, identified), steps, blockers. No device enumeration, no writes |
| Readiness score | 0–100 from verifiable facts only, always shown with its reasons |
| Semantic agent API | Done: list/get/summary/plan actions, Read/Plan permissions, append-only audit with JSON-lines export |
| GUI | Done: Light/Dark/Glass, sidebar sections (Restore points, Backup status, Startup repair, System reset, Recovery drive), selectable points table, opaque create/drive/reset dialogs, keyboard (1–5, Up/Down, F5, Tab/Esc/Enter in dialog) |
| Privileged helper | **Does not exist yet** — the blocker for create/restore/drive-write execution |

On a machine with no snapshot tooling (e.g. the dev VM: overlay root,
no Timeshift/Snapper) the honest result is readiness 0%, "Not
protected", zero points — see `recovery-glass-real-scan.png` in the
marketing screenshots. `--demo` sample data exists for layout QA only,
is badged SAMPLE DATA everywhere, its points are `verified: false`,
and the create gate explicitly rejects sample data.

## Create-point gates

`plan_create_point` evaluates every gate and returns the checklist:

1. Label valid (non-empty, ≤80 chars, no control characters).
2. Provider available (status `Available`, not merely installed).
3. Admin acknowledgement from the caller.
4. Typed phrase `CREATE RESTORE POINT` (agent callers and the GUI
   dialog both require it).
5. Not sample data.

All green still yields `executable: false` with the reason and a
command preview (`timeshift --create --comments "…" --tags O`,
`snapper -c root create --description "…"`, etc.) for review or an
admin terminal. Nothing is executed and no point is claimed.

## Semantic agent API

`agent_dispatch(state, actor, permissions, request, audit)` — every
call, allowed or denied, appends a SHA-256 hash-chained audit entry
(`seq, unix, actor, action, target, outcome, detail, prev_hash,
hash`; verify via `AuditLog::verify`, export via
`AuditLog::to_json_lines`). The log is in-memory until a host
persists it; tail truncation needs an externally anchored head
hash. Actor/permissions are caller-asserted (no session or master
switch yet), and the typed phrase is a public constant — it proves
intent in the GUI, not human presence for an agent caller, which
is acceptable only because execution stays disabled. Omitting the
phrase fails the gate; it never skips it.

| Action | Permission | Result |
| --- | --- | --- |
| `recovery.summary` | Read | Readiness + reasons, providers, point count, backups, `destructive_actions_enabled: false` |
| `recovery.list` | Read | Providers, points, boot options, reset options |
| `recovery.get` | Read | One object by semantic id: `provider:<id>`, a point id (e.g. `timeshift:2026-12-14_09-30-00`), `boot:<id>`, `reset:<id>`, `backup:<provider>` |
| `recovery.plan_create` | Plan | Gate checklist + command preview; `planned_not_executed` or `gate_failed` |
| `recovery.plan_drive` | Plan | Drive plan + blockers; never writable |
| `recovery.execute_create` | — | Always `disabled` |
| `recovery.restore` | — | Always `disabled` |
| `recovery.reset` | — | Always `disabled` |
| `recovery.write_drive` | — | Always `disabled` |

Unknown actions and missing permissions are denied and audited too.
There is deliberately no `Mutate` permission to grant.

## CLI

```
crabby-recovery [--theme light|dark|glass]
                [--section points|backup|startup|reset|drive]
                [--render out.png] [--dialog create|drive|reset]
                [--once] [--json] [--demo]
```

Env equivalents: `CRABBY_RECOVERY_THEME`, `CRABBY_RECOVERY_RENDER`.
`--once` prints the text report, `--json` prints the agent-API summary,
`--render` writes one 1180×800 frame headlessly (own fixed-Huffman PNG
encoder, zero dependencies), `--demo` uses badged sample data,
`--dialog` opens a dialog at start for QA screenshots.

## Layout

- `crates/crabby-recovery/src/lib.rs` — model, honest detection,
  parsers (Timeshift dir names/`info.json`, Snapper `info.xml`,
  `/proc/mounts`), gates, drive model, agent API + audit, CLI args,
  PNG encoder, 13 unit tests.
- `crates/crabby-recovery/src/main.rs` — GUI on the Crabby engine,
  `--once`/`--json`/`--render` modes.

The crate is intentionally **detached from the workspace** right now
(empty `[workspace]` table in its `Cargo.toml`, own `Cargo.lock`) so it
could be built in parallel without touching the root `Cargo.toml`.

## Integration steps (parent/maintainer)

1. Add `"crates/crabby-recovery"` to the root workspace `members`.
2. Remove the empty `[workspace]` table from
   `crates/crabby-recovery/Cargo.toml` and delete its local
   `Cargo.lock` (the workspace lockfile takes over; no new external
   dependencies are introduced — only the existing
   foundation/platform/render/text/ui path crates).
3. Add CI coverage like the other suite tools (`cargo test -p
   crabby-recovery`, plus a `--render` smoke screenshot if desired).
4. Packaging/launcher entry when the suite installer is ready.

## Future work (needs design + a privileged helper)

- A small privileged helper (polkit on Linux, elevated service on
  Windows, privileged helper tool on macOS) with a narrow, audited
  command surface: create point, restore point, write recovery drive
  with device-identity proof (serial + size re-confirmed), checksum
  verification, and reboot-aware restore hand-off to WinRE/macOS
  Recovery/bootloader snapshot entries.
- Real-hardware verification of the Windows VSS / macOS `tmutil` enumeration.
- Snapshot sizes via the helper (currently `None` on Linux rather
  than a guessed number).
- Device enumeration for recovery-drive candidates.

Until the helper exists, the disabled gates are the feature: the tool
tells the truth about coverage and never pretends to have protected
or restored anything.
