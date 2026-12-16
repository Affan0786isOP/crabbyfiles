# Crabby kernel research prototype (UEFI bootloader + kernel hello)

**Status: research prototype on an isolated branch
(`research/kernel-uefi-prototype`). Not shipped, not in CI, not a
kernel yet.** This is the P1 bare-metal bring-up *starting point*
from the dual-personality OS research: prove the UEFI boot path in
Rust, pin down the driver model as testable code, and be explicit
about everything that does not exist.

It is quarantined from the shipped product exactly like
`crates/tls-rustls`: its own Cargo workspace, listed in the root
`Cargo.toml` `exclude`, zero external dependencies, nothing in the
app depends on it, and the app's lockfile/binary are unchanged.

## What it does today

One unified UEFI image (`BOOTX64.EFI`, ~42 KiB) that:

1. Brings up COM1 serial (+ QEMU debugcon) logging first.
2. Says hello via UEFI ConOut, disables the firmware watchdog.
3. Locates GOP, captures framebuffer geometry (BltOnly/no-GOP
   degrades to serial-only instead of aborting).
4. Locates the ACPI RSDP in the UEFI configuration table.
5. Fetches the memory map and calls `ExitBootServices` with the
   standard map-key retry loop.
6. Enters `kernel_main`, which validates the boot-info struct,
   sanitizes/classifies the memory map, initializes a bump frame
   allocator, registers the built-in driver descriptors, renders
   the hello + boot statistics to the framebuffer console and
   serial, prints `CRABBY-KERNEL-HELLO-OK`, and halts.

The logic that can be tested without booting lives in
`crates/crabby-kernel-core` (`no_std`, allocation-free,
`#![forbid(unsafe_code)]`) and is host-tested: boot-info validation,
memory-map sanitize/merge/overlap rejection, frame allocation,
framebuffer console rendering/wrap/scroll, PCI ID/BAR/match-rule
decoding, ACPI RSDP/XSDT parsing with checksums, ring log, and the
driver registry (matching + deny-by-default capabilities).
**27 unit tests, all passing** (`cargo test` in this directory).

The hardware-touching shell (`crates/crabby-boot-uefi`) contains
hand-written raw UEFI structs and the only `unsafe` in the
prototype. It is verified by booting, not by unit tests:
`scripts/qemu-smoke.sh` builds the image, boots it under
QEMU/OVMF, and passes only if the serial log reaches
`CRABBY-KERNEL-HELLO-OK`. **Verified 2026-12-16** (QEMU 8.2.2,
OVMF 2024.02, q35, 256 MiB): GOP 1280x800 BGRX, `ExitBootServices`
succeeded, 30 sanitized regions / ~205 MiB usable, first free frame
at 0x100000, hello reached; a QEMU screendump confirmed the
framebuffer console actually drew the text (16,772 lit pixels),
not just the serial log. Real hardware remains untested.

## Honest status matrix

| Area | State |
|---|---|
| UEFI entry, ConOut hello, watchdog off | Implemented |
| GOP framebuffer console (5x7 font, wrap/scroll) | Implemented (RGBX/BGRX only) |
| Serial COM1 + debugcon logging, ring log | Implemented |
| Memory map fetch + `ExitBootServices` retry loop | Implemented |
| Memory-map sanitize + bump frame allocator | Implemented, host-tested |
| ACPI RSDP discovery | Implemented (address only; tables not yet walked in the boot path) |
| ACPI table parsing (RSDP/XSDT, checksums) | Implemented in core, host-tested; not yet wired to real tables |
| PCI decode (IDs, BARs, match rules) | Implemented in core, host-tested |
| PCI enumeration (config-space access) | **Not implemented** — zero devices are discovered today |
| Driver registry (match + capability policy) | Model implemented + tested; binds nothing yet (no enumeration) |
| Own GDT/IDT, interrupt handling | **Not implemented** — firmware tables still in use |
| Own paging / page tables | **Not implemented** — running on firmware identity map |
| Own stack | **Not implemented** — firmware stack still in use |
| Timer, scheduler, threads/processes | **Not implemented** |
| Heap allocator | **Not implemented** (no allocation anywhere yet) |
| SMP / AP bring-up | **Not implemented** |
| Storage, USB, network, GPU, audio drivers | **Design only** — see `docs/DRIVERS.md` |
| Userspace, syscalls, ELF loading | **Not implemented** |
| Separate kernel image loaded by bootloader | **Not implemented** — unified image; `BootInfo` is already a versioned `repr(C)` ABI so the split does not change the contract |
| Secure Boot signing | **Not implemented** — unsigned image; will not boot with Secure Boot enforcing |
| Real-hardware boot | **Not tested** — QEMU/OVMF only (see smoke result above) |
| CI wiring | **Not wired** — run the smoke script manually; proposing CI is a follow-up decision, not done here |

In one sentence: this proves we can boot our own Rust code via UEFI,
take the machine from firmware, and render/log from ring 0 — the
first rung of P1. It does not yet own the CPU state (paging, IDT,
stack), which is the next rung and the point where "kernel hello"
starts becoming "kernel".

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
cargo test                                   # 27 host tests
rustup target add x86_64-unknown-uefi        # one-time
cargo build --release -p crabby-boot-uefi --target x86_64-unknown-uefi
./scripts/qemu-smoke.sh                      # needs qemu-system-x86_64 + OVMF
```

Tested with rustc 1.100.1 (stable) on x86_64 Linux. The boot crate
also compiles on the host as a stub that prints build instructions,
so `cargo test` for the whole research workspace works anywhere.

## Roadmap (next rungs, in dependency order)

1. **Own the CPU**: GDT/IDT + exception handlers (page fault, GP,
   double fault with IST stack), own stack, then own 4-level paging
   with a phys-to-virt map. Until this lands, every later subsystem
   is built on firmware state we do not control.
2. **Timer + interrupts**: APIC (x2APIC where available), IOAPIC,
   HPET/TSC calibration; keyboard IRQ as the first real interrupt
   consumer (PS/2), then MSI-X.
3. **PCI enumeration** (ECAM via ACPI MCFG, legacy CF8/CFC
   fallback), feeding the existing registry; first bound drivers:
   virtio-blk/net under QEMU, then NVMe.
4. **ACPI walk**: RSDP → XSDT → MADT/MCFG/FADT in the boot path;
   AML interpreter decision (port an existing one vs. write) is a
   major fork — see `docs/DRIVERS.md`.
5. **Heap + buddy frame allocator**, then kernel threads and a
   scheduler; userspace + ELF + syscall surface after that.
6. **Bootloader/kernel split**: load a separate kernel ELF from the
   ESP, verify its signature, hand off the same `BootInfo`.
7. **Secure Boot**: shim-style signing path is a third-party process
   dependency; start it early if this ever targets real hardware.

Each rung is weeks-to-months for a small team; drivers (GPU, WiFi)
remain the long pole and partly closed-firmware walls, as assessed
in the dual-personality research doc. Nothing in this prototype
changes that assessment.
