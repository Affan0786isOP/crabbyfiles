# Crabby Services

Standalone service manager in the Crabby suite, built on the same
pure-Rust UI engine as CrabbyFiles and Crabby Task Manager (own
platform/render/text/theme crates, no frameworks, no new
dependencies, vector icons only).

Crate: `crates/crabby-services` (`src/lib.rs` core + `src/main.rs`
GUI). It currently carries its own `[workspace]` table and
`Cargo.lock` so it can be built and tested in isolation without
touching the root workspace; see Integration below.

## What it does

- Lists services with running / exited / stopped / failed /
  starting / stopping state and startup state (enabled, disabled,
  static, masked).
- Summary cards (running, stopped, failed, enabled at boot),
  full-text search over name/id/description, and filter chips
  (All, Running, Stopped, Failed, Enabled, Disabled).
- Detail pane for the selected service: status, startup, load
  state, source backend, main PID, memory, tasks, restarts,
  active-since, exec command and unit file path (systemd `show`).
- Start / Stop / Restart / Enable / Disable, each behind an
  **opaque confirmation dialog** (also in Glass) that states the
  consequence, shows the exact command that will run, and gives the
  undo action. Unavailable actions are disabled with a reason
  (already running, static unit, masked, ...).
- Privilege failures are reported honestly ("this needs
  administrator privileges ...") with the service manager's own
  message attached. Crabby Services never runs `sudo`/`pkexec`
  behind the user's back; a polkit prompt from systemd itself is
  the only escalation path.
- Light / Dark / Glass themes, keyboard navigation (type to
  search, Up/Down, PageUp/PageDown, F5, Enter/Esc in the dialog).

## Backends

| Platform | Listing | Detail | Control | Status |
| --- | --- | --- | --- | --- |
| Linux (systemd) | `systemctl list-units` + `list-unit-files` parsing | `systemctl show` parsing | `systemctl start/stop/restart/enable/disable` | Real |
| Linux (no systemd) | `/etc/init.d` fallback, state honestly Unknown | not available | `service <name> start/stop/restart`; enable/disable reported unsupported | Real, reduced |
| Windows | `sc.exe query` parser written and tested | — | command previews written | Stub: enumeration/control not wired to SCM yet; UI says so |
| macOS | `launchctl list` parser written and tested | — | command previews written | Stub: enumeration/control not wired to launchd yet; UI says so |

Control commands always run as an argument vector (never a shell)
and service ids are validated first (no leading `-`, no `/`, no
`..`, restricted charset), so a crafted unit name cannot become a
`systemctl` flag.

Unloaded units from `list-unit-files` are merged into the list as
stopped services, so a disabled service can still be found,
enabled and started. Template units (`foo@.service`) are skipped.

## Semantic agent API

`crabby_services::AgentApi` is a UI-free facade for agents:

- `list(query, filter)`, `get(id)` — read side.
- `actions_for(id)` — every action with `allowed`, `reason`,
  `requires_confirmation`, `requires_privilege`, exact `command`
  preview and `undo_note`, so an agent can plan without guessing.
- `request_action(id, action, confirmed)` — control side.
- `audit()` — every executed/refused attempt with sequence number,
  command, outcome and undo note.

Permissions are explicit (`AgentPermissions`): read and control are
separate grants, control is off by default, and confirmation is
required by default. An unconfirmed control request only arms the
gate and returns what must be confirmed; it never executes and is
not recorded as an execution. The GUI uses the same
`ConfirmationGate`, so dialog and agent paths share semantics.

`--json` prints the service list in the agent API's JSON shape;
`--once` prints a text table.

## CLI

```
crabby-services [--theme light|dark|glass] [--render out.png] [--once] [--json]
  --render <path>   headless PNG (env CRABBY_SERVICES_RENDER)
  --confirm-dialog  with --render, arm a Stop confirmation for visual QA
```

## Tests

Parser/state tests cover `list-units` (including the failed-unit
bullet), unit-file merging, `systemctl show`, the init.d fallback,
`sc.exe` and `launchctl` parsers, search/filter/sort, action
availability and command previews, id-injection rejection,
privilege-error wording, the confirmation gate (cancel, confirm,
audit, undo), agent permissions/confirmation/audit, JSON, CLI
parsing and the PNG writer.

```
cargo test --manifest-path crates/crabby-services/Cargo.toml
```

## Integration

1. Add `"crates/crabby-services"` to the root `Cargo.toml`
   workspace members.
2. Delete the standalone `[workspace]` table from
   `crates/crabby-services/Cargo.toml` and its local `Cargo.lock`
   (the root lockfile then covers it; no new dependencies are
   introduced beyond the existing foundation/platform/render/
   crabby-text/ui path deps).
3. Wire Windows SCM (`OpenSCManager`/`EnumServicesStatusEx`/
   `StartService`/`ControlService`/`ChangeServiceConfig`) and
   macOS launchd (`launchctl` via the existing parsers, or the
   XPC API) behind the existing backend enum; the parsers, command
   previews, gate and agent API already cover those shapes.
4. Optional: D-Bus systemd API instead of `systemctl` subprocesses
   for live change notifications; user units (`--user`) as a
   second scope toggle; journal tail in the detail pane.
