# Userspace design (kernel research prototype)

**Status: subset implemented and QEMU-verified; design for the full
version recorded here so the next rungs do not re-litigate it.**
Code: `crates/crabby-kernel-core/src/elf.rs` +
`src/process.rs` (host-tested loader/ABI/validation),
`crates/crabby-boot-uefi/src/uefi/user_hw.rs` (page tables, CR3
switches, trap handling), init programs in
`crates/crabby-boot-uefi/user/` (assembly source + checked-in ELFs,
regenerate with `scripts/build-user-elfs.sh`). If this doc and the
code disagree, the code's tests are the truth and this doc is the
bug.

## What runs today (QEMU/OVMF, q35, TCG)

Three ring-3 processes, each loaded from an embedded static ELF64
image into its own address space (per-process CR3):

- **init-a / init-b** (same source, identity byte + exit code
  differ): verify argc, `getpid`, confirm a bad-pointer `write`
  returns `-EFAULT` and an unknown syscall `-ENOSYS`, grow the
  program break with `brk` and touch it, then loop 40 times —
  busy-wait one timer tick (paced by `uptime`, so preemption is
exercised at any emulator speed), write one character,
increment a private counter —
  **never yielding**. Both exit with their expected codes (11/22)
  and counter=40 in their own address space. Interleaved A/B
  output happens only because the 100 Hz APIC timer preempts them
  (priority 0, 2-tick quantum) and the scheduler round-robins.
- **rogue**: writes hello, then stores to a supervisor identity
  page. The resulting ring-3 #PF kills rogue (logged with vector,
  error code, RIP, CR2); init-a/init-b run to completion. A user
  fault is a process death, not a kernel death.

Markers: `CRABBY-KERNEL-USER-OK`, `-ELF-OK`, `-SYSCALL-OK`,
`-PREEMPT-OK`, gated by `scripts/qemu-smoke.sh` alongside every
earlier marker. A 10 s watchdog in the timer path leaves userspace
and fails the test instead of hanging it.

## Address spaces

Each process root is built fresh:

1. Identity map (2 MiB pages, supervisor-only RW) over RAM/MMIO —
   kernel code, data, heap, GDT/IDT/TSS, framebuffer, and device
   MMIO keep their addresses under every CR3, which is what makes
   the shared-kernel-stack trap path safe. Ring 3 cannot name any
   of it (U/S=0 at the leaf).
2. Kernel + IST stacks mapped high (same physical pages, guard
   pages unmapped) and LAPIC/IOAPIC pages uncacheable, so IRQ
   entry and EOI work identically under a process CR3.
3. The process's own pages: ELF segments W^X (text R+X, data
   R+W+NX), 8-page stack R+W+NX under a guard page at fixed
   `USER_STACK_TOP`, brk pages R+W+NX as they grow.

An image whose segment pages overlap the user stack, its guard
page, or the LAPIC/IOAPIC MMIO pages is refused before mapping:
otherwise the stack mapping would silently overwrite image pages,
or an image page could replace the uncacheable MMIO mapping and
turn timer EOI into a write to a user frame. Forged brk fields
likewise cannot drive mapping sync; the shell checks brk
invariants and mapped-range consistency before mapping or
unmapping, and a brk query never reports a forged break outside
the user window.

Intermediate entries on the path to a user leaf get U/S set
(`paging::map_page_4k` upgrades them); leaves decide access, so
identity leaves sharing the PDPT stay supervisor-only. Before a
root is first loaded, the shell software-walks it
(`paging::user_accessible`): entry executable, stack writable,
guard/kernel/identity pages unreachable — or the process does not
start.

Frames come from a fixed 1 MiB pool (stage-1 carve-out), bump
allocated and zeroed. **No reclaim on exit yet** — exited frames
stay accounted until the test ends; brk shrink unmaps but does not
reuse. The buddy allocator rung owns freeing.

## ELF loader subset

Static ELF64 little-endian x86-64, `ET_EXEC` or `ET_DYN` (bias,
no relocations — image must be position-independent). Rejected,
not ignored: `PT_INTERP`, `PT_DYNAMIC`, `PT_TLS`, W+X (segment or
shared page), write/execute-only segments (x86 has no
read-disable to honor), segments/entry outside the user window,
file ranges outside the image, wrapping `file_offset + filesz`,
entry outside an executable file-backed segment, an `AT_PHDR`
table outside a file-backed segment, incongruent alignment, >16
load segments, >16 MiB mapped span. All offset arithmetic is
overflow-checked; a hostile ELF is the expected input class.

Load plan is page-granular (`elf::page_info`): union permissions
per page, file copies per page, everything else zero (BSS and
padding — frames are zeroed before copying, so nothing leaks from
a previous occupant). Initial stack follows the SysV convention:
argc/argv/envp/auxv (`AT_PHDR/PHENT/PHNUM/PAGESZ/ENTRY/UID/...`),
16-byte-aligned RSP, one argv entry, no environment. No ASLR yet:
load addresses and stack top are fixed, stated plainly.

## Syscall ABI

`int 0x80` — the only DPL-3 IDT gate. Number in RAX, args
RDI/RSI/RDX, result in RAX (negative errno), all other registers
preserved. Our own numbering, not Linux-compatible:

| # | name   | args                  | result              |
|---|--------|-----------------------|---------------------|
| 0 | exit   | code                  | never returns       |
| 1 | write  | fd, buf, len          | bytes written       |
| 2 | yield  | —                     | 0                   |
| 3 | getpid | —                     | pid                 |
| 4 | uptime | —                     | timer ticks (100Hz) |
| 5 | brk    | new_break (0 = query) | current break       |

`write` is fd 1/2 (serial console, output sanitized to
printable + `\n`/`\t`, capped at 512 bytes) — there is no file
system, and the ABI does not pretend otherwise. Pointer
validation is two-layer: core VMA check (range + permissions,
overflow-safe), then a page-table walk of every touched page
before copying. Bad pointer is `-EFAULT`; unknown number is
`-ENOSYS`; bad fd is `-EBADF`.

Why `int 0x80` and not SYSCALL/SYSRET: it reuses the interrupt
frame path (full register save, TSS stack switch, IF cleared by
the gate) with zero new entry asm, and correctness beats speed at
this rung. SYSCALL needs per-CPU GS state (`swapgs`, kernel stack
pointer in GS) and a much more careful entry stub; it arrives
with the per-CPU rung. The ABI (numbers/registers) survives the
move; only the entry mechanism changes.

Capability posture: deny-by-default, like the driver registry and
the agent semantic API. A process has exactly the six syscalls
above, no port I/O (empty TSS iomap), no ambient authority.
Future surfaces (open, IPC, spawn) arrive with explicit grants,
not as ambient additions.

## Preemption

The timer IRQ is the preemption point. On each tick while
userspace is active: sync scheduler time, check the watchdog,
and if the interrupted context is ring 3 and the core scheduler
says `need_resched` (slice expired or a more urgent task is
ready), save the trap frame into the outgoing process's context,
`pick_next`, rewrite the frame with the incoming context, switch
CR3, and let the common stub `iretq` into the other process.
Yield/exit/fault-kill take the same resume path. Policy
(priority + round-robin + aging, quanta 2/5/10 ticks) is the
existing host-tested scheduler; the host test
`timer_preempts_busy_tasks_without_yield` pins the contract.

**One shared kernel stack.** Traps land on the TSS RSP0 stack;
contexts are copied in/out of the frame. This is safe only
because syscalls never block and the kernel is never preempted —
preemption is ring3→ring3 or ring3→idle. Blocking syscalls,
kernel preemption, or SMP each require per-task kernel stacks
(and TSS RSP0 updated per switch); that is the next scheduler
rung, together with IRQ-stack discipline from `docs/SCHED_HEAP.md`.

RFLAGS returned to ring 3 are sanitized (IF forced on — a process
must not be able to stall preemption — IOPL/VM/RF cleared), and
the saved context is validated (user selectors, user RIP/RSP, IF
set) before every resume. A corrupted context refuses to resume
instead of `iretq`-ing somewhere wrong.

## Bug the first boot caught (kept as a warning)

The first `int 0x80` triple-faulted via #SS(0): the TSS struct
from the CPU rung was a naturally-aligned `repr(C)` struct, which
places RSP0 at byte offset 8; the hardware reads it at offset 4.
The CPU therefore loaded a shifted, non-canonical kernel stack
pointer. IST1/IST2 were shifted the same way, so the double-fault
stack would also have failed. Nothing before userspace ever took
a ring transition or an IST vector, so no earlier smoke could see
it. The TSS is now byte-exact storage with offset accessors in
core (`x86::Tss`), pinned by a regression test on raw byte
offsets. Lesson, again: hand-written ABI structs are wrong in
ways only a boot test catches — and only the boot test that
exercises that path.

## Known holes / limits, plainly

- **FPU/SSE state is not saved per process.** Init programs are
  integer-only. A process executing SSE shares FP state with the
  kernel and other processes. Close with eager XSAVE per context
  (or CR0.TS lazy ownership) before untrusted code.
- **No ASLR, no stack canary/auxv randomness, fixed PIDs.**
- **No signals**: faults kill; there is no handler delivery,
  no `wait`, no parent/child (the stage-2 test driver is the
  reaper), no `fork`/`exec`/`spawn` syscall yet.
- **No file system, no IPC, no threads** (one context per
  process), **no SMP** (BSP only, one runqueue).
- **Kernel identity map is still RW supervisor** (not W^X);
  user pages are W^X. Higher-half kernel + W^X identity is the
  paging rung. SMEP/SMAP are enabled when CPUID advertises them
  (user-buffer copies run inside stac/clac); on CPUs without
  them, validation + page-walk is the only barrier, which is
  why both layers exist.
- **Frame pool does not reclaim**; process count and image size
  are capped by it.
- Real hardware untested; QEMU/OVMF TCG only, like every rung.

## Next rungs, in dependency order

1. Per-task kernel stacks + blocking syscalls (sleep/read),
   XSAVE FPU ownership, SYSCALL/SYSRET entry with per-CPU GS.
2. Buddy frame allocator with reclaim; process teardown frees
   tables/frames; `spawn`/`wait` + signals (fault → SIGSEGV
   delivery instead of unconditional kill).
3. IPC with capability grants (the agent-API posture applied to
   processes), then a file system service process and `open/read`
   over IPC — drivers stay probe-only until the IOMMU rung.
4. ASLR + stack/auxv randomization, `ET_DYN` + relocations,
   dynamic linking decision.
5. SMP: AP bring-up, per-CPU runqueues/idle, TLB shootdown —
   only after the single-CPU locking story (spinlocks disable
   preemption; priority inheritance) is real.
