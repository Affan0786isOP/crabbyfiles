# Owning the CPU: GDT/IDT, paging, stack, APIC timer, PS/2 IRQ

This rung takes the machine state the UEFI hello prototype borrowed
from firmware — descriptor tables, page tables, stack, interrupt
routing — and makes it ours. At this rung it was BSP only with no
scheduler, heap, or userspace; later rungs added all three on this
ground (`SCHED_HEAP.md`, `USERSPACE.md`, PCI probe in
`DRIVERS.md`), and where this doc's present tense disagrees with
those, they win. It is still a research prototype, verified by
booting under QEMU/OVMF only.

## Boot sequence after ExitBootServices

Stage 1 runs on the firmware stack with interrupts off:

1. Validate BootInfo, sanitize the memory map, frame allocator up.
2. Walk ACPI RSDP → XSDT/RSDT → MADT (`APIC` table), checksum
   verified, to learn the LAPIC/IOAPIC addresses, CPU count, and
   ISA IRQ → GSI overrides. Missing/corrupt MADT falls back to
   architectural defaults and the log says so.
3. Build page tables (below), software-walk-verify them, load CR3,
   set CR0.WP and EFER.NXE, and prove the high stack mapping with a
   write-via-VA / read-via-phys check.
4. Load our GDT + TSS (CS/DS/ES/SS reloaded, `ltr`), load our IDT.
5. Switch RSP to our kernel stack and call stage 2. The firmware
   stack is abandoned; stage-2 state lives in a static.

Stage 2 runs on our stack:

6. Verify RSP range, selectors, GDTR/IDTR readback.
7. Exception self-tests: `int3` lands in the handler and returns;
   reading the stack guard page faults with CR2 in the guard page
   and the handler skips the faulting instruction.
8. Remap + fully mask the legacy 8259 PICs.
9. Enable the local APIC (xAPIC MMIO, or x2APIC MSRs if firmware
   already enabled that mode), mask LINT0/1, arm the error LVT.
10. Mask all IOAPIC entries; program keyboard IRQ1 (GSI resolved
    through MADT overrides) to vector 0x21, still masked.
11. Initialize the PS/2 controller + keyboard (IRQ1 on, IRQ12 off,
    set-1 translation on, scanning enabled, ACK checked).
12. Calibrate the LAPIC timer against PIT channel 2 (10 ms
    one-shot) and start it periodic at a nominal 100 Hz.
13. Unmask keyboard IRQ, `sti`, print `CRABBY-KERNEL-IRQ-READY`.
14. Wait (TSC-bounded) for ≥50 timer ticks and a decoded key
    press; echo keys to serial; print
    `CRABBY-KERNEL-CPU-IRQ-OK` + `CRABBY-KERNEL-HELLO-OK`; halt.
    Timer-only success prints `CRABBY-KERNEL-CPU-OK-NO-KEY`
    instead — the smoke script requires the full marker and
    injects the key via the QEMU monitor (`sendkey`).

## Paging design (and its honest limits)

- Identity map of RAM + framebuffer + the sub-4 GiB MMIO window
  (minimum 4 GiB, sized from the memory map) with 2 MiB huge
  pages, present + writable + supervisor. This keeps every
  address early boot already uses valid across the CR3 switch.
- Kernel stack (64 KiB) and double-fault/NMI IST stacks (16 KiB
  each) mapped at `0xFFFF_8000_0000_0000`+ with 4 KiB RW+NX pages
  and an unmapped guard page below each stack.
- LAPIC/IOAPIC pages split out of their huge pages and remapped
  uncacheable (PCD+PWT).
- **Not W^X**: the identity map is RW and executable, so kernel
  code/data are not separated yet. CR0.WP and NXE are enabled so
  the enforcement machinery is live, but the map does not use it
  beyond the stacks. A higher-half kernel with RX/RW split is the
  follow-up, and it wants the bootloader/kernel split first.
- No TLB shootdown (single CPU), no PCID, no huge-page splitting
  beyond the MMIO case, no demand paging: a kernel page fault is
  fatal except for the deliberate guard-page self-test (a ring-3
  fault kills the process instead — `USERSPACE.md`).

## Descriptor tables

- GDT: null, kernel code/data, user code/data (used by the ring-3
  processes in `USERSPACE.md`), 16-byte TSS descriptor. FS/GS are
  left as firmware set them — no swapgs discipline yet.
- TSS: RSP0 = kernel stack top, IST1 = double-fault stack,
  IST2 = NMI stack, no I/O bitmap.
- IDT: all 256 vectors populated with interrupt gates (IF cleared
  on entry; no nested interrupts yet). Stubs normalize the frame
  (dummy error code where the CPU pushes none) and call a Rust
  dispatch with a frame pointer. Timer/keyboard handlers only
  count/enqueue; printing happens in the main loop. Spurious
  interrupts are counted and, per spec, not EOI'd. Unhandled
  exceptions print vector/error/RIP/CR2 and halt.

## Timer and keyboard

- LAPIC timer, divide-by-16, periodic, nominal 100 Hz, calibrated
  against PIT channel 2. Calibration failure is reported and a
  nominal count is used rather than programming garbage. The rate
  is approximate (PIT one-shot granularity); it is a tick source
  for bring-up, not a clock. HPET table/capabilities parsing and calibration math are in core (host-tested, not boot-wired); HPET/TSC calibration against hardware is future work.
- PS/2 keyboard on IRQ1 via the IOAPIC (edge, active-high unless
  the MADT override says otherwise), set-1 scancodes decoded in
  the core crate (shift/caps/extended prefix). No mouse, no
  typematic control, US layout only.
- Legacy PICs are remapped to 0x20/0x28 then fully masked, so a
  spurious IRQ7 can never land on an exception vector.

## Code split (same rule as the rest of the prototype)

Pure logic in `crabby-kernel-core`, host-tested, `forbid(unsafe)`:
descriptor encoding (`x86`), page-table construction over an
abstract table store (`paging`), MADT parsing + APIC/IOAPIC
encodings + calibration math (`apic`), scancode decoding (`ps2`).

Hardware access in `crabby-boot-uefi`: `uefi/cpu.rs` (table
loading, ISR stubs, dispatch, CR/MSR/CPUID, stack switch),
`uefi/apic_hw.rs` (LAPIC/IOAPIC/PIC/PIT, MADT discovery),
`uefi/ps2_hw.rs` (8042 init, IRQ intake).

## What this rung did not do

SMP/AP startup, scheduler, threads, heap, userspace/syscalls, PCI
enumeration, MSI-X, HPET, RTC, USB, storage, network, W^X,
higher-half kernel, Secure Boot, real-hardware verification.
Scheduler/heap/userspace/PCI-probe landed in later rungs (see
their docs); the rest still does not exist. QEMU/OVMF only, like
every rung so far.
