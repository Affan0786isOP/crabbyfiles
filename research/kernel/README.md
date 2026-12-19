# Crabby kernel research prototype (UEFI boot + CPU + PCI probe + sched/heap + userspace subsets)

**Status: research prototype, merged to `main` and quarantined in
`research/kernel/` (own Cargo workspace, root `Cargo.toml`
`exclude`). Not shipped, not in CI, not an operating system
yet.** This is the P1 bare-metal bring-up
from the dual-personality OS research: prove the UEFI boot path in
Rust, own the CPU state firmware used to lend us (GDT/IDT, paging,
stack, interrupt routing), enumerate the PCI bus and probe
virtio/NVMe devices, run cooperative kernel tasks on a heap, run
ring-3 processes from ELF images under a syscall boundary with
timer preemption, and be explicit about everything that does not
exist.

It is quarantined from the shipped product exactly like
`crates/tls-rustls`: its own Cargo workspace, listed in the root
`Cargo.toml` `exclude`, zero external dependencies, nothing in the
app depends on it, and the app's lockfile/binary are unchanged.

## What it does today

One unified UEFI image (`BOOTX64.EFI`, ~142 KiB) that:

1. Brings up COM1 serial (+ QEMU debugcon) logging first.
2. Says hello via UEFI ConOut, disables the firmware watchdog.
3. Locates GOP, captures framebuffer geometry (BltOnly/no-GOP
   degrades to serial-only instead of aborting).
4. Locates the ACPI RSDP in the UEFI configuration table.
5. Fetches the memory map and calls `ExitBootServices` with the
   standard map-key retry loop.
6. Enters `kernel_main` (stage 1, firmware stack): validates the
   boot-info struct, sanitizes/classifies the memory map,
   initializes a bump frame allocator, walks ACPI RSDP →
   XSDT/RSDT → MADT, then enumerates PCI (ECAM via ACPI MCFG,
   legacy CF8/CFC fallback; bridge recursion, multi-function,
   BAR sizing with restore), registers every device with the
   driver registry under a probe policy (MMIO+port I/O granted,
   IRQ/DMA withheld — DMA drivers correctly show Denied), and
   probes virtio (vendor-cap walk, common-config features) and
   NVMe (CAP/VS/CC/CSTS decode) devices. Probing happens under
   the firmware identity map on purpose; see `docs/DRIVERS.md`.
7. Builds its own page tables — identity map (2 MiB pages) over
   RAM/framebuffer/MMIO, kernel + IST stacks mapped high with
   guard pages, uncacheable LAPIC/IOAPIC pages — loads CR3, then
   loads its own GDT/TSS/IDT and switches to its own stack.
8. Stage 2 (own stack): exception self-tests (`int3`, guard-page
   fault), legacy PICs masked, LAPIC timer calibrated against the
   PIT and running periodic at a nominal 100 Hz, PS/2 keyboard on
   IRQ1 via the IOAPIC, interrupts enabled. Heap arena (256 KiB)
   self-test, then cooperative kernel tasks (idle + alpha/beta/
   gamma on heap stacks, real context switches, priority/RR/
   aging, yield/sleep/exit) run to completion. Then userspace:
   three ring-3 processes loaded from embedded static ELF64
   images into per-process address spaces — init-a/init-b
   busy-loop writing one character per timer tick without ever
   yielding and are preempted into each other by the APIC timer
   (exit codes 11/22, private counters exact), while rogue
   faults on a supervisor page and is killed without taking the
   kernel down. Syscalls are `int 0x80` (exit/write/yield/
   getpid/uptime/brk, deny-by-default). It waits for timer ticks
   plus a decoded key press, renders the summary to the
   framebuffer console and serial, prints the smoke markers, and
   halts. Design detail: `docs/CPU.md`, `docs/SCHED_HEAP.md`,
   `docs/USERSPACE.md`.

The logic that can be tested without booting lives in
`crates/crabby-kernel-core` (`no_std`, allocation-free,
`#![forbid(unsafe_code)]`) and is host-tested: boot-info validation,
memory-map sanitize/merge/overlap rejection, frame allocation,
framebuffer console rendering/wrap/scroll, PCI ID/BAR/match-rule
decoding, ACPI RSDP/XSDT parsing with checksums, ring log, and the
driver registry (matching + deny-by-default capabilities), GDT/IDT/
TSS descriptor encoding, page-table construction (identity map,
4 KiB mapping, huge-page splitting, software walk), MADT/MCFG
parsing, APIC/IOAPIC encodings and timer-calibration math, PS/2
scancode decoding, PCI enumeration/capability-walk/virtio+NVMe
probe decode against a synthetic config space, the boundary-tag
heap allocator, scheduler policy (RR/priority/aging/sleep/
preemption contract), ELF64 parsing + load planning, syscall
dispatch + user-pointer validation, and TSS field offsets.
**246 unit tests, all passing** (`cargo test` in this directory;
count re-verified 2026-12-19 — it drifts as core models land, so
trust `cargo test` over this number).

Hostile-input round 3 (2026-12-19, host/script evidence only; no
new QEMU, UEFI-target, or real-hardware claim) tightened the
firmware/device/user boundaries: zero ACPI table addresses and
physically overlapping MCFG windows are rejected/skipped;
duplicate MADT IOAPIC/override entries, forged `BootInfo`
reserved/flag/map-shape fields, and truncated or wrapping UEFI
memory-map decodes fail closed; design-only drivers now report a
distinct non-bound state and duplicate device registration is
rejected; PCI vendor 0 is absent, BAR probing clears bus-master
and never writes back W1C status bits, and probe windows must lie
inside a sized memory BAR; ELF entry/`AT_PHDR` and segment file
ranges must name mapped file bytes, images may not claim the user
stack/guard or APIC MMIO pages, and forged brk state cannot drive
mapping sync; heap alignment is payload-address alignment; paging
rejects duplicate table frames and reserved bits in an existing
path before mutation; personality spawn cannot alias a registered
PID and its undo table is an explicit bounded window (oldest
unspent record evicted, never a silent missing token); PS/2 error
bytes cancel a pending extended prefix. The QEMU smoke verdict
now requires each marker exactly once in emission order and does
not grep an oversize/unmeasurable serial log. Boot-shell wiring
for these rules still needs a fresh QEMU/UEFI boot to be called
boot-verified.

Hostile-input round 4 (2026-12-19, host evidence only) audited
the remaining core modules with seeded corpus/model tests:
MADT capacity truncation, duplicate LAPIC/IOAPIC ids, a second
LAPIC address override, non-ISA/reserved override encodings, and
exception vectors programmed as IRQs are refused; misaligned
`BootInfo` map/RSDP/runtime pointers fail validation; a
design-only or capability-denied driver no longer shadows a
bindable lower-scoring driver, and duplicate named drivers /
log-injecting descriptor strings are rejected; forged
kind-mismatched VMAs vouch for nothing, brk cannot grow over an
existing VMA or invent a heap for an imageless space, and exit
codes saturate instead of truncating to success; the scheduler
requires a live excepted task for "all exited", sleepers do not
wake at tick saturation, and re-picks/yields are accounted
honestly; TSS descriptor limits never claim past the TSS,
handlerless IDT gates encode as missing, and null/non-canonical
TSS stack tops are refused; `align_up` hostile alignments and a
zero-capacity ring log no longer panic or under-report drops.

Single-pass completion round (2026-12-19, host evidence only;
no new QEMU, UEFI-target, or real-hardware claim) closed the
remaining offline-completable core surface: ACPI GAS decoder,
FADT ("FACP") and HPET table/capabilities parsing, RSDT entry
API, MSI/MSI-X capability decode + LAPIC message encode,
NVMe CC decode and queue/page-size helpers, x2APIC MSR and
IOAPIC version/pin helpers — all host-tested models, **none
wired into the boot path yet** (no MSI is enabled, no FADT/HPET
register is touched; that needs the IOMMU/UC-MMIO rungs and a
fresh QEMU boot). The same round fixed audit findings across
the core: enumeration counts dropped bridge subtrees, header
anomalies, BAR overlaps, and restore mismatches instead of
reporting a false-complete inventory; capability walks report
truncation/breakage; MADT cross-entry aliasing (LAPIC/IOAPIC
page, overlapping GSI ranges, ownerless overrides, empty CPU
inventory, duplicate UIDs, truncated known entries) is
rejected and x2APIC processors are inventoried explicitly;
probe-only drivers bind with their stage in the result and
tied drivers report Ambiguous instead of first-registered
wins; directory capabilities scope file/image names to their
directory; address encoders refuse aliasing inputs instead of
masking them. Boot-shell callers were updated for the changed
core APIs, but the shell itself still needs a UEFI-target
build + QEMU smoke to be called boot-verified.

The hardware-touching shell (`crates/crabby-boot-uefi`) contains
hand-written raw UEFI structs and the only `unsafe` in the
prototype. It is verified by booting, not by unit tests:
`scripts/qemu-smoke.sh` builds the image, boots it under
QEMU/OVMF with virtio-blk + virtio-net + NVMe devices attached,
injects a key press through the QEMU monitor after the kernel
prints `CRABBY-KERNEL-IRQ-READY`, and passes only if the serial
log reaches every marker exactly once and in emission order:
`PCI-OK`, `VIRTIO-PROBE-OK`, `NVME-PROBE-OK`, `HEAP-OK`,
`SCHED-OK`, `USER-OK`, `ELF-OK`, `SYSCALL-OK`, `PREEMPT-OK`,
`CPU-IRQ-OK`, `HELLO-OK` (all prefixed `CRABBY-KERNEL-`). The earlier hello rung was **verified
2026-12-16** (QEMU 8.2.2, OVMF 2024.02, q35, 256 MiB): GOP
1280x800 BGRX, `ExitBootServices` succeeded, ~205 MiB usable,
hello reached, framebuffer console confirmed by screendump.
This rung was **verified 2026-12-16** (QEMU 8.2.2, OVMF 2024.02,
q35, 256 MiB, TCG): MADT found (LAPIC 0xFEE00000, 1 IOAPIC, 5
overrides, 1 CPU), identity map 4 GiB / 6 tables, CR3 switch and
high-stack write/read verified, GDT/IDT/TSS loaded (CS 0x08, SS
0x10, TR 0x28), int3 and guard-page fault self-tests passed
(CR2 in guard page), LAPIC timer calibrated at 625,319 ticks/10 ms
(divide-16, min of 5 PIT measurements — a single measurement under
host load overestimated and slowed the timer, which is why the
minimum is taken), 50 timer ticks with 0 spurious/APIC-error/
unexpected interrupts, PS/2 keyboard IRQ1 via IOAPIC GSI 1 decoded
`a` make/break from monitor `sendkey`, and a screendump confirmed
the framebuffer summary + markers actually drew (28,416 text
pixels at 1280x800). This rung was **verified 2026-12-16** (same
QEMU/OVMF/q35, virtio-blk + virtio-net + NVMe attached): ECAM
window from MCFG at 0xE0000000 (buses 0..=255), 8 PCI devices,
registry bound=0 denied=3 (virtio-blk, virtio-net, NVMe — no DMA
policy) unmatched=5; virtio caps [PCI, notify, device, ISR,
common] on BAR4, VERSION_1 features, 1 blk queue / 3 net queues;
NVMe BAR0 16 KiB at 0xC000008000, MQES 2047, VS 1.4.0, CSTS
ready, fatal=false; heap self-test coalesced back to one
262144-byte free block, double-free rejected; scheduler tasks
alpha/beta/gamma exited with counters 5/20/3 in 14 switches,
stack canaries intact, heap clean after stack free; full smoke
PASS including the keyboard IRQ. Two scheduler-shell bugs were
caught by the smoke before passing (switch deriving `from` from
already-updated current; idle never declared current) and are
documented at the fix sites. This rung was **verified
2026-12-16** (same QEMU/OVMF/q35/TCG): init-a/init-b loaded at
entry 0x4000b0 in separate roots (isolation software-walk ok),
hello with correct pids, bad-pointer write `-EFAULT`, unknown
syscall `-ENOSYS`, `brk` growth touched and verified, then
40 uptime-paced iterations each interleaved AABB… under timer
preemption (40+ preemptions), counters exact, exit
codes 11/22; rogue killed by ring-3 #PF (error 0x7, CR2 0x1000)
mid-run and the others completed; 79/256 pool frames used;
keyboard IRQ + all earlier markers still PASS. SMEP/SMAP report
false on the default qemu64 CPU (CPUID-gated, logged). The first
userspace boot caught a real bug from the CPU rung: the TSS
struct placed RSP0 at the naturally-aligned offset 8 instead of
the hardware offset 4, so the first `int 0x80` died with #SS(0)
on a shifted, non-canonical kernel stack pointer (IST stacks
were shifted likewise). Fixed with byte-exact TSS accessors and
a regression test. Real hardware remains untested.

## Honest status matrix

| Area | State |
|---|---|
| UEFI entry, ConOut hello, watchdog off | Implemented |
| GOP framebuffer console (5x7 font, wrap/scroll) | Implemented (RGBX/BGRX only) |
| Serial COM1 + debugcon logging, ring log | Implemented |
| Memory map fetch + `ExitBootServices` retry loop | Implemented |
| Memory-map sanitize + bump frame allocator | Implemented, host-tested |
| Buddy frame allocator + reclaim policy | Implemented in core, host-tested; **not yet wired into boot path** (bump allocator still runs at boot) — see `docs/FRAME_ALLOC.md` |
| ACPI RSDP discovery + MADT walk | Implemented in boot path (RSDP → XSDT/RSDT → MADT, checksum-verified; defaults + log if absent) |
| ACPI table parsing (RSDP/XSDT/RSDT/MADT/MCFG, checksums) | Implemented in core, host-tested, wired to real tables |
| ACPI FADT/HPET + GAS parsing | Implemented in core, host-tested; FADT/HPET parsed + logged at boot (log-only, no PM/reset/HPET operation, fresh QEMU boot evidence owed) |
| MSI/MSI-X decode + message encode | Implemented in core, host-tested; **not enabled on any device** (needs IOMMU/remapping + QEMU evidence) |
| PCI decode (IDs, BARs, match rules) | Implemented in core, host-tested |
| PCI enumeration (ECAM + CF8/CFC) | Implemented + QEMU-verified (bridge recursion, multi-function, BAR sizing/restore, capability walk) |
| Driver registry (match + capability policy) | Implemented; enumerated devices bound under probe policy (DMA drivers Denied until IOMMU; design-only matches report `DesignOnly`, never Bound) |
| Own GDT/TSS/IDT, exception handling | Implemented (all 256 vectors, IST stacks for DF/NMI, int3 + guard-fault self-tests) |
| Own paging / page tables | Implemented (identity 2 MiB map + high guarded stacks + UC MMIO pages; identity is RW supervisor — **not W^X** — while user pages are W^X per-process) |
| Own stack | Implemented (64 KiB kernel stack, guard page, firmware stack abandoned) |
| APIC timer + PS/2 keyboard IRQ | Implemented (LAPIC periodic ~100 Hz PIT-calibrated; IRQ1 via IOAPIC, set-1 decode) |
| Scheduler | **Subset**: cooperative kernel tasks (priority/RR/aging, sleep/block/wake) + **preemptive ring-3 processes** (timer-IRQ switch, 2-tick quantum at pri 0); kernel itself not preemptible, one shared kernel stack |
| Heap allocator | **Subset**: boundary-tag arena allocator (256 KiB), host-tested + boot self-test; no locking, no `GlobalAlloc`/`alloc` yet |
| SMP / AP bring-up | **Not implemented** |
| Storage/network drivers | virtio-blk/net + NVMe **probe-only** (identified, registers decoded, never operated; no DMA/IRQ grant) — see `docs/DRIVERS.md` |
| USB, GPU, audio drivers | **Design only** — see `docs/DRIVERS.md` |
| Userspace, syscalls, ELF loading | **Subset implemented + QEMU-verified**: static ELF64 loader (W^X, hostile-header validation), per-process CR3, `int 0x80` syscalls (exit/write/yield/getpid/uptime/brk), fault-kill; no fork/exec/signals/IPC/FS, no ASLR, FPU state not saved — see `docs/USERSPACE.md` |
| Dual-personality syscall/capability layer | **Model only, host-tested**: typed syscall table, deny-by-default capability tokens, Linux/Windows translation stubs (file/process subset) over common kernel objects, agent semantic gateway above the kernel, audit/undo hooks — not wired into the boot image, no Linux/Windows binary runs on it — see `docs/KERNEL_PERSONALITY.md` |
| Separate kernel image loaded by bootloader | **Not implemented** — unified image; `BootInfo` is already a versioned `repr(C)` ABI so the split does not change the contract |
| Secure Boot signing | **Not implemented** — unsigned image; will not boot with Secure Boot enforcing |
| Real-hardware boot | **Not tested** — QEMU/OVMF only (see smoke result above) |
| CI wiring | **Not wired** — run the smoke script manually; proposing CI is a follow-up decision, not done here |

In one sentence: this proves we can boot our own Rust code via UEFI,
take the machine from firmware, own the CPU state (paging, IDT,
stack, interrupt routing), enumerate the PCI bus and identify
virtio/NVMe devices, run cooperative kernel tasks on a heap, and
run preemptively-scheduled ring-3 ELF processes behind a syscall
boundary. It is still not an operating system: one CPU, kernel not
preemptible, no file system/IPC/signals, no operating
storage/network driver — see the matrix above and `docs/CPU.md` /
`docs/SCHED_HEAP.md` / `docs/USERSPACE.md` / `docs/DRIVERS.md`.

## Dependency decision

Zero external crates, including no `uefi` crate. Rationale: the
product dependency policy (pure-Rust audited crates only,
justification + pin + `cargo-audit` per dep) applies a fortiori to
ring-0 code, and the UEFI surface we need (system table, boot
services subset, GOP) is small enough to bind by hand. The cost is
real and acknowledged: hand-written ABI structs can be wrong in
ways only a boot test catches, which is why the QEMU smoke test is
treated as a hard gate. If the UEFI surface grows (protocols for
storage/network boot, runtime services, capsules), re-evaluating
the audited `uefi` crate against hand-binding is an explicit
decision point, not a silent drift.

## Build & test

```sh
cd research/kernel
cargo test                                   # host tests (count above)
./scripts/test-scripts.sh                    # offline script/verdict tests (stubbed QEMU; boots nothing)
rustup target add x86_64-unknown-uefi        # one-time
cargo build --release -p crabby-boot-uefi --target x86_64-unknown-uefi
./scripts/qemu-smoke.sh                      # needs qemu-system-x86_64 + OVMF + python3
```

`qemu-smoke.sh` exit 2 means a requirement is missing or an
input is unusable (no qemu/OVMF/UEFI target, oversize or
comma-bearing firmware path) and **nothing was tested** — it is
not a pass and not a boot failure. Exit 1 is a real verdict
failure: a required marker missing, duplicated, or out of order
as an exact serial line, an oversize/unmeasurable serial log, or a
FAIL/PANIC/EXCEPTION/NO-KEY marker present even alongside every
OK marker. On a host without qemu/OVMF/the UEFI target, QEMU
boot evidence is owed, not implied by `cargo test` or
`test-scripts.sh` passing; the dated 2026-12-16 QEMU results
above are the last boot evidence recorded here, and real
hardware remains untested.

Tested with rustc 1.100.1 (stable) on x86_64 Linux. The boot crate
also compiles on the host as a stub that prints build instructions,
so `cargo test` for the whole research workspace works anywhere.

## Roadmap (next rungs, in dependency order)

1. ~~**Own the CPU**~~ + ~~**Timer + interrupts**~~: done in this
   rung (GDT/IDT/TSS, paging, guarded stack, APIC timer, PS/2 IRQ;
   `docs/CPU.md`). Remaining from those rungs: HPET/TSC calibration,
   MSI-X, W^X / higher-half kernel.
2. ~~**PCI enumeration + virtio/NVMe probe**~~: done in this rung.
   Remaining: MSI/MSI-X, UC MMIO mapping under our page tables,
   IOMMU (VT-d/AMD-Vi) policy grant, then first *operating*
   drivers (virtio-blk/net, NVMe admin+IO queues).
3. **ACPI depth**: FADT/HPET + GAS parsing done in core, FADT/HPET boot log wired (operating PM/reset/HPET still owed, QEMU evidence owed); AML
   interpreter decision (port an existing one vs. write) is a
   major fork — see `docs/DRIVERS.md`.
4. ~~**Heap + kernel threads/scheduler subsets**~~ and
   ~~**Userspace + ELF + syscall + preemption subsets**~~: done
   (`docs/SCHED_HEAP.md`, `docs/USERSPACE.md`). Remaining: wire the buddy
   frame allocator with reclaim into the boot path (host-tested in
   core, `docs/FRAME_ALLOC.md`), per-task kernel stacks +
   blocking syscalls, FPU/XSAVE ownership, SYSCALL/SYSRET entry,
   spawn/wait/signals, IPC with capability grants, heap
   locking/slab/`GlobalAlloc` decision, SMP/AP bring-up.
5. **Bootloader/kernel split**: load a separate kernel ELF from the
   ESP, verify its signature, hand off the same `BootInfo`.
6. **Secure Boot**: shim-style signing path is a third-party process
   dependency; start it early if this ever targets real hardware.

Each rung is weeks-to-months for a small team; drivers (GPU, WiFi)
remain the long pole and partly closed-firmware walls, as assessed
in the dual-personality research doc. Nothing in this prototype
changes that assessment.
