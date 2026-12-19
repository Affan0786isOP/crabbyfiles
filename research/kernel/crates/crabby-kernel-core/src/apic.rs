//! APIC / IOAPIC encodings and ACPI MADT parsing (pure logic).
//!
//! Register *access* (MMIO or x2APIC MSRs) lives in the boot crate;
//! everything that is just bit layout or table parsing lives here
//! and is host-tested. The MADT is how firmware tells us where the
//! local APIC and IOAPIC(s) are and how legacy ISA IRQs are wired
//! to IOAPIC inputs (GSIs) — guessing those addresses works on QEMU
//! defaults and breaks on real machines, so we parse.

/// Default LAPIC MMIO base when firmware gives us nothing better.
pub const DEFAULT_LAPIC_BASE: u64 = 0xFEE0_0000;
/// Default IOAPIC MMIO base (QEMU/typical PC).
pub const DEFAULT_IOAPIC_BASE: u64 = 0xFEC0_0000;

// Local APIC register offsets (MMIO; x2APIC MSR = 0x800 + off/16).
pub mod lapic_reg {
    pub const ID: u32 = 0x20;
    pub const VERSION: u32 = 0x30;
    pub const TPR: u32 = 0x80;
    pub const EOI: u32 = 0xB0;
    pub const SVR: u32 = 0xF0;
    pub const LVT_TIMER: u32 = 0x320;
    pub const LVT_LINT0: u32 = 0x350;
    pub const LVT_LINT1: u32 = 0x360;
    pub const LVT_ERROR: u32 = 0x370;
    pub const TIMER_INITIAL: u32 = 0x380;
    pub const TIMER_CURRENT: u32 = 0x390;
    pub const TIMER_DIVIDE: u32 = 0x3E0;
}

pub const LVT_MASKED: u32 = 1 << 16;
pub const LVT_TIMER_PERIODIC: u32 = 1 << 17;

/// Spurious-interrupt vector register value: software-enable bit
/// plus the spurious vector (low byte, must have low 4 bits set on
/// some CPUs — 0xFF satisfies that).
pub fn svr_value(spurious_vector: u8) -> u32 {
    (1 << 8) | spurious_vector as u32
}

pub fn lvt_timer_value(vector: u8, periodic: bool, masked: bool) -> u32 {
    let mut v = vector as u32;
    if periodic {
        v |= LVT_TIMER_PERIODIC;
    }
    if masked {
        v |= LVT_MASKED;
    }
    v
}

/// Divide-configuration register encoding for a power-of-two
/// divisor. The encoding is not log2: values 0..=3 are /2../16 and
/// 8..=11 are /32../1, a historical quirk worth one tested function.
pub fn timer_divide_value(divisor: u32) -> Option<u32> {
    Some(match divisor {
        1 => 0xB,
        2 => 0x0,
        4 => 0x1,
        8 => 0x2,
        16 => 0x3,
        32 => 0x8,
        64 => 0x9,
        128 => 0xA,
        _ => return None,
    })
}

/// From a calibration measurement (`ticks` counted over
/// `calibration_us` microseconds) compute the initial count for a
/// periodic timer at `hz`. Returns `None` for a measurement that
/// cannot be real (zero ticks, or a count that overflows 32 bits),
/// so the caller falls back loudly instead of programming garbage.
pub fn timer_initial_for_hz(ticks: u32, calibration_us: u64, hz: u64) -> Option<u32> {
    if ticks == 0 || calibration_us == 0 || hz == 0 {
        return None;
    }
    // ticks_per_second = ticks * 1e6 / calibration_us; initial =
    // ticks_per_second / hz. u64 math, checked at the end.
    let per_second = (ticks as u64).checked_mul(1_000_000)? / calibration_us;
    let initial = per_second / hz;
    if initial == 0 || initial > u32::MAX as u64 {
        return None;
    }
    Some(initial as u32)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Polarity {
    ActiveHigh,
    ActiveLow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Edge,
    Level,
}

/// Encode an IOAPIC redirection-table entry as its (low, high)
/// 32-bit register pair. Fixed delivery, physical destination.
pub fn ioapic_redir_entry(
    vector: u8,
    dest_lapic_id: u8,
    polarity: Polarity,
    trigger: Trigger,
    masked: bool,
) -> (u32, u32) {
    let mut low = vector as u32;
    if polarity == Polarity::ActiveLow {
        low |= 1 << 13;
    }
    if trigger == Trigger::Level {
        low |= 1 << 15;
    }
    if masked {
        low |= 1 << 16;
    }
    let high = (dest_lapic_id as u32) << 24;
    (low, high)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoApicInfo {
    pub id: u8,
    pub address: u64,
    pub gsi_base: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IrqOverride {
    pub source_irq: u8,
    pub gsi: u32,
    pub polarity: Polarity,
    pub trigger: Trigger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MadtInfo {
    pub lapic_address: u64,
    /// MADT flags bit 0: legacy dual-8259 PICs are present (and
    /// must be masked before IOAPIC delivery is trusted).
    pub pcat_compat: bool,
    pub ioapics: [Option<IoApicInfo>; 4],
    pub ioapic_count: usize,
    pub overrides: [Option<IrqOverride>; 16],
    pub override_count: usize,
    pub lapic_ids: [u8; 32],
    pub lapic_count: usize,
    /// Enabled LAPIC entries only (flags bit 0 or online-capable
    /// bit 1); `lapic_count` counts all entries seen.
    pub lapic_enabled_count: usize,
}

impl MadtInfo {
    pub fn new() -> Self {
        MadtInfo {
            lapic_address: DEFAULT_LAPIC_BASE,
            pcat_compat: false,
            ioapics: [None; 4],
            ioapic_count: 0,
            overrides: [None; 16],
            override_count: 0,
            lapic_ids: [0; 32],
            lapic_count: 0,
            lapic_enabled_count: 0,
        }
    }

    /// The IOAPIC that owns `gsi`, if any. Ownership range is
    /// checked by the caller against the IOAPIC version register
    /// (max redirection entry); here we pick the last IOAPIC whose
    /// base is <= gsi, the standard interpretation.
    pub fn ioapic_for_gsi(&self, gsi: u32) -> Option<IoApicInfo> {
        let mut best: Option<IoApicInfo> = None;
        // Only the first ioapic_count slots are live; a hand-built
        // info with stale entries past the count must not match.
        for entry in self.ioapics[..self.ioapic_count.min(self.ioapics.len())]
            .iter()
            .flatten()
        {
            if entry.gsi_base <= gsi && best.is_none_or(|b| entry.gsi_base >= b.gsi_base) {
                best = Some(*entry);
            }
        }
        best
    }

    /// Resolve a legacy ISA IRQ to (GSI, polarity, trigger). Default
    /// ISA wiring is identity GSI, active-high, edge-triggered;
    /// MADT interrupt-source overrides replace any of the three
    /// (the classic case is IRQ0 -> GSI2 on many boards).
    pub fn gsi_for_isa_irq(&self, irq: u8) -> (u32, Polarity, Trigger) {
        for entry in self.overrides[..self.override_count.min(self.overrides.len())]
            .iter()
            .flatten()
        {
            if entry.source_irq == irq {
                return (entry.gsi, entry.polarity, entry.trigger);
            }
        }
        (irq as u32, Polarity::ActiveHigh, Trigger::Edge)
    }
}

impl Default for MadtInfo {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MadtError {
    TooShort,
    BadSignature,
    BadChecksum,
    BadLength,
    /// An entry claims a length that runs past the table or is
    /// smaller than its own header.
    BadEntry,
}

fn checksum_ok(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |acc, &b| acc.wrapping_add(b)) == 0
}

/// Parse an ACPI MADT ("APIC" table) from its full table bytes.
/// Unknown entry types are skipped (x2APIC entries, GIC entries on
/// other architectures, etc.); structurally broken entries are an
/// error, not a guess.
pub fn parse_madt(bytes: &[u8]) -> Result<MadtInfo, MadtError> {
    // SDT header (36) + LAPIC address (4) + flags (4).
    if bytes.len() < 44 {
        return Err(MadtError::TooShort);
    }
    if &bytes[0..4] != b"APIC" {
        return Err(MadtError::BadSignature);
    }
    let length = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    if length < 44 || length > bytes.len() {
        return Err(MadtError::BadLength);
    }
    if !checksum_ok(&bytes[..length]) {
        return Err(MadtError::BadChecksum);
    }
    let mut info = MadtInfo::new();
    info.lapic_address = u32::from_le_bytes(bytes[36..40].try_into().unwrap()) as u64;
    let flags = u32::from_le_bytes(bytes[40..44].try_into().unwrap());
    info.pcat_compat = flags & 1 != 0;

    let mut off = 44usize;
    while off + 2 <= length {
        let entry_type = bytes[off];
        let entry_len = bytes[off + 1] as usize;
        if entry_len < 2 || off + entry_len > length {
            return Err(MadtError::BadEntry);
        }
        let e = &bytes[off..off + entry_len];
        // A known entry type with a truncated body is a broken
        // table, not an entry to silently skip: skipping an
        // IOAPIC entry would leave the caller on guessed defaults.
        let min_len = match entry_type {
            0 => 8,
            1 => 12,
            2 => 10,
            5 => 12,
            _ => 2,
        };
        if entry_len < min_len {
            return Err(MadtError::BadEntry);
        }
        match entry_type {
            0 => {
                // Processor Local APIC: uid, apic id, flags u32.
                {
                    let apic_id = e[3];
                    let eflags = u32::from_le_bytes(e[4..8].try_into().unwrap());
                    if info.lapic_count < info.lapic_ids.len() {
                        info.lapic_ids[info.lapic_count] = apic_id;
                    }
                    info.lapic_count += 1;
                    if eflags & 0b11 != 0 {
                        info.lapic_enabled_count += 1;
                    }
                }
            }
            1 => {
                // IOAPIC: id, reserved, address u32, gsi base u32.
                let address = u32::from_le_bytes(e[4..8].try_into().unwrap()) as u64;
                if address == 0 || address % 4096 != 0 {
                    return Err(MadtError::BadEntry);
                }
                // Duplicate GSI base or address is ambiguous IRQ
                // routing (last-wins would reroute to a forged
                // IOAPIC): reject the table, do not guess.
                let gsi_base = u32::from_le_bytes(e[8..12].try_into().unwrap());
                if info.ioapics[..info.ioapic_count]
                    .iter()
                    .flatten()
                    .any(|p| p.gsi_base == gsi_base || p.address == address)
                {
                    return Err(MadtError::BadEntry);
                }
                if info.ioapic_count < info.ioapics.len() {
                    info.ioapics[info.ioapic_count] = Some(IoApicInfo {
                        id: e[2],
                        address,
                        gsi_base,
                    });
                    info.ioapic_count += 1;
                }
            }
            2 => {
                // Interrupt Source Override: bus, source, gsi, flags.
                if info.overrides[..info.override_count]
                    .iter()
                    .flatten()
                    .any(|p| p.source_irq == e[3])
                {
                    return Err(MadtError::BadEntry);
                }
                if info.override_count < info.overrides.len() {
                    let iflags = u16::from_le_bytes(e[8..10].try_into().unwrap());
                    info.overrides[info.override_count] = Some(IrqOverride {
                        source_irq: e[3],
                        gsi: u32::from_le_bytes(e[4..8].try_into().unwrap()),
                        polarity: match iflags & 0b11 {
                            3 => Polarity::ActiveLow,
                            _ => Polarity::ActiveHigh, // 0 = bus default (ISA: high)
                        },
                        trigger: match (iflags >> 2) & 0b11 {
                            3 => Trigger::Level,
                            _ => Trigger::Edge, // 0 = bus default (ISA: edge)
                        },
                    });
                    info.override_count += 1;
                }
            }
            5 => {
                // Local APIC Address Override: reserved u16, addr u64.
                info.lapic_address = u64::from_le_bytes(e[4..12].try_into().unwrap());
            }
            _ => {} // NMI sources, x2APIC, etc.: not needed yet.
        }
        off += entry_len;
    }
    if off != length {
        return Err(MadtError::BadEntry); // trailing partial entry
    }
    if info.lapic_address == 0 || info.lapic_address % 4096 != 0 {
        return Err(MadtError::BadEntry);
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lvt_and_svr_encodings() {
        assert_eq!(svr_value(0xFF), 0x1FF);
        assert_eq!(lvt_timer_value(0x20, true, false), 0x20 | (1 << 17));
        assert_eq!(lvt_timer_value(0x20, false, true), 0x20 | (1 << 16));
    }

    #[test]
    fn divide_encoding_quirk() {
        assert_eq!(timer_divide_value(1), Some(0xB));
        assert_eq!(timer_divide_value(2), Some(0x0));
        assert_eq!(timer_divide_value(16), Some(0x3));
        assert_eq!(timer_divide_value(128), Some(0xA));
        assert_eq!(timer_divide_value(3), None);
        assert_eq!(timer_divide_value(256), None);
    }

    #[test]
    fn calibration_math() {
        // 625,000 ticks in 10 ms at divide-16 => 62.5M ticks/s;
        // 100 Hz periodic => initial 625,000.
        assert_eq!(timer_initial_for_hz(625_000, 10_000, 100), Some(625_000));
        assert_eq!(timer_initial_for_hz(0, 10_000, 100), None);
        assert_eq!(timer_initial_for_hz(100, 0, 100), None);
        assert_eq!(timer_initial_for_hz(100, 10_000, 0), None);
    }

    #[test]
    fn redir_entry_encoding() {
        let (low, high) = ioapic_redir_entry(0x21, 0, Polarity::ActiveHigh, Trigger::Edge, false);
        assert_eq!(low, 0x21);
        assert_eq!(high, 0);
        let (low, high) = ioapic_redir_entry(0x21, 3, Polarity::ActiveLow, Trigger::Level, true);
        assert_eq!(low, 0x21 | (1 << 13) | (1 << 15) | (1 << 16));
        assert_eq!(high, 3 << 24);
    }

    fn make_madt() -> [u8; 44 + 8 + 12 + 10 + 8] {
        let mut b = [0u8; 44 + 8 + 12 + 10 + 8];
        b[0..4].copy_from_slice(b"APIC");
        let len = b.len() as u32;
        b[4..8].copy_from_slice(&len.to_le_bytes());
        b[8] = 5; // revision
        b[10..16].copy_from_slice(b"CRABBY");
        b[36..40].copy_from_slice(&0xFEE0_0000u32.to_le_bytes());
        b[40..44].copy_from_slice(&1u32.to_le_bytes()); // PCAT compat
                                                        // LAPIC entry: type 0 len 8, uid 0, id 0, flags enabled.
        b[44] = 0;
        b[45] = 8;
        b[48..52].copy_from_slice(&1u32.to_le_bytes());
        // IOAPIC entry: type 1 len 12, id 2, addr, gsi base 0.
        b[52] = 1;
        b[53] = 12;
        b[54] = 2;
        b[56..60].copy_from_slice(&0xFEC0_0000u32.to_le_bytes());
        // Override: IRQ0 -> GSI2, active-high edge (flags 0).
        b[64] = 2;
        b[65] = 10;
        b[66] = 0; // bus ISA
        b[67] = 0; // source IRQ0
        b[68..72].copy_from_slice(&2u32.to_le_bytes());
        // Second LAPIC entry, disabled.
        b[74] = 0;
        b[75] = 8;
        b[76] = 1;
        b[77] = 1;
        let sum: u8 = b.iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[9] = 0u8.wrapping_sub(sum);
        b
    }

    #[test]
    fn parses_madt() {
        let info = parse_madt(&make_madt()).unwrap();
        assert_eq!(info.lapic_address, 0xFEE0_0000);
        assert!(info.pcat_compat);
        assert_eq!(info.ioapic_count, 1);
        assert_eq!(info.ioapics[0].unwrap().address, 0xFEC0_0000);
        assert_eq!(info.lapic_count, 2);
        assert_eq!(info.lapic_enabled_count, 1);
        // IRQ0 rerouted to GSI2; keyboard IRQ1 keeps identity wiring.
        assert_eq!(info.gsi_for_isa_irq(0).0, 2);
        assert_eq!(
            info.gsi_for_isa_irq(1),
            (1, Polarity::ActiveHigh, Trigger::Edge)
        );
        assert_eq!(info.ioapic_for_gsi(1).unwrap().id, 2);
    }

    #[test]
    fn rejects_broken_madt() {
        let mut b = make_madt();
        b[36] ^= 0xFF;
        assert_eq!(parse_madt(&b), Err(MadtError::BadChecksum));
        let mut b = make_madt();
        b[0] = b'X';
        // Fix checksum so signature is the failing check.
        b[9] = 0;
        let sum: u8 = b.iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[9] = 0u8.wrapping_sub(sum);
        assert_eq!(parse_madt(&b), Err(MadtError::BadSignature));
        assert_eq!(parse_madt(&make_madt()[..20]), Err(MadtError::TooShort));
    }

    #[test]
    fn forged_counts_and_truncated_entries() {
        // Entries past the live count are stale, not routable.
        let mut info = MadtInfo::new();
        info.ioapics[0] = Some(IoApicInfo {
            id: 2,
            address: 0xFEC0_0000,
            gsi_base: 0,
        });
        info.ioapic_count = 0;
        assert_eq!(info.ioapic_for_gsi(0), None);
        info.overrides[0] = Some(IrqOverride {
            source_irq: 0,
            gsi: 99,
            polarity: Polarity::ActiveLow,
            trigger: Trigger::Level,
        });
        assert_eq!(info.gsi_for_isa_irq(0).0, 0);
        // Truncated IOAPIC entry (len 8 < 12) is an error.
        let mut b = make_madt();
        b[53] = 8; // IOAPIC entry length
        b[9] = 0;
        let sum: u8 = b.iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[9] = 0u8.wrapping_sub(sum);
        assert_eq!(parse_madt(&b), Err(MadtError::BadEntry));
    }
}

#[cfg(test)]
mod hostile_round3_tests {
    use super::*;
    fn madt(entries: &[(u8, &[u8])]) -> [u8; 256] {
        let mut b = [0u8; 256];
        let total = 44 + entries.iter().map(|(_, e)| e.len()).sum::<usize>();
        b[0..4].copy_from_slice(b"APIC");
        b[4..8].copy_from_slice(&(total as u32).to_le_bytes());
        b[8] = 5;
        b[10..16].copy_from_slice(b"CRABBY");
        b[36..40].copy_from_slice(&0xFEE0_0000u32.to_le_bytes());
        let mut off = 44;
        for (_, e) in entries {
            b[off..off + e.len()].copy_from_slice(e);
            off += e.len();
        }
        let s: u8 = b[..total].iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[9] = 0u8.wrapping_sub(s);
        b
    }
    fn ioapic(id: u8, addr: u32, gsi: u32) -> [u8; 12] {
        let mut e = [0u8; 12];
        e[0] = 1;
        e[1] = 12;
        e[2] = id;
        e[4..8].copy_from_slice(&addr.to_le_bytes());
        e[8..12].copy_from_slice(&gsi.to_le_bytes());
        e
    }
    fn override_irq(src: u8, gsi: u32) -> [u8; 10] {
        let mut e = [0u8; 10];
        e[0] = 2;
        e[1] = 10;
        e[3] = src;
        e[4..8].copy_from_slice(&gsi.to_le_bytes());
        e
    }
    #[test]
    fn madt_duplicate_ioapic_and_override_rejected() {
        // Same GSI base twice: ioapic_for_gsi would pick the last,
        // silently rerouting IRQs to a second (forged) IOAPIC.
        let a = ioapic(2, 0xFEC0_0000, 0);
        let c = ioapic(3, 0xFEC1_0000, 0);
        let b = madt(&[(1, &a), (1, &c)]);
        let len = u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize;
        assert_eq!(parse_madt(&b[..len]), Err(MadtError::BadEntry));
        // Same IOAPIC address claimed by two entries.
        let c = ioapic(3, 0xFEC0_0000, 24);
        let b = madt(&[(1, &a), (1, &c)]);
        let len = u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize;
        assert_eq!(parse_madt(&b[..len]), Err(MadtError::BadEntry));
        // Duplicate ISA override source: first-wins vs last-wins
        // ambiguity for IRQ routing.
        let o1 = override_irq(1, 5);
        let o2 = override_irq(1, 9);
        let b = madt(&[(1, &a), (2, &o1), (2, &o2)]);
        let len = u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize;
        assert_eq!(parse_madt(&b[..len]), Err(MadtError::BadEntry));
    }
}
