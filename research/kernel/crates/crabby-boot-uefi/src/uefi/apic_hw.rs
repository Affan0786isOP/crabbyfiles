//! Local APIC + IOAPIC hardware access, legacy PIC masking, and
//! APIC timer calibration against the PIT.
//!
//! Encodings and MADT parsing are in `crabby_kernel_core::apic`
//! (host-tested); this file is MMIO/MSR/port access only.
//!
//! Scope, stated plainly: BSP only. We read the MADT to find the
//! LAPIC/IOAPIC and ISA IRQ wiring, mask the legacy 8259s, program
//! exactly one IOAPIC redirection entry (keyboard IRQ1), and run
//! the LAPIC timer periodic at a nominal 100 Hz calibrated against
//! PIT channel 2. No AP startup, no MSI/MSI-X, no interrupt
//! remapping, no HPET. x2APIC is used if firmware already enabled
//! it (MMIO would be invalid then); we do not switch modes
//! ourselves — QEMU/OVMF verifies the xAPIC MMIO path.

use crabby_kernel_core::acpi::{
    parse_fadt, parse_hpet, parse_rsdp, parse_sdt, rsdt_entry, rsdt_entry_count, xsdt_entry,
    xsdt_entry_count, Fadt, Hpet,
};
use crabby_kernel_core::apic::{
    ioapic_redir_entry, lapic_reg, lvt_timer_value, parse_madt, svr_value, timer_divide_value,
    timer_initial_for_hz, MadtInfo, Polarity, Trigger, DEFAULT_IOAPIC_BASE,
};
use crabby_kernel_core::x86::{VEC_APIC_ERROR, VEC_KEYBOARD, VEC_SPURIOUS, VEC_TIMER};

use super::cpu;
use super::{inb, outb};

const IA32_APIC_BASE_MSR: u32 = 0x1B;
const APIC_BASE_ENABLE: u64 = 1 << 11;
const APIC_BASE_X2APIC: u64 = 1 << 10;

#[derive(Clone, Copy)]
enum LapicMode {
    Mmio(u64),
    X2Apic,
}

static mut LAPIC: Option<LapicMode> = None;
static mut IOAPIC_BASE: u64 = DEFAULT_IOAPIC_BASE;
static mut KEYBOARD_PIN: Option<u32> = None;
static mut KEYBOARD_REDIR_LOW: u32 = 0;

fn lapic_read(reg: u32) -> u32 {
    unsafe {
        match *core::ptr::addr_of!(LAPIC) {
            Some(LapicMode::Mmio(base)) => {
                core::ptr::read_volatile((base + reg as u64) as *const u32)
            }
            Some(LapicMode::X2Apic) => cpu::rdmsr(0x800 + reg / 16) as u32,
            None => 0,
        }
    }
}

fn lapic_write(reg: u32, value: u32) {
    unsafe {
        match *core::ptr::addr_of!(LAPIC) {
            Some(LapicMode::Mmio(base)) => {
                core::ptr::write_volatile((base + reg as u64) as *mut u32, value)
            }
            Some(LapicMode::X2Apic) => cpu::wrmsr(0x800 + reg / 16, value as u64),
            None => {}
        }
    }
}

/// End-of-interrupt. Called from the dispatch path for every
/// APIC-delivered vector except spurious (which must not be EOI'd).
pub fn eoi() {
    lapic_write(lapic_reg::EOI, 0);
}

/// Clear the error status register (write-then-read per SDM)
/// so a stale error does not re-fire forever.
pub fn clear_esr() {
    lapic_write(lapic_reg::ESR, 0);
    let _ = lapic_read(lapic_reg::ESR);
}

/// Hardware-decoded LAPIC base from IA32_APIC_BASE (0 if none):
/// stage 1 uses this for UC mapping, not just the MADT claim.
pub fn lapic_msr_base() -> u64 {
    cpu::rdmsr(IA32_APIC_BASE_MSR) & crabby_kernel_core::paging::ADDR_MASK
}

/// IOAPIC that owns the keyboard GSI (the one init_ioapic will
/// program), for UC mapping in stage 1.
pub fn keyboard_ioapic_addr(madt: &MadtInfo) -> Option<u64> {
    let (gsi, _, _) = madt.gsi_for_isa_irq(1)?;
    madt.ioapic_for_gsi(gsi).map(|i| i.address)
}

pub struct LapicInfo {
    pub id: u32,
    pub version: u32,
    pub x2apic: bool,
    pub mmio_base: u64,
}

/// Find an ACPI table by signature, walking RSDP -> XSDT (or
/// RSDT). Returns (address, length); the caller parses with the
/// checksum-verifying core parsers. Lengths are capped before
/// slicing. Shared by MADT (here) and MCFG (pci_hw).
pub fn find_table(rsdp_addr: u64, signature: &[u8; 4]) -> Option<(u64, usize)> {
    if rsdp_addr == 0 || rsdp_addr % 16 != 0 {
        return None;
    }
    let rsdp_bytes = unsafe { core::slice::from_raw_parts(rsdp_addr as *const u8, 36) };
    let rsdp = parse_rsdp(rsdp_bytes).ok()?;
    // XSDT preferred; a corrupt/empty XSDT falls back to RSDT.
    if let Some(xsdt_addr) = rsdp.xsdt_addr {
        if let Some(found) = find_in_sdt(xsdt_addr, b"XSDT", true, signature) {
            return Some(found);
        }
    }
    if rsdp.rsdt_addr != 0 {
        return find_in_sdt(rsdp.rsdt_addr as u64, b"RSDT", false, signature);
    }
    None
}

fn table_len_ok(addr: u64) -> Option<usize> {
    if addr == 0 || addr % 4 != 0 {
        return None;
    }
    let header = unsafe { core::slice::from_raw_parts(addr as *const u8, 36) };
    let len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if !(36..=1024 * 1024).contains(&len) || addr.checked_add(len as u64).is_none() {
        return None;
    }
    Some(len)
}

fn find_in_sdt(
    sdt_addr: u64,
    expect: &[u8; 4],
    is_xsdt: bool,
    signature: &[u8; 4],
) -> Option<(u64, usize)> {
    let len = table_len_ok(sdt_addr)?;
    let bytes = unsafe { core::slice::from_raw_parts(sdt_addr as *const u8, len) };
    if &bytes[0..4] != expect {
        return None;
    }
    let parsed = parse_sdt(bytes).ok()?;
    // Stream every entry (no 64 cap): MADT as the 65th table
    // must still be found. Both walks go through the core
    // entry readers, so a partial trailing entry or a
    // zero/misaligned entry is malformed/filtered the same
    // way for RSDT as for XSDT.
    let count = if is_xsdt {
        xsdt_entry_count(&parsed)
    } else {
        rsdt_entry_count(&parsed)
    };
    for i in 0..count {
        let addr = match if is_xsdt {
            xsdt_entry(bytes, i)
        } else {
            rsdt_entry(bytes, i)
        } {
            Some(a) => a,
            None => continue,
        };
        let header = unsafe { core::slice::from_raw_parts(addr as *const u8, 36) };
        if &header[0..4] != signature {
            continue;
        }
        // Bad length or checksum on a matching table: keep
        // looking, another copy may be valid. Returning the
        // corrupt first copy would report a present table as
        // NOT FOUND when the caller's parser refuses it.
        if let Some(tlen) = table_len_ok(addr) {
            let table = unsafe { core::slice::from_raw_parts(addr as *const u8, tlen) };
            if parse_sdt(table).is_ok() {
                return Some((addr, tlen));
            }
        }
    }
    None
}

/// Discover the MADT. Returns `None` (caller falls back to
/// architectural defaults and says so) if anything in the chain
/// is missing or corrupt.
pub fn discover_madt(rsdp_addr: u64) -> Option<MadtInfo> {
    let (addr, len) = find_table(rsdp_addr, b"APIC")?;
    if len < 44 {
        return None;
    }
    let bytes = unsafe { core::slice::from_raw_parts(addr as *const u8, len) };
    parse_madt(bytes).ok()
}

/// Discover the FADT (FACP). Log-only today: the parsed
/// fields are reported at boot, but nothing drives the fixed
/// PM registers or reset path yet, and no AML is interpreted.
pub fn discover_fadt(rsdp_addr: u64) -> Option<Fadt> {
    let (addr, len) = find_table(rsdp_addr, b"FACP")?;
    let bytes = unsafe { core::slice::from_raw_parts(addr as *const u8, len) };
    parse_fadt(bytes).ok()
}

/// Discover the HPET table. Log-only today: operating the
/// HPET and calibrating against it needs its own rung.
pub fn discover_hpet(rsdp_addr: u64) -> Option<Hpet> {
    let (addr, len) = find_table(rsdp_addr, b"HPET")?;
    let bytes = unsafe { core::slice::from_raw_parts(addr as *const u8, len) };
    parse_hpet(bytes).ok()
}

/// Remap the legacy 8259 PIC pair to vectors 0x20/0x28 and mask
/// every line. Remapping before masking matters: a spurious IRQ7
/// during the transition must land on a known vector, not on an
/// exception vector.
pub fn mask_legacy_pic() {
    unsafe {
        let io_wait = || outb(0x80, 0);
        outb(0x20, 0x11); // ICW1: init, ICW4 follows
        io_wait();
        outb(0xA0, 0x11);
        io_wait();
        outb(0x21, 0x20); // ICW2: master vector base
        io_wait();
        outb(0xA1, 0x28); // ICW2: slave vector base
        io_wait();
        outb(0x21, 0x04); // ICW3: slave on IRQ2
        io_wait();
        outb(0xA1, 0x02); // ICW3: slave cascade identity
        io_wait();
        outb(0x21, 0x01); // ICW4: 8086 mode
        io_wait();
        outb(0xA1, 0x01);
        io_wait();
        outb(0x21, 0xFF); // mask everything
        outb(0xA1, 0xFF);
    }
}

/// Enable the local APIC and set up its LVT entries (timer masked
/// until calibrated). Returns `None` if CPUID says there is no APIC
/// — on such a machine this rung honestly cannot run its timer.
pub fn init_lapic(madt: &MadtInfo) -> Option<LapicInfo> {
    let (_, _, _, edx) = cpu::cpuid(1, 0);
    if edx & (1 << 9) == 0 {
        return None;
    }
    let mut msr = cpu::rdmsr(IA32_APIC_BASE_MSR);
    let x2apic = msr & APIC_BASE_X2APIC != 0;
    if msr & APIC_BASE_ENABLE == 0 {
        msr |= APIC_BASE_ENABLE;
        unsafe { cpu::wrmsr(IA32_APIC_BASE_MSR, msr) };
    }
    // The MSR base is what the hardware actually decodes; the MADT
    // address should agree. Prefer the MSR, report both upstream.
    let msr_base = msr & crabby_kernel_core::paging::ADDR_MASK;
    let mmio_base = if msr_base != 0 {
        msr_base
    } else {
        madt.lapic_address
    };
    unsafe {
        *core::ptr::addr_of_mut!(LAPIC) = Some(if x2apic {
            LapicMode::X2Apic
        } else {
            LapicMode::Mmio(mmio_base)
        });
    }
    // Validate before any write: a base pointing at RAM (hostile
    // MADT + zero MSR fallback) must not be programmed as if it
    // were an APIC. Version byte 0x10..=0x1F, max LVT sane.
    let version_reg = lapic_read(lapic_reg::VERSION);
    let version = version_reg & 0xFF;
    let max_lvt = (version_reg >> 16) & 0xFF;
    if !(0x10..=0x1F).contains(&version) || max_lvt > 16 {
        unsafe {
            *core::ptr::addr_of_mut!(LAPIC) = None;
        }
        return None;
    }
    lapic_write(lapic_reg::SVR, svr_value(VEC_SPURIOUS));
    lapic_write(lapic_reg::TPR, 0);
    lapic_write(
        lapic_reg::LVT_TIMER,
        lvt_timer_value(VEC_TIMER, false, true),
    );
    lapic_write(lapic_reg::LVT_LINT0, crabby_kernel_core::apic::LVT_MASKED);
    lapic_write(lapic_reg::LVT_LINT1, crabby_kernel_core::apic::LVT_MASKED);
    lapic_write(lapic_reg::LVT_ERROR, VEC_APIC_ERROR as u32);
    // Mask CMCI/thermal/perfmon LVTs firmware may have armed.
    if max_lvt >= 1 {
        lapic_write(lapic_reg::LVT_CMCI, crabby_kernel_core::apic::LVT_MASKED);
    }
    if max_lvt >= 5 {
        lapic_write(lapic_reg::LVT_THERMAL, crabby_kernel_core::apic::LVT_MASKED);
        lapic_write(lapic_reg::LVT_PERFMON, crabby_kernel_core::apic::LVT_MASKED);
    }
    clear_esr();

    let id = if x2apic {
        lapic_read(lapic_reg::ID)
    } else {
        lapic_read(lapic_reg::ID) >> 24
    };
    Some(LapicInfo {
        id,
        version,
        x2apic,
        mmio_base,
    })
}

fn ioapic_read(reg: u32) -> u32 {
    unsafe {
        let base = *core::ptr::addr_of!(IOAPIC_BASE);
        core::ptr::write_volatile(base as *mut u32, reg);
        core::ptr::read_volatile((base + 0x10) as *const u32)
    }
}

fn ioapic_write(reg: u32, value: u32) {
    unsafe {
        let base = *core::ptr::addr_of!(IOAPIC_BASE);
        core::ptr::write_volatile(base as *mut u32, reg);
        core::ptr::write_volatile((base + 0x10) as *mut u32, value);
    }
}

pub struct IoApicSetup {
    pub id: u32,
    pub version: u32,
    pub max_redir_entry: u32,
    pub keyboard_gsi: u32,
    pub keyboard_pin: u32,
}

/// Mask every IOAPIC redirection entry, then program the keyboard
/// entry (ISA IRQ1 via MADT override resolution) masked; the caller
/// unmasks it once the PS/2 controller is initialized.
pub fn init_ioapic(madt: &MadtInfo, dest_lapic_id: u32) -> Option<IoApicSetup> {
    // Redirection destination is 8 bits: an x2APIC id above 255
    // must not truncate/alias another CPU.
    if dest_lapic_id > 0xFF {
        return None;
    }
    let (gsi, polarity, trigger) = madt.gsi_for_isa_irq(1)?;
    let ioapic = madt.ioapic_for_gsi(gsi)?;
    let pin = gsi.checked_sub(ioapic.gsi_base)?;
    unsafe {
        *core::ptr::addr_of_mut!(IOAPIC_BASE) = ioapic.address;
        *core::ptr::addr_of_mut!(KEYBOARD_PIN) = None;
    }
    let id = ioapic_read(0x00) >> 24;
    let version_reg = ioapic_read(0x01);
    let max_entry = (version_reg >> 16) & 0xFF;
    // Absent/bogus IOAPIC reads all-ones; a real one has a sane
    // version and entry count. Validate BEFORE masking entries:
    // a failed init must not leave every IRQ masked as a side
    // effect of a probe that reported failure.
    if version_reg == 0xFFFF_FFFF || max_entry > 63 || pin > max_entry {
        return None;
    }
    for pin in 0..=max_entry {
        ioapic_write(0x10 + pin * 2, crabby_kernel_core::apic::LVT_MASKED);
        ioapic_write(0x11 + pin * 2, 0);
    }
    // Mask every other IOAPIC in the MADT too: firmware
    // redirection entries there must not fire after sti.
    for other in madt.ioapics.iter().flatten() {
        if other.address == ioapic.address || other.address == 0 {
            continue;
        }
        unsafe {
            *core::ptr::addr_of_mut!(IOAPIC_BASE) = other.address;
        }
        let v = ioapic_read(0x01);
        let other_max = (v >> 16) & 0xFF;
        if v != 0xFFFF_FFFF && other_max <= 63 {
            for pin in 0..=other_max {
                ioapic_write(0x10 + pin * 2, crabby_kernel_core::apic::LVT_MASKED);
                ioapic_write(0x11 + pin * 2, 0);
            }
        }
    }
    unsafe {
        *core::ptr::addr_of_mut!(IOAPIC_BASE) = ioapic.address;
    }
    let (low, high) =
        ioapic_redir_entry(VEC_KEYBOARD, dest_lapic_id as u8, polarity, trigger, true);
    ioapic_write(0x11 + pin * 2, high);
    ioapic_write(0x10 + pin * 2, low);
    unsafe {
        *core::ptr::addr_of_mut!(KEYBOARD_PIN) = Some(pin);
        *core::ptr::addr_of_mut!(KEYBOARD_REDIR_LOW) = low;
    }
    Some(IoApicSetup {
        id,
        version: version_reg & 0xFF,
        max_redir_entry: max_entry,
        keyboard_gsi: gsi,
        keyboard_pin: pin,
    })
}

pub fn unmask_keyboard_irq() {
    unsafe {
        if let Some(pin) = *core::ptr::addr_of!(KEYBOARD_PIN) {
            let low =
                *core::ptr::addr_of!(KEYBOARD_REDIR_LOW) & !crabby_kernel_core::apic::LVT_MASKED;
            ioapic_write(0x10 + pin * 2, low);
        }
    }
}

pub struct TimerSetup {
    pub calibrated: bool,
    pub calibration_ticks_10ms: u32,
    pub initial_count: u32,
    pub divide: u32,
    pub hz: u64,
}

/// Calibrate the LAPIC timer against PIT channel 2 (10 ms one-shot)
/// and start it periodic at `hz`. If calibration produces an
/// implausible measurement we still start the timer with a nominal
/// count and report `calibrated: false` — a wrong-rate timer that
/// ticks is more diagnosable than no timer, and the log says which
/// happened.
pub fn start_timer_periodic(hz: u64) -> TimerSetup {
    const DIVIDE: u32 = 16;
    let divide_value = timer_divide_value(DIVIDE).unwrap();
    // Calibrate repeatedly and take the minimum: the measurement
    // ends with a polling loop, so any scheduling latency (a loaded
    // host under QEMU/TCG, an SMI on real hardware) only ever
    // inflates the elapsed count. The minimum is the least-wrong.
    let mut ticks_10ms: Option<u32> = None;
    for _ in 0..5 {
        if let Some(ticks) = calibrate_with_pit(divide_value) {
            ticks_10ms = Some(ticks_10ms.map_or(ticks, |best: u32| best.min(ticks)));
        }
    }
    let (initial, calibrated) = match ticks_10ms
        .and_then(|ticks| timer_initial_for_hz(ticks, 10_000, hz).map(|i| (ticks, i)))
    {
        Some((ticks, initial)) => (initial, ticks),
        None => (1_000_000, 0),
    };
    lapic_write(lapic_reg::TIMER_DIVIDE, divide_value);
    lapic_write(
        lapic_reg::LVT_TIMER,
        lvt_timer_value(VEC_TIMER, true, false),
    );
    lapic_write(lapic_reg::TIMER_INITIAL, initial);
    TimerSetup {
        calibrated: calibrated != 0,
        calibration_ticks_10ms: calibrated,
        initial_count: initial,
        divide: DIVIDE,
        hz,
    }
}

/// Count LAPIC timer ticks (at the given divide) over a 10 ms PIT
/// channel-2 one-shot. Returns `None` if the PIT output never rises
/// within a bounded poll or the count is implausible.
fn calibrate_with_pit(divide_value: u32) -> Option<u32> {
    // PIT input clock 1,193,182 Hz; 10 ms = 11,932 counts.
    const PIT_COUNT_10MS: u16 = 11_932;
    unsafe {
        let saved_61 = inb(0x61);
        // Gate low, speaker off: hold channel 2 while programming.
        outb(0x61, saved_61 & !0x03);
        // Channel 2, lobyte/hibyte, mode 0 (interrupt on terminal
        // count; OUT rises at zero), binary.
        outb(0x43, 0xB0);
        outb(0x42, PIT_COUNT_10MS as u8);
        outb(0x42, (PIT_COUNT_10MS >> 8) as u8);

        lapic_write(lapic_reg::TIMER_DIVIDE, divide_value);
        lapic_write(
            lapic_reg::LVT_TIMER,
            lvt_timer_value(VEC_TIMER, false, true),
        );
        lapic_write(lapic_reg::TIMER_INITIAL, 0xFFFF_FFFF);

        // Gate high: PIT starts counting now.
        outb(0x61, (saved_61 & !0x02) | 0x01);
        let mut spins = 0u64;
        while inb(0x61) & 0x20 == 0 {
            spins += 1;
            if spins > 50_000_000 {
                lapic_write(lapic_reg::TIMER_INITIAL, 0);
                outb(0x61, saved_61 & !0x01);
                return None;
            }
            core::hint::spin_loop();
        }
        let current = lapic_read(lapic_reg::TIMER_CURRENT);
        lapic_write(lapic_reg::TIMER_INITIAL, 0);
        outb(0x61, saved_61 & !0x01);

        let elapsed = 0xFFFF_FFFFu32.wrapping_sub(current);
        // Plausible LAPIC bus rates at divide-16 over 10 ms span
        // roughly 10k..10M ticks; outside that, distrust it.
        if (1_000..=100_000_000).contains(&elapsed) {
            Some(elapsed)
        } else {
            None
        }
    }
}

// Polarity/Trigger are re-exported through MadtInfo resolution; keep
// the imports used even if init_ioapic's locals change.
#[allow(dead_code)]
fn _assert_types(_: Polarity, _: Trigger) {}
