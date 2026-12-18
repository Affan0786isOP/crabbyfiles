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
userspace depends on. Each entry records: where we use it, what
breaks without it, and the Redox / Rust-for-Linux equivalent or
gap.

Measured 2026-12-18 at main `eff57902` by counting Rust files
under `crates/` mentioning each interface (`git grep -il`). Counts
include comments, tests, and pure models, so they measure the
*dependency surface* — where a port would have to look — not proof
of a live call. Interfaces with zero mentions are listed too:
absence is a portability asset worth recording.

| Interface | Files | Main users | Without it | Redox / RFL gap |
| --- | ---: | --- | --- | --- |
| `/proc` | 40 | shell (9), installer (7), widgets, task manager, recovery, diskmgr | Process/resource accounting, mount tables, cmdline, hardware probing degrade to "unknown" | No `/proc` on Redox; needs a scheme-based process/system service. Largest single porting surface. |
| `/sys` (sysfs) | 32 | shell (13), installer, widgets, quicksettings, devmgr | Device inventory, power/thermal/battery, storage topology, IOMMU groups unreadable | No sysfs; device model is scheme/driver based. Second-largest surface. |
| X11 | 83 | shell, wm, app, platform | Legacy display/input fallback gone (Wayland path remains) | Orbital is not X11; XWayland-equivalent is a research question, not assumed. |
| Wayland | 43 | platform (9), shell (8), wm (6), app | Native display/compositing/input contract gone | Orbital has its own protocol; minimal compositor contract is Track A question 1. |
| D-Bus | 36 | notifications (7), platform, compat, shell, quicksettings | Notifications, portals, service state, settings backends lose their bus | No D-Bus; scheme IPC mapping is Track A question 2. |
| Bluetooth (incl. BlueZ 4) | 32 | quicksettings, settings models | BT state/pairing surfaces are models only | Driver + stack support to verify from Redox docs, dated. |
| systemd | 24 | shell (7), services (5), app | Service management, session/boot integration, guest-agent units | No systemd; init/service model differs entirely. |
| PulseAudio mentions | 17 | media, quicksettings | Audio routing state | PipeWire/ALSA below; Redox audio stack to verify. |
| Unix sockets | 17 | compat (5), platform, installer | Agent bus, guest-agent channel, helper IPC, QMP/SPICE sockets | Scheme IPC equivalent needed; verb catalog must not change. |
| virtio | 16 | compat | Guest-agent chardev, virtiofs, VM devices | Microkernel driver model; compat lane is Linux-host shaped by design. |
| ioctl | 12 | diskmgr (4), platform, media, terminal | Disk ioctls, terminal winsize, device control | No ioctl; scheme operations per device class. |
| ALSA | 10 | media, quicksettings | Direct audio device surface | See PulseAudio row. |
| QMP | 10 | compat | VM lifecycle control | QEMU-specific; not a port target, recorded for completeness. |
| polkit | 9 | installer helper, auth | Privileged-install authorization (`auth_admin`) | No polkit; privilege model is a design question. |
| NetworkManager | 7 | settings, quicksettings | Wi-Fi/network state and configuration | Network stack + config service to verify. |
| DRM | 7 | platform, shell, wm | GPU/display device surface under the compositor | Orbital owns display; DRM/KMS is the RFL-relevant interface. |
| udev | 7 | devmgr, installer probing | Device enumeration/events | Driver/scheme enumeration equivalent. |
| VFIO | 7 | compat | GPU/device passthrough planning | Linux IOMMU-group shaped; not a port target. |
| PipeWire | 6 | media, quicksettings | Modern audio/video routing | See PulseAudio row. |
| udisks | 5 | diskmgr, explorer | Mount/eject/storage operations | Storage service equivalent needed. |
| inotify | 4 | ui (2), core (2) | Filesystem watching (explorer, search, backup) | Scheme-based watch/notification equivalent; small, well-isolated surface. |
| cgroup/namespace mentions | 4 | services, compat models | Resource accounting/isolation models | Capability model differs; models only today. |
| keyring | 4 | auth, mail models | Secret storage surface | Secret-service equivalent; hard-gate adjacent, human-owned. |
| evdev / `/dev/input` | 3 / 2 | platform, login/lock | Raw input devices under the compositor | Orbital input path; small surface. |
| SO_PEERCRED | 3 | installer helper, agent IPC | Peer-uid authorization on Unix sockets | Capability handles would replace uid checks by design. |
| UPower | 3 | quicksettings, clock | Battery/power reporting | Power service equivalent; `/sys` fallback also in table. |
| KMS | 1 | platform | Modesetting under DRM | See DRM row. |
| mmap | 1 | platform | Shared-memory buffers | Scheme shared memory equivalent; tiny surface. |
| Landlock | 1 | security model | Sandboxing model mention | Capability model native on Redox; mention only today. |
| fanotify, io_uring, netlink, epoll, timerfd/signalfd/eventfd, seccomp | 0 | — | Nothing today | Absence is deliberate-looking and port-friendly; keep it that way unless a measured need appears. Async IO and readiness currently ride std threads + sockets. |

Reading of the table (2026-12-18):

- The portability cost is concentrated, not diffuse: `/proc`,
  `/sys`, display protocol (X11/Wayland), D-Bus, and systemd are
  five surfaces; everything else is small or model-only.
- The compat lane (virtio/QMP/VFIO) is Linux-host-shaped by
  design and should be excluded from any Redox port scope; it is
  recorded so nobody mistakes it for portable userspace.
- Zero-mention interfaces are the cheapest research win: a
  standing rule against adopting fanotify/io_uring/netlink/epoll
  without a measured need keeps the gap list from growing.
- Next dated step: Track A questions 1–2 (Orbital compositor
  contract, scheme-IPC mapping for the agent bus) answered from
  Redox's own documentation, with sources and dates, by a human
  or with human review — not from model memory.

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
- The dated interface inventory above was filled in from the
  codebase on 2026-12-18. Next: the Redox display and IPC
  questions, answered from Redox's own documentation with dates —
  documentation-only, safe to do while earlier leaps finish.
