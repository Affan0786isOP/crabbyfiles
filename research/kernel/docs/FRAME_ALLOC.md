# Buddy frame allocator with reclaim (host-tested, not yet boot-wired)

`crates/crabby-kernel-core/src/frame_alloc.rs` is the physical-frame
allocator that is meant to replace the bump allocator in
`memmap.rs`. This document records what it does, what is proven, and
what is explicitly not done yet.

## Why

The bump allocator got early boot working (page tables, stacks), but
it has three structural limits:

1. **No freeing.** A frame handed out is gone for the life of the
   boot. Process teardown, page-table reclaim, and any long-running
   kernel need frames back.
2. **No contiguity guarantee.** The boot crate's `alloc_contiguous`
   allocates frames one at a time and checks they happen to be
   adjacent; it works only because a bump allocator over one region
   is trivially contiguous, and it silently burns frames when the
   check fails.
3. **No reclaim.** Loader/BootServices and ACPI-reclaim memory is
   classified but never reused, so on firmware that parks a lot of
   RAM there, that RAM is simply lost.

## Design

Classic binary buddy allocator over one naturally aligned
power-of-two span of 4 KiB frames, orders 0..=18 (4 KiB..1 GiB):

- **Metadata in caller storage.** 2 state bits
  (Free/Split/Allocated/Reserved) plus a 5-bit
  largest-free-block-order summary per tree node, in a
  caller-provided `&mut [u64]` (~14 bits per managed frame;
  112 KiB for a 256 MiB span, 448 KiB at the 1 GiB maximum).
  The summary guides `allocate`'s first-fit search straight
  down one root-to-leaf path — O(MAX_ORDER) node visits on
  any fragmentation pattern, where a left-first tree walk
  visited O(tree nodes) when the only fitting block sat at
  the far right of a fragmented tree (seeded test counts
  visits; the seeded model also checks the returned block
  against a brute-force first-fit expectation every step).
  No allocation, no free lists written into the frames
  themselves, no
  `unsafe` — the crate stays `#![forbid(unsafe_code)]` and every
  operation is host-testable arithmetic. Early boot is expected to
  pass a static BSS array.
- **Span selection from the memory map.**
  `BuddyFrameAllocator::from_regions` takes the sanitized map
  (`memmap::sanitize`), a maximum order, and a `ReclaimPolicy`, and
  carves the largest aligned span that fits one included region,
  the order cap, and the storage budget. Frames below 1 MiB are
  never included.
- **Reclaim is an explicit caller assertion.** `ReclaimPolicy`
  defaults to conventional memory only. Setting
  `reclaim_after_boot` asserts `ExitBootServices` succeeded *and*
  the kernel image / memory-map buffer / boot info have been copied
  out of Loader/BootServices memory; `reclaim_acpi` asserts ACPI
  tables have been parsed and copied. The allocator cannot verify
  either, and getting the ordering wrong corrupts the kernel image,
  so both are opt-in flags rather than defaults.
- **Hole carving.** `reserve_range` marks framebuffer/kernel/MMIO
  ranges inside the span as never allocatable (rounded outward to
  frames, clipped to the span). Reserving over a live allocation is
  an error and changes nothing.
- **Checked frees.** Double frees, sub-block frees, reserved-frame
  frees, misaligned and out-of-span frees are typed errors that
  mutate nothing — in ring 0 these are caller bugs, and failing
  loudly beats corrupting the tree.
- **Fragmentation accounting.** `free_frames` /
  `allocated_frames` / `reserved_frames` / `largest_free_order`
  expose the difference between "plenty free" and "nothing large
  enough", which is the failure mode buddy allocators actually hit.
  A failed allocation does not split free blocks on its way down,
  so probing for a large block is side-effect free. Accounting,
  `largest_free_order`, and allocation feasibility read per-order
  free-block counts maintained on every state transition —
  O(MAX_ORDER) per call, not a whole-tree walk — so polling them
  or retrying a failing allocation cannot be made quadratic in
  the tree size. `from_regions` likewise refuses region lists
  past `MAX_MEMORY_REGIONS` (4096) instead of scanning
  orders x regions unboundedly; merge the map first.

## Proven vs. not

| Claim | State |
|---|---|
| Alloc/free/coalesce, alignment, fragmentation, reserve holes, checked frees, span selection, reclaim policy gating | **Host-tested**: 14 unit tests in `frame_alloc.rs`; `cargo test -p crabby-kernel-core` = 181 passed (re-verified 2026-12-19; counts drift as core models land, so trust `cargo test` over these numbers) |
| Compiles `no_std` as part of `crabby-kernel-core` | Yes, by construction (same crate, `forbid(unsafe_code)`, zero deps) |
| Wired into the boot path | **No.** `crabby-boot-uefi` still uses the bump allocator. Nothing in this slice changes boot behaviour. |
| QEMU/OVMF boot-tested | **No** — there is nothing new to boot yet. No bare-metal claim is made for this slice. |
| Real-hardware tested | No (nothing in this prototype is) |

## Known limitations / follow-ups

- **Single span.** RAM outside the chosen span is unmanaged; the
  bump allocator walks every usable region, so a wholesale swap
  needs a forest of spans (one per region, largest-first) or a
  span-with-reserved-holes layout. Alignment also wastes the
  unaligned head/tail of the chosen region (a 4 MiB region starting
  at 1 MiB yields a 2 MiB span). Both are the price of natural
  block alignment; a forest recovers most of it.
- **No locking / no per-CPU cache.** Fine for the single-CPU
  prototype; required before SMP or interrupt-context allocation.
- **Wiring plan (next rung):** allocate the metadata array as a
  static in the boot crate, build the allocator after
  `ExitBootServices` + map sanitize with reclaim still off, reserve
  the framebuffer and kernel image, switch page-table/stack
  allocation to it, and only then enable `reclaim_after_boot` once
  boot-info copying is audited. That change must pass the QEMU
  smoke script before any "boot-tested" claim.
