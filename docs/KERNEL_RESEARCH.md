# Rust kernel research (Leap 9 — last, never a launch blocker)

Status: research plan for the Leap 9 tracks below. Those tracks
(Redox port, Rust-for-Linux contributions) have no code and make no
running-code claim. Separately, a quarantined bare-metal research
prototype does exist in `research/kernel/` (UEFI boot, own
paging/IDT, PCI probe, ring-3 ELF processes; QEMU/OVMF-verified,
not shipped, not in CI — see `research/kernel/README.md` for its
honest status matrix). It is a bring-up experiment, not the Leap 9
kernel and not a product commitment. Leap 9 is sequenced last (see
`docs/AGENT_DIVISION.md` and `docs/ROADMAP.md` Phase 4/5): the
distro (Leap 6) runs on the Linux kernel meanwhile, and kernel
research never blocks launch.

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

### Track A questions 1–2, answered from Redox docs (2026-12-18)

Sources, all Redox's own book at doc.redox-os.org, read
2026-12-18 (the book carries no per-page dates and warns it is
work-in-progress and sometimes outdated, so treat every claim
below as "documented as of the read date", not as a stability
promise): Windowing and Graphics
(`book/graphics-windowing.html`), Schemes (`book/schemes.html`),
Scheme Operation (`book/scheme-operation.html`), and System
Services in User Space (`book/user-space.html`). No Redox code
was read or run for this section, and nothing here is a port
claim.

**Q1 — Orbital compositor contract.** Orbital is one program
that is simultaneously the display server, window manager, and
effects compositor, with a single protocol-server implementation
(unlike Wayland's compositor/client protocol split). Clients
create a window and draw to it through the `orbclient` Rust
library (or `liborbital` for C/C++); documented working client
stacks are winit, softbuffer, SDL 1.2/2, and Mesa OSMesa, with
Slint/Iced/egui arriving via winit/softbuffer/SDL. A client
cannot read another client's input events or framebuffer —
Wayland-like isolation, not X11-like openness. Rendering today
is CPU software rendering: Redox documents no 2D/3D hardware
acceleration yet (Mesa LLVMPipe/Lavapipe for OpenGL/Vulkan), a
userspace implementation of the Linux DRM API to ease porting,
firmware framebuffers via `vesad`, and an `ihdgd` modesetting
driver for Intel Tiger Lake and later.

What that means for the Crabby shell, whose platform layer
(`crates/platform/`) currently speaks Wayland, X11, Win32, and
macOS directly and assumes layer-shell, IME, drag-and-drop, and
clipboard surfaces (`layer_shell.rs`, `ime.rs`, `dnd.rs`,
`clipboard.rs`):

- The minimal contract Crabby actually needs from a compositor
  is: create/destroy a window, present a software-rendered
  framebuffer, receive keyboard/pointer/resize/focus events,
  and the shell-specific surfaces above. The first three map
  onto orbclient/winit as documented; layer-shell-style
  anchoring (panels, launcher, lock screen), IME, drag-and-drop,
  and clipboard ownership are **not documented** in the pages
  read and are open questions, not assumed equivalents.
- Crabby's own window manager (`crates/crabby-wm/`) would have
  no role: Orbital already is the window manager, so a Redox
  Crabby would be a set of Orbital clients (shell surfaces as
  windows), not a compositor. That is an architecture decision
  for a human maintainer, recorded here so it is not discovered
  mid-port.
- Software rendering is the native path on both sides today,
  which is the single most port-friendly fact in this section;
  GPU acceleration is a gap Redox documents about itself, not
  something Crabby would be giving up relative to its current
  pure-Rust software renderer.

**Q2 — Scheme IPC vs. the agent bus.** A Redox scheme is a
uniquely named userspace daemon registered with the kernel
(`File::create(":myscheme")` returns a message channel);
clients use ordinary file operations on paths under the scheme
(`/scheme/tcp/127.0.0.1/3000` is the book's example), the kernel
translates each operation into a request packet for the daemon,
and the daemon multiplexes with the kernel `event` scheme
(epoll-like readiness). Processes live in namespaces that bound
which schemes they can open; the book states all processes
currently start in the root namespace, with sandboxing-by-
namespace and a `null` namespace (open nothing by name, use
only inherited descriptors) as the documented direction.
Existing IPC-shaped schemes include `chan` and `shm` from
`ipcd` (channel and shared-memory managers) plus ordinary
pipes.

The Crabby agent bus (`crates/crabby-agent/src/ipc.rs`) is one
bounded JSON line per connection over an authenticated Unix
socket (named pipe on Windows): a `0600` socket in a
host-chosen runtime directory, a bearer token from a `0600`
token file compared in constant time, no network listener, and
host-owned grants/confirmation/audit above the transport.
Mapping onto schemes without changing the verb catalog:

- Transport maps cleanly: the host would register a scheme
  (name TBD by a human, e.g. `crabby-agent:`) and each client
  `open` + one bounded write/read pair replaces connect + one
  JSON line. The one-request-per-connection framing and the
  envelope format survive unchanged; only the byte pipe changes.
- Authentication does **not** map automatically. The Unix
  socket's same-user guarantee comes from filesystem
  permissions plus the token file; the book's scheme pages
  describe namespace visibility as the access boundary, with
  root-namespace-for-everyone as the current state. Until
  namespace sandboxing is real, the bearer token would have to
  stay, and where its file lives (the `file:` scheme,
  RedoxFS) and who can read it becomes the load-bearing
  question. Peer-uid checks (`SO_PEERCRED`, 3 files in the
  inventory below) have no documented scheme equivalent in the
  pages read.
- Grants, confirmation, audit, and undo are host logic above
  the transport and are unaffected by the mapping — which is
  exactly why the verb catalog does not change.

### Track A questions 3–4, answered from Redox docs (2026-12-18)

Sources, same method and caveat as questions 1–2 (Redox's own
book at doc.redox-os.org, read 2026-12-18, work-in-progress and
sometimes outdated, no per-page dates): the RedoxFS page
(`book/redoxfs.html` and its tooling/install sub-pages),
Hardware Support (`book/hardware-support.html`), Schemes
(`book/schemes.html`), and Boot Process
(`book/boot-process.html`). No Redox code was read or run, and
nothing here is a port or support claim.

**Q3 — RedoxFS vs. Crabby file-operation invariants.** RedoxFS
is Redox's default filesystem, ZFS-inspired and adapted to the
microkernel design (an earlier read-only ZFS driver was
abandoned as too monolithic). Documented current features:
copy-on-write, data/metadata checksums, transparent (whole-
disk, bootloader-supported) encryption, standard Unix file
attributes, and very large file/count limits; it also runs on
Linux via FUSE, and its tooling (`redoxfs-mkfs`, `redoxfs-ar`,
`redoxfs-resize`, `redoxfs-clone`) is documented as experimental
in places ("please backup first" warnings on resize). The
`redoxfs` daemon serves it as the `file:` scheme, set as the
default path handler at boot. What the pages read do **not**
document: rename atomicity/durability semantics, fsync
guarantees, extended attributes, ACLs, hard/symbolic link
semantics, sparse files, reflinks, snapshots as a user surface,
case sensitivity, or filename encoding rules. Absence from the
book is not evidence of absence from the code — it is the list
a human would have to verify against RedoxFS itself before
relying on any of it.

Against the invariants Crabby actually leans on today:

- **Atomic rename for state files** (write temp + rename +
  fsync, used across settings, clipboard persistence,
  notifications, terminal/task-manager config, store
  transactions). This is Crabby's single most load-bearing
  filesystem assumption, and it is exactly the one the book
  does not state. Copy-on-write plus checksums make crash
  consistency plausible, but plausible is not documented: until
  a human verifies rename-over-existing atomicity and fsync
  durability on RedoxFS, every Crabby state writer is
  unverified on Redox, not ported. Portable invariant,
  unproven substrate.
- **Trash** (move-to-trash with restore metadata, collision
  handling, cross-device fallback). Trash is Crabby-side logic
  over rename/copy/delete, so it ports as logic; its weak
  points are the same rename semantics above plus two
  Linux-shaped assumptions: trash directories keyed to mount
  points / device identity, and `.trashinfo`-style metadata
  conventions. RedoxFS-as-`file:`-scheme has no documented
  mount/device identity surface in the pages read, so the
  per-volume trash placement rule would need a Redox-shaped
  replacement, not a translation.
- **Metadata** (mode/owner/times preserved on copy/extract/
  restore; ownership and xattrs already honestly unrecorded in
  backup — see `crates/crabby-backup/GAPS.md`). "Standard Unix
  file attributes" covers the mode/owner/time core Crabby
  preserves today, which is the portable part. Xattrs/ACLs are
  undocumented on the Redox side and unrecorded on the Crabby
  side, so nothing Crabby currently promises would be lost —
  and nothing new could be promised either. The ext4/btrfs
  assumptions in disguise are elsewhere: case-sensitive
  filenames, arbitrary non-UTF-8 filename bytes, hard links
  for dedup-style layouts, and `statfs`-shaped free-space
  reporting. None is documented for RedoxFS in the pages read;
  each is a verify-first item, and filename encoding is the
  one most likely to bite a file manager.

**Q4 — Device classes the suite surfaces vs. documented Redox
support.** The book's Hardware Support table (read 2026-12-18)
lists: CPU x86_64/i586, aarch64 and riscv64gc with limitations;
ACPI, PCI, USB interfaces; storage IDE (PATA), SATA (AHCI),
NVMe; video BIOS VESA, UEFI GOP, Intel GPU; sound Intel and
Realtek chipsets; input PS/2 and USB keyboards/mice/touchpads;
Ethernet Intel gigabit/10-gigabit and Realtek. The Schemes and
Boot Process pages name the matching userspace drivers:
`ided`/`ahcid`/`nvmed`/`virtio-blkd` (disk), `e1000d`/
`rtl8168d` (network, with `smolnetd` for IP/TCP/UDP),
`sb16d`/`ac97d`/`ihdad` plus `audiod` (sound), `inputd`/`ps2d`
(input), `vesad`/`virtio-gpud` (display), `xhcid` and friends
(USB), `acpid`/`pcid` (platform). Drivers are ordinary
userspace daemons in restricted namespaces, spawned per
detected hardware by `pcid-spawner`. The book also states
driver implementations are complete for QEMU and only some
real hardware platforms are known to work well, with a
tested-computers list (`HARDWARE.md` in the Redox repo) as the
authority — a table entry is a driver existing, not a machine
working.

Mapped to what Crabby surfaces: storage, wired Ethernet,
basic audio out, keyboard/pointer input, and a framebuffer
display all have a documented Redox counterpart, which covers
a shell-plus-suite proof on QEMU or known-good hardware. The
gaps are equally clear and mostly sit where Crabby's Leap 5–7
surfaces are richest: no documented Wi-Fi (Crabby's network
settings/quick-settings Wi-Fi surface would be model-only, as
its Bluetooth surface already is), no documented Bluetooth
stack, no GPU acceleration beyond Intel modesetting
(`ihdgd`, Tiger Lake+) and firmware framebuffers (Q1), no
documented printer/camera/sensor classes, and USB documented
for input/HID and storage-adjacent drivers rather than the
general device zoo Crabby's device manager enumerates on
Linux. Power/thermal/battery reporting (UPower/`/sys` in the
inventory below) has no documented Redox equivalent in the
pages read. None of this blocks a research proof; all of it
blocks calling the result a daily-driver OS, which is why
Leap 9 stays last.

Next dated step for Track A: no further book questions are
queued — Q1–Q4 are answered as far as Redox's own
documentation goes. What remains is human work: verify the Q3
rename/fsync/filename items against RedoxFS itself, decide
whether the shell-as-Orbital-client shape (Q1) is acceptable,
and re-date this section when the book or a Redox release
changes the answers. Still documentation-only; no code, no
upstream contact.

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
- Track A questions 1–4 were answered from Redox's own
  documentation on 2026-12-18 (sections above); what remains
  is human verification (Q3 rename/fsync/filename semantics)
  and the shell-shape decision (Q1), before anything graduates
  past research.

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
  made. The only kernel code in this repository is the quarantined
  `research/kernel/` prototype described at the top; it boots
  under QEMU/OVMF only, is unsigned, and has never run on real
  hardware.
- The dated interface inventory above was filled in from the
  codebase on 2026-12-18, and Track A questions 1–4 (Orbital
  contract, scheme-IPC mapping, RedoxFS semantics, device-class
  support) were answered from Redox's own book the same day.
  Next is human verification, not more book research —
  documentation-only, safe to do while earlier leaps finish.
