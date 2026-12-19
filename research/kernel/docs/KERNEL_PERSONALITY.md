# Kernel personality layer: typed syscalls, capabilities, Linux/Windows stubs

**Status: host-testable model only.** Code:
`crates/crabby-kernel-core/src/personality.rs` (`no_std`,
allocation-free, `#![forbid(unsafe_code)]` via the crate root,
zero dependencies). It is **not wired into the boot image**,
does not boot, and runs no Linux or Windows binary. Nothing in
this document is a compatibility claim. The dual-personality
kernel remains long-term research; the near-term compatibility
story is still Proton/Wine plus a seamless VM
(`docs/COMPATIBILITY.md` in the repo root), and the hard walls
below are unchanged by this model.

## Why model it now

If Crabby ever grows its own kernel beyond the current research
prototype (UEFI boot, own paging/IDT, ring-3 ELF processes
behind a small native `int 0x80` surface — see `USERSPACE.md`),
the first design question is not "how do we emulate Linux and
Windows" but "what is the common object/capability layer both
personalities translate into, and what can a process in one
personality reach in the other?" Getting that wrong produces
ambient authority that no amount of later syscall coverage
fixes. This module pins the answer down as testable code while
it is still cheap to change.

## Shape of the model

```text
Linux process ──► translate_linux ──┐
                                    ├──► CommonRequest ──► dispatch ──► common objects
Windows process ─► translate_windows┘        ▲                (file / directory /
                                             │                 process)
agent gateway ──── semantic actions ─────────┘
(above kernel, ordinary capabilities,
 host confirmation for mutations)
```

- **Structured syscall table** (`SYSCALL_TABLE`): the complete
  common operation set — `open`, `read`, `write`, `close`,
  `spawn`, `wait`, `exit`, `getpid` — each row recording
  required rights, expected object kind, whether it mutates,
  and whether it is undoable. Dispatch consults the table;
  there is no second door into the kernel.
- **Capability tokens, deny by default.** A process binding
  (pid *and* personality) must be registered by the kernel.
  Every object operation needs a token the kernel issued:
  slot, generation, object, rights, pid, personality, and a
  keyed check value, all validated against the kernel's own
  grant table on every use. No token, a forged token, a
  tampered token (widened rights, retargeted object), a
  revoked token, and a token replayed after its slot was
  reused all fail with the same error. Userland's only grant
  operation is attenuation — narrowing its own token — which
  cannot widen rights or move a token across pid/personality.
  The check-value mixing is a model of unforgeability, not
  cryptography; a real kernel should keep grants purely
  kernel-side (capability slots) so userland holds nothing
  worth forging.
- **Personalities are namespaces.** A Linux fd and a Windows
  HANDLE with the same numeric value resolve in different
  tables; a token minted for one personality is invalid in
  another; an object created under one personality is
  invisible to the other unless the kernel explicitly marked
  it shared *and* minted a separate capability for the other
  personality. Sharing alone grants nothing. Spawn inherits
  the parent's personality — there is no spawn-into-another-
  personality flag; cross-personality launch would be a host
  decision that registers a fresh binding and mints fresh
  capabilities. Capability validation runs before handle
  resolution, so an invalid token learns nothing about which
  handles exist.

## Translation stubs (subsets, honestly)

Linux (x86-64 numbers for the modelled subset only; anything
else is `ENOSYS`, never guessed): `read` 0, `write` 1, `open` 2,
`close` 3, `getpid` 39, `execve` 59, `exit` 60, `wait4` 61,
`openat` 257. Open flags are limited to
`O_RDONLY/O_WRONLY/O_RDWR/O_CREAT/O_TRUNC/O_APPEND`; unknown
flag bits are refused rather than silently ignored, because
ignoring a flag the caller relied on is a compatibility lie.
`execve` maps to a collapsed spawn: real Linux process
creation is fork+exec with a full address-space copy between
them, which this model does not reproduce.

Windows: named stubs only — `NtCreateFile`, `NtReadFile`,
`NtWriteFile`, `NtClose`, `NtCreateUserProcess`,
`NtWaitForSingleObject`, `NtTerminateProcess`. NT syscall
numbers are deliberately **not** hard-coded: the NT syscall
table is undocumented and renumbered between Windows releases,
so a real implementation would need per-build tables obtained
legitimately. Desired-access bits are limited to
`GENERIC_READ/GENERIC_WRITE/FILE_APPEND_DATA/SYNCHRONIZE` and
dispositions to `FILE_OPEN/FILE_CREATE/FILE_OPEN_IF/
FILE_OVERWRITE_IF` (with `FILE_CREATE` keeping its exclusive
semantics, unlike Linux `O_CREAT`); unknown bits are refused.
Paths arrive as UTF-16 and only ASCII is accepted — non-ASCII
names are refused instead of lossily decoded. NULL and the
current-process/thread pseudo-handles never resolve.

Both translators funnel names through one normalizer: no `..`
or `.` components, no NUL/control characters, no drive/ADS
colons (`file.txt:stream`), no trailing dot/space, no Windows
reserved device names (`CON`, `COM1`, …) — in *both*
personalities, so a Linux process cannot plant a name a
Windows process would interpret as a stream or device alias.
Errors map back per personality (`linux_errno`, `ntstatus`)
using documented values only.

## Agent semantic actions stay above the kernel

The `agent` submodule is a userspace-side gateway, mirroring
the shipped agent API's posture (host-owned sessions,
deny-by-default grants, confirmation, audit, undo — see
`docs/AGENT_SECURITY_MODEL.md`). It holds ordinary
capabilities like any process, cannot mint or widen them, and
mutating semantic actions (`WriteFile`, `Launch`) require a
host confirmation bound to the exact action; a confirmation
for a different action does not transfer. The kernel knows
nothing about semantic actions. If the gateway is compromised,
the blast radius is its capability set — that is the point of
keeping semantics above the kernel instead of inside it.

## Audit and undo hooks

Every dispatch attempt — allowed, denied, or failed — appends
an audit record (monotonic sequence, pid, personality, op,
object, outcome) to a fixed ring and notifies an `AuditSink`
hook. Records never carry names, paths, or contents. The
above-kernel gateway records its own refusals through the same
trail, so denied attempts cannot vanish. Invertible mutations
(write, truncate, create, spawn) return an opaque, single-use
undo token bound to the original binding; undo is itself
audited, a forged or replayed undo token fails, and undoing a
create refuses to destroy a file that has since been written.
The undo table is a bounded window: when it is full of unspent
records, recording a new invertible mutation evicts the oldest
record (whose token then fails like a forgery) instead of
silently returning no token for a mutation the table calls
undoable. PID 0 is not registrable (it is the kernel-object owner
sentinel), and spawn skips PIDs already registered or owning a
process object so a child cannot alias an existing binding.

## Adversarial tests

`cargo test -p crabby-kernel-core personality` (20 tests at
last count, 2026-12-19; the count drifts, trust the command)
covers, among the happy paths: no-token and unregistered-
process denial with audit; forged check values; tampered
rights and retargeted objects; revoked tokens staying dead
after slot reuse; attenuation that only narrows; cross-
personality escape via token replay, fd/HANDLE value replay,
opening a foreign-private name, and kernel refusal to mint a
cross-personality grant for a non-shared object; shared
objects still requiring their own capability; path escapes
and aliases in both conventions; unknown flag/access bits;
pseudo-handles and stdio; handle reuse after close; spawn/
wait/exit with personality inheritance; undo forgery, replay,
and cross-binding spending; and the agent gateway's
capability + confirmation requirements, including
confirmation swapping.

## Hard walls this model does not move

- **Drivers.** A personality layer is useless without storage,
  network, GPU, and WiFi drivers operating real hardware.
  Much of that hardware needs closed firmware and vendor
  documentation that does not exist publicly. The prototype
  still only probes virtio/NVMe (`DRIVERS.md`).
- **Undocumented Windows behaviour.** The NT syscall surface,
  object manager semantics, registry, Win32 subsystem, and
  countless compatibility shims are undocumented and change
  between releases. Wine/Proton represent decades of
  reverse-engineering here; a from-scratch personality would
  start over.
- **Anti-cheat and DRM.** Kernel-level anti-cheat and DRM
  deliberately detect and refuse non-Windows kernels. No
  translation layer fixes that; it is a policy wall, not an
  engineering gap. The honest answer for those titles remains
  a seamless VM or native Windows.
- **Everything else a kernel needs**: a real filesystem, IPC,
  signals, memory management beyond the current subset,
  SMP, power management, and a security audit. The model
  assumes user-pointer validation and scheduling from the
  existing prototype (`process.rs`, `sched.rs`) and does not
  replace them.

## What wiring it up would take (not done here)

Replacing the native `int 0x80` dispatch decision with
`dispatch` for native processes first, then an ELF/PE loader
decision per personality, per-process handle tables in the
shell, and a filesystem to open files from. Each step is its
own rung with its own QEMU evidence; until then this module is
design expressed as tests, and should be read that way.
