//! 4-level x86-64 page-table construction (pure logic).
//!
//! The builder never dereferences a physical address itself: the
//! caller supplies a [`TableStore`] that allocates zeroed table
//! frames and hands back `&mut [u64; 512]` views of them. On real
//! hardware that store is the frame allocator plus identity-mapped
//! casts (in the boot crate); in host tests it is a fixed array of
//! fake frames. Same builder, both worlds — that is the point.
//!
//! Mapping strategy for this rung, deliberately simple and stated
//! plainly: identity-map physical memory (and the MMIO window below
//! 4 GiB) with 2 MiB huge pages, RW, supervisor-only. That is *not*
//! W^X and not a kernel/user split; it is the minimum that lets us
//! own CR3 without breaking the framebuffer/serial/APIC addresses
//! the rest of early boot already uses. On top of the identity map
//! we map the kernel/IST stacks at high canonical addresses with
//! 4 KiB pages and an unmapped guard page below each stack, which
//! is where paging starts earning its keep. Splitting a huge page
//! into 4 KiB pages (for uncacheable APIC/IOAPIC mappings) is
//! supported by [`map_page_4k`].

pub const PAGE_SIZE: u64 = 4096;
pub const HUGE_PAGE_SIZE: u64 = 2 * 1024 * 1024;
pub const GIB: u64 = 1024 * 1024 * 1024;

pub mod flags {
    pub const PRESENT: u64 = 1 << 0;
    pub const WRITABLE: u64 = 1 << 1;
    pub const USER: u64 = 1 << 2;
    pub const WRITE_THROUGH: u64 = 1 << 3;
    pub const CACHE_DISABLE: u64 = 1 << 4;
    pub const ACCESSED: u64 = 1 << 5;
    pub const DIRTY: u64 = 1 << 6;
    pub const HUGE: u64 = 1 << 7;
    pub const GLOBAL: u64 = 1 << 8;
    pub const NO_EXECUTE: u64 = 1 << 63;
    /// Uncacheable MMIO: PCD + PWT selects UC in the default PAT.
    pub const MMIO_UC: u64 = PRESENT | WRITABLE | CACHE_DISABLE | WRITE_THROUGH;
}

/// Physical-address field of a page-table entry (bits 12..=51).
pub const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

pub fn entry_addr(entry: u64) -> u64 {
    entry & ADDR_MASK
}

pub fn is_present(entry: u64) -> bool {
    entry & flags::PRESENT != 0
}

/// (PML4, PDPT, PD, PT) indices for a virtual address.
pub fn indices(va: u64) -> (usize, usize, usize, usize) {
    (
        ((va >> 39) & 0x1FF) as usize,
        ((va >> 30) & 0x1FF) as usize,
        ((va >> 21) & 0x1FF) as usize,
        ((va >> 12) & 0x1FF) as usize,
    )
}

pub fn is_canonical(va: u64) -> bool {
    let sign = (va >> 47) & 1;
    let upper = va >> 48;
    if sign == 0 {
        upper == 0
    } else {
        upper == 0xFFFF
    }
}

/// Where page-table frames come from and how to view them. Frames
/// are identified by physical address; `alloc_table` must return a
/// zeroed, 4 KiB-aligned frame.
pub trait TableStore {
    fn alloc_table(&mut self) -> Option<u64>;
    fn table_mut(&mut self, phys: u64) -> &mut [u64; 512];
    fn table(&self, phys: u64) -> &[u64; 512];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PagingError {
    OutOfFrames,
    NonCanonical(u64),
    Misaligned(u64),
    /// Identity request beyond what PML4[0] covers (512 GiB).
    TooLarge(u64),
    /// A 1 GiB huge page already covers this address; we never
    /// create those, so seeing one means a bug elsewhere.
    HugePageInTheWay(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdentityStats {
    pub root_phys: u64,
    pub gib_mapped: u64,
    pub tables_used: u64,
}

/// How many GiB of identity map to build: at least 4 (covers the
/// LAPIC/IOAPIC MMIO window and typical framebuffers), enough for
/// `max_addr_exclusive` (RAM end, framebuffer end), rounded up.
pub fn identity_gib_needed(max_addr_exclusive: u64) -> Result<u64, PagingError> {
    let gib = max_addr_exclusive.div_ceil(GIB).max(4);
    if gib > 512 {
        return Err(PagingError::TooLarge(max_addr_exclusive));
    }
    Ok(gib)
}

/// Build an identity map of `gib` GiB starting at physical 0 using
/// 2 MiB huge pages, present + writable + supervisor. Returns the
/// PML4 frame to load into CR3.
pub fn build_identity<S: TableStore>(
    store: &mut S,
    gib: u64,
) -> Result<IdentityStats, PagingError> {
    if gib == 0 || gib > 512 {
        return Err(PagingError::TooLarge(gib.saturating_mul(GIB)));
    }
    let mut tables = 0u64;
    let mut alloc = |store: &mut S| -> Result<u64, PagingError> {
        let f = store.alloc_table().ok_or(PagingError::OutOfFrames)?;
        if f & !ADDR_MASK != 0 {
            return Err(PagingError::Misaligned(f));
        }
        tables += 1;
        Ok(f)
    };
    let root = alloc(store)?;
    let pdpt = alloc(store)?;
    store.table_mut(root)[0] = pdpt | flags::PRESENT | flags::WRITABLE;
    for i in 0..gib {
        let pd = alloc(store)?;
        store.table_mut(pdpt)[i as usize] = pd | flags::PRESENT | flags::WRITABLE;
        let pd_table = store.table_mut(pd);
        for j in 0..512u64 {
            let phys = i * GIB + j * HUGE_PAGE_SIZE;
            pd_table[j as usize] = phys | flags::PRESENT | flags::WRITABLE | flags::HUGE;
        }
    }
    Ok(IdentityStats {
        root_phys: root,
        gib_mapped: gib,
        tables_used: tables,
    })
}

/// Map one 4 KiB page `va -> pa` with `leaf_flags` (PRESENT is added
/// if missing), allocating intermediate tables as needed. If a 2 MiB
/// huge page covers `va`, it is first split into 512 identity 4 KiB
/// pages with the huge page's flags, then the target entry is
/// replaced — this is how the APIC/IOAPIC pages become uncacheable
/// inside an otherwise cacheable identity map.
pub fn map_page_4k<S: TableStore>(
    store: &mut S,
    root_phys: u64,
    va: u64,
    pa: u64,
    leaf_flags: u64,
) -> Result<(), PagingError> {
    if !is_canonical(va) {
        return Err(PagingError::NonCanonical(va));
    }
    if !va.is_multiple_of(PAGE_SIZE) || !pa.is_multiple_of(PAGE_SIZE) {
        return Err(PagingError::Misaligned(va | pa));
    }
    // pa must fit the entry address field; bits above it would
    // silently become flag/reserved bits in the leaf.
    if pa & !ADDR_MASK != 0 {
        return Err(PagingError::Misaligned(pa));
    }
    let (i4, i3, i2, i1) = indices(va);
    let intermediate = flags::PRESENT | flags::WRITABLE | (leaf_flags & flags::USER);

    // Walk/create PDPT.
    let pdpt = ensure_table(store, root_phys, i4, intermediate)?;
    // Walk/create PD.
    let pd = ensure_table(store, pdpt, i3, intermediate)?;
    // PD entry: absent, huge (split), or existing PT.
    let pd_entry = store.table(pd)[i2];
    let pt = if !is_present(pd_entry) {
        let pt = store.alloc_table().ok_or(PagingError::OutOfFrames)?;
        if pt & !ADDR_MASK != 0 {
            return Err(PagingError::Misaligned(pt));
        }
        store.table_mut(pd)[i2] = pt | intermediate;
        pt
    } else if pd_entry & flags::HUGE != 0 {
        let pt = store.alloc_table().ok_or(PagingError::OutOfFrames)?;
        if pt & !ADDR_MASK != 0 {
            return Err(PagingError::Misaligned(pt));
        }
        let base = entry_addr(pd_entry) & !(HUGE_PAGE_SIZE - 1);
        let split_flags = pd_entry & !ADDR_MASK & !flags::HUGE;
        {
            let table = store.table_mut(pt);
            for j in 0..512u64 {
                table[j as usize] = (base + j * PAGE_SIZE) | split_flags;
            }
        }
        store.table_mut(pd)[i2] = pt | intermediate;
        pt
    } else {
        if pd_entry & intermediate != intermediate {
            store.table_mut(pd)[i2] = pd_entry | intermediate;
        }
        entry_addr(pd_entry)
    };
    store.table_mut(pt)[i1] = pa | leaf_flags | flags::PRESENT;
    Ok(())
}

fn ensure_table<S: TableStore>(
    store: &mut S,
    parent_phys: u64,
    index: usize,
    entry_flags: u64,
) -> Result<u64, PagingError> {
    let entry = store.table(parent_phys)[index];
    if is_present(entry) {
        if entry & flags::HUGE != 0 {
            return Err(PagingError::HugePageInTheWay(entry));
        }
        // Upgrade intermediate permissions: a user leaf under
        // supervisor-only intermediate entries is unreachable from
        // ring 3 (the CPU ANDs U/S across levels). Setting USER on
        // the path grants nothing by itself — every leaf below
        // still decides — so identity huge pages sharing the PDPT
        // stay supervisor-only. Without this, the first user
        // mapping in an identity-rooted table faults.
        if entry & entry_flags != entry_flags {
            store.table_mut(parent_phys)[index] = entry | entry_flags;
        }
        return Ok(entry_addr(entry));
    }
    let child = store.alloc_table().ok_or(PagingError::OutOfFrames)?;
    if child & !ADDR_MASK != 0 {
        return Err(PagingError::Misaligned(child));
    }
    store.table_mut(parent_phys)[index] = child | entry_flags;
    Ok(child)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Translation {
    pub phys: u64,
    pub flags: u64,
    pub page_size: u64,
}

/// Software page walk, for verification and debugging. Returns
/// `None` for an unmapped address (e.g. a stack guard page).
pub fn translate<S: TableStore>(store: &S, root_phys: u64, va: u64) -> Option<Translation> {
    if !is_canonical(va) {
        return None; // non-canonical aliases share indices; not a mapping
    }
    let (i4, i3, i2, i1) = indices(va);
    let e4 = store.table(root_phys)[i4];
    if !is_present(e4) {
        return None;
    }
    let e3 = store.table(entry_addr(e4))[i3];
    if !is_present(e3) {
        return None;
    }
    if e3 & flags::HUGE != 0 {
        let base = entry_addr(e3) & !(GIB - 1);
        return Some(Translation {
            phys: base + (va & (GIB - 1)),
            flags: e3 & !ADDR_MASK,
            page_size: GIB,
        });
    }
    let e2 = store.table(entry_addr(e3))[i2];
    if !is_present(e2) {
        return None;
    }
    if e2 & flags::HUGE != 0 {
        let base = entry_addr(e2) & !(HUGE_PAGE_SIZE - 1);
        return Some(Translation {
            phys: base + (va & (HUGE_PAGE_SIZE - 1)),
            flags: e2 & !ADDR_MASK,
            page_size: HUGE_PAGE_SIZE,
        });
    }
    let e1 = store.table(entry_addr(e2))[i1];
    if !is_present(e1) {
        return None;
    }
    Some(Translation {
        phys: entry_addr(e1) + (va & (PAGE_SIZE - 1)),
        flags: e1 & !ADDR_MASK,
        page_size: PAGE_SIZE,
    })
}

/// May ring 3 access `va` with this intent? Walks every level:
/// USER must be set on intermediates *and* the leaf, WRITABLE for
/// writes, NX clear for instruction fetch. This is the check the
/// syscall copy path runs before touching a user pointer — VMA
/// validation says the range *should* be there, this says the
/// tables agree.
pub fn user_accessible<S: TableStore>(
    store: &S,
    root_phys: u64,
    va: u64,
    write: bool,
    exec: bool,
) -> bool {
    if !is_canonical(va) || va >> 47 != 0 {
        return false;
    }
    let (i4, i3, i2, i1) = indices(va);
    let e4 = store.table(root_phys)[i4];
    if !is_present(e4) || e4 & flags::USER == 0 {
        return false;
    }
    let e3 = store.table(entry_addr(e4))[i3];
    if !is_present(e3) || e3 & flags::USER == 0 {
        return false;
    }
    if e3 & flags::HUGE != 0 {
        return leaf_allows(e3, write, exec);
    }
    let e2 = store.table(entry_addr(e3))[i2];
    if !is_present(e2) || e2 & flags::USER == 0 {
        return false;
    }
    if e2 & flags::HUGE != 0 {
        return leaf_allows(e2, write, exec);
    }
    let e1 = store.table(entry_addr(e2))[i1];
    is_present(e1) && e1 & flags::USER != 0 && leaf_allows(e1, write, exec)
}

fn leaf_allows(entry: u64, write: bool, exec: bool) -> bool {
    if write && entry & flags::WRITABLE == 0 {
        return false;
    }
    if exec && entry & flags::NO_EXECUTE != 0 {
        return false;
    }
    true
}

/// Clear one 4 KiB leaf (brk shrink / teardown). Returns the frame
/// that was mapped, if any. Intermediate tables are left in place
/// (reclaiming them needs reference counts — later rung).
pub fn unmap_page_4k<S: TableStore>(store: &mut S, root_phys: u64, va: u64) -> Option<u64> {
    if !is_canonical(va) {
        return None;
    }
    let (i4, i3, i2, i1) = indices(va);
    let e4 = store.table(root_phys)[i4];
    if !is_present(e4) {
        return None;
    }
    let e3 = store.table(entry_addr(e4))[i3];
    if !is_present(e3) || e3 & flags::HUGE != 0 {
        return None;
    }
    let e2 = store.table(entry_addr(e3))[i2];
    if !is_present(e2) || e2 & flags::HUGE != 0 {
        return None;
    }
    let pt = entry_addr(e2);
    let e1 = store.table(pt)[i1];
    if !is_present(e1) {
        return None;
    }
    store.table_mut(pt)[i1] = 0;
    Some(entry_addr(e1))
}

/// High-half virtual addresses for stacks. Each stack gets a slot
/// with a guard page at the bottom of the slot: the guard is simply
/// never mapped, so an overflow faults instead of corrupting
/// whatever lives below. Layout (slot = guard + stack):
/// kernel stack, double-fault IST stack, NMI IST stack.
pub const STACK_VA_BASE: u64 = 0xFFFF_8000_0000_0000;
pub const KERNEL_STACK_PAGES: u64 = 16; // 64 KiB
pub const IST_STACK_PAGES: u64 = 4; // 16 KiB each

pub const fn kernel_stack_guard_va() -> u64 {
    STACK_VA_BASE
}
pub const fn kernel_stack_base_va() -> u64 {
    STACK_VA_BASE + PAGE_SIZE
}
pub const fn kernel_stack_top_va() -> u64 {
    kernel_stack_base_va() + KERNEL_STACK_PAGES * PAGE_SIZE
}
pub const fn df_stack_guard_va() -> u64 {
    kernel_stack_top_va()
}
pub const fn df_stack_top_va() -> u64 {
    df_stack_guard_va() + PAGE_SIZE + IST_STACK_PAGES * PAGE_SIZE
}
pub const fn nmi_stack_guard_va() -> u64 {
    df_stack_top_va()
}
pub const fn nmi_stack_top_va() -> u64 {
    nmi_stack_guard_va() + PAGE_SIZE + IST_STACK_PAGES * PAGE_SIZE
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fake frame pool: phys address = index * 4096.
    struct FakeStore {
        frames: [[u64; 512]; 24],
        next: usize,
    }

    impl FakeStore {
        fn new() -> Self {
            FakeStore {
                frames: [[0; 512]; 24],
                next: 0,
            }
        }
    }

    impl TableStore for FakeStore {
        fn alloc_table(&mut self) -> Option<u64> {
            if self.next >= self.frames.len() {
                return None;
            }
            let phys = self.next as u64 * PAGE_SIZE;
            self.frames[self.next] = [0; 512];
            self.next += 1;
            Some(phys)
        }
        fn table_mut(&mut self, phys: u64) -> &mut [u64; 512] {
            &mut self.frames[(phys / PAGE_SIZE) as usize]
        }
        fn table(&self, phys: u64) -> &[u64; 512] {
            &self.frames[(phys / PAGE_SIZE) as usize]
        }
    }

    #[test]
    fn indices_and_canonical() {
        assert_eq!(indices(0), (0, 0, 0, 0));
        assert_eq!(indices(0xFFFF_8000_0000_0000), (256, 0, 0, 0));
        assert_eq!(indices(0x0000_7FFF_FFFF_F000), (255, 511, 511, 511));
        assert!(is_canonical(0xFFFF_8000_0000_0000));
        assert!(is_canonical(0x0000_7FFF_FFFF_FFFF));
        assert!(!is_canonical(0x0000_8000_0000_0000));
        assert!(!is_canonical(0xFFFF_0000_0000_0000));
    }

    #[test]
    fn identity_gib_sizing() {
        assert_eq!(identity_gib_needed(256 * 1024 * 1024), Ok(4)); // MMIO window
        assert_eq!(identity_gib_needed(4 * GIB), Ok(4));
        assert_eq!(identity_gib_needed(4 * GIB + 1), Ok(5));
        assert_eq!(identity_gib_needed(64 * GIB), Ok(64));
        assert!(identity_gib_needed(513 * GIB).is_err());
    }

    #[test]
    fn identity_map_translates() {
        let mut store = FakeStore::new();
        let stats = build_identity(&mut store, 4).unwrap();
        assert_eq!(stats.tables_used, 6); // PML4 + PDPT + 4 PDs
        for va in [
            0u64,
            0x1000,
            0x10_0000,
            0x8000_0000,
            0xFEE0_0000,
            0xFFFF_F000,
        ] {
            let t = translate(&store, stats.root_phys, va).unwrap();
            assert_eq!(t.phys, va, "va {va:#x}");
            assert_eq!(t.page_size, HUGE_PAGE_SIZE);
            assert!(t.flags & flags::WRITABLE != 0);
            assert!(t.flags & flags::USER == 0);
        }
        // Beyond the identity map: unmapped.
        assert_eq!(translate(&store, stats.root_phys, 4 * GIB), None);
    }

    #[test]
    fn map_4k_high_stack_with_guard() {
        let mut store = FakeStore::new();
        let stats = build_identity(&mut store, 4).unwrap();
        let pa = 0x20_0000u64;
        for i in 0..KERNEL_STACK_PAGES {
            map_page_4k(
                &mut store,
                stats.root_phys,
                kernel_stack_base_va() + i * PAGE_SIZE,
                pa + i * PAGE_SIZE,
                flags::PRESENT | flags::WRITABLE | flags::NO_EXECUTE,
            )
            .unwrap();
        }
        // Guard page below the stack stays unmapped.
        assert_eq!(
            translate(&store, stats.root_phys, kernel_stack_guard_va()),
            None
        );
        let t = translate(&store, stats.root_phys, kernel_stack_top_va() - 8).unwrap();
        assert_eq!(t.phys, pa + KERNEL_STACK_PAGES * PAGE_SIZE - 8);
        assert_eq!(t.page_size, PAGE_SIZE);
        assert!(t.flags & flags::NO_EXECUTE != 0);
        // Identity map still intact alongside the high mapping.
        assert_eq!(
            translate(&store, stats.root_phys, 0x1000).unwrap().phys,
            0x1000
        );
    }

    #[test]
    fn map_4k_splits_huge_page_for_mmio() {
        let mut store = FakeStore::new();
        let stats = build_identity(&mut store, 4).unwrap();
        // LAPIC page becomes uncacheable; neighbours stay identity.
        map_page_4k(
            &mut store,
            stats.root_phys,
            0xFEE0_0000,
            0xFEE0_0000,
            flags::MMIO_UC,
        )
        .unwrap();
        let t = translate(&store, stats.root_phys, 0xFEE0_0000).unwrap();
        assert_eq!(t.page_size, PAGE_SIZE);
        assert!(t.flags & flags::CACHE_DISABLE != 0);
        let neighbour = translate(&store, stats.root_phys, 0xFEE0_1000).unwrap();
        assert_eq!(neighbour.phys, 0xFEE0_1000);
        assert_eq!(neighbour.page_size, PAGE_SIZE); // split, but identity
        assert!(neighbour.flags & flags::CACHE_DISABLE == 0);
        // A different huge page is untouched.
        assert_eq!(
            translate(&store, stats.root_phys, 0xFEC0_0000)
                .unwrap()
                .page_size,
            HUGE_PAGE_SIZE
        );
    }

    #[test]
    fn map_4k_rejects_bad_addresses() {
        let mut store = FakeStore::new();
        let stats = build_identity(&mut store, 4).unwrap();
        assert!(matches!(
            map_page_4k(
                &mut store,
                stats.root_phys,
                0x0000_8000_0000_0000,
                0x1000,
                3
            ),
            Err(PagingError::NonCanonical(_))
        ));
        assert!(matches!(
            map_page_4k(&mut store, stats.root_phys, 0x1001, 0x1000, 3),
            Err(PagingError::Misaligned(_))
        ));
    }

    #[test]
    fn user_page_in_identity_root_is_ring3_reachable() {
        let mut store = FakeStore::new();
        let stats = build_identity(&mut store, 4).unwrap();
        // Text page RX user at 0x400000 (splits the identity huge
        // page), data page RW+NX user next to it.
        map_page_4k(
            &mut store,
            stats.root_phys,
            0x400000,
            0x300000,
            flags::PRESENT | flags::USER,
        )
        .unwrap();
        map_page_4k(
            &mut store,
            stats.root_phys,
            0x401000,
            0x301000,
            flags::PRESENT | flags::USER | flags::WRITABLE | flags::NO_EXECUTE,
        )
        .unwrap();
        assert!(user_accessible(
            &store,
            stats.root_phys,
            0x400078,
            false,
            true
        ));
        assert!(!user_accessible(
            &store,
            stats.root_phys,
            0x400078,
            true,
            false
        ));
        assert!(user_accessible(
            &store,
            stats.root_phys,
            0x401000,
            true,
            false
        ));
        assert!(!user_accessible(
            &store,
            stats.root_phys,
            0x401000,
            false,
            true
        ));
        // Neighbouring identity page (split, supervisor) and a far
        // identity huge page stay unreachable from ring 3, as does
        // the high kernel stack.
        assert!(!user_accessible(
            &store,
            stats.root_phys,
            0x402000,
            false,
            false
        ));
        assert!(!user_accessible(
            &store,
            stats.root_phys,
            0x800000,
            false,
            false
        ));
        assert!(!user_accessible(
            &store,
            stats.root_phys,
            kernel_stack_top_va() - 8,
            false,
            false
        ));
        // Unmap returns the frame and revokes access.
        assert_eq!(
            unmap_page_4k(&mut store, stats.root_phys, 0x401000),
            Some(0x301000)
        );
        assert!(!user_accessible(
            &store,
            stats.root_phys,
            0x401000,
            false,
            false
        ));
        assert_eq!(unmap_page_4k(&mut store, stats.root_phys, 0x401000), None);
    }
}

#[cfg(test)]
mod hostile_tests {
    use super::*;
    struct Store {
        frames: [[u64; 512]; 24],
        next: usize,
    }
    impl TableStore for Store {
        fn alloc_table(&mut self) -> Option<u64> {
            if self.next >= 24 {
                return None;
            }
            let p = self.next as u64 * PAGE_SIZE;
            self.next += 1;
            Some(p)
        }
        fn table_mut(&mut self, phys: u64) -> &mut [u64; 512] {
            &mut self.frames[(phys / PAGE_SIZE) as usize]
        }
        fn table(&self, phys: u64) -> &[u64; 512] {
            &self.frames[(phys / PAGE_SIZE) as usize]
        }
    }
    #[test]
    fn identity_huge_gib_error_does_not_overflow() {
        let mut s = Store {
            frames: [[0; 512]; 24],
            next: 0,
        };
        assert!(build_identity(&mut s, u64::MAX).is_err());
    }
    #[test]
    fn map_rejects_pa_outside_entry_addr_field() {
        let mut s = Store {
            frames: [[0; 512]; 24],
            next: 0,
        };
        let stats = build_identity(&mut s, 4).unwrap();
        assert!(map_page_4k(&mut s, stats.root_phys, 0x40_0000, 1 << 52, flags::PRESENT).is_err());
        assert!(map_page_4k(
            &mut s,
            stats.root_phys,
            0x40_0000,
            u64::MAX - 4095,
            flags::PRESENT
        )
        .is_err());
    }
    #[test]
    fn noncanonical_alias_does_not_translate_or_unmap() {
        let mut s = Store {
            frames: [[0; 512]; 24],
            next: 0,
        };
        let stats = build_identity(&mut s, 4).unwrap();
        map_page_4k(
            &mut s,
            stats.root_phys,
            0x40_0000,
            0x30_0000,
            flags::PRESENT | flags::USER,
        )
        .unwrap();
        let alias = 0x40_0000 | (1u64 << 47); // non-canonical, same indices
        assert_eq!(translate(&s, stats.root_phys, alias), None);
        assert_eq!(unmap_page_4k(&mut s, stats.root_phys, alias), None);
        assert!(translate(&s, stats.root_phys, 0x40_0000).is_some());
    }
}
