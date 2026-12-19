# Compatibility: Proton/Wine detection, seamless VM, failure learning

Crate: `crates/crabby-compat` (pure std, no dependencies). CLI:
`crabby-compat detect | plan <program> |
open <program> [--execute] [--prefix DIR] [--profile-store FILE]
[--timeout-secs N] |
prefix inspect <dir> | prefix status <registry.txt> <id> |
prefix plan-create <base> <name> [--proton]
[--win32] | prefix create <base> <name> [--proton] [--win32]
[--execute] | prefix plan-delete <dir> |
prefix delete <dir> [--confirm <dir-name>] |
prefix run <registry.txt> <id> <program> [--execute]
[--timeout-secs N] [--profile-store FILE] [-- args...] |
assoc decide <file> |
assoc status|install|uninstall --config-dir DIR [--execute] |
image inspect <disk> | media inspect <install.iso> |
profile templates | profile list|show|resolve|add-template|remove <store.txt> |
profile templates | profile list|resolve|add-template|remove <store.txt> |
profile copy <src-store.txt> <id> <dst-store.txt> [--as NEWID]
[--execute] |
vm registry list|add|remove|show <registry.txt> |
vm-plan [name] [--guest windows|linux] | vm-plan --registry <registry.txt> <name>
[--share-virtiofs tag=/abs/path[:ro]]... | classify <code> <stderr...> |
image reconcile <registry.txt> <image-id> <snapshot-list.txt> [--write] |
image registry list|add|remove|orphans <registry.txt> |
image status <registry.txt> <id> |
tools | run <program> [--execute] [--profile-store FILE] |
vm-run [name] [--execute] [--guest windows|linux]
[--share-virtiofs tag=/abs/path[:ro]]... |
vm-run --registry <registry.txt> <name> [--execute] |
gaming import <settings.txt> [--program <exe>] |
gaming status <settings.txt> [--game <exe>] |
 guest-agent check <capture.bin> | guest-agent serve <socket> |
  guest-agent channel-plan | qmp plan <command> [tag] [vmstate] |
  qmp check <transcript.txt> |
  qmp exec <socket> <command> [tag] [vmstate] [--execute] |
  vm control <registry.txt> <name> status|pause|resume|
  powerdown|quit|snapshot-save|snapshot-load|snapshot-delete
  [tag] [--execute] |
  vm guest <registry.txt> <name> plan |
  status [--status-file PATH [--require-stamp]
  [--max-age-secs N]] |
  serve [--execute] [guest-agent serve flags...] |
  vm display <registry.txt> <name> plan|status|client
  [--client remote-viewer|spicy] [--client-bin PATH]
  [--timeout-secs N] [--execute] |
  spice client --socket PATH [--client remote-viewer|spicy]
  [--client-bin PATH] [--timeout-secs N] [--execute] |
  vm looking-glass <registry.txt> <name> plan|status|client
  [--client-dir DIR] [--client PATH]
  [--spice-port N|--no-spice] [--timeout-secs N] [--execute] |
  vm status <registry.txt> <name> |
  vm tpm <registry.txt> <name> plan --state-dir DIR |
  status |
  serve --state-dir DIR [--swtpm PATH] [--timeout-secs N]
  [--execute] |
  vm vfio <registry.txt> <name> plan|status|prepare|restore |
  vm shared <registry.txt> <name> plan|status|
  serve [--virtiofsd PATH] [--timeout-secs N] [--execute] |
  vm disk <registry.txt> <name> plan|status|inspect|
  snapshot-create <snap>|snapshot-revert <snap>|
  snapshot-delete <snap>|clone <dest.qcow2>|resize <gib>
  [--image-registry FILE --state stopped [--execute]] |
  vm network <registry.txt> <name> plan|status |
  vm firmware <registry.txt> <name> plan|status|
  init-vars --template FILE [--execute]|
  reset-vars --template FILE --state stopped [--execute] |
  vm resources <registry.txt> <name> plan|status
  [--meminfo PATH] [--kvm-path PATH] |
  vm clone <registry.txt> <name> <new-name> --disk FILE
  [--strip-unique] [--execute] |
  learn show|consent|record-failure|record-success|recommend|
  learn show|status|consent|record-failure|record-success|recommend|
  forget|exclude|include|prune <store>`.
`run`/`vm-run`/`open` are dry-run by default; only `--execute`
spawns. `open --execute` (the `.desktop` association target)
launches only on a Launch decision, through the same guarded
plan/execute path as `run`; AskUser/SeamlessVm/Reject decisions
refuse to launch, and `assoc decide` stays decision-only.

## What is real

- **Runtime detection** probes the filesystem and only reports
  runtimes whose executable exists: Steam
  (`steamapps/common/Proton*/proton`), Steam
  `compatibilitytools.d/*/proton` (GE-Proton), Bottles and Lutris
  runners (`<runner>/bin/wine`), Heroic tools, and system PATH
  (`wine-staging`, `wine64`, `wine`). Flatpak/Snap Steam roots are
  included. Results are deduplicated by canonical path (the
  `~/.steam/steam` symlink case) and sorted Proton-first, newest
  version first. Roots are injectable (`ProbeRoots`) so tests run
  against fixture trees. Detection never executes a candidate
  binary; version labels come from directory names.
- **PE inspection** is structural: MZ stub, `PE\0\0` signature at
  `e_lfanew`, COFF machine type (x86 / x86_64 / arm64). MSI is
  checked for the OLE2 magic; `.bat`/`.cmd` are batch scripts. A
  renamed text file is not offered a Wine launch.
- **Launch plans** are argv + env + warnings built from a detected
  runtime. Proton plans carry `STEAM_COMPAT_DATA_PATH` and
  `STEAM_COMPAT_CLIENT_INSTALL_PATH` with the `run` verb; Wine
  plans carry `WINEPREFIX` and route MSI/batch through
  `msiexec`/`cmd` (Proton refuses those honestly instead of
  producing a plan that cannot work). Extra env is allowlisted by
  key shape and family: loader/interpreter/toolkit keys
  (`LD_*`/`DYLD_*`, `VK_*`, `PYTHON*`, `NODE_*`, `QT_*`, …) and
  plan-owned keys (`WINEARCH`, `WINEPREFIX`, sync toggles, …) are
  dropped with a warning, and the executor inherits only an
  allowlist of session keys (no ambient tokens or agent sockets).
- **Failure learning** classifies exit code + stderr tail
  (missing DLL, graphics init, anti-cheat/kernel driver, corrupt
  prefix, runtime missing, timeout, crash), stores a normalized
  signature (paths/hex/numbers collapsed, max 512 records, local
  text format), and recommends the next runtime with the counts
  shown. A runtime with 2+ same-kind failures and no success is
  avoided while an alternative exists. Kernel anti-cheat history
  produces a seamless-VM/native-Windows suggestion, because
  Proton/Wine cannot load a Windows kernel driver by design.
  The store is reachable from the CLI (`learn ... <store.txt>`):
  recording is opt-in (`learn consent <store> on`; a missing
  store records nothing and `record-*` exits 1 saying so),
  per-program exclusion, forget/prune erasure, and `recommend`
  ranking detected runtimes from the recorded history.
  `learn status <store> [--program KEY]` is the read-only
  consistency check `show` is not: it flags history retained
  while consent is off, future/pre-epoch timestamps, exact
  duplicate records, duplicate success entries, excluded
  programs still holding history, and stored keys no lookup can
  match as problems, and very stale records (365+ days, with the
  `prune` remedy), mixed success+failure history, and bare
  exclusions as warnings. With `--program` it also resolves that
  program's per-runtime failures/successes/score and the
  recommendation summary; an unknown program is rc1 with the
  `learn show` remedy. A missing store is rc1 and never created,
  corrupt lines are warned and block readiness, malformed
  arguments are rc2 before the file is read, and rc0 means
  exactly the final `learn status: ready` line — stored text is
  control-escaped so it cannot forge that line, and stderr
  signatures are reported as counts/lengths only, never printed.
  Saves are
  atomic (temp file + rename), owner-only (0600), refuse a
  symlinked target or symlinked parent directory (shared guard
  across the compat text stores: learning, profiles, gaming,
  lifecycle, prefix/image/VM registries), and reads are capped
  at 1 MiB. Store loads (and the `--profile-store` reader) open
  no-follow and non-blocking, so a symlinked or fifo store path
  refuses instead of being followed or hanging the CLI,
  matching the save-side refusal. Other compat text inputs share the cap and refuse
  non-regular files (`image reconcile` snapshot listing,
  `gaming import` settings, association mimeapps/desktop
  reads — install/uninstall refuse an oversized mimeapps.list
  instead of overwriting it), and `plan` classifies from a
  4096-byte head read instead of loading the whole program.
  Direct file inputs (ticket/password files, transcripts,
  program sniffing, ISO/image inspection) open non-blocking
  and require a regular file, so a fifo path refuses instead
  of hanging the CLI.
- **Seamless VM subset**: spec validation against host caps
  (KVM, RAM, CPUs, QEMU presence), a QEMU dry-run argv (q35,
  KVM or honest TCG downgrade with warning, QXL + SPICE display
  (local `spice-app` by default; an optional `spice_socket` in
  the spec — CLI `--spice-socket /abs/path.sock` on
  `vm-plan`/`vm-run`/`vm registry add`, persisted as a named
  registry line — instead plans `-display none` plus a SPICE
  server on that Unix socket for an external client.
  Unix-socket only: TCP would need a ticket, and a ticket is
  never persisted in a saved spec, so socket-parent
  permissions are the access control and validation warns
  when the parent is group/world-accessible, missing, or the
  socket path is already occupied),
  vdagent channel `com.redhat.spice.0` (planned only when
  seamless windows, shared clipboard, or drag-and-drop is
  enabled in the spec — all three off removes the channel from
  the argv entirely; when the channel is kept for seamless
  while clipboard/drag are off, the plan warns that those are
  then guest-agent/SPICE-client policy, since QEMU has no
  per-feature vdagent switch), virtio disk/net, shared
  folders (9p by default; per-folder virtiofs opt-in for Linux
  guests adds a memfd shared-memory backend, a
  `vhost-user-fs-pci` device, and a planned `virtiofsd` daemon
  argv — the plan only emits argv; `vm-run --execute` spawns it
  through the daemon supervisor; Windows guests are
  rejected for virtiofs, no in-box driver) with read-only
  support and writable-share warnings), ordered bring-up steps
  including guest-side ones,
  and a state machine where `SeamlessReady` is only reachable
  after the guest agent connects — never assumed at boot.
  Hypervisor capability model covers KVM (probed via `/dev/kvm`),
  Hyper-V and Virtualization.framework (honest `Unknown` on their
  host OS until a real probe lands, manual/no plan), and TCG.
  Shared folders reject sensitive host roots (`/`, `/etc`, a whole
  home — including spelled-around forms like `//etc` or
  `/tmp/../etc` and shares symlinked to a sensitive root, since
  9p follows links at runtime) and argv-unsafe paths; no shares
  means no host filesystem
  access by default. Specs persist in a VM registry
  (`vmstore.rs`, CLI `vm registry list|add|remove|show
  <registry.txt>`, `vm-plan --registry <registry.txt> <name>`,
  `vm-run --registry <registry.txt> <name> [--execute]` —
  the saved spec plans/runs as-is, guest/share/disk overrides
  refused):
  guest, vCPUs/RAM/disk, network, seamless toggles, and shared
  folders round-trip as capped text, re-validated with the same
  structural rules on add and on load (duplicate names and
  sensitive-root shares refused; malformed lines skipped and
  counted), saved atomically at 0600 with symlinked targets
  refused; list/show never create the file and remove
  unregisters only. A stored spec is not proof the disk or
  guest was ever installed. Opt-in UEFI firmware + TPM 2.0
  wiring (`--firmware-code FILE --firmware-vars FILE
  [--secure-boot]`, `--tpm-socket PATH` on `vm-plan`/`vm-run`/
  `vm registry add`, persisted as named `firmware`/`tpm-socket`
  registry lines): pflash code read-only + per-VM vars (never
  shared between VMs), Secure Boot via SMM + the pflash secure
  property with an explicit warning that a plan cannot verify
  the OVMF build or enrolled keys, and a `tpm-tis` device over
  a swtpm Unix socket — Windows 11's stated UEFI/Secure
  Boot/TPM requirements, with a warning when a Windows spec
  plans none of them. Paths are validated absolute/argv-safe;
  `vm-run --execute` spawns the guarded swtpm supervisor for
  TPM specs (see below; without `--tpm-state-dir` it still
  refuses) and refuses firmware specs whose code/vars
  files do not both exist. Plan-level only: no QEMU, OVMF, or
  swtpm on this VM, no guest boot verified. Clipboard policy (direction + 1 MiB cap),
  per-guest-window lifecycle, and snapshot/rollback gating on a
  stopped VM are modeled; enforcement lives in the guest agent.

- **Prefix management** (`prefix.rs`): real inspection of Wine
  prefixes and Proton compatdata — structural markers
  (`drive_c`, `system.reg`, `user.reg`, `dosdevices`, `pfx/` +
  `version` file), health states (missing / empty / initialized /
  partial with the missing markers named / foreign directory),
  inferred arch (`syswow64`), configured Windows version parsed
  from `user.reg` (bounded 16 MiB read; the Proton `version`
  file reads are capped at 4 KiB), drive mappings read from
  `dosdevices` symlinks
  (with a warning when `z:` maps to `/`), and a bounded size walk
  that never follows links out of the prefix. A managed-prefix
  registry persists as local text (duplicate id/path rejected,
  orphan detection by re-inspection) with a guarded file surface
  (`prefix registry list|add|remove|orphans <registry.txt>`:
  atomic 0600 save, symlink/non-file target refused, add inspects
  first and refuses missing/foreign directories, remove
  unregisters only and leaves the directory untouched). Managed
  readiness is a separate read-only check (`prefix status
  <registry.txt> <id>`, `prefix_status.rs`): the id is resolved
  through the registry (an unknown id or an unreadable registry
  refuses with exit 1; corrupt registry lines are counted and
  warned about, as in the sibling registry commands), the
  registered directory is re-inspected, and the report separates
  drift *problems* — ways the directory no longer matches its
  registered entry, such as a missing, foreign, or partial
  prefix — from non-blocking *warnings* carried over from
  inspection. Exit is 0 only when the prefix is ready (no
  problems), 1 when it is not ready, and 2 for a malformed
  invocation, which is refused before the registry is read.
  Nothing is created, repaired, registered, or unregistered, and
  readiness is inspection evidence only: no Wine/Proton is run,
  so a ready prefix is structurally sound, not proven to launch
  any particular program. Recorded
  prefix lifecycles persist the same way (`prefix lifecycle
  list|register|remove|reconcile|adopt|status <ledger.txt>
  [registry.txt] [id]`: capped load, atomic 0600 save, symlink
  refused; reconcile is a read-only drift report against
  re-inspection, adopting the observed state after external drift
  is an explicit step, never silent, and status resolves one id
  (recorded vs observed state, drift, and which operations are
  allowed) read-only, refusing a symlinked registered path
  without inspecting through it; a consistent status is
  structural fixture evidence only, not proof a launch would
  succeed). Create/delete/drive-mapping
  start as plans with hard refusals (shallow paths, foreign
  directories, remapping `c:`), and drive mappings also have a
  guarded executor (`prefix drive list|add|remove <prefix-dir>
  [letter] [abs-target] [--execute]`, dry-run unless
  `--execute`): the plan re-validates against live state at
  execution, the target must be an absolute existing directory
  (a relative symlink target would resolve against
  `dosdevices/`), an existing entry of any kind on the letter
  is refused and never replaced, a symlinked `dosdevices` (or a
  symlinked prefix parent / Proton `pfx` component) is
  refused, and removal unlinks only a real mapping symlink —
  never `c:`, never a regular file squatting on the letter,
  never the target directory. Proton compatdata mappings land
  in `pfx/dosdevices`. The same drive surface is also reachable
  by managed registry id (`prefix drive <registry.txt> <id>
  list|add <letter> <abs-target> [--execute]|remove <letter>
  [--execute]`): the argument shape is validated strictly
  before the registry file is read, a missing registry file is
  refused and never created, corrupt registry lines are warned
  about and skipped, and resolution refuses an unknown id or a
  registered path that is a symlink, missing, or not a
  directory, so mappings are never added to or removed from a
  link target. Add/remove stay dry-run unless `--execute`, with
  the same plan/executor refusals as the raw form, which is
  unchanged (`prefix drive list|add|remove <prefix-dir> ...`).
  Evidence is fixture prefixes only; no
  real Wine prefix drive has been remapped on this VM. Proton compatdata honestly has no
  init command — it initializes on first launch. Creation also
  has a guarded executor (`prefix create <base> <name>
  [--execute]`, dry-run by default): the base must already exist
  as a real directory with no symlinked ancestor component,
  only the allocated target is created
  (never replaced), Wine init runs the exact `wineboot --init`
  argv through the guarded exec harness from a probed runtime
  only (no runtime = refusal before anything is created), and
  post-init inspection decides `initialized` — a failed or
  marker-less init is reported partial, not rounded up. Proton
  compatdata creation makes the directory only and reports it
  uninitialized. Evidence is a fake-`wine` fixture; no real
  Wine prefix has been created on this VM. Deletion also has a
  guarded executor (`prefix delete <dir> [--confirm NAME]
  [--registry FILE]`): without `--confirm` it prints the plan
  and deletes nothing; `NAME` must be the directory's own name,
  the plan is re-run against live state at delete time
  (foreign/missing/shallow/symlinked-root-or-parent refuse), and
  the tree is removed bottom-up without ever following symlinks
  (interior links are unlinked, so `dosdevices/z: -> /` cannot
  drag host files in), reporting files/dirs/symlinks/bytes
  removed. With `--registry`, the matching entry (exact or
  canonical path) is resolved before deletion and removed only
  after the tree is gone; a corrupt registry refuses up front
  so the rewrite cannot silently drop its corrupt lines, and a
  refused delete leaves the registry untouched. Evidence is
  fixture prefixes only; no real user prefix has been deleted.
- **Managed-prefix launch** (`prefix run <registry.txt> <id>
  <program> [--execute|--dry-run] [--timeout-secs N]
  [--profile-store FILE] [-- args...]`, bridge in
  `prefix_run.rs`): launches a Windows program inside a
  registered prefix, dry-run by default; only `--execute`
  spawns, through the same guarded plan/execute harness as raw
  `run`. Arguments are strict (rc2, validated before the
  registry or program is read: missing positionals,
  unknown/repeated flags, `--execute` with `--dry-run`,
  flag-swallowing values; `--` passes program args verbatim).
  `--timeout-secs` mirrors raw `run` parsing exactly (plain
  u64, so `0` parses), and the command plan then refuses
  timeouts outside (0, 24h]. A missing registry refuses (rc1)
  and is never created; corrupt registry lines are warned about
  and skipped, matching `prefix registry list`. The entry is
  resolved by exact id and its path re-checked live: unknown
  id, a symlinked registered path (never followed, target
  untouched), a missing path, or a non-directory all refuse
  before anything is planned. A header (id, path, kind, arch,
  recorded runtime or kind default, program) prints first;
  fresh inspection then gates the launch — non-initialized
  health (partial/empty/foreign/missing markers) or kind drift
  refuses even with `--execute` and spawns nothing, while arch
  drift (inferred, heuristic) and inspection warnings (e.g.
  world-writable prefix, `z:` mapping to `/`) print as
  warnings. The command is prefix-scoped and serves only the
  Wine/Proton route: a program routing native, QEMU user-mode,
  or seamless VM is refused with a pointer to raw
  `crabby-compat run`, so a registered prefix never silently
  launches code that ignores it; unavailable/rejected routes
  refuse as in raw `run`. The registered kind/runtime is
  honoured in the launch request (recorded runtime id wins,
  otherwise Wine-only for a Wine prefix and Proton-only for
  compatdata); `--profile-store` applies per-app settings
  fail-closed (an unreadable store refuses the launch), but a
  profile runtime choice cannot override the registered
  kind/runtime — it is ignored with a warning. Evidence is
  fixture prefixes with a fake `wine` on a fixture PATH
  (dry-run plan rendering, refusal matrix, marker proof that
  refusals/dry runs spawn nothing); a live Wine/Proton launch
  inside a real registered prefix is still owed.
- **Per-app profiles** (`profile.rs`): runtime choice, managed
  prefix, DXVK/VKD3D/esync/fsync, DLL overrides
  (`WINEDLLOVERRIDES`), extra env, args, Windows version, and a
  Wine virtual desktop (`explorer /desktop=...`, wired into the
  launch plan; Proton plans warn instead of applying it). Fields
  are tri-state so global defaults layer under exact-path >
  file-name > extension profiles, with provenance lines explaining
  the resolution. Settings that cannot be expressed in a launch
  request (Windows version lives in the prefix registry) come back
  as explicit notes, never silently dropped. `run`/`open
  --profile-store FILE` resolve the program against a store file
  (1 MiB capped read; a missing/non-UTF-8 store refuses the
  launch rather than silently launching without the requested
  settings, corrupt lines are counted) and apply the result to
  the launch request, printing the winning profile, provenance,
  and unexpressible-setting notes; on non-Wine/Proton `run`
  routes the flag warns instead of applying. Generic templates
  (DX11 game, legacy app, MSI installer) are labeled unverified
  starting points, not per-title claims. The store persists to a
  local text file through the same guarded load/save as the
  registries (1 MiB cap, non-UTF-8 refused, atomic 0600,
  symlink/non-file refused); `profile list|resolve` are read-only
  and never create the file, `add-template` copies a template in
  under an optional new id/name, `remove` edits the store only.
  `profile show <store.txt> <id> [--prefix-registry FILE]` is
  likewise read-only: arguments are validated before either file
  is read, a missing store or registry exits 1 and is never
  created, and corrupt lines are warned and skipped. It prints
  one profile's readiness — its pinned runtime checked against
  filesystem detection, its managed prefix checked against the
  registry when one is named (present with its inspected health,
  or missing from the registry; without `--prefix-registry` a
  pinned prefix is reported as not checked) — ending
  `ready: yes|no`, with exit 0 only when ready. Honest limits:
  detection is presence-only (an executable exists; nothing is
  run), so `ready: yes` is not proof the program launches, and
  env values are withheld from the output, never printed.
  Resolution prints provenance and launches nothing on its
  own; `run`/`open --profile-store` apply the resolved
  profile as described above.
  `profile copy <src-store.txt> <id> <dst-store.txt> [--as
  NEWID] [--execute]` (`profile_copy.rs`) duplicates one profile
  into another store: dry-run by default (the plan prints,
  nothing is written, a missing destination is not created, an
  existing one is byte-for-byte unchanged), and `--execute`
  saves only the destination store, creating it if needed; the
  source is never written and a missing source refuses rather
  than being created. `--as` renames the copy, which also
  allows duplicating within one store; without it an id already
  present in the destination refuses. The plan warns when the
  copied matcher overlaps a destination profile (it may shadow
  or be shadowed in resolution), when the profile names a
  managed prefix (the prefix itself is not copied), and when
  its runtime choice may not suit the destination machine; env
  values are copied but never printed. Evidence is fixture
  stores only; no live profile has been copied between real
  user stores. Resolution prints provenance and launches
  nothing on its own; `run`/`open --profile-store` apply the
  resolved profile as described above.
- **`.exe` association** (`association.rs`): decision function for
  double-clicking a Windows program — structural classification
  (a renamed text file is rejected), per-extension handler table
  (Crabby / ask / seamless VM / none), `.lnk` shortcut target
  parsing (documented shell-link structure, bounds-checked), and
  freedesktop wiring: reads current `mimeapps.list` defaults,
  renders the `crabby-compat.desktop` entry, patches
  `mimeapps.list` as a pure transform preserving unrelated lines,
  and installs into a caller-supplied config directory
  (`assoc status|install|uninstall --config-dir DIR`, dry-run
  unless `--execute`; the exec target must exist and be
  executable, writes are atomic, symlinked targets and a
  symlinked `applications/` directory are refused,
  and uninstall removes only Crabby's entry/defaults — a foreign
  desktop file with our name is refused, unrelated defaults and
  other handlers are preserved).
- **VM image/snapshot model** (`vmimage.rs`): real qcow2 header
  parsing (version, virtual size, cluster size, backing file,
  internal snapshot count, encryption flag), backing-chain
  validation on disk with cycle/depth/missing guards, a
  `qemu-img snapshot -l` output parser, and an image/snapshot
  registry with tree validation (parents, duplicate names,
  cycles). Snapshot create/revert/delete, clone, and grow-only
  resize are `qemu-img` argv plans with a guarded executor
  (`execute_image_plan`, CLI `image snapshot-create|snapshot-
  revert|snapshot-delete|clone|resize`): dry-run by default,
  explicit `--execute` plus a `--state stopped` assertion
  required, subcommand allowlist with destination/image
  existence re-checked at spawn, overlay file-operation plans
  refused rather than faked, and the registry file updated only
  on exit 0. Snapshots of a running VM are refused, overlay
  deletion with children is refused, and shrinking an image is
  refused outright. The registry has a file surface
  (`image registry list|add|remove|orphans`): capped load,
  atomic 0600 save with symlinked targets refused,
  inspect-first registration (missing/non-file/unknown-format
  refused, inspection warnings propagated), unregister-only
  removal refused while snapshots are registered, and an
  orphans report for registered files that are gone;
  list/orphans never create the file, and the
  snapshot/reconcile write-backs go through the same
  loader/saver.
- **Managed image status** (`image status <registry.txt>
  <id>`, `image_status.rs`): resolves one registered image
  from the registry file and reports its readiness from
  inspection only — the registered file's presence and
  shape, its parsed header and backing chain, and the
  registered snapshot records — printing problems and
  warnings and exiting 0 only when the image is ready
  (1 when it is not, when the id is unknown, or when the
  registry is missing/unreadable; the registry is never
  created, and corrupt registry lines warn exactly as
  `image registry list` does). It is flagless and strict:
  any other argument shape is a usage error (rc2) decided
  before the registry file is read. Honest limits: no
  `qemu-img` check is run and nothing is booted, so
  "ready" means the managed records and the file on disk
  agree as far as inspection can tell — it is not proof
  the guest boots, that the filesystem inside is intact,
  or that QEMU would accept the image.

- **Execution harness** (`exec.rs`): PE/ELF/MSI/batch/shebang
  sniffing from file bytes (ELF class/endianness/`e_machine`
  parsed, invalid headers rejected), honest tool probing
  (`wine`/`wine64`/`wine-staging`, `qemu-system-*`,
  `qemu-<arch>` user mode, `qemu-img` — absent or
  non-executable means unavailable with searched dirs named,
  probing executes nothing), and routing (PE -> Wine/Proton or
  seamless VM, native ELF -> native, foreign ELF -> qemu-user,
  ARM64 PE -> VM only, unknown -> rejected). Validated command
  plans are argv vectors end to end (no shell ever runs; POSIX
  and Windows command-line renderings are display-only and
  escaped), with absolute program/prefix/disk paths, argv[0]
  pinned to the validated program, loader-injection env denied,
  preflight-`Block` launches refused, and a disk image that must
  already exist (never created implicitly). Execution is
  dry-run by default; explicit Execute re-validates at spawn
  time, creates the prefix directory only when the plan opted
  in (a symlinked prefix or symlinked parent component is
  refused, so Wine/Proton never initializes into a link
  target), filters inherited `LD_*`/`DYLD_*`/`WINELOADER`-style env,
  captures stdout/stderr up to a cap with truncation flagged
  (grandchildren holding the pipe, e.g. wineserver, cannot hang
  capture), enforces the timeout by killing the direct child,
  and reports the real exit code/signal. Tests drive fake
  wine/qemu fixture scripts: that proves argv/env/timeout/
  exit-code plumbing, not real Wine/QEMU guest behavior.

## What is not done (honest limits)

- No real Wine/Proton/QEMU run has been verified: this VM has
  none of them installed (`crabby-compat tools` reports every
  tool unavailable), so execution evidence is fixture scripts
  plus native ELF/script launches only. The `qemu-img` executor
  is proven against a fake `qemu-img` fixture script (argv,
  refusals, registry write-back), not a real qemu-img.
  Prefix deletion is implemented behind explicit confirmation
  (`prefix delete <dir> --confirm <dir-name>`; without
  `--confirm` it only prints the plan): the plan is re-run
  against live state at execution, symlinked roots, symlinked
  parent components, and
  foreign/missing/shallow targets are refused, and symlinks
  inside the tree are unlinked, never followed. Evidence is
  fixture trees only; no real user prefix has been deleted.
- Disk-image creation (`image create <path> <size> [--format
  qcow2|raw] [--execute]`) is dry-run by default; `--execute`
  spawns the probed `qemu-img` through the same guarded executor
  (exact argv shape, size/format/extension re-validated at spawn,
  destination absence re-checked, never overwrites; create/clone
  destinations under a symlinked parent component and dangling-
  symlink destinations are refused in-plan and at spawn). Evidence is
  the fake-`qemu-img` fixture only; no real qemu-img run yet. No ISO download or Windows
  licensing in this path (guest-agent transport is separate,
  below). A user-supplied ISO
  can be checked read-only (`media inspect`): ISO9660 volume
  label, declared vs actual size (truncation named), El Torito
  boot record, bounded root listing with Windows install-media
  markers (`setup.exe`/`sources`/`bootmgr`/`efi`). Nothing is
  downloaded, mounted, or executed, and structural validity is
  not an authenticity claim; UDF-only images are refused. The
  guest-agent *protocol* exists (`guest_agent.rs`:
  length-prefixed capped framing, versioned hello/capability
  handshake, window/clipboard/drag-drop/heartbeat messages, a
  host-side session validator holding every message to the
  negotiated caps and `ClipboardPolicy`, and a
  `guest-agent check <capture.bin>` CLI). The host-side
  transport now exists (`guest_transport.rs`,
  `guest-agent serve <socket-path>`): a 0600 Unix socket,
  existing path and symlinked parent components refused
  (same plain-parent guard on the virtiofsd socket and the
  Looking Glass config dirs/temp path; VM-spec validation
  likewise refuses guest-agent/QMP/SPICE/TPM socket paths
  under a symlinked parent component, so a spec cannot plan
  clean and bind in a link target at run), frame length refused from the
  header before allocation, every frame session-validated,
  one best-effort `Error` frame on violation, message cap,
  socket removed on exit — proven against a fake guest over
  a real socket. The serve is one session by default;
  `--max-sessions N` (1..=10000) keeps it listening for up
  to N sequential sessions, each on a fresh connection
  with fresh validator state, and a session error does not
  stop later sessions — so the host end survives a guest
  reboot or snapshot revert that drops and re-dials the
  channel, matching the daemon's bounded reconnect. Each
  connection wait is bounded by `--accept-timeout-secs N`
  (1..=86400, defaulting to the `--timeout-secs` io
  timeout); a wait that times out ends the serve, as does
  reaching the session cap, and exit is success iff at
  least one session completed cleanly. A `--send-file`
  offer is re-offered on later sessions until the guest
  confirms it stored (files already confirmed stored are
  not re-offered), so a transfer interrupted by a
  disconnect can resume on the next connection when
  resume is negotiated instead of being lost. The
  multi-session sequence is proven over fixture sockets;
  no live guest reconnect across a snapshot revert has
  been verified yet. The codec and session validator carry a
  deterministic malformed-frame/hostile-sequence audit
  (`tests/guest_protocol_audit.rs`,
  `tests/guest_session_audit.rs`): mutations never panic and
  accepted frames re-encode canonically; `accept` re-runs
  the codec's structural validation so constructed messages
  are held to the same rules as wire frames. The guest-side client also exists
  (`guest_agent_client.rs`, CLI `guest-agent client <socket>`,
  dry-run unless `--execute`): the hello-ack is pinned to the
  offered caps/version, outbound messages are held to the
  negotiated caps and the advertised clipboard ceiling, and
  inbound host messages are validated (including a 1 MiB
  guest-side inbound clipboard ceiling) over a Unix socket
  that must already exist (never created); the collection
  wait is a total deadline and a mid-frame timeout is an
  error, not a clean end. The session validator is portable;
  the socket transport is Unix-only with a non-Unix stub. The virtio-serial wiring
  is planned (`virtio_serial.rs`, CLI
  `guest-agent channel-plan`): chardev Unix-socket +
  virtio-serial-pci + virtserialport
  (`org.crabbyfiles.guest-agent.0`) fragments (`server=off`:
  QEMU connects as client to the socket `guest-agent serve`
  binds — start the listener first) with socket-path
  validation and per-OS guest steps — dry-run only, no QEMU
  spawned. The channel is also wired into the VM spec/plan:
  an optional `guest_agent_socket` (`vm-plan`/`vm-run
  --guest-agent-socket PATH`, `vm registry add
  --guest-agent-socket PATH`, persisted as a named
  `guest-agent-socket` registry line) plans the chardev + virtserialport on the same single
  virtio-serial bus as the vdagent port, with the same
  absolute/argv-safe/sun_path validation; unset (the default)
  plans no guest-agent surface at all. The guest-side agent
  binary now exists (`crabby-guest-agent`, a second bin target
  of the compat crate; `guest_agent_daemon.rs`): handshake,
  heartbeat, window/clipboard change announcements, and
  inbound host clipboard/shutdown handling over a Unix socket
  or the virtio-serial device
  (`/dev/virtio-ports/org.crabbyfiles.guest-agent.0`, char
  device required), dry-run unless `--execute`, `--probe`
  reports the guest environment, optional bounded reconnect
  (the reconnect wait is capped by `--max-secs`, as is the
  `--handshake-secs` hello-ack wait, default 30s). Inbound
  host messages queue through a bounded channel (64); a
  flooding host stops the session with an error rather than
  queueing unboundedly. Seam files are re-read only when
  their size/mtime stamp changes (a just-modified file is
  always re-read), seam error counts record transitions
  into a broken state (windows-feed and clipboard counted
  separately), the windows feed refuses window id 0 and
  empty titles, and clipboard seam bytes are announced only
  as validated text or validated PNG — binary/invalid
  payloads are skipped and counted, and a file list is never
  inferred from seam bytes. Focus clearing is a first-class
  message (`WindowFocusCleared`, kind 11): the daemon diff
  announces it when focus clears while the window stays open
  (closing the focused window clears host-side focus by
  itself), the host session validator tracks the focused
  window and holds the message to the WINDOWS cap
  (idempotent when nothing is focused), the client outbound
  check mirrors it, and `guest-agent client --focus-clear`
  scripts it.
  Honest capability model: heartbeat is always real; windows,
  clipboard, drag-drop, window-control, and file-transfer caps are offered
  only with their operator seams configured (`--windows-feed` file an external
  enumerator maintains, `--clipboard-file` a guest clipboard
  bridge syncs, `--drag-drop-dir` directory holding
  `outbox`/`inbox` name lists) because the daemon process itself
  speaks no display protocol (native X11/Wayland producers and
  window-control apply are separate agent subcommands) — the
  agent never invents windows,
  clipboard contents, or drag offers. Drag-and-drop is names
  only end to end: the daemon announces a validated outbox
  list as a guest->host offer (empty outbox = no current
  offer; the protocol has no retract), records inbound
  host->guest offers atomically (0600) to the inbox for an
  operator bridge, and never materializes files; a torn or
  hostile outbox list (path names, duplicates, over the
  64-file cap) is skipped and counted, keeping the last good
  state. The seam has an in-tree bridge (`drag_drop.rs`, CLI
  `crabby-guest-agent drag-drop --dir DIR --offer NAME...
  [--execute]`, `--clear`, `--show-inbox`): producer names are
  validated against exactly what the daemon will announce and
  written atomically at 0600 with symlinked parent/target
  refusal; the consumer prints recorded inbox names and
  creates nothing. The packaged sync loop bridges a watched
  drop directory to the seam (`drag-drop --sync-drop DROP`,
  `--drag-drop watch|none` in `crabby-guest-sync.sh`, on by
  default; the agent unit passes `--drag-drop-dir`): base
  names of regular files/directories placed in
  `drag-drop/drop` become the current offer (sorted,
  dotfiles/symlinks/other types skipped and counted,
  hostile/over-cap listings refuse whole, emptying the
  directory clears), and host offers are mirrored to
  `drag-drop/received.names` for an operator/file-manager
  bridge — still names only, nothing materialized, and no
  real file-manager drag start/drop events are captured or
  claimed. Window control is a separately negotiated
  capability (`caps::WINDOW_CONTROL`, kind 19
  `WindowFocusRequest`, kind 20 `WindowCloseRequest`):
  the host may ask the guest to focus or close a window it
  has announced — validators on both sides require the
  negotiated cap and a currently known-open window id
  (id 0 and unknown/closed ids refuse; requests are
  host-originated only). The daemon offers the cap only
  with both `--windows-feed` and `--window-control-file`
  configured and queues validated requests into that seam
  file (0600, session header plus seq-numbered
  `focus`/`close` lines, capped retained queue, symlinked
  target/parent refused); the packaged sync loop applies
  new requests natively via the agent for the x11 feed
  (`crabby-guest-agent window-control --apply x11
  --request focus:ID|close:ID --execute`, EWMH client
  messages, no `wmctrl` needed; an unknown window id is
  refused inside the agent, still exit 0) and the wayland
  and hyprland feeds (title-matched, below), with
  `wmctrl -i -a/-c` for the wmctrl feed (both ids are
  the X window id), or `swaymsg
  [con_id=...] focus/kill` (sway feed), validating the
  whole seam before applying anything and advancing its
  applied-seq state past failed/unapplied requests
  (counted and logged, best effort — the host confirms
  via the focus/close announcements that follow).
  Native Wayland foreign-toplevel handle ids are
  connection-local, so wayland-feed requests apply
  title-matched instead: the sync loop resolves the id to
  its exact title in the windows feed (absent id or empty
  title counted unapplied) and runs `crabby-guest-agent
  window-control --apply wayland --request focus:ID|close:ID
  --title TITLE --execute`, which activates/closes only a
  unique exact title match on its own connection — zero or
  duplicate title matches are refused inside the agent,
  still exit 0, never guessed at. Hyprland feed ids are
  folded 64-bit addresses, so hyprland-feed requests apply
  title-matched the same way: the sync loop resolves the
  id to its exact title in the windows feed (absent id or
  empty title counted unapplied, never guessed) and runs
  `crabby-guest-agent window-control --apply hyprland
  --request focus:ID|close:ID --title TITLE
  [--hyprctl-bin PATH] --execute` (dry-run plan by default
  without `--execute`), which re-reads `hyprctl clients
  -j` and dispatches `focuswindow`/`closewindow` by
  address only on a unique exact title match — zero or
  duplicate title matches are refused inside the agent,
  still exit 0 (`window-control applied=N refused=M`);
  a hyprctl failure exits non-zero and is counted failed
  by the sync loop. Evidence is fixture/fake-agent only;
  no live Hyprland guest run has been verified. Host side: `guest-agent serve
  --focus-window ID` / `--close-window ID` (repeatable,
  strict args) queue requests sent once per session after
  the window is announced open, never for unknown windows
  and never re-sent after a successful send. File-content transfer is a separate
  negotiated capability (`caps::FILE_TRANSFER`, kinds 12-18:
  `FileOffer`/`FileAccept`/`FileChunk`/`FileComplete`/
  `FileAbort`/`FileStored`/`FileResume`; `file_transfer.rs`
  endpoints,
  wired through the host transport, the guest client, and
  the daemon). An offer carries one base name (never a
  path), the exact size, and the SHA-256; no chunk flows
  until the receiver accepts, and it may abort instead —
  policy is opt-in per direction, with a per-file cap at or
  below the 512 MiB protocol ceiling, chunks of at most
  256 KiB strictly in order, and at most 4 concurrent
  transfers. The receiver writes only into an
  operator-configured inbox directory that already exists
  as a plain directory (no symlinked component): bytes land
  in a digest-keyed `.crabby-xfer-<sha256hex>.part` dotfile
  (`O_EXCL`, 0600) beside a `.crabby-xfer-<sha256hex>.meta`
  sidecar recording the offered name/size/digest and
  whether the partial is active or suspended, and the
  final name appears only after exact size and digest
  verify, via a hard link that refuses to overwrite an
  existing file, so nothing partial is ever visible under
  the offered name and `FileStored` is sent only after
  verification. The sender reads only a regular file
  (symlinks refused), hashes it streaming before offering,
  and detects it changing size mid-send; contents are
  never printed.
  Resume is a separately negotiated capability
  (`caps::FILE_RESUME`, kind 18 `FileResume`), offered
  wherever file transfer is offered (daemon file seams,
  guest client `--caps file`) and usable only when both
  sides negotiate it. When it is negotiated, a receive
  interrupted by EOF, a transport error, or a peer abort
  suspends instead of deleting: the partial and sidecar
  stay in the inbox as dotfiles (reported as retained
  `N of M` bytes, never as stored), and a later offer of
  the same name/size/digest is answered
  `FileResume { offset }` instead of `FileAccept`, so the
  sender seeks and only the suffix crosses. Resuming
  stream-rehashes the retained prefix to rebuild the
  digest state, so verification is never skipped and
  resume costs a read of the prefix. A digest/size
  mismatch at `FileComplete`, an abort-delete, and a
  completed store all remove the retained state; a peer
  that does not negotiate resume gets a fresh
  `FileAccept` from offset 0 and any valid suspended
  state is discarded. Honest limits: retained state has
  no expiry — a suspended partial stays in the inbox
  until the same file resumes/completes or an operator
  removes the two dotfiles; a partial left `active` by a
  crashed receiver refuses later begins for that digest
  (it may be a live writer) until an operator clears it;
  corrupt, mismatched, symlinked, or half-present
  retained state is refused with nothing deleted. Resume
  is proven over fixture sockets/socketpairs in both
  directions (host serve, guest client, daemon), and a
  full 512 MiB transfer at the protocol ceiling is
  proven over a local Unix socket by an ignored soak test
  (`soak_512mib`, run explicitly); no live guest channel
  has carried a resumed or ceiling-size file yet.
  Surfaces: host `guest-agent serve [--max-sessions N]
  [--accept-timeout-secs N] --file-inbox DIR
  [--send-file PATH]... [--file-max-mib N]`, guest-side
  `guest-agent client --caps ...,file [--send-file PATH]
  [--file-inbox DIR] [--file-max-mib N]` (dry run prints the
  file plan without connecting), and the daemon's
  `--file-inbox DIR` / `--file-outbox DIR` /
  `--file-max-mib N` — outbox files are offered to the host
  and renamed `.sent` only once the host confirms storage;
  the packaged systemd user unit points both at
  `~/.local/share/crabby/guest-agent/files-{inbox,outbox}`.
  `guest-agent check` validates captures containing file
  kinds under a permissive file policy. Evidence is fixture
  files and socketpair/socket hosts only: no live guest
  channel has carried a file (resumed or otherwise), the
  virtio-serial wiring is still plan-level, and there is
  no Windows guest agent.
  The feed
  file itself now has in-tree producers
  (`window_feed.rs` + `x11_enum.rs` + `wayland_enum.rs`, CLI
  `crabby-guest-agent feed --from
  wmctrl|sway|hyprland|x11|wayland [--input FILE]
  [--display DISPLAY] [--out FILE] [--execute]`): a native
  Wayland enumerator speaking the wire protocol over the
  compositor socket (pure std, no spawn, no libwayland;
  socket under `$XDG_RUNTIME_DIR`, absolute displays outside
  it refused; binds `zwlr_foreign_toplevel_manager_v1` —
  a compositor without that global, e.g. GNOME/KDE, is an
  error naming the gap, not an empty desktop; title/app_id/
  state events, activated = focused, minimized and untitled
  skipped, bounded timed reads; evidence is a fixture
  compositor in the unit tests, no live guest Wayland
  session verified), a native X11/EWMH enumerator
  speaking the wire protocol over the display socket (pure
  std, no spawn, no libX11; local displays only, TCP refused
  by name; `MIT-MAGIC-COOKIE-1` from `$XAUTHORITY`, never
  printed; `_NET_CLIENT_LIST` + `_NET_ACTIVE_WINDOW` for real
  focus, `_NET_WM_NAME`/`WM_NAME` titles, hidden and
  desktop/dock windows skipped, bounded timed reads; no
  EWMH client list is an error naming the gap, not an empty
  desktop; evidence is a fixture X server in the unit tests,
  no live guest X session verified) and strict parsers for
  piped `wmctrl -l` (no focus
  field exists, so none is invented), `swaymsg -t get_tree`
  (scratchpad skipped), and `hyprctl clients -j`
  (hidden/unmapped skipped, 64-bit addresses fold to the
  protocol id, collisions refuse), titles sanitized and
  truncated to the protocol cap, bounded input (4 MiB,
  fifo/symlink-safe file read), dry-run print by default and
  an atomic 0600 write with symlinked parent/target refusal
  on `--execute`. The agent never spawns the enumerator; an
  operator or guest service pipes its output in. Evidence is
  fixture enumerator text round-tripping through the daemon
  feed parser. The clipboard seam likewise now has an
  in-tree bridge (`clipboard_bridge.rs`, CLI
  `crabby-guest-agent clipboard --from xclip|xsel|wl
  [--input FILE] [--out FILE] [--execute]` and
  `clipboard --apply xclip|xsel|wl --seam FILE`): intake
  bytes piped from a real clipboard reader (`xclip
  -selection clipboard -o`, `xsel --clipboard --output`,
  `wl-paste --no-newline`) are validated against exactly
  what the daemon will announce (non-empty, 1 MiB seam cap,
  validated text or PNG; binary/control/truncated-PNG
  intake refuses here instead of being skipped and counted
  by the daemon) and written atomically at 0600 with
  symlinked parent/target refusal; dry-run reports byte
  count and format only, never contents. The apply side
  prints the exact format-aware writer command for the
  seam's current bytes (`xclip -selection clipboard -i`,
  `-t image/png` for PNG; `wl-copy [--type image/png]`;
  `xsel` is text-only, so a PNG apply-plan for it refuses)
  with the seam path shell-quoted, and runs nothing. The
  agent never spawns a clipboard tool in either direction.
  On X11 guests the clipboard is also native
  (`x11_clipboard.rs`, CLI `clipboard --from x11` /
  `clipboard --apply x11 --seam FILE [--serve-secs N]
  [--execute]`): a pure-std selection client reusing the
  enumerator's connection/auth (local displays only, TCP
  refused, cookie never printed) reads `CLIPBOARD` via
  `ConvertSelection` with `TARGETS` negotiation
  (`image/png` preferred, then `UTF8_STRING`,
  `text/plain;charset=utf-8`, `text/plain`, Latin-1
  `STRING` converted to UTF-8; owners refusing `TARGETS`
  get a direct attempt), reassembles `INCR` transfers,
  and refuses an over-cap value whole by bytes-after
  count, never truncated; the apply side owns `CLIPBOARD`
  and answers `SelectionRequest` with the validated seam
  bytes for a bounded window (INCR over 64 KiB, ending
  early on `SelectionClear`). Contents are never printed.
  Evidence is a fixture X server (negotiation, PNG
  preference, INCR both ways, oversize refusal, serve +
  cleared) plus fixture intake bytes and apply-plan
  strings; no real `xclip`/`xsel`/`wl-clipboard` run and
  no live guest X session has been verified. On wlroots
  Wayland guests the clipboard is native too
  (`wayland_clipboard.rs`, CLI `clipboard --from wayland`
  / `clipboard --apply wayland --seam FILE [--serve-secs
  N] [--execute]`): a pure-std data-control client
  (`ext_data_control_manager_v1` preferred,
  `zwlr_data_control_manager_v1` fallback; neither
  offered — GNOME/KDE today — is an error naming the
  gap, not an empty clipboard) reads the selection via
  offer mime negotiation (`image/png` preferred, then
  UTF-8 text forms) over a pipe passed with `SCM_RIGHTS`,
  bounded by the seam cap and validated exactly like
  piped intake; the apply side owns the selection and
  answers receive requests with the validated seam bytes
  for a bounded window, ending early on `cancelled`,
  refusing unknown mime types by closing the pipe
  unwritten. Contents are never printed. Evidence is a
  fixture compositor (negotiation, missing-manager and
  empty-selection errors, unusable-mime refusal, serve +
  cancelled); no live guest Wayland session has been
  verified. The seam operator is now packaged
  (`packaging/guest-agent/`): `crabby-guest-sync.sh` pipes
  real enumerator/clipboard-reader output into the two
  producers and applies host-originated seam changes with
  the matching writer (fixed argv only; the printed apply
  plan is validated, never executed as a shell string; a
  private last-applied copy prevents echo loops; state dir
  0700, seams 0600, symlinked state refused), with systemd
  user units for the agent and the sync loop
  (`graphical-session.target`, never root). Evidence is
  fake-tool fixture cycles in `test-packaging.py`; a live
  guest run stays owed. What
  remains owed: live verification (the native X11/Wayland
  enumerators, clipboards, and window-control apply —
  EWMH on X11, title-matched foreign-toplevel on Wayland,
  title-matched hyprctl dispatch on Hyprland —
  above replace the piped seams on X11 and wlroots guests;
  no live guest window-control run, Hyprland included,
  has been verified)
  — no live guest channel has been verified; evidence is the
  daemon against fixture hosts and the real host-side
  `guest-agent serve` over a Unix socket. Snapshot reconciliation against a
  saved `qemu-img snapshot -l` listing is implemented
  (`image reconcile`, dry-run unless `--write`): discovered
  internal snapshots are added with parent unknown (the listing
  encodes no tree), registered internal snapshots missing from
  the listing are reported stale but never auto-deleted, and
  external overlays are untouched; listing dates carry no zone
  and are treated as UTC. Seamless windows/clipboard/
  drag-and-drop over the vdagent path need SPICE guest tools
  (Windows) or spice-vdagent (Linux) inside the guest; the
  native X11/Wayland enumerator/clipboard/window-control paths
  do not. The SPICE server side is
  planning only (`spice.rs`, CLI `spice plan`): loopback-TCP
  (ticket required) or unix-socket server fragment,
  QXL/virtio-gpu display, and the vdagent virtserialport
  channel are validated and emitted as data
  (`spice plan --ticket-file FILE` reads the ticket from a
  capped regular file so it never rides in argv;
  `--ticket PW` still works but warns) — nothing spawns QEMU
  or opens a socket. The client side now has a guarded spawn
  (`spice_client.rs`, CLI `spice client --socket PATH
  [--client remote-viewer|spicy] [--client-bin PATH]
  [--timeout-secs N] [--execute]`, plus the `vm display`
  bridge below): unix-socket only, so no ticket ever rides in
  the client argv and filesystem permissions are the access
  control; dry-run by default (plan, uri, and argv printed,
  nothing spawned), and `--execute` spawns only the planned
  argv under a timeout (no `--timeout-secs` waits for the GUI
  client to close, like `looking-glass client`). The VM plan
  can carry the unix-socket variant (see the seamless-VM
  bullet), so QEMU binds the socket at VM start and the
  client attaches after. Evidence is fixture/fake-client CLI
  tests; no live SPICE session against a Crabby-launched VM
  is verified, and the guest still needs SPICE guest tools
  (Windows) or spice-vdagent (Linux) for clipboard and
  drag-and-drop.
  Non-loopback binds are
  refused by construction.
- virtiofs shared folders have a guarded daemon supervisor
  (`daemon.rs`): `vm-plan`/`vm-run --guest linux
  --share-virtiofs tag=/abs/path[:ro]` plan the daemon argv +
  device, and `vm-run --execute` spawns each `virtiofsd`
  (exact argv shape re-validated, detected binary pinned,
  existing socket refused, socket-ready wait, kill + socket
  cleanup after QEMU exits; dry-run spawns nothing). Evidence
  is a fake-`virtiofsd` fixture; no real virtiofsd/QEMU run or
  Linux-guest mount is proven yet. GPU passthrough
  (`vfio.rs`, CLI `vfio groups|plan|prepare|restore`): IOMMU
  groups are probed from sysfs, whole-group and boot-VGA rules
  are enforced, and the plan carries `vfio-pci` QEMU fragments
  plus prepare/restore steps. Prepare/restore execute only on
  explicit `--execute` through a shape-re-validating executor
  (exact `modprobe vfio-pci` via a probed absolute binary; only
  the three prepare/restore sysfs write shapes, contents pinned
  to the device in the path, symlinked targets refused, every
  step preflighted before anything runs). Prepare first
  persists the original-driver record to a 0600 `--state` file
  (existing record never clobbered, symlinked parent
  components refused on save, symlinked/fifo state refused on
  load without blocking), attempts rollback on
  failure, and restore rebinds from that record — a fresh probe
  after prepare would only see `vfio-pci`. Dry-run by default.
  Evidence is fixture sysfs trees plus a fake `modprobe`; no
  real host driver has been unbound and no real passthrough
  run is verified. Passthrough is wired into the VM spec/plan:
  `vm-plan`/`vm-run --vfio-device ADDR [--vfio-primary ADDR]`
  (persisted in the VM registry as `vfio-device`/`vfio-primary`
  lines) plans the `vfio-pci` fragments only after the
  whole-group/boot-VGA check against probed IOMMU groups — a
  passthrough spec planned without groups, or without KVM, is
  refused — and `vm-run --execute` refuses while a device is
  not yet bound to `vfio-pci`, naming the `vfio prepare` step.
  Plan-level only; no live passthrough VM is verified.
  Looking Glass (`looking_glass.rs`, CLI `looking-glass plan`):
  IVSHMEM shared-memory sizing from resolution (1920x1080 ->
  32 MiB, 2560x1440 -> 64, 3840x2160 -> 128), the QEMU
  `ivshmem-plain` fragment, a tmpfiles.d line for the shared
  file (0660, kvm group), and the host `client.ini`. The
  shared file itself can be created guarded (`looking-glass
  prepare [--execute]`, dry-run by default): exact planned
  size, mode 0660, parent must exist with no symlinked
  component (canonical `/dev/shm` -> `/run/shm` exempt), and
  an existing path or symlink is refused rather than replaced
  or truncated. The
  config files can be written guarded (`looking-glass
  write-config --client-dir DIR --tmpfiles-dir DIR --user NAME
  [--execute]`, dry-run by default): explicit absolute dirs
  only, validated login name in the tmpfiles line, both
  targets preflighted before either write, symlinked targets
  and differing existing files refused (never clobbered),
  identical files left untouched, atomic 0644 writes. The
  client can be spawned guarded (`looking-glass client
  --client-dir DIR [--client PATH] [--timeout-secs N]
  [--execute]`, dry-run by default): preflight requires the
  explicit `.../looking-glass` config dir with `client.ini`
  holding exactly the planned contents, the shm file present
  as a regular non-symlink file of exactly the planned size,
  and a detected executable client binary; the spawn pins
  `XDG_CONFIG_HOME` to the config parent, passes only
  display/session variables through (loader-injection env
  never reaches the client), captures output capped, and
  kills the direct child on timeout without a grandchild
  holding the pipe hanging capture. Evidence is a fake-client
  fixture; nothing reloads tmpfiles or installs the guest
  host service, and no real Looking Glass run is verified.
  It only pays off with a passed-through GPU. The IVSHMEM device is also wired into
  the VM spec/plan (`--looking-glass WxH:/abs/shm-path` on
  `vm-plan`/`vm-run`/`vm registry add`, persisted as a
  registry `looking-glass` line; unset plans no surface):
  the plan emits the memory-backend-file + ivshmem-plain
  fragments sized from the spec resolution and names the
  prepare step, but the file must still be prepared at that
  exact size before QEMU starts.
  It only pays off with a passed-through GPU.
- Emulated TPM has a guarded `swtpm` supervisor (`swtpm.rs`,
  CLI `tpm plan|serve --socket PATH --state-dir DIR
  [--swtpm PATH] [--timeout-secs N] [--execute]`, dry-run by
  default): exact argv shape re-validated at spawn
  (`socket --tpmstate dir=... --ctrl type=unixio,path=...
  --tpm2 --log level=0`; extra flags, `--daemon`, and TCP
  control channels refused), detected absolute binary pinned,
  existing socket refused, socket-ready wait, kill + socket
  cleanup on stop. The per-VM state directory holds TPM key
  material: explicit and absolute, created 0700 when missing,
  refused when symlinked, under a symlinked ancestor, or
  group/world accessible, and never deleted on stop; a
  symlinked socket parent is refused the same way. Evidence is a fake-`swtpm` fixture; no real
  swtpm/QEMU run or guest TPM is proven yet. `vm-run
  --execute` for a TPM spec now spawns the supervisor first
  (`--tpm-state-dir DIR [--swtpm PATH]`, also with
  `--registry`; without a state dir execute still refuses
  rather than start QEMU with a dead TPM) and stops it after
  QEMU exits; dry-run prints the swtpm plan and spawns
  nothing.
- QMP planning/validation (`qmp.rs`, CLI `qmp plan` /
  `qmp check`) plus a Unix-socket client transport
  (`qmp_transport.rs`, CLI `qmp exec <socket> <command>
  [--execute]`, dry-run by default): an allowlist of commands
  (capabilities, query-status, stop/cont, system_powerdown,
  quit, snapshot-save/load/delete, set_password — no
  human-monitor escape
  hatch) encodes to JSON lines, inbound greeting/return/error/
  event messages parse under size/depth caps, and a session
  validator enforces greeting-first, capabilities-first
  negotiation, and id-matched responses over the live stream
  (capped lines/messages, read timeout, events collected).
  `set_password` rotates the SPICE/VNC ticket over the monitor
  so it never sits in QEMU argv (world-readable via /proc):
  the CLI reads the ticket from `--password-file` only, plan
  and dry-run output print it redacted, and `Debug`/notes never
  carry it; only the wire encoding does.
  Evidence is fixture Unix-socket servers only — no live QMP
  session against real QEMU has been verified;
  `system_powerdown` is an ACPI request the guest may ignore,
  and `quit` is a hard stop. A VM spec can now carry the
  monitor endpoint (`--qmp-socket /abs/path.sock` on
  `vm-plan`/`vm-run`/`vm registry add`, persisted as a named
  `qmp-socket` registry line): the plan then emits `-chardev
  socket,id=qmp,path=...,server=on,wait=off` plus `-mon
  chardev=qmp,mode=control`, validated absolute/argv-safe/
  within the 107-byte Unix socket path limit, non-UTF-8 paths
  refused, with a warning when the parent directory is
  group/world accessible. No socket is
  planned by default; QEMU creates the file at start (parent
  directory must exist) and its filesystem permissions are
  the only access control, since QMP has no authentication.
  Managed lifecycle sits on top of the saved endpoint:
  `vm control <registry.txt> <name> status|pause|resume|
  powerdown|quit|snapshot-save|snapshot-load|snapshot-delete
  [tag] [--execute]` resolves the registered spec's
  `qmp-socket` (a spec registered without one is refused with
  the re-register remedy; nothing is ever signalled by name),
  dry-runs by default, and on `--execute` runs the same
  allowlisted QMP exchange as `qmp exec`, printing the parsed
  `state:`/`running:` for `status`. Snapshot tags are
  validated by the encoder before the registry is read, and a
  missing socket reports that QEMU creates it at start and
  removes it at exit. Evidence is a fixture QMP server in the
  CLI tests; no live QEMU session verified.
  `vm-run --execute` refuses when a file already sits at the
  QMP or SPICE socket path rather than letting QEMU unlink and
  replace it (plan-time validation only warns), matching the
  swtpm/guest-agent existing-socket refusal.
  The guest-agent channel has the same managed bridge:
  `vm guest <registry.txt> <name> plan |
  status [--status-file PATH] |
  serve [--execute] [guest-agent serve flags...]` resolves the
  registered spec's `guest-agent-socket` (a spec registered
  without one is refused with the re-register remedy, since
  its plan has no guest-agent virtio-serial port for QEMU
  to dial). `plan` prints the resolved socket, the
  seamless/clipboard/drag toggles, and the clipboard policy
  derived from the spec — raw `guest-agent serve` has no
  spec and always allows shared clipboard, so a spec
  registered `--no-clipboard` is only honoured through
  this bridge — plus the start-order note (QEMU dials as
  client, chardev `server=off`, so the host serve binds
  before or while the VM runs; `--max-sessions N` survives
  guest reboots) and the managed status consumer
  (`status --status-file PATH`, below). `status` probes
  the socket path without connecting (a connect would
  consume a guest session): absent reports the remedy, a
  bound socket reports present with the stale-socket
  caveat, a regular file or symlink is refused with the
  victim intact; without `--status-file` that verdict is
  the whole report, unchanged. `serve`
  dry-runs by default and on `--execute` runs the identical
  session machinery as raw serve (same strict flag parser,
  file inbox/send-file/window-control included) under the
  spec's clipboard policy. Evidence is fixture/socket CLI
  tests including an executed serve against the real
  `guest-agent client`; no live QEMU guest verified.
  The SPICE display has the same managed bridge:
  `vm display <registry.txt> <name> plan|status|client
  [--client remote-viewer|spicy] [--client-bin PATH]
  [--timeout-secs N] [--execute]` resolves the registered
  spec's `spice-socket` (a spec registered without one is
  refused with the re-register remedy, since its plan has no
  SPICE server for a client to attach to). Arguments are
  validated strictly (exit 2) before the registry is read;
  `--client`/`--client-bin` are allowed on `plan` so the
  equivalent raw `spice client --socket ...` command shows
  the chosen client, while `--execute`/`--timeout-secs` are
  client-only. `plan` prints the resolved socket, the
  clipboard policy derived from the spec, the equivalent
  command, and the start-order note (QEMU binds the socket
  at VM start, so the VM starts first and the client
  attaches after). `status` probes the socket path without
  connecting: absent reports the start-the-VM remedy (exit
  1), a bound socket reports present (exit 0) with the
  stale-socket caveat — presence is not proof a VM is
  running — and anything else at the path is refused (exit
  1). `client` dry-runs by default and on `--execute` runs
  the same guarded spawn as raw `spice client`, exiting 0
  only when the client exits 0 without timing out.
  Evidence is fixture/socket and fake-client CLI tests; no
  live SPICE session or QEMU guest verified.
  Both serve routes accept `--status-file PATH`: a
  counts-only status snapshot (`guest_serve_status.rs`,
  strict fixed-key format, atomic 0600, symlinked
  target/parent refused) rewritten on listen, each session
  start/end, and at the end (`listening`/`serving`/`ended`/
  `failed` plus cumulative session/message/file/window-
  control counts — never titles, file names, clipboard, or
  error strings), so a shell/UI consumer can see the
  channel state while it runs instead of only in the final
  stdout report. The initial publish is part of starting
  (an unwritable seam refuses the serve rather than serving
  silently without it; a bind failure still publishes
  `failed`/`bind-error`); later publish failures warn and
  fail the exit code without killing a live session.
  `guest-agent status <status-file> [--require-stamp]
  [--max-age-secs N]` strictly parses and prints the
  snapshot (flags strict: unknown, repeated, missing
  value, or a non-canonical/zero-padded/negative `N` is
  usage, exit 2; `N` is a canonical decimal `u64`, 0
  allowed). Snapshots are v2
  (`crabby-guest-serve-status 2`): every publish is stamped
  with `writer-pid`, `updated-epoch-secs`, and the bound
  socket's `socket-dev`/`socket-ino` (0 = unknown/unbound;
  the bind-error publish is stamped with no socket
  identity, and the initial publish happens after bind, so
  its socket identity is real). Legacy v1 snapshots still
  parse, with zero stamp fields, but that acceptance is a
  migration window with a sunset: the legacy verdict says
  so, and `--require-stamp` refuses unstamped snapshots
  (v1 or unstamped v2) with exit 1 in any state. Both
  status readers print a freshness verdict from the
  stamp: `live` (writer pid exists and, where the socket
  path is known and an identity was stamped, it still
  names the same file), `writer-gone`, `socket-mismatch`
  (socket path missing or naming a different file),
  `clock-skew` (stamp ahead of the reader's clock by more
  than a 120-second tolerance; not proof of life),
  `stale-age` (a `listening`/`serving` snapshot older
  than `--max-age-secs`; a terminal snapshot is supposed
  to be old and is never `stale-age`), or `legacy
  snapshot` (no stamp; freshness unknown), with the
  writer pid and snapshot age where stamped. Without
  `--max-age-secs` the printed age is advisory only — an
  old live snapshot still reads `live` if its writer pid
  exists. Where a socket path is known but the snapshot
  bound no socket identity, the reader says the socket
  identity is unbound in the snapshot and was not
  verified, rather than implying the check happened. The
  stamp proves writer/socket identity at publish and
  writer liveness now, but it is still not a heartbeat —
  counts are last-reported state and nothing proves a
  guest is attached; a reused pid also reads as `live`,
  so `live` means "not proven gone", not proof of
  identity. `guest-agent status` exits 1 when a
  `listening`/`serving` snapshot's verdict is stale
  (`writer-gone`, `socket-mismatch`, `clock-skew`, or
  `stale-age`), and under `--require-stamp` for any
  unstamped snapshot; legacy without the flag and
  terminal snapshots keep exit 0, and a corrupt or
  missing snapshot is refused with exit 1. Evidence is
  fixture/socket CLI tests (listening-to-ended across a
  real client session, symlink/bind/corrupt refusals,
  dead-writer/live-writer/legacy freshness exit codes,
  `--require-stamp`/`--max-age-secs`/`clock-skew`/
  unbound-identity cases and strict flag refusals); no
  live QEMU guest or shell consumer verified yet.
  The managed route consumes that seam:
  `vm guest <registry.txt> <name> status
  --status-file PATH [--require-stamp] [--max-age-secs N]`
  composes the no-connect socket probe above with strict
  parsing of the snapshot (`read_serve_status`).
  Arguments are validated strictly (exit 2) before the
  registry is read: `--status-file PATH` at most once and
  first, then `--require-stamp`/`--max-age-secs N` in any
  order, each at most once; the freshness flags without
  `--status-file`, an unknown flag, a repeat, a missing
  value, or a non-canonical `N` is refused. With the flag, the socket
  verdict prints first, then the snapshot's state and
  stopped tokens and its session/message/window-control
  counts, with the last-reported, not-proof-of-life note.
  A corrupt or missing seam is refused (exit 1) with the
  socket verdict still printed. Pairs that disagree are
  flagged rather than reconciled: a `listening`/`serving`
  snapshot with an absent socket is inconsistent/stale,
  and an `ended`/`failed` snapshot with a present socket
  may be looking at a stale socket. The freshness verdict
  (above) is computed with the spec's socket path, so a
  stamped socket identity is checked against the file
  now at that path. Exit 0 requires the socket present,
  the seam parsing strictly, the state `listening` or
  `serving`, and freshness `live`, or `legacy` without
  `--require-stamp` (legacy keeps the old behaviour with
  the unknown-freshness and migration-window caveats
  printed; under `--require-stamp` an unstamped snapshot
  exits 1 in any state); a live state with a stale
  verdict (`writer-gone`/`socket-mismatch`/`clock-skew`/
  `stale-age` past `--max-age-secs`) exits 1 with an
  explicit stale note even when a socket file is present
  — two stale artefacts no longer agree into exit 0. A
  stamped snapshot that bound no socket identity prints
  that the identity is unbound and was not verified, so a
  present socket plus a `live` verdict is never read as a
  socket-identity check that did not happen.
  Anything else exits 1. Even then the snapshot is
  last-reported state, not proof of life — the socket
  probe does not connect, so neither half proves a guest
  is attached, and a reused writer pid reads as `live`.
  Evidence is fixture/socket CLI tests; a live QEMU guest
  and a shell/UI consumer are still owed.
  Looking Glass has the same managed bridge:
  `vm looking-glass <registry.txt> <name> plan|status|client
  [--client-dir DIR] [--client PATH]
  [--spice-port N|--no-spice] [--timeout-secs N]
  [--execute]` resolves the registered spec's
  `looking-glass` line — the shm path and WxH come from
  the saved spec only, with no command-line override for
  either, so the bridge cannot drift from the IVSHMEM
  device the VM plan emits. A spec registered without
  Looking Glass is refused with the re-register remedy
  (`--looking-glass WxH:/abs/shm-path`), and arguments
  are validated strictly (exit 2) before the registry is
  read. `plan` is read-only: it prints the resolved shm
  path, the WxH-derived size in MiB, and the equivalent
  raw `looking-glass` command, and states the honesty
  limits plainly — it only pays off with a
  passed-through GPU, nothing here installs or starts
  the guest host service, and no guest application is
  launched or proven to be writing frames. `status`
  probes the shm path without opening it: absent exits
  1 naming the `looking-glass prepare` remedy, a regular
  non-symlink file of exactly the planned size exits 0,
  and a size mismatch, symlink, or non-regular file
  exits 1 — exact size proves the file's shape only,
  not that a guest is attached. `client` dry-runs by
  default and on `--execute` spawns the host client
  through the same preflight as raw `looking-glass
  client` above. Evidence is fixture/fake-client CLI
  tests only; a live passed-through-GPU guest run is
  still owed.
  One glance across all of a spec's seams:
  `vm status <registry.txt> <name>` resolves the registered
  spec and probes every seam it configures — disk, firmware
  code/vars, QMP/guest-agent/SPICE/TPM sockets, and the
  looking-glass shm — printing one `present`/`absent`/
  `refused`/`not-configured` line per seam plus a
  configured/present/absent/refused summary. The probe is
  metadata-only: nothing is connected to (a connect to the
  guest-agent socket would consume a guest session), a
  symlinked or wrong-type path is refused rather than
  followed, and a present socket may be stale, so presence
  is not proof the VM is running. Exit 0 requires every
  configured seam present; any absent or refused seam
  exits 1, malformed arguments exit 2 before the registry
  is read. Evidence is fixture CLI tests; no live QEMU
  guest verified.
  The TPM channel has the same managed bridge:
  `vm tpm <registry.txt> <name> plan --state-dir DIR |
  status | serve --state-dir DIR [--swtpm PATH]
  [--timeout-secs N] [--execute]` resolves the registered
  spec's `tpm-socket` (a spec registered without one is
  refused with the re-register remedy, since its plan has
  no `tpm-tis` device for QEMU to attach). The state
  directory is deliberately not stored in the spec: it
  holds the VM's TPM identity (key material), so the
  operator supplies it on every `plan`/`serve` and must
  keep passing the same directory to keep the same TPM;
  on `--execute` it is created 0700 when missing, refused
  when symlinked or group/world accessible, and never
  deleted on stop. `plan` prints the resolved socket, the
  state dir, the QEMU fragment (`-chardev
  socket,id=chrtpm,...` plus the `tpmdev`/`tpm-tis`
  pair), and the equivalent raw `tpm serve --socket ...
  --state-dir ...` command, and spawns/creates nothing.
  `status` takes no flags and probes the socket path
  without connecting (a connect would land on the swtpm
  control channel): absent reports the `vm tpm ... serve`
  remedy, a bound socket reports present with the
  stale-socket caveat, and a regular file or symlink is
  refused with the victim intact. `serve` dry-runs by
  default (`dry run: nothing spawned`, nothing created)
  and on `--execute` runs the same guarded swtpm
  supervisor as raw `tpm serve`, holding the socket for
  `--timeout-secs` (default as raw serve, capped at
  3600), then stops it: socket removed, state dir kept.
  `--swtpm`/`--timeout-secs`/`--execute` are serve-only,
  and arguments are validated strictly (exit 2) before
  the registry is read. The alternative for a plain VM
  start is `vm-run --registry <registry.txt> <name>
  --execute --tpm-state-dir DIR [--swtpm PATH]`, which
  spawns the supervisor for the QEMU run and stops it
  after; `vm tpm serve` is for holding the TPM socket
  independently of QEMU. Evidence is fixture/socket CLI
  tests including an executed serve against a fake
  `swtpm` fixture; no live swtpm/QEMU run or guest TPM
  is proven yet — that proof is still owed.
  Passthrough has the same managed bridge: `vm vfio
  <registry.txt> <name> plan|status|prepare|restore
  [--sysfs-root DIR] [--state FILE] [--romfile ADDR=FILE]...
  [--execute]` resolves the registered spec's
  `vfio-device`/`vfio-primary` lines (a spec with none is
  refused with the re-register `--vfio-device` remedy for
  every action) instead of making the operator retype the
  addresses for raw `vfio`. `plan` prints the saved devices
  and primary, the equivalent raw `vfio plan` command line,
  and the raw plan itself (QEMU fragments, prepare/restore
  steps, warnings, or every refusal), noting prepare must
  run before `vm-run`; it creates nothing. `status` prints
  per-device readiness from a sysfs snapshot (group, bound
  driver, `ready`/`host-driver`/`unbound`/`missing`/
  `boot-vga`, plus a `ready=<n>/<total>` summary) and exits
  0 only when every device is bound to `vfio-pci`.
  `prepare`/`restore` mirror raw execution and state
  handling exactly — `--state FILE` required, dry-run by
  default, original drivers recorded before prepare touches
  sysfs, rollback attempted on prepare failure, state
  removed after a clean restore — with two managed guards:
  a `--romfile` (plan/prepare only) must name a spec device,
  and restore refuses a state record naming any device
  outside the spec, so it can never rebind a foreign
  device. Arguments are validated strictly (exit 2) before
  the registry is read. Evidence is fixture sysfs trees
  plus a fake `modprobe` in the CLI tests (executed
  prepare/restore writes land in the fixture only); no host
  driver has been unbound through this bridge and no live
  passthrough VM is verified — that proof is still owed on
  real IOMMU hardware.
- Shared folders have the same managed bridge:
  `vm shared <registry.txt> <name> plan|status|serve
  [--virtiofsd PATH] [--timeout-secs N] [--execute]`
  resolves the registered spec's `--share` (9p) /
  `--share-virtiofs` folders (a spec registered without
  either is refused with the re-register remedy).
  `plan` prints each folder's tag, backend, host path,
  and read-only flag plus the virtiofsd daemon argvs and
  the managed serve command; `status` probes host paths
  and virtiofs sockets by metadata only — it never
  connects, so a running daemon is undisturbed and a
  stale socket is reported as its state, not as proof of
  a live daemon — and exits 0 only when every folder is
  ready (host dir present and, for virtiofs, its socket
  present); a missing host dir, a non-directory or
  symlinked host path, or an absent/refused socket exits
  1. `serve` supervises the virtiofsd daemons through
  the same guarded `DaemonSupervisor` as `vm-run`
  (argv shape re-validated at spawn, binary pinned to an
  absolute executable named `virtiofsd` — `--virtiofsd
  PATH` or detected on PATH/libexec, absent is an honest
  unavailable refusal — existing socket refused,
  socket-ready wait, kill + socket cleanup on stop) and
  holds them for `--timeout-secs` (1..=3600, default 30,
  as `tpm serve`), dry-run by default printing the exact
  daemon argvs and spawning nothing. 9p folders need no
  daemon because QEMU serves them built-in, so a 9p-only
  spec's serve dry-run prints the plan and that note,
  while `--execute` refuses rather than pretend to hold
  something. Arguments are validated strictly (exit 2:
  serve-only flags, repeats, unknown flags, canonical
  timeout) before the registry is read, as in `vm guest`.
  Evidence is fixture dirs and a fake-`virtiofsd` script
  in the CLI tests (socket appears under serve, removed
  on stop); no real virtiofsd has been spawned and no
  live guest mount verified — that needs a Linux host
  with virtiofsd + QEMU and is still owed.
  The saved network mode has the same managed view:
  `vm network <registry.txt> <name> plan|status` resolves
  the registered spec's `--network nat|host-only|off` mode
  and prints the QEMU netdev argv fragments and exposure
  class it plans (`vm_network.rs` is the single source for
  those fragments). `nat` plans `-netdev user,id=net0` plus
  `virtio-net-pci,netdev=net0`, exposure `outbound-only`:
  QEMU user networking gives the guest outbound access with
  no inbound listener. `host-only` plans `-netdev
  socket,id=net0,listen=127.0.0.1:0` plus the same device,
  exposure `loopback-listener`: the socket netdev listens
  on the loopback interface only — the earlier
  `listen=:0` fragment would have bound all interfaces,
  exposing the guest link to the LAN, which is the
  opposite of host-only. `off` plans `-nic none`, exposure
  `none`, and is a valid configured state, not an error.
  Both actions are read-only, take no flags, and validate
  arguments strictly (exit 2) before the registry is read;
  a missing registry or unknown VM is refused (exit 1)
  with the `vm registry add` remedy, and the registry file
  is never created. `status` prints the same configured
  mode/exposure/argv plus an honest runtime line: QEMU
  owns the netdev and nothing about its live state is
  recorded anywhere the registry can see, so live state is
  not observable from the registry and no probe is faked —
  `status` connects and binds nothing. Honest limits: the
  host-only listener port is ephemeral (`:0`, chosen by
  the OS when QEMU starts) and is neither configurable in
  the spec nor recorded anywhere, so a peer process cannot
  discover it from CrabbyFiles state today; and the mode
  is static config fixed at registration — changing it
  means re-registering the spec and restarting the VM,
  there is no live reconfiguration. Evidence is fixture
  CLI tests over all three modes; no live QEMU netdev has
  been verified.
- The saved firmware spec has the same managed bridge:
  `vm firmware <registry.txt> <name> plan|status|
  init-vars --template FILE [--execute]|reset-vars
  --template FILE --state stopped [--execute]`
  (`vm_firmware.rs`) resolves the registered spec's OVMF
  code/vars paths instead of making the operator retype
  them; a spec registered without `--firmware-code`/
  `--firmware-vars` is refused with the re-register remedy.
  `plan` prints the resolved code/vars surface read-only
  and exits 0; `status` probes both files and exits 0 only
  when both are ready — a missing file, or a symlinked
  vars path, reports not-ready (exit 1) with the victim
  untouched. `init-vars` copies an explicit vars template
  to the per-VM vars path (the copy Windows 11's UEFI/
  Secure Boot install needs before first boot; never share
  one vars file between VMs) and `reset-vars` replaces an
  existing vars file from the template, discarding its
  boot entries and enrolled keys; both are dry-run by
  default and write only on `--execute`. Reset additionally
  requires `--state stopped`, because replacing vars under
  a running guest would corrupt its boot entries — that
  state is operator-asserted, not verified: nothing here
  proves QEMU is not running. Arguments are validated
  strictly (exit 2) before the registry is read:
  plan/status take no flags, init-vars forbids `--state`,
  reset-vars requires exactly `--state stopped`, and an
  unknown flag, a repeat, or a missing value is refused.
  Honest limits: file presence/readiness is not OVMF
  content validation — neither the code image nor the vars
  template is parsed, a Secure-Boot-capable OVMF build and
  enrolled Secure Boot keys in the vars image are not
  verified, and a ready status does not prove the guest
  will boot. Evidence is fixture-file CLI tests; a live
  QEMU boot against real OVMF firmware is still owed.
  Host resource fit has the same managed bridge:
  `vm resources <registry.txt> <name> plan|status
  [--meminfo PATH] [--kvm-path PATH]` resolves the
  registered spec and assesses its saved vCPUs, RAM,
  and KVM want (`--no-kvm` honoured) against a probed
  host snapshot (`vm_resources.rs`): CPU count, total
  and available RAM from a bounded `/proc/meminfo`
  read, and KVM presence from the device path's
  metadata only — `/dev/kvm` is never opened, a symlink
  there is refused rather than followed, and a regular
  file is reported as not a character device, so the
  plan shows the software-emulation (`tcg`) QEMU argv
  fragments instead of `accel=kvm`. `--meminfo` and
  `--kvm-path` inject fixture or operator-chosen probe
  paths in place of the `/proc/meminfo` and `/dev/kvm`
  defaults; arguments are validated strictly (exit 2)
  before the registry is read, and an unknown VM or
  missing registry is refused (exit 1). `plan` prints
  the full report — host snapshot, per-resource fit,
  argv fragments, problems and warnings — and exits 0
  even when the spec does not fit; `status` prints the
  assessment ending in `verdict: fit`/`verdict: unfit`
  and exits 0 only when the spec fits. Both are
  read-only: nothing is created, connected to, or
  spawned. Honest limits: this is a snapshot probe, not
  a reservation — `MemAvailable` fluctuates with host
  load and other VMs, the CPU count says nothing about
  cgroup quotas or current load, and KVM device
  presence is not permission (the path is never opened,
  so an unopenable `/dev/kvm` still reports present;
  only a real QEMU start proves acceleration works).
  Evidence is fixture CLI tests (injected meminfo and a
  regular-file KVM stand-in, fit/unfit/strict-args);
  live QEMU proof on KVM hardware is still owed.
  Cloning a registered spec has the same managed shape:
  `vm clone <registry.txt> <name> <new-name> --disk FILE
  [--strip-unique] [--execute]` copies the saved spec
  under a new name pointing at the new disk, dry-run by
  default; `--execute` registers the clone spec and saves
  the registry, nothing more. Spec only: the disk image
  itself is not copied, created, or verified — preparing
  the clone's disk (for example via `image clone` against
  the image registry, or a fresh install) is the
  operator's step, and a clone registered against a disk
  that does not exist will not boot until it does. A
  duplicate new name, the source's own disk, an unknown
  source name, and a missing registry file (never
  created) are all refused; arguments are validated
  strictly (exit 2) before the registry is read. Host
  resources only one VM may own (the source's sockets
  and the like) are not silently shared with the clone:
  a source carrying them is refused unless
  `--strip-unique` drops them from the clone spec, and
  the render says what was stripped, so the clone is
  re-registered with its own endpoints before it gets a
  managed channel. Evidence is fixture CLI tests
  (dry-run byte-for-byte, executed registration,
  same-disk/duplicate/unknown/missing refusals,
  strip-unique, strict args); no cloned VM has been
  booted under live QEMU, and that proof is still owed.
- Failure learning is counts, not a model, and only as good as
  the recorded history. Signatures are stored locally only, in a
  caller-supplied store file; nothing records until consent is
  switched on, and the shell UI does not call the `learn` CLI yet.
- Settings gaming profiles are importable (`gaming.rs`): the
  compat-relevant lines of the GamingSettings text form
  (`compat=`/`game=`/`default_compat_profile_id=`) are parsed and
  re-validated with the Settings model's rules, then converted to
  compat settings (default profile = global layer, per-game
  assignment = file-name profile). Unexpressible fields surface as
  notes: a native runtime, a version pin (runtime choice here is
  Proton-only/Wine-only), and the prefix path (compat settings
  reference a managed prefix id; registering the path is the
  caller's step, via `prefix registry add`). The converted store
  can be merged into a profile store file (`gaming import
  <settings.txt> --store FILE [--execute]`, dry-run merge plan by
  default): imported profiles win by id, unrelated existing
  profiles are kept, an import with no default profile does not
  wipe the existing global layer (so an import that deliberately
  resets the global layer to all-defaults cannot clear it — the
  guard keys on a non-default imported global), a corrupt existing store
  refuses the write rather than silently dropping lines, and the
  write is atomic owner-only with symlinked targets refused. The
  same settings file can be checked read-only (`gaming status
  <settings.txt> [--game <exe>]`, `gaming_status.rs`): it reuses
  the import path's bounded no-follow read and parser, reports
  the profiles, default, and game assignments with their
  problems and warnings (env keys named, env values never
  printed), and ends in `ready: yes|no`, which governs the exit
  code (0 ready, 1 not ready, missing, or unparseable; strict
  argument errors exit 2 before the file is read). `--game`
  resolves one executable through its assignment — explicit, or
  inheriting the default profile; an executable with no
  assignment, or an assignment whose profile does not resolve,
  exits 1 with the remedy (check the executable name, or add an
  assignment in Settings). Nothing is written or launched;
  evidence is fixture settings text, and a live Settings file
  from the shell is still owed. The shell UI does not call this
  yet.

## Managed VM disk bridge (`vm disk`)

`vm disk <registry.txt> <name> plan|status|inspect` resolves a
registered VM to its saved disk path and probes that path
read-only: `plan` renders the disk plan and exits 0, `status`
exits 0 only when the disk is ready, and `inspect` adds the
image-inspection detail (format, header verification, sizes,
backing file, warnings) behind the verdict, with the same
exit rule. A missing disk is reported not-ready; a symlinked
disk path is refused rather than followed. Nothing is created
or modified by these actions.

The mutating actions — `snapshot-create <snap>`,
`snapshot-revert <snap>`, `snapshot-delete <snap>`,
`clone <dest.qcow2>`, and grow-only `resize <gib>` — are the
managed counterpart of raw `image snapshot-*|clone|resize`:
instead of retyping the disk path and image-registry id, the
operator names the VM, and the bridge resolves the image
registry entry registered for the spec's exact disk path
(snapshots are then resolved by name within that image). A
disk with no exact-path entry, or an unknown snapshot name,
is refused with the remedy rather than guessed at. Mutating
actions require `--image-registry FILE` and `--state stopped`,
are dry-run unless `--execute`, and delegate to the same
vmimage `qemu-img` argv plans, guarded executor, and
exit-0-only image-registry write-back (snapshot create/delete)
as the raw image CLI. Argument validation is strict (exit 2:
unknown or repeated flags, missing values, mutating flags on
read-only actions, missing `--image-registry`/`--state`, a
`--state` other than exactly `stopped`, an invalid snapshot
name, a non-canonical resize size) and happens before either
registry is read.

Honest limits: `--state stopped` is operator-asserted, not
probed — the bridge has no live VM-state source, so asserting
it for a running VM is exactly as dangerous as with the raw
image CLI. Evidence is fixture disks/registries and a fake
`qemu-img` on PATH for dry runs; live `qemu-img` execution
against a real image and any live QEMU guest proof are still
owed.

## Screenshots

`screenshots/compatibility/{light,dark,glass}.png`, rendered by
`tools/render-compat-screenshots.py` from the real fixture report
(`cargo run -p crabby-compat --example compat_report`): fixture
Steam/Bottles/PATH tree → detection → learned recommendation →
launch plan → VM plan. `depth-{light,dark,glass}.png` come from
`crates/crabby-compat/tools/render-depth-screenshots.py` over
`--example compat_depth_report`: fixture prefixes → profile
resolution → association decisions → qcow2 image/snapshot plans.
The page layout is a preview rendering of that computed data, not
a shipped GUI surface.
