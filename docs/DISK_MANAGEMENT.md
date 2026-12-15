# Crabby Disk Management

Standalone system tool in the Crabby suite: disks, partitions and
mounted volumes with capacity/free bars and a graphical partition
map, on the Crabby UI engine (own platform/render/text/theme
crates). No new dependencies, no C code compiled, no frameworks,
no webview, no emoji icons (all icons are vector-drawn).

Crate: `crates/crabby-diskmgr` (binary `crabby-diskmgr`).

## Status: done vs stub

Done (Linux, verified in the dev VM):

- Disk discovery from `/sys/block`: size, model, vendor, removable,
  read-only, rotational (HDD vs SSD/flash), device-mapper name,
  partition subdirectories (size, start sector, read-only).
- Fallback grouping from `/proc/partitions` if `/sys/block` is
  unreadable.
- Mounted volumes from `/proc/mounts` (octal-unescaped, pseudo
  filesystems filtered, overmounts de-duplicated), resolved back to
  kernel devices including `/dev/mapper/<name>` -> `dm-N`.
- Per-volume usage (total / used / free / available, used %, near-
  full pressure levels) via `statvfs(2)`. std has no statvfs
  wrapper, so this is a direct FFI declaration of the libc symbol,
  the same approach the platform crate uses for OS APIs; no `libc`
  crate and nothing compiled from C.
- Filesystem type from the mount table; label and UUID from
  `/dev/disk/by-label` and `/dev/disk/by-uuid` symlinks. Unmounted
  partitions report filesystem "unknown" rather than guessing
  (blkid probing usually needs root and is not spawned).
- Graphical partition map (proportional segments, unallocated
  space, click to select), disk list, partition table with usage
  bars, mounted-volumes list sorted most-full first, summary cards.
- Light / Dark / Glass themes. Glass is chrome only: confirmation
  dialogs are always opaque, with a red border for destructive
  actions.
- Semantic agent API (below), CLI `--once` / `--json` /
  `--actions <id>`, headless `--render out.png` screenshots.

Stub / not implemented (honest placeholders, never fabricated):

- Drive health: always `Unknown (SMART/NVMe health logs are not
  read yet)`. Future work: SMART via ATA/NVMe pass-through in the
  platform layer, or parsing `smartctl -j` where available.
- Windows enumeration: drive-letter volumes via kernel32 FFI (volume view, not physical layout; unverified on hardware).
  Planned: `GetLogicalDrives` + `IOCTL_DISK_GET_DRIVE_LAYOUT_EX` +
  `GetDiskFreeSpaceEx` behind the same API.
- macOS enumeration: `diskutil list/info` parsing (unverified on hardware).
  Planned: DiskArbitration (or `diskutil list -plist` parsing).
- Destructive actions (format, create/delete/resize partition):
  described, risk-labelled, permission-checked and typed-
  confirmation-gated, but execution is disabled by default
  (`DESTRUCTIVE_ACTIONS_ENABLED = false`) and returns
  `NotImplemented` even after a correct typed confirmation.
- Filesystem check (fsck) and label editing: described as
  `NotImplemented` actions.

## Safety model

- Risk levels: `ReadOnly` (refresh), `Safe` (mount/unmount),
  `Caution` (check filesystem, change label), `Destructive`
  (format, create/delete/resize partition, labelled
  "DANGEROUS - destroys data").
- Permissions are evaluated per target against live state:
  system mounts (`/`, `/boot`, `/boot/efi`, `/usr`, `/var`, `/etc`,
  `/home`, `/root`, and anything under `/boot/`, `/usr/`, `/etc/`,
  `/sys/`, `/proc/`, `/dev/`) and read-only devices are `Denied`
  for unmount and for every destructive action.
- Mount/unmount are the only runnable mutations. They require an
  explicit confirmation dialog, then run `udisksctl mount|unmount
  -b <device>` so polkit, not this process, authorizes the user.
  This tool never runs as root and never spawns `mount` directly.
- Destructive actions require typing the exact target name
  (e.g. `sdb1`) to enable the confirm button, and still refuse to
  execute in this build. Enabling them is a deliberate future
  decision that must land with real platform implementations and
  tests on sacrificial media.
- Every plan/execute attempt, including refusals and dry runs, is
  appended to an in-memory audit log (`seq`, unix time, actor,
  action, target, outcome, detail) with JSON export.

## Semantic agent API

`crabby_diskmgr::DiskManager` holds one snapshot plus the audit
log:

- `list_disks()`, `get_disk(id)`, `get_partition(id)`,
  `list_volumes()`
- `usage_for(id)` - by partition name, disk name, or mount point
- `actions_for(id)` - `ActionDescriptor`s with kind, risk,
  permission, typed-confirmation requirement and explanation
- `plan(&ActionRequest)` - validates permissions/confirmations and
  returns an inspectable `ActionPlan` (including exact argv)
  without running anything
- `execute(&ActionRequest)` - honours `dry_run`; only mount/unmount
  can actually run (via udisksctl); destructive requests hit the
  disabled gate after full confirmation checks
- `snapshot_to_json()`, `actions_to_json()`, `audit.to_json()`

`ActionRequest` carries `kind`, `target_id`, `typed_confirmation`,
`confirmed`, `dry_run`, and `actor` (`"gui"`, `"cli"`, or an agent
identifier) so audit entries say who asked.

## CLI

```
crabby-diskmgr [--theme light|dark|glass] [--render out.png]
               [--once] [--json] [--actions <id>]
```

Env equivalents: `CRABBY_DISKMGR_THEME`, `CRABBY_DISKMGR_RENDER`.
`CRABBY_DISKMGR_RENDER_DIALOG=format|delete|mount|unmount` opens
that confirmation dialog in the rendered frame for visual QA.

In the window: click a disk / partition / map segment to select,
Up/Down change disk, F5 refreshes, Delete opens the (gated) delete
dialog, Escape cancels a dialog, Enter confirms when enabled.

## Integration

The crate is intentionally **not** in the root workspace yet, to
avoid conflicting with parallel suite work. Its `Cargo.toml`
carries an empty `[workspace]` table so it builds and tests
standalone:

```
cargo test --manifest-path crates/crabby-diskmgr/Cargo.toml
cargo run  --manifest-path crates/crabby-diskmgr/Cargo.toml -- --once
```

To integrate: add `"crates/crabby-diskmgr"` to the root workspace
`members`, delete the empty `[workspace]` table from
`crates/crabby-diskmgr/Cargo.toml`, and delete the crate-local
`Cargo.lock` (the root lockfile takes over). Dependencies are only
the existing engine crates (`foundation`, `platform`, `render`,
`crabby-text`, `ui`), so the dependency audit/allowlist is
unchanged. The PNG screenshot encoder is duplicated from
`crabby-task-manager`; both copies should move into `render` when
the suite crates are integrated.

Suggested follow-ups, in order: SMART/NVMe health, Windows and
macOS enumerators, fsck/label actions via udisks, then (only with
sacrificial-media tests) real partition/format execution behind
the existing gates.
