# Rust kernel research (Leap 9 — last, never a launch blocker)

Status: research plan only. No Crabby kernel exists, none is being
written, and nothing in this document is a claim about running code.
Leap 9 is sequenced last (see `docs/AGENT_DIVISION.md` and
`docs/ROADMAP.md` Phase 4/5): the distro (Leap 6) runs on the Linux
kernel meanwhile, and kernel research never blocks launch.

## What this is not

- **Not a new kernel from scratch.** `docs/ROADMAP.md` Phase 5 is
  explicit: a decade of Redox and mainline Rust-for-Linux work exists
  so nobody has to. Writing a competing kernel would spend the
  project's scarcest resource (maintainer trust and years) to
  re-derive solved problems worse.
- **Not a "first pure-Rust OS" claim.** Redox OS has built a Rust
  microkernel, drivers, relibc, RedoxFS, and the Orbital display
  server since 2015. The Linux kernel has Rust as a permanent,
  supported language with production drivers in mainline. Any public
  wording must credit both, per the roadmap's reputation rule.
- **Not a fork.** Both tracks below are collaboration tracks. A fork
  we cannot maintain upstream-quality is a liability, not an asset.

## Track A — Redox (userspace portability proof)

Goal: Crabby shell/suite running on Redox as the "pure Rust, kernel
to pixels" proof, when earlier gates are green.

Hard rule, from the roadmap: Redox does not accept LLM-generated
code. Contributions to Redox itself are human-written code, design,
testing, and ports by people — disclosed, never laundered. Agent work
in this lane is therefore limited to:

- Crabby-side portability: identifying where our userspace assumes
  Linux/Windows/macOS specifics (paths, process model, IPC, display
  protocol, filesystem semantics) and isolating those assumptions
  behind the existing platform seams.
- Research notes like this document, evaluation criteria, and test
  plans that a human can act on.
- Honest gap lists: what in the suite cannot run on a microkernel
  userspace today (e.g. anything assuming `/proc`, systemd units, or
  a Linux-only driver surface) and what abstraction would fix it.

Research questions for this track:

1. Display: Orbital vs. our shell's rendering assumptions — what is
   the minimal compositor contract the shell actually needs?
2. IPC: our agent bus assumes local sockets/files; what maps onto
   Redox scheme-based IPC without changing the verb catalog?
3. Filesystem: RedoxFS semantics vs. our file-operation invariants
   (atomic rename, trash, metadata) — which invariants are portable
   and which are ext4/btrfs assumptions in disguise?
4. Drivers: which device classes does the suite surface (storage,
   network, audio, input, GPU) and what does Redox support today?
   Answer from Redox's own docs/releases, dated, never from memory.

## Track B — Rust for Linux (small, real contributions)

Goal: small contributions where Crabby expertise applies —
filesystems-adjacent, DRM/display, input — following subsystem
maintainer process. Kernel trust is earned in years and review
cycles; we start by being useful, not by proposing rewrites.

Same disclosure rule: anything submitted upstream is human-written
and human-reviewed, with agent assistance disclosed where the
subsystem requires it. Agent work here is research and preparation:
reading subsystem docs, mapping where our userspace touches kernel
interfaces (io_uring, fanotify/inotify, DRM/KMS, evdev, netlink),
and keeping the interface inventory below current.

## Interface inventory (to keep current)

The research surface is the set of kernel interfaces Crabby
userspace depends on. Each entry should eventually record: where we
use it, what breaks without it, and the Redox / Rust-for-Linux
equivalent or gap. Initial list from the current codebase surface:

- Filesystem watching and metadata (explorer, search, backup).
- Process and resource accounting (task manager, quick settings).
- Display/compositing and input (shell, lock screen, screenshot).
- Network configuration and state (settings, nearby sharing).
- Power, thermal, and battery reporting (quick settings, clock).
- Storage topology and health (disk management, installer probing).
- Audio routing (media, quick settings).
- Bluetooth and Wi-Fi state (quick settings, settings).

## Evaluation gates

Research graduates to engineering only when all of these hold
(mirroring roadmap Phase 4/5 gates):

1. Crabby packages maintained in at least two major distro channels
   across a base-distro release upgrade (Phase 3 gate).
2. A named human maintainer owns the upstream relationship; agents
   do not submit upstream.
3. The portability gap list for the chosen track is written, dated,
   and small enough to finish — not aspirational.
4. No launch, distro, or compatibility work is displaced. If Leap 9
   work ever competes with Leap 5–8, Leap 9 waits.

## Honest current status

- Research kernel scope in the pruned plan: 624 items, ~1%
  (`docs/AGENT_DIVISION.md`). That percentage is plan arithmetic,
  not a measure of kernel readiness.
- No Redox port exists. No Rust-for-Linux contribution has been
  made. No kernel code of any kind is in this repository.
- The next concrete research step is the dated interface inventory
  above, filled in from the codebase, followed by the Redox display
  and IPC questions — both documentation-only, both safe to do while
  earlier leaps finish.
