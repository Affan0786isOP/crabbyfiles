# Scheduler + heap design (kernel research prototype)

**Status: subsets implemented and QEMU-verified; design for the
full versions recorded here so the next rungs do not re-litigate
it.** Update: timer preemption now exists for ring-3 processes
(`docs/USERSPACE.md`); kernel tasks remain cooperative and the
kernel is not preemptible, for the reasons below. Code: `crates/crabby-kernel-core/src/sched.rs` +
`src/heap.rs` (host-tested policy/logic), shell in
`crates/crabby-boot-uefi/src/uefi/sched_hw.rs` + `heap_hw.rs`
(stacks, switch asm, arena). If this doc and the code disagree,
the code's tests are the truth and this doc is the bug.

## What runs today (verified 2026-12-16, QEMU 8.2.2/OVMF, q35)

- Heap: 256 KiB arena (64 contiguous frames from the bump frame
  allocator, identity-mapped). Boot self-test: patterned
  alloc/free, 4 KiB-aligned allocation, split + coalesce back to
  one free block, double-free rejected, `validate()` tiling walk.
  Marker `CRABBY-KERNEL-HEAP-OK`.
- Scheduler: idle (stage-2 context) + 3 kernel tasks on 16 KiB
  heap stacks with bottom canaries, real context switches
  (win64 callee-saved integer + xmm6–15), priority + round-robin
  + aging policy, yield/sleep/exit. Alpha (pri 2, yields ×5),
  gamma (pri 2, sleeps 2 ticks ×3), beta (pri 3, sleeps 3+3
  ticks) all exit with expected counters (5/3/20), 14 switches,
  canaries intact, stacks freed back to a clean heap. Marker
  `CRABBY-KERNEL-SCHED-OK`. Sleeps measure real APIC timer ticks
  (100 Hz nominal); tick accounting is synced into the scheduler
  at each scheduling point, so sub-tick task runtime correctly
  shows as 0 runtime ticks — accounting granularity is the tick,
  stated plainly.

## Scheduler design

### Policy (implemented)

Priorities 0 (highest) ..= 7 (idle); round-robin within a
priority with per-priority quanta (2/5/10 ticks); a strictly
more urgent ready task wins at the next scheduling point; aging
boosts a ready task one effective level per 50 waited ticks so
starvation is bounded by 7 intervals. Sleep (tick deadline),
block/wake (explicit), exit. Fixed-capacity table (8 in the
shell, const-generic in core), no allocation, O(N) tick — IRQ
context safe in principle, though today ticks are synced from
task context.

Why not CFS/vruntime or EDF now: CFS needs per-task load
tracking and a fairness/latency policy decision tied to what
the shell/desktop workload actually is; EDF needs admission
control and WCET honesty we do not have. Priority+RR+aging is
predictable, testable, and the interface (`tick`, `pick_next`,
`need_resched`, yield/sleep/block/wake/exit) survives a policy
swap.

### Switching (implemented subset, and its limits)

Cooperative only: tasks switch at yield/sleep/block/exit. The
timer drives wakeups/accounting but does not preempt. A task
that never yields keeps the CPU — acceptable only because the
only tasks today are kernel self-tests.

Preemption rung, in dependency order:

1. IRQ stack discipline: timer IRQ entry switches to a per-CPU
   IRQ stack (IST or TSS RSP0 once ring 3 exists), so the
   interrupt frame is not on the interrupted task's stack.
2. `need_resched` checked on IRQ return; switch from the IRQ
   frame (full register save, not just callee-saved).
3. FPU/SSE ownership: lazy save/restore (CR0.TS + #NM) or eager
   XSAVE per task; MXCSR/x87 control per task. Today all kernel
   tasks share FP state assumptions and the switch saves
   xmm6–15 only because the win64 ABI calls them callee-saved.
4. Locking rules: no allocation or blocking in IRQ context;
   spinlocks disable preemption (and IRQ where shared with IRQ
   handlers); priority inheritance for mutexes once tasks block
   on shared resources — without it, priority inversion is a
   when, not an if.
5. Guarded task stacks: map stacks high with guard pages via
   the paging layer (like the boot kernel stack) instead of
   heap stacks with after-the-fact canaries.

### Beyond one CPU / ring 0 (design only)

SMP: per-CPU runqueues + work stealing or a global queue with
affinity masks; AP bring-up (INIT-SIPI) and per-CPU idle/timer
first. Userspace: per-process page tables, ELF loading, syscall
surface, capability-checked IPC (the agent semantic API posture
applied to processes: deny-by-default, host-owned grants). None
of this exists; nothing here should be read as claiming it.

## Heap design

### Allocator (implemented subset)

Boundary-tag blocks tiling the arena: 32-byte header (magic,
state, total, requested) + payload, 16-byte rounding, first-fit
with splitting, coalesce-on-free, alignment to 4096 via
in-block payload alignment + header-delta word. Offset-based
safe core (`&mut [u8]` in, offsets out) so it is host-tested
under `forbid(unsafe_code)`; the shell owns base+offset pointer
arithmetic. OOM is `None`, never a panic. Double-free/wild-free
rejected before mutation; header corruption detected on
free/`validate()`.

Limits, plainly: O(blocks) operations; no redzones/quarantine
(payload overflow is caught at the next operation on the
neighbouring block, not at the write); no locking (cooperative
task context only, never IRQ context); no `GlobalAlloc`.

### Next rungs, in order

1. IRQ-safe spinlock + preemption-disable around allocation,
   once preemption exists. Per-CPU size-class caches (slab) for
   hot small allocations; the boundary-tag allocator becomes
   the large-object path.
2. Buddy frame allocator underneath (replacing the bump
   allocator): physical contiguity for DMA, guard-page stacks,
   page-table frames, heap arena growth. Heap grows by mapping
   more frames instead of one fixed arena.
3. `GlobalAlloc` + `alloc` crate adoption decision: needs an
   OOM policy (who may allocate, what fails how), an
   alloc-error handler that logs and halts cleanly, and a rule
   for which subsystems get allocation capability at all
   (deny-by-default, like driver capabilities). Explicit
   allocation through the shell wrapper until then.
4. DMA-coherent allocation as a separate, explicit API (never
   the general heap): IOMMU-mapped, cache-attribute-correct,
   physically contiguous where required. Conflating DMA memory
   with heap memory is a classic kernel bug source.
5. Hardening: redzones/canaries in debug builds, quarantine for
   freed blocks, allocation-site tracking for leak reports.

## Interaction rules (both)

- IRQ handlers never allocate and never block; they count,
  record, and wake.
- Allocation failure is handled at every call site (driver
  probe degrades, task spawn fails) — no unwrap on heap paths
  in the shell self-tests except where failure is a boot-test
  failure by definition.
- The task table and registry tables stay fixed-capacity and
  allocation-free: early boot must work before the heap does.
