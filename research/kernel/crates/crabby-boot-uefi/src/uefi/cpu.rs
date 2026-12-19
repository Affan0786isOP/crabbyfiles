//! Own the CPU: GDT/TSS/IDT loading, interrupt stubs + dispatch,
//! control-register helpers, the hardware page-table store, and the
//! switch onto our own stack.
//!
//! Descriptor *encoding* is in `crabby_kernel_core::x86` (host
//! tested); this file is only the part that must touch hardware:
//! `lgdt`/`lidt`/`ltr`, segment reloads, CR0/CR2/CR3, MSRs, and the
//! asm interrupt entry path.
//!
//! Interrupt entry design: every vector has a stub that normalizes
//! the frame (dummy error code where the CPU pushes none, then the
//! vector number) and jumps to a common path that saves all GPRs,
//! calls `crabby_interrupt_dispatch` with a pointer to the frame,
//! restores, and `iretq`s. Gates are interrupt gates (IF cleared on
//! entry): no nested interrupts yet, deliberately — there is no
//! scheduler or lock ordering to reason about reentrancy with.
//! Handlers therefore must be short and must not block; timer and
//! keyboard handlers only count/enqueue, the main loop does the
//! printing. Exceptions print and halt (except the two deliberate
//! self-tests: `int3` and a guard-page fault we recover from).

use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use crabby_kernel_core::memmap::FrameAllocator;
use crabby_kernel_core::paging::TableStore;
use crabby_kernel_core::x86::{
    decode_page_fault_error, exception_name, gdt_fixed_entries, gdt_tss_descriptor,
    DescriptorTablePointer, IdtGate, Tss, IST_DOUBLE_FAULT, IST_NMI, SEL_KERNEL_CODE,
    SEL_KERNEL_DATA, SEL_TSS, VEC_APIC_ERROR, VEC_KEYBOARD, VEC_SPURIOUS, VEC_SYSCALL, VEC_TIMER,
};

use super::Serial;

// ---- interrupt statistics (written in IRQ context, read in main) ----

pub static TIMER_TICKS: AtomicU64 = AtomicU64::new(0);
pub static KEYBOARD_IRQS: AtomicU64 = AtomicU64::new(0);
pub static SPURIOUS_IRQS: AtomicU64 = AtomicU64::new(0);
pub static APIC_ERROR_IRQS: AtomicU64 = AtomicU64::new(0);
pub static UNEXPECTED_IRQS: AtomicU64 = AtomicU64::new(0);
pub static BREAKPOINTS: AtomicU64 = AtomicU64::new(0);
pub static NMI_COUNT: AtomicU64 = AtomicU64::new(0);
pub static GUARD_FAULTS: AtomicU64 = AtomicU64::new(0);
pub static GUARD_FAULT_CR2: AtomicU64 = AtomicU64::new(0);
/// Armed only for the deliberate guard-page self-test.
pub static EXPECT_GUARD_FAULT: AtomicBool = AtomicBool::new(false);

pub fn ticks() -> u64 {
    TIMER_TICKS.load(Ordering::Relaxed)
}

// ---- descriptor tables (BSS; identity-mapped, so phys == virt) ----

static mut GDT: [u64; 7] = [0; 7];
static mut IDT: [IdtGate; 256] = [IdtGate::missing(); 256];
static mut TSS: Tss = Tss::new();

/// Build and load our GDT + TSS, reloading CS/DS/ES/SS and
/// clearing FS/GS (null selectors, zero bases): firmware
/// selectors index past our GDT limit and firmware GS state is
/// not ours to inherit into ring 3.
///
/// # Safety
/// Stack tops must be mapped, writable stack memory. Interrupts
/// must be off (the IDT is not loaded yet).
pub unsafe fn load_gdt_tss(kernel_stack_top: u64, df_stack_top: u64, nmi_stack_top: u64) {
    let tss = &mut *core::ptr::addr_of_mut!(TSS);
    tss.set_rsp0(kernel_stack_top);
    tss.set_ist(IST_DOUBLE_FAULT, df_stack_top);
    tss.set_ist(IST_NMI, nmi_stack_top);

    let gdt = &mut *core::ptr::addr_of_mut!(GDT);
    gdt[..5].copy_from_slice(&gdt_fixed_entries());
    let tss_desc = gdt_tss_descriptor(
        core::ptr::addr_of!(TSS) as u64,
        (core::mem::size_of::<Tss>() - 1) as u32,
    );
    gdt[5] = tss_desc[0];
    gdt[6] = tss_desc[1];

    let ptr = DescriptorTablePointer::new(
        core::ptr::addr_of!(GDT) as u64,
        core::mem::size_of_val(&*core::ptr::addr_of!(GDT)),
    );
    core::arch::asm!(
        "lgdt [{ptr}]",
        // Reload CS via far return: push selector, push return RIP.
        "push {code}",
        "lea rax, [rip + 2f]",
        "push rax",
        "retfq",
        "2:",
        "mov ax, {data}",
        "mov ds, ax",
        "mov es, ax",
        "mov ss, ax",
        "mov ax, {tss}",
        "ltr ax",
        "xor eax, eax",
        "mov fs, ax",
        "mov gs, ax",
        ptr = in(reg) &ptr,
        code = const SEL_KERNEL_CODE as u64,
        data = const SEL_KERNEL_DATA,
        tss = const SEL_TSS,
        out("rax") _,
    );
    wrmsr(0xC000_0100, 0); // IA32_FS_BASE
    wrmsr(0xC000_0101, 0); // IA32_GS_BASE
    wrmsr(0xC000_0102, 0); // IA32_KERNEL_GS_BASE
}

/// Fill and load the IDT: exception stubs 0..=31 (double fault and
/// NMI on IST stacks), timer/keyboard/APIC-error/spurious vectors,
/// and a reporting stub for every other vector so a stray interrupt
/// names itself instead of triple-faulting through a missing gate.
///
/// # Safety
/// Interrupts must be off until the caller is ready for them.
pub unsafe fn load_idt() {
    let table = isr_table();
    let idt = &mut *core::ptr::addr_of_mut!(IDT);
    for (vector, gate) in idt.iter_mut().enumerate() {
        let ist = match vector as u8 {
            8 => IST_DOUBLE_FAULT,
            2 => IST_NMI,
            _ => 0,
        };
        *gate = if vector as u8 == VEC_SYSCALL {
            // The one DPL-3 gate: ring 3 may invoke int 0x80 only.
            IdtGate::interrupt_user(table[vector], SEL_KERNEL_CODE, ist)
        } else {
            IdtGate::interrupt(table[vector], SEL_KERNEL_CODE, ist)
        };
    }
    let ptr = DescriptorTablePointer::new(
        core::ptr::addr_of!(IDT) as u64,
        core::mem::size_of_val(&*core::ptr::addr_of!(IDT)),
    );
    core::arch::asm!("lidt [{ptr}]", ptr = in(reg) &ptr, options(nostack));
}

pub fn gdt_base_limit() -> (u64, u16) {
    unsafe {
        let mut buf = DescriptorTablePointer { limit: 0, base: 0 };
        core::arch::asm!("sgdt [{p}]", p = in(reg) &mut buf, options(nostack));
        let (base, limit) = (buf.base, buf.limit);
        (base, limit)
    }
}

pub fn idt_base_limit() -> (u64, u16) {
    unsafe {
        let mut buf = DescriptorTablePointer { limit: 0, base: 0 };
        core::arch::asm!("sidt [{p}]", p = in(reg) &mut buf, options(nostack));
        let (base, limit) = (buf.base, buf.limit);
        (base, limit)
    }
}

pub fn selectors() -> (u16, u16, u16) {
    let (cs, ss, tr): (u16, u16, u16);
    unsafe {
        core::arch::asm!(
            "mov {cs:x}, cs",
            "mov {ss:x}, ss",
            "str {tr:x}",
            cs = out(reg) cs,
            ss = out(reg) ss,
            tr = out(reg) tr,
            options(nomem, nostack),
        );
    }
    (cs, ss, tr)
}

/// Debug readback: TSS RSP0 and the syscall IDT gate, for the
/// userspace bring-up log (ring transitions trust these blindly).
pub fn tss_rsp0_and_syscall_gate() -> (u64, u16, u8, u8) {
    unsafe {
        let rsp0 = (*core::ptr::addr_of!(TSS)).rsp0();
        let gate = (*core::ptr::addr_of!(IDT))[VEC_SYSCALL as usize];
        (rsp0, gate.selector, gate.type_attr, gate.ist)
    }
}

pub fn current_rsp() -> u64 {
    let rsp: u64;
    unsafe {
        core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack));
    }
    rsp
}

// ---- control registers / MSRs / CPUID ----

pub unsafe fn write_cr3(phys: u64) {
    core::arch::asm!("mov cr3, {}", in(reg) phys, options(nostack));
}

pub fn read_cr3() -> u64 {
    let v: u64;
    unsafe { core::arch::asm!("mov {}, cr3", out(reg) v, options(nomem, nostack)) };
    v
}

pub fn read_cr2() -> u64 {
    let v: u64;
    unsafe { core::arch::asm!("mov {}, cr2", out(reg) v, options(nomem, nostack)) };
    v
}

/// Set CR0.WP so ring 0 respects read-only pages (future W^X ground
/// work; our current identity map is RW, so this changes nothing
/// today and that is stated in the README rather than implied).
pub unsafe fn enable_cr0_write_protect() {
    let mut cr0: u64;
    core::arch::asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
    cr0 |= 1 << 16;
    core::arch::asm!("mov cr0, {}", in(reg) cr0, options(nostack));
}

pub fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    unsafe {
        core::arch::asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack),
        );
    }
    ((hi as u64) << 32) | lo as u64
}

pub unsafe fn wrmsr(msr: u32, value: u64) {
    core::arch::asm!(
        "wrmsr",
        in("ecx") msr,
        in("eax") value as u32,
        in("edx") (value >> 32) as u32,
        options(nomem, nostack),
    );
}

/// Set EFER.NXE (CPUID-gated) and clear EFER.SCE, and sanitize
/// every inherited syscall-entry MSR: firmware STAR/LSTAR or
/// SYSENTER state would let ring 3 enter firmware code in
/// ring 0, bypassing the int 0x80 boundary entirely. Also
/// program the default PAT that MMIO_UC assumes. Returns
/// whether NX is available/enabled.
pub unsafe fn enable_nxe() -> bool {
    const EFER: u32 = 0xC000_0080;
    let (max_ext, _, _, _) = cpuid(0x8000_0000, 0);
    let nx = max_ext >= 0x8000_0001 && cpuid(0x8000_0001, 0).3 & (1 << 29) != 0;
    let mut efer = rdmsr(EFER);
    efer &= !(1 << 0); // SCE off: no syscall/sysret entry
    if nx {
        efer |= 1 << 11; // NXE
    } else {
        efer &= !(1 << 11);
    }
    wrmsr(EFER, efer);
    wrmsr(0xC000_0081, 0); // STAR
    wrmsr(0xC000_0082, 0); // LSTAR
    wrmsr(0xC000_0083, 0); // CSTAR
    wrmsr(0xC000_0084, 0); // SFMASK
    wrmsr(0x174, 0); // IA32_SYSENTER_CS (0 disables sysenter)
    wrmsr(0x175, 0); // IA32_SYSENTER_ESP
    wrmsr(0x176, 0); // IA32_SYSENTER_EIP
    wrmsr(0x277, 0x0007_0406_0007_0406); // IA32_PAT default
    nx
}

/// Enable CR4.SMEP/SMAP when CPUID advertises them (leaf 7 EBX
/// bits 7/20): ring 0 may not execute user pages, and may touch
/// user data only inside stac/clac windows. Returns what was
/// enabled; absent features degrade to the pre-userspace posture
/// and the caller logs it rather than assuming.
pub fn enable_smep_smap() -> (bool, bool) {
    let (max_leaf, _, _, _) = cpuid(0, 0);
    if max_leaf < 7 {
        return (false, false);
    }
    let (_, ebx, _, _) = cpuid(7, 0);
    let smep = ebx & (1 << 7) != 0;
    let smap = ebx & (1 << 20) != 0;
    if smep || smap {
        unsafe {
            let mut cr4: u64;
            core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
            if smep {
                cr4 |= 1 << 20;
            }
            if smap {
                cr4 |= 1 << 21;
            }
            core::arch::asm!("mov cr4, {}", in(reg) cr4, options(nostack));
        }
    }
    (smep, smap)
}

pub fn cpuid(leaf: u32, subleaf: u32) -> (u32, u32, u32, u32) {
    let (eax, ebx, ecx, edx): (u32, u32, u32, u32);
    unsafe {
        core::arch::asm!(
            "push rbx",
            "cpuid",
            "mov {ebx:e}, ebx",
            "pop rbx",
            inout("eax") leaf => eax,
            inout("ecx") subleaf => ecx,
            out("edx") edx,
            ebx = out(reg) ebx,
            options(nomem),
        );
    }
    (eax, ebx, ecx, edx)
}

pub fn rdtsc() -> u64 {
    let (lo, hi): (u32, u32);
    unsafe {
        core::arch::asm!(
            "rdtsc",
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack),
        );
    }
    ((hi as u64) << 32) | lo as u64
}

pub fn cli() {
    unsafe { core::arch::asm!("cli", options(nomem, nostack)) };
}

pub fn sti() {
    unsafe { core::arch::asm!("sti", options(nomem, nostack)) };
}

pub fn hlt() {
    unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
}

pub fn pause() {
    core::hint::spin_loop();
}

// ---- hardware page-table store ----

/// [`TableStore`] over the bump frame allocator. Table frames are
/// viewed through the identity map (firmware's before the CR3
/// switch, ours after — both identity, which is exactly why the
/// switch is safe mid-boot).
pub struct HwTableStore<'a, 'r> {
    pub frames: &'a mut FrameAllocator<'r>,
}

impl TableStore for HwTableStore<'_, '_> {
    fn alloc_table(&mut self) -> Option<u64> {
        let phys = self.frames.allocate_frame()?;
        unsafe {
            core::ptr::write_bytes(phys as *mut u64, 0, 512);
        }
        Some(phys)
    }

    fn table_mut(&mut self, phys: u64) -> &mut [u64; 512] {
        unsafe { &mut *(phys as *mut [u64; 512]) }
    }

    fn table(&self, phys: u64) -> &[u64; 512] {
        unsafe { &*(phys as *const [u64; 512]) }
    }
}

/// Allocate `pages` physically contiguous frames (the bump allocator
/// hands out consecutive frames within a region; verify rather than
/// assume, because a region boundary would silently break the
/// stack mapping math).
pub fn alloc_contiguous(frames: &mut FrameAllocator, pages: u64) -> Option<u64> {
    if pages == 0 {
        return None;
    }
    let base = frames.allocate_frame()?;
    for i in 1..pages {
        let want = base.checked_add(i.checked_mul(4096)?)?;
        if frames.allocate_frame()? != want {
            return None;
        }
    }
    Some(base)
}

// ---- stack switch ----

/// Switch RSP to `stack_top` (16-byte aligned, mapped RW+NX with a
/// guard page below) and call `entry`, which must not return. The
/// old firmware stack is abandoned, not saved: nothing on it is
/// needed after this point by design (stage-2 state is in a static).
///
/// # Safety
/// `stack_top` must be the top of a mapped stack; `entry` must be a
/// valid function that never returns.
pub unsafe fn switch_stack_and_call(stack_top: u64, entry: extern "C" fn() -> !) -> ! {
    core::arch::asm!(
        "mov rsp, {top}",
        "xor rbp, rbp",
        // MS x64 ABI: 32-byte shadow space, rsp 16-aligned before
        // the call so the callee sees rsp % 16 == 8 at entry.
        "sub rsp, 32",
        "call {entry}",
        "2: hlt",
        "jmp 2b",
        top = in(reg) stack_top,
        entry = in(reg) entry as *const () as u64,
        options(noreturn),
    );
}

// ---- interrupt frame + dispatch ----

/// Layout must match the common stub exactly: GPRs pushed
/// rax..r15 (so r15 is lowest), then vector, error code, and the
/// CPU-pushed iret frame.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct InterruptFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error_code: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

#[no_mangle]
pub extern "C" fn crabby_interrupt_dispatch(frame: *mut InterruptFrame) {
    let frame = unsafe { &mut *frame };
    let vector = frame.vector as u8;
    match vector {
        VEC_TIMER => {
            TIMER_TICKS.fetch_add(1, Ordering::Relaxed);
            super::apic_hw::eoi();
            // Preemption point: may rewrite the frame to another
            // ring-3 process (or leave userspace on watchdog).
            super::user_hw::on_timer_tick(frame);
        }
        VEC_SYSCALL => {
            super::user_hw::handle_syscall(frame);
        }
        VEC_KEYBOARD => {
            KEYBOARD_IRQS.fetch_add(1, Ordering::Relaxed);
            super::ps2_hw::handle_irq();
            super::apic_hw::eoi();
        }
        VEC_SPURIOUS => {
            // Spurious interrupts must NOT be EOI'd.
            SPURIOUS_IRQS.fetch_add(1, Ordering::Relaxed);
        }
        VEC_APIC_ERROR => {
            APIC_ERROR_IRQS.fetch_add(1, Ordering::Relaxed);
            super::apic_hw::clear_esr();
            super::apic_hw::eoi();
        }
        3 => {
            BREAKPOINTS.fetch_add(1, Ordering::Relaxed);
        }
        2 => {
            NMI_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        14 => {
            let cr2 = read_cr2();
            if EXPECT_GUARD_FAULT.load(Ordering::Relaxed)
                && (crabby_kernel_core::paging::kernel_stack_guard_va()
                    ..crabby_kernel_core::paging::kernel_stack_base_va())
                    .contains(&cr2)
            {
                // Deliberate self-test: the faulting instruction is
                // the 2-byte `mov al, [rcx]` in the test; skip it.
                EXPECT_GUARD_FAULT.store(false, Ordering::Relaxed);
                GUARD_FAULT_CR2.store(cr2, Ordering::Relaxed);
                GUARD_FAULTS.fetch_add(1, Ordering::Relaxed);
                frame.rip += 2;
                return;
            }
            if frame.cs & 0b11 == 3 && super::user_hw::is_active() {
                super::user_hw::handle_user_fault(frame, Some(cr2));
                return;
            }
            fatal_exception(frame, Some(cr2));
        }
        0..=31 => {
            if frame.cs & 0b11 == 3 && super::user_hw::is_active() {
                super::user_hw::handle_user_fault(frame, None);
            } else {
                fatal_exception(frame, None)
            }
        }
        _ => {
            UNEXPECTED_IRQS.fetch_add(1, Ordering::Relaxed);
            super::apic_hw::eoi();
        }
    }
}

fn fatal_exception(frame: &InterruptFrame, cr2: Option<u64>) -> ! {
    cli();
    let mut serial = Serial;
    let vector = frame.vector as u8;
    let _ = writeln!(
        serial,
        "CRABBY-KERNEL-EXCEPTION vector={} ({}) error={:#x} rip={:#x} cs={:#x} rflags={:#x} rsp={:#x}",
        vector,
        exception_name(vector),
        frame.error_code,
        frame.rip,
        frame.cs,
        frame.rflags,
        frame.rsp
    );
    if let Some(cr2) = cr2 {
        let e = decode_page_fault_error(frame.error_code);
        let _ = writeln!(
            serial,
            "  page fault cr2={:#x} present={} write={} user={} reserved={} fetch={}",
            cr2, e.present, e.write, e.user, e.reserved_write, e.instruction_fetch
        );
    }
    super::halt_forever();
}

// ---- ISR stubs ----
// One stub per vector (assembler macros; error-code vectors per
// crabby_kernel_core::x86::exception_has_error_code), all jumping
// to the common save/call/restore/iretq path.

core::arch::global_asm!(
    r#"
.macro ISR_NOERR n
.global crabby_isr_\n
crabby_isr_\n:
    push 0
    push \n
    jmp crabby_isr_common
.endm
.macro ISR_ERR n
.global crabby_isr_\n
crabby_isr_\n:
    push \n
    jmp crabby_isr_common
.endm
ISR_NOERR 0
ISR_NOERR 1
ISR_NOERR 2
ISR_NOERR 3
ISR_NOERR 4
ISR_NOERR 5
ISR_NOERR 6
ISR_NOERR 7
ISR_ERR 8
ISR_NOERR 9
ISR_ERR 10
ISR_ERR 11
ISR_ERR 12
ISR_ERR 13
ISR_ERR 14
ISR_NOERR 15
ISR_NOERR 16
ISR_ERR 17
ISR_NOERR 18
ISR_NOERR 19
ISR_NOERR 20
ISR_ERR 21
ISR_NOERR 22
ISR_NOERR 23
ISR_NOERR 24
ISR_NOERR 25
ISR_NOERR 26
ISR_NOERR 27
ISR_NOERR 28
ISR_ERR 29
ISR_ERR 30
ISR_NOERR 31
ISR_NOERR 32
ISR_NOERR 33
ISR_NOERR 34
ISR_NOERR 35
ISR_NOERR 36
ISR_NOERR 37
ISR_NOERR 38
ISR_NOERR 39
ISR_NOERR 40
ISR_NOERR 41
ISR_NOERR 42
ISR_NOERR 43
ISR_NOERR 44
ISR_NOERR 45
ISR_NOERR 46
ISR_NOERR 47
ISR_NOERR 48
ISR_NOERR 49
ISR_NOERR 50
ISR_NOERR 51
ISR_NOERR 52
ISR_NOERR 53
ISR_NOERR 54
ISR_NOERR 55
ISR_NOERR 56
ISR_NOERR 57
ISR_NOERR 58
ISR_NOERR 59
ISR_NOERR 60
ISR_NOERR 61
ISR_NOERR 62
ISR_NOERR 63
ISR_NOERR 64
ISR_NOERR 65
ISR_NOERR 66
ISR_NOERR 67
ISR_NOERR 68
ISR_NOERR 69
ISR_NOERR 70
ISR_NOERR 71
ISR_NOERR 72
ISR_NOERR 73
ISR_NOERR 74
ISR_NOERR 75
ISR_NOERR 76
ISR_NOERR 77
ISR_NOERR 78
ISR_NOERR 79
ISR_NOERR 80
ISR_NOERR 81
ISR_NOERR 82
ISR_NOERR 83
ISR_NOERR 84
ISR_NOERR 85
ISR_NOERR 86
ISR_NOERR 87
ISR_NOERR 88
ISR_NOERR 89
ISR_NOERR 90
ISR_NOERR 91
ISR_NOERR 92
ISR_NOERR 93
ISR_NOERR 94
ISR_NOERR 95
ISR_NOERR 96
ISR_NOERR 97
ISR_NOERR 98
ISR_NOERR 99
ISR_NOERR 100
ISR_NOERR 101
ISR_NOERR 102
ISR_NOERR 103
ISR_NOERR 104
ISR_NOERR 105
ISR_NOERR 106
ISR_NOERR 107
ISR_NOERR 108
ISR_NOERR 109
ISR_NOERR 110
ISR_NOERR 111
ISR_NOERR 112
ISR_NOERR 113
ISR_NOERR 114
ISR_NOERR 115
ISR_NOERR 116
ISR_NOERR 117
ISR_NOERR 118
ISR_NOERR 119
ISR_NOERR 120
ISR_NOERR 121
ISR_NOERR 122
ISR_NOERR 123
ISR_NOERR 124
ISR_NOERR 125
ISR_NOERR 126
ISR_NOERR 127
ISR_NOERR 128
ISR_NOERR 129
ISR_NOERR 130
ISR_NOERR 131
ISR_NOERR 132
ISR_NOERR 133
ISR_NOERR 134
ISR_NOERR 135
ISR_NOERR 136
ISR_NOERR 137
ISR_NOERR 138
ISR_NOERR 139
ISR_NOERR 140
ISR_NOERR 141
ISR_NOERR 142
ISR_NOERR 143
ISR_NOERR 144
ISR_NOERR 145
ISR_NOERR 146
ISR_NOERR 147
ISR_NOERR 148
ISR_NOERR 149
ISR_NOERR 150
ISR_NOERR 151
ISR_NOERR 152
ISR_NOERR 153
ISR_NOERR 154
ISR_NOERR 155
ISR_NOERR 156
ISR_NOERR 157
ISR_NOERR 158
ISR_NOERR 159
ISR_NOERR 160
ISR_NOERR 161
ISR_NOERR 162
ISR_NOERR 163
ISR_NOERR 164
ISR_NOERR 165
ISR_NOERR 166
ISR_NOERR 167
ISR_NOERR 168
ISR_NOERR 169
ISR_NOERR 170
ISR_NOERR 171
ISR_NOERR 172
ISR_NOERR 173
ISR_NOERR 174
ISR_NOERR 175
ISR_NOERR 176
ISR_NOERR 177
ISR_NOERR 178
ISR_NOERR 179
ISR_NOERR 180
ISR_NOERR 181
ISR_NOERR 182
ISR_NOERR 183
ISR_NOERR 184
ISR_NOERR 185
ISR_NOERR 186
ISR_NOERR 187
ISR_NOERR 188
ISR_NOERR 189
ISR_NOERR 190
ISR_NOERR 191
ISR_NOERR 192
ISR_NOERR 193
ISR_NOERR 194
ISR_NOERR 195
ISR_NOERR 196
ISR_NOERR 197
ISR_NOERR 198
ISR_NOERR 199
ISR_NOERR 200
ISR_NOERR 201
ISR_NOERR 202
ISR_NOERR 203
ISR_NOERR 204
ISR_NOERR 205
ISR_NOERR 206
ISR_NOERR 207
ISR_NOERR 208
ISR_NOERR 209
ISR_NOERR 210
ISR_NOERR 211
ISR_NOERR 212
ISR_NOERR 213
ISR_NOERR 214
ISR_NOERR 215
ISR_NOERR 216
ISR_NOERR 217
ISR_NOERR 218
ISR_NOERR 219
ISR_NOERR 220
ISR_NOERR 221
ISR_NOERR 222
ISR_NOERR 223
ISR_NOERR 224
ISR_NOERR 225
ISR_NOERR 226
ISR_NOERR 227
ISR_NOERR 228
ISR_NOERR 229
ISR_NOERR 230
ISR_NOERR 231
ISR_NOERR 232
ISR_NOERR 233
ISR_NOERR 234
ISR_NOERR 235
ISR_NOERR 236
ISR_NOERR 237
ISR_NOERR 238
ISR_NOERR 239
ISR_NOERR 240
ISR_NOERR 241
ISR_NOERR 242
ISR_NOERR 243
ISR_NOERR 244
ISR_NOERR 245
ISR_NOERR 246
ISR_NOERR 247
ISR_NOERR 248
ISR_NOERR 249
ISR_NOERR 250
ISR_NOERR 251
ISR_NOERR 252
ISR_NOERR 253
ISR_NOERR 254
ISR_NOERR 255

.global crabby_isr_common
crabby_isr_common:
    cld
    push rax
    push rcx
    push rdx
    push rbx
    push rbp
    push rsi
    push rdi
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    mov rbp, rsp
    and rsp, -16
    sub rsp, 32
    mov rcx, rbp
    call crabby_interrupt_dispatch
    mov rsp, rbp
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdi
    pop rsi
    pop rbp
    pop rbx
    pop rdx
    pop rcx
    pop rax
    add rsp, 16
    iretq

"#
);

extern "C" {
    fn crabby_isr_0();
    fn crabby_isr_1();
    fn crabby_isr_2();
    fn crabby_isr_3();
    fn crabby_isr_4();
    fn crabby_isr_5();
    fn crabby_isr_6();
    fn crabby_isr_7();
    fn crabby_isr_8();
    fn crabby_isr_9();
    fn crabby_isr_10();
    fn crabby_isr_11();
    fn crabby_isr_12();
    fn crabby_isr_13();
    fn crabby_isr_14();
    fn crabby_isr_15();
    fn crabby_isr_16();
    fn crabby_isr_17();
    fn crabby_isr_18();
    fn crabby_isr_19();
    fn crabby_isr_20();
    fn crabby_isr_21();
    fn crabby_isr_22();
    fn crabby_isr_23();
    fn crabby_isr_24();
    fn crabby_isr_25();
    fn crabby_isr_26();
    fn crabby_isr_27();
    fn crabby_isr_28();
    fn crabby_isr_29();
    fn crabby_isr_30();
    fn crabby_isr_31();
    fn crabby_isr_32();
    fn crabby_isr_33();
    fn crabby_isr_34();
    fn crabby_isr_35();
    fn crabby_isr_36();
    fn crabby_isr_37();
    fn crabby_isr_38();
    fn crabby_isr_39();
    fn crabby_isr_40();
    fn crabby_isr_41();
    fn crabby_isr_42();
    fn crabby_isr_43();
    fn crabby_isr_44();
    fn crabby_isr_45();
    fn crabby_isr_46();
    fn crabby_isr_47();
    fn crabby_isr_48();
    fn crabby_isr_49();
    fn crabby_isr_50();
    fn crabby_isr_51();
    fn crabby_isr_52();
    fn crabby_isr_53();
    fn crabby_isr_54();
    fn crabby_isr_55();
    fn crabby_isr_56();
    fn crabby_isr_57();
    fn crabby_isr_58();
    fn crabby_isr_59();
    fn crabby_isr_60();
    fn crabby_isr_61();
    fn crabby_isr_62();
    fn crabby_isr_63();
    fn crabby_isr_64();
    fn crabby_isr_65();
    fn crabby_isr_66();
    fn crabby_isr_67();
    fn crabby_isr_68();
    fn crabby_isr_69();
    fn crabby_isr_70();
    fn crabby_isr_71();
    fn crabby_isr_72();
    fn crabby_isr_73();
    fn crabby_isr_74();
    fn crabby_isr_75();
    fn crabby_isr_76();
    fn crabby_isr_77();
    fn crabby_isr_78();
    fn crabby_isr_79();
    fn crabby_isr_80();
    fn crabby_isr_81();
    fn crabby_isr_82();
    fn crabby_isr_83();
    fn crabby_isr_84();
    fn crabby_isr_85();
    fn crabby_isr_86();
    fn crabby_isr_87();
    fn crabby_isr_88();
    fn crabby_isr_89();
    fn crabby_isr_90();
    fn crabby_isr_91();
    fn crabby_isr_92();
    fn crabby_isr_93();
    fn crabby_isr_94();
    fn crabby_isr_95();
    fn crabby_isr_96();
    fn crabby_isr_97();
    fn crabby_isr_98();
    fn crabby_isr_99();
    fn crabby_isr_100();
    fn crabby_isr_101();
    fn crabby_isr_102();
    fn crabby_isr_103();
    fn crabby_isr_104();
    fn crabby_isr_105();
    fn crabby_isr_106();
    fn crabby_isr_107();
    fn crabby_isr_108();
    fn crabby_isr_109();
    fn crabby_isr_110();
    fn crabby_isr_111();
    fn crabby_isr_112();
    fn crabby_isr_113();
    fn crabby_isr_114();
    fn crabby_isr_115();
    fn crabby_isr_116();
    fn crabby_isr_117();
    fn crabby_isr_118();
    fn crabby_isr_119();
    fn crabby_isr_120();
    fn crabby_isr_121();
    fn crabby_isr_122();
    fn crabby_isr_123();
    fn crabby_isr_124();
    fn crabby_isr_125();
    fn crabby_isr_126();
    fn crabby_isr_127();
    fn crabby_isr_128();
    fn crabby_isr_129();
    fn crabby_isr_130();
    fn crabby_isr_131();
    fn crabby_isr_132();
    fn crabby_isr_133();
    fn crabby_isr_134();
    fn crabby_isr_135();
    fn crabby_isr_136();
    fn crabby_isr_137();
    fn crabby_isr_138();
    fn crabby_isr_139();
    fn crabby_isr_140();
    fn crabby_isr_141();
    fn crabby_isr_142();
    fn crabby_isr_143();
    fn crabby_isr_144();
    fn crabby_isr_145();
    fn crabby_isr_146();
    fn crabby_isr_147();
    fn crabby_isr_148();
    fn crabby_isr_149();
    fn crabby_isr_150();
    fn crabby_isr_151();
    fn crabby_isr_152();
    fn crabby_isr_153();
    fn crabby_isr_154();
    fn crabby_isr_155();
    fn crabby_isr_156();
    fn crabby_isr_157();
    fn crabby_isr_158();
    fn crabby_isr_159();
    fn crabby_isr_160();
    fn crabby_isr_161();
    fn crabby_isr_162();
    fn crabby_isr_163();
    fn crabby_isr_164();
    fn crabby_isr_165();
    fn crabby_isr_166();
    fn crabby_isr_167();
    fn crabby_isr_168();
    fn crabby_isr_169();
    fn crabby_isr_170();
    fn crabby_isr_171();
    fn crabby_isr_172();
    fn crabby_isr_173();
    fn crabby_isr_174();
    fn crabby_isr_175();
    fn crabby_isr_176();
    fn crabby_isr_177();
    fn crabby_isr_178();
    fn crabby_isr_179();
    fn crabby_isr_180();
    fn crabby_isr_181();
    fn crabby_isr_182();
    fn crabby_isr_183();
    fn crabby_isr_184();
    fn crabby_isr_185();
    fn crabby_isr_186();
    fn crabby_isr_187();
    fn crabby_isr_188();
    fn crabby_isr_189();
    fn crabby_isr_190();
    fn crabby_isr_191();
    fn crabby_isr_192();
    fn crabby_isr_193();
    fn crabby_isr_194();
    fn crabby_isr_195();
    fn crabby_isr_196();
    fn crabby_isr_197();
    fn crabby_isr_198();
    fn crabby_isr_199();
    fn crabby_isr_200();
    fn crabby_isr_201();
    fn crabby_isr_202();
    fn crabby_isr_203();
    fn crabby_isr_204();
    fn crabby_isr_205();
    fn crabby_isr_206();
    fn crabby_isr_207();
    fn crabby_isr_208();
    fn crabby_isr_209();
    fn crabby_isr_210();
    fn crabby_isr_211();
    fn crabby_isr_212();
    fn crabby_isr_213();
    fn crabby_isr_214();
    fn crabby_isr_215();
    fn crabby_isr_216();
    fn crabby_isr_217();
    fn crabby_isr_218();
    fn crabby_isr_219();
    fn crabby_isr_220();
    fn crabby_isr_221();
    fn crabby_isr_222();
    fn crabby_isr_223();
    fn crabby_isr_224();
    fn crabby_isr_225();
    fn crabby_isr_226();
    fn crabby_isr_227();
    fn crabby_isr_228();
    fn crabby_isr_229();
    fn crabby_isr_230();
    fn crabby_isr_231();
    fn crabby_isr_232();
    fn crabby_isr_233();
    fn crabby_isr_234();
    fn crabby_isr_235();
    fn crabby_isr_236();
    fn crabby_isr_237();
    fn crabby_isr_238();
    fn crabby_isr_239();
    fn crabby_isr_240();
    fn crabby_isr_241();
    fn crabby_isr_242();
    fn crabby_isr_243();
    fn crabby_isr_244();
    fn crabby_isr_245();
    fn crabby_isr_246();
    fn crabby_isr_247();
    fn crabby_isr_248();
    fn crabby_isr_249();
    fn crabby_isr_250();
    fn crabby_isr_251();
    fn crabby_isr_252();
    fn crabby_isr_253();
    fn crabby_isr_254();
    fn crabby_isr_255();
}

fn isr_table() -> [u64; 256] {
    [
        crabby_isr_0 as *const () as u64,
        crabby_isr_1 as *const () as u64,
        crabby_isr_2 as *const () as u64,
        crabby_isr_3 as *const () as u64,
        crabby_isr_4 as *const () as u64,
        crabby_isr_5 as *const () as u64,
        crabby_isr_6 as *const () as u64,
        crabby_isr_7 as *const () as u64,
        crabby_isr_8 as *const () as u64,
        crabby_isr_9 as *const () as u64,
        crabby_isr_10 as *const () as u64,
        crabby_isr_11 as *const () as u64,
        crabby_isr_12 as *const () as u64,
        crabby_isr_13 as *const () as u64,
        crabby_isr_14 as *const () as u64,
        crabby_isr_15 as *const () as u64,
        crabby_isr_16 as *const () as u64,
        crabby_isr_17 as *const () as u64,
        crabby_isr_18 as *const () as u64,
        crabby_isr_19 as *const () as u64,
        crabby_isr_20 as *const () as u64,
        crabby_isr_21 as *const () as u64,
        crabby_isr_22 as *const () as u64,
        crabby_isr_23 as *const () as u64,
        crabby_isr_24 as *const () as u64,
        crabby_isr_25 as *const () as u64,
        crabby_isr_26 as *const () as u64,
        crabby_isr_27 as *const () as u64,
        crabby_isr_28 as *const () as u64,
        crabby_isr_29 as *const () as u64,
        crabby_isr_30 as *const () as u64,
        crabby_isr_31 as *const () as u64,
        crabby_isr_32 as *const () as u64,
        crabby_isr_33 as *const () as u64,
        crabby_isr_34 as *const () as u64,
        crabby_isr_35 as *const () as u64,
        crabby_isr_36 as *const () as u64,
        crabby_isr_37 as *const () as u64,
        crabby_isr_38 as *const () as u64,
        crabby_isr_39 as *const () as u64,
        crabby_isr_40 as *const () as u64,
        crabby_isr_41 as *const () as u64,
        crabby_isr_42 as *const () as u64,
        crabby_isr_43 as *const () as u64,
        crabby_isr_44 as *const () as u64,
        crabby_isr_45 as *const () as u64,
        crabby_isr_46 as *const () as u64,
        crabby_isr_47 as *const () as u64,
        crabby_isr_48 as *const () as u64,
        crabby_isr_49 as *const () as u64,
        crabby_isr_50 as *const () as u64,
        crabby_isr_51 as *const () as u64,
        crabby_isr_52 as *const () as u64,
        crabby_isr_53 as *const () as u64,
        crabby_isr_54 as *const () as u64,
        crabby_isr_55 as *const () as u64,
        crabby_isr_56 as *const () as u64,
        crabby_isr_57 as *const () as u64,
        crabby_isr_58 as *const () as u64,
        crabby_isr_59 as *const () as u64,
        crabby_isr_60 as *const () as u64,
        crabby_isr_61 as *const () as u64,
        crabby_isr_62 as *const () as u64,
        crabby_isr_63 as *const () as u64,
        crabby_isr_64 as *const () as u64,
        crabby_isr_65 as *const () as u64,
        crabby_isr_66 as *const () as u64,
        crabby_isr_67 as *const () as u64,
        crabby_isr_68 as *const () as u64,
        crabby_isr_69 as *const () as u64,
        crabby_isr_70 as *const () as u64,
        crabby_isr_71 as *const () as u64,
        crabby_isr_72 as *const () as u64,
        crabby_isr_73 as *const () as u64,
        crabby_isr_74 as *const () as u64,
        crabby_isr_75 as *const () as u64,
        crabby_isr_76 as *const () as u64,
        crabby_isr_77 as *const () as u64,
        crabby_isr_78 as *const () as u64,
        crabby_isr_79 as *const () as u64,
        crabby_isr_80 as *const () as u64,
        crabby_isr_81 as *const () as u64,
        crabby_isr_82 as *const () as u64,
        crabby_isr_83 as *const () as u64,
        crabby_isr_84 as *const () as u64,
        crabby_isr_85 as *const () as u64,
        crabby_isr_86 as *const () as u64,
        crabby_isr_87 as *const () as u64,
        crabby_isr_88 as *const () as u64,
        crabby_isr_89 as *const () as u64,
        crabby_isr_90 as *const () as u64,
        crabby_isr_91 as *const () as u64,
        crabby_isr_92 as *const () as u64,
        crabby_isr_93 as *const () as u64,
        crabby_isr_94 as *const () as u64,
        crabby_isr_95 as *const () as u64,
        crabby_isr_96 as *const () as u64,
        crabby_isr_97 as *const () as u64,
        crabby_isr_98 as *const () as u64,
        crabby_isr_99 as *const () as u64,
        crabby_isr_100 as *const () as u64,
        crabby_isr_101 as *const () as u64,
        crabby_isr_102 as *const () as u64,
        crabby_isr_103 as *const () as u64,
        crabby_isr_104 as *const () as u64,
        crabby_isr_105 as *const () as u64,
        crabby_isr_106 as *const () as u64,
        crabby_isr_107 as *const () as u64,
        crabby_isr_108 as *const () as u64,
        crabby_isr_109 as *const () as u64,
        crabby_isr_110 as *const () as u64,
        crabby_isr_111 as *const () as u64,
        crabby_isr_112 as *const () as u64,
        crabby_isr_113 as *const () as u64,
        crabby_isr_114 as *const () as u64,
        crabby_isr_115 as *const () as u64,
        crabby_isr_116 as *const () as u64,
        crabby_isr_117 as *const () as u64,
        crabby_isr_118 as *const () as u64,
        crabby_isr_119 as *const () as u64,
        crabby_isr_120 as *const () as u64,
        crabby_isr_121 as *const () as u64,
        crabby_isr_122 as *const () as u64,
        crabby_isr_123 as *const () as u64,
        crabby_isr_124 as *const () as u64,
        crabby_isr_125 as *const () as u64,
        crabby_isr_126 as *const () as u64,
        crabby_isr_127 as *const () as u64,
        crabby_isr_128 as *const () as u64,
        crabby_isr_129 as *const () as u64,
        crabby_isr_130 as *const () as u64,
        crabby_isr_131 as *const () as u64,
        crabby_isr_132 as *const () as u64,
        crabby_isr_133 as *const () as u64,
        crabby_isr_134 as *const () as u64,
        crabby_isr_135 as *const () as u64,
        crabby_isr_136 as *const () as u64,
        crabby_isr_137 as *const () as u64,
        crabby_isr_138 as *const () as u64,
        crabby_isr_139 as *const () as u64,
        crabby_isr_140 as *const () as u64,
        crabby_isr_141 as *const () as u64,
        crabby_isr_142 as *const () as u64,
        crabby_isr_143 as *const () as u64,
        crabby_isr_144 as *const () as u64,
        crabby_isr_145 as *const () as u64,
        crabby_isr_146 as *const () as u64,
        crabby_isr_147 as *const () as u64,
        crabby_isr_148 as *const () as u64,
        crabby_isr_149 as *const () as u64,
        crabby_isr_150 as *const () as u64,
        crabby_isr_151 as *const () as u64,
        crabby_isr_152 as *const () as u64,
        crabby_isr_153 as *const () as u64,
        crabby_isr_154 as *const () as u64,
        crabby_isr_155 as *const () as u64,
        crabby_isr_156 as *const () as u64,
        crabby_isr_157 as *const () as u64,
        crabby_isr_158 as *const () as u64,
        crabby_isr_159 as *const () as u64,
        crabby_isr_160 as *const () as u64,
        crabby_isr_161 as *const () as u64,
        crabby_isr_162 as *const () as u64,
        crabby_isr_163 as *const () as u64,
        crabby_isr_164 as *const () as u64,
        crabby_isr_165 as *const () as u64,
        crabby_isr_166 as *const () as u64,
        crabby_isr_167 as *const () as u64,
        crabby_isr_168 as *const () as u64,
        crabby_isr_169 as *const () as u64,
        crabby_isr_170 as *const () as u64,
        crabby_isr_171 as *const () as u64,
        crabby_isr_172 as *const () as u64,
        crabby_isr_173 as *const () as u64,
        crabby_isr_174 as *const () as u64,
        crabby_isr_175 as *const () as u64,
        crabby_isr_176 as *const () as u64,
        crabby_isr_177 as *const () as u64,
        crabby_isr_178 as *const () as u64,
        crabby_isr_179 as *const () as u64,
        crabby_isr_180 as *const () as u64,
        crabby_isr_181 as *const () as u64,
        crabby_isr_182 as *const () as u64,
        crabby_isr_183 as *const () as u64,
        crabby_isr_184 as *const () as u64,
        crabby_isr_185 as *const () as u64,
        crabby_isr_186 as *const () as u64,
        crabby_isr_187 as *const () as u64,
        crabby_isr_188 as *const () as u64,
        crabby_isr_189 as *const () as u64,
        crabby_isr_190 as *const () as u64,
        crabby_isr_191 as *const () as u64,
        crabby_isr_192 as *const () as u64,
        crabby_isr_193 as *const () as u64,
        crabby_isr_194 as *const () as u64,
        crabby_isr_195 as *const () as u64,
        crabby_isr_196 as *const () as u64,
        crabby_isr_197 as *const () as u64,
        crabby_isr_198 as *const () as u64,
        crabby_isr_199 as *const () as u64,
        crabby_isr_200 as *const () as u64,
        crabby_isr_201 as *const () as u64,
        crabby_isr_202 as *const () as u64,
        crabby_isr_203 as *const () as u64,
        crabby_isr_204 as *const () as u64,
        crabby_isr_205 as *const () as u64,
        crabby_isr_206 as *const () as u64,
        crabby_isr_207 as *const () as u64,
        crabby_isr_208 as *const () as u64,
        crabby_isr_209 as *const () as u64,
        crabby_isr_210 as *const () as u64,
        crabby_isr_211 as *const () as u64,
        crabby_isr_212 as *const () as u64,
        crabby_isr_213 as *const () as u64,
        crabby_isr_214 as *const () as u64,
        crabby_isr_215 as *const () as u64,
        crabby_isr_216 as *const () as u64,
        crabby_isr_217 as *const () as u64,
        crabby_isr_218 as *const () as u64,
        crabby_isr_219 as *const () as u64,
        crabby_isr_220 as *const () as u64,
        crabby_isr_221 as *const () as u64,
        crabby_isr_222 as *const () as u64,
        crabby_isr_223 as *const () as u64,
        crabby_isr_224 as *const () as u64,
        crabby_isr_225 as *const () as u64,
        crabby_isr_226 as *const () as u64,
        crabby_isr_227 as *const () as u64,
        crabby_isr_228 as *const () as u64,
        crabby_isr_229 as *const () as u64,
        crabby_isr_230 as *const () as u64,
        crabby_isr_231 as *const () as u64,
        crabby_isr_232 as *const () as u64,
        crabby_isr_233 as *const () as u64,
        crabby_isr_234 as *const () as u64,
        crabby_isr_235 as *const () as u64,
        crabby_isr_236 as *const () as u64,
        crabby_isr_237 as *const () as u64,
        crabby_isr_238 as *const () as u64,
        crabby_isr_239 as *const () as u64,
        crabby_isr_240 as *const () as u64,
        crabby_isr_241 as *const () as u64,
        crabby_isr_242 as *const () as u64,
        crabby_isr_243 as *const () as u64,
        crabby_isr_244 as *const () as u64,
        crabby_isr_245 as *const () as u64,
        crabby_isr_246 as *const () as u64,
        crabby_isr_247 as *const () as u64,
        crabby_isr_248 as *const () as u64,
        crabby_isr_249 as *const () as u64,
        crabby_isr_250 as *const () as u64,
        crabby_isr_251 as *const () as u64,
        crabby_isr_252 as *const () as u64,
        crabby_isr_253 as *const () as u64,
        crabby_isr_254 as *const () as u64,
        crabby_isr_255 as *const () as u64,
    ]
}
