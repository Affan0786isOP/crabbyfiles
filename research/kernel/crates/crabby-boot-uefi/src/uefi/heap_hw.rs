//! Kernel heap shell: owns the arena (frames from the bump frame
//! allocator, identity-mapped) and the unsafe offset->pointer
//! step. Allocation logic is the host-tested core allocator
//! (`crabby_kernel_core::heap`).
//!
//! Locking, stated plainly: there is none in this subset. The
//! heap is only touched from cooperative kernel-task context
//! (never IRQ context — interrupt handlers must not allocate),
//! and cooperative tasks cannot be preempted mid-allocation.
//! Before preemption or SMP, this needs an IRQ-safe spinlock and
//! per-CPU caches; that is a documented rung in
//! docs/SCHED_HEAP.md, not an oversight to discover later.
//! No `GlobalAlloc`/`alloc` crate wiring yet, for the OOM-policy
//! reasons in the core module docs.

use core::fmt::Write as _;

use crabby_kernel_core::heap::{Heap, HeapStats};

use super::Serial;

static mut HEAP: Option<Heap<'static>> = None;
static mut HEAP_BASE: u64 = 0;

/// Initialize the heap over `[base, base+len)` (identity-mapped
/// frames). Returns false if the arena is unusable.
pub fn init(base: u64, len: usize, serial: &mut Serial) -> bool {
    // Null/misaligned/wrapping arena, or re-init over live
    // allocations, must fail rather than construct a wild slice.
    let already = unsafe { (*core::ptr::addr_of!(HEAP)).is_some() };
    if already || base == 0 || base % 4096 != 0 || base.checked_add(len as u64).is_none() {
        let _ = writeln!(serial, "heap: init refused base={:#x} len={}", base, len);
        return false;
    }
    let arena = unsafe { core::slice::from_raw_parts_mut(base as *mut u8, len) };
    match Heap::new(arena) {
        Ok(heap) => {
            unsafe {
                *core::ptr::addr_of_mut!(HEAP_BASE) = base;
                *core::ptr::addr_of_mut!(HEAP) = Some(heap);
            }
            let _ = writeln!(
                serial,
                "heap: arena {:#x}..{:#x} ({} KiB)",
                base,
                base + len as u64,
                len / 1024
            );
            true
        }
        Err(e) => {
            let _ = writeln!(serial, "heap: init failed: {:?}", e);
            false
        }
    }
}

fn with_heap<R>(f: impl FnOnce(&mut Heap<'static>, u64) -> R) -> Option<R> {
    unsafe {
        let base = *core::ptr::addr_of!(HEAP_BASE);
        (*core::ptr::addr_of_mut!(HEAP))
            .as_mut()
            .map(|h| f(h, base))
    }
}

/// Allocate; `None` on OOM / uninitialized / invalid request.
pub fn alloc(size: usize, align: usize) -> Option<*mut u8> {
    with_heap(|heap, base| match heap.alloc(size, align) {
        Ok(Some(offset)) => Some((base + offset as u64) as *mut u8),
        _ => None,
    })
    .flatten()
}

pub fn alloc_zeroed(size: usize, align: usize) -> Option<*mut u8> {
    with_heap(|heap, base| match heap.alloc_zeroed(size, align) {
        Ok(Some(offset)) => Some((base + offset as u64) as *mut u8),
        _ => None,
    })
    .flatten()
}

/// Free a pointer from `alloc`. False on invalid/double free
/// (logged by caller; the heap itself is left unchanged).
pub fn free(ptr: *mut u8) -> bool {
    with_heap(|heap, base| {
        let addr = ptr as u64;
        if addr < base {
            return false;
        }
        heap.free((addr - base) as usize).is_ok()
    })
    .unwrap_or(false)
}

pub fn stats() -> Option<HeapStats> {
    with_heap(|heap, _| heap.validate().ok()).flatten()
}

/// Boot self-test: patterned allocations, page alignment,
/// split/coalesce, double-free rejection, full validation.
/// Leaves the heap empty (one coalesced free block) on success.
pub fn self_test(serial: &mut Serial) -> bool {
    let Some(a) = alloc(100, 16) else {
        return false;
    };
    let Some(page) = alloc_zeroed(4096, 4096) else {
        return false;
    };
    let Some(c) = alloc(8192, 64) else {
        return false;
    };
    let mut ok = (page as u64) % 4096 == 0 && (c as u64) % 64 == 0;
    unsafe {
        core::ptr::write_bytes(a, 0xA5, 100);
        core::ptr::write_bytes(c, 0x5A, 8192);
        ok &= (0..100).all(|i| *a.add(i) == 0xA5);
        ok &= (0..4096).all(|i| *page.add(i) == 0);
        ok &= (0..8192).all(|i| *c.add(i) == 0x5A);
    }
    ok &= free(page);
    // Reuse the hole, then free everything.
    let Some(d) = alloc(2048, 16) else {
        return false;
    };
    ok &= free(a) && free(c) && free(d);
    // Double-free must be rejected, not corrupt.
    ok &= !free(d);
    match stats() {
        Some(s) => {
            let _ = writeln!(
                serial,
                "heap self-test: allocs={} frees={} used_blocks={} free_blocks={} largest_free={} live={} peak={}",
                s.allocations, s.frees, s.used_blocks, s.free_blocks,
                s.largest_free_block, s.live_payload_bytes, s.peak_live_payload_bytes
            );
            ok &= s.used_blocks == 0 && s.free_blocks == 1 && s.live_payload_bytes == 0;
        }
        None => ok = false,
    }
    ok
}
