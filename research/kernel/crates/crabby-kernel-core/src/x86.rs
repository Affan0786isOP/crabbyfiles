//! x86-64 descriptor encoding: GDT, TSS, IDT gates (pure logic).
//!
//! Encoding only — loading these tables (`lgdt`/`lidt`/`ltr`, segment
//! reloads) is inline asm in the boot crate. Keeping the bit layouts
//! here means they are unit-tested on the host, where a wrong access
//! byte is a failing assert instead of a triple fault.

/// Segment selectors in our GDT layout. The order is fixed: null,
/// kernel code/data, user code/data (reserved for a future ring 3;
/// nothing runs there yet), then the 16-byte TSS descriptor.
pub const SEL_NULL: u16 = 0x00;
pub const SEL_KERNEL_CODE: u16 = 0x08;
pub const SEL_KERNEL_DATA: u16 = 0x10;
pub const SEL_USER_CODE: u16 = 0x18 | 3;
pub const SEL_USER_DATA: u16 = 0x20 | 3;
pub const SEL_TSS: u16 = 0x28;

/// IST indices (1-based in the IDT gate; 0 means "use the normal
/// stack"). Double fault gets its own stack so a kernel stack
/// overflow reports instead of triple-faulting; NMI likewise.
pub const IST_DOUBLE_FAULT: u8 = 1;
pub const IST_NMI: u8 = 2;

/// Interrupt vectors we assign. 0..=31 are CPU exceptions; hardware
/// IRQs start at 0x20 so they never collide with exceptions (the
/// legacy PIC is remapped there too, then fully masked).
pub const VEC_TIMER: u8 = 0x20;
pub const VEC_KEYBOARD: u8 = 0x21;
pub const VEC_APIC_ERROR: u8 = 0xFE;
pub const VEC_SPURIOUS: u8 = 0xFF;

/// Encode one 8-byte GDT segment descriptor. In long mode base/limit
/// are mostly ignored for code/data, but we still encode the
/// canonical flat values firmware and other kernels use.
pub fn gdt_segment(base: u32, limit: u32, access: u8, flags: u8) -> u64 {
    let mut d: u64 = 0;
    d |= (limit as u64) & 0xFFFF;
    d |= ((base as u64) & 0x00FF_FFFF) << 16;
    d |= (access as u64) << 40;
    d |= (((limit as u64) >> 16) & 0xF) << 48;
    d |= ((flags as u64) & 0xF) << 52;
    d |= (((base as u64) >> 24) & 0xFF) << 56;
    d
}

/// The fixed part of our GDT: null, kernel code/data, user code/data.
/// Access bytes: present | DPL | S=1 | type. Code type 0xA
/// (execute/read), data type 0x2 (read/write). Flags: G=1, L=1 for
/// 64-bit code (0xA); G=1, D/B=1 for data (0xC).
pub fn gdt_fixed_entries() -> [u64; 5] {
    [
        0,                                   // null
        gdt_segment(0, 0xF_FFFF, 0x9A, 0xA), // kernel code
        gdt_segment(0, 0xF_FFFF, 0x92, 0xC), // kernel data
        gdt_segment(0, 0xF_FFFF, 0xFA, 0xA), // user code (DPL 3)
        gdt_segment(0, 0xF_FFFF, 0xF2, 0xC), // user data (DPL 3)
    ]
}

/// Encode the 16-byte TSS descriptor (system segment, type 9 =
/// available 64-bit TSS) as two u64 slots.
pub fn gdt_tss_descriptor(base: u64, limit: u32) -> [u64; 2] {
    let low = gdt_segment(base as u32, limit, 0x89, 0x0);
    let high = base >> 32;
    [low, high]
}

/// 64-bit Task State Segment. Only `rsp0` (ring-0 stack for future
/// ring transitions), the IST stacks, and `iomap_base` matter to us;
/// hardware task switching does not exist in long mode.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct Tss {
    pub reserved0: u32,
    pub rsp: [u64; 3],
    pub reserved1: u64,
    pub ist: [u64; 7],
    pub reserved2: u64,
    pub reserved3: u16,
    pub iomap_base: u16,
}

impl Tss {
    pub const fn new() -> Self {
        Tss {
            reserved0: 0,
            rsp: [0; 3],
            reserved1: 0,
            ist: [0; 7],
            reserved2: 0,
            reserved3: 0,
            // No I/O permission bitmap: point past the end of the TSS
            // so every port access from ring 3 (future) faults.
            iomap_base: core::mem::size_of::<Tss>() as u16,
        }
    }
}

impl Default for Tss {
    fn default() -> Self {
        Self::new()
    }
}

/// One 16-byte IDT gate descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct IdtGate {
    pub offset_low: u16,
    pub selector: u16,
    pub ist: u8,
    pub type_attr: u8,
    pub offset_mid: u16,
    pub offset_high: u32,
    pub reserved: u32,
}

impl IdtGate {
    pub const fn missing() -> Self {
        IdtGate {
            offset_low: 0,
            selector: 0,
            ist: 0,
            type_attr: 0,
            offset_mid: 0,
            offset_high: 0,
            reserved: 0,
        }
    }

    /// Interrupt gate (0x8E: present, DPL 0, type 0xE): clears IF on
    /// entry, which is what we want for exceptions and IRQs alike —
    /// no nested interrupts until a scheduler exists to reason
    /// about them.
    pub fn interrupt(handler: u64, selector: u16, ist: u8) -> Self {
        IdtGate {
            offset_low: handler as u16,
            selector,
            ist: ist & 0x7,
            type_attr: 0x8E,
            offset_mid: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
            reserved: 0,
        }
    }

    pub fn handler_addr(&self) -> u64 {
        (self.offset_low as u64)
            | ((self.offset_mid as u64) << 16)
            | ((self.offset_high as u64) << 32)
    }

    pub fn is_present(&self) -> bool {
        self.type_attr & 0x80 != 0
    }
}

/// The 10-byte pseudo-descriptor `lgdt`/`lidt` consume. Packed:
/// limit first, then the 64-bit base at offset 2.
#[derive(Debug, Clone, Copy)]
#[repr(C, packed)]
pub struct DescriptorTablePointer {
    pub limit: u16,
    pub base: u64,
}

impl DescriptorTablePointer {
    pub fn new(base: u64, byte_len: usize) -> Self {
        DescriptorTablePointer {
            limit: (byte_len - 1) as u16,
            base,
        }
    }
}

/// Whether the CPU pushes an error code for this exception vector.
/// Getting this wrong in the stub shifts the whole interrupt frame,
/// so it lives here with a test rather than in asm comments.
pub fn exception_has_error_code(vector: u8) -> bool {
    matches!(vector, 8 | 10 | 11 | 12 | 13 | 14 | 17 | 21 | 29 | 30)
}

pub fn exception_name(vector: u8) -> &'static str {
    match vector {
        0 => "divide error",
        1 => "debug",
        2 => "NMI",
        3 => "breakpoint",
        4 => "overflow",
        5 => "bound range",
        6 => "invalid opcode",
        7 => "device not available",
        8 => "double fault",
        10 => "invalid TSS",
        11 => "segment not present",
        12 => "stack fault",
        13 => "general protection",
        14 => "page fault",
        16 => "x87 floating point",
        17 => "alignment check",
        18 => "machine check",
        19 => "SIMD floating point",
        20 => "virtualization",
        21 => "control protection",
        _ => "reserved/unknown exception",
    }
}

/// Decode a page-fault error code into its named bits, for logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageFaultError {
    pub present: bool,
    pub write: bool,
    pub user: bool,
    pub reserved_write: bool,
    pub instruction_fetch: bool,
}

pub fn decode_page_fault_error(code: u64) -> PageFaultError {
    PageFaultError {
        present: code & 1 != 0,
        write: code & 2 != 0,
        user: code & 4 != 0,
        reserved_write: code & 8 != 0,
        instruction_fetch: code & 16 != 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gdt_fixed_entries_are_canonical() {
        let g = gdt_fixed_entries();
        assert_eq!(g[0], 0);
        // The well-known flat long-mode descriptors.
        assert_eq!(g[1], 0x00AF_9A00_0000_FFFF); // kernel code
        assert_eq!(g[2], 0x00CF_9200_0000_FFFF); // kernel data
        assert_eq!(g[3], 0x00AF_FA00_0000_FFFF); // user code
        assert_eq!(g[4], 0x00CF_F200_0000_FFFF); // user data
    }

    #[test]
    fn tss_descriptor_encodes_base_and_limit() {
        let base = 0x0000_7FFF_1234_5000u64;
        let [low, high] = gdt_tss_descriptor(base, 103);
        assert_eq!(low & 0xFFFF, 103); // limit low
        assert_eq!((low >> 16) & 0xFF_FFFF, 0x34_5000); // base low 24
        assert_eq!((low >> 40) & 0xFF, 0x89); // present, type 9
        assert_eq!((low >> 56) & 0xFF, 0x12); // base bits 24..32
        assert_eq!(high, 0x7FFF); // base bits 32..64
                                  // 104 bytes of fields, rounded to 112 by 8-byte alignment;
                                  // the descriptor limit uses size_of-1 so this is exact.
        assert_eq!(core::mem::size_of::<Tss>(), 112);
        assert_eq!(Tss::new().iomap_base, 112);
    }

    #[test]
    fn idt_gate_round_trips_handler() {
        let handler = 0xFFFF_8000_1234_5678u64;
        let gate = IdtGate::interrupt(handler, SEL_KERNEL_CODE, IST_DOUBLE_FAULT);
        assert_eq!(gate.handler_addr(), handler);
        assert_eq!(gate.selector, 0x08);
        assert_eq!(gate.ist, 1);
        assert_eq!(gate.type_attr, 0x8E);
        assert!(gate.is_present());
        assert!(!IdtGate::missing().is_present());
        assert_eq!(core::mem::size_of::<IdtGate>(), 16);
    }

    #[test]
    fn descriptor_table_pointer_layout() {
        let p = DescriptorTablePointer::new(0x1234_5000, 7 * 8);
        assert_eq!(core::mem::size_of::<DescriptorTablePointer>(), 10);
        let limit = p.limit;
        let base = p.base;
        assert_eq!(limit, 55);
        assert_eq!(base, 0x1234_5000);
    }

    #[test]
    fn error_code_vectors() {
        for v in [8u8, 10, 11, 12, 13, 14, 17, 21] {
            assert!(exception_has_error_code(v), "vector {v}");
        }
        for v in [0u8, 1, 2, 3, 6, 7, 16, 18, 32, 0x20, 0xFF] {
            assert!(!exception_has_error_code(v), "vector {v}");
        }
    }

    #[test]
    fn page_fault_error_decode() {
        // Supervisor read of a non-present page (our guard-page test).
        let e = decode_page_fault_error(0);
        assert!(!e.present && !e.write && !e.user);
        // User write to present page, instruction fetch.
        let e = decode_page_fault_error(1 | 2 | 4 | 16);
        assert!(e.present && e.write && e.user && e.instruction_fetch);
    }
}
